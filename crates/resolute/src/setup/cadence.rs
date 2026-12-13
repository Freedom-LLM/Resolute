use std::io;

use super::prompt::Prompt;
use crate::storage::Layout;
use crate::storage::perms::{Class, Policy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Scripted,
    Agent,
}

impl Phase {
    pub fn sentence(self, model: Option<&str>) -> String {
        self.sentence_starting(model, "`resolute run`")
    }

    pub fn sentence_starting(self, model: Option<&str>, start: &str) -> String {
        match self {
            Phase::Scripted => "Setup walkthrough (a script, not the agent; no model running)."
                .to_string(),
            Phase::Agent => match model {
                Some(model) => {
                    format!(
                        "Setup finished. Model `{model}` written to config.toml. Start: cd to the project folder (e.g. `mkdir -p ~/my-project && cd ~/my-project`), then {start}."
                    )
                }
                None => "Setup stopped before a model was configured. Set: resolute setup model"
                    .to_string(),
            },
        }
    }
}

pub fn start_command(
    path: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> String {
    command_line("run", path, exe, home)
}

pub fn command_line(
    sub: &str,
    path: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> String {
    match placement(path, exe, home) {
        Placement::OnPath => format!("`resolute {sub}`"),
        Placement::OffPath { program, repair } => {
            format!("`{program} {sub}` (`resolute` alone is not on this shell's PATH{repair})")
        }
    }
}

pub enum Placement {
    OnPath,
    OffPath { program: String, repair: String },
}

pub fn placement(
    path: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> Placement {
    let Some(exe) = exe else {
        return Placement::OnPath;
    };
    let Some(dir) = exe.parent() else {
        return Placement::OnPath;
    };
    let found_on_path = path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .any(|entry| {
            entry == dir
                || entry
                    .join("resolute")
                    .canonicalize()
                    .is_ok_and(|named| exe.canonicalize().is_ok_and(|running| named == running))
        });
    if found_on_path {
        return Placement::OnPath;
    }
    let shown = |at: &std::path::Path| match home.and_then(|home| at.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => at.display().to_string(),
    };
    let added_at_login = home.is_some_and(|home| dir == home.join(".local/bin") || dir == home.join("bin"));
    let repair = if added_at_login {
        format!(
            " yet; a new login shell adds {} on Ubuntu and Debian, elsewhere add it to PATH",
            shown(dir)
        )
    } else {
        format!("; add {} to PATH", shown(dir))
    };
    Placement::OffPath { program: shown(exe), repair }
}

pub struct Step {
    pub id: &'static str,
    pub title: &'static str,
}

pub static STEPS: &[Step] = &[
    Step {
        id: "model",
        title: "the model endpoint and its key",
    },
    Step {
        id: "systemd",
        title: "running Resolute at login",
    },
    Step {
        id: "doctor",
        title: "the health check",
    },
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    pub version: String,
    pub done: Vec<String>,
    pub handed_off: bool,
}

impl Marker {
    pub fn read(layout: &Layout) -> Marker {
        Marker::read_checked(layout).unwrap_or_default()
    }

    pub fn read_checked(layout: &Layout) -> Result<Marker, String> {
        let path = layout.setup_marker();
        let text = match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Marker::default()),
            Err(err) => return Err(format!("{} could not be read ({err})", path.display())),
        };
        let doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|err| format!("{} could not be read as a setup record ({err})", path.display()))?;
        Ok(Marker {
            version: doc
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            done: doc
                .get("done")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            handed_off: doc
                .get("handed_off")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        })
    }

    pub fn write(&self, layout: &Layout, policy: Policy) -> io::Result<()> {
        let mut doc = toml_edit::DocumentMut::new();
        doc["version"] = toml_edit::value(self.version.as_str());
        let mut done = toml_edit::Array::new();
        for id in &self.done {
            done.push(id.as_str());
        }
        doc["done"] = toml_edit::value(done);
        doc["handed_off"] = toml_edit::value(self.handed_off);
        crate::storage::atomic::update(
            &layout.setup_marker(),
            policy,
            Class::Data,
            |_held| {
                Ok((
                    format!("# Written by Minuteman's setup walkthrough.\n{doc}"),
                    (),
                ))
            },
        )
    }

    pub fn has(&self, id: &str) -> bool {
        self.done.iter().any(|done| done == id)
    }

    pub fn is_complete(&self) -> bool {
        STEPS.iter().all(|step| self.has(step.id))
    }

    fn record(&mut self, id: &str) {
        if !self.has(id) {
            self.done.push(id.to_string());
        }
    }
}

