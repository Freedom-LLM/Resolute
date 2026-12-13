mod common;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
fn archive(path: &Path, entries: &[(&str, u8, &[u8])], complete: bool) {
    let mut tar = Vec::new();
    for (name, kind, data) in entries {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        header[148..156].fill(b' ');
        header[156] = *kind;
        header[257..262].copy_from_slice(b"ustar");
        let sum: u32 = header.iter().map(|n| u32::from(*n)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    if complete { tar.extend_from_slice(&[0; 1024]); }
    let mut out = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::default());
    out.write_all(&tar).unwrap();
    out.finish().unwrap();
}
#[test]
fn import_refuses_unsupported_members_before_writing() {
    for (name, kind) in [("symbolic-link", b'2'), ("named-pipe", b'6')] {
        let fixture = common::Fixture::new(name);
        let source = fixture.project().join("input.tar.gz");
        let dest = fixture.project().join("restored");
        archive(&source, &[("good", b'0', b"data"), (name, kind, b"")], true);
        let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()]);
        println!("$ resolute import {} --into {}\n{}", source.display(), dest.display(), result.all());
        assert!(!result.ok, "unsupported member was accepted");
        assert!(result.all().contains(name), "refusal must name the member");
        assert!(!dest.exists(), "unreadable archive changed the destination");
    }
}
#[test]
fn import_requires_a_complete_archive_before_writing() {
    let fixture = common::Fixture::new("archive-end");
    let source = fixture.project().join("input.tar.gz");
    let dest = fixture.project().join("restored");
    archive(&source, &[("good", b'0', b"data")], false);
    let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()]);
    println!("{}", result.all());
    assert!(!result.ok, "archive without its end marker was accepted");
    assert!(!dest.exists(), "incomplete archive changed destination");
}
#[test]
fn import_publishes_private_replacements() {
    let fixture = common::Fixture::new("archive-private");
    let source = fixture.project().join("input.tar.gz");
    let dest = fixture.project().join("restored");
    std::fs::create_dir(&dest).unwrap();
    let target = dest.join("data");
    std::fs::write(&target, b"held").unwrap();
    let mut held = std::fs::File::open(&target).unwrap();
    archive(&source, &[("data", b'0', b"restored")], true);
    let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap(), "--force"]);
    println!("{}", result.all());
    assert!(result.ok, "{}", result.all());
    let mut bytes = String::new();
    std::io::Read::read_to_string(&mut held, &mut bytes).unwrap();
    assert_eq!(bytes, "held", "restore must publish a new inode");
    assert_eq!(std::fs::read(&target).unwrap(), b"restored");
    assert_eq!(target.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!dest.join(".import-incomplete").exists());
}
#[test]
fn import_over_a_home_a_daemon_is_running_on_is_refused() {
    let fixture = common::Fixture::new("archive-live-home");
    let source = fixture.project().join("input.tar.gz");
    archive(&source, &[("data", b'0', b"restored")], true);
    let _daemon = fixture.start_daemon();
    let home = fixture.home();
    let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", home.to_str().unwrap(), "--force"]);
    println!("{}", result.all());
    let still_home = home.join("resolute.sock").exists() && !home.join("data").exists();
    fixture.stop_daemon();
    assert!(!result.ok, "an import replaced the data root under a running daemon: {}", result.all());
    assert!(result.all().contains("daemon stop"), "the refusal does not say how to go on: {}", result.all());
    assert!(still_home, "the refused import changed the data root");
}

#[test]
fn import_checks_destination_conflicts_before_writing() {
    let fixture = common::Fixture::new("archive-conflict");
    let source = fixture.project().join("input.tar.gz");
    let dest = fixture.project().join("restored");
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(dest.join("blocked"), b"held").unwrap();
    archive(&source, &[("first", b'0', b"data"), ("blocked/child", b'0', b"data")], true);
    let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap(), "--force"]);
    println!("{}", result.all());
    assert!(!result.ok);
    assert!(!dest.join("first").exists(), "a predictable conflict caused a partial import");
    assert!(result.all().contains("blocked"));
}

