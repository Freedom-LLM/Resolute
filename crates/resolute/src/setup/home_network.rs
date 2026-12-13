use std::io;
use std::path::Path;

use super::firewall::Firewall;
use super::prompt::Prompt;
use crate::daemon::home_address::Found;
use crate::storage::Layout;

pub const ASKED: &str = "Open the dashboard to your home network?";

pub struct Seen<'a> {
    pub remote_without_display: bool,
    pub cloud: Option<Cloud>,
    pub found: Result<Found, String>,
    pub port: u16,
    pub scheme: &'a str,
    pub firewall: &'a dyn Fn(u16) -> Firewall,
}

pub fn remote_without_display(variable: &dyn Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| variable(name).is_some_and(|value| !value.trim().is_empty());
    (set("SSH_CONNECTION") || set("SSH_TTY")) && !set("DISPLAY") && !set("WAYLAND_DISPLAY")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cloud {
    pub provider: &'static str,
    pub seen_in: String,
}

const CLOUD_INIT_NAMES: &[(&str, &str)] = &[
    ("aws", "Amazon Web Services"),
    ("ec2", "Amazon Web Services"),
    ("gce", "Google Cloud"),
    ("azure", "Microsoft Azure"),
    ("oracle", "Oracle Cloud"),
    ("openstack", "OpenStack"),
    ("digitalocean", "DigitalOcean"),
    ("hetzner", "Hetzner"),
    ("linode", "Akamai (Linode)"),
    ("akamai", "Akamai (Linode)"),
    ("vultr", "Vultr"),
    ("scaleway", "Scaleway"),
    ("ibmcloud", "IBM Cloud"),
    ("aliyun", "Alibaba Cloud"),
    ("alibaba", "Alibaba Cloud"),
    ("tencent", "Tencent Cloud"),
    ("exoscale", "Exoscale"),
    ("upcloud", "UpCloud"),
    ("outscale", "Outscale"),
];

const DMI_FILES: &[&str] = &["sys_vendor", "product_name", "board_vendor", "chassis_asset_tag"];

const DMI_NAMES: &[(&str, &str)] = &[
    ("Amazon EC2", "Amazon Web Services"),
    ("Google Compute Engine", "Google Cloud"),
    ("OpenStack Nova", "OpenStack"),
    ("DigitalOcean", "DigitalOcean"),
    ("Hetzner", "Hetzner"),
    ("Linode", "Akamai (Linode)"),
    ("Vultr", "Vultr"),
    ("Scaleway", "Scaleway"),
    ("Alibaba Cloud", "Alibaba Cloud"),
];

const DMI_ASSET_TAGS: &[(&str, &str)] = &[("OracleCloud.com", "Oracle Cloud"), ("7783-7084-3265-9085", "Microsoft Azure")];

fn a_cloud_init_name(said: &str) -> Option<&'static str> {
    let said = said.trim().to_ascii_lowercase();
    CLOUD_INIT_NAMES.iter().find(|(name, _)| *name == said).map(|(_, provider)| *provider)
}

fn read_small(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(file).ok()?.take(1 << 20).read_to_string(&mut text).ok()?;
    Some(text)
}

pub fn public_cloud_under(root: &Path) -> Option<Cloud> {
    let instance_data = root.join("run/cloud-init/instance-data.json");
    if let Some(v1) = read_small(&instance_data)
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|data| data.get("v1").cloned())
    {
        for key in ["platform", "cloud_name"] {
            if let Some(provider) = v1.get(key).and_then(serde_json::Value::as_str).and_then(a_cloud_init_name) {
                return Some(Cloud { provider, seen_in: format!("cloud-init ({})", instance_data.display()) });
            }
        }
    }
    let cloud_id = root.join("run/cloud-init/cloud-id");
    if let Some(provider) = read_small(&cloud_id).as_deref().and_then(a_cloud_init_name) {
        return Some(Cloud { provider, seen_in: format!("cloud-init ({})", cloud_id.display()) });
    }
    for file in DMI_FILES {
        let path = root.join("sys/class/dmi/id").join(file);
        let Some(said) = read_small(&path) else { continue };
        let said = said.trim();
        let named = DMI_ASSET_TAGS
            .iter()
            .find(|(tag, _)| said.eq_ignore_ascii_case(tag))
            .or_else(|| DMI_NAMES.iter().find(|(name, _)| said.to_ascii_lowercase().contains(&name.to_ascii_lowercase())));
        if let Some((_, provider)) = named {
            let shown = said.chars().filter(|c| !c.is_control()).collect::<String>();
            return Some(Cloud { provider, seen_in: format!("the firmware ({} reads \"{shown}\")", path.display()) });
        }
    }
    None
}

