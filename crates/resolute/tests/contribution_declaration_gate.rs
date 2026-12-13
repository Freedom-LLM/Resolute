use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const SKILL: &str = "greeter";
const VERSION: &str = "1.2.0";

fn require_tools() {
    for tool in ["minisign", "sha256sum"] {
        assert!(
            which(tool).is_some(),
            "{tool} is required by the declaration gate and is not on PATH"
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
        let root = resolute::storage::scratch::root()
            .join(format!("resolute-decl-gate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fixture = Fixture { root };
        std::fs::create_dir_all(fixture.home()).unwrap();
        std::fs::create_dir_all(fixture.package()).unwrap();
        fixture.generate_key();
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

    fn build(&self, exec_subprocess: bool) {
        let body = self.package().join("SKILL.md");
        std::fs::write(&body, "# Greeter\n\nSay hello, carefully.\n").unwrap();
        let hash = sha256_of(&body);

        let manifest = self.package().join("resolute.toml");
        std::fs::write(
            &manifest,
            format!(
                "[contribution]\ntype = \"skill\"\nname = \"{SKILL}\"\nversion = \"{VERSION}\"\n\
                 summary = \"Greets a stranger.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
                 [skill]\nname = \"{SKILL}\"\nversion = \"{VERSION}\"\n\
                 summary = \"Greets a stranger.\"\n\
                 when_to_use = \"When somebody says hello.\"\n\
                 license = \"AGPL-3.0\"\n\n\
                 [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n\
                 exec_subprocess = {exec_subprocess}\n\n\
                 [[files]]\npath = \"SKILL.md\"\nsha256 = \"{hash}\"\n"
            ),
        )
        .unwrap();

        let signature = self.package().join("resolute.toml.sig");
        let _ = std::fs::remove_file(&signature);
        let (ok, out) = run(Command::new("minisign")
            .arg("-S")
            .arg("-s")
            .arg(self.secret_key())
            .arg("-m")
            .arg(&manifest)
            .arg("-x")
            .arg(&signature));
        assert!(ok, "minisign could not sign the manifest: {out}");
    }

    fn trust_the_publisher(&self) {
        let key = self.public_key();
        let (ok, out) = self.cli(&["keys", "add", "test-community", key.to_str().unwrap()]);
        assert!(ok, "adding the publisher key failed: {out}");
    }

    fn cli(&self, args: &[&str]) -> (bool, String) {
        run(Command::new(BIN)
            .args(args)
            .env("HOME", self.home())
            .env("RESOLUTE_HOME", self.home())
            .current_dir(&self.root))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_third_party_declaration_is_announced_and_disclaimed_at_the_point_of_consent() {
    let fixture = Fixture::new("announce");
    fixture.trust_the_publisher();
    fixture.build(false);

    let (ok, out) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(ok, "the install should succeed: {out}");
    assert!(fixture.installed().exists(), "nothing was written: {out}");

    assert!(
        out.contains("exec_subprocess"),
        "the declaration was not announced: {out}"
    );
    assert!(
        out.contains("filesystem"),
        "the declaration was not announced whole: {out}"
    );

    assert!(
        out.contains("not built or reviewed by Freedom LLM"),
        "the no-guarantee statement is missing: {out}"
    );
    assert!(
        out.contains("This skill was not built"),
        "the statement did not generalize off `plugin`: {out}"
    );
    assert!(
        out.contains("does not check it"),
        "it must say the declaration is not verified: {out}"
    );

    let lower = out.to_lowercase();
    assert!(!lower.contains("you should not"), "{out}");
    assert!(!lower.contains("we recommend"), "{out}");
}

#[test]
fn a_declaration_that_widens_stops_the_install_and_re_asks() {
    let fixture = Fixture::new("widen");
    fixture.trust_the_publisher();
    fixture.build(false);

    let (ok, out) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(ok, "the first install should succeed: {out}");

    let (ok, again) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(
        ok,
        "reinstalling the unchanged package should succeed: {again}"
    );
    assert!(
        !again.contains("was approved") && !again.contains("asks for more"),
        "an unchanged package must not re-ask: {again}"
    );

    fixture.build(true);
    let (ok, widened) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(
        !ok,
        "a widened declaration must stop the install, not proceed: {widened}"
    );
    assert!(
        widened.contains("exec_subprocess"),
        "the stop must name the grant that changed: {widened}"
    );
    assert!(
        widened.contains("Not installed"),
        "the stop must say nothing was written: {widened}"
    );

    fixture.build(false);
    let (ok, narrowed) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(
        ok,
        "a declaration that narrows must not stop the install: {narrowed}"
    );

    fixture.build(true);
    let (ok, widened_again) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(
        !ok,
        "the widened declaration must still stop: {widened_again}"
    );
    fixture.build(false);
    let (ok, _) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(ok, "the narrow declaration is what stays on disk");

    let on_disk = std::fs::read_to_string(fixture.installed().join("resolute.toml")).unwrap();
    assert!(
        on_disk.contains("exec_subprocess = false"),
        "the wider manifest was written anyway: {on_disk}"
    );
}

#[test]
fn a_signed_skill_altered_after_install_is_reported_as_altered() {
    let fixture = Fixture::new("altered");
    fixture.trust_the_publisher();
    fixture.build(false);
    let (ok, out) = fixture.cli(&["install", &fixture.package_arg()]);
    assert!(ok, "the install should succeed: {out}");

    let (_, before) = fixture.cli(&["skills"]);
    assert!(
        !before.contains("altered"),
        "the control: an untouched signed skill was reported as altered: {before}"
    );

    std::fs::write(fixture.installed().join("SKILL.md"), "# Greeter\n\nSay something else.\n").unwrap();
    let (_, after) = fixture.cli(&["skills"]);
    assert!(
        after.contains(SKILL) && after.contains("altered after it was signed"),
        "a signed skill whose instructions were edited after install was not reported: {after}"
    );
}
