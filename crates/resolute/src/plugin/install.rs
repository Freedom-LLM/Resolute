use crate::storage::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confinement {
    Confined,
    Unconfined,
}

impl Confinement {
    pub fn as_str(self) -> &'static str {
        match self {
            Confinement::Confined => "confined",
            Confinement::Unconfined => "unconfined",
        }
    }

    pub fn parse(raw: &str) -> Option<Confinement> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "confined" => Some(Confinement::Confined),
            "unconfined" => Some(Confinement::Unconfined),
            _ => None,
        }
    }
}

pub fn confinement_key(plugin: &str) -> String {
    format!("plugins.confinement.{plugin}")
}

pub fn confinement_of(cfg: Option<&crate::config::Config>, plugin: &str) -> Confinement {
    cfg.and_then(|c| c.get(&confinement_key(plugin)))
        .and_then(|e| e.node.as_str().map(str::to_string))
        .and_then(|raw| Confinement::parse(&raw))
        .unwrap_or(Confinement::Confined)
}

pub fn enabled_key(plugin: &str) -> String {
    format!("plugins.enabled.{plugin}")
}

pub fn enabled_of(cfg: Option<&crate::config::Config>, plugin: &str) -> bool {
    cfg.and_then(|c| c.get(&enabled_key(plugin)))
        .and_then(|e| e.node.as_bool())
        .unwrap_or(true)
}

pub fn confinement_available() -> bool {
    crate::sandbox::spawn::Sandbox::available()
}

pub const CONFINEMENT_UNAVAILABLE_HERE: &str = "Nothing was installed: confinement is not \
     available on this machine, so Resolute cannot enforce this plugin's declared permissions \
     here. `resolute doctor` names what is missing. Restore user-namespace support and retry, \
     or explicitly choose an unconfined install with `--unconfined`, which gives the plugin full \
     machine access.";

pub fn confinement_unavailable_reason() -> Option<String> {
    crate::sandbox::spawn::unavailable_reason().map(|why| {
        format!(
            "Confined installation is unavailable on this machine: {why}. Resolute \
             cannot enforce a plugin's declared permissions here, so a plugin \
             installed on this host runs with full access whatever it declares. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."
        )
    })
}

pub fn install_choices(available: bool) -> Vec<String> {
    let confined = if available {
        "Install confined  - runs only with the permissions it declared".to_string()
    } else {
        "Install confined  - UNAVAILABLE on this machine (see above)".to_string()
    };
    vec![
        confined,
        "Install unconfined  - full access to your machine".to_string(),
        "Cancel".to_string(),
    ]
}

#[derive(Clone, Debug)]
pub struct Discovered {
    pub dir: std::path::PathBuf,
    pub outcome: Result<super::manifest::Manifest, String>,
    pub confinement: Confinement,
    pub enabled: bool,
}

impl Discovered {
    pub fn name(&self) -> String {
        match &self.outcome {
            Ok(manifest) => manifest.name.clone(),
            Err(_) => self
                .dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
        }
    }
}

