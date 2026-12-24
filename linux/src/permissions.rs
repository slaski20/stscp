// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Unix permission bits for the Permissions dialog (chmod) on both panels: parsing the `ls -l`
//! column, the octal and symbolic forms, and the script that changes them on the server.
//! Port of `FilePermissions.swift`.

/// The 12 bits `chmod` sets: setuid, setgid, sticky and rwx for owner, group and others.
pub const MASK: u32 = 0o7777;

const SPECIALS: [u32; 3] = [0o4000, 0o2000, 0o1000];

/// One item the dialog changes, with the mode it has now (kept for Undo).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub mode: u32,
    pub is_directory: bool,
}

/// Parses an `ls -l` mode such as `drwxr-sr-t` or `-rw-r--r--@`; `None` if malformed.
pub fn parse_symbolic(text: &str) -> Option<u32> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 10 {
        return None;
    }
    let mut mode = 0;
    for (triple, &special) in SPECIALS.iter().enumerate() {
        let base = 1 + triple * 3;
        let shift = (2 - triple) * 3;
        match chars[base] {
            'r' => mode |= 4 << shift,
            '-' => {}
            _ => return None,
        }
        match chars[base + 1] {
            'w' => mode |= 2 << shift,
            '-' => {}
            _ => return None,
        }
        let (set, unset) = if triple == 2 { ('t', 'T') } else { ('s', 'S') };
        match chars[base + 2] {
            'x' => mode |= 1 << shift,
            '-' => {}
            c if c == set => mode |= (1 << shift) | special,
            c if c == unset => mode |= special,
            _ => return None,
        }
    }
    Some(mode)
}

/// Parses 1–4 octal digits (e.g. `755`, `0644`, `2775`); `None` otherwise.
pub fn parse_octal(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 4 || !trimmed.chars().all(|c| ('0'..='7').contains(&c)) {
        return None;
    }
    u32::from_str_radix(trimmed, 8).ok()
}

/// `755`, or four digits when setuid, setgid or sticky is set (`2775`).
pub fn octal(mode: u32) -> String {
    let value = mode & MASK;
    if value > 0o777 { format!("{value:04o}") } else { format!("{value:03o}") }
}

