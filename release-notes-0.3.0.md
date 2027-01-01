# stscp 0.3.0 "Trust" — draft release notes (not committed; review before publishing)

stscp 0.3.0 makes the assistant and the first connection to a server safer, and gives both
panels a refreshed look with a status line and file icons. macOS 13+ and Ubuntu 22.04+.

## Highlights

- **Host keys you can check.** Before the first connection stscp shows the server key's SHA-256
  fingerprint and saves it only after you confirm. A changed key is refused with a clear message.
  When the key cannot be checked first, ssh runs with `StrictHostKeyChecking=yes`, so no key is
  ever saved without the question. Per-site **Strict host key checking** in the Site Manager.
- **Assistant trust layer.** File content, listings, logs and tool output go to the model marked
  as untrusted data; names are cleaned; ⌘K/Ctrl+K plan items outside your folders start
  unchecked. **Show each request before sending**, an **AI Request Log** (metadata only), a daily
  token limit, and per-site AI policy (any model, local only, off). Secret hiding finds private
  keys, cloud and GitHub tokens, JWTs and passwords in URLs.
- **Two local folders.** The right panel can show this computer (⌘⇧L / Ctrl+Shift+L) to copy and
  move between two folders with the overwrite question and SHA-256 checks.
- **Panels.** A status line (items, selection size, free space, server round trip), icons by file
  kind, header strips with an accent line for the active panel, flat function key bar, better
  contrast in light and dark mode; Ubuntu follows the desktop's dark style.
- **More:** New File (⌥⌘N / Shift+F4), Markdown in Quick View, Terminal button, Settings in pages.

See [CHANGELOG.md](CHANGELOG.md#030---2026-12-12) for the full list.

## Downloads

- macOS: `stscp-0.3.0.dmg` (ad-hoc signed, not notarized: right-click > Open the first time).
- Ubuntu: `stscp_0.3.0_amd64.deb`, `stscp_0.3.0_arm64.deb` —
  `sudo apt install ./stscp_0.3.0_amd64.deb`.

---

## Release checklist (delete this section before publishing)

Prepared without commits on 2026-12-12:

- [x] Version 0.3.0 in `linux/Cargo.toml`, `linux/Cargo.lock`, `macos/scripts/build-app.sh`
      (`CFBundleShortVersionString` 0.3.0, `CFBundleVersion` 3 → 4), `linux/README.md`,
      `.github/workflows/release.yml` example.
- [x] `CHANGELOG.md`: `[Unreleased]` → `[0.3.0] - 2026-12-12` (change the date if you release later).
- [x] Linux: `scripts/test.sh` (185 passed, 1 ignored), `cargo clippy --all-targets -- -D warnings` clean.
- [ ] macOS: `swift build`, `swift test` (Swift code was not compiled here — no toolchain on this
      machine; new: `FileKind.swift`, `PanelStatus.swift`, `StatusColors.swift`, IPv6 parser in
      `LanguageModel.swift`, host-key change in `SSHSession.swift`).
- [ ] Manual checks: first connection (fingerprint question), changed key, unreachable host
      (expect "could not check the server's host key"), Ollama over `http://`, "Show each request",
      status line and icons in both panels, light and dark mode on both systems.
- [ ] Review `docs/` (still in `.gitignore`), then decide whether it goes into the release.
- [ ] Split the work into commits (untracked new files: `linux/src/ssh/`, `linux/src/ui/window/`,
      `linux/src/{ai_log,file_kind,markdown,panel_status,secrets,untrusted}.rs`,
      `linux/src/ui/ai_requests.rs`, `linux/deny.toml`, `testdata/`, new Swift sources and tests;
      deleted: `linux/src/ssh.rs`, `linux/src/ui/window.rs`).
- [ ] Merge `release/0.2.0` (or a new `release/0.3.0` branch) into `main`, tag `v0.3.0`, publish
      the GitHub release (the Release DMG workflow attaches the DMG), attach the `.deb` files from
      `linux/scripts/build-deb.sh`.
