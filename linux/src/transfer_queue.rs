// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Runs up to `max_concurrent` uploads/downloads at once (port of `TransferQueue.swift`),
//! polling file size on the side to approximate progress, since `scp`/`ssh` expose no
//! machine-readable progress when piped.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::glib;

use crate::activity::TransferRecord;
use crate::background::blocking;
use crate::process::{with_cancel, CancelToken};
use crate::ssh::{Direction, SshSession};
use crate::transfer_store::{SavedTransfer, TransferSpec, TransferStore};

#[derive(Clone, Debug, PartialEq)]
pub enum TransferState {
    Queued,
    Running(Option<f64>),
    Completed,
    Failed(String),
    /// Stopped by the user; a partial copy may remain at the destination, the source is kept.
    Cancelled,
    /// Left unfinished when stscp (or its tab) closed; waits until the user resumes it.
    Interrupted,
}

impl TransferState {
    /// Queued or running.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running(_))
    }

    /// Kept in the saved queue: active, or stopped by something other than the user.
    fn is_unfinished(&self) -> bool {
        self.is_active() || matches!(self, Self::Failed(_) | Self::Interrupted)
    }
}

pub struct TransferTask {
    pub id: u64,
    pub direction: Direction,
    pub name: String,
    /// A move removes the source after the copy has been verified.
    pub is_move: bool,
    /// A copy from the connected server to another one: the target's name.
    pub relay_to: Option<String>,
    /// A copy between two local panels ("This Computer" on the right).
    pub local: bool,
    state: RefCell<TransferState>,
    /// Shown after “Done”, e.g. “SHA-256 ✓” or “old version kept”.
    notes: RefCell<Vec<String>>,
    /// Ends the task's running processes when the user cancels it.
    cancel: CancelToken,
    /// What is needed to run it again; `None` for local copies, copies between servers and edited files.
    saved: RefCell<Option<SavedTransfer>>,
}

impl TransferTask {
    pub fn new(id: u64, direction: Direction, name: &str, is_move: bool) -> Self {
        Self {
            id,
            direction,
            name: name.into(),
            is_move,
            relay_to: None,
            local: false,
            state: RefCell::new(TransferState::Queued),
            notes: RefCell::new(Vec::new()),
            cancel: CancelToken::default(),
            saved: RefCell::new(None),
        }
    }

    pub fn saved(&self) -> Option<SavedTransfer> {
        self.saved.borrow().clone()
    }

    /// Never saved nor resumed: the caller runs it again itself (files edited with F4).
    pub fn set_transient(&self) {
        self.saved.take();
    }

    /// Failed or interrupted, and known well enough to run again.
    pub fn can_resume(&self) -> bool {
        matches!(*self.state.borrow(), TransferState::Failed(_) | TransferState::Interrupted) && self.saved.borrow().is_some()
    }

    /// Stops a queued or running transfer, or gives up an interrupted one; finished ones stay as
    /// they are. Returns whether it did.
    pub fn cancel(&self) -> bool {
        if !self.state().is_active() && self.state() != TransferState::Interrupted {
            return false;
        }
        *self.state.borrow_mut() = TransferState::Cancelled;
        self.cancel.cancel();
        true
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(*self.state.borrow(), TransferState::Cancelled)
    }

    /// `work` with this task's processes ended on cancel; run it on the worker thread.
    fn cancellable<T>(&self, work: impl FnOnce() -> T + Send + 'static) -> impl FnOnce() -> T + Send + 'static {
        let token = self.cancel.clone();
        move || with_cancel(&token, work)
    }

    pub fn notes(&self) -> Vec<String> {
        self.notes.borrow().clone()
    }

    fn add_note(&self, note: impl Into<String>) {
        self.notes.borrow_mut().push(note.into());
    }

    pub fn state(&self) -> TransferState {
        self.state.borrow().clone()
    }

    /// A cancelled transfer stays cancelled, whatever its interrupted steps report afterwards.
    pub fn set_state(&self, state: TransferState) {
        if !self.is_cancelled() {
            *self.state.borrow_mut() = state;
        }
    }

    /// Progress never reopens a finished or failed transfer.
    pub fn update_progress(&self, progress: f64) {
        let mut state = self.state.borrow_mut();
        if matches!(*state, TransferState::Running(_)) {
            *state = TransferState::Running(Some(progress.clamp(0.0, 1.0)));
        }
    }

    fn is_failed(&self) -> bool {
        matches!(*self.state.borrow(), TransferState::Failed(_))
    }
}

/// How many finished transfers the Activity Summary remembers.
pub const HISTORY_LIMIT: usize = 200;

pub type TrashFn = Rc<dyn Fn(&std::path::Path) -> Result<(), String>>;
type Job = Pin<Box<dyn Future<Output = ()>>>;

pub struct TransferQueue {
    tasks: RefCell<Vec<Rc<TransferTask>>>,
    max_concurrent: Cell<usize>,
    pending: RefCell<VecDeque<Job>>,
    running: Cell<usize>,
    next_id: Cell<u64>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    trash: TrashFn,
    /// Finished transfers for the Activity Summary; kept after the list is cleared, in memory only.
    history: RefCell<VecDeque<TransferRecord>>,
    /// Save the old content of a server file before an upload replaces it (Settings).
    keep_versions: Cell<bool>,
    /// Compare SHA-256 sums of both copies after each file transfer (Settings).
    verify: Cell<bool>,
    /// Told about every saved version (session, path, version), so the window can log it for Undo.
    on_overwrite: RefCell<Option<OverwriteFn>>,
    /// Listeners run once per main-loop turn however many changes came in, so thousands of
    /// queued files do not rebuild the transfer list thousands of times.
    notify_pending: Cell<bool>,
    /// Told about every change, to save the unfinished transfers.
    store: RefCell<Option<Rc<TransferStore>>>,
    this: std::rc::Weak<Self>,
}

pub type OverwriteFn = Rc<dyn Fn(&Arc<SshSession>, &str, String)>;

/// What the SHA-256 comparison of a finished file transfer found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checksum {
    Match,
    /// The server has no `sha256sum`, `shasum` or `sha256`.
    Unavailable,
    Mismatch,
}

/// Compares a local file with a server file by SHA-256. Blocking.
pub fn compare_checksums(session: &SshSession, local: &std::path::Path, remote: &str) -> Result<Checksum, String> {
    let Some(remote) = session.sha256(remote).map_err(|e| e.to_string())? else { return Ok(Checksum::Unavailable) };
    let local = crate::sha256::file(local).map_err(|e| format!("Cannot read {}: {e}", local.display()))?;
    Ok(if local == remote { Checksum::Match } else { Checksum::Mismatch })
}

