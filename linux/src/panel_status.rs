// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! The status line under each panel: items, selection, free space and the connection
//! (port of `PanelStatus.swift`). Pure text; the panels gather the numbers.

/// `12 items · 3 selected, 4.2 MB · 120 GB free`. `size` formats bytes. Folders count as items;
/// only file sizes are added up, since folder sizes are unknown.
pub fn summary(items: usize, selected: usize, selected_bytes: u64, free: Option<u64>, size: impl Fn(u64) -> String) -> String {
    let mut parts = vec![if items == 1 { "1 item".to_string() } else { format!("{items} items") }];
    if selected > 0 {
        parts.push(if selected_bytes > 0 {
            format!("{selected} selected, {}", size(selected_bytes))
        } else {
            format!("{selected} selected")
        });
    }
    if let Some(free) = free {
        parts.push(format!("{} free", size(free)));
    }
    parts.join(" · ")
}

/// `tester@example.com · 23 ms`; the time is that of the last command over the connection.
pub fn connection(site: &str, round_trip_ms: Option<u64>) -> String {
    match round_trip_ms {
        Some(ms) => format!("{site} · {ms} ms"),
        None => site.to_string(),
    }
}

/// Bytes available from `df -Pk` output (its last line), or `None`.
pub fn parse_df_available(output: &str) -> Option<u64> {
    let line = output.lines().rev().find(|l| !l.trim().is_empty())?;
    let words: Vec<&str> = line.split_whitespace().collect();
    // Device names may contain spaces, so count from the end: avail, capacity, mount point…
    // The mount point may contain spaces too; the capacity column ends with `%`.
    let capacity = words.iter().rposition(|w| w.ends_with('%'))?;
    words.get(capacity.checked_sub(1)?)?.parse::<u64>().ok().map(|kb| kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(bytes: u64) -> String {
        format!("{bytes} B")
    }

    #[test]
    fn summaries_count_items_selection_and_free_space() {
        assert_eq!(summary(0, 0, 0, None, size), "0 items");
        assert_eq!(summary(1, 0, 0, None, size), "1 item");
        assert_eq!(summary(12, 3, 4200, Some(9000), size), "12 items · 3 selected, 4200 B · 9000 B free");
        assert_eq!(summary(5, 2, 0, None, size), "5 items · 2 selected");
        assert_eq!(connection("tester@h", Some(23)), "tester@h · 23 ms");
        assert_eq!(connection("tester@h", None), "tester@h");
    }

    #[test]
    fn df_output_gives_the_available_bytes() {
        let gnu = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n/dev/sda1         1000      600       400      60% /\n";
        assert_eq!(parse_df_available(gnu), Some(400 * 1024));
        let spaces = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmap auto_home 0 0 0 100% /System/Volumes/Data/home dir\n";
        assert_eq!(parse_df_available(spaces), Some(0));
        assert_eq!(parse_df_available(""), None);
        assert_eq!(parse_df_available("df: /nope: No such file or directory\n"), None);
    }
}