fn the_configuration(layout: &Layout) -> Option<crate::config::Config> {
    crate::config::load_for_the_daemon(layout.root()).ok()
}

pub fn home_network_is_answered(layout: &Layout) -> bool {
    the_configuration(layout).is_some_and(|config| config.written_in_a_layer("dashboard.bind").is_some())
}

fn the_port(layout: &Layout) -> u16 {
    the_configuration(layout)
        .and_then(|config| config.get("dashboard.port").and_then(|entry| entry.node.as_integer()))
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .unwrap_or(crate::daemon::dashboard::PREFERRED_PORT)
}

pub const UNANSWERED: &str = "Dashboard: not chosen; this machine only. Set: resolute setup dashboard";

pub const LINK_ON_THIS_MACHINE: &str = "Link: resolute dashboard (prints the launch link that opens the dashboard on this machine, where you select your user password)";

pub fn ask_about_the_home_network(p: &mut dyn Prompt, layout: &Layout) -> io::Result<Option<bool>> {
    let variable = |name: &str| std::env::var(name).ok();
    let (scheme, _) = crate::daemon::dashboard::dashboard_scheme_and_fingerprint(layout);
    let seen = Seen {
        remote_without_display: remote_without_display(&variable),
        cloud: public_cloud_under(Path::new("/")),
        found: crate::daemon::home_address::detect_here(),
        port: the_port(layout),
        scheme,
        firewall: &super::firewall::here,
    };
    ask_where(p, layout, &seen)
}

fn the_scheme_sentence(scheme: &str) -> &'static str {
    if scheme == "https" {
        "Certificate: self-signed; verify its fingerprint with `resolute dashboard`."
    } else {
        "Plain HTTP: traffic on the home network is clear text."
    }
}

