// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Saved site profiles and in-memory passwords (port of `SiteProfile.swift`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMethod {
    /// SSH keys or ssh-agent (`BatchMode=yes`).
    #[default]
    Key,
    /// Password typed when connecting; kept in memory only (see `session_passwords`).
    Password,
}

/// Unknown or malformed methods fall back to key authentication instead of failing the file.
fn lenient_auth<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AuthMethod, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// What the assistant may do with data from a site (Site Manager > AI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiPolicy {
    /// Claude or Ollama, as chosen in Settings.
    #[default]
    Any,
    /// Only Ollama: nothing from this server goes to a cloud service.
    LocalOnly,
    /// No assistant feature works with this server.
    Off,
}

impl AiPolicy {
    pub const ALL: [AiPolicy; 3] = [AiPolicy::Any, AiPolicy::LocalOnly, AiPolicy::Off];

    pub fn label(self) -> &'static str {
        match self {
            AiPolicy::Any => "Any model (as in Settings)",
            AiPolicy::LocalOnly => "Only a local model (Ollama)",
            AiPolicy::Off => "Off: never send data from this server",
        }
    }
}

/// Unknown values fall back to the default instead of failing the file.
fn lenient<'de, D: Deserializer<'de>, T: Default + serde::de::DeserializeOwned>(deserializer: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn lenient_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?.as_bool().unwrap_or(true))
}

pub fn new_id() -> String {
    gtk::glib::uuid_string_random().to_uppercase()
}

fn current_user() -> String {
    std::env::var("USER").unwrap_or_else(|_| gtk::glib::user_name().to_string_lossy().into_owned())
}

/// The JSON keys match the macOS build, so a `sites.json` can be copied between them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SiteProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    #[serde(deserialize_with = "lenient_auth")]
    pub auth_method: AuthMethod,
    pub identity_file: String,
    pub remote_path: String,
    /// `ProxyJump` value: jump hosts (`[user@]host[:port]`, comma-separated) to reach the site through.
    pub proxy_jump: String,
    /// Site Manager > AI.
    #[serde(deserialize_with = "lenient")]
    pub ai_policy: AiPolicy,
    /// `StrictHostKeyChecking=yes`: connect only when the host key is already known (stscp asks
    /// to confirm a new key first), never accept one silently.
    pub strict_host_key: bool,
    /// Folder of the Site Manager list the site is in; empty = none.
    pub folder: String,
    /// Connecting opens the folders used last on this site (see `last_folders`) instead of `remote_path`.
    #[serde(deserialize_with = "lenient_true")]
    pub reopen_folders: bool,
}

impl Default for SiteProfile {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: "New Site".into(),
            host: String::new(),
            port: 22,
            username: current_user(),
            auth_method: AuthMethod::Key,
            identity_file: String::new(),
            remote_path: ".".into(),
            proxy_jump: String::new(),
            ai_policy: AiPolicy::Any,
            strict_host_key: false,
            folder: String::new(),
            reopen_folders: true,
        }
    }
}

impl SiteProfile {
    pub fn is_valid(&self) -> bool {
        let bad = |s: &str| s.chars().any(|c| c.is_whitespace() || c.is_control());
        !self.host.is_empty()
            && !self.username.is_empty()
            && (1..=65535).contains(&self.port)
            && !bad(&self.host)
            && !bad(&self.username)
            && !self.host.contains('@')
            && !self.username.contains('@')
            && !self.username.starts_with('-')
            && !bad(self.proxy_jump.trim())
            && !self.proxy_jump.trim().starts_with('-')
    }

    pub fn subtitle(&self) -> String {
        format!("{}@{}:{}", self.username, self.host, self.port)
    }

    /// The same server and account: a transfer of one may be resumed over a connection of the other.
    pub fn same_server(&self, other: &SiteProfile) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && self.username == other.username
            && self.jump() == other.jump()
    }

    /// The Site Manager folder, trimmed; empty = none.
    pub fn folder(&self) -> &str {
        self.folder.trim()
    }

    /// Site Manager search: every word of `query` is somewhere in the name, folder, `user@host:port`
    /// or the jump hosts, in any letter case. An empty query matches every site.
    pub fn matches(&self, query: &str) -> bool {
        let text = format!("{} {} {} {}", self.name, self.folder, self.subtitle(), self.proxy_jump).to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }

    /// The jump hosts, if any (`ProxyJump`), trimmed.
    pub fn jump(&self) -> Option<&str> {
        Some(self.proxy_jump.trim()).filter(|j| !j.is_empty())
    }
}