const MISMATCH: &str = "The SHA-256 sums differ: the copy is not identical to the original (the connection may have \
                        corrupted it, or the file changed during the transfer). Transfer it again.";

fn resumed_note(offset: u64) -> String {
    format!("resumed at {}", glib::format_size(offset))
}

pub fn local_file_size(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

/// Moves a local item to the desktop Trash.
pub fn trash_with_gio(path: &std::path::Path) -> Result<(), String> {
    use gtk::gio::prelude::*;
    gtk::gio::File::for_path(path).trash(gtk::gio::Cancellable::NONE).map_err(|e| describe_trash_error(&e))
}

/// Some locations (network shares, removable media without a `.Trash` folder) have no Trash;
/// say so instead of a bare "not supported".
pub fn describe_trash_error(error: &glib::Error) -> String {
    if error.matches(gtk::gio::IOErrorEnum::NotSupported) {
        format!("This location has no Trash ({error}). Delete the item with the file manager instead.")
    } else if error.matches(gtk::gio::IOErrorEnum::PermissionDenied) {
        format!("Permission denied: {error}")
    } else {
        error.to_string()
    }
}

impl TransferQueue {
    pub fn new(max_concurrent: usize, trash: TrashFn) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            tasks: RefCell::new(Vec::new()),
            max_concurrent: Cell::new(max_concurrent),
            pending: RefCell::new(VecDeque::new()),
            running: Cell::new(0),
            next_id: Cell::new(0),
            listeners: RefCell::new(Vec::new()),
            trash,
            history: RefCell::new(VecDeque::new()),
            keep_versions: Cell::new(true),
            verify: Cell::new(true),
            on_overwrite: RefCell::new(None),
            notify_pending: Cell::new(false),
            store: RefCell::new(None),
            this: this.clone(),
        })
    }

    /// Unfinished transfers of this queue are saved in `store` from now on.
    pub fn set_store(&self, store: Rc<TransferStore>) {
        store.watch(self.this.clone());
        *self.store.borrow_mut() = Some(store);
    }

    pub fn set_safety(&self, keep_versions: bool, verify: bool) {
        self.keep_versions.set(keep_versions);
        self.verify.set(verify);
    }

    pub fn set_overwrite_handler(&self, handler: impl Fn(&Arc<SshSession>, &str, String) + 'static) {
        *self.on_overwrite.borrow_mut() = Some(Rc::new(handler));
    }

    /// Runs the SHA-256 comparison; a mismatch fails the task. Returns whether the
    /// copy may be trusted (also when the server cannot compute sums).
    async fn verify_copy(&self, task: &TransferTask, session: &Arc<SshSession>, local: &std::path::Path, remote: &str) -> bool {
        let (session, local, remote) = (session.clone(), local.to_path_buf(), remote.to_string());
        match blocking(task.cancellable(move || compare_checksums(&session, &local, &remote))).await {
            Ok(Checksum::Match) => {
                task.add_note("SHA-256 ✓");
                true
            }
            Ok(Checksum::Unavailable) => {
                task.add_note("not verified: no sha256sum on the server");
                true
            }
            Ok(Checksum::Mismatch) => {
                task.set_state(TransferState::Failed(MISMATCH.into()));
                false
            }
            Err(error) => {
                task.set_state(TransferState::Failed(format!("Copied, but the copy could not be verified: {error}")));
                false
            }
        }
    }

    pub fn tasks(&self) -> Vec<Rc<TransferTask>> {
        self.tasks.borrow().clone()
    }

    pub fn connect_changed(&self, listener: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(listener));
    }

    fn notify(&self) {
        if self.notify_pending.replace(true) {
            return;
        }
        let this = self.this.clone();
        glib::MainContext::ref_thread_default().spawn_local(async move {
            let Some(queue) = this.upgrade() else { return };
            queue.notify_pending.set(false);
            let listeners: Vec<Rc<dyn Fn()>> = queue.listeners.borrow().clone();
            for listener in listeners {
                listener();
            }
            let store = queue.store.borrow().clone();
            if let Some(store) = store {
                store.schedule_save();
            }
        });
    }

    /// Cancels one queued or running transfer.
    pub fn cancel(&self, id: u64) {
        let task = self.tasks.borrow().iter().find(|t| t.id == id).cloned();
        if task.is_some_and(|t| t.cancel()) {
            self.notify();
        }
    }

    /// Cancels every queued and running transfer.
    pub fn cancel_all(&self) {
        let tasks = self.tasks();
        let mut any = false;
        for task in &tasks {
            any |= task.cancel();
        }
        if any {
            self.notify();
        }
    }

    /// Ends a job whose task was cancelled meanwhile; the caller returns when this is true.
    fn stopped(&self, task: &TransferTask) -> bool {
        if task.is_cancelled() {
            self.notify();
            return true;
        }
        false
    }

    pub fn set_max_concurrent(self: &Rc<Self>, value: usize) {
        self.max_concurrent.set(value);
        self.process_next();
    }

    fn add_task(&self, direction: Direction, name: &str, is_move: bool) -> Rc<TransferTask> {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        let task = Rc::new(TransferTask::new(id, direction, name, is_move));
        self.tasks.borrow_mut().push(task.clone());
        self.notify();
        task
    }

    /// Repeats `probe` until `done` is set, feeding its byte count into the task's progress.
    fn poll_progress(
        self: &Rc<Self>,
        task: &Rc<TransferTask>,
        total: u64,
        interval: Duration,
        done: Rc<Cell<bool>>,
        probe: impl Fn() -> Pin<Box<dyn Future<Output = u64>>> + 'static,
    ) {
        let queue = Rc::downgrade(self);
        let task = Rc::downgrade(task);
        glib::spawn_future_local(async move {
            while !done.get() {
                glib::timeout_future(interval).await;
                if done.get() {
                    return;
                }
                let current = probe().await;
                let (Some(queue), Some(task)) = (queue.upgrade(), task.upgrade()) else { return };
                if done.get() || total == 0 {
                    continue;
                }
                task.update_progress(current as f64 / total as f64);
                queue.notify();
            }
        });
    }

    /// With `move_source`, the local item goes to the Trash once the remote copy has the same size.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_upload(
        self: &Rc<Self>,
        session: Arc<SshSession>,
        local_path: PathBuf,
        remote_path: String,
        is_directory: bool,
        move_source: bool,
        compress: bool,
        exclude: Vec<String>,
        completion: impl Fn() + 'static,
    ) -> Rc<TransferTask> {
        let spec = TransferSpec {
            direction: Direction::Upload,
            size: None,
            local: local_path,
            remote: remote_path,
            is_directory,
            is_move: move_source,
            compress,
            exclude,
        };
        self.enqueue_transfer(session, spec, completion)
    }

    /// With `move_source`, the remote item is deleted once the local copy has the same size.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_download(
        self: &Rc<Self>,
        session: Arc<SshSession>,
        remote_path: String,
        local_path: PathBuf,
        remote_size: Option<u64>,
        is_directory: bool,
        move_source: bool,
        compress: bool,
        exclude: Vec<String>,
        completion: impl Fn() + 'static,
    ) {
        let spec = TransferSpec {
            direction: Direction::Download,
            size: remote_size,
            local: local_path,
            remote: remote_path,
            is_directory,
            is_move: move_source,
            compress,
            exclude,
        };
        self.enqueue_transfer(session, spec, completion);
    }

    fn enqueue_transfer(
        self: &Rc<Self>,
        session: Arc<SshSession>,
        spec: TransferSpec,
        completion: impl Fn() + 'static,
    ) -> Rc<TransferTask> {
        let task = self.add_task(spec.direction, &spec.name(), spec.is_move);
        *task.saved.borrow_mut() = session.profile().map(|site| SavedTransfer::new(site, spec.clone()));
        self.run_transfer(task.clone(), session, spec, false, completion);
        task
    }

    /// Lists transfers that an earlier run (or a closed tab) left unfinished; they wait for `resume`.
    pub fn restore(&self, transfers: Vec<SavedTransfer>) {
        for saved in transfers {
            let task = self.add_task(saved.spec.direction, &saved.spec.name(), saved.spec.is_move);
            task.set_state(TransferState::Interrupted);
            *task.saved.borrow_mut() = Some(saved);
        }
    }

    /// Runs a failed or interrupted transfer again over `session`, from where it stopped if the
    /// part already copied is intact (see `ssh::resume`).
    pub fn resume(self: &Rc<Self>, task: &Rc<TransferTask>, session: Arc<SshSession>, completion: impl Fn() + 'static) {
        if !task.can_resume() {
            return;
        }
        let Some(saved) = task.saved() else { return };
        task.set_state(TransferState::Queued);
        task.notes.borrow_mut().clear();
        self.notify();
        self.run_transfer(task.clone(), session, saved.spec, true, completion);
    }

    /// Everything a later run would have to finish.
    pub fn unfinished(&self) -> Vec<SavedTransfer> {
        self.tasks.borrow().iter().filter(|t| t.state().is_unfinished()).filter_map(|t| t.saved()).collect()
    }

    /// The tab closes: stops everything and returns what can be resumed later.
    pub fn suspend(&self) -> Vec<SavedTransfer> {
        let unfinished = self.unfinished();
        for task in self.tasks.take() {
            task.cancel();
        }
        unfinished
    }

    fn fail(&self, task: &TransferTask, message: String, record: &TransferRecord, started: Instant) {
        task.set_state(TransferState::Failed(message));
        self.remember(record.clone(), task, started);
        self.notify();
    }

    fn run_transfer(
        self: &Rc<Self>,
        task: Rc<TransferTask>,
        session: Arc<SshSession>,
        spec: TransferSpec,
        resume: bool,
        completion: impl Fn() + 'static,
    ) {
        match spec.direction {
            Direction::Upload => self.run_upload(task, session, spec, resume, completion),
            Direction::Download => self.run_download(task, session, spec, resume, completion),
        }
    }

    fn run_upload(
        self: &Rc<Self>,
        task: Rc<TransferTask>,
        session: Arc<SshSession>,
        spec: TransferSpec,
        resume: bool,
        completion: impl Fn() + 'static,
    ) {
        let TransferSpec { local: local_path, remote: remote_path, is_directory, is_move, compress, exclude, .. } = spec;
        let total = if is_directory { None } else { local_file_size(&local_path) };
        let queue = self.clone();
        let record = TransferRecord {
            direction: Direction::Upload,
            local: local_path.to_string_lossy().into_owned(),
            remote: remote_path.clone(),
            is_directory,
            bytes: total,
            seconds: 0.0,
            compressed: compress,
            is_move,
            error: None,
        };
        self.enqueue(Box::pin(async move {
            if task.is_cancelled() {
                return;
            }
            task.set_state(TransferState::Running(total.map(|_| 0.0)));
            let started = Instant::now();
            queue.notify();
            let done = Rc::new(Cell::new(false));
            let watch = || {
                let Some(total) = total else { return };
                let (session, remote) = (session.clone(), remote_path.clone());
                queue.poll_progress(&task, total, Duration::from_millis(700), done.clone(), move || {
                    let (session, remote) = (session.clone(), remote.clone());
                    Box::pin(async move { blocking(move || session.file_size(&remote)).await.unwrap_or(0) })
                });
            };
            let mut resumed = None;
            if resume && !is_directory {
                watch();
                let (worker, local, remote) = (session.clone(), record.local.clone(), remote_path.clone());
                let result = blocking(task.cancellable(move || worker.resume_upload(&local, &remote))).await;
                if queue.stopped(&task) {
                    done.set(true);
                    completion();
                    return;
                }
                match result {
                    Ok(offset) => resumed = offset,
                    Err(error) => {
                        done.set(true);
                        queue.fail(&task, error.to_string(), &record, started);
                        return;
                    }
                }
            }
            if let Some(offset) = resumed {
                task.add_note(resumed_note(offset));
            } else {
                // The file about to be replaced is kept as a version, so the overwrite can be undone.
                if !is_directory && queue.keep_versions.get() {
                    let (worker, remote) = (session.clone(), remote_path.clone());
                    match blocking(task.cancellable(move || worker.save_version(&remote))).await {
                        // Recorded even when cancelled meanwhile, so Undo can still restore it.
                        Ok(Some(version)) => {
                            task.add_note("old version kept");
                            let handler = queue.on_overwrite.borrow().clone();
                            if let Some(handler) = handler {
                                handler(&session, &remote_path, version);
                            }
                        }
                        _ if queue.stopped(&task) => {
                            done.set(true);
                            completion();
                            return;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            done.set(true);
                            let message = format!(
                                "{error} Nothing was uploaded. (Settings > Keep versions of replaced server files)"
                            );
                            queue.fail(&task, message, &record, started);
                            return;
                        }
                    }
                }
                if !resume {
                    watch();
                }
                let (worker, local, remote) = (session.clone(), record.local.clone(), remote_path.clone());
                let result = blocking(task.cancellable(move || {
                    worker.upload_excluding(&local, &remote, is_directory, compress, &exclude)
                }))
                .await;
                if queue.stopped(&task) {
                    done.set(true);
                    completion();
                    return;
                }
                if let Err(error) = result {
                    done.set(true);
                    queue.fail(&task, error.to_string(), &record, started);
                    return;
                }
            }
            done.set(true);
            // Everything is there; what is left is comparing it, which takes a while for big files.
            task.update_progress(1.0);
            queue.notify();
            let check = resumed.is_some() || queue.verify.get();
            let trusted = is_directory || !check || queue.verify_copy(&task, &session, &local_path, &remote_path).await;
            if queue.stopped(&task) {
                completion();
                return;
            }
            if !trusted {
                queue.remember(record, &task, started);
                queue.notify();
                completion();
                return;
            }
            if is_move {
                let verified = match total {
                    Some(total) => {
                        let (session, remote) = (session.clone(), remote_path.clone());
                        blocking(move || session.file_size(&remote)).await == Some(total)
                    }
                    None => true,
                };
                let trash = queue.trash.clone();
                let local = local_path.clone();
                remove_source(&task, verified, async move { trash(&local) }).await;
            }
            queue.finish(&task);
            queue.remember(record, &task, started);
            completion();
        }));
    }

    fn run_download(
        self: &Rc<Self>,
        task: Rc<TransferTask>,
        session: Arc<SshSession>,
        spec: TransferSpec,
        resume: bool,
        completion: impl Fn() + 'static,
    ) {
        let TransferSpec { local: local_path, remote: remote_path, is_directory, is_move, compress, exclude, size, .. } = spec;
        let total = if is_directory { None } else { size };
        let queue = self.clone();
        let record = TransferRecord {
            direction: Direction::Download,
            local: local_path.to_string_lossy().into_owned(),
            remote: remote_path.clone(),
            is_directory,
            bytes: total,
            seconds: 0.0,
            compressed: compress,
            is_move,
            error: None,
        };
        self.enqueue(Box::pin(async move {
            if task.is_cancelled() {
                return;
            }
            let started = Instant::now();
            task.set_state(TransferState::Running(total.map(|_| 0.0)));
            queue.notify();
            let done = Rc::new(Cell::new(false));
            if let Some(total) = total {
                let local = local_path.clone();
                queue.poll_progress(&task, total, Duration::from_millis(500), done.clone(), move || {
                    let size = local_file_size(&local).unwrap_or(0);
                    Box::pin(async move { size })
                });
            }
            let mut resumed = None;
            if resume && !is_directory {
                let (worker, local, remote) = (session.clone(), record.local.clone(), remote_path.clone());
                let result = blocking(task.cancellable(move || worker.resume_download(&remote, &local))).await;
                if queue.stopped(&task) {
                    done.set(true);
                    completion();
                    return;
                }
                match result {
                    Ok(offset) => resumed = offset,
                    Err(error) => {
                        done.set(true);
                        queue.fail(&task, error.to_string(), &record, started);
                        return;
                    }
                }
                // Not the beginning of the server file: it may be something the user put there since.
                if resumed.is_none() && local_file_size(&local_path).is_some_and(|size| size > 0) {
                    if let Err(error) = (queue.trash)(&local_path) {
                        done.set(true);
                        let message = format!(
                            "{} differs from the file on the server and could not be moved to the Trash: {error} \
                             Rename or delete it, then resume.",
                            local_path.display()
                        );
                        queue.fail(&task, message, &record, started);
                        return;
                    }
                    task.add_note("started over, earlier copy in the Trash");
                }
            }
            if let Some(offset) = resumed {
                task.add_note(resumed_note(offset));
            } else {
                let (worker, local, remote) = (session.clone(), record.local.clone(), remote_path.clone());
                let result = blocking(task.cancellable(move || {
                    worker.download_excluding(&remote, &local, is_directory, compress, &exclude)
                }))
                .await;
                if queue.stopped(&task) {
                    done.set(true);
                    completion();
                    return;
                }
                if let Err(error) = result {
                    done.set(true);
                    queue.fail(&task, error.to_string(), &record, started);
                    return;
                }
            }
            done.set(true);
            // Everything is there; what is left is comparing it, which takes a while for big files.
            task.update_progress(1.0);
            queue.notify();
            let check = resumed.is_some() || queue.verify.get();
            let trusted = is_directory || !check || queue.verify_copy(&task, &session, &local_path, &remote_path).await;
            if queue.stopped(&task) {
                completion();
                return;
            }
            if !trusted {
                queue.remember(record, &task, started);
                queue.notify();
                completion();
                return;
            }
            if is_move {
                let verified = if is_directory {
                    local_path.is_dir()
                } else {
                    let expected = match total {
                        // A resumed file was compared in full; its size on the server may be newer.
                        Some(total) if resumed.is_none() => Some(total),
                        _ => {
                            let (session, remote) = (session.clone(), remote_path.clone());
                            blocking(move || session.file_size(&remote)).await
                        }
                    };
                    expected.is_some() && local_file_size(&local_path) == expected
                };
                let (session, remote) = (session.clone(), remote_path.clone());
                remove_source(&task, verified, async move {
                    blocking(move || session.remove(&remote, is_directory)).await.map_err(|e| e.to_string())
                })
                .await;
            }
            queue.finish(&task);
            queue.remember(record, &task, started);
            completion();
        }));
    }

    /// Copies `source_path` from the `source` server into `target_folder` on the `target` server
    /// (see `SshSession::relay_to`); files are verified by SHA-256 on both servers when enabled.
    /// `completion` gets the error, if any.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_relay(
        self: &Rc<Self>,
        source: Arc<SshSession>,
        target: Arc<SshSession>,
        target_name: &str,
        source_path: String,
        target_folder: String,
        is_directory: bool,
        compress: bool,
        completion: impl Fn(Option<String>) + 'static,
    ) {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        let mut task = TransferTask::new(id, Direction::Upload, &crate::remote_path::name(&source_path), false);
        task.relay_to = Some(target_name.to_string());
        let task = Rc::new(task);
        self.tasks.borrow_mut().push(task.clone());
        self.notify();
        let queue = self.clone();
        self.enqueue(Box::pin(async move {
            if task.is_cancelled() {
                completion(Some("Cancelled.".into()));
                return;
            }
            task.set_state(TransferState::Running(None));
            queue.notify();
            let result = {
                let (source, target, path, folder) = (source.clone(), target.clone(), source_path.clone(), target_folder.clone());
                blocking(task.cancellable(move || source.relay_to(&target, &path, &folder, compress))).await
            };
            if queue.stopped(&task) {
                completion(Some("Cancelled.".into()));
                return;
            }
            if let Err(error) = result {
                task.set_state(TransferState::Failed(error.to_string()));
                queue.notify();
                completion(Some(error.to_string()));
                return;
            }
            if !is_directory && queue.verify.get() {
                let copy = crate::remote_path::join(&target_folder, &crate::remote_path::name(&source_path));
                let (source, target, path) = (source.clone(), target.clone(), source_path.clone());
                let sums = blocking(task.cancellable(move || {
                    Ok::<_, crate::ssh::SshError>((source.sha256(&path)?, target.sha256(&copy)?))
                }))
                .await;
                match sums {
                    Ok((Some(a), Some(b))) if a == b => task.add_note("SHA-256 ✓"),
                    Ok((Some(_), Some(_))) => task.set_state(TransferState::Failed(MISMATCH.into())),
                    Ok(_) => task.add_note("not verified: no sha256sum on a server"),
                    Err(error) => {
                        task.set_state(TransferState::Failed(format!("Copied, but the copy could not be verified: {error}")))
                    }
                }
            }
            if queue.stopped(&task) {
                completion(Some("Cancelled.".into()));
                return;
            }
            queue.finish(&task);
            completion(match task.state() {
                TransferState::Failed(message) => Some(message),
                _ => None,
            });
        }));
    }

    /// Copies between two local panels (see `local_copy`): folders are merged, existing files
    /// replaced. A move within one file system is a rename; otherwise the source goes to the
    /// Trash once the copy is verified. Local copies are not part of the server activity history.
    pub fn enqueue_local_copy(
        self: &Rc<Self>,
        source: PathBuf,
        destination: PathBuf,
        is_directory: bool,
        move_source: bool,
        exclude: Vec<String>,
        completion: impl Fn() + 'static,
    ) -> Rc<TransferTask> {
        let id = self.next_id.get() + 1;
        self.next_id.set(id);
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut task = TransferTask::new(id, Direction::Download, &name, move_source);
        task.local = true;
        let task = Rc::new(task);
        self.tasks.borrow_mut().push(task.clone());
        self.notify();
        let handle = task.clone();
        let total = if is_directory { None } else { local_file_size(&source) };
        let queue = self.clone();
        self.enqueue(Box::pin(async move {
            if task.is_cancelled() {
                return;
            }
            task.set_state(TransferState::Running(None));
            queue.notify();
            if move_source {
                let (from, to) = (source.clone(), destination.clone());
                if blocking(move || crate::local_copy::rename_if_possible(&from, &to)).await {
                    queue.finish(&task);
                    completion();
                    return;
                }
            }
            let result = {
                let (from, to) = (source.clone(), destination.clone());
                blocking(task.cancellable(move || crate::local_copy::copy(&from, &to, &exclude))).await
            };
            if queue.stopped(&task) {
                completion();
                return;
            }
            if let Err(error) = result {
                task.set_state(TransferState::Failed(error));
                queue.notify();
                completion();
                return;
            }
            if !is_directory && queue.verify.get() {
                let (from, to) = (source.clone(), destination.clone());
                let sums = blocking(task.cancellable(move || {
                    let sum = |path: &std::path::Path| {
                        crate::sha256::file(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))
                    };
                    Ok::<_, String>((sum(&from)?, sum(&to)?))
                }))
                .await;
                if queue.stopped(&task) {
                    completion();
                    return;
                }
                match sums {
                    Ok((a, b)) if a == b => task.add_note("SHA-256 ✓"),
                    Ok(_) => {
                        task.set_state(TransferState::Failed(MISMATCH.into()));
                        queue.notify();
                        completion();
                        return;
                    }
                    Err(error) => {
                        task.set_state(TransferState::Failed(format!("Copied, but the copy could not be verified: {error}")));
                        queue.notify();
                        completion();
                        return;
                    }
                }
            }
            if move_source {
                let verified = if is_directory {
                    destination.is_dir()
                } else {
                    total.is_some() && local_file_size(&destination) == total
                };
                let (trash, from) = (queue.trash.clone(), source.clone());
                remove_source(&task, verified, async move { trash(&from) }).await;
            }
            queue.finish(&task);
            completion();
        }));
        handle
    }

    /// Finished transfers, oldest first (at most `HISTORY_LIMIT`).
    pub fn history(&self) -> Vec<TransferRecord> {
        self.history.borrow().iter().cloned().collect()
    }

    /// Adds a finished transfer to the history with its time and outcome.
    fn remember(&self, mut record: TransferRecord, task: &TransferTask, started: Instant) {
        record.seconds = started.elapsed().as_secs_f64();
        record.error = match task.state() {
            TransferState::Failed(message) => Some(message),
            _ => None,
        };
        let mut history = self.history.borrow_mut();
        history.push_back(record);
        while history.len() > HISTORY_LIMIT {
            history.pop_front();
        }
    }

    fn finish(&self, task: &TransferTask) {
        if !task.is_failed() {
            task.set_state(TransferState::Completed);
        }
        self.notify();
    }

    /// Removes done, failed and cancelled transfers; queued, running and interrupted ones stay. An empty
    /// queue hides the panel.
    pub fn clear_finished(&self) {
        self.tasks.borrow_mut().retain(|t| t.state().is_active() || t.state() == TransferState::Interrupted);
        self.notify();
    }

    fn enqueue(self: &Rc<Self>, job: Job) {
        self.pending.borrow_mut().push_back(job);
        self.process_next();
    }

    fn process_next(self: &Rc<Self>) {
        while self.running.get() < self.max_concurrent.get().max(1) {
            let Some(job) = self.pending.borrow_mut().pop_front() else { return };
            self.running.set(self.running.get() + 1);
            let queue = self.clone();
            glib::spawn_future_local(async move {
                job.await;
                queue.running.set(queue.running.get() - 1);
                queue.process_next();
            });
        }
    }

    #[cfg(test)]
    pub fn push_task_for_test(&self, state: TransferState) {
        let task = self.add_task(Direction::Upload, "file", false);
        task.set_state(state);
    }

    #[cfg(test)]
    pub fn running_count(&self) -> usize {
        self.running.get()
    }
}

