// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// Tokens of one request as the provider reported them (port of `ai_log::Usage`).
struct AIUsage: Codable, Equatable, Sendable {
    var input = 0
    var output = 0
    var cacheRead = 0
    var cacheWrite = 0

    // Prices of `ClaudeAPI.model` in dollars per million tokens, for the estimate only
    // (Anthropic's first-party rates; cache writes are the 5-minute rate).
    static let priceInput = 4.0
    static let priceOutput = 20.0
    static let priceCacheRead = 0.20
    static let priceCacheWrite = 5.0

    var total: Int { input + output + cacheRead + cacheWrite }

    /// Claude's `usage` object.
    init(claude usage: JSONValue) {
        func number(_ key: String) -> Int { Int(usage[key].doubleValue ?? 0) }
        input = number("input_tokens")
        output = number("output_tokens")
        cacheRead = number("cache_read_input_tokens")
        cacheWrite = number("cache_creation_input_tokens")
    }

    /// Ollama's `prompt_eval_count` and `eval_count`.
    init(ollama response: JSONValue) {
        input = Int(response["prompt_eval_count"].doubleValue ?? 0)
        output = Int(response["eval_count"].doubleValue ?? 0)
    }

    init(input: Int = 0, output: Int = 0, cacheRead: Int = 0, cacheWrite: Int = 0) {
        self.input = input
        self.output = output
        self.cacheRead = cacheRead
        self.cacheWrite = cacheWrite
    }

    /// Approximate dollars for Claude.
    var claudeCost: Double {
        (Double(input) * Self.priceInput + Double(output) * Self.priceOutput
            + Double(cacheRead) * Self.priceCacheRead + Double(cacheWrite) * Self.priceCacheWrite) / 1_000_000
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        input = try container.decodeIfPresent(Int.self, forKey: .input) ?? 0
        output = try container.decodeIfPresent(Int.self, forKey: .output) ?? 0
        cacheRead = try container.decodeIfPresent(Int.self, forKey: .cacheRead) ?? 0
        cacheWrite = try container.decodeIfPresent(Int.self, forKey: .cacheWrite) ?? 0
    }
}

/// The log of assistant requests (port of `ai_log.rs`): when, which feature, which model, how
/// many tokens and roughly what it cost. Only these facts are kept, never the content. Stored as
/// JSON lines in `~/Library/Application Support/stscp/ai-requests.jsonl` (owner-only), at most
/// `maxEntries`; also the base of the daily token limit. The keys match the Linux build.
final class AILog: @unchecked Sendable {
    struct Entry: Codable, Equatable, Sendable {
        /// Seconds since 1970.
        var time: Int64 = Int64(Date().timeIntervalSince1970)
        var feature = ""
        var model = ""
        var destination = ""
        var usage = AIUsage()
        /// Dollars, for Claude only.
        var cost: Double?
        /// `sent`, `failed: …`, `cancelled` or `blocked: …`.
        var outcome = "sent"
    }

    static let maxEntries = 2000

    static let shared = AILog(url: AppSupportFolder.url.appendingPathComponent("ai-requests.jsonl"))

    private let url: URL?
    private let lock = NSLock()
    private var stored: [Entry]

    /// `url` nil: in memory only (tests).
    init(url: URL?) {
        self.url = url
        let text = url.flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
        stored = text.split(separator: "\n").compactMap { try? JSONDecoder().decode(Entry.self, from: Data($0.utf8)) }
    }

    static var startOfToday: Int64 { Int64(Calendar.current.startOfDay(for: Date()).timeIntervalSince1970) }

    private static func line(_ entry: Entry) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return (try? encoder.encode(entry)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    func record(_ entry: Entry) {
        lock.locked { recordLocked(entry) }
    }

    private func recordLocked(_ entry: Entry) {
        stored.append(entry)
        let trimmed = stored.count > Self.maxEntries
        if trimmed { stored.removeFirst(stored.count - Self.maxEntries) }
        guard let url else { return }
        let fileManager = FileManager.default
        try? fileManager.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if trimmed || !fileManager.fileExists(atPath: url.path) {
            let text = stored.map { Self.line($0) + "\n" }.joined()
            fileManager.createFile(atPath: url.path, contents: Data(text.utf8), attributes: [.posixPermissions: 0o600])
            return
        }
        guard let handle = try? FileHandle(forWritingTo: url) else { return }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: Data((Self.line(entry) + "\n").utf8))
    }

    /// Oldest first.
    var entries: [Entry] {
        lock.locked { stored }
    }

    func tokens(since: Int64) -> Int {
        entries.filter { $0.time >= since }.reduce(0) { $0 + $1.usage.total }
    }

    func cost(since: Int64) -> Double {
        entries.filter { $0.time >= since }.compactMap(\.cost).reduce(0, +)
    }

    func clear() {
        lock.locked { stored.removeAll() }
        if let url { try? FileManager.default.removeItem(at: url) }
    }
}

extension NSLock {
    /// Runs `body` holding the lock (`withLock` needs macOS 14). Synchronous, so it may be
    /// called from async code, where `lock()` itself is unavailable.
    func locked<T>(_ body: () throws -> T) rethrows -> T {
        lock()
        defer { unlock() }
        return try body()
    }
}
