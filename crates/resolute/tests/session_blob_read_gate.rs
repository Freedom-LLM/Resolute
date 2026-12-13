mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use resolute::events::{Event, log::{self, LogError}};
use serde_json::json;

fn spilled(hash: &str) -> Event {
    Event::new(0, "t", "s_fixture", "user_msg", json!({"content":"", "storage":"spilled", "blob_hash":hash}).as_object().unwrap().clone())
}

#[test]
fn a_blob_name_must_be_a_lowercase_digest_before_any_file_is_opened() {
    let fixture = common::Fixture::new("invalid-blob-name");
    let outside = fixture.root.join("outside");
    std::fs::write(&outside, "outside text").unwrap();
    let cache = fixture.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    for hash in [outside.to_str().unwrap(), "../outside", "not-a-digest", &"A".repeat(64)] {
        let result = log::content_in(&cache, &spilled(hash));
        assert!(matches!(result, Err(LogError::Io(ref why)) if why.kind() == std::io::ErrorKind::InvalidData), "a non-digest blob name was used as a path: {hash}: {result:?}");
    }
}

#[test]
fn a_valid_blob_name_cannot_follow_a_symbolic_link_out_of_the_cache() {
    let fixture = common::Fixture::new("linked-blob");
    let cache = fixture.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let bytes = b"outside text with a known digest";
    let hash = log::sha256_hex(bytes);
    let outside = fixture.root.join("outside");
    std::fs::write(&outside, bytes).unwrap();
    symlink(&outside, cache.join(&hash)).unwrap();
    let event = spilled(&hash);
    let refusal = log::content_in(&cache, &event).expect_err("a named blob followed a symbolic link outside its cache");
    assert!(refusal.to_string().contains("Manual: Reading a session log by hand"), "{refusal}");
    let restored = log::restored_in(&cache, &event);
    assert!(!restored.payload["content"].as_str().unwrap().contains(std::str::from_utf8(bytes).unwrap()), "restored_in followed the same symbolic link");
}

#[test]
fn an_oversized_regular_blob_is_refused_before_its_digest_is_read() {
    let fixture = common::Fixture::new("oversized-blob");
    let hash = "0".repeat(64);
    let cache = fixture.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let file = std::fs::File::create(cache.join(&hash)).unwrap();
    file.set_len(64 * 1024 * 1024 + 1).unwrap();
    let result = log::content_in(&cache, &spilled(&hash));
    assert!(matches!(result, Err(LogError::Io(ref why)) if why.kind() == std::io::ErrorKind::FileTooLarge && !why.to_string().contains("..")), "the blob reader did not enforce its byte ceiling, or said so with a broken sentence: {result:?}");
}

#[test]
fn an_ordinary_digest_named_blob_restores_its_content() {
    let fixture = common::Fixture::new("ordinary-blob");
    let cache = fixture.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let bytes = b"the recorded text";
    let hash = log::sha256_hex(bytes);
    std::fs::write(cache.join(&hash), bytes).unwrap();
    std::fs::set_permissions(cache.join(&hash), std::fs::Permissions::from_mode(0o600)).unwrap();
    let event = spilled(&hash);
    assert_eq!(log::content_in(&cache, &event).unwrap().as_deref(), Some("the recorded text"));
    assert_eq!(log::restored_in(&cache, &event).payload["content"], "the recorded text");
}

#[test]
fn a_cache_directory_cannot_be_a_symbolic_link() {
    let fixture = common::Fixture::new("linked-cache-directory");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let bytes = b"text outside the cache directory";
    let hash = log::sha256_hex(bytes);
    std::fs::write(outside.join(&hash), bytes).unwrap();
    let cache = fixture.root.join("cache");
    symlink(&outside, &cache).unwrap();
    assert!(log::content_in(&cache, &spilled(&hash)).is_err(), "the cache directory followed a symbolic link");
}

#[test]
fn a_fifo_blob_is_refused_without_waiting_for_a_writer() {
    if let Some(cache) = std::env::var_os("RESOLUTE_BLOB_FIFO_CHILD") {
        assert!(log::content_in(std::path::Path::new(&cache), &spilled(&"0".repeat(64))).is_err());
        return;
    }
    let fixture = common::Fixture::new("fifo-blob");
    let cache = fixture.root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let made = std::process::Command::new("mkfifo").arg(cache.join("0".repeat(64))).status().unwrap();
    assert!(made.success());
    let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "a_fifo_blob_is_refused_without_waiting_for_a_writer", "--nocapture"]).env("RESOLUTE_BLOB_FIFO_CHILD", &cache).spawn().unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait().unwrap() { assert!(status.success()); break; }
        if std::time::Instant::now() >= until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the blob reader waited for a writer on a named FIFO");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
