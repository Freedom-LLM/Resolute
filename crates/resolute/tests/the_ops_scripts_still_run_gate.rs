#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/containers.rs"]
mod containers;

#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn why_podman_will_not_run(image: &str) -> Option<String> {
    if !on_path("podman") {
        return Some("podman is not on PATH".to_string());
    }
    containers::runs_an_image(Path::new("podman"), image, containers::A_PROBE_ANSWERS_WITHIN).err().map(|unanswered| unanswered.why)
}

fn on_path(tool: &str) -> bool {
    Command::new("sh").args(["-c", &format!("command -v {tool}")]).stdout(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn the_installed_license_check_runs_to_its_summary() {
    let half = "ops/verify-licenses-in-container.py, run as the release checklist runs it";
    for tool in ["python3", "minisign", "dpkg-deb", "rpmbuild", "rpm2cpio", "cpio"] {
        if !on_path(tool) {
            return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &format!("{tool} is not on this host"), "this gate on a host with podman, dpkg-deb and rpmbuild");
        }
    }
    if let Some(why) = why_podman_will_not_run("docker.io/library/debian:stable-slim") {
        return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &format!("podman cannot run an image here: {why}"), "this gate on a host with podman that answers");
    }
    let scratch = resolute::storage::scratch::root().join(format!("ops-licenses-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let binary = scratch.join("resolute");
    std::fs::write(&binary, "#!/bin/sh\necho resolute\n").unwrap();
    let answered = containers::bounded(
        Command::new("python3")
            .arg(crate_root().join("ops/verify-licenses-in-container.py"))
            .arg("--root")
            .arg(crate_root().ancestors().nth(2).expect("the repository root"))
            .arg("--verifier")
            .arg(env!("CARGO_BIN_EXE_resolute-release-verifier"))
            .arg("--binary")
            .arg(&binary)
            .env("RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS", "not-a-release-key")
            .env("RESOLUTE_MINISIGN_NEXT_PUBKEY", "not-a-release-key")
            .env("TMPDIR", &scratch),
        containers::A_STEP_ANSWERS_WITHIN,
    );
    let _ = std::fs::remove_dir_all(&scratch);
    let answered = match answered {
        Ok(answered) => answered,
        Err(why) => return enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, "this gate on a host with podman that answers"),
    };
    let said = answered.said;
    println!("{said}");
    assert!(
        said.contains("SUMMARY installed package policies"),
        "ops/verify-licenses-in-container.py did not run to its summary, so the installed-license check it makes cannot be made at all:\n{said}"
    );
    assert!(answered.ok && said.contains("failed=0"), "the installed-license check ran and failed:\n{said}");
    assert!(Path::new(&crate_root()).join("ops/check-installed-licenses.sh").is_file());
}

const CONTAINER_DRIVE: &str = "ops/verify-sandbox-in-container.sh";
const IN_THE_BASE_IMAGE: &[&str] = &["sh", "bash", "cat", "ls", "kill", "chmod", "mkfifo"];
const INSTALLED_AS: &[(&str, &str)] = &[("python3", "python3"), ("nc", "netcat-openbsd"), ("minisign", "minisign"), ("git", "git"), ("node", "nodejs"), ("make", "make"), ("curl", "curl"), ("parallel", "parallel"), ("sem", "parallel"), ("perl", "perl")];

fn drive_setting(drive: &str, name: &str) -> Vec<String> {
    let prefix = format!("{name}=\"");
    let line = drive.lines().find(|line| line.starts_with(&prefix)).unwrap_or_else(|| panic!("{CONTAINER_DRIVE} sets no {name}"));
    line[prefix.len()..].trim_end_matches('"').split_whitespace().map(str::to_string).collect()
}

fn programs_the_suites_spawn(suites: &[String]) -> std::collections::BTreeMap<String, String> {
    let named = regex::Regex::new(r#"Command::new\("([^"]+)"\)"#).unwrap();
    let modules = regex::Regex::new(r#"#\[path = "(common/[a-z_]+\.rs)"\]"#).unwrap();
    let mut spawned = std::collections::BTreeMap::new();
    for suite in suites {
        let source = std::fs::read_to_string(crate_root().join(format!("tests/{suite}.rs"))).unwrap_or_else(|_| panic!("{CONTAINER_DRIVE} names {suite}, which has no source"));
        let mut texts = vec![source.clone()];
        texts.extend(modules.captures_iter(&source).map(|found| std::fs::read_to_string(crate_root().join("tests").join(&found[1])).unwrap()));
        for text in texts {
            for found in named.captures_iter(&text) {
                let program = found[1].rsplit('/').next().unwrap().to_string();
                if found[1].starts_with('/') && the_suite_copies_it_in(&text, &program) {
                    continue;
                }
                spawned.entry(program).or_insert_with(|| suite.clone());
            }
        }
    }
    spawned
}

fn the_suite_copies_it_in(text: &str, program: &str) -> bool {
    text.lines().any(|line| line.contains("std::fs::copy(") && line.contains(&format!(".join(\"{program}\"))")))
}

#[test]
fn a_binary_a_suite_copies_in_is_not_a_program_the_image_must_carry() {
    assert!(the_suite_copies_it_in("        std::fs::copy(executable, fixture.root.join(\"probe\")).unwrap();", "probe"));
    assert!(!the_suite_copies_it_in("        std::process::Command::new(\"/usr/bin/probe\");", "probe"), "the control failed: a program run by its path without being copied in counts as copied in");
}

#[test]
fn the_container_drive_installs_and_checks_every_program_its_suites_run() {
    let drive = std::fs::read_to_string(crate_root().join(CONTAINER_DRIVE)).unwrap();
    let suites = drive_setting(&drive, "SUITES");
    let tools = drive_setting(&drive, "TOOLS");
    let programs = drive_setting(&drive, "PROGRAMS");
    let spawned = programs_the_suites_spawn(&suites);
    assert!(spawned.contains_key("python3") && spawned.contains_key("git"), "the suite walk found too little to be measuring anything: {spawned:?}");
    for (program, suite) in &spawned {
        assert!(programs.contains(program), "{suite} runs {program}, and {CONTAINER_DRIVE} does not check that nobody can run it before measuring");
    }
    for program in &programs {
        if IN_THE_BASE_IMAGE.contains(&program.as_str()) {
            continue;
        }
        let package = INSTALLED_AS.iter().find(|(name, _)| name == program).map(|(_, package)| *package).unwrap_or_else(|| panic!("{program} is checked by {CONTAINER_DRIVE} but this gate does not know which package provides it"));
        assert!(tools.iter().any(|tool| tool.split(['~', '=', '<', '>']).next() == Some(package)), "{CONTAINER_DRIVE} checks {program} but its image preparation does not install {package}, so a fresh account's image cannot run it");
    }
    println!("{} suites run {} programs by name; all checked, all installed or in the base image", suites.len(), spawned.len());
}

#[test]
fn the_container_drive_starts_from_one_pinned_image() {
    let drive = std::fs::read_to_string(crate_root().join(CONTAINER_DRIVE)).unwrap();
    let pinned = regex::Regex::new(r#"IMAGE="\$\{RESOLUTE_TEST_IMAGE:-[a-z0-9./-]+:[A-Za-z0-9._-]+@sha256:[0-9a-f]{64}\}""#).unwrap();
    assert!(pinned.is_match(&drive), "{CONTAINER_DRIVE} starts from an image named by tag alone, so each account measures whatever that tag was when its own store pulled it");
}

#[test]
fn the_container_drive_takes_nothing_unpinned_from_the_network() {
    let drive = std::fs::read_to_string(crate_root().join(CONTAINER_DRIVE)).unwrap();
    let pinned = regex::Regex::new(r"^[a-z0-9.+-]+(~=|=)[0-9][0-9A-Za-z.+_-]*$").unwrap();
    let tools = drive_setting(&drive, "TOOLS");
    assert!(!tools.is_empty(), "{CONTAINER_DRIVE} installs nothing, so this row measures nothing");
    for tool in &tools {
        assert!(pinned.is_match(tool), "{CONTAINER_DRIVE} installs `{tool}` at whatever version the mirror serves that day");
    }
    let builds: Vec<&str> = drive.lines().filter(|line| line.contains("cargo build") || line.contains("cargo test")).filter(|line| !line.contains("die ")).collect();
    assert!(!builds.is_empty(), "{CONTAINER_DRIVE} builds nothing, so this row measures nothing");
    for line in builds {
        assert!(line.contains("--locked"), "{CONTAINER_DRIVE} builds without --locked, so a stale Cargo.lock is rewritten instead of refused: {}", line.trim());
    }
    assert!(drive.contains("apk info -v"), "{CONTAINER_DRIVE} does not say which builds of its tools the ledger measured with");
}

#[test]
fn the_container_drive_refuses_before_measuring_where_podman_cannot_delegate() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = resolute::storage::scratch::root().join(format!("ops-drive-manager-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let stub = scratch.join("podman");
    std::fs::write(&stub, format!("#!/bin/sh\necho \"$*\" >> {}\n[ \"$1\" = info ] && echo cgroupfs\nexit 0\n", scratch.join("called").display())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let answered = containers::bounded(
        Command::new("sh")
            .arg(crate_root().join(CONTAINER_DRIVE))
            .env("PATH", format!("{}:/usr/bin:/bin", scratch.display())),
        containers::A_PROBE_ANSWERS_WITHIN,
    );
    let called = reads::absent_or_read(&scratch.join("called"));
    let _ = std::fs::remove_dir_all(&scratch);
    let answered = answered.expect("the drive answers a stub podman at once");
    assert!(!answered.ok, "the drive went on under the cgroupfs manager:\n{}", answered.said);
    assert!(answered.said.contains("cgroupfs") && answered.said.contains("enable-linger"), "the refusal does not name the manager and the repair:\n{}", answered.said);
    assert!(!called.lines().any(|line| line.starts_with("run")), "the drive started a container before refusing: {called}");
    assert!(!answered.said.contains("Building"), "the drive built before refusing:\n{}", answered.said);
}
