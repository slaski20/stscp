// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

enum AuthMethod: String, Codable, Hashable, Sendable, CaseIterable {
    /// SSH keys or ssh-agent (`BatchMode=yes`).
    case key
    /// Password typed when connecting; kept in memory only (see `SessionPasswords`).
    case password
}

/// What the assistant may do with data from a site (Site Manager > AI). The raw values match
/// the Linux build.
enum AIPolicy: String, Codable, Hashable, Sendable, CaseIterable, Identifiable {
    /// Claude or Ollama, as chosen in Settings.
    case any
    /// Only Ollama: nothing from this server goes to a cloud service.
    case localOnly
    /// No assistant feature works with this server.
    case off

    var id: String { rawValue }

    var label: String {
        switch self {
        case .any: return "Any model (as in Settings)"
        case .localOnly: return "Only a local model (Ollama)"
        case .off: return "Off: never send data from this server"
        }
    }
}

struct SiteProfile: Identifiable, Codable, Hashable, Sendable {
    var id: UUID = UUID()
    var name: String = "New Site"
    var host: String = ""
    var port: Int = 22
    var username: String = NSUserName()
    var authMethod: AuthMethod = .key
    var identityFile: String = ""
    var remotePath: String = "."
    /// `ProxyJump` value: jump hosts (`[user@]host[:port]`, comma-separated) to reach the site through.
    var proxyJump: String = ""
    /// Site Manager > AI.
    var aiPolicy: AIPolicy = .any
    /// `StrictHostKeyChecking=yes`: connect only when the host key is already known (stscp asks to
    /// confirm a new key first), never accept one silently.
    var strictHostKey: Bool = false
    /// Groups sites in the Site Manager; empty for none.
    var folder: String = ""
    /// Connecting shows the folders both panels had last time (see `LastFolders`).
    var reopenFolders: Bool = true

    var isValid: Bool {
        let invalid = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
        let jumpValid = jump.map { $0.rangeOfCharacter(from: invalid) == nil && !$0.hasPrefix("-") } ?? true
        return jumpValid && !host.isEmpty && !username.isEmpty && (1...65535).contains(port) &&
            host.rangeOfCharacter(from: invalid) == nil &&
            username.rangeOfCharacter(from: invalid) == nil &&
            !host.contains("@") && !username.contains("@") && !username.hasPrefix("-")
    }

    var subtitle: String {
        "\(username)@\(host):\(port)"
    }

    /// Site Manager search: every word of `query` is somewhere in the name, folder,
    /// `user@host:port` or the jump hosts, in any letter case. An empty query matches every site.
    func matches(_ query: String) -> Bool {
        let text = "\(name) \(folder) \(subtitle) \(proxyJump)".lowercased()
        return query.lowercased().split(whereSeparator: \.isWhitespace).allSatisfy { text.contains($0) }
    }

    /// The jump hosts, if any (`ProxyJump`), trimmed.
    var jump: String? {
        let trimmed = proxyJump.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? nil : trimmed
    }

