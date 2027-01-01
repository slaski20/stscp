// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// The Compare & Sync sheet (⌘⇧C; port of `ui/folder_sync.rs`): lists the local and the remote
/// folder of the panels, shows what is missing, newer or different, and what the chosen direction
/// would do with each item. Synchronize asks once more, then hands the plan to the commander view,
/// which queues the transfers and sends deletes to the trash. With "This Mac" in the right panel
/// both folders are local: "upload" then means left → right.
struct FolderSyncView: View {
    let localRoot: URL
    let target: FolderSyncTarget
    /// The approved plan and the names skipped inside transferred folders.
    let onRun: (FolderSync.Plan, [String]) -> Void
    let onClose: () -> Void

    @State private var excludeText = ""
    @State private var direction = FolderSync.Direction.upload
    @State private var deleteExtra = false
    @State private var showAll = false
    @State private var rows: [FolderSync.Row] = []
    @State private var status = ""
    /// False when a listing was cut off: syncing could then delete what was not listed.
    @State private var complete = false
    @State private var request = 0
    @State private var confirming = false

    /// At most this many rows are listed; the plan always covers all of them.
    private static let shownRows = 1500

    private struct Visible: Identifiable {
        let row: FolderSync.Row
        let action: FolderSync.Action
        var id: String { row.path }
    }

    private var effectiveDeleteExtra: Bool { deleteExtra && direction != .both }

    private var plan: FolderSync.Plan {
        FolderSync.plan(rows, direction: direction, deleteExtra: effectiveDeleteExtra)
    }

    private var visible: [Visible] {
        rows.map { Visible(row: $0, action: $0.action(direction, deleteExtra: effectiveDeleteExtra)) }
            .filter { showAll || !$0.action.isQuiet }
    }

    private var summary: String {
        let differing = rows.filter { $0.status != .same && $0.inside == nil }.count
        let first = "\(rows.count) items compared, \(differing) differ\(differing == 1 ? "s" : "")."
        return ([first] + plan.summary(localPair: isLocalPair)).joined(separator: "\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Compare & Sync Folders").font(.title3.bold())
            Text(isLocalPair ? "Left: \(localRoot.path)\nRight: \(target.label)"
                 : "This Mac: \(localRoot.path)\nServer: \(target.label)")
                .font(.callout)
                .textSelection(.enabled)
            HStack {
                Text("Skip names").foregroundStyle(.secondary)
                TextField(".git, node_modules, *.tmp", text: $excludeText)
                    .onSubmit { compare() }
                Button("Compare Again") { compare() }
            }
            HStack(spacing: 16) {
                Picker("Direction", selection: $direction) {
                    Text(isLocalPair ? "Left → right" : "Upload: this Mac → server").tag(FolderSync.Direction.upload)
                    Text(isLocalPair ? "Right → left" : "Download: server → this Mac").tag(FolderSync.Direction.download)
                    Text("Both ways: the newer file wins").tag(FolderSync.Direction.both)
                }
                .labelsHidden()
                .frame(width: 280)
                Toggle("Also delete what the source does not have", isOn: $deleteExtra)
                    .disabled(direction == .both)
                    .help(isLocalPair ? "Deleted items go to the Trash."
                          : "Server items go to the server trash (Undo brings them back); local items go to the Trash.")
                Toggle("Show identical items", isOn: $showAll)
            }
            List {
                ForEach(visible.prefix(Self.shownRows)) { item in
                    rowView(item)
                }
                if visible.count > Self.shownRows {
                    Text("…and \(visible.count - Self.shownRows) more items (all are part of the plan)")
                        .foregroundStyle(.secondary)
                }
                if visible.isEmpty, !rows.isEmpty {
                    Text("Nothing differs. Show identical items to see them.").foregroundStyle(.secondary)
                }
            }
            .listStyle(.bordered(alternatesRowBackgrounds: true))
            if !status.isEmpty {
                Text(status).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Text(summary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("Close", action: onClose).keyboardShortcut(.cancelAction)
                Spacer()
                Button("Synchronize…") { confirming = true }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!complete || plan.isEmpty)
            }
        }
        .padding(16)
        .frame(width: 860, height: 640)
        .onAppear { compare() }
        .alert("Synchronize these folders?", isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button("Synchronize") {
                guard complete, !plan.isEmpty else { return }
                onRun(plan, FolderSync.parseExclude(excludeText))
            }
        } message: {
            Text((plan.summary(localPair: isLocalPair) + (plan.replaced > 0 ? ["Replaced files cannot be brought back with Undo."] : []))
                .joined(separator: "\n"))
        }
    }

    private var isLocalPair: Bool {
        if case .local = target { return true }
        return false
    }

    /// "status · here: … · server: …", or left and right for two local folders.
    private func details(_ row: FolderSync.Row) -> String {
        let (here, there) = isLocalPair ? ("left", "right") : ("here", "server")
        return "\(row.status.label) · \(here): \(Self.sideText(row.local)) · \(there): \(Self.sideText(row.remote))"
    }

    private func rowView(_ item: Visible) -> some View {
        HStack(spacing: 10) {
            Text(item.action.symbol)
                .font(.system(.body, design: .monospaced))
                .frame(width: 18)
            VStack(alignment: .leading, spacing: 1) {
                Text(item.row.isDirectory ? item.row.path + "/" : item.row.path)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(details(item.row))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            Text(item.action.description(localPair: isLocalPair)).font(.caption)
        }
        .opacity(item.action.isQuiet ? 0.55 : 1)
    }

    private static func sideText(_ entry: TreeEntry?) -> String {
        guard let entry else { return "—" }
        if entry.isDirectory { return "folder" }
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        let date = formatter.string(from: Date(timeIntervalSince1970: TimeInterval(entry.modified)))
        return "\(ByteCountFormatter.string(fromByteCount: entry.size, countStyle: .file)), \(date)"
    }

    private func compare() {
        request += 1
        let current = request
        status = "Comparing…"
        complete = false
        let exclude = FolderSync.parseExclude(excludeText)
        let localRoot = localRoot
        let target = target
        Task {
            do {
                let local = try await Task.detached {
                    try FolderSync.listLocal(localRoot, exclude: exclude, limit: FolderSync.listLimit)
                }.value
                let remote: ([TreeEntry], Bool)
                switch target {
                case .server(let session, let path):
                    remote = try await session.listTree(path, exclude: exclude, limit: FolderSync.listLimit)
                case .local(let url):
                    remote = try await Task.detached {
                        try FolderSync.listLocal(url, exclude: exclude, limit: FolderSync.listLimit)
                    }.value
                }
                guard current == request else { return }
                rows = FolderSync.compare(local: local.0, remote: remote.0)
                complete = !local.1 && !remote.1
                status = complete ? "" : "One of the folders has more than \(FolderSync.listLimit) items, so only part of it "
                    + "was compared and it cannot be synchronized. Compare a smaller folder, or skip large subfolders above."
            } catch {
                guard current == request else { return }
                rows = []
                status = error.localizedDescription
            }
        }
    }
}

/// The other side of Compare & Sync: a server folder, or a second local folder ("This Mac").
enum FolderSyncTarget: Sendable {
    case server(SSHSession, String)
    case local(URL)

    var label: String {
        switch self {
        case .server(_, let path): return path
        case .local(let url): return url.path
        }
    }
}
