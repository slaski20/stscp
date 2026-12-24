// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import CryptoKit
import Foundation

enum TransferDirection: String, Codable, Sendable {
    case upload
    case download
}

enum TransferState: Equatable {
    case queued
    case running(progress: Double?)
    case completed
    case failed(String)
    /// Stopped by the user; a partial copy may remain at the destination, the source is kept.
    case cancelled
    /// Left unfinished by an earlier run or a closed tab; waits for Resume.
    case interrupted

    /// Queued or running.
    var isActive: Bool {
        switch self {
        case .queued, .running: return true
        case .completed, .failed, .cancelled, .interrupted: return false
        }
    }

    /// Queued, running, failed or interrupted: worth keeping for the next run.
    var isUnfinished: Bool {
        switch self {
        case .queued, .running, .failed, .interrupted: return true
        case .completed, .cancelled: return false
        }
    }
}

/// Set once when a transfer is cancelled; read from the copying thread of local copies.
final class CancelFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false

    var isSet: Bool {
        lock.lock()
        defer { lock.unlock() }
        return value
    }

    func set() {
        lock.lock()
        value = true
        lock.unlock()
    }
}

@MainActor
final class TransferTask: Identifiable, ObservableObject {
    let id = UUID()
    let direction: TransferDirection
    let name: String
    /// A move removes the source after the copy has been verified.
    let isMove: Bool
    /// Change it with `setState`: a cancelled transfer stays cancelled.
    @Published private(set) var state: TransferState = .queued {
        didSet { onStateChange?() }
    }
    /// Lets the queue refresh its counts (done, failed, …) when a task changes.
    var onStateChange: (() -> Void)?
    /// A copy from the connected server to another one: the target's name.
    var relayTo: String?
    /// A copy between two local panels ("This Mac" on the right).
    var isLocal = false
    /// Shown after “Done”, e.g. “SHA-256 ✓” or “old version kept”.
    @Published var notes: [String] = []

    /// The running job, cancelled with the transfer; its processes are ended (`ProcessRunner`).
    var job: Task<Void, Never>?
    let cancelFlag = CancelFlag()
    /// What is needed to run it again; nil for local copies, copies between servers and edited files.
    var saved: SavedTransfer?

    /// Failed or interrupted, and known well enough to run again.
    var canResume: Bool {
        guard saved != nil else { return false }
        switch state {
        case .failed, .interrupted: return true
        default: return false
        }
    }

    /// Done, failed, cancelled or interrupted.
    var isFinished: Bool { !state.isActive }

    var isCancelled: Bool { state == .cancelled }

    /// A cancelled transfer stays cancelled, whatever its interrupted steps report afterwards.
    func setState(_ newState: TransferState) {
        guard state != .cancelled else { return }
        state = newState
    }

    /// Stops a queued or running transfer, or gives up an interrupted one; finished ones stay as
    /// they are. Returns whether it did.
    @discardableResult
    func cancel() -> Bool {
        guard state.isActive || state == .interrupted else { return false }
        state = .cancelled
        cancelFlag.set()
        job?.cancel()
        return true
    }

    func updateProgress(_ progress: Double) {
        guard case .running = state else { return }
        state = .running(progress: min(1, max(0, progress)))
    }

    init(direction: TransferDirection, name: String, isMove: Bool = false) {
        self.direction = direction
        self.name = name
        self.isMove = isMove
    }
}

/// Runs up to `maxConcurrent` uploads/downloads at once via `SSHSession`, polling file size on the side
/// (local stat for downloads, remote `stat` for uploads) to approximate progress, since the
/// underlying `scp`/`ssh` processes don't expose a machine-readable progress stream when piped.
@MainActor
final class TransferQueue: ObservableObject {
    @Published var tasks: [TransferTask] = [] {
        didSet { store?.scheduleSave() }
    }
    /// Told about every change, to save the unfinished transfers.
    private var store: TransferStore?
    /// Finished transfers for the Activity Summary; kept after the list is cleared, in memory only.
    private(set) var history: [TransferRecord] = []
    /// How many finished transfers the Activity Summary remembers.
    static let historyLimit = 200

