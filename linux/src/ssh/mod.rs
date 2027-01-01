// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Talks SFTP by shelling out to the system OpenSSH client (ssh/scp), reusing a single
//! authenticated connection via ControlMaster (port of `SSHSession.swift`).
//!
//! Every method blocks; the UI runs them on worker threads (see `background::blocking`).
//! Connection state sits behind a mutex and each command takes a snapshot of it.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::process::{self, Env, PipelineStage, ProcessResult};
use crate::remote_path;
use crate::site::{new_id, AuthMethod, SiteProfile};

mod find;
mod host_keys;
mod resume;
mod transfers;
mod trash;
#[cfg(test)]
pub mod tests;

pub use find::{FindKind, FindQuery};
pub use host_keys::{trust_host_key, PendingHostKey};
pub use trash::{RestoreOutcome, TrashOutcome, TRASH_FOLDER};
use host_keys::{classify_probe, KeyProbe, CHANGED_KEY_MESSAGE, UNVERIFIED_KEY_MESSAGE};
#[cfg(test)]
use host_keys::{known_hosts_from_config, parse_fingerprints};
use trash::trash_batch_name;

fn tool(name: &str) -> String {
    let default = format!("/usr/bin/{name}");
    if Path::new(&default).exists() {
        return default;
    }
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths).map(|dir| dir.join(name)).find(|candidate| candidate.exists())
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(default)
}

pub fn ssh_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| tool("ssh"))
}

pub fn scp_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| tool("scp"))
}

