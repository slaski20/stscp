// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// A small Markdown reader for the quick view (port of `markdown.rs`): it turns the text into
/// blocks (headings, paragraphs, lists, quotes, code, tables, rules) with styled inline spans.
/// Nothing is fetched: images show their alt text and links are only styled, not opened.
enum Markdown {
    struct Style: Equatable {
        var bold = false
        var italic = false
        var code = false
        var strike = false
        var link = false
    }

    struct Span: Equatable {
        var text: String
        var style: Style
    }

    enum Block: Equatable {
        /// Level 1–6.
        case heading(Int, [Span])
        case paragraph([Span])
        /// A list item: nesting depth, its marker (“•”, “3.”, “☐”, “☑”) and text.
        case item(depth: Int, marker: String, spans: [Span])
        case quote([Span])
        case code(language: String, text: String)
        /// Header cells, then rows (plain text, inline marks removed).
        case table(header: [String], rows: [[String]])
        case rule
    }

    /// Files shown rendered in the quick view.
    static func isMarkdown(_ name: String) -> Bool {
        guard let dot = name.lastIndex(of: "."), dot > name.startIndex else { return false }
        return ["md", "markdown", "mdown", "mkd", "mkdn"].contains(name[name.index(after: dot)...].lowercased())
    }

    // MARK: Blocks

    private static func indentWidth(_ line: String) -> Int {
        var width = 0
        for c in line {
            if c == " " { width += 1 } else if c == "\t" { width += 4 - width % 4 } else { break }
        }
        return width
    }

    private static func trimStart(_ line: String) -> String {
        String(line.drop(while: { $0 == " " || $0 == "\t" }))
    }

