use std::os::fd::AsRawFd;
use std::time::Duration;

const STATX_BTIME: u32 = 0x0800;
const AT_EMPTY_PATH: i32 = 0x1000;
const AT_SYMLINK_NOFOLLOW: i32 = 0x100;
const MASK_AT: usize = 0;
const BTIME_SECONDS_AT: usize = 80;
const BTIME_NANOS_AT: usize = 88;

fn from_statx(dirfd: i32, path: &std::ffi::CStr, flags: i32) -> Option<Duration> {
    let mut buffer = [0u8; 256];
    // SAFETY: the kernel writes at most size_of::<struct statx>() (256 bytes) into the buffer, `path` is a valid C string, and the buffer outlives the call.
    let done = unsafe { libc::syscall(libc::SYS_statx, dirfd, path.as_ptr(), flags, STATX_BTIME, buffer.as_mut_ptr()) };
    if done != 0 {
        return None;
    }
    let mask = u32::from_ne_bytes(buffer[MASK_AT..MASK_AT + 4].try_into().ok()?);
    if mask & STATX_BTIME == 0 {
        return None;
    }
    let seconds = i64::from_ne_bytes(buffer[BTIME_SECONDS_AT..BTIME_SECONDS_AT + 8].try_into().ok()?);
    let nanos = u32::from_ne_bytes(buffer[BTIME_NANOS_AT..BTIME_NANOS_AT + 4].try_into().ok()?);
    (seconds > 0 && nanos < 1_000_000_000).then(|| Duration::new(seconds as u64, nanos))
}

pub fn of_path(path: &std::path::Path, follow: bool) -> Option<Duration> {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str())).ok()?;
    from_statx(libc::AT_FDCWD, &path, if follow { 0 } else { AT_SYMLINK_NOFOLLOW })
}

pub fn of_file(file: &std::fs::File) -> Option<Duration> {
    from_statx(file.as_raw_fd(), c"", AT_EMPTY_PATH)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    fn by_the_stat_program(path: &Path, follow: bool) -> Result<Option<Duration>, String> {
        let mut command = std::process::Command::new("stat");
        if follow {
            command.arg("-L");
        }
        let output = command.args(["-c", "%W|%w"]).arg(path).output().map_err(|why| format!("the stat program could not run: {why}"))?;
        let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() {
            return Ok(None);
        }
        let (seconds, written) = said.split_once('|').ok_or_else(|| format!("the stat program does not know the birth-time format: {said}"))?;
        if seconds == "0" || written == "-" {
            return Ok(None);
        }
        let seconds = seconds.parse::<u64>().map_err(|_| format!("the stat program printed no birth seconds: {said}"))?;
        let fraction = written.split_whitespace().nth(1).and_then(|clock| clock.split_once('.')).map(|(_, digits)| digits).ok_or_else(|| format!("the stat program printed no birth nanoseconds: {said}"))?;
        let nanos = format!("{fraction:0<9}").get(..9).and_then(|digits| digits.parse::<u32>().ok()).ok_or_else(|| format!("the stat program printed no birth nanoseconds: {said}"))?;
        Ok(Some(Duration::new(seconds, nanos)))
    }

    #[test]
    fn a_birth_time_is_read_the_same_way_in_every_build_and_agrees_with_an_independent_reader() {
        let folder = crate::storage::scratch::root().join(format!("birth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file_path = folder.join("held");
        std::fs::write(&file_path, b"x").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let link = folder.join("link");
        std::os::unix::fs::symlink(&file_path, &link).unwrap();
        let independent = [(&folder, true), (&file_path, true), (&link, false), (&link, true)].map(|(path, follow)| by_the_stat_program(path, follow));
        let read = [(&folder, true), (&file_path, true), (&link, false), (&link, true)].map(|(path, follow)| super::of_path(path, follow));
        let of_file = super::of_file(&std::fs::File::open(&file_path).unwrap());
        let missing = super::of_path(&folder.join("absent"), true);
        let _ = std::fs::remove_dir_all(&folder);
        let independent = match independent.into_iter().collect::<Result<Vec<_>, _>>() {
            Ok(found) if found.iter().all(Option::is_some) => found,
            Ok(_) => return crate::enforcement::stood_down("the birth-time reader", Some("the scratch filesystem keeps no birth time, by the stat program's own reading"), "ops/verify-build-image-in-container.sh, which runs this test in the musl build on the image's own filesystem"),
            Err(why) => return crate::enforcement::stood_down("the birth-time reader", Some(&why), "ops/verify-build-image-in-container.sh, which runs this test in the musl build where GNU stat is installed"),
        };
        assert_ne!(independent[2], independent[3], "the control failed: the link and the file it names were born at the same instant, so following a link is not measured");
        assert_eq!(read.to_vec(), independent, "the birth times read through statx (folder, file, link unfollowed, link followed) are not the ones the stat program reads");
        assert_eq!(of_file, independent[1], "the birth time of an open file is not the one the stat program reads for its path");
        assert_eq!(missing, None, "a path that does not exist was given a birth time");
    }
}
