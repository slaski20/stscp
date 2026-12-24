// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Preferences window (Ctrl+,): pages in a sidebar with colored icon tiles on the left, the
//! page's sections as cards on the right (port of `SettingsView`). Changes apply at once and
//! are saved automatically. Explanations live in docs/, so the window stays short.

use std::rc::Rc;

use gtk::gio::prelude::*;
use gtk::glib;
use gtk::prelude::*;

use crate::background::blocking;
use crate::claude;
use crate::launchers::{self, TerminalChoice};
use crate::llm;
use crate::settings::{AiProvider, Preferences, Settings, DEFAULT_OLLAMA_URL, PARALLEL_RANGE};
use crate::ui::dialogs;

/// One page of the window: a sidebar entry and its content.
struct Page {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    icon: &'static str,
    /// CSS class with the tile color (see `CSS` in main.rs).
    color: &'static str,
}

const PAGES: [Page; 5] = [
    Page {
        name: "apps",
        title: "Applications",
        description: "Programs that open files and terminals.",
        icon: "applications-system-symbolic",
        color: "blue",
    },
    Page {
        name: "transfers",
        title: "Transfers",
        description: "Speed and safety of uploads and downloads.",
        icon: "network-transmit-receive-symbolic",
        color: "green",
    },
    Page {
        name: "window",
        title: "Window",
        description: "Bars and buttons of the main window.",
        icon: "video-display-symbolic",
        color: "pink",
    },
    Page {
        name: "assistant",
        title: "Assistant",
        description: "The model behind the command bar (Ctrl+K), smart search and Explain.",
        icon: "starred-symbolic",
        color: "violet",
    },
    Page {
        name: "privacy",
        title: "AI Privacy",
        description: "What never goes to the model, checks before sending and the daily limit.",
        icon: "security-high-symbolic",
        color: "amber",
    },
];

/// An icon on a colored, rounded tile.
fn tile(icon: &str, color: &str, size: i32) -> gtk::Image {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(size * 3 / 5);
    image.set_size_request(size, size);
    image.set_valign(gtk::Align::Center);
    image.add_css_class("stscp-tile");
    image.add_css_class(color);
    image
}

/// The scrollable content of one page: its title and description; cards are appended below.
fn page_box(page: &Page) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(14);
    content.set_margin_bottom(16);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let title = gtk::Label::new(Some(page.title));
    title.add_css_class("stscp-page-title");
    title.set_xalign(0.0);
    let description = footnote(page.description);
    description.remove_css_class("caption");
    description.set_margin_bottom(4);
    content.append(&title);
    content.append(&description);
    content
}

/// A section card with an icon header; returns the box for its rows.
fn card(page: &gtk::Box, icon: &str, color: &str, title: &str) -> gtk::Box {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 8);
    frame.add_css_class("stscp-card");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.append(&tile(icon, color, 20));
    let label = gtk::Label::new(Some(title));
    label.add_css_class("heading");
    label.set_xalign(0.0);
    label.set_wrap(true);
    header.append(&label);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    frame.append(&header);
    frame.append(&body);
    page.append(&frame);
    body
}

fn footnote(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label.add_css_class("caption");
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.set_max_width_chars(60);
    label
}

/// A label with a switch bound to one preference.
fn switch_row(
    settings: &Rc<Settings>,
    text: &str,
    get: impl Fn(&Preferences) -> bool,
    set: impl Fn(&mut Preferences, bool) + 'static,
) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let label = gtk::Label::new(Some(text));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    let switch = gtk::Switch::new();
    switch.set_active(get(&settings.get()));
    let settings = settings.clone();
    switch.connect_active_notify(move |switch| {
        let active = switch.is_active();
        settings.update(|p| set(p, active));
    });
    row.append(&label);
    row.append(&switch);
    row
}

