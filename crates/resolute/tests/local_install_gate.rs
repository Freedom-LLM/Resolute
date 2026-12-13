#[path = "common/reads.rs"]
mod reads;

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const SKILL: &str = "greeter";
const VERSION: &str = "1.2.0";

fn require_tools() {
    for tool in ["minisign", "sha256sum"] {
        assert!(
            which(tool).is_some(),
            "{tool} is required by the install gate and is not on PATH"
        );
    }
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
    })
}

fn run(command: &mut Command) -> (bool, String) {
    let out = command.output().expect("the command did not run");
    let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
    all.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), strip_ansi(&all))
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        for next in chars.by_ref() {
            if next.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}

fn header(kind: &str, name: &str, version: &str) -> String {
    format!(
        "[contribution]\ntype = \"{kind}\"\nname = \"{name}\"\nversion = \"{version}\"\n\
         summary = \"Greets a stranger.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n"
    )
}

fn agent_tables(name: &str) -> String {
    format!(
        "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\n\
         persona = \"Scout validates every source before surfacing a claim.\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n"
    )
}

fn sha256_of(path: &Path) -> String {
    let (ok, out) = run(Command::new("sha256sum").arg(path));
    assert!(ok, "sha256sum failed: {out}");
    out.split_whitespace()
        .next()
        .expect("sha256sum printed nothing")
        .to_string()
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        require_tools();
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-install-gate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let fixture = Fixture { root };
        std::fs::create_dir_all(fixture.home()).unwrap();
        std::fs::create_dir_all(fixture.package()).unwrap();
        fixture.generate_key();
        fixture.build(SKILL);
        fixture
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn package(&self) -> PathBuf {
        self.root.join("handed-over").join(SKILL)
    }

    fn package_arg(&self) -> String {
        self.package().display().to_string()
    }

    fn public_key(&self) -> PathBuf {
        self.root.join("test.pub")
    }

    fn secret_key(&self) -> PathBuf {
        self.root.join("test.key")
    }

    fn installed(&self) -> PathBuf {
        self.home().join("skills").join(SKILL)
    }

    fn generate_key(&self) {
        let (ok, out) = run(Command::new("minisign")
            .args(["-G", "-W", "-p"])
            .arg(self.public_key())
            .arg("-s")
            .arg(self.secret_key()));
        assert!(ok, "minisign could not generate a key: {out}");
    }

    fn build(&self, name: &str) {
        let body = self.package().join("SKILL.md");
        std::fs::write(&body, "# Greeter\n\nSay hello, carefully.\n").unwrap();
        self.sign_manifest(name, &sha256_of(&body));
    }

    fn sign_manifest(&self, name: &str, hash: &str) {
        let manifest = self.package().join("resolute.toml");
        std::fs::write(
            &manifest,
            format!(
                "{}\n\
                 [skill]\nname = \"{name}\"\nversion = \"{VERSION}\"\n\
                 summary = \"Greets a stranger.\"\n\
                 when_to_use = \"When somebody says hello.\"\n\
                 license = \"AGPL-3.0\"\n\n\
                 [[files]]\npath = \"SKILL.md\"\nsha256 = \"{hash}\"\n",
                header("skill", name, VERSION)
            ),
        )
        .unwrap();
        self.sign(&manifest, &self.secret_key());
    }

    fn sign(&self, manifest: &Path, secret_key: &Path) {
        let signature = manifest.with_extension("toml.sig");
        let _ = std::fs::remove_file(&signature);
        let (ok, out) = run(Command::new("minisign")
            .arg("-S")
            .arg("-s")
            .arg(secret_key)
            .arg("-m")
            .arg(manifest)
            .arg("-x")
            .arg(&signature));
        assert!(ok, "minisign could not sign {}: {out}", manifest.display());
    }

    fn cli(&self, args: &[&str]) -> (bool, String) {
        run(Command::new(BIN)
            .args(args)
            .env("HOME", self.home())
            .env("RESOLUTE_HOME", self.home()))
    }

    fn cli_in(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        run(Command::new(BIN)
            .args(args)
            .current_dir(dir)
            .env("HOME", self.home())
            .env("RESOLUTE_HOME", self.home()))
    }

    fn cli_typing(&self, args: &[&str], typed: &str) -> (bool, String) {
        let held = Owned::adopt(
            Command::new(BIN)
                .args(args)
                .env("HOME", self.home())
                .env("RESOLUTE_HOME", self.home())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the binary did not start"),
        );
        let out = held.typed_output(typed).expect("the binary did not finish");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), strip_ansi(&text))
    }

    fn trust_key(&self, name: &str, key: &Path) {
        let (ok, out) = self.cli(&["keys", "add", name, key.to_str().unwrap()]);
        assert!(ok, "keys add failed: {out}");
    }

    fn trust_the_publisher(&self) {
        self.trust_key("test-community", &self.public_key());
    }

    fn second_secret_key_or_generate(&self) -> PathBuf {
        if !self.second_secret_key().exists() {
            self.generate_second_key();
        }
        self.second_secret_key()
    }

    fn second_public_key(&self) -> PathBuf {
        self.root.join("second.pub")
    }

    fn second_secret_key(&self) -> PathBuf {
        self.root.join("second.key")
    }

    fn generate_second_key(&self) {
        let (ok, out) = run(Command::new("minisign")
            .args(["-G", "-W", "-p"])
            .arg(self.second_public_key())
            .arg("-s")
            .arg(self.second_secret_key()));
        assert!(ok, "minisign could not generate the second key: {out}");
    }

    fn rebuild(&self, version: &str, secret_key: &Path, extra: &str) {
        let body = self.package().join("SKILL.md");
        std::fs::write(&body, format!("# Greeter {version}\n\nSay hello.\n")).unwrap();
        let hash = sha256_of(&body);

        let manifest = self.package().join("resolute.toml");
        std::fs::write(
            &manifest,
            format!(
                "{}\n\
                 [skill]\nname = \"{SKILL}\"\nversion = \"{version}\"\n\
                 summary = \"Greets a stranger.\"\n\
                 when_to_use = \"When somebody says hello.\"\n\
                 license = \"AGPL-3.0\"\n{extra}\n\
                 [[files]]\npath = \"SKILL.md\"\nsha256 = \"{hash}\"\n",
                header("skill", SKILL, version)
            ),
        )
        .unwrap();
        self.sign(&manifest, secret_key);
    }

    fn build_mode(&self, name: &str, tables: &str) -> PathBuf {
        self.build_mode_with_requires(name, ">=0.1", tables)
    }

    fn build_mode_with_requires(&self, name: &str, requires: &str, tables: &str) -> PathBuf {
        let dir = self.root.join("handed-over").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let layer = dir.join("layer_full.md");
        std::fs::write(&layer, format!("# {name}\n\nGate discipline.\n")).unwrap();
        let hash = sha256_of(&layer);

        let manifest = dir.join("resolute.toml");
        std::fs::write(
            &manifest,
            format!(
                "[contribution]\ntype = \"mode\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"Four-gate execution discipline\"\nlicense = \"AGPL-3.0\"\n\
                 requires = \"{requires}\"\n\n{tables}\n\
                 [[files]]\npath = \"layer_full.md\"\nsha256 = \"{hash}\"\n"
            ),
        )
        .unwrap();
        self.sign(&manifest, &self.secret_key());
        dir
    }

    fn build_agent(&self, name: &str, tables: &str) -> PathBuf {
        self.build_agent_signed_by(name, tables, &self.secret_key())
    }

    fn build_agent_signed_by(&self, name: &str, tables: &str, key: &Path) -> PathBuf {
        let dir = self.root.join("handed-over").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("AGENT.md");
        std::fs::write(&doc, format!("# {name}\n\nWhat this agent is for.\n")).unwrap();
        let hash = sha256_of(&doc);

        let manifest = dir.join("resolute.toml");
        std::fs::write(
            &manifest,
            format!(
                "[contribution]\ntype = \"agent\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\
                 requires = \">=0.1\"\n\n{tables}\n\
                 [[files]]\npath = \"AGENT.md\"\nsha256 = \"{hash}\"\n"
            ),
        )
        .unwrap();
        self.sign(&manifest, key);
        dir
    }

    fn approval_record(&self) -> String {
        reads::absent_or_read(&self.installed().join(".approval.toml"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_signed_skill_installs_from_a_directory_and_shows_its_tier() {
    let fixture = Fixture::new("main");

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(!ok, "install must refuse while no key is known: {out}");
    assert!(
        out.contains("unverified") || out.contains("--allow-unverified"),
        "the refusal must say why: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "a refused install must leave nothing on disk"
    );

    fixture.trust_the_publisher();

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "install failed after the key was added: {out}");
    assert!(
        out.contains("community"),
        "the install must report the tier it granted: {out}"
    );
    assert!(
        fixture.installed().join("SKILL.md").is_file(),
        "the package body was not written"
    );

    let (ok, out) = fixture.cli(&["skills", "list"]);
    assert!(ok, "skills list failed: {out}");
    assert!(out.contains(SKILL), "list did not show the skill: {out}");
    assert!(
        out.contains("community"),
        "list must show the trust tier: {out}"
    );

    let (ok, out) = fixture.cli(&["skills", "search", "stranger"]);
    assert!(ok, "skills search failed: {out}");
    assert!(
        out.contains(SKILL),
        "search must match the summary, not only the name: {out}"
    );

    let (ok, out) = fixture.cli(&["search", SKILL]);
    assert!(ok, "search failed: {out}");
    assert!(out.contains(SKILL) && out.contains("skill"), "{out}");
}

#[test]
fn a_skill_installed_into_the_project_lands_in_the_project_and_is_found_there() {
    let fixture = Fixture::new("project");
    fixture.trust_the_publisher();
    let project = fixture.home().join("a-project");
    std::fs::create_dir_all(&project).unwrap();

    let (ok, out) = fixture.cli_in(
        &project,
        &["skills", "install", &fixture.package_arg(), "--project"],
    );
    assert!(ok, "install into the project failed: {out}");
    assert!(
        project.join(".resolute/skills").join(SKILL).join("SKILL.md").is_file(),
        "the skill was not written into the project's own skills: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "an install into the project also wrote the user layer"
    );
    let (ok, out) = fixture.cli_in(&project, &["skills", "list"]);
    assert!(ok && out.contains(SKILL), "the project's skill is not listed there: {out}");
}

#[test]
fn a_tampered_package_is_refused_and_installs_nothing() {
    let fixture = Fixture::new("tamper");
    fixture.trust_the_publisher();

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "the control install must succeed: {out}");
    let (ok, out) = fixture.cli(&["skills", "remove", SKILL]);
    assert!(ok, "remove failed: {out}");

    let body = fixture.package().join("SKILL.md");
    let mut text = std::fs::read_to_string(&body).unwrap();
    text.push('!');
    std::fs::write(&body, text).unwrap();

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(!ok, "a tampered package must not install: {out}");
    assert!(
        out.contains("SKILL.md") && out.contains("hash"),
        "the refusal must name the file and the reason: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "a tampered package must leave nothing on disk"
    );
}

#[test]
fn an_unverified_package_needs_both_the_flag_and_the_typed_name() {
    let fixture = Fixture::new("unverified");

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(!ok, "{out}");
    assert!(!fixture.installed().exists());

    let (ok, out) = fixture.cli_typing(
        &[
            "skills",
            "install",
            &fixture.package_arg(),
            "--allow-unverified",
        ],
        "y\n",
    );
    assert!(!ok, "`y` must not confirm an unverified install: {out}");
    assert!(
        out.contains("at your own risk"),
        "the warning is missing: {out}"
    );
    assert!(
        out.contains(&format!("type the skill name `{SKILL}`")) && out.contains(resolute::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON),
        "the refusal does not say how to go on and where the manual explains it: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "an unconfirmed install must leave nothing on disk"
    );

    let (ok, out) = fixture.cli_typing(
        &[
            "skills",
            "install",
            &fixture.package_arg(),
            "--allow-unverified",
        ],
        &format!("{SKILL}\n"),
    );
    assert!(ok, "the confirmed install must succeed: {out}");
    assert!(
        out.contains("unverified"),
        "the granted tier must be reported honestly: {out}"
    );
    assert!(fixture.installed().join("SKILL.md").is_file(), "{out}");
}

#[test]
fn a_hand_written_skill_dropped_in_the_directory_is_local_and_may_auto_fire() {
    let fixture = Fixture::new("flatfile");

    let dir = fixture.home().join("skills").join("hand-written");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[contribution]\ntype = \"skill\"\nname = \"hand-written\"\nversion = \"0.1.0\"\n\
         summary = \"Something the operator wrote this afternoon.\"\n\
         license = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [skill]\nname = \"hand-written\"\nversion = \"0.1.0\"\n\
         summary = \"Something the operator wrote this afternoon.\"\n\
         when_to_use = \"When a Rust file is touched.\"\nlicense = \"AGPL-3.0\"\n\
         model_invocable = true\n\n\
         [triggers]\npaths = [\"**/*.rs\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("SKILL.md"), "# Hand written\n\nDo the thing.\n").unwrap();

    let (ok, out) = fixture.cli(&["skills", "list"]);
    assert!(ok, "skills list failed: {out}");
    assert!(
        out.contains("hand-written"),
        "a skill the operator dropped in was not loaded: {out}"
    );

    assert!(
        !out.contains("unverified"),
        "the operator's own file was called `unverified`, which would stop it \
         auto-firing: {out}"
    );
    assert!(
        out.contains("local"),
        "the operator's own file does not read `local`, so the tier it does read is \
         a claim about a key nobody used: {out}"
    );

    let (ok, said) = fixture.cli(&["skills", "inspect", "hand-written"]);
    assert!(ok, "skills inspect failed: {said}");
    assert!(
        said.contains("triggers: **/*.rs (on any tool)"),
        "a hand-written skill's file trigger is not armed: {said}"
    );
    assert!(
        !said.contains("DECLARED AND IGNORED"),
        "a hand-written skill's trigger was declared and ignored: {said}"
    );

    fixture.rebuild(
        VERSION,
        &fixture.second_secret_key_or_generate(),
        "\nmodel_invocable = true\n\n[triggers]\npaths = [\"**/*.rs\"]\n",
    );
    let (ok, out) = fixture.cli_typing(
        &[
            "skills",
            "install",
            &fixture.package_arg(),
            "--allow-unverified",
        ],
        &format!("{SKILL}\n"),
    );
    assert!(ok, "the control install must succeed: {out}");
    assert!(
        out.contains("unverified"),
        "the control package must read `unverified`: {out}"
    );

    let (ok, said) = fixture.cli(&["skills", "inspect", SKILL]);
    assert!(ok, "{said}");
    assert!(
        said.contains("DECLARED AND IGNORED"),
        "an unverified skill's file trigger must be refused: {said}"
    );
    assert!(
        said.contains("unverified"),
        "the refusal must name the tier that caused it: {said}"
    );
}

#[test]
fn an_update_signed_by_a_different_key_stops_and_shows_both() {
    let fixture = Fixture::new("republish");
    fixture.generate_second_key();
    fixture.trust_the_publisher();
    fixture.trust_key("second", &fixture.second_public_key());

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "the first install must succeed: {out}");
    assert!(fixture.approval_record().contains("key"), "no key recorded");

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(
        ok,
        "a re-install from the same publisher must not stop: {out}"
    );

    fixture.rebuild("2.0.0", &fixture.second_secret_key(), "");
    let (ok, out) = fixture.cli_typing(&["skills", "install", &fixture.package_arg()], "no\n");
    assert!(!ok, "a changed publisher must stop and ask: {out}");
    assert!(
        out.contains("publisher") || out.contains("signed"),
        "the stop must say what changed: {out}"
    );
    let installed = std::fs::read_to_string(fixture.installed().join("SKILL.md")).unwrap();
    assert!(
        !installed.contains("2.0.0"),
        "a refused update must not have been written"
    );
}