pub fn discover_or_refuse(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    daemon_version: &str,
) -> Result<Vec<Discovered>, String> {
    let mut found = Vec::new();
    let pins = super::lock::read_each_entry(&super::lock::path_under(layout.root()));
    let unlisted = |err: std::io::Error| {
        format!(
            "The plugins directory {} cannot be read, so which plugins are installed is not \
             known: {err}",
            layout.plugins().display()
        )
    };
    let listing = match std::fs::read_dir(layout.plugins()) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(err) => return Err(unlisted(err)),
    };
    for entry in listing {
        let dir = entry.map_err(unlisted)?.path();
        if !dir.is_dir() {
            continue;
        }
        let name = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name.starts_with('.') {
            continue;
        }
        let again = format!(
            "Install it again from a package you trust, or remove it with `resolute plugins remove {name}`."
        );
        let outcome = match std::fs::read_to_string(dir.join(crate::contribution::FILE)) {
            Ok(text) => super::manifest::load(&name, &text, daemon_version)
                .map(|loaded| loaded.manifest)
                .map_err(|e| format!("{e} {again}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
                "`{name}` has no {}, so it is not a plugin this daemon can load. {again}",
                crate::contribution::FILE
            )),
            Err(e) => Err(format!(
                "The {} of `{name}` could not be read ({}), so it was not loaded. {again}",
                crate::contribution::FILE,
                e.kind()
            )),
        };
        let outcome = outcome.and_then(|manifest| {
            if let Ok(header) = crate::contribution::Header::find(&dir, crate::contribution::Kind::Plugin) {
                header.loadable()?;
            }
            let (pins, faults) = pins.as_ref().map_err(|unreadable| {
                format!(
                    "{unreadable}, so `{name}` was not checked against the record made when it \
                     was installed and was not loaded. Restore {} from a backup, or install \
                     the plugin again.",
                    super::lock::path_under(layout.root()).display()
                )
            })?;
            if let Some((_, why)) = faults.iter().find(|(faulted, _)| *faulted == name) {
                return Err(format!(
                    "The record of `{name}` in {} is damaged ({why}), so `{name}` was not checked \
                     against what was installed and was not loaded. The other plugins are checked \
                     against their own records. Restore {} from a backup, or delete `{name}`'s \
                     [[plugin]] entry from it and install the plugin again.",
                    super::lock::path_under(layout.root()).display(),
                    super::lock::path_under(layout.root()).display()
                ));
            }
            let recorded: Vec<&super::lock::Pin> = pins.iter().filter(|pin| pin.name == name).collect();
            if recorded.is_empty() {
                return Ok(manifest);
            }
            if manifest.name != name {
                return Err(format!(
                    "`{name}` was installed as `{name}`, and its manifest now names it `{}`. A \
                     plugin is held to the record made when it was installed, not to what its \
                     own files say it is. Install it again from a package you trust, or remove \
                     it with `resolute plugins remove {name}`.",
                    manifest.name
                ));
            }
            let Some(pin) = recorded.iter().find(|pin| pin.version == manifest.version) else {
                let installed: Vec<&str> = recorded.iter().map(|pin| pin.version.as_str()).collect();
                return Err(format!(
                    "`{name}` says it is version {}, and the version installed as `{name}` is {}. A \
                     plugin is held to the record made when it was installed, not to what its own \
                     files say it is. Install it again from a package you trust, or remove it \
                     with `resolute plugins remove {name}`.",
                    manifest.version,
                    installed.join(", ")
                ));
            };
            if pin.files.is_empty() {
                return Err(format!(
                    "`{}` version {} was recorded with no digest for any of its files, so what it \
                     runs cannot be checked against what was installed, and it was not loaded. \
                     Remove it with `resolute plugins remove {}` and install it again from a \
                     package you trust.",
                    manifest.name, manifest.version, manifest.name
                ));
            }
            match super::lock::a_link_placed_after_the_install(&dir) {
                Some(super::lock::Placed::Link(link)) => {
                    return Err(format!(
                        "`{}` was not loaded: `{link}` was linked in the plugin's folder after it was installed (a runtime environment or state file can do that). {}",
                        manifest.name, runtime_file_remedy(&manifest.name)
                    ));
                }
                Some(super::lock::Placed::RuntimeNode { path, kind }) => {
                    return Err(format!("`{}` was not loaded: `{path}` is a {kind} in the plugin's code folder. A plugin keeps runtime files in `.private-root`. The operator or plugin author must move runtime sockets, FIFOs and other non-regular nodes there before starting it again.", manifest.name));
                }
                Some(super::lock::Placed::Unlisted(unlisted)) => {
                    return Err(format!(
                        "`{}` cannot be checked against the version {} that was installed: \
                         `{unlisted}` cannot be listed, so a link placed there afterwards cannot be \
                         ruled out and it was not loaded. Make the directory readable, or install \
                         it again with `resolute plugins remove {}` first.",
                        manifest.name, manifest.version, manifest.name
                    ));
                }
                None => {}
            }
            let pin = super::lock::record_files_found_at_upgrade(
                layout, &dir, pin, confinement_of(cfg, &name) == Confinement::Unconfined,
                cfg.map(crate::storage::perms::Policy::configured_in).unwrap_or_default(),
            )?;
            let files: Vec<super::lock::FilePin> = pin.files.iter().chain(pin.found_at_upgrade.iter().flatten()).cloned().collect();
            match super::lock::what_is_not_as_installed(&dir, &files) {
                Some(super::lock::NotAsInstalled::Unreadable(changed)) => Err(format!(
                    "`{}` was not loaded: {changed} could not be checked. The operator must make its files readable or install it again.", manifest.name,
                )),
                Some(super::lock::NotAsInstalled::File(changed)) => {
                    let action = if !files.iter().any(|file| file.path == changed) {
                        "was written into the plugin's folder after it was installed (a runtime cache, environment or state file)"
                    } else if !dir.join(&changed).exists() {
                        "is missing from the plugin's folder after it was installed"
                    } else {
                        "was changed in the plugin's folder after it was installed (a runtime cache, environment or state file can do that)"
                    };
                    Err(format!("`{}` was not loaded: `{changed}` {action}. {}", manifest.name, runtime_file_remedy(&manifest.name)))
                }
                None => Ok(manifest),
            }
        });
        let confinement = confinement_of(cfg, &name);
        let enabled = enabled_of(cfg, &name);
        found.push(Discovered {
            dir,
            outcome,
            confinement,
            enabled,
        });
    }
    found.sort_by_key(|p| p.name());
    Ok(found)
}

