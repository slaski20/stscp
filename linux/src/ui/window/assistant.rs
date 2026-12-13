// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Assistant features started from the window: ⌘K/Ctrl+K, smart search, cleanup, logs, AI preview, plans.

use super::*;

impl CommanderWindow {
    pub(super) fn show_command_bar(self: &Rc<Self>) {
        let session = self.remote.model.session();
        let connected = self.remote.model.is_connected();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // The remote home lets Claude resolve "~"; the panel folder stands in if it is unknown.
            let home = if connected {
                let probe = session.clone();
                blocking(move || probe.remote_home_directory()).await.ok()
            } else {
                None
            };
            let Some(w) = weak.upgrade() else { return };
            if !Arc::ptr_eq(&session, &w.remote.model.session()) {
                return;
            }
            let context = w.agent_context(home);
            let workspace = Arc::new(LiveWorkspace { session: connected.then(|| session.clone()) });
            let settings_parent = w.window.clone();
            let settings = w.settings.clone();
            let weak = Rc::downgrade(&w);
            command_bar::show(
                &w.window,
                w.ai_model(Feature::CommandBar, connected),
                context,
                workspace,
                move || show_settings(&settings_parent, settings.clone()),
                move |items| {
                    if let Some(w) = weak.upgrade() {
                        w.run_plan(items, session.clone());
                    }
                },
            );
        });
    }

    // MARK: - Smart search and AI preview

    pub(super) fn show_smart_search(self: &Rc<Self>) {
        if !self.remote.model.is_connected() {
            dialogs::message(&self.window, "Smart Search", "Connect to a server first: smart search looks for files on the server.");
            return;
        }
        let session = self.remote.model.session();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let probe = session.clone();
            let home = blocking(move || probe.remote_home_directory()).await.ok();
            let Some(w) = weak.upgrade() else { return };
            if !Arc::ptr_eq(&session, &w.remote.model.session()) || !w.remote.model.is_connected() {
                return;
            }
            let folder = w.remote.model.current_path();
            if w.ai_exclusions().excludes(&folder, home.as_deref()) {
                dialogs::message(
                    &w.window,
                    "Smart Search",
                    "This folder is on the AI exclusion list in Settings, so it is not described to the model. \
                     Open another folder first.",
                );
                return;
            }
            let now = glib::DateTime::now_local().ok();
            let context = SearchContext {
                now: now
                    .as_ref()
                    .and_then(|d| d.format("%Y-%m-%d %H:%M (%A, UTC%:z)").ok())
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                now_epoch: now.as_ref().map(|d| d.to_unix()).unwrap_or_default(),
                utc_offset_minutes: now.as_ref().map(|d| (d.utc_offset().as_seconds() / 60) as i32).unwrap_or_default(),
                language: claude::user_language(),
                site: w.remote.model.profile.borrow().as_ref().map(|p| p.subtitle()).unwrap_or_default(),
                home: home.unwrap_or_else(|| folder.clone()),
                folder,
            };
            let (settings_parent, settings) = (w.window.clone(), w.settings.clone());
            let weak = Rc::downgrade(&w);
            smart_search::show(
                &w.window,
                w.ai_model(Feature::SmartSearch, true),
                context,
                move || show_settings(&settings_parent, settings.clone()),
                move |plan, request| {
                    let Some(w) = weak.upgrade() else { return };
                    if !Arc::ptr_eq(&session, &w.remote.model.session()) || !w.remote.model.is_connected() {
                        w.remote_error("The connection changed after the search was prepared. Nothing was searched.".into());
                        return;
                    }
                    w.set_active(Side::Remote);
                    let model = w.remote.model.clone();
                    glib::spawn_future_local(async move {
                        model.run_search(plan.query, format!("“{request}”"), crate::smart_search::RESULT_LIMIT).await;
                    });
                    w.remote.focus_list();
                },
            );
        });
    }

    pub(super) fn search_context(&self, home: String, folder: String) -> SearchContext {
        let now = glib::DateTime::now_local().ok();
        SearchContext {
            now: now
                .as_ref()
                .and_then(|d| d.format("%Y-%m-%d %H:%M (%A, UTC%:z)").ok())
                .map(|s| s.to_string())
                .unwrap_or_default(),
            now_epoch: now.as_ref().map(|d| d.to_unix()).unwrap_or_default(),
            utc_offset_minutes: now.as_ref().map(|d| (d.utc_offset().as_seconds() / 60) as i32).unwrap_or_default(),
            language: claude::user_language(),
            site: self.remote.model.profile.borrow().as_ref().map(|p| p.subtitle()).unwrap_or_default(),
            home,
            folder,
        }
    }

    /// The connected session and the server's home folder, or a message when not connected.
    pub(super) fn with_server(self: &Rc<Self>, title: &'static str, then: impl FnOnce(&Rc<Self>, Arc<SshSession>, String) + 'static) {
        if !self.remote.model.is_connected() {
            dialogs::message(&self.window, title, "Connect to a server first.");
            return;
        }
        let session = self.remote.model.session();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let probe = session.clone();
            let home = blocking(move || probe.remote_home_directory()).await.ok();
            let Some(w) = weak.upgrade() else { return };
            if !Arc::ptr_eq(&session, &w.remote.model.session()) || !w.remote.model.is_connected() {
                return;
            }
            let folder = w.remote.model.current_path();
            then(&w, session, home.unwrap_or(folder));
        });
    }

    /// "What takes space?" and "Duplicates and junk": approved items go to the server trash.
    pub(super) fn show_cleanup(self: &Rc<Self>, mode: crate::cleanup::Mode) {
        let title = match mode {
            crate::cleanup::Mode::Space => "What Takes Space?",
            crate::cleanup::Mode::Duplicates => "Duplicates and Junk",
        };
        self.with_server(title, move |w, session, home| {
            let utc_offset_minutes = w.search_context(String::new(), String::new()).utc_offset_minutes;
            let context = crate::ui::cleanup::CleanupContext {
                folder: w.remote.model.current_path(),
                home: Some(home),
                utc_offset_minutes,
                exclusions: w.ai_exclusions(),
            };
            let weak = Rc::downgrade(w);
            let checked = session.clone();
            crate::ui::cleanup::show(&w.window, mode, w.ai_model(Feature::Cleanup, true), session, context, move |paths, title| {
                let Some(w) = weak.upgrade() else { return };
                if !Arc::ptr_eq(&checked, &w.remote.model.session()) || !w.remote.model.is_connected() {
                    w.remote_error("The connection changed after the scan. Nothing was deleted.".into());
                    return;
                }
                let (model, session) = (w.remote.model.clone(), checked.clone());
                glib::spawn_future_local(async move {
                    let errors = model.trash_paths(&session, paths, title).await;
                    model.reload().await;
                    if !errors.is_empty() {
                        model.set_error(errors.join("\n"));
                    }
                });
            });
        });
    }

    pub(super) fn show_log_window(self: &Rc<Self>) {
        self.with_server("What Happened Then?", |w, session, home| {
            let context = w.search_context(home, w.remote.model.current_path());
            let (settings_parent, settings) = (w.window.clone(), w.settings.clone());
            crate::ui::log_window::show(
                &w.window,
                w.ai_model(Feature::Logs, true),
                context,
                session,
                w.ai_exclusions(),
                move || show_settings(&settings_parent, settings.clone()),
            );
        });
    }

    /// Compare uses the file selected in the other panel, or one with the same name in its folder.
    pub(super) fn show_ai_preview(self: &Rc<Self>) {
        let connected = self.remote.model.is_connected();
        let session = self.remote.model.session();
        // Several selected files: questions about all of them together.
        let active_local = self.active_local();
        let many: Vec<PreviewFile> = match (&active_local, self.active.get()) {
            (Some(panel), _) => panel
                .model
                .selected_items()
                .into_iter()
                .filter(|i| !i.is_directory)
                .map(|i| PreviewFile::Local(i.path))
                .collect(),
            (None, _) if connected => self
                .remote
                .model
                .selected_items()
                .into_iter()
                .filter(|i| !i.is_directory)
                .map(|i| PreviewFile::Remote { session: session.clone(), path: i.path })
                .collect(),
            (None, _) => Vec::new(),
        };
        if many.len() > 1 {
            let (allowed, refused): (Vec<PreviewFile>, Vec<PreviewFile>) =
                many.into_iter().partition(|f| !self.preview_excluded(f));
            if allowed.len() > crate::ai_preview::MAX_FILES {
                dialogs::message(
                    &self.window,
                    "AI Preview",
                    &format!("Select at most {} files to ask about them together.", crate::ai_preview::MAX_FILES),
                );
                return;
            }
            if allowed.len() < 2 {
                dialogs::message(
                    &self.window,
                    "AI Preview",
                    "The selected files are on the AI exclusion list in Settings, so stscp does not send them to the model.",
                );
                return;
            }
            let left_out: Vec<String> = refused.iter().map(PreviewFile::name).collect();
            let (settings_parent, settings) = (self.window.clone(), self.settings.clone());
            let server = allowed.iter().any(|f| matches!(f, PreviewFile::Remote { .. }));
            ai_preview::show(
                &self.window,
                self.ai_model(Feature::Preview, server),
                ai_preview::Mode::Many { files: allowed, left_out },
                move || show_settings(&settings_parent, settings.clone()),
                || {},
            );
            return;
        }
        let single_file = |items: Vec<RemoteFileItem>| -> Option<String> {
            match items.as_slice() {
                [item] if !item.is_directory => Some(item.path.clone()),
                _ => None,
            }
        };
        // The file selected in a local panel, or one with this name in its folder.
        let local_counterpart = |panel: &LocalPanel, name: &str| -> Option<PathBuf> {
            match panel.model.selected_items().as_slice() {
                [only] if !only.is_directory => Some(only.path.clone()),
                _ => Some(panel.model.current().join(name)).filter(|p| p.is_file()),
            }
        };
        let (file, counterpart) = match active_local {
            Some(panel) => {
                let Some(item) = panel.model.selected_items().into_iter().find(|i| !i.is_directory) else {
                    dialogs::message(&self.window, "AI Preview", "Select a file first.");
                    return;
                };
                if let Some(other) = self.local_panel(self.active.get().other()) {
                    let counterpart = local_counterpart(&other, &item.name).map(PreviewFile::Local);
                    (PreviewFile::Local(item.path), counterpart)
                } else {
                    let counterpart = connected
                        .then(|| {
                            single_file(self.remote.model.selected_items()).or_else(|| {
                                self.remote
                                    .model
                                    .items
                                    .borrow()
                                    .iter()
                                    .find(|i| !i.is_directory && i.name == item.name)
                                    .map(|i| i.path.clone())
                            })
                        })
                        .flatten()
                        .map(|path| PreviewFile::Remote { session: session.clone(), path });
                    (PreviewFile::Local(item.path), counterpart)
                }
            }
            None => {
                let selected = self.remote.model.selected_items().into_iter().find(|i| !i.is_directory);
                let Some(item) = selected.filter(|_| connected) else {
                    dialogs::message(&self.window, "AI Preview", "Select a file first.");
                    return;
                };
                let counterpart = local_counterpart(&self.local, &remote_path::name(&item.path));
                (PreviewFile::Remote { session: session.clone(), path: item.path }, counterpart.map(PreviewFile::Local))
            }
        };
        // Excluded files are never read for the model; an excluded counterpart is just not offered.
        if self.preview_excluded(&file) {
            dialogs::message(
                &self.window,
                "AI Preview",
                &format!(
                    "{} is on the AI exclusion list in Settings, so stscp does not send it to the model.",
                    file.name()
                ),
            );
            return;
        }
        let counterpart = counterpart.filter(|c| !self.preview_excluded(c));
        let (settings_parent, settings) = (self.window.clone(), self.settings.clone());
        let server = matches!(file, PreviewFile::Remote { .. }) || matches!(counterpart, Some(PreviewFile::Remote { .. }));
        ai_preview::show(
            &self.window,
            self.ai_model(Feature::Preview, server),
            ai_preview::Mode::Single { file, counterpart },
            move || show_settings(&settings_parent, settings.clone()),
            || {},
        );
    }

    /// Whether a file is on the AI exclusion list (home of its own side).
    pub(super) fn preview_excluded(&self, file: &PreviewFile) -> bool {
        let exclusions = self.ai_exclusions();
        match file {
            PreviewFile::Local(path) => {
                exclusions.excludes(&path.to_string_lossy(), Some(&glib::home_dir().to_string_lossy()))
            }
            PreviewFile::Remote { path, .. } => exclusions.excludes(path, self.remote.model.home.borrow().as_deref()),
        }
    }

    pub(super) fn agent_context(&self, remote_home: Option<String>) -> AgentContext {
        let now = glib::DateTime::now_local()
            .ok()
            .and_then(|d| d.format("%Y-%m-%d %H:%M (%A, UTC%:z)").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let places = [
            ("Desktop", glib::UserDirectory::Desktop),
            ("Documents", glib::UserDirectory::Documents),
            ("Downloads", glib::UserDirectory::Downloads),
            ("Pictures", glib::UserDirectory::Pictures),
            ("Music", glib::UserDirectory::Music),
            ("Videos", glib::UserDirectory::Videos),
        ];
        let local_places = places
            .into_iter()
            .filter_map(|(name, dir)| glib::user_special_dir(dir).map(|p| (name.to_string(), p.to_string_lossy().into_owned())))
            .collect();
        let remote = self.remote.model.is_connected().then(|| {
            let folder = self.remote.model.current_path();
            RemoteContext {
                site: self.remote.model.profile.borrow().as_ref().map(|p| p.subtitle()).unwrap_or_default(),
                home: remote_home.unwrap_or_else(|| folder.clone()),
                folder,
                selection: self.remote.model.selected_items().into_iter().map(|i| i.path).collect(),
            }
        });
        AgentContext {
            now,
            language: claude::user_language(),
            local_home: glib::home_dir().to_string_lossy().into_owned(),
            local_places,
            local_folder: self.local.model.current().to_string_lossy().into_owned(),
            local_selection: self
                .local
                .model
                .selected_items()
                .into_iter()
                .map(|i| i.path.to_string_lossy().into_owned())
                .collect(),
            remote,
            // The command bar knows the left folder and the server; "This Computer" on the right is not described.
            active: match self.active.get() {
                Side::Remote if !self.right_is_local.get() => command_agent::Side::Remote,
                _ => command_agent::Side::Local,
            },
            exclusions: self.ai_exclusions(),
        }
    }

    /// Runs the approved actions: deletions at once, transfers through the queue (and its
    /// overwrite question). Missing destination folders are created first.
    pub(super) fn run_plan(self: &Rc<Self>, items: Vec<PlanItem>, session: Arc<SshSession>) {
        let needs_server = items.iter().any(|i| i.kind != ActionKind::DeleteLocal);
        if needs_server && (!Arc::ptr_eq(&session, &self.remote.model.session()) || !self.remote.model.is_connected()) {
            self.remote_error("The connection changed after the plan was made. Nothing was done.".into());
            return;
        }
        let mut trash_errors = Vec::new();
        let mut trashed = false;
        for item in items.iter().filter(|i| i.kind == ActionKind::DeleteLocal) {
            match trash_with_gio(std::path::Path::new(&item.source)) {
                Ok(()) => trashed = true,
                Err(error) => trash_errors.push(format!("{}: {error}", item.source)),
            }
        }
        if trashed {
            self.local.model.reload();
        }
        if !trash_errors.is_empty() {
            self.local_error(format!("Cannot move to the Trash:\n{}", trash_errors.join("\n")));
        }

        let mut downloads: [Vec<DownloadCandidate>; 2] = [Vec::new(), Vec::new()];
        let mut folder_errors = Vec::new();
        for item in items.iter().filter(|i| i.kind == ActionKind::Download) {
            let (Some(folder), Some(destination)) = (&item.destination_folder, &item.destination) else { continue };
            if let Err(error) = std::fs::create_dir_all(folder) {
                folder_errors.push(format!("{folder}: {error}"));
                continue;
            }
            downloads[item.is_move as usize].push(DownloadCandidate {
                remote_path: item.source.clone(),
                is_directory: item.is_directory,
                size: item.size,
                local_path: PathBuf::from(destination),
                exclude: item.exclude.clone(),
            });
        }
        if !folder_errors.is_empty() {
            self.local_error(format!("Cannot create the destination folder:\n{}", folder_errors.join("\n")));
        }
        for (is_move, candidates) in downloads.into_iter().enumerate() {
            self.download_to(candidates, is_move == 1);
        }

        let remote_deletes: Vec<PlanItem> = items.iter().filter(|i| i.kind == ActionKind::DeleteRemote).cloned().collect();
        let uploads: Vec<PlanItem> = items.into_iter().filter(|i| i.kind == ActionKind::Upload).collect();
        if remote_deletes.is_empty() && uploads.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut errors = Vec::new();
            // Plan deletes go to the server trash as one Undo step.
            if !remote_deletes.is_empty() {
                let Some(w) = weak.upgrade() else { return };
                let model = w.remote.model.clone();
                drop(w);
                let title = match remote_deletes.as_slice() {
                    [one] => format!("Plan: {}", one.title()),
                    _ => format!("Plan: Move {} items to the server trash", remote_deletes.len()),
                };
                let paths = remote_deletes.iter().map(|i| i.source.clone()).collect();
                errors.extend(model.trash_paths(&session, paths, title).await);
            }
            let mut folders: Vec<String> = uploads.iter().filter_map(|i| i.destination_folder.clone()).collect();
            folders.sort();
            folders.dedup();
            let mut failed_folders = Vec::new();
            for folder in folders {
                let (probe, path) = (session.clone(), folder.clone());
                if let Err(error) = blocking(move || probe.make_directory(&path)).await {
                    errors.push(error.to_string());
                    failed_folders.push(folder);
                }
            }
            let Some(w) = weak.upgrade() else { return };
            if !Arc::ptr_eq(&session, &w.remote.model.session()) {
                return;
            }
            if !remote_deletes.is_empty() {
                let model = w.remote.model.clone();
                glib::spawn_future_local(async move {
                    model.reload().await;
                });
            }
            if !errors.is_empty() {
                w.remote_error(errors.join("\n"));
            }
            let mut batches: [Vec<UploadCandidate>; 2] = [Vec::new(), Vec::new()];
            for item in uploads {
                if item.destination_folder.as_ref().is_some_and(|f| failed_folders.contains(f)) {
                    continue;
                }
                let Some(destination) = item.destination else { continue };
                batches[item.is_move as usize].push(UploadCandidate {
                    local_path: PathBuf::from(&item.source),
                    is_directory: item.is_directory,
                    remote_path: destination,
                    exclude: item.exclude,
                });
            }
            for (is_move, candidates) in batches.into_iter().enumerate() {
                w.upload_to(candidates, is_move == 1);
            }
        });
    }

    // MARK: - Quick view
}