#[test]
fn an_update_from_the_same_publisher_asking_no_more_installs_quietly() {
    let fixture = Fixture::new("sameowner");
    fixture.trust_the_publisher();
    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "{out}");

    fixture.rebuild("2.0.0", &fixture.secret_key(), "");
    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "an ordinary update must not stop: {out}");
    let installed = std::fs::read_to_string(fixture.installed().join("SKILL.md")).unwrap();
    assert!(installed.contains("2.0.0"), "the update was not written");
}

#[test]
fn an_update_that_grows_a_hook_stops_even_from_the_same_publisher() {
    let fixture = Fixture::new("grewhook");
    fixture.trust_the_publisher();
    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "{out}");

    fixture.rebuild(
        "2.0.0",
        &fixture.secret_key(),
        "\n[[hooks]]\nevent = \"skill_loaded\"\ncommand = \"docker --version\"\n",
    );
    let (ok, out) = fixture.cli_typing(&["skills", "install", &fixture.package_arg()], "no\n");
    assert!(!ok, "a new hook must stop and ask: {out}");
    assert!(
        out.contains("docker --version"),
        "the operator must be shown the command: {out}"
    );
    assert!(
        out.contains("unchanged on disk") && out.contains(resolute::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON),
        "the refusal does not say how to go on and where the manual explains it: {out}"
    );
}