pub fn tar_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| tool("tar"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshError {
    ConnectionFailed(String),
    CommandFailed(String),
    NotConnected,
    /// A newer connect or disconnect superseded this connection attempt.
    Cancelled,
    /// The server's key is not in `known_hosts` yet; nothing was sent to it.
    HostKeyUnknown(PendingHostKey),
    /// The server's key differs from the one in `known_hosts`.
    HostKeyChanged(String),
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshError::ConnectionFailed(message) => write!(f, "Connection failed: {message}"),
            SshError::CommandFailed(message) => f.write_str(message),
            SshError::NotConnected => f.write_str("Not connected to a remote site."),
            SshError::Cancelled => f.write_str("The connection attempt was cancelled."),
            SshError::HostKeyUnknown(pending) => write!(
                f,
                "The host key of {} is not known yet ({}). Connect to it once from the Site Manager to check and \
                 trust the key.",
                pending.site,
                pending.fingerprints.join(", ")
            ),
            SshError::HostKeyChanged(message) => write!(f, "Connection refused: {message}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<io::Error> for SshError {
    fn from(error: io::Error) -> Self {
        SshError::CommandFailed(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, SshError>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_directory: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_raw: String,
    pub permissions: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Missing,
    File,
    Directory,
}

/// The reason `change_modes` gives for an item that no longer exists.
pub const ITEM_GONE: &str = "The item no longer exists.";

/// The reason `rename_many` gives for a name that is taken.
pub const NAME_TAKEN: &str = "An item with the new name already exists.";

/// Pairs of `from to`. Prints `o` (renamed), `e` (the new name is taken by another item), `m`
/// (the item is gone) or `f` (failed) per pair. `-ef` lets a case-only rename through on
/// case-insensitive disks, where the "existing" target is the item itself.
const RENAME_SCRIPT: &str = r#"while [ $# -gt 1 ]; do
  s=$1; d=$2; shift 2
  if { [ -e "$d" ] || [ -L "$d" ]; } && ! { [ ! -L "$d" ] && [ "$s" -ef "$d" ]; }; then echo e
  elif [ ! -e "$s" ] && [ ! -L "$s" ]; then echo m
  elif mv -- "$s" "$d"; then echo o
  else echo f; fi
done
exit 0"#;

/// `$1` is the folder, the rest a `find` prune expression. Prints `<type> <size> <mtime> <path>`
/// records separated by NUL bytes, paths relative to the folder; `d` marks folders.
const TREE_SCRIPT: &str = r#"cd -- "$1" || exit 2; shift
if find . -maxdepth 0 -printf '' >/dev/null 2>&1; then
  find . -mindepth 1 "$@" \( -type f -o -type d \) -printf '%y %s %T@ %P\0' 2>/dev/null
else
  find . -mindepth 1 "$@" \( -type f -o -type d \) -exec stat -f '%Sp %z %m %N' {} + 2>/dev/null | tr '\n' '\0'
fi
exit 0"#;

/// A file or folder found by `list_tree`, its path relative to the listed folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: String,
    pub is_directory: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: i64,
}

/// Reads `list_tree` output: GNU (`d 4096 1700000000.5 dir/file`) and BSD
/// (`drwxr-xr-x 4096 1700000000 ./dir/file`) records alike.
pub fn parse_tree(output: &str, limit: usize) -> (Vec<TreeEntry>, bool) {
    let mut entries = Vec::new();
    for record in output.split('\0') {
        let mut parts = record.splitn(4, ' ');
        let (Some(kind), Some(size), Some(time), Some(path)) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let path = path.strip_prefix("./").unwrap_or(path);
        let (Ok(size), Some(modified)) = (size.parse(), time.split('.').next().and_then(|t| t.parse().ok())) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        if entries.len() == limit {
            return (entries, true);
        }
        entries.push(TreeEntry { path: path.to_string(), is_directory: kind.starts_with('d'), size, modified });
    }
    (entries, false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

pub fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Per-user private directory: `$XDG_RUNTIME_DIR` (mode 0700) when usable, else the temp dir.
pub fn runtime_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        let usable = fs::metadata(&dir).map(|m| m.is_dir() && !m.permissions().readonly()).unwrap_or(false);
        if usable {
            return dir;
        }
    }
    std::env::temp_dir()
}

/// Writes a new owner-only executable file; fails rather than replacing an existing one.
pub fn write_private_script(path: &Path, contents: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(path)?;
    file.write_all(contents.as_bytes())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

pub const PASSWORD_ENV_KEY: &str = "STSCP_SSH_PASSWORD";

static HELPER: OnceLock<Option<PathBuf>> = OnceLock::new();

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

extern "C" fn remove_askpass_helper() {
    if let Some(path) = HELPER.get().and_then(|p| p.as_deref()) {
        let _ = fs::remove_file(path);
    }
}

/// Written once per launch into the per-user runtime directory with owner-only permissions.
/// It contains no secret, and is removed when the process exits normally.
pub fn askpass_helper_path() -> Option<&'static Path> {
    HELPER
        .get_or_init(|| {
            let path = runtime_dir().join(format!("stscp-askpass-{}.sh", new_id()));
            let script = format!("#!/bin/sh\nprintf '%s\\n' \"${PASSWORD_ENV_KEY}\"\n");
            let created = write_private_script(&path, &script).ok().map(|_| path);
            if created.is_some() {
                // SAFETY: registers a plain function with libc; it only reads a OnceLock.
                unsafe { atexit(remove_askpass_helper) };
            }
            created
        })
        .as_deref()
}

/// ssh asks the `SSH_ASKPASS` program for the password; the helper only echoes an environment
/// variable, so the password never touches disk or the argument list (visible to every user
/// via `ps`). `/proc/<pid>/environ` is readable only by this user.
pub fn auth_environment(password: Option<&str>) -> Result<Env> {
    let Some(password) = password else { return Ok(Env::new()) };
    let helper = askpass_helper_path()
        .ok_or_else(|| SshError::ConnectionFailed("Cannot prepare password authentication helper.".into()))?;
    Ok(Env::from([
        ("SSH_ASKPASS".to_string(), helper.to_string_lossy().into_owned()),
        ("SSH_ASKPASS_REQUIRE".to_string(), "force".to_string()),
        (PASSWORD_ENV_KEY.to_string(), password.to_string()),
    ]))
}

// MARK: - `ls -lan` parsing

fn take_while(s: &str, pred: impl Fn(char) -> bool) -> (&str, &str) {
    let end = s.find(|c: char| !pred(c)).unwrap_or(s.len());
    (&s[..end], &s[end..])
}

/// Requires at least one whitespace character, then skips the rest.
fn skip_space(s: &str) -> Option<&str> {
    let (space, rest) = take_while(s, char::is_whitespace);
    (!space.is_empty()).then_some(rest)
}

fn field(s: &str) -> Option<(&str, &str)> {
    let (value, rest) = take_while(s, |c| !c.is_whitespace());
    (!value.is_empty()).then_some((value, rest))
}

fn digits(s: &str, min: usize, max: usize) -> Option<(&str, &str)> {
    let (value, rest) = take_while(s, |c| c.is_ascii_digit());
    (value.len() >= min && value.len() <= max).then_some((value, rest))
}

/// Matches the macOS build's pattern:
/// `^([-dlbcps])([-rwxsStT]{9})[.+@]?\s+(\d+)\s+(\S+)\s+(\S+)\s+(\d+)\s+(\w{3}\s+\d{1,2}\s+(?:\d{1,2}:\d{2}|\d{4}))\s+(.*)$`
fn parse_line(line: &str) -> Option<RemoteEntry> {
    let mut chars = line.chars();
    let type_char = chars.next().filter(|c| "-dlbcps".contains(*c))?;
    let perms: String = line[1..].chars().take(9).collect();
    if perms.chars().count() != 9 || !perms.chars().all(|c| "-rwxsStT".contains(c)) {
        return None;
    }
    let mut rest = &line[1 + perms.len()..];
    if let Some(stripped) = rest.strip_prefix(['.', '+', '@']) {
        rest = stripped;
    }
    let rest = skip_space(rest)?;
    let (_links, rest) = digits(rest, 1, usize::MAX)?;
    let (_owner, rest) = field(skip_space(rest)?)?;
    let (_group, rest) = field(skip_space(rest)?)?;
    let (size, rest) = digits(skip_space(rest)?, 1, usize::MAX)?;
    let rest = skip_space(rest)?;
    let date_start = rest;
    let (month, rest) = take_while(rest, |c| c.is_alphanumeric() || c == '_');
    if month.chars().count() != 3 {
        return None;
    }
    let (_day, rest) = digits(skip_space(rest)?, 1, 2)?;
    let rest = skip_space(rest)?;
    let (first, after_first) = digits(rest, 1, 4)?;
    let rest = if let Some(minutes_part) = after_first.strip_prefix(':') {
        if first.len() > 2 {
            return None;
        }
        let (_minutes, rest) = digits(minutes_part, 2, 2)?;
        rest
    } else if first.len() == 4 {
        after_first
    } else {
        return None;
    };
    let modified_raw = date_start[..date_start.len() - rest.len()].to_string();
    let mut name = skip_space(rest)?.to_string();
    let is_symlink = type_char == 'l';
    if is_symlink {
        if let Some(index) = name.find(" -> ") {
            name.truncate(index);
        }
    }
    if name == "." || name == ".." || name.is_empty() {
        return None;
    }
    Some(RemoteEntry {
        name,
        is_directory: type_char == 'd',
        is_symlink,
        size: size.parse().unwrap_or(0),
        modified_raw,
        permissions: format!("{type_char}{perms}"),
    })
}

pub fn parse_listing(output: &str) -> Vec<RemoteEntry> {
    output.split('\n').filter(|line| !line.starts_with("total ")).filter_map(parse_line).collect()
}

/// `scp -X` (SFTP request tuning) needs OpenSSH 9.0; Ubuntu 22.04 ships 8.9.
pub fn scp_supports_sftp_options() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let Ok(result) = process::run(ssh_path(), &["-V".to_string()], &Env::new()) else { return false };
        let text = format!("{}{}", result.stderr, result.stdout);
        let Some(version) = text.split("OpenSSH_").nth(1) else { return false };
        let mut parts = version.split(|c: char| !c.is_ascii_digit());
        let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        (major, minor) >= (9, 0)
    })
}