fn runtime_file_remedy(name: &str) -> String {
    format!("The plugin's author can keep such files in `.private-root`, or install it confined so its folder is read-only. Install it again to use it now, or remove it with `resolute plugins remove {name}`.")
}

pub fn status_line(plugin: &Discovered) -> String {
    let name = plugin.name();
    match &plugin.outcome {
        Ok(manifest) => format!(
            "  {name:<24} {:<12} {}",
            plugin.confinement.as_str(),
            permissions_line(
                &manifest.permissions,
                crate::sandbox::spawn::FsEnforcement::predicted(
                    plugin.confinement == Confinement::Confined,
                    manifest.permissions.filesystem,
                    confinement_available(),
                )
            )
        ),
        Err(why) => format!("  {name:<24} NOT LOADED - {why}"),
    }
}

pub fn status_line_with_state(plugin: &Discovered) -> String {
    match plugin.enabled {
        true => status_line(plugin),
        false => format!("{}  [disabled]", status_line(plugin)),
    }
}

pub const NETWORK_NOT_ENFORCED_HERE: &str =
    "(not started by default: this host cannot provide an enforced network namespace; run `resolute doctor` and `resolute setup`, or explicitly set rebel.overrides.server_without_network_enforcement = allow in the user's config.toml to start unconfined)";

