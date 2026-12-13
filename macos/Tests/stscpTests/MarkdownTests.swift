// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

/// The same cases as `markdown.rs` and `ui/quick_view.rs` on Linux.
struct MarkdownTests {
    private typealias Span = Markdown.Span
    private typealias Style = Markdown.Style

    private func span(_ text: String, _ style: Style = Style()) -> Span { Span(text: text, style: style) }

    @Test func markdownNames() {
        #expect(Markdown.isMarkdown("README.md"))
        #expect(Markdown.isMarkdown("notes.Markdown"))
        #expect(!Markdown.isMarkdown("md"))
        #expect(!Markdown.isMarkdown("notes.txt"))
    }

    @Test func inlineMarks() {
        #expect(Markdown.inline("a **b** *c* `d` ~~e~~") == [
            span("a "), span("b", Style(bold: true)), span(" "), span("c", Style(italic: true)), span(" "),
            span("d", Style(code: true)), span(" "), span("e", Style(strike: true)),
        ])
        #expect(Markdown.inline("snake_case_name and 2 * 3 * 4") == [span("snake_case_name and 2 * 3 * 4")])
        #expect(Markdown.inline("`a*b*c`") == [span("a*b*c", Style(code: true))])
        #expect(Markdown.inline("\\*not\\*") == [span("*not*")])
        #expect(Markdown.inline("unclosed **bold") == [span("unclosed **bold")])
        #expect(Markdown.inline("see [the **docs**](https://x.y/(a)) ok") == [
            span("see "), span("the ", Style(link: true)), span("docs", Style(bold: true, link: true)), span(" ok"),
        ])
        #expect(Markdown.inline("![logo](http://x/l.png)") == [span("[logo]", Style(italic: true))])
        #expect(Markdown.inline("<https://a.b>") == [span("https://a.b", Style(link: true))])
        #expect(Markdown.inline("a < b") == [span("a < b")])
    }

    @Test func blocks() {
        let text = "# Title #\n\nFirst line\nsecond line\n\nSub\n---\n\n- one\n  - nested\n- [x] done\n1. first\n\n> quoted\n> more\n\n```rust\nfn main() {}\n```\n\n***\n\n| a | b |\n|---|:-:|\n| 1 | `2` |\n"
        let blocks = Markdown.parse(text)
        #expect(blocks == [
            .heading(1, [span("Title")]),
            .paragraph([span("First line second line")]),
            .heading(2, [span("Sub")]),
            .item(depth: 0, marker: "•", spans: [span("one")]),
            .item(depth: 1, marker: "◦", spans: [span("nested")]),
            .item(depth: 0, marker: "☑", spans: [span("done")]),
            .item(depth: 0, marker: "1.", spans: [span("first")]),
            .quote([span("quoted more")]),
            .code(language: "rust", text: "fn main() {}"),
            .rule,
            .table(header: ["a", "b"], rows: [["1", "2"]]),
        ])
    }

    @Test func unclosedFenceAndContinuations() {
        #expect(Markdown.parse("- item\ncontinued\n\n```\ncode\n") == [
            .item(depth: 0, marker: "•", spans: [span("item continued")]),
            .code(language: "", text: "code"),
        ])
        #expect(Markdown.parse("    indented\n    code") == [.code(language: "", text: "indented\ncode")])
        #expect(Markdown.parse("a  \nb") == [.paragraph([span("a\nb")])])
    }

    @Test func tableColumnsArePadded() {
        let lines = Markdown.tableLines(header: ["a", "long"], rows: [["wide cell", "x"]])
        #expect(lines == ["a          │  long", "───────────┼──────", "wide cell  │  x   "])
    }

    @Test func renderingKeepsTheText() {
        let rendered = MarkdownRenderer.render(Markdown.parse("# Hi\n\n- **one**\n\n`x`"))
        #expect(rendered.string == "Hi\n•\tone\nx")
    }
}
