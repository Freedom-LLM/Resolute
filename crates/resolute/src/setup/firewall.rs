use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub ok: bool,
    pub said: String,
}

pub struct Host<'a> {
    pub run: &'a dyn Fn(&str, &[&str]) -> Option<Ran>,
    pub read: &'a dyn Fn(&str) -> Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Firewall {
    NoneActive,
    Allows(&'static str),
    Drops { by: &'static str, opens: String },
    CannotTell { by: &'static str, why: String, opens: String },
}

pub const UFW_CONFIG: &str = "/etc/ufw/ufw.conf";

fn ufw_opens(port: u16) -> String {
    format!("sudo ufw allow {port}/tcp")
}

fn firewalld_opens(port: u16) -> String {
    format!("sudo firewall-cmd --permanent --add-port={port}/tcp && sudo firewall-cmd --reload")
}

fn names_the_port(line: &str, port: u16) -> bool {
    let wanted = port.to_string();
    line.split(|c: char| !c.is_ascii_digit()).any(|word| word == wanted)
}

fn ufw(host: &Host<'_>, port: u16) -> Option<Firewall> {
    let enabled = (host.read)(UFW_CONFIG)?
        .lines()
        .map(str::trim)
        .any(|line| line.eq_ignore_ascii_case("ENABLED=yes"));
    if !enabled {
        return None;
    }
    match (host.run)("ufw", &["status"]) {
        Some(ran) if ran.ok && ran.said.contains("Status: inactive") => None,
        Some(ran) if ran.ok && ran.said.contains("Status: active") => {
            let allowed = ran.said.lines().any(|line| {
                let mut words = line.split_whitespace();
                let first = words.next().unwrap_or_default();
                (first == port.to_string() || first == format!("{port}/tcp")) && line.contains("ALLOW")
            });
            Some(if allowed { Firewall::Allows("ufw") } else { Firewall::Drops { by: "ufw", opens: ufw_opens(port) } })
        }
        _ => Some(Firewall::CannotTell {
            by: "ufw",
            why: format!("{UFW_CONFIG} says ufw is enabled, and `ufw status` lists its rules only to root"),
            opens: ufw_opens(port),
        }),
    }
}

fn firewalld(host: &Host<'_>, port: u16) -> Option<Firewall> {
    let state = (host.run)("firewall-cmd", &["--state"])?;
    if !state.said.trim().starts_with("running") {
        return None;
    }
    let query = format!("--query-port={port}/tcp");
    Some(match (host.run)("firewall-cmd", &[query.as_str()]) {
        Some(ran) if ran.said.trim() == "yes" => Firewall::Allows("firewalld"),
        Some(ran) if ran.said.trim() == "no" => Firewall::Drops { by: "firewalld", opens: firewalld_opens(port) },
        _ => Firewall::CannotTell {
            by: "firewalld",
            why: "firewalld is running and would not say whether its default zone opens the port".to_string(),
            opens: firewalld_opens(port),
        },
    })
}

fn input_chains_that_drop(ruleset: &str) -> Vec<(String, String, String)> {
    let mut table: Option<(String, String)> = None;
    let mut chain: Option<String> = None;
    let mut found = Vec::new();
    for line in ruleset.lines().map(str::trim) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["table", family, name, "{"] => {
                table = Some((family.to_string(), name.to_string()));
                chain = None;
            }
            ["chain", name, "{"] => chain = Some(name.to_string()),
            _ if line.contains("hook input") && line.contains("policy drop") => {
                if let (Some((family, name)), Some(held)) = (&table, &chain) {
                    found.push((family.clone(), name.clone(), held.clone()));
                }
            }
            _ => {}
        }
    }
    found
}

fn nftables(host: &Host<'_>, port: u16) -> Firewall {
    let fallback_opens = format!("sudo nft insert rule inet filter input tcp dport {port} accept");
    match (host.run)("nft", &["list", "ruleset"]) {
        Some(ran) if ran.ok => {
            let dropping = input_chains_that_drop(&ran.said);
            let Some((family, table, chain)) = dropping.first() else {
                return Firewall::NoneActive;
            };
            let accepted = ran
                .said
                .lines()
                .any(|line| line.contains("dport") && line.contains("accept") && names_the_port(line, port));
            if accepted {
                Firewall::Allows("nftables")
            } else {
                Firewall::Drops { by: "nftables", opens: format!("sudo nft insert rule {family} {table} {chain} tcp dport {port} accept") }
            }
        }
        _ => match (host.run)("systemctl", &["is-active", "nftables.service"]) {
            Some(ran) if ran.said.trim() == "active" => Firewall::CannotTell {
                by: "nftables",
                why: "the nftables service is active, and `nft list ruleset` lists its rules only to root".to_string(),
                opens: fallback_opens,
            },
            _ => Firewall::NoneActive,
        },
    }
}

