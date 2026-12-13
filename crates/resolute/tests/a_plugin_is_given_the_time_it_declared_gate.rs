mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_plugin_that_never_answers(fixture: &Fixture, seconds: u64) -> std::path::PathBuf {
    let dir = fixture.project().join("hangpkg");
    std::fs::create_dir_all(&dir).expect("a package directory");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[plugin]\nname = \"hangplug\"\nversion = \"1.0.0\"\n\n\
             [command]\nexec = \"sleep 30\"\ntimeout_sec = {seconds}\n\n\
             [permissions]\nfilesystem = \"none\"\n"
        )
        .as_bytes(),
    )
    .expect("a manifest");
    dir
}

#[test]
fn a_server_is_waited_on_for_as_long_as_its_package_declared_and_no_longer() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("hangplug");
    let package = a_plugin_that_never_answers(&fixture, 2);
    let installed = fixture.cli_stdin(
        &[
            "plugins",
            "install",
            "--unconfined",
            package.to_str().expect("a package path"),
        ],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(
        installed.all().contains("Installed plugin `hangplug`"),
        "the plugin was not installed:\n{}",
        installed.all()
    );

    fixture.write_config(&format!(
        "[plugins.confinement]\nhangplug = \"unconfined\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-hang-0001\"\n",
        provider.base_url(),
    ));

    let started = std::time::Instant::now();
    let run = fixture.cli(&["run", "go"]);
    let waited = started.elapsed();
    let said = run.all();

    assert!(
        said.contains("did not answer within 2s"),
        "the operator is not told how long the server was given, or it was given \
         something other than what its package declared:\n{said}"
    );
    assert!(
        waited < std::time::Duration::from_secs(20),
        "the session waited {waited:?}, so the package's own limit is not what ended it"
    );
}
