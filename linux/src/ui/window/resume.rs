// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! What a tab does when it connects: the folders used last on the site, and unfinished transfers.

use super::*;
use crate::last_folders::Folders;
use crate::ssh::Direction;

impl CommanderWindow {
    /// The saved site of this server, so its current settings apply.
    fn saved_site(&self, profile: &SiteProfile) -> Option<SiteProfile> {
        self.sites.borrow().sites.iter().find(|s| s.same_server(profile)).cloned()
    }

    /// The remote folder to open instead of the site's initial one.
    pub(super) fn prepare_last_folder(&self, profile: &SiteProfile) {
        let saved = profile.reopen_folders && self.sites.borrow().sites.iter().any(|s| s.id == profile.id);
        let last = if saved { self.last_folders.get(&profile.id) } else { None };
        *self.remote.model.last_folder.borrow_mut() = last.map(|f| (profile.id.clone(), f.remote));
    }

    /// Runs on every change of the remote panel: notices a new connection and remembers folders.
    pub(super) fn follow_connection(self: &Rc<Self>) {
        if !self.remote.model.is_connected() {
            self.remembered_site.take();
            return;
        }
        let token = self.remote.model.connection_token();
        if self.known_connection.replace(token) != token {
            self.just_connected();
        }
        self.remember_folders();
    }

    fn just_connected(self: &Rc<Self>) {
        let Some(profile) = self.remote.model.profile.borrow().clone() else { return };
        self.remembered_site.take();
        if profile.reopen_folders && self.sites.borrow().sites.iter().any(|s| s.id == profile.id) {
            let last = self.last_folders.get(&profile.id).map(|f| PathBuf::from(f.local));
            if let Some(folder) = last.filter(|f| f.is_dir() && *f != self.local.model.current()) {
                self.local.model.navigate(&folder);
            }
            *self.remembered_site.borrow_mut() = Some(profile.id.clone());
        }
        let waiting = self.resume_when_connected.take();
        self.resume_here(&waiting, &profile);
    }

    pub(super) fn remember_folders(&self) {
        let remote = self.remote.model.current_path();
        // "." until the first listing; a folder being opened may turn out to be unreadable.
        if !remote.starts_with('/') || self.remote.model.busy.get() || !self.remote.model.is_connected() {
            return;
        }
        let Some(site) = self.remembered_site.borrow().clone() else { return };
        let folders = Folders { local: self.local.model.current().to_string_lossy().into_owned(), remote };
        let now = Some((site.clone(), folders.clone()));
        if *self.remembered.borrow() != now {
            self.last_folders.set(&site, folders);
            *self.remembered.borrow_mut() = now;
        }
    }

    /// Runs those of `tasks` that belong to the connected server. Returns whether there were any.
    fn resume_here(self: &Rc<Self>, tasks: &[Rc<TransferTask>], profile: &SiteProfile) -> bool {
        let mut any = false;
        for task in tasks.iter().filter(|t| t.can_resume()) {
            let Some(saved) = task.saved().filter(|s| s.site.same_server(profile)) else { continue };
            any = true;
            let (weak, is_move) = (Rc::downgrade(self), saved.spec.is_move);
            let panels = match saved.spec.direction {
                Direction::Upload => PanelReloads { remote: true, left: is_move, right: false },
                Direction::Download => PanelReloads { remote: is_move, left: true, right: false },
            };
            self.queue.resume(task, self.remote.model.session(), move || {
                if let Some(w) = weak.upgrade() {
                    w.reload_after_transfer(panels);
                }
            });
        }
        any
    }

    /// "Resume" in the transfer list: at once on the connected server, otherwise after connecting.
    pub(super) fn resume_transfers(self: &Rc<Self>, tasks: Vec<Rc<TransferTask>>) {
        let connected = if self.remote.model.is_connected() { self.remote.model.profile.borrow().clone() } else { None };
        if connected.as_ref().is_some_and(|profile| self.resume_here(&tasks, profile)) {
            return;
        }
        let Some(site) = tasks.iter().find_map(|t| t.saved()).map(|s| (*s.site).clone()) else { return };
        let site = self.saved_site(&site).unwrap_or(site);
        let Some(current) = connected else {
            *self.resume_when_connected.borrow_mut() = tasks;
            return self.open_site(site);
        };
        let weak = Rc::downgrade(self);
        dialogs::choose(
            &self.window,
            &format!("Connect to {}?", site.name),
            &format!(
                "These transfers belong to {}, and this tab is connected to {}. Connecting closes that connection; its \
                 running transfers stop and can be resumed later. To keep both, open a new tab first.",
                site.name, current.name
            ),
            &[("Cancel", ButtonStyle::Cancel), ("Connect and Resume", ButtonStyle::Suggested)],
            move |choice| {
                if let (Some(w), Some(_)) = (weak.upgrade(), choice) {
                    *w.resume_when_connected.borrow_mut() = tasks.clone();
                    w.open_site(site.clone());
                }
            },
        );
    }
}
