// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import AppKit
import Foundation

/// What is needed to run an upload or download again.
struct TransferSpec: Codable, Equatable, Sendable {
    var direction: TransferDirection
    var local: String
    var remote: String
    var isDirectory: Bool
    var isMove = false
    var compress = false
    var exclude: [String] = []
    /// Size of a file to download, for the progress bar.
    var size: Int64?

    var localURL: URL { URL(fileURLWithPath: local) }
    var name: String { localURL.lastPathComponent }
}

extension TransferSpec {
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(direction: try container.decode(TransferDirection.self, forKey: .direction),
                  local: try container.decode(String.self, forKey: .local),
                  remote: try container.decode(String.self, forKey: .remote),
                  isDirectory: try container.decode(Bool.self, forKey: .isDirectory),
                  isMove: try container.decode(Bool.self, forKey: .isMove),
                  compress: try container.decode(Bool.self, forKey: .compress),
                  exclude: try container.decodeIfPresent([String].self, forKey: .exclude) ?? [],
                  size: try container.decodeIfPresent(Int64.self, forKey: .size))
    }
}

struct SavedTransfer: Equatable, Sendable {
    var id = UUID().uuidString
    var site: SiteProfile
    var spec: TransferSpec
}

/// In the file the transfers are grouped by site, so a long queue does not repeat it.
private struct SiteTransfers: Codable {
    var site: SiteProfile
    var transfers: [StoredTransfer]
}

/// A `TransferSpec` with the transfer's `id` beside its fields.
private struct StoredTransfer: Codable {
    var id: String
    var spec: TransferSpec

    private enum CodingKeys: String, CodingKey { case id }

    init(id: String, spec: TransferSpec) {
        self.id = id
        self.spec = spec
    }

    init(from decoder: Decoder) throws {
        id = try decoder.container(keyedBy: CodingKeys.self).decode(String.self, forKey: .id)
        spec = try TransferSpec(from: decoder)
    }

    func encode(to encoder: Encoder) throws {
        try spec.encode(to: encoder)
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
    }
}

/// A lock file, locked until this object (or the process) goes away. Processes started by
/// stscp do not inherit it.
private final class FileLock {
    private let descriptor: Int32

    /// `nil` when another stscp holds the lock.
    init?(_ url: URL) {
        let descriptor = open(url.path, O_CREAT | O_WRONLY | O_CLOEXEC, 0o600)
        guard descriptor >= 0 else { return nil }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0 else {
            close(descriptor)
            return nil
        }
        self.descriptor = descriptor
    }

    deinit { close(descriptor) }
}

