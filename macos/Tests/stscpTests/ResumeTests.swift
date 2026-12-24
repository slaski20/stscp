// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

private func testSite() -> SiteProfile {
    var site = SiteProfile()
    site.name = "Shop"
    site.host = "first.example"
    site.username = "tester"
    return site
}

private final class CopyLog: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var copies: Int { lock.withLock { count } }
    func copied() { lock.withLock { count += 1 } }
}

/// A "server" that runs the real commands on this Mac: ssh commands go to `/bin/sh`, scp becomes `cp`.
private func localServer(_ log: CopyLog = CopyLog()) async throws -> SSHSession {
    let host = "tester@first.example"
    @Sendable func translate(_ stage: PipelineStage) -> PipelineStage {
        let arguments = stage.arguments
        switch stage.executable {
        case "/usr/bin/ssh":
            guard !arguments.contains("-M"), !arguments.contains("-O"), let index = arguments.firstIndex(of: host) else {
                return PipelineStage(executable: "/usr/bin/true", arguments: [])
            }
            let command = arguments[(index + 1)...].joined(separator: " ")
            return PipelineStage(executable: "/bin/sh", arguments: ["-c", command])
        case "/usr/bin/scp":
            log.copied()
            let paths = arguments.suffix(2).map { $0.hasPrefix(host + ":") ? String($0.dropFirst(host.count + 1)) : $0 }
            return PipelineStage(executable: "/bin/cp", arguments: ["-p"] + paths)
        default:
            return stage
        }
    }
    let session = SSHSession(runWithEnvironment: { executable, arguments, _ in
        let stage = translate(PipelineStage(executable: executable, arguments: arguments))
        return try await ProcessRunner.run(executable: stage.executable, arguments: stage.arguments)
    }, pipeline: { try await ProcessRunner.runPipeline(translate($0), into: translate($1)) })
    try await session.connect(testSite())
    return session
}

private struct TemporaryFolder {
    let url: URL

