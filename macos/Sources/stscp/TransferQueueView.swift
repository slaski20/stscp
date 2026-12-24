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
        case .running, .failed, .interrupted: return true
        default: return false
        }
    })
    take(tasks.filter { $0.state == .queued })
    take(tasks.reversed().filter { $0.state == .completed || $0.state == .cancelled })
    return tasks.filter { chosen.contains(ObjectIdentifier($0)) }
}

/// "Transfers", or with many items "Transfers · 120 of 5000 done · 3 failed".
func transferSummary(total: Int, done: Int, failed: Int, cancelled: Int, interrupted: Int = 0) -> String {
    guard total > 1 else { return "Transfers" }
    var text = "Transfers · \(done) of \(total) done"
    if failed > 0 { text += " · \(failed) failed" }
    if cancelled > 0 { text += " · \(cancelled) cancelled" }
    if interrupted > 0 { text += " · \(interrupted) not finished" }
    return text
}

struct TransferQueueView: View {
    @ObservedObject var queue: TransferQueue
    /// Called with the failure message when "Explain" is pressed on a failed transfer.
    var onExplain: (String) -> Void = { _ in }
    /// Called with the transfers to run again when "Resume" or "Resume All" is pressed.
    var onResume: ([TransferTask]) -> Void = { _ in }

    var body: some View {
        let tasks = queue.tasks
        let shown = visibleTransfers(tasks)
        let active = tasks.filter { $0.state.isActive }.count
        let interrupted = tasks.filter { $0.state == .interrupted }.count
        let resumable = tasks.filter(\.canResume)
        VStack(spacing: 0) {
            Divider()
            HStack {
                Text(transferSummary(total: tasks.count,
                                     done: tasks.filter { $0.state == .completed }.count,
                                     failed: tasks.filter { if case .failed = $0.state { return true } else { return false } }.count,
                                     cancelled: tasks.filter { $0.state == .cancelled }.count,
                                     interrupted: interrupted))
                    .font(.callout.bold())
                Spacer()
                if !resumable.isEmpty {
                    Button("Resume All") {
                        onResume(resumable)
                    }
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .help("Continue every interrupted and failed transfer of this server")
                }
                if active + interrupted > 0 {
                    Button("Cancel All") {
                        queue.cancelAll()
                    }
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .help("Stop every queued and running transfer, and give up the interrupted ones")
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
                        TransferRow(task: task, onExplain: onExplain, onResume: { onResume([task]) }) { queue.cancel(task) }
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
    let onResume: () -> Void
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
            if task.canResume {
                if task.state == .interrupted { Spacer(minLength: 4) }
                Button("Resume", action: onResume)
                    .buttonStyle(.borderless)
                    .font(.callout)
                    .help(task.saved?.spec.isDirectory == true ? "Transfer the folder again" : "Continue from where it stopped")
            }
            if task.state.isActive || task.state == .interrupted {
                if task.state.isActive { Spacer(minLength: 4) }
                Button(action: onCancel) {
                    Image(systemName: "xmark.circle")
                }
                .buttonStyle(.borderless)
                .help(task.state == .interrupted ? "Give up this transfer" : "Cancel this transfer")
            }
        }
    }

    private var color: Color {
        switch task.state {
        case .completed: return .successText
        case .failed: return .errorText
        case .cancelled, .interrupted: return .warningText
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
        case .failed, .cancelled, .interrupted:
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
        case .interrupted: return "Not finished" + (task.saved.map { " · \($0.site.name)" } ?? "")
        }
    }
}
