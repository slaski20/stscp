// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// Continuing an interrupted file transfer (port of `ssh/resume.rs`). `scp` cannot, so the missing
/// end of the file travels as a `tail | cat >>` stream. That happens only when SHA-256 shows that
/// the part already there is the beginning of the source; otherwise nothing is changed and the
/// caller starts over.
extension SSHSession {
    /// `$1` is the file, `$2` how many bytes from its start to hash.
    private static let prefixScript = #"""
        [ -f "$1" ] || exit 1
        if command -v sha256sum >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | sha256sum)
        elif command -v shasum >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | shasum -a 256)
        elif command -v sha256 >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | sha256 -q)
        else exit 9; fi || exit 1
        printf '%.64s\n' "$r"
        """#

    private static let appendScript = #"cat >> "$1""#

    /// Mode and modification time, which `scp -p` would have set (GNU and BSD `touch`).
    private static let stampScript = #"""
        chmod "$2" "$1"
        touch -d "@$3" -- "$1" 2>/dev/null || touch -t "$(date -r "$3" +%Y%m%d%H%M.%S)" -- "$1"
        """#

    private static let modeScript = #"stat -L -c '%a %Y' -- "$1" 2>/dev/null || stat -L -f '%Lp %m' -- "$1""#

    /// The size of the file itself, also behind a link (`fileSize` would measure the link).
    private static let sizeScript = #"[ -f "$1" ] && wc -c < "$1""#

    private struct LocalFile {
        let size: Int64
        let mode: Int
        let modified: Int
        let isDirectory: Bool

        /// `nil` when there is nothing at `path`; follows links.
        init?(_ path: String) {
            var info = stat()
            guard stat(path, &info) == 0 else { return nil }
            size = Int64(info.st_size)
            mode = Int(info.st_mode) & 0o777
            modified = info.st_mtimespec.tv_sec
            isDirectory = info.st_mode & S_IFMT == S_IFDIR
        }
    }

    private func runScript(_ script: String, _ arguments: String...) async throws -> ProcessResult {
        let (stage, environment) = try remoteStage(["/bin/sh", "-c", script, "sh"] + arguments)
        return try await runCommand(stage.executable, stage.arguments, environment)
    }

    /// SHA-256 of the first `count` bytes; `nil` when the server cannot compute it.
    private func sha256(ofFirst count: Int64, of path: String) async throws -> String? {
        let result = try await runScript(Self.prefixScript, path, String(count))
        let hash = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return result.exitCode == 0 && hash.count == 64 ? hash : nil
    }

    private func contentSize(of path: String) async throws -> Int64? {
        let result = try await runScript(Self.sizeScript, path)
        guard result.exitCode == 0 else { return nil }
        return Int64(result.stdout.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private func check(_ results: [ProcessResult], _ fallback: String) throws {
        let failed = results.filter { $0.exitCode != 0 }
        // The side that broke the stream explains itself; the other one just ends.
        let telling = failed.first { !$0.stderr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if let result = telling ?? failed.first { throw failure(result, fallback) }
    }

    /// Completes a partial upload. Returns how many bytes were already there, or `nil` when the
    /// upload has to start over.
    func resumeUpload(localPath: String, remotePath: String) async throws -> Int64? {
        guard let local = LocalFile(localPath) else { throw SSHError.commandFailed("Cannot read \(localPath).") }
        if try await itemKinds([remotePath]).first == .directory { throw Self.folderInTheWay(remotePath) }
        guard let present = try await contentSize(of: remotePath), present >= 1, present <= local.size,
              let remoteHash = try await sha256(ofFirst: present, of: remotePath),
              try await TransferQueue.localSHA256(URL(fileURLWithPath: localPath), first: present) == remoteHash
        else { return nil }
        if present < local.size {
            let tail = PipelineStage(executable: "/usr/bin/tail", arguments: ["-c", "+\(present + 1)", "--", localPath])
            let (append, environment) = try remoteStage(["/bin/sh", "-c", Self.appendScript, "sh", remotePath])
            let (produced, consumed) = try await runPipeline(tail, [:], append, environment)
            try check([produced, consumed], "Upload failed.")
        }
        // The content is what matters; a server that refuses the time stamp keeps its own.
        _ = try await runScript(Self.stampScript, remotePath, String(local.mode, radix: 8), String(local.modified))
        return present
    }

    /// Completes a partial download; see `resumeUpload`.
    func resumeDownload(remotePath: String, localPath: String) async throws -> Int64? {
        guard let local = LocalFile(localPath) else { return nil }
        if local.isDirectory { throw Self.folderInTheWay(localPath) }
        let present = local.size
        guard let total = try await contentSize(of: remotePath), present >= 1, present <= total,
              let remoteHash = try await sha256(ofFirst: present, of: remotePath),
              try await TransferQueue.localSHA256(URL(fileURLWithPath: localPath), first: present) == remoteHash
        else { return nil }
        if present < total {
            let (tail, environment) = try remoteStage(["tail", "-c", "+\(present + 1)", "--", remotePath])
            let append = PipelineStage(executable: "/bin/sh", arguments: ["-c", Self.appendScript, "sh", localPath])
            let (produced, consumed) = try await runPipeline(tail, environment, append, [:])
            try check([produced, consumed], "Download failed.")
        }
        let stamp = try await runScript(Self.modeScript, remotePath)
        let words = stamp.stdout.split(whereSeparator: \.isWhitespace)
        if stamp.exitCode == 0, words.count >= 2, let mode = Int(words[0], radix: 8), let modified = Double(words[1]) {
            try? FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: modified),
                                                    .posixPermissions: mode & 0o777], ofItemAtPath: localPath)
        }
        return present
    }

    private static func folderInTheWay(_ path: String) -> SSHError {
        .commandFailed("\(path) is a folder now, so the file cannot go there.")
    }
}