/// scp speaks SFTP and by default keeps only 64 × 32 KiB requests in flight, which caps
/// throughput at about 2 MiB per round trip; more and larger requests keep the link busy.
/// The buffer must stay below the 256 KiB SFTP message limit together with the write header:
/// `buffer=262144` makes every file above 256 KiB fail as "Outbound message too long" and leaves
/// an empty file on the server. 255 KiB is what OpenSSH servers themselves advertise.
pub const SCP_PIPELINE_ARGS: [&str; 4] = ["-X", "nrequests=256", "-X", "buffer=261120"];

pub type RunFn = Arc<dyn Fn(&str, &[String], &Env) -> io::Result<ProcessResult> + Send + Sync>;
pub type PipelineFn =
    Arc<dyn Fn(&PipelineStage, &Env, &PipelineStage, &Env) -> io::Result<(ProcessResult, ProcessResult)> + Send + Sync>;

#[derive(Default)]
struct State {
    profile: Option<SiteProfile>,
    control_path: Option<String>,
    attempt: Option<String>,
    /// Held only in memory for this connection; never written to disk or passed as an argument.
    password: Option<String>,
}

struct Snapshot {
    profile: SiteProfile,
    control_path: String,
    password: Option<String>,
}

pub struct SshSession {
    run: RunFn,
    run_pipeline: PipelineFn,
    scp_pipelining: bool,
    /// Probe the host key before connecting (off for stubbed test sessions).
    verify_host_keys: bool,
    state: Mutex<State>,
}