pub fn ask_where(p: &mut dyn Prompt, layout: &Layout, seen: &Seen<'_>) -> io::Result<Option<bool>> {
    p.say("");
    match &seen.found {
        Ok(found) => p.say(&format!("Home network address: {} ({})", found.address, found.interface)),
        Err(why) => p.say(&format!(
            "Home network address: not found ({why}). If opened, the dashboard stays on this machine until one is found. Check: resolute doctor"
        )),
    }
    if let Some(cloud) = &seen.cloud {
        p.say(&format!(
            "Cloud server: {} ({}). Its network is shared with other customers; default is no.",
            cloud.provider, cloud.seen_in
        ));
    }
    let accepted = match p.confirm(ASKED, seen.remote_without_display && seen.cloud.is_none()) {
        Ok(accepted) => accepted,
        Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => {
            p.say(UNANSWERED);
            p.say(LINK_ON_THIS_MACHINE);
            return Ok(None);
        }
        Err(why) => return Err(why),
    };
    let written = if accepted { crate::daemon::dashboard::HOME } else { crate::daemon::dashboard::LOOPBACK };
    crate::config::edit::set(&layout.config(), "dashboard.bind", crate::config::edit::Setting::Str(written.to_string()))
        .map_err(|why| io::Error::other(why.to_string()))?;
    if !accepted {
        p.say("Dashboard: this machine only. Change: resolute setup dashboard. Over ssh: manual, \"The web dashboard\".");
        p.say(LINK_ON_THIS_MACHINE);
        return Ok(Some(false));
    }
    let port = seen.port;
    match &seen.found {
        Ok(found) => p.say(&format!(
            "Dashboard: {}://{}/ (home network) and http://{}/ (this machine). {}",
            seen.scheme,
            crate::daemon::dashboard::authority_with_port(&found.address.to_string(), port),
            crate::daemon::dashboard::authority_with_port(crate::daemon::dashboard::LOOPBACK, port),
            the_scheme_sentence(seen.scheme)
        )),
        Err(_) => p.say(&format!(
            "Dashboard: dashboard.bind = \"home\" written. {}",
            the_scheme_sentence(seen.scheme)
        )),
    }
    p.say(&super::firewall::firewall_sentence(&(seen.firewall)(port), port));
    p.say("Apply: resolute daemon restart");
    p.say("Link: resolute dashboard");
    Ok(Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_layout(tag: &str) -> (Layout, std::path::PathBuf) {
        let root = crate::storage::scratch::root().join(format!("setup-home-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (Layout::at(root.clone()), root)
    }

    fn found() -> Result<Found, String> {
        Ok(Found { interface: "eth0".to_string(), address: "192.168.1.20".parse().unwrap() })
    }

    fn closed(port: u16) -> Firewall {
        Firewall::Drops { by: "ufw", opens: format!("sudo ufw allow {port}/tcp") }
    }

    fn seen(remote: bool, scheme: &'static str) -> Seen<'static> {
        Seen { remote_without_display: remote, cloud: None, found: found(), port: 1776, scheme, firewall: &closed }
    }

    fn bind_written(layout: &Layout) -> Option<String> {
        crate::config::load_for_the_daemon(layout.root())
            .ok()?
            .written_in_a_layer("dashboard.bind")?
            .node
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn a_session_over_ssh_with_no_display_defaults_to_the_home_network_and_a_desktop_does_not() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string());
        assert!(remote_without_display(&env(&[("SSH_CONNECTION", "192.168.1.5 5 192.168.1.20 22")])));
        assert!(remote_without_display(&env(&[("SSH_TTY", "/dev/pts/0")])));
        assert!(!remote_without_display(&env(&[("SSH_CONNECTION", "1 2 3 4"), ("DISPLAY", ":0")])), "a forwarded display read as headless");
        assert!(!remote_without_display(&env(&[("SSH_TTY", "/dev/pts/0"), ("WAYLAND_DISPLAY", "wayland-0")])));
        assert!(!remote_without_display(&env(&[("DISPLAY", ":0")])), "a desktop read as remote");
        assert!(!remote_without_display(&env(&[])));

        let (layout, root) = a_layout("enter-remote");
        let mut p = super::super::prompt::Scripted::new(&[""]);
        let answered = ask_where(&mut p, &layout, &seen(true, "https")).unwrap();
        let written = bind_written(&layout);
        let said = p.output();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(answered, Some(true), "Enter over ssh did not open it: {said}");
        assert_eq!(written.as_deref(), Some("home"));
        assert!(said.contains(ASKED) && said.contains("192.168.1.20 (eth0)"), "{said}");
        assert!(said.contains("https://192.168.1.20:1776/") && said.contains("self-signed") && said.contains("fingerprint"), "the owner is not told what the browser will say: {said}");
        assert!(said.contains("`sudo ufw allow 1776/tcp`") && said.contains("does not change the firewall"), "a closed firewall was not named with its command: {said}");
        assert!(said.contains("resolute daemon restart"), "{said}");

        let (layout, root) = a_layout("enter-desk");
        let mut p = super::super::prompt::Scripted::new(&[""]);
        let answered = ask_where(&mut p, &layout, &seen(false, "https")).unwrap();
        let written = bind_written(&layout);
        let said = p.output();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(answered, Some(false), "Enter on a desktop opened it: {said}");
        assert_eq!(written.as_deref(), Some("127.0.0.1"));
        assert!(!said.contains("ufw"), "a declined question ran the firewall check: {said}");
    }

    #[test]
    fn a_dashboard_kept_on_this_machine_names_the_command_that_prints_its_launch_link() {
        for answers in [&["n"] as &[&str], &[]] {
            let (layout, root) = a_layout(&format!("link-{}", answers.len()));
            let mut p = super::super::prompt::Scripted::new(answers);
            let answered = ask_where(&mut p, &layout, &seen(false, "https")).unwrap();
            let said = p.output();
            std::fs::remove_dir_all(&root).unwrap();
            assert_ne!(answered, Some(true), "the control failed: the dashboard was opened to the home network: {said}");
            assert!(said.contains("Link: resolute dashboard"), "the dashboard stays on this machine and setup never says where its launch link comes from: {said}");
        }
    }

    #[test]
    fn a_plain_http_dashboard_is_not_described_as_https_and_no_address_is_said_with_why() {
        let (layout, root) = a_layout("plain");
        let mut p = super::super::prompt::Scripted::new(&["y"]);
        let unfound = Seen { remote_without_display: false, cloud: None, found: Err("this machine has no IPv4 default route".to_string()), port: 1776, scheme: "http", firewall: &closed };
        let answered = ask_where(&mut p, &layout, &unfound).unwrap();
        let written = bind_written(&layout);
        let said = p.output();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(answered, Some(true));
        assert_eq!(written.as_deref(), Some("home"));
        assert!(said.contains("no IPv4 default route") && said.contains("resolute doctor"), "{said}");
        assert!(said.contains("clear text") && !said.contains("certificate"), "{said}");
    }

    #[test]
    fn a_setup_nobody_answers_writes_nothing_and_an_answer_is_remembered() {
        let (layout, root) = a_layout("eof");
        assert!(!home_network_is_answered(&layout));
        let mut p = super::super::prompt::Scripted::new(&[]);
        let answered = ask_where(&mut p, &layout, &seen(true, "https")).unwrap();
        let unanswered = home_network_is_answered(&layout);
        let mut q = super::super::prompt::Scripted::new(&["n"]);
        ask_where(&mut q, &layout, &seen(true, "https")).unwrap();
        let declined = home_network_is_answered(&layout);
        let said = p.output();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(answered, None);
        assert!(!unanswered, "a question nobody answered was recorded as answered");
        assert!(said.contains("not chosen"), "{said}");
        assert!(declined, "a declined question is asked again at every setup");
    }

    fn a_machine(tag: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let root = crate::storage::scratch::root().join(format!("setup-cloud-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn asked_over_ssh(tag: &str, machine: &std::path::Path) -> (Option<bool>, Option<String>, String) {
        let (layout, root) = a_layout(tag);
        let mut p = super::super::prompt::Scripted::new(&[""]);
        let mut over_ssh = seen(true, "https");
        over_ssh.cloud = public_cloud_under(machine);
        let answered = ask_where(&mut p, &layout, &over_ssh).unwrap();
        let written = bind_written(&layout);
        let said = p.output();
        std::fs::remove_dir_all(&root).unwrap();
        (answered, written, said)
    }

    #[test]
    fn a_firmware_string_is_shown_without_the_terminal_controls_it_carries() {
        let machine = a_machine("dmi-controls", &[("sys/class/dmi/id/sys_vendor", "\u{1b}]0;owned\u{7}Amazon EC2\u{1b}[2J\n")]);
        let seen = public_cloud_under(&machine);
        let _ = std::fs::remove_dir_all(&machine);
        let seen = seen.expect("the control failed: a firmware string naming Amazon EC2 was not read as a cloud");
        assert!(seen.seen_in.contains("Amazon EC2"), "the control failed: the firmware string is not shown: {}", seen.seen_in);
        assert!(!seen.seen_in.chars().any(|c| c.is_control()), "a firmware string reaches the setup prompt with its terminal controls: {:?}", seen.seen_in);
    }

    #[test]
    fn a_machine_that_names_a_public_cloud_defaults_to_no_and_a_home_machine_still_defaults_to_yes() {
        let ec2 = a_machine("ec2", &[
            ("run/cloud-init/instance-data.json", r#"{"v1": {"cloud_name": "aws", "platform": "ec2", "region": "us-east-1"}}"#),
            ("run/cloud-init/cloud-id", "aws\n"),
            ("sys/class/dmi/id/sys_vendor", "Amazon EC2\n"),
            ("sys/class/dmi/id/product_name", "t3.small\n"),
        ]);
        let ec2_by_dmi = a_machine("ec2-dmi", &[("sys/class/dmi/id/sys_vendor", "Amazon EC2\n")]);
        let azure = a_machine("azure", &[
            ("sys/class/dmi/id/sys_vendor", "Microsoft Corporation\n"),
            ("sys/class/dmi/id/chassis_asset_tag", "7783-7084-3265-9085\n"),
        ]);
        let oracle = a_machine("oracle", &[("sys/class/dmi/id/chassis_asset_tag", "OracleCloud.com\n")]);
        let gce = a_machine("gce", &[("run/cloud-init/cloud-id", "gce\n")]);
        let hetzner = a_machine("hetzner", &[("run/cloud-init/instance-data.json", r#"{"v1": {"platform": "hetzner", "cloud_name": "hetzner"}}"#)]);
        let bare_metal = a_machine("bare", &[
            ("run/cloud-init/instance-data.json", r#"{"v1": {"cloud_name": "unknown", "platform": "none"}}"#),
            ("run/cloud-init/cloud-id", "none\n"),
            ("var/lib/cloud/instance/datasource", "DataSourceNone: None\n"),
            ("sys/class/dmi/id/sys_vendor", "Beelink\n"),
            ("sys/class/dmi/id/board_vendor", "AZW\n"),
            ("sys/class/dmi/id/product_name", "SER5\n"),
            ("sys/class/dmi/id/chassis_asset_tag", "Default string\n"),
        ]);
        let home_vm = a_machine("qemu", &[
            ("run/cloud-init/instance-data.json", r#"{"v1": {"cloud_name": "nocloud", "platform": "nocloud"}}"#),
            ("run/cloud-init/cloud-id", "nocloud\n"),
            ("sys/class/dmi/id/sys_vendor", "QEMU\n"),
            ("sys/class/dmi/id/product_name", "Standard PC (Q35 + ICH9, 2009)\n"),
        ]);
        let plain_vendors = a_machine("plain-vendors", &[
            ("sys/class/dmi/id/sys_vendor", "Microsoft Corporation\n"),
            ("sys/class/dmi/id/board_vendor", "Oracle Corporation\n"),
            ("sys/class/dmi/id/product_name", "VirtualBox\n"),
            ("run/cloud-init/cloud-id", "configdrive\n"),
        ]);

        let (answered, written, said) = asked_over_ssh("cloud-ec2", &ec2);
        assert_eq!(answered, Some(false), "Enter on an EC2 instance opened the dashboard to its network: {said}");
        assert_eq!(written.as_deref(), Some("127.0.0.1"));
        assert!(said.contains("Amazon Web Services"), "the prompt does not name the provider it saw: {said}");
        let yes_still = {
            let (layout, root) = a_layout("cloud-yes");
            let mut p = super::super::prompt::Scripted::new(&["y"]);
            let mut over_ssh = seen(true, "https");
            over_ssh.cloud = public_cloud_under(&ec2);
            let answered = ask_where(&mut p, &layout, &over_ssh).unwrap();
            let written = bind_written(&layout);
            std::fs::remove_dir_all(&root).unwrap();
            (answered, written)
        };
        assert_eq!(yes_still, (Some(true), Some("home".to_string())), "yes is not available on a cloud machine");

        for (machine, provider) in [(&ec2_by_dmi, "Amazon Web Services"), (&azure, "Microsoft Azure"), (&oracle, "Oracle Cloud"), (&gce, "Google Cloud"), (&hetzner, "Hetzner")] {
            assert_eq!(public_cloud_under(machine).map(|cloud| cloud.provider), Some(provider), "{} was not read as {provider}", machine.display());
        }

        for (tag, machine) in [("bare", &bare_metal), ("qemu", &home_vm), ("plain", &plain_vendors)] {
            assert_eq!(public_cloud_under(machine), None, "{} was read as a cloud", machine.display());
            let (answered, written, said) = asked_over_ssh(&format!("home-{tag}"), machine);
            assert_eq!(answered, Some(true), "Enter over ssh on a home machine ({tag}) did not open it: {said}");
            assert_eq!(written.as_deref(), Some("home"));
            assert!(!said.contains("cloud"), "a home machine ({tag}) was described as a cloud: {said}");
        }
        assert_eq!(public_cloud_under(&crate::storage::scratch::root().join("setup-cloud-absent-root")), None);

        for machine in [ec2, ec2_by_dmi, azure, oracle, gce, hetzner, bare_metal, home_vm, plain_vendors] {
            std::fs::remove_dir_all(machine).unwrap();
        }
    }
}
