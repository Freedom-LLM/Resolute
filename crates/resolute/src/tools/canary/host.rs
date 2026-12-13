use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

pub(super) const MEASUREMENTS: &[(&str, &str)] = &[
    ("cpu_temperature_c", "cpu_temperature_above"),
    ("gpu_temperature_c", "gpu_temperature_above"),
    ("system_load", "system_load_above"),
    ("free_memory_mb", "free_memory_below"),
    ("free_disk_bytes", "free_disk_below"),
];

fn read_host_text(path: &Path) -> Option<String> {
    crate::security::outbound::read_text_within(path, 64 * 1024).ok()
}

fn finite(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)
}

fn temperature(root: &Path, gpu: bool) -> Option<f64> {
    let mut hottest: Option<f64> = None;
    for entry in std::fs::read_dir(root.join("sys/class/hwmon")).ok()?.take(128).flatten() {
        let path = entry.path();
        let Some(name) = read_host_text(&path.join("name")) else { continue; };
        let recognized = if gpu {
            matches!(name.trim(), "amdgpu" | "nouveau" | "nvidia")
        } else {
            matches!(name.trim(), "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" | "soc_thermal")
        };
        if !recognized { continue; }
        let Ok(sensors) = std::fs::read_dir(&path) else { continue; };
        for sensor in sensors.take(256).flatten() {
            let name = sensor.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("temp") && name.ends_with("_input")
                && let Some(value) = read_host_text(&sensor.path()).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
            {
                let value = value / 1000.0;
                hottest = Some(hottest.map_or(value, |held| held.max(value)));
            }
        }
    }
    hottest
}

fn free_disk(path: &Path) -> Option<f64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is terminated and stat points to writable storage.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 { return None; }
    // SAFETY: a successful statvfs initialized stat.
    let stat = unsafe { stat.assume_init() };
    (stat.f_frsize > 0).then_some(stat.f_bavail as f64 * stat.f_frsize as f64)
}

pub(super) fn read(root: &Path, disk: &Path) -> BTreeMap<String, Value> {
    let load = read_host_text(&root.join("proc/loadavg")).and_then(|v| finite(v.split_whitespace().next()?));
    let memory = read_host_text(&root.join("proc/meminfo")).and_then(|v| {
        let line = v.lines().find(|line| line.starts_with("MemAvailable:"))?;
        let mut fields = line.split_whitespace().skip(1);
        let amount = finite(fields.next()?)?;
        (fields.next()? == "kB").then_some(amount / 1024.0)
    });
    [
        ("cpu_temperature_c", temperature(root, false)),
        ("gpu_temperature_c", temperature(root, true)),
        ("system_load", load),
        ("free_memory_mb", memory),
        ("free_disk_bytes", free_disk(disk)),
    ].into_iter().map(|(name, value)| (name.to_string(), value.map_or(Value::Null, Value::from))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> BTreeMap<String, Value> {
        let root = crate::storage::scratch::root().join(format!("host-metrics-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join("proc")).unwrap();
        for (device, name, reading) in [("hwmon0", "coretemp", "72000"), ("hwmon1", "amdgpu", "81000")] {
            let path = root.join("sys/class/hwmon").join(device);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("name"), name).unwrap();
            std::fs::write(path.join("temp1_input"), reading).unwrap();
        }
        std::fs::write(root.join("proc/loadavg"), "3.25 2.0 1.0 1/20 10\n").unwrap();
        std::fs::write(root.join("proc/meminfo"), "MemTotal: 8000 kB\nMemAvailable: 2048 kB\n").unwrap();
        let values = read(&root, &root);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(read(&root, &root).values().all(Value::is_null));
        values
    }

    #[test]
    fn cpu_temperature_comes_from_the_fixture_sensor() { assert_eq!(fixture()["cpu_temperature_c"], Value::from(72.0)); }

    #[test]
    fn gpu_temperature_comes_from_the_fixture_sensor() { assert_eq!(fixture()["gpu_temperature_c"], Value::from(81.0)); }

    #[test]
    fn system_load_comes_from_the_fixture_proc_file() { assert_eq!(fixture()["system_load"], Value::from(3.25)); }

    #[test]
    fn free_memory_comes_from_the_fixture_available_memory() { assert_eq!(fixture()["free_memory_mb"], Value::from(2.0)); }

    #[test]
    fn free_disk_comes_from_the_fixture_filesystem() { assert!(fixture()["free_disk_bytes"].as_f64().is_some_and(|n| n > 0.0)); }
}