pub fn show(parent: &impl IsA<gtk::Window>, settings: Rc<Settings>) {
    let window = gtk::Window::builder()
        .title("Settings")
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(760)
        .default_height(560)
        .resizable(false)
        .build();
    let [apps, transfers, layout, assistant, privacy] = PAGES.each_ref().map(page_box);

    // Editor
    let content = card(&apps, "document-edit-symbolic", "blue", "Editor for viewing (F3) and editing (F4) files");
    let editors = launchers::editor_choices();
    let mut editor_names: Vec<String> = vec!["System default".into()];
    if let Some(default) = editors.first() {
        editor_names[0] = format!("System default ({})", default.display_name());
    }
    editor_names.extend(editors.iter().map(|a| a.display_name().to_string()));
    let editor_ids: Vec<Option<String>> =
        std::iter::once(None).chain(editors.iter().map(|a| a.id().map(|s| s.to_string()))).collect();
    let refs: Vec<&str> = editor_names.iter().map(String::as_str).collect();
    let editor_drop = gtk::DropDown::from_strings(&refs);
    let current_editor = settings.get().editor_app_id;
    let selected = editor_ids.iter().position(|id| *id == current_editor && id.is_some()).unwrap_or(0);
    editor_drop.set_selected(selected as u32);
    {
        let settings = settings.clone();
        editor_drop.connect_selected_notify(move |drop| {
            let id = editor_ids.get(drop.selected() as usize).cloned().flatten();
            settings.update(|p| p.editor_app_id = id);
        });
    }
    content.append(&editor_drop);

    // Terminal
    let content = card(&apps, "utilities-terminal-symbolic", "slate", "Terminal for Open Terminal (Ctrl+Shift+T)");
    let terminal_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let terminal_drop = gtk::DropDown::from_strings(&[]);
    terminal_drop.set_hexpand(true);
    let choose = gtk::Button::with_label("Choose…");
    terminal_row.append(&terminal_drop);
    terminal_row.append(&choose);
    content.append(&terminal_row);
    let fill_terminals = {
        let (settings, terminal_drop) = (settings.clone(), terminal_drop.clone());
        Rc::new(move || {
            let mut values: Vec<String> = launchers::installed_terminals().iter().map(|t| t.id.to_string()).collect();
            let current = launchers::resolve_terminal(&settings.get());
            if let Some(TerminalChoice::Custom(path)) = &current {
                values.push(path.clone());
            }
            let names: Vec<String> = values
                .iter()
                .map(|v| {
                    let choice = if launchers::KNOWN_TERMINALS.iter().any(|t| t.id == v) {
                        TerminalChoice::Known(launchers::KNOWN_TERMINALS.iter().find(|t| t.id == v).unwrap().id)
                    } else {
                        TerminalChoice::Custom(v.clone())
                    };
                    launchers::terminal_display_name(&choice)
                })
                .collect();
            let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
            terminal_drop.set_model(Some(&model));
            let selected = current.and_then(|c| {
                let key = match c {
                    TerminalChoice::Known(id) => id.to_string(),
                    TerminalChoice::Custom(path) => path,
                };
                values.iter().position(|v| *v == key)
            });
            terminal_drop.set_selected(selected.map_or(gtk::INVALID_LIST_POSITION, |s| s as u32));
            values
        })
    };
    let values = Rc::new(std::cell::RefCell::new(fill_terminals()));
    {
        let (settings, values) = (settings.clone(), values.clone());
        terminal_drop.connect_selected_notify(move |drop| {
            if let Some(value) = values.borrow().get(drop.selected() as usize).cloned() {
                settings.update(|p| p.terminal = Some(value));
            }
        });
    }
    {
        let (settings, window, values, fill) = (settings.clone(), window.clone(), values.clone(), fill_terminals.clone());
        choose.connect_clicked(move |_| {
            let (settings, values, fill) = (settings.clone(), values.clone(), fill.clone());
            dialogs::choose_file(&window, "Choose Terminal", Some(std::path::Path::new("/usr/bin")), move |path| {
                settings.update(|p| p.terminal = Some(path.to_string_lossy().into_owned()));
                let refreshed = fill();
                *values.borrow_mut() = refreshed;
            });
        });
    }

    // Transfers
    let content = card(&transfers, "network-transmit-receive-symbolic", "green", "Speed");
    let parallel_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let parallel_label = gtk::Label::new(Some("Parallel transfers"));
    parallel_label.set_hexpand(true);
    parallel_label.set_xalign(0.0);
    let parallel = gtk::SpinButton::with_range(*PARALLEL_RANGE.start() as f64, *PARALLEL_RANGE.end() as f64, 1.0);
    parallel.set_value(settings.get().parallel_transfers as f64);
    {
        let settings = settings.clone();
        parallel.connect_value_changed(move |spin| {
            let value = spin.value_as_int().max(1) as u32;
            settings.update(|p| p.parallel_transfers = value);
        });
    }
    parallel_row.append(&parallel_label);
    parallel_row.append(&parallel);
    content.append(&parallel_row);

    let compress_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let compress_label = gtk::Label::new(Some("Compress folder transfers (gzip)"));
    compress_label.set_hexpand(true);
    compress_label.set_xalign(0.0);
    let compress = gtk::Switch::new();
    compress.set_active(settings.get().compress_folder_transfers);
    {
        let settings = settings.clone();
        compress.connect_active_notify(move |switch| {
            let active = switch.is_active();
            settings.update(|p| p.compress_folder_transfers = active);
        });
    }
    compress_row.append(&compress_label);
    compress_row.append(&compress);
    content.append(&compress_row);
    let content = card(&transfers, "emblem-ok-symbolic", "amber", "Safety");
    content.append(&switch_row(
        &settings,
        "Keep versions of replaced server files",
        |p| p.keep_versions,
        |p, on| p.keep_versions = on,
    ));
    content.append(&footnote(&format!(
        "Before an upload replaces a file on the server, its old content is kept in ~/{}/versions (the newest {} per \
         file): Undo puts it back, and right-click > Versions… compares and restores older ones.",
        crate::ssh::TRASH_FOLDER,
        crate::versions::KEPT
    )));
    content.append(&switch_row(&settings, "Verify transfers with SHA-256", |p| p.verify_transfers, |p, on| {
        p.verify_transfers = on
    }));
    content.append(&footnote(
        "After each file transfer, both copies are compared by SHA-256; a difference fails the transfer, and a move keeps its source.",
    ));

    // Layout
    let content = card(&layout, "video-display-symbolic", "pink", "Bars and toolbar");
    content.append(&switch_row(&settings, "Show the function key bar (F3–F8)", |p| p.show_function_bar, |p, on| {
        p.show_function_bar = on
    }));
    content.append(&switch_row(&settings, "Show labels on toolbar buttons", |p| p.toolbar_labels, |p, on| {
        p.toolbar_labels = on
    }));
    // Assistant
    let content = card(&assistant, "starred-symbolic", "violet", "Model");
    let provider_drop = gtk::DropDown::from_strings(&[&format!("Claude ({})", claude::MODEL), "Ollama (local model)"]);
    provider_drop.set_selected(if settings.get().ai_provider == AiProvider::Ollama { 1 } else { 0 });
    content.append(&provider_drop);

    // Claude: the API key.
    let claude_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let key_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key_entry = gtk::PasswordEntry::new();
    key_entry.set_show_peek_icon(true);
    key_entry.set_hexpand(true);
    key_entry.set_placeholder_text(Some("Anthropic API key (sk-ant-…)"));
    let save_key = gtk::Button::with_label("Save");
    let remove_key = gtk::Button::with_label("Remove");
    key_row.append(&key_entry);
    key_row.append(&save_key);
    key_row.append(&remove_key);
    claude_box.append(&key_row);
    let key_status = footnote("");
    claude_box.append(&key_status);
    content.append(&claude_box);
    let show_key_status = {
        let (key_status, remove_key) = (key_status.clone(), remove_key.clone());
        Rc::new(move |note: Option<String>| {
            let text = match claude::key_source() {
                claude::KeySource::Environment => format!("Using {} from the environment.", claude::ENV_KEY),
                claude::KeySource::Saved => "Key saved (readable only by you).".to_string(),
                claude::KeySource::Missing => "No key yet.".into(),
            };
            remove_key.set_sensitive(claude::key_source() == claude::KeySource::Saved);
            key_status.set_text(&note.map(|n| format!("{n} {text}")).unwrap_or(text));
        })
    };
    show_key_status(None);
    {
        let (entry, show) = (key_entry.clone(), show_key_status.clone());
        let save = Rc::new(move || {
            let key = entry.text().trim().to_string();
            if key.is_empty() {
                return;
            }
            match claude::save_key(&key) {
                Ok(()) => {
                    entry.set_text("");
                    show(Some("Saved.".into()));
                }
                Err(error) => show(Some(format!("Not saved: {error}"))),
            }
        });
        let on_activate = save.clone();
        key_entry.connect_activate(move |_| on_activate());
        save_key.connect_clicked(move |_| save());
    }
    {
        let show = show_key_status.clone();
        remove_key.connect_clicked(move |_| match claude::save_key("") {
            Ok(()) => show(Some("Removed.".into())),
            Err(error) => show(Some(format!("Not removed: {error}"))),
        });
    }

    // Ollama: server address and model.
    let ollama_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let url_entry = gtk::Entry::new();
    url_entry.set_text(&settings.get().ollama_url);
    url_entry.set_placeholder_text(Some(DEFAULT_OLLAMA_URL));
    let model_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let model_entry = gtk::Entry::new();
    model_entry.set_hexpand(true);
    model_entry.set_text(&settings.get().ollama_model);
    model_entry.set_placeholder_text(Some("Model with tool support, e.g. qwen3:8b"));
    let models_button = gtk::MenuButton::new();
    models_button.set_label("Installed…");
    let models_popover = gtk::Popover::new();
    let models_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    models_popover.set_child(Some(&models_list));
    models_button.set_popover(Some(&models_popover));
    model_row.append(&model_entry);
    model_row.append(&models_button);
    let ollama_status = footnote("");
    // Plain http:// to another computer crosses the network unencrypted.
    let insecure_warning = footnote("");
    insecure_warning.remove_css_class("dim-label");
    insecure_warning.add_css_class("error");
    let insecure_switch = switch_row(&settings, "Allow unencrypted http:// to this server anyway", |p| p.allow_insecure_ollama, |p, on| {
        p.allow_insecure_ollama = on;
    });
    ollama_box.append(&url_entry);
    ollama_box.append(&insecure_warning);
    ollama_box.append(&insecure_switch);
    ollama_box.append(&model_row);
    ollama_box.append(&ollama_status);
    content.append(&ollama_box);
    let update_insecure = {
        let (warning, switch) = (insecure_warning.clone(), insecure_switch.clone());
        move |url: &str| {
            let insecure = llm::ollama_is_insecure(url).unwrap_or(false);
            warning.set_text(if insecure {
                "This server is on another computer and the address uses http://, so paths, file samples and logs \
                 would cross the network unencrypted. Prefer https:// or an SSH tunnel to localhost."
            } else {
                ""
            });
            warning.set_visible(insecure);
            switch.set_visible(insecure);
        }
    };
    update_insecure(&settings.get().ollama_url);
    {
        let settings = settings.clone();
        url_entry.connect_changed(move |entry| {
            let url = entry.text().trim().to_string();
            update_insecure(&url);
            settings.update(|p| p.ollama_url = if url.is_empty() { DEFAULT_OLLAMA_URL.into() } else { url });
        });
    }
    {
        let settings = settings.clone();
        model_entry.connect_changed(move |entry| {
            let model = entry.text().trim().to_string();
            settings.update(|p| p.ollama_model = model);
        });
    }
    // Opening the list asks the server which models it has.
    {
        let (settings, list, status, model_entry, popover) =
            (settings.clone(), models_list.clone(), ollama_status.clone(), model_entry.clone(), models_popover.clone());
        models_popover.connect_show(move |_| {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            list.append(&gtk::Label::new(Some("Loading…")));
            let url = settings.get().ollama_url;
            let (list, status, model_entry, popover) = (list.clone(), status.clone(), model_entry.clone(), popover.clone());
            glib::spawn_future_local(async move {
                let result = blocking(move || llm::ollama_models(&url)).await;
                while let Some(child) = list.first_child() {
                    list.remove(&child);
                }
                match result {
                    Ok(names) if names.is_empty() => {
                        list.append(&gtk::Label::new(Some("No models. Install one with `ollama pull qwen3:8b`.")));
                    }
                    Ok(names) => {
                        status.set_text(&format!("Connected: {} model(s) installed.", names.len()));
                        for name in names {
                            let button = gtk::Button::with_label(&name);
                            button.add_css_class("flat");
                            let (model_entry, popover) = (model_entry.clone(), popover.clone());
                            button.connect_clicked(move |_| {
                                model_entry.set_text(&name);
                                popover.popdown();
                            });
                            list.append(&button);
                        }
                    }
                    Err(error) => {
                        list.append(&gtk::Label::new(Some("Cannot reach the server.")));
                        status.set_text(&error);
                    }
                }
            });
        });
    }
    // Exclusion list: saved on every edit, one pattern per line.
    let content = card(&privacy, "changes-prevent-symbolic", "red", "Never send to the AI");
    content.append(&footnote("One pattern per line. Matching paths, names and content stay on this computer."));
    let exclusions_view = gtk::TextView::new();
    exclusions_view.set_monospace(true);
    exclusions_view.set_wrap_mode(gtk::WrapMode::None);
    exclusions_view.set_top_margin(4);
    exclusions_view.set_bottom_margin(4);
    exclusions_view.set_left_margin(6);
    exclusions_view.buffer().set_text(&settings.get().ai_exclusions.join("\n"));
    let exclusions_scroll = gtk::ScrolledWindow::new();
    exclusions_scroll.set_min_content_height(110);
    exclusions_scroll.set_child(Some(&exclusions_view));
    exclusions_scroll.add_css_class("frame");
    content.append(&exclusions_scroll);
    {
        let settings = settings.clone();
        exclusions_view.buffer().connect_changed(move |buffer| {
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            settings.update(|p| p.ai_exclusions = crate::ai_exclusions::parse_lines(&text));
        });
    }
    // What is sent, and how much.
    let content = card(&privacy, "mail-send-symbolic", "violet", "Requests to the AI");
    content.append(&switch_row(&settings, "Show each request before sending", |p| p.ask_before_ai_requests, |p, on| {
        p.ask_before_ai_requests = on;
    }));
    content.append(&footnote(
        "stscp shows exactly what goes to the model and waits for Send. To check just one request, use \
         ✦ AI > Privacy > Show Next Request Before Sending.",
    ));
    let limit_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let limit_label = gtk::Label::new(Some("Daily token limit (0 = none)"));
    limit_label.set_hexpand(true);
    limit_label.set_xalign(0.0);
    let limit = gtk::SpinButton::with_range(0.0, 100_000_000.0, 10_000.0);
    limit.set_value(settings.get().daily_token_limit as f64);
    limit_row.append(&limit_label);
    limit_row.append(&limit);
    content.append(&limit_row);
    let usage = footnote(&crate::ui::ai_requests::today_text(&crate::ai_log::AiLog::shared(), settings.get().daily_token_limit));
    content.append(&usage);
    {
        let settings = settings.clone();
        limit.connect_value_changed(move |spin| {
            let value = spin.value().max(0.0) as u64;
            settings.update(|p| p.daily_token_limit = value);
            usage.set_text(&crate::ui::ai_requests::today_text(&crate::ai_log::AiLog::shared(), value));
        });
    }
    let log_button = gtk::Button::with_label("AI Request Log…");
    log_button.set_halign(gtk::Align::Start);
    log_button.set_action_name(Some("app.ai-requests"));
    content.append(&log_button);
    content.append(&footnote("Details and what is sent where: see docs/assistant.md and docs/privacy.md."));
    assistant.append(&footnote("Details and what is sent where: see docs/assistant.md and docs/privacy.md."));

    let show_provider = {
        let (claude_box, ollama_box) = (claude_box.clone(), ollama_box.clone());
        move |ollama: bool| {
            claude_box.set_visible(!ollama);
            ollama_box.set_visible(ollama);
        }
    };
    show_provider(settings.get().ai_provider == AiProvider::Ollama);
    {
        let settings = settings.clone();
        provider_drop.connect_selected_notify(move |drop| {
            let ollama = drop.selected() == 1;
            settings.update(|p| p.ai_provider = if ollama { AiProvider::Ollama } else { AiProvider::Claude });
            show_provider(ollama);
        });
    }

    window.set_child(Some(&frame(&window, [apps, transfers, layout, assistant, privacy])));
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);
    window.present();
}

