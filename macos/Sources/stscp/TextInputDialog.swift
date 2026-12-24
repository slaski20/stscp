// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

struct TextInputDialog: View {
    let title: String
    let message: String
    @Binding var text: String
    let confirmTitle: String
    var allowsEmpty = false
    let onCancel: () -> Void
    let onConfirm: () -> Void

    private var canConfirm: Bool {
        allowsEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title)
                .font(.title3.bold())

            Text(message)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            TextField("", text: $text)
                .textFieldStyle(.roundedBorder)
                .onSubmit {
                    // Return bypasses the disabled button, so apply the same rule here.
                    guard canConfirm else { return }
                    onConfirm()
                }

            HStack {
                Spacer()
                Button("Cancel", action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Button(confirmTitle, action: onConfirm)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canConfirm)
            }
        }
        .padding(20)
        .frame(width: 420)
    }
}
