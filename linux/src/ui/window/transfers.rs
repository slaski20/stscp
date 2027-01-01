// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Planning transfers between the panels: candidates, the overwrite question, starting the queue.

use super::*;

/// Panels to reload once a burst of transfer completions has settled.
#[derive(Clone, Copy, Default)]
pub(super) struct PanelReloads {
    pub remote: bool,
    pub left: bool,
    pub right: bool,
}

impl PanelReloads {
    fn any(self) -> bool {
        self.remote || self.left || self.right
    }

    fn merge(self, other: Self) -> Self {
        Self { remote: self.remote || other.remote, left: self.left || other.left, right: self.right || other.right }
    }
}

impl CommanderWindow {
    /// Shared by Copy/Move from the local panel and dropping local rows onto the remote panel.
    pub(super) fn upload_entries(self: &Rc<Self>, entries: Vec<LocalEntry>, is_move: bool) {
        if !self.remote.model.is_connected() || entries.is_empty() {
            return;
        }
        let base = self.remote.model.current_path();
        let candidates = entries
            .into_iter()
            .map(|entry| {
                let local_path = PathBuf::from(&entry.path);
                let name = local_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                UploadCandidate {
                    local_path,
                    is_directory: entry.is_directory,
                    remote_path: remote_path::join(&base, &name),
                    exclude: Vec::new(),
                }
            })
            .collect();
        self.upload_to(candidates, is_move);
    }

