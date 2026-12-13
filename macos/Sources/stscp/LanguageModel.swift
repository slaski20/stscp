// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// The language model behind the command bar and Explain (port of `llm.rs`): Claude through
/// the Anthropic API, or a local model served by Ollama. Both speak the same small interface:
/// one chat turn with tools, tool results, and a plain completion. Messages are kept in each
/// provider's own format, so the conversation goes back to it unchanged.
protocol LanguageModel: Sendable {
    /// Shown in progress and errors, e.g. "Claude" or "qwen3:8b (Ollama)".
    var name: String { get }
    /// Where requests go, for the privacy note: "Anthropic" or "your Ollama server (…)".
    var destination: String { get }
    func userMessage(_ text: String) -> JSONValue
    /// Tools are described once, Anthropic style: `name`, `description`, `input_schema`.
    func chat(system: String, tools: JSONValue, messages: [JSONValue], effort: String) async throws -> ModelTurn
    /// The messages that answer `results`, in order; failures are reported as tool errors.
    func toolResults(_ results: [(ToolCall, Result<String, Error>)]) -> [JSONValue]
    /// A single answer without tools, for Explain.
    func complete(system: String, prompt: String) async throws -> String
    /// `complete` with the tokens it used.
    func completeCounted(system: String, prompt: String) async throws -> (String, AIUsage)
}

extension LanguageModel {
    func userMessage(_ text: String) -> JSONValue {
        ["role": "user", "content": .string(text)]
    }

    func completeCounted(system: String, prompt: String) async throws -> (String, AIUsage) {
        (try await complete(system: system, prompt: prompt), AIUsage())
    }
}

struct ToolCall: Equatable, Sendable {
    let id: String
    let name: String
    let input: JSONValue
}

enum StopReason: Equatable, Sendable {
    case done
    case maxTokens
    case refusal
}

/// One assistant turn. `message` is the provider's own assistant message, appended to the
/// conversation as it is (thinking blocks included).
struct ModelTurn: Equatable, Sendable {
    let text: String
    let calls: [ToolCall]
    let stop: StopReason
    let message: JSONValue
    var usage = AIUsage()
}

/// What the model answered to a one-tool request.
enum ToolAnswer<Value: Sendable>: Sendable {
    /// The tool input, checked.
    case value(Value)
    /// The model replied in words instead.
    case message(String)
}

struct ToolFailure: LocalizedError, Equatable {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// Asks for one call of the single tool in `tools`; `check` turns its input into a value or
/// throws an error that goes back to the model (at most three turns; port of `llm::call_tool`).
func callTool<Value: Sendable>(_ model: any LanguageModel, system: String, tools: JSONValue, prompt: String,
                               effort: String,
                               check: (JSONValue) throws -> Value) async throws -> ToolAnswer<Value> {
    let name = model.name
    let toolName = tools[0]["name"].stringValue ?? ""
    var messages = [model.userMessage(prompt)]
    for _ in 0..<3 {
        let turn = try await model.chat(system: system, tools: tools, messages: messages, effort: effort)
        try Task.checkCancellation()
        if turn.stop == .refusal { throw ToolFailure("\(name) declined this request.") }
        messages.append(turn.message)
        if turn.calls.isEmpty {
            if turn.stop == .maxTokens {
                throw ToolFailure("\(name)'s answer was cut off. Try a smaller folder or a shorter request.")
            }
            let text = turn.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return .message(text.isEmpty ? "\(name) did not answer." : turn.text)
        }
        var results: [(ToolCall, Result<String, Error>)] = []
        for call in turn.calls {
            guard call.name == toolName else {
                results.append((call, .failure(ToolFailure("Unknown tool \(call.name)."))))
                continue
            }
            do {
                return .value(try check(call.input))
            } catch {
                results.append((call, .failure(ToolFailure(
                    "\(error.localizedDescription) Fix it and call \(toolName) again."))))
            }
        }
        messages += model.toolResults(results)
    }
    throw ToolFailure("\(name) could not give a valid answer. Try again or say it differently.")
}

/// Which model answers, stored in user defaults (the keys match the Settings section).
enum AssistantSettings {
    static let providerKey = "assistantProvider"
    static let ollamaURLKey = "ollamaURL"
    static let ollamaModelKey = "ollamaModel"
    /// Settings > Never send to the AI: one pattern per line (see `AIExclusions`).
    static let exclusionsKey = "aiExclusions"
    /// Show every request to the model and wait for Send (see `GuardedModel`).
    static let askBeforeSendingKey = "askBeforeAIRequests"
    /// Tokens (in + out) the assistant may use per day; 0 = no limit.
    static let dailyTokenLimitKey = "dailyTokenLimit"
    /// Let requests go to an Ollama server on another computer over plain `http://`.
    static let allowInsecureOllamaKey = "allowInsecureOllama"
    static let defaultOllamaURL = "http://localhost:11434"

