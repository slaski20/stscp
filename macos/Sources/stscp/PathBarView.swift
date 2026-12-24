// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// The path in a panel's header (port of `ui/path_bar.rs`): every folder in it is a button. A click
/// beside them, the pencil or ⌘L turns it into a text field for typing a path.
struct PathBarView: View {
    let path: String
    @Binding var isEditing: Bool
    /// Gets the path of a clicked folder, or what was typed.
    let onNavigate: (String) -> Void

    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        if isEditing {
            TextField("Path", text: $text)
                .textFieldStyle(.roundedBorder)
                .font(.system(.callout, design: .monospaced))
                .focused($focused)
                .onAppear {
                    text = path
                    // The field can take the keyboard only once it is in the window.
                    Task { @MainActor in focused = true }
                }
                .onSubmit {
                    let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
                    isEditing = false
                    if !typed.isEmpty { onNavigate(typed) }
                }
                .onExitCommand { isEditing = false }
                .onChange(of: focused) { if !$0 { isEditing = false } }
        } else {
            HStack(spacing: 4) {
                crumbs
                Button { isEditing = true } label: { Image(systemName: "pencil") }
                    .buttonStyle(.borderless)
                    .help("Type a path (⌘L)")
            }
        }
    }

    private var crumbs: some View {
        let parts = Breadcrumbs(path)
        return ScrollViewReader { proxy in
            // A path wider than the panel shows its end; scrolling leads to the rest.
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 1) {
                    if let root = parts.root { button(root) }
                    if !parts.hidden.isEmpty {
                        Menu {
                            ForEach(parts.hidden) { crumb in
                                Button { onNavigate(crumb.path) } label: { Label(crumb.name, systemImage: "folder") }
                            }
                        } label: {
                            Image(systemName: "ellipsis")
                        }
                        .menuStyle(.borderlessButton)
                        .menuIndicator(.hidden)
                        .fixedSize()
                        .help("Folders in between")
                        separator
                    }
                    ForEach(parts.tail) { crumb in
                        if crumb != parts.tail.first { separator }
                        if crumb == parts.tail.last {
                            Text(crumb.shortName)
                                .fontWeight(.semibold)
                                .padding(.horizontal, 5)
                                .help(crumb.path)
                                .id("current")
                        } else {
                            button(crumb)
                        }
                    }
                }
                .font(.callout)
            }
            // A scroll view would otherwise take all the height it can get.
            .fixedSize(horizontal: false, vertical: true)
            .contentShape(Rectangle())
            .onTapGesture { isEditing = true }
            .onAppear { proxy.scrollTo("current", anchor: .trailing) }
            .onChange(of: path) { _ in
                Task { @MainActor in proxy.scrollTo("current", anchor: .trailing) }
            }
        }
    }

    private var separator: some View {
        Image(systemName: "chevron.right")
            .font(.system(size: 8, weight: .semibold))
            .foregroundStyle(.tertiary)
    }

    private func button(_ crumb: Breadcrumbs.Crumb) -> some View {
        Button(crumb.shortName) { onNavigate(crumb.path) }
            .buttonStyle(CrumbButtonStyle())
            .help(crumb.path)
    }
}

/// Plain text that gets a rounded background under the pointer.
private struct CrumbButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { Crumb(configuration: configuration) }

    private struct Crumb: View {
        let configuration: ButtonStyleConfiguration
        @State private var isHovered = false

        var body: some View {
            configuration.label
                .foregroundStyle(.secondary)
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(RoundedRectangle(cornerRadius: 5)
                    .fill(Color.accentColor.opacity(configuration.isPressed ? 0.3 : isHovered ? 0.15 : 0)))
                .contentShape(Rectangle())
                .onHover { isHovered = $0 }
        }
    }
}
