use std::net::SocketAddr;

#[derive(Clone, Debug)]
pub struct Target {
    pub approved_argv: Vec<String>,
    pub approved_git_url: Option<String>,
    pub alias: String,
    pub host: String,
    pub peer: SocketAddr,
    pub user: Option<String>,
    pub host_key_alias: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub flags: Vec<String>,
    pub remote: Vec<String>,
}

fn ssh_action_refusal(detail: &str) -> String {
    format!(
        "The SSH transport refuses {detail}. The operator can approve a fresh plain SSH call naming its destination and full remote command or path."
    )
}

fn option(value: &str) -> bool {
    let value = value.trim();
    let (name, value) = value
        .split_once('=')
        .or_else(|| value.split_once(char::is_whitespace))
        .unwrap_or((value, ""));
    let value = value.trim();
    [
        ("ForwardX11", "no"),
        ("PermitLocalCommand", "no"),
        ("ClearAllForwardings", "yes"),
        ("RemoteCommand", "none"),
        ("RequestTTY", "no"),
        ("ControlMaster", "no"),
        ("ForwardAgent", "no"),
        ("SendEnv", "GIT_PROTOCOL"),
    ]
    .iter()
    .any(|(key, expected)| name.eq_ignore_ascii_case(key) && value.eq_ignore_ascii_case(expected))
}

pub fn checked_ssh_arguments(args: &[String], target: &Target, user: &str) -> Result<Checked, String> {
    if args.len() > 256
        || args.iter().map(String::len).sum::<usize>() > 16384
        || args.iter().any(|arg| arg.contains('\0'))
    {
        return Err(ssh_action_refusal("an oversized or invalid argument vector"));
    }
    let mut flags = Vec::new();
    let mut at = 0;
    let mut port_seen = false;
    let mut user_seen = false;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            at += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        let flag = arg.as_bytes().get(1).copied().unwrap_or_default();
        if matches!(flag, b'p' | b'l' | b'o') {
            let value = if arg.len() == 2 {
                at += 1;
                args.get(at)
                    .ok_or_else(|| ssh_action_refusal("an option without its value"))?
                    .as_str()
            } else {
                &arg[2..]
            };
            match flag {
                b'p' => {
                    if port_seen || value.parse::<u16>() != Ok(target.peer.port()) {
                        return Err(ssh_action_refusal("a port different from the approved destination"));
                    }
                    port_seen = true;
                }
                b'l' => {
                    if user_seen || value != user {
                        return Err(ssh_action_refusal("a user different from the approved remote user"));
                    }
                    user_seen = true;
                }
                b'o' => {
                    if let Some(port) = value
                        .strip_prefix("Port ")
                        .or_else(|| value.strip_prefix("Port="))
                    {
                        if port_seen || port.parse::<u16>() != Ok(target.peer.port()) {
                            return Err(ssh_action_refusal(
                                "a generated transport port different from the approved destination",
                            ));
                        }
                        port_seen = true;
                    } else if !option(value) {
                        return Err(ssh_action_refusal("a launcher option override"));
                    }
                }
                _ => unreachable!(),
            }
        } else if matches!(
            arg.as_str(),
            "-q" | "-v" | "-vv" | "-vvv" | "-T" | "-n" | "-s" | "-x" | "-a" | "-C" | "-N"
        ) {
            flags.push(arg.clone());
        } else if matches!(arg.as_str(), "-4" | "-6") {
            if (arg == "-4") != target.peer.is_ipv4() {
                return Err(ssh_action_refusal(
                    "an address family different from the approved address",
                ));
            }
        } else {
            return Err(ssh_action_refusal(
                "an unsupported option, alternate transport, forwarding or private key file",
            ));
        }
        at += 1;
    }
    let destination = args
        .get(at)
        .ok_or_else(|| ssh_action_refusal("a missing destination"))?;
    let (supplied_user, host) = destination
        .rsplit_once('@')
        .map_or((None, destination.as_str()), |(user, host)| {
            (Some(user), host)
        });
    if supplied_user.is_some_and(|supplied| supplied != user) {
        return Err(ssh_action_refusal("a user different from the approved remote user"));
    }
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let canonical = crate::security::private_egress::canonical_host(host);
    if ![
        target.alias.clone(),
        target.host.clone(),
        target.peer.ip().to_string(),
    ]
    .iter()
    .any(|name| crate::security::private_egress::canonical_host(name) == canonical)
    {
        return Err(format!(
            "The SSH call did not approve the second destination {}:{}. The operator can approve that host and port in a fresh call.",
            if host.contains(':') {
                format!("[{host}]")
            } else {
                host.to_string()
            },
            target.peer.port()
        ));
    }
    let remote = args[at + 1..].to_vec();
    if flags.iter().any(|flag| flag == "-s") && remote != ["sftp"] {
        return Err(ssh_action_refusal("an unsupported SSH subsystem"));
    }
    Ok(Checked { flags, remote })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> Target {
        Target {
            approved_argv: Vec::new(),
            approved_git_url: None,
            alias: "build-host".into(),
            host: "machine.internal".into(),
            peer: "192.168.2.50:2222".parse().unwrap(),
            user: Some("ops".into()),
            host_key_alias: None,
        }
    }
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }
    #[test]
    fn generated_file_and_git_transports_keep_the_approved_destination() {
        for values in [
            vec![
                "-x",
                "-oPermitLocalCommand=no",
                "-oClearAllForwardings=yes",
                "-oRemoteCommand=none",
                "-oRequestTTY=no",
                "-oControlMaster=no",
                "-oForwardAgent=no",
                "-p",
                "2222",
                "-l",
                "ops",
                "-s",
                "--",
                "build-host",
                "sftp",
            ],
            vec![
                "-oForwardX11 no",
                "-oPermitLocalCommand no",
                "-oClearAllForwardings yes",
                "-oControlMaster no",
                "-oForwardAgent no",
                "-oPort 2222",
                "-l",
                "ops",
                "-s",
                "--",
                "build-host",
                "sftp",
            ],
            vec![
                "-p",
                "2222",
                "-l",
                "ops",
                "build-host",
                "rsync",
                "--server",
                "-logDtpre.iLsfxCIvu",
                ".",
                "dest",
            ],
            vec![
                "-o",
                "SendEnv=GIT_PROTOCOL",
                "-p",
                "2222",
                "ops@build-host",
                "git-upload-pack '/repo'",
            ],
        ] {
            assert!(
                checked_ssh_arguments(&args(&values), &target(), "ops").is_ok(),
                "{values:?}"
            );
        }
        let command = checked_ssh_arguments(
            &args(&["-p2222", "-lops", "build-host", "printf", "two words"]),
            &target(),
            "ops",
        )
        .unwrap();
        assert_eq!(command.remote, ["printf", "two words"]);
    }
    #[test]
    fn a_no_command_connection_uses_only_the_approved_destination() {
        let checked = checked_ssh_arguments(&args(&["-N", "build-host"]), &target(), "ops").unwrap();
        assert_eq!(checked.flags, ["-N"]);
        assert!(checked.remote.is_empty());
        assert!(super::checked_ssh_arguments(&args(&["-N", "-p22", "build-host"]), &target(), "ops").is_err());
    }

    #[test]
    fn alternate_targets_users_transports_and_launcher_overrides_are_refused() {
        for values in [
            vec!["elsewhere.internal", "uptime"],
            vec!["other@build-host", "uptime"],
            vec!["-p22", "build-host"],
            vec!["-lother", "build-host"],
            vec!["-oProxyCommand=nc elsewhere.internal 22", "build-host"],
            vec!["-oStrictHostKeyChecking=no", "build-host"],
            vec!["-oIdentityAgent=/tmp/other", "build-host"],
            vec!["-oUserKnownHostsFile=/tmp/other", "build-host"],
            vec!["-oControlPath=/tmp/other", "build-host"],
            vec!["-oLocalCommand=true", "build-host"],
            vec!["-i", "/tmp/key", "build-host"],
            vec!["-F", "/tmp/config", "build-host"],
            vec!["-S", "/tmp/control", "build-host"],
            vec!["-J", "other", "build-host"],
            vec!["-L", "80:other:80", "build-host"],
            vec!["-R", "80:other:80", "build-host"],
            vec!["-D", "1080", "build-host"],
            vec!["-W", "other:22", "build-host"],
            vec!["-A", "build-host"],
            vec!["-Y", "build-host"],
            vec!["-f", "build-host"],
            vec!["-s", "build-host", "unexpected"],
            vec!["-6", "build-host"],
        ] {
            assert!(
                checked_ssh_arguments(&args(&values), &target(), "ops").is_err(),
                "{values:?}"
            );
        }
        let why = checked_ssh_arguments(&args(&["elsewhere.internal", "uptime"]), &target(), "ops").unwrap_err();
        assert!(why.contains("elsewhere.internal:2222") && why.contains("operator"));
    }
}