pub fn judge_the_firewall(host: &Host<'_>, port: u16) -> Firewall {
    if let Some(found) = ufw(host, port) {
        return found;
    }
    if let Some(found) = firewalld(host, port) {
        return found;
    }
    nftables(host, port)
}

pub fn firewall_sentence(firewall: &Firewall, port: u16) -> String {
    match firewall {
        Firewall::NoneActive => format!("Firewall: no active ufw, firewalld or nftables rule drops port {port}."),
        Firewall::Allows(by) => format!("Firewall: {by} allows port {port}."),
        Firewall::Drops { by, opens } => format!(
            "Firewall: {by} drops port {port}; other devices cannot reach the dashboard. Open it: `{opens}` (setup does not change the firewall)."
        ),
        Firewall::CannotTell { by, why, opens } => format!(
            "Firewall: whether {by} allows port {port} could not be told ({why}). If other devices cannot reach the dashboard: `{opens}` (setup does not change the firewall)."
        ),
    }
}

const PLACES: &[&str] = &["", "/usr/sbin/", "/sbin/", "/usr/bin/"];

fn run_bounded(program: &str, args: &[&str]) -> Option<Ran> {
    for place in PLACES {
        let spawned = Command::new(format!("{place}{program}"))
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let mut out = child.stdout.take()?;
        let mut err = child.stderr.take()?;
        let reading = std::thread::spawn(move || {
            let mut said = String::new();
            let _ = (&mut out).take(MOST_SAID).read_to_string(&mut said);
            let mut more = String::new();
            let _ = (&mut err).take(MOST_SAID).read_to_string(&mut more);
            said + &more
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let said = reading.join().unwrap_or_default();
        return Some(Ran { ok: status.is_some_and(|status| status.success()), said });
    }
    None
}

const MOST_SAID: u64 = 1 << 20;

fn read_here(path: &str) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MOST_SAID).read_to_string(&mut text).ok()?;
    Some(text)
}

