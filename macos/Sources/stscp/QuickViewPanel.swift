// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit

/// What the quick view panel should show.
enum QuickViewTarget: Equatable {
    case nothing
    case local(URL, isDirectory: Bool, stamp: String)
    case remote(SSHSession, path: String, isDirectory: Bool, size: Int64?, stamp: String)

    /// Changes when the shown item or its listing (size, time) changes.
    var key: String {
        switch self {
        case .nothing: return ""
        case .local(let url, _, let stamp): return "l:\(url.path):\(stamp)"
        case .remote(let session, let path, _, _, let stamp): return "r:\(ObjectIdentifier(session).hashValue):\(path):\(stamp)"
        }
    }

    var name: String {
        switch self {
        case .nothing: return ""
        case .local(let url, _, _): return url.lastPathComponent
        case .remote(_, let path, _, _, _): return (path as NSString).lastPathComponent
        }
    }

    static func == (lhs: QuickViewTarget, rhs: QuickViewTarget) -> Bool { lhs.key == rhs.key }
}

/// The quick view panel under the file panels (⌘Y; port of `ui/quick_view.rs`): it follows the
/// selection of the active panel and shows text and logs (logs from their end) or images, without
/// an external editor. Markdown files are shown rendered (Source shows the text). Remote files are read with a bounded `head`/`tail`; remote images are
/// downloaded into a private temporary folder that is removed right after loading.
struct QuickViewPanel: View {
    let target: QuickViewTarget

    private enum Content {
        case text(String, note: String, atEnd: Bool)
        case markdown(String, rendered: NSAttributedString, note: String)
        case image(NSImage, note: String)
        case message(String)
    }

    @State private var content = Content.message("Select a file to see it here.")
    @State private var showSource = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(target.name.isEmpty ? "Quick View" : target.name)
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(note).font(.caption).foregroundStyle(.secondary)
                Spacer()
                if case .markdown = content {
                    Toggle("Source", isOn: $showSource)
                        .toggleStyle(.button)
                        .controlSize(.small)
                        .help("Show the Markdown text instead of the rendered view")
                }
            }
            switch content {
            case .text(let text, _, let atEnd):
                ReadOnlyTextView(text: text, scrollToEnd: atEnd)
            case .markdown(let text, let rendered, _):
                if showSource {
                    ReadOnlyTextView(text: text, scrollToEnd: false)
                } else {
                    RichTextView(text: rendered)
                }
            case .image(let image, _):
                Image(nsImage: image)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .message(let message):
                Text(message)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(minHeight: 140, idealHeight: 240)
        .task(id: target.key) {
            // A short pause keeps moving through a list quick.
            try? await Task.sleep(nanoseconds: 120_000_000)
            guard !Task.isCancelled else { return }
            let loaded = await Self.load(target)
            guard !Task.isCancelled else { return }
            content = loaded
        }
    }

    private var note: String {
        switch content {
        case .text(_, let note, _), .markdown(_, _, let note), .image(_, let note): return note
        case .message: return ""
        }
    }

    private static func load(_ target: QuickViewTarget) async -> Content {
        let name = target.name
        let fromEnd = QuickView.readsFromEnd(name)
        let format = { (bytes: Int64) in ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }
        switch target {
        case .nothing:
            return .message("Select a file to see it here.")
        case .local(_, true, _), .remote(_, _, true, _, _):
            return .message("A folder. Open it to see what is inside.")
        case .local(let url, _, _):
            if QuickView.kind(name) == .image {
                let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.int64Value ?? 0
                guard size <= QuickView.imageLimit else {
                    return .message("This image is too large for the quick view (\(format(size))).")
                }
                return image(at: url, note: format(size), temporary: false)
            }
            do {
                let (text, size) = try await Task.detached { try QuickView.readLocal(url, fromEnd: fromEnd) }.value
                let shown = try QuickView.text(text, size: size, fromEnd: fromEnd)
                return textContent(name, shown, note: QuickView.note(size: size, shown: text.utf8.count, fromEnd: fromEnd), fromEnd: fromEnd)
            } catch {
                return .message(error.localizedDescription)
            }
        case .remote(let session, let path, _, let size, _):
            do {
                if QuickView.kind(name) == .image {
                    if let size, size > QuickView.imageLimit {
                        return .message("This image is too large for the quick view (\(format(size))).")
                    }
                    let copy = try await session.downloadPreviewCopy(of: path)
                    return image(at: copy, note: size.map(format) ?? "", temporary: true)
                }
                let (text, total) = try await session.readSample(path, maxBytes: QuickView.textLimit, fromEnd: fromEnd)
                let shown = try QuickView.text(text, size: total, fromEnd: fromEnd)
                return textContent(name, shown, note: QuickView.note(size: total, shown: text.utf8.count, fromEnd: fromEnd), fromEnd: fromEnd)
            } catch {
                return .message(error.localizedDescription)
            }
        }
    }

    private static func textContent(_ name: String, _ text: String, note: String, fromEnd: Bool) -> Content {
        guard Markdown.isMarkdown(name), !fromEnd else { return .text(text, note: note, atEnd: fromEnd) }
        return .markdown(text, rendered: MarkdownRenderer.render(Markdown.parse(text)), note: note)
    }

    private static func image(at url: URL, note: String, temporary: Bool) -> Content {
        defer { if temporary { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) } }
        guard let data = try? Data(contentsOf: url), let image = NSImage(data: data) else {
            return .message("This image format cannot be shown.")
        }
        let size = image.representations.first.map { "\($0.pixelsWide) × \($0.pixelsHigh) px" } ?? ""
        return .image(image, note: [note, size].filter { !$0.isEmpty }.joined(separator: ", "))
    }
}

