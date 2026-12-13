mod common;

use common::processes::Owned;

const WORKER_DIR: &str = "RESOLUTE_FAILING_WRITE_DIR";
const WORKER_BYTES: &str = "RESOLUTE_FAILING_WRITE_BYTES";

#[test]
#[ignore = "invoked once per case by the gates below, in a process whose file size is capped"]
fn capped_write_worker() {
    let dir = std::env::var(WORKER_DIR).expect("the gate names the project");
    let bytes: usize = std::env::var(WORKER_BYTES).expect("the gate names the size").parse().unwrap();
    // SAFETY: ignoring a signal and capping this process's own file size, before
    // any file is written; the process exists only to run this one write.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        let cap = libc::rlimit { rlim_cur: 4096, rlim_max: 4096 };
        libc::setrlimit(libc::RLIMIT_FSIZE, &cap);
    }
    let done = ordinary_call::run(
        "Write",
        &serde_json::json!({"path": "kept.txt", "content": "N".repeat(bytes)}),
        std::path::Path::new(&dir),
    );
    println!("WRITE-SUCCEEDED={}", done.success);
}

fn write_under_a_cap(tag: &str, bytes: usize) -> (String, String, Vec<String>) {
    let dir = resolute::storage::scratch::root().join(format!("resolute-capped-write-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kept.txt"), "ORIGINAL CONTENT\n").unwrap();
    let worker = Owned::adopt(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "capped_write_worker", "--ignored", "--nocapture", "--test-threads=1"])
            .env(WORKER_DIR, &dir)
            .env(WORKER_BYTES, bytes.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the worker starts"),
    );
    let out = worker.output().expect("the worker finishes");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let kept = std::fs::read_to_string(dir.join("kept.txt")).expect("the file is still there to read");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("the project lists")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let _ = std::fs::remove_dir_all(&dir);
    (said, kept, names)
}

#[test]
fn a_write_the_disk_refuses_part_way_leaves_the_file_it_was_replacing() {
    let (said, kept, names) = write_under_a_cap("fails", 65_536);
    assert!(said.contains("WRITE-SUCCEEDED=false"), "control: the capped write did not fail, so this proves nothing:\n{said}");
    assert_eq!(kept, "ORIGINAL CONTENT\n", "a write that failed part-way destroyed the file it was replacing");
    assert_eq!(names, vec!["kept.txt".to_string()], "the failed write left something beside the file");
}

#[test]
fn control_a_write_within_the_cap_replaces_the_file() {
    let (said, kept, _) = write_under_a_cap("fits", 100);
    assert!(said.contains("WRITE-SUCCEEDED=true"), "{said}");
    assert_eq!(kept, "N".repeat(100));
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