pub struct Done {
    pub outcome: super::Outcome,
    pub marker: Marker,
}

pub fn run(
    p: &mut dyn Prompt,
    env: &mut super::Env<'_>,
    version: &str,
    rerun: bool,
) -> io::Result<Option<Done>> {
    let mut marker = Marker::read(env.layout);
    if marker.is_complete() && !rerun {
        return Ok(None);
    }

    p.say("");
    p.say("Minuteman - Resolute's setup walkthrough");
    p.say(&Phase::Scripted.sentence(None));
    p.say("");

    if !marker.done.is_empty() && !marker.is_complete() {
        p.say(&resumed_sentence(&marker));
        p.say("");
    }

    let outcome = super::run(p, env, super::Which::All)?;

    if outcome.model.is_some() || outcome.model_skipped {
        marker.record("model");
    }
    if outcome.systemd.is_some() {
        marker.record("systemd");
    }
    if outcome.report.is_some() {
        marker.record("doctor");
    }

    let model = outcome.model.as_ref().map(|m| m.model_id.clone());
    marker.handed_off = model.is_some();
    marker.version = version.to_string();
    marker.write(env.layout, env.policy)?;

    p.say("");
    match super::existing_model(env.layout) {
        Err(_) if model.is_none() && !outcome.model_skipped => p.say(
            "Configuration does not load; model state unknown. Fix: resolute config check, then resolute setup",
        ),
        _ => p.say(&Phase::Agent.sentence_starting(
            model.as_deref(),
            &start_command(
                std::env::var_os("PATH").as_deref(),
                std::env::current_exe().ok().as_deref(),
                std::env::var_os("HOME").as_deref().map(std::path::Path::new),
            ),
        )),
    }
    p.say(&format!(
        "Configuration file: {}",
        env.layout.config().display()
    ));
    if !marker.is_complete() {
        p.say(&format!(
            "Not set up yet: {}. Continue: resolute setup",
            remaining(&marker)
        ));
    }

    Ok(Some(Done { outcome, marker }))
}

fn resumed_sentence(marker: &Marker) -> String {
    let done: Vec<&str> = STEPS
        .iter()
        .filter(|s| marker.has(s.id))
        .map(|s| s.title)
        .collect();
    format!(
        "Resuming. Done: {}.",
        done.join(", ")
    )
}

