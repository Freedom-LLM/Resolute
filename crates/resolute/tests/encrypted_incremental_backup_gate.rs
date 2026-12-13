mod common;
use resolute::backup::*;
use std::path::{Path, PathBuf};
use std::os::unix::fs::PermissionsExt;

const PASSWORD: &str = "correct horse battery";
fn backup_fixture(label: &str) -> (common::Fixture, PathBuf, BackupPlan) {
    let fixture = common::Fixture::new(label);
    let data = fixture.home();
    std::fs::create_dir_all(&data).unwrap();
    resolute::daemon::credentials::set_the_password(&data, PASSWORD).unwrap();
    let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: fixture.root.join("copies"), max_size: None };
    initialize_backup_folder(&data, &plan.folder, PASSWORD, "this machine").unwrap();
    (fixture, data, plan)
}
fn chunk_count(folder: &Path) -> usize { std::fs::read_dir(folder.join("chunks")).unwrap().count() }
#[test]
fn unchanged_data_adds_no_chunks_and_a_changed_piece_adds_only_one() {
    let (_f, data, plan) = backup_fixture("backup-incremental");
    let original = [vec![b'x'; BACKUP_CHUNK_BYTES], vec![b'z'; BACKUP_CHUNK_BYTES]].concat();
    std::fs::write(data.join("record"), &original).unwrap();
    let first = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap();
    assert!(first.snapshot.is_some());
    let chunks = chunk_count(&plan.folder);
    assert_eq!(create_backup_snapshot(&data, &plan, 2, u64::MAX).unwrap().new_bytes, 0);
    assert_eq!(chunk_count(&plan.folder), chunks);
    let mut changed = original;
    changed[BACKUP_CHUNK_BYTES + 7] = b'y';
    std::fs::write(data.join("record"), changed).unwrap();
    let changed_copy = create_backup_snapshot(&data, &plan, 3, u64::MAX).unwrap();
    assert_eq!(changed_copy.new_bytes, BACKUP_CHUNK_BYTES as u64 + 28);
    assert_eq!(chunk_count(&plan.folder), chunks + 1);
}
#[test]
fn restore_verifies_bytes_and_modes_and_encrypts_paths_and_contents() {
    let (f, data, plan) = backup_fixture("backup-roundtrip");
    let marker = "planted-private-backup-marker";
    std::fs::write(data.join(marker), marker).unwrap();
    std::fs::set_permissions(data.join(marker), std::fs::Permissions::from_mode(0o660)).unwrap();
    std::fs::write(data.join("secrets.toml"), "api_key = \"a-secret-that-must-be-excluded\"\n").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    for directory in [&plan.folder, &plan.folder.join("chunks"), &plan.folder.join("snapshots")] {
        for path in std::fs::read_dir(directory).unwrap().map(|p| p.unwrap().path()).filter(|p| p.is_file()) {
            let body = std::fs::read(path).unwrap();
            assert!(!body.windows(marker.len()).any(|w| w == marker.as_bytes()));
            assert!(!body.windows(b"a-secret-that-must-be-excluded".len()).any(|w| w == b"a-secret-that-must-be-excluded"));
        }
    }
    let dest = f.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
    assert_eq!(std::fs::read(dest.join(marker)).unwrap(), marker.as_bytes());
    assert_eq!(std::fs::metadata(dest.join(marker)).unwrap().permissions().mode() & 0o777, 0o660);
    assert!(!dest.join("secrets.toml").exists());
    assert!(!dest.join("backup-master.key").exists());
    assert!(!dest.join("admin_password.json").exists());
}
#[test]
fn damaged_chunks_and_manifests_and_wrong_password_write_nothing() {
    let (f, data, plan) = backup_fixture("backup-authentication");
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let dest = f.root.join("restored");
    assert!(common::restore_snapshot(&plan.folder, &snapshot, "wrong password", &dest).is_err());
    assert!(!dest.exists());
    let chunk = std::fs::read_dir(plan.folder.join("chunks")).unwrap().next().unwrap().unwrap().path();
    for path in [chunk, plan.folder.join("snapshots").join(&snapshot)] {
        let original = std::fs::read(&path).unwrap();
        let mut damaged = original.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        std::fs::write(&path, damaged).unwrap();
        let refusal = common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap_err();
        std::fs::write(&path, original).unwrap();
        assert!(refusal.contains(path.file_name().unwrap().to_str().unwrap()), "{refusal}");
        assert!(!dest.exists());
    }
}
#[test]
fn pruning_keeps_exactly_the_limit_without_orphans_and_full_drives_get_a_notice() {
    let (_f, data, mut plan) = backup_fixture("backup-pruning");
    plan.keep = 1;
    std::fs::write(data.join("record"), "first").unwrap();
    create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap();
    std::fs::write(data.join("record"), "second").unwrap();
    create_backup_snapshot(&data, &plan, 2, u64::MAX).unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
    assert_eq!(chunk_count(&plan.folder), 1);
    let skipped = create_backup_snapshot(&data, &plan, 3, BACKUP_FREE_FLOOR - 1).unwrap();
    assert!(skipped.snapshot.is_none());
    assert!(skipped.notice.unwrap().contains("free"));
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
}
#[test]
fn an_injected_clock_obeys_the_time_and_selected_days_and_empty_means_none() {
    let (_f, _data, mut plan) = backup_fixture("backup-clock");
    let monday = 1_601_867_700i64;
    assert!(backup_schedule_due(&plan, monday));
    assert!(!backup_schedule_due(&plan, monday + 60));
    plan.days = vec!["tue".into()];
    assert!(!backup_schedule_due(&plan, monday));
    assert!(backup_schedule_due(&plan, monday + 86400));
    plan.days.clear();
    assert!(!backup_schedule_due(&plan, monday));
    plan.enabled = false;
    plan.days = vec!["every".into()];
    assert!(!backup_schedule_due(&plan, monday));
}
#[test]
fn a_missing_chunk_refuses_by_name_without_creating_the_destination() {
    let (f, data, plan) = backup_fixture("backup-missing");
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let chunk = std::fs::read_dir(plan.folder.join("chunks")).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_file(&chunk).unwrap();
    let dest = f.root.join("restored");
    let refusal = common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap_err();
    assert!(refusal.contains(chunk.file_name().unwrap().to_str().unwrap()), "{refusal}");
    assert!(!dest.exists());
}
#[test]
fn resetting_the_password_rewraps_every_known_folder_and_the_key_stays_private() {
    let (f, data, plan) = backup_fixture("backup-rewrap");
    let second = f.root.join("other-copies");
    initialize_backup_folder(&data, &second, PASSWORD, "this machine").unwrap();
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let first_name = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let mut other = plan.clone();
    other.folder = second;
    let second_name = create_backup_snapshot(&data, &other, 1, u64::MAX).unwrap().snapshot.unwrap();
    resolute::daemon::credentials::set_the_password(&data, "a different long password").unwrap();
    for (index, (folder, name)) in [(&plan.folder, first_name), (&other.folder, second_name)].into_iter().enumerate() {
        let dest = f.root.join(format!("restored-{index}"));
        assert!(common::restore_snapshot(folder, &name, PASSWORD, &dest).is_err());
        assert!(!dest.exists());
        common::restore_snapshot(folder, &name, "a different long password", &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("record")).unwrap(), b"record bytes");
    }
    assert_eq!(std::fs::metadata(data.join("backup-master.key")).unwrap().permissions().mode() & 0o777, 0o600);
}
#[test]
fn the_daemon_scheduler_persists_its_minute_and_uses_the_shared_backup_checks() {
    let (_f, data, plan) = backup_fixture("backup-scheduler");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    let monday = 1_601_867_700i64;
    let mut last = None;
    let notices = std::cell::RefCell::new(Vec::new());
    let tell = |status: &serde_json::Value| notices.borrow_mut().push(status.clone());
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday - 60, &mut last, &tell).unwrap();
    assert!(list_backup_snapshots(&plan.folder).unwrap().is_empty());
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday, &mut last, &tell).unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday + 10, &mut last, &tell).unwrap();
    let mut restarted = None;
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday + 20, &mut restarted, &tell).unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
    assert_eq!(notices.borrow().len(), 1);
    let skipped = resolute::daemon::backups::run_operator_backup(&data, &plan, monday + 86400, 0).unwrap();
    assert!(skipped.notice.is_some());
    assert!(resolute::daemon::backups::operator_backup_status(&data, Some(&config)).unwrap()["notice"].as_str().unwrap().contains("free"));
}
#[test]
fn a_manual_backup_that_fails_is_recorded_as_the_latest_attempt_and_keeps_the_last_good_copy() {
    let (_f, data, plan) = backup_fixture("manual-backup-fails");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    let monday = 1_601_867_700i64;
    let made = resolute::daemon::backups::run_operator_backup(&data, &plan, monday, u64::MAX).unwrap();
    let first = made.snapshot.expect("the control failed: the first manual backup was not made");
    std::fs::remove_dir_all(&plan.folder).unwrap();
    let tuesday = monday + 86400;
    assert!(resolute::daemon::backups::run_operator_backup(&data, &plan, tuesday, u64::MAX).is_err(), "a backup into a missing folder did not fail");
    let status = resolute::daemon::backups::operator_backup_status(&data, Some(&config)).unwrap();
    assert_eq!(status["at"].as_i64(), Some(tuesday), "the failed manual run is not the latest one recorded: {status}");
    assert!(status["notice"].as_str().is_some_and(|notice| notice.starts_with("Backup failed: ")), "the failed manual run does not say why: {status}");
    assert_eq!(status["last_copy"]["snapshot"].as_str(), Some(first.as_str()), "the last good copy was lost with the failed attempt: {status}");
}