/// Header, sidebar with the pages, the selected page, and the Close button.
fn frame(window: &gtk::Window, pages: [gtk::Box; 5]) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    header.set_margin_top(14);
    header.set_margin_bottom(12);
    header.set_margin_start(18);
    header.set_margin_end(18);
    header.append(&tile("emblem-system-symbolic", "slate", 30));
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let title = gtk::Label::new(Some("Settings"));
    title.add_css_class("stscp-settings-title");
    title.set_xalign(0.0);
    titles.append(&title);
    let subtitle = footnote("Changes apply at once and are saved automatically.");
    subtitle.remove_css_class("caption");
    titles.append(&subtitle);
    header.append(&titles);
    root.append(&header);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    let sidebar = gtk::ListBox::new();
    sidebar.add_css_class("navigation-sidebar");
    sidebar.add_css_class("stscp-settings-nav");
    sidebar.set_size_request(190, -1);
    for (page, content) in PAGES.iter().zip(pages) {
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&content));
        stack.add_named(&scroll, Some(page.name));

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&tile(page.icon, page.color, 24));
        let label = gtk::Label::new(Some(page.title));
        label.set_xalign(0.0);
        row.append(&label);
        sidebar.append(&row);
    }
    {
        let stack = stack.clone();
        sidebar.connect_row_selected(move |_, row| {
            if let Some(page) = row.and_then(|r| PAGES.get(r.index() as usize)) {
                stack.set_visible_child_name(page.name);
            }
        });
    }
    sidebar.select_row(sidebar.row_at_index(0).as_ref());
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&sidebar);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&stack);
    root.append(&body);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    footer.set_margin_top(10);
    footer.set_margin_bottom(10);
    footer.set_margin_start(18);
    footer.set_margin_end(18);
    footer.set_halign(gtk::Align::End);
    footer.append(&footnote("Esc"));
    let close = gtk::Button::with_label("Close");
    close.add_css_class("suggested-action");
    close.set_size_request(96, -1);
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    footer.append(&close);
    root.append(&footer);
    root
}
