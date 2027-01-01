// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Drags between stscp's own panels (port of `DragPayloads.swift`). The drag carries only a
//! token string; the payload stays in this process, so another app (or a stale drag) can
//! never inject paths.

use std::cell::RefCell;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalEntry {
    pub path: String,
    pub is_directory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub path: String,
    pub is_directory: bool,
    pub size: Option<u64>,
}

/// Dragged from the remote panel; `connection_token` is the panel's at drag start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePayload {
    pub entries: Vec<RemoteEntry>,
    pub connection_token: u64,
    /// Identifies the window, since every window numbers its connections separately.
    pub window_id: u64,
}

#[derive(Clone, Debug)]
enum Payload {
    Local(Vec<LocalEntry>),
    Remote(RemotePayload),
}

thread_local! {
    static CURRENT: RefCell<Option<(String, Payload)>> = const { RefCell::new(None) };
}

const LOCAL_PREFIX: &str = "stscp-local-drag:";
const REMOTE_PREFIX: &str = "stscp-remote-drag:";

fn start(prefix: &str, payload: Payload) -> String {
    let token = format!("{prefix}{}", crate::site::new_id());
    CURRENT.with(|c| *c.borrow_mut() = Some((token.clone(), payload)));
    token
}

pub fn start_local(entries: Vec<LocalEntry>) -> String {
    start(LOCAL_PREFIX, Payload::Local(entries))
}

pub fn start_remote(payload: RemotePayload) -> String {
    start(REMOTE_PREFIX, Payload::Remote(payload))
}

fn lookup(token: &str) -> Option<Payload> {
    CURRENT.with(|c| c.borrow().as_ref().filter(|(t, _)| t == token).map(|(_, p)| p.clone()))
}

pub fn local_payload(token: &str) -> Option<Vec<LocalEntry>> {
    match lookup(token) {
        Some(Payload::Local(entries)) if !entries.is_empty() => Some(entries),
        _ => None,
    }
}

pub fn remote_payload(token: &str) -> Option<RemotePayload> {
    match lookup(token) {
        Some(Payload::Remote(payload)) if !payload.entries.is_empty() => Some(payload),
        _ => None,
    }
}

/// Whether `token` is the newest drag of this process.
pub fn is_current(token: &str) -> bool {
    lookup(token).is_some()
}

/// Rows dropped on a folder of their own panel: the paths that move into `folder`. Items already
/// in it stay, and an item inside another dragged folder goes along with that folder. Empty when
/// there is nothing to move or the folder is (inside) one of the dragged items.
pub fn moves_into(paths: &[String], folder: &str) -> Vec<String> {
    let inside = |path: &str, parent: &str| {
        path.strip_prefix(parent).is_some_and(|rest| parent.ends_with('/') || rest.starts_with('/'))
    };
    if folder.is_empty() || paths.iter().any(|p| p == folder || inside(folder, p)) {
        return Vec::new();
    }
    paths
        .iter()
        .filter(|p| crate::remote_path::parent(p) != folder && !paths.iter().any(|other| inside(p, other)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_on_a_folder_moves_only_what_can_move() {
        let paths = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let moved = |list: &[&str], folder: &str| moves_into(&paths(list), folder);
        assert_eq!(moved(&["/w/a", "/w/b"], "/w/docs"), paths(&["/w/a", "/w/b"]));
        assert_eq!(moved(&["/w/a"], "/"), paths(&["/w/a"]));
        // Onto itself, into its own subfolder, or a folder that is part of the selection.
        assert!(moved(&["/w/docs"], "/w/docs").is_empty());
        assert!(moved(&["/w/docs"], "/w/docs/sub").is_empty());
        assert!(moved(&["/w/a", "/w/docs"], "/w/docs").is_empty());
        // A name that only starts the same is another folder.
        assert_eq!(moved(&["/w/doc"], "/w/docs"), paths(&["/w/doc"]));
        // Search results: already there, or inside another dragged folder.
        assert_eq!(moved(&["/w/docs/x", "/w/s", "/w/s/y"], "/w/docs"), paths(&["/w/s"]));
        assert!(moved(&["/a"], "/").is_empty());
    }

    #[test]
    fn drop_reads_only_the_drag_in_progress() {
        let token = start_local(vec![LocalEntry { path: "/a".into(), is_directory: false }]);
        assert_eq!(local_payload(&token).unwrap()[0].path, "/a");
        assert!(remote_payload(&token).is_none());
        assert!(local_payload("stscp-local-drag:forged").is_none());
        let remote = start_remote(RemotePayload {
            entries: vec![RemoteEntry { path: "/srv/x".into(), is_directory: true, size: None }],
            connection_token: 7,
            window_id: 1,
        });
        assert!(local_payload(&token).is_none(), "a newer drag replaces the old one");
        assert_eq!(remote_payload(&remote).unwrap().connection_token, 7);
    }
}