    /// Checks which remote targets exist, then proposes the uploads.
    pub(super) fn upload_to(self: &Rc<Self>, candidates: Vec<UploadCandidate>, is_move: bool) {
        if !self.remote.model.is_connected() || candidates.is_empty() {
            return;
        }
        let session = self.remote.model.session();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let probe = session.clone();
            let paths: Vec<String> = candidates.iter().map(|c| c.remote_path.clone()).collect();
            let kinds = blocking(move || probe.item_kinds(&paths)).await;
            let Some(w) = weak.upgrade() else { return };
            if !Arc::ptr_eq(&session, &w.remote.model.session()) {
                return;
            }
            let kinds = match kinds {
                Ok(kinds) => kinds,
                Err(error) => {
                    w.remote_error(error.to_string());
                    return;
                }
            };
            let mut items = Vec::new();
            let mut mismatched = Vec::new();
            for (candidate, kind) in candidates.into_iter().zip(kinds) {
                let name = remote_path::name(&candidate.remote_path);
                let existing = match kind {
                    ItemKind::Missing => None,
                    ItemKind::Directory => Some(true),
                    ItemKind::File => Some(false),
                };
                // A file and a folder with the same name cannot replace each other; scp would nest one inside the other.
                if existing.is_some_and(|is_dir| is_dir != candidate.is_directory) {
                    mismatched.push(name);
                    continue;
                }
                items.push(PlannedTransfer {
                    name,
                    local_path: candidate.local_path,
                    remote_path: candidate.remote_path,
                    is_directory: candidate.is_directory,
                    remote_size: None,
                    exists: existing.is_some(),
                    exclude: candidate.exclude,
                    source: None,
                });
            }
            w.propose(TransferPlan { route: Route::Upload(session), is_move, items, mismatched });
        });
    }

    /// Shared by Copy/Move from the remote panel and dropping remote rows onto the local panel.
    pub(super) fn download_entries(self: &Rc<Self>, entries: Vec<RemoteEntry>, is_move: bool) {
        if !self.remote.model.is_connected() || entries.is_empty() {
            return;
        }
        let folder = self.local.model.current();
        let candidates = entries
            .into_iter()
            .map(|entry| DownloadCandidate {
                local_path: folder.join(remote_path::name(&entry.path)),
                remote_path: entry.path,
                is_directory: entry.is_directory,
                size: entry.size,
                exclude: Vec::new(),
            })
            .collect();
        self.download_to(candidates, is_move);
    }

    /// Checks which local targets exist, then proposes the downloads.
    pub(super) fn download_to(self: &Rc<Self>, candidates: Vec<DownloadCandidate>, is_move: bool) {
        if !self.remote.model.is_connected() || candidates.is_empty() {
            return;
        }
        let mut items = Vec::new();
        let mut mismatched = Vec::new();
        for candidate in candidates {
            let name = remote_path::name(&candidate.remote_path);
            let existing = std::fs::metadata(&candidate.local_path).ok().map(|m| m.is_dir());
            if existing.is_some_and(|is_dir| is_dir != candidate.is_directory) {
                mismatched.push(name);
                continue;
            }
            items.push(PlannedTransfer {
                name,
                local_path: candidate.local_path,
                remote_path: candidate.remote_path,
                is_directory: candidate.is_directory,
                remote_size: candidate.size,
                exists: existing.is_some(),
                exclude: candidate.exclude,
                source: None,
            });
        }
        let session = self.remote.model.session();
        self.propose(TransferPlan { route: Route::Download(session), is_move, items, mismatched });
    }

    /// Starts conflict-free plans immediately; otherwise asks before anything is replaced.
    /// While one question is open, later plans wait their turn.
    pub(super) fn propose(self: &Rc<Self>, plan: TransferPlan) {
        if self.asking_overwrite.get() {
            self.pending_plans.borrow_mut().push_back(plan);
            return;
        }
        if plan.conflicts().is_empty() {
            if !plan.mismatched.is_empty() {
                self.report_skipped(&plan);
            }
            self.start(&plan, false);
            return;
        }
        let conflicts = plan.conflicts();
        let title = match conflicts.as_slice() {
            [one] if one.is_directory => format!("Folder \"{}\" already exists", one.name),
            [one] => format!("\"{}\" already exists", one.name),
            many => format!("{} items already exist", many.len()),
        };
        let message = self.overwrite_message(&plan);
        let mut buttons = vec![("Cancel", ButtonStyle::Cancel)];
        let can_skip = conflicts.len() < plan.items.len();
        if can_skip {
            buttons.push(("Skip Existing", ButtonStyle::Normal));
        }
        buttons.push(("Overwrite", ButtonStyle::Destructive));
        let overwrite_index = buttons.len() - 1;
        // Configuration files about to be replaced on the server can be reviewed first.
        let review: Vec<(PreviewFile, PreviewFile)> = if let Route::Upload(session) = &plan.route {
            conflicts
                .iter()
                .filter(|c| !c.is_directory && crate::ai_preview::is_config_name(&c.name))
                .map(|c| {
                    (
                        PreviewFile::Local(c.local_path.clone()),
                        PreviewFile::Remote { session: session.clone(), path: c.remote_path.clone() },
                    )
                })
                .filter(|(local, server)| !self.preview_excluded(local) && !self.preview_excluded(server))
                .take(4)
                .collect()
        } else {
            Vec::new()
        };
        let review_index = (!review.is_empty() && self.ai_model(Feature::Preview, true).is_ok()).then(|| {
            buttons.insert(buttons.len() - 1, ("Check Changes with AI…", ButtonStyle::Normal));
            buttons.len() - 2
        });
        let overwrite_index = if review_index.is_some() { overwrite_index + 1 } else { overwrite_index };
        let weak = Rc::downgrade(self);
        let plan = Rc::new(plan);
        self.asking_overwrite.set(true);
        dialogs::choose(&self.window, &title, &message, &buttons, move |choice| {
            let Some(w) = weak.upgrade() else { return };
            if choice.is_some() && choice == review_index {
                // Stays "asking" meanwhile, so later plans keep waiting; the question returns after.
                let (settings_parent, settings) = (w.window.clone(), w.settings.clone());
                let weak = Rc::downgrade(&w);
                let again = plan.clone();
                ai_preview::show(
                    &w.window,
                    w.ai_model(Feature::Preview, true),
                    ai_preview::Mode::Review(review.clone()),
                    move || show_settings(&settings_parent, settings.clone()),
                    move || {
                        if let Some(w) = weak.upgrade() {
                            w.asking_overwrite.set(false);
                            w.propose((*again).clone());
                        }
                    },
                );
                return;
            }
            w.asking_overwrite.set(false);
            match choice {
                Some(index) if index == overwrite_index => w.start(&plan, true),
                Some(_) => w.start(&plan, false),
                None => {}
            }
            let next = w.pending_plans.borrow_mut().pop_front();
            if let Some(next) = next {
                w.propose(next);
            }
        });
    }

    pub(super) fn overwrite_message(&self, plan: &TransferPlan) -> String {
        let conflicts = plan.conflicts();
        // Command-bar plans may target any folder, so name the one the conflicts are in.
        let upload = matches!(plan.route, Route::Upload(_));
        let mut folders: Vec<String> = conflicts
            .iter()
            .map(|c| {
                if upload {
                    remote_path::parent(&c.remote_path)
                } else {
                    c.local_path.parent().map(|p| p.display().to_string()).unwrap_or_default()
                }
            })
            .collect();
        folders.sort();
        folders.dedup();
        let folder = if folders.len() == 1 { format!("in {}", folders[0]) } else { "in their destination folders".into() };
        let place = if upload { format!("on the server {folder}") } else { folder };
        let names: Vec<String> = conflicts.iter().map(|c| c.name.clone()).collect();
        let mut lines = vec![format!("Already {place}: {}.", name_list(&names))];
        lines.push("Overwriting replaces existing files and cannot be undone.".into());
        if conflicts.iter().any(|c| c.is_directory) {
            lines.push("Existing folders are merged: files with the same names inside them are replaced.".into());
        }
        let fresh = plan.items.len() - conflicts.len();
        if fresh > 0 {
            lines.push(format!("Skip Existing transfers only the {fresh} new item{}.", if fresh == 1 { "" } else { "s" }));
        }
        if !plan.mismatched.is_empty() {
            lines.push(format!("Always skipped (file/folder type differs): {}.", name_list(&plan.mismatched)));
        }
        if plan.is_move {
            lines.push("Moved sources are removed only after their copy is verified; skipped items stay where they are.".into());
            if matches!(plan.route, Route::Local(_) | Route::Within(_)) {
                lines.push("Moved items go to the Trash after they are copied.".into());
            }
        }
        lines.join("\n\n")
    }

    pub(super) fn start(self: &Rc<Self>, plan: &TransferPlan, including_existing: bool) {
        let session = match &plan.route {
            Route::Local(side) | Route::Within(side) => {
                self.start_local(plan, *side, including_existing);
                return;
            }
            Route::Upload(session) | Route::Download(session) => session.clone(),
        };
        // The user may have reconnected elsewhere while the question was open.
        if !Arc::ptr_eq(&session, &self.remote.model.session()) || !self.remote.model.is_connected() {
            if !plan.items.is_empty() {
                self.remote_error("The connection changed before the transfer started. Nothing was transferred.".into());
            }
            return;
        }
        let compress = self.settings.get().compress_folder_transfers;
        for item in plan.items.iter().filter(|i| including_existing || !i.exists) {
            let weak = Rc::downgrade(self);
            let is_move = plan.is_move;
            match plan.route {
                Route::Local(_) | Route::Within(_) => {}
                Route::Upload(_) => {
                    self.queue.enqueue_upload(
                        session.clone(),
                        item.local_path.clone(),
                        item.remote_path.clone(),
                        item.is_directory,
                        is_move,
                        compress,
                        item.exclude.clone(),
                        move || {
                            if let Some(w) = weak.upgrade() {
                                w.reload_after_transfer(PanelReloads { remote: true, left: is_move, right: false });
                            }
                        },
                    );
                }
                Route::Download(_) => self.queue.enqueue_download(
                    session.clone(),
                    item.remote_path.clone(),
                    item.local_path.clone(),
                    item.remote_size,
                    item.is_directory,
                    is_move,
                    compress,
                    item.exclude.clone(),
                    move || {
                        if let Some(w) = weak.upgrade() {
                            w.reload_after_transfer(PanelReloads { remote: is_move, left: true, right: false });
                        }
                    },
                ),
            }
        }
    }

    /// Local copies between the two panels, or moves within one; the right panel may have gone back to a server
    /// while the question was open.
    pub(super) fn start_local(self: &Rc<Self>, plan: &TransferPlan, side: Side, including_existing: bool) {
        let within = matches!(plan.route, Route::Within(_));
        if self.local_panel(side).is_none() || !(within || self.local_panel(side.other()).is_some()) {
            if !plan.items.is_empty() {
                self.remote_error("The right panel no longer shows this computer. Nothing was copied.".into());
            }
            return;
        }
        for item in plan.items.iter().filter(|i| including_existing || !i.exists) {
            let Some(source) = item.source.clone() else { continue };
            let (weak, is_move) = (Rc::downgrade(self), plan.is_move);
            self.queue.enqueue_local_copy(source, item.local_path.clone(), item.is_directory, is_move, Vec::new(), move || {
                let Some(w) = weak.upgrade() else { return };
                // The panel copied into, and the source panel after a move. After a move within a
                // panel the other one may show the folder the items went to.
                let (right, left) = if within { (true, true) } else if side == Side::Remote { (true, is_move) } else { (is_move, true) };
                w.reload_after_transfer(PanelReloads { remote: false, left, right });
            });
        }
    }

    /// Reloads panels after finished transfers at most a few times a second: a copy of thousands
    /// of files would otherwise list the folders again after every single file.
    pub(super) fn reload_after_transfer(self: &Rc<Self>, panels: PanelReloads) {
        let pending = self.pending_reloads.get();
        self.pending_reloads.set(pending.merge(panels));
        if pending.any() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            let Some(w) = weak.upgrade() else { return };
            let panels = w.pending_reloads.replace(PanelReloads::default());
            w.reload_local(panels.right, panels.left);
            if panels.remote {
                let model = w.remote.model.clone();
                glib::spawn_future_local(async move {
                    model.reload().await;
                });
            }
        });
    }

    /// Reloads the left and/or the right local panel.
    pub(super) fn reload_local(&self, right: bool, left: bool) {
        if left {
            self.local.model.reload();
        }
        if right && self.right_is_local.get() {
            self.right_local.model.reload();
        }
    }

    pub(super) fn report_skipped(&self, plan: &TransferPlan) {
        let message = format!(
            "Skipped {}: the destination already has a file where a folder would go, or a folder where a file would go.",
            name_list(&plan.mismatched)
        );
        match &plan.route {
            Route::Upload(_) => self.remote_error(message),
            Route::Download(_) => self.local_error(message),
            Route::Local(side) | Route::Within(side) => match self.local_panel(*side) {
                Some(panel) => Self::panel_error(&panel, message),
                None => self.local_error(message),
            },
        }
    }
}
