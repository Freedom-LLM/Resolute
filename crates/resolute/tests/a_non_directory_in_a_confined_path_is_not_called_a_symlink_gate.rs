use std::path::PathBuf;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-nondirectory-path-{}-{}",
            std::process::id(),
            resolute::session::live::new_id()
        ));
        std::fs::create_dir_all(&root).expect("create fixture root");
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_non_directory_component_is_not_reported_as_a_symlink() {
    let fixture = Fixture::new();
    let component = fixture.0.join("ordinary-file");
    std::fs::write(&component, b"ordinary").expect("create ordinary file");

    let error = resolute::tools::beneath::write(
        &fixture.0,
        &component.join("destination.txt"),
        b"content",
    )
    .expect_err("a file was traversed as a directory");
    let message = error.to_string();

    assert!(message.contains("not a directory"), "{message}");
    assert!(!message.contains(" is a link"), "{message}");
    assert!(!message.contains(" has a link"), "{message}");
}