#[test]
fn interrupted_import_leaves_a_durable_partial_status() {
    let fixture = common::Fixture::new("archive-interruption");
    let source = fixture.project().join("input.tar.gz");
    let dest = fixture.project().join("restored");
    let names: Vec<String> = (0..4000).map(|n| format!("file-{n:05}")).collect();
    let entries: Vec<(&str, u8, &[u8])> = names.iter().map(|name| (name.as_str(), b'0', b"data".as_slice())).collect();
    archive(&source, &entries, true);
    let mut child = common::processes::Owned::adopt(std::process::Command::new(common::BIN)
        .args(["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()])
        .env("RESOLUTE_HOME", fixture.home())
        .current_dir(fixture.project())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !dest.join(&names[0]).exists() {
        assert!(child.try_wait().unwrap().is_none(), "import ended before the interruption");
        assert!(std::time::Instant::now() < deadline, "import never wrote its first file");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let status = std::fs::read_to_string(dest.join(".import-incomplete")).expect("partial restore must retain a durable status");
    assert!(status.contains("Import incomplete"));
    assert!(status.contains("--force"));
    assert!(!dest.join(names.last().unwrap()).exists(), "interruption arrived after import completed");
    println!("Interrupted import status: {status}");
}

#[test]
fn export_refuses_to_silently_omit_a_source_link() {
    let fixture = common::Fixture::new("export-link");
    std::fs::create_dir_all(fixture.home()).unwrap();
    std::fs::write(fixture.home().join("real"), b"operator data").unwrap();
    std::os::unix::fs::symlink("real", fixture.home().join("linked")).unwrap();
    let target = fixture.project().join("backup.tar.gz");
    let result = fixture.cli(&["export", target.to_str().unwrap(), "--with-secrets"]);
    println!("{}", result.all());
    assert!(!result.ok, "an omitted link was reported as a successful export");
    assert!(result.all().contains("linked"), "refusal must name the omitted source");
    assert!(!target.exists(), "failed export left an artifact that could be mistaken for a backup");
}

#[test]
fn an_export_names_a_store_kept_outside_the_data_root() {
    let fixture = common::Fixture::new("export-store-outside");
    let notes = fixture.root.join("notes-elsewhere");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("one.md"), b"a note kept outside").unwrap();
    fixture.write_config(&format!("[stores]\nnotes = \"{}\"\n", notes.display()));
    let target = fixture.project().join("backup.tar.gz");
    let result = fixture.cli(&["export", target.to_str().unwrap(), "--with-secrets"]);
    assert!(result.ok, "the control failed: the export was refused: {}", result.all());
    assert!(
        result.all().contains("`stores.notes`") && result.all().contains(&notes.display().to_string()),
        "an export left out the notes kept outside the data root and did not say so: {}",
        result.all()
    );
}

#[test]
fn an_export_of_a_home_whose_configuration_does_not_read_is_taken_and_says_what_it_could_not_resolve() {
    let fixture = common::Fixture::new("export-config-broken");
    std::fs::create_dir_all(fixture.home()).unwrap();
    std::fs::write(fixture.home().join("real"), b"operator data").unwrap();
    fixture.write_config("[stores]\nnotes = \"/elsewhere/notes\"\n[dashboard\n");
    let target = fixture.project().join("backup.tar.gz");
    let result = fixture.cli(&["export", target.to_str().unwrap(), "--with-secrets"]);
    assert!(result.ok, "an export of a home whose configuration does not read was refused, when that is when the copy is wanted: {}", result.all());
    assert!(target.exists(), "the export said it succeeded and wrote no archive: {}", result.all());
    assert!(
        result.all().contains("could not be read") && result.all().contains("`stores.notes`"),
        "the export did not say the configuration could not be read and which store it could not resolve: {}",
        result.all()
    );
}

#[test]
fn exporting_inside_the_data_root_excludes_the_destination() {
    for with_secrets in [false, true] {
        let fixture = common::Fixture::new("export-destination");
        std::fs::create_dir_all(fixture.home()).unwrap();
        std::fs::write(fixture.home().join("notes.txt"), b"operator notes").unwrap();
        let target = fixture.home().join("bundle.tar.gz");
        let mut args = vec!["export", target.to_str().unwrap()];
        if with_secrets { args.push("--with-secrets"); }
        let result = fixture.cli(&args);
        println!("{}", result.all());
        assert!(result.ok, "{}", result.all());
        let entries = resolute::storage::archive::read(std::fs::File::open(&target).unwrap()).unwrap();
        assert!(entries.iter().any(|entry| entry.path == Path::new("notes.txt")));
        assert!(entries.iter().all(|entry| entry.path != Path::new("bundle.tar.gz")), "an export contains its own output");
    }
}

fn home_with_prompt_database(body: &str) -> common::Fixture {
    let fixture = common::Fixture::new("export-database");
    fixture.write_config("[model]\napi_key = \"test-key-that-is-long-export\"\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let library = resolute::storage::prompts::Library::open(&layout, resolute::storage::perms::Policy::default()).unwrap();
    library.create_prompt("Notebook", "General", body).unwrap();
    drop(library);
    fixture
}
#[test]
fn public_export_preserves_a_database_without_credentials() {
    let fixture = home_with_prompt_database("Operator notes");
    let target = fixture.project().join("public.tar.gz");
    let result = fixture.cli(&["export", target.to_str().unwrap()]);
    println!("{}", result.all());
    assert!(result.ok, "{}", result.all());
    let entries = resolute::storage::archive::read(std::fs::File::open(&target).unwrap()).unwrap();
    let database = resolute::storage::Layout::at(fixture.home()).prompts_db();
    let relative = database.strip_prefix(fixture.home()).unwrap();
    let entry = entries.iter().find(|entry| entry.path == relative).expect("database must be in the archive");
    assert_eq!(entry.data, std::fs::read(database).unwrap(), "database bytes must be preserved");
}
#[test]
fn public_export_refuses_a_database_carrying_a_credential() {
    let fixture = home_with_prompt_database("Operator notes: test-key-that-is-long-export");
    let target = fixture.project().join("public.tar.gz");
    let result = fixture.cli(&["export", target.to_str().unwrap()]);
    println!("{}", result.all());
    assert!(!result.ok, "credential-bearing database was exported");
    assert!(result.all().contains("prompts/library.db"), "refusal must name the database");
    assert!(!target.exists(), "credential-bearing archive must not survive refusal");
}

#[test]
fn a_forced_import_sets_the_old_home_aside_whole_and_mixes_none_of_it_in() {
    let fixture = common::Fixture::new("archive-aside");
    let source = fixture.project().join("input.tar.gz");
    let dest = fixture.project().join("restored");
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(dest.join("only-in-the-old-home"), b"old").unwrap();
    std::fs::write(dest.join("data"), b"old data").unwrap();
    archive(&source, &[("data", b'0', b"imported")], true);
    let result = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap(), "--force"]);
    assert!(result.ok, "{}", result.all());
    assert_eq!(std::fs::read(dest.join("data")).unwrap(), b"imported");
    assert!(!dest.join("only-in-the-old-home").exists(), "the import was mixed with the home it replaced");
    let aside: Vec<std::path::PathBuf> = std::fs::read_dir(fixture.project())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("restored.before-import-")))
        .collect();
    assert_eq!(aside.len(), 1, "the old home was not set aside: {}", result.all());
    assert_eq!(std::fs::read(aside[0].join("only-in-the-old-home")).unwrap(), b"old", "the old home lost a file");
    assert_eq!(std::fs::read(aside[0].join("data")).unwrap(), b"old data");
    assert!(result.all().contains(&aside[0].display().to_string()), "the operator was not told where the old home went");
}