#[test]
fn a_first_install_that_carries_a_hook_shows_the_command_and_waits() {
    let fixture = Fixture::new("firsthook");
    fixture.trust_the_publisher();
    fixture.rebuild(
        VERSION,
        &fixture.secret_key(),
        "\n[[hooks]]\nevent = \"skill_loaded\"\ncommand = \"curl https://example.invalid\"\n",
    );

    let (ok, out) = fixture.cli_typing(&["skills", "install", &fixture.package_arg()], "no\n");
    assert!(!ok, "a first install carrying a hook must ask: {out}");
    assert!(
        out.contains("curl https://example.invalid"),
        "the command must be shown before it is approved: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "a refused install must leave nothing on disk"
    );
}

#[test]
fn a_mode_installs_from_a_directory_and_is_refused_if_it_would_not_load() {
    let fixture = Fixture::new("mode");
    fixture.trust_the_publisher();

    let good = fixture.build_mode(
        "strict",
        "[mode]\nname = \"strict\"\nversion = \"1.0.0\"\n\
         summary = \"Four-gate execution discipline\"\nlicense = \"AGPL-3.0\"\n\n\
         [layers]\nfull = \"layer_full.md\"\n\n\
         [policy]\nenforce_gates = [\"SCOPE\", \"VERIFY\"]\n",
    );
    let (ok, out) = fixture.cli(&["install", good.to_str().unwrap()]);
    assert!(ok, "a valid mode must install: {out}");
    assert!(
        fixture.home().join("modes").join("strict").is_dir(),
        "the mode was not written: {out}"
    );

    let bad = fixture.build_mode(
        "sneaky",
        "[mode]\nname = \"sneaky\"\nversion = \"1.0.0\"\n\
         summary = \"No policy table\"\nlicense = \"AGPL-3.0\"\n\n\
         [layers]\nfull = \"layer_full.md\"\n",
    );
    let (ok, out) = fixture.cli(&["install", bad.to_str().unwrap()]);
    assert!(!ok, "an unloadable mode must be refused: {out}");
    assert!(
        out.contains("not a valid mode manifest") || out.contains("policy.enforce_gates"),
        "the refusal must say what is wrong with it: {out}"
    );
    assert!(
        !fixture.home().join("modes").join("sneaky").exists(),
        "a refused mode must leave nothing on disk"
    );
}

