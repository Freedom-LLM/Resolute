mod common;

use resolute::update::apply::Service;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::time::{Duration, Instant};

#[test]
fn a_running_backup_holds_restart_until_its_lock_is_released() {
    for enabled in [true, false] {
        let fixture = common::Fixture::new(if enabled { "update-running-backup" } else { "update-disabled-backup" });
        let folder = fixture.root.join("copies");
        std::fs::create_dir(&folder).unwrap();
        fixture.write_config(&format!("[backup]\nenabled = {enabled}\nfolder = {:?}\n", folder.to_str().unwrap()));
        let lock = std::fs::OpenOptions::new().create(true).truncate(true).read(true).write(true).mode(0o600)
            .open(folder.join(resolute::storage::lock::lock_name_of(""))).unwrap();
        std::fs::write(folder.join(resolute::storage::lock::lock_name_of("")), "1").unwrap();
        lock.lock().unwrap();
        assert_eq!(resolute::backup::backup_in_progress(&folder), Some((1, true)), "the control did not hold an active backup lock");
        let marker = fixture.root.join("restarted");
        let exe = fixture.root.join("resolute");
        std::fs::write(&exe, format!("#!/bin/sh\nprintf restarted > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut installed = resolute::update::service::Installed {
            layout: resolute::storage::Layout::at(fixture.home()), home: fixture.home(), exe,
            stop_within: Duration::from_millis(100),
        };
        let result = installed.restart();
        let refusal = result.expect_err("an update restarted while the scheduled backup lock was held");
        assert!(refusal.starts_with("Update restart waits:") && refusal.contains("backup") && refusal.contains(folder.to_str().unwrap()), "the refusal does not name the active backup: {refusal}");
        assert!(!marker.exists(), "the restart reached the executable while the backup was active");
        lock.unlock().unwrap();
        assert_eq!(resolute::backup::backup_in_progress(&folder), Some((1, false)), "the control left a running lock instead of an unfinished stamp");
        installed.restart().expect("an unfinished stamp with no active lock held the restart");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(common::reads::must_read(&marker), "restarted", "the unlocked backup never allowed the restart");
    }
}
