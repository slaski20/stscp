// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

/// The same cases as `panel_status.rs` on Linux.
@Suite("Panel status")
struct PanelStatusTests {
    private func size(_ bytes: Int64) -> String { "\(bytes) B" }

    @Test func summariesCountItemsSelectionAndFreeSpace() {
        #expect(PanelStatus.summary(items: 0, selected: 0, selectedBytes: 0, free: nil, size: size) == "0 items")
        #expect(PanelStatus.summary(items: 1, selected: 0, selectedBytes: 0, free: nil, size: size) == "1 item")
        #expect(PanelStatus.summary(items: 12, selected: 3, selectedBytes: 4200, free: 9000, size: size)
                == "12 items · 3 selected, 4200 B · 9000 B free")
        #expect(PanelStatus.summary(items: 5, selected: 2, selectedBytes: 0, free: nil, size: size) == "5 items · 2 selected")
        #expect(PanelStatus.connection(site: "tester@h", roundTripMs: 23) == "tester@h · 23 ms")
        #expect(PanelStatus.connection(site: "tester@h", roundTripMs: nil) == "tester@h")
        let totals = PanelStatus.selectionTotals([(isDirectory: true, size: 4096), (isDirectory: false, size: 10),
                                                  (isDirectory: false, size: nil)])
        #expect(totals.count == 3 && totals.bytes == 10)
    }

    @Test func dfOutputGivesTheAvailableBytes() {
        let gnu = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n/dev/sda1         1000      600       400      60% /\n"
        #expect(PanelStatus.parseDFAvailable(gnu) == Int64(400 * 1024))
        let spaces = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmap auto_home 0 0 0 100% /System/Volumes/Data/home dir\n"
        #expect(PanelStatus.parseDFAvailable(spaces) == 0)
        #expect(PanelStatus.parseDFAvailable("") == nil)
        #expect(PanelStatus.parseDFAvailable("df: /nope: No such file or directory\n") == nil)
    }

    @Test func freeSpaceRunsDFWithTheFolderAsOneArgument() async throws {
        let calls = CallLog()
        let session = SSHSession(run: { _, args in
            await calls.add(args)
            if args.contains("-M") || args.contains("-O") { return ProcessResult(exitCode: 0, stdout: "", stderr: "") }
            return ProcessResult(exitCode: 0, stdout: "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 10 5 5 50% /\n", stderr: "")
        })
        var profile = SiteProfile()
        profile.host = "h"
        profile.username = "tester"
        try await session.connect(profile)
        let answer = try await session.freeSpace("/srv/my data")
        #expect(answer.free == Int64(5 * 1024))
        let last = await calls.all.last ?? []
        #expect(Array(last.suffix(4)) == ["'df'", "'-Pk'", "'--'", "'/srv/my data'"])
    }
}

private actor CallLog {
    var all: [[String]] = []
    func add(_ args: [String]) { all.append(args) }
}