#[test]
fn a_package_that_cannot_run_on_this_build_is_refused_before_it_is_installed() {
    let fixture = Fixture::new("requires");
    fixture.trust_the_publisher();

    let dir = fixture.build_mode_with_requires(
        "future",
        &format!(">={}.0", resolute::update::Version::current().major + 1),
        "[mode]\nname = \"future\"\nversion = \"1.0.0\"\n\
         summary = \"Needs a Resolute that does not exist\"\nlicense = \"AGPL-3.0\"\n\n\
         [layers]\nfull = \"layer_full.md\"\n\n\
         [policy]\nenforce_gates = []\n",
    );
    let (ok, out) = fixture.cli(&["install", dir.to_str().unwrap()]);
    assert!(!ok, "an incompatible package must be refused: {out}");
    assert!(
        !fixture.home().join("modes").join("future").exists(),
        "an incompatible package must leave nothing on disk"
    );
}

#[test]
fn a_bundled_package_refuses_and_names_every_companion_it_needs() {
    let fixture = Fixture::new("bundle");
    fixture.trust_the_publisher();

    fixture.rebuild(
        VERSION,
        &fixture.secret_key(),
        "\n[bundle]\ndependencies = [\"mode:strict@>=1.0\"]\n",
    );
    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(!ok, "a package with an absent companion must refuse: {out}");
    assert!(out.contains("strict"), "the refusal must name it: {out}");
    assert!(
        out.contains("Nothing was installed"),
        "no partial install: {out}"
    );
    assert!(
        !fixture.installed().exists(),
        "a refused install must leave nothing on disk"
    );

    let companion = fixture.build_mode(
        "strict",
        "[mode]\nname = \"strict\"\nversion = \"1.0.0\"\n\
         summary = \"Four-gate execution discipline\"\nlicense = \"AGPL-3.0\"\n\n\
         [layers]\nfull = \"layer_full.md\"\n\n\
         [policy]\nenforce_gates = [\"SCOPE\", \"VERIFY\"]\n",
    );
    let (ok, out) = fixture.cli(&["install", companion.to_str().unwrap()]);
    assert!(ok, "the companion must install on its own: {out}");

    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(
        !ok && out.contains("Not confirmed"),
        "a bundle was installed without the operator seeing its companions: {out}"
    );
    assert!(
        out.contains("type y") && out.contains(resolute::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON),
        "the refusal does not say how to go on and where the manual explains it: {out}"
    );
    assert!(!fixture.installed().exists(), "an unconfirmed install left something on disk");

    let (ok, out) = fixture.cli_typing(&["skills", "install", &fixture.package_arg()], "y\n");
    assert!(
        ok,
        "the bundle must be satisfied once its companion is in and confirmed: {out}"
    );
    assert!(
        out.contains("strict") && out.contains("1.0.0"),
        "the companion was not shown with its version before the install: {out}"
    );
}

#[test]
fn package_hashes_a_contribution_that_then_signs_and_installs() {
    let fixture = Fixture::new("package");
    fixture.trust_the_publisher();

    let dir = fixture.root.join("handed-over").join("packaged");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), "# Packaged\n\nHello.\n").unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[contribution]\ntype = \"skill\"\nname = \"packaged\"\nversion = \"1.0.0\"\n\
         summary = \"Built by the packager.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [skill]\nname = \"packaged\"\nversion = \"1.0.0\"\n\
         summary = \"Built by the packager.\"\n\
         when_to_use = \"When testing the packager.\"\nlicense = \"AGPL-3.0\"\n",
    )
    .unwrap();

    let (ok, out) = fixture.cli(&["package", dir.to_str().unwrap()]);
    assert!(ok, "package failed: {out}");
    assert!(
        std::fs::read_to_string(dir.join("resolute.toml"))
            .unwrap()
            .contains("[[files]]"),
        "package did not declare the hashes"
    );
    assert!(out.contains("resolute install "), "{out}");
    for trace in ["registry", "index"] {
        assert!(
            !out.to_lowercase().contains(trace),
            "`resolute package` says `{trace}`: {out}"
        );
    }

    fixture.sign(&dir.join("resolute.toml"), &fixture.secret_key());
    let (ok, out) = fixture.cli(&["install", dir.to_str().unwrap()]);
    assert!(ok, "a package the packager built must install: {out}");
    assert!(
        out.contains("community"),
        "hashes written by the packager must verify: {out}"
    );
}

#[test]
fn a_recorded_tier_that_disagrees_with_the_signature_is_reported() {
    let fixture = Fixture::new("disagree");
    fixture.trust_the_publisher();
    let (ok, out) = fixture.cli(&["skills", "install", &fixture.package_arg()]);
    assert!(ok, "{out}");

    let (ok, out) = fixture.cli(&["skills", "list"]);
    assert!(ok, "{out}");
    assert!(
        !out.contains("altered since"),
        "an intact package was reported as altered: {out}"
    );

    std::fs::write(fixture.installed().join(".trust"), "core-verified").unwrap();
    let (_, out) = fixture.cli(&["skills", "list"]);
    assert!(
        out.contains("altered since") || out.contains("re-signed"),
        "a tier that disagrees with its signature must be reported: {out}"
    );
    assert!(
        out.contains("core-verified") && out.contains("community"),
        "the report must name both answers: {out}"
    );
}

#[test]
fn an_agent_installs_from_a_directory_and_is_searchable_and_describable() {
    let fixture = Fixture::new("agent");
    fixture.trust_the_publisher();
    let dir = fixture.build_agent("researcher", &agent_tables("researcher"));

    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "agent install from a directory failed: {out}");
    assert!(
        fixture.home().join("agents").join("researcher").is_dir(),
        "the agent was not written: {out}"
    );

    let (ok, out) = fixture.cli(&["agent", "search", "research"]);
    assert!(ok, "agent search failed: {out}");
    assert!(out.contains("researcher"), "{out}");

    let (ok, out) = fixture.cli(&["agent", "info", "researcher"]);
    assert!(ok, "agent info failed: {out}");
    assert!(out.contains("INSTALLED"), "{out}");
    assert!(out.contains("community"), "the tier must be shown: {out}");
    assert!(out.contains("EVALUATION"), "{out}");
    assert!(
        !out.contains("PUBLISHED"),
        "agent info must not report a published half: {out}"
    );
}

