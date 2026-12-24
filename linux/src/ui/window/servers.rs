// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! File versions and copies between servers (relay, Send to Servers).

use super::*;

impl CommanderWindow {
    /// The saved versions of the selected server file; Restore goes through the panel model, which logs it for Undo.
    pub(super) fn show_versions(self: &Rc<Self>) {
        if !self.remote.model.is_connected() {
            dialogs::message(&self.window, "Versions", "Connect to a server first: versions are kept on the server.");
            return;
        }
        let Some(item) = self.remote.model.selected_items().into_iter().find(|i| !i.is_directory) else {
            dialogs::message(
                &self.window,
                "Versions",
                "Select a file in the remote panel. stscp keeps its old content every time it replaces the file on the server.",
            );
            return;
        };
        let model = self.remote.model.clone();
        let path = item.path.clone();
        crate::ui::versions::show(&self.window, model.session(), item.path, move |version| {
            let (model, path) = (model.clone(), path.clone());
            glib::spawn_future_local(async move {
                model.restore_version(path, version).await;
            });
        });
    }

    /// Copies the remote selection to another server: one open in another tab, or a saved site.
    pub(super) fn copy_to_server(self: &Rc<Self>) {
        if !self.remote.model.is_connected() {
            dialogs::message(&self.window, "Copy to Another Server", "Connect to the server to copy from first.");
            return;
        }
        let items = self.remote.model.selected_items();
        if items.is_empty() {
            dialogs::message(&self.window, "Copy to Another Server", "Select the files or folders to copy in the remote panel.");
            return;
        }
        let source = self.remote.model.session();
        let source_site = self.remote.model.profile.borrow().clone();
        let mut targets: Vec<crate::ui::relay::Target> = self
            .host
            .borrow()
            .upgrade()
            .map(|host| host.other_connections(self))
            .unwrap_or_default()
            .into_iter()
            .map(|(label, session)| crate::ui::relay::Target::Open { label, session })
            .collect();
        targets.extend(
            self.sites
                .borrow()
                .sites
                .iter()
                .filter(|s| source_site.as_ref().map_or(true, |own| own.id != s.id))
                .cloned()
                .map(crate::ui::relay::Target::Site),
        );
        let names: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
        let from = source_site.map(|s| s.name).unwrap_or_default();
        let folder = self.remote.model.current_path();
        let weak = Rc::downgrade(self);
        crate::ui::relay::show(&self.window, &from, &names, targets, &folder, move |target, password, folder| {
            let Some(w) = weak.upgrade() else { return };
            let items: Vec<(String, bool)> = items.iter().map(|i| (i.path.clone(), i.is_directory)).collect();
            w.start_relay(source.clone(), target, password, folder, items);
        });
    }

    pub(super) fn start_relay(
        self: &Rc<Self>,
        source: Arc<SshSession>,
        target: crate::ui::relay::Target,
        password: Option<String>,
        folder: String,
        items: Vec<(String, bool)>,
    ) {
        use crate::ui::relay::Target;
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // A saved site gets its own connection, closed once the copies are done.
            let (session, name, temporary) = match target {
                Target::Open { label, session } => (Ok(session), label, false),
                Target::Site(site) => {
                    let password = password.or_else(|| crate::multi_server::password_for(&site, ""));
                    let (profile, typed) = (site.clone(), password.clone());
                    let result = blocking(move || crate::multi_server::connect(&profile, typed.as_deref())).await;
                    if let (Ok(_), Some(password)) = (&result, &password) {
                        crate::site::session_passwords::set(&site.id, password);
                    }
                    (result.map(|(session, _)| session), site.name.clone(), true)
                }
            };
            let Some(w) = weak.upgrade() else { return };
            let session = match session {
                Ok(session) => session,
                Err(error) => {
                    w.remote_error(format!("Cannot connect to the target server. {error}"));
                    return;
                }
            };
            let probe = session.clone();
            let names: Vec<String> = items.iter().map(|(p, _)| remote_path::name(p)).collect();
            let checked = blocking(move || {
                let home = probe.remote_home_directory()?;
                let folder = crate::multi_server::resolve_folder(&folder, &home);
                let mut paths = vec![folder.clone()];
                paths.extend(names.iter().map(|n| remote_path::join(&folder, n)));
                let kinds = probe.item_kinds(&paths)?;
                Ok::<_, crate::ssh::SshError>((folder, kinds))
            })
            .await;
            let (folder, kinds) = match checked {
                Ok(result) => result,
                Err(error) => {
                    if temporary {
                        blocking(move || session.disconnect()).await;
                    }
                    w.remote_error(format!("Cannot check the target folder on {name}: {error}"));
                    return;
                }
            };
            if kinds[0] != ItemKind::Directory {
                if temporary {
                    blocking(move || session.disconnect()).await;
                }
                w.remote_error(format!("The folder {folder} does not exist on {name}. Nothing was copied."));
                return;
            }
            let names: Vec<String> = items.iter().map(|(p, _)| remote_path::name(p)).collect();
            let taken = crate::multi_server::taken(&names, &kinds[1..]);
            if temporary {
                w.temp_sessions.borrow_mut().push(session.clone());
            }
            let compress = w.settings.get().compress_folder_transfers;
            let target_label = name.split(" — ").next().unwrap_or(&name).to_string();
            for ((path, is_directory), kind) in items.into_iter().zip(&kinds[1..]) {
                if *kind != ItemKind::Missing {
                    continue;
                }
                w.queue.enqueue_relay(source.clone(), session.clone(), &target_label, path, folder.clone(), is_directory, compress, |_| {});
            }
            if !taken.is_empty() {
                w.remote_error(format!(
                    "Skipped {}: already in {folder} on {name}. Copy to Another Server never replaces items.",
                    name_list(&taken)
                ));
            }
            w.release_idle_sessions();
        });
    }

    /// Sends the local selection to several saved sites after a per-server preview.
    pub(super) fn send_to_servers(self: &Rc<Self>) {
        let source = self.active_local().unwrap_or_else(|| self.local.clone());
        let local: Vec<(PathBuf, bool)> =
            source.model.selected_items().into_iter().map(|i| (i.path.clone(), i.is_directory)).collect();
        if local.is_empty() {
            dialogs::message(&self.window, "Send to Servers", "Select the files or folders to send in the local panel.");
            return;
        }
        let sites = self.sites.borrow().sites.clone();
        let folder = if self.remote.model.is_connected() { self.remote.model.current_path() } else { "~".to_string() };
        let weak = Rc::downgrade(self);
        crate::ui::send_many::show(&self.window, local, sites, &folder, move |servers| {
            let Some(w) = weak.upgrade() else {
                let sessions: Vec<Arc<SshSession>> = servers.into_iter().map(|s| s.session).collect();
                std::thread::spawn(move || sessions.iter().for_each(|s| s.disconnect()));
                return;
            };
            let compress = w.settings.get().compress_folder_transfers;
            for server in servers {
                w.temp_sessions.borrow_mut().push(server.session.clone());
                for (local, planned) in server.items.into_iter().filter(|(_, p)| p.sends()) {
                    let weak = Rc::downgrade(&w);
                    let session = server.session.clone();
                    w.queue.enqueue_upload(session, local, planned.remote_path, planned.is_directory, false, compress, Vec::new(), move || {
                        if let Some(w) = weak.upgrade() {
                            w.schedule_reload(false, true);
                        }
                    });
                }
            }
            w.release_idle_sessions();
        });
    }

    // MARK: - Command bar
}
