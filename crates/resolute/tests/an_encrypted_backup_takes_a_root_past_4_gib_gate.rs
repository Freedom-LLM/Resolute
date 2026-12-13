mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::backup::*;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

const PASSWORD: &str = "correct horse battery";
const GIB: u64 = 1024 * 1024 * 1024;
const REFUSED: &str = "contains a credential";

fn backup_fixture(label: &str) -> (common::Fixture, PathBuf, BackupPlan) {
    let fixture = common::Fixture::new(label);
    let data = fixture.home();
    std::fs::create_dir_all(&data).unwrap();
    resolute::daemon::credentials::set_the_password(&data, PASSWORD).unwrap();
    let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: fixture.root.join("copies"), max_size: None };
    initialize_backup_folder(&data, &plan.folder, PASSWORD, "this machine").unwrap();
    (fixture, data, plan)
}

fn a_root_past_4_gib(data: &std::path::Path) {
    for index in 0..4 {
        let file = std::fs::File::create(data.join(format!("sparse-{index}.bin"))).unwrap();
        file.set_len(GIB).unwrap();
    }
}

fn a_file_holding(path: &std::path::Path, size: u64, at: u64, put: &[u8]) {
    let mut file = std::fs::File::create(path).unwrap();
    file.set_len(size).unwrap();
    file.seek(SeekFrom::Start(at)).unwrap();
    file.write_all(put).unwrap();
}

fn peak_resident_bytes() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:")).expect("the kernel reports a peak");
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
}

fn a_key_of_the_kind_the_redactor_reads() -> Vec<u8> {
    format!("{}-0123456789abcdefghijklmnopqrstuvwxyz", ["sk", "ant", "api03"].join("-")).into_bytes()
}

#[test]
fn gate_a_root_past_4_gib_is_backed_up_and_never_held_whole_in_memory() {
    let (_fixture, data, plan) = backup_fixture("backup-past-4gib");
    a_root_past_4_gib(&data);
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let made = create_backup_snapshot(&data, &plan, 1, u64::MAX);
    let snapshot = made.unwrap_or_else(|why| panic!("a root past 4 GiB was refused: {why}")).snapshot.expect("a snapshot was written");
    let peak = peak_resident_bytes();
    assert!(peak < 2 * GIB, "the backup held {peak} bytes at its peak, so the root was read whole");
    let listed = list_backup_snapshots(&plan.folder).unwrap();
    assert!(listed.contains(&snapshot), "the control failed: the snapshot is not listed: {listed:?}");
}

#[test]
fn gate_a_root_past_4_gib_is_restored_a_member_at_a_time_and_never_held_whole_in_memory() {
    if let Some(why) = enforcement::scratch_short_of(4 * GIB + 8 * BACKUP_CHUNK_BYTES as u64) {
        return enforcement::stood_down("restoring a root past 4 GiB", Some(&why), "cargo test --test an_encrypted_backup_takes_a_root_past_4_gib_gate -- --nocapture on a host whose scratch has 10.5 GiB free beyond the 4 GiB this restore writes");
    }
    let (fixture, data, plan) = backup_fixture("restore-past-4gib");
    a_root_past_4_gib(&data);
    a_file_holding(&data.join("marked.bin"), 8 * BACKUP_CHUNK_BYTES as u64, 3 * BACKUP_CHUNK_BYTES as u64 + 7, b"marked");
    std::fs::write(data.join("record"), b"record bytes").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).expect("the root is backed up").snapshot.expect("a snapshot was written");
    let dest = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap_or_else(|why| panic!("the root was not restored: {why}"));
    let peak = peak_resident_bytes();
    assert!(peak < 2 * GIB, "the restore held {peak} bytes at its peak, so the root was built whole in memory");
    for index in 0..4 {
        assert_eq!(std::fs::metadata(dest.join(format!("sparse-{index}.bin"))).unwrap().len(), GIB, "sparse-{index}.bin came back at the wrong size");
    }
    assert_eq!(std::fs::read(dest.join("record")).unwrap(), b"record bytes");
    let marked = std::fs::read(dest.join("marked.bin")).unwrap();
    assert_eq!(&marked[3 * BACKUP_CHUNK_BYTES + 7..3 * BACKUP_CHUNK_BYTES + 13], b"marked", "bytes inside a later chunk of a member came back wrong");
    assert!(!dest.join(".import-incomplete").exists(), "the restore left its incomplete marker");
}

#[test]
fn gate_a_damaged_chunk_late_in_a_snapshot_stops_the_restore_before_anything_is_written() {
    let (fixture, data, plan) = backup_fixture("restore-damaged-late");
    std::fs::write(data.join("aaa-first"), b"first file").unwrap();
    create_backup_snapshot(&data, &plan, 1, u64::MAX).expect("the first file is backed up");
    let chunks_of_the_first: std::collections::BTreeSet<_> = common::reads::absent_or_list(&plan.folder.join("chunks")).iter().map(|e| e.path()).collect();
    std::fs::write(data.join("zzz-last"), b"last file, whose chunk is damaged afterwards").unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 2, u64::MAX).expect("the root is backed up").snapshot.expect("a snapshot was written");
    let chunks_of_the_last: Vec<_> = common::reads::absent_or_list(&plan.folder.join("chunks")).iter().map(|e| e.path()).filter(|path| !chunks_of_the_first.contains(path)).collect();
    assert!(!chunks_of_the_last.is_empty(), "the control failed: the last file added no chunk of its own");
    for chunk in &chunks_of_the_last {
        let mut bytes = std::fs::read(chunk).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        std::fs::write(chunk, bytes).unwrap();
    }
    let dest = fixture.root.join("restored");
    let why = common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).expect_err("a snapshot with damaged chunks was restored");
    let written: Vec<_> = common::reads::absent_or_list(&dest).iter().map(|e| e.file_name()).collect();
    assert!(why.contains("Nothing was restored"), "the refusal does not say nothing was restored: {why}");
    assert!(written.is_empty(), "a restore that failed its checks had already written {written:?}");
}