/// A read-only, selectable monospaced text view that handles large text quickly.
private struct ReadOnlyTextView: NSViewRepresentable {
    let text: String
    let scrollToEnd: Bool

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSTextView.scrollableTextView()
        if let textView = scrollView.documentView as? NSTextView {
            textView.isEditable = false
            textView.isSelectable = true
            textView.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
            textView.textContainerInset = NSSize(width: 4, height: 4)
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView, textView.string != text else { return }
        textView.string = text
        if scrollToEnd {
            textView.scrollToEndOfDocument(nil)
        } else {
            textView.scrollToBeginningOfDocument(nil)
        }
    }
}

/// Read-only rendered text (Markdown); scrolls to the top when a new text arrives.
private struct RichTextView: NSViewRepresentable {
    let text: NSAttributedString

    final class Coordinator {
        var shown: NSAttributedString?
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSTextView.scrollableTextView()
        if let textView = scrollView.documentView as? NSTextView {
            textView.isEditable = false
            textView.isSelectable = true
            textView.isRichText = true
            textView.textContainerInset = NSSize(width: 12, height: 10)
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView, context.coordinator.shown !== text else { return }
        context.coordinator.shown = text
        textView.textStorage?.setAttributedString(text)
        textView.scrollToBeginningOfDocument(nil)
    }
}

/// Turns Markdown blocks into styled text for the quick view (port of `render_markdown` in
/// `ui/quick_view.rs`): a serif reading font, warm accent for links, markers and inline code,
/// tinted boxes for code and tables. Links are styled only, never opened.
enum MarkdownRenderer {
    static let accent = NSColor(srgbRed: 0.851, green: 0.467, blue: 0.341, alpha: 1)
    private static let tint = NSColor.gray.withAlphaComponent(0.13)
    private static let codeBackground = NSColor.gray.withAlphaComponent(0.18)
    private static let bodySize: CGFloat = 13.5

    static func serif(_ size: CGFloat, bold: Bool = false, italic: Bool = false) -> NSFont {
        var descriptor = NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular).fontDescriptor
        descriptor = descriptor.withDesign(.serif) ?? descriptor
        if italic {
            descriptor = descriptor.withSymbolicTraits(descriptor.symbolicTraits.union(.italic))
        }
        return NSFont(descriptor: descriptor, size: size) ?? .systemFont(ofSize: size)
    }