    /// Parallel transfers share the SSH master connection; the default stays well below
    /// sshd's usual `MaxSessions` (10) even with progress polling and panel listings.
    var maxConcurrent: Int {
        didSet { processNext() }
    }

    /// Save the old content of a server file before an upload replaces it (Settings).
    var keepVersions = true
    /// Compare SHA-256 sums of both copies after each file transfer (Settings).
    var verifyTransfers = true
    /// Told about every saved version (session, path, version), so the window can log it for Undo.
    var onOverwrite: ((SSHSession, String, String) -> Void)?

    /// Moves a local item to the Trash (replaceable in tests).
    var trash: (URL) throws -> Void = { try FileManager.default.trashItem(at: $0, resultingItemURL: nil) }

    private var pendingWork: [(task: TransferTask, work: () async -> Void)] = []
    private var runningCount = 0

    init(maxConcurrent: Int = TransferSettings.defaultParallelTransfers) {
        self.maxConcurrent = maxConcurrent
    }

    // MARK: - Uploads and downloads

    /// With `moveSource`, the local item goes to the Trash once the remote copy has the same size.
    /// `site` is the server of `session`: with it the transfer survives quitting and can be
    /// resumed. Returns the task, so callers can follow it.
    @discardableResult
    func enqueueUpload(session: SSHSession, site: SiteProfile? = nil, localURL: URL, remotePath: String, isDirectory: Bool,
                       moveSource: Bool = false, compress: Bool = false, exclude: [String] = [],
                       completion: @escaping () -> Void) -> TransferTask {
        enqueueTransfer(TransferSpec(direction: .upload, local: localURL.path, remote: remotePath, isDirectory: isDirectory,
                                     isMove: moveSource, compress: compress, exclude: exclude),
                        session: session, site: site, completion: completion)
    }

    /// With `moveSource`, the remote item is deleted once the local copy has the same size.
    /// See `enqueueUpload` for `site`.
    func enqueueDownload(session: SSHSession, site: SiteProfile? = nil, remotePath: String, localURL: URL, remoteSize: Int64?,
                         isDirectory: Bool, moveSource: Bool = false, compress: Bool = false, exclude: [String] = [],
                         completion: @escaping () -> Void) {
        enqueueTransfer(TransferSpec(direction: .download, local: localURL.path, remote: remotePath, isDirectory: isDirectory,
                                     isMove: moveSource, compress: compress, exclude: exclude, size: remoteSize),
                        session: session, site: site, completion: completion)
    }

    @discardableResult
    private func enqueueTransfer(_ spec: TransferSpec, session: SSHSession, site: SiteProfile?,
                                 completion: @escaping () -> Void) -> TransferTask {
        let task = TransferTask(direction: spec.direction, name: spec.name, isMove: spec.isMove)
        task.saved = site.map { SavedTransfer(site: $0, spec: spec) }
        add(task)
        run(task, spec, session: session, resume: false, completion: completion)
        return task
    }

    /// Unfinished transfers of this queue are saved in `store` from now on.
    func keepUnfinished(in store: TransferStore) {
        self.store = store
        store.watch(self)
    }

    /// Lists transfers that an earlier run (or a closed tab) left unfinished; they wait for `resume`.
    func restore(_ transfers: [SavedTransfer]) {
        for saved in transfers {
            let task = TransferTask(direction: saved.spec.direction, name: saved.spec.name, isMove: saved.spec.isMove)
            task.saved = saved
            task.setState(.interrupted)
            add(task)
        }
    }

    /// Runs a failed or interrupted transfer again over `session`, from where it stopped if the
    /// part already copied is intact (see `SSHSession.resumeUpload`).
    func resume(_ task: TransferTask, session: SSHSession, completion: @escaping () -> Void) {
        guard task.canResume, let saved = task.saved else { return }
        task.notes = []
        task.setState(.queued)
        run(task, saved.spec, session: session, resume: true, completion: completion)
    }

