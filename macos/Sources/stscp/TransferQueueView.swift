// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// Rows shown at once: thousands of rows would make the window crawl. Running and failed
/// transfers come first, then the next queued ones, then the latest finished ones.
private let maxRows = 150

/// Which tasks get a row, in their queue order.
@MainActor
func visibleTransfers(_ tasks: [TransferTask], limit: Int = maxRows) -> [TransferTask] {
    var chosen = Set<ObjectIdentifier>()
    func take(_ items: some Sequence<TransferTask>) {
        for task in items where chosen.count < limit {
            chosen.insert(ObjectIdentifier(task))
        }
    }
    take(tasks.filter {
        switch $0.state {
        case .running, .failed: return true
        default: return false
        }
    })
    take(tasks.filter { $0.state == .queued })
    take(tasks.reversed().filter { $0.state == .completed || $0.state == .cancelled })
    return tasks.filter { chosen.contains(ObjectIdentifier($0)) }
}

/// "Transfers", or with many items "Transfers · 120 of 5000 done · 3 failed".
func transferSummary(total: Int, done: Int, failed: Int, cancelled: Int) -> String {
    guard total > 1 else { return "Transfers" }
    var text = "Transfers · \(done) of \(total) done"
    if failed > 0 { text += " · \(failed) failed" }
    if cancelled > 0 { text += " · \(cancelled) cancelled" }
    return text
}

struct TransferQueueView: View {
    @ObservedObject var queue: TransferQueue
    /// Called with the failure message when "Explain" is pressed on a failed transfer.
    var onExplain: (String) -> Void = { _ in }

    var body: some View {
        let tasks = queue.tasks
        let shown = visibleTransfers(tasks)
        let active = tasks.filter { $0.state.isActive }.count
        VStack(spacing: 0) {
            Divider()
            HStack {
                Text(transferSummary(total: tasks.count,
                                     done: tasks.filter { $0.state == .completed }.count,
                                     failed: tasks.filter { if case .failed = $0.state { return true } else { return false } }.count,
                                     cancelled: tasks.filter { $0.state == .cancelled }.count))
                    .font(.callout.bold())
                Spacer()
                if active > 0 {
                    Button("Cancel All") {
                        queue.cancelAll()
                    }
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .help("Stop every queued and running transfer")
                }
                Button("Clear Finished") {
                    queue.clearFinished()
                }
                .buttonStyle(.borderless)
                .font(.callout)
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)

            ScrollView {
                LazyVStack(spacing: 6) {
                    ForEach(shown) { task in
                        TransferRow(task: task, onExplain: onExplain) { queue.cancel(task) }
                    }
                    if shown.count < tasks.count {
                        Text("… and \(tasks.count - shown.count) more not shown (\(active) left in the queue)")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }
        }
        .frame(height: 130)
        .background(Color(nsColor: .controlBackgroundColor))
    }
}

private struct TransferRow: View {
    @ObservedObject var task: TransferTask
    let onExplain: (String) -> Void
    let onCancel: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: task.relayTo != nil ? "server.rack"
                  : task.isLocal ? "arrow.left.arrow.right.circle"
                  : task.direction == .upload ? "arrow.up.circle" : "arrow.down.circle")
                .foregroundStyle(color)

            Text(task.relayTo.map { "\(task.name) → \($0)" } ?? (task.isMove ? "Move: \(task.name)" : task.name))
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(width: 220, alignment: .leading)

            progressView

            Text(statusText)
                .font(.callout)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .help(statusText)

            if case .failed(let message) = task.state {
                Spacer(minLength: 4)
                Button("Explain") { onExplain(message) }
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .help("What went wrong and how to fix it")
            }
            if task.state.isActive {
                Spacer(minLength: 4)
                Button(action: onCancel) {
                    Image(systemName: "xmark.circle")
                }
                .buttonStyle(.borderless)
                .help("Cancel this transfer")
            }
        }
    }

    private var color: Color {
        switch task.state {
        case .completed: return .successText
        case .failed: return .errorText
        case .cancelled: return .warningText
        default: return .accentColor
        }
    }

    @ViewBuilder
    private var progressView: some View {
        switch task.state {
        case .running(let progress):
            if let progress {
                ProgressView(value: progress)
                    .frame(width: 160)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .frame(width: 160, alignment: .leading)
            }
        case .queued:
            ProgressView(value: 0)
                .frame(width: 160)
        case .completed:
            ProgressView(value: 1)
                .frame(width: 160)
        case .failed, .cancelled:
            ProgressView(value: 0)
                .frame(width: 160)
        }
    }

    private var statusText: String {
        switch task.state {
        case .queued: return "Queued"
        case .running(let progress):
            if let progress { return "\(Int(progress * 100))%" }
            return "Working..."
        case .completed: return ([task.isMove ? "Moved" : "Done"] + task.notes).joined(separator: " · ")
        case .failed(let message): return "Failed: \(message)"
        case .cancelled: return "Cancelled"
        }
    }
}
