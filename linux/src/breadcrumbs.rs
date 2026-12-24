// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The parts of a path for the clickable path of a panel (port of `Breadcrumbs.swift`).

/// Folders shown next to the root before the ones in between move into the "…" menu.
const SHOWN: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breadcrumbs {
    pub root: Option<Crumb>,
    /// Folders between the root and `tail` when the path is deep; shown in a menu.
    pub hidden: Vec<Crumb>,
    /// The last folders; the very last one is the current folder.
    pub tail: Vec<Crumb>,
}

/// Splits an absolute path; anything else (before the first listing) gives no parts.
pub fn split(path: &str) -> Breadcrumbs {
    if !path.starts_with('/') {
        return Breadcrumbs::default();
    }
    let mut full = String::new();
    let mut tail: Vec<Crumb> = path
        .split('/')
        .filter(|name| !name.is_empty())
        .map(|name| {
            full = format!("{full}/{name}");
            Crumb { name: name.to_string(), path: full.clone() }
        })
        .collect();
    // One folder alone is not worth a menu that is just as wide.
    let hidden = if tail.len() > SHOWN + 1 { tail.drain(..tail.len() - SHOWN).collect() } else { Vec::new() };
    Breadcrumbs { root: Some(Crumb { name: "/".into(), path: "/".into() }), hidden, tail }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(crumbs: &[Crumb]) -> Vec<&str> {
        crumbs.iter().map(|c| c.path.as_str()).collect()
    }

    #[test]
    fn every_part_leads_to_its_folder() {
        assert_eq!(split("."), Breadcrumbs::default());
        let root = split("/");
        assert_eq!(root.root.unwrap().path, "/");
        assert!(root.tail.is_empty() && root.hidden.is_empty());
        let crumbs = split("/srv/my site//www/");
        assert_eq!(paths(&crumbs.tail), ["/srv", "/srv/my site", "/srv/my site/www"]);
        assert_eq!(crumbs.tail[1].name, "my site");
    }

    #[test]
    fn deep_paths_hide_the_middle() {
        assert!(split("/a/b/c/d/e").hidden.is_empty());
        let crumbs = split("/a/b/c/d/e/f");
        assert_eq!(paths(&crumbs.hidden), ["/a", "/a/b"]);
        assert_eq!(paths(&crumbs.tail), ["/a/b/c", "/a/b/c/d", "/a/b/c/d/e", "/a/b/c/d/e/f"]);
    }
}
