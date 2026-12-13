mod common;

#[path = "common/terminal.rs"]
mod terminal;

use common::{Fixture, processes};
use std::time::{Duration, Instant};
use terminal::{Screen, a_terminal};

fn a_package(fixture: &Fixture) -> std::path::PathBuf {
    let package = fixture.project().join("pinpkg");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[contribution]\ntype = \"plugin\"\nname = \"pinplug\"\nversion = \"1.0.0\"\n\
         summary = \"A pinned plugin.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [plugin]\nname = \"pinplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"/bin/sh server.sh\"\n\n[permissions]\nfilesystem = \"none\"\n\n\
         [[files]]\npath = \"server.sh\"\nsha256 = \"28d3b9e880a77975493dc7e359144c0295a4f694cfe0af4f928c22307bc5c320\"\n",
    )
    .unwrap();
    std::fs::write(package.join("server.sh"), "exit 0\n").unwrap();
    package
}

fn installed_at_a_terminal(fixture: &Fixture, args: &[&str]) -> String {
    let (leader, follower) = a_terminal();
    let mut held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(args)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(follower.try_clone().unwrap())
            .stdout(follower.try_clone().unwrap())
            .stderr(follower)
            .spawn()
            .expect("the install starts"),
    );
    let mut screen = Screen::on(leader);
    let wait = Duration::from_secs(20);
    let answers = [("Choose 1-", "2"), (resolute::sandbox::catastrophic::CONFIRM_INSTRUCTION, resolute::sandbox::catastrophic::CONFIRM_PHRASE), ("to confirm", "pinplug")];
    for (asked, answer) in answers {
        if screen.wait_for(asked, Duration::from_secs(2)) {
            screen.type_in(answer);
        }
    }
    let deadline = Instant::now() + wait;
    while held.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
        screen.wait_for("\u{0}", Duration::from_millis(100));
    }
    screen.wait_for("\u{0}", Duration::from_millis(200));
    screen.said
}

fn pinned_files(fixture: &Fixture) -> Option<Vec<String>> {
    let pins = resolute::plugin::lock::read(&resolute::plugin::lock::path_under(&fixture.home())).ok()?;
    let pin = pins.into_iter().find(|pin| pin.name == "pinplug")?;
    let mut files: Vec<String> = pin.files.into_iter().map(|file| file.path).collect();
    files.sort();
    Some(files)
}

#[test]
fn gate_a_plugin_installed_with_resolute_install_is_pinned_file_by_file() {
    let fixture = Fixture::new("install-general-pinned");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let package = a_package(&fixture);

    let said = installed_at_a_terminal(&fixture, &["install", package.to_str().unwrap(), "--allow-unverified"]);
    let pinned = pinned_files(&fixture);
    println!("{said}\n{pinned:?}");

    assert!(fixture.home().join("plugins/pinplug/resolute.toml").is_file(), "the fixture did not install: {said}");
    let files = pinned.unwrap_or_else(|| {
        panic!(
            "a plugin installed with `resolute install` has no entry in {}, so a later change to its files is not noticed: {said}",
            resolute::plugin::lock::FILE
        )
    });
    assert!(files.iter().any(|file| file == "server.sh"), "the pin does not hold a digest for each file: {files:?}");
}

#[test]
fn control_the_plugins_install_command_pins_the_same_files() {
    let general = Fixture::new("install-general-same");
    general.write_config("[dashboard]\nenabled = false\n");
    let by_general = installed_at_a_terminal(&general, &["install", a_package(&general).to_str().unwrap(), "--allow-unverified"]);
    let plugins = Fixture::new("install-plugins-same");
    plugins.write_config("[dashboard]\nenabled = false\n");
    let by_plugins = installed_at_a_terminal(&plugins, &["plugins", "install", a_package(&plugins).to_str().unwrap()]);
    println!("{by_general}\n{by_plugins}");

    assert!(pinned_files(&plugins).is_some(), "{by_plugins}");
    assert_eq!(pinned_files(&general), pinned_files(&plugins), "the two roads pin different things");
}
