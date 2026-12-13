// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// The status line under each panel: items, selection, free space and the connection
/// (`panel_status.rs` on Linux). Pure text; the panels gather the numbers.
enum PanelStatus {
    /// `12 items · 3 selected, 4.2 MB · 120 GB free`. Folders count as items; only file sizes are
    /// added up, since folder sizes are unknown.
    static func summary(items: Int, selected: Int, selectedBytes: Int64, free: Int64?,
                        size: (Int64) -> String) -> String {
        var parts = [items == 1 ? "1 item" : "\(items) items"]
        if selected > 0 {
            parts.append(selectedBytes > 0 ? "\(selected) selected, \(size(selectedBytes))" : "\(selected) selected")
        }
        if let free { parts.append("\(size(free)) free") }
        return parts.joined(separator: " · ")
    }

    /// `tester@example.com · 23 ms`; the time is that of the last command over the connection.
    static func connection(site: String, roundTripMs: Int?) -> String {
        guard let roundTripMs else { return site }
        return "\(site) · \(roundTripMs) ms"
    }

    /// Bytes available from `df -Pk` output (its last line), or nil. Device names and mount
    /// points may contain spaces; the capacity column ends with `%` and follows the free count.
    static func parseDFAvailable(_ output: String) -> Int64? {
        guard let line = output.split(separator: "\n").last(where: { !$0.trimmingCharacters(in: .whitespaces).isEmpty })
        else { return nil }
        let words = line.split(whereSeparator: { $0 == " " || $0 == "\t" })
        guard let capacity = words.lastIndex(where: { $0.hasSuffix("%") }), capacity > 0,
              let kb = Int64(words[capacity - 1]) else { return nil }
        return kb * 1024
    }

    /// Selected rows (the parent row excluded) and the bytes of the selected files.
    static func selectionTotals(_ rows: [(isDirectory: Bool, size: Int64?)]) -> (count: Int, bytes: Int64) {
        rows.reduce((0, 0)) { total, row in (total.0 + 1, total.1 + (row.isDirectory ? 0 : row.size ?? 0)) }
    }
}
