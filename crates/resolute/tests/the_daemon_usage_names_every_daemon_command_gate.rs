mod common;

use std::process::{Command, Stdio};

fn said(args: &[&str]) -> String {
    let home = resolute::storage::scratch::root().join(format!("daemon-usage-{}-{}", std::process::id(), args.join("-")));
    let out = Command::new(common::BIN)
        .args(args)
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary runs");
    let _ = std::fs::remove_dir_all(&home);
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn the_usage_for_an_unknown_daemon_command_names_every_one_help_names() {
    let help = said(&["help", "daemon"]);
    let listed = help
        .lines()
        .find_map(|line| line.trim().strip_prefix("resolute daemon "))
        .expect("help daemon names its commands");
    let named: Vec<&str> = listed.split('|').map(str::trim).filter(|word| !word.is_empty()).collect();
    assert!(named.len() >= 4, "help daemon names too few commands to compare: {named:?}");
    let usage = said(&["daemon", "zzprobe"]);
    for command in &named {
        assert!(
            usage.contains(command),
            "`resolute daemon zzprobe` answers `{}`, which leaves out `{command}` that help names",
            usage.trim()
        );
    }
}