/// `rwxr-xr-x`, with `s`/`S` and `t`/`T` for the special bits, like `ls -l`.
pub fn symbolic(mode: u32) -> String {
    let mut text = String::new();
    for (triple, &special) in SPECIALS.iter().enumerate() {
        let shift = (2 - triple) * 3;
        text.push(if mode & (4 << shift) != 0 { 'r' } else { '-' });
        text.push(if mode & (2 << shift) != 0 { 'w' } else { '-' });
        let execute = mode & (1 << shift) != 0;
        let (set, unset) = if triple == 2 { ('t', 'T') } else { ('s', 'S') };
        text.push(match (mode & special != 0, execute) {
            (true, true) => set,
            (true, false) => unset,
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    text
}

/// Five octal digits for `chmod`: GNU chmod keeps setgid on folders for shorter numbers,
/// so a leading `0` is what clears it.
pub fn chmod_argument(mode: u32) -> String {
    format!("{:05o}", mode & MASK)
}

/// Takes `mode path` pairs and prints one line per pair: `o` changed, `m` the item is gone,
/// `f` failed (the reason goes to stderr), `n <mode>` chmod reported success but the item
/// still has `<mode>` (file systems without Unix permissions, such as SMB shares, NTFS or FAT,
/// accept chmod and ignore it). `chmod --` ends the options before the mode, so paths starting
/// with `-` are safe with GNU and BSD chmod alike; GNU/BusyBox `stat -c` or BSD `stat -f`
/// reads the mode back, and the check is skipped when neither works.
pub const CHMOD_SCRIPT: &str = r#"while [ "$#" -ge 2 ]; do
  if err=$(chmod -- "$1" "$2" 2>&1); then
    now=$(stat -c %a -- "$2" 2>/dev/null || stat -f %Lp -- "$2" 2>/dev/null)
    case "$now" in
      ''|*[!0-7]*) echo o ;;
      *) if [ "$((0$now))" -eq "$(($1))" ]; then echo o; else echo "n $now"; fi ;;
    esac
  elif [ ! -e "$2" ] && [ ! -L "$2" ]; then echo m
  else echo f; printf '%s\n' "$err" >&2
  fi
  shift 2
done
exit 0"#;

/// The reason shown when the server accepted chmod but the item kept `now` (octal digits).
pub fn not_kept_message(now: &str) -> String {
    format!(
        "The server accepted the change, but the permissions are still {now}: this file system does not \
         keep Unix permissions (for example a Windows/SMB share, NTFS or FAT disk); its mount or share \
         settings decide them."
    )
}

/// The dialog's text about the items, e.g. “Permissions of notes.txt.”
pub fn message(names: &[String], skipped_links: usize) -> String {
    let mut text = match names {
        [one] => format!("Permissions of {one}."),
        _ => format!(
            "The {} selected items all get the same permissions (shown: {}).",
            names.len(),
            names.first().map(String::as_str).unwrap_or("")
        ),
    };
    match skipped_links {
        0 => {}
        1 => text.push_str(" One symbolic link is left out: chmod would change its target."),
        n => text.push_str(&format!(" {n} symbolic links are left out: chmod would change their targets.")),
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `CHMOD_SCRIPT` with `sh`; `fake_chmod` puts a `chmod` first in PATH that succeeds
    /// without changing anything, like on an SMB share.
    fn run_script(pairs: &[(&str, &str)], fake_chmod: bool) -> (String, String) {
        use std::os::unix::fs::PermissionsExt;
        let bin = std::env::temp_dir().join(format!("stscp-fake-chmod-{}", crate::site::new_id()));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("chmod"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(bin.join("chmod"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let path = if fake_chmod { format!("{}:{path}", bin.display()) } else { path };
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", CHMOD_SCRIPT, "sh"]).env("PATH", path);
        for (mode, file) in pairs {
            command.args([mode, file]);
        }
        let output = command.output().unwrap();
        std::fs::remove_dir_all(&bin).ok();
        (String::from_utf8_lossy(&output.stdout).into_owned(), String::from_utf8_lossy(&output.stderr).into_owned())
    }

    #[test]
    fn chmod_script_reports_modes_the_file_system_did_not_keep() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("stscp-chmod-script-{}", crate::site::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("-a file.txt");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let file = file.to_string_lossy().into_owned();

        let (out, _) = run_script(&[(&chmod_argument(0o600), &file)], false);
        assert_eq!(out, "o\n");
        let (out, _) = run_script(&[(&chmod_argument(0o640), &file), (&chmod_argument(0o600), &file)], true);
        assert_eq!(out, "n 600\no\n");
        assert!(not_kept_message("600").contains("still 600"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parses_ls_modes() {
        assert_eq!(parse_symbolic("drwxr-xr-x"), Some(0o755));
        assert_eq!(parse_symbolic("-rw-r--r--@"), Some(0o644));
        assert_eq!(parse_symbolic("-rw-r--r--+"), Some(0o644));
        assert_eq!(parse_symbolic("drwxrwsr-t"), Some(0o3775));
        assert_eq!(parse_symbolic("-rwSr--r-T"), Some(0o5644));
        assert_eq!(parse_symbolic("----------"), Some(0));
        assert_eq!(parse_symbolic("drwx"), None);
        assert_eq!(parse_symbolic("-rwzr--r--"), None);
    }

    #[test]
    fn octal_and_symbolic_round_trip() {
        for mode in [0, 0o644, 0o755, 0o700, 0o2775, 0o1777, 0o4755, 0o6000] {
            assert_eq!(parse_octal(&octal(mode)), Some(mode));
            assert_eq!(parse_symbolic(&format!("-{}", symbolic(mode))), Some(mode));
        }
        assert_eq!(octal(0o644), "644");
        assert_eq!(octal(0o7), "007");
        assert_eq!(octal(0o2775), "2775");
        assert_eq!(symbolic(0o1777), "rwxrwxrwt");
        assert_eq!(symbolic(0o2644), "rw-r-Sr--");
    }

    #[test]
    fn rejects_bad_octal() {
        for text in ["", "8", "0755x", "12345", "-1", "7 5"] {
            assert_eq!(parse_octal(text), None, "{text}");
        }
        assert_eq!(parse_octal(" 0755 "), Some(0o755));
        assert_eq!(parse_octal("7"), Some(0o7));
    }

    #[test]
    fn chmod_argument_has_five_digits() {
        assert_eq!(chmod_argument(0o755), "00755");
        assert_eq!(chmod_argument(0o2775), "02775");
        assert_eq!(chmod_argument(0o177777), "07777");
    }

    #[test]
    fn message_names_items_and_links() {
        assert_eq!(message(&["a.txt".into()], 0), "Permissions of a.txt.");
        let text = message(&["a".into(), "b".into()], 2);
        assert!(text.starts_with("The 2 selected items"));
        assert!(text.contains("2 symbolic links are left out"));
    }
}
