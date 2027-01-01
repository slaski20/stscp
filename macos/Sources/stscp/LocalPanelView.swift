// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit
import UniformTypeIdentifiers

struct LocalPanelView: View {
    @ObservedObject var model: LocalPanelModel
    let isActive: Bool
    let onActivate: () -> Void
    /// Items to transfer to the remote panel; `true` moves instead of copying.
    let onTransfer: ([LocalFileItem], Bool) -> Void
    /// Opens the Permissions dialog for the selection (chmod).
    let onPermissions: () -> Void
    let onDropDownload: (RemoteDragPayload) -> Bool
    /// Paths of this panel dropped on one of its folders: moves them into that folder.
    let onMoveInto: ([String], String) -> Void
    /// "This Mac" in the right panel: the other panel is local too, so transfers are local copies.
    var title = "Local"
    var otherIsLocal = false
    /// Rows dragged from the other local panel; nil when the other panel is a server.
    var onDropLocal: (([LocalDragPayload.Entry]) -> Bool)?
    /// Shows a server in this panel again (right panel in "This Mac" mode only).
    var onShowServer: (() -> Void)?
    /// The path is a text field (⌘L).
    @Binding var isEditingPath: Bool

    @State private var isDropTargeted = false
    /// The folder row that rows dragged within this panel would move into.
    @State private var dropRow: String?
    /// Free bytes on the disk of the current folder, for the status line.
    @State private var freeBytes: Int64?

