// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! What kind of file a name suggests, for the icon in the panels (port of `FileKind.swift`).
//! Only the name is looked at; nothing is read.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Archive,
    Script,
    Config,
    Key,
    Audio,
    Video,
    Document,
    Other,
}

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "svg", "ico", "heic", "heif", "avif", "psd", "raw"];
const ARCHIVES: &[&str] = &[
    "zip", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "lz", "lzma", "7z", "rar", "deb", "rpm", "dmg", "iso",
    "jar", "war", "apk", "pkg", "cab",
];
const SCRIPTS: &[&str] = &["sh", "bash", "zsh", "fish", "ksh", "csh", "py", "rb", "pl", "php", "ps1", "bat", "cmd", "command", "lua", "js", "mjs", "cjs", "ts", "tcl"];
const CONFIGS: &[&str] = &[
    "conf", "cfg", "cnf", "ini", "toml", "yaml", "yml", "json", "xml", "env", "properties", "plist", "service", "timer", "socket",
    "mount", "rules", "htaccess", "config",
];
const KEYS: &[&str] = &["pem", "key", "crt", "cer", "der", "p12", "pfx", "pub", "csr", "gpg", "asc", "kdbx", "ppk"];
const AUDIO: &[&str] = &["mp3", "wav", "flac", "ogg", "oga", "m4a", "aac", "opus", "aif", "aiff", "wma", "mid", "midi"];
const VIDEO: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "flv", "mpg", "mpeg", "3gp"];
const DOCUMENTS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "rtf", "md", "markdown", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub", "pages", "numbers",
];

/// Whole names (lowercase) that say more than their extension.
const NAMES: &[(&str, FileKind)] = &[
    ("makefile", FileKind::Script),
    ("gnumakefile", FileKind::Script),
    ("dockerfile", FileKind::Script),
    ("containerfile", FileKind::Script),
    ("vagrantfile", FileKind::Script),
    ("jenkinsfile", FileKind::Script),
    (".bashrc", FileKind::Config),
    (".bash_profile", FileKind::Config),
    (".profile", FileKind::Config),
    (".zshrc", FileKind::Config),
    (".zprofile", FileKind::Config),
    (".vimrc", FileKind::Config),
    (".gitconfig", FileKind::Config),
    (".gitignore", FileKind::Config),
    (".editorconfig", FileKind::Config),
    (".htaccess", FileKind::Config),
    (".npmrc", FileKind::Config),
    ("crontab", FileKind::Config),
    ("fstab", FileKind::Config),
    ("hosts", FileKind::Config),
    ("sshd_config", FileKind::Config),
    ("ssh_config", FileKind::Config),
    ("sudoers", FileKind::Config),
    ("id_rsa", FileKind::Key),
    ("id_dsa", FileKind::Key),
    ("id_ecdsa", FileKind::Key),
    ("id_ed25519", FileKind::Key),
    ("authorized_keys", FileKind::Key),
    ("known_hosts", FileKind::Key),
];

impl FileKind {
    pub fn of(name: &str) -> FileKind {
        let lower = name.to_lowercase();
        if let Some((_, kind)) = NAMES.iter().find(|(n, _)| *n == lower) {
            return *kind;
        }
        if lower == ".env" || lower.starts_with(".env.") {
            return FileKind::Config;
        }
        // A leading dot starts a hidden name, not an extension.
        let Some(dot) = lower.rfind('.').filter(|&i| i > 0) else { return FileKind::Other };
        let extension = &lower[dot + 1..];
        let tables: [(&[&str], FileKind); 8] = [
            (IMAGES, FileKind::Image),
            (ARCHIVES, FileKind::Archive),
            (SCRIPTS, FileKind::Script),
            (CONFIGS, FileKind::Config),
            (KEYS, FileKind::Key),
            (AUDIO, FileKind::Audio),
            (VIDEO, FileKind::Video),
            (DOCUMENTS, FileKind::Document),
        ];
        tables
            .iter()
            .find(|(extensions, _)| extensions.contains(&extension))
            .map(|(_, kind)| *kind)
            .unwrap_or(FileKind::Other)
    }

    /// A symbolic icon from the Adwaita theme.
    pub fn icon_name(self) -> &'static str {
        match self {
            FileKind::Image => "image-x-generic-symbolic",
            FileKind::Archive => "package-x-generic-symbolic",
            FileKind::Script => "application-x-executable-symbolic",
            FileKind::Config => "emblem-system-symbolic",
            FileKind::Key => "application-certificate-symbolic",
            FileKind::Audio => "audio-x-generic-symbolic",
            FileKind::Video => "video-x-generic-symbolic",
            FileKind::Document => "x-office-document-symbolic",
            FileKind::Other => "text-x-generic-symbolic",
        }
    }

    /// The name used in `testdata/file-kinds.json`.
    #[cfg(test)]
    fn label(self) -> &'static str {
        match self {
            FileKind::Image => "image",
            FileKind::Archive => "archive",
            FileKind::Script => "script",
            FileKind::Config => "config",
            FileKind::Key => "key",
            FileKind::Audio => "audio",
            FileKind::Video => "video",
            FileKind::Document => "document",
            FileKind::Other => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORPUS: &str = include_str!("../../testdata/file-kinds.json");

    #[test]
    fn shared_corpus_gives_each_name_its_kind() {
        let corpus: serde_json::Value = serde_json::from_str(CORPUS).unwrap();
        let cases = corpus["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let (name, kind) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
            assert_eq!(FileKind::of(name).label(), kind, "{name}");
        }
    }

    #[test]
    fn every_kind_has_an_icon() {
        for kind in [FileKind::Image, FileKind::Archive, FileKind::Script, FileKind::Config, FileKind::Key, FileKind::Audio,
                     FileKind::Video, FileKind::Document, FileKind::Other] {
            assert!(kind.icon_name().ends_with("-symbolic"));
        }
    }
}
