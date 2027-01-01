// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Running subprocesses without a shell (port of `ProcessRunner` in `SSHSession.swift`).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::ExitStatusExt;
use std::cell::RefCell;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub type Env = HashMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl ProcessResult {
    #[cfg(test)]
    pub fn new(exit_code: i32, stdout: &str, stderr: &str) -> Self {
        Self { exit_code, stdout: stdout.into(), stderr: stderr.into() }
    }
}

/// One side of a two-process pipeline (`producer | consumer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineStage {
    pub executable: String,
    pub arguments: Vec<String>,
}

/// An already unlinked file in the temp directory. Output goes to such files instead of pipes:
/// a background `ssh -M` master inherits its launcher's stdout/stderr, so waiting for pipe EOF
/// would hang until the master exits.
fn anonymous_file() -> io::Result<File> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir();
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("stscp-out-{}-{n}", std::process::id()));
        match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
            Ok(file) => {
                std::fs::remove_file(&path)?;
                return Ok(file);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Stops the processes started under it (see `with_cancel`): a cancelled transfer ends its
/// `scp`/`ssh`/`tar` with SIGTERM, and nothing new starts under the token afterwards.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<Mutex<CancelState>>);

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    pids: Vec<u32>,
}

impl CancelToken {
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        for pid in state.pids.drain(..) {
            terminate(pid);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).cancelled
    }

    /// Follows `child` until `forget`; a child started after `cancel` is ended at once.
    fn register(&self, child: &Child) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.cancelled {
            terminate(child.id());
        } else {
            state.pids.push(child.id());
        }
    }

    /// Called before the child is reaped, so its pid can never be reused while still listed.
    fn forget(&self, pid: u32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pids.retain(|p| *p != pid);
    }
}

fn terminate(pid: u32) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: kill(2) has no memory effects; the pid belongs to a child not yet reaped.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<CancelToken>> = const { RefCell::new(None) };
}

/// Runs `work` (on this thread) with `token` attached to every process it starts.
pub fn with_cancel<T>(token: &CancelToken, work: impl FnOnce() -> T) -> T {
    let previous = CURRENT.with(|current| current.replace(Some(token.clone())));
    let result = work();
    CURRENT.with(|current| *current.borrow_mut() = previous);
    result
}

/// Whether the work running on this thread was cancelled (for loops without a process).
pub fn cancelled() -> bool {
    CURRENT.with(|current| current.borrow().as_ref().is_some_and(CancelToken::is_cancelled))
}

fn current_token() -> Option<CancelToken> {
    CURRENT.with(|current| current.borrow().clone())
}

fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Cancelled.")
}

/// Waits for a child that the current token, if any, may end. Waiting on the pid without
/// reaping it first (`WNOWAIT`) lets the token drop it before the pid can be reused.
fn wait_child(child: &mut Child, token: Option<&CancelToken>) -> io::Result<ExitStatus> {
    let Some(token) = token else { return child.wait() };
    token.register(child);
    let pid = child.id();
    // SAFETY: a zeroed siginfo_t is a valid output buffer for waitid(2).
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: waits on our own child; `info` outlives the call.
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    token.forget(pid);
    child.wait()
}

fn read_all(file: &mut File) -> String {
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(0)).is_ok() {
        let _ = file.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn code(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

pub fn run(executable: &str, arguments: &[String], env: &Env) -> io::Result<ProcessResult> {
    let token = current_token();
    if token.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(cancelled_error());
    }
    let mut out = anonymous_file()?;
    let mut err = anonymous_file()?;
    let mut child = Command::new(executable)
        .args(arguments)
        .envs(env)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()?;
    let status = wait_child(&mut child, token.as_ref())?;
    if token.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(cancelled_error());
    }
    Ok(ProcessResult { exit_code: code(status), stdout: read_all(&mut out), stderr: read_all(&mut err) })
}

/// Runs `producer | consumer` without a shell, so no argument is ever re-parsed, and reports
/// both exit statuses (a shell pipeline would hide the producer's failure).
#[cfg(test)]
pub fn run_pipeline(
    producer: &PipelineStage,
    consumer: &PipelineStage,
    env: &Env,
) -> io::Result<(ProcessResult, ProcessResult)> {
    run_pipeline_envs(producer, env, consumer, env)
}

