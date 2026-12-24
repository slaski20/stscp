// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// The folders both panels showed last on each saved site (port of `last_folders.rs`), in
/// `last-folders.json`. Kept apart from `sites.json`, which the Site Manager rewrites while a site
/// is edited. Reads the file for every call, so several windows never lose each other's changes.
struct LastFolders {
    struct Folders: Codable, Equatable {
        var local: String
        var remote: String
    }

    private let url: URL

    init(url: URL? = nil) {
        self.url = url ?? AppSupportFolder.url.appendingPathComponent("last-folders.json")
    }

    private func load() -> [String: Folders] {
        guard let data = try? Data(contentsOf: url) else { return [:] }
        return (try? JSONDecoder().decode([String: Folders].self, from: data)) ?? [:]
    }

    private func save(_ all: [String: Folders]) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(all) else { return }
        try? data.write(to: url, options: .atomic)
    }

    func folders(for site: SiteProfile.ID) -> Folders? { load()[site.uuidString] }

    func set(_ folders: Folders, for site: SiteProfile.ID) {
        var all = load()
        guard all[site.uuidString] != folders else { return }
        all[site.uuidString] = folders
        save(all)
    }

    func remove(_ site: SiteProfile.ID) {
        var all = load()
        guard all.removeValue(forKey: site.uuidString) != nil else { return }
        save(all)
    }
}
