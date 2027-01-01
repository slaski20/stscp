// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation

/// Hiding secret values before text reaches a model (port of `secrets.rs`).
///
/// `redact` is for file content and log lines: values of settings named like a secret
/// (`password = …`, `api_key: …`, also inside longer lines), plus everything `redactTokens`
/// finds. `redactTokens` only looks for things that are secrets wherever they appear: private
/// key blocks, well-known token formats (AWS, GitHub, Anthropic/OpenAI, Slack, JWT), bearer
/// tokens and passwords in URLs. `GuardedModel` runs it on every request as a safety net.
enum Secrets {
    static let hidden = "[hidden by stscp]"
    static let hiddenKey = "[private key hidden by stscp]"

    static let secretKeys = ["password", "passwd", "passphrase", "secret", "token", "api_key", "apikey", "api-key",
                             "private_key", "credential", "auth_key"]

    // The patterns are fixed, so they always compile.
    /// `password=x`, `api_key: "x"` inside a longer line, e.g. a log line or a URL query.
    private static let inlineSecret: NSRegularExpression = {
        let keys = secretKeys.map(NSRegularExpression.escapedPattern(for:)).joined(separator: "|")
        let pattern = #"([\w.-]*(?:"# + keys + #")[\w.-]*["']?\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;&"']+)"#
        return try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }()

    /// A private key, up to its END line or, when the text was cut, to the end.
    private static let privateKey = try! NSRegularExpression(
        pattern: #"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)"#,
        options: [.dotMatchesLineSeparators])

    /// Tokens that are secret on their own, wherever they appear.
    private static let token = try! NSRegularExpression(pattern: [
        #"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"#,
        #"\bgh[pousr]_[A-Za-z0-9]{36,255}\b"#,
        #"\bgithub_pat_[A-Za-z0-9_]{22,255}\b"#,
        #"\bsk-[A-Za-z0-9_-]{20,}"#,
        #"\bxox[abprs]-[A-Za-z0-9-]{10,}"#,
        #"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}"#,
    ].joined(separator: "|"))

    /// `Authorization: Bearer x`.
    private static let bearer = try! NSRegularExpression(pattern: #"(\bbearer\s+)[A-Za-z0-9._~+/=-]{12,}"#,
                                                         options: [.caseInsensitive])

    /// `scheme://user:password@host`.
    private static let urlPassword = try! NSRegularExpression(pattern: #"(\b[a-z][a-z0-9+.-]*://[^\s:/@]*:)[^\s@/]+(@)"#,
                                                              options: [.caseInsensitive])

    /// Replaces every match with `replacement(match, text)`; `nil` keeps the match as it is.
    private static func replace(_ regex: NSRegularExpression, in text: String,
                                with replacement: (NSTextCheckingResult, NSString) -> String?) -> (String, Int) {
        let source = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: source.length))
        guard !matches.isEmpty else { return (text, 0) }
        let out = NSMutableString(string: text)
        var count = 0
        for match in matches.reversed() {
            guard let new = replacement(match, source) else { continue }
            out.replaceCharacters(in: match.range, with: new)
            count += 1
        }
        return (out as String, count)
    }

    private static func group(_ match: NSTextCheckingResult, _ index: Int, _ text: NSString) -> String {
        let range = match.range(at: index)
        return range.location == NSNotFound ? "" : text.substring(with: range)
    }

    /// Private keys and tokens only; returns the text and how many values were hidden.
    static func redactTokens(_ text: String) -> (text: String, hidden: Int) {
        var total = 0
        var out = text
        var count = 0
        (out, count) = replace(privateKey, in: out) { _, _ in hiddenKey }
        total += count
        (out, count) = replace(token, in: out) { _, _ in hidden }
        total += count
        (out, count) = replace(bearer, in: out) { match, text in group(match, 1, text) + hidden }
        total += count
        (out, count) = replace(urlPassword, in: out) { match, text in group(match, 1, text) + hidden + group(match, 2, text) }
        total += count
        return (out, total)
    }

    /// Replaces the value of `key = value` / `key: value` lines whose key names a secret, such
    /// pairs inside longer lines (logs, URLs), and everything `redactTokens` finds.
    static func redact(_ text: String) -> (text: String, hidden: Int) {
        // Keys first: a key block spans lines, which the line pass would cut apart.
        var (keyless, total) = replace(privateKey, in: text) { _, _ in hiddenKey }
        let lines = keyless.components(separatedBy: "\n").map { line -> String in
            if let at = line.firstIndex(where: { $0 == "=" || $0 == ":" }) {
                let key = line[..<at].trimmingCharacters(in: .whitespaces)
                    .trimmingCharacters(in: CharacterSet(charactersIn: "\"'")).lowercased()
                let value = line[line.index(after: at)...].trimmingCharacters(in: .whitespaces)
                let looksLikeKey = (!key.isEmpty && key.utf8.count <= 60 && !key.contains(where: \.isWhitespace))
                    || key.hasPrefix("export ") || key.hasPrefix("set ")
                if looksLikeKey, !value.isEmpty, secretKeys.contains(where: { key.contains($0) }) {
                    total += 1
                    return String(line[...at]) + " " + hidden
                }
            }
            let (replaced, found) = replace(inlineSecret, in: line) { match, text in
                // Already hidden (the text went through here before).
                let value = match.range(at: 2)
                if value.location != NSNotFound, text.substring(from: value.location).hasPrefix(hidden) { return nil }
                return group(match, 1, text) + hidden
            }
            total += found
            return replaced
        }
        keyless = lines.joined(separator: "\n")
        let (result, more) = redactTokens(keyless)
        return (result, total + more)
    }
}
