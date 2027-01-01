// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The server trash (`~/.stscp-trash`): moving items in, restoring them, emptying it.

use super::*;

/// The server trash, relative to the remote home folder.
pub const TRASH_FOLDER: &str = ".stscp-trash";

/// What happened to one item sent to the server trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrashOutcome {
    /// Moved into the trash; the item now lives at this path.
    Trashed(String),
    /// The item was already inside the trash, so it was deleted for good.
    Removed,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored,
    /// Something new already uses the original path; the trashed item stays where it is.
    TargetExists,
    /// The item is no longer in the trash (the trash was emptied).
    Missing,
    Failed(String),
}

/// `$1` is the batch folder name, the rest are the paths. Prints `t<folder>` (moved into that
/// folder), `r` (was inside the trash, deleted) or `f` (failed) per path.
pub(super) const TRASH_SCRIPT: &str = r#"h=${HOME%/}; case $h in /?*) ;; *) echo 'The remote home folder is unknown.' >&2; exit 3;; esac
t="$h/.stscp-trash"; b="$t/$1"; shift; umask 077; i=0
for p do
  i=$((i+1))
  case $p in "$t"|"$t"/*) if rm -rf -- "$p"; then echo r; else echo f; fi; continue;; esac
  if [ ! -e "$p" ] && [ ! -L "$p" ]; then printf 'No such item: %s\n' "$p" >&2; echo f; continue; fi
  if mkdir -p -- "$b/$i" && mv -- "$p" "$b/$i/"; then printf 't%s\n' "$b/$i"; else echo f; fi
done"#;

/// Pairs of `trashed original`. Prints `o` (restored), `e` (original exists), `m` (gone from the
/// trash) or `f` (failed) per pair; emptied batch folders are removed.
pub(super) const RESTORE_SCRIPT: &str = r#"while [ $# -gt 1 ]; do
  s=$1; d=$2; shift 2
  if [ -e "$d" ] || [ -L "$d" ]; then echo e
  elif [ ! -e "$s" ] && [ ! -L "$s" ]; then echo m
  elif mv -- "$s" "$d"; then echo o; rmdir -- "${s%/*}" "${s%/*/*}" 2>/dev/null
  else echo f; fi
done
exit 0"#;

/// A sortable, unique folder name per delete, e.g. `20261124-153012-1a2b3c4d`.
pub(super) fn trash_batch_name() -> String {
    let stamp = gtk::glib::DateTime::now_local()
        .ok()
        .and_then(|d| d.format("%Y%m%d-%H%M%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "batch".into());
    let random: String = new_id().chars().filter(char::is_ascii_hexdigit).take(8).collect();
    format!("{stamp}-{}", random.to_lowercase())
}

impl SshSession {
    /// Moves items into the server trash (`~/.stscp-trash/<batch>/<n>/<name>`) with `mv`, so a
    /// delete can be undone. Items already inside the trash are removed for good. Paths travel as
    /// positional arguments to `/bin/sh`, never as shell text; one outcome per path, in order.
    pub fn move_to_trash(&self, paths: &[String]) -> Result<Vec<TrashOutcome>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let batch = trash_batch_name();
        let mut args = vec!["/bin/sh", "-c", TRASH_SCRIPT, "sh", batch.as_str()];
        args.extend(paths.iter().map(String::as_str));
        let result = self.run_remote(&args)?;
        let lines: Vec<&str> = result.stdout.split('\n').filter(|l| !l.is_empty()).collect();
        if result.exit_code != 0 || lines.len() != paths.len() {
            return Err(failure(&result, "Cannot move the items to the server trash."));
        }
        let reason = result.stderr.trim();
        Ok(lines
            .into_iter()
            .zip(paths)
            .map(|(line, path)| match line.strip_prefix('t') {
                Some(folder) if folder.starts_with('/') => {
                    TrashOutcome::Trashed(remote_path::join(folder, &remote_path::name(path)))
                }
                _ if line == "r" => TrashOutcome::Removed,
                _ => TrashOutcome::Failed(if reason.is_empty() {
                    format!("Cannot move {path} to the server trash.")
                } else {
                    format!("Cannot move {path} to the server trash: {reason}")
                }),
            })
            .collect())
    }

    /// Moves trashed items back (`trashed → original`), never over an item that exists again,
    /// and removes the emptied batch folders. One outcome per pair, in order.
    pub fn restore_from_trash(&self, items: &[(String, String)]) -> Result<Vec<RestoreOutcome>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["/bin/sh", "-c", RESTORE_SCRIPT, "sh"];
        for (trashed, original) in items {
            args.push(trashed);
            args.push(original);
        }
        let result = self.run_remote(&args)?;
        let lines: Vec<&str> = result.stdout.split('\n').filter(|l| !l.is_empty()).collect();
        if result.exit_code != 0 || lines.len() != items.len() {
            return Err(failure(&result, "Cannot restore the items from the server trash."));
        }
        let reason = result.stderr.trim().to_string();
        Ok(lines
            .into_iter()
            .map(|line| match line {
                "o" => RestoreOutcome::Restored,
                "e" => RestoreOutcome::TargetExists,
                "m" => RestoreOutcome::Missing,
                _ => RestoreOutcome::Failed(reason.clone()),
            })
            .collect())
    }

    /// Permanently deletes everything in the server trash.
    pub fn empty_trash(&self) -> Result<()> {
        let script = "case $HOME in /?*) ;; *) echo 'The remote home folder is unknown.' >&2; exit 3;; esac; \
                      rm -rf -- \"$HOME/.stscp-trash\"";
        self.run_checked(&["/bin/sh", "-c", script, "sh"], "Cannot empty the server trash.")
    }
}
