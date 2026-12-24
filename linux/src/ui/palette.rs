// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! All Commands (Ctrl+Shift+P; port of `CommandPaletteView.swift`): every command of the window
//! in one searchable list, grouped into files, servers, window and assistant, so the toolbar and menus can stay small. Typing filters by name and
//! keywords; Enter runs the first match. No AI: the plain-words command bar is Ctrl+K.

use gtk::glib;
use gtk::prelude::*;

/// The groups of the list, in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Files,
    Servers,
    Window,
    Assistant,
}

impl Category {
    pub const ALL: [Self; 4] = [Self::Files, Self::Servers, Self::Window, Self::Assistant];

    pub fn title(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Servers => "Servers",
            Self::Window => "Window",
            Self::Assistant => "Assistant",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Files => "folder-symbolic",
            Self::Servers => "network-server-symbolic",
            Self::Window => "view-dual-symbolic",
            Self::Assistant => "starred-symbolic",
        }
    }
}

/// A command: its group, its name, the shortcut shown, the action it runs and extra words that find it.
pub struct Command {
    pub category: Category,
    pub title: &'static str,
    pub keys: &'static str,
    pub action: &'static str,
    pub keywords: &'static str,
}

const fn c(
    category: Category,
    title: &'static str,
    keys: &'static str,
    action: &'static str,
    keywords: &'static str,
) -> Command {
    Command { category, title, keys, action, keywords }
}

pub const COMMANDS: &[Command] = &[
    c(Category::Files, "Copy to the Other Panel", "F5", "win.copy", "upload download transfer"),
    c(Category::Files, "Move to the Other Panel", "F6", "win.move", "upload download transfer"),
    c(Category::Files, "View in Editor", "F3", "win.view", "open read"),
    c(Category::Files, "Edit (Upload on Save)", "F4", "win.edit", "open change"),
    c(Category::Files, "Quick View", "Ctrl+Y", "win.quick-view", "preview image log"),
    c(Category::Files, "Rename", "F2", "win.rename", "name"),
    c(Category::Files, "Rename Items (Batch)", "Shift+F2", "win.batch-rename", "rename many regex pattern"),
    c(Category::Files, "New Folder", "F7", "win.new-folder", "mkdir directory create"),
    c(Category::Files, "New File", "Shift+F4", "win.new-file", "touch create empty document"),
    c(Category::Files, "Delete", "F8", "win.delete", "remove trash rm"),
    c(Category::Files, "Permissions…", "", "win.permissions", "chmod mode rights"),
    c(Category::Files, "Compare & Sync Folders…", "Ctrl+Shift+C", "win.compare-folders", "synchronize diff mirror"),
    c(Category::Servers, "Site Manager", "Ctrl+Shift+S", "win.site-manager", "connect servers hosts"),
    c(Category::Servers, "Disconnect", "Ctrl+Shift+D", "win.disconnect", "close connection"),
    c(Category::Servers, "Open Terminal", "Ctrl+Shift+T", "win.terminal", "shell ssh console"),
    c(Category::Servers, "Copy to Another Server…", "Ctrl+Shift+X", "win.relay",
      "server to server transfer relay migrate"),
    c(Category::Servers, "Send to Servers…", "Ctrl+Shift+U", "win.send-many", "deploy multiple servers upload many"),
    c(Category::Servers, "Versions of This File…", "Ctrl+Shift+V", "win.versions",
      "history restore older backup diff compare overwritten"),
    c(Category::Servers, "Undo Last Server Change", "Ctrl+Alt+Z", "win.undo", "revert restore"),
    c(Category::Servers, "Operation Log", "", "win.operation-log", "history journal undo"),
    c(Category::Servers, "Empty Server Trash…", "", "win.empty-trash", "delete permanently"),
    c(Category::Servers, "Activity Summary", "", "win.activity-summary", "tips statistics"),
    c(Category::Window, "Refresh", "Ctrl+R", "win.refresh", "reload"),
    c(Category::Window, "Show Hidden Files", "Ctrl+H", "win.toggle-hidden", "dotfiles"),
    c(Category::Window, "Type a Path", "Ctrl+L", "win.edit-path", "go to folder location address open"),
    c(Category::Window, "Focus Local Panel", "Ctrl+1", "win.focus-local", "left"),
    c(Category::Window, "Focus Remote Panel", "Ctrl+2", "win.focus-remote", "right"),
    c(Category::Window, "Right Panel: This Computer or Server", "Ctrl+Shift+L", "win.toggle-right-panel",
      "local folder two local panels copy between folders disk usb"),
    c(Category::Window, "New Tab", "Ctrl+T", "win.new-tab", "open"),
    c(Category::Window, "Close Tab", "Ctrl+W", "win.close-tab", ""),
    c(Category::Window, "Next Tab", "Ctrl+Page Down", "win.next-tab", "switch"),
    c(Category::Window, "Previous Tab", "Ctrl+Page Up", "win.previous-tab", "switch"),
    c(Category::Window, "New Window", "Ctrl+N", "app.new-window", ""),
    c(Category::Window, "Show or Hide the Function Key Bar", "", "win.toggle-function-bar", "buttons bottom layout"),
    c(Category::Window, "Keyboard Shortcuts", "Ctrl+?", "win.shortcuts", "keys help"),
    c(Category::Window, "Settings", "Ctrl+,", "app.settings", "preferences options"),
    c(Category::Assistant, "Command Bar (AI)", "Ctrl+K", "win.command-bar", "assistant ask plain words"),
    c(Category::Assistant, "Smart Search (AI)", "Ctrl+Shift+F", "win.smart-search", "find assistant"),
    c(Category::Assistant, "AI Preview", "Shift+F3", "win.ai-preview", "summarize explain compare assistant"),
    c(Category::Assistant, "What Takes Space on the Server?", "", "win.server-space",
      "disk usage du cleanup assistant"),
    c(Category::Assistant, "Duplicates and Junk", "", "win.duplicates", "identical cleanup assistant"),
    c(Category::Assistant, "What Happened Then? (Logs)", "", "win.log-window", "logs time assistant"),
    c(Category::Assistant, "Show Next AI Request Before Sending", "", "app.ai-preview-next",
      "privacy preview assistant what is sent"),
    c(Category::Assistant, "AI Request Log", "", "app.ai-requests", "privacy tokens cost usage assistant history"),
];

