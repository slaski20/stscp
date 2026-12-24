// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

//! Command-line options that open a window connected to a server (port of `LaunchSite.swift`),
//! used by other programs such as stcmd. There is deliberately no option for a password: it
//! would show up in `ps`.

use crate::site::{AuthMethod, SiteProfile};

pub const USAGE: &str = "\
Usage: stscp [--host=HOST [options]]

Without options stscp opens a new window. With --host it connects that window to the server;
a saved site with the same host, port, user and jump host is used with its own settings.

  --host=HOST        host name, address or a Host from ~/.ssh/config
  --port=PORT        port (default 22)
  --user=USER        user (default: the current user)
  --identity=FILE    private key file
  --jump=HOSTS       jump hosts (ProxyJump), comma-separated
  --path=FOLDER      remote folder to open
  --name=NAME        name shown for the connection
  --ask-password     sign in with a password; stscp asks for it
  --help             this text";

#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    Window,
    Help,
    Site(Box<LaunchSite>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSite {
    profile: SiteProfile,
    path: Option<String>,
}

/// `args` without the program name.
pub fn parse<S: AsRef<str>>(args: &[S]) -> Result<Launch, String> {
    if args.is_empty() {
        return Ok(Launch::Window);
    }
    let mut profile = SiteProfile { name: String::new(), ..Default::default() };
    let mut path = None;
    for arg in args {
        let arg = arg.as_ref();
        match arg {
            "--help" | "-h" => return Ok(Launch::Help),
            "--ask-password" => {
                profile.auth_method = AuthMethod::Password;
                continue;
            }
            _ => {}
        }
        let (name, value) = arg.split_once('=').ok_or_else(|| format!("Unknown option {arg}"))?;
        if value.is_empty() || value.chars().any(char::is_control) {
            return Err(format!("Invalid value of {name}"));
        }
        let value = value.to_string();
        match name {
            "--host" => profile.host = value,
            "--port" => profile.port = value.parse().map_err(|_| "Invalid value of --port".to_string())?,
            "--user" => profile.username = value,
            "--identity" => profile.identity_file = value,
            "--jump" => profile.proxy_jump = value,
            "--path" => path = Some(value),
            "--name" => profile.name = value,
            _ => return Err(format!("Unknown option {name}")),
        }
    }
    if profile.host.is_empty() {
        return Err("--host is required".into());
    }
    if profile.host.starts_with('-') || !profile.is_valid() {
        return Err("Invalid connection settings".into());
    }
    if profile.name.is_empty() {
        profile.name = profile.host.clone();
    }
    Ok(Launch::Site(Box::new(LaunchSite { profile, path })))
}

impl LaunchSite {
    /// The saved site for this server, so that its settings (AI policy, strict host key) apply,
    /// or a profile that is not saved.
    pub fn resolve(self, saved: &[SiteProfile]) -> SiteProfile {
        let wanted = self.profile;
        let mut profile = saved
            .iter()
            .find(|s| s.same_server(&wanted))
            .cloned()
            .unwrap_or(wanted);
        if let Some(path) = self.path {
            profile.remote_path = path;
            profile.reopen_folders = false;
        }
        profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::site::AiPolicy;

    fn site(args: &[&str]) -> LaunchSite {
        match parse(args) {
            Ok(Launch::Site(site)) => *site,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn launch_options_make_a_profile() {
        assert_eq!(parse::<&str>(&[]), Ok(Launch::Window));
        assert_eq!(parse(&["--help"]), Ok(Launch::Help));
        let profile = site(&[
            "--host=web1", "--port=2222", "--user=deploy", "--identity=/keys/my key", "--jump=admin@bastion",
            "--path=/srv/a=b", "--name=Sklep Łódź",
        ])
        .resolve(&[]);
        assert_eq!(profile.subtitle(), "deploy@web1:2222");
        assert_eq!(profile.identity_file, "/keys/my key");
        assert_eq!(profile.jump(), Some("admin@bastion"));
        assert_eq!(profile.remote_path, "/srv/a=b");
        assert_eq!(profile.name, "Sklep Łódź");
        assert_eq!(profile.auth_method, AuthMethod::Key);
        let profile = site(&["--host=web1", "--ask-password"]).resolve(&[]);
        assert_eq!((profile.name.as_str(), profile.auth_method), ("web1", AuthMethod::Password));
    }

    #[test]
    fn launch_rejects_bad_options() {
        for args in [
            &["--user=me"][..],
            &["--host="],
            &["--host=-oProxyCommand=x"],
            &["--host=a b"],
            &["--host=h", "--user=-x"],
            &["--host=h", "--jump=-x"],
            &["--host=h", "--port=0"],
            &["--host=h", "--port=ssh"],
            &["--host=h", "--path=/a\nb"],
            &["--host=h", "--password=secret"],
            &["--host"],
            &["file.txt"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn launch_uses_the_saved_site_of_the_same_server() {
        let saved = SiteProfile {
            name: "Saved".into(),
            host: "web1".into(),
            username: "me".into(),
            ai_policy: AiPolicy::Off,
            strict_host_key: true,
            remote_path: "/var".into(),
            ..Default::default()
        };
        let all = [saved.clone()];
        assert_eq!(site(&["--host=WEB1", "--user=me", "--name=x"]).resolve(&all), saved);
        let at = site(&["--host=web1", "--user=me", "--path=/srv"]).resolve(&all);
        assert_eq!((at.id, at.ai_policy, at.remote_path.as_str()), (saved.id.clone(), AiPolicy::Off, "/srv"));
        // The same address through another jump host is another server.
        for other in ["--jump=bastion", "--port=2222"] {
            assert_ne!(site(&["--host=web1", "--user=me", other]).resolve(&all).id, saved.id);
        }
    }
}
