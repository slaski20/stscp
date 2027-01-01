// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// The parts of a path for the clickable path of a panel (port of `breadcrumbs.rs`).
struct Breadcrumbs: Equatable {
    struct Crumb: Equatable, Identifiable {
        let name: String
        let path: String
        var id: String { path }

        /// The name with the middle left out when it is long; the tooltip has the whole path.
        var shortName: String {
            name.count > 24 ? "\(name.prefix(11))…\(name.suffix(10))" : name
        }
    }

    /// Folders shown next to the root before the ones in between move into the "…" menu.
    private static let shown = 4

    var root: Crumb?
    /// Folders between the root and `tail` when the path is deep; shown in a menu.
    var hidden: [Crumb] = []
    /// The last folders; the very last one is the current folder.
    var tail: [Crumb] = []

    /// Splits an absolute path; anything else (before the first listing) gives no parts.
    init(_ path: String) {
        guard path.hasPrefix("/") else { return }
        root = Crumb(name: "/", path: "/")
        var full = ""
        for name in path.split(separator: "/") {
            full += "/\(name)"
            tail.append(Crumb(name: String(name), path: full))
        }
        // One folder alone is not worth a menu that is just as wide.
        if tail.count > Self.shown + 1 {
            hidden = Array(tail.dropLast(Self.shown))
            tail = Array(tail.suffix(Self.shown))
        }
    }
}
