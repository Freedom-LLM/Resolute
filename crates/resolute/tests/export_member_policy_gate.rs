mod common;

use common::{Fixture, reads};

const SECRET: &str = "coppermeadow-saffron-482061";

#[test]
fn the_name_checked_is_the_name_the_archive_writes() {
    let fixture = Fixture::new("en");
    let secret = "coppermeadow/saffron-482061";
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\napi_key = \"{secret}\"\n"));
    std::fs::write(fixture.home().join("coppermeadow\\saffron-482061"), "clean text").expect("member with archive-normalized name");
    let archive = fixture.root.join("named.tar.gz");
    let output = fixture.cli(&["export", archive.to_str().expect("archive path")]);
    println!("{}\nexit {:?}, archive_exists={}", output.all(), output.code, archive.exists());
    assert!(!output.ok && !archive.exists(), "normalizing an archive name exposed a configured credential: {}", output.all());
    assert!(!output.all().contains(secret), "the refusal exposed the credential");
}

fn fixture() -> Fixture {
    let fixture = Fixture::new("ep");
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\napi_key = \"{SECRET}\"\n"));
    fixture
}

#[test]
fn every_member_family_is_checked_and_unsafe_exports_leave_no_archive() {
    for member in ["notes/n.md", "memory/p/state.md", "sessions/s_old/cache/blob", "tools/state.json", "plugins/p/value.txt", "skills/s/value.txt", "modes/m/value.txt", "agents/a/value.txt", "tasks/t/value.txt", "prompts/value.txt", "automations/results/run.md", "schedule/value.txt", "cabinet/file.txt", "unrecognized/value.txt"] {
        let fixture = fixture();
        let path = fixture.home().join(member);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("member directory");
        std::fs::write(&path, format!("stored value {SECRET}")).expect("credential fixture");
        let archive = fixture.root.join("export.tar.gz");
        let result = fixture.cli(&["export", archive.to_str().expect("archive path")]);
        println!("MEMBER {member}\n{}\nexit {:?}, archive_exists={}", result.all(), result.code, archive.exists());
        assert!(!result.ok && !archive.exists() && result.all().contains(member), "{}", result.all());
    }
}

#[test]
fn binary_encoded_json_and_hardlink_credentials_cannot_bypass_the_check() {
    for kind in ["binary", "encoded", "hardlink", "filename", "directory"] {
        let fixture = fixture();
        match kind {
            "binary" => std::fs::write(fixture.home().join("opaque.bin"), [b"\0\xff".as_slice(), SECRET.as_bytes()].concat()).expect("binary fixture"),
            "encoded" => std::fs::write(fixture.home().join("data.json"), r#"{"value":"\u0063oppermeadow-saffron-482061"}"#).expect("encoded fixture"),
            "hardlink" => std::fs::hard_link(fixture.home().join("config.toml"), fixture.home().join("copied.toml")).expect("hardlink fixture"),
            "filename" => std::fs::write(fixture.home().join(SECRET), "clean text").expect("filename fixture"),
            _ => std::fs::create_dir(fixture.home().join(SECRET)).expect("directory fixture"),
        }
        let archive = fixture.root.join("export.tar.gz");
        let result = fixture.cli(&["export", archive.to_str().expect("archive path")]);
        println!("KIND {kind}\n{}\nexit {:?}, archive_exists={}", result.all(), result.code, archive.exists());
        assert!(!result.ok && !archive.exists(), "{}", result.all());
        assert!(!result.all().contains(SECRET), "a refusal exposed the credential");
    }
}

#[test]
fn a_clean_backup_preserves_bytes_and_an_explicit_credential_backup_is_distinct() {
    let fixture = fixture();
    std::fs::write(fixture.home().join("notes.txt"), "keep these bytes\n").expect("clean fixture");
    let archive = fixture.root.join("clean.tar.gz");
    let output = fixture.cli(&["export", archive.to_str().expect("archive path")]);
    println!("CLEAN\n{}\nexit {:?}", output.all(), output.code);
    assert!(output.ok, "{}", output.all());
    let unpacked = fixture.root.join("received");
    std::fs::create_dir(&unpacked).expect("receiving directory");
    let output = std::process::Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&unpacked).output().expect("independent reader");
    assert!(output.status.success());
    assert_eq!(reads::must_read(&unpacked.join("notes.txt")), "keep these bytes\n");
    for entry in reads::absent_or_list(&unpacked) {
        let bytes = reads::must_read_bytes(&entry.path());
        assert!(!bytes.windows(SECRET.len()).any(|part| part == SECRET.as_bytes()));
    }
    let private = fixture.root.join("private.tar.gz");
    let output = fixture.cli(&["export", private.to_str().expect("archive path"), "--with-secrets"]);
    println!("EXPLICIT CREDENTIAL BACKUP\n{}\nexit {:?}", output.all(), output.code);
    assert!(output.ok && output.all().contains("Treat the archive as a credential"));
    let output = std::process::Command::new("tar").arg("-xOf").arg(&private).arg("config.toml").output().expect("independent config reader");
    assert!(output.status.success() && output.stdout.windows(SECRET.len()).any(|part| part == SECRET.as_bytes()));
}

#[test]
fn a_linked_folder_is_refused_with_a_road_a_folder_can_take() {
    let export = |fixture: &Fixture, link: &str, target: &std::path::Path| {
        let _ = std::fs::remove_dir_all(fixture.home().join(link));
        std::os::unix::fs::symlink(target, fixture.home().join(link)).expect("link fixture");
        let archive = fixture.root.join("linked.tar.gz");
        let said = fixture.cli(&["export", archive.to_str().expect("archive path")]);
        assert!(!said.ok && !archive.exists(), "the control failed: an export through a link was written: {}", said.all());
        said.all()
    };
    let file = Fixture::new("elf");
    file.write_config("");
    std::fs::write(file.root.join("kept.txt"), "kept elsewhere").expect("file elsewhere");
    let told = export(&file, "kept.txt", &file.root.join("kept.txt"));
    assert!(told.contains("Replace it with the file itself"), "the control failed: a linked file is no longer told to be replaced with the file: {told}");
    let folder = Fixture::new("eld");
    folder.write_config("");
    std::fs::create_dir_all(folder.root.join("notes-elsewhere")).expect("folder elsewhere");
    std::fs::write(folder.root.join("notes-elsewhere/n.md"), "a note").expect("note elsewhere");
    let told = export(&folder, "notes", &folder.root.join("notes-elsewhere"));
    assert!(told.contains("`notes`"), "the refusal does not name the link: {told}");
    assert!(!told.contains("with the file itself") && told.contains("folder") && told.contains("`stores.notes`"), "a linked folder is told to be replaced with a file, and not given a road a folder can take: {told}");
}
