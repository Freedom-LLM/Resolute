#[cfg(test)]
std::thread_local! {
    pub(crate) static FREE_BYTES: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

use std::path::Path;

pub fn floor_bytes(config: &crate::config::Config) -> u64 {
    use crate::config::schema::{DefaultVal, Ty, ROOT, lookup};
    let Some(daemon) = lookup(ROOT, "daemon") else { return 0; };
    let Ty::Table(fields) = &daemon.ty else { return 0; };
    let Some(field) = lookup(fields, "disk_free_floor_mb") else { return 0; };
    let configured = config.get(&format!("daemon.{}", field.key)).and_then(|entry| entry.node.as_integer());
    let default = match &field.default { Some(DefaultVal::Int(mb)) => Some(*mb), _ => None };
    (configured.or(default).unwrap_or(0).max(0) as u64).saturating_mul(1024 * 1024)
}

fn update_drive_free_bytes(path: &Path) -> Result<u64, String> {
    #[cfg(test)]
    if let Some(free) = FREE_BYTES.with(std::cell::Cell::get) { return Ok(free); }
    use std::os::unix::ffi::OsStrExt;
    let path_c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|why| format!("The update filesystem path contains a null byte ({why}). The operator should select a named installation folder and retry."))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path_c is NUL-terminated and stat points to writable storage.
    if unsafe { libc::statvfs(path_c.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(format!("Update free space at {} could not be measured ({}). The operator should repair access to this filesystem and retry; nothing was placed.", path.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: statvfs succeeded and initialized stat.
    let stat = unsafe { stat.assume_init() };
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

fn require_free(path: &Path, download: u64, kept: u64, floor: u64, free: u64) -> Result<(), String> {
    let needed = download.checked_add(kept).and_then(|bytes| bytes.checked_add(65536)).and_then(|bytes| bytes.checked_add(floor))
        .ok_or_else(|| "The update's required space exceeds the supported size. The operator should lower the configured disk-free floor and retry; nothing was placed.".to_string())?;
    if free < needed {
        return Err(format!("Update refused: {} needs {needed} bytes of free space ({download} for the download, {kept} for the kept binary, 65536 for metadata, and {floor} to retain the daemon's disk-free floor); only {free} bytes are available. The operator should free space on this filesystem or move the installation to a larger disk, then retry `resolute update`. Nothing was placed.", path.display()));
    }
    Ok(())
}

pub fn require_update_room(exe: &Path, download: u64, floor: u64, data_root: Option<&Path>) -> Result<(), String> {
    let installed = std::fs::canonicalize(exe).map_err(|why| format!("The update installation path cannot be read ({why}). The operator should restore access to the installed binary and retry."))?;
    let parent = installed.parent().ok_or("The update installation has no folder. The operator should restore a named installation folder and retry.")?;
    let kept = std::fs::metadata(&installed).map_err(|why| format!("The kept binary's size could not be read ({why}). The operator should repair the installed binary path and retry."))?.len();
    use std::os::unix::fs::MetadataExt;
    let reserved = match data_root.filter(|_| floor > 0) {
        Some(root) => {
            let data = std::fs::metadata(root).map_err(|why| format!("The daemon data filesystem could not be identified ({why}). The operator should restore access to its data root and retry; nothing was placed."))?;
            let installation = std::fs::metadata(parent).map_err(|why| format!("The installation filesystem could not be identified ({why}). The operator should restore access to the installation folder and retry; nothing was placed."))?;
            if data.dev() == installation.dev() { floor } else { 0 }
        }
        None => floor,
    };
    require_free(parent, download, kept, reserved, update_drive_free_bytes(parent)?)?;
    if let Some(root) = data_root.filter(|_| floor > 0) {
        let free = update_drive_free_bytes(root)?;
        if free < floor { return Err(format!("Update refused: the daemon data filesystem at {} needs at least {floor} bytes of free space to retain its disk-free floor, but only {free} are available. The operator should free space there and retry; nothing was placed.", root.display())); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_keeps_the_disk_floor_and_refuses_an_overflowed_budget() {
        let path = Path::new("installation");
        let needed = 80 + 20 + 65536 + 1024;
        assert!(require_free(path, 80, 20, 1024, needed - 1).is_err());
        assert!(require_free(path, 80, 20, 1024, needed).is_ok());
        assert!(require_free(path, u64::MAX, 1, 0, u64::MAX).is_err());
    }
}
