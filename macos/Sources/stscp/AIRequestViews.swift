// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import AppKit
import SwiftUI

/// The Send question (port of `ui/ai_requests.rs`): one request exactly as it will go out, shown
/// when Settings > Assistant > "Show each request before sending" is on, or once after ✦ AI >
/// Show Next Request Before Sending. An alert rather than a sheet, so it works over the
/// assistant's own sheets.
enum AIRequestPrompt {
    /// Called once at launch.
    static func install() {
        AIRequestGate.confirm = { preview in
            await MainActor.run { ask(preview) }
        }
    }

    @MainActor
    static func ask(_ preview: AIRequestPreview) -> AIDecision {
        let alert = NSAlert()
        alert.messageText = "Send this request to \(preview.destination)?"
        alert.informativeText = "\(preview.feature.label) · \(preview.model). This is exactly what stscp will send: items "
            + "on the Never send to the AI list are already left out and secret values hidden. Text from files and the "
            + "server is marked as untrusted data for the model."
        alert.addButton(withTitle: "Send")
        alert.addButton(withTitle: "Send All for This Task")
        let cancel = alert.addButton(withTitle: "Don't Send")
        cancel.keyEquivalent = "\u{1b}"
        let scroll = NSTextView.scrollableTextView()
        scroll.frame = NSRect(x: 0, y: 0, width: 640, height: 360)
        scroll.hasVerticalScroller = true
        if let text = scroll.documentView as? NSTextView {
            text.isEditable = false
            text.isSelectable = true
            text.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            text.string = preview.text
        }
        alert.accessoryView = scroll
        NSApp.activate(ignoringOtherApps: true)
        switch alert.runModal() {
        case .alertFirstButtonReturn: return .send
        case .alertSecondButtonReturn: return .sendAll
        default: return .cancel
        }
    }
}

/// Every request stscp sent to a model, newest first: time, feature, model, tokens, estimated
/// cost and outcome; never the content.
struct AIRequestLogView: View {
    @State private var entries: [AILog.Entry] = AILog.shared.entries.reversed()
    @AppStorage(AssistantSettings.dailyTokenLimitKey) private var limit = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(Self.todayText(log: .shared, limit: limit)).font(.headline)
            Text("Every request stscp sent to a model, newest first: when, for which feature, to which model, and the "
                + "tokens it used. The content of requests is not kept. Costs are estimates from Anthropic's list prices.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if entries.isEmpty {
                Text("No requests yet.").foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(Array(entries.enumerated()), id: \.offset) { _, entry in
                    Text(Self.line(entry))
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            HStack {
                Spacer()
                Button("Clear Log") {
                    AILog.shared.clear()
                    entries = []
                }
                Button("Refresh") { entries = AILog.shared.entries.reversed() }
            }
        }
        .padding()
        .frame(minWidth: 640, minHeight: 400)
    }

    private static func costText(_ cost: Double) -> String {
        String(format: cost < 0.01 ? "$%.4f" : "$%.2f", cost)
    }

    static func line(_ entry: AILog.Entry) -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        let time = formatter.string(from: Date(timeIntervalSince1970: TimeInterval(entry.time)))
        let usage = entry.usage
        let tokens = usage.total > 0
            ? "\(usage.input + usage.cacheRead + usage.cacheWrite) in / \(usage.output) out tokens" : "no tokens"
        let cost = entry.cost.flatMap { $0 > 0 ? ", about \(costText($0))" : nil } ?? ""
        return "\(time)  \(entry.feature) · \(entry.model) → \(entry.destination): \(entry.outcome), \(tokens)\(cost)"
    }

    /// Today's use against the limit, for this window and Settings.
    static func todayText(log: AILog, limit: Int) -> String {
        let start = AILog.startOfToday
        let tokens = log.tokens(since: start)
        let cost = log.cost(since: start)
        let limitText = limit == 0 ? "no daily limit" : "daily limit \(limit)"
        let costText = cost > 0 ? ", about \(costText(cost)) with Claude" : ""
        return "Today: \(tokens) tokens\(costText) (\(limitText))."
    }

    @MainActor private static var window: NSWindow?

    /// Opens the log in its own window (or brings it to the front).
    @MainActor
    static func show() {
        if let window {
            window.contentViewController = NSHostingController(rootView: AIRequestLogView())
            window.makeKeyAndOrderFront(nil)
            return
        }
        let window = NSWindow(contentViewController: NSHostingController(rootView: AIRequestLogView()))
        window.title = "AI Request Log"
        window.setContentSize(NSSize(width: 760, height: 480))
        window.isReleasedWhenClosed = false
        window.center()
        self.window = window
        window.makeKeyAndOrderFront(nil)
    }
}