    enum Provider: String, CaseIterable, Identifiable {
        case claude
        case ollama
        var id: String { rawValue }
    }

    /// The model chosen in Settings; the error says what to set up.
    static func currentModel(defaults: UserDefaults = .standard) throws -> any LanguageModel {
        switch Provider(rawValue: defaults.string(forKey: providerKey) ?? "") ?? .claude {
        case .claude:
            guard let client = ClaudeClient.fromSettings() else {
                throw ClaudeError("Add an Anthropic API key in Settings, or start stscp with ANTHROPIC_API_KEY set.")
            }
            return ClaudeModel(client: client)
        case .ollama:
            let model = (defaults.string(forKey: ollamaModelKey) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !model.isEmpty else { throw ClaudeError("Choose an Ollama model in Settings.") }
            let url = try OllamaModel.baseURL(defaults.string(forKey: ollamaURLKey) ?? defaultOllamaURL)
            if OllamaModel.isInsecure(url), !defaults.bool(forKey: allowInsecureOllamaKey) {
                throw ClaudeError(OllamaModel.insecureMessage(url.absoluteString))
            }
            return OllamaModel(baseURL: url, model: model)
        }
    }

    static func provider(defaults: UserDefaults = .standard) -> Provider {
        Provider(rawValue: defaults.string(forKey: providerKey) ?? "") ?? .claude
    }

    /// Why a server's AI setting (Site Manager > AI) forbids the chosen provider, if it does.
    static func refusal(for policy: AIPolicy, provider: Provider) -> String? {
        switch (policy, provider) {
        case (.off, _):
            return "The assistant is turned off for this server (Site Manager > AI), so nothing from it is sent to a model."
        case (.localOnly, .claude):
            return "This server allows only a local model (Site Manager > AI). Choose Ollama in Settings > Assistant "
                + "to use the assistant here."
        default:
            return nil
        }
    }

    /// The model for `feature`, wrapped in `GuardedModel`. `policy` is that of the server whose
    /// data the feature uses (`.any` for local-only work); with `session`, that session's site
    /// is also checked before every request.
    static func model(for feature: AIFeature, policy: AIPolicy = .any, session: SSHSession? = nil,
                      defaults: UserDefaults = .standard, log: AILog = .shared) throws -> any LanguageModel {
        if let refusal = refusal(for: policy, provider: provider(defaults: defaults)) { throw ClaudeError(refusal) }
        let inner = try currentModel(defaults: defaults)
        return GuardedModel(inner: inner, feature: feature, ask: defaults.bool(forKey: askBeforeSendingKey),
                            dailyLimit: defaults.integer(forKey: dailyTokenLimitKey), log: log,
                            confirm: AIRequestGate.confirm, session: session)
    }
}

// MARK: - Guard: every request the app makes

/// The assistant feature a request belongs to, for the request log and the Send dialog.
enum AIFeature: String, Sendable {
    case commandBar = "Command bar"
    case smartSearch = "Smart search"
    case preview = "AI preview"
    case explain = "Explain"
    case cleanup = "Space and duplicates"
    case logs = "What Happened Then?"
    case suggestNames = "Suggest Names"
    case activitySummary = "Activity Summary"