    init() throws {
        url = FileManager.default.temporaryDirectory.appendingPathComponent("stscp resume'\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    }

    func remove() { try? FileManager.default.removeItem(at: url) }

    func path(_ name: String) -> String { url.appendingPathComponent(name).path }
}

@MainActor
private func finished(_ task: TransferTask) async throws {
    for _ in 0..<1000 where !task.isFinished { try await Task.sleep(nanoseconds: 10_000_000) }
    #expect(task.isFinished)
}

@Suite struct ResumeTests {
    @Test(arguments: [true, false])
    func appendsOnlyToTheBeginningOfTheSameFile(upload: Bool) async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let (source, part) = (folder.path("-source file.bin"), folder.path("part.bin"))
        let content = Data((0..<300_000).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ $0 >> 8) })
        try content.write(to: URL(fileURLWithPath: source))
        let time = Date(timeIntervalSince1970: 1_600_000_000)
        try FileManager.default.setAttributes([.posixPermissions: 0o640, .modificationDate: time], ofItemAtPath: source)
        let session = try await localServer()
        func resume() async throws -> Int64? {
            if upload { return try await session.resumeUpload(localPath: source, remotePath: part) }
            return try await session.resumeDownload(remotePath: source, localPath: part)
        }
        #expect(try await resume() == nil, "nothing there yet")
        for size in [1, 70_001, content.count] {
            try content.prefix(size).write(to: URL(fileURLWithPath: part))
            #expect(try await resume() == Int64(size))
            #expect(try Data(contentsOf: URL(fileURLWithPath: part)) == content)
            let attributes = try FileManager.default.attributesOfItem(atPath: part)
            #expect(attributes[.modificationDate] as? Date == time)
            #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o640)
        }
        var changed = Data(content.prefix(5000))
        changed[10] ^= 1
        // Another file, a changed beginning, a longer file and an empty one: left alone.
        for other in [Data("other".utf8), changed, content + Data("more".utf8), Data()] {
            try other.write(to: URL(fileURLWithPath: part))
            #expect(try await resume() == nil)
            #expect(try Data(contentsOf: URL(fileURLWithPath: part)) == other)
        }
    }

    @Test @MainActor func interruptedTransfersContinueAndAreAlwaysVerified() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let log = CopyLog()
        let session = try await localServer(log)
        let content = Data(repeating: 7, count: 100_000)
        let (source, part) = (folder.path("source"), folder.path("part"))
        try content.write(to: URL(fileURLWithPath: source))
        for direction in [TransferDirection.download, .upload] {
            try content.prefix(40_000).write(to: URL(fileURLWithPath: part))
            let queue = TransferQueue(maxConcurrent: 1)
            queue.verifyTransfers = false
            let isUpload = direction == .upload
            queue.restore([SavedTransfer(site: testSite(), spec: TransferSpec(
                direction: direction, local: isUpload ? source : part, remote: isUpload ? part : source, isDirectory: false))])
            let task = queue.tasks[0]
            #expect(task.state == .interrupted)
            queue.clearFinished()
            #expect(queue.tasks.count == 1)
            queue.resume(task, session: session) {}
            #expect(!task.canResume)
            try await finished(task)
            #expect(task.state == .completed)
            #expect(task.notes.last == "SHA-256 ✓")
            #expect(try Data(contentsOf: URL(fileURLWithPath: part)) == content)
            #expect(queue.unfinished.isEmpty)
        }
        #expect(log.copies == 0)
    }

    @Test @MainActor func aResumedDownloadNeverOverwritesAnotherFile() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let session = try await localServer()
        let (source, local, trashed) = (folder.path("source"), folder.path("local"), folder.path("trashed"))
        try "from the server".write(toFile: source, atomically: true, encoding: .utf8)
        try "mine".write(toFile: local, atomically: true, encoding: .utf8)
        let queue = TransferQueue(maxConcurrent: 1)
        queue.trash = { _ in throw SSHError.commandFailed("no Trash") }
        queue.restore([SavedTransfer(site: testSite(), spec: TransferSpec(
            direction: .download, local: local, remote: source, isDirectory: false))])
        let task = queue.tasks[0]
        queue.resume(task, session: session) {}
        try await finished(task)
        #expect(task.canResume, "it failed and can be resumed again")
        #expect(try String(contentsOfFile: local, encoding: .utf8) == "mine")

        queue.trash = { try FileManager.default.moveItem(at: $0, to: URL(fileURLWithPath: trashed)) }
        queue.resume(task, session: session) {}
        try await finished(task)
        #expect(task.state == .completed)
        #expect(try String(contentsOfFile: local, encoding: .utf8) == "from the server")
        #expect(try String(contentsOfFile: trashed, encoding: .utf8) == "mine")
    }

    @Test @MainActor func unfinishedTransfersOutliveTheApp() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let files = folder.url.appendingPathComponent("transfers")
        let saved = ["a", "b"].map {
            SavedTransfer(site: testSite(), spec: TransferSpec(direction: .download, local: "/tmp/\($0)", remote: "/srv/\($0)",
                                                               isDirectory: false, isMove: true, exclude: ["*.o"], size: 5))
        }
        let queue = TransferQueue(maxConcurrent: 1)
        var store: TransferStore? = TransferStore(folder: files)
        store?.giveBack(saved)
        // Another stscp running at the same time leaves them alone; after a crash it takes them.
        #expect(TransferStore(folder: files).claim().isEmpty)
        store = nil
        // Processes other tests are just starting hold a copy of the lock for a moment.
        var next = TransferStore(folder: files)
        var claimed = next.claim()
        for _ in 0..<500 where claimed.isEmpty {
            try await Task.sleep(nanoseconds: 10_000_000)
            next = TransferStore(folder: files)
            claimed = next.claim()
        }
        queue.keepUnfinished(in: next)
        queue.restore(claimed)
        #expect(queue.unfinished == saved)
        #expect(next.claim().isEmpty)
        // A closed tab leaves them to the next one, and giving up removes the file.
        next.giveBack(queue.suspend())
        queue.restore(next.claim())
        #expect(queue.unfinished == saved)
        queue.cancelAll()
        #expect(next.save())
        let left = try FileManager.default.contentsOfDirectory(atPath: files.path).filter { $0.hasSuffix(".json") }
        #expect(left.isEmpty)
    }

    /// The file written by the Linux build has the same form.
    @Test @MainActor func readsTheSharedFileFormat() throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        try """
            [{"site":{"id":"3079185E-1E79-4711-8351-DD776A6F3021","name":"Shop","host":"web1","port":22,"username":"me"},
              "transfers":[{"id":"T1","direction":"upload","local":"/tmp/x","remote":"/srv/x","isDirectory":true,
                            "isMove":false,"compress":true,"exclude":[],"size":null}]}]
            """.write(toFile: folder.path("OLD.json"), atomically: true, encoding: .utf8)
        let transfers = TransferStore(folder: folder.url).claim()
        #expect(transfers.map(\.id) == ["T1"])
        #expect(transfers.first?.site.host == "web1")
        #expect(transfers.first?.spec == TransferSpec(direction: .upload, local: "/tmp/x", remote: "/srv/x",
                                                      isDirectory: true, compress: true))
    }
}

