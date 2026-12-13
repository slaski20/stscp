// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Copies between two local panels ("This Computer" in the right panel; port of
//! `LocalCopy.swift`). Existing folders are merged; an existing file is replaced only after the
//! new copy is complete under a temporary name next to it, so a failed copy never leaves half a
//! file in its place. Symbolic links are copied as links. Copies keep their modification time.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::ai_exclusions::glob;

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// A file or folder on disk, whatever name it is reached by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    fn of(meta: &fs::Metadata) -> Self {
        Self { device: meta.dev(), inode: meta.ino() }
    }

    /// The item itself (a link is not followed).
    fn item(path: &Path) -> Option<Self> {
        fs::symlink_metadata(path).ok().map(|m| Self::of(&m))
    }

    /// What `path` leads to (links are followed).
    fn target(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|m| Self::of(&m))
    }
}

/// Whether `folder` is `path` or one of its parents. Compared by device and inode after resolving
/// links, so another name for the same folder (a link, a bind mount) counts too.
pub fn contains(folder: &Path, path: &Path) -> bool {
    let Some(folder) = Identity::target(folder) else { return false };
    let Ok(real) = fs::canonicalize(path) else { return false };
    real.ancestors().any(|ancestor| Identity::target(ancestor) == Some(folder))
}

/// Why `source` cannot be copied to `destination`, or `None` when it can. The same item under
/// another name (a linked folder, a hard link) is refused too: copying it onto itself and then
/// trashing the source of a move would lose it.
pub fn problem(source: &Path, destination: &Path, is_directory: bool) -> Option<String> {
    let same = source == destination
        || matches!((Identity::item(source), Identity::item(destination)), (Some(a), Some(b)) if a == b);
    if same {
        return Some(format!("{} is already in this folder", name(source)));
    }
    let is_directory = fs::symlink_metadata(source).map(|m| m.is_dir()).unwrap_or(is_directory);
    let inside = destination.starts_with(source) || destination.parent().is_some_and(|parent| contains(source, parent));
    if is_directory && inside {
        return Some(format!("{} cannot be copied into itself", name(source)));
    }
    None
}

/// Whether anything (a dangling symbolic link too) is at `path`.
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Copies a file, link or folder; `exclude` names (globs) are skipped inside folders. Refuses
/// what `problem` refuses, whoever calls it (the panels, Compare & Sync).
pub fn copy(source: &Path, destination: &Path, exclude: &[String]) -> Result<(), String> {
    if let Some(problem) = problem(source, destination, false) {
        return Err(format!("{problem}. Nothing was copied."));
    }
    copy_tree(source, destination, exclude, None)
}

/// `skip`: the top destination folder, never copied into itself even if it turns up inside the
/// source (it was checked before, but the folders may change meanwhile).
fn copy_tree(source: &Path, destination: &Path, exclude: &[String], skip: Option<Identity>) -> Result<(), String> {
    if crate::process::cancelled() {
        return Err("Cancelled.".into());
    }
    let meta = fs::symlink_metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    if meta.is_dir() {
        match fs::metadata(destination) {
            Ok(existing) if existing.is_dir() => {}
            Ok(_) => {
                return Err(format!(
                    "{} is a file, so the folder {} cannot be merged into it.",
                    destination.display(),
                    name(source)
                ))
            }
            Err(_) => fs::create_dir(destination).map_err(|e| format!("{}: {e}", destination.display()))?,
        }
        let mut names: Vec<_> = fs::read_dir(source)
            .map_err(|e| format!("{}: {e}", source.display()))?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        names.sort();
        let skip = skip.or_else(|| Identity::target(destination));
        for child in names {
            if exclude.iter().any(|pattern| glob(pattern, &child.to_string_lossy())) {
                continue;
            }
            let from = source.join(&child);
            if skip.is_some() && Identity::item(&from) == skip {
                continue;
            }
            copy_tree(&from, &destination.join(&child), exclude, skip)?;
        }
        if let (Ok(modified), Ok(folder)) = (meta.modified(), fs::File::open(destination)) {
            let _ = folder.set_modified(modified);
        }
        return Ok(());
    }
    if !meta.is_file() && !meta.file_type().is_symlink() {
        return Err(format!("{} is not a regular file, folder or link.", source.display()));
    }
    if !exists(destination) {
        return copy_item(source, destination, &meta);
    }
    let tag: String = crate::site::new_id().chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    let temporary = destination.with_file_name(format!(".{}.stscp-{}", name(destination), tag.to_lowercase()));
    copy_item(source, &temporary, &meta)?;
    // rename(2) replaces the old file in one step.
    fs::rename(&temporary, destination).map_err(|e| {
        let _ = fs::remove_file(&temporary);
        format!("{}: {e}", destination.display())
    })
}

/// One file (content, permissions, modification time) or one symbolic link.
fn copy_item(source: &Path, target: &Path, meta: &fs::Metadata) -> Result<(), String> {
    if meta.file_type().is_symlink() {
        let link = fs::read_link(source).map_err(|e| format!("{}: {e}", source.display()))?;
        return std::os::unix::fs::symlink(link, target).map_err(|e| format!("{}: {e}", target.display()));
    }
    fs::copy(source, target).map_err(|e| format!("{}: {e}", source.display()))?;
    if let Ok(modified) = meta.modified() {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(target) {
            let _ = file.set_modified(modified);
        }
    }
    Ok(())
}