    var label: String { rawValue }
}

/// One request exactly as it will be sent (after the guard's changes), for the Send dialog.
struct AIRequestPreview: Equatable, Sendable {
    let feature: AIFeature
    let model: String
    let destination: String
    let text: String
}

enum AIDecision: Sendable {
    case send
    /// Send this and the rest of this task without asking.
    case sendAll
    case cancel
}

/// Shows a request and waits for the user's answer.
typealias AIConfirm = @Sendable (AIRequestPreview) async -> AIDecision

/// The app-wide pieces of the guard: how to ask (installed by the UI) and ✦ AI > Show Next
/// Request Before Sending.
enum AIRequestGate {
    private final class State: @unchecked Sendable {
        let lock = NSLock()
        var confirm: AIConfirm?
        var previewNext = false
    }
    private static let state = State()

    static var confirm: AIConfirm? {
        get { state.lock.locked { state.confirm } }
        set { state.lock.locked { state.confirm = newValue } }
    }

    static var previewNextPending: Bool {
        get { state.lock.locked { state.previewNext } }
        set { state.lock.locked { state.previewNext = newValue } }
    }

    /// Clears the flag and says whether it was set.
    static func takePreviewNext() -> Bool {
        state.lock.locked {
            let was = state.previewNext
            state.previewNext = false
            return was
        }
    }
}

/// Wraps a provider for one feature (port of `llm::Guarded`). Before each request it checks the
/// server's AI setting and the daily token limit, adds the untrusted-data note to the system
/// prompt, wraps tool results as untrusted data, hides tokens and keys in everything the user
/// side sends, and, when asked, shows the request and waits for Send. Every request is logged
/// (metadata only).
final class GuardedModel: LanguageModel, @unchecked Sendable {
    private let inner: any LanguageModel
    let feature: AIFeature
    private let dailyLimit: Int
    private let log: AILog
    private let confirm: AIConfirm?
    private let session: SSHSession?
    private let lock = NSLock()
    private var ask: Bool

    init(inner: any LanguageModel, feature: AIFeature, ask: Bool, dailyLimit: Int, log: AILog,
         confirm: AIConfirm?, session: SSHSession? = nil) {
        self.inner = inner
        self.feature = feature
        self.ask = ask
        self.dailyLimit = dailyLimit
        self.log = log
        self.confirm = confirm
        self.session = session
    }

    var name: String { inner.name }
    var destination: String { inner.destination }
    private var isClaude: Bool { inner.destination == "Anthropic" }

    func userMessage(_ text: String) -> JSONValue { inner.userMessage(text) }

    private func entry(_ usage: AIUsage, _ outcome: String) -> AILog.Entry {
        AILog.Entry(feature: feature.label, model: inner.name, destination: inner.destination, usage: usage,
                    cost: isClaude ? usage.claudeCost : nil, outcome: outcome)
    }

    /// The server's setting, the limit, then the user's answer when one is wanted.
    private func admit(_ render: () -> String) async throws {
        if let session, let profile = await session.profile,
           let refusal = AssistantSettings.refusal(for: profile.aiPolicy, provider: isClaude ? .claude : .ollama) {
            log.record(entry(AIUsage(), "blocked: server AI setting"))
            throw ClaudeError(refusal)
        }
        if dailyLimit > 0 {
            let used = log.tokens(since: AILog.startOfToday)
            if used >= dailyLimit {
                log.record(entry(AIUsage(), "blocked: daily token limit"))
                throw ClaudeError("The daily assistant limit of \(dailyLimit) tokens is used up (\(used) today). "
                    + "Raise it in Settings > Assistant, or try again tomorrow.")
            }
        }
        let previewOnce = AIRequestGate.takePreviewNext()
        guard lock.locked({ ask }) || previewOnce else { return }
        guard let confirm else {
            throw ClaudeError("stscp cannot show this request for approval, so it was not sent.")
        }
        let preview = AIRequestPreview(feature: feature, model: inner.name, destination: inner.destination, text: render())
        switch await confirm(preview) {
        case .send:
            return
        case .sendAll:
            lock.locked { ask = false }
        case .cancel:
            log.record(entry(AIUsage(), "cancelled"))
            throw ClaudeError("Not sent: you cancelled the request.")
        }
    }