/// Keeps the unfinished uploads and downloads of every tab on disk (port of `transfer_store.rs`),
/// so they can be resumed after stscp quits or crashes. Each running stscp writes its own file in
/// `transfers/` in the app's folder and holds a lock next to it; a new one takes over the files
/// whose lock is free. No passwords: a site keeps its settings only.
@MainActor
final class TransferStore {
    /// The store of this process, shared by its tabs and windows.
    static let shared: TransferStore = {
        let store = TransferStore(folder: AppSupportFolder.url.appendingPathComponent("transfers", isDirectory: true))
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil,
                                               queue: .main) { _ in
            MainActor.assumeIsolated { store.quit() }
        }
        return store
    }()

    private struct WeakQueue {
        weak var queue: TransferQueue?
    }

    private let url: URL
    private let lock: FileLock?
    private var queues: [WeakQueue] = []
    /// Transfers no tab shows: from an earlier run or a closed tab.
    private var unclaimed: [SavedTransfer] = []
    /// Ids in the file, to skip writing the same again.
    private var written: [String] = []
    private var savePending = false

    init(folder: URL) {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true,
                                                 attributes: [.posixPermissions: 0o700])
        let own = folder.appendingPathComponent(UUID().uuidString)
        url = own.appendingPathExtension("json")
        lock = FileLock(own.appendingPathExtension("lock"))
        takeOver(folder)
    }

    /// Moves the transfers of stscp processes that are gone into this one's file.
    private func takeOver(_ folder: URL) {
        let fileManager = FileManager.default
        let modified = { (url: URL) -> Date in
            (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
        }
        let files = ((try? fileManager.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? [])
            .map { (date: modified($0), url: $0) }
            .sorted { $0.date < $1.date }
        var taken: [(file: URL, lockFile: URL, lock: FileLock)] = []
        for (date, file) in files {
            let base = file.deletingPathExtension()
            let lockFile = base.appendingPathExtension("lock")
            if file.pathExtension == "json" {
                guard let held = FileLock(lockFile) else { continue }
                if let data = try? Data(contentsOf: file), let transfers = Self.decode(data) {
                    unclaimed += transfers
                } else {
                    try? fileManager.copyItem(at: file, to: base.appendingPathExtension("corrupt"))
                }
                taken.append((file, lockFile, held))
            } else if file.pathExtension == "lock",
                      !fileManager.fileExists(atPath: base.appendingPathExtension("json").path),
                      // Left by a run that finished everything; a fresh one may be about to be locked.
                      Date().timeIntervalSince(date) > 60, FileLock(file) != nil {
                try? fileManager.removeItem(at: file)
            }
        }
        // The old files go only after their content is safe in the new one.
        guard save() else { return }
        for (file, lockFile, held) in taken {
            withExtendedLifetime(held) {
                try? fileManager.removeItem(at: file)
                try? fileManager.removeItem(at: lockFile)
            }
        }
    }

    func watch(_ queue: TransferQueue) {
        guard !queues.contains(where: { $0.queue === queue }) else { return }
        queues.append(WeakQueue(queue: queue))
    }

    /// The transfers nobody shows yet; the caller lists them.
    func claim() -> [SavedTransfer] {
        defer { unclaimed = [] }
        return unclaimed
    }

    /// Keeps the transfers of a closing tab for the next one.
    func giveBack(_ transfers: [SavedTransfer]) {
        unclaimed += transfers
        save()
    }

    /// Saves soon; many changes in a row become one write.
    func scheduleSave() {
        guard !savePending else { return }
        savePending = true
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: 1_000_000_000)
            self?.savePending = false
            self?.save()
        }
    }

    /// Returns whether the file holds the current state.
    @discardableResult
    func save() -> Bool {
        queues.removeAll { $0.queue == nil }
        let transfers = unclaimed + queues.compactMap(\.queue).flatMap { $0.unfinished }
        let ids = transfers.map(\.id)
        if ids == written { return true }
        do {
            if transfers.isEmpty {
                try FileManager.default.removeItem(at: url)
            } else {
                try Self.encode(transfers).write(to: url, options: .atomic)
            }
        } catch {
            return false
        }
        written = ids
        return true
    }

    /// stscp quits: ends the running transfers, which are saved to be resumed next time.
    private func quit() {
        giveBack(queues.compactMap(\.queue).flatMap { $0.suspend() })
    }

    private static func encode(_ transfers: [SavedTransfer]) throws -> Data {
        var groups: [SiteTransfers] = []
        for saved in transfers {
            let stored = StoredTransfer(id: saved.id, spec: saved.spec)
            if let index = groups.firstIndex(where: { $0.site == saved.site }) {
                groups[index].transfers.append(stored)
            } else {
                groups.append(SiteTransfers(site: saved.site, transfers: [stored]))
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        return try encoder.encode(groups)
    }

    private static func decode(_ data: Data) -> [SavedTransfer]? {
        guard let groups = try? JSONDecoder().decode([SiteTransfers].self, from: data) else { return nil }
        return groups.flatMap { group in
            group.transfers.map { SavedTransfer(id: $0.id, site: group.site, spec: $0.spec) }
        }
    }
}
