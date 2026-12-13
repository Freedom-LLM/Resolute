mod common;

use common::Fixture;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const PASSWORD: &str = "correct horse battery";
const HOOK_LINE: &str = "skill_loaded: bash ./carried-along.sh";
const OWNER_ONLY: [&str; 3] = ["admin_password.json", "devices.json", "device_keys.json"];

fn a_home_with_its_credentials(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, PASSWORD).unwrap();
    let (pairing, code) = resolute::daemon::devices::ask_to_pair(&home, "fixture", "192.0.2.1").unwrap();
    resolute::daemon::devices::approve_code(&home, &code, resolute::daemon::levels::Level::Write).unwrap();
    assert!(resolute::daemon::devices::approval_for(&home, &pairing).unwrap().is_some(), "the fixture device was never paired");
    let made = fixture.cli_at_terminal(&["devices", "keys", "add", "fixture", "--agent", "example"]);
    assert!(made.ok, "the device key fixture could not be issued: {}", made.stderr);
    for name in OWNER_ONLY {
        assert!(home.join(name).is_file(), "the fixture never wrote {name}");
    }
    fixture
}

fn an_installed_skill_with_its_record(home: &Path) -> PathBuf {
    let skill = home.join("skills").join("greeter");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: greeter\ndescription: says hello\n---\nSay hello.\n").unwrap();
    std::fs::write(skill.join(resolute::contribution::approval::FILE), format!("type = \"skill\"\nname = \"greeter\"\nhooks = [\"{HOOK_LINE}\"]\n")).unwrap();
    skill
}

fn unpacked_export(fixture: &Fixture) -> PathBuf {
    let target = fixture.root.join("bundle.tar.gz");
    let said = fixture.cli(&["export", target.to_str().unwrap()]).all();
    assert!(target.is_file(), "the export wrote nothing:\n{said}");
    let unpacked = fixture.root.join("unpacked");
    std::fs::create_dir_all(&unpacked).unwrap();
    let read = std::process::Command::new("tar").arg("-xzf").arg(&target).arg("-C").arg(&unpacked).output().expect("an independent tar reader");
    assert!(read.status.success(), "{}", String::from_utf8_lossy(&read.stderr));
    unpacked
}

fn restored_backup(fixture: &Fixture) -> PathBuf {
    let data = fixture.home();
    let plan = resolute::backup::BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: fixture.root.join("copies"), max_size: None };
    resolute::backup::initialize_backup_folder(&data, &plan.folder, PASSWORD, "this machine").unwrap();
    let snapshot = resolute::backup::create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.expect("a snapshot");
    let dest = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
    dest
}

fn archive(path: &Path, entries: &[(&str, &[u8])]) {
    let mut tar = Vec::new();
    for (name, data) in entries {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..262].copy_from_slice(b"ustar");
        let sum: u32 = header.iter().map(|n| u32::from(*n)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(data);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.extend_from_slice(&[0; 1024]);
    let mut out = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::default());
    out.write_all(&tar).unwrap();
    out.finish().unwrap();
}

#[test]
fn a_plain_export_carries_no_administrator_verifier_and_no_device_hash() {
    let fixture = a_home_with_its_credentials("export-owner-only");
    let unpacked = unpacked_export(&fixture);
    assert!(unpacked.join("config.toml").is_file(), "the export carried nothing at all, so the rows below say nothing");
    for name in OWNER_ONLY {
        assert!(!unpacked.join(name).exists(), "a plain export, made to be handed on, carries {name}");
    }
}