#[test]
fn a_scheduled_backup_that_fails_is_recorded_as_the_latest_and_told_to_pages() {
    let (_f, data, plan) = backup_fixture("backup-fails");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    let monday = 1_601_867_700i64;
    let notices = std::cell::RefCell::new(Vec::new());
    let tell = |status: &serde_json::Value| notices.borrow_mut().push(status.clone());
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday, &mut None, &tell).unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1, "the control failed: the first scheduled backup was not made");
    std::fs::remove_dir_all(&plan.folder).unwrap();
    let tuesday = monday + 86400;
    let failed = resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), tuesday, &mut None, &tell);
    let status = resolute::daemon::backups::operator_backup_status(&data, Some(&config)).unwrap();
    assert!(failed.is_err(), "a backup into a missing folder did not fail");
    assert_eq!(status["at"].as_i64(), Some(tuesday), "the failed run is not the latest one recorded: {status}");
    assert!(status["snapshot"].is_null(), "the failed run still names the previous snapshot: {status}");
    assert!(status["notice"].as_str().is_some_and(|notice| notice.starts_with("Backup failed: ")), "the failed run does not say why: {status}");
    assert_eq!(notices.borrow().len(), 2, "pages were not told the backup failed");
    assert_eq!(notices.borrow()[1]["at"].as_i64(), Some(tuesday), "pages were told something other than the failed run");
}
#[test]
fn the_size_cap_drops_oldest_and_a_too_small_cap_skips_without_new_members() {
    let (_f, data, mut plan) = backup_fixture("backup-size-cap");
    std::fs::write(data.join("record"), vec![b'a'; 4096]).unwrap();
    create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap();
    let size = resolute::backup::backup_space_used(&plan.folder).unwrap();
    plan.keep = 7;
    plan.max_size = Some(size + 64);
    std::fs::write(data.join("record"), vec![b'b'; 4096]).unwrap();
    create_backup_snapshot(&data, &plan, 2, u64::MAX).unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
    assert!(resolute::backup::backup_space_used(&plan.folder).unwrap() <= plan.max_size.unwrap());
    plan.max_size = Some(1);
    let before = chunk_count(&plan.folder);
    assert!(create_backup_snapshot(&data, &plan, 3, u64::MAX).unwrap().notice.is_some());
    assert_eq!(chunk_count(&plan.folder), before);
}
#[test]
fn all_page_backup_messages_require_admin_and_generic_enable_cannot_skip_the_password() {
    use resolute::daemon::{levels::{Level, level_needed}, protocol::ClientMessage};
    for message in [ClientMessage::BackupNow, ClientMessage::BackupStatus, ClientMessage::BackupConfigure { enabled: true, time: "03:15".into(), days: vec![], keep: 7, folder: "/backup".into(), max_size: 0, password: PASSWORD.into() }] {
        assert_eq!(level_needed(&message), Level::Admin);
        assert_eq!(ClientMessage::parse(&message.to_json().to_string()).unwrap(), message);
    }
    let (_f, data, plan) = backup_fixture("backup-enable-gate");
    assert!(resolute::daemon::settings::validate_setting_write(&data, "backup.enabled", "true").is_err());
    assert!(resolute::daemon::backups::configure_operator_backup(&data, &plan, "wrong password", "this machine").is_err());
    assert!(!data.join("config.toml").exists());
}
#[test]
fn model_weights_and_project_folders_and_daemon_logs_are_outside_the_copy() {
    let (f, data, plan) = backup_fixture("backup-scope");
    for folder in ["models", "projects", "logs"] {
        std::fs::create_dir_all(data.join(folder)).unwrap();
        std::fs::write(data.join(folder).join("private-marker"), "excluded bytes").unwrap();
    }
    std::fs::write(data.join("update.log"), "excluded bytes").unwrap();
    std::fs::write(data.join("notes.txt"), "included bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let dest = f.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
    for path in ["models", "projects", "logs", "update.log"] { assert!(!dest.join(path).exists(), "{path} was backed up"); }
    assert_eq!(std::fs::read(dest.join("notes.txt")).unwrap(), b"included bytes");
}
#[test]
fn the_backup_page_carries_the_password_days_space_and_skip_notice() {
    use std::process::{Command, Stdio};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let child = common::processes::Owned::adopt(Command::new("node").arg("dashboard/tests/backups-page.cjs").current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let result = child.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 3, "{said}");
    println!("{said}");
}
#[test]
fn the_private_machine_key_never_leaves_in_an_export_archive() {
    let (f, data, _plan) = backup_fixture("backup-export-key");
    let output = common::processes::Owned::adopt(std::process::Command::new(common::BIN).args(["export", f.root.join("copy.tar.gz").to_str().unwrap(), "--with-secrets"]).env("RESOLUTE_HOME", &data).current_dir(f.project()).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let entries = resolute::storage::archive::read(std::fs::File::open(f.root.join("copy.tar.gz")).unwrap()).unwrap();
    assert!(!entries.iter().any(|entry| entry.path == Path::new("backup-master.key")));
}
#[test]
fn the_cli_restores_with_only_the_folder_and_password_on_a_fresh_machine() {
    let (f, data, plan) = backup_fixture("backup-cli");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    std::fs::write(data.join("record"), b"saved bytes").unwrap();
    assert!(!f.cli(&["config", "set", "backup.enabled", "true"]).ok);
    let unset = f.cli(&["config", "unset", "backup.enabled"]);
    assert!(
        !unset.ok && unset.all().contains("user password"),
        "`config unset backup.enabled` turned scheduled backups off without the password: {}",
        unset.all()
    );
    let made = f.cli(&["backup", "now"]);
    assert!(made.ok, "{}", made.all());
    let listed = f.cli(&["backup", "list"]);
    assert!(listed.ok, "{}", listed.all());
    let snapshot = listed.stdout.trim();
    assert!(!snapshot.is_empty());
    let fresh = common::Fixture::new("backup-fresh-machine");
    let dest = fresh.root.join("restored");
    let args = ["backup", "restore", snapshot, "--folder", plan.folder.to_str().unwrap(), "--into", dest.to_str().unwrap()];
    let wrong = fresh.cli_stdin(&args, "wrong password\n");
    assert!(!wrong.ok, "{}", wrong.all());
    assert!(!dest.exists());
    let right = fresh.cli_stdin(&args, &format!("{PASSWORD}\n"));
    assert!(right.ok, "{}", right.all());
    assert_eq!(std::fs::read(dest.join("record")).unwrap(), b"saved bytes");
    assert!(!right.all().contains(PASSWORD));
    let reversed = common::Fixture::new("backup-fresh-machine-reversed");
    let other = reversed.root.join("restored");
    let flipped = reversed.cli_stdin(&["backup", "restore", snapshot, "--into", other.to_str().unwrap(), "--folder", plan.folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(flipped.ok, "`--into` before `--folder` was refused: {}", flipped.all());
    assert_eq!(std::fs::read(other.join("record")).unwrap(), b"saved bytes");
    let new_machine = common::Fixture::new("backup-new-machine-data-root");
    let alone = new_machine.cli_stdin(&["backup", "restore", snapshot, "--folder", plan.folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(alone.ok, "a new machine restoring with `--folder` alone, into its own data root, was refused: {}", alone.all());
    assert_eq!(std::fs::read(new_machine.home().join("record")).unwrap(), b"saved bytes");
    let disabled = f.cli_stdin(&["backup", "disable"], &format!("{PASSWORD}\n"));
    assert!(disabled.ok, "{}", disabled.all());
    assert!(!resolute::daemon::backups::backup_plan_from_config(&resolute::config::load_for_the_daemon(&data).unwrap()).unwrap().enabled);
}
#[test]
fn turning_backups_off_needs_no_folder_choice_and_invalid_days_are_refused_on_both_roads() {
    let (_f, data, mut plan) = backup_fixture("backup-off");
    plan.enabled = false;
    plan.folder = PathBuf::new();
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    assert!(!resolute::daemon::backups::backup_plan_from_config(&config).unwrap().enabled);
    plan.enabled = true;
    plan.folder = data.parent().unwrap().join("copies");
    plan.days = vec!["every".into(), "mon".into()];
    assert!(resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").is_err());
    assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).is_err());
    plan.days = vec!["not-a-day".into()];
    assert!(resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").is_err());
    assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).is_err());
    plan.days = vec!["every".into()];
    for time in ["+3:15", "03:+5", "24:00", "03:60", "3:15"] {
        plan.time = time.into();
        assert!(resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").is_err(), "{time} was accepted");
        assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).is_err());
    }
}
fn independently_sealed_backup_member(key: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
    let nonce = [9u8; 12];
    let key = ring::aead::LessSafeKey::new(ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, key).unwrap());
    let mut sealed = data.to_vec();
    key.seal_in_place_append_tag(ring::aead::Nonce::assume_unique_for_key(nonce), ring::aead::Aad::from(name.as_bytes()), &mut sealed).unwrap();
    [nonce.as_slice(), &sealed].concat()
}
#[test]
fn a_folder_carries_its_kdf_count_so_a_password_hash_upgrade_cannot_strand_it() {
    let (f, data, plan) = backup_fixture("backup-kdf-parameters");
    std::fs::write(data.join("record"), "saved bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let master = std::fs::read(data.join("backup-master.key")).unwrap();
    let rounds = resolute::daemon::credentials::ITERATIONS + 1;
    let salt = [7u8; 16];
    let mut password_key = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(rounds).unwrap(), &salt, PASSWORD.as_bytes(), &mut password_key);
    let sealed = independently_sealed_backup_member(&password_key, "master.key", &master);
    let wrapper = [b"RBK1".as_slice(), &rounds.to_be_bytes(), salt.as_slice(), &sealed].concat();
    let binding_seed = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &master), b"backup master wrapper binding v1");
    let binding = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, binding_seed.as_ref()), &wrapper);
    std::fs::write(plan.folder.join("master.key"), [wrapper.as_slice(), binding.as_ref()].concat()).unwrap();
    let dest = f.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
    assert_eq!(std::fs::read(dest.join("record")).unwrap(), b"saved bytes");
}
#[test]
fn the_free_space_floor_increases_to_twice_the_last_copys_new_bytes() {
    let (_f, data, plan) = backup_fixture("backup-double-space");
    std::fs::write(data.join("record"), "saved bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let master = std::fs::read(data.join("backup-master.key")).unwrap();
    let path = plan.folder.join("snapshots").join(&snapshot);
    let cipher = std::fs::read(&path).unwrap();
    let nonce: [u8; 12] = cipher.get(..12).unwrap().try_into().unwrap();
    let mut body = cipher.get(12..).unwrap().to_vec();
    let key = ring::aead::LessSafeKey::new(ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, &master).unwrap());
    let opened = key.open_in_place(ring::aead::Nonce::assume_unique_for_key(nonce), ring::aead::Aad::from(snapshot.as_bytes()), &mut body).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_slice(opened).unwrap();
    manifest["new_bytes"] = serde_json::json!(700_000_000u64);
    std::fs::write(&path, independently_sealed_backup_member(&master, &snapshot, &serde_json::to_vec(&manifest).unwrap())).unwrap();
    assert!(create_backup_snapshot(&data, &plan, 2, 1_399_999_999).unwrap().notice.is_some());
    assert!(create_backup_snapshot(&data, &plan, 2, 1_400_000_000).unwrap().snapshot.is_some());
}
#[test]
fn a_password_change_that_cannot_commit_does_not_change_the_backup_password() {
    let (_f, data, plan) = backup_fixture("backup-password-commit");
    let original_wrapper = std::fs::read(plan.folder.join("master.key")).unwrap();
    let password_file = data.join("admin_password.json");
    let saved = data.join("saved-password.json");
    std::fs::rename(&password_file, &saved).unwrap();
    std::fs::create_dir(&password_file).unwrap();
    let failed = resolute::daemon::credentials::set_the_password(&data, "a different long password");
    std::fs::remove_dir(&password_file).unwrap();
    std::fs::rename(&saved, &password_file).unwrap();
    assert!(failed.is_err());
    assert_eq!(std::fs::read(plan.folder.join("master.key")).unwrap(), original_wrapper);
    let before = std::fs::read(&password_file).unwrap();
    std::fs::rename(&plan.folder, data.parent().unwrap().join("disconnected-copies")).unwrap();
    assert!(resolute::daemon::credentials::set_the_password(&data, "a different long password").is_err());
    assert_eq!(std::fs::read(&password_file).unwrap(), before);
}
#[test]
fn an_unattended_backup_cannot_write_a_folder_wrapped_for_another_master() {
    let (_f, data, mut plan) = backup_fixture("backup-foreign-master");
    let (_other, _other_data, foreign) = backup_fixture("backup-foreign-folder");
    plan.folder = foreign.folder;
    std::fs::write(data.join("record"), b"local bytes").unwrap();
    assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).is_err());
    assert!(list_backup_snapshots(&plan.folder).unwrap().is_empty());
    assert_eq!(chunk_count(&plan.folder), 0);
}
#[test]
fn a_restored_machine_can_resume_the_original_backup_set_using_its_password() {
    let (_f, data, plan) = backup_fixture("backup-resume-source");
    std::fs::write(data.join("record"), b"saved bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let fresh = common::Fixture::new("backup-resume-destination");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &fresh.home()).unwrap();
    resolute::daemon::credentials::set_the_password(&fresh.home(), PASSWORD).unwrap();
    initialize_backup_folder(&fresh.home(), &plan.folder, PASSWORD, "this machine").unwrap();
    assert_eq!(create_backup_snapshot(&fresh.home(), &plan, 2, u64::MAX).unwrap().new_bytes, 0);
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 2);
    assert_eq!(std::fs::metadata(fresh.home().join("backup-master.key")).unwrap().permissions().mode() & 0o777, 0o600);
}
#[test]
fn a_registered_path_cannot_hide_a_replaced_or_damaged_wrapped_master() {
    let (_f, data, plan) = backup_fixture("backup-volume-identity");
    let (_other, _other_data, foreign) = backup_fixture("backup-volume-replacement");
    let wrapper = plan.folder.join("master.key");
    let original = std::fs::read(&wrapper).unwrap();
    let mut damaged = original.clone();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    std::fs::write(&wrapper, damaged).unwrap();
    let damaged_refusal = create_backup_snapshot(&data, &plan, 1, u64::MAX);
    std::fs::write(&wrapper, std::fs::read(foreign.folder.join("master.key")).unwrap()).unwrap();
    let foreign_refusal = create_backup_snapshot(&data, &plan, 2, u64::MAX);
    std::fs::write(&wrapper, original).unwrap();
    assert!(damaged_refusal.unwrap_err().contains("master.key"));
    assert!(foreign_refusal.unwrap_err().contains("master.key"));
    assert!(list_backup_snapshots(&plan.folder).unwrap().is_empty());
    assert_eq!(chunk_count(&plan.folder), 0);
}
#[test]
fn a_valid_clone_must_be_registered_before_it_can_be_used_unattended() {
    let (f, data, mut plan) = backup_fixture("backup-register-clone");
    let clone = f.root.join("cloned-folder");
    std::fs::create_dir_all(clone.join("chunks")).unwrap();
    std::fs::create_dir_all(clone.join("snapshots")).unwrap();
    std::fs::copy(plan.folder.join("master.key"), clone.join("master.key")).unwrap();
    plan.folder = clone;
    std::fs::write(data.join("record"), "saved bytes").unwrap();
    assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).is_err());
    assert!(list_backup_snapshots(&plan.folder).unwrap().is_empty());
    initialize_backup_folder(&data, &plan.folder, PASSWORD, "this machine").unwrap();
    assert!(create_backup_snapshot(&data, &plan, 1, u64::MAX).unwrap().snapshot.is_some());
}
#[test]
fn a_skipped_scheduled_backup_is_visible_without_opening_settings() {
    use std::process::{Command, Stdio};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    assert!(common::reads::must_read(&root.join("dashboard/src/App.tsx")).contains("<BackupNoticeBanner />"));
    let child = common::processes::Owned::adopt(Command::new("node").arg("dashboard/tests/backup-notice.cjs").current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let result = child.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "{said}");
    println!("{said}");
}