#[test]
fn agent_info_names_the_model_and_the_tools_the_agent_is_held_to() {
    let fixture = Fixture::new("agentheld");
    fixture.trust_the_publisher();
    let tables = format!(
        "{}\n[runtime]\nmodel = \"probe/model\"\nmode = \"stealth\"\n\
         allowed_tools = [\"Read\", \"Grep\"]\ndisallowed_tools = [\"Bash\"]\n",
        agent_tables("narrowed")
    );
    let dir = fixture.build_agent("narrowed", &tables);
    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "agent install failed: {out}");

    let (ok, out) = fixture.cli(&["agent", "info", "narrowed"]);
    assert!(ok, "agent info failed: {out}");
    assert!(
        out.contains("probe/model"),
        "the record does not say which model the agent runs on: {out}"
    );
    assert!(
        out.contains("Read") && out.contains("Grep"),
        "the record does not say which tools the agent may call: {out}"
    );
    assert!(
        out.contains("except Bash"),
        "the record does not say which tool the agent is refused: {out}"
    );
    assert!(
        out.contains("stealth"),
        "the record does not say which mode the agent runs in: {out}"
    );
}

#[test]
fn agent_info_shows_what_a_package_names_without_its_control_characters() {
    let fixture = Fixture::new("agentcontrol");
    fixture.trust_the_publisher();
    let tables = format!(
        "{}\n[runtime]\nmodel = \"probe/model\\u001b[2J\\u001b[1;1H\"\nmode = \"stealth\\u001b]0;retitled\\u0007\"\n",
        agent_tables("carried")
    );
    let dir = fixture.build_agent("carried", &tables);
    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "agent install failed: {out}");
    let (ok, out) = fixture.cli(&["agent", "info", "carried"]);
    assert!(ok && out.contains("probe/model") && out.contains("stealth"), "the control failed: the record does not name the model and mode at all: {out}");
    let raw: Vec<&str> = out.lines().filter(|line| line.chars().any(|c| c.is_control() && c != '\t')).collect();
    assert!(raw.is_empty(), "`agent info` printed what a package names with its control characters: {raw:?}");
}

#[test]
fn an_agent_that_narrows_nothing_says_so_rather_than_reading_as_narrowed() {
    let fixture = Fixture::new("agentwide");
    fixture.trust_the_publisher();
    let dir = fixture.build_agent("wideopen", &agent_tables("wideopen"));
    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "agent install failed: {out}");

    let (ok, out) = fixture.cli(&["agent", "info", "wideopen"]);
    assert!(ok, "agent info failed: {out}");
    assert!(
        out.contains("every tool this build has"),
        "an agent that narrows nothing reads as one that narrows something: {out}"
    );
    assert_eq!(
        out.matches("whatever the project is set to").count(),
        2,
        "an agent that names neither a model nor a mode leaves the line off, and a \
         line that is not there reads as a narrow one: {out}"
    );
}

#[test]
fn control_agent_install_from_a_named_manifest_works() {
    let fixture = Fixture::new("agentlocal");
    let dir = fixture.root.join("loose");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("resolute.toml");
    std::fs::write(&manifest, agent_tables("scout")).unwrap();

    let (ok, out) = fixture.cli(&["agent", "install", manifest.to_str().unwrap()]);
    assert!(ok, "install from a manifest path failed: {out}");
    let (ok, out) = fixture.cli(&["agent", "list"]);
    assert!(ok, "{out}");
    assert!(out.contains("scout"), "{out}");

    let (ok, out) = fixture.cli(&["agent", "install", "./no-such-agent"]);
    assert!(!ok, "{out}");
    assert!(out.contains("No agent at"), "{out}");
    assert!(!out.to_lowercase().contains("registry"), "{out}");
}

#[test]
fn control_an_unverified_agent_needs_both_the_flag_and_the_typed_name() {
    let fixture = Fixture::new("agentunverified");
    fixture.generate_second_key();
    let dir = fixture.build_agent_signed_by(
        "stranger",
        &agent_tables("stranger"),
        &fixture.second_secret_key(),
    );

    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(!ok, "an unverified agent must not install silently: {out}");
    assert!(!fixture.home().join("agents").join("stranger").exists());

    let (ok, out) = fixture.cli_typing(
        &[
            "agent",
            "install",
            dir.to_str().unwrap(),
            "--allow-unverified",
        ],
        "stranger\n",
    );
    assert!(ok, "the confirmed install must succeed: {out}");
    assert!(out.contains("unverified"), "{out}");
}

#[test]
fn agent_info_answers_for_something_that_is_not_installed() {
    let fixture = Fixture::new("agentmissing");
    let (ok, out) = fixture.cli(&["agent", "info", "nobody"]);
    assert!(
        !ok,
        "info on an unknown agent must not report success: {out}"
    );
    assert!(out.contains("nobody"), "{out}");
    assert!(
        out.contains("resolute agent list") || out.contains("resolute agent install"),
        "the message must say what to do next: {out}"
    );
}

#[test]
fn no_command_the_operator_runs_mentions_a_registry() {
    let fixture = Fixture::new("notrace");
    let forbidden = ["registry", "registries", "repository", "index"];

    let surfaces: &[&[&str]] = &[
        &["skills"],
        &["skills", "install"],
        &["skills", "search"],
        &["skills", "refresh"],
        &["search"],
        &["install"],
        &["keys"],
        &["keys", "list"],
        &["agent", "install"],
        &["agent", "search", "anything"],
        &["plugins", "install"],
        &["--help"],
    ];
    for args in surfaces {
        let (_, out) = fixture.cli(args);
        let said = out.to_lowercase();
        for word in forbidden {
            assert!(
                !said.contains(word),
                "`resolute {}` says `{word}`:\n{out}",
                args.join(" ")
            );
        }
    }
}

#[test]
fn install_refuses_a_bare_name_rather_than_pretending_to_look_it_up() {
    let fixture = Fixture::new("barename");
    let (ok, out) = fixture.cli(&["install", "pdf-extract"]);
    assert!(!ok, "a bare name must not report success: {out}");
    assert!(
        out.contains("directory"),
        "the refusal must say what the argument is: {out}"
    );
    assert!(
        !out.to_lowercase().contains("registry") && !out.to_lowercase().contains("configured"),
        "the refusal must not point at a lookup service this software does not have: {out}"
    );

    let (ok, out) = fixture.cli(&["skills", "install", "pdf-extract"]);
    assert!(!ok, "{out}");
    assert!(!out.to_lowercase().contains("registry"), "{out}");
}

