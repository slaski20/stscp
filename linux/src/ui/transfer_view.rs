// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The transfer list under the panels (port of `TransferQueueView.swift`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::ssh::Direction;
use crate::transfer_queue::{TransferQueue, TransferState, TransferTask};

struct RowWidgets {
    row: gtk::Box,
    icon: gtk::Image,
    progress: gtk::ProgressBar,
    status: gtk::Label,
    explain: gtk::Button,
    resume: gtk::Button,
    cancel: gtk::Button,
    indeterminate: bool,
}

/// Rows shown at once: thousands of GTK rows would make the window crawl. Running and failed
/// transfers come first, then the next queued ones, then the latest finished ones.
const MAX_ROWS: usize = 150;

/// Which tasks get a row, in their queue order.
fn visible_ids(tasks: &[Rc<TransferTask>], limit: usize) -> HashSet<u64> {
    let mut chosen = HashSet::new();
    let mut take = |items: &mut dyn Iterator<Item = &Rc<TransferTask>>| {
        for task in items {
            if chosen.len() >= limit {
                return;
            }
            chosen.insert(task.id);
        }
    };
    take(&mut tasks.iter().filter(|t| {
        matches!(t.state(), TransferState::Running(_) | TransferState::Failed(_) | TransferState::Interrupted)
    }));
    take(&mut tasks.iter().filter(|t| t.state() == TransferState::Queued));
    take(&mut tasks.iter().rev().filter(|t| matches!(t.state(), TransferState::Completed | TransferState::Cancelled)));
    chosen
}

pub struct TransferView {
    pub widget: gtk::Box,
    list: gtk::Box,
    title: gtk::Label,
    cancel_all: gtk::Button,
    resume_all: gtk::Button,
    more: gtk::Label,
    queue: Rc<TransferQueue>,
    rows: RefCell<HashMap<u64, RowWidgets>>,
    on_explain: RefCell<Option<super::ExplainHandler>>,
    on_resume: RefCell<Option<ResumeHandler>>,
}

type ResumeHandler = Rc<dyn Fn(Vec<Rc<TransferTask>>)>;