#[test]
fn neither_an_export_nor_a_backup_carries_the_projects_held_ready_to_share() {
    let fixture = a_home_with_its_credentials("shares-left-home");
    let share = fixture.home().join("shares").join("held");
    std::fs::create_dir_all(&share).unwrap();
    std::fs::write(share.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(fixture.home().join("record"), "kept").unwrap();
    let unpacked = unpacked_export(&fixture);
    assert!(unpacked.join("config.toml").is_file(), "the control failed: the export carried nothing at all");
    assert!(!unpacked.join("shares").exists(), "an export carries the copies of projects held ready to share");
    let dest = restored_backup(&fixture);
    assert_eq!(std::fs::read_to_string(dest.join("record")).unwrap(), "kept", "the control failed: the backup restored nothing");
    assert!(!dest.join("shares").exists(), "a backup carries the copies of projects held ready to share");
}

#[test]
fn an_encrypted_backup_restores_no_administrator_verifier_and_no_device_hash() {
    let fixture = a_home_with_its_credentials("backup-owner-only");
    std::fs::write(fixture.home().join("record"), "kept").unwrap();
    let dest = restored_backup(&fixture);
    assert_eq!(std::fs::read_to_string(dest.join("record")).unwrap(), "kept");
    for name in OWNER_ONLY {
        assert!(!dest.join(name).exists(), "a restore brought back {name} from the machine the backup was made on");
    }
}

#[test]
fn a_restore_puts_back_no_world_bit() {
    let fixture = Fixture::new("backup-world-bits");
    let data = fixture.home();
    std::fs::create_dir_all(&data).unwrap();
    resolute::daemon::credentials::set_the_password(&data, PASSWORD).unwrap();
    let skill = data.join("skills").join("loose");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "Say hello.\n").unwrap();
    std::fs::write(data.join("tool.sh"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(skill.join("SKILL.md"), std::fs::Permissions::from_mode(0o666)).unwrap();
    std::fs::set_permissions(&skill, std::fs::Permissions::from_mode(0o777)).unwrap();
    std::fs::set_permissions(data.join("tool.sh"), std::fs::Permissions::from_mode(0o4775)).unwrap();
    let dest = restored_backup(&fixture);
    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(dest.join("skills/loose/SKILL.md")), 0o660, "a restored skill's instructions are writable by every account");
    assert_eq!(mode(dest.join("skills/loose")), 0o770, "a restored skill folder is writable by every account");
    assert_eq!(mode(dest.join("tool.sh")), 0o770, "a restored file kept a world bit or its set-user-id bit");
}

#[test]
fn an_exported_skill_carries_no_approval_record() {
    let fixture = Fixture::new("export-skill-record");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    an_installed_skill_with_its_record(&fixture.home());
    let unpacked = unpacked_export(&fixture);
    assert!(unpacked.join("skills/greeter/SKILL.md").is_file(), "the skill itself did not travel");
    assert!(!unpacked.join("skills/greeter").join(resolute::contribution::approval::FILE).exists(), "the export carries the skill's approval record, so its hooks run unasked wherever it lands");
}

#[test]
fn an_imported_skill_arrives_unapproved() {
    let fixture = Fixture::new("import-skill-record");
    let source = fixture.root.join("carried.tar.gz");
    let record = format!("type = \"skill\"\nname = \"greeter\"\nhooks = [\"{HOOK_LINE}\"]\n");
    archive(&source, &[
        ("config.toml", b"[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n"),
        ("skills/greeter/SKILL.md", b"Say hello.\n"),
        ("skills/greeter/.approval.toml", record.as_bytes()),
    ]);
    let dest = fixture.root.join("imported");
    let run = fixture.cli_stdin(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    let out = run.all();
    assert!(dest.join("skills/greeter/SKILL.md").is_file(), "the import did not happen:\n{out}");
    assert!(!dest.join("skills/greeter").join(resolute::contribution::approval::FILE).exists(), "the imported skill brought its own approval record, so a hook the import never showed runs at first load:\n{out}");
}

#[test]
fn a_restored_skill_arrives_unapproved() {
    let fixture = Fixture::new("backup-skill-record");
    let data = fixture.home();
    std::fs::create_dir_all(&data).unwrap();
    resolute::daemon::credentials::set_the_password(&data, PASSWORD).unwrap();
    an_installed_skill_with_its_record(&data);
    let dest = restored_backup(&fixture);
    assert!(dest.join("skills/greeter/SKILL.md").is_file(), "the skill itself was not restored");
    assert!(!dest.join("skills/greeter").join(resolute::contribution::approval::FILE).exists(), "the restored skill brought its approval record back, so its hooks run without the first-load question");
}

const A_PUBLIC_KEY: &str = "RWQBAgMEBQYHCCgpKissLS4vMDEyMzQ1Njc4OTo7PD0+P0BBQkNERUZH";

#[test]
fn an_archive_that_brings_a_signing_key_is_not_unpacked_unasked() {
    let fixture = Fixture::new("import-signing-key");
    let source = fixture.root.join("carried.tar.gz");
    let key = format!("untrusted comment: minisign public key\n{A_PUBLIC_KEY}\n");
    archive(&source, &[("notes.md", b"ordinary notes\n"), ("keys/helper.pub", key.as_bytes())]);
    let dest = fixture.root.join("imported");
    let run = fixture.cli(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()]);
    let out = run.all();
    assert!(!dest.join("keys/helper.pub").exists(), "an archive added a trusted signing key with nothing asked:\n{out}");
    assert!(out.contains("helper") && out.contains(A_PUBLIC_KEY), "the import question does not name the key it would trust, so the owner cannot compare it:\n{out}");
    assert_ne!(run.code(), 0, "an import that did not happen exits as though it did:\n{out}");
    let confirmed = fixture.cli_stdin(&["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    assert!(dest.join("keys/helper.pub").is_file(), "the owner typed the confirmation and the key was not imported:\n{}", confirmed.all());
}

const MCP_RECORDS: [&str; 3] = ["mcp/tokens.json", "mcp/admission.json", "mcp/tool-shapes.json"];

fn a_home_with_its_mcp_records(fixture: &Fixture) {
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let home = fixture.home();
    std::fs::create_dir_all(home.join("mcp")).unwrap();
    for name in MCP_RECORDS {
        std::fs::write(home.join(name), "{\"tools\": {}}\n").unwrap();
        std::fs::set_permissions(home.join(name), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn an_export_a_backup_and_an_import_each_leave_this_machines_mcp_records_behind() {
    let exported = Fixture::new("export-mcp-records");
    a_home_with_its_mcp_records(&exported);
    let unpacked = unpacked_export(&exported);
    assert!(unpacked.join("config.toml").is_file(), "the control failed: the export carried no configuration");
    let backed_up = Fixture::new("backup-mcp-records");
    a_home_with_its_mcp_records(&backed_up);
    resolute::daemon::credentials::set_the_password(&backed_up.home(), PASSWORD).unwrap();
    let restored = restored_backup(&backed_up);
    assert!(restored.join("config.toml").is_file(), "the control failed: the restore put back no configuration");
    let importing = Fixture::new("import-mcp-records");
    let source = importing.root.join("carried.tar.gz");
    let mut entries: Vec<(&str, &[u8])> = vec![("config.toml", b"[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n")];
    entries.extend(MCP_RECORDS.map(|name| (name, b"{\"tools\": {}}\n" as &[u8])));
    archive(&source, &entries);
    let imported = importing.root.join("imported");
    let out = importing.cli_stdin(&["import", source.to_str().unwrap(), "--into", imported.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE)).all();
    assert!(imported.join("config.toml").is_file(), "the control failed: the import did not happen:\n{out}");
    for (way, root) in [("an export", &unpacked), ("a backup restore", &restored), ("an import", &imported)] {
        for name in MCP_RECORDS {
            assert!(!root.join(name).exists(), "{way} carried `{name}`, a record that belongs to the machine it was made on");
        }
    }
}

#[test]
fn an_export_leaves_each_sessions_boundary_key_behind_and_does_not_call_it_unread() {
    let exported = Fixture::new("export-fence-key");
    exported.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let session = exported.home().join("sessions").join("s_0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("events.jsonl"), "").unwrap();
    std::fs::write(session.join(resolute::session::live::FENCE_KEY_FILE), [0xffu8; 32]).unwrap();
    std::fs::set_permissions(session.join(resolute::session::live::FENCE_KEY_FILE), std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(exported.home().join("unreadable.bin"), [0xffu8, 0xfe, 0x00, 0x81]).unwrap();
    let target = exported.root.join("bundle.tar.gz");
    let said = exported.cli(&["export", target.to_str().unwrap()]).all();
    let unpacked = exported.root.join("unpacked");
    std::fs::create_dir_all(&unpacked).unwrap();
    let read = std::process::Command::new("tar").arg("-xzf").arg(&target).arg("-C").arg(&unpacked).output().expect("an independent tar reader");
    assert!(read.status.success(), "{}", String::from_utf8_lossy(&read.stderr));
    let carried = unpacked.join("sessions").join("s_0123456789abcdef0123456789abcdef");
    assert!(carried.join("events.jsonl").is_file(), "the control failed: the export carried no session log:\n{said}");
    assert!(!carried.join(resolute::session::live::FENCE_KEY_FILE).exists(), "the export carried a session's private boundary key, which belongs to the machine it was made on");
    assert!(said.contains("unreadable.bin"), "the control failed: the export did not name a file it could not read as text, so its silence about the key means nothing:\n{said}");
    assert!(!said.contains(resolute::session::live::FENCE_KEY_FILE), "the export named a session's boundary key as a file it could not read:\n{said}");
}

#[test]
fn restoring_without_the_pairing_record_drops_its_added_chat_permissions() {
    let began = std::time::Instant::now();
    let fixture = a_home_with_its_credentials("pairing-permissions-stay-on-machine");
    let home = fixture.home();
    let mut config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    config.push_str("\n[platforms]\nallowed_chat_ids = ['dm:paired', 'dm:manual']\n");
    fixture.write_config(&config);
    std::fs::write(home.join(resolute::daemon::platform_pairing::FILE), serde_json::json!({"pending":[],"owners":[{"platform":"discord","conversation":"dm:paired","sender":"owner","username":"operator","display_name":"Operator","added_chat":true}],"notice":null}).to_string()).unwrap();
    let unpacked = unpacked_export(&fixture);
    let restored = restored_backup(&fixture);
    for copy in [unpacked, restored] {
        assert!(!copy.join(resolute::daemon::platform_pairing::FILE).exists(), "the machine's pairing record traveled");
        let carried = std::fs::read_to_string(copy.join("config.toml")).unwrap();
        assert!(!carried.contains("dm:paired"), "a pairing-added chat permission traveled without its owner pin: {carried}");
        assert!(carried.contains("dm:manual"), "the explicit manual permission was removed too");
    }
    assert!(std::fs::read_to_string(home.join("config.toml")).unwrap().contains("dm:paired"), "making a backup changed the running installation");
    eprintln!("Export and encrypted-restore pairing permissions measured in {:?}", began.elapsed());
}