    private func logged<T>(_ usage: (T) -> AIUsage, _ work: () async throws -> T) async throws -> T {
        do {
            let value = try await work()
            log.record(entry(usage(value), "sent"))
            return value
        } catch {
            log.record(entry(AIUsage(), "failed: \(error.localizedDescription)"))
            throw error
        }
    }

    func chat(system: String, tools: JSONValue, messages: [JSONValue], effort: String) async throws -> ModelTurn {
        let system = Untrusted.withNote(system)
        let messages = messages.map(Self.hideTokens)
        try await admit { Self.render(system: system, tools: tools, messages: messages) }
        return try await logged({ $0.usage }) {
            try await inner.chat(system: system, tools: tools, messages: messages, effort: effort)
        }
    }

    func toolResults(_ results: [(ToolCall, Result<String, Error>)]) -> [JSONValue] {
        // Errors can carry server text too (stderr with file names), so both are wrapped.
        inner.toolResults(results.map { call, outcome in
            (call, outcome
                .map { Untrusted.block(source: "result of \(call.name)", $0) }
                .mapError { (error: Error) -> Error in
                    UntrustedToolError(message: Untrusted.block(source: "error from \(call.name)", error.localizedDescription))
                })
        })
    }

    func complete(system: String, prompt: String) async throws -> String {
        try await completeCounted(system: system, prompt: prompt).0
    }

    func completeCounted(system: String, prompt: String) async throws -> (String, AIUsage) {
        let system = Untrusted.withNote(system)
        let prompt = Secrets.redactTokens(prompt).text
        try await admit { Self.render(system: system, tools: .null, messages: [["role": "user", "content": .string(prompt)]]) }
        return try await logged({ $0.1 }) { try await inner.completeCounted(system: system, prompt: prompt) }
    }

    /// Hides tokens and private keys in what the user side sends (prompts and tool results).
    /// Assistant messages go back unchanged: their thinking blocks are signed.
    static func hideTokens(_ message: JSONValue) -> JSONValue {
        guard message["role"] != "assistant" else { return message }
        func hide(_ value: JSONValue) -> JSONValue {
            guard let text = value.stringValue else { return value }
            let (redacted, hidden) = Secrets.redactTokens(text)
            return hidden > 0 ? .string(redacted) : value
        }
        var message = message
        switch message["content"] {
        case .string:
            message["content"] = hide(message["content"])
        case .array(let blocks):
            message["content"] = .array(blocks.map { block in
                var block = block
                if block["type"] == "text" { block["text"] = hide(block["text"]) }
                if block["type"] == "tool_result" { block["content"] = hide(block["content"]) }
                return block
            })
        default:
            break
        }
        return message
    }

    /// A readable copy of a request: system prompt, tools, then the messages in either
    /// provider's format.
    static func render(system: String, tools: JSONValue, messages: [JSONValue]) -> String {
        var out = "── System prompt ──\n\(system)\n"
        let names = (tools.arrayValue ?? []).compactMap { $0["name"].stringValue }
        if !names.isEmpty {
            out += "\n── Tools the model may ask stscp to run ──\n\(names.joined(separator: ", "))\n"
        }
        for message in messages {
            let role = message["role"].stringValue ?? "?"
            let heading: String
            switch role {
            case "user": heading = "You / stscp"
            case "assistant": heading = "Model"
            case "tool": heading = "stscp (tool result)"
            default: heading = role
            }
            out += "\n── \(heading) ──\n"
            switch message["content"] {
            case .string(let text):
                out += text
            case .array(let blocks):
                for block in blocks {
                    switch block["type"].stringValue {
                    case "text":
                        out += block["text"].stringValue ?? ""
                    case "tool_use":
                        out += "[asks to run \(block["name"].stringValue ?? "?") \(block["input"].compactString)]"
                    case "tool_result":
                        out += "[tool result]\n" + (block["content"].stringValue ?? block["content"].compactString)
                    case "thinking", "redacted_thinking":
                        out += "[the model's earlier reasoning]"
                    default:
                        out += block.compactString
                    }
                    out += "\n"
                }
            default:
                break
            }
            for call in message["tool_calls"].arrayValue ?? [] {
                out += "\n[asks to run \(call["function"]["name"].stringValue ?? "?") \(call["function"]["arguments"].compactString)]"
            }
            if !out.hasSuffix("\n") { out += "\n" }
        }
        return out
    }
}

// MARK: - Claude

struct ClaudeModel: LanguageModel {
    let client: ClaudeClient

