// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Continuing an interrupted file transfer. `scp` cannot, so the missing end of the file travels
//! as a `tail | cat >>` stream. That happens only when SHA-256 shows that the part already there
//! is the beginning of the source; otherwise nothing is changed and the caller starts over.

use super::*;

/// `$1` is the file, `$2` how many bytes from its start to hash.
const PREFIX_SCRIPT: &str = r#"[ -f "$1" ] || exit 1
if command -v sha256sum >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | sha256sum)
elif command -v shasum >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | shasum -a 256)
elif command -v sha256 >/dev/null 2>&1; then r=$(head -c "$2" -- "$1" | sha256 -q)
else exit 9; fi || exit 1
printf '%.64s\n' "$r""#;

const APPEND_SCRIPT: &str = r#"cat >> "$1""#;

/// Mode and modification time, which `scp -p` would have set (GNU and BSD `touch`).
const STAMP_SCRIPT: &str = r#"chmod "$2" "$1"
touch -d "@$3" -- "$1" 2>/dev/null || touch -t "$(date -r "$3" +%Y%m%d%H%M.%S)" -- "$1""#;

const MODE_SCRIPT: &str = r#"stat -L -c '%a %Y' -- "$1" 2>/dev/null || stat -L -f '%Lp %m' -- "$1""#;

/// The size of the file itself, also behind a link (`file_size` would measure the link).
const SIZE_SCRIPT: &str = r#"[ -f "$1" ] && wc -c < "$1""#;

fn tail_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| tool("tail"))
}

impl SshSession {
    /// SHA-256 of the first `count` bytes; `None` when the server cannot compute it.
    fn sha256_prefix(&self, path: &str, count: u64) -> Result<Option<String>> {
        let result = self.run_remote(&["/bin/sh", "-c", PREFIX_SCRIPT, "sh", path, &count.to_string()])?;
        let hash = result.stdout.trim().to_lowercase();
        Ok((result.exit_code == 0 && hash.len() == 64).then_some(hash))
    }

    fn content_size(&self, path: &str) -> Result<Option<u64>> {
        let result = self.run_remote(&["/bin/sh", "-c", SIZE_SCRIPT, "sh", path])?;
        Ok(if result.exit_code == 0 { result.stdout.trim().parse().ok() } else { None })
    }

    fn ssh_stage(&self, remote_args: &[&str]) -> Result<PipelineStage> {
        let s = self.snapshot()?;
        let mut arguments = ssh_option_args(&s.profile, &s.control_path, s.password.as_deref());
        arguments.push(destination(&s.profile));
        arguments.extend(remote_args.iter().map(|a| shell_escape(a)));
        Ok(PipelineStage { executable: ssh_path().into(), arguments })
    }

    fn append(&self, producer: PipelineStage, consumer: PipelineStage, fallback: &str) -> Result<()> {
        let env = auth_environment(self.snapshot()?.password.as_deref())?;
        let (produced, consumed) = (self.run_pipeline)(&producer, &env, &consumer, &env)?;
        let failed: Vec<_> = [&produced, &consumed].into_iter().filter(|r| r.exit_code != 0).collect();
        // The side that broke the stream explains itself; the other one just ends.
        let telling = failed.iter().find(|r| !r.stderr.trim().is_empty()).or(failed.first());
        telling.map_or(Ok(()), |result| Err(failure(result, fallback)))
    }

    /// Completes a partial upload. Returns how many bytes were already there, or `None` when the
    /// upload has to start over.
    pub fn resume_upload(&self, local_path: &str, remote_path: &str) -> Result<Option<u64>> {
        let local = fs::metadata(local_path)
            .map_err(|e| SshError::CommandFailed(format!("Cannot read {local_path}: {e}")))?;
        if self.item_kinds(&[remote_path.to_string()])?[0] == ItemKind::Directory {
            return Err(folder_in_the_way(remote_path));
        }
        let Some(present) = self.content_size(remote_path)?.filter(|size| (1..=local.len()).contains(size)) else {
            return Ok(None);
        };
        let Some(remote_hash) = self.sha256_prefix(remote_path, present)? else { return Ok(None) };
        if crate::sha256::prefix(Path::new(local_path), present)? != remote_hash {
            return Ok(None);
        }
        if present < local.len() {
            let tail = PipelineStage {
                executable: tail_path().into(),
                arguments: strings(&["-c", &format!("+{}", present + 1), "--", local_path]),
            };
            let append = self.ssh_stage(&["/bin/sh", "-c", APPEND_SCRIPT, "sh", remote_path])?;
            self.append(tail, append, "Upload failed.")?;
        }
        let mode = format!("{:o}", local.permissions().mode() & 0o777);
        let modified = local
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs())
            .to_string();
        // The content is what matters; a server that refuses the time stamp keeps its own.
        self.run_remote(&["/bin/sh", "-c", STAMP_SCRIPT, "sh", remote_path, &mode, &modified])?;
        Ok(Some(present))
    }

    /// Completes a partial download; see `resume_upload`.
    pub fn resume_download(&self, remote_path: &str, local_path: &str) -> Result<Option<u64>> {
        let present = match fs::metadata(local_path) {
            Ok(metadata) if metadata.is_dir() => return Err(folder_in_the_way(local_path)),
            Ok(metadata) => metadata.len(),
            Err(_) => return Ok(None),
        };
        let Some(total) = self.content_size(remote_path)? else { return Ok(None) };
        if !(1..=total).contains(&present) {
            return Ok(None);
        }
        let Some(remote_hash) = self.sha256_prefix(remote_path, present)? else { return Ok(None) };
        if crate::sha256::prefix(Path::new(local_path), present)? != remote_hash {
            return Ok(None);
        }
        if present < total {
            let tail = self.ssh_stage(&["tail", "-c", &format!("+{}", present + 1), "--", remote_path])?;
            let append = PipelineStage {
                executable: "/bin/sh".into(),
                arguments: strings(&["-c", APPEND_SCRIPT, "sh", local_path]),
            };
            self.append(tail, append, "Download failed.")?;
        }
        let stamp = self.run_remote(&["/bin/sh", "-c", MODE_SCRIPT, "sh", remote_path])?;
        let mut words = stamp.stdout.split_whitespace();
        let mode = words.next().and_then(|m| u32::from_str_radix(m, 8).ok());
        let modified = words.next().and_then(|t| t.parse().ok());
        if let (0, Some(mode), Some(modified)) = (stamp.exit_code, mode, modified) {
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified);
            let _ = fs::File::options().append(true).open(local_path).and_then(|file| file.set_modified(time));
            let _ = fs::set_permissions(local_path, fs::Permissions::from_mode(mode & 0o777));
        }
        Ok(Some(present))
    }
}

fn folder_in_the_way(path: &str) -> SshError {
    SshError::CommandFailed(format!("{path} is a folder now, so the file cannot go there."))
}
