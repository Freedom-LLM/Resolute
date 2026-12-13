mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const LARGE_MEMBER: usize = 768 * 1024 * 1024;

const HELD_AT_MOST: u64 = 256 * 1024;

fn header(name: &str, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..262].copy_from_slice(b"ustar");
    let sum: u32 = header.iter().map(|n| u32::from(*n)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header
}

fn archive_with_a_large_member_before(path: &Path, last: &str) {
    let mut out = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::fast());
    out.write_all(&header("small", 4)).unwrap();
    let mut small = [0u8; 512];
    small[..4].copy_from_slice(b"data");
    out.write_all(&small).unwrap();
    out.write_all(&header("large", LARGE_MEMBER)).unwrap();
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..LARGE_MEMBER / zeros.len() {
        out.write_all(&zeros).unwrap();
    }
    out.write_all(&header(last, 4)).unwrap();
    out.write_all(&small).unwrap();
    out.write_all(&[0u8; 1024]).unwrap();
    out.finish().unwrap();
}

fn import_measured(fixture: &common::Fixture, source: &Path, dest: &Path) -> (String, Option<u64>) {
    let measured = fixture.project().join("peak.txt");
    let held = common::processes::Owned::adopt(
        Command::new("/usr/bin/time")
            .args(["-f", "%M", "-o"])
            .arg(&measured)
            .arg(common::BIN)
            .args(["import", source.to_str().unwrap(), "--into", dest.to_str().unwrap()])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the import did not run"),
    );
    let out = held.output().expect("the import did not finish");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let peak = common::reads::absent_or_read(&measured).lines().last().and_then(|line| line.trim().parse().ok());
    (said, peak)
}

#[test]
fn an_archive_refused_after_a_large_member_is_refused_without_the_member_held_in_memory() {
    if !Path::new("/usr/bin/time").is_file() {
        enforcement::stood_down("the peak memory of an import", Some("this host has no /usr/bin/time to measure it with"), "the container verifier");
        return;
    }
    let fixture = common::Fixture::new("import-streams");
    let source = fixture.project().join("large.tar.gz");
    let dest = fixture.project().join("restored");
    archive_with_a_large_member_before(&source, "../outside");
    let (said, peak) = import_measured(&fixture, &source, &dest);
    println!("{said}\npeak {peak:?} KiB");
    assert!(said.contains("outside the") && said.contains("../outside"), "the control failed: the archive's unsafe last member was not what refused the import:\n{said}");
    assert!(!dest.exists(), "a refused archive changed the destination:\n{said}");
    let peak = peak.expect("the peak memory of the import was not measured");
    assert!(
        peak < HELD_AT_MOST,
        "the import held {peak} KiB at its peak to refuse an archive whose {} MiB member came before the refused one: it unpacked the whole archive into memory before checking it",
        LARGE_MEMBER / (1024 * 1024)
    );
}
