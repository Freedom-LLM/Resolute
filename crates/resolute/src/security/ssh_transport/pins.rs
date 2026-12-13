use std::path::Path;

pub fn pinned_ssh_arguments(
    runtime: &Path,
    config: &Path,
    known: &Path,
    relay: Option<&Path>,
    alias: &str,
    user: &str,
    port: u16,
) -> Vec<String> {
    let proxy = format!("{} __connect", super::quote_transport_word(&runtime.to_string_lossy()));
    let capture = format!(
        "{} __ssh-host-key %{} %t %K",
        super::quote_transport_word(&runtime.to_string_lossy()),
        'I'
    );
    let options = [
        ("ProxyCommand", proxy),
        ("KnownHostsCommand", capture),
        ("StrictHostKeyChecking", "yes".into()),
        ("UserKnownHostsFile", super::quote_transport_word(&known.to_string_lossy())),
        ("GlobalKnownHostsFile", "none".into()),
        ("ControlMaster", "no".into()),
        ("ControlPath", "none".into()),
        ("ControlPersist", "no".into()),
        ("LocalCommand", "none".into()),
        ("PermitLocalCommand", "no".into()),
        (
            "IdentityAgent",
            relay
                .map(|path| super::quote_transport_word(&path.to_string_lossy()))
                .unwrap_or_else(|| "none".into()),
        ),
        ("IdentityFile", "none".into()),
        ("ForwardAgent", "no".into()),
        ("ForwardX11", "no".into()),
        ("ForwardX11Trusted", "no".into()),
        ("ClearAllForwardings", "yes".into()),
        ("Tunnel", "no".into()),
        ("BatchMode", "yes".into()),
        ("HostKeyAlias", alias.into()),
        ("PasswordAuthentication", "no".into()),
        ("KbdInteractiveAuthentication", "no".into()),
        ("IdentitiesOnly", "no".into()),
        ("UpdateHostKeys", "no".into()),
        ("CheckHostIP", "no".into()),
        ("CanonicalizeHostname", "no".into()),
        ("VerifyHostKeyDNS", "no".into()),
        ("HostKeyAlgorithms", "-*-cert-v01@openssh.com".into()),
        ("RequestTTY", "no".into()),
        ("ConnectTimeout", "10".into()),
        ("ConnectionAttempts", "1".into()),
        ("EscapeChar", "none".into()),
        ("RemoteCommand", "none".into()),
    ];
    let mut args = Vec::new();
    for (name, value) in options {
        args.extend(["-o".into(), format!("{name}={value}")]);
    }
    args.extend([
        "-F".into(),
        config.to_string_lossy().into_owned(),
        "-p".into(),
        port.to_string(),
        "-l".into(),
        user.into(),
        "-T".into(),
    ]);
    args
}
