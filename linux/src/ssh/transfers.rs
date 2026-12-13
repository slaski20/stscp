// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Copies between this computer and the server (scp, tar streams) and between servers.

use super::*;

impl SshSession {
    /// Copies a file or folder from this server into `target_folder` on another connected
    /// server, as one `tar` stream from one ssh client into the other: nothing is stored on this
    /// computer, and each ssh gets only its own server's credentials. Ownership is not restored.
    /// Both servers need `tar`. The caller makes sure the target name is free.
    pub fn relay_to(&self, target: &SshSession, source_path: &str, target_folder: &str, compress: bool) -> Result<()> {
        let (s, t) = (self.snapshot()?, target.snapshot()?);
        let gzip: &[&str] = if compress { &["-z"] } else { &[] };
        let stage = |snapshot: &Snapshot, remote_args: Vec<String>| {
            let mut args = ssh_option_args(&snapshot.profile, &snapshot.control_path, snapshot.password.as_deref());
            args.push(destination(&snapshot.profile));
            args.extend(remote_args.iter().map(|a| shell_escape(a)));
            PipelineStage { executable: ssh_path().into(), arguments: args }
        };
        let mut create = strings(&["tar", "-c"]);
        create.extend(strings(gzip));
        create.extend(strings(&[
            "-f",
            "-",
            "-C",
            &remote_path::parent(source_path),
            &format!("./{}", remote_path::name(source_path)),
        ]));
        let mut extract = strings(&["tar", "-x", "-o"]);
        extract.extend(strings(gzip));
        extract.extend(strings(&["-f", "-", "-C", target_folder]));
        let (producer, consumer) = (stage(&s, create), stage(&t, extract));
        let (source_env, target_env) = (auth_environment(s.password.as_deref())?, auth_environment(t.password.as_deref())?);
        let (produced, consumed) = (self.run_pipeline)(&producer, &source_env, &consumer, &target_env)?;
        if produced.exit_code == 127 || consumed.exit_code == 127 {
            return Err(SshError::CommandFailed(
                "Copying between servers needs tar on both servers, and one of them has none.".into(),
            ));
        }
        if produced.exit_code != 0 {
            return Err(failure(&produced, &format!("Cannot read {source_path} on {}.", s.profile.host)));
        }
        if consumed.exit_code != 0 {
            return Err(failure(&consumed, &format!("Cannot write into {target_folder} on {}.", t.profile.host)));
        }
        Ok(())
    }

    /// For folders the parent is the scp target: `scp -r dir host:/x/dir` nests into `/x/dir/dir`
    /// when `/x/dir` already exists, whereas `scp -r dir host:/x` creates or merges `/x/dir`.
    /// Folders go as one `tar` stream instead, unless the server has no `tar`.
    /// The app itself calls `upload_excluding`; this shorthand serves the tests.
    #[cfg(test)]
    pub fn upload(&self, local_path: &str, remote_path: &str, is_directory: bool, compress: bool) -> Result<()> {
        self.upload_excluding(local_path, remote_path, is_directory, compress, &[])
    }

    /// `exclude` (folders only) lists names or glob patterns skipped anywhere inside the folder;
    /// it needs the `tar` stream, so a server without `tar` fails instead of copying everything.
    pub fn upload_excluding(
        &self,
        local_path: &str,
        remote_path: &str,
        is_directory: bool,
        compress: bool,
        exclude: &[String],
    ) -> Result<()> {
        let s = self.snapshot()?;
        if is_directory
            && self.transfer_folder_with_tar(Direction::Upload, local_path, remote_path, compress, exclude)?
        {
            return Ok(());
        }
        if is_directory && !exclude.is_empty() {
            return Err(no_tar_for_exclusions());
        }
        let target = if is_directory { remote_path::parent(remote_path) } else { remote_path.to_string() };
        let mut args = self.scp_option_args(&s);
        args.push(local_path.to_string());
        args.push(format!("{}:{target}", scp_host(&s.profile)));
        let result = (self.run)(scp_path(), &args, &auth_environment(s.password.as_deref())?)?;
        if result.exit_code != 0 {
            return Err(failure(&result, "Upload failed."));
        }
        Ok(())
    }

    pub fn download(&self, remote_path: &str, local_path: &str, is_directory: bool, compress: bool) -> Result<()> {
        self.download_excluding(remote_path, local_path, is_directory, compress, &[])
    }

    /// See `upload_excluding`.
    pub fn download_excluding(
        &self,
        remote_path: &str,
        local_path: &str,
        is_directory: bool,
        compress: bool,
        exclude: &[String],
    ) -> Result<()> {
        let s = self.snapshot()?;
        if is_directory
            && self.transfer_folder_with_tar(Direction::Download, local_path, remote_path, compress, exclude)?
        {
            return Ok(());
        }
        if is_directory && !exclude.is_empty() {
            return Err(no_tar_for_exclusions());
        }
        let target = if is_directory { parent_dir(local_path) } else { local_path.to_string() };
        let mut args = self.scp_option_args(&s);
        args.push(format!("{}:{remote_path}", scp_host(&s.profile)));
        args.push(target);
        let result = (self.run)(scp_path(), &args, &auth_environment(s.password.as_deref())?)?;
        if result.exit_code != 0 {
            return Err(failure(&result, "Download failed."));
        }
        Ok(())
    }

