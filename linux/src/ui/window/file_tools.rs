// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! File tools: Quick View, Compare & Sync, batch rename, edit with upload on save, permissions, rename, new, delete.

use super::*;

impl CommanderWindow {
    /// Shows the active panel's first selected item in the quick view (when it is open).
    pub(super) fn update_quick_view(&self) {
        if !self.quick_view.widget.is_visible() {
            return;
        }
        let (target, stamp) = match self.panel(self.active.get()) {
            PanelKind::Local(panel) => match panel.model.selected_items().into_iter().next() {
                Some(item) => (
                    Target::Local { path: item.path.clone(), is_directory: item.is_directory },
                    format!("{:?}{:?}", item.size, item.modified),
                ),
                None => (Target::Nothing, String::new()),
            },
            PanelKind::Server => match self.remote.model.selected_items().into_iter().next() {
                Some(item) if self.remote.model.is_connected() => (
                    Target::Remote {
                        session: self.remote.model.session(),
                        path: item.path.clone(),
                        is_directory: item.is_directory,
                        size: item.size,
                    },
                    format!("{:?}{}", item.size, item.modified_raw),
                ),
                _ => (Target::Nothing, String::new()),
            },
        };
        self.quick_view.show(target, &stamp);
    }

    // MARK: - Compare & Sync

    pub(super) fn show_compare_folders(self: &Rc<Self>) {
        let target = if self.right_is_local.get() {
            let (left, right) = (self.local.model.current(), self.right_local.model.current());
            // One folder inside the other: the inner one would show up as an extra item of the outer one.
            if crate::local_copy::contains(&left, &right) || crate::local_copy::contains(&right, &left) {
                dialogs::message(
                    &self.window,
                    "Compare & Sync",
                    "These folders are the same, or one is inside the other, so they cannot be synchronized. \
                     Open two separate folders.",
                );
                return;
            }
            SyncTarget::Local(right)
        } else if self.remote.model.is_connected() {
            SyncTarget::Server(self.remote.model.session(), self.remote.model.current_path())
        } else {
            dialogs::message(&self.window, "Compare & Sync", "Connect to a site first: the local folder is compared with the remote one.");
            return;
        };
        let weak = Rc::downgrade(self);
        sync_window::show(
            &self.window,
            self.local.model.current(),
            target,
            move |run| {
                if let Some(w) = weak.upgrade() {
                    w.run_sync(run);
                }
            },
        );
    }