    private static func paragraph(before: CGFloat = 0, after: CGFloat = 8, indent: CGFloat = 0,
                                  hanging: CGFloat = 0, block: NSTextBlock? = nil,
                                  alignment: NSTextAlignment = .natural) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.paragraphSpacingBefore = before
        style.paragraphSpacing = after
        style.lineSpacing = 2
        style.firstLineHeadIndent = indent
        style.headIndent = indent + hanging
        style.alignment = alignment
        if hanging > 0 {
            style.tabStops = [NSTextTab(textAlignment: .left, location: indent + hanging)]
            style.defaultTabInterval = hanging
        }
        if let block { style.textBlocks = [block] }
        return style
    }

    private static func box() -> NSTextBlock {
        let block = NSTextBlock()
        block.backgroundColor = tint
        block.setContentWidth(100, type: .percentageValueType)
        block.setWidth(10, type: .absoluteValueType, for: .padding)
        block.setWidth(4, type: .absoluteValueType, for: .margin, edge: .minY)
        block.setWidth(10, type: .absoluteValueType, for: .margin, edge: .maxY)
        return block
    }

    private static func spans(_ spans: [Markdown.Span], size: CGFloat, bold: Bool = false, italic: Bool = false,
                              color: NSColor = .labelColor, style: NSParagraphStyle) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for span in spans {
            var attributes: [NSAttributedString.Key: Any] = [.paragraphStyle: style, .foregroundColor: color]
            if span.style.code {
                attributes[.font] = NSFont.monospacedSystemFont(ofSize: size * 0.88, weight: .regular)
                attributes[.backgroundColor] = codeBackground
                attributes[.foregroundColor] = accent
            } else {
                attributes[.font] = serif(size, bold: bold || span.style.bold, italic: italic || span.style.italic)
            }
            if span.style.link {
                attributes[.foregroundColor] = accent
                attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
            }
            if span.style.strike {
                attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
            }
            out.append(NSAttributedString(string: span.text, attributes: attributes))
        }
        out.append(NSAttributedString(string: "\n", attributes: [.paragraphStyle: style, .font: serif(size)]))
        return out
    }

    private static func plain(_ text: String, font: NSFont, color: NSColor = .labelColor,
                              style: NSParagraphStyle) -> NSAttributedString {
        NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color, .paragraphStyle: style])
    }

    static func render(_ blocks: [Markdown.Block]) -> NSAttributedString {
        let out = NSMutableAttributedString()
        let mono = NSFont.monospacedSystemFont(ofSize: bodySize * 0.88, weight: .regular)
        for block in blocks {
            switch block {
            case .heading(let level, let content):
                let sizes: [CGFloat] = [1.55, 1.32, 1.15, 1.05, 1.0, 0.95]
                let style = paragraph(before: level <= 2 ? 12 : 6, after: level <= 2 ? 6 : 4)
                out.append(spans(content, size: bodySize * sizes[min(max(level, 1), 6) - 1], bold: true, style: style))
            case .paragraph(let content):
                out.append(spans(content, size: bodySize, style: paragraph()))
            case .item(let depth, let marker, let content):
                let style = paragraph(after: 4, indent: 8 + 22 * CGFloat(min(depth, 6)), hanging: 18)
                out.append(plain(marker + "\t", font: serif(bodySize, bold: true), color: accent, style: style))
                out.append(spans(content, size: bodySize, style: style))
            case .quote(let content):
                let style = paragraph(indent: 4, hanging: 14)
                out.append(plain("▎\t", font: serif(bodySize), color: accent, style: style))
                out.append(spans(content, size: bodySize, italic: true, color: .secondaryLabelColor, style: style))
            case .code(let language, let text):
                let style = paragraph(after: 0, block: box())
                if !language.isEmpty {
                    out.append(plain(language + "\n", font: .systemFont(ofSize: bodySize * 0.75), color: .secondaryLabelColor, style: style))
                }
                out.append(plain(text + "\n", font: mono, style: style))
            case .table(let header, let rows):
                let style = paragraph(after: 0, block: box())
                for (index, line) in Markdown.tableLines(header: header, rows: rows).enumerated() {
                    let font = index == 0 ? NSFont.monospacedSystemFont(ofSize: bodySize * 0.88, weight: .bold) : mono
                    out.append(plain(line + "\n", font: font, style: style))
                }
            case .rule:
                out.append(plain(String(repeating: "─", count: 24) + "\n", font: serif(bodySize),
                                 color: .tertiaryLabelColor, style: paragraph(before: 4, after: 12, alignment: .center)))
            }
        }
        // No empty line at the end.
        if out.string.hasSuffix("\n") {
            out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1))
        }
        return out
    }
}