/// The sites as the Site Manager lists them: first those without a folder (`""`), then the
/// folders by name, each keeping the saved order of its sites.
pub fn grouped(sites: &[SiteProfile]) -> Vec<(String, Vec<SiteProfile>)> {
    let mut groups: Vec<(String, Vec<SiteProfile>)> = Vec::new();
    for site in sites {
        match groups.iter_mut().find(|(folder, _)| folder == site.folder()) {
            Some((_, members)) => members.push(site.clone()),
            None => groups.push((site.folder().to_string(), vec![site.clone()])),
        }
    }
    groups.sort_by_key(|(folder, _)| (folder.to_lowercase(), folder.clone()));
    groups
}

thread_local! {
    static PASSWORDS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// Passwords typed in the Site Manager, keyed by site id. They live only in this process's
/// memory (UI thread): never written to `sites.json`, a keyring or any other file.
pub mod session_passwords {
    use super::PASSWORDS;

    pub fn get(id: &str) -> Option<String> {
        PASSWORDS.with(|p| p.borrow().get(id).cloned())
    }

    pub fn set(id: &str, password: &str) {
        PASSWORDS.with(|p| p.borrow_mut().insert(id.to_string(), password.to_string()));
    }

    pub fn remove(id: &str) {
        PASSWORDS.with(|p| p.borrow_mut().remove(id));
    }
}

pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("stscp")
}

/// Writes through a private temporary file and a rename, so a crash never leaves half a file.
pub fn write_private_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

pub struct SiteStore {
    path: PathBuf,
    pub sites: Vec<SiteProfile>,
}

impl SiteStore {
    /// `~/.config/stscp/sites.json` unless a path is given (tests).
    pub fn new(path: Option<PathBuf>) -> Self {
        let path = path.unwrap_or_else(|| config_dir().join("sites.json"));
        let mut store = Self { path, sites: Vec::new() };
        store.load();
        store
    }

    pub fn load(&mut self) {
        let Ok(data) = fs::read(&self.path) else { return };
        match serde_json::from_slice::<Vec<SiteProfile>>(&data) {
            Ok(sites) => self.sites = sites,
            Err(_) => {
                // Keep the unreadable file: the next save would otherwise replace every saved site.
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = self.path.with_file_name(format!("sites.corrupt-{stamp}.json"));
                let _ = fs::copy(&self.path, backup);
                self.sites.clear();
            }
        }
    }

    pub fn save(&self) {
        if let Ok(data) = serde_json::to_vec_pretty(&self.sites) {
            let _ = write_private_atomic(&self.path, &data);
        }
    }

    pub fn upsert(&mut self, site: &SiteProfile) {
        match self.sites.iter_mut().find(|s| s.id == site.id) {
            Some(existing) => *existing = site.clone(),
            None => self.sites.push(site.clone()),
        }
        self.save();
    }

    /// Renames a folder of the Site Manager; an empty name takes its sites out of it.
    pub fn rename_folder(&mut self, from: &str, to: &str) {
        for site in self.sites.iter_mut().filter(|s| s.folder() == from) {
            site.folder = to.trim().to_string();
        }
        self.save();
    }

