// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Host key checks before the first connection: probe, fetch, fingerprints, trust.

use super::*;

fn keygen_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| tool("ssh-keygen"))
}

/// A server key ssh has not seen yet, fetched so the user can compare its fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHostKey {
    /// `user@host:port`, for the question.
    pub site: String,
    /// E.g. `ED25519 SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s`.
    pub fingerprints: Vec<String>,
    /// The `known_hosts` lines ssh wrote for it.
    pub entries: String,
    /// The `known_hosts` file ssh reads for this host (`ssh -G`).
    pub known_hosts: PathBuf,
}

/// What a connection without authentication says about the server's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum KeyProbe {
    Known,
    Unknown,
    Changed,
    /// Unreachable, a jump host failed, or something else: the real connection reports it.
    Inconclusive,
}

pub(super) fn classify_probe(result: &ProcessResult) -> KeyProbe {
    let text = &result.stderr;
    if result.exit_code == 0 {
        KeyProbe::Known
    } else if text.contains("IDENTIFICATION HAS CHANGED") || text.contains("has changed and you have requested strict checking") {
        KeyProbe::Changed
    } else if text.contains("host key is known for") || text.contains("Host key verification failed") {
        KeyProbe::Unknown
    } else if text.contains("Permission denied") || text.contains("Authentication failed") || text.contains("Too many authentication failures") {
        KeyProbe::Known
    } else {
        KeyProbe::Inconclusive
    }
}

/// `256 SHA256:abc [host]:2222 (ED25519)` → `ED25519 SHA256:abc`.
pub(super) fn parse_fingerprints(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let hash = words.iter().find(|w| w.starts_with("SHA256:"))?;
            let kind = words.last().filter(|w| w.starts_with('(')).map(|w| w.trim_matches(|c| c == '(' || c == ')'));
            Some(match kind {
                Some(kind) => format!("{kind} {hash}"),
                None => hash.to_string(),
            })
        })
        .collect()
}

/// The first `userknownhostsfile` in `ssh -G` output, `~` expanded.
pub(super) fn known_hosts_from_config(output: &str, home: &Path) -> PathBuf {
    let first = output
        .lines()
        .find_map(|line| line.strip_prefix("userknownhostsfile "))
        .and_then(|value| value.split_whitespace().next())
        .unwrap_or("~/.ssh/known_hosts");
    match first.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(first),
    }
}

/// Appends confirmed `known_hosts` lines, creating the folder (0700) and file (0600) if needed.
pub fn trust_host_key(pending: &PendingHostKey) -> io::Result<()> {
    if let Some(dir) = pending.known_hosts.parent() {
        if !dir.exists() {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
    }
    let existing = fs::read(&pending.known_hosts).unwrap_or_default();
    let mut file = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&pending.known_hosts)?;
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        file.write_all(b"\n")?;
    }
    let entries = pending.entries.trim_end();
    file.write_all(entries.as_bytes())?;
    file.write_all(b"\n")
}

/// Options that make ssh stop right after the key exchange: no authentication is tried, no
/// master is used or created. Placed first, they win over anything later (ssh keeps the first
/// value of each option).
pub(super) fn probe_args(profile: &SiteProfile, first: &[&str]) -> Vec<String> {
    let mut args = Vec::new();
    for option in first {
        args.push("-o".to_string());
        args.push(option.to_string());
    }
    for option in [
        "BatchMode=yes",
        "PubkeyAuthentication=no",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "GSSAPIAuthentication=no",
        "HostbasedAuthentication=no",
        "ControlMaster=no",
        "ControlPath=none",
        "ConnectTimeout=15",
    ] {
        args.push("-o".to_string());
        args.push(option.to_string());
    }
    if let Some(jump) = profile.jump() {
        args.extend(strings(&["-o", &format!("ProxyJump={jump}")]));
    }
    args.extend(strings(&["-p", &profile.port.to_string()]));
    args.push(destination(profile));
    args
}

pub(super) const CHANGED_KEY_MESSAGE: &str = "The server's host key has changed since you last connected, so stscp did not \
connect. Someone may be intercepting the connection, or the server was reinstalled or got a new key. Ask its \
administrator for the new fingerprint; if they confirm the change, remove the old key with `ssh-keygen -R <host>` \
(for another port: `ssh-keygen -R '[host]:port'`) and connect again.";

pub(super) const UNVERIFIED_KEY_MESSAGE: &str = "stscp could not check the server's host key before connecting, and the key \
is not in known_hosts, so it did not connect. Try again; if it keeps failing, check the host, port and jump host, or \
connect once with `ssh` in a terminal to compare and save the key.";

impl SshSession {
    /// Before the first connection to a host: is its key known? Unknown keys are fetched (into
    /// a temporary file, not `known_hosts`) and returned for confirmation. `Ok(true)` means the
    /// probe could not tell, so the connection must run with `StrictHostKeyChecking=yes`.
    pub(super) fn check_host_key(&self, profile: &SiteProfile, password: Option<&str>) -> Result<bool> {
        let env = auth_environment(password)?;
        let probe = (self.run)(ssh_path(), &probe_args(profile, &["StrictHostKeyChecking=yes"]).into_iter().chain(["true".to_string()]).collect::<Vec<_>>(), &env)?;
        match classify_probe(&probe) {
            KeyProbe::Known => return Ok(false),
            KeyProbe::Inconclusive => return Ok(true),
            KeyProbe::Changed => return Err(SshError::HostKeyChanged(CHANGED_KEY_MESSAGE.into())),
            KeyProbe::Unknown => {}
        }
        let temporary = runtime_dir().join(format!("stscp-hostkey-{}", new_id()));
        let known_option = format!("UserKnownHostsFile={}", temporary.display());
        let fetch_args: Vec<String> = probe_args(
            profile,
            &["StrictHostKeyChecking=accept-new", &known_option, "GlobalKnownHostsFile=/dev/null", "UpdateHostKeys=no"],
        )
        .into_iter()
        .chain(["true".to_string()])
        .collect();
        let fetched = (self.run)(ssh_path(), &fetch_args, &env);
        let entries = fs::read_to_string(&temporary).unwrap_or_default();
        let fingerprints = if entries.trim().is_empty() {
            Vec::new()
        } else {
            let listed = (self.run)(keygen_path(), &strings(&["-l", "-E", "sha256", "-f", &temporary.to_string_lossy()]), &Env::new());
            listed.map(|r| parse_fingerprints(&r.stdout)).unwrap_or_default()
        };
        let _ = fs::remove_file(&temporary);
        fetched?;
        if fingerprints.is_empty() {
            // The key could not be fetched; the real connection (strict) reports why.
            return Ok(true);
        }
        let mut config_args = strings(&["-G"]);
        if let Some(jump) = profile.jump() {
            config_args.extend(strings(&["-o", &format!("ProxyJump={jump}")]));
        }
        config_args.extend(strings(&["-p", &profile.port.to_string(), &destination(profile)]));
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(gtk::glib::home_dir);
        let config = (self.run)(ssh_path(), &config_args, &Env::new()).map(|r| r.stdout).unwrap_or_default();
        Err(SshError::HostKeyUnknown(PendingHostKey {
            site: profile.subtitle(),
            fingerprints,
            entries,
            known_hosts: known_hosts_from_config(&config, &home),
        }))
    }
}