/// How well `query` matches: words must all appear (title or keywords); a title that starts
/// with the query ranks first. `None` when it does not match.
pub fn score(query: &str, command: &Command) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let title = command.title.to_lowercase();
    let haystack = format!("{title} {} {}", command.keywords, command.keys.to_lowercase());
    if !query.split_whitespace().all(|word| haystack.contains(word)) {
        return None;
    }
    Some(if title.starts_with(&query) {
        0
    } else if title.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&query)) {
        1
    } else if title.contains(&query) {
        2
    } else {
        3
    })
}

/// The matching commands of `category` (`None`: all), best first, keeping the list order among equals.
pub fn filter(query: &str, category: Option<Category>) -> Vec<&'static Command> {
    let mut found: Vec<(u32, usize, &Command)> = COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, c)| category.map_or(true, |wanted| c.category == wanted))
        .filter_map(|(i, c)| score(query, c).map(|s| (s, i, c)))
        .collect();
    found.sort_by_key(|(s, i, _)| (*s, *i));
    found.into_iter().map(|(_, _, c)| c).collect()
}

fn group_button(title: &str, icon: Option<&str>) -> gtk::ToggleButton {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if let Some(icon) = icon {
        content.append(&gtk::Image::from_icon_name(icon));
    }
    content.append(&gtk::Label::new(Some(title)));
    let button = gtk::ToggleButton::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button
}

fn group_title(category: Category) -> gtk::Label {
    let title = gtk::Label::new(Some(category.title()));
    title.set_xalign(0.0);
    title.add_css_class("stscp-group-title");
    title
}

