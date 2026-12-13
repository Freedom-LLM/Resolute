use std::path::Path;

use super::model::{ModelConfig, Reach};
use super::prompt::Prompt;
use crate::install::requirements::{MINIMUM, Survey};
use crate::storage::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Green,
    Yellow,
    Red,
}

impl Health {
    pub fn marker(self) -> &'static str {
        match self {
            Health::Green => "[ ok ]",
            Health::Yellow => "[note]",
            Health::Red => "[FAIL]",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub health: Health,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn worst(&self) -> Health {
        self.checks
            .iter()
            .map(|c| c.health)
            .max()
            .unwrap_or(Health::Green)
    }

    pub fn render(&self) -> String {
        let width = self.checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
        let mut out = String::new();
        for check in &self.checks {
            out.push_str(&format!(
                "  {} {:<width$}  {}\n",
                check.health.marker(),
                check.name,
                check.detail,
                width = width
            ));
        }
        out
    }
}

pub trait DaemonStatus {
    fn running(&self) -> bool;
    fn cannot_tell(&self) -> Option<String> {
        None
    }
    fn unit_whose_socket_waits(&self, _layout: &Layout) -> Option<String> {
        None
    }
}

pub struct PidFileStatus<'a>(pub &'a Path);

impl DaemonStatus for PidFileStatus<'_> {
    fn running(&self) -> bool {
        crate::daemon::pidfile::read_live_pid(self.0).is_some()
    }

    fn unit_whose_socket_waits(&self, layout: &Layout) -> Option<String> {
        crate::setup::systemd::waiting_unit(layout)
    }

    fn cannot_tell(&self) -> Option<String> {
        match crate::daemon::pidfile::daemon_at(self.0) {
            crate::daemon::pidfile::Daemon::CannotTell(why) => Some(why),
            _ => None,
        }
    }
}