/// A move within one file system is a rename when nothing is in the way. Returns false when
/// the item has to be copied instead (another file system, or the destination exists).
pub fn rename_if_possible(source: &Path, destination: &Path) -> bool {
    !exists(destination) && fs::rename(source, destination).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn folder() -> PathBuf {
        let path = std::env::temp_dir().join(format!("stscp-localcopy-{}", crate::site::new_id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn refuses_same_item_and_copy_into_itself() {
        let a = Path::new("/tmp/a");
        assert_eq!(problem(&a.join("x"), &a.join("x"), false).as_deref(), Some("x is already in this folder"));
        assert_eq!(problem(a, &a.join("sub/a"), true).as_deref(), Some("a cannot be copied into itself"));
        // A sibling whose name starts the same is not inside.
        assert_eq!(problem(a, Path::new("/tmp/ab/a"), true), None);
        assert_eq!(problem(&a.join("x"), Path::new("/tmp/b/x"), false), None);
    }

    #[test]
    fn copies_file_and_keeps_modification_time() {
        let root = folder();
        let source = root.join("left/a.txt");
        write(&source, "hello");
        let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        fs::OpenOptions::new().write(true).open(&source).unwrap().set_modified(old).unwrap();
        let destination = root.join("right/a.txt");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        copy(&source, &destination, &[]).unwrap();
        assert_eq!(read(&destination), "hello");
        let modified: SystemTime = fs::metadata(&destination).unwrap().modified().unwrap();
        assert_eq!(modified.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_600_000_000);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replaces_file_without_leaving_temporary_copies() {
        let root = folder();
        let (source, destination) = (root.join("left/a.txt"), root.join("right/a.txt"));
        write(&source, "new");
        write(&destination, "old content");
        copy(&source, &destination, &[]).unwrap();
        assert_eq!(read(&destination), "new");
        let names: Vec<_> = fs::read_dir(root.join("right")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("a.txt")]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn merges_folders_and_skips_excluded_names() {
        let root = folder();
        let (source, destination) = (root.join("left/site"), root.join("right/site"));
        write(&source.join("index.html"), "1");
        write(&source.join("css/main.css"), "2");
        write(&source.join("node_modules/lib.js"), "x");
        write(&destination.join("extra.txt"), "keep");
        write(&destination.join("index.html"), "old");
        copy(&source, &destination, &["node_modules".to_string()]).unwrap();
        assert_eq!(read(&destination.join("index.html")), "1");
        assert_eq!(read(&destination.join("css/main.css")), "2");
        assert_eq!(read(&destination.join("extra.txt")), "keep");
        assert!(!destination.join("node_modules").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copies_links_as_links() {
        let root = folder();
        let source = root.join("left/link");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("missing-target", &source).unwrap();
        let destination = root.join("right/link");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        copy(&source, &destination, &[]).unwrap();
        assert_eq!(fs::read_link(&destination).unwrap(), PathBuf::from("missing-target"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn same_folder_under_another_name_is_refused() {
        let root = folder();
        let docs = root.join("docs");
        write(&docs.join("a.txt"), "only copy");
        std::os::unix::fs::symlink(&docs, root.join("docs-link")).unwrap();
        let source = docs.join("a.txt");
        let destination = root.join("docs-link/a.txt");
        assert_eq!(problem(&source, &destination, false).as_deref(), Some("a.txt is already in this folder"));
        assert!(copy(&source, &destination, &[]).is_err());
        // A hard link is the same file too.
        fs::hard_link(&source, root.join("hard.txt")).unwrap();
        assert!(problem(&source, &root.join("hard.txt"), false).is_some());
        assert_eq!(read(&source), "only copy");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_into_itself_is_refused_through_links_and_by_copy() {
        let root = folder();
        let a = root.join("a");
        write(&a.join("f"), "1");
        fs::create_dir_all(a.join("deep/b")).unwrap();
        // A link elsewhere that leads into the folder's own subtree.
        std::os::unix::fs::symlink(a.join("deep"), root.join("shortcut")).unwrap();
        assert_eq!(problem(&a, &root.join("shortcut/b/a"), true).as_deref(), Some("a cannot be copied into itself"));
        // Compare & Sync calls `copy` directly: left /a, right /a/deep/b would copy /a into /a/deep/b/a.
        assert!(copy(&a, &a.join("deep/b/a"), &[]).is_err());
        assert!(!a.join("deep/b/a").exists());
        assert!(contains(&a, &root.join("shortcut/b")));
        assert!(!contains(&a.join("deep"), &a));
        // A link to the folder is copied as a link, not into itself.
        std::os::unix::fs::symlink(&a, root.join("link-to-a")).unwrap();
        assert_eq!(problem(&root.join("link-to-a"), &a.join("link-to-a"), true), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_over_file_fails() {
        let root = folder();
        let (source, destination) = (root.join("left/x"), root.join("right/x"));
        write(&source.join("a"), "1");
        write(&destination, "file");
        assert!(copy(&source, &destination, &[]).is_err());
        assert_eq!(read(&destination), "file");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn move_is_rename_only_when_nothing_is_in_the_way() {
        let root = folder();
        let (source, destination) = (root.join("left/a.txt"), root.join("right/a.txt"));
        write(&source, "a");
        write(&destination, "b");
        assert!(!rename_if_possible(&source, &destination));
        fs::remove_file(&destination).unwrap();
        assert!(rename_if_possible(&source, &destination));
        assert_eq!(read(&destination), "a");
        assert!(!source.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
