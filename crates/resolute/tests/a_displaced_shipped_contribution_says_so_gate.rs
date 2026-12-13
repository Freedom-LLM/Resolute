use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "displaced-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("home")).expect("a home");
        std::fs::create_dir_all(root.join("project")).expect("a project");
        std::fs::write(root.join("home/config.toml"), "").expect("an empty configuration");
        Self(root)
    }

    fn skill(&self, name: &str) -> PathBuf {
        let dir = self.0.join(format!("package-{name}"));
        std::fs::create_dir_all(&dir).expect("a package directory");
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[contribution]\ntype = \"skill\"\nname = \"{name}\"\nversion = \"9.9.9\"\n\
                 summary = \"A skill of the operator's own\"\nlicense = \"MIT\"\n\
                 requires = \">=0.1.0\"\n\n[skill]\nname = \"{name}\"\nversion = \"9.9.9\"\n\
                 summary = \"A skill of the operator's own\"\n\
                 when_to_use = \"Use when the operator asks for it.\"\nlicense = \"MIT\"\n"
            ),
        )
        .expect("a manifest");
        std::fs::write(dir.join("instructions.md"), "Do the thing.\n").expect("an instructions file");
        let (code, said) = self.run(&["package", dir.to_str().expect("a path")], "");
        assert_eq!(code, 0, "{said}");
        dir
    }

    fn run(&self, args: &[&str], typed: &str) -> (i32, String) {
        let mut child = Command::new("timeout")
            .args(["--kill-after=3", "20", env!("CARGO_BIN_EXE_resolute")])
            .args(args)
            .current_dir(self.0.join("project"))
            .env("RESOLUTE_HOME", self.0.join("home"))
            .env("RESOLUTE_CONFIG", self.0.join("home/config.toml"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary runs");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(typed.as_bytes())
            .expect("answer the prompts");
        let output = child.wait_with_output().expect("the binary finishes");
        let body = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let code = output.status.code().unwrap_or(-1);
        println!("$ resolute {}\nexit: {code}\n{body}", args.join(" "));
        (code, body)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn a_skill_this_build_ships() -> String {
    let shipped = resolute::skills::builtin::manifests();
    assert!(!shipped.is_empty(), "this build ships no skill to displace");
    shipped[0].name.clone()
}

#[test]
fn installing_over_a_shipped_name_says_so_before_the_operator_confirms() {
    let name = a_skill_this_build_ships();
    let fixture = Fixture::new();
    let dir = fixture.skill(&name);

    let (code, said) = fixture.run(
        &["install", dir.to_str().expect("a path"), "--allow-unverified"],
        &format!("{name}\ny\n"),
    );
    assert_eq!(code, 0, "{said}");
    let notice = said
        .find("ships a skill")
        .expect("the operator is never told a shipped skill is displaced");
    let confirm = said
        .find("name to confirm")
        .expect("the confirmation prompt is not in the output");
    assert!(
        notice < confirm,
        "the operator is told only after confirming, which is after the decision:\n{said}"
    );
    assert!(said[notice..].contains(&name), "{said}");
}

#[test]
fn the_listing_names_the_one_in_force_and_what_it_displaces() {
    let name = a_skill_this_build_ships();
    let fixture = Fixture::new();
    let dir = fixture.skill(&name);
    fixture.run(
        &["install", dir.to_str().expect("a path"), "--allow-unverified"],
        &format!("{name}\ny\n"),
    );

    let (code, listed) = fixture.run(&["list", "--type", "skill"], "");
    assert_eq!(code, 0, "{listed}");
    let row = listed
        .lines()
        .position(|line| line.contains(&name) && line.contains("9.9.9"))
        .expect("the installed one is not listed");
    let after: String = listed.lines().skip(row).take(4).collect::<Vec<_>>().join("\n");
    assert!(
        after.contains("in force") && after.contains("ships with Resolute"),
        "the listing does not say the shipped one was displaced:\n{listed}"
    );
    assert_eq!(
        listed.matches(&format!("{name} ")).count()
            + listed.matches(&format!("{name}\n")).count(),
        1,
        "the listing shows more than one row for a name when only one of them is in \
         force:\n{listed}"
    );

    let (code, removed) = fixture.run(&["remove", &name], "");
    assert_eq!(code, 0, "{removed}");
    let (_, again) = fixture.run(&["list", "--type", "skill"], "");
    assert!(
        again.contains(&name) && again.contains("built-in"),
        "removing the installed one did not put the shipped one back:\n{again}"
    );
}

#[test]
fn control_a_name_this_build_does_not_ship_is_neither_announced_nor_marked() {
    let name = "a-name-this-build-does-not-ship";
    assert!(
        !resolute::contribution::shipped_with_this_build(
            resolute::contribution::Kind::Skill,
            name
        ),
        "the control name is one this build ships"
    );
    let fixture = Fixture::new();
    let dir = fixture.skill(name);
    let (code, said) = fixture.run(
        &["install", dir.to_str().expect("a path"), "--allow-unverified"],
        &format!("{name}\ny\n"),
    );
    assert_eq!(code, 0, "{said}");
    assert!(
        !said.contains("ships a skill"),
        "an ordinary install is told it displaces something:\n{said}"
    );
    let (_, listed) = fixture.run(&["list", "--type", "skill"], "");
    assert!(
        !listed.contains("in force"),
        "an ordinary install is listed as displacing something:\n{listed}"
    );
}