impl TransferView {
    pub fn new(queue: Rc<TransferQueue>) -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("stscp-transfers");
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.set_margin_top(6);
        header.set_margin_start(12);
        header.set_margin_end(12);
        let title = gtk::Label::new(Some("Transfers"));
        title.add_css_class("heading");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let cancel_all = gtk::Button::with_label("Cancel All");
        cancel_all.add_css_class("flat");
        cancel_all.set_tooltip_text(Some("Stop every queued and running transfer"));
        let clear = gtk::Button::with_label("Clear Finished");
        clear.add_css_class("flat");
        let resume_all = gtk::Button::with_label("Resume All");
        resume_all.add_css_class("flat");
        resume_all.set_tooltip_text(Some("Continue every interrupted and failed transfer of this server"));
        header.append(&title);
        header.append(&resume_all);
        header.append(&cancel_all);
        header.append(&clear);
        widget.append(&header);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        list.set_margin_top(6);
        list.set_margin_bottom(8);
        list.set_margin_start(12);
        list.set_margin_end(12);
        let more = gtk::Label::new(None);
        more.add_css_class("dim-label");
        more.set_xalign(0.0);
        more.set_visible(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&list);
        content.append(&more);
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&content)
            .min_content_height(96)
            .max_content_height(96)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        widget.append(&scrolled);
        widget.set_visible(false);

        let view = Rc::new(Self {
            widget,
            list,
            title,
            cancel_all: cancel_all.clone(),
            resume_all: resume_all.clone(),
            more,
            queue: queue.clone(),
            rows: RefCell::new(HashMap::new()),
            on_explain: RefCell::new(None),
            on_resume: RefCell::new(None),
        });
        {
            let weak = Rc::downgrade(&view);
            resume_all.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.resume(view.queue.tasks().into_iter().filter(|t| t.can_resume()).collect());
                }
            });
        }
        {
            let queue = queue.clone();
            clear.connect_clicked(move |_| queue.clear_finished());
        }
        {
            let queue = queue.clone();
            cancel_all.connect_clicked(move |_| queue.cancel_all());
        }
        {
            let weak = Rc::downgrade(&view);
            queue.connect_changed(move || {
                if let Some(view) = weak.upgrade() {
                    view.refresh();
                }
            });
        }
        // Pulses the bars of transfers without a known size (folders).
        let weak = Rc::downgrade(&view);
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            for row in view.rows.borrow().values().filter(|r| r.indeterminate) {
                row.progress.pulse();
            }
            glib::ControlFlow::Continue
        });
        view
    }

    fn make_row(task: &TransferTask) -> RowWidgets {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon = gtk::Image::from_icon_name(match (task.relay_to.is_some(), task.direction) {
            (true, _) => "network-server-symbolic",
            _ if task.local => "edit-copy-symbolic",
            (_, Direction::Upload) => "go-up-symbolic",
            (_, Direction::Download) => "go-down-symbolic",
        });
        let title = match (&task.relay_to, task.is_move) {
            (Some(target), _) => format!("{} → {target}", task.name),
            (None, true) => format!("Move: {}", task.name),
            (None, false) => task.name.clone(),
        };
        let name = gtk::Label::new(Some(&title));
        name.set_ellipsize(pango::EllipsizeMode::Middle);
        name.set_width_chars(28);
        name.set_max_width_chars(28);
        name.set_xalign(0.0);
        let progress = gtk::ProgressBar::new();
        progress.set_size_request(160, -1);
        progress.set_valign(gtk::Align::Center);
        let status = gtk::Label::new(None);
        status.add_css_class("dim-label");
        status.set_xalign(0.0);
        status.set_hexpand(true);
        status.set_ellipsize(pango::EllipsizeMode::End);
        row.append(&icon);
        row.append(&name);
        row.append(&progress);
        let explain = gtk::Button::with_label("Explain");
        explain.add_css_class("flat");
        explain.set_tooltip_text(Some("What went wrong and how to fix it"));
        explain.set_visible(false);
        let cancel = gtk::Button::from_icon_name("process-stop-symbolic");
        cancel.add_css_class("flat");
        cancel.set_tooltip_text(Some("Cancel this transfer"));
        row.append(&status);
        let resume = gtk::Button::with_label("Resume");
        resume.add_css_class("flat");
        resume.set_visible(false);
        row.append(&explain);
        row.append(&resume);
        row.append(&cancel);
        RowWidgets { row, icon, progress, status, explain, resume, cancel, indeterminate: false }
    }

    /// Called with the failure message when "Explain" is pressed on a failed transfer.
    pub fn set_explain_handler(&self, handler: impl Fn(String) + 'static) {
        *self.on_explain.borrow_mut() = Some(Rc::new(handler));
    }

    /// Called with the transfers to run again when "Resume" or "Resume All" is pressed.
    pub fn set_resume_handler(&self, handler: impl Fn(Vec<Rc<TransferTask>>) + 'static) {
        *self.on_resume.borrow_mut() = Some(Rc::new(handler));
    }

    fn resume(&self, tasks: Vec<Rc<TransferTask>>) {
        let handler = self.on_resume.borrow().clone();
        if let Some(handler) = handler {
            handler(tasks);
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        let tasks = self.queue.tasks();
        self.widget.set_visible(!tasks.is_empty());
        let visible = visible_ids(&tasks, MAX_ROWS);
        self.update_header(&tasks, visible.len());
        let mut rows = self.rows.borrow_mut();
        rows.retain(|id, widgets| {
            let keep = visible.contains(id);
            if !keep {
                self.list.remove(&widgets.row);
            }
            keep
        });
        let mut previous: Option<gtk::Box> = None;
        for task in tasks.iter().filter(|t| visible.contains(&t.id)) {
            let widgets = rows.entry(task.id).or_insert_with(|| {
                let widgets = Self::make_row(task);
                let (weak, task_ref) = (Rc::downgrade(self), task.clone());
                widgets.explain.connect_clicked(move |_| {
                    let Some(view) = weak.upgrade() else { return };
                    let handler = view.on_explain.borrow().clone();
                    if let (Some(handler), TransferState::Failed(message)) = (handler, task_ref.state()) {
                        handler(message);
                    }
                });
                let (weak, task_ref) = (Rc::downgrade(self), task.clone());
                widgets.resume.connect_clicked(move |_| {
                    if let Some(view) = weak.upgrade() {
                        view.resume(vec![task_ref.clone()]);
                    }
                });
                let (queue, id) = (self.queue.clone(), task.id);
                widgets.cancel.connect_clicked(move |_| queue.cancel(id));
                self.list.append(&widgets.row);
                widgets
            });
            // Keeps the queue order when a row comes back between others.
            let row_widget: &gtk::Widget = widgets.row.upcast_ref();
            let in_place = match &previous {
                Some(prev) => row_widget.prev_sibling().as_ref() == Some(prev.upcast_ref()),
                None => row_widget.prev_sibling().is_none(),
            };
            if !in_place {
                self.list.reorder_child_after(&widgets.row, previous.as_ref());
            }
            previous = Some(widgets.row.clone());
            let state = task.state();
            widgets.indeterminate = matches!(state, TransferState::Running(None));
            for class in ["success", "error", "accent", "warning"] {
                widgets.icon.remove_css_class(class);
            }
            let (fraction, text, class) = match &state {
                TransferState::Queued => (Some(0.0), "Queued".to_string(), "accent"),
                TransferState::Running(Some(p)) => (Some(*p), format!("{}%", (p * 100.0) as i32), "accent"),
                TransferState::Running(None) => (None, "Working…".to_string(), "accent"),
                TransferState::Completed => {
                    {
                    let mut text = if task.is_move { "Moved" } else { "Done" }.to_string();
                    for note in task.notes() {
                        text.push_str(" · ");
                        text.push_str(&note);
                    }
                    (Some(1.0), text, "success")
                }
                }
                TransferState::Failed(message) => (Some(0.0), format!("Failed: {message}"), "error"),
                TransferState::Cancelled => (Some(0.0), "Cancelled".to_string(), "warning"),
                TransferState::Interrupted => {
                    let site = task.saved().map(|s| format!(" · {}", s.site.name)).unwrap_or_default();
                    (Some(0.0), format!("Not finished{site}"), "warning")
                }
            };
            if let Some(fraction) = fraction {
                widgets.progress.set_fraction(fraction);
            }
            widgets.icon.add_css_class(class);
            widgets.explain.set_visible(matches!(state, TransferState::Failed(_)));
            widgets.resume.set_visible(task.can_resume());
            widgets.resume.set_tooltip_text(Some(if task.saved().is_some_and(|s| s.spec.is_directory) {
                "Transfer the folder again"
            } else {
                "Continue from where it stopped"
            }));
            let interrupted = state == TransferState::Interrupted;
            widgets.cancel.set_visible(state.is_active() || interrupted);
            widgets.cancel.set_tooltip_text(Some(if interrupted { "Give up this transfer" } else { "Cancel this transfer" }));
            widgets.status.set_text(&text);
            widgets.status.set_tooltip_text(Some(&text));
        }
    }

    /// Counts in the title, "Cancel All" while anything is left, and a line for hidden rows.
    fn update_header(&self, tasks: &[Rc<TransferTask>], shown: usize) {
        let (mut active, mut done, mut failed, mut cancelled, mut interrupted) = (0, 0, 0, 0, 0);
        for task in tasks {
            match task.state() {
                TransferState::Queued | TransferState::Running(_) => active += 1,
                TransferState::Completed => done += 1,
                TransferState::Failed(_) => failed += 1,
                TransferState::Cancelled => cancelled += 1,
                TransferState::Interrupted => interrupted += 1,
            }
        }
        self.title.set_text(&transfer_summary(tasks.len(), done, failed, cancelled, interrupted));
        self.cancel_all.set_visible(active + interrupted > 0);
        self.resume_all.set_visible(tasks.iter().any(|t| t.can_resume()));
        let hidden = tasks.len() - shown;
        self.more.set_visible(hidden > 0);
        if hidden > 0 {
            self.more.set_text(&format!("… and {hidden} more not shown ({active} left in the queue)"));
        }
    }
}