    private let sizeFormatter = ByteCountFormatter()
    private let dateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter
    }()

    private let sizeColumnWidth: CGFloat = 90
    private let modifiedColumnWidth: CGFloat = 160
    private let kindColumnWidth: CGFloat = 140

    var body: some View {
        DropTargetContainer(
            acceptedTypes: [NSPasteboard.PasteboardType(UTType.stscpRemotePayload.identifier)]
                + (onDropLocal != nil ? [NSPasteboard.PasteboardType(UTType.stscpLocalPayload.identifier)] : []),
            rowDrop: rowDrop,
            onEntered: { isDropTargeted = true },
            onExited: { isDropTargeted = false },
            onPerform: { pasteboard in handleDrop(pasteboard) }
        ) {
            VStack(spacing: 0) {
                header
                    .background(isActive ? Color.accentColor.opacity(0.08) : Color.primary.opacity(0.025))
                Rectangle()
                    .fill(isActive ? Color.accentColor : Color(nsColor: .separatorColor))
                    .frame(height: isActive ? 2 : 1)
                columnHeader
                Divider()
                fileList
                Divider()
                statusBar
            }
            .task(id: model.currentURL) { freeBytes = Self.freeSpace(at: model.currentURL) }
            .background(isActive ? Color.accentColor.opacity(0.02) : Color.clear)
            .overlay(isDropTargeted ? Color.accentColor.opacity(0.12) : Color.clear)
            .border(isDropTargeted ? Color.accentColor : Color.clear, width: 2)
            .contentShape(Rectangle())
            .onTapGesture { onActivate() }
            .onChange(of: model.selection) { _ in onActivate() }
        }
    }

    private var rowDrop: RowDrop {
        RowDrop(
            type: NSPasteboard.PasteboardType(UTType.stscpLocalPayload.identifier),
            isOwnDrag: { InternalDrag.started(in: model) },
            accepts: { !movedPaths(into: $0).isEmpty },
            hover: { dropRow = $0 },
            perform: { row in
                guard let folder = model.visibleItems.first(where: { $0.id == row }) else { return }
                onMoveInto(movedPaths(into: row), folder.url.path)
            }
        )
    }

    /// What the drag in progress would move into the folder row, empty when it cannot.
    private func movedPaths(into row: String) -> [String] {
        guard let folder = model.visibleItems.first(where: { $0.id == row }), folder.isDirectory,
              let payload = InternalDrag.local else { return [] }
        return InternalDrag.movesInto(folder.url.path, paths: payload.entries.map(\.path))
    }

    private func handleDrop(_ pasteboard: NSPasteboard) -> Bool {
        if let onDropLocal,
           let payload = InternalDrag.payload(LocalDragPayload.self, uti: .stscpLocalPayload, from: pasteboard) {
            // Rows dropped back onto their own folder stay where they are.
            let folder = model.currentURL.standardizedFileURL.path
            let entries = payload.entries.filter {
                URL(fileURLWithPath: $0.path).deletingLastPathComponent().standardizedFileURL.path != folder
            }
            return !entries.isEmpty && onDropLocal(entries)
        }
        guard let payload = InternalDrag.payload(RemoteDragPayload.self, uti: .stscpRemotePayload, from: pasteboard),
              !payload.entries.isEmpty else { return false }
        return onDropDownload(payload)
    }

    private var header: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "desktopcomputer")
                    .foregroundStyle(isActive ? Color.accentColor : Color.secondary)

                Text(title)
                    .font(.headline)

                PathBarView(path: model.currentURL.path, isEditing: $isEditingPath) { path in
                    onActivate()
                    model.navigate(to: URL(fileURLWithPath: (path as NSString).expandingTildeInPath))
                }

                Button {
                    model.reload()
                } label: {
                    Image(systemName: "arrow.clockwise")
                }
                .buttonStyle(.borderless)
                .help("Refresh")

                if let onShowServer {
                    Button {
                        onShowServer()
                    } label: {
                        Image(systemName: "server.rack")
                    }
                    .buttonStyle(.borderless)
                    .help("Show a server in this panel again (⌘⇧L)")
                }
            }

            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                TextField("Filter files", text: $model.query)
                    .textFieldStyle(.plain)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(Color(nsColor: .textBackgroundColor))
            .clipShape(RoundedRectangle(cornerRadius: 6))
        }
        .padding(10)
    }

    private var columnHeader: some View {
        HStack(spacing: 8) {
            SortableColumnTitle(title: "Name", key: .name, order: $model.sortOrder)
                .frame(maxWidth: .infinity, alignment: .leading)
            SortableColumnTitle(title: "Size", key: .size, order: $model.sortOrder, alignment: .trailing)
                .frame(width: sizeColumnWidth, alignment: .trailing)
            SortableColumnTitle(title: "Modified", key: .modified, order: $model.sortOrder)
                .frame(width: modifiedColumnWidth, alignment: .leading)
            SortableColumnTitle(title: "Kind", key: .kind, order: $model.sortOrder)
                .frame(width: kindColumnWidth, alignment: .leading)
        }
        .font(.caption)
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
    }

    /// Items, selection and free space (see `PanelStatus`).
    private var statusBar: some View {
        let selected = model.selectedItems.map { (isDirectory: $0.isDirectory, size: $0.size) }
        let totals = PanelStatus.selectionTotals(selected)
        let count = model.visibleItems.filter { !$0.isParentNavigation }.count
        let text = PanelStatus.summary(items: count, selected: totals.count, selectedBytes: totals.bytes, free: freeBytes,
                                       size: { sizeFormatter.string(fromByteCount: $0) })
        return Text(text)
            .font(.caption)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10)
            .padding(.vertical, 3)
            .background(Color.primary.opacity(0.025))
    }

    private static func freeSpace(at url: URL) -> Int64? {
        let values = try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey])
        if let important = values?.volumeAvailableCapacityForImportantUsage, important > 0 { return important }
        return values?.volumeAvailableCapacity.map { Int64($0) }
    }

    private var fileList: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(model.visibleItems) { item in
                        row(for: item).id(item.id)
                    }
                }
            }
            // Keeps the row reached with the arrow keys in view.
            .onChange(of: model.cursor) { cursor in
                if let cursor { proxy.scrollTo(cursor) }
            }
        }
    }

    @ViewBuilder
    private func row(for item: LocalFileItem) -> some View {
        let isSelected = model.selection.contains(item.id)

        let content = HStack(spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: iconName(for: item))
                    .foregroundStyle(item.isDirectory ? Color.accentColor : Color.secondary)
                    .frame(width: 18)
                Text(item.name)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Text(sizeText(for: item))
                .monospacedDigit()
                .foregroundStyle(.secondary)
                .frame(width: sizeColumnWidth, alignment: .trailing)

            Text(dateText(for: item))
                .foregroundStyle(.secondary)
                .frame(width: modifiedColumnWidth, alignment: .leading)

            Text(item.kind)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .frame(width: kindColumnWidth, alignment: .leading)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(isSelected || dropRow == item.id ? Color.accentColor.opacity(0.25) : Color.clear)
        .background { if item.isDirectory { DropRowMarker(id: item.id) } }
        .overlay { if dropRow == item.id { Rectangle().strokeBorder(Color.accentColor, lineWidth: 2) } }
        .contentShape(Rectangle())
        .gesture(
            TapGesture(count: 2)
                .onEnded { open(item) }
                .exclusively(before: TapGesture(count: 1).onEnded { selectOnClick(item) })
        )
        .contextMenu {
            Button("Open") { open(item) }
            Button(otherIsLocal ? "Copy to Other Panel" : "Copy to Remote") { transferSelection(move: false) }
            Button(otherIsLocal ? "Move to Other Panel" : "Move to Remote") { transferSelection(move: true) }
            Button("Reveal in Finder") { reveal(item) }
            Button("Copy Path") { copyPath(item) }
            if !item.isParentNavigation {
                Button("Rename…") { run(.rename, on: item) }
                Button("Permissions…") { changePermissions(item) }
                Button("Send to Servers…") { run(.sendToServers, on: item) }
            }
            Divider()
            Button("New Folder…") { runInFolder(.newFolder) }
            Button("New File…") { runInFolder(.newFile) }
            Divider()
            Button("Go to Parent") { model.goParent() }
        }

        if item.isParentNavigation {
            content
        } else {
            content.onDrag { InternalDrag.provider(for: dragPayload(for: item), from: model) }
        }
    }

    private func selectOnClick(_ item: LocalFileItem) {
        let flags = NSEvent.modifierFlags
        if flags.contains(.command) {
            if model.selection.contains(item.id) {
                model.selection.remove(item.id)
            } else {
                model.selection.insert(item.id)
            }
            model.selectionAnchor = item.id
        } else if flags.contains(.shift),
                  let anchor = model.selectionAnchor,
                  let anchorIndex = model.visibleItems.firstIndex(where: { $0.id == anchor }),
                  let currentIndex = model.visibleItems.firstIndex(where: { $0.id == item.id }) {
            let range = anchorIndex < currentIndex ? anchorIndex...currentIndex : currentIndex...anchorIndex
            model.selection = Set(model.visibleItems[range].map { $0.id })
        } else {
            model.selection = [item.id]
            model.selectionAnchor = item.id
        }
        model.cursor = item.id
        onActivate()
    }

    private func open(_ item: LocalFileItem) {
        onActivate()
        model.open(item)
    }

    /// A right-click on an item outside the selection acts on that item alone, like Finder.
    private func changePermissions(_ item: LocalFileItem) {
        if !model.selection.contains(item.id) { model.selection = [item.id] }
        onActivate()
        onPermissions()
    }

    /// Selects the right-clicked item (unless it is part of the selection) and runs a window command on it.
    /// Runs a window command on this panel's folder (New Folder, New File).
    private func runInFolder(_ action: CommanderAction) {
        onActivate()
        NotificationCenter.default.post(name: .commanderAction, object: action)
    }

    private func run(_ action: CommanderAction, on item: LocalFileItem) {
        if !model.selection.contains(item.id) { model.selection = [item.id] }
        onActivate()
        NotificationCenter.default.post(name: .commanderAction, object: action)
    }

    private func transferSelection(move: Bool) {
        let items = model.selectedItems
        guard !items.isEmpty else { return }
        onTransfer(items, move)
    }

    private func reveal(_ item: LocalFileItem) {
        NSWorkspace.shared.activateFileViewerSelecting([item.url])
    }

    private func copyPath(_ item: LocalFileItem) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(item.url.path, forType: .string)
    }

    /// Dragging a row that's part of a multi-selection carries the whole selection (files and folders alike); otherwise just that row.
    private func dragPayload(for item: LocalFileItem) -> LocalDragPayload {
        let selected = model.selectedItems
        let source = (selected.count > 1 && selected.contains(where: { $0.id == item.id })) ? selected : [item]
        return LocalDragPayload(entries: source.map { .init(path: $0.url.path, isDirectory: $0.isDirectory) })
    }

    private func iconName(for item: LocalFileItem) -> String {
        if item.isParentNavigation { return "arrowshape.turn.up.left.fill" }
        return item.isDirectory ? "folder.fill" : FileKind.of(item.name).systemImage
    }

    private func sizeText(for item: LocalFileItem) -> String {
        if item.isDirectory || item.isParentNavigation { return "" }
        guard let size = item.size else { return "" }
        return sizeFormatter.string(fromByteCount: size)
    }

    private func dateText(for item: LocalFileItem) -> String {
        if item.isParentNavigation { return "" }
        guard let date = item.modifiedAt else { return "" }
        return dateFormatter.string(from: date)
    }
}