    /// Everything a later run would have to finish.
    var unfinished: [SavedTransfer] {
        tasks.filter { $0.state.isUnfinished }.compactMap(\.saved)
    }

    /// The tab closes: stops everything and returns what can be resumed later.
    func suspend() -> [SavedTransfer] {
        let saved = unfinished
        let stopped = tasks
        tasks = []
        for task in stopped { task.cancel() }
        return saved
    }

    private func run(_ task: TransferTask, _ spec: TransferSpec, session: SSHSession, resume: Bool,
                     completion: @escaping () -> Void) {
        let localURL = spec.localURL
        let isUpload = spec.direction == .upload
        let totalBytes = spec.isDirectory ? nil : isUpload ? localFileSize(localURL) : spec.size
        let record = TransferRecord(direction: spec.direction, local: spec.local, remote: spec.remote,
                                    isDirectory: spec.isDirectory, bytes: totalBytes, compressed: spec.compress,
                                    isMove: spec.isMove)

        enqueue(task) { [task] in
            guard !task.isCancelled else { return }
            let started = Date()
            task.setState(.running(progress: totalBytes != nil ? 0 : nil))
            var pollTask: Task<Void, Never>?
            defer { pollTask?.cancel() }
            var resumedAt: Int64?
            do {
                if resume, !spec.isDirectory {
                    pollTask = self.pollProgress(task, spec, session: session, total: totalBytes)
                    if isUpload {
                        resumedAt = try await session.resumeUpload(localPath: spec.local, remotePath: spec.remote)
                    } else {
                        resumedAt = try await session.resumeDownload(remotePath: spec.remote, localPath: spec.local)
                    }
                    if task.isCancelled { completion(); return }
                }
                if let resumedAt {
                    task.notes.append("resumed at \(ByteCountFormatter.string(fromByteCount: resumedAt, countStyle: .file))")
                } else {
                    if isUpload {
                        try await self.keepVersion(of: spec, task: task, session: session)
                    } else if resume {
                        try self.setAsideOtherFile(spec, task: task)
                    }
                    if task.isCancelled { completion(); return }
                    if pollTask == nil { pollTask = self.pollProgress(task, spec, session: session, total: totalBytes) }
                    if isUpload {
                        try await session.upload(localPath: spec.local, remotePath: spec.remote, isDirectory: spec.isDirectory,
                                                 compress: spec.compress, exclude: spec.exclude)
                    } else {
                        try await session.download(remotePath: spec.remote, localPath: spec.local, isDirectory: spec.isDirectory,
                                                   compress: spec.compress, exclude: spec.exclude)
                    }
                }
            } catch {
                if task.isCancelled { completion(); return }
                task.setState(.failed(error.localizedDescription))
                self.remember(record, task: task, started: started)
                return
            }
            pollTask?.cancel()
            if task.isCancelled { completion(); return }
            // Everything is there; what is left is comparing it, which takes a while for big files.
            if totalBytes != nil { task.updateProgress(1) }
            let check = !spec.isDirectory && (resumedAt != nil || self.verifyTransfers)
            var trusted = true
            if check {
                trusted = await self.verifyCopy(task, session: session, localURL: localURL, remotePath: spec.remote)
            }
            if task.isCancelled { completion(); return }
            if !trusted {
                self.remember(record, task: task, started: started)
                completion()
                return
            }
            if spec.isMove {
                await self.finishMove(task, spec, session: session, total: totalBytes, resumed: resumedAt != nil)
            }
            self.finish(task)
            self.remember(record, task: task, started: started)
            completion()
        }
    }

    private func pollProgress(_ task: TransferTask, _ spec: TransferSpec, session: SSHSession,
                              total: Int64?) -> Task<Void, Never>? {
        guard let total, total > 0 else { return nil }
        let isUpload = spec.direction == .upload
        return Task { [weak self, weak task] in
            while !Task.isCancelled {
                do { try await Task.sleep(nanoseconds: isUpload ? 700_000_000 : 500_000_000) }
                catch { return }
                let current: Int64?
                if isUpload {
                    current = await session.fileSize(at: spec.remote)
                } else {
                    current = self?.localFileSize(spec.localURL)
                }
                guard !Task.isCancelled, let task else { return }
                task.updateProgress(Double(current ?? 0) / Double(total))
            }
        }
    }