    var folderName: String { folder.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// Whether both lead to the same account on the same server, whatever else differs.
    func isSameServer(as other: SiteProfile) -> Bool {
        host.lowercased() == other.host.lowercased() && port == other.port && username == other.username
            && jump == other.jump
    }

    /// The sites as the Site Manager lists them: first those without a folder (`""`), then the
    /// folders by name, each keeping the saved order of its sites.
    static func grouped(_ sites: [SiteProfile]) -> [SiteGroup] {
        Dictionary(grouping: sites, by: \.folderName)
            .map { SiteGroup(folder: $0.key, sites: $0.value) }
            .sorted { ($0.folder.lowercased(), $0.folder) < ($1.folder.lowercased(), $1.folder) }
    }
}

struct SiteGroup: Identifiable, Equatable {
    /// Empty for the sites without a folder.
    let folder: String
    let sites: [SiteProfile]
    var id: String { folder }
}

extension SiteProfile {
    /// Missing keys (older or hand-edited files) fall back to defaults instead of failing the whole file.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let defaults = SiteProfile()
        id = try container.decodeIfPresent(UUID.self, forKey: .id) ?? defaults.id
        name = try container.decodeIfPresent(String.self, forKey: .name) ?? defaults.name
        host = try container.decodeIfPresent(String.self, forKey: .host) ?? defaults.host
        port = try container.decodeIfPresent(Int.self, forKey: .port) ?? defaults.port
        username = try container.decodeIfPresent(String.self, forKey: .username) ?? defaults.username
        authMethod = (try? container.decodeIfPresent(AuthMethod.self, forKey: .authMethod)) ?? defaults.authMethod
        identityFile = try container.decodeIfPresent(String.self, forKey: .identityFile) ?? defaults.identityFile
        remotePath = try container.decodeIfPresent(String.self, forKey: .remotePath) ?? defaults.remotePath
        proxyJump = try container.decodeIfPresent(String.self, forKey: .proxyJump) ?? defaults.proxyJump
        aiPolicy = (try? container.decodeIfPresent(AIPolicy.self, forKey: .aiPolicy)) ?? defaults.aiPolicy
        strictHostKey = (try? container.decodeIfPresent(Bool.self, forKey: .strictHostKey)) ?? defaults.strictHostKey
        folder = (try? container.decodeIfPresent(String.self, forKey: .folder)) ?? defaults.folder
        reopenFolders = (try? container.decodeIfPresent(Bool.self, forKey: .reopenFolders)) ?? defaults.reopenFolders
    }
}

/// Passwords typed in the Site Manager, keyed by site. They live only in this process's
/// memory: never written to `sites.json`, the Keychain, or any other file, and gone on quit.
@MainActor
final class SessionPasswords {
    static let shared = SessionPasswords()

    private var passwords: [SiteProfile.ID: String] = [:]

    func password(for id: SiteProfile.ID) -> String? { passwords[id] }

    func set(_ password: String, for id: SiteProfile.ID) { passwords[id] = password }

    func remove(for id: SiteProfile.ID) { passwords[id] = nil }
}

@MainActor
final class SiteStore: ObservableObject {
    @Published var sites: [SiteProfile] = []

    private let storeURL: URL

    init(storeURL: URL? = nil) {
        if let storeURL {
            self.storeURL = storeURL
        } else {
            let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            let dir = AppSupportFolder.url
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            self.storeURL = dir.appendingPathComponent("sites.json")
            Self.migrateLegacyStore(to: self.storeURL, appSupport: appSupport)
        }
        load()
    }

    /// The app was called TotalScp before; copy (not move) its sites so the old build keeps working.
    private static func migrateLegacyStore(to storeURL: URL, appSupport: URL) {
        let legacy = appSupport.appendingPathComponent("TotalScp/sites.json")
        let fileManager = FileManager.default
        guard !fileManager.fileExists(atPath: storeURL.path), fileManager.fileExists(atPath: legacy.path) else { return }
        try? fileManager.copyItem(at: legacy, to: storeURL)
    }

    func load() {
        guard let data = try? Data(contentsOf: storeURL) else { return }
        do {
            sites = try JSONDecoder().decode([SiteProfile].self, from: data)
        } catch {
            // Keep the unreadable file: the next save would otherwise replace every saved site.
            let backup = storeURL.deletingPathExtension()
                .appendingPathExtension("corrupt-\(Int(Date().timeIntervalSince1970)).json")
            try? FileManager.default.copyItem(at: storeURL, to: backup)
            sites = []
        }
    }

    func save() {
        guard let data = try? JSONEncoder().encode(sites) else { return }
        try? data.write(to: storeURL, options: .atomic)
    }

    func upsert(_ site: SiteProfile) {
        if let index = sites.firstIndex(where: { $0.id == site.id }) {
            sites[index] = site
        } else {
            sites.append(site)
        }
        save()
    }

    /// Renames a folder of the Site Manager; an empty name takes its sites out of it.
    func renameFolder(_ from: String, to: String) {
        for index in sites.indices where sites[index].folderName == from {
            sites[index].folder = to.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        save()
    }

    func delete(_ site: SiteProfile) {
        sites.removeAll { $0.id == site.id }
        save()
    }
}