#[test]
fn gate_a_credential_across_a_chunk_edge_in_a_root_past_4_gib_is_found() {
    let (_fixture, data, plan) = backup_fixture("backup-past-4gib-credential");
    a_root_past_4_gib(&data);
    let key = a_key_of_the_kind_the_redactor_reads();
    a_file_holding(&data.join("zz-notes.bin"), 20 * 1024 * 1024, 3 * BACKUP_CHUNK_BYTES as u64 - 20, &key);
    let made = create_backup_snapshot(&data, &plan, 1, u64::MAX);
    let why = made.expect_err("a root holding a credential was backed up");
    assert!(why.contains(REFUSED), "the backup was not refused for the credential: {why}");
    assert!(!why.contains("0123456789abcdef"), "the refusal printed the credential: {why}");
}

#[test]
fn gate_a_credential_split_by_a_chunk_edge_is_found_in_a_file_too_large_to_read_whole() {
    let key = a_key_of_the_kind_the_redactor_reads();
    let edge = BACKUP_CHUNK_BYTES as u64;
    for (label, at) in [("first-edge", edge - 20), ("after-the-window-moved", 9 * edge - 20), ("across-the-edge-the-window-is-cut-at", 5 * edge - 20)] {
        let (_fixture, data, plan) = backup_fixture(&format!("backup-edge-{label}"));
        a_file_holding(&data.join("notes.bin"), 40 * 1024 * 1024, at, &key);
        let why = create_backup_snapshot(&data, &plan, 1, u64::MAX).expect_err(&format!("{label}: a file holding a credential was backed up"));
        assert!(why.contains(REFUSED), "{label}: the backup was not refused for the credential: {why}");
    }
}

#[test]
fn gate_a_private_key_header_split_by_a_chunk_edge_is_found_in_a_file_too_large_to_read_whole() {
    let (_fixture, data, plan) = backup_fixture("backup-edge-pem");
    let mut body = Vec::new();
    while (body.len() as u64) < 40 * 1024 * 1024 {
        body.extend_from_slice(b"x\n");
    }
    let kind = "RSA";
    let header = format!("-----BEGIN {kind} PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END {kind} PRIVATE KEY-----\n").into_bytes();
    let at = 2 * BACKUP_CHUNK_BYTES - 11;
    body[at..at + header.len()].copy_from_slice(&header);
    std::fs::write(data.join("notes.txt"), &body).unwrap();
    let why = create_backup_snapshot(&data, &plan, 1, u64::MAX).expect_err("a file holding a private key was backed up");
    assert!(why.contains(REFUSED), "the backup was not refused for the credential: {why}");
}

#[test]
fn gate_a_large_file_with_no_credential_is_backed_up_and_restores_whole() {
    let (fixture, data, plan) = backup_fixture("backup-large-clean");
    let mut body = Vec::new();
    while (body.len() as u64) < 40 * 1024 * 1024 {
        body.extend_from_slice(b"a line of ordinary text that carries nothing secret\n");
    }
    body[3 * BACKUP_CHUNK_BYTES + 5] = b'!';
    std::fs::write(data.join("large.log"), &body).unwrap();
    let snapshot = create_backup_snapshot(&data, &plan, 1, u64::MAX).expect("a clean large file is backed up").snapshot.unwrap();
    let dest = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, PASSWORD, &dest).unwrap();
    assert_eq!(std::fs::read(dest.join("large.log")).unwrap(), body, "the restored large file differs from the one backed up");
}

fn a_pretty_json_ending_in_a_key_name_finding(size: usize) -> Vec<u8> {
    let mut body = String::from("{\n  \"records\": [\n");
    let mut index = 0;
    while body.len() < size {
        body.push_str(&format!("    {{\n      \"id\": {index},\n      \"note\": \"ordinary\"\n    }},\n"));
        index += 1;
    }
    body.push_str("    null\n  ],\n  \"settings\": {\n    \"note\": \"api_key: \\\"abcdefghijklmnopqrstuvwx\\\"\"\n  }\n}\n");
    body.into_bytes()
}

#[test]
fn gate_a_key_name_finding_on_a_late_line_of_a_pretty_json_over_16_mib_is_found() {
    for (label, size) in [("control-small", 1024 * 1024), ("over-16-mib", 17 * 1024 * 1024)] {
        let (_fixture, data, plan) = backup_fixture(&format!("backup-json-{label}"));
        std::fs::write(data.join("settings.json"), a_pretty_json_ending_in_a_key_name_finding(size)).unwrap();
        let why = create_backup_snapshot(&data, &plan, 1, u64::MAX).expect_err(&format!("{label}: a JSON file holding a key-name finding was backed up"));
        assert!(why.contains(REFUSED), "{label}: the backup was not refused for the credential: {why}");
    }
}

#[test]
fn gate_a_large_pretty_json_with_no_finding_is_backed_up_whole() {
    let (_fixture, data, plan) = backup_fixture("backup-json-large-clean");
    let mut body = a_pretty_json_ending_in_a_key_name_finding(17 * 1024 * 1024);
    let text = String::from_utf8(std::mem::take(&mut body)).unwrap().replace("api_key:", "label:");
    std::fs::write(data.join("settings.json"), text).unwrap();
    create_backup_snapshot(&data, &plan, 1, u64::MAX).expect("a large JSON file with nothing in it was refused");
}