pub fn show(parent: &gtk::ApplicationWindow) {
    let window = gtk::Window::builder()
        .title("All Commands")
        .transient_for(parent)
        .modal(true)
        .decorated(false)
        .default_width(560)
        .default_height(520)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Type a command…"));
    content.append(&search);
    let groups = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    groups.add_css_class("stscp-groups");
    let all = group_button("All", None);
    all.set_active(true);
    groups.append(&all);
    let mut buttons = vec![(None, all.clone())];
    for category in Category::ALL {
        let button = group_button(category.title(), Some(category.icon()));
        button.set_group(Some(&all));
        groups.append(&button);
        buttons.push((Some(category), button));
    }
    content.append(&groups);
    let list = gtk::ListBox::new();
    list.set_activate_on_single_click(true);
    let scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).build();
    content.append(&scroll);
    let hint = gtk::Label::new(Some("Enter runs the selected command · Esc closes · Ctrl+K asks the assistant in plain words"));
    hint.add_css_class("dim-label");
    hint.add_css_class("caption");
    content.append(&hint);
    window.set_child(Some(&content));

    let shown: std::rc::Rc<std::cell::RefCell<Vec<&'static Command>>> = Default::default();
    let chosen: std::rc::Rc<std::cell::Cell<Option<Category>>> = Default::default();
    {
        // Group titles, only in the full list: matches are ordered by how well they fit.
        let (shown, search, chosen) = (shown.clone(), search.clone(), chosen.clone());
        list.set_header_func(move |row, before| {
            let shown = shown.borrow();
            let category = |row: &gtk::ListBoxRow| shown.get(row.index() as usize).map(|c| c.category);
            let starts = before.map_or(true, |before| category(before) != category(row));
            let title = category(row).filter(|_| starts && chosen.get().is_none() && search.text().trim().is_empty());
            row.set_header(title.map(group_title).as_ref());
        });
    }
    let fill = {
        let (list, shown, chosen) = (list.clone(), shown.clone(), chosen.clone());
        std::rc::Rc::new(move |query: &str| {
            while let Some(row) = list.row_at_index(0) {
                list.remove(&row);
            }
            let found = filter(query, chosen.get());
            // Before the rows: their titles are made while they are added.
            *shown.borrow_mut() = found.clone();
            for command in &found {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_margin_top(6);
                row.set_margin_bottom(6);
                row.set_margin_start(6);
                row.set_margin_end(6);
                let title = gtk::Label::new(Some(command.title));
                title.set_xalign(0.0);
                title.set_hexpand(true);
                let keys = gtk::Label::new(Some(command.keys));
                keys.add_css_class("dim-label");
                row.append(&title);
                if !query.trim().is_empty() && chosen.get().is_none() {
                    let group = gtk::Label::new(Some(command.category.title()));
                    group.add_css_class("dim-label");
                    group.add_css_class("caption");
                    row.append(&group);
                }
                row.append(&keys);
                list.append(&row);
            }
            if let Some(first) = list.row_at_index(0) {
                list.select_row(Some(&first));
            }
        })
    };
    fill("");
    for (category, button) in buttons {
        let (fill, search, chosen, scroll) = (fill.clone(), search.clone(), chosen.clone(), scroll.clone());
        button.connect_toggled(move |button| {
            if button.is_active() {
                chosen.set(category);
                fill(&search.text());
                scroll.vadjustment().set_value(0.0);
                search.grab_focus();
            }
        });
    }
    let run = {
        let (window, parent, shown) = (window.clone(), parent.clone(), shown.clone());
        std::rc::Rc::new(move |index: usize| {
            let Some(command) = shown.borrow().get(index).copied() else { return };
            window.close();
            let (group, name) = command.action.split_once('.').unwrap_or(("win", command.action));
            let parent = parent.clone();
            // After the palette is gone, so dialogs open over the main window.
            glib::idle_add_local_once(move || {
                if group == "app" {
                    if let Some(app) = parent.application() {
                        app.activate_action(name, None);
                    }
                } else {
                    gtk::prelude::ActionGroupExt::activate_action(&parent, name, None);
                }
            });
        })
    };
    {
        let run = run.clone();
        list.connect_row_activated(move |_, row| run(row.index() as usize));
    }
    {
        let list = list.clone();
        search.connect_search_changed(move |entry| fill(&entry.text()));
        let run = run.clone();
        let list_for_enter = list.clone();
        search.connect_activate(move |_| {
            let index = list_for_enter.selected_row().map(|r| r.index()).unwrap_or(0);
            run(index.max(0) as usize);
        });
        // Up and Down move through the list while typing.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gtk::gdk::Key::Down => 1,
                gtk::gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            let current = list.selected_row().map(|r| r.index()).unwrap_or(0);
            if let Some(row) = list.row_at_index((current + step).max(0)) {
                list.select_row(Some(&row));
                row.grab_focus();
                list.grab_focus();
            }
            glib::Propagation::Stop
        });
        search.add_controller(keys);
    }
    {
        let window = window.clone();
        search.connect_stop_search(move |_| window.close());
    }
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);
    window.present();
    search.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_commands_by_title_keyword_and_shortcut() {
        assert_eq!(filter("", None).len(), COMMANDS.len());
        assert_eq!(filter("chmod", None)[0].action, "win.permissions");
        assert_eq!(filter("ver", None)[0].action, "win.versions");
        assert_eq!(filter("server to server", None)[0].action, "win.relay");
        assert_eq!(filter("f5", None)[0].action, "win.copy");
        assert_eq!(filter("new", None)[0].action, "win.new-folder");
        assert!(filter("zzzz", None).is_empty());
        // A group narrows the list; the groups together have every command, each group in one block.
        assert_eq!(filter("rename", Some(Category::Files)).len(), 2);
        assert!(filter("rename", Some(Category::Assistant)).is_empty());
        let grouped: Vec<&str> =
            Category::ALL.iter().flat_map(|g| filter("", Some(*g))).map(|c| c.action).collect();
        assert_eq!(grouped, COMMANDS.iter().map(|c| c.action).collect::<Vec<_>>());
        // Every command has a unique action.
        let mut actions: Vec<&str> = COMMANDS.iter().map(|c| c.action).collect();
        actions.sort();
        actions.dedup();
        assert_eq!(actions.len(), COMMANDS.len());
    }
}