pub fn frozen(args: &[String], target: &Target, user: &str) -> Result<Checked, String> {
    let supplied = checked_ssh_arguments(args, target, user)?;
    match target.approved_argv.first().map(String::as_str) {
        Some("ssh") => {
            let approved = checked_ssh_arguments(&target.approved_argv[1..], target, user)?;
            if supplied != approved {
                return Err(ssh_action_refusal(
                    "a remote action different from the operator-approved SSH command",
                ));
            }
        }
        _ => {
            return Err(ssh_action_refusal(
                "a client whose frozen transport action is unavailable",
            ));
        }
    }
    Ok(supplied)
}

#[cfg(test)]
mod frozen_action_tests {
    use super::*;
    fn target() -> Target {
        Target {
            approved_git_url: None,
            approved_argv: vec![
                "ssh".into(),
                "-p2222".into(),
                "ops@build-host".into(),
                "printf approved".into(),
            ],
            alias: "build-host".into(),
            host: "machine.internal".into(),
            peer: "192.168.2.50:2222".parse().unwrap(),
            user: Some("ops".into()),
            host_key_alias: None,
        }
    }
    #[test]
    fn an_authenticated_destination_never_authorizes_a_different_remote_command() {
        let target = target();
        assert!(frozen(&target.approved_argv[1..], &target, "ops").is_ok());
        for args in [
            vec!["ops@build-host", "printf unapproved"],
            vec!["-s", "build-host", "sftp"],
            vec!["build-host", "printf approved", "extra"],
            vec!["-C", "build-host", "printf approved"],
        ] {
            assert!(
                frozen(
                    &args.into_iter().map(String::from).collect::<Vec<_>>(),
                    &target,
                    "ops"
                )
                .is_err()
            );
        }
    }
}
