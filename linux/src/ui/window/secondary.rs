// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Secondary windows of the main window: operation log, activity summary, trash, errors, host keys, Explain.

use super::*;

impl CommanderWindow {
    pub(super) fn show_operation_log(self: &Rc<Self>) {
        let model = self.remote.model.clone();
        let text = {
            let journal = model.journal.borrow();
            if journal.entries().is_empty() {
                "No changes on the server yet. Deletes, renames, new folders and permission changes appear here, also those from \
                 Ctrl+K plans and search results. Deleted items go to ~/.stscp-trash on the server."
                    .to_string()
            } else {
                journal
                    .entries()
                    .iter()
                    .rev()
                    .map(|entry| {
                        let details = entry.details();
                        let mut lines: Vec<String> = details.iter().take(5).map(|d| format!("    {d}")).collect();
                        if details.len() > 5 {
                            lines.push(format!("    …and {} more", details.len() - 5));
                        }
                        format!("{}  {}\n{}", entry.time, entry.title, lines.join("\n"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        };
        let can_undo = model.can_undo();
        let mut buttons = vec![("Summary & Tips…", ButtonStyle::Normal), ("Close", ButtonStyle::Cancel)];
        if model.is_connected() {
            buttons.insert(0, ("Empty Server Trash…", ButtonStyle::Destructive));
        }
        if can_undo {
            buttons.push(("Undo Newest", ButtonStyle::Suggested));
        }
        let labels: Vec<&'static str> = buttons.iter().map(|b| b.0).collect();
        let weak = Rc::downgrade(self);
        dialogs::choose(&self.window, "Operation Log", &text, &buttons, move |choice| {
            let (Some(w), Some(index)) = (weak.upgrade(), choice) else { return };
            match labels[index] {
                "Undo Newest" => w.perform(Action::Undo),
                "Empty Server Trash…" => w.confirm_empty_trash(),
                "Summary & Tips…" => w.show_activity_summary(),
                _ => {}
            }
        });
    }

    /// Built-in summary and tips of this window's activity; the model only when its button is pressed.
    pub(super) fn show_activity_summary(&self) {
        let prefs = self.settings.get();
        let exclusions = self.ai_exclusions();
        let local_home = glib::home_dir().to_string_lossy().into_owned();
        let remote_home = self.remote.model.home.borrow().clone();
        let host = self.remote.model.profile.borrow().as_ref().map(|p| p.host.clone());
        let context = crate::activity::Context {
            parallel: prefs.parallel_transfers,
            compress: prefs.compress_folder_transfers,
            host: host.as_deref(),
            exclusions: &exclusions,
            local_home: Some(&local_home),
            remote_home: remote_home.as_deref(),
        };
        let records = self.queue.history();
        let journal = self.remote.model.journal.borrow().entries().to_vec();
        let summary = crate::activity::summarize(&records, &journal, &context);
        let prompt = crate::activity::prompt(&summary, &records, &journal, &context, &claude::user_language());
        let model = self.ai_model(Feature::ActivitySummary, self.remote.model.is_connected()).ok();
        crate::ui::activity::show(&self.window, summary, prompt, model);
    }

    pub(super) fn confirm_empty_trash(self: &Rc<Self>) {
        if !self.remote.model.is_connected() {
            dialogs::message(&self.window, "Empty Server Trash", "Connect to a site first.");
            return;
        }
        let weak = Rc::downgrade(self);
        dialogs::choose(
            &self.window,
            "Empty the server trash?",
            &format!(
                "Everything in ~/{} on this server is deleted for good, and deletes in the operation log can no \
                 longer be undone.",
                crate::ssh::TRASH_FOLDER
            ),
            &[("Cancel", ButtonStyle::Cancel), ("Empty Trash", ButtonStyle::Destructive)],
            move |choice| {
                let (Some(w), Some(_)) = (weak.upgrade(), choice) else { return };
                let model = w.remote.model.clone();
                glib::spawn_future_local(async move { model.empty_trash().await });
            },
        );
    }

    /// One alert at a time; errors raised meanwhile wait for the next change notification.
    pub(super) fn show_pending_errors(self: &Rc<Self>) {
        if self.showing_error.get() {
            return;
        }
        let (title, message) = if let Some(message) = self.local.model.error.borrow_mut().take() {
            ("Local file operation failed", message)
        } else if let Some(message) = self.right_local.model.error.borrow_mut().take() {
            ("Local file operation failed", message)
        } else if let Some(message) = self.remote.model.error.borrow_mut().take() {
            ("Remote operation failed", message)
        } else {
            return;
        };
        self.showing_error.set(true);
        let weak = Rc::downgrade(self);
        let buttons = [("Explain", ButtonStyle::Normal), ("OK", ButtonStyle::Suggested)];
        dialogs::choose(&self.window, title, &message.clone(), &buttons, move |choice| {
            let Some(w) = weak.upgrade() else { return };
            let resume = {
                let weak = Rc::downgrade(&w);
                move || {
                    if let Some(w) = weak.upgrade() {
                        w.showing_error.set(false);
                        w.show_pending_errors();
                    }
                }
            };
            if choice == Some(0) {
                // The next error waits until the explanation is closed.
                w.explain(title, message.clone(), resume);
            } else {
                resume();
            }
        });
    }

    /// A connection stopped at a server key ssh does not know yet: show its fingerprint and
    /// connect only if the user trusts it.
    pub(super) fn ask_host_key(self: &Rc<Self>) {
        let Some((pending, profile, password)) = self.remote.model.pending_host_key.borrow_mut().take() else { return };
        let message = format!(
            "This is the first connection to {} from this computer, so stscp cannot tell yet whether it is really \
             that server. Compare the fingerprint with the one its administrator gives you (on the server: \
             ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub).\n\n{}\n\nIf you trust it, stscp adds the key to {} \
             and connects. Later connections are checked against it.",
            pending.site,
            pending.fingerprints.join("\n"),
            pending.known_hosts.display()
        );
        let weak = Rc::downgrade(self);
        let buttons = [("Cancel", ButtonStyle::Cancel), ("Trust and Connect", ButtonStyle::Suggested)];
        dialogs::choose(&self.window, "Trust This Server's Key?", &message, &buttons, move |choice| {
            let Some(w) = weak.upgrade() else { return };
            if choice != Some(1) {
                return;
            }
            let model = w.remote.model.clone();
            let (pending, profile, password) = (pending.clone(), profile.clone(), password.clone());
            glib::spawn_future_local(async move {
                let file = pending.known_hosts.display().to_string();
                match blocking(move || crate::ssh::trust_host_key(&pending)).await {
                    Ok(()) => model.connect(profile, password).await,
                    Err(error) => {
                        *model.error.borrow_mut() = Some(format!("Cannot save the host key to {file}: {error}"));
                        model.notify();
                    }
                }
            });
        });
    }

    /// Opens the Explain window; remote failures carry the site (never its password).
    pub(super) fn explain(self: &Rc<Self>, title: &str, message: String, on_close: impl Fn() + 'static) {
        let profile = self.remote.model.profile.borrow().clone();
        let site = if title.starts_with("Local") { None } else { profile.as_ref().map(error_help::site_summary) };
        // The message may go to a model, so excluded paths in it are hidden (in the window too).
        let local_home = glib::home_dir().to_string_lossy().into_owned();
        let remote_home = self.remote.model.home.borrow().clone();
        let homes: Vec<&str> = std::iter::once(local_home.as_str()).chain(remote_home.as_deref()).collect();
        let message = self.ai_exclusions().redact(&message, &homes);
        let report = ErrorReport { title: title.to_string(), message, site };
        let policy = if report.site.is_some() { profile.as_ref().map(|p| p.ai_policy).unwrap_or_default() } else { AiPolicy::Any };
        let model = crate::llm::for_feature(&self.settings.get(), Feature::Explain, policy).ok();
        explain::show(&self.window, report, profile.map(|p| p.host), model, on_close);
    }
}

pub fn show_shortcuts(parent: &gtk::ApplicationWindow) {
    let rows = [
        ("F3", "View in editor"),
        ("F4", "Edit in editor; a remote file is uploaded again after each save"),
        ("Ctrl+Y", "Quick view: show the selected text, log or image below the panels"),
        ("Shift+F3", "AI preview: summarize, explain or compare the selected file"),
        ("F5", "Copy to other panel"),
        ("F6", "Move to other panel"),
        ("F2 / Ctrl+Enter", "Rename"),
        ("Shift+F2", "Rename the selected items by a template or regular expression"),
        ("Ctrl+Shift+C", "Compare and synchronize the local and remote folders"),
        ("F7 / Ctrl+Shift+N", "New folder"),
        ("Shift+F4 / Ctrl+Alt+N", "New empty file"),
        ("F8 / Delete", "Delete"),
        ("Ctrl+R", "Refresh"),
        ("Ctrl+H", "Show hidden files"),
        ("Ctrl+1 / Ctrl+2", "Focus local / remote panel"),
        ("Ctrl+L", "Type a path in the active panel"),
        ("Backspace", "Go to parent folder"),
        ("Ctrl+Shift+S", "Site Manager"),
        ("Ctrl+Shift+D", "Disconnect"),
        ("Ctrl+Shift+L", "Right panel: this computer (a second local folder) or a server"),
        ("Ctrl+Shift+T", "Open terminal (SSH shell in the remote panel)"),
        ("Ctrl+K", "Command bar: describe what to do in your own words"),
        ("Ctrl+Shift+F", "Smart search: find files on the server by description"),
        ("Ctrl+Alt+Z", "Undo the last change on the server (deletes go to ~/.stscp-trash; replaced files keep a version)"),
        ("Ctrl+Shift+P", "All commands: find any command by name"),
        ("Ctrl+Shift+V", "Versions of the selected server file: compare and restore"),
        ("Ctrl+Shift+X", "Copy the remote selection to another server"),
        ("Ctrl+Shift+U", "Send the local selection to several servers"),
        ("Ctrl+T / Ctrl+W", "New tab / close tab"),
        ("Ctrl+Page Down / Up", "Next / previous tab"),
        ("Ctrl+N", "New window"),
        ("Ctrl+,", "Settings"),
        ("Ctrl+Q", "Quit"),
    ];
    let text = rows.iter().map(|(keys, what)| format!("{keys}\t{what}")).collect::<Vec<_>>().join("\n");
    dialogs::message(parent, "Keyboard Shortcuts", &text);
}

pub fn show_settings(parent: &impl IsA<gtk::Window>, settings: Rc<Settings>) {
    settings_window::show(parent, settings);
}
