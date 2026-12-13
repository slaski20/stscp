// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Read-only `find` queries built from fixed fields.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindKind {
    Any,
    File,
    Directory,
}

/// A read-only search (see `SshSession::find`); local searches use the same fields.
#[derive(Clone, Debug, PartialEq)]
pub struct FindQuery {
    /// Absolute folder to search in; it is not reported itself.
    pub path: String,
    /// Glob patterns matched against names; any one may match. Empty matches everything.
    pub name_patterns: Vec<String>,
    /// Names (globs) of files or folders skipped entirely, e.g. `.git`, `node_modules`.
    pub exclude_names: Vec<String>,
    pub kind: FindKind,
    pub modified_within_minutes: Option<u64>,
    pub modified_older_than_minutes: Option<u64>,
    /// 1 searches only the folder itself.
    pub max_depth: u32,
    /// Only files larger than this many bytes. A size filter limits the search to files.
    pub larger_than_bytes: Option<u64>,
    /// Only files smaller than this many bytes.
    pub smaller_than_bytes: Option<u64>,
}

impl FindQuery {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            name_patterns: Vec::new(),
            exclude_names: Vec::new(),
            kind: FindKind::Any,
            modified_within_minutes: None,
            modified_older_than_minutes: None,
            max_depth: 5,
            larger_than_bytes: None,
            smaller_than_bytes: None,
        }
    }

    fn has_size_filter(&self) -> bool {
        self.larger_than_bytes.is_some() || self.smaller_than_bytes.is_some()
    }

    /// The search criteria as a `find` command line to show the user; arguments are quoted
    /// only where a shell would need it. The app runs `expression()` itself, never this text.
    pub fn display_command(&self) -> String {
        let criteria = self.criteria();
        let mut words = vec!["find".to_string()];
        words.extend(criteria.iter().map(|a| display_quote(a)));
        words.join(" ")
    }

    /// `find` arguments; the path must be absolute so it cannot be read as an option.
    pub fn expression(&self) -> Vec<String> {
        let mut args = self.criteria();
        args.extend(strings(&["-exec", "/bin/ls", "-ldn", "--", "{}", "+"]));
        args
    }

    /// Everything of `expression()` but the final listing of each match.
    fn criteria(&self) -> Vec<String> {
        let mut args = strings(&[&self.path, "-mindepth", "1", "-maxdepth", &self.max_depth.max(1).to_string()]);
        let either = |args: &mut Vec<String>, names: &[String]| {
            args.push("(".into());
            for (index, name) in names.iter().enumerate() {
                if index > 0 {
                    args.push("-o".into());
                }
                args.extend(["-name".to_string(), name.clone()]);
            }
            args.push(")".into());
        };
        if !self.exclude_names.is_empty() {
            either(&mut args, &self.exclude_names);
            args.extend(strings(&["-prune", "-o"]));
        }
        // Folder sizes say nothing about their contents, so a size filter means files.
        match (self.kind, self.has_size_filter()) {
            (FindKind::File, _) | (_, true) => args.extend(strings(&["-type", "f"])),
            (FindKind::Directory, false) => args.extend(strings(&["-type", "d"])),
            (FindKind::Any, false) => {}
        }
        if !self.name_patterns.is_empty() {
            either(&mut args, &self.name_patterns);
        }
        // `c` counts bytes in GNU and BSD find alike: +N is more than N, -N less than N.
        if let Some(bytes) = self.larger_than_bytes {
            args.extend(["-size".to_string(), format!("+{bytes}c")]);
        }
        if let Some(bytes) = self.smaller_than_bytes {
            args.extend(["-size".to_string(), format!("-{bytes}c")]);
        }
        if let Some(minutes) = self.modified_within_minutes {
            args.extend(["-mmin".to_string(), format!("-{minutes}")]);
        }
        if let Some(minutes) = self.modified_older_than_minutes {
            args.extend(["-mmin".to_string(), format!("+{minutes}")]);
        }
        args
    }
}

/// Quotes a word for display only when a shell would otherwise change it.
fn display_quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+=:,@%".contains(c));
    if plain { word.to_string() } else { shell_escape(word) }
}