    var name: String { "Claude" }
    var destination: String { "Anthropic" }

    func chat(system: String, tools: JSONValue, messages: [JSONValue], effort: String) async throws -> ModelTurn {
        let response = try await client.send([
            "max_tokens": 16000,
            "system": .string(system),
            "tools": tools,
            "tool_choice": ["type": "auto"],
            "output_config": ["effort": .string(effort)],
            "cache_control": ["type": "ephemeral"],
            "messages": .array(messages),
        ])
        let content = response["content"]
        let calls = (content.arrayValue ?? []).filter { $0["type"] == "tool_use" }.map {
            ToolCall(id: $0["id"].stringValue ?? "", name: $0["name"].stringValue ?? "", input: $0["input"])
        }
        let stop: StopReason
        switch response["stop_reason"].stringValue {
        case "refusal": stop = .refusal
        case "max_tokens": stop = .maxTokens
        default: stop = .done
        }
        return ModelTurn(text: ClaudeAPI.responseText(response), calls: calls, stop: stop,
                         message: ["role": "assistant", "content": content], usage: AIUsage(claude: response["usage"]))
    }

    func toolResults(_ results: [(ToolCall, Result<String, Error>)]) -> [JSONValue] {
        let blocks: [JSONValue] = results.map { call, outcome in
            switch outcome {
            case .success(let text):
                return ["type": "tool_result", "tool_use_id": .string(call.id), "content": .string(text)]
            case .failure(let error):
                return ["type": "tool_result", "tool_use_id": .string(call.id),
                        "content": .string(error.localizedDescription), "is_error": true]
            }
        }
        // All results of one turn go back in a single user message.
        return [["role": "user", "content": .array(blocks)]]
    }

    func complete(system: String, prompt: String) async throws -> String {
        try await completeCounted(system: system, prompt: prompt).0
    }

    func completeCounted(system: String, prompt: String) async throws -> (String, AIUsage) {
        let response = try await client.send([
            "max_tokens": 16000,
            "system": .string(system),
            "output_config": ["effort": "low"],
            "messages": [["role": "user", "content": .string(prompt)]],
        ])
        if response["stop_reason"] == "refusal" {
            throw ClaudeError("Claude declined to answer this question.")
        }
        return (ClaudeAPI.responseText(response), AIUsage(claude: response["usage"]))
    }
}

// MARK: - Ollama

/// Sends `method path` with an optional JSON body; returns the HTTP status and body.
typealias OllamaTransport = @Sendable (_ method: String, _ path: String, _ body: Data?) async throws -> (Int, Data)

struct OllamaModel: LanguageModel {
    let baseURL: URL
    let model: String
    private let transport: OllamaTransport

    /// Local models can be slow on a laptop, so a turn may take minutes.
    static let timeout: TimeInterval = 600

    init(baseURL: URL, model: String, transport: OllamaTransport? = nil) {
        self.baseURL = baseURL
        self.model = model
        self.transport = transport ?? { method, path, body in
            try await OllamaModel.urlSessionRequest(baseURL, method: method, path: path, body: body, timeout: OllamaModel.timeout)
        }
    }

    var name: String { "\(model) (Ollama)" }
    var destination: String { "your Ollama server (\(baseURL.absoluteString))" }

