use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn identity(found: &libc::statfs, status: i32, device: u64) -> String {
    // SAFETY: f_fsid is an initialized pair of integers occupying eight bytes.
    let bytes: [u8; 8] = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(found.f_fsid).cast::<[u8; 8]>()) };
    match status == 0 && bytes != [0u8; 8] {
        true => format!("f{}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>()),
        false => format!("d{device}"),
    }
}

pub fn of_path(folder: &Path, device: u64) -> String {
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return format!("d{device}"); };
    // SAFETY: zero is a valid initial representation for the statfs output buffer.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: path is terminated and found is a valid writable statfs buffer.
    let status = unsafe { libc::statfs(path.as_ptr(), &mut found) };
    identity(&found, status, device)
}

const MSDOS_SUPER_MAGIC: u32 = 0x4d44;
const EXFAT_SUPER_MAGIC: u32 = 0x2011_BAB0;

pub fn numbers_its_folders_at_mount(folder: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return false; };
    // SAFETY: zero is a valid initial representation for the statfs output buffer.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: path is terminated and found is a valid writable statfs buffer.
    let status = unsafe { libc::statfs(path.as_ptr(), &mut found) };
    status == 0 && [MSDOS_SUPER_MAGIC, EXFAT_SUPER_MAGIC].map(i128::from).contains(&i128::from(found.f_type))
}

const STATX_MNT_ID_UNIQUE: u32 = 0x4000;
const AT_SYMLINK_NOFOLLOW: i32 = 0x100;
const STATX_MASK_AT: usize = 0;
const STATX_MOUNT_AT: usize = 144;
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";

pub fn mount_of(folder: &Path) -> Option<String> {
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut buffer = [0u8; 256];
    // SAFETY: the kernel writes at most size_of::<struct statx>() (256 bytes) into the buffer, `path` is a valid C string, and the buffer outlives the call.
    let done = unsafe { libc::syscall(libc::SYS_statx, libc::AT_FDCWD, path.as_ptr(), AT_SYMLINK_NOFOLLOW, STATX_MNT_ID_UNIQUE, buffer.as_mut_ptr()) };
    if done != 0 {
        return None;
    }
    let mask = u32::from_ne_bytes(buffer[STATX_MASK_AT..STATX_MASK_AT + 4].try_into().ok()?);
    if mask & STATX_MNT_ID_UNIQUE == 0 {
        return None;
    }
    let mount = u64::from_ne_bytes(buffer[STATX_MOUNT_AT..STATX_MOUNT_AT + 8].try_into().ok()?);
    let boot = std::fs::read_to_string(BOOT_ID).ok()?;
    let boot = boot.trim();
    (!boot.is_empty()).then(|| format!("{boot}:{mount}"))
}

pub fn of_file(file: &File, device: u64) -> String {
    // SAFETY: zero is a valid initial representation for the statfs output buffer.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: file owns a live descriptor and found is a valid writable statfs buffer.
    let status = unsafe { libc::fstatfs(file.as_raw_fd(), &mut found) };
    identity(&found, status, device)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_missing_filesystem_id_or_a_failed_query_uses_the_device_fallback() {
        // SAFETY: zero is a valid initialized statfs value.
        let found: libc::statfs = unsafe { std::mem::zeroed() };
        assert_eq!(super::identity(&found, 0, 17), "d17");
        assert_eq!(super::identity(&found, -1, 29), "d29");
    }
}