    /// The file about to be replaced is kept as a version, so the overwrite can be undone.
    private func keepVersion(of spec: TransferSpec, task: TransferTask, session: SSHSession) async throws {
        guard !spec.isDirectory, keepVersions else { return }
        do {
            guard let version = try await session.saveVersion(of: spec.remote) else { return }
            task.notes.append("old version kept")
            onOverwrite?(session, spec.remote, version)
        } catch {
            throw SSHError.commandFailed("\(error.localizedDescription) Nothing was uploaded. "
                + "(Settings > Keep versions of replaced server files)")
        }
    }

    /// Before a download starts over: a file there that is not the beginning of the server file
    /// may be something the user put there since, so it goes to the Trash.
    private func setAsideOtherFile(_ spec: TransferSpec, task: TransferTask) throws {
        guard !spec.isDirectory, let size = localFileSize(spec.localURL), size > 0 else { return }
        do {
            try trash(spec.localURL)
        } catch {
            throw SSHError.commandFailed("\(spec.local) differs from the file on the server and could not be moved to the "
                + "Trash: \(Self.describe(error)) Rename or delete it, then resume.")
        }
        task.notes.append("started over, earlier copy in the Trash")
    }

    private func finishMove(_ task: TransferTask, _ spec: TransferSpec, session: SSHSession, total: Int64?,
                            resumed: Bool) async {
        if spec.direction == .upload {
            let verified: Bool
            if let total {
                verified = await session.fileSize(at: spec.remote) == total
            } else {
                verified = true
            }
            await removeSource(of: task, verified: verified) { try trash(spec.localURL) }
            return
        }
        let verified: Bool
        if spec.isDirectory {
            var isFolder: ObjCBool = false
            verified = FileManager.default.fileExists(atPath: spec.local, isDirectory: &isFolder) && isFolder.boolValue
        } else {
            // A resumed file was compared in full; its size on the server may be newer.
            var expected = resumed ? nil : total
            if expected == nil { expected = await session.fileSize(at: spec.remote) }
            verified = expected != nil && localFileSize(spec.localURL) == expected
        }
        await removeSource(of: task, verified: verified) {
            try await session.remove(spec.remote, isDirectory: spec.isDirectory)
        }
    }

    /// Copies `sourcePath` from the `source` server into `targetFolder` on the `target` server (see
    /// `SSHSession.relay`); files are verified by SHA-256 on both servers when enabled.
    @discardableResult
    func enqueueRelay(source: SSHSession, target: SSHSession, targetName: String, sourcePath: String,
                      targetFolder: String, isDirectory: Bool, compress: Bool,
                      completion: @escaping (String?) -> Void = { _ in }) -> TransferTask {
        let task = TransferTask(direction: .upload, name: RemotePath.name(sourcePath))
        task.relayTo = targetName
        add(task)
        enqueue(task) { [task] in
            guard !task.isCancelled else { completion("Cancelled."); return }
            task.setState(.running(progress: nil))
            do {
                try await source.relay(sourcePath, to: target, folder: targetFolder, compress: compress)
            } catch {
                if task.isCancelled { completion("Cancelled."); return }
                task.setState(.failed(error.localizedDescription))
                completion(error.localizedDescription)
                return
            }
            if !isDirectory, self.verifyTransfers {
                let copy = RemotePath.join(targetFolder, RemotePath.name(sourcePath))
                do {
                    let a = try await source.sha256(of: sourcePath)
                    let b = try await target.sha256(of: copy)
                    if let a, let b {
                        if a == b { task.notes.append("SHA-256 ✓") } else { task.setState(.failed(Self.mismatch)) }
                    } else {
                        task.notes.append("not verified: no sha256sum on a server")
                    }
                } catch {
                    task.setState(.failed("Copied, but the copy could not be verified: \(error.localizedDescription)"))
                }
            }
            if task.isCancelled { completion("Cancelled."); return }
            self.finish(task)
            if case .failed(let message) = task.state { completion(message) } else { completion(nil) }
        }
        return task
    }