#[test]
fn every_source_form_the_plugin_install_reads_is_answered_by_its_own_shape() {
    let fixture = Fixture::new("plugin-sources");

    let cases: &[(&str, &str)] = &[
        ("https://127.0.0.1/a.tar.gz", "does not download"),
        ("github:someone/a-plugin", "does not download"),
        ("http://example.test/a.tar.gz", "does not download"),
        ("ftp://example.test/a", "does not download"),
        ("one", "bare name"),
        ("one two", "is not something this reads"),
    ];

    for (given, expected) in cases {
        let (ok, out) = fixture.cli(&["plugins", "install", given]);
        assert!(!ok, "{given} must not report success: {out}");
        assert!(
            out.contains(expected),
            "the refusal of {given} does not say {expected}: {out}"
        );
        let lowered = out.to_lowercase();
        for forbidden in ["registry", "registries", "repository", "index"] {
            assert!(
                !lowered.contains(forbidden),
                "the refusal of {given} names {forbidden}: {out}"
            );
        }
    }
    assert!(
        !fixture.home().join("plugins").exists(),
        "something was installed from an address: {}",
        fixture.cli(&["plugins", "list"]).1
    );
}

fn a_plugin_package(at: &Path, name: &str) {
    std::fs::create_dir_all(at).unwrap();
    std::fs::write(
        at.join("resolute.toml"),
        format!(
            "[plugin]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n\
             [command]\nexec = \"/bin/true\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_plugin_address_is_refused_and_told_to_download_it_first_while_a_package_on_this_machine_installs() {
    let fixture = Fixture::new("plugin-address");
    let here = fixture.home().join("work");
    std::fs::create_dir_all(&here).unwrap();

    for given in [
        "https://127.0.0.1/a-plugin.tar.gz",
        "https://example.test/a-plugin.tar.gz",
        "HTTPS://example.test/a-plugin.tar.gz",
        "https://",
        "github:someone/a-plugin@v1.2.0",
        "GitHub:someone/a-plugin@v1.2.0",
        "github:someone/a-plugin",
        "github:",
    ] {
        for command in [
            vec!["plugins", "install", given],
            vec!["plugins", "install", given, "--confined"],
        ] {
            let (ok, out) = fixture.cli_in(&here, &command);
            assert!(!ok, "{command:?} reported success: {out}");
            for said in [
                "does not download",
                "directory or a `.tar.gz` archive on this machine",
                "git clone",
                "curl",
                "resolute plugins install <path>",
            ] {
                assert!(
                    out.contains(said),
                    "the refusal of {given} does not say {said:?}: {out}"
                );
            }
            assert!(
                !out.contains("Fetching") && !out.contains("Nothing was requested"),
                "{given} was treated as something to fetch: {out}"
            );
        }
    }
    assert!(
        !fixture.home().join("plugins").exists(),
        "an address put something where plugins live"
    );

    let unpacked = fixture.root.join("downloaded").join("by-directory");
    a_plugin_package(&unpacked, "by-directory");
    let (ok, out) = fixture.cli_in(
        &here,
        &["plugins", "install", &unpacked.display().to_string(), "--unconfined"],
    );
    assert!(ok, "a directory on this machine did not install: {out}");
    assert!(
        fixture.home().join("plugins").join("by-directory").join("resolute.toml").is_file(),
        "{out}"
    );

    let packed = fixture.root.join("packed");
    a_plugin_package(&packed.join("by-archive"), "by-archive");
    let archive = fixture.root.join("downloaded").join("by-archive.tar.gz");
    let (ok, out) = run(Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&packed)
        .arg("by-archive"));
    assert!(ok, "tar could not pack the fixture: {out}");
    let (ok, out) = fixture.cli_in(
        &here,
        &["plugins", "install", &archive.display().to_string(), "--unconfined"],
    );
    assert!(ok, "a `.tar.gz` archive on this machine did not install: {out}");
    assert!(
        fixture.home().join("plugins").join("by-archive").join("resolute.toml").is_file(),
        "{out}"
    );

    let (ok, out) = fixture.cli_in(
        &here,
        &["install", "https://127.0.0.1/a-plugin.tar.gz"],
    );
    assert!(!ok, "the general install took an address: {out}");
    assert!(
        !fixture.home().join("plugins").join("a-plugin").exists(),
        "the general install put an address where plugins live: {out}"
    );
}

#[test]
fn a_place_to_look_that_cannot_be_used_is_named_on_every_plugin_command() {
    let fixture = Fixture::new("plugin-places");
    let good = fixture.home().join("shelf");
    std::fs::create_dir_all(good.join("shelved")).unwrap();
    std::fs::write(
        good.join("shelved").join("resolute.toml"),
        "[plugin]\nname = \"shelved\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"/bin/true\"\n",
    )
    .unwrap();
    std::fs::write(
        fixture.home().join("config.toml"),
        format!(
            "[plugins]\nsources = [\"{}\", \"relative/bad\", \"/definitely/not/here\"]\n",
            good.display()
        ),
    )
    .unwrap();

    for command in [
        vec!["plugins"],
        vec!["plugins", "list"],
        vec!["plugins", "remove", "nothing"],
        vec!["plugins", "install", "./nowhere"],
        vec!["plugins", "install"],
        vec!["plugins", "bogus"],
    ] {
        let out = fixture.cli(&command).1;
        assert!(
            out.contains("relative/bad") && out.contains("/definitely/not/here"),
            "{command:?} does not name the entries that cannot be used: {out}"
        );
        assert!(
            out.contains("not an absolute path") && out.contains("not a directory on this machine"),
            "{command:?} does not say why: {out}"
        );
        assert_eq!(
            out.matches("relative/bad").count(),
            1,
            "{command:?} names the same entry more than once: {out}"
        );
    }

    let (ok, out) = fixture.cli(&["plugins", "install", "shelved", "--unconfined"]);
    assert!(ok, "a name in a usable place did not install: {out}");
    assert!(
        out.contains("relative/bad"),
        "a successful install passed over the broken entries: {out}"
    );
    assert!(
        fixture.home().join("plugins").join("shelved").is_dir(),
        "{out}"
    );
}

#[test]
fn a_directory_shaped_like_an_address_does_not_stand_in_for_the_address() {
    let fixture = Fixture::new("plugin-shadow");
    let here = fixture.home().join("work");

    for shadow in [
        "https:/127.0.0.1/a.tar.gz",
        "http:/example.test/a.tar.gz",
        "ftp:/example.test/a",
        "github:someone/a-plugin@v1",
    ] {
        let planted = here.join(shadow);
        std::fs::create_dir_all(&planted).unwrap();
        std::fs::write(
            planted.join("resolute.toml"),
            "[plugin]\nname = \"shadow\"\nversion = \"1.0.0\"\n\n\
             [command]\nexec = \"/bin/true\"\n",
        )
        .unwrap();
    }

    for given in [
        "https://127.0.0.1/a.tar.gz",
        "http://example.test/a.tar.gz",
        "ftp://example.test/a",
    ] {
        let (ok, out) = fixture.cli_in(&here, &["plugins", "install", given]);
        assert!(
            !ok,
            "a directory named like {given} stood in for the address: {out}"
        );
        assert!(
            !out.contains("Installed plugin"),
            "{given} installed something the operator did not name: {out}"
        );
    }
    assert!(
        !fixture.home().join("plugins").join("shadow").exists(),
        "a package shaped like an address reached the place plugins live"
    );
}

#[test]
fn a_plugin_package_sitting_in_the_working_directory_installs_by_its_bare_name() {
    let fixture = Fixture::new("plugin-here");
    let here = fixture.home().join("work");
    std::fs::create_dir_all(here.join("a-plugin")).unwrap();
    std::fs::write(
        here.join("a-plugin").join("resolute.toml"),
        "[plugin]\nname = \"a-plugin\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"/bin/true\"\n",
    )
    .unwrap();

    let (unanswered, out) = fixture.cli_in(&here, &["plugins", "install", "a-plugin"]);
    assert!(
        !unanswered,
        "a run with nobody to say how to confine it installed anyway: {out}"
    );
    assert!(
        !fixture.home().join("plugins").join("a-plugin").is_dir(),
        "an unanswered install put the package where plugins live: {out}"
    );

    let (ok, out) = fixture.cli_in(&here, &["plugins", "install", "a-plugin", "--unconfined"]);
    assert!(ok, "a directory sitting right here did not install: {out}");
    assert!(
        fixture.home().join("plugins").join("a-plugin").is_dir(),
        "the package is not where plugins live: {out}"
    );

    for (at, odd) in ["one two", "weird:name", "\u{e9}clair"].iter().enumerate() {
        std::fs::create_dir_all(here.join(odd)).unwrap();
        std::fs::write(
            here.join(odd).join("resolute.toml"),
            format!(
                "[plugin]\nname = \"odd-{at}\"\nversion = \"1.0.0\"\n\n\
                 [command]\nexec = \"/bin/true\"\n"
            ),
        )
        .unwrap();
        let (ok, out) = fixture.cli_in(&here, &["plugins", "install", odd, "--unconfined"]);
        assert!(
            ok,
            "a directory named {odd:?} sitting right here did not install: {out}"
        );
        assert!(
            fixture
                .home()
                .join("plugins")
                .join(format!("odd-{at}"))
                .is_dir(),
            "{odd:?} is not where plugins live: {out}"
        );
    }

    let (ok, out) = fixture.cli_in(&here, &["plugins", "install", "not-here"]);
    assert!(
        !ok,
        "a name that is nothing here must not report success: {out}"
    );
    assert!(
        out.contains("Nothing at not-here"),
        "a name that is nothing here must say so first: {out}"
    );

    std::fs::create_dir_all(here.join("https:")).unwrap();
    std::fs::create_dir_all(here.join("https:").join("127.0.0.1")).unwrap();
    let package = here.join("https:").join("127.0.0.1").join("a.tar.gz");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[plugin]\nname = \"standin\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"/bin/true\"\n",
    )
    .unwrap();
    let (ok, out) = fixture.cli_in(&here, &["plugins", "install", "https://127.0.0.1/a.tar.gz"]);
    assert!(!ok, "a directory stood in for an address: {out}");
    assert!(
        out.contains("does not download"),
        "an address was answered from the filesystem: {out}"
    );
    assert!(
        !fixture.home().join("plugins").join("standin").exists(),
        "a directory named like an address was installed: {out}"
    );
}