pub fn here(port: u16) -> Firewall {
    judge_the_firewall(&Host { run: &run_bounded, read: &read_here }, port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_of<'a>(run: &'a dyn Fn(&str, &[&str]) -> Option<Ran>, read: &'a dyn Fn(&str) -> Option<String>) -> Host<'a> {
        Host { run, read }
    }

    fn ran(ok: bool, said: &str) -> Option<Ran> {
        Some(Ran { ok, said: said.to_string() })
    }

    #[test]
    fn an_active_ufw_without_the_port_drops_it_and_names_the_command_and_one_with_it_allows() {
        let enabled = |path: &str| (path == UFW_CONFIG).then(|| "ENABLED=yes\nLOGLEVEL=low\n".to_string());
        let closed = |program: &str, _: &[&str]| if program == "ufw" { ran(true, "Status: active\n\nTo Action From\n22/tcp ALLOW Anywhere\n") } else { None };
        let found = judge_the_firewall(&host_of(&closed, &enabled), 1776);
        assert_eq!(found, Firewall::Drops { by: "ufw", opens: "sudo ufw allow 1776/tcp".to_string() });
        assert!(firewall_sentence(&found, 1776).contains("`sudo ufw allow 1776/tcp`"), "{}", firewall_sentence(&found, 1776));
        let open = |program: &str, _: &[&str]| if program == "ufw" { ran(true, "Status: active\n\n1776/tcp ALLOW 192.168.1.0/24\n") } else { None };
        assert_eq!(judge_the_firewall(&host_of(&open, &enabled), 1776), Firewall::Allows("ufw"));
        let other = |program: &str, _: &[&str]| if program == "ufw" { ran(true, "Status: active\n\n17760/tcp ALLOW Anywhere\n") } else { None };
        assert!(matches!(judge_the_firewall(&host_of(&other, &enabled), 1776), Firewall::Drops { .. }), "a neighboring port was read as this one");
    }

    #[test]
    fn a_ufw_that_lists_its_rules_only_to_root_cannot_be_told_and_says_so() {
        let enabled = |path: &str| (path == UFW_CONFIG).then(|| "ENABLED=yes\n".to_string());
        let refused = |program: &str, _: &[&str]| if program == "ufw" { ran(false, "ERROR: You need to be root to run this script") } else { None };
        let found = judge_the_firewall(&host_of(&refused, &enabled), 1776);
        assert!(matches!(&found, Firewall::CannotTell { by: "ufw", opens, .. } if opens == "sudo ufw allow 1776/tcp"), "{found:?}");
        assert!(firewall_sentence(&found, 1776).contains("could not be told"), "{}", firewall_sentence(&found, 1776));
        let disabled = |path: &str| (path == UFW_CONFIG).then(|| "ENABLED=no\n".to_string());
        assert_eq!(judge_the_firewall(&host_of(&refused, &disabled), 1776), Firewall::NoneActive, "a disabled ufw was read as a firewall");
    }

    #[test]
    fn firewalld_is_asked_about_the_port_in_its_default_zone() {
        let nothing = |_: &str| None;
        let closed = |program: &str, args: &[&str]| match (program, args) {
            ("firewall-cmd", ["--state"]) => ran(true, "running\n"),
            ("firewall-cmd", [query]) if *query == "--query-port=1776/tcp" => ran(false, "no\n"),
            _ => None,
        };
        let found = judge_the_firewall(&host_of(&closed, &nothing), 1776);
        assert!(matches!(&found, Firewall::Drops { by: "firewalld", opens } if opens.contains("--add-port=1776/tcp") && opens.contains("--reload")), "{found:?}");
        let open = |program: &str, args: &[&str]| match (program, args) {
            ("firewall-cmd", ["--state"]) => ran(true, "running\n"),
            ("firewall-cmd", _) => ran(true, "yes\n"),
            _ => None,
        };
        assert_eq!(judge_the_firewall(&host_of(&open, &nothing), 1776), Firewall::Allows("firewalld"));
        let stopped = |program: &str, _: &[&str]| if program == "firewall-cmd" { ran(false, "not running\n") } else { None };
        assert_eq!(judge_the_firewall(&host_of(&stopped, &nothing), 1776), Firewall::NoneActive);
    }

    #[test]
    fn an_nftables_input_chain_that_drops_by_policy_names_its_own_table_and_chain() {
        let nothing = |_: &str| None;
        let ruleset = "table inet filter {\n\tchain input {\n\t\ttype filter hook input priority filter; policy drop;\n\t\ttcp dport 22 accept\n\t}\n}\n";
        let closed = move |program: &str, _: &[&str]| if program == "nft" { ran(true, ruleset) } else { None };
        assert_eq!(
            judge_the_firewall(&host_of(&closed, &nothing), 1776),
            Firewall::Drops { by: "nftables", opens: "sudo nft insert rule inet filter input tcp dport 1776 accept".to_string() }
        );
        let allowing = "table ip guard {\n\tchain inbound {\n\t\ttype filter hook input priority 0; policy drop;\n\t\ttcp dport { 22, 1776 } accept\n\t}\n}\n";
        let open = move |program: &str, _: &[&str]| if program == "nft" { ran(true, allowing) } else { None };
        assert_eq!(judge_the_firewall(&host_of(&open, &nothing), 1776), Firewall::Allows("nftables"));
        let accepting = "table inet filter {\n\tchain input {\n\t\ttype filter hook input priority filter; policy accept;\n\t}\n}\n";
        let lax = move |program: &str, _: &[&str]| if program == "nft" { ran(true, accepting) } else { None };
        assert_eq!(judge_the_firewall(&host_of(&lax, &nothing), 1776), Firewall::NoneActive);
    }

    #[test]
    fn an_unreadable_nftables_is_told_apart_by_whether_its_service_is_active() {
        let nothing = |_: &str| None;
        let active = |program: &str, _: &[&str]| match program {
            "nft" => ran(false, "Operation not permitted"),
            "systemctl" => ran(true, "active\n"),
            _ => None,
        };
        assert!(matches!(judge_the_firewall(&host_of(&active, &nothing), 1776), Firewall::CannotTell { by: "nftables", .. }));
        let inactive = |program: &str, _: &[&str]| match program {
            "nft" => ran(false, "Operation not permitted"),
            "systemctl" => ran(false, "inactive\n"),
            _ => None,
        };
        assert_eq!(judge_the_firewall(&host_of(&inactive, &nothing), 1776), Firewall::NoneActive);
    }
}