    private static func trim(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespaces)
    }

    private static func isBlank(_ line: String) -> Bool {
        line.allSatisfy(\.isWhitespace)
    }

    private static func fence(_ line: String) -> (Character, Int, String)? {
        guard indentWidth(line) <= 3 else { return nil }
        let trimmed = trimStart(line)
        guard let c = trimmed.first, c == "`" || c == "~" else { return nil }
        let count = trimmed.prefix(while: { $0 == c }).count
        guard count >= 3 else { return nil }
        let info = trim(String(trimmed.dropFirst(count)))
        if c == "`" && info.contains("`") { return nil }
        let language = info.split(whereSeparator: \.isWhitespace).first.map(String.init) ?? ""
        return (c, count, language)
    }

    private static func heading(_ line: String) -> (Int, String)? {
        guard indentWidth(line) <= 3 else { return nil }
        let trimmed = trimStart(line)
        let level = trimmed.prefix(while: { $0 == "#" }).count
        guard (1...6).contains(level) else { return nil }
        let rest = trimmed.dropFirst(level)
        if let first = rest.first, first != " " && first != "\t" { return nil }
        var text = trim(String(rest))
        // A closing run of #s preceded by a space is not part of the text.
        var without = text
        while without.hasSuffix("#") { without.removeLast() }
        if without.isEmpty || without.hasSuffix(" ") || without.hasSuffix("\t") {
            text = without.trimmingCharacters(in: .whitespaces)
        }
        return (level, text)
    }

    private static func isRule(_ line: String) -> Bool {
        guard indentWidth(line) <= 3 else { return false }
        let chars = line.filter { !$0.isWhitespace }
        guard chars.count >= 3, let first = chars.first, "-*_".contains(first) else { return false }
        return chars.allSatisfy { $0 == first }
    }

    /// (indent, marker, text) of a list item line.
    private static func listItem(_ line: String) -> (Int, String, String)? {
        let indent = indentWidth(line)
        let trimmed = trimStart(line)
        var marker = ""
        var rest: Substring
        if let first = trimmed.first, "-*+".contains(first) {
            rest = trimmed.dropFirst()
        } else {
            let digits = trimmed.prefix(while: { $0.isASCII && $0.isNumber }).count
            guard digits > 0, digits <= 9 else { return nil }
            let after = trimmed.dropFirst(digits)
            guard let punctuation = after.first, punctuation == "." || punctuation == ")" else { return nil }
            marker = "\(trimmed.prefix(digits))."
            rest = after.dropFirst()
        }
        if let first = rest.first, first != " " && first != "\t" { return nil }
        let text = trimStart(String(rest))
        if marker.isEmpty {
            let task = text.prefix(3).lowercased()
            if task == "[ ]" || task == "[x]" {
                let after = text.dropFirst(3)
                if after.isEmpty || after.first == " " {
                    return (indent, task == "[ ]" ? "☐" : "☑", trimStart(String(after)))
                }
            }
        }
        return (indent, marker, text)
    }

    private static func tableCells(_ line: String) -> [String] {
        var trimmed = Substring(trim(line))
        if trimmed.hasPrefix("|") { trimmed = trimmed.dropFirst() }
        if trimmed.hasSuffix("|") && !trimmed.hasSuffix("\\|") { trimmed = trimmed.dropLast() }
        var cells: [String] = []
        var current = ""
        var index = trimmed.startIndex
        while index < trimmed.endIndex {
            let c = trimmed[index]
            let next = trimmed.index(after: index)
            if c == "\\", next < trimmed.endIndex, trimmed[next] == "|" {
                current.append("|")
                index = trimmed.index(after: next)
                continue
            }
            if c == "|" {
                cells.append(trim(current))
                current = ""
            } else {
                current.append(c)
            }
            index = next
        }
        cells.append(trim(current))
        return cells
    }

    private static func isTableDelimiter(_ line: String) -> Bool {
        guard line.contains("-"), line.contains("|") || line.contains(":") else { return false }
        return tableCells(line).allSatisfy { cell in
            let inner = cell.trimmingCharacters(in: CharacterSet(charactersIn: ":"))
            return !inner.isEmpty && inner.allSatisfy { $0 == "-" }
        }
    }

    private static func plain(_ text: String) -> String {
        inline(text).map(\.text).joined()
    }

    private static func join(_ lines: [String]) -> String {
        var out = ""
        for (index, raw) in lines.enumerated() {
            let hard = raw.hasSuffix("  ") || raw.hasSuffix("\\")
            let line = raw.hasSuffix("\\") ? String(raw.dropLast()) : raw
            out += line.trimmingCharacters(in: .whitespaces)
            if index + 1 < lines.count { out += hard ? "\n" : " " }
        }
        return out
    }

    /// Reads `text` into blocks.
    static func parse(_ text: String) -> [Block] {
        var lines: [String] = []
        text.enumerateLines { line, _ in lines.append(line) }
        var blocks: [Block] = []
        var paragraph: [String] = []
        var item: (depth: Int, marker: String, lines: [String])?
        var listIndents: [Int] = []

        func flush() {
            if !paragraph.isEmpty {
                blocks.append(.paragraph(inline(join(paragraph))))
                paragraph.removeAll()
            }
            if let open = item {
                blocks.append(.item(depth: open.depth, marker: open.marker, spans: inline(join(open.lines))))
                item = nil
            }
        }

        var index = 0
        while index < lines.count {
            let line = lines[index]
            index += 1
            if isBlank(line) {
                flush()
                continue
            }
            if case let (c, count, language)? = fence(line) {
                flush()
                let indent = indentWidth(line)
                var code: [String] = []
                while index < lines.count {
                    let next = lines[index]
                    index += 1
                    if case let (nc, ncount, info)? = fence(next), nc == c, ncount >= count, info.isEmpty { break }
                    code.append(String(next.dropFirst(min(indentWidth(next), indent))))
                }
                blocks.append(.code(language: language, text: code.joined(separator: "\n")))
                listIndents.removeAll()
                continue
            }
            // Setext headings underline the paragraph above.
            if !paragraph.isEmpty, item == nil, indentWidth(line) <= 3 {
                let trimmed = trim(line)
                if !trimmed.isEmpty, trimmed.allSatisfy({ $0 == "=" }) || trimmed.allSatisfy({ $0 == "-" }) {
                    blocks.append(.heading(trimmed.hasPrefix("=") ? 1 : 2, inline(join(paragraph))))
                    paragraph.removeAll()
                    continue
                }
            }
            if case let (level, text)? = heading(line) {
                flush()
                blocks.append(.heading(level, inline(text)))
                listIndents.removeAll()
                continue
            }
            if isRule(line) {
                flush()
                blocks.append(.rule)
                listIndents.removeAll()
                continue
            }
            if indentWidth(line) <= 3, trimStart(line).hasPrefix(">") {
                flush()
                func unquote(_ line: String) -> String {
                    let rest = trimStart(line).dropFirst()
                    return String(rest.hasPrefix(" ") ? rest.dropFirst() : rest)
                }
                var quote = [unquote(line)]
                while index < lines.count, trimStart(lines[index]).hasPrefix(">") {
                    quote.append(unquote(lines[index]))
                    index += 1
                }
                for part in quote.split(whereSeparator: isBlank) where !part.isEmpty {
                    blocks.append(.quote(inline(join(Array(part)))))
                }
                listIndents.removeAll()
                continue
            }
            if line.contains("|"), index < lines.count, isTableDelimiter(lines[index]), item == nil {
                flush()
                let header = tableCells(line).map(plain)
                index += 1
                var rows: [[String]] = []
                while index < lines.count, lines[index].contains("|"), !isBlank(lines[index]) {
                    var cells = tableCells(lines[index]).map(plain)
                    if cells.count < header.count { cells += Array(repeating: "", count: header.count - cells.count) }
                    rows.append(Array(cells.prefix(header.count)))
                    index += 1
                }
                blocks.append(.table(header: header, rows: rows))
                listIndents.removeAll()
                continue
            }
            if case let (indent, marker, text)? = listItem(line) {
                // Inside a paragraph only bullets and "1." start a list (so "in 2024. we…" stays text).
                let orderedAfterOne = marker.hasSuffix(".") && marker != "1."
                if paragraph.isEmpty || !orderedAfterOne {
                    flush()
                    while let last = listIndents.last, last > indent { listIndents.removeLast() }
                    if listIndents.last.map({ $0 < indent }) ?? true { listIndents.append(indent) }
                    let depth = min(max(listIndents.count - 1, 0), 6)
                    item = (depth, marker.isEmpty ? ["•", "◦", "▪"][depth % 3] : marker, [text])
                    continue
                }
            }
            if paragraph.isEmpty, item == nil, indentWidth(line) >= 4 {
                // Indented code.
                var code = [String(line.dropFirst(4))]
                while index < lines.count, indentWidth(lines[index]) >= 4 || isBlank(lines[index]) {
                    code.append(String(lines[index].dropFirst(4)))
                    index += 1
                }
                while let last = code.last, isBlank(last) { code.removeLast() }
                blocks.append(.code(language: "", text: code.joined(separator: "\n")))
                continue
            }
            if item != nil {
                item?.lines.append(line)
            } else {
                listIndents.removeAll()
                paragraph.append(line)
            }
        }
        flush()
        return blocks
    }

    // MARK: Inline

    /// Length of the run of `c` starting at `at`.
    private static func run(_ chars: [Character], _ at: Int, _ c: Character) -> Int {
        var i = at
        while i < chars.count, chars[i] == c { i += 1 }
        return i - at
    }

    /// The end of a code span opened by `n` backticks at `at`: (start of content, end of content, next index).
    private static func codeSpan(_ chars: [Character], _ at: Int, _ n: Int) -> (Int, Int, Int)? {
        var i = at + n
        while i < chars.count {
            if chars[i] == "`" {
                let r = run(chars, i, "`")
                if r == n { return (at + n, i, i + r) }
                i += r
            } else {
                i += 1
            }
        }
        return nil
    }

    /// The index of the closing delimiter (a run of exactly `n` of `c`) for an opener ending at `from`.
    private static func closer(_ chars: [Character], _ from: Int, _ c: Character, _ n: Int) -> Int? {
        var i = from
        while i < chars.count {
            let x = chars[i]
            if x == "\\" {
                i += 2
            } else if x == "`" {
                let r = run(chars, i, "`")
                i = codeSpan(chars, i, r)?.2 ?? i + r
            } else if x == c {
                let r = run(chars, i, c)
                let beforeOK = i > from && !chars[i - 1].isWhitespace
                let afterOK = c != "_" || i + r >= chars.count || !(chars[i + r].isLetter || chars[i + r].isNumber)
                if r == n && beforeOK && afterOK { return i }
                i += r
            } else {
                i += 1
            }
        }
        return nil
    }

    /// The end of a bracketed text starting at `at` ("["), honouring nesting.
    private static func bracketEnd(_ chars: [Character], _ at: Int) -> Int? {
        var depth = 0
        var i = at
        while i < chars.count {
            switch chars[i] {
            case "\\": i += 1
            case "[": depth += 1
            case "]":
                depth -= 1
                if depth == 0 { return i }
            default: break
            }
            i += 1
        }
        return nil
    }

    /// `[text](destination)` starting at `at`: (end of the text, index after the closing parenthesis).
    private static func link(_ chars: [Character], _ at: Int) -> (Int, Int)? {
        guard let end = bracketEnd(chars, at), end + 1 < chars.count, chars[end + 1] == "(" else { return nil }
        var depth = 0
        var i = end + 1
        while i < chars.count {
            switch chars[i] {
            case "(": depth += 1
            case ")":
                depth -= 1
                if depth == 0 { return (end, i + 1) }
            case "\n": return nil
            default: break
            }
            i += 1
        }
        return nil
    }

    private static func push(_ spans: inout [Span], _ text: String, _ style: Style) {
        guard !text.isEmpty else { return }
        if let last = spans.last, last.style == style {
            spans[spans.count - 1].text += text
        } else {
            spans.append(Span(text: text, style: style))
        }
    }

    private static func isPunctuation(_ c: Character) -> Bool {
        c.isASCII && (c.isPunctuation || c.isSymbol)
    }

    private static func inline(_ chars: ArraySlice<Character>, _ style: Style, _ spans: inout [Span]) {
        let chars = Array(chars)
        var text = ""
        var i = 0
        func emit() {
            push(&spans, text, style)
            text = ""
        }
        while i < chars.count {
            let c = chars[i]
            switch c {
            case "\\" where i + 1 < chars.count && isPunctuation(chars[i + 1]):
                text.append(chars[i + 1])
                i += 2
            case "`":
                let n = run(chars, i, "`")
                if case let (start, end, next)? = codeSpan(chars, i, n) {
                    emit()
                    var code = String(chars[start..<end].map { $0 == "\n" ? " " : $0 })
                    if code.count > 2, code.hasPrefix(" "), code.hasSuffix(" "), !code.allSatisfy({ $0 == " " }) {
                        code = String(code.dropFirst().dropLast())
                    }
                    var codeStyle = style
                    codeStyle.code = true
                    push(&spans, code, codeStyle)
                    i = next
                } else {
                    text += String(chars[i..<i + n])
                    i += n
                }
            case "!" where i + 1 < chars.count && chars[i + 1] == "[":
                if case let (end, next)? = link(chars, i + 1) {
                    emit()
                    let alt = String(chars[(i + 2)..<end])
                    let label = alt.allSatisfy(\.isWhitespace) ? "image" : plain(alt)
                    var italic = style
                    italic.italic = true
                    push(&spans, "[\(label)]", italic)
                    i = next
                } else {
                    text.append(c)
                    i += 1
                }
            case "[":
                if case let (end, next)? = link(chars, i) {
                    emit()
                    var linked = style
                    linked.link = true
                    inline(chars[(i + 1)..<end], linked, &spans)
                    i = next
                } else {
                    text.append(c)
                    i += 1
                }
            case "<":
                // Autolinks: <https://…>, <mailto:…>.
                var end = i + 1
                while end < chars.count, chars[end] != ">", !chars[end].isWhitespace { end += 1 }
                let inner = end < chars.count && chars[end] == ">" ? String(chars[(i + 1)..<end]) : ""
                if ["http://", "https://", "mailto:"].contains(where: { inner.hasPrefix($0) }) {
                    emit()
                    var linked = style
                    linked.link = true
                    push(&spans, inner, linked)
                    i = end + 1
                } else {
                    text.append(c)
                    i += 1
                }
            case "*", "_", "~":
                let r = run(chars, i, c)
                let n = c == "~" ? (r == 2 ? 2 : 0) : min(r, 3)
                let nextOK = i + r < chars.count && !chars[i + r].isWhitespace
                let prevOK = c != "_" || i == 0 || !(chars[i - 1].isLetter || chars[i - 1].isNumber)
                if n > 0, r == n, nextOK, prevOK, let end = closer(chars, i + n, c, n) {
                    emit()
                    var inner = style
                    if c == "~" {
                        inner.strike = true
                    } else {
                        if n != 2 { inner.italic = true }
                        if n >= 2 { inner.bold = true }
                    }
                    inline(chars[(i + n)..<end], inner, &spans)
                    i = end + n
                } else {
                    text += String(chars[i..<i + r])
                    i += r
                }
            default:
                text.append(c)
                i += 1
            }
        }
        emit()
    }

    /// Inline marks of one paragraph: emphasis, code, links, images (alt text only), strikethrough.
    static func inline(_ text: String) -> [Span] {
        var spans: [Span] = []
        inline(ArraySlice(Array(text)), Style(), &spans)
        return spans
    }

    /// Rows of a table with padded columns, the header first, then a line under it.
    static func tableLines(header: [String], rows: [[String]]) -> [String] {
        var widths = header.map(\.count)
        for row in rows {
            for (index, cell) in row.enumerated() where index < widths.count {
                widths[index] = max(widths[index], cell.count)
            }
        }
        func line(_ cells: [String]) -> String {
            zip(cells, widths).map { cell, width in cell + String(repeating: " ", count: width - cell.count) }
                .joined(separator: "  │  ")
        }
        return [line(header), widths.map { String(repeating: "─", count: $0) }.joined(separator: "──┼──")]
            + rows.map(line)
    }
}
