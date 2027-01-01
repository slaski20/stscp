// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

@Suite("File kinds")
struct FileKindTests {
    /// The corpus shared with the Linux build (`testdata/file-kinds.json`).
    @Test func sharedCorpusGivesEachNameItsKind() throws {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("testdata/file-kinds.json")
        let corpus = JSONValue.decode(try Data(contentsOf: url))
        let cases = corpus["cases"].arrayValue ?? []
        #expect(!cases.isEmpty)
        for entry in cases {
            let pair = entry.arrayValue ?? []
            let name = pair.first?.stringValue ?? ""
            #expect(FileKind.of(name).rawValue == pair.last?.stringValue, "\(name)")
        }
    }

    @Test func everyKindHasASymbol() {
        #expect(Set(FileKind.allCases.map(\.systemImage)).count == FileKind.allCases.count)
    }
}