impl SshSession {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            run: Arc::new(process::run),
            run_pipeline: Arc::new(process::run_pipeline_envs),
            scp_pipelining: scp_supports_sftp_options(),
            verify_host_keys: true,
            state: Mutex::new(State::default()),
        })
    }

    /// Test seam. Pipelines run their two stages through `run` one after the other,
    /// so tests see (and can answer) both commands.
    #[cfg(test)]
    pub fn with_runner(run: RunFn) -> Arc<Self> {
        let stages = run.clone();
        Arc::new(Self {
            run,
            run_pipeline: Arc::new(move |producer, penv, consumer, cenv| {
                Ok((stages(&producer.executable, &producer.arguments, penv)?,
                    stages(&consumer.executable, &consumer.arguments, cenv)?))
            }),
            scp_pipelining: true,
            verify_host_keys: false,
            state: Mutex::new(State::default()),
        })
    }

    /// Like `with_runner`, with the host key check before connecting.
    #[cfg(test)]
    pub fn with_runner_checking_keys(run: RunFn) -> Arc<Self> {
        let session = Self::with_runner(run);
        let mut inner = Arc::try_unwrap(session).ok().expect("fresh session");
        inner.verify_host_keys = true;
        Arc::new(inner)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_connected(&self) -> bool {
        self.lock().profile.is_some()
    }

    fn snapshot(&self) -> Result<Snapshot> {
        let state = self.lock();
        match (&state.profile, &state.control_path) {
            (Some(profile), Some(path)) => Ok(Snapshot {
                profile: profile.clone(),
                control_path: path.clone(),
                password: state.password.clone(),
            }),
            _ => Err(SshError::NotConnected),
        }
    }

    /// `password` is used only when the profile selects password authentication.
    pub fn connect(&self, profile: &SiteProfile, password: Option<&str>) -> Result<()> {
        if !profile.is_valid() {
            return Err(SshError::ConnectionFailed("Enter a valid host, username, and port (1–65535).".into()));
        }
        let password = if profile.auth_method == AuthMethod::Password { password } else { None };
        if profile.auth_method == AuthMethod::Password && password.map_or(true, str::is_empty) {
            return Err(SshError::ConnectionFailed(format!("Enter the password for {}.", profile.subtitle())));
        }
        let attempt = new_id();
        self.lock().attempt = Some(attempt.clone());
        // When the probe could not tell whether the key is known, ssh itself must refuse an
        // unknown one: `accept-new` would trust it without the fingerprint question.
        let ssh_must_verify = self.verify_host_keys && self.check_host_key(profile, password)?;
        let master_profile = if ssh_must_verify {
            SiteProfile { strict_host_key: true, ..profile.clone() }
        } else {
            profile.clone()
        };
        // A fresh, short socket path keeps edited sites and separate windows from reusing
        // another connection's credentials or terminating each other's master.
        let path = runtime_dir().join(format!("stscp-{}.sock", new_id().replace('-', "")));
        let path = path.to_string_lossy().into_owned();
        let mut args = common_control_args(&master_profile, &path, password);
        args.extend(strings(&["-p", &profile.port.to_string(), "-f", "-N", "-M", "-o", "ConnectTimeout=15"]));
        args.push(destination(profile));
        let result = (self.run)(ssh_path(), &args, &auth_environment(password)?)?;
        if result.exit_code != 0 {
            match classify_probe(&result) {
                KeyProbe::Changed => return Err(SshError::HostKeyChanged(CHANGED_KEY_MESSAGE.into())),
                KeyProbe::Unknown if ssh_must_verify => return Err(SshError::ConnectionFailed(UNVERIFIED_KEY_MESSAGE.into())),
                _ => {}
            }
            let message = result.stderr.trim();
            return Err(SshError::ConnectionFailed(if message.is_empty() {
                "Unable to establish SSH connection.".into()
            } else {
                message.into()
            }));
        }
        let current = {
            let mut state = self.lock();
            let current = state.attempt.as_deref() == Some(attempt.as_str());
            if current {
                state.profile = Some(profile.clone());
                state.control_path = Some(path.clone());
                state.password = password.map(str::to_string);
            }
            current
        };
        if !current {
            let mut exit_args = ssh_option_args(profile, &path, password);
            exit_args.extend(strings(&["-O", "exit"]));
            exit_args.push(destination(profile));
            let _ = (self.run)(ssh_path(), &exit_args, &Env::new());
            return Err(SshError::Cancelled);
        }
        Ok(())
    }

    pub fn disconnect(&self) {
        let (profile, path, password) = {
            let mut state = self.lock();
            state.attempt = None;
            (state.profile.take(), state.control_path.take(), state.password.take())
        };
        let (Some(profile), Some(path)) = (profile, path) else { return };
        let mut args = ssh_option_args(&profile, &path, password.as_deref());
        args.extend(strings(&["-O", "exit"]));
        args.push(destination(&profile));
        let _ = (self.run)(ssh_path(), &args, &Env::new());
    }

    pub fn remote_home_directory(&self) -> Result<String> {
        let result = self.run_remote_raw("printf '%s\\n' \"$HOME\"")?;
        let home = result.stdout.trim_matches('\n');
        if result.exit_code != 0 || !home.starts_with('/') {
            return Err(SshError::CommandFailed("Cannot determine the remote home directory.".into()));
        }
        Ok(home.to_string())
    }

    pub fn list_directory(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        let result =
            self.run_remote(&["/usr/bin/env", "LC_ALL=C", "TIME_STYLE=locale", "/bin/ls", "-lan", "--", path])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot list {path}.")));
        }
        Ok(parse_listing(&result.stdout))
    }

    pub fn make_directory(&self, path: &str) -> Result<()> {
        self.run_checked(&["/bin/mkdir", "-p", "--", path], "Cannot create folder.")
    }

    /// Creates an empty file; fails when anything already has that name (`set -C`, noclobber),
    /// so an existing file is never truncated. The path is a positional argument, never shell text.
    pub fn create_file(&self, path: &str) -> Result<()> {
        self.run_checked(
            &["/bin/sh", "-c", "set -C; : > \"$1\"", "sh", path],
            &format!("Cannot create {}; the name may be taken.", remote_path::name(path)),
        )
    }

    pub fn remove(&self, path: &str, is_directory: bool) -> Result<()> {
        let flag = if is_directory { "-rf" } else { "-f" };
        self.run_checked(&["/bin/rm", flag, "--", path], &format!("Cannot delete {path}."))
    }

    /// Removes a folder only when it is empty (undo of New Folder).
    pub fn remove_empty_directory(&self, path: &str) -> Result<()> {
        self.run_checked(&["/bin/rmdir", "--", path], &format!("Cannot remove {path}; it is no longer empty."))
    }

    /// `mv` would silently overwrite an existing file or move the item *into* an existing folder,
    /// so refuse when the target already exists (except case-only renames on case-insensitive hosts).
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        if from.to_lowercase() != to.to_lowercase() && self.item_kinds(&[to.to_string()])?[0] != ItemKind::Missing {
            return Err(SshError::CommandFailed(format!("An item named {} already exists.", remote_path::name(to))));
        }
        self.run_checked(&["/bin/mv", "--", from, to], &format!("Cannot rename {from}."))
    }

    /// Renames many items (`from → to` pairs) in as few round trips as possible, in order.
    /// Never replaces an existing item; a case-only rename on a case-insensitive server is
    /// allowed, since the target is the item itself. One result per pair.
    pub fn rename_many(&self, pairs: &[(String, String)]) -> Result<Vec<std::result::Result<(), String>>> {
        let mut results = Vec::new();
        for chunk in pairs.chunks(200) {
            let mut args = vec!["/bin/sh", "-c", RENAME_SCRIPT, "sh"];
            for (from, to) in chunk {
                args.push(from);
                args.push(to);
            }
            let result = self.run_remote(&args)?;
            let lines: Vec<&str> = result.stdout.split('\n').filter(|l| !l.is_empty()).collect();
            if result.exit_code != 0 || lines.len() != chunk.len() {
                return Err(failure(&result, "Cannot rename the items."));
            }
            let reason = result.stderr.trim().to_string();
            results.extend(lines.into_iter().map(|line| match line {
                "o" => Ok(()),
                "e" => Err(NAME_TAKEN.to_string()),
                "m" => Err("The item no longer exists.".to_string()),
                _ if reason.is_empty() => Err("Cannot rename the item.".to_string()),
                _ => Err(reason.clone()),
            }));
        }
        Ok(results)
    }

    /// Sets permissions with `chmod` (`path → mode` pairs, see `permissions::CHMOD_SCRIPT`), in as
    /// few round trips as possible. One result per pair.
    pub fn change_modes(&self, changes: &[(String, u32)]) -> Result<Vec<std::result::Result<(), String>>> {
        use crate::permissions;
        let mut results = Vec::new();
        for chunk in changes.chunks(200) {
            let modes: Vec<String> = chunk.iter().map(|(_, mode)| permissions::chmod_argument(*mode)).collect();
            let mut args = vec!["/bin/sh", "-c", permissions::CHMOD_SCRIPT, "sh"];
            for ((path, _), mode) in chunk.iter().zip(&modes) {
                args.push(mode);
                args.push(path);
            }
            let result = self.run_remote(&args)?;
            let lines: Vec<&str> = result.stdout.split('\n').filter(|l| !l.is_empty()).collect();
            if result.exit_code != 0 || lines.len() != chunk.len() {
                return Err(failure(&result, "Cannot change the permissions."));
            }
            let reason = result.stderr.trim().to_string();
            results.extend(lines.into_iter().map(|line| match line {
                "o" => Ok(()),
                "m" => Err(ITEM_GONE.to_string()),
                _ if line.starts_with("n ") => Err(permissions::not_kept_message(line[2..].trim())),
                _ if reason.is_empty() => Err("Cannot change the permissions.".to_string()),
                _ => Err(reason.clone()),
            }));
        }
        Ok(results)
    }

    /// Size and modification time (seconds since 1970) of a remote item, GNU or BSD `stat`.
    pub fn file_stamp(&self, path: &str) -> Option<(u64, i64)> {
        let script = "stat -c '%s %Y' -- \"$1\" 2>/dev/null || stat -f '%z %m' -- \"$1\"";
        let result = self.run_remote(&["/bin/sh", "-c", script, "sh", path]).ok()?;
        if result.exit_code != 0 {
            return None;
        }
        let mut words = result.stdout.split_whitespace();
        Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
    }

    /// Measures `path` for "What takes space?" (see `disk_usage::SCRIPT`). Read-only.
    pub fn disk_usage(&self, path: &str) -> Result<crate::disk_usage::DiskUsage> {
        let result = self.run_remote(&["/bin/sh", "-c", crate::disk_usage::SCRIPT, "sh", path])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot measure {path}.")));
        }
        Ok(crate::disk_usage::parse(&result.stdout, path))
    }

    /// Free bytes on the disk holding `path` (`df -Pk`), with how long the command took over the
    /// connection, for the panel's status line. `None` when `df` gives no answer.
    pub fn free_space(&self, path: &str) -> Result<(Option<u64>, std::time::Duration)> {
        let started = std::time::Instant::now();
        let result = self.run_remote(&["df", "-Pk", "--", path])?;
        let elapsed = started.elapsed();
        let free = if result.exit_code == 0 { crate::panel_status::parse_df_available(&result.stdout) } else { None };
        Ok((free, elapsed))
    }

    /// Lists files, empty folders and temporary files below `path`, then hashes the files that
    /// share a size (see `duplicates`). Read-only.
    pub fn scan_duplicates(&self, path: &str) -> Result<crate::duplicates::Scan> {
        use crate::duplicates;
        let result = self.run_remote(&["/bin/sh", "-c", duplicates::SCAN_SCRIPT, "sh", path])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot list {path}.")));
        }
        let listing = duplicates::parse_listing(&result.stdout);
        let hashed = duplicates::to_hash(&listing);
        let mut hashes = Vec::new();
        for chunk in hashed.chunks(200) {
            let mut args = vec!["/bin/sh", "-c", duplicates::HASH_SCRIPT, "sh", path];
            args.extend(chunk.iter().map(|f| f.path.as_str()));
            let result = self.run_remote(&args)?;
            let mut answers = duplicates::parse_hashes(&result.stdout);
            if result.exit_code != 0 || answers.len() != chunk.len() {
                return Err(failure(&result, "Cannot compute SHA-256 sums on the server."));
            }
            hashes.append(&mut answers);
        }
        Ok(duplicates::build(path, listing, &hashed, &hashes))
    }

    /// Lines of `files` that start with one of `prefixes` (fixed strings, `grep -F`), at most
    /// `per_file` bytes each. Read-only; every value travels as a positional argument.
    pub fn log_lines(&self, files: &[String], prefixes: &[String], per_file: usize) -> Result<Vec<crate::log_window::Fragment>> {
        let (patterns, count) = (prefixes.join("\n"), per_file.to_string());
        let mut args = vec!["/bin/sh", "-c", crate::log_window::SCRIPT, "sh", patterns.as_str(), count.as_str()];
        args.extend(files.iter().map(String::as_str));
        let result = self.run_remote(&args)?;
        if result.exit_code != 0 {
            return Err(failure(&result, "Cannot read the log files."));
        }
        Ok(crate::log_window::parse_fragments(&result.stdout, per_file))
    }

    /// Every file and folder below `path` (links and special files are left out), with sizes and
    /// modification times, for comparing folders. `exclude` names (globs) are skipped with
    /// everything inside them. Read-only: `find` with GNU `-printf`, or BSD `stat` where that
    /// is missing; arguments travel as positional parameters. Returns at most `limit` entries and
    /// whether there were more.
    pub fn list_tree(&self, path: &str, exclude: &[String], limit: usize) -> Result<(Vec<TreeEntry>, bool)> {
        let mut args = vec!["/bin/sh", "-c", TREE_SCRIPT, "sh", path];
        let mut prune = Vec::new();
        if !exclude.is_empty() {
            prune.push("(".to_string());
            for (index, name) in exclude.iter().enumerate() {
                if index > 0 {
                    prune.push("-o".into());
                }
                prune.extend(["-name".to_string(), name.clone()]);
            }
            prune.extend(strings(&[")", "-prune", "-o"]));
        }
        args.extend(prune.iter().map(String::as_str));
        let result = self.run_remote(&args)?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot list {path}.")));
        }
        Ok(parse_tree(&result.stdout, limit))
    }

    /// Checks many paths in one round trip. Paths travel as positional arguments to `/bin/sh`,
    /// so the check also works when the login shell is not POSIX (csh, fish). Links to folders
    /// report `Directory`; dangling links report `File`.
    pub fn item_kinds(&self, paths: &[String]) -> Result<Vec<ItemKind>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let script = r#"for p do if [ -d "$p" ]; then echo d; elif [ -e "$p" ] || [ -L "$p" ]; then echo f; else echo n; fi; done"#;
        let mut args = vec!["/bin/sh", "-c", script, "sh"];
        args.extend(paths.iter().map(String::as_str));
        let result = self.run_remote(&args)?;
        let lines: Vec<&str> = result.stdout.split('\n').filter(|l| !l.is_empty()).collect();
        if result.exit_code != 0 || lines.len() != paths.len() {
            return Err(SshError::CommandFailed("Cannot check whether the target items already exist.".into()));
        }
        Ok(lines
            .into_iter()
            .map(|line| match line {
                "d" => ItemKind::Directory,
                "f" => ItemKind::File,
                _ => ItemKind::Missing,
            })
            .collect())
    }

    /// Searches below `query.path` with `find` (GNU and BSD alike) and lists each hit with
    /// `ls -ldn`, so `parse_listing` reads them; names come back as full paths. Read-only:
    /// every pattern travels as a separate quoted argument, never as shell text. Returns at
    /// most `limit` entries and whether more were found.
    pub fn find(&self, query: &FindQuery, limit: usize) -> Result<(Vec<RemoteEntry>, bool)> {
        let script = format!(
            "[ -d \"$1\" ] || {{ printf 'No such folder: %s\\n' \"$1\" >&2; exit 2; }}; \
             LC_ALL=C TIME_STYLE=locale; export LC_ALL TIME_STYLE; find \"$@\" 2>/dev/null | head -n {}",
            limit + 1
        );
        let expression = query.expression();
        let mut args = vec!["/bin/sh", "-c", script.as_str(), "sh"];
        args.extend(expression.iter().map(String::as_str));
        let result = self.run_remote(&args)?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot search {}.", query.path)));
        }
        let mut entries = parse_listing(&result.stdout);
        let truncated = entries.len() > limit;
        entries.truncate(limit);
        Ok((entries, truncated))
    }

    /// Reads at most `max_bytes` of a regular file, from its start or (`from_end`) its end, and
    /// returns them with the file's full size. Read-only (`wc`, `head`, `tail`); the path and
    /// the count travel as positional arguments, never as shell text.
    pub fn read_sample(&self, path: &str, max_bytes: usize, from_end: bool) -> Result<(String, u64)> {
        let script = "[ -f \"$1\" ] || { printf 'Not a regular file: %s\\n' \"$1\" >&2; exit 2; }; \
                      wc -c < \"$1\" || exit 2; \
                      if [ \"$2\" = end ]; then tail -c \"$3\" -- \"$1\"; else head -c \"$3\" -- \"$1\"; fi";
        let count = max_bytes.to_string();
        let args = ["/bin/sh", "-c", script, "sh", path, if from_end { "end" } else { "start" }, count.as_str()];
        let result = self.run_remote(&args)?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot read {path}.")));
        }
        let (size, text) = result.stdout.split_once('\n').unwrap_or((result.stdout.as_str(), ""));
        let size = size
            .trim()
            .parse()
            .map_err(|_| SshError::CommandFailed(format!("Cannot read the size of {path}.")))?;
        Ok((text.to_string(), size))
    }

    /// Tries GNU coreutils `stat` syntax first, then falls back to BSD `stat` (macOS remote hosts).
    pub fn file_size(&self, path: &str) -> Option<u64> {
        for args in [["/usr/bin/stat", "-c", "%s", "--", path], ["/usr/bin/stat", "-f", "%z", "--", path]] {
            if let Ok(result) = self.run_remote(&args) {
                if result.exit_code == 0 {
                    if let Ok(size) = result.stdout.trim().parse() {
                        return Some(size);
                    }
                }
            }
        }
        None
    }

    // MARK: - Versions and checksums

    /// Copies the file at `path` into its versions folder in the server trash before it is
    /// replaced (see `versions`), keeping the newest `versions::KEPT`. Returns the saved version,
    /// or `None` when there was no regular file to keep (a new upload).
    pub fn save_version(&self, path: &str) -> Result<Option<String>> {
        let (script, name, kept) = (crate::versions::save_script(), trash_batch_name(), crate::versions::KEPT.to_string());
        let result = self.run_remote(&["/bin/sh", "-c", &script, "sh", path, &name, &kept])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot keep the previous version of {path}.")));
        }
        Ok(crate::versions::parse_saved(&result.stdout))
    }

    /// The saved versions of `path`, newest first. Read-only.
    pub fn list_versions(&self, path: &str) -> Result<Vec<crate::versions::Version>> {
        let script = crate::versions::list_script();
        let result = self.run_remote(&["/bin/sh", "-c", &script, "sh", path])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot list the versions of {path}.")));
        }
        Ok(crate::versions::parse_list(&result.stdout))
    }

    /// Puts a saved version back at `path`. The current content is saved as a version first;
    /// that one is returned, so the restore can be undone.
    pub fn restore_version(&self, version: &str, path: &str) -> Result<Option<String>> {
        let (script, name, kept) = (crate::versions::restore_script(), trash_batch_name(), crate::versions::KEPT.to_string());
        let result = self.run_remote(&["/bin/sh", "-c", &script, "sh", version, path, &name, &kept])?;
        if result.exit_code != 0 {
            return Err(failure(&result, &format!("Cannot restore {}.", remote_path::name(path))));
        }
        Ok(crate::versions::parse_saved(&result.stdout))
    }

    /// SHA-256 of a remote file (`sha256sum`, `shasum` or `sha256`), lowercase hex; `None`
    /// when the server has none of them. Read-only.
    pub fn sha256(&self, path: &str) -> Result<Option<String>> {
        let script = r#"if command -v sha256sum >/dev/null 2>&1; then r=$(sha256sum -- "$1")
elif command -v shasum >/dev/null 2>&1; then r=$(shasum -a 256 -- "$1")
elif command -v sha256 >/dev/null 2>&1; then r=$(sha256 -q -- "$1")
else exit 9; fi || exit 1
r=${r#\\}; printf '%.64s\n' "$r""#;
        let result = self.run_remote(&["/bin/sh", "-c", script, "sh", path])?;
        match result.exit_code {
            0 => {
                let hash = result.stdout.trim().to_lowercase();
                if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    Ok(Some(hash))
                } else {
                    Err(SshError::CommandFailed(format!("Cannot read the SHA-256 sum of {path}.")))
                }
            }
            9 => Ok(None),
            _ => Err(failure(&result, &format!("Cannot compute the SHA-256 sum of {path}."))),
        }
    }

    /// The connected site, if any.
    pub fn profile(&self) -> Option<SiteProfile> {
        self.lock().profile.clone()
    }

    /// `ssh` arguments for an interactive shell in a terminal that starts in `path`. It rides
    /// this connection's master socket, so no credentials are needed or passed;
    /// `ControlMaster=no` keeps the terminal from becoming a master. If the master is gone, ssh
    /// connects on its own and may prompt in the terminal, hence no `BatchMode`.
    pub fn interactive_shell_arguments(&self, path: &str) -> Result<Vec<String>> {
        let s = self.snapshot()?;
        let mut args = strings(&[
            "-t",
            "-o",
            host_key_option(&s.profile),
            "-o",
            "ControlMaster=no",
            "-o",
            &format!("ControlPath={}", s.control_path),
            "-p",
            &s.profile.port.to_string(),
        ]);
        let identity = s.profile.identity_file.trim();
        if s.profile.auth_method == AuthMethod::Key && !identity.is_empty() {
            args.extend(strings(&["-i", identity]));
        }
        if let Some(jump) = s.profile.jump() {
            args.extend(strings(&["-o", &format!("ProxyJump={jump}")]));
        }
        args.push(destination(&s.profile));
        // `;` rather than `&&`: a missing folder should still leave the user in a shell.
        args.push(format!("cd {}; exec \"$SHELL\" -l", shell_escape(path)));
        Ok(args)
    }

    // MARK: - Command plumbing

    fn run_checked(&self, command: &[&str], failure_message: &str) -> Result<()> {
        let result = self.run_remote(command)?;
        if result.exit_code != 0 {
            return Err(failure(&result, failure_message));
        }
        Ok(())
    }

    fn run_remote(&self, command: &[&str]) -> Result<ProcessResult> {
        let s = self.snapshot()?;
        let mut args = ssh_option_args(&s.profile, &s.control_path, s.password.as_deref());
        args.push(destination(&s.profile));
        args.extend(command.iter().map(|a| shell_escape(a)));
        Ok((self.run)(ssh_path(), &args, &auth_environment(s.password.as_deref())?)?)
    }

    /// For commands that rely on remote shell expansion and must not be quoted.
    fn run_remote_raw(&self, command: &str) -> Result<ProcessResult> {
        let s = self.snapshot()?;
        let mut args = ssh_option_args(&s.profile, &s.control_path, s.password.as_deref());
        args.push(destination(&s.profile));
        args.push(command.to_string());
        Ok((self.run)(ssh_path(), &args, &auth_environment(s.password.as_deref())?)?)
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn failure(result: &ProcessResult, fallback: &str) -> SshError {
    let message = result.stderr.trim();
    SshError::CommandFailed(if message.is_empty() { fallback.into() } else { result.stderr.clone() })
}

fn parent_dir(path: &str) -> String {
    Path::new(path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
}

fn destination(profile: &SiteProfile) -> String {
    format!("{}@{}", profile.username, profile.host)
}

/// scp splits `host:path` at the first colon, so IPv6 literals must be bracketed.
fn scp_host(profile: &SiteProfile) -> String {
    if profile.host.contains(':') && !profile.host.starts_with('[') {
        format!("{}@[{}]", profile.username, profile.host)
    } else {
        destination(profile)
    }
}

/// Key/agent sites keep `BatchMode=yes` so ssh never prompts. Password sites must allow
/// prompts, which `SSH_ASKPASS` answers; one attempt avoids repeating a wrong password
/// and tripping server-side lockouts.
fn common_control_args(profile: &SiteProfile, control_path: &str, password: Option<&str>) -> Vec<String> {
    let mut args = if password.is_none() {
        strings(&["-o", "BatchMode=yes"])
    } else {
        strings(&[
            "-o",
            "BatchMode=no",
            "-o",
            "NumberOfPasswordPrompts=1",
            "-o",
            "PreferredAuthentications=keyboard-interactive,password",
        ])
    };
    args.extend(strings(&[
        "-o",
        host_key_option(profile),
        // AES-GCM is hardware-accelerated on most CPUs and usually much faster than the default
        // ChaCha20; `^` only moves it to the front, keeping the default list as a fallback.
        "-o",
        "Ciphers=^aes128-gcm@openssh.com,aes256-gcm@openssh.com",
        "-o",
        "ControlMaster=auto",
        "-o",
        "ControlPersist=600",
        "-o",
        &format!("ControlPath={control_path}"),
    ]));
    let identity = profile.identity_file.trim();
    if profile.auth_method == AuthMethod::Key && !identity.is_empty() {
        args.extend(strings(&["-i", identity]));
    }
    // As an option rather than `-J`, so scp gets it too. Only the master connects through the
    // jump host; later commands ride its socket.
    if let Some(jump) = profile.jump() {
        args.extend(strings(&["-o", &format!("ProxyJump={jump}")]));
    }
    args
}

/// New keys are confirmed in the app before the first connection (`check_host_key`); strict
/// sites never let ssh accept one on its own.
fn host_key_option(profile: &SiteProfile) -> &'static str {
    if profile.strict_host_key { "StrictHostKeyChecking=yes" } else { "StrictHostKeyChecking=accept-new" }
}

fn ssh_option_args(profile: &SiteProfile, control_path: &str, password: Option<&str>) -> Vec<String> {
    let mut args = common_control_args(profile, control_path, password);
    args.extend(strings(&["-p", &profile.port.to_string()]));
    args
}

