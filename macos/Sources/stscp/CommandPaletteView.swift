// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// All Commands (⌘⇧P): every command of the window in one searchable list, grouped into files,
/// servers, window and assistant, so the toolbar and
/// menus can stay small. Typing filters by name and keywords; Return runs the first match. No AI:
/// the plain-words command bar is ⌘K. Port of `ui/palette.rs`.
enum CommandPalette {
    /// The groups of the list, in the order shown.
    enum Category: String, CaseIterable, Identifiable {
        case files = "Files"
        case servers = "Servers"
        case window = "Window"
        case assistant = "Assistant"

        var id: String { rawValue }

        var symbol: String {
            switch self {
            case .files: "folder"
            case .servers: "server.rack"
            case .window: "macwindow"
            case .assistant: "sparkles"
            }
        }
    }

    struct Command: Identifiable {
        let category: Category
        let title: String
        let keys: String
        let action: CommanderAction
        let keywords: String
        var id: String { title }
    }

    static let commands: [Command] = [
        Command(category: .files, title: "Copy to the Other Panel", keys: "F5", action: .copy,
                keywords: "upload download transfer"),
        Command(category: .files, title: "Move to the Other Panel", keys: "F6", action: .move,
                keywords: "upload download transfer"),
        Command(category: .files, title: "View in Editor", keys: "F3", action: .viewFile, keywords: "open read"),
        Command(category: .files, title: "Edit (Upload on Save)", keys: "F4", action: .editFile, keywords: "open change"),
        Command(category: .files, title: "Quick View", keys: "⌘Y", action: .quickView, keywords: "preview image log"),
        Command(category: .files, title: "Rename", keys: "⌘↩", action: .rename, keywords: "name"),
        Command(category: .files, title: "Rename Items (Batch)", keys: "⇧F2", action: .batchRename,
                keywords: "rename many regex pattern"),
        Command(category: .files, title: "New Folder", keys: "⌘⇧N", action: .newFolder, keywords: "mkdir directory create"),
        Command(category: .files, title: "New File", keys: "⌥⌘N", action: .newFile,
                keywords: "touch create empty document"),
        Command(category: .files, title: "Delete", keys: "⌘⌫", action: .delete, keywords: "remove trash rm"),
        Command(category: .files, title: "Permissions…", keys: "", action: .changePermissions,
                keywords: "chmod mode rights"),
        Command(category: .files, title: "Compare & Sync Folders…", keys: "⌘⇧C", action: .compareFolders,
                keywords: "synchronize diff mirror"),
        Command(category: .servers, title: "Site Manager", keys: "⌘⇧S", action: .siteManager,
                keywords: "connect servers hosts"),
        Command(category: .servers, title: "Disconnect", keys: "⌘⇧D", action: .disconnect, keywords: "close connection"),
        Command(category: .servers, title: "Open Terminal", keys: "⌥⌘T", action: .openTerminal,
                keywords: "shell ssh console"),
        Command(category: .servers, title: "Copy to Another Server…", keys: "⌘⇧X", action: .copyToServer,
                keywords: "server to server transfer relay migrate"),
        Command(category: .servers, title: "Send to Servers…", keys: "⌘⇧U", action: .sendToServers,
                keywords: "deploy multiple servers upload many"),
        Command(category: .servers, title: "Versions of This File…", keys: "⌘⇧V", action: .versions,
                keywords: "history restore older backup diff compare overwritten"),
        Command(category: .servers, title: "Undo Last Server Change", keys: "⌥⌘Z", action: .undo,
                keywords: "revert restore"),
        Command(category: .servers, title: "Operation Log", keys: "", action: .operationLog,
                keywords: "history journal undo"),
        Command(category: .servers, title: "Empty Server Trash…", keys: "", action: .emptyTrash,
                keywords: "delete permanently"),
        Command(category: .servers, title: "Activity Summary", keys: "", action: .activitySummary,
                keywords: "tips statistics"),
        Command(category: .window, title: "Refresh", keys: "⌘R", action: .refresh, keywords: "reload"),
        Command(category: .window, title: "Show Hidden Files", keys: "", action: .toggleHidden, keywords: "dotfiles"),
        Command(category: .window, title: "Type a Path", keys: "⌘L", action: .editPath,
                keywords: "go to folder location address open"),
        Command(category: .window, title: "Focus Local Panel", keys: "⌘1", action: .focusLocal, keywords: "left"),
        Command(category: .window, title: "Focus Remote Panel", keys: "⌘2", action: .focusRemote, keywords: "right"),
        Command(category: .window, title: "Right Panel: This Mac or Server", keys: "⌘⇧L", action: .toggleRightPanel,
                keywords: "local folder two local panels copy between folders disk usb"),
        Command(category: .window, title: "New Tab", keys: "⌘T", action: .newTab, keywords: "open"),
        Command(category: .window, title: "Show or Hide the Function Key Bar", keys: "", action: .toggleFunctionBar,
                keywords: "buttons bottom layout"),
        Command(category: .assistant, title: "Command Bar (AI)", keys: "⌘K", action: .commandBar,
                keywords: "assistant ask plain words"),
        Command(category: .assistant, title: "Smart Search (AI)", keys: "⌘⇧F", action: .smartSearch,
                keywords: "find assistant"),
        Command(category: .assistant, title: "AI Preview", keys: "⇧F3", action: .aiPreview,
                keywords: "summarize explain compare assistant"),
        Command(category: .assistant, title: "What Takes Space on the Server?", keys: "", action: .serverSpace,
                keywords: "disk usage du cleanup assistant"),
        Command(category: .assistant, title: "Duplicates and Junk", keys: "", action: .duplicates,
                keywords: "identical cleanup assistant"),
        Command(category: .assistant, title: "What Happened Then? (Logs)", keys: "", action: .logWindow,
                keywords: "logs time assistant"),
        Command(category: .assistant, title: "Show Next AI Request Before Sending", keys: "", action: .previewNextAIRequest,
                keywords: "privacy preview assistant what is sent"),
        Command(category: .assistant, title: "AI Request Log", keys: "", action: .aiRequestLog,
                keywords: "privacy tokens cost usage assistant history"),
    ]

