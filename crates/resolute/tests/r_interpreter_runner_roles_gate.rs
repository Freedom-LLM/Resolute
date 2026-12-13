use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

#[test]
fn r_runtime_switches_preserve_fixed_files_and_opaque_inline_bodies() {
    let configured = Allowlist::parse(&["example.com:443".into()]).unwrap();
    let unreadable = Allowlist::from_unreadable_configuration();
    for (command, opaque) in [
        ("xargs -n1 R -v scripts/local.R", false),
        ("xargs -n1 Rscript -v scripts/local.R", false),
        ("parallel /usr/bin/Rscript -v scripts/local.R ::: x", false),
        ("xargs -n1 R -e 'print(1)'", true),
        ("xargs -n1 Rscript -e 'print(1)'", true),
        (r#"xargs -n1 R -e "$CODE""#, true),
        (r#"xargs -n1 Rscript -e "$CODE""#, true),
        ("xargs -n1 Rscript --vanilla scripts/local.R", true),
        ("xargs -ISLOT Rscript -v SLOT", true),
    ] {
        for (label, policy, expected) in [
            ("configured", &configured, if opaque { Some(BashRefusal::Unreadable) } else { None }),
            ("unreadable", &unreadable, if opaque { Some(BashRefusal::UnreadableConfiguration) } else { None }),
        ] {
            let actual = check_bash_in(command, &Redactor::new(), policy, None);
            eprintln!("{label} {command:?}: {actual:?}");
            assert_eq!(actual, expected, "{label} {command:?}");
        }
    }
}