pub fn check(
    layout: &Layout,
    survey: &Survey,
    daemon: &dyn DaemonStatus,
    model: Option<&ModelConfig>,
    reach: Option<&Reach>,
) -> Report {
    let outcome = crate::sandbox::netns::session_namespace_outcome();
    let unavailable = crate::install::optional::what_this_machine_cannot_do();
    let mut report = check_with(
        layout, survey, daemon, model, reach,
        outcome == crate::sandbox::netns::NamespaceOutcome::Ready && crate::sandbox::spawn::Sandbox::available(),
        &unavailable.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    if let crate::sandbox::netns::NamespaceOutcome::Failed(why) = outcome
        && let Some(check) = report.checks.iter_mut().find(|check| check.name == "sandbox") {
            check.health = Health::Red;
            check.detail = format!("Namespace creation failed in process {}: {why}. Tool launch refused.", std::process::id());
            if let Some(notice) = crate::sandbox::kill::process_identity_notice() {
                check.detail.push(' ');
                check.detail.push_str(notice);
            }
        }
    report
}

pub fn check_with(
    layout: &Layout,
    survey: &Survey,
    daemon: &dyn DaemonStatus,
    model: Option<&ModelConfig>,
    reach: Option<&Reach>,
    namespaces_usable: bool,
    missing: &[&str],
) -> Report {
    let mut checks = Vec::new();

    checks.push(if daemon.running() {
        Check {
            name: "daemon",
            health: Health::Green,
            detail: "running".into(),
        }
    } else if let Some(why) = daemon.cannot_tell() {
        Check {
            name: "daemon",
            health: Health::Yellow,
            detail: format!("unknown ({why})"),
        }
    } else if let Some(unit) = daemon.unit_whose_socket_waits(layout) {
        Check {
            name: "daemon",
            health: Health::Green,
            detail: format!("waiting ({unit}.socket listening; systemd starts the daemon on first connection)"),
        }
    } else {
        Check {
            name: "daemon",
            health: Health::Yellow,
            detail: "not running. Start: resolute daemon start (resolute run also starts it)".into(),
        }
    });

    let operator_enabled = crate::config::load_for_the_daemon(layout.root())
        .ok()
        .map(|config| crate::sandbox::enabled_in_config(&config))
        .unwrap_or(true);
    let degradation =
        crate::sandbox::Degradation::detect_with(&survey.kernel, operator_enabled, namespaces_usable);
    checks.push(Check {
        name: "sandbox",
        health: degradation.health(),
        detail: match degradation {
            crate::sandbox::Degradation::Full => {
                format!("seccomp for launched tool subprocesses; {}", degradation.namespaces_held())
            }
            crate::sandbox::Degradation::SeccompOnly => {
                let held = degradation.notice().unwrap_or(crate::sandbox::PARTIAL_NOTICE);
                match crate::sandbox::spawn::unavailable_reason() {
                    Some(why) => format!("Namespaces are unavailable: {why}. {held}"),
                    None => held.into(),
                }
            }
            other => {
                let notice = other.notice().unwrap_or(crate::sandbox::UNAVAILABLE_NOTICE);
                match other.detail() {
                    Some(_) => {
                        format!("{notice} Details: resolute doctor")
                    }
                    None => notice.into(),
                }
            }
        },
    });

    if let Some(notice) = crate::sandbox::kill::process_identity_notice()
        && let Some(check) = checks.iter_mut().find(|check| check.name == "sandbox") {
        check.detail.push(' ');
        check.detail.push_str(notice);
        if check.health == Health::Green { check.health = Health::Yellow; }
    }

    checks.push(match model {
        Some(cfg) => Check {
            name: "model",
            health: Health::Green,
            detail: format!("{} via {}", cfg.model_id, cfg.backend),
        },
        None => Check {
            name: "model",
            health: Health::Yellow,
            detail: "not configured. Set: resolute setup model, or /model-config in a session".into(),
        },
    });

    checks.push(backend_check(model, reach));

    checks.push(match survey.ram_gb() {
        None => Check {
            name: "memory",
            health: Health::Yellow,
            detail: "RAM size could not be read".into(),
        },
        Some(gb) if gb < MINIMUM.ram_gb => Check {
            name: "memory",
            health: Health::Yellow,
            detail: format!(
                "{gb}GB RAM, under the {}GB minimum; performance may be degraded",
                MINIMUM.ram_gb
            ),
        },
        Some(gb) => Check {
            name: "memory",
            health: Health::Green,
            detail: format!("{gb}GB RAM"),
        },
    });

    checks.push(match survey.free_disk_gb() {
        None => Check {
            name: "disk",
            health: Health::Yellow,
            detail: format!(
                "free space at {} not known (minimum {}GB). Check the volume is mounted and readable.",
                layout.root().display(),
                MINIMUM.disk_gb
            ),
        },
        Some(free) if free < MINIMUM.disk_gb => Check {
            name: "disk",
            health: Health::Red,
            detail: format!(
                "{free}GB free at {}, under the {}GB minimum. Fix: free space, or point `data_root` at a larger volume in config.toml.",
                layout.root().display(),
                MINIMUM.disk_gb
            ),
        },
        Some(free) => Check {
            name: "disk",
            health: Health::Green,
            detail: format!("{free}GB free at {}", layout.root().display()),
        },
    });

    let bash_disk = std::env::current_dir().map_err(|why| why.to_string()).and_then(|cwd| crate::sandbox::disk::doctor(&cwd));
    checks.push(match bash_disk {
        Ok(detail) => Check { name: "Bash disk", health: Health::Green, detail },
        Err(detail) => Check { name: "Bash disk", health: Health::Red, detail },
    });

    checks.push(if missing.is_empty() {
        Check {
            name: "optional deps",
            health: Health::Green,
            detail: format!("all detected on host PATH {}; executable permissions, child visibility and interpreters are not verified", the_path_checked(layout)),
        }
    } else {
        Check {
            name: "optional deps",
            health: Health::Yellow,
            detail: format!("{} Core operation is unaffected. Checked on {}.", missing.join(" "), the_path_checked(layout)),
        }
    });

    Report { checks }
}

fn the_path_checked(layout: &Layout) -> String {
    match crate::setup::systemd::user_unit_dir() {
        Ok(dir) => the_path_checked_beside(std::env::var_os("PATH"), crate::setup::systemd::path_a_login_unit_carries(&dir, layout)),
        Err(why) => format!("{}; {why}", the_path_checked_beside(std::env::var_os("PATH"), None)),
    }
}

fn the_path_checked_beside(shell: Option<std::ffi::OsString>, unit: Option<String>) -> String {
    let shell = shell.filter(|path| !path.is_empty()).map(|path| path.to_string_lossy().into_owned());
    let checked = match &shell {
        Some(path) => format!("this command's PATH ({path})"),
        None => "no PATH set".to_string(),
    };
    let (carried, left_out) = crate::setup::systemd::a_path_a_unit_may_carry(shell.as_ref().map(std::ffi::OsString::from));
    let carried = carried.ok().map(|path| path.to_string_lossy().into_owned());
    let not_carried = match left_out.is_empty() {
        true => String::new(),
        false => format!(" ({} left out: a unit carries only absolute directories)", left_out.join(", ")),
    };
    match unit {
        Some(unit) if Some(&unit) != carried.as_ref() => format!("{checked}; the login unit carries another PATH ({unit}), so a program found here may not be found there. Update the unit: resolute setup"),
        Some(_) => format!("{checked}, the same PATH the login unit carries{not_carried}"),
        None => checked,
    }
}

fn backend_check(model: Option<&ModelConfig>, reach: Option<&Reach>) -> Check {
    match model {
        None => Check {
            name: "backend",
            health: Health::Yellow,
            detail: "no backend configured".into(),
        },
        Some(cfg) => match reach {
            Some(Reach::Answered(said)) => Check {
                name: "backend",
                health: Health::Green,
                detail: said.clone(),
            },
            Some(Reach::Busy(said)) => Check {
                name: "backend",
                health: Health::Yellow,
                detail: said.clone(),
            },
            Some(Reach::Refused(said)) => Check {
                name: "backend",
                health: Health::Red,
                detail: said.clone(),
            },
            None => Check {
                name: "backend",
                health: Health::Yellow,
                detail: format!("{} configured; not asked", cfg.backend),
            },
        },
    }
}

pub fn run(p: &mut dyn Prompt, report: &Report) {
    p.say("");
    p.say("Last: quick check");
    p.say("");
    for line in report.render().lines() {
        p.say(line);
    }
    p.say("");
    match report.worst() {
        Health::Green => p.say("All checks pass."),
        Health::Yellow => p.say("No [FAIL] lines. [note]: not set up, not checked, or partial."),
        Health::Red => p.say("Fix the [FAIL] lines above."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::requirements::{Arch, Kernel};
    use crate::setup::prompt::Scripted;

    fn check(
        layout: &Layout,
        survey: &Survey,
        daemon: &dyn DaemonStatus,
        model: Option<&ModelConfig>,
    ) -> Report {
        check_with(layout, survey, daemon, model, None, true, &crate::install::optional::what_this_machine_cannot_do().iter().map(String::as_str).collect::<Vec<_>>())
    }

    #[test]
    fn does_the_doctor_statement_distinguish_native_calls() {
        let layout = Layout::at(crate::storage::scratch::root().join(format!("doctor-statement-{}",crate::session::live::new_id())));
        let report = check_with(&layout, &survey(100), &Up, Some(&model()), None, true, &[]);
        let text = &find(&report, "sandbox").detail;
        assert!(text.contains("subprocess") && text.contains("native in-process"), "{text}");
        assert!(!text.contains("for every tool"), "{text}");
    }

    fn deps_row(missing: &[&str]) -> String {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check_with(&layout, &survey(100), &Up, Some(&model()), None, true, missing);
        report
            .checks
            .iter()
            .find(|c| c.name == "optional deps")
            .map(|c| format!("{:?} {}", c.health, c.detail))
            .expect("the quick check reports optional dependencies")
    }

    #[test]
    fn a_host_with_every_optional_dependency_is_green() {
        let row = deps_row(&[]);
        assert!(row.starts_with("Green"), "{row}");
        assert!(row.contains("all detected"), "{row}");
        assert!(row.contains("child visibility and interpreters are not verified"), "{row}");
    }

    #[test]
    fn the_dependency_row_says_which_path_it_looked_on() {
        let path = std::env::var_os("PATH").expect("the control failed: this test runs with no PATH");
        for row in [deps_row(&[]), deps_row(&["Orchestrate tool unavailable: neither docker nor podman was found on the host PATH."])] {
            assert!(row.contains("PATH") && row.contains(&*path.to_string_lossy()), "the dependency row does not say which PATH it checked, so a program a login-started daemon cannot find reads as present: {row}");
        }
    }

    #[test]
    fn the_dependency_row_says_when_the_login_units_path_is_not_this_shells() {
        let differs = the_path_checked_beside(Some("/usr/bin:/home/op/.cargo/bin".into()), Some("/usr/bin".into()));
        assert!(differs.contains("(/usr/bin)") && differs.contains("may not be found there"), "a login unit's older PATH was not said: {differs}");
        let same = the_path_checked_beside(Some("/usr/bin".into()), Some("/usr/bin".into()));
        assert!(same.contains("the same PATH") && !same.contains("may not be found"), "{same}");
        assert!(!the_path_checked_beside(Some("/usr/bin".into()), None).contains("unit"), "a unit was named where none carries a PATH");
    }

    #[test]
    fn a_shell_path_holding_what_a_unit_cannot_carry_is_not_called_different() {
        let said = the_path_checked_beside(Some("/usr/bin:.::/bin".into()), Some("/usr/bin:/bin".into()));
        assert!(said.contains("the same PATH") && !said.contains("may not be found"), "the entries setup leaves out of the unit made doctor call the unit's PATH different: {said}");
        assert!(said.contains("`.`") && said.contains("an empty entry"), "the entries a unit cannot carry are not named: {said}");
    }

    #[test]
    fn the_orchestrate_dependency_is_one_row_that_either_program_satisfies() {
        let orchestrate = crate::install::optional::DEPENDENCIES
            .iter()
            .find(|d| d.tool == "Orchestrate")
            .expect("the Orchestrate tool is a declared dependency");
        assert_eq!(
            orchestrate.programs,
            &["docker", "podman"],
            "the either-or is what makes this one row rather than two"
        );
        assert_eq!(
            orchestrate.message,
            "Orchestrate tool unavailable: neither docker nor podman was found on the host PATH."
        );

        let row = deps_row(&[orchestrate.message]);
        assert!(row.starts_with("Yellow"), "{row}");
        assert!(row.contains("neither docker nor podman"), "{row}");
        assert!(
            row.contains("Core operation is unaffected"),
            "the base binary still works without any of these: {row}"
        );
    }

    struct Up;
    impl DaemonStatus for Up {
        fn running(&self) -> bool {
            true
        }
    }
    struct Down;
    impl DaemonStatus for Down {
        fn running(&self) -> bool {
            false
        }
    }

    fn good_kernel() -> Kernel {
        Kernel {
            release: Some("6.1.0".into()),
            user_namespaces: true,
            mount_namespaces: true,
            network_namespaces: true,
            pid_namespaces: true,
            seccomp: true,
        }
    }

    fn survey(disk_gb: u64) -> Survey {
        Survey {
            arch: Arch::X86_64,
            ram_bytes: Some(16 * 1024 * 1024 * 1024),
            free_disk_bytes: Some(disk_gb * 1024 * 1024 * 1024),
            cores: 8,
            sse42: Some(true),
            kernel: good_kernel(),
        }
    }

    fn model() -> ModelConfig {
        ModelConfig {
            backend: "openrouter".into(),
            model_id: "some-model".into(),
            license_class: "proprietary".to_string(),
            key_storage: None,
            key_value: None,
            base_url: None,
            context_length: None,
            own_label: None,
        }
    }

    fn find<'a>(report: &'a Report, name: &str) -> &'a Check {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name} should be checked"))
    }

    #[test]
    fn a_daemon_a_listening_socket_waits_on_is_waiting_not_stopped() {
        struct Waiting;
        impl DaemonStatus for Waiting {
            fn running(&self) -> bool {
                false
            }
            fn unit_whose_socket_waits(&self, _layout: &Layout) -> Option<String> {
                Some("resolute".into())
            }
        }
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(100), &Waiting, Some(&model()));
        let row = find(&report, "daemon");
        assert_eq!(row.health, Health::Green, "an idle socket-activated daemon was reported as not running: {}", row.detail);
        assert!(row.detail.contains("resolute.socket") && !row.detail.contains("daemon start"), "{}", row.detail);
    }

    #[test]
    fn a_sandbox_the_operator_turned_off_is_reported_off() {
        let root = crate::storage::scratch::root().join(format!("setup-doctor-sandbox-off-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "sandbox = false\n").unwrap();
        let layout = Layout::at(&root);
        let report = check(&layout, &survey(100), &Up, Some(&model()));
        let row = find(&report, "sandbox").clone();
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            row.detail.contains(crate::sandbox::OPERATOR_DISABLED_NOTICE) && row.health != Health::Green,
            "setup's quick check reported a sandbox the operator turned off as the kernel allows it: {:?} {}",
            row.health,
            row.detail
        );
    }

    #[test]
    fn every_declared_area_is_reported() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(100), &Up, Some(&model()));
        for name in [
            "daemon",
            "sandbox",
            "model",
            "backend",
            "memory",
            "disk",
            "Bash disk",
            "optional deps",
        ] {
            find(&report, name);
        }
    }

    #[test]
    fn an_unconfigured_model_is_yellow_not_red() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(100), &Up, None);
        assert_eq!(find(&report, "model").health, Health::Yellow);
        let said = &find(&report, "model").detail;
        assert!(
            said.contains("/model-config") && !said.contains("/model in"),
            "the remedy names a command that cannot configure a model: {said}"
        );
    }

    #[test]
    fn an_unavailable_sandbox_is_red() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let mut s = survey(100);
        s.kernel.user_namespaces = false;
        s.kernel.seccomp = false;
        let report = check(&layout, &s, &Up, Some(&model()));
        let sandbox = find(&report, "sandbox");
        assert_eq!(sandbox.health, Health::Red);
        assert!(
            sandbox
                .detail
                .starts_with(crate::sandbox::UNAVAILABLE_NOTICE)
        );
        assert!(
            sandbox.detail.contains("resolute doctor"),
            "the row says the sandbox is unavailable and does not name the command \
             that says what that means for writes: {}",
            sandbox.detail
        );
        assert!(
            sandbox.detail.split_whitespace().count() < 60,
            "the row is {} words long inside a six-row check where the other five \
             are one line each, so the verdict under it is buried: {}",
            sandbox.detail.split_whitespace().count(),
            sandbox.detail
        );
    }

    #[test]
    fn a_kernel_without_seccomp_is_red() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let mut s = survey(100);
        s.kernel.seccomp = false;
        assert_eq!(
            find(&check(&layout, &s, &Up, Some(&model())), "sandbox").health,
            Health::Red
        );
    }

    #[test]
    fn a_kernel_that_lists_namespaces_and_refuses_them_is_not_green() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check_with(
            &layout,
            &survey(100),
            &Up,
            Some(&model()),
            None,
            false,
            &crate::install::optional::what_this_machine_cannot_do().iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let sandbox = find(&report, "sandbox");
        assert_eq!(
            sandbox.health,
            Health::Yellow,
            "seccomp without namespaces is a partial sandbox, which is yellow"
        );
        let landlock_holds = crate::sandbox::landlock::abi() >= 3;
        assert_eq!(
            sandbox.detail.contains("Landlock confines"),
            landlock_holds,
            "the row and the Landlock this host offers (ABI {}) disagree about whether tools are confined: {}",
            crate::sandbox::landlock::abi(),
            sandbox.detail
        );
        assert_eq!(
            sandbox.detail.contains(crate::sandbox::PARTIAL_NOTICE),
            !landlock_holds,
            "the row says usable Landlock is unavailable where it holds, or leaves it unsaid where it does not: {}",
            sandbox.detail
        );
        assert!(
            !sandbox.detail.contains("plus seccomp"),
            "this sentence claims isolation the host does not provide: {}",
            sandbox.detail
        );
    }

    #[test]
    fn disk_below_minimum_is_red_and_says_what_to_do() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(5), &Up, Some(&model()));
        let disk = find(&report, "disk");
        assert_eq!(disk.health, Health::Red, "{}", disk.detail);
        assert!(disk.detail.contains("20GB minimum"), "{}", disk.detail);
        assert!(disk.detail.contains("data_root"), "{}", disk.detail);
    }

    #[test]
    fn ram_below_minimum_is_warned_about_and_does_not_fail_the_check() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let mut small = survey(100);
        small.ram_bytes = Some(2 * 1024 * 1024 * 1024);
        let report = check(&layout, &small, &Up, Some(&model()));
        let memory = find(&report, "memory");
        assert_eq!(memory.health, Health::Yellow, "{}", memory.detail);
        assert!(
            memory.detail.starts_with("2GB RAM, under the 4GB minimum"),
            "{}",
            memory.detail
        );
        assert_eq!(find(&check(&layout, &survey(100), &Up, Some(&model())), "memory").health, Health::Green);
        let mut unread = survey(100);
        unread.ram_bytes = None;
        let memory = find(&check(&layout, &unread, &Up, Some(&model())), "memory").clone();
        assert!(!memory.detail.contains("0GB"), "an unread size is not a machine with no memory: {}", memory.detail);
    }

    #[test]
    fn ample_disk_is_green() {
        let layout = Layout::at("/tmp/resolute-doctor");
        assert_eq!(
            find(&check(&layout, &survey(500), &Up, Some(&model())), "disk").health,
            Health::Green
        );
    }

    #[test]
    fn a_check_with_no_model_does_not_close_by_calling_the_install_usable() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(100), &Up, None);
        assert_eq!(report.worst(), Health::Yellow, "the control failed: {}", report.render());
        let mut p = Scripted::new(&[]);
        run(&mut p, &report);
        let said = p.output();
        assert!(
            !said.contains("Usable"),
            "with no model configured no session can answer, and the check calls the install usable:\n{said}"
        );
    }

    #[test]
    fn a_stopped_daemon_is_informational_not_broken() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let report = check(&layout, &survey(100), &Down, Some(&model()));
        let daemon = find(&report, "daemon");
        assert_eq!(daemon.health, Health::Yellow);
        assert!(daemon.detail.contains("resolute daemon start"));
    }

    #[test]
    fn a_llama_cpp_backend_is_what_its_server_said_and_not_whether_a_file_exists() {
        let gguf = crate::storage::scratch::root()
            .join(format!("resolute-doctor-{}.gguf", std::process::id()));
        std::fs::write(&gguf, b"x").unwrap();
        let layout = Layout::at("/tmp/resolute-doctor");
        let mut cfg = model();
        cfg.backend = "llamacpp".into();
        cfg.model_id = gguf.to_string_lossy().into_owned();
        let refused = Reach::Refused("nothing answered at http://localhost:8080".into());
        let row = find(&check_with(&layout, &survey(100), &Up, Some(&cfg), Some(&refused), true, &[]), "backend").clone();
        std::fs::remove_file(&gguf).ok();
        assert_eq!(row.health, Health::Red, "a llama.cpp backend no server answers was called healthy: {}", row.detail);
        assert!(row.detail.contains("localhost:8080"), "{}", row.detail);
    }

    #[test]
    fn the_backend_row_is_what_the_backend_said() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let row = |reach: Option<Reach>| {
            let report = check_with(&layout, &survey(100), &Up, Some(&model()), reach.as_ref(), true, &[]);
            find(&report, "backend").clone()
        };
        assert_eq!(row(Some(Reach::Answered("answered".into()))).health, Health::Green);
        assert_eq!(row(Some(Reach::Busy("busy".into()))).health, Health::Yellow);
        let refused = row(Some(Reach::Refused("refused the API key".into())));
        assert_eq!(refused.health, Health::Red);
        assert_eq!(refused.detail, "refused the API key");
        assert_eq!(row(None).health, Health::Yellow);
    }

    #[test]
    fn a_refused_key_is_red_and_a_busy_provider_is_not() {
        use crate::gateway::AdapterError;
        let url = "https://api.example.test/v1";
        let refused = crate::setup::model::reach_from(Err(AdapterError::AuthError("invalid x-api-key".into())), "m", "anthropic", url);
        assert!(matches!(&refused, Reach::Refused(said) if said.contains("refused the API key") && said.contains("invalid x-api-key")), "{refused:?}");
        let forbidden = crate::setup::model::reach_from(Err(AdapterError::PermissionDenied("no".into())), "m", "openai", url);
        assert!(matches!(forbidden, Reach::Refused(_)), "{forbidden:?}");
        let unreachable = crate::setup::model::reach_from(Err(AdapterError::ConnectionRefused("refused".into())), "m", "vllm", url);
        assert!(matches!(unreachable, Reach::Refused(_)), "{unreachable:?}");
        let busy = crate::setup::model::reach_from(Err(AdapterError::RateLimitError { retry_after: None, detail: String::new() }), "m", "openai", url);
        assert!(matches!(busy, Reach::Busy(_)), "{busy:?}");
        let answered = crate::setup::model::reach_from(Ok("Hi".into()), "m", "openai", url);
        assert!(matches!(answered, Reach::Answered(_)), "{answered:?}");
    }

    #[test]
    fn worst_is_the_thing_to_act_on() {
        let layout = Layout::at("/tmp/resolute-doctor");
        assert_eq!(
            check(&layout, &survey(100), &Up, None).worst(),
            Health::Yellow,
            "no model configured is the ordinary state of a fresh install, and \
             nothing in it is broken"
        );
        assert_eq!(check(&layout, &survey(5), &Up, None).worst(), Health::Red);
        assert_eq!(
            check(&layout, &survey(100), &Down, None).worst(),
            Health::Yellow
        );
    }

    #[test]
    fn the_rendered_report_is_aligned_and_marked() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let rendered = check(&layout, &survey(100), &Up, Some(&model())).render();
        assert!(rendered.contains("[ ok ]"));
        assert!(rendered.lines().all(|l| l.starts_with("  [")));
    }

    #[test]
    fn the_step_prints_the_report_and_a_verdict() {
        let layout = Layout::at("/tmp/resolute-doctor");
        let mut broken = model();
        broken.backend = "llamacpp".into();
        broken.model_id = "/nowhere/absent.gguf".into();
        let report = check(&layout, &survey(5), &Up, Some(&broken));
        let mut p = Scripted::new(&[]);
        run(&mut p, &report);
        assert!(p.output().contains("Last: quick check"));
        assert!(p.output().contains("[FAIL]"));
        assert!(p.output().contains("Fix the [FAIL] lines above."));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }
}