    /// `http://localhost:11434`, `https://gpu.example/ollama`, or `localhost:11434`.
    static func baseURL(_ text: String) throws -> URL {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "http://" + text }
        while text.hasSuffix("/") { text.removeLast() }
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = url.host, !host.isEmpty, url.user == nil else {
            throw ClaudeError("“\(text)” is not a valid http:// or https:// address.")
        }
        return url
    }

    @Sendable static func urlSessionRequest(_ base: URL, method: String, path: String, body: Data?,
                                            timeout: TimeInterval) async throws -> (Int, Data) {
        var request = URLRequest(url: URL(string: base.absoluteString + path)!)
        request.httpMethod = method
        request.timeoutInterval = timeout
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = body
        }
        let (data, response) = try await URLSession.shared.data(for: request)
        return ((response as? HTTPURLResponse)?.statusCode ?? 0, data)
    }

    private func postChat(_ body: JSONValue) async throws -> JSONValue {
        let status: Int
        let data: Data
        do {
            (status, data) = try await transport("POST", "/api/chat", try body.encoded())
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw ClaudeError("Cannot reach Ollama at \(baseURL.absoluteString): \(error.localizedDescription). "
                + "Is it running (`ollama serve`)?")
        }
        let value = JSONValue.decode(data)
        if status == 200 { return value }
        let detail = value["error"].stringValue ?? ""
        if status == 404 || detail.contains("not found") {
            throw ClaudeError("Ollama has no model “\(model)”. Install it with `ollama pull \(model)` or choose another in Settings.")
        }
        if detail.contains("does not support tools") {
            throw ClaudeError("The model “\(model)” does not support tools, which the command bar needs. "
                + "Choose one that does, such as qwen3 or llama3.1.")
        }
        throw ClaudeError(detail.isEmpty ? "Ollama returned HTTP \(status)." : "Ollama error (\(status)): \(detail)")
    }

    /// Ollama's tool format: `{"type": "function", "function": {name, description, parameters}}`.
    static func tools(_ tools: JSONValue) -> JSONValue {
        .array((tools.arrayValue ?? []).map { tool in
            ["type": "function", "function": [
                "name": tool["name"], "description": tool["description"], "parameters": tool["input_schema"],
            ]]
        })
    }

    func chat(system: String, tools: JSONValue, messages: [JSONValue], effort: String) async throws -> ModelTurn {
        let response = try await postChat([
            "model": .string(model),
            "messages": .array([["role": "system", "content": .string(system)]] + messages),
            "tools": Self.tools(tools),
            "stream": false,
        ])
        let message = response["message"]
        let rawCalls = message["tool_calls"].arrayValue ?? []
        let calls = rawCalls.enumerated().map { index, call -> ToolCall in
            let function = call["function"]
            // Arguments are an object; some models send a JSON string instead.
            let input: JSONValue
            if let text = function["arguments"].stringValue {
                input = JSONValue.decode(Data(text.utf8))
            } else {
                input = function["arguments"]
            }
            return ToolCall(id: call["id"].stringValue ?? "call_\(index)", name: function["name"].stringValue ?? "", input: input)
        }
        let content = message["content"].stringValue ?? ""
        return ModelTurn(
            text: content.trimmingCharacters(in: .whitespacesAndNewlines),
            calls: calls,
            stop: response["done_reason"] == "length" ? .maxTokens : .done,
            message: ["role": "assistant", "content": .string(content), "tool_calls": .array(rawCalls)],
            usage: AIUsage(ollama: response)
        )
    }

    func toolResults(_ results: [(ToolCall, Result<String, Error>)]) -> [JSONValue] {
        results.map { call, outcome in
            let content: String
            switch outcome {
            case .success(let text): content = text
            case .failure(let error): content = "Error: \(error.localizedDescription)"
            }
            return ["role": "tool", "tool_name": .string(call.name), "content": .string(content)]
        }
    }

    func complete(system: String, prompt: String) async throws -> String {
        try await completeCounted(system: system, prompt: prompt).0
    }