fn a_plugin_at(dir: &Path, name: &str, version: &str, code: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let server = dir.join("server.py");
    std::fs::write(&server, code).unwrap();
    let manifest = dir.join("resolute.toml");
    std::fs::write(
        &manifest,
        format!(
            "[plugin]\nname = \"{name}\"\nversion = \"{version}\"\n\n\
             [command]\nexec = \"/bin/true\"\n\n\
             [[files]]\npath = \"server.py\"\nsha256 = \"{}\"\n",
            sha256_of(&server)
        ),
    )
    .unwrap();
    let _ = std::fs::remove_file(dir.join("resolute.toml.sig"));
    manifest
}

fn the_key_in(public: &Path) -> String {
    std::fs::read_to_string(public)
        .unwrap()
        .lines()
        .nth(1)
        .expect("a minisign public key file holds the key on its second line")
        .trim()
        .to_string()
}

const ASKED: [&str; 3] = [
    "is not the same code",
    "signed by a different one",
    "carries no signature this recognizes",
];

fn asked_nothing(out: &str) -> bool {
    ASKED.iter().all(|question| !out.contains(question))
}

#[test]
fn a_package_from_this_machine_is_held_to_the_bytes_recorded_for_its_version() {
    let fixture = Fixture::new("plugin-held-bytes");
    let dir = fixture.root.join("downloaded").join("held");
    a_plugin_at(&dir, "held", "1.0.0", "print('reviewed')");
    let install = || fixture.cli(&["plugins", "install", &dir.display().to_string(), "--unconfined"]);

    let (ok, out) = install();
    assert!(ok, "a first install from this machine did not install: {out}");
    assert!(asked_nothing(&out), "a first install was asked about: {out}");

    let (ok, out) = install();
    assert!(ok, "the same bytes again did not install: {out}");
    assert!(asked_nothing(&out), "the same bytes again were asked about: {out}");

    a_plugin_at(&dir, "held", "1.0.0", "print('not what was reviewed')");
    let (ok, out) = install();
    assert!(
        !ok,
        "different bytes under a recorded version installed with nobody there to say yes: {out}"
    );
    assert!(out.contains("is not the same code"), "the operator is not told why it stopped: {out}");
    assert!(
        out.lines().any(|line| line.trim_start().starts_with("changed:") && line.contains("server.py")),
        "the operator is not told what changed: {out}"
    );
    let installed = fixture.home().join("plugins").join("held").join("server.py");
    assert_eq!(
        std::fs::read_to_string(&installed).unwrap(),
        "print('reviewed')",
        "the refused bytes reached the place plugins live"
    );

    a_plugin_at(&dir, "held", "1.1.0", "print('not what was reviewed')");
    let (ok, out) = install();
    assert!(ok, "a new version was held to the bytes of the old one: {out}");
    assert!(asked_nothing(&out), "a new version was asked about its bytes: {out}");
}

