use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "package-members-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("home")).expect("a home");
        std::fs::create_dir_all(root.join("project")).expect("a project");
        std::fs::write(root.join("home/config.toml"), "").expect("an empty configuration");
        Self(root)
    }

    fn skill(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).expect("a package directory");
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[contribution]\ntype = \"skill\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"A skill\"\nlicense = \"MIT\"\nrequires = \">=0.1.0\"\n\n\
                 [skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A skill\"\n\
                 when_to_use = \"Use it when needed.\"\nlicense = \"MIT\"\n"
            ),
        )
        .expect("a manifest");
        dir
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let output = Command::new("timeout")
            .args(["--kill-after=3", "20", env!("CARGO_BIN_EXE_resolute")])
            .args(args)
            .current_dir(self.0.join("project"))
            .env("RESOLUTE_HOME", self.0.join("home"))
            .env("RESOLUTE_CONFIG", self.0.join("home/config.toml"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary runs");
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

fn hashes(manifest: &Path) -> usize {
    std::fs::read_to_string(manifest)
        .expect("the manifest is readable")
        .matches("[[files]]")
        .count()
}

#[test]
fn a_linked_member_is_refused_and_nothing_of_it_is_hashed() {
    let fixture = Fixture::new();
    let outside = fixture.0.join("operator-notes.txt");
    std::fs::write(&outside, "bytes the author never meant to hand over\n").expect("a file");
    let dir = fixture.skill("linked-file");
    std::os::unix::fs::symlink(&outside, dir.join("instructions.md")).expect("a linked member");

    let (code, said) = fixture.run(&["package", dir.to_str().expect("a path")]);
    assert_ne!(code, 0, "{said}");
    assert!(
        said.contains("instructions.md") && said.contains("symbolic link"),
        "the refusal must name the member and what it is: {said}"
    );
    assert_eq!(
        hashes(&dir.join("resolute.toml")),
        0,
        "a member was hashed before the link was refused"
    );
}

#[test]
fn a_linked_directory_is_refused_rather_than_descended() {
    let fixture = Fixture::new();
    let elsewhere = fixture.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("a directory");
    std::fs::write(elsewhere.join("private.txt"), "not the author's to ship\n").expect("a file");
    let dir = fixture.skill("linked-directory");
    std::fs::write(dir.join("instructions.md"), "Do the thing.\n").expect("a real member");
    std::os::unix::fs::symlink(&elsewhere, dir.join("extra")).expect("a linked directory");

    let (code, said) = fixture.run(&["package", dir.to_str().expect("a path")]);
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("extra"), "{said}");
    assert!(
        !said.contains("private.txt"),
        "the walk went through the link before refusing it: {said}"
    );
}

#[test]
fn control_a_package_of_ordinary_files_is_hashed() {
    let fixture = Fixture::new();
    let dir = fixture.skill("ordinary");
    std::fs::write(dir.join("instructions.md"), "Do the thing.\n").expect("a real member");
    std::fs::create_dir_all(dir.join("notes")).expect("a real directory");
    std::fs::write(dir.join("notes/more.md"), "More.\n").expect("a real nested member");

    let (code, said) = fixture.run(&["package", dir.to_str().expect("a path")]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(
        hashes(&dir.join("resolute.toml")),
        2,
        "the two ordinary members were not both hashed: {said}"
    );
}

#[test]
fn a_member_swapped_for_a_link_after_packaging_is_refused_by_what_it_is() {
    let fixture = Fixture::new();
    let outside = fixture.0.join("operator-notes.txt");
    std::fs::write(&outside, "Do the thing.\n").expect("a file");
    let dir = fixture.skill("swapped");
    std::fs::write(dir.join("instructions.md"), "Do the thing.\n").expect("a real member");
    let (code, said) = fixture.run(&["package", dir.to_str().expect("a path")]);
    assert_eq!(code, 0, "{said}");

    std::fs::remove_file(dir.join("instructions.md")).expect("the member comes out");
    std::os::unix::fs::symlink(&outside, dir.join("instructions.md")).expect("a linked member");

    let (code, said) = fixture.run(&[
        "install",
        dir.to_str().expect("a path"),
        "--allow-unverified",
    ]);
    assert_ne!(code, 0, "{said}");
    assert!(
        said.contains("instructions.md") && said.contains("symbolic link"),
        "the link has the bytes the manifest declares, so a hash check alone lets it \
         through; the refusal must be about what it is: {said}"
    );
    assert!(
        !fixture.0.join("home/skills/swapped").exists(),
        "the package was installed anyway"
    );
}
