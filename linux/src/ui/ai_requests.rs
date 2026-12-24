// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! What is sent to the AI (port of `AIRequestViews.swift`): the Send window that shows one
//! request exactly as it will go out (Settings > Assistant > "Show each request before sending",
//! or ✦ AI > Privacy > Show Next Request Before Sending), and the AI Request Log window.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::ai_log::{self, AiLog, Entry};
use crate::llm::{self, Decision, RequestPreview};
use crate::settings::Settings;

/// Registers `app.ai-requests` and `app.ai-preview-next`, and lets `llm::Guarded` ask from
/// worker threads: the request is shown on the main thread and the worker waits for the answer.
pub fn install(app: &gtk::Application, settings: Rc<Settings>) {
    llm::set_confirm(Arc::new(|preview: &RequestPreview| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let preview = preview.clone();
        glib::MainContext::default().invoke(move || {
            let parent = gio::Application::default()
                .and_downcast::<gtk::Application>()
                .and_then(|app| app.active_window());
            match parent {
                Some(parent) => show_confirm(&parent, &preview, move |decision| {
                    let _ = sender.send(decision);
                }),
                None => {
                    let _ = sender.send(Decision::Cancel);
                }
            }
        });
        receiver.recv().unwrap_or(Decision::Cancel)
    }));

    let log = gio::SimpleAction::new("ai-requests", None);
    {
        let app = app.clone();
        log.connect_activate(move |_, _| {
            if let Some(window) = app.active_window() {
                show_log(&window, &settings);
            }
        });
    }
    app.add_action(&log);

    let preview_next = gio::SimpleAction::new_stateful("ai-preview-next", None, &false.to_variant());
    preview_next.connect_activate(|action, _| {
        let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        llm::preview_next_request(on);
        action.set_state(&on.to_variant());
    });
    app.add_action(&preview_next);
    // The flag is used up by the next request; the menu check mark follows it.
    {
        let action = preview_next.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            let pending = llm::preview_next_pending();
            if action.state().and_then(|s| s.get::<bool>()) != Some(pending) {
                action.set_state(&pending.to_variant());
            }
            glib::ControlFlow::Continue
        });
    }
}

fn window(parent: &impl IsA<gtk::Window>, title: &str, width: i32, height: i32) -> gtk::Window {
    let window = gtk::Window::builder()
        .title(title)
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(width)
        .default_height(height)
        .build();
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    window.add_controller(escape);
    window
}

fn text_view(text: &str) -> gtk::ScrolledWindow {
    let view = gtk::TextView::new();
    view.set_editable(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_left_margin(8);
    view.set_right_margin(8);
    view.set_top_margin(6);
    view.set_bottom_margin(6);
    view.buffer().set_text(text);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&view));
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.add_css_class("frame");
    scroll
}

fn padded(spacing: i32) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);
    content
}

fn wrapped_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

/// The request as it will be sent; `on_answer` is called exactly once.
pub fn show_confirm(parent: &impl IsA<gtk::Window>, preview: &RequestPreview, on_answer: impl Fn(Decision) + 'static) {
    let window = window(parent, "Send to the AI?", 720, 560);
    let content = padded(10);
    let heading = wrapped_label(&format!("Send this request to {}?", preview.destination));
    heading.add_css_class("title-3");
    content.append(&heading);
    content.append(&wrapped_label(&format!(
        "{} · {}. This is exactly what stscp will send: items on the Never send to the AI list are already left out \
         and secret values hidden. Text from files and the server is marked as untrusted data for the model.",
        preview.feature.label(),
        preview.model
    )));
    content.append(&text_view(&preview.text));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Don't Send");
    let all = gtk::Button::with_label("Send All for This Task");
    all.set_tooltip_text(Some("Send this request and the rest of this task's requests without asking again"));
    let send = gtk::Button::with_label("Send");
    send.add_css_class("suggested-action");
    for button in [&cancel, &all, &send] {
        row.append(button);
    }
    content.append(&row);
    window.set_child(Some(&content));

    let answered = Rc::new(Cell::new(false));
    let on_answer = Rc::new(on_answer);
    for (button, decision) in [(&cancel, Decision::Cancel), (&all, Decision::SendAll), (&send, Decision::Send)] {
        let (window, answered, on_answer) = (window.clone(), answered.clone(), on_answer.clone());
        button.connect_clicked(move |_| {
            if !answered.replace(true) {
                on_answer(decision);
            }
            window.close();
        });
    }
    window.connect_close_request(move |_| {
        if !answered.replace(true) {
            on_answer(Decision::Cancel);
        }
        glib::Propagation::Proceed
    });
    window.present();
    send.grab_focus();
}

fn time_text(time: i64) -> String {
    glib::DateTime::from_unix_local(time)
        .ok()
        .and_then(|d| d.format("%Y-%m-%d %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| time.to_string())
}

fn cost_text(cost: f64) -> String {
    if cost < 0.01 { format!("${cost:.4}") } else { format!("${cost:.2}") }
}

pub fn entry_line(entry: &Entry) -> String {
    let tokens = if entry.usage.total() > 0 {
        format!("{} in / {} out tokens", entry.usage.input + entry.usage.cache_read + entry.usage.cache_write, entry.usage.output)
    } else {
        "no tokens".into()
    };
    let cost = entry.cost.filter(|c| *c > 0.0).map(|c| format!(", about {}", cost_text(c))).unwrap_or_default();
    format!("{}  {} · {} → {}: {}, {tokens}{cost}", time_text(entry.time), entry.feature, entry.model, entry.destination, entry.outcome)
}

/// Today's use against the limit, for the log window and Settings.
pub fn today_text(log: &AiLog, limit: u64) -> String {
    let start = ai_log::start_of_today();
    let tokens = log.tokens_since(start);
    let cost = log.cost_since(start);
    let limit = if limit == 0 { "no daily limit".to_string() } else { format!("daily limit {limit}") };
    let cost = if cost > 0.0 { format!(", about {} with Claude", cost_text(cost)) } else { String::new() };
    format!("Today: {tokens} tokens{cost} ({limit}).")
}

pub fn show_log(parent: &impl IsA<gtk::Window>, settings: &Rc<Settings>) {
    let log = AiLog::shared();
    let window = window(parent, "AI Request Log", 760, 480);
    let content = padded(10);
    let summary = wrapped_label(&today_text(&log, settings.get().daily_token_limit));
    summary.add_css_class("heading");
    content.append(&summary);
    content.append(&wrapped_label(
        "Every request stscp sent to a model, newest first: when, for which feature, to which model, and the tokens \
         it used. The content of requests is not kept. Costs are estimates from Anthropic's list prices.",
    ));
    let render = |log: &AiLog| -> String {
        let entries = log.entries();
        if entries.is_empty() {
            "No requests yet.".to_string()
        } else {
            entries.iter().rev().map(entry_line).collect::<Vec<_>>().join("\n")
        }
    };
    let list = text_view(&render(&log));
    content.append(&list);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    let clear = gtk::Button::with_label("Clear Log");
    let close = gtk::Button::with_label("Close");
    close.add_css_class("suggested-action");
    row.append(&clear);
    row.append(&close);
    content.append(&row);
    window.set_child(Some(&content));
    {
        let (log, list, summary, settings) = (log.clone(), list.clone(), summary.clone(), settings.clone());
        clear.connect_clicked(move |_| {
            log.clear();
            if let Some(view) = list.child().and_downcast::<gtk::TextView>() {
                view.buffer().set_text(&render(&log));
            }
            summary.set_text(&today_text(&log, settings.get().daily_token_limit));
        });
    }
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }
    window.present();
}