#[test]
fn a_damaged_status_record_does_not_stop_scheduled_backups() {
    let (_f, data, plan) = backup_fixture("backup-damaged-status");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    std::fs::write(data.join("backup-status.json"), "not a status").unwrap();
    assert!(
        resolute::daemon::backups::operator_backup_status(&data, Some(&config)).is_err(),
        "control: the damaged status record still reads, so this proves nothing"
    );
    let monday = 1_601_867_700i64;
    let mut last = None;
    let tell = |_: &serde_json::Value| {};
    resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), monday, &mut last, &tell)
        .unwrap_or_else(|why| panic!("a damaged status record stopped the scheduled backup: {why}"));
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1, "the scheduled backup did not run");
    assert!(resolute::daemon::backups::operator_backup_status(&data, Some(&config)).is_ok(), "the run did not write a fresh status record");
}



#[test]
fn a_scheduled_backup_over_an_unreadable_configuration_is_refused_in_the_backup_status() {
    let (_f, data, plan) = backup_fixture("backup-unread-configuration");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    std::fs::write(resolute::storage::Layout::at(&data).config(), "[limits\n").unwrap();
    assert!(resolute::config::load_for_the_daemon(&data).is_err(), "the control failed: the damaged configuration still loads, so this measures nothing");
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let said = data.join("ticks.log");
    let log = std::sync::Arc::new(resolute::daemon::log::DaemonLog::open(&said, false).unwrap());
    resolute::daemon::backups::begin_operator_backup_tick(&data, Some(&config), 1_791_170_100, &running, None, log).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while running.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(10)); }
    assert!(!running.load(std::sync::atomic::Ordering::SeqCst), "the backup worker did not finish");
    let logged = common::reads::absent_or_read(&said);
    assert!(list_backup_snapshots(&plan.folder).unwrap().is_empty(), "a backup ran on a configuration that cannot say which files are private: {logged}");
    let status: serde_json::Value = serde_json::from_slice(&std::fs::read(data.join("backup-status.json")).expect("a scheduled backup refused over its configuration left no backup status")).unwrap();
    assert_eq!(status["at"].as_i64(), Some(1_791_170_100), "the refused scheduled backup is not the latest attempt the status records: {status}");
    let notice = status["notice"].as_str().unwrap_or_default();
    assert!(notice.contains("configuration cannot be read") && notice.contains("private") && notice.contains("redact") && notice.contains("free-disk reserve"), "the backup status does not say the configuration decides the private files and redaction as well as the reserve: {status}");
    assert!(notice.contains("resolute config check"), "the backup status does not say how the operator repairs it: {status}");
}