    /// Runs an approved synchronization: local deletes to the Trash, remote deletes to the server
    /// trash (one Undo step), transfers through the queue.
    pub(super) fn run_sync(self: &Rc<Self>, run: SyncRun) {
        let (session, remote_root) = match run.target.clone() {
            SyncTarget::Local(right) => {
                self.run_local_sync(run, right);
                return;
            }
            SyncTarget::Server(session, path) => (session, path),
        };
        let model = self.remote.model.clone();
        if !Arc::ptr_eq(&session, &model.session()) || !model.is_connected() {
            self.remote_error("The connection changed before the synchronization started. Nothing was changed.".into());
            return;
        }
        let plan = run.plan;
        let mut local_errors = Vec::new();
        for relative in &plan.delete_local {
            let path = run.local_root.join(relative);
            if let Err(error) = trash_with_gio(&path) {
                local_errors.push(format!("{}: {error}", path.display()));
            }
        }
        if !plan.delete_local.is_empty() {
            self.local.model.reload();
        }
        if !local_errors.is_empty() {
            self.local_error(format!("Cannot move to the Trash:\n{}", local_errors.join("\n")));
        }
        let compress = self.settings.get().compress_folder_transfers;
        let exclude_for = |is_directory: bool| if is_directory { run.exclude.clone() } else { Vec::new() };
        for transfer in &plan.uploads {
            let weak = Rc::downgrade(self);
            self.queue.enqueue_upload(
                session.clone(),
                run.local_root.join(&transfer.path),
                remote_path::join(&remote_root, &transfer.path),
                transfer.is_directory,
                false,
                compress,
                exclude_for(transfer.is_directory),
                move || {
                    if let Some(w) = weak.upgrade() {
                        w.schedule_reload(false, true);
                    }
                },
            );
        }
        for transfer in &plan.downloads {
            let weak = Rc::downgrade(self);
            self.queue.enqueue_download(
                session.clone(),
                remote_path::join(&remote_root, &transfer.path),
                run.local_root.join(&transfer.path),
                (!transfer.is_directory).then_some(transfer.size),
                transfer.is_directory,
                false,
                compress,
                exclude_for(transfer.is_directory),
                move || {
                    if let Some(w) = weak.upgrade() {
                        w.schedule_reload(true, false);
                    }
                },
            );
        }
        if plan.delete_remote.is_empty() {
            return;
        }
        let paths: Vec<String> = plan.delete_remote.iter().map(|p| remote_path::join(&remote_root, p)).collect();
        let title = match paths.as_slice() {
            [one] => format!("Sync: delete {}", remote_path::name(one)),
            _ => format!("Sync: delete {} items", paths.len()),
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let errors = model.trash_paths(&session, paths, title).await;
            if !Arc::ptr_eq(&session, &model.session()) {
                return;
            }
            model.reload().await;
            if let (Some(w), false) = (weak.upgrade(), errors.is_empty()) {
                w.remote_error(errors.join("\n"));
            }
        });
    }

    /// Compare & Sync of two local folders: "uploads" copy left → right, "downloads" right → left,
    /// deletes go to the Trash.
    pub(super) fn run_local_sync(self: &Rc<Self>, run: SyncRun, right: PathBuf) {
        let plan = run.plan;
        let mut errors = Vec::new();
        for (root, relatives) in [(&run.local_root, &plan.delete_local), (&right, &plan.delete_remote)] {
            for relative in relatives {
                let path = root.join(relative);
                if let Err(error) = trash_with_gio(&path) {
                    errors.push(format!("{}: {error}", path.display()));
                }
            }
        }
        if !plan.delete_local.is_empty() || !plan.delete_remote.is_empty() {
            self.local.model.reload();
            self.right_local.model.reload();
        }
        if !errors.is_empty() {
            self.local_error(format!("Cannot move to the Trash:\n{}", errors.join("\n")));
        }
        for (transfers, from, to, right_side) in
            [(&plan.uploads, &run.local_root, &right, true), (&plan.downloads, &right, &run.local_root, false)]
        {
            for transfer in transfers {
                let weak = Rc::downgrade(self);
                self.queue.enqueue_local_copy(
                    from.join(&transfer.path),
                    to.join(&transfer.path),
                    transfer.is_directory,
                    false,
                    if transfer.is_directory { run.exclude.clone() } else { Vec::new() },
                    move || {
                        if let Some(w) = weak.upgrade() {
                            w.schedule_reload(!right_side, right_side);
                        }
                    },
                );
            }
        }
    }

    /// Reloads the panels once finished transfers pause, instead of once per file. `remote` is
    /// the right panel, whether it shows a server or this computer.
    pub(super) fn schedule_reload(self: &Rc<Self>, local: bool, remote: bool) {
        let (pending_local, pending_remote) = self.pending_reload.get();
        self.pending_reload.set((pending_local || local, pending_remote || remote));
        let generation = self.reload_generation.get() + 1;
        self.reload_generation.set(generation);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            let Some(w) = weak.upgrade() else { return };
            if w.reload_generation.get() != generation {
                return;
            }
            let (local, remote) = w.pending_reload.replace((false, false));
            if local {
                w.local.model.reload();
            }
            if remote {
                w.right_local.model.reload();
                let model = w.remote.model.clone();
                glib::spawn_future_local(async move {
                    model.reload().await;
                });
            }
        });
    }

    // MARK: - Batch rename

    pub(super) fn show_batch_rename(self: &Rc<Self>) {
        let side = self.active.get();
        let is_local = self.active_local().is_some();
        let (paths, taken, place) = match self.panel(side) {
            PanelKind::Local(panel) => {
                let selected = panel.model.selected_items();
                let folder = panel.model.current();
                let chosen: std::collections::HashSet<String> = selected.iter().map(|i| i.name.clone()).collect();
                let names = std::fs::read_dir(&folder)
                    .map(|entries| {
                        entries
                            .filter_map(|e| e.ok())
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .filter(|n| !chosen.contains(n))
                            .collect()
                    })
                    .unwrap_or_default();
                let paths: Vec<String> = selected.iter().map(|i| i.path.to_string_lossy().into_owned()).collect();
                let key = paths.first().map(|p| remote_path::parent(p)).unwrap_or_default();
                (paths, std::collections::HashMap::from([(key, names)]), "on this computer")
            }
            PanelKind::Server => {
                if !self.remote.model.is_connected() {
                    return;
                }
                let selected = self.remote.model.selected_items();
                let paths: Vec<String> = selected.iter().map(|i| i.path.clone()).collect();
                // Search results come from many folders; the server refuses taken names anyway.
                let mut taken = std::collections::HashMap::new();
                if !self.remote.model.is_showing_search() {
                    let chosen: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
                    let names = self
                        .remote
                        .model
                        .items
                        .borrow()
                        .iter()
                        .filter(|i| !chosen.contains(i.path.as_str()))
                        .map(|i| i.name.clone())
                        .collect();
                    taken.insert(self.remote.model.current_path(), names);
                }
                (paths, taken, "on the server")
            }
        };
        if paths.is_empty() {
            dialogs::message(&self.window, "Rename Items", "Select the items to rename first.");
            return;
        }
        let weak = Rc::downgrade(self);
        // Only names go to the assistant, and none of the excluded items.
        let exclusions = self.ai_exclusions();
        let home = if is_local {
            Some(glib::home_dir().to_string_lossy().into_owned())
        } else {
            self.remote.model.home.borrow().clone()
        };
        let assistant = rename_window::Assistant {
            model: self.ai_model(Feature::SuggestNames, !is_local),
            excluded: Box::new(move |path| exclusions.excludes(path, home.as_deref())),
        };
        rename_window::show(&self.window, place, paths, taken, assistant, move |rows| {
            let Some(w) = weak.upgrade() else { return };
            match w.panel(side) {
                PanelKind::Local(panel) => {
                    let tag = crate::site::new_id().replace('-', "")[..8].to_lowercase();
                    let outcome = batch_rename::execute(&rows, &tag, batch_rename::rename_local);
                    panel.model.reload();
                    if !outcome.errors.is_empty() {
                        Self::panel_error(&panel, format!("Some items were not renamed:\n{}", outcome.errors.join("\n")));
                    }
                }
                PanelKind::Server => {
                    let model = w.remote.model.clone();
                    glib::spawn_future_local(async move { model.rename_batch(rows).await });
                }
            }
        });
    }

    // MARK: - Edit with upload on save

    /// F4: local files open in the editor as they are; a remote file is downloaded, opened, and
    /// uploaded again whenever the editor saves it.
    pub(super) fn edit_selected_file(self: &Rc<Self>) {
        if self.active_local().is_some() {
            self.view_selected_file();
            return;
        }
        let Some(item) = self.remote.model.selected_items().into_iter().find(|i| !i.is_directory) else { return };
        if !self.remote.model.is_connected() {
            return;
        }
        let prefs = self.settings.get();
        let session = self.remote.model.session();
        let open = self
            .edits
            .borrow()
            .iter()
            .find(|e| {
                let e = e.borrow();
                !e.stopped && Arc::ptr_eq(&e.session, &session) && e.file.remote_path == item.path
            })
            .map(|e| e.borrow().file.local.clone());
        if let Some(local) = open {
            if let Err(error) = launchers::open_in_editor(&prefs, &local) {
                self.remote_error(format!("Cannot open {}: {error}", item.name));
            }
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (worker, path) = (session.clone(), item.path.clone());
            let copy = blocking(move || {
                let copy = worker.download_edit_copy(&path)?;
                Ok::<_, crate::ssh::SshError>((copy, worker.file_stamp(&path)))
            })
            .await;
            let Some(w) = weak.upgrade() else { return };
            let (local, stamp) = match copy {
                Ok(copy) => copy,
                Err(error) => {
                    w.remote_error(format!("Cannot edit {}: {error}", item.name));
                    return;
                }
            };
            let file = EditedFile::new(&item.path, local.clone(), stamp);
            if let Err(error) = launchers::open_in_editor(&prefs, &local) {
                file.remove_copy();
                w.remote_error(format!("Cannot open {}: {error}", item.name));
                return;
            }
            w.edits.borrow_mut().push(Rc::new(RefCell::new(RemoteEditSession {
                file,
                session,
                upload: None,
                busy: false,
                stopped: false,
            })));
            w.ensure_edit_polling();
        });
    }

    pub(super) fn ensure_edit_polling(self: &Rc<Self>) {
        if self.edit_polling.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            let Some(w) = weak.upgrade() else { return glib::ControlFlow::Break };
            w.poll_edits();
            if w.edits.borrow().iter().all(|e| e.borrow().stopped) {
                w.edit_polling.set(false);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    /// Looks for saved changes in the edited copies and follows their uploads.
    pub(super) fn poll_edits(self: &Rc<Self>) {
        let current = self.remote.model.session();
        let connected = self.remote.model.is_connected();
        let edits: Vec<Rc<RefCell<RemoteEditSession>>> = self.edits.borrow().clone();
        for edit in edits {
            let mut state = edit.borrow_mut();
            if state.stopped {
                continue;
            }
            // Another connection may point at another server: stop uploading there.
            if !connected || !Arc::ptr_eq(&state.session, &current) {
                state.stopped = true;
                continue;
            }
            if let Some((task, hash)) = state.upload.clone() {
                match task.state() {
                    TransferState::Completed => {
                        state.upload = None;
                        state.busy = true;
                        let (session, path, edit) = (state.session.clone(), state.file.remote_path.clone(), edit.clone());
                        glib::spawn_future_local(async move {
                            let stamp = blocking(move || session.file_stamp(&path)).await;
                            let mut state = edit.borrow_mut();
                            state.file.mark_synced(hash, stamp);
                            state.busy = false;
                        });
                    }
                    // The next save tries again; the transfer list shows why it failed.
                    TransferState::Failed(_) | TransferState::Cancelled => state.upload = None,
                    _ => {}
                }
                continue;
            }
            if state.busy {
                continue;
            }
            let Some(hash) = state.file.saved_changes() else { continue };
            state.busy = true;
            drop(state);
            self.upload_edit(edit, hash);
        }
    }

    /// Uploads a saved copy, after asking when the server file changed since stscp last saw it.
    pub(super) fn upload_edit(self: &Rc<Self>, edit: Rc<RefCell<RemoteEditSession>>, hash: u64) {
        let (session, path) = {
            let state = edit.borrow();
            (state.session.clone(), state.file.remote_path.clone())
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let probe = (session.clone(), path.clone());
            let now = blocking(move || probe.0.file_stamp(&probe.1)).await;
            let Some(w) = weak.upgrade() else { return };
            if !edit.borrow().file.changed_on_server(now) {
                w.start_edit_upload(&edit, hash);
                return;
            }
            let name = remote_path::name(&path);
            let weak = Rc::downgrade(&w);
            dialogs::choose(
                &w.window,
                &format!("“{name}” changed on the server"),
                &format!(
                    "{path} was changed on the server after stscp downloaded it for editing (or last uploaded your \
                     changes). Uploading your version replaces it, and that cannot be undone."
                ),
                &[("Not Now", ButtonStyle::Cancel), ("Stop Editing", ButtonStyle::Normal), ("Upload My Version", ButtonStyle::Destructive)],
                move |choice| {
                    let Some(w) = weak.upgrade() else { return };
                    match choice {
                        Some(2) => w.start_edit_upload(&edit, hash),
                        Some(1) => {
                            let mut state = edit.borrow_mut();
                            state.stopped = true;
                            state.busy = false;
                        }
                        // The next save asks again.
                        _ => edit.borrow_mut().busy = false,
                    }
                },
            );
        });
    }

    pub(super) fn start_edit_upload(self: &Rc<Self>, edit: &Rc<RefCell<RemoteEditSession>>, hash: u64) {
        let (session, local, remote) = {
            let state = edit.borrow();
            (state.session.clone(), state.file.local.clone(), state.file.remote_path.clone())
        };
        if !Arc::ptr_eq(&session, &self.remote.model.session()) {
            edit.borrow_mut().busy = false;
            return;
        }
        let weak = Rc::downgrade(self);
        let task = self.queue.enqueue_upload(session, local, remote, false, false, false, Vec::new(), move || {
            if let Some(w) = weak.upgrade() {
                w.schedule_reload(false, true);
            }
        });
        // The next save uploads again, and the edited copy goes away with the tab.
        task.set_transient();
        let mut state = edit.borrow_mut();
        state.upload = Some((task, hash));
        state.busy = false;
    }

    pub(super) fn open_terminal_for_active_panel(self: &Rc<Self>) {
        let prefs = self.settings.get();
        match self.panel(self.active.get()) {
            PanelKind::Local(panel) => {
                if let Err(error) = launchers::open_terminal_in(&prefs, &panel.model.current()) {
                    Self::panel_error(&panel, format!("Cannot open a terminal: {error}"));
                }
            }
            PanelKind::Server => {
                if !self.remote.model.is_connected() {
                    self.remote_error("Connect to a site before opening a remote terminal.".into());
                    return;
                }
                let result = self
                    .remote
                    .model
                    .session()
                    .interactive_shell_arguments(&self.remote.model.current_path())
                    .map_err(|e| e.to_string())
                    .and_then(|args| launchers::run_in_terminal(&prefs, crate::ssh::ssh_path(), &args));
                if let Err(error) = result {
                    self.remote_error(format!("Cannot open remote terminal: {error}"));
                }
            }
        }
    }

    pub(super) fn view_selected_file(self: &Rc<Self>) {
        let prefs = self.settings.get();
        match self.panel(self.active.get()) {
            PanelKind::Local(panel) => {
                let Some(item) = panel.model.selected_items().into_iter().find(|i| !i.is_directory) else { return };
                if let Err(error) = launchers::open_in_editor(&prefs, &item.path) {
                    Self::panel_error(&panel, format!("Cannot open {}: {error}", item.name));
                }
            }
            PanelKind::Server => {
                let Some(item) = self.remote.model.selected_items().into_iter().find(|i| !i.is_directory) else { return };
                if !self.remote.model.is_connected() {
                    return;
                }
                let session = self.remote.model.session();
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let path = item.path.clone();
                    let copy = blocking(move || session.download_preview_copy(&path)).await;
                    let Some(w) = weak.upgrade() else { return };
                    let result = copy.map_err(|e| e.to_string()).and_then(|c| launchers::open_in_editor(&prefs, &c));
                    if let Err(error) = result {
                        w.remote_error(format!("Cannot view {}: {error}", item.name));
                    }
                });
            }
        }
    }

    /// Opens the Permissions dialog for the active panel's selection (symbolic links are left out).
    pub(super) fn show_permissions(self: &Rc<Self>) {
        let side = self.active.get();
        let is_local = self.active_local().is_some();
        let (targets, skipped) = match self.panel(side) {
            PanelKind::Local(panel) => panel.model.permission_targets(),
            PanelKind::Server => {
                if !self.remote.model.is_connected() {
                    return;
                }
                self.remote.model.permission_targets()
            }
        };
        let Some(first) = targets.first() else {
            let message = if skipped > 0 {
                "Symbolic links have no permissions of their own; change them on the target instead."
            } else {
                "Select the items whose permissions to change first."
            };
            dialogs::message(&self.window, "Permissions", message);
            return;
        };
        let names: Vec<String> = targets.iter().map(|t| remote_path::name(&t.path)).collect();
        let mut message = crate::permissions::message(&names, skipped);
        if !is_local {
            message.push_str(" You can undo this with Undo (Ctrl+Alt+Z).");
        }
        let initial = first.mode;
        let weak = Rc::downgrade(self);
        permissions_dialog::show(&self.window, &message, initial, move |mode| {
            let Some(w) = weak.upgrade() else { return };
            match w.panel(side) {
                PanelKind::Local(panel) => panel.model.change_permissions(&targets, mode),
                PanelKind::Server => {
                    let (model, targets) = (w.remote.model.clone(), targets.clone());
                    glib::spawn_future_local(async move { model.change_permissions(targets, mode).await });
                }
            }
        });
    }

    pub(super) fn rename_active_selection(self: &Rc<Self>) {
        let name = match self.panel(self.active.get()) {
            PanelKind::Local(panel) => panel.model.selected_items().into_iter().next().map(|i| i.name),
            // Search results show a path below the searched folder; only the last part is renamed.
            PanelKind::Server => self.remote.model.selected_items().into_iter().next().map(|i| remote_path::name(&i.path)),
        };
        let Some(name) = name else { return };
        let side = self.active.get();
        let weak = Rc::downgrade(self);
        dialogs::text_input(&self.window, "Rename", &format!("Enter a new name for {name}."), &name, "Rename",
            move |text| {
                let Some(w) = weak.upgrade() else { return };
                match w.panel(side) {
                    PanelKind::Local(panel) => panel.model.rename_selected(&text),
                    PanelKind::Server => {
                        let model = w.remote.model.clone();
                        glib::spawn_future_local(async move { model.rename_selected(&text).await });
                    }
                }
            });
    }

    pub(super) fn new_folder_in_active_panel(self: &Rc<Self>) {
        let side = self.active.get();
        let location = match self.panel(side) {
            PanelKind::Local(panel) => panel.model.current().to_string_lossy().into_owned(),
            PanelKind::Server => {
                if !self.remote.model.is_connected() {
                    return;
                }
                self.remote.model.current_path()
            }
        };
        let weak = Rc::downgrade(self);
        dialogs::text_input(&self.window, "New Folder", &format!("Create a folder in {location}."), "New Folder",
            "Create", move |text| {
                let Some(w) = weak.upgrade() else { return };
                match w.panel(side) {
                    PanelKind::Local(panel) => panel.model.create_folder(&text),
                    PanelKind::Server => {
                        let model = w.remote.model.clone();
                        glib::spawn_future_local(async move { model.create_folder(&text).await });
                    }
                }
            });
    }

    pub(super) fn new_file_in_active_panel(self: &Rc<Self>) {
        let side = self.active.get();
        let location = match self.panel(side) {
            PanelKind::Local(panel) => panel.model.current().to_string_lossy().into_owned(),
            PanelKind::Server => {
                if !self.remote.model.is_connected() {
                    return;
                }
                self.remote.model.current_path()
            }
        };
        let weak = Rc::downgrade(self);
        dialogs::text_input(&self.window, "New File", &format!("Create an empty file in {location}."), "New File.txt",
            "Create", move |text| {
                let Some(w) = weak.upgrade() else { return };
                match w.panel(side) {
                    PanelKind::Local(panel) => panel.model.create_file(&text),
                    PanelKind::Server => {
                        let model = w.remote.model.clone();
                        glib::spawn_future_local(async move { model.create_file(&text).await });
                    }
                }
            });
    }

    pub(super) fn confirm_delete(self: &Rc<Self>) {
        let side = self.active.get();
        let is_local = self.active_local().is_some();
        let names: Vec<String> = match self.panel(side) {
            PanelKind::Local(panel) => panel.model.selected_items().into_iter().map(|i| i.name).collect(),
            PanelKind::Server => self.remote.model.selected_items().into_iter().map(|i| i.name).collect(),
        };
        if names.is_empty() {
            return;
        }
        let message = match (is_local, names.as_slice()) {
            (true, [one]) => format!("Move {one} to Trash?"),
            (true, _) => format!("Move {} selected items to Trash?", names.len()),
            (false, _) => {
                let paths: Vec<String> = self.remote.model.selected_items().into_iter().map(|i| i.path).collect();
                journal::delete_message(&names, self.remote.model.home.borrow().as_deref(), &paths)
            }
        };
        let weak = Rc::downgrade(self);
        dialogs::choose(&self.window, "Delete selected items?", &message,
            &[("Cancel", ButtonStyle::Cancel), ("Delete", ButtonStyle::Destructive)], move |choice| {
                let (Some(w), Some(_)) = (weak.upgrade(), choice) else { return };
                match w.panel(side) {
                    PanelKind::Local(panel) => panel.model.delete_selected(),
                    PanelKind::Server => {
                        let model = w.remote.model.clone();
                        glib::spawn_future_local(async move { model.delete_selected().await });
                    }
                }
            });
    }
}