    func completeCounted(system: String, prompt: String) async throws -> (String, AIUsage) {
        let response = try await postChat([
            "model": .string(model),
            "messages": [["role": "system", "content": .string(system)], ["role": "user", "content": .string(prompt)]],
            "stream": false,
        ])
        let text = (response["message"]["content"].stringValue ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return (text, AIUsage(ollama: response))
    }

    /// Whether `host` is this computer.
    static func isLoopback(_ host: String) -> Bool {
        let host = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased()
        if host == "localhost" || host.hasSuffix(".localhost") { return true }
        if isLoopbackIPv4(host) { return true }
        guard host.contains(":"), let bytes = ipv6Bytes(host) else { return false }
        // ::1 in any spelling, or an IPv4-mapped loopback (::ffff:127.x.x.x).
        if bytes == [UInt8](repeating: 0, count: 15) + [1] { return true }
        return bytes.prefix(10).allSatisfy { $0 == 0 } && bytes[10] == 0xff && bytes[11] == 0xff && bytes[12] == 127
    }

    private static func isLoopbackIPv4(_ host: String) -> Bool {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts.allSatisfy { UInt8($0) != nil } && parts.first == "127"
    }

    /// The 16 bytes of an IPv6 address (with `::` and a dotted IPv4 tail), or nil.
    static func ipv6Bytes(_ text: String) -> [UInt8]? {
        var text = Substring(text)
        var tail: [UInt8] = []
        if let lastColon = text.lastIndex(of: ":"), text[text.index(after: lastColon)...].contains(".") {
            let v4 = text[text.index(after: lastColon)...].split(separator: ".", omittingEmptySubsequences: false)
            guard v4.count == 4 else { return nil }
            for part in v4 {
                guard let byte = UInt8(part) else { return nil }
                tail.append(byte)
            }
            text = text[...lastColon]
            if text.hasSuffix("::") == false { text = text.dropLast() }
        }
        func groups(_ part: Substring) -> [UInt8]? {
            if part.isEmpty { return [] }
            var bytes: [UInt8] = []
            for group in part.split(separator: ":", omittingEmptySubsequences: false) {
                guard (1...4).contains(group.count), let value = UInt16(group, radix: 16) else { return nil }
                bytes += [UInt8(value >> 8), UInt8(value & 0xff)]
            }
            return bytes
        }
        let halves = text.components(separatedBy: "::")
        switch halves.count {
        case 1:
            guard let all = groups(Substring(halves[0])), all.count + tail.count == 16 else { return nil }
            return all + tail
        case 2:
            guard let head = groups(Substring(halves[0])), let rest = groups(Substring(halves[1])),
                  head.count + rest.count + tail.count < 16 else { return nil }
            return head + [UInt8](repeating: 0, count: 16 - head.count - rest.count - tail.count) + rest + tail
        default:
            return nil
        }
    }

    /// Whether requests to `url` would cross the network unencrypted.
    static func isInsecure(_ url: URL) -> Bool {
        url.scheme?.lowercased() == "http" && !isLoopback(url.host ?? "")
    }

    static func insecureMessage(_ url: String) -> String {
        "The Ollama server \(url) is on another computer and uses unencrypted http://, so requests (paths, file "
            + "samples, logs) could be read on the network. Use https:// (e.g. behind a reverse proxy or an SSH tunnel to "
            + "localhost), or allow it in Settings > Assistant."
    }

    /// The models installed on an Ollama server (`GET /api/tags`), for Settings.
    static func installedModels(at text: String) async throws -> [String] {
        let base = try baseURL(text)
        let status: Int
        let data: Data
        do {
            (status, data) = try await urlSessionRequest(base, method: "GET", path: "/api/tags", body: nil, timeout: 10)
        } catch {
            throw ClaudeError("Cannot reach Ollama at \(base.absoluteString): \(error.localizedDescription)")
        }
        guard status == 200 else { throw ClaudeError("Ollama at \(base.absoluteString) returned HTTP \(status).") }
        return (JSONValue.decode(data)["models"].arrayValue ?? []).compactMap { $0["name"].stringValue }.sorted()
    }
}

/// A tool error already wrapped in an untrusted block for the model.
struct UntrustedToolError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}