#[test]
fn a_status_write_failure_does_not_repeat_the_cron_snapshot() {
    let (_f, data, mut plan) = backup_fixture("backup-status");
    plan.keep = 7;
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    std::fs::create_dir(data.join("backup-status.json")).unwrap();
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let log = std::sync::Arc::new(resolute::daemon::log::DaemonLog::stderr_only());
    let epoch = 1_601_867_700i64;
    for offset in [0, 10, 20] {
        resolute::daemon::backups::begin_operator_backup_tick(&data, Some(&config), epoch + offset, &running, None, log.clone()).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while running.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(!running.load(std::sync::atomic::Ordering::SeqCst), "backup worker did not finish");
    }
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1, "one minute produced duplicate snapshots when status could not be written");
}
#[test]
fn a_tick_after_the_days_backup_does_not_touch_the_drive_again() {
    use std::os::unix::fs::PermissionsExt;
    let (_f, data, plan) = backup_fixture("backup-after-the-day");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    std::fs::create_dir(data.join("backup-status.json")).unwrap();
    let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let said = data.join("ticks.log");
    let log = std::sync::Arc::new(resolute::daemon::log::DaemonLog::open(&said, false).unwrap());
    let epoch = 1_601_867_700i64;
    let tick = |at: i64| {
        resolute::daemon::backups::begin_operator_backup_tick(&data, Some(&config), at, &running, None, log.clone()).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while running.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(10)); }
    };
    tick(epoch);
    let after_the_backup = common::reads::absent_or_read(&said);
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1, "the control failed: the day's backup was not made");
    let held = std::fs::metadata(&plan.folder).unwrap().permissions().mode();
    std::fs::set_permissions(&plan.folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    tick(epoch + 3600);
    std::fs::set_permissions(&plan.folder, std::fs::Permissions::from_mode(held)).unwrap();
    let later = common::reads::absent_or_read(&said);
    let added = later.strip_prefix(after_the_backup.as_str()).unwrap_or(&later);
    assert!(!added.contains("backup:"), "a tick an hour after the day's backup reached the drive again: {added}");
}