/// Like `run_pipeline`, with an environment per stage: a server-to-server copy runs two ssh
/// clients, and one server's password must never reach the other one.
pub fn run_pipeline_envs(
    producer: &PipelineStage,
    producer_env: &Env,
    consumer: &PipelineStage,
    consumer_env: &Env,
) -> io::Result<(ProcessResult, ProcessResult)> {
    let token = current_token();
    if token.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(cancelled_error());
    }
    let mut first_err = anonymous_file()?;
    let mut second_out = anonymous_file()?;
    let mut second_err = anonymous_file()?;
    let mut second = Command::new(&consumer.executable)
        .args(&consumer.arguments)
        .envs(consumer_env)
        .stdin(Stdio::piped())
        .stdout(second_out.try_clone()?)
        .stderr(second_err.try_clone()?)
        .spawn()?;
    if let Some(token) = &token {
        token.register(&second);
    }
    let link = second.stdin.take().expect("piped stdin");
    // The command is dropped right after spawning, closing this process's copy of the pipe,
    // so the consumer sees EOF when the producer exits (or fails to start).
    let first = {
        let mut command = Command::new(&producer.executable);
        command.args(&producer.arguments).envs(producer_env).stdin(Stdio::null()).stdout(Stdio::from(link));
        {
            let file = first_err.try_clone()?;
            command.stderr(file)
        };
        command.spawn()
    };
    let first_result = match first {
        Ok(mut child) => {
            let status = wait_child(&mut child, token.as_ref())?;
            ProcessResult { exit_code: code(status), stdout: String::new(), stderr: read_all(&mut first_err) }
        }
        Err(error) => {
            // The consumer is already waiting for input: end it instead of leaving it blocked.
            let _ = second.kill();
            ProcessResult { exit_code: 127, stdout: String::new(), stderr: error.to_string() }
        }
    };
    let status = match &token {
        Some(token) => {
            token.forget(second.id());
            // Registered above; `wait_child` registers it again and waits without reaping.
            wait_child(&mut second, Some(token))?
        }
        None => second.wait()?,
    };
    if token.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Err(cancelled_error());
    }
    let second_result = ProcessResult {
        exit_code: code(status),
        stdout: read_all(&mut second_out),
        stderr: read_all(&mut second_err),
    };
    Ok((first_result, second_result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn cancel_ends_a_running_process_and_blocks_new_ones() {
        let token = CancelToken::default();
        let worker = {
            let token = token.clone();
            std::thread::spawn(move || {
                with_cancel(&token, || {
                    let started = Instant::now();
                    let result = run("/bin/sleep", &["30".into()], &Env::new());
                    (result.map_err(|e| e.kind()), started.elapsed(), cancelled())
                })
            })
        };
        std::thread::sleep(Duration::from_millis(200));
        token.cancel();
        let (result, elapsed, seen) = worker.join().unwrap();
        assert_eq!(result.unwrap_err(), io::ErrorKind::Interrupted);
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
        assert!(seen);
        let again = with_cancel(&token, || run("/bin/true", &[], &Env::new()));
        assert_eq!(again.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(!cancelled(), "the token only applies inside with_cancel");
    }

    #[test]
    fn cancel_ends_both_stages_of_a_pipeline() {
        let token = CancelToken::default();
        let worker = {
            let token = token.clone();
            std::thread::spawn(move || {
                with_cancel(&token, || {
                    let sleep = PipelineStage { executable: "/bin/sleep".into(), arguments: vec!["30".into()] };
                    let cat = PipelineStage { executable: "/bin/cat".into(), arguments: Vec::new() };
                    let started = Instant::now();
                    (run_pipeline(&sleep, &cat, &Env::new()).map(|_| ()).map_err(|e| e.kind()), started.elapsed())
                })
            })
        };
        std::thread::sleep(Duration::from_millis(200));
        token.cancel();
        let (result, elapsed) = worker.join().unwrap();
        assert_eq!(result.unwrap_err(), io::ErrorKind::Interrupted);
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }

    #[test]
    fn without_a_token_processes_run_as_before() {
        let result = run("/bin/sh", &["-c".into(), "echo hi; exit 3".into()], &Env::new()).unwrap();
        assert_eq!((result.exit_code, result.stdout.as_str()), (3, "hi\n"));
    }
}
