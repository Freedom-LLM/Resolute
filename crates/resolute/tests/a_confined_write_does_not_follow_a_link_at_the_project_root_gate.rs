use std::path::PathBuf;

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = resolute::storage::scratch::root().join(format!(
            "resolute-linked-project-root-{}-{}",
            std::process::id(),
            resolute::session::live::new_id()
        ));
        std::fs::create_dir_all(&base).expect("create fixture root");
        Self { base }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn a_link_used_as_the_project_root_is_entered_once_and_cannot_be_left() {
    let fixture = Fixture::new();
    let real = fixture.base.join("real-project");
    let elsewhere = fixture.base.join("elsewhere");
    let project = fixture.base.join("project");
    std::fs::create_dir(&real).expect("create the directory the link points at");
    std::fs::create_dir(&elsewhere).expect("create a directory outside it");
    std::os::unix::fs::symlink(&real, &project).expect("reach the project through a link");

    let inside = resolute::tools::paths::normalize("notes.txt", &project, None)
        .expect("a path inside the project resolves");
    resolute::tools::beneath::write(&project, &inside, b"mine")
        .expect("a project an operator reaches through a link refuses its own writes");
    assert_eq!(
        std::fs::read_to_string(real.join("notes.txt")).expect("the write landed"),
        "mine",
        "the write did not land in the directory the root names"
    );
    assert!(
        !elsewhere.join("notes.txt").exists(),
        "a write through a linked root landed outside the directory it names"
    );

    std::os::unix::fs::symlink(&elsewhere, real.join("out")).expect("a link below the root");
    let out = real.join("out").join("theirs.txt");
    let refusal = resolute::tools::beneath::write(&project, &out, b"escaped")
        .expect_err("a link BELOW a linked root was followed out of the project");
    assert!(
        refusal.to_string().contains("link on the way"),
        "the refusal did not name the link below the root: {refusal}"
    );
    assert!(
        !elsewhere.join("theirs.txt").exists(),
        "the confined write created a file outside the project"
    );
}