@Suite struct ComfortTests {
    @Test func everyPartOfAPathLeadsToItsFolder() {
        #expect(Breadcrumbs(".").root == nil)
        #expect(Breadcrumbs("/").root?.path == "/")
        #expect(Breadcrumbs("/").tail.isEmpty)
        #expect(Breadcrumbs("/srv/my site//www/").tail.map(\.path) == ["/srv", "/srv/my site", "/srv/my site/www"])
        #expect(Breadcrumbs("/a/b/c/d/e").hidden.isEmpty)
        let deep = Breadcrumbs("/a/b/c/d/e/f")
        #expect(deep.hidden.map(\.path) == ["/a", "/a/b"])
        #expect(deep.tail.map(\.name) == ["c", "d", "e", "f"])
    }

    @Test func remembersFoldersPerSite() throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let url = folder.url.appendingPathComponent("last.json")
        let (a, b) = (UUID(), UUID())
        let last = LastFolders(url: url)
        #expect(last.folders(for: a) == nil)
        last.set(.init(local: "/Users/me", remote: "/srv"), for: a)
        last.set(.init(local: "/tmp", remote: "/var/log"), for: b)
        last.set(.init(local: "/Users/me/www", remote: "/srv/www"), for: a)
        #expect(LastFolders(url: url).folders(for: a) == .init(local: "/Users/me/www", remote: "/srv/www"))
        last.remove(a)
        #expect(last.folders(for: a) == nil)
        #expect(last.folders(for: b) == .init(local: "/tmp", remote: "/var/log"))
    }

    @Test @MainActor func connectingOpensTheLastFolderWhileItExists() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let last = folder.path("last")
        try FileManager.default.createDirectory(atPath: last, withIntermediateDirectories: true)
        var site = testSite()
        site.remotePath = folder.url.path
        for exists in [true, false] {
            if !exists { try FileManager.default.removeItem(atPath: last) }
            let session = try await localServer()
            await session.disconnect()
            let model = RemotePanelModel(makeSession: { session })
            model.lastFolder = (site: site.id, path: last)
            await model.connect(to: site)
            #expect(model.isConnected)
            #expect(model.currentPath == (exists ? last : folder.url.path))
        }
    }

    @Test @MainActor func sitesAreGroupedInFolders() throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let store = SiteStore(storeURL: folder.url.appendingPathComponent("sites.json"))
        for (name, group) in [("NAS", "home"), ("Shop", " Clients "), ("VM", ""), ("Blog", "Clients")] {
            var site = SiteProfile()
            (site.name, site.folder) = (name, group)
            store.upsert(site)
        }
        let groups = { SiteProfile.grouped(store.sites).map { [$0.folder] + $0.sites.map(\.name) } }
        #expect(groups() == [["", "VM"], ["Clients", "Shop", "Blog"], ["home", "NAS"]])
        #expect(store.sites.filter { $0.matches("client") }.count == 2)
        store.renameFolder("Clients", to: " Work ")
        store.renameFolder("home", to: "")
        #expect(groups() == [["", "NAS", "VM"], ["Work", "Shop", "Blog"]])
        #expect(SiteStore(storeURL: folder.url.appendingPathComponent("sites.json")).sites == store.sites)
        // Files of earlier versions know neither key.
        let old = try JSONDecoder().decode(SiteProfile.self, from: Data(#"{"name":"Old","host":"h"}"#.utf8))
        #expect(old.folder.isEmpty && old.reopenFolders)
    }
}
