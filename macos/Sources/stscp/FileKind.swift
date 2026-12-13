// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// What kind of file a name suggests, for the icon in the panels (`file_kind.rs` on Linux).
/// Only the name is looked at; nothing is read.
enum FileKind: String, CaseIterable, Sendable {
    case image, archive, script, config, key, audio, video, document, other

    private static let extensions: [(FileKind, Set<String>)] = [
        (.image, ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "svg", "ico", "heic", "heif", "avif", "psd", "raw"]),
        (.archive, ["zip", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "lz", "lzma", "7z", "rar", "deb", "rpm",
                    "dmg", "iso", "jar", "war", "apk", "pkg", "cab"]),
        (.script, ["sh", "bash", "zsh", "fish", "ksh", "csh", "py", "rb", "pl", "php", "ps1", "bat", "cmd", "command", "lua", "js",
                   "mjs", "cjs", "ts", "tcl"]),
        (.config, ["conf", "cfg", "cnf", "ini", "toml", "yaml", "yml", "json", "xml", "env", "properties", "plist", "service",
                   "timer", "socket", "mount", "rules", "htaccess", "config"]),
        (.key, ["pem", "key", "crt", "cer", "der", "p12", "pfx", "pub", "csr", "gpg", "asc", "kdbx", "ppk"]),
        (.audio, ["mp3", "wav", "flac", "ogg", "oga", "m4a", "aac", "opus", "aif", "aiff", "wma", "mid", "midi"]),
        (.video, ["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "flv", "mpg", "mpeg", "3gp"]),
        (.document, ["pdf", "doc", "docx", "odt", "rtf", "md", "markdown", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp",
                     "epub", "pages", "numbers"]),
    ]

    /// Whole names (lowercase) that say more than their extension.
    private static let names: [String: FileKind] = [
        "makefile": .script, "gnumakefile": .script, "dockerfile": .script, "containerfile": .script,
        "vagrantfile": .script, "jenkinsfile": .script,
        ".bashrc": .config, ".bash_profile": .config, ".profile": .config, ".zshrc": .config, ".zprofile": .config,
        ".vimrc": .config, ".gitconfig": .config, ".gitignore": .config, ".editorconfig": .config, ".htaccess": .config,
        ".npmrc": .config, "crontab": .config, "fstab": .config, "hosts": .config, "sshd_config": .config,
        "ssh_config": .config, "sudoers": .config,
        "id_rsa": .key, "id_dsa": .key, "id_ecdsa": .key, "id_ed25519": .key, "authorized_keys": .key, "known_hosts": .key,
    ]

    static func of(_ name: String) -> FileKind {
        let lower = name.lowercased()
        if let kind = names[lower] { return kind }
        if lower == ".env" || lower.hasPrefix(".env.") { return .config }
        // A leading dot starts a hidden name, not an extension.
        guard let dot = lower.lastIndex(of: "."), dot > lower.startIndex else { return .other }
        let ext = String(lower[lower.index(after: dot)...])
        return extensions.first { $0.1.contains(ext) }?.0 ?? .other
    }

    /// An SF Symbol available on macOS 13.
    var systemImage: String {
        switch self {
        case .image: return "photo"
        case .archive: return "archivebox"
        case .script: return "terminal"
        case .config: return "gearshape"
        case .key: return "key"
        case .audio: return "music.note"
        case .video: return "film"
        case .document: return "doc.richtext"
        case .other: return "doc"
        }
    }
}