#[test]
fn a_damaged_reused_chunk_is_repaired_from_the_live_bytes() {
    let (f, data, plan) = backup_fixture("backup-repair");
    std::fs::write(data.join("record"), "recoverable bytes").unwrap();
    let first = create_backup_snapshot(&data, &plan, 100, u64::MAX).unwrap().snapshot.unwrap();
    let chunks: Vec<_> = std::fs::read_dir(plan.folder.join("chunks")).unwrap().map(|p| p.unwrap().path()).collect();
    for chunk in &chunks { std::fs::write(chunk, b"damaged").unwrap(); }
    let repaired = create_backup_snapshot(&data, &plan, 101, u64::MAX).unwrap();
    assert!(repaired.new_bytes > 0);
    for (label, snapshot) in [("old", first), ("new", repaired.snapshot.unwrap())] {
        let dest = f.root.join(label);
        common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("record")).unwrap(), "recoverable bytes");
    }
}
#[test]
fn a_backward_clock_keeps_the_snapshot_it_just_saved() {
    let (f, data, mut plan) = backup_fixture("backup-clock");
    plan.keep = 1;
    std::fs::write(data.join("record"), "before").unwrap();
    create_backup_snapshot(&data, &plan, 1_900_000_000, u64::MAX).unwrap();
    std::fs::write(data.join("record"), "after clock moved backward").unwrap();
    let made = create_backup_snapshot(&data, &plan, 10, u64::MAX).unwrap().snapshot.unwrap();
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap(), vec![made.clone()]);
    let dest = f.root.join("restored");
    common::restore_snapshot(&plan.folder, &made, PASSWORD, &dest).unwrap();
    assert_eq!(std::fs::read_to_string(dest.join("record")).unwrap(), "after clock moved backward");
}
#[test]
fn a_missed_backup_minute_is_caught_up_once_that_day() {
    let (_f, data, mut plan) = backup_fixture("backup-catchup");
    plan.days = vec!["mon".into()];
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let config = resolute::config::load_for_the_daemon(&data).unwrap();
    let epoch = 1_601_867_700i64;
    let notices = std::cell::RefCell::new(Vec::new());
    let tell = |value: &serde_json::Value| notices.borrow_mut().push(value.clone());
    for at in [epoch + 120, epoch + 3600, epoch + 86400] {
        resolute::daemon::backups::sweep_operator_backup(&data, Some(&config), at, &mut None, &tell).unwrap();
    }
    assert_eq!(list_backup_snapshots(&plan.folder).unwrap().len(), 1);
    assert_eq!(notices.borrow().len(), 1);
    assert!(notices.borrow()[0]["notice"].as_str().unwrap().contains("missed"));
}

