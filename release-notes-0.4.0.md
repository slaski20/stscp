Resumable transfers, folders in the Site Manager, a clickable path and signed packages.
macOS 13+ and Ubuntu 22.04+.

## Highlights

- **Unfinished transfers survive closing stscp.** Resume continues a big file from where it stopped
  and checks the whole file with SHA-256 at the end.
- **Site Manager:** folders and search by name, user, host or jump host.
- **Panels:** a clickable path (⌘L / Ctrl+L to type one), and connecting shows the folders used last
  time on the site.
- **Drag items onto a folder in the same panel** to move them there. On the server, Undo moves them
  back.
- **Shorter menus:** All Commands (⌘⇧P / Ctrl+Shift+P) and the menus are grouped.
- **Command-line options** (`stscp --host=… --user=… --path=…`) open a window connected to a server.
- **Assistant:** uses Claude Opus 5.6. Anthropic keeps its requests for 30 days, so API accounts with
  zero data retention cannot use it.

Full list: [CHANGELOG.md](https://github.com/slaski20/stscp/blob/v0.4.0/CHANGELOG.md).

## Downloads

- macOS (Apple silicon and Intel): `stscp-0.4.0.dmg`. Not notarized: right-click > Open the first time.
- Ubuntu: `stscp_0.4.0_amd64.deb` or `stscp_0.4.0_arm64.deb`, then
  `sudo apt install ./stscp_0.4.0_amd64.deb`.

Each package has a minisign signature (`.minisig2`). How to check it:
[README](https://github.com/slaski20/stscp/blob/v0.4.0/README.md#checking-a-download).