pub fn permissions_line(
    permissions: &super::manifest::Permissions,
    filesystem: crate::sandbox::spawn::FsEnforcement,
) -> String {
    use super::manifest::NetAccess;

    let confined = filesystem.plugin_is_confined();
    let mut parts = vec![
        format!(
            "fs={} {}",
            permissions.filesystem.as_str(),
            filesystem.label()
        ),
        format!(
            "net={} {}",
            permissions.network.as_str(),
            match (confined, permissions.network) {
                (false, _) if filesystem == crate::sandbox::spawn::FsEnforcement::NetworkOverrideUnconfined => "(not enforced: operator override starts this server unconfined)",
                (false, _) => "(declared, plugin installed unconfined)",
                (true, NetAccess::None) => "(enforced)",
                (true, NetAccess::Full) => match crate::security::bridge::posture_for(true) {
                    crate::security::bridge::Posture::Enforced => "(session egress allowlist enforced at the bridge)",
                    crate::security::bridge::Posture::UnavailableOnThisHost => NETWORK_NOT_ENFORCED_HERE,
                    _ => "(the egress bridge could not be set up; plugin will not start)",
                },
                (true, NetAccess::Configured) => match crate::security::bridge::posture_for(true) {
                    crate::security::bridge::Posture::Enforced => "(domains and session allowlist enforced at the bridge)",
                    crate::security::bridge::Posture::UnavailableOnThisHost => NETWORK_NOT_ENFORCED_HERE,
                    _ => "(the egress bridge could not be set up; plugin will not start)",
                },
            }
        ),
    ];
    if !permissions.network_domains.is_empty() {
        parts.push(permissions.network_domains.join(","));
    }
    parts.push(if permissions.exec_subprocess {
        "subprocesses=yes".to_string()
    } else {
        match confined {
            true => "subprocesses=no (enforced)",
            false if filesystem == crate::sandbox::spawn::FsEnforcement::NetworkOverrideUnconfined => "subprocesses=no (declared only; operator override starts this server unconfined)",
            false => "subprocesses=no (declared, plugin installed unconfined)",
        }.to_string()
    });
    parts.join("  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_plugin_network_status_names_the_refusal_and_users_override() {
        assert!(NETWORK_NOT_ENFORCED_HERE.contains("not started"));
        assert!(NETWORK_NOT_ENFORCED_HERE.contains("rebel.overrides.server_without_network_enforcement = allow"));
        assert!(NETWORK_NOT_ENFORCED_HERE.contains("user's config.toml"));
        assert!(NETWORK_NOT_ENFORCED_HERE.contains("resolute setup"));
    }


    #[test]
    fn a_missing_or_unreadable_setting_means_confined() {
        assert_eq!(confinement_of(None, "anything"), Confinement::Confined);
        assert_eq!(Confinement::parse("unconfned"), None);
    }

    fn config(body: &str) -> crate::config::Config {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-pluginenabled-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("user")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        std::fs::write(dir.join("user/config.toml"), body).unwrap();
        crate::config::load(&crate::config::load::Paths {
            system_dir: dir.join("system"),
            user_dir: dir.join("user"),
            project_dir: dir.join("project"),
        })
        .expect("test config")
    }

    #[test]
    fn an_installed_plugin_with_no_setting_loads() {
        assert!(enabled_of(None, "anything"));
        assert!(enabled_of(
            Some(&config("[model]\nid = \"x/y\"\n")),
            "ledger"
        ));
    }

    #[test]
    fn the_operators_disable_is_read_back() {
        let cfg = config("[plugins.enabled]\nledger = false\nother = true\n");
        assert!(!enabled_of(Some(&cfg), "ledger"));
        assert!(enabled_of(Some(&cfg), "other"));
        assert!(enabled_of(Some(&cfg), "never-mentioned"));
    }

    #[test]
    fn a_listing_says_when_a_plugin_is_switched_off() {
        let broken = Discovered {
            dir: std::path::PathBuf::from("/tmp/ledger"),
            outcome: Err("no manifest".into()),
            confinement: Confinement::Confined,
            enabled: false,
        };
        assert!(status_line_with_state(&broken).contains("[disabled]"));
        let on = Discovered {
            enabled: true,
            ..broken.clone()
        };
        assert!(!status_line_with_state(&on).contains("disabled"));
    }

    #[test]
    fn both_states_round_trip() {
        for state in [Confinement::Confined, Confinement::Unconfined] {
            assert_eq!(Confinement::parse(state.as_str()), Some(state));
        }
    }

    #[test]
    fn the_permissions_line_labels_what_resolute_enforces_and_not_what_the_plugin_claims() {
        use super::super::manifest::{FsAccess, NetAccess, Permissions};
        use crate::sandbox::spawn::FsEnforcement;

        let quiet = Permissions {
            filesystem: FsAccess::Project,
            network: NetAccess::None,
            network_domains: Vec::new(),
            exec_subprocess: false,
        };
        let line = permissions_line(&quiet, FsEnforcement::Enforced);
        assert!(line.contains("subprocesses=no"), "{line}");
        assert!(
            !line.contains("not enforced"),
            "an enforced permission label must not say where possible: {line}"
        );
        assert!(line.contains("net=none (enforced)"), "{line}");
    }

    #[test]
    fn there_are_three_choices_and_the_last_is_cancel() {
        let choices = install_choices(true);
        assert_eq!(choices.len(), 3);
        assert!(choices[0].contains("confined"));
        assert!(choices[1].contains("unconfined"));
        assert_eq!(choices[2], "Cancel");
    }

    #[test]
    fn an_unavailable_sandbox_says_so_in_the_choice_itself() {
        let choices = install_choices(false);
        assert!(choices[0].contains("UNAVAILABLE"), "{}", choices[0]);
        assert!(choices[1].contains("full access"));
    }

    #[test]
    fn the_unavailable_reason_says_what_is_lost_not_just_that_something_failed() {
        match confinement_unavailable_reason() {
            Some(reason) => {
                assert!(reason.contains("cannot enforce"), "{reason}");
                assert!(reason.contains("full access"), "{reason}");
            }
            None => {
                assert!(
                    crate::sandbox::spawn::Sandbox::available(),
                    "no reason was given for a host that cannot confine a plugin, so its install offers confinement it cannot enforce"
                );
                crate::enforcement::stand_down(
                    "the reason a plugin install gives when confinement is unavailable",
                    Some("this host confines plugins, so no reason is given"),
                    "this test on a host without user namespaces",
                    false,
                );
            }
        }
    }

    #[test]
    fn a_tree_being_copied_in_beside_a_plugin_is_not_listed_as_one() {
        let layout = Layout::at(crate::storage::scratch::root().join(format!(
            "plugin-discover-hidden-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let _ = std::fs::remove_dir_all(layout.root());
        std::fs::create_dir_all(layout.plugins().join(".acme.copying-42")).unwrap();
        std::fs::create_dir_all(layout.plugins().join(".acme.replaced-42")).unwrap();
        let found = discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION")).map(|found| found.len());
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!(found, Ok(0), "a working directory beside a plugin was listed as a broken plugin");
    }

    #[test]
    fn discovery_of_an_empty_or_missing_directory_is_not_an_error() {
        let layout = Layout::at(crate::storage::scratch::root().join(format!(
            "plugin-discover-none-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        assert!(discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION")).is_ok_and(|found| found.is_empty()));
    }

    #[test]
    fn a_plugins_directory_that_cannot_be_read_is_refused_rather_than_read_as_empty() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            crate::enforcement::stood_down(
                "a plugins directory that cannot be read",
                Some("this process is root, and root lists a directory whose mode forbids it"),
                "the suite as an unprivileged user",
            );
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "plugin-discover-unreadable-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(root.clone());
        std::fs::create_dir_all(layout.plugins().join("present")).unwrap();
        std::fs::set_permissions(layout.plugins(), std::fs::Permissions::from_mode(0o000)).unwrap();
        let answer = discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION"));
        std::fs::set_permissions(layout.plugins(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let said = answer.expect_err("an unreadable plugins directory was read as a list");
        assert!(
            said.contains("cannot be read") && said.contains(&layout.plugins().display().to_string()),
            "the refusal does not say which directory could not be read: {said}"
        );
        assert!(
            discover_or_refuse(&Layout::at(root), None, env!("CARGO_PKG_VERSION")).is_ok_and(|found| found.is_empty()),
            "a plugins directory that is not there at all is refused rather than read as none"
        );
    }

    #[test]
    fn a_broken_plugin_disqualifies_itself_and_nothing_else() {
        let root = crate::storage::scratch::root().join(format!(
            "plugin-discover-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(root.clone());
        let plugins = layout.plugins();

        std::fs::create_dir_all(plugins.join("good")).unwrap();
        std::fs::write(
            plugins.join("good").join(crate::contribution::FILE),
            "[plugin]\nname = \"good\"\nversion = \"1.0.0\"\n\
             [command]\nexec = \"python3 server.py\"\n",
        )
        .unwrap();

        std::fs::create_dir_all(plugins.join("broken")).unwrap();
        std::fs::write(
            plugins.join("broken").join(crate::contribution::FILE),
            "this is not toml {{{",
        )
        .unwrap();

        let found = discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION")).expect("the plugins directory reads");
        assert_eq!(found.len(), 2, "both are reported, not just the good one");

        let good = found.iter().find(|p| p.name() == "good").expect("good");
        assert!(good.outcome.is_ok(), "{:?}", good.outcome);

        let broken = found.iter().find(|p| p.name() == "broken").expect("broken");
        assert!(
            broken.outcome.is_err(),
            "a malformed manifest must be reported, not silently skipped"
        );
        assert!(status_line(broken).contains("NOT LOADED"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