    pub fn delete(&mut self, id: &str) {
        self.sites.retain(|s| s.id != id);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stscp-test-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn site_store_tolerates_missing_keys_and_keeps_corrupt_files() {
        let dir = temp_dir();
        let path = dir.join("sites.json");
        fs::write(&path, r#"[{"name":"Old","host":"old.example","username":"me"}]"#).unwrap();
        let store = SiteStore::new(Some(path.clone()));
        assert_eq!(store.sites[0].host, "old.example");
        assert_eq!(store.sites[0].port, 22);
        assert_eq!(store.sites[0].auth_method, AuthMethod::Key);

        fs::write(&path, "not json").unwrap();
        let _ = SiteStore::new(Some(path));
        let names: Vec<String> =
            fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().any(|n| n.starts_with("sites.corrupt-")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_auth_method_defaults_to_key() {
        let sites: Vec<SiteProfile> =
            serde_json::from_str(r#"[{"host":"h","username":"u","authMethod":"kerberos"}]"#).unwrap();
        assert_eq!(sites[0].auth_method, AuthMethod::Key);
    }

    #[test]
    fn password_is_never_written_to_sites_file() {
        let dir = temp_dir();
        let path = dir.join("sites.json");
        let site = SiteProfile {
            host: "h.example".into(),
            username: "u".into(),
            auth_method: AuthMethod::Password,
            ..Default::default()
        };
        session_passwords::set(&site.id, "top-secret");
        let mut store = SiteStore::new(Some(path.clone()));
        store.upsert(&site);
        let json = fs::read_to_string(&path).unwrap();
        assert!(!json.contains("top-secret"));
        assert!(json.contains("\"authMethod\": \"password\""));
        assert_eq!(SiteStore::new(Some(path)).sites[0].auth_method, AuthMethod::Password);
        session_passwords::remove(&site.id);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn search_finds_sites_by_name_address_and_jump_host() {
        let site = SiteProfile {
            name: "Sklep Łódź".into(),
            host: "web1.example.com".into(),
            port: 2222,
            username: "deploy".into(),
            proxy_jump: "admin@bastion.example.com".into(),
            ..Default::default()
        };
        for query in ["", "  ", "sklep", "łÓDŹ", "WEB1", "deploy@web1", ":2222", "bastion", "example skl"] {
            assert!(site.matches(query), "{query}");
        }
        for query in ["web2", "sklep web2"] {
            assert!(!site.matches(query), "{query}");
        }
    }

    #[test]
    fn sites_are_grouped_by_folder() {
        let site = |name: &str, folder: &str| SiteProfile { name: name.into(), folder: folder.into(), ..Default::default() };
        let mut sites = vec![site("a", "work"), site("b", ""), site("c", "Home"), site("d", " work "), site("e", "")];
        let names = |sites: &[SiteProfile]| -> Vec<(String, Vec<String>)> {
            grouped(sites).into_iter().map(|(f, s)| (f, s.into_iter().map(|s| s.name).collect())).collect()
        };
        let expected = |groups: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
            groups.iter().map(|(f, s)| (f.to_string(), s.iter().map(|n| n.to_string()).collect())).collect()
        };
        assert_eq!(names(&sites), expected(&[("", &["b", "e"]), ("Home", &["c"]), ("work", &["a", "d"])]));
        assert!(sites[0].matches("work a"));

        let dir = temp_dir();
        let mut store = SiteStore::new(Some(dir.join("sites.json")));
        store.sites = std::mem::take(&mut sites);
        store.rename_folder("work", " Home ");
        let reloaded = SiteStore::new(Some(dir.join("sites.json")));
        assert_eq!(names(&reloaded.sites), expected(&[("", &["b", "e"]), ("Home", &["a", "c", "d"])]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_sites_have_no_folder_and_reopen_the_last_one() {
        let sites: Vec<SiteProfile> =
            serde_json::from_str(r#"[{"host":"h"},{"host":"i","folder":"Work","reopenFolders":false}]"#).unwrap();
        assert_eq!((sites[0].folder(), sites[0].reopen_folders), ("", true));
        assert_eq!((sites[1].folder(), sites[1].reopen_folders), ("Work", false));
    }

    #[test]
    fn rejects_invalid_connection_settings() {
        let valid = SiteProfile { host: "h".into(), username: "u".into(), ..Default::default() };
        assert!(valid.is_valid());
        for broken in [
            SiteProfile { host: "a b".into(), ..valid.clone() },
            SiteProfile { host: "u@h".into(), ..valid.clone() },
            SiteProfile { username: "-oProxyCommand=x".into(), ..valid.clone() },
            SiteProfile { port: 0, ..valid.clone() },
            SiteProfile { port: 70000, ..valid.clone() },
            SiteProfile { host: String::new(), ..valid.clone() },
        ] {
            assert!(!broken.is_valid(), "{broken:?}");
        }
    }
}
