// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// Copies between two local panels ("This Mac" in the right panel; port of `local_copy.rs`).
/// Existing folders are merged; an existing file is replaced only after the new copy is complete
/// under a temporary name next to it, so a failed copy never leaves half a file in its place.
/// Symbolic links are copied as links. Copies keep their modification time.
enum LocalCopy {
    struct Failure: LocalizedError, Equatable {
        let message: String
        var errorDescription: String? { message }
    }

    /// A file or folder on disk, whatever name it is reached by.
    struct Identity: Equatable {
        let device: Int64
        let inode: UInt64

        /// `followLinks` false: the item itself, as `lstat` sees it.
        init?(_ path: String, followLinks: Bool) {
            var info = stat()
            guard (followLinks ? stat(path, &info) : lstat(path, &info)) == 0 else { return nil }
            device = Int64(info.st_dev)
            inode = UInt64(info.st_ino)
        }
    }

    /// Whether `folder` is `path` or one of its parents. Compared by device and inode after
    /// resolving links, so another name for the same folder (a link, /tmp and /private/tmp,
    /// other letter case) counts too.
    static func contains(_ folder: URL, _ path: URL) -> Bool {
        guard let target = Identity(folder.path, followLinks: true),
              let resolved = realpath(path.path, nil) else { return false }
        var current = String(cString: resolved)
        free(resolved)
        while true {
            if Identity(current, followLinks: true) == target { return true }
            let parent = (current as NSString).deletingLastPathComponent
            if parent == current || parent.isEmpty { return false }
            current = parent
        }
    }

    /// Why `source` cannot be copied to `destination`, or nil when it can. The same item under
    /// another name (a linked folder, other letter case, a hard link) is refused too: copying it
    /// onto itself and then trashing the source of a move would lose it.
    static func problem(source: URL, destination: URL, isDirectory: Bool) -> String? {
        let from = source.standardizedFileURL.path
        let to = destination.standardizedFileURL.path
        let name = source.lastPathComponent
        let sameItem = Identity(from, followLinks: false).map { $0 == Identity(to, followLinks: false) } ?? false
        if from == to || sameItem { return "\(name) is already in this folder" }
        let attributes = try? FileManager.default.attributesOfItem(atPath: from)
        let directory = attributes.map { $0[.type] as? FileAttributeType == .typeDirectory } ?? isDirectory
        let inside = (to + "/").hasPrefix(from + "/") || contains(source, destination.deletingLastPathComponent())
        if directory, inside { return "\(name) cannot be copied into itself" }
        return nil
    }

    /// Whether anything (a dangling symbolic link too) is at `url`.
    static func exists(_ url: URL) -> Bool {
        (try? FileManager.default.attributesOfItem(atPath: url.path)) != nil
    }

    /// Copies a file, link or folder; `exclude` names (globs) are skipped inside folders. Refuses
    /// what `problem` refuses, whoever calls it (the panels, Compare & Sync).
    /// `isCancelled` is asked before each item; a cancelled copy stops with "Cancelled.".
    static func copy(from source: URL, to destination: URL, exclude: [String] = [],
                     isCancelled: @Sendable () -> Bool = { false }) throws {
        if let problem = problem(source: source, destination: destination, isDirectory: false) {
            throw Failure(message: "\(problem). Nothing was copied.")
        }
        try copyTree(from: source, to: destination, exclude: exclude, skip: nil, isCancelled: isCancelled)
    }

    /// `skip`: the top destination folder, never copied into itself even if it turns up inside the
    /// source (it was checked before, but the folders may change meanwhile).
    private static func copyTree(from source: URL, to destination: URL, exclude: [String], skip: Identity?,
                                 isCancelled: @Sendable () -> Bool) throws {
        if isCancelled() { throw Failure(message: "Cancelled.") }
        let fileManager = FileManager.default
        let attributes = try fileManager.attributesOfItem(atPath: source.path)
        if attributes[.type] as? FileAttributeType == .typeDirectory {
            var isDirectory: ObjCBool = false
            if fileManager.fileExists(atPath: destination.path, isDirectory: &isDirectory) {
                guard isDirectory.boolValue else {
                    throw Failure(message: "\(destination.path) is a file, so the folder \(source.lastPathComponent) cannot be merged into it.")
                }
            } else {
                try fileManager.createDirectory(at: destination, withIntermediateDirectories: false)
            }
            let skip = skip ?? Identity(destination.path, followLinks: true)
            for name in try fileManager.contentsOfDirectory(atPath: source.path).sorted() {
                if exclude.contains(where: { AIExclusions.glob($0, name) }) { continue }
                let child = source.appendingPathComponent(name)
                if let skip, Identity(child.path, followLinks: false) == skip { continue }
                try copyTree(from: child, to: destination.appendingPathComponent(name), exclude: exclude, skip: skip,
                             isCancelled: isCancelled)
            }
            if let modified = attributes[.modificationDate] {
                try? fileManager.setAttributes([.modificationDate: modified], ofItemAtPath: destination.path)
            }
            return
        }
        guard exists(destination) else {
            try fileManager.copyItem(at: source, to: destination)
            return
        }
        let tag = UUID().uuidString.prefix(8).lowercased()
        let temporary = destination.deletingLastPathComponent()
            .appendingPathComponent(".\(destination.lastPathComponent).stscp-\(tag)")
        try fileManager.copyItem(at: source, to: temporary)
        // rename(2) replaces the old file in one step.
        guard rename(temporary.path, destination.path) == 0 else {
            let code = errno
            try? fileManager.removeItem(at: temporary)
            throw Failure(message: "\(destination.path): \(String(cString: strerror(code)))")
        }
    }

    /// A move within one volume is a rename when nothing is in the way. Returns false when the
    /// item has to be copied instead (another volume, or the destination exists).
    static func renameIfPossible(from source: URL, to destination: URL) -> Bool {
        guard !exists(destination) else { return false }
        return rename(source.path, destination.path) == 0
    }
}
