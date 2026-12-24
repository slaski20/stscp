// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Keeps the unfinished uploads and downloads of every tab on disk (port of `TransferStore.swift`),
//! so they can be resumed after stscp closes or crashes. Each running stscp writes its own file in
//! `~/.config/stscp/transfers/` and holds a lock next to it; a new one takes over the files whose
//! lock is free. No passwords: a site keeps its settings only.

use std::cell::{Cell, RefCell};
use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::site::{config_dir, new_id, write_private_atomic, SiteProfile};
use crate::ssh::Direction;
use crate::transfer_queue::TransferQueue;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSpec {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub is_directory: bool,
    pub is_move: bool,
    pub compress: bool,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Size of a file to download, for the progress bar.
    #[serde(default)]
    pub size: Option<u64>,
}

impl TransferSpec {
    pub fn name(&self) -> String {
        self.local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTransfer {
    pub id: String,
    pub site: Rc<SiteProfile>,
    pub spec: TransferSpec,
}

impl SavedTransfer {
    pub fn new(site: SiteProfile, spec: TransferSpec) -> Self {
        Self { id: new_id(), site: Rc::new(site), spec }
    }
}

/// In the file the transfers are grouped by site, so a long queue does not repeat it.
#[derive(Serialize, Deserialize)]
struct SiteTransfers {
    site: SiteProfile,
    transfers: Vec<StoredTransfer>,
}

#[derive(Serialize, Deserialize)]
struct StoredTransfer {
    id: String,
    #[serde(flatten)]
    spec: TransferSpec,
}

fn encode(transfers: &[SavedTransfer]) -> Option<Vec<u8>> {
    let mut groups: Vec<SiteTransfers> = Vec::new();
    // JSON cannot hold a file name that is not UTF-8.
    for saved in transfers.iter().filter(|t| t.spec.local.to_str().is_some()) {
        let stored = StoredTransfer { id: saved.id.clone(), spec: saved.spec.clone() };
        match groups.iter_mut().find(|g| g.site == *saved.site) {
            Some(group) => group.transfers.push(stored),
            None => groups.push(SiteTransfers { site: (*saved.site).clone(), transfers: vec![stored] }),
        }
    }
    serde_json::to_vec_pretty(&groups).ok()
}

fn decode(data: &[u8]) -> Option<Vec<SavedTransfer>> {
    let groups: Vec<SiteTransfers> = serde_json::from_slice(data).ok()?;
    Some(
        groups
            .into_iter()
            .flat_map(|group| {
                let site = Rc::new(group.site);
                group.transfers.into_iter().map(move |t| SavedTransfer { id: t.id, site: site.clone(), spec: t.spec })
            })
            .collect(),
    )
}

/// The lock file, locked until the returned handle (or the process) goes away; `None` when
/// another stscp holds it.
fn lock(path: &Path) -> Option<fs::File> {
    let file = fs::File::options().create(true).truncate(false).write(true).open(path).ok()?;
    // SAFETY: flock(2) on a descriptor owned by `file`.
    (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(file)
}

pub struct TransferStore {
    path: PathBuf,
    _lock: Option<fs::File>,
    queues: RefCell<Vec<Weak<TransferQueue>>>,
    /// Transfers no tab shows: from an earlier run or a closed tab.
    unclaimed: RefCell<Vec<SavedTransfer>>,
    /// Ids in the file, to skip writing the same again.
    written: RefCell<Vec<String>>,
    save_pending: Cell<bool>,
}

impl TransferStore {
    pub fn new(folder: Option<PathBuf>) -> Rc<Self> {
        let folder = folder.unwrap_or_else(|| config_dir().join("transfers"));
        let _ = fs::create_dir_all(&folder);
        let own = folder.join(new_id());
        let store = Self {
            path: own.with_extension("json"),
            _lock: lock(&own.with_extension("lock")),
            queues: RefCell::new(Vec::new()),
            unclaimed: RefCell::new(Vec::new()),
            written: RefCell::new(Vec::new()),
            save_pending: Cell::new(false),
        };
        store.take_over(&folder);
        Rc::new(store)
    }

    /// Moves the transfers of stscp processes that are gone into this one's file.
    fn take_over(&self, folder: &Path) {
        let Ok(entries) = fs::read_dir(folder) else { return };
        let mut files: Vec<(Option<std::time::SystemTime>, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|e| (e.metadata().and_then(|m| m.modified()).ok(), e.path()))
            .collect();
        files.sort();
        let mut taken = Vec::new();
        for (modified, path) in files {
            let lock_path = path.with_extension("lock");
            match path.extension().and_then(|e| e.to_str()) {
                Some("json") => {
                    let Some(held) = lock(&lock_path) else { continue };
                    match fs::read(&path).ok().and_then(|data| decode(&data)) {
                        Some(transfers) => self.unclaimed.borrow_mut().extend(transfers),
                        None => {
                            let _ = fs::copy(&path, path.with_extension("corrupt"));
                        }
                    }
                    taken.push((path, lock_path, held));
                }
                // Left by a run that finished everything; a fresh one may be about to be locked.
                Some("lock") if !path.with_extension("json").exists() => {
                    let old = modified.and_then(|m| m.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60));
                    if old && lock(&path).is_some() {
                        let _ = fs::remove_file(&path);
                    }
                }
                _ => {}
            }
        }
        // The old files go only after their content is safe in the new one.
        if self.save() {
            for (path, lock_path, _held) in taken {
                let _ = fs::remove_file(path);
                let _ = fs::remove_file(lock_path);
            }
        }
    }

    pub fn watch(&self, queue: Weak<TransferQueue>) {
        self.queues.borrow_mut().push(queue);
    }

    /// The transfers nobody shows yet; the caller lists them.
    pub fn claim(&self) -> Vec<SavedTransfer> {
        self.unclaimed.take()
    }

    #[cfg(test)]
    pub fn unclaimed_is_empty(&self) -> bool {
        self.unclaimed.borrow().is_empty()
    }

    /// Keeps the transfers of a closing tab for the next one.
    pub fn give_back(&self, transfers: Vec<SavedTransfer>) {
        self.unclaimed.borrow_mut().extend(transfers);
        self.save();
    }

    /// Saves soon; many changes in a row become one write.
    pub fn schedule_save(self: &Rc<Self>) {
        if self.save_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_secs(1)).await;
            if let Some(store) = weak.upgrade() {
                store.save_pending.set(false);
                store.save();
            }
        });
    }

    /// Returns whether the file holds the current state.
    pub fn save(&self) -> bool {
        self.queues.borrow_mut().retain(|q| q.strong_count() > 0);
        let mut transfers = self.unclaimed.borrow().clone();
        for queue in self.queues.borrow().iter().filter_map(Weak::upgrade) {
            transfers.extend(queue.unfinished());
        }
        let ids: Vec<String> = transfers.iter().map(|t| t.id.clone()).collect();
        if *self.written.borrow() == ids {
            return true;
        }
        let saved = if transfers.is_empty() {
            fs::remove_file(&self.path).is_ok()
        } else {
            encode(&transfers).is_some_and(|data| write_private_atomic(&self.path, &data).is_ok())
        };
        if saved {
            *self.written.borrow_mut() = ids;
        }
        saved
    }
}
