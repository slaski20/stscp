// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Hiding secret values before text reaches a model (port of `Secrets.swift`).
//!
//! `redact` is for file content and log lines: values of settings named like a secret
//! (`password = …`, `api_key: …`, also inside longer lines), plus everything `redact_tokens`
//! finds. `redact_tokens` only looks for things that are secrets wherever they appear: private
//! key blocks, well-known token formats (AWS, GitHub, Anthropic/OpenAI, Slack, JWT), bearer
//! tokens and passwords in URLs. `llm::Guarded` runs it on every request as a safety net.

use regex::{Captures, Regex};
use std::sync::OnceLock;

pub const HIDDEN: &str = "[hidden by stscp]";
pub const HIDDEN_KEY: &str = "[private key hidden by stscp]";

const SECRET_KEYS: &[&str] =
    &["password", "passwd", "passphrase", "secret", "token", "api_key", "apikey", "api-key", "private_key", "credential", "auth_key"];

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("fixed pattern"))
}

/// `password=x`, `api_key: "x"` inside a longer line, e.g. a log line or a URL query.
fn inline_secret() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        let keys = SECRET_KEYS.iter().map(|k| regex::escape(k)).collect::<Vec<_>>().join("|");
        Regex::new(&format!(r#"(?i)([\w.-]*(?:{keys})[\w.-]*["']?\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;&"']+)"#)).unwrap()
    })
}

/// A private key, up to its END line or, when the text was cut, to the end.
fn private_key() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)")
}

/// Tokens that are secret on their own, wherever they appear.
fn token() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(
        &CELL,
        concat!(
            r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
            r"|\bgh[pousr]_[A-Za-z0-9]{36,255}\b",
            r"|\bgithub_pat_[A-Za-z0-9_]{22,255}\b",
            r"|\bsk-[A-Za-z0-9_-]{20,}",
            r"|\bxox[abprs]-[A-Za-z0-9-]{10,}",
            r"|\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}",
        ),
    )
}

/// `Authorization: Bearer x`.
fn bearer() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, r"(?i)(\bbearer\s+)[A-Za-z0-9._~+/=-]{12,}")
}

/// `scheme://user:password@host`.
fn url_password() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, r"(?i)(\b[a-z][a-z0-9+.-]*://[^\s:/@]*:)[^\s@/]+(@)")
}

/// Private keys and tokens only; returns the text and how many values were hidden.
pub fn redact_tokens(text: &str) -> (String, usize) {
    let mut hidden = 0;
    let mut out = text.to_string();
    let mut apply = |re: &Regex, out: &mut String, with: &dyn Fn(&Captures) -> String| {
        let count = re.find_iter(out).count();
        if count > 0 {
            hidden += count;
            *out = re.replace_all(out, |c: &Captures| with(c)).into_owned();
        }
    };
    apply(private_key(), &mut out, &|_| HIDDEN_KEY.to_string());
    apply(token(), &mut out, &|_| HIDDEN.to_string());
    apply(bearer(), &mut out, &|c| format!("{}{HIDDEN}", &c[1]));
    apply(url_password(), &mut out, &|c| format!("{}{HIDDEN}{}", &c[1], &c[2]));
    (out, hidden)
}

/// Replaces the value of `key = value` / `key: value` lines whose key names a secret, such
/// pairs inside longer lines (logs, URLs), and everything `redact_tokens` finds.
pub fn redact(text: &str) -> (String, usize) {
    let (text, mut hidden) = {
        // Keys first: a key block spans lines, which the line pass would cut apart.
        let count = private_key().find_iter(text).count();
        (private_key().replace_all(text, HIDDEN_KEY).into_owned(), count)
    };
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let Some(at) = line.find(['=', ':']) else { return line.to_string() };
            let key = line[..at].trim().trim_matches(|c| c == '"' || c == '\'').to_lowercase();
            let value = line[at + 1..].trim();
            let looks_like_key = !key.is_empty() && key.len() <= 60 && !key.contains(char::is_whitespace)
                || key.starts_with("export ")
                || key.starts_with("set ");
            if looks_like_key && !value.is_empty() && SECRET_KEYS.iter().any(|s| key.contains(s)) {
                hidden += 1;
                format!("{} {HIDDEN}", &line[..=at])
            } else {
                let mut found = 0;
                let replaced = inline_secret().replace_all(line, |caps: &Captures| {
                    // Already hidden (the text went through here before).
                    if caps.get(2).is_some_and(|value| line[value.start()..].starts_with(HIDDEN)) {
                        return caps[0].to_string();
                    }
                    found += 1;
                    format!("{}{HIDDEN}", &caps[1])
                });
                hidden += found;
                replaced.into_owned()
            }
        })
        .collect();
    let (text, more) = redact_tokens(&lines.join("\n"));
    (text, hidden + more)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const CORPUS: &str = include_str!("../../testdata/secret-redaction.json");

    #[test]
    fn shared_corpus_hides_secrets_and_keeps_the_rest() {
        let corpus: Value = serde_json::from_str(CORPUS).unwrap();
        for case in corpus["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let (redacted, hidden) = redact(case["text"].as_str().unwrap());
            let hide = case["hide"].as_array().unwrap();
            for secret in hide {
                assert!(!redacted.contains(secret.as_str().unwrap()), "{name}: {secret} left in {redacted:?}");
            }
            for kept in case["keep"].as_array().unwrap() {
                assert!(redacted.contains(kept.as_str().unwrap()), "{name}: {kept} lost in {redacted:?}");
            }
            assert_eq!(hidden == 0, hide.is_empty(), "{name}: {hidden} hidden");
            // Running it again changes nothing.
            assert_eq!(redact(&redacted).0, redacted, "{name}");
        }
    }

    #[test]
    fn tokens_only_leave_settings_and_names_alone() {
        let (text, hidden) = redact_tokens("password = hunter2\nkey AKIAIOSFODNN7EXAMPLE\n/srv/secret_token.txt");
        assert_eq!(hidden, 1);
        assert_eq!(text, format!("password = hunter2\nkey {HIDDEN}\n/srv/secret_token.txt"));
        assert_eq!(redact_tokens("plain listing\n").1, 0);
    }
}