#[test]
fn a_restore_names_the_links_the_snapshot_left_out() {
    let (f, data, plan) = backup_fixture("backup-links-named");
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    std::fs::write(data.join("record"), b"saved bytes").unwrap();
    let venv = data.join("plugins/p/.private-root/venv/bin");
    std::fs::create_dir_all(&venv).unwrap();
    std::os::unix::fs::symlink("/usr/bin/python3", venv.join("python")).unwrap();
    let made = f.cli(&["backup", "now"]);
    assert!(made.ok, "{}", made.all());
    let listed = f.cli(&["backup", "list"]);
    let snapshot = listed.stdout.trim().to_string();
    let fresh = common::Fixture::new("backup-links-named-fresh");
    let dest = fresh.root.join("restored");
    let restored = fresh.cli_stdin(&["backup", "restore", &snapshot, "--folder", plan.folder.to_str().unwrap(), "--into", dest.to_str().unwrap()], &format!("{PASSWORD}\n{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    let out = restored.all();
    assert!(restored.ok, "{out}");
    assert_eq!(std::fs::read(dest.join("record")).unwrap(), b"saved bytes");
    assert!(
        out.contains("plugins/p/.private-root/venv/bin/python") && out.contains("/usr/bin/python3"),
        "the restore does not name the link the snapshot left out:\n{out}"
    );
}

#[test]
fn a_lost_backup_folder_can_be_forgotten_with_the_administrator_password() {
    let (fixture, data, plan) = backup_fixture("forget-backup-folder");
    let registry = data.join(resolute::backup::BACKUP_FOLDER_REGISTRY);
    let before = std::fs::read(&registry).unwrap();
    std::fs::rename(&plan.folder, fixture.root.join("detached-backup")).unwrap();
    let args = ["backup", "forget", plan.folder.to_str().unwrap()];
    let wrong = fixture.cli_stdin(&args, "incorrect horse battery\n");
    assert!(!wrong.ok);
    assert_eq!(std::fs::read(&registry).unwrap(), before);
    let forgot = fixture.cli_stdin(&args, &format!("{PASSWORD}\n"));
    assert!(forgot.ok, "a lost drive cannot be forgotten: {}", forgot.all());
    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(registry).unwrap()).unwrap();
    assert!(!kept.to_string().contains(plan.folder.to_str().unwrap()));
    resolute::daemon::credentials::set_the_password(&data, "different horse battery").unwrap();
}

#[test]
fn the_restore_command_refuses_the_data_root_a_live_daemon_holds() {
    let (source, data, plan) = backup_fixture("restore-live-source");
    std::fs::write(data.join("restored-record"), "snapshot bytes").unwrap();
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let snapshot = create_backup_snapshot(&data, &plan, at, u64::MAX).unwrap().snapshot.unwrap();
    let destination = common::Fixture::new("restore-live-destination");
    std::fs::write(destination.home().join("keep-record"), "live bytes").unwrap();
    let _daemon = destination.start_daemon();
    let layout = resolute::storage::Layout::at(destination.home());
    let pid = match resolute::daemon::pidfile::daemon_at(&layout.pid()) { resolute::daemon::pidfile::Daemon::Live(pid) => pid.to_string(), state => panic!("the destination daemon is not live: {state:?}") };
    let restored = source.cli_stdin(&["backup", "restore", &snapshot, "--folder", plan.folder.to_str().unwrap(), "--into", destination.home().to_str().unwrap()], &format!("{PASSWORD}\n"));
    let status = destination.cli(&["daemon", "status"]);
    assert!(!restored.ok, "a restore ran beside the destination's daemon: {}", restored.all());
    assert!(restored.all().contains("running") && restored.all().contains(&pid), "the refusal did not name the live daemon: {}", restored.all());
    assert!(status.ok, "the refusal disturbed the live daemon: {}", status.all());
    assert_eq!(common::reads::must_read(&destination.home().join("keep-record")), "live bytes");
    assert!(!destination.home().join("restored-record").exists());
    destination.stop_daemon();
    let empty = destination.root.join("empty-destination");
    let control = source.cli_stdin(&["backup", "restore", &snapshot, "--folder", plan.folder.to_str().unwrap(), "--into", empty.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(control.ok, "the valid snapshot could not restore into an empty destination: {}", control.all());
    assert_eq!(common::reads::must_read(&empty.join("restored-record")), "snapshot bytes");
}