/// Never removes a source whose copy could not be confirmed.
async fn remove_source(task: &TransferTask, verified: bool, remove: impl Future<Output = Result<(), String>>) {
    if !verified {
        task.set_state(TransferState::Failed("Copied, but the copy could not be verified. The source was kept.".into()));
        return;
    }
    if let Err(error) = remove.await {
        task.set_state(TransferState::Failed(format!("Copied, but the source could not be removed: {error}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::run_local;
    use crate::process::ProcessResult;
    use crate::ssh::tests::{profile, Stub};
    use crate::ssh::{scp_path, ssh_path};
    use std::sync::Mutex;

    fn no_trash() -> TrashFn {
        Rc::new(|_| Err("trash not available in tests".into()))
    }

    async fn wait_until(condition: impl Fn() -> bool) {
        for _ in 0..500 {
            if condition() {
                return;
            }
            glib::timeout_future(Duration::from_millis(10)).await;
        }
        panic!("condition not reached");
    }

    #[test]
    fn progress_cannot_reopen_terminal_transfers() {
        let task = TransferTask::new(1, Direction::Upload, "file", false);
        task.set_state(TransferState::Running(Some(0.0)));
        task.update_progress(0.5);
        assert_eq!(task.state(), TransferState::Running(Some(0.5)));
        task.set_state(TransferState::Completed);
        task.update_progress(0.9);
        assert_eq!(task.state(), TransferState::Completed);
        task.set_state(TransferState::Failed("failed".into()));
        task.update_progress(1.0);
        assert_eq!(task.state(), TransferState::Failed("failed".into()));
    }

    #[test]
    fn clear_finished_removes_failed_but_keeps_active_transfers() {
        let queue = TransferQueue::new(3, no_trash());
        for state in [
            TransferState::Completed,
            TransferState::Failed("Failure".into()),
            TransferState::Queued,
            TransferState::Running(Some(0.3)),
        ] {
            queue.push_task_for_test(state);
        }
        queue.clear_finished();
        let states: Vec<TransferState> = queue.tasks().iter().map(|t| t.state()).collect();
        assert_eq!(states, [TransferState::Queued, TransferState::Running(Some(0.3))]);
        queue.tasks().iter().for_each(|t| t.set_state(TransferState::Failed("x".into())));
        queue.clear_finished();
        assert!(queue.tasks().is_empty());
    }

    #[test]
    fn queue_runs_up_to_limit_at_once() {
        // Each scp blocks until released, so the number in flight can be observed.
        let gate = Arc::new(Mutex::new(false));
        let in_flight = Arc::new(Mutex::new((0usize, 0usize))); // (current, peak)
        let (g, f) = (gate.clone(), in_flight.clone());
        let stub = Stub::new(move |exe, _| {
            if exe == scp_path() {
                {
                    let mut counts = f.lock().unwrap();
                    counts.0 += 1;
                    counts.1 = counts.1.max(counts.0);
                }
                while !*g.lock().unwrap() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                f.lock().unwrap().0 -= 1;
            }
            ProcessResult::new(0, "", "")
        });
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        run_local(async {
            let queue = TransferQueue::new(2, no_trash());
            queue.set_safety(false, false);
            let finished = Rc::new(Cell::new(0));
            for i in 0..5 {
                let finished = finished.clone();
                queue.enqueue_download(session.clone(), format!("/srv/{i}"), PathBuf::from(format!("/nonexistent/{i}")),
                                       None, false, false, false, Vec::new(), move || finished.set(finished.get() + 1));
            }
            wait_until(|| in_flight.lock().unwrap().0 == 2).await;
            assert_eq!(queue.running_count(), 2);
            *gate.lock().unwrap() = true;
            wait_until(|| finished.get() == 5).await;
            assert_eq!(in_flight.lock().unwrap().1, 2);
            assert!(queue.tasks().iter().all(|t| t.state() == TransferState::Completed));
        });
    }

    #[test]
    fn local_copy_is_verified_and_a_move_trashes_the_source_only_after_the_copy() {
        let root = std::env::temp_dir().join(format!("stscp-queue-local-{}", crate::site::new_id()));
        let (left, right) = (root.join("left"), root.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("a.txt"), "a").unwrap();
        std::fs::write(left.join("b.txt"), "b").unwrap();
        std::fs::write(right.join("b.txt"), "old").unwrap();
        let trashed = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
        let trash: TrashFn = {
            let trashed = trashed.clone();
            Rc::new(move |path| {
                trashed.borrow_mut().push(path.to_path_buf());
                std::fs::remove_file(path).map_err(|e| e.to_string())
            })
        };
        run_local(async {
            let queue = TransferQueue::new(2, trash);
            queue.set_safety(false, true);
            let finished = Rc::new(Cell::new(0));
            let f = finished.clone();
            queue.enqueue_local_copy(left.join("a.txt"), right.join("a.txt"), false, false, Vec::new(), move || f.set(f.get() + 1));
            // The destination exists, so the move cannot be a rename: copy, verify, then trash.
            let f = finished.clone();
            queue.enqueue_local_copy(left.join("b.txt"), right.join("b.txt"), false, true, Vec::new(), move || f.set(f.get() + 1));
            wait_until(|| finished.get() == 2).await;
            let tasks = queue.tasks();
            assert!(tasks.iter().all(|t| t.state() == TransferState::Completed && t.local));
            assert!(tasks.iter().all(|t| t.notes() == vec!["SHA-256 ✓".to_string()]));
            assert!(queue.history().is_empty());
        });
        assert_eq!(std::fs::read_to_string(right.join("a.txt")).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(right.join("b.txt")).unwrap(), "b");
        assert!(left.join("a.txt").exists());
        assert_eq!(*trashed.borrow(), vec![left.join("b.txt")]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_move_onto_the_same_file_under_another_name_keeps_it() {
        let root = std::env::temp_dir().join(format!("stscp-queue-same-{}", crate::site::new_id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.txt"), "only copy").unwrap();
        std::os::unix::fs::symlink(root.join("docs"), root.join("docs-link")).unwrap();
        let trash: TrashFn = Rc::new(|path| std::fs::remove_file(path).map_err(|e| e.to_string()));
        run_local(async {
            let queue = TransferQueue::new(1, trash);
            let done = Rc::new(Cell::new(false));
            let d = done.clone();
            queue.enqueue_local_copy(root.join("docs/a.txt"), root.join("docs-link/a.txt"), false, true, Vec::new(),
                                     move || d.set(true));
            wait_until(|| done.get()).await;
            let state = queue.tasks()[0].state();
            assert!(matches!(state, TransferState::Failed(ref m) if m.contains("already in this folder")), "{state:?}");
        });
        assert_eq!(std::fs::read_to_string(root.join("docs/a.txt")).unwrap(), "only copy");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn move_keeps_source_when_copy_cannot_be_verified() {
        // The download "succeeds" but writes nothing, so sizes differ and the remote file must stay.
        let stub = Stub::new(|_, args| {
            if args.iter().any(|a| a.contains("stat")) {
                return ProcessResult::new(0, "42\n", "");
            }
            ProcessResult::new(0, "", "")
        });
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        run_local(async {
            let queue = TransferQueue::new(3, no_trash());
            queue.set_safety(false, false);
            let done = Rc::new(Cell::new(false));
            let d = done.clone();
            queue.enqueue_download(session.clone(), "/srv/a.bin".into(), PathBuf::from("/nonexistent/a.bin"),
                                   Some(42), false, true, false, Vec::new(), move || d.set(true));
            wait_until(|| done.get()).await;
            let state = queue.tasks()[0].state();
            assert!(matches!(state, TransferState::Failed(ref m) if m.contains("could not be verified")), "{state:?}");
        });
        assert!(!stub.calls().iter().any(|c| c.arguments.contains(&"'/bin/rm'".to_string())));
    }

    #[test]
    fn upload_keeps_the_replaced_version_and_a_checksum_mismatch_fails() {
        let dir = std::env::temp_dir().join(format!("stscp-sum-{}", crate::site::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("app.conf");
        std::fs::write(&local, "new").unwrap();
        // The server keeps a version, then reports a different sum than the local file has.
        let stub = Stub::new(|_, args| {
            let script = args.iter().find(|a| a.contains("vdir()")).cloned().unwrap_or_default();
            if script.contains("save \"$1\" \"$2\"") {
                return ProcessResult::new(0, "/home/u/.stscp-trash/versions/srv/app.conf/v1\n", "");
            }
            if args.iter().any(|a| a.contains("sha256sum")) {
                return ProcessResult::new(0, &format!("{}\n", "0".repeat(64)), "");
            }
            ProcessResult::new(0, "", "")
        });
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        let logged = Rc::new(RefCell::new(Vec::new()));
        run_local(async {
            let queue = TransferQueue::new(3, no_trash());
            let log = logged.clone();
            queue.set_overwrite_handler(move |_, path, version| log.borrow_mut().push((path.to_string(), version)));
            let done = Rc::new(Cell::new(false));
            let d = done.clone();
            queue.enqueue_upload(session.clone(), local.clone(), "/srv/app.conf".into(), false, false, false, Vec::new(),
                                 move || d.set(true));
            wait_until(|| done.get()).await;
            let task = &queue.tasks()[0];
            assert!(matches!(task.state(), TransferState::Failed(ref m) if m.contains("SHA-256")), "{:?}", task.state());
            assert_eq!(task.notes(), ["old version kept"]);
        });
        assert_eq!(*logged.borrow(), [("/srv/app.conf".to_string(), "/home/u/.stscp-trash/versions/srv/app.conf/v1".to_string())]);
        // The version was saved before the upload started.
        let calls = stub.calls();
        let save = calls.iter().position(|c| c.arguments.iter().any(|a| a.contains("vdir()"))).unwrap();
        let upload = calls.iter().position(|c| c.executable == scp_path()).unwrap();
        assert!(save < upload);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn verified_move_deletes_remote_source() {
        let dir = std::env::temp_dir().join(format!("stscp-move-{}", crate::site::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("a.bin");
        let target = local.clone();
        let stub = Stub::new(move |exe, _| {
            if exe == scp_path() {
                std::fs::write(&target, vec![0u8; 42]).unwrap();
            }
            ProcessResult::new(0, "", "")
        });
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        run_local(async {
            let queue = TransferQueue::new(3, no_trash());
            queue.set_safety(false, false);
            let done = Rc::new(Cell::new(false));
            let d = done.clone();
            queue.enqueue_download(session.clone(), "/srv/a.bin".into(), local.clone(), Some(42), false, true, false, Vec::new(),
                                   move || d.set(true));
            wait_until(|| done.get()).await;
            assert_eq!(queue.tasks()[0].state(), TransferState::Completed);
        });
        let removal = stub
            .calls()
            .into_iter()
            .find(|c| c.executable == ssh_path() && c.arguments.contains(&"'/bin/rm'".to_string()))
            .expect("remote source removed");
        assert!(removal.arguments.ends_with(&["'/bin/rm'".into(), "'-f'".into(), "'--'".into(), "'/srv/a.bin'".into()]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancel_all_stops_the_running_transfer_and_skips_the_queued_ones() {
        let dir = std::env::temp_dir().join(format!("stscp-cancel-{}", crate::site::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        // scp runs until its transfer is cancelled, as a real one would be ended by SIGTERM.
        let stub = Stub::new(|exe, _| {
            if exe == scp_path() {
                for _ in 0..500 {
                    if crate::process::cancelled() {
                        return ProcessResult::new(143, "", "Terminated");
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            ProcessResult::new(0, "", "")
        });
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        let finished = Rc::new(Cell::new(0));
        run_local(async {
            let queue = TransferQueue::new(1, no_trash());
            queue.set_safety(false, false);
            for name in ["a.bin", "b.bin", "c.bin"] {
                let f = finished.clone();
                queue.enqueue_download(session.clone(), format!("/srv/{name}"), dir.join(name), Some(42), false, true, false,
                                       Vec::new(), move || f.set(f.get() + 1));
            }
            wait_until(|| matches!(queue.tasks()[0].state(), TransferState::Running(_))).await;
            queue.cancel_all();
            wait_until(|| queue.running_count() == 0).await;
            let states: Vec<TransferState> = queue.tasks().iter().map(|t| t.state()).collect();
            assert_eq!(states, [TransferState::Cancelled, TransferState::Cancelled, TransferState::Cancelled]);
            assert!(queue.history().is_empty());
            queue.clear_finished();
            assert!(queue.tasks().is_empty());
        });
        assert_eq!(finished.get(), 1, "only the started transfer reloads its panels");
        let calls = stub.calls();
        assert_eq!(calls.iter().filter(|c| c.executable == scp_path()).count(), 1);
        // A cancelled move never removes its source.
        assert!(!calls.iter().any(|c| c.arguments.contains(&"'/bin/rm'".to_string())));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelling_one_transfer_leaves_the_others() {
        let stub = Stub::new(|_, _| ProcessResult::new(0, "", ""));
        let session = stub.session();
        session.connect(&profile(), None).unwrap();
        let dir = std::env::temp_dir().join(format!("stscp-cancel1-{}", crate::site::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        run_local(async {
            let queue = TransferQueue::new(1, no_trash());
            queue.set_safety(false, false);
            for name in ["a", "b"] {
                queue.enqueue_download(session.clone(), format!("/srv/{name}"), dir.join(name), None, false, false, false,
                                       Vec::new(), || {});
            }
            let second = queue.tasks()[1].id;
            queue.cancel(second);
            wait_until(|| queue.running_count() == 0 && queue.tasks()[0].state() == TransferState::Completed).await;
            assert_eq!(queue.tasks()[1].state(), TransferState::Cancelled);
            // Finished transfers cannot be cancelled.
            assert!(!queue.tasks()[0].cancel());
            assert_eq!(queue.tasks()[0].state(), TransferState::Completed);
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("stscp-resume-{}", crate::site::new_id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn saved(direction: Direction, local: PathBuf, remote: PathBuf) -> SavedTransfer {
        let spec = TransferSpec {
            direction,
            local,
            remote: remote.to_string_lossy().into_owned(),
            is_directory: false,
            is_move: false,
            compress: false,
            exclude: Vec::new(),
            size: None,
        };
        SavedTransfer::new(profile(), spec)
    }

    async fn resume_and_wait(queue: &Rc<TransferQueue>, session: &Arc<SshSession>) -> Rc<TransferTask> {
        let task = queue.tasks().into_iter().find(|t| t.can_resume()).expect("something to resume");
        queue.resume(&task, session.clone(), || {});
        assert!(!task.can_resume(), "it runs only once");
        wait_until(|| !task.state().is_active()).await;
        task
    }

    #[test]
    fn interrupted_transfers_continue_and_are_always_verified() {
        let dir = Folder::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let session = crate::ssh::tests::copying_server(log.clone());
        let (source, part) = (dir.0.join("source"), dir.0.join("part"));
        let content = vec![7u8; 100_000];
        std::fs::write(&source, &content).unwrap();
        run_local(async {
            for direction in [Direction::Download, Direction::Upload] {
                std::fs::write(&part, &content[..40_000]).unwrap();
                let queue = TransferQueue::new(1, no_trash());
                queue.set_safety(true, false);
                queue.restore(vec![match direction {
                    Direction::Download => saved(direction, part.clone(), source.clone()),
                    Direction::Upload => saved(direction, source.clone(), part.clone()),
                }]);
                assert_eq!(queue.tasks()[0].state(), TransferState::Interrupted);
                queue.clear_finished();
                let task = resume_and_wait(&queue, &session).await;
                assert_eq!(task.state(), TransferState::Completed);
                assert_eq!(task.notes()[1..], ["SHA-256 ✓"]);
                assert!(task.notes()[0].starts_with("resumed at "));
                assert!(std::fs::read(&part).unwrap() == content);
                assert!(queue.unfinished().is_empty());
            }
        });
        assert!(!log.lock().unwrap().iter().any(|e| e == scp_path()), "nothing was copied twice");
    }

    #[test]
    fn a_resumed_download_never_overwrites_another_file() {
        let dir = Folder::new();
        let session = crate::ssh::tests::copying_server(Arc::default());
        let (source, local, trashed) = (dir.0.join("source"), dir.0.join("local"), dir.0.join("trashed"));
        std::fs::write(&source, "from the server").unwrap();
        std::fs::write(&local, "mine").unwrap();
        run_local(async {
            // Without a Trash the file stays and the transfer can be resumed again later.
            let queue = TransferQueue::new(1, no_trash());
            queue.restore(vec![saved(Direction::Download, local.clone(), source.clone())]);
            let task = resume_and_wait(&queue, &session).await;
            assert!(matches!(task.state(), TransferState::Failed(ref m) if m.contains("Trash")), "{:?}", task.state());
            assert!(task.can_resume());
            assert_eq!(std::fs::read_to_string(&local).unwrap(), "mine");

            let target = trashed.clone();
            let queue = TransferQueue::new(1, Rc::new(move |p| std::fs::rename(p, &target).map_err(|e| e.to_string())));
            queue.restore(vec![saved(Direction::Download, local.clone(), source.clone())]);
            let task = resume_and_wait(&queue, &session).await;
            assert_eq!(task.state(), TransferState::Completed);
        });
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "from the server");
        assert_eq!(std::fs::read_to_string(&trashed).unwrap(), "mine");
    }

    #[test]
    fn the_queue_outlives_the_app() {
        let dir = Folder::new();
        let folder = dir.0.join("transfers");
        let session = Stub::new(|exe, _| {
            if exe == scp_path() {
                while !crate::process::cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            ProcessResult::new(0, "", "")
        })
        .session();
        session.connect(&profile(), None).unwrap();
        run_local(async {
            let store = TransferStore::new(Some(folder.clone()));
            let queue = TransferQueue::new(1, no_trash());
            queue.set_store(store.clone());
            for name in ["running", "queued", "edited", "cancelled"] {
                let remote = format!("/srv/{name}");
                queue.enqueue_download(session.clone(), remote, dir.0.join(name), Some(5), false, true, false, vec!["*.o".into()], || {});
            }
            queue.tasks()[2].set_transient();
            queue.cancel(queue.tasks()[3].id);
            wait_until(|| matches!(queue.tasks()[0].state(), TransferState::Running(_))).await;
            let expected = queue.unfinished();
            assert_eq!(expected.len(), 2);
            assert!(store.save());

            // Another stscp running at the same time leaves them alone; after a crash it takes them.
            assert!(TransferStore::new(Some(folder.clone())).claim().is_empty());
            queue.cancel_all();
            wait_until(|| queue.running_count() == 0).await;
            drop((queue, store));
            // Processes other tests are just starting hold a copy of the lock for a moment.
            let mut store = TransferStore::new(Some(folder.clone()));
            for _ in 0..500 {
                if !store.unclaimed_is_empty() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(10)).await;
                store = TransferStore::new(Some(folder.clone()));
            }
            let queue = TransferQueue::new(1, no_trash());
            queue.set_store(store.clone());
            queue.restore(store.claim());
            assert_eq!(queue.unfinished(), expected);
            assert!(expected[0].spec.is_move && expected[0].spec.exclude == ["*.o"]);

            // A closed tab leaves them to the next one, and giving up removes the file.
            store.give_back(queue.suspend());
            queue.restore(store.claim());
            assert_eq!(queue.unfinished(), expected);
            queue.cancel_all();
            assert!(store.save());
            let left = std::fs::read_dir(&folder).unwrap().filter(|e| {
                e.as_ref().unwrap().path().extension().is_some_and(|x| x == "json")
            });
            assert_eq!(left.count(), 0);
        });
    }
}