    /// Copies between two local panels (see `LocalCopy`): folders are merged, existing files
    /// replaced. A move within one volume is a rename; otherwise the source goes to the Trash once
    /// the copy is verified. Local copies are not part of the server activity history.
    @discardableResult
    func enqueueLocalCopy(from source: URL, to destination: URL, isDirectory: Bool, moveSource: Bool = false,
                          exclude: [String] = [], completion: @escaping () -> Void) -> TransferTask {
        let task = TransferTask(direction: .download, name: source.lastPathComponent, isMove: moveSource)
        task.isLocal = true
        add(task)
        let totalBytes = isDirectory ? nil : localFileSize(source)
        enqueue(task) { [task] in
            guard !task.isCancelled else { return }
            task.setState(.running(progress: nil))
            if moveSource {
                let renamed = await Task.detached { LocalCopy.renameIfPossible(from: source, to: destination) }.value
                if renamed {
                    self.finish(task)
                    completion()
                    return
                }
            }
            do {
                let flag = task.cancelFlag
                try await Task.detached {
                    try LocalCopy.copy(from: source, to: destination, exclude: exclude, isCancelled: { flag.isSet })
                }.value
            } catch {
                if task.isCancelled { completion(); return }
                task.setState(.failed(Self.describe(error)))
                completion()
                return
            }
            if !isDirectory, self.verifyTransfers {
                do {
                    let original = try await Self.localSHA256(source)
                    let copy = try await Self.localSHA256(destination)
                    if task.isCancelled { completion(); return }
                    guard original == copy else {
                        task.setState(.failed(Self.mismatch))
                        completion()
                        return
                    }
                    task.notes.append("SHA-256 ✓")
                } catch {
                    if task.isCancelled { completion(); return }
                    task.setState(.failed("Copied, but the copy could not be verified: \(Self.describe(error))"))
                    completion()
                    return
                }
            }
            if task.isCancelled { completion(); return }
            if moveSource {
                let verified: Bool
                if isDirectory {
                    var isFolder: ObjCBool = false
                    verified = FileManager.default.fileExists(atPath: destination.path, isDirectory: &isFolder) && isFolder.boolValue
                } else {
                    verified = totalBytes != nil && self.localFileSize(destination) == totalBytes
                }
                await self.removeSource(of: task, verified: verified) {
                    try FileManager.default.trashItem(at: source, resultingItemURL: nil)
                }
            }
            self.finish(task)
            completion()
        }
        return task
    }

    static let mismatch = "The SHA-256 sums differ: the copy is not identical to the original (the connection may have "
        + "corrupted it, or the file changed during the transfer). Transfer it again."

    /// SHA-256 of a local file (or of its `first` bytes), read in 1 MiB pieces off the main actor;
    /// lowercase hex.
    nonisolated static func localSHA256(_ url: URL, first count: Int64? = nil) async throws -> String {
        try await Task.detached(priority: .utility) {
            let handle = try FileHandle(forReadingFrom: url)
            defer { try? handle.close() }
            var hasher = SHA256()
            var left = count ?? .max
            while left > 0, let chunk = try handle.read(upToCount: Int(min(left, 1 << 20))), !chunk.isEmpty {
                hasher.update(data: chunk)
                left -= Int64(chunk.count)
            }
            return hasher.finalize().map { String(format: "%02x", $0) }.joined()
        }.value
    }

