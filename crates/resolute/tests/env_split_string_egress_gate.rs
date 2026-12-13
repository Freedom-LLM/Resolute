use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

fn split_spellings(body: &str) -> Vec<String> {
    [format!("env -S '{body}'"), format!("env -S'{body}'"), format!("env --split-string '{body}'"), format!("env --split-string='{body}'"), format!("env -iS '{body}'"), format!("env -iS'{body}'")].into()
}

#[test]
fn split_string_spellings_preserve_proxy_and_url_roles() {
    let policy = Allowlist::parse(&["example.com:443".into()]).unwrap();
    let mut wrong = Vec::new();
    for (body, expected) in [
        ("curl -x evil.co.uk:8080 https://example.com/", Some(BashRefusal::Host("evil.co.uk:8080".into()))),
        ("curl --proxy evil.co.uk:8080 https://example.com/", Some(BashRefusal::Host("evil.co.uk:8080".into()))),
        ("curl https://evil.example/", Some(BashRefusal::Host("evil.example:443".into()))),
        ("curl https://example.com/", None),
    ] {
        for command in split_spellings(body) {
            let found = check_bash_in(&command, &Redactor::new(), &policy, None);
            eprintln!("split roles {command:?}: {found:?}");
            if found != expected { wrong.push(format!("{command}: {found:?}, expected {expected:?}")); }
        }
    }
    assert!(wrong.is_empty(), "split command option roles diverged: {wrong:#?}");
}

#[test]
fn split_string_keeps_unreadable_and_unconfigured_policies() {
    let mut wrong = Vec::new();
    for command in split_spellings("curl -x evil.co.uk:8080 https://example.com/") {
        for (policy, expected) in [
            (Allowlist::from_unreadable_configuration(), Some(BashRefusal::UnreadableConfiguration)),
            (Allowlist::from_handover("unconfigured").unwrap(), None),
        ] {
            let found = check_bash_in(&command, &Redactor::new(), &policy, None);
            eprintln!("split policy {command:?}: {found:?}");
            if found != expected { wrong.push(format!("{command}: {found:?}, expected {expected:?}")); }
        }
    }
    assert!(wrong.is_empty(), "split command policy changed: {wrong:#?}");
}

#[test]
fn actual_remote_shell_options_keep_their_transport_roles() {
    let policy = Allowlist::parse(&["example.com:22".into(), "example.com:443".into()]).unwrap();
    let mut wrong = Vec::new();
    for (command, expected) in [
        ("curl -e 'nc other.example 443' https://example.com/", None),
        ("rsync -e 'ssh -i key' local example.com:path", None),
        ("rsync --rsh='ssh -i key' local example.com:path", None),
        ("scp -S /usr/bin/ssh local example.com:path", None),
        ("sftp -S /usr/bin/ssh example.com", None),
        ("env -i scp -S /usr/bin/ssh local example.com:path", None),
        ("nice -n 5 sftp -S /usr/bin/ssh example.com", None),
        ("ssh example.com 'curl https://other.example/'", Some(BashRefusal::Host("other.example:443".into()))),
    ] {
        let found = check_bash_in(command, &Redactor::new(), &policy, None);
        eprintln!("remote transport control {command:?}: {found:?}");
        if found != expected { wrong.push(format!("{command}: {found:?}, expected {expected:?}")); }
    }
    assert!(wrong.is_empty(), "remote transport role changed: {wrong:#?}");
}