/// "Transfers", or with many items "Transfers · 120 of 5000 done · 3 failed".
fn transfer_summary(total: usize, done: usize, failed: usize, cancelled: usize, interrupted: usize) -> String {
    if total <= 1 {
        return "Transfers".into();
    }
    let mut text = format!("Transfers · {done} of {total} done");
    if failed > 0 {
        text.push_str(&format!(" · {failed} failed"));
    }
    if cancelled > 0 {
        text.push_str(&format!(" · {cancelled} cancelled"));
    }
    if interrupted > 0 {
        text.push_str(&format!(" · {interrupted} not finished"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::Direction;

    fn task(id: u64, state: TransferState) -> Rc<TransferTask> {
        let task = Rc::new(TransferTask::new(id, Direction::Upload, "file", false));
        task.set_state(state);
        task
    }

    #[test]
    fn visible_rows_prefer_running_and_failed_then_queued() {
        let mut tasks: Vec<Rc<TransferTask>> = (1..=5).map(|id| task(id, TransferState::Completed)).collect();
        tasks.extend((6..=10).map(|id| task(id, TransferState::Queued)));
        tasks.push(task(11, TransferState::Running(None)));
        tasks.push(task(12, TransferState::Failed("x".into())));
        let ids = visible_ids(&tasks, 5);
        assert_eq!(ids, HashSet::from([11, 12, 6, 7, 8]));
        let ids = visible_ids(&tasks, 9);
        assert!(ids.contains(&5) && ids.contains(&4) && !ids.contains(&3));
    }

    #[test]
    fn summary_counts_outcomes() {
        assert_eq!(transfer_summary(1, 0, 0, 0, 0), "Transfers");
        assert_eq!(transfer_summary(5000, 120, 3, 0, 0), "Transfers · 120 of 5000 done · 3 failed");
        assert_eq!(transfer_summary(10, 2, 0, 8, 0), "Transfers · 2 of 10 done · 8 cancelled");
        assert_eq!(transfer_summary(3, 0, 0, 0, 3), "Transfers · 0 of 3 done · 3 not finished");
    }
}
