// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit

/// SwiftUI's `.dropDestination`'s `action` closure never fires on this macOS build even though
/// `isTargeted`/the drag ghost work fine — a platform regression, not an app bug. This wraps SwiftUI
/// content in a real `NSView` that implements `NSDraggingDestination` directly, bypassing SwiftUI's
/// Transferable bridge entirely for the drop side. (The drag *source* side uses `.onDrag` with `InternalDrag`,
/// whose providers hand the data over synchronously.)
struct DropTargetContainer<Content: View>: NSViewRepresentable {
    let acceptedTypes: [NSPasteboard.PasteboardType]
    /// Moves the panel's own rows into the folder row they are dropped on.
    let rowDrop: RowDrop
    let onEntered: () -> Void
    let onExited: () -> Void
    let onPerform: (NSPasteboard) -> Bool
    @ViewBuilder let content: () -> Content

    func makeNSView(context: Context) -> ContainerView {
        let view = ContainerView()
        view.registerForDraggedTypes(acceptedTypes + [rowDrop.type])
        view.acceptedTypes = acceptedTypes
        view.rowDrop = rowDrop
        view.onEntered = onEntered
        view.onExited = onExited
        view.onPerform = onPerform

        let hosting = NSHostingView(rootView: content())
        hosting.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(hosting)
        NSLayoutConstraint.activate([
            hosting.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            hosting.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            hosting.topAnchor.constraint(equalTo: view.topAnchor),
            hosting.bottomAnchor.constraint(equalTo: view.bottomAnchor)
        ])
        view.hostingView = hosting
        return view
    }

    func updateNSView(_ nsView: ContainerView, context: Context) {
        // The accepted types can change (a local panel takes local rows only while the other panel is local too).
        let types = acceptedTypes + [rowDrop.type]
        if Set(nsView.registeredDraggedTypes) != Set(types) {
            nsView.unregisterDraggedTypes()
            nsView.registerForDraggedTypes(types)
        }
        nsView.acceptedTypes = acceptedTypes
        nsView.rowDrop = rowDrop
        nsView.onEntered = onEntered
        nsView.onExited = onExited
        nsView.onPerform = onPerform
        nsView.hostingView?.rootView = content()
    }

    final class ContainerView: NSView {
        var acceptedTypes: [NSPasteboard.PasteboardType] = []
        var rowDrop: RowDrop?
        /// The folder row lit up as the drop target.
        private var hoveredRow: String?
        var onEntered: (() -> Void)?
        var onExited: (() -> Void)?
        var onPerform: ((NSPasteboard) -> Bool)?
        var hostingView: NSHostingView<Content>?

        override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
            if isOwnDrag(sender) { return hoverRow(sender) }
            guard accepts(sender) else { return [] }
            onEntered?()
            return .copy
        }

        override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
            if isOwnDrag(sender) { return hoverRow(sender) }
            return accepts(sender) ? .copy : []
        }

        override func draggingExited(_ sender: NSDraggingInfo?) {
            setHoveredRow(nil)
            onExited?()
        }

        override func draggingEnded(_ sender: NSDraggingInfo) {
            setHoveredRow(nil)
            onExited?()
        }

        /// Rows of this panel; everything else is a drop on the panel as a whole.
        private func isOwnDrag(_ sender: NSDraggingInfo) -> Bool {
            guard let rowDrop else { return false }
            return sender.draggingPasteboard.availableType(from: [rowDrop.type]) != nil && rowDrop.isOwnDrag()
        }

        private func accepts(_ sender: NSDraggingInfo) -> Bool {
            sender.draggingPasteboard.availableType(from: acceptedTypes) != nil
        }

        private func hoverRow(_ sender: NSDraggingInfo) -> NSDragOperation {
            let row = targetRow(sender)
            setHoveredRow(row)
            guard row != nil else { return [] }
            // SwiftUI decides which operations its drags allow.
            return sender.draggingSourceOperationMask.contains(.move) ? .move : .copy
        }

        private func setHoveredRow(_ row: String?) {
            guard row != hoveredRow else { return }
            hoveredRow = row
            rowDrop?.hover(row)
        }

        /// The folder row under the pointer that takes the dragged items.
        private func targetRow(_ sender: NSDraggingInfo) -> String? {
            guard let rowDrop, let row = DropRowMarker.row(at: sender.draggingLocation, in: self),
                  rowDrop.accepts(row) else { return nil }
            return row
        }

        override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
            if isOwnDrag(sender) {
                let row = targetRow(sender)
                setHoveredRow(nil)
                guard let row else { return false }
                rowDrop?.perform(row)
                return true
            }
            let handled = onPerform?(sender.draggingPasteboard) ?? false
            onExited?()
            return handled
        }
    }
}

/// How a panel takes its own rows dropped on one of its folder rows; rows are named by item id.
struct RowDrop {
    /// The pasteboard type of the panel's own drags.
    let type: NSPasteboard.PasteboardType
    let isOwnDrag: () -> Bool
    /// Whether the dragged items can move into this row.
    let accepts: (String) -> Bool
    /// The row to light up, or nil for none.
    let hover: (String?) -> Void
    let perform: (String) -> Void
}

/// Put behind a folder row so that `DropTargetContainer` can tell which row the pointer is over.
struct DropRowMarker: NSViewRepresentable {
    let id: String

    func makeNSView(context: Context) -> MarkerView {
        let view = MarkerView()
        view.rowID = id
        return view
    }

    func updateNSView(_ nsView: MarkerView, context: Context) {
        nsView.rowID = id
    }

    /// The marked row at a point of the window, looked up in the live view tree, so scrolling and
    /// recycled rows need no bookkeeping.
    @MainActor
    static func row(at windowPoint: NSPoint, in view: NSView) -> String? {
        if let marker = view as? MarkerView {
            // `visibleRect` leaves out what is scrolled away.
            return marker.visibleRect.contains(marker.convert(windowPoint, from: nil)) ? marker.rowID : nil
        }
        for child in view.subviews where !child.isHidden {
            if let found = row(at: windowPoint, in: child) { return found }
        }
        return nil
    }

    final class MarkerView: NSView {
        var rowID = ""

        // Clicks belong to the row.
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}
