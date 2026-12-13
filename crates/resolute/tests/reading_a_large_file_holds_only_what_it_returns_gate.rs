use std::io::Write;

static MEASURING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn grown_while<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let _one_at_a_time = MEASURING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    std::fs::write("/proc/self/clear_refs", "5").expect("the high-water mark can be reset");
    let before = high_water_kib();
    let done = work();
    (done, high_water_kib().saturating_sub(before))
}

fn high_water_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
        .expect("VmHWM is in /proc/self/status")
}

const LINES: usize = 400 * 1024;

const LINES_UNDO_KEEPS: usize = (resolute::session::history::MOST_KEPT_BEFORE_BYTES / 1024) as usize - 8 * 1024;

fn a_large_file(tag: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    a_file_of_lines(tag, LINES)
}

fn a_file_of_lines(tag: &str, lines: usize) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let free = enforcement::free_bytes(scratch);
    if free < (lines as u64) * 1024 + enforcement::SCRATCH_FLOOR {
        let why = format!("{} has {} MiB free, short of this row's file and the shared floor", scratch.display(), free / (1024 * 1024));
        enforcement::stood_down(&format!("the {tag} large-file row"), Some(&why), "this row after the operator frees space under CARGO_TARGET_TMPDIR");
        return None;
    }
    let dir = scratch.join(format!("large-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("large.log");
    let line = format!("{}\n", "x".repeat(1023));
    let mut out = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    out.write_all(b"FIRST LINE\n").unwrap();
    for _ in 1..lines {
        out.write_all(line.as_bytes()).unwrap();
    }
    Some((dir, path))
}

#[test]
fn reading_five_lines_of_a_large_file_does_not_load_the_file() {
    let Some((dir, _path)) = a_large_file("read") else { return };
    let lines = LINES;

    let (done, grew) =
        grown_while(|| ordinary_call::run("Read", &serde_json::json!({"path": "large.log", "limit": 5}), &dir));
    let _ = std::fs::remove_dir_all(&dir);

    assert!(done.success, "{:?}", done.error);
    assert_eq!(done.result["total_lines"], lines, "control: the read did not see the whole file");
    assert!(
        done.result["content"].as_str().unwrap_or_default().starts_with("FIRST LINE\n"),
        "control: the read did not return the file's first lines: {:?}",
        done.result["content"]
    );
    assert!(
        grew < 64 * 1024,
        "reading five lines of a 400 MiB file raised this process's memory high-water mark by {} MiB",
        grew / 1024
    );
}

#[test]
fn keeping_what_a_write_replaces_does_not_load_the_file() {
    let Some((dir, path)) = a_file_of_lines("undo", LINES_UNDO_KEEPS) else { return };
    let layout = resolute::storage::Layout::at(dir.join("home"));
    let policy = resolute::storage::perms::Policy::default();

    let (kept, grew) = grown_while(|| resolute::session::history::cache_before_path(&layout, "s_large", &path, policy));
    let blob_len = kept
        .as_ref()
        .and_then(|kept| kept.as_ref().ok())
        .and_then(|hash| std::fs::metadata(layout.session_blob("s_large", hash)).ok())
        .map(|meta| meta.len());
    let file_len = std::fs::metadata(&path).unwrap().len();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(blob_len, Some(file_len), "control: the file was not kept whole for undo: {kept:?}");
    assert!(file_len > 2 * 64 * 1024 * 1024, "control: the kept file is too small for the memory bound to see it loaded whole: {file_len} bytes");
    assert!(grew < 64 * 1024, "keeping a {} MiB file for undo raised the memory high-water mark by {} MiB", file_len / 1024 / 1024, grew / 1024);
}

#[test]
fn a_file_past_the_undo_bound_is_refused_without_loading_it() {
    let Some((dir, path)) = a_large_file("undo-past") else { return };
    let layout = resolute::storage::Layout::at(dir.join("home"));
    let policy = resolute::storage::perms::Policy::default();

    let (kept, grew) = grown_while(|| resolute::session::history::cache_before_path(&layout, "s_large", &path, policy));
    let cached = reads::absent_or_list(&layout.session_cache("s_large")).len();
    let file_len = std::fs::metadata(&path).unwrap().len();
    let _ = std::fs::remove_dir_all(&dir);

    assert!(file_len > resolute::session::history::MOST_KEPT_BEFORE_BYTES, "control: the file is not past the undo bound: {file_len} bytes");
    assert!(kept.as_ref().is_some_and(|kept| kept.as_ref().is_err_and(|why| why.kind() == std::io::ErrorKind::FileTooLarge)) && cached == 0, "a file past the undo bound was kept for undo: {kept:?}, {cached} cached");
    assert!(grew < 64 * 1024, "refusing a 400 MiB file for undo raised the memory high-water mark by {} MiB", grew / 1024);
}

#[test]
fn writing_over_a_large_file_does_not_load_the_file() {
    let Some((dir, path)) = a_large_file("write") else { return };
    let (done, grew) = grown_while(|| {
        ordinary_call::run("Write", &serde_json::json!({"path": "large.log", "content": "small now\n"}), &dir)
    });
    let now = std::fs::read_to_string(&path).expect("the file written over reads back");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(done.success, "{:?}", done.error);
    assert_eq!(now, "small now\n", "control: the write did not land");
    assert_eq!(done.result["is_new_file"], false, "control: the replaced file was not seen: {:?}", done.result);
    assert!(done.result["before_hash"].as_str().is_some_and(|hash| hash.len() == 64), "{:?}", done.result);
    assert!(grew < 64 * 1024, "writing over a 400 MiB file raised the memory high-water mark by {} MiB", grew / 1024);
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/reads.rs"]
mod reads;
