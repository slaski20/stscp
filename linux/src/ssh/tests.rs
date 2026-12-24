// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct Call {
    pub executable: String,
    pub arguments: Vec<String>,
    pub env: Env,
}

pub type Handler = dyn Fn(&str, &[String]) -> ProcessResult + Send + Sync;

/// Records every command and answers through `handler`.
#[derive(Clone)]
pub struct Stub {
    pub calls: Arc<Mutex<Vec<Call>>>,
    handler: Arc<Handler>,
}

impl Stub {
    pub fn new(handler: impl Fn(&str, &[String]) -> ProcessResult + Send + Sync + 'static) -> Self {
        Self { calls: Arc::new(Mutex::new(Vec::new())), handler: Arc::new(handler) }
    }

    pub fn ok() -> Self {
        Self::new(|_, _| ProcessResult::new(0, "/home/test\n", ""))
    }

    pub fn session(&self) -> Arc<SshSession> {
        let stub = self.clone();
        SshSession::with_runner(Arc::new(move |exe, args, env| {
            stub.calls.lock().unwrap().push(Call {
                executable: exe.to_string(),
                arguments: args.to_vec(),
                env: env.clone(),
            });
            Ok((stub.handler)(exe, args))
        }))
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

pub fn listing(name: &str) -> String {
    format!("-rw-r--r-- 1 501 20 42 Nov 13 10:15 {name}\n")
}

pub fn profile() -> SiteProfile {
    SiteProfile { host: "first.example".into(), username: "tester".into(), ..Default::default() }
}

pub fn password_profile() -> SiteProfile {
    SiteProfile {
        auth_method: AuthMethod::Password,
        identity_file: "/home/tester/.ssh/id_ed25519".into(),
        ..profile()
    }
}

/// A scripted server: listings of `/missing` fail; the existence check reports `files` and `folders`.
pub fn scripted_server(files: &[&str], folders: &[&str]) -> Stub {
    let files: HashSet<String> = files.iter().map(|s| s.to_string()).collect();
    let folders: HashSet<String> = folders.iter().map(|s| s.to_string()).collect();
    Stub::new(move |_, args| {
        if let Some(shell) = args.iter().position(|a| a == "'/bin/sh'") {
            if args.len() > shell + 3 {
                let kinds: String = args[shell + 4..]
                    .iter()
                    .map(|a| {
                        let path = &a[1..a.len() - 1];
                        if folders.contains(path) {
                            "d\n"
                        } else if files.contains(path) {
                            "f\n"
                        } else {
                            "n\n"
                        }
                    })
                    .collect();
                return ProcessResult::new(0, &kinds, "");
            }
        }
        if args.iter().any(|a| a == "'/bin/ls'") {
            if args.iter().any(|a| a == "'/missing'") {
                return ProcessResult::new(2, "", "No such file or directory");
            }
            return ProcessResult::new(0, &listing("file.txt"), "");
        }
        ProcessResult::new(0, "/home/test\n", "")
    })
}

#[test]
fn captures_both_pipes_and_exit_status() {
    let script = "i=0; while [ $i -lt 5000 ]; do printf 'stdout-data\\n'; printf 'stderr-data\\n' >&2; i=$((i+1)); done; exit 7";
    let result = process::run("/bin/sh", &strings(&["-c", script]), &Env::new()).unwrap();
    assert_eq!(result.exit_code, 7);
    assert_eq!(result.stdout, "stdout-data\n".repeat(5000));
    assert_eq!(result.stderr, "stderr-data\n".repeat(5000));
}

#[test]
fn does_not_wait_for_background_children_holding_output() {
    // Like `ssh -f -M`: the launcher exits while a forked child keeps stdout open.
    let start = std::time::Instant::now();
    let result = process::run("/bin/sh", &strings(&["-c", "echo ready; sleep 5 & exit 0"]), &Env::new()).unwrap();
    assert_eq!(result.stdout, "ready\n");
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn invalid_executable_fails() {
    assert!(process::run("/nonexistent/stscp-test", &[], &Env::new()).is_err());
}

#[test]
fn pipes_producer_into_consumer_and_reports_both_statuses() {
    let echo = PipelineStage { executable: "/bin/echo".into(), arguments: strings(&["hello"]) };
    let tr = PipelineStage { executable: "/usr/bin/tr".into(), arguments: strings(&["a-z", "A-Z"]) };
    let (producer, consumer) = process::run_pipeline(&echo, &tr, &Env::new()).unwrap();
    assert_eq!((producer.exit_code, consumer.exit_code), (0, 0));
    assert_eq!(consumer.stdout, "HELLO\n");

    let failing = PipelineStage { executable: "/bin/sh".into(), arguments: strings(&["-c", "echo oops >&2; exit 3"]) };
    let cat = PipelineStage { executable: "/bin/cat".into(), arguments: vec![] };
    let (producer, consumer) = process::run_pipeline(&failing, &cat, &Env::new()).unwrap();
    assert_eq!(producer.exit_code, 3);
    assert_eq!(producer.stderr, "oops\n");
    assert_eq!(consumer.exit_code, 0);

    let missing = PipelineStage { executable: "/nonexistent/stscp".into(), arguments: vec![] };
    let (producer, _) = process::run_pipeline(&missing, &cat, &Env::new()).unwrap();
    assert_eq!(producer.exit_code, 127);
}

#[test]
fn tar_stream_round_trips_folder_with_dash_name() {
    let root = std::env::temp_dir().join(format!("stscp-tar-{}", new_id()));
    let source = root.join("src/-dir");
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::write(source.join("nested/file.txt"), "content").unwrap();
    fs::create_dir_all(root.join("dst")).unwrap();
    let producer = PipelineStage {
        executable: tar_path().into(),
        arguments: strings(&["-c", "--no-xattrs", "-f", "-", "-C", &root.join("src").to_string_lossy(), "./-dir"]),
    };
    let consumer = PipelineStage {
        executable: tar_path().into(),
        arguments: strings(&["-x", "-o", "-f", "-", "-C", &root.join("dst").to_string_lossy()]),
    };
    let (p, c) = process::run_pipeline(&producer, &consumer, &Env::new()).unwrap();
    assert_eq!((p.exit_code, c.exit_code), (0, 0), "{} {}", p.stderr, c.stderr);
    assert_eq!(fs::read_to_string(root.join("dst/-dir/nested/file.txt")).unwrap(), "content");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parses_numeric_listings_and_symlinks() {
    let entries = parse_listing(
        "total 8\n\
         drwxr-xr-x 2 501 20 64 Nov 13 10:15 .\n\
         -rw-r--r--@ 1 501 20 42 Nov 13 10:15 file with spaces.txt\n\
         lrwxr-xr-x 1 501 20 4 Nov 13 2025 link -> dest\n\
         drwxr-xr-x. 3 0 0 4096 Jan  2 09:05 dotted\n\
         crw-rw-rw- 1 0 0 1, 3 Nov 13 10:15 null\n",
    );
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["file with spaces.txt", "link", "dotted"]);
    assert!(entries[1].is_symlink);
    assert_eq!(entries[0].size, 42);
    assert_eq!(entries[0].modified_raw, "Nov 13 10:15");
    assert_eq!(entries[1].modified_raw, "Nov 13 2025");
    assert!(entries[2].is_directory);
    assert_eq!(entries[2].permissions, "drwxr-xr-x");
}

/// A server whose key is unknown: the strict probe fails, the fetch writes the key into the
/// temporary known_hosts file ssh was given, ssh-keygen prints its fingerprint.
fn host_key_server(changed: bool) -> Stub {
    Stub::new(move |exe, args| {
        let joined = args.join(" ");
        if exe.ends_with("ssh-keygen") {
            return ProcessResult::new(0, "256 SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s [h.example]:2222 (ED25519)\n", "");
        }
        if joined.contains("StrictHostKeyChecking=yes") && joined.ends_with(" true") {
            return if changed {
                ProcessResult::new(255, "", "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed.\n")
            } else {
                ProcessResult::new(255, "", "No ED25519 host key is known for [h.example]:2222 and you have requested strict checking.\nHost key verification failed.\n")
            };
        }
        if let Some(file) = args.iter().find_map(|a| a.strip_prefix("UserKnownHostsFile=")) {
            std::fs::write(file, "[h.example]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExample\n").unwrap();
            return ProcessResult::new(255, "", "user@h.example: Permission denied (publickey).\n");
        }
        if args.first().map(String::as_str) == Some("-G") {
            return ProcessResult::new(0, "user tester\nuserknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\n", "");
        }
        ProcessResult::new(0, "/home/test\n", "")
    })
}

fn key_site() -> SiteProfile {
    SiteProfile { host: "h.example".into(), port: 2222, ..profile() }
}

#[test]
fn unknown_host_keys_are_fetched_for_confirmation_before_connecting() {
    let stub = host_key_server(false);
    let session = SshSession::with_runner_checking_keys({
        let stub = stub.clone();
        Arc::new(move |exe, args, _| {
            stub.calls.lock().unwrap().push(Call { executable: exe.into(), arguments: args.to_vec(), env: Env::new() });
            Ok((stub.handler)(exe, args))
        })
    });
    let Err(SshError::HostKeyUnknown(pending)) = session.connect(&key_site(), None) else { panic!("expected an unknown key") };
    assert_eq!(pending.fingerprints, ["ED25519 SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s"]);
    assert!(pending.entries.starts_with("[h.example]:2222 ssh-ed25519"));
    assert!(pending.known_hosts.ends_with(".ssh/known_hosts"));
    assert!(!session.is_connected());
    let calls = stub.calls();
    // No master was started and nothing could authenticate.
    assert!(calls.iter().all(|c| !c.arguments.contains(&"-M".to_string())));
    for call in calls.iter().filter(|c| c.arguments.last().map(String::as_str) == Some("true")) {
        for option in ["PubkeyAuthentication=no", "PasswordAuthentication=no", "KbdInteractiveAuthentication=no", "ControlPath=none"] {
            assert!(call.arguments.contains(&option.to_string()), "{option}");
        }
    }
    // The temporary file is gone.
    let fetch = calls.iter().find_map(|c| c.arguments.iter().find_map(|a| a.strip_prefix("UserKnownHostsFile=").map(str::to_string))).unwrap();
    assert!(!Path::new(&fetch).exists());

    let dir = std::env::temp_dir().join(format!("stscp-known-{}", new_id()));
    let pending = PendingHostKey { known_hosts: dir.join(".ssh/known_hosts"), ..pending };
    trust_host_key(&pending).unwrap();
    std::fs::write(&pending.known_hosts, std::fs::read_to_string(&pending.known_hosts).unwrap() + "other-host ssh-rsa AAA").unwrap();
    trust_host_key(&pending).unwrap();
    let text = std::fs::read_to_string(&pending.known_hosts).unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.contains("ssh-rsa AAA\n[h.example]"));
    assert_eq!(std::fs::metadata(dir.join(".ssh")).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(&pending.known_hosts).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn changed_host_keys_refuse_with_a_clear_message_and_known_keys_connect() {
    let session = SshSession::with_runner_checking_keys({
        let stub = host_key_server(true);
        Arc::new(move |exe, args, _| Ok((stub.handler)(exe, args)))
    });
    let error = session.connect(&key_site(), None).unwrap_err();
    assert!(matches!(error, SshError::HostKeyChanged(_)));
    assert!(error.to_string().contains("ssh-keygen -R"));

    let known = Stub::new(|_, args| {
        if args.last().map(String::as_str) == Some("true") {
            ProcessResult::new(255, "", "tester@h: Permission denied (publickey,password).\n")
        } else {
            ProcessResult::new(0, "/home/test\n", "")
        }
    });
    let session = SshSession::with_runner_checking_keys({
        let known = known.clone();
        Arc::new(move |exe, args, _| Ok((known.handler)(exe, args)))
    });
    session.connect(&key_site(), None).unwrap();
    assert!(session.is_connected());
}

#[test]
fn inconclusive_probes_connect_only_with_strict_checking() {
    // The probe times out, so stscp cannot ask; ssh must not accept a new key on its own.
    let stub = Stub::new(|_, args| {
        if args.last().map(String::as_str) == Some("true") {
            ProcessResult::new(255, "", "ssh: connect to host h.example port 2222: Connection timed out\n")
        } else if args.contains(&"-M".to_string()) {
            ProcessResult::new(255, "", "No ED25519 host key is known for [h.example]:2222 and you have requested strict checking.\nHost key verification failed.\n")
        } else {
            ProcessResult::new(0, "", "")
        }
    });
    let session = SshSession::with_runner_checking_keys({
        let stub = stub.clone();
        Arc::new(move |exe, args, _| {
            stub.calls.lock().unwrap().push(Call { executable: exe.into(), arguments: args.to_vec(), env: Env::new() });
            Ok((stub.handler)(exe, args))
        })
    });
    let error = session.connect(&key_site(), None).unwrap_err();
    assert!(matches!(error, SshError::ConnectionFailed(ref m) if m.contains("could not check")), "{error}");
    assert!(!session.is_connected());
    let calls = stub.calls();
    let master = calls.iter().find(|c| c.arguments.contains(&"-M".to_string())).expect("master attempt");
    assert!(master.arguments.contains(&"StrictHostKeyChecking=yes".to_string()));
    assert!(!master.arguments.iter().any(|a| a.contains("accept-new")));
    // No key was fetched without a probe answer.
    assert!(!calls.iter().any(|c| c.arguments.iter().any(|a| a.starts_with("UserKnownHostsFile="))));
}

#[test]
fn known_keys_keep_the_site_setting_for_the_master() {
    let stub = Stub::new(|_, args| {
        if args.last().map(String::as_str) == Some("true") {
            ProcessResult::new(255, "", "tester@h: Permission denied (publickey,password).\n")
        } else {
            ProcessResult::new(0, "/home/test\n", "")
        }
    });
    let session = SshSession::with_runner_checking_keys({
        let stub = stub.clone();
        Arc::new(move |exe, args, _| {
            stub.calls.lock().unwrap().push(Call { executable: exe.into(), arguments: args.to_vec(), env: Env::new() });
            Ok((stub.handler)(exe, args))
        })
    });
    session.connect(&key_site(), None).unwrap();
    let calls = stub.calls();
    let master = calls.iter().find(|c| c.arguments.contains(&"-M".to_string())).unwrap();
    assert!(master.arguments.contains(&"StrictHostKeyChecking=accept-new".to_string()));
}

#[test]
fn strict_sites_never_let_ssh_accept_a_new_key() {
    let strict = SiteProfile { strict_host_key: true, ..profile() };
    let args = common_control_args(&strict, "/tmp/s", None);
    assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
    assert!(!args.iter().any(|a| a.contains("accept-new")));
    assert!(common_control_args(&profile(), "/tmp/s", None).contains(&"StrictHostKeyChecking=accept-new".to_string()));
    assert_eq!(parse_fingerprints("3072 SHA256:abc host (RSA)\n256 SHA256:def host (ED25519)\n"), ["RSA SHA256:abc", "ED25519 SHA256:def"]);
    assert_eq!(known_hosts_from_config("", Path::new("/home/u")), PathBuf::from("/home/u/.ssh/known_hosts"));
    assert_eq!(known_hosts_from_config("userknownhostsfile /etc/kh\n", Path::new("/home/u")), PathBuf::from("/etc/kh"));
}

/// Property test: any name, however hostile, reaches a real shell as exactly one argument.
#[test]
fn shell_escape_round_trips_random_names_through_sh() {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    const SPECIAL: &[char] = &['\'', '"', '\\', '$', '`', ' ', '\t', '\n', ';', '&', '|', '*', '?', '[', ']', '{', '}', '(', ')', '<', '>', '~', '#', '!', '%', '-', '=', 'ą', '漢', '\u{202e}', '\u{1b}'];
    let mut names: Vec<String> = vec!["-rf".into(), "--".into(), "'".into(), "''".into(), "a'b'c".into(), "$(rm -rf ~)".into(), "`id`".into(), " ".into()];
    for _ in 0..300 {
        let length = 1 + next() % 24;
        let name: String = (0..length)
            .map(|_| match next() % 3 {
                0 => SPECIAL[(next() % SPECIAL.len() as u64) as usize],
                1 => char::from(b'a' + (next() % 26) as u8),
                _ => char::from_u32(0x21 + (next() % 0x5e) as u32).unwrap(),
            })
            .collect();
        names.push(name);
    }
    // One shell run for all: each argument printed between NUL separators.
    let script: String = names.iter().map(|n| format!("printf '%s\\0' {}; ", shell_escape(n))).collect();
    let output = std::process::Command::new("/bin/sh").arg("-c").arg(&script).output().unwrap();
    assert!(output.status.success());
    let printed: Vec<String> = output.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8(p.to_vec()).unwrap()).collect();
    assert_eq!(printed, names);
}

fn connected(stub: &Stub, site: &SiteProfile, password: Option<&str>) -> Arc<SshSession> {
    let session = stub.session();
    session.connect(site, password).unwrap();
    session
}

/// A session whose remote commands run in a local `/bin/sh` with `HOME` set to `home`,
/// exactly as ssh would hand the quoted words to the server's shell.
/// A session whose remote commands run in a local `/bin/sh` with `HOME` set (not connected).
pub fn local_shell(home: &Path) -> Arc<SshSession> {
    let home = home.to_string_lossy().into_owned();
    let target = destination(&profile());
    let session = SshSession::with_runner(Arc::new(move |_, args: &[String], _| {
        let Some(at) = args.iter().position(|a| *a == target) else {
            return Ok(ProcessResult::new(0, "", ""));
        };
        if at + 1 >= args.len() {
            return Ok(ProcessResult::new(0, "", ""));
        }
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone());
        process::run("/bin/sh", &[String::from("-c"), args[at + 1..].join(" ")], &env)
    }));
    session
}

fn local_server(home: &Path) -> Arc<SshSession> {
    let session = local_shell(home);
    session.connect(&profile(), None).unwrap();
    session
}

#[test]
fn batch_renames_tree_listing_and_stamps_run_in_a_real_shell() {
    let root = std::env::temp_dir().join(format!("stscp-batch-{}", new_id()));
    let work = root.join("work dir");
    fs::create_dir_all(work.join("sub/.git")).unwrap();
    fs::write(work.join("a b.txt"), "one").unwrap();
    fs::write(work.join("taken"), "two").unwrap();
    fs::write(work.join("sub/c"), "three!").unwrap();
    fs::write(work.join("sub/.git/x"), "").unwrap();
    let session = local_server(&root);
    let path = |name: &str| work.join(name).to_string_lossy().into_owned();

    let results = session
        .rename_many(&[
            (path("a b.txt"), path("-new name")),
            (path("sub/c"), path("taken")),
            (path("missing"), path("other")),
        ])
        .unwrap();
    assert_eq!(results.len(), 3);
    assert!(results[0].is_ok(), "{results:?}");
    assert_eq!(results[1].as_ref().unwrap_err(), "An item with the new name already exists.");
    assert_eq!(results[2].as_ref().unwrap_err(), "The item no longer exists.");
    assert_eq!(fs::read_to_string(work.join("-new name")).unwrap(), "one");
    assert_eq!(fs::read_to_string(work.join("taken")).unwrap(), "two");

    let (entries, truncated) = session.list_tree(&path(""), &[".git".to_string()], 100).unwrap();
    assert!(!truncated);
    let mut found: Vec<(String, bool, u64)> = entries.iter().map(|e| (e.path.clone(), e.is_directory, e.size)).collect();
    found.sort();
    assert_eq!(found, [
        ("-new name".to_string(), false, 3),
        ("sub".to_string(), true, found[1].2),
        ("sub/c".to_string(), false, 6),
        ("taken".to_string(), false, 3),
    ]);
    assert!(entries.iter().all(|e| e.modified > 1_600_000_000));
    let (size, modified) = session.file_stamp(&path("sub/c")).unwrap();
    assert_eq!(size, 6);
    assert_eq!(modified, entries.iter().find(|e| e.path == "sub/c").unwrap().modified);
    assert_eq!(session.file_stamp(&path("missing")), None);
    assert!(session.list_tree(&path("missing"), &[], 10).is_err());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn cleanup_scans_hashes_and_log_lines_run_in_a_real_shell() {
    let root = std::env::temp_dir().join(format!("stscp-cleanup-{}", new_id()));
    let work = root.join("work dir");
    fs::create_dir_all(work.join("copy")).unwrap();
    fs::create_dir_all(work.join("empty one")).unwrap();
    fs::create_dir_all(work.join("only git/.git")).unwrap();
    fs::create_dir_all(work.join(".cache")).unwrap();
    let big = "x".repeat(3000);
    fs::write(work.join("-a.bin"), &big).unwrap();
    fs::write(work.join("copy/-a.bin"), &big).unwrap();
    fs::write(work.join("other.bin"), "y".repeat(3000)).unwrap();
    fs::write(work.join("notes.txt~"), "old").unwrap();
    fs::write(work.join("app.log.1"), vec![b'l'; 1_100_000]).unwrap();
    fs::write(
        work.join("syslog"),
        "Nov 23 02:59:59 a: before\nNov 23 03:00:01 cron[1]: password=x run\nNov 23 03:01:00 b: after\n2026-11-23T03:00:05 c: iso\n",
    )
    .unwrap();
    let session = local_server(&root);
    let path = |name: &str| work.join(name).to_string_lossy().into_owned();

    let scan = session.scan_duplicates(&path("")).unwrap();
    assert_eq!(scan.groups.len(), 1, "{scan:?}");
    let mut copies: Vec<&str> = scan.groups[0].iter().map(|f| f.path.as_str()).collect();
    copies.sort();
    assert_eq!(copies, [path("-a.bin"), path("copy/-a.bin")]);
    let empty: Vec<&str> = scan.empty_folders.iter().map(|f| f.path.as_str()).collect();
    assert!(empty.contains(&path(".cache").as_str()) && empty.contains(&path("empty one").as_str()), "{empty:?}");
    assert!(!empty.iter().any(|p| p.contains("only git")));
    assert_eq!(scan.temporary.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), [path("notes.txt~")]);

    let usage = session.disk_usage(&path("")).unwrap();
    assert!(usage.filesystem.is_some() && usage.total.unwrap_or(0) > 1_000_000, "{usage:?}");
    assert!(usage.candidates.iter().any(|c| c.path == path("app.log.1") && c.category == crate::cleanup::Category::Log));
    assert!(session.disk_usage(&path("missing")).is_err());

    let prefixes = vec!["Nov 23 03:00".to_string(), "2026-11-23T03:00".to_string()];
    let fragments = session.log_lines(&[path("syslog"), path("missing")], &prefixes, 4096).unwrap();
    assert_eq!(fragments.len(), 2);
    assert_eq!(fragments[0].text, "Nov 23 03:00:01 cron[1]: password=x run\n2026-11-23T03:00:05 c: iso\n");
    assert_eq!((fragments[1].path.as_str(), fragments[1].text.as_str()), (path("missing").as_str(), ""));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn trash_moves_items_and_restore_puts_them_back_without_overwriting() {
    let root = std::env::temp_dir().join(format!("stscp-trash-{}", new_id()));
    let home = root.join("home");
    let work = root.join("work dir");
    fs::create_dir_all(work.join("-folder/inner")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(work.join("it's a file.txt"), "one").unwrap();
    fs::write(work.join("-folder/inner/x"), "two").unwrap();
    fs::write(work.join("same.txt"), "three").unwrap();
    let session = local_server(&home);
    let path = |name: &str| work.join(name).to_string_lossy().into_owned();

    let paths = vec![path("it's a file.txt"), path("-folder"), path("missing"), path("same.txt")];
    let outcomes = session.move_to_trash(&paths).unwrap();
    assert_eq!(outcomes.len(), 4);
    let trashed: Vec<String> = outcomes
        .iter()
        .filter_map(|o| if let TrashOutcome::Trashed(p) = o { Some(p.clone()) } else { None })
        .collect();
    assert_eq!(trashed.len(), 3, "{outcomes:?}");
    assert!(matches!(&outcomes[2], TrashOutcome::Failed(m) if m.contains("missing")));
    let trash = home.join(TRASH_FOLDER).to_string_lossy().into_owned();
    assert!(trashed.iter().all(|p| p.starts_with(&format!("{trash}/"))));
    assert_eq!(fs::read_to_string(&trashed[0]).unwrap(), "one");
    assert_eq!(fs::read_to_string(format!("{}/inner/x", trashed[1])).unwrap(), "two");
    assert!(!work.join("-folder").exists());
    assert_eq!(fs::metadata(&trash).unwrap().permissions().mode() & 0o777, 0o700);

    // A new item took one of the names: that one stays in the trash.
    fs::write(work.join("same.txt"), "new").unwrap();
    let pairs = vec![
        (trashed[0].clone(), paths[0].clone()),
        (trashed[1].clone(), paths[1].clone()),
        (trashed[2].clone(), paths[3].clone()),
        (format!("{trash}/gone/1/nothing"), path("nothing")),
    ];
    let restored = session.restore_from_trash(&pairs).unwrap();
    assert_eq!(
        restored,
        [RestoreOutcome::Restored, RestoreOutcome::Restored, RestoreOutcome::TargetExists, RestoreOutcome::Missing]
    );
    assert_eq!(fs::read_to_string(work.join("it's a file.txt")).unwrap(), "one");
    assert_eq!(fs::read_to_string(work.join("-folder/inner/x")).unwrap(), "two");
    assert_eq!(fs::read_to_string(work.join("same.txt")).unwrap(), "new");
    assert_eq!(fs::read_to_string(&trashed[2]).unwrap(), "three");
    // Emptied numbered folders are removed; the batch stays while it holds something.
    assert!(!Path::new(&trashed[0]).parent().unwrap().exists());

    // Deleting inside the trash is permanent.
    let inside = session.move_to_trash(&[trashed[2].clone()]).unwrap();
    assert_eq!(inside, [TrashOutcome::Removed]);
    assert!(!Path::new(&trashed[2]).exists());

    fs::write(work.join("later.txt"), "x").unwrap();
    session.move_to_trash(&[path("later.txt")]).unwrap();
    session.empty_trash().unwrap();
    assert!(!Path::new(&trash).exists());

    fs::create_dir_all(work.join("empty")).unwrap();
    session.remove_empty_directory(&path("empty")).unwrap();
    fs::create_dir_all(work.join("full/x")).unwrap();
    assert!(session.remove_empty_directory(&path("full")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn versions_are_saved_listed_pruned_and_restored_in_a_real_shell() {
    use crate::journal::{self, Journal, Operation};
    let root = std::env::temp_dir().join(format!("stscp-versions-{}", new_id()));
    let home = root.join("home");
    let work = root.join("site dir");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();
    let file = work.join("it's.conf");
    let path = file.to_string_lossy().into_owned();
    let session = local_server(&home);

    // A new upload has nothing to keep.
    assert_eq!(session.save_version(&path).unwrap(), None);
    fs::write(&file, "one\n").unwrap();
    let first = session.save_version(&path).unwrap().expect("saved");
    assert!(first.starts_with(&home.join(".stscp-trash/versions").to_string_lossy().into_owned()), "{first}");
    assert!(first.contains("/site dir/it's.conf/"));
    assert_eq!(fs::read_to_string(&first).unwrap(), "one\n");
    let folder = home.join(".stscp-trash/versions");
    assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);

    // The upload replaces the file; Undo puts the old content back and keeps the new one.
    fs::write(&file, "two\n").unwrap();
    let mut log = Journal::default();
    log.bind("site");
    log.record("Upload it's.conf", vec![Operation::Overwrite { path: path.clone(), version: first.clone() }]);
    let result = journal::undo(&session, log.last().unwrap());
    assert!(result.errors.is_empty() && result.remaining.is_empty(), "{:?}", result.errors);
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
    let versions = session.list_versions(&path).unwrap();
    assert_eq!(versions.len(), 2);
    let contents: Vec<String> = versions.iter().map(|v| fs::read_to_string(&v.path).unwrap()).collect();
    assert!(contents.contains(&"two\n".to_string()), "{contents:?}");

    // Only the newest versions stay.
    for _ in 0..crate::versions::KEPT + 3 {
        session.save_version(&path).unwrap();
    }
    assert_eq!(session.list_versions(&path).unwrap().len(), crate::versions::KEPT);

    // Restoring a version that is gone fails and changes nothing.
    assert!(session.restore_version("/nonexistent/version", &path).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");

    let sum = session.sha256(&path).unwrap();
    if let Some(sum) = sum {
        assert_eq!(sum, crate::sha256::hex(b"one\n"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn relay_gives_each_server_only_its_own_password() {
    let stub = Stub::ok();
    let source = stub.session();
    source.connect(&password_profile(), Some("source-secret")).unwrap();
    let mut other = profile();
    other.host = "target.example".into();
    let target = stub.session();
    target.connect(&other, None).unwrap();
    source.relay_to(&target, "/srv/app data", "/backup", false).unwrap();
    let calls = stub.calls();
    let (producer, consumer) = (&calls[calls.len() - 2], &calls[calls.len() - 1]);
    assert!(producer.arguments.iter().any(|a| a.contains(&password_profile().host)));
    assert!(producer.arguments.ends_with(&strings(&["'tar'", "'-c'", "'-f'", "'-'", "'-C'", "'/srv'", "'./app data'"])));
    assert!(consumer.arguments.iter().any(|a| a.contains("target.example")));
    assert!(consumer.arguments.ends_with(&strings(&["'tar'", "'-x'", "'-o'", "'-f'", "'-'", "'-C'", "'/backup'"])));
    assert_eq!(producer.env.get(PASSWORD_ENV_KEY).map(String::as_str), Some("source-secret"));
    assert!(!consumer.env.contains_key(PASSWORD_ENV_KEY));
    assert!(!consumer.arguments.iter().any(|a| a.contains("source-secret")));
}

#[test]
fn undo_reverses_a_journal_entry_newest_first() {
    use crate::journal::{undo, Journal, Operation};
    let root = std::env::temp_dir().join(format!("stscp-undo-{}", new_id()));
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let session = local_server(&home);
    let p = |name: &str| root.join(name).to_string_lossy().into_owned();
    fs::create_dir_all(root.join("dir")).unwrap();
    fs::write(root.join("dir/a.txt"), "a").unwrap();

    let mut journal = Journal::default();
    journal.bind("site");
    session.make_directory(&p("new")).unwrap();
    journal.record("New folder", vec![Operation::CreateFolder(p("new"))]);
    session.create_file(&p("empty.txt")).unwrap();
    assert!(session.create_file(&p("dir/a.txt")).is_err(), "an existing file is never truncated");
    assert_eq!(fs::read_to_string(root.join("dir/a.txt")).unwrap(), "a");
    journal.record("New file", vec![Operation::CreateFile(p("empty.txt"))]);
    session.rename(&p("dir/a.txt"), &p("dir/b.txt")).unwrap();
    journal.record("Rename", vec![Operation::Rename { from: p("dir/a.txt"), to: p("dir/b.txt") }]);
    let outcomes = session.move_to_trash(&[p("dir")]).unwrap();
    let (items, errors) = crate::journal::trashed_items(&[p("dir")], outcomes);
    assert!(errors.is_empty());
    journal.record("Delete dir", vec![Operation::Trash(items)]);

    while let Some(entry) = journal.last().cloned() {
        let result = undo(&session, &entry);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        journal.finish_undo(entry.id, result.remaining);
    }
    assert_eq!(fs::read_to_string(root.join("dir/a.txt")).unwrap(), "a");
    assert!(!root.join("new").exists());
    assert!(!root.join("empty.txt").exists(), "Undo moves the new file to the server trash");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn change_modes_runs_chmod_and_undo_restores_the_old_modes() {
    use crate::journal::{undo, Journal, ModeChange, Operation};
    let root = std::env::temp_dir().join(format!("stscp-chmod-{}", new_id()));
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let session = local_server(&home);
    let p = |name: &str| root.join(name).to_string_lossy().into_owned();
    let mode = |name: &str| fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o7777;
    fs::write(root.join("-dash file.txt"), "x").unwrap();
    fs::set_permissions(root.join("-dash file.txt"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::create_dir_all(root.join("it's dir")).unwrap();
    fs::set_permissions(root.join("it's dir"), fs::Permissions::from_mode(0o2755)).unwrap();

    let outcomes = session
        .change_modes(&[(p("-dash file.txt"), 0o600), (p("it's dir"), 0o750), (p("gone"), 0o600)])
        .unwrap();
    assert_eq!(outcomes[0], Ok(()));
    assert_eq!(outcomes[1], Ok(()));
    assert_eq!(outcomes[2], Err(ITEM_GONE.to_string()));
    assert_eq!(mode("-dash file.txt"), 0o600);
    // Five digits clear setgid on folders with GNU chmod too.
    assert_eq!(mode("it's dir"), 0o750);

    let mut journal = Journal::default();
    journal.bind("site");
    journal.record(
        "Permissions",
        vec![Operation::ChangeMode(vec![
            ModeChange { path: p("-dash file.txt"), from: 0o644, to: 0o600 },
            ModeChange { path: p("it's dir"), from: 0o2755, to: 0o750 },
        ])],
    );
    assert_eq!(journal.last().unwrap().details()[0], format!("{}: 644 → 600", p("-dash file.txt")));
    let entry = journal.last().cloned().unwrap();
    let result = undo(&session, &entry);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.remaining.is_empty());
    assert_eq!(mode("-dash file.txt"), 0o644);
    assert_eq!(mode("it's dir"), 0o2755);

    journal.record("Nothing", vec![Operation::ChangeMode(Vec::new())]);
    assert_eq!(journal.entries().len(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reports_remote_item_kinds_in_one_call() {
    let stub = scripted_server(&["/home/test/a file.txt"], &["/home/test/dir"]);
    let session = connected(&stub, &profile(), None);
    let before = stub.calls().len();
    let kinds = session
        .item_kinds(&strings(&["/home/test/a file.txt", "/home/test/dir", "/home/test/new"]))
        .unwrap();
    assert_eq!(kinds, [ItemKind::File, ItemKind::Directory, ItemKind::Missing]);
    assert_eq!(stub.calls().len(), before + 1);
}

#[test]
fn remote_rename_refuses_existing_target() {
    let stub = scripted_server(&["/home/test/taken"], &[]);
    let session = connected(&stub, &profile(), None);
    let error = session.rename("/home/test/file.txt", "/home/test/taken").unwrap_err();
    assert!(error.to_string().contains("already exists"));
    assert!(!stub.calls().iter().any(|c| c.arguments.contains(&"'/bin/mv'".to_string())));
}

#[test]
fn folder_transfers_stream_tar_into_parent_directory() {
    let stub = scripted_server(&[], &[]);
    let session = connected(&stub, &profile(), None);
    session.upload("/local/-dir", "/home/test/-dir", true, false).unwrap();
    session.download("/home/test/dir", "/local/dl/dir", true, true).unwrap();
    let calls = stub.calls();
    assert!(!calls.iter().any(|c| c.executable == scp_path()));
    let local_tar: Vec<&Vec<String>> = calls.iter().filter(|c| c.executable == tar_path()).map(|c| &c.arguments).collect();
    let remote_tar: Vec<&Vec<String>> = calls
        .iter()
        .filter(|c| c.executable == ssh_path() && c.arguments.contains(&"'tar'".to_string()))
        .map(|c| &c.arguments)
        .collect();
    assert_eq!(*local_tar[0], strings(&["-c", "--no-xattrs", "-f", "-", "-C", "/local", "./-dir"]));
    assert!(remote_tar[0].ends_with(&strings(&["'tar'", "'-x'", "'-o'", "'-f'", "'-'", "'-C'", "'/home/test'"])));
    assert!(remote_tar[1]
        .ends_with(&strings(&["'tar'", "'-c'", "'-z'", "'-f'", "'-'", "'-C'", "'/home/test'", "'./dir'"])));
    assert_eq!(*local_tar[1], strings(&["-x", "-o", "-z", "-f", "-", "-C", "/local/dl"]));
}

#[test]
fn folder_transfer_falls_back_to_scp_without_remote_tar() {
    let stub = Stub::new(|exe, args| {
        if exe == ssh_path() && args.contains(&"'tar'".to_string()) {
            return ProcessResult::new(127, "", "tar: command not found");
        }
        ProcessResult::new(0, "", "")
    });
    let session = connected(&stub, &profile(), None);
    session.upload("/local/dir", "/home/test/dir", true, false).unwrap();
    session.download("/home/test/dir", "/local/dl/dir", true, false).unwrap();
    let scp: Vec<Vec<String>> = stub.calls().into_iter().filter(|c| c.executable == scp_path()).map(|c| c.arguments).collect();
    assert_eq!(scp.len(), 2);
    assert!(scp[0].ends_with(&strings(&["/local/dir", "tester@first.example:/home/test"])));
    assert!(scp[1].ends_with(&strings(&["tester@first.example:/home/test/dir", "/local/dl"])));
}

#[test]
fn exclusions_go_to_the_creating_tar_and_need_remote_tar() {
    let stub = scripted_server(&[], &[]);
    let session = connected(&stub, &profile(), None);
    let skip = strings(&["node_modules", ".git"]);
    session.upload_excluding("/local/app", "/srv/app", true, false, &skip).unwrap();
    session.download_excluding("/srv/app", "/local/app", true, false, &skip).unwrap();
    let calls = stub.calls();
    let local_tar: Vec<&Vec<String>> = calls.iter().filter(|c| c.executable == tar_path()).map(|c| &c.arguments).collect();
    assert_eq!(
        *local_tar[0],
        strings(&["-c", "--no-xattrs", "--exclude=node_modules", "--exclude=.git", "-f", "-", "-C", "/local", "./app"])
    );
    assert!(!local_tar[1].iter().any(|a| a.starts_with("--exclude")));
    let remote_create = calls
        .iter()
        .find(|c| c.executable == ssh_path() && c.arguments.contains(&"'-c'".to_string()))
        .unwrap();
    assert!(remote_create.arguments.ends_with(&strings(&[
        "'tar'", "'-c'", "'--exclude=node_modules'", "'--exclude=.git'", "'-f'", "'-'", "'-C'", "'/srv'", "'./app'"
    ])));

    let no_tar = Stub::new(|exe, args| {
        if exe == ssh_path() && args.contains(&"'tar'".to_string()) {
            return ProcessResult::new(127, "", "tar: command not found");
        }
        ProcessResult::new(0, "", "")
    });
    let session = connected(&no_tar, &profile(), None);
    let error = session.upload_excluding("/local/app", "/srv/app", true, false, &skip).unwrap_err();
    assert!(error.to_string().contains("Cannot skip excluded items"));
    assert!(!no_tar.calls().iter().any(|c| c.executable == scp_path()));
}

#[test]
fn find_quotes_every_argument_and_parses_full_paths() {
    let stub = Stub::new(|_, args| {
        if args.contains(&"'/bin/sh'".to_string()) {
            let lines = "-rw-r--r-- 1 0 0 1200 Nov 20 10:15 /var/log/nginx/access.log\n\
                         -rw-r--r-- 1 0 0 88 Nov 21 08:00 /var/log/nginx/it's error.log\n\
                         -rw-r--r-- 1 0 0 5 Nov 21 08:01 /var/log/nginx/third.log\n";
            return ProcessResult::new(0, lines, "");
        }
        ProcessResult::new(0, "/home/test\n", "")
    });
    let session = connected(&stub, &profile(), None);
    let mut query = FindQuery::new("/var/log/nginx");
    query.name_patterns = strings(&["*.log", "*.gz"]);
    query.exclude_names = strings(&["old; rm -rf ~"]);
    query.kind = FindKind::File;
    query.modified_within_minutes = Some(3 * 1440);
    query.max_depth = 2;
    let (entries, truncated) = session.find(&query, 2).unwrap();
    assert!(truncated);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].name, "/var/log/nginx/it's error.log");
    assert_eq!(entries[0].size, 1200);
    let call = stub.calls().into_iter().find(|c| c.arguments.contains(&"'/bin/sh'".to_string())).unwrap();
    let tail: Vec<&str> = call.arguments.iter().map(String::as_str).skip_while(|a| *a != "'sh'").collect();
    assert_eq!(
        tail,
        [
            "'sh'", "'/var/log/nginx'", "'-mindepth'", "'1'", "'-maxdepth'", "'2'", "'('", "'-name'",
            "'old; rm -rf ~'", "')'", "'-prune'", "'-o'", "'-type'", "'f'", "'('", "'-name'", "'*.log'", "'-o'",
            "'-name'", "'*.gz'", "')'", "'-mmin'", "'-4320'", "'-exec'", "'/bin/ls'", "'-ldn'", "'--'", "'{}'", "'+'"
        ]
    );
    assert!(call.arguments.iter().any(|a| a.contains("head -n 3")));
}

#[test]
fn size_filters_mean_files_and_the_shown_command_is_readable() {
    let mut query = FindQuery::new("/srv/my data");
    query.larger_than_bytes = Some(500 * 1024 * 1024);
    query.smaller_than_bytes = Some(2 << 30);
    query.name_patterns = strings(&["*.iso"]);
    query.modified_within_minutes = Some(2880);
    query.modified_older_than_minutes = Some(1440);
    query.max_depth = 12;
    assert_eq!(
        query.display_command(),
        "find '/srv/my data' -mindepth 1 -maxdepth 12 -type f '(' -name '*.iso' ')' -size +524288000c \
         -size -2147483648c -mmin -2880 -mmin +1440"
    );
    let expression = query.expression();
    assert_eq!(&expression[expression.len() - 6..], strings(&["-exec", "/bin/ls", "-ldn", "--", "{}", "+"]));
    query.kind = FindKind::Directory;
    assert!(query.display_command().contains("-type f"));
    query.larger_than_bytes = None;
    query.smaller_than_bytes = None;
    assert!(query.display_command().contains("-type d"));
}

#[test]
fn free_space_runs_df_with_the_folder_as_one_argument() {
    let stub = Stub::new(|_, args| {
        if args.contains(&"'df'".to_string()) {
            return ProcessResult::new(0, "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 10 5 5 50% /\n", "");
        }
        ProcessResult::new(0, "/home/test\n", "")
    });
    let session = connected(&stub, &profile(), None);
    let (free, _) = session.free_space("/srv/my data").unwrap();
    assert_eq!(free, Some(5 * 1024));
    let call = stub.calls().into_iter().find(|c| c.arguments.contains(&"'df'".to_string())).unwrap();
    assert_eq!(&call.arguments[call.arguments.len() - 4..], ["'df'", "'-Pk'", "'--'", "'/srv/my data'"]);
}

#[test]
fn reads_file_samples_with_positional_arguments() {
    let stub = Stub::new(|_, args| {
        if args.contains(&"'/bin/sh'".to_string()) {
            if args.contains(&"'/etc/missing'".to_string()) {
                return ProcessResult::new(2, "", "Not a regular file: /etc/missing\n");
            }
            return ProcessResult::new(0, "   1234\nline one\nline two\n", "");
        }
        ProcessResult::new(0, "/home/test\n", "")
    });
    let session = connected(&stub, &profile(), None);
    let (text, size) = session.read_sample("/var/log/it's.log", 4096, true).unwrap();
    assert_eq!((text.as_str(), size), ("line one\nline two\n", 1234));
    let call = stub.calls().into_iter().find(|c| c.arguments.contains(&"'/bin/sh'".to_string())).unwrap();
    let tail: Vec<&str> = call.arguments.iter().map(String::as_str).skip_while(|a| *a != "'sh'").collect();
    assert_eq!(tail, ["'sh'", "'/var/log/it'\\''s.log'", "'end'", "'4096'"]);
    let error = session.read_sample("/etc/missing", 10, false).unwrap_err();
    assert!(error.to_string().contains("Not a regular file"));
}

#[test]
fn folder_transfer_reports_tar_failure() {
    let stub = Stub::new(|exe, args| {
        if exe == ssh_path() && args.contains(&"'tar'".to_string()) {
            return ProcessResult::new(2, "", "tar: Cannot open: Permission denied");
        }
        ProcessResult::new(0, "", "")
    });
    let session = connected(&stub, &profile(), None);
    let error = session.upload("/local/dir", "/home/test/dir", true, false).unwrap_err();
    assert!(error.to_string().contains("Permission denied"));
}

#[test]
fn password_travels_only_through_askpass_environment() {
    let stub = Stub::new(|_, args| {
        if args.contains(&"'/bin/ls'".to_string()) {
            return ProcessResult::new(0, &listing("a"), "");
        }
        ProcessResult::new(0, "", "")
    });
    let secret = "s3cr'et pass";
    let session = connected(&stub, &password_profile(), Some(secret));
    session.list_directory("/home/test").unwrap();
    session.upload("/tmp/a.txt", "/home/test/a.txt", false, false).unwrap();
    session.disconnect();
    let calls = stub.calls();
    let authenticated: Vec<&Call> = calls.iter().filter(|c| !c.arguments.contains(&"-O".to_string())).collect();
    assert_eq!(authenticated.len(), 3);
    for call in &calls {
        assert!(!call.arguments.iter().any(|a| a.contains(secret)));
        assert!(call.arguments.contains(&"BatchMode=no".to_string()));
        assert!(!call.arguments.contains(&"-i".to_string()));
    }
    for call in authenticated {
        assert_eq!(call.env.get(PASSWORD_ENV_KEY).map(String::as_str), Some(secret));
        assert_eq!(call.env.get("SSH_ASKPASS_REQUIRE").map(String::as_str), Some("force"));
    }
}

#[test]
fn askpass_helper_prints_password_and_contains_no_secret() {
    let secret = "p@ss word $HOME `x`";
    let env = auth_environment(Some(secret)).unwrap();
    let helper = &env["SSH_ASKPASS"];
    let contents = fs::read_to_string(helper).unwrap();
    assert!(!contents.contains(secret));
    assert_eq!(fs::metadata(helper).unwrap().permissions().mode() & 0o777, 0o700);
    let output = std::process::Command::new(helper).env_clear().env(PASSWORD_ENV_KEY, secret).output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("{secret}\n"));
}

#[test]
fn key_sites_keep_batch_mode_and_ignore_password() {
    let stub = Stub::ok();
    let site = SiteProfile { identity_file: "/home/tester/.ssh/id_ed25519".into(), ..profile() };
    connected(&stub, &site, Some("unused"));
    let calls = stub.calls();
    assert!(calls.iter().all(|c| c.arguments.contains(&"BatchMode=yes".to_string()) && c.env.is_empty()));
    assert!(calls[0].arguments.contains(&"-i".to_string()));
}

#[test]
fn connection_prefers_aes_gcm_and_scp_pipelines_requests() {
    let stub = Stub::ok();
    let session = connected(&stub, &profile(), None);
    session.upload("/tmp/big.bin", "/srv/big.bin", false, false).unwrap();
    let calls = stub.calls();
    assert!(calls[0].arguments.contains(&"Ciphers=^aes128-gcm@openssh.com,aes256-gcm@openssh.com".to_string()));
    assert!(calls[0].arguments.iter().any(|a| a.starts_with("ControlPath=")));
    let scp = calls.iter().find(|c| c.executable == scp_path()).unwrap();
    assert!(scp.arguments.contains(&"nrequests=256".to_string()));
    assert!(scp.arguments.contains(&"buffer=261120".to_string()));
    assert!(scp.arguments.ends_with(&strings(&["/tmp/big.bin", "tester@first.example:/srv/big.bin"])));
}

#[test]
fn ipv6_hosts_are_bracketed_for_scp() {
    let stub = Stub::ok();
    let site = SiteProfile { host: "fe80::1".into(), ..profile() };
    let session = connected(&stub, &site, None);
    session.download("/srv/a", "/tmp/a", false, false).unwrap();
    let scp = stub.calls().into_iter().find(|c| c.executable == scp_path()).unwrap();
    assert!(scp.arguments.contains(&"tester@[fe80::1]:/srv/a".to_string()));
}

#[test]
fn empty_password_is_rejected_without_running_ssh() {
    let stub = Stub::ok();
    let session = stub.session();
    assert!(matches!(session.connect(&password_profile(), Some("")), Err(SshError::ConnectionFailed(_))));
    assert!(stub.calls().is_empty());
}

#[test]
fn remote_terminal_reuses_master_without_credentials() {
    let stub = Stub::ok();
    let session = stub.session();
    assert_eq!(session.interactive_shell_arguments("/tmp"), Err(SshError::NotConnected));
    session.connect(&password_profile(), Some("secret")).unwrap();
    let args = session.interactive_shell_arguments("/home/it's here").unwrap();
    assert!(args.contains(&"-t".to_string()));
    assert!(args.contains(&"ControlMaster=no".to_string()));
    assert!(args.iter().any(|a| a.starts_with("ControlPath=") && a.contains("stscp-")));
    assert!(!args.contains(&"BatchMode=yes".to_string()));
    assert!(!args.join(" ").contains("secret"));
    assert!(args.ends_with(&strings(&["tester@first.example", r#"cd '/home/it'\''s here'; exec "$SHELL" -l"#])));
}

#[test]
fn remote_preview_is_read_only_copy_and_refuses_folders() {
    let stub = Stub::new(|exe, args| {
        if args.contains(&"'/bin/sh'".to_string()) {
            let folder = args.last().map(String::as_str) == Some("'/srv/folder'");
            return ProcessResult::new(0, if folder { "d\n" } else { "f\n" }, "");
        }
        if exe == scp_path() {
            fs::write(args.last().unwrap(), "hello").unwrap();
        }
        ProcessResult::new(0, "", "")
    });
    let session = connected(&stub, &profile(), None);
    let copy = session.download_preview_copy("/srv/notes.txt").unwrap();
    assert_eq!(copy.file_name().unwrap(), "notes.txt");
    assert_eq!(fs::read_to_string(&copy).unwrap(), "hello");
    assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o400);
    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
    assert!(session.download_preview_copy("/srv/folder").is_err());
}

/// Against a real server account meant for testing:
/// `STSCP_LIVE_SSH=user@host:port:/path/to/key cargo test -- --ignored live_server`.
/// Works in a fresh folder under the remote home and removes it afterwards.
#[test]
#[ignore]
fn live_server_round_trip() {
    let spec = std::env::var("STSCP_LIVE_SSH").expect("STSCP_LIVE_SSH=user@host:port:identity");
    let mut parts = spec.splitn(3, ':');
    let (login, port, identity) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap_or(""));
    let (user, host) = login.split_once('@').unwrap();
    let site = SiteProfile {
        host: host.into(),
        username: user.into(),
        port: port.parse().unwrap(),
        identity_file: identity.into(),
        ..Default::default()
    };
    let session = SshSession::new();
    session.connect(&site, None).unwrap();
    let control = session.snapshot().unwrap().control_path;
    assert!(Path::new(&control).exists());

    let home = session.remote_home_directory().unwrap();
    let base = remote_path::join(&home, &format!("stscp-live-{}", new_id()));
    session.make_directory(&base).unwrap();
    let local = std::env::temp_dir().join(format!("stscp-live-{}", new_id()));
    fs::create_dir_all(local.join("-folder/nested")).unwrap();
    fs::write(local.join("it's a file.txt"), "hello world").unwrap();
    fs::write(local.join("-folder/nested/inner.txt"), "inner").unwrap();

    let remote_file = remote_path::join(&base, "it's a file.txt");
    session.upload(&local.join("it's a file.txt").to_string_lossy(), &remote_file, false, false).unwrap();
    assert_eq!(session.file_size(&remote_file), Some(11));
    session.upload(&local.join("-folder").to_string_lossy(), &remote_path::join(&base, "-folder"), true, true).unwrap();
    let names: Vec<String> = session.list_directory(&base).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.contains(&"it's a file.txt".to_string()) && names.contains(&"-folder".to_string()));
    assert_eq!(
        session.item_kinds(&[remote_path::join(&base, "-folder/nested/inner.txt"), remote_path::join(&base, "nope")])
            .unwrap(),
        [ItemKind::File, ItemKind::Missing]
    );

    let renamed = remote_path::join(&base, "renamed.txt");
    session.rename(&remote_file, &renamed).unwrap();
    assert!(session.rename(&renamed, &remote_path::join(&base, "-folder")).is_err());

    let back = local.join("back");
    fs::create_dir_all(&back).unwrap();
    session.download(&renamed, &back.join("renamed.txt").to_string_lossy(), false, false).unwrap();
    assert_eq!(fs::read_to_string(back.join("renamed.txt")).unwrap(), "hello world");
    session.download(&remote_path::join(&base, "-folder"), &back.join("-folder").to_string_lossy(), true, false).unwrap();
    assert_eq!(fs::read_to_string(back.join("-folder/nested/inner.txt")).unwrap(), "inner");

    let preview = session.download_preview_copy(&renamed).unwrap();
    assert_eq!(fs::read_to_string(&preview).unwrap(), "hello world");
    fs::remove_dir_all(preview.parent().unwrap()).unwrap();

    session.remove(&base, true).unwrap();
    assert_eq!(session.item_kinds(&[base]).unwrap(), [ItemKind::Missing]);
    session.disconnect();
    assert!(!session.is_connected());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!Path::new(&control).exists(), "control master should exit");
    fs::remove_dir_all(local).unwrap();
}

/// A "server" that runs the real commands on this computer: ssh commands go to `/bin/sh`, scp
/// becomes `cp`. Every executable started is noted in `log`.
pub fn copying_server(log: Arc<Mutex<Vec<String>>>) -> Arc<SshSession> {
    fn translate(executable: &str, arguments: &[String]) -> (String, Vec<String>) {
        let host = "tester@first.example";
        if executable == ssh_path() {
            if arguments.iter().any(|a| a == "-M") || arguments.iter().any(|a| a == "-O") {
                return ("/bin/true".into(), Vec::new());
            }
            let command = arguments.iter().position(|a| a == host).unwrap() + 1;
            return ("/bin/sh".into(), vec!["-c".into(), arguments[command..].join(" ")]);
        }
        if executable == scp_path() {
            let paths = arguments[arguments.len() - 2..].iter();
            let prefix = format!("{host}:");
            let mut cp = strings(&["-p", "--"]);
            cp.extend(paths.map(|p| p.strip_prefix(&prefix).unwrap_or(p).to_string()));
            return ("/bin/cp".into(), cp);
        }
        (executable.into(), arguments.to_vec())
    }
    let pipe_log = log.clone();
    let session = Arc::new(SshSession {
        run: Arc::new(move |executable, arguments, env| {
            log.lock().unwrap().push(executable.to_string());
            let (executable, arguments) = translate(executable, arguments);
            process::run(&executable, &arguments, env)
        }),
        run_pipeline: Arc::new(move |producer, producer_env, consumer, consumer_env| {
            pipe_log.lock().unwrap().push("pipeline".into());
            let stage = |s: &PipelineStage| {
                let (executable, arguments) = translate(&s.executable, &s.arguments);
                PipelineStage { executable, arguments }
            };
            process::run_pipeline_envs(&stage(producer), producer_env, &stage(consumer), consumer_env)
        }),
        scp_pipelining: true,
        verify_host_keys: false,
        state: Mutex::new(State::default()),
    });
    session.connect(&profile(), None).unwrap();
    session
}

#[test]
fn resume_appends_only_to_the_beginning_of_the_same_file() {
    let dir = std::env::temp_dir().join(format!("stscp resume'{}", new_id()));
    fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let content: Vec<u8> = (0..300_000u32).flat_map(|i| i.to_le_bytes()).collect();
    let source = path("-source file.bin");
    fs::write(&source, &content).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options().append(true).open(&source).unwrap().set_modified(time).unwrap();
    let session = copying_server(Arc::default());
    let part = path("part.bin");
    type Resume = fn(&SshSession, &str, &str) -> Result<Option<u64>>;
    let ways: [Resume; 2] = [|s, from, to| s.resume_upload(from, to), |s, from, to| s.resume_download(from, to)];
    for resume in ways {
        let _ = fs::remove_file(&part);
        assert_eq!(resume(&session, &source, &part).unwrap(), None, "nothing there yet");
        for size in [1, 70_001, content.len()] {
            fs::write(&part, &content[..size]).unwrap();
            assert_eq!(resume(&session, &source, &part).unwrap(), Some(size as u64));
            assert!(fs::read(&part).unwrap() == content, "completed from {size}");
            let metadata = fs::metadata(&part).unwrap();
            assert_eq!(metadata.modified().unwrap(), time);
            assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
        }
        // Another file, a changed beginning, a longer file and an empty one: left alone.
        let mut changed = content[..5000].to_vec();
        changed[10] ^= 1;
        for other in [b"other".to_vec(), changed, [&content[..], b"more"].concat(), Vec::new()] {
            fs::write(&part, &other).unwrap();
            assert_eq!(resume(&session, &source, &part).unwrap(), None);
            assert!(fs::read(&part).unwrap() == other);
        }
        fs::remove_file(&part).unwrap();
        fs::create_dir(&part).unwrap();
        assert!(resume(&session, &source, &part).is_err());
        fs::remove_dir(&part).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}
