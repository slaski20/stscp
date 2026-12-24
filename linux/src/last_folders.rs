// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The folders both panels showed last on each saved site (port of `LastFolders.swift`), in
//! `~/.config/stscp/last-folders.json`. Kept apart from `sites.json`, which the Site Manager
//! rewrites while a site is edited.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::site::{config_dir, write_private_atomic};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folders {
    pub local: String,
    pub remote: String,
}

/// Reads the file for every call, so several windows never lose each other's changes.
pub struct LastFolders {
    path: PathBuf,
}

impl LastFolders {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path: path.unwrap_or_else(|| config_dir().join("last-folders.json")) }
    }

    fn load(&self) -> BTreeMap<String, Folders> {
        std::fs::read(&self.path).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    fn save(&self, all: &BTreeMap<String, Folders>) {
        if let Ok(data) = serde_json::to_vec_pretty(all) {
            let _ = write_private_atomic(&self.path, &data);
        }
    }

    pub fn get(&self, site: &str) -> Option<Folders> {
        self.load().remove(site)
    }

    pub fn set(&self, site: &str, folders: Folders) {
        let mut all = self.load();
        if all.get(site) != Some(&folders) {
            all.insert(site.to_string(), folders);
            self.save(&all);
        }
    }

    pub fn remove(&self, site: &str) {
        let mut all = self.load();
        if all.remove(site).is_some() {
            self.save(&all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_folders_per_site() {
        let path = std::env::temp_dir().join(format!("stscp-last-{}.json", crate::site::new_id()));
        let last = LastFolders::new(Some(path.clone()));
        assert_eq!(last.get("a"), None);
        let folders = |local: &str, remote: &str| Folders { local: local.into(), remote: remote.into() };
        last.set("a", folders("/home/me", "/srv"));
        last.set("b", folders("/tmp", "/var/log"));
        last.set("a", folders("/home/me/www", "/srv/www"));
        let other_window = LastFolders::new(Some(path.clone()));
        assert_eq!(other_window.get("a"), Some(folders("/home/me/www", "/srv/www")));
        other_window.remove("a");
        assert_eq!((last.get("a"), last.get("b")), (None, Some(folders("/tmp", "/var/log"))));
        std::fs::write(&path, "broken").unwrap();
        assert_eq!(last.get("b"), None);
        std::fs::remove_file(path).unwrap();
    }
}
