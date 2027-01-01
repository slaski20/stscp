// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

/// "This Mac" in the right panel: copies between two local folders. Same cases as `local_copy.rs`.
struct LocalCopyTests {
    private func makeFolder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("stscp-localcopy-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func write(_ text: String, to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func read(_ url: URL) throws -> String {
        String(decoding: try Data(contentsOf: url), as: UTF8.self)
    }

    @Test func refusesSameItemAndCopyIntoItself() {
        let folder = URL(fileURLWithPath: "/tmp/a")
        #expect(LocalCopy.problem(source: folder.appendingPathComponent("x"), destination: folder.appendingPathComponent("x"),
                                  isDirectory: false) == "x is already in this folder")
        #expect(LocalCopy.problem(source: folder, destination: folder.appendingPathComponent("sub/a"), isDirectory: true)
                == "a cannot be copied into itself")
        // A sibling whose name starts the same is not inside.
        #expect(LocalCopy.problem(source: folder, destination: URL(fileURLWithPath: "/tmp/ab/a"), isDirectory: true) == nil)
        #expect(LocalCopy.problem(source: folder.appendingPathComponent("x"), destination: URL(fileURLWithPath: "/tmp/b/x"),
                                  isDirectory: false) == nil)
    }

    @Test func copiesFileAndKeepsModificationTime() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("left/a.txt")
        try write("hello", to: source)
        let old = Date(timeIntervalSince1970: 1_600_000_000)
        try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: source.path)
        let destination = root.appendingPathComponent("right/a.txt")
        try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        try LocalCopy.copy(from: source, to: destination)
        #expect(try read(destination) == "hello")
        let modified = try FileManager.default.attributesOfItem(atPath: destination.path)[.modificationDate] as? Date
        #expect(modified.map { Int($0.timeIntervalSince1970) } == 1_600_000_000)
    }

    @Test func replacesFileWithoutLeavingTemporaryCopies() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("left/a.txt")
        let destination = root.appendingPathComponent("right/a.txt")
        try write("new", to: source)
        try write("old content", to: destination)
        try LocalCopy.copy(from: source, to: destination)
        #expect(try read(destination) == "new")
        #expect(try FileManager.default.contentsOfDirectory(atPath: destination.deletingLastPathComponent().path) == ["a.txt"])
    }

    @Test func mergesFoldersAndSkipsExcludedNames() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("left/site")
        let destination = root.appendingPathComponent("right/site")
        try write("1", to: source.appendingPathComponent("index.html"))
        try write("2", to: source.appendingPathComponent("css/main.css"))
        try write("x", to: source.appendingPathComponent("node_modules/lib.js"))
        try write("keep", to: destination.appendingPathComponent("extra.txt"))
        try write("old", to: destination.appendingPathComponent("index.html"))
        try LocalCopy.copy(from: source, to: destination, exclude: ["node_modules"])
        #expect(try read(destination.appendingPathComponent("index.html")) == "1")
        #expect(try read(destination.appendingPathComponent("css/main.css")) == "2")
        #expect(try read(destination.appendingPathComponent("extra.txt")) == "keep")
        #expect(!FileManager.default.fileExists(atPath: destination.appendingPathComponent("node_modules").path))
    }

    @Test func sameFolderUnderAnotherNameIsRefused() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let docs = root.appendingPathComponent("docs")
        let source = docs.appendingPathComponent("a.txt")
        try write("only copy", to: source)
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("docs-link"), withDestinationURL: docs)
        let destination = root.appendingPathComponent("docs-link/a.txt")
        #expect(LocalCopy.problem(source: source, destination: destination, isDirectory: false) == "a.txt is already in this folder")
        #expect(throws: LocalCopy.Failure.self) { try LocalCopy.copy(from: source, to: destination) }
        // A hard link is the same file too.
        try FileManager.default.linkItem(at: source, to: root.appendingPathComponent("hard.txt"))
        #expect(LocalCopy.problem(source: source, destination: root.appendingPathComponent("hard.txt"), isDirectory: false) != nil)
        #expect(try read(source) == "only copy")
    }

    @Test func folderIntoItselfIsRefusedThroughLinksAndByCopy() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let a = root.appendingPathComponent("a")
        try write("1", to: a.appendingPathComponent("f"))
        try FileManager.default.createDirectory(at: a.appendingPathComponent("deep/b"), withIntermediateDirectories: true)
        // A link elsewhere that leads into the folder's own subtree.
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("shortcut"),
                                                   withDestinationURL: a.appendingPathComponent("deep"))
        #expect(LocalCopy.problem(source: a, destination: root.appendingPathComponent("shortcut/b/a"), isDirectory: true)
                == "a cannot be copied into itself")
        // Compare & Sync calls `copy` directly.
        #expect(throws: LocalCopy.Failure.self) { try LocalCopy.copy(from: a, to: a.appendingPathComponent("deep/b/a")) }
        #expect(!FileManager.default.fileExists(atPath: a.appendingPathComponent("deep/b/a").path))
        #expect(LocalCopy.contains(a, root.appendingPathComponent("shortcut/b")))
        #expect(!LocalCopy.contains(a.appendingPathComponent("deep"), a))
        // A link to the folder is copied as a link, not into itself.
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("link-to-a"), withDestinationURL: a)
        #expect(LocalCopy.problem(source: root.appendingPathComponent("link-to-a"), destination: a.appendingPathComponent("link-to-a"),
                                  isDirectory: true) == nil)
    }

    @Test func folderOverFileFails() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("left/x")
        let destination = root.appendingPathComponent("right/x")
        try write("1", to: source.appendingPathComponent("a"))
        try write("file", to: destination)
        #expect(throws: LocalCopy.Failure.self) { try LocalCopy.copy(from: source, to: destination) }
        #expect(try read(destination) == "file")
    }

    @Test func moveIsRenameOnlyWhenNothingIsInTheWay() throws {
        let root = try makeFolder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("left/a.txt")
        let destination = root.appendingPathComponent("right/a.txt")
        try write("a", to: source)
        try write("b", to: destination)
        #expect(!LocalCopy.renameIfPossible(from: source, to: destination))
        try FileManager.default.removeItem(at: destination)
        #expect(LocalCopy.renameIfPossible(from: source, to: destination))
        #expect(try read(destination) == "a")
        #expect(!FileManager.default.fileExists(atPath: source.path))
    }

    @Test func syncWordingForTwoLocalFolders() {
        var plan = FolderSync.Plan()
        plan.uploads = [FolderSync.Transfer(path: "a", isDirectory: false, size: 1)]
        plan.deleteRemote = ["b", "c"]
        #expect(plan.summary(localPair: true) == ["Copy 1 item left → right", "Move 2 items on the right to the Trash"])
        #expect(plan.summary(localPair: false) == plan.summary)
        #expect(FolderSync.Action.skip("newer on the server").description(localPair: true) == "Skipped: newer on the right")
        #expect(FolderSync.Action.download.description(localPair: true) == "Copy right → left")
    }
}
