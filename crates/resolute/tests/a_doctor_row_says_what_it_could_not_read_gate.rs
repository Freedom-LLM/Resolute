#[path = "common/enforcement.rs"]
mod enforcement;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Home {
    root: PathBuf,
    locked: Vec<PathBuf>,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root = resolute::storage::scratch::root().join(format!("doctor-unread-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("xdg")).unwrap();
        Home { root, locked: Vec::new() }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn lock(&mut self, path: &Path) -> bool {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        self.locked.push(path.to_path_buf());
        match path.is_dir() {
            true => std::fs::read_dir(path).is_err(),
            false => std::fs::read(path).is_err(),
        }
    }

    fn doctor(&self, args: &[&str]) -> String {
        let out = Command::new(BIN)
            .arg("doctor")
            .args(args)
            .current_dir(self.root.join("project"))
            .env("RESOLUTE_HOME", self.home())
            .env("XDG_CONFIG_HOME", self.root.join("xdg"))
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("resolute ran");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for path in &self.locked {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn row(said: &str, name: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for line in said.lines() {
        match line.starts_with(' ') {
            true => {
                if let Some(held) = rows.last_mut() {
                    held.push(' ');
                    held.push_str(line.trim());
                }
            }
            false => rows.push(line.to_string()),
        }
    }
    rows.into_iter()
        .find(|row| row.contains(name))
        .unwrap_or_else(|| panic!("doctor printed no `{name}` row:\n{said}"))
}

fn not_measured(path: &Path) {
    let why = format!("{} reads at mode 000 for this account, so an unreadable file cannot be made here", path.display());
    enforcement::stood_down("a doctor row over a file it cannot read", Some(&why), "this gate as an account without CAP_DAC_OVERRIDE (not root)");
}
#[test]
fn a_service_unit_doctor_cannot_read_is_not_called_one_that_names_no_binary() {
    let mut home = Home::new("unit");
    let units = home.root.join("xdg/systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    let unit = units.join("resolute.service");
    std::fs::write(&unit, "[Service]\nExecStart=/usr/bin/resolute daemon start\n").unwrap();
    if !home.lock(&unit) {
        return not_measured(&unit);
    }
    let said = row(&home.doctor(&[]), "Service unit");
    assert!(
        !said.contains("names no binary"),
        "a unit file doctor could not open is reported as a unit that names no binary to start: {said}"
    );
    assert!(said.starts_with("YELLOW") && said.contains("could not be read"), "{said}");
}

#[test]
fn a_models_folder_doctor_cannot_read_is_not_called_no_model_or_nothing_to_classify() {
    let mut home = Home::new("models");
    let models = home.home().join("models");
    std::fs::create_dir_all(&models).unwrap();
    if !home.lock(&models) {
        return not_measured(&models);
    }
    let said = home.doctor(&[]);
    let model = row(&said, "Model configured");
    let class = row(&said, "License class");
    assert!(
        !model.contains("none -"),
        "a models folder doctor could not read is reported as no model configured: {model}"
    );
    assert!(
        !class.contains("no models installed"),
        "a models folder doctor could not read is reported as holding no models: {class}"
    );
    assert!(model.contains("could not be read") && class.contains("could not be read"), "{model}\n{class}");
}

#[test]
fn a_configuration_that_does_not_load_is_not_called_no_backend_no_hostname_or_no_server() {
    let home = Home::new("config");
    std::fs::write(home.home().join("config.toml"), "[model\nbackend = \"openai\"\n").unwrap();
    let said = home.doctor(&[]);
    for (name, claim) in [
        ("Backend reachable", "no backend configured"),
        ("DNS resolution", "no hostname configured"),
        ("Connected servers", "none configured"),
    ] {
        let held = row(&said, name);
        assert!(
            !held.contains(claim),
            "a configuration that did not load is reported as `{claim}`: {held}"
        );
        assert!(held.contains("configuration") && held.contains("not"), "{held}");
        assert!(!held.starts_with("GREEN"), "{held}");
    }
}

#[test]
fn a_keys_folder_doctor_cannot_read_is_not_called_no_publisher_keys() {
    let mut home = Home::new("keys");
    let keys = home.home().join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::write(keys.join("publisher.pub"), "untrusted comment: test\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\n").unwrap();
    if !home.lock(&keys) {
        return not_measured(&keys);
    }
    let said = row(&home.doctor(&[]), "Signing keys");
    assert!(
        !said.contains("no publisher keys added"),
        "a keys folder doctor could not read is reported as holding no publisher keys: {said}"
    );
    assert!(said.contains("could not be read") && !said.starts_with("GREEN"), "{said}");
}

#[test]
fn an_agents_folder_doctor_cannot_read_is_not_called_no_platform_channel() {
    let mut home = Home::new("agents");
    let agents = home.home().join("agents");
    std::fs::create_dir_all(agents.join("scout")).unwrap();
    if !home.lock(&agents) {
        return not_measured(&agents);
    }
    let rendered = home.doctor(&[]);
    let bots = row(&rendered, "Bot connections");
    let loads = row(&rendered, "Agents load");
    assert!(
        !bots.contains("no agent declares a platform channel"),
        "an agents folder doctor could not read is reported as no agent declaring a channel: {bots}"
    );
    assert!(
        !loads.contains("every installed agent loads"),
        "an agents folder doctor could not read is reported as every installed agent loading: {loads}"
    );
    for said in [&bots, &loads] {
        assert!(said.contains("could not be read") && !said.starts_with("GREEN"), "{said}");
    }
}

#[test]
fn a_setup_record_doctor_cannot_read_is_not_called_never_run() {
    let mut home = Home::new("marker");
    let marker = home.home().join("setup-state.toml");
    std::fs::write(&marker, "version = \"0\"\ndone = [\"model\", \"systemd\", \"doctor\"]\nhanded_off = true\n").unwrap();
    if !home.lock(&marker) {
        return not_measured(&marker);
    }
    let said = row(&home.doctor(&[]), "Walkthrough");
    assert!(
        !said.contains("never run"),
        "a setup record doctor could not read is reported as a walkthrough never run: {said}"
    );
    assert!(said.contains("could not be read"), "{said}");
}

#[test]
fn a_project_with_no_memory_yet_is_not_a_repair_fix_makes() {
    let home = Home::new("memory");
    let said = home.doctor(&["--fix"]);
    let index = row(&said, "MEMORY.md index");
    assert!(
        index.starts_with("GREEN"),
        "a project that has saved no memory yet is reported as something to repair: {index}"
    );
    assert!(
        !said.lines().any(|line| line.contains("[fixed]") && line.contains("MEMORY.md")),
        "--fix lists a memory index nobody had written yet as a repair:\n{said}"
    );
    let memory = home.home().join("memory");
    let written = std::fs::read_dir(&memory).map(|listing| listing.count()).unwrap_or(0);
    assert_eq!(written, 0, "--fix wrote a memory folder under {} for a project that saved nothing:\n{said}", memory.display());
}

#[test]
fn a_skills_folder_doctor_cannot_read_is_not_called_no_file_trigger() {
    let mut home = Home::new("skills");
    let skills = home.home().join("skills");
    std::fs::create_dir_all(skills.join("watcher")).unwrap();
    if !home.lock(&skills) {
        return not_measured(&skills);
    }
    let said = row(&home.doctor(&[]), "File triggers");
    assert!(
        !said.contains("no skill declares a file trigger") && !said.contains("all of them able to fire"),
        "a skills folder doctor could not read is reported as holding no unfired trigger: {said}"
    );
    assert!(said.contains("cannot be listed") && !said.starts_with("GREEN"), "{said}");
}

#[test]
fn the_setup_check_does_not_call_a_daemon_whose_pidfile_it_cannot_read_not_running() {
    let mut home = Home::new("setup-pid");
    let pid = home.home().join(resolute::storage::PID_FILE);
    std::fs::write(&pid, format!("{}\n", std::process::id())).unwrap();
    if !home.lock(&pid) {
        return not_measured(&pid);
    }
    let layout = resolute::storage::Layout::at(home.home());
    let survey = resolute::install::requirements::Survey::probe(&home.home());
    let report = resolute::setup::doctor::check(&layout, &survey, &resolute::setup::doctor::PidFileStatus(&pid), None, None);
    let daemon = report
        .checks
        .iter()
        .find(|check| check.name == "daemon")
        .unwrap_or_else(|| panic!("the setup check has no daemon row:\n{}", report.render()));
    assert!(
        !daemon.detail.contains("not running"),
        "a daemon whose pidfile could not be read is reported as not running: {}",
        daemon.detail
    );
    assert!(daemon.detail.contains("could not be read"), "{}", daemon.detail);
}

#[test]
fn a_memory_index_this_account_cannot_read_is_not_called_bytes_that_are_not_text() {
    let mut home = Home::new("memory-unread");
    let project = std::fs::canonicalize(home.root.join("project")).unwrap();
    let index = resolute::memory::index_path(&resolute::storage::Layout::at(home.home()), &project.display().to_string());
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, "# Memory\n").unwrap();
    if !home.lock(&index) {
        return not_measured(&index);
    }
    let said = row(&home.doctor(&[]), "MEMORY.md index");
    assert!(said.starts_with("RED"), "the control failed: {said}");
    assert!(
        !said.contains("not text"),
        "an index this account may not read is given the repair for bytes that are not text: {said}"
    );
    assert!(said.contains("cannot read") && said.contains("grant"), "{said}");
}

#[test]
fn a_package_manifest_this_account_cannot_read_is_not_called_invalid_toml() {
    let mut home = Home::new("header-unread");
    let package = home.home().join("skills").join("held");
    std::fs::create_dir_all(&package).unwrap();
    let manifest = package.join("resolute.toml");
    std::fs::write(&manifest, "[contribution]\ntype = \"skill\"\n").unwrap();
    if !home.lock(&manifest) {
        return not_measured(&manifest);
    }
    let said = row(&home.doctor(&[]), "Package format");
    assert!(said.starts_with("RED"), "the control failed: {said}");
    assert!(
        !said.contains("not valid TOML"),
        "a manifest this account cannot read is called a syntax error: {said}"
    );
    assert!(said.contains("could not be read") && said.contains("operator"), "{said}");
}

#[test]
fn the_license_class_advice_readds_the_model_it_tells_the_operator_to_remove() {
    for id in ["local/sample", "local/space's sample"] {
    let home = Home::new("class-advice");
    let model = home.home().join("models").join(id);
    std::fs::create_dir_all(&model).unwrap();
    std::fs::write(model.join("manifest.toml"), format!("[model]\nid = {id:?}\nname = \"Local sample\"\nbackend = \"openai_compat\"\nlicense_class = \"unassigned\"\n\n[connection]\nconfig_key = \"ollama\"\n\n[context]\nwindow = 128000\n\n[capabilities]\ninstruction_tier = \"high\"\n")).unwrap();
    let advice = row(&home.doctor(&[]), "License class");
    assert!(advice.contains("unassigned") && advice.contains(id), "the control failed: doctor did not see the unassigned model: {advice}");
    let said = advice.split('`').find(|part| part.starts_with("resolute models add ") || part.starts_with("--license-class")).expect("doctor names a re-add command");
    let command = if said.starts_with("--") { format!("resolute models add {said}") } else { said.to_string() }.replace("<class>", "own");
    let removed = Command::new(BIN).args(["models", "remove", id]).env("RESOLUTE_HOME", home.home()).current_dir(home.root.join("project")).output().unwrap();
    assert!(removed.status.success(), "the control failed: the model was not removed: {}", String::from_utf8_lossy(&removed.stderr));
    let restored = Command::new("sh").arg("-c").arg(command.replacen("resolute", "\"$RESOLUTE_TEST_BINARY\"", 1)).env("RESOLUTE_TEST_BINARY", BIN).env("RESOLUTE_HOME", home.home()).current_dir(home.root.join("project")).output().unwrap();
    assert!(restored.status.success(), "doctor's re-add advice is refused: {}", String::from_utf8_lossy(&restored.stderr));
    let (installed, failures) = resolute::gateway::store::scan(&home.home().join("models"));
    assert!(failures.is_empty(), "{failures:?}");
    assert!(installed.iter().any(|entry| entry.manifest.id == id && entry.manifest.config_key == "ollama" && entry.manifest.license_class == "own"), "the advice re-added a different model or provider");
    }
    let manual = include_str!("../docs/manual.md");
    assert!(manual.contains("resolute models add --backend <provider> --id <id> --license-class <class>"), "the manual's license-class command omits required arguments");
}