    /// Runs the SHA-256 comparison; a mismatch fails the task. Returns whether the
    /// copy may be trusted (also when the server cannot compute sums).
    private func verifyCopy(_ task: TransferTask, session: SSHSession, localURL: URL, remotePath: String) async -> Bool {
        do {
            guard let remote = try await session.sha256(of: remotePath) else {
                task.notes.append("not verified: no sha256sum on the server")
                return true
            }
            let local = try await Self.localSHA256(localURL)
            if local == remote {
                task.notes.append("SHA-256 ✓")
                return true
            }
            task.setState(.failed(Self.mismatch))
            return false
        } catch {
            task.setState(.failed("Copied, but the copy could not be verified: \(error.localizedDescription)"))
            return false
        }
    }

    /// Never removes a source whose copy could not be confirmed.
    private func removeSource(of task: TransferTask, verified: Bool, remove: () async throws -> Void) async {
        guard verified else {
            task.setState(.failed("Copied, but the copy could not be verified. The source was kept."))
            return
        }
        do {
            try await remove()
        } catch {
            task.setState(.failed("Copied, but the source could not be removed: \(Self.describe(error))"))
        }
    }

    /// macOS privacy protection (TCC) reports blocked folder access as a plain permission error;
    /// say where to grant it, since nothing in the app can fix that by itself.
    static func describe(_ error: Error) -> String {
        if isPrivacyDenial(error) {
            return "Permission denied. macOS privacy protection is likely blocking stscp: allow it in System Settings → "
                + "Privacy & Security → Files and Folders (or Full Disk Access), then try again."
        }
        return error.localizedDescription
    }

    static func isPrivacyDenial(_ error: Error) -> Bool {
        var current: NSError? = error as NSError
        while let nsError = current {
            switch (nsError.domain, nsError.code) {
            case (NSCocoaErrorDomain, NSFileReadNoPermissionError),
                 (NSCocoaErrorDomain, NSFileWriteNoPermissionError),
                 (NSPOSIXErrorDomain, Int(EPERM)),
                 (NSOSStatusErrorDomain, -5000): // afpAccessDenied, what trashItem reports
                return true
            default:
                current = nsError.userInfo[NSUnderlyingErrorKey] as? NSError
            }
        }
        return false
    }

    /// Adds a finished transfer to the history with its time and outcome.
    private func remember(_ record: TransferRecord, task: TransferTask, started: Date) {
        var record = record
        record.seconds = Date().timeIntervalSince(started)
        if case .failed(let message) = task.state { record.error = message }
        history.append(record)
        if history.count > Self.historyLimit { history.removeFirst(history.count - Self.historyLimit) }
    }

    private func finish(_ task: TransferTask) {
        if case .failed = task.state { return }
        task.setState(.completed)
    }

    /// Removes done, failed and cancelled transfers; queued, running and interrupted ones stay. An empty queue hides the panel.
    func clearFinished() {
        tasks.removeAll { !$0.state.isActive && $0.state != .interrupted }
    }

    /// Cancels one queued or running transfer, or gives up an interrupted one.
    func cancel(_ task: TransferTask) {
        task.cancel()
    }

    /// Cancels every queued, running and interrupted transfer.
    func cancelAll() {
        for task in tasks { task.cancel() }
    }

    private func localFileSize(_ url: URL) -> Int64? {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path) else { return nil }
        return (attributes[.size] as? NSNumber)?.int64Value
    }

    private func add(_ task: TransferTask) {
        task.onStateChange = { [weak self] in
            self?.objectWillChange.send()
            self?.store?.scheduleSave()
        }
        tasks.append(task)
    }

    private func enqueue(_ task: TransferTask, _ work: @escaping () async -> Void) {
        pendingWork.append((task, work))
        processNext()
    }

    private func processNext() {
        while runningCount < max(1, maxConcurrent), !pendingWork.isEmpty {
            runningCount += 1
            let (task, work) = pendingWork.removeFirst()
            // Cancelling the transfer cancels this Task, which ends its scp/ssh (`ProcessRunner`).
            task.job = Task {
                await ProcessRunner.$endsOnCancel.withValue(true) { await work() }
                task.job = nil
                runningCount -= 1
                processNext()
            }
        }
    }
}