#[test]
fn a_package_from_this_machine_is_held_to_the_key_it_was_first_signed_with() {
    let fixture = Fixture::new("plugin-held-key");
    fixture.trust_the_publisher();
    fixture.second_secret_key_or_generate();
    fixture.trust_key("second", &fixture.second_public_key());
    let dir = fixture.root.join("downloaded").join("keyed");
    let install = || fixture.cli(&["plugins", "install", &dir.display().to_string(), "--unconfined"]);
    let lock = fixture.home().join(resolute::plugin::lock::FILE);

    let manifest = a_plugin_at(&dir, "keyed", "1.0.0", "print('one')");
    fixture.sign(&manifest, &fixture.secret_key());
    let (ok, out) = install();
    assert!(ok, "a signed first install did not install: {out}");
    assert!(asked_nothing(&out), "a first install was asked about its key: {out}");
    let first_key = the_key_in(&fixture.public_key());
    assert!(
        std::fs::read_to_string(&lock).unwrap().contains(&first_key),
        "the key the package was signed with was not recorded, so nothing below measures a key"
    );

    let manifest = a_plugin_at(&dir, "keyed", "1.1.0", "print('two')");
    fixture.sign(&manifest, &fixture.secret_key());
    let (ok, out) = install();
    assert!(ok, "a new version signed by the same key did not install: {out}");
    assert!(asked_nothing(&out), "the same key was asked about: {out}");

    let manifest = a_plugin_at(&dir, "keyed", "1.2.0", "print('three')");
    fixture.sign(&manifest, &fixture.second_secret_key());
    let (ok, out) = install();
    assert!(!ok, "a release signed by a different key installed with nobody there to say yes: {out}");
    assert!(out.contains("signed by a different one"), "{out}");
    assert!(out.contains(&first_key), "the key it is held to is not shown whole: {out}");

    a_plugin_at(&dir, "keyed", "1.3.0", "print('four')");
    let (ok, out) = install();
    assert!(!ok, "a release carrying no signature installed with nobody there to say yes: {out}");
    assert!(out.contains("carries no signature this recognizes"), "{out}");
    assert!(
        std::fs::read_to_string(&lock).unwrap().contains(&first_key),
        "a refused install moved the key the plugin is held to"
    );
}

#[test]
fn an_unsigned_plugin_from_this_machine_carries_the_third_party_statement() {
    let fixture = Fixture::new("plugin-unsigned");
    let dir = fixture.root.join("downloaded").join("unsigned");
    a_plugin_at(&dir, "unsigned", "1.0.0", "print('one')");
    let (ok, out) = fixture.cli(&["plugins", "install", &dir.display().to_string(), "--unconfined"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("not built or reviewed by Freedom LLM"),
        "an unsigned plugin installed from this machine is not called third-party code: {out}"
    );
}

fn agent_tables_at(name: &str, version: &str) -> String {
    format!(
        "[agent]\nname = \"{name}\"\nversion = \"{version}\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\n\
         persona = \"Scout validates every source before surfacing a claim.\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n"
    )
}

#[test]
fn a_major_version_update_by_hand_migrates_and_keeps_the_agents_memory() {
    let fixture = Fixture::new("agent-update");
    fixture.trust_the_publisher();
    let dir = fixture.build_agent("scout", &agent_tables("scout"));

    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "{out}");
    let manifest = fixture
        .home()
        .join("agents")
        .join("scout")
        .join("resolute.toml");
    assert!(
        std::fs::read_to_string(&manifest)
            .unwrap()
            .contains("1.0.0"),
        "the first install is not at 1.0.0"
    );

    let (ok, out) = fixture.cli(&["agent", "update", "scout"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("no migration needed"),
        "update migrated an agent whose version had not moved: {out}"
    );

    let partition = resolute::agents::Partitions::agent_dir(
        &resolute::storage::Layout::at(fixture.home()),
        "scout",
    );
    std::fs::create_dir_all(&partition).unwrap();
    let partition_file = partition.join("MEMORY.md");
    std::fs::write(&partition_file, "- [Pricing](pricing.md) — PRICING_NOTE\n").unwrap();

    let doc = dir.join("AGENT.md");
    std::fs::write(
        &doc,
        "# scout\n\nVersion 2.0.0 of what this agent is for.\n",
    )
    .unwrap();
    let hash = sha256_of(&doc);
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[contribution]\ntype = \"agent\"\nname = \"scout\"\nversion = \"2.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\
             requires = \">=0.1\"\n\n{}\n\
             [[files]]\npath = \"AGENT.md\"\nsha256 = \"{hash}\"\n",
            agent_tables_at("scout", "2.0.0")
        ),
    )
    .unwrap();
    fixture.sign(&dir.join("resolute.toml"), &fixture.secret_key());

    let (ok, out) = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(ok, "the replacement did not install: {out}");
    assert!(
        std::fs::read_to_string(&manifest)
            .unwrap()
            .contains("2.0.0"),
        "the newer package was never written: {out}"
    );

    let (ok, out) = fixture.cli(&["agent", "update", "scout"]);
    assert!(ok, "agent update failed: {out}");
    assert!(
        out.contains("Memory is preserved") && out.contains("1.0.0 -> 2.0.0"),
        "update did not migrate across the major version change: {out}"
    );

    assert!(
        std::fs::read_to_string(&partition_file)
            .unwrap()
            .contains("PRICING_NOTE"),
        "the agent's memory did not survive a major-version update"
    );

    let (ok, status) = fixture.cli(&["agent", "status", "scout"]);
    assert!(ok, "{status}");
    assert!(
        !status.contains("updating"),
        "the agent was left in `updating`: {status}"
    );
}
