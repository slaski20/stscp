// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// One page of the Settings window: a sidebar entry and its sections.
enum SettingsPage: String, CaseIterable, Identifiable {
    case applications, transfers, window, assistant, privacy

    var id: String { rawValue }

    var title: String {
        switch self {
        case .applications: "Applications"
        case .transfers: "Transfers"
        case .window: "Window"
        case .assistant: "Assistant"
        case .privacy: "AI Privacy"
        }
    }

    var description: String {
        switch self {
        case .applications: "Programs that open files and terminals."
        case .transfers: "Speed and safety of uploads and downloads."
        case .window: "Bars and buttons of the main window."
        case .assistant: "The model behind the command bar (⌘K), smart search and Explain."
        case .privacy: "What never goes to the model, checks before sending and the daily limit."
        }
    }

    var symbol: String {
        switch self {
        case .applications: "square.grid.2x2.fill"
        case .transfers: "arrow.up.arrow.down"
        case .window: "macwindow"
        case .assistant: "sparkles"
        case .privacy: "lock.shield.fill"
        }
    }

    var color: Color {
        switch self {
        case .applications: Color(red: 0x25 / 255, green: 0x63 / 255, blue: 0xeb / 255)
        case .transfers: Color(red: 0x05 / 255, green: 0x96 / 255, blue: 0x69 / 255)
        case .window: Color(red: 0xdb / 255, green: 0x27 / 255, blue: 0x77 / 255)
        case .assistant: Color(red: 0x7c / 255, green: 0x3a / 255, blue: 0xed / 255)
        case .privacy: Color(red: 0xd9 / 255, green: 0x77 / 255, blue: 0x06 / 255)
        }
    }
}

/// Settings: pages in a sidebar with colored icon tiles on the left, the page's sections as
/// cards on the right (same layout as `settings_window.rs`). Changes apply at once.
struct SettingsView: View {
    @State private var page: SettingsPage = .applications

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                SettingsTile(symbol: "gearshape.fill", color: .gray, size: 30)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Settings")
                        .font(.system(size: 18, weight: .bold))
                    Text("Changes apply at once and are saved automatically.")
                        .foregroundStyle(.secondary)
                }
                Spacer()
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
            Divider()
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(SettingsPage.allCases) { item in
                        SettingsNavItem(page: item, selected: page == item) { page = item }
                    }
                    Spacer()
                }
                .padding(8)
                .frame(width: 190)
                Divider()
                VStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(page.title)
                            .font(.system(size: 17, weight: .bold))
                        Text(page.description)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.horizontal, 20)
                    .padding(.top, 14)
                    Form {
                        content
                    }
                    .formStyle(.grouped)
                    .id(page)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
            .frame(height: 480)
        }
        .frame(width: 760)
    }

    @ViewBuilder
    private var content: some View {
        switch page {
        case .applications:
            EditorSettingsSection(settings: EditorSettings.shared)
            TerminalSettingsSection(settings: TerminalSettings.shared)
        case .transfers:
            TransferSettingsSection(settings: TransferSettings.shared)
        case .window:
            WindowSettingsSection(settings: TransferSettings.shared)
        case .assistant:
            AssistantSettingsSection(part: .model)
        case .privacy:
            AssistantSettingsSection(part: .privacy)
        }
    }
}

/// An SF Symbol on a colored, rounded tile.
struct SettingsTile: View {
    let symbol: String
    let color: Color
    var size: CGFloat = 20

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)
            .fill(color)
            .frame(width: size, height: size)
            .overlay(
                Image(systemName: symbol)
                    .font(.system(size: size * 0.55, weight: .semibold))
                    .foregroundColor(.white)
            )
            .accessibilityHidden(true)
    }
}

/// The header of a section card: icon tile and title.
struct SettingsCardHeader: View {
    let title: String
    let symbol: String
    let color: Color

    var body: some View {
        HStack(spacing: 8) {
            SettingsTile(symbol: symbol, color: color, size: 20)
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundColor(.primary)
        }
    }
}

/// A sidebar entry: icon tile and page name, highlighted when selected.
private struct SettingsNavItem: View {
    let page: SettingsPage
    let selected: Bool
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                SettingsTile(symbol: page.symbol, color: page.color, size: 22)
                Text(page.title)
                    .font(.system(size: 13, weight: selected ? .semibold : .regular))
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 8)
            .frame(height: 32)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(selected ? Color.accentColor.opacity(0.2) : (hovered ? Color.primary.opacity(0.06) : .clear))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