    /// Downloads a remote file into its own private temporary folder for viewing and makes the
    /// copy read-only, since edits to it are never uploaded back. Links to folders are refused.
    pub fn download_preview_copy(&self, remote_path: &str) -> Result<PathBuf> {
        self.download_private_copy(remote_path, "stscp-view", Some(0o400))
    }

    /// Like `download_preview_copy`, but the copy stays writable for editing (F4). It keeps the
    /// server file's permissions (plus owner read/write), because uploading it back with
    /// `scp -p` sets them on the server again; its private folder keeps others out.
    pub fn download_edit_copy(&self, remote_path: &str) -> Result<PathBuf> {
        self.download_private_copy(remote_path, "stscp-edit", None)
    }

    fn download_private_copy(&self, remote_path: &str, prefix: &str, mode: Option<u32>) -> Result<PathBuf> {
        if self.item_kinds(&[remote_path.to_string()])?[0] != ItemKind::File {
            return Err(SshError::CommandFailed("Only files can be opened.".into()));
        }
        let folder = std::env::temp_dir().join(format!("{prefix}-{}", new_id()));
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let name = remote_path::name(remote_path);
        let local = folder.join(if name.is_empty() { "file".to_string() } else { name });
        let result = self
            .download(remote_path, &local.to_string_lossy(), false, false)
            .and_then(|_| {
                let mode = match mode {
                    Some(mode) => mode,
                    None => fs::metadata(&local)?.permissions().mode() & 0o7777 | 0o600,
                };
                fs::set_permissions(&local, fs::Permissions::from_mode(mode)).map_err(SshError::from)
            });
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&folder);
            return Err(error);
        }
        Ok(local)
    }

    /// `scp -r` opens and acknowledges every file separately, which dominates when a folder holds
    /// many small files; a single `tar` stream avoids that. Both sides extract into the parent
    /// folder, merging like `scp -r`, with ownership not restored (`-o`). `compress` adds gzip.
    /// `exclude` patterns go to the creating side as `--exclude=…` (GNU tar and bsdtar both match
    /// them against every path component). Returns `false` when the server has no `tar`
    /// (exit 127), so the caller can fall back to scp.
    fn transfer_folder_with_tar(
        &self,
        direction: Direction,
        local_path: &str,
        remote_path: &str,
        compress: bool,
        exclude: &[String],
    ) -> Result<bool> {
        let s = self.snapshot()?;
        let gzip: &[&str] = if compress { &["-z"] } else { &[] };
        let excludes: Vec<String> = exclude.iter().map(|pattern| format!("--exclude={pattern}")).collect();
        let local_parent = parent_dir(local_path);
        let remote_parent = remote_path::parent(remote_path);
        let ssh = |remote_args: Vec<String>| {
            let mut args = ssh_option_args(&s.profile, &s.control_path, s.password.as_deref());
            args.push(destination(&s.profile));
            args.extend(remote_args.iter().map(|a| shell_escape(a)));
            PipelineStage { executable: ssh_path().into(), arguments: args }
        };
        // `./name` keeps names that start with "-" from being read as options.
        let (producer, consumer) = match direction {
            Direction::Upload => {
                let local_name = Path::new(local_path).file_name().map(|n| n.to_string_lossy().into_owned());
                let mut tar = strings(&["-c", "--no-xattrs"]);
                tar.extend(excludes.iter().cloned());
                tar.extend(strings(gzip));
                tar.extend(strings(&["-f", "-", "-C", &local_parent, &format!("./{}", local_name.unwrap_or_default())]));
                let mut remote = strings(&["tar", "-x", "-o"]);
                remote.extend(strings(gzip));
                remote.extend(strings(&["-f", "-", "-C", &remote_parent]));
                (PipelineStage { executable: tar_path().into(), arguments: tar }, ssh(remote))
            }
            Direction::Download => {
                let mut remote = strings(&["tar", "-c"]);
                remote.extend(excludes.iter().cloned());
                remote.extend(strings(gzip));
                remote.extend(strings(&["-f", "-", "-C", &remote_parent, &format!("./{}", remote_path::name(remote_path))]));
                let mut tar = strings(&["-x", "-o"]);
                tar.extend(strings(gzip));
                tar.extend(strings(&["-f", "-", "-C", &local_parent]));
                (ssh(remote), PipelineStage { executable: tar_path().into(), arguments: tar })
            }
        };
        let env = auth_environment(s.password.as_deref())?;
        let (produced, consumed) = (self.run_pipeline)(&producer, &env, &consumer, &env)?;
        let remote_result = if direction == Direction::Upload { &consumed } else { &produced };
        if remote_result.exit_code == 127 {
            return Ok(false);
        }
        let fallback = if direction == Direction::Upload { "Upload failed." } else { "Download failed." };
        for result in [&produced, &consumed] {
            if result.exit_code != 0 {
                return Err(failure(result, fallback));
            }
        }
        Ok(true)
    }

    fn scp_option_args(&self, s: &Snapshot) -> Vec<String> {
        let mut args = common_control_args(&s.profile, &s.control_path, s.password.as_deref());
        args.extend(strings(&["-P", &s.profile.port.to_string(), "-p", "-r"]));
        if self.scp_pipelining {
            args.extend(strings(&SCP_PIPELINE_ARGS));
        }
        args
    }
}

fn no_tar_for_exclusions() -> SshError {
    SshError::CommandFailed("Cannot skip excluded items: the server has no tar. Nothing was transferred.".into())
}
