// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The log of assistant requests (port of `AILog.swift`): when, which feature, which model,
//! how many tokens and roughly what it cost. Only these facts are kept, never the content.
//! Stored as JSON lines in `~/.config/stscp/ai-requests.jsonl` (owner-only), at most
//! `MAX_ENTRIES`; also the base of the daily token limit.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

pub const MAX_ENTRIES: usize = 2000;

/// Prices of `claude::MODEL` in dollars per million tokens, for the estimate only (Anthropic's
/// first-party rates; cache writes are the 5-minute rate).
const PRICE_INPUT: f64 = 4.0;
const PRICE_OUTPUT: f64 = 20.0;
const PRICE_CACHE_READ: f64 = 0.20;
const PRICE_CACHE_WRITE: f64 = 5.0;

/// Tokens of one request as the provider reported them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// Claude's `usage` object.
    pub fn from_claude(usage: &serde_json::Value) -> Self {
        let n = |key: &str| usage[key].as_u64().unwrap_or(0);
        Self {
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
        }
    }

    /// Ollama's `prompt_eval_count` and `eval_count`.
    pub fn from_ollama(response: &serde_json::Value) -> Self {
        Self {
            input: response["prompt_eval_count"].as_u64().unwrap_or(0),
            output: response["eval_count"].as_u64().unwrap_or(0),
            ..Self::default()
        }
    }

    /// Approximate dollars for Claude.
    pub fn claude_cost(&self) -> f64 {
        (self.input as f64 * PRICE_INPUT
            + self.output as f64 * PRICE_OUTPUT
            + self.cache_read as f64 * PRICE_CACHE_READ
            + self.cache_write as f64 * PRICE_CACHE_WRITE)
            / 1_000_000.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Entry {
    /// Seconds since 1970.
    pub time: i64,
    pub feature: String,
    pub model: String,
    pub destination: String,
    pub usage: Usage,
    /// Dollars, for Claude only.
    pub cost: Option<f64>,
    /// `sent`, `failed: …`, `cancelled` or `blocked: …`.
    pub outcome: String,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            time: now(),
            feature: String::new(),
            model: String::new(),
            destination: String::new(),
            usage: Usage::default(),
            cost: None,
            outcome: "sent".into(),
        }
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Local midnight of today, in seconds since 1970.
pub fn start_of_today() -> i64 {
    gtk::glib::DateTime::now_local()
        .ok()
        .and_then(|n| gtk::glib::DateTime::from_local(n.year(), n.month(), n.day_of_month(), 0, 0, 0.0).ok())
        .map(|midnight| midnight.to_unix())
        .unwrap_or_else(|| now() - now() % 86_400)
}

pub struct AiLog {
    path: Option<PathBuf>,
    entries: Mutex<Vec<Entry>>,
}

impl AiLog {
    /// The app's log, loaded once.
    pub fn shared() -> Arc<AiLog> {
        static SHARED: OnceLock<Arc<AiLog>> = OnceLock::new();
        SHARED.get_or_init(|| Arc::new(AiLog::load(crate::site::config_dir().join("ai-requests.jsonl")))).clone()
    }

    /// For tests: nothing is written.
    #[cfg(test)]
    pub fn in_memory() -> Arc<AiLog> {
        Arc::new(AiLog { path: None, entries: Mutex::new(Vec::new()) })
    }

    pub fn load(path: PathBuf) -> AiLog {
        let entries = fs::read_to_string(&path)
            .map(|text| text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
            .unwrap_or_default();
        AiLog { path: Some(path), entries: Mutex::new(entries) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn record(&self, entry: Entry) {
        let mut entries = self.lock();
        entries.push(entry.clone());
        let trimmed = entries.len() > MAX_ENTRIES;
        if trimmed {
            let extra = entries.len() - MAX_ENTRIES;
            entries.drain(..extra);
        }
        let Some(path) = &self.path else { return };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let result = if trimmed {
            let text: String = entries.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
            crate::site::write_private_atomic(path, text.as_bytes())
        } else {
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(path)
                .and_then(|mut file| writeln!(file, "{}", serde_json::to_string(&entry).unwrap_or_default()))
        };
        if let Err(error) = result {
            eprintln!("stscp: cannot write the AI request log: {error}");
        }
    }

    /// Oldest first.
    pub fn entries(&self) -> Vec<Entry> {
        self.lock().clone()
    }

    pub fn tokens_since(&self, since: i64) -> u64 {
        self.lock().iter().filter(|e| e.time >= since).map(|e| e.usage.total()).sum()
    }

    pub fn cost_since(&self, since: i64) -> f64 {
        self.lock().iter().filter(|e| e.time >= since).filter_map(|e| e.cost).sum()
    }

    pub fn clear(&self) {
        self.lock().clear();
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_reads_both_providers_and_estimates_claude() {
        let claude = Usage::from_claude(&serde_json::json!({
            "input_tokens": 1000, "output_tokens": 500, "cache_read_input_tokens": 10000, "cache_creation_input_tokens": 0
        }));
        assert_eq!(claude.total(), 11_500);
        assert!((claude.claude_cost() - (0.004 + 0.01 + 0.002)).abs() < 1e-9);
        let ollama = Usage::from_ollama(&serde_json::json!({"prompt_eval_count": 30, "eval_count": 12}));
        assert_eq!((ollama.input, ollama.output, ollama.total()), (30, 12, 42));
    }

    #[test]
    fn records_persist_trim_and_count_today() {
        let path = std::env::temp_dir().join(format!("stscp-ai-log-{}.jsonl", crate::site::new_id()));
        let log = AiLog::load(path.clone());
        let usage = Usage { input: 10, output: 5, ..Usage::default() };
        log.record(Entry { time: 100, feature: "Old".into(), usage, ..Entry::default() });
        log.record(Entry { time: 5000, feature: "Explain".into(), usage, cost: Some(0.5), ..Entry::default() });
        assert_eq!(log.tokens_since(1000), 15);
        assert!((log.cost_since(0) - 0.5).abs() < 1e-9);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("prompt") && text.lines().count() == 2);

        let reloaded = AiLog::load(path.clone());
        assert_eq!(reloaded.entries().len(), 2);
        assert_eq!(reloaded.entries()[1].feature, "Explain");
        for i in 0..MAX_ENTRIES {
            reloaded.record(Entry { time: 6000 + i as i64, ..Entry::default() });
        }
        assert_eq!(reloaded.entries().len(), MAX_ENTRIES);
        assert_eq!(AiLog::load(path.clone()).entries().len(), MAX_ENTRIES);
        reloaded.clear();
        assert!(!path.exists());
    }
}