fn remaining(marker: &Marker) -> String {
    STEPS
        .iter()
        .filter(|s| !marker.has(s.id))
        .map(|s| s.title)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn doctor_state(layout: &Layout) -> (crate::cli::doctor::Status, String) {
    use crate::cli::doctor::Status;
    let marker = match Marker::read_checked(layout) {
        Ok(marker) => marker,
        Err(why) => {
            return (
                Status::Yellow,
                format!("{why}; answered steps unknown. Run: resolute setup"),
            );
        }
    };
    if marker.is_complete() {
        return (Status::Green, "complete".to_string());
    }
    if marker.done.is_empty() {
        return (
            Status::Yellow,
            "never run. Run: resolute setup".to_string(),
        );
    }
    (
        Status::Yellow,
        format!("stopped part-way; to do: {}", remaining(&marker)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "cadence-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_product_says_which_phase_is_running() {
        let scripted = Phase::Scripted.sentence(None);
        assert!(scripted.contains("script"), "{scripted}");
        assert!(scripted.contains("not the agent"), "{scripted}");
        assert!(
            !scripted.to_lowercase().contains("agent is"),
            "the scripted phase called itself the agent: {scripted}"
        );

        let handed = Phase::Agent.sentence(Some("gpt-oss-120b"));
        assert!(handed.contains("gpt-oss-120b"), "{handed}");
        assert!(
            !handed.contains("is now running"),
            "the closing line claims the product is running when setup does not start it: {handed}"
        );
        assert!(
            handed.contains("resolute run"),
            "the closing line must tell the operator how to start a session: {handed}"
        );
        assert!(
            !handed.contains("is configured") && !handed.contains("Setup is complete"),
            "the closing line calls the model configured on the strength of a name having been typed: {handed}"
        );
        assert!(handed.contains("written to config.toml"), "{handed}");

        let none = Phase::Agent.sentence(None);
        assert!(!none.contains("running on"), "{none}");
        assert!(none.contains("resolute setup model"), "{none}");
    }

    #[test]
    fn the_closing_line_names_the_installed_path_where_resolute_is_not_on_path() {
        let home = std::path::Path::new("/home/stranger");
        let exe = home.join(".local/bin/resolute");
        let elsewhere = std::ffi::OsString::from("/usr/local/bin:/usr/bin:/bin");
        let start = start_command(Some(&elsewhere), Some(&exe), Some(home));
        let line = Phase::Agent.sentence_starting(Some("qwen2.5-7b-instruct"), &start);
        assert!(
            line.contains("`~/.local/bin/resolute run`") && line.contains("not on this shell's PATH") && line.contains("new login shell"),
            "with ~/.local/bin off PATH, the closing line tells the operator to type a command this shell cannot find: {line}"
        );
        let on_path = std::ffi::OsString::from("/usr/bin:/home/stranger/.local/bin");
        let start = start_command(Some(&on_path), Some(&exe), Some(home));
        assert_eq!(start, "`resolute run`", "with ~/.local/bin on PATH, the closing line should say `resolute run`");
        let outside = std::path::Path::new("/opt/resolute/bin/resolute");
        let custom = start_command(Some(&elsewhere), Some(outside), Some(home));
        assert!(
            custom.contains("`/opt/resolute/bin/resolute run`") && custom.contains("add /opt/resolute/bin to PATH"),
            "a binary outside the home is not named by its full path with its directory to add: {custom}"
        );
        assert!(
            !custom.contains("new login shell"),
            "a login shell adds only ~/.local/bin and ~/bin to PATH on Ubuntu and Debian, and the line says it adds {custom}"
        );
        let elsewhere_in_home = home.join("tools/resolute");
        assert!(
            !start_command(Some(&elsewhere), Some(&elsewhere_in_home), Some(home)).contains("new login shell"),
            "a directory in the home that no skeleton profile adds was said to be added by a login shell"
        );
        assert_eq!(start_command(Some(&elsewhere), None, Some(home)), "`resolute run`");
    }

    #[test]
    fn the_marker_survives_a_restart_and_names_what_is_left() {
        let dir = tmp("marker");
        let layout = Layout::at(&dir);
        let policy = Policy::default();

        let mut marker = Marker::default();
        marker.record("model");
        marker.version = "0.8.2-RC1".into();
        marker.write(&layout, policy).unwrap();

        let read = Marker::read(&layout);
        assert_eq!(read, marker);
        assert!(!read.is_complete());
        assert!(read.has("model"));
        assert!(
            remaining(&read).starts_with(
                STEPS
                    .iter()
                    .find(|step| !read.has(step.id))
                    .expect("a step still to do")
                    .title
            ),
            "the steps still to do do not open with the first one that is not done: {}",
            remaining(&read)
        );

        let sentence = resumed_sentence(&read);
        assert!(sentence.contains("model endpoint"), "{sentence}");
        assert!(
            remaining(&read).contains("health check"),
            "{}",
            remaining(&read)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_absent_or_corrupt_marker_is_a_fresh_one_rather_than_an_error() {
        let dir = tmp("corrupt");
        let layout = Layout::at(&dir);
        assert_eq!(Marker::read(&layout), Marker::default());

        std::fs::write(layout.setup_marker(), "this is not toml [[[").unwrap();
        assert_eq!(
            Marker::read(&layout),
            Marker::default(),
            "a corrupt marker must not stop setup"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_tells_the_operator_the_walkthrough_stopped_part_way() {
        use crate::cli::doctor::Status;
        let dir = tmp("doctor");
        let layout = Layout::at(&dir);
        let policy = Policy::default();

        let (status, detail) = doctor_state(&layout);
        assert_eq!(status, Status::Yellow);
        assert!(detail.contains("never run"), "{detail}");

        let mut marker = Marker::default();
        marker.record("model");
        marker.write(&layout, policy).unwrap();
        let (status, detail) = doctor_state(&layout);
        assert_eq!(status, Status::Yellow);
        assert!(detail.contains("stopped part-way"), "{detail}");
        assert!(detail.contains("health check"), "{detail}");

        for step in STEPS {
            marker.record(step.id);
        }
        marker.write(&layout, policy).unwrap();
        let (status, detail) = doctor_state(&layout);
        assert_eq!(status, Status::Green, "{detail}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct NoSystemd;

    impl crate::setup::systemd::SystemdHost for NoSystemd {
        fn detected(&self) -> bool {
            false
        }
        fn binary_path(&self) -> std::path::PathBuf {
            std::path::PathBuf::new()
        }
        fn enable(&self, _: &std::path::Path, _units: &[String], _start_now: bool) -> Result<(), String> {
            Err("no systemd here".into())
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            false
        }
    }

    struct NothingLocal;

    impl crate::setup::model::OllamaSource for NothingLocal {
        fn installed_models(&self) -> Option<Vec<String>> {
            None
        }
    }

    struct NoDaemon;

    impl crate::setup::doctor::DaemonStatus for NoDaemon {
        fn running(&self) -> bool {
            false
        }
    }

    #[test]
    fn setup_systemd_on_a_host_without_a_user_manager_says_nothing_was_written() {
        let dir = tmp("systemd-absent");
        let layout = Layout::at(&dir);
        crate::setup::silent::run(&layout, Policy::default()).unwrap();
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = crate::setup::Env {
            layout: &layout,
            policy: Policy::default(),
            probe: &mut probe,
            ollama: &NothingLocal,
            host: &NoSystemd,
            daemon: &NoDaemon,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        let ran = crate::setup::run(&mut prompt, &mut env, crate::setup::Which::Systemd);
        let said = prompt.output();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ran.unwrap().systemd, Some(crate::setup::systemd::Step2::NoSystemd), "the control failed: {said}");
        assert!(said.contains("no unit was written") && said.contains("resolute daemon start"), "`resolute setup systemd` on a host without a user manager wrote nothing and said nothing: {said:?}");
    }

    #[test]
    fn a_skipped_model_step_is_remembered_as_answered() {
        let dir = tmp("skipped");
        let layout = Layout::at(&dir);
        crate::setup::silent::run(&layout, Policy::default()).unwrap();
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = crate::setup::Env {
            layout: &layout,
            policy: Policy::default(),
            probe: &mut probe,
            ollama: &NothingLocal,
            host: &NoSystemd,
            daemon: &NoDaemon,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let mut prompt = crate::setup::prompt::Scripted::new(&["skip"]);
        run(&mut prompt, &mut env, "0.8.2-RC1", false).unwrap();
        let marker = Marker::read(&layout);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            marker.has("model"),
            "the operator skipped the model step and it was not recorded, so every later run opens the walkthrough again"
        );
        assert!(marker.is_complete(), "a walkthrough every step of which was answered is not complete: {:?}", marker.done);
    }

    #[test]
    fn a_configuration_that_does_not_load_is_not_closed_as_no_model_configured() {
        let dir = tmp("unread-config");
        let layout = Layout::at(&dir);
        crate::setup::silent::run(&layout, Policy::default()).unwrap();
        std::fs::write(layout.config(), "[model]\nbackend = \"custom\"\nid = \"kept/model\"\n\n[dashboard\n").unwrap();
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = crate::setup::Env {
            layout: &layout,
            policy: Policy::default(),
            probe: &mut probe,
            ollama: &NothingLocal,
            host: &NoSystemd,
            daemon: &NoDaemon,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        let ran = run(&mut prompt, &mut env, "0.8.2-RC1", false);
        let said = prompt.output();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ran.is_ok(), "{:?}\n{said}", ran.err());
        assert!(said.contains("does not load"), "the control failed: step 1 did not say the configuration does not load:\n{said}");
        let closing = said.lines().rev().skip_while(|line| !line.contains("Configuration file: ")).nth(1).unwrap_or_default();
        assert!(
            !closing.contains("stopped before a model was configured"),
            "a configuration setup could not read, holding a model, is closed as no model configured:\n{said}"
        );
        assert!(closing.contains("config check"), "{closing}\n---\n{said}");
    }

    #[test]
    fn the_marker_never_carries_a_secret() {
        let dir = tmp("nosecret");
        let layout = Layout::at(&dir);
        let mut marker = Marker::default();
        for step in STEPS {
            marker.record(step.id);
        }
        marker.version = "0.8.2-RC1".into();
        marker.write(&layout, Policy::default()).unwrap();

        let text = std::fs::read_to_string(layout.setup_marker()).unwrap();
        for step in STEPS {
            assert!(text.contains(step.id), "{text}");
        }
        for word in ["api_key", "token", "secret", "password"] {
            assert!(!text.contains(word), "the marker mentions `{word}`: {text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn setup_markers_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.setup_marker(), || Marker::read_checked(&layout).map(|_| ()))
        });
    }
}
