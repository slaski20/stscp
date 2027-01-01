// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI

/// Settings for the command bar and Explain: Claude (API key) or a local Ollama model (port of
/// the assistant part of `settings_window.rs`). Explanations live in the README.
struct AssistantSettingsSection: View {
    /// Which page shows the section: the model, or what is sent and how much.
    enum Part { case model, privacy }

    var part: Part = .model

    @AppStorage(AssistantSettings.providerKey) private var provider = AssistantSettings.Provider.claude.rawValue
    @AppStorage(AssistantSettings.ollamaURLKey) private var ollamaURL = AssistantSettings.defaultOllamaURL
    @AppStorage(AssistantSettings.ollamaModelKey) private var ollamaModel = ""
    @AppStorage(AssistantSettings.exclusionsKey) private var exclusionsText = AIExclusions.defaultPatterns.joined(separator: "\n")
    @AppStorage(AssistantSettings.askBeforeSendingKey) private var askBeforeSending = false
    @AppStorage(AssistantSettings.dailyTokenLimitKey) private var dailyTokenLimit = 0
    @AppStorage(AssistantSettings.allowInsecureOllamaKey) private var allowInsecureOllama = false

    @State private var keyText = ""
    @State private var keyNote: String?
    /// Bumped after saving or removing, so the status re-reads the key file.
    @State private var revision = 0
    @State private var installed: [String] = []
    @State private var ollamaNote: String?
    @State private var isLoadingModels = false

    var body: some View {
        if part == .model {
            modelSection
        } else {
            privacySections
        }
    }

    private var modelSection: some View {
        Section {
            Picker("Model", selection: $provider) {
                Text("Claude (\(ClaudeAPI.model))").tag(AssistantSettings.Provider.claude.rawValue)
                Text("Ollama (local model)").tag(AssistantSettings.Provider.ollama.rawValue)
            }
            if provider == AssistantSettings.Provider.ollama.rawValue {
                ollamaFields
            } else {
                claudeFields
            }
        } header: {
            SettingsCardHeader(title: "Model", symbol: "sparkles", color: SettingsPage.assistant.color)
        } footer: {
            Text("Details and what is sent where: see docs/assistant.md and docs/privacy.md.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private var privacySections: some View {
        Section {
            TextEditor(text: $exclusionsText)
                .font(.system(.body, design: .monospaced))
                .frame(minHeight: 110)
        } header: {
            SettingsCardHeader(title: "Never send to the AI", symbol: "hand.raised.fill", color: .red)
        } footer: {
            Text("One pattern per line. Matching paths, names and content stay on this computer.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }

        Section {
            Toggle("Show each request before sending", isOn: $askBeforeSending)
            TextField("Daily token limit (0 = none)", value: $dailyTokenLimit, formatter: NumberFormatter())
            HStack {
                Text(AIRequestLogView.todayText(log: .shared, limit: dailyTokenLimit))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("AI Request Log…") { AIRequestLogView.show() }
            }
        } header: {
            SettingsCardHeader(title: "Requests to the AI", symbol: "paperplane.fill", color: SettingsPage.assistant.color)
        } footer: {
            Text("stscp shows exactly what goes to the model and waits for Send. To check just one request, use "
                + "✦ AI > Privacy > Show Next Request Before Sending.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    // MARK: - Claude

    @ViewBuilder
    private var claudeFields: some View {
        HStack {
            SecureField("Anthropic API key (sk-ant-…)", text: $keyText)
                .onSubmit(saveKey)
            Button("Save", action: saveKey)
                .disabled(keyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            Button("Remove", action: removeKey)
                .disabled(keySource != .saved)
        }
        Text(keyStatus)
            .font(.caption)
            .foregroundStyle(.secondary)
            .id(revision)
    }

    private var keySource: ClaudeAPI.KeySource {
        _ = revision
        return ClaudeAPI.keySource
    }

    private var keyStatus: String {
        let text: String
        switch keySource {
        case .environment: text = "Using \(ClaudeAPI.envKey) from the environment."
        case .saved: text = "Key saved (readable only by you)."
        case .missing: text = "No key yet."
        }
        return keyNote.map { "\($0) \(text)" } ?? text
    }

    private func saveKey() {
        let key = keyText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return }
        do {
            try ClaudeAPI.saveKey(key)
            keyText = ""
            keyNote = "Saved."
        } catch {
            keyNote = "Not saved: \(error.localizedDescription)"
        }
        revision += 1
    }

    private func removeKey() {
        do {
            try ClaudeAPI.saveKey("")
            keyNote = "Removed."
        } catch {
            keyNote = "Not removed: \(error.localizedDescription)"
        }
        revision += 1
    }

    // MARK: - Ollama

    @ViewBuilder
    private var ollamaFields: some View {
        TextField("Server", text: $ollamaURL, prompt: Text(AssistantSettings.defaultOllamaURL))
        // Plain http:// to another computer crosses the network unencrypted.
        if let url = try? OllamaModel.baseURL(ollamaURL), OllamaModel.isInsecure(url) {
            Text("This server is on another computer and the address uses http://, so paths, file samples and logs "
                + "would cross the network unencrypted. Prefer https:// or an SSH tunnel to localhost.")
                .font(.caption)
                .foregroundStyle(Color.errorText)
                .fixedSize(horizontal: false, vertical: true)
            Toggle("Allow unencrypted http:// to this server anyway", isOn: $allowInsecureOllama)
        }
        HStack {
            TextField("Model", text: $ollamaModel, prompt: Text("with tool support, e.g. qwen3:8b"))
            Menu("Installed") {
                if isLoadingModels {
                    Text("Loading…")
                } else if installed.isEmpty {
                    Text("No models found")
                }
                ForEach(installed, id: \.self) { name in
                    Button(name) { ollamaModel = name }
                }
                Divider()
                Button("Refresh List", action: loadModels)
            }
            .fixedSize()
        }
        .onAppear(perform: loadModels)
        if let ollamaNote {
            Text(ollamaNote)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func loadModels() {
        guard !isLoadingModels else { return }
        isLoadingModels = true
        let url = ollamaURL
        Task {
            do {
                installed = try await OllamaModel.installedModels(at: url)
                ollamaNote = installed.isEmpty
                    ? "Connected, but no models are installed. Install one with `ollama pull qwen3:8b`."
                    : "Connected: \(installed.count) model(s) installed."
            } catch {
                installed = []
                ollamaNote = error.localizedDescription
            }
            isLoadingModels = false
        }
    }
}