    /// How well `query` matches: words must all appear (title, keywords or keys); a title that
    /// starts with the query ranks first. `nil` when it does not match.
    static func score(_ query: String, _ command: Command) -> Int? {
        let query = query.trimmingCharacters(in: .whitespaces).lowercased()
        if query.isEmpty { return 0 }
        let title = command.title.lowercased()
        let haystack = "\(title) \(command.keywords) \(command.keys.lowercased())"
        guard query.split(separator: " ").allSatisfy({ haystack.contains($0) }) else { return nil }
        if title.hasPrefix(query) { return 0 }
        if title.split(whereSeparator: { !$0.isLetter && !$0.isNumber }).contains(where: { $0.hasPrefix(query) }) { return 1 }
        if title.contains(query) { return 2 }
        return 3
    }

    /// The matching commands of `category` (`nil`: all), best first, keeping the list order among equals.
    static func filter(_ query: String, category: Category? = nil) -> [Command] {
        commands.enumerated()
            .filter { category == nil || $0.element.category == category }
            .compactMap { index, command in score(query, command).map { (score: $0, index: index, command: command) } }
            .sorted { ($0.score, $0.index) < ($1.score, $1.index) }
            .map(\.command)
    }
}

struct CommandPaletteView: View {
    let onRun: (CommanderAction) -> Void
    let onClose: () -> Void

    @State private var query = ""
    @State private var selection = 0
    /// `nil` shows every group.
    @State private var category: CommandPalette.Category?
    @FocusState private var focused: Bool

    private var matches: [CommandPalette.Command] { CommandPalette.filter(query, category: category) }
    private var searching: Bool { !query.trimmingCharacters(in: .whitespaces).isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField("Type a command…", text: $query)
                .textFieldStyle(.roundedBorder)
                .focused($focused)
                .onSubmit(runSelected)
                .onChange(of: query) { _ in selection = 0 }
            HStack(spacing: 4) {
                groupButton("All", symbol: nil, category: nil)
                ForEach(CommandPalette.Category.allCases) { group in
                    groupButton(group.rawValue, symbol: group.symbol, category: group)
                }
            }
            ScrollViewReader { proxy in
                List {
                    ForEach(Array(matches.enumerated()), id: \.element.id) { index, command in
                        if startsGroup(index) {
                            Text(command.category.rawValue)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .padding(.top, index == 0 ? 0 : 8)
                        }
                        row(command, selected: index == selection)
                            .id(index)
                    }
                }
                .onChange(of: selection) { proxy.scrollTo($0) }
            }
            Text("Return runs the selected command · Esc closes · ⌘K asks the assistant in plain words")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .padding(12)
        .frame(width: 560, height: 520)
        .onAppear { focused = true }
        .onExitCommand(perform: onClose)
        .background(ArrowKeyMonitor(whileTyping: true) { delta, _ in
            selection = max(0, min(matches.count - 1, selection + delta))
        })
    }

    /// Group titles, only in the full list: matches are ordered by how well they fit.
    private func startsGroup(_ index: Int) -> Bool {
        guard category == nil, !searching else { return false }
        return index == 0 || matches[index - 1].category != matches[index].category
    }

    private func row(_ command: CommandPalette.Command, selected: Bool) -> some View {
        HStack {
            Text(command.title)
            Spacer()
            if searching, category == nil {
                Text(command.category.rawValue).font(.caption).foregroundStyle(.secondary)
            }
            Text(command.keys).foregroundStyle(.secondary)
        }
        .padding(.vertical, 2)
        .listRowBackground(selected ? Color.accentColor.opacity(0.25) : Color.clear)
        .contentShape(Rectangle())
        .onTapGesture { run(command) }
    }

    private func groupButton(_ title: String, symbol: String?, category group: CommandPalette.Category?) -> some View {
        let chosen = category == group
        return Button {
            category = group
            selection = 0
            focused = true
        } label: {
            HStack(spacing: 5) {
                if let symbol { Image(systemName: symbol) }
                Text(title).fontWeight(chosen ? .semibold : .regular)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(Capsule().fill(chosen ? Color.accentColor.opacity(0.22) : Color.clear))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }

    private func runSelected() {
        guard matches.indices.contains(selection) else { return }
        run(matches[selection])
    }

    private func run(_ command: CommandPalette.Command) {
        onClose()
        // After the sheet is gone, so the next sheet can open.
        DispatchQueue.main.async { onRun(command.action) }
    }
}
