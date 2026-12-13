use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::state::{Canary, MAX_DIR_ENTRIES, MAX_SCAN_BYTES, TAIL_LINES};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fired {
    pub alert: String,
    pub then: String,
    pub alert_value: String,
    pub threshold: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tick {
    pub metrics: Map<String, Value>,
    pub alerts: Vec<Fired>,
    pub completed: Option<String>,
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) fn tick(canary: &mut Canary) -> Tick {
    tick_with(canary, std::time::Duration::from_secs(10), observe)
}

pub(crate) fn tick_at(canary: &mut Canary, disk: &Path) -> Tick {
    tick_with_disk(canary, std::time::Duration::from_secs(10), observe, disk, Path::new("/"))
}

#[cfg(test)]
fn tick_with(canary: &mut Canary, within: std::time::Duration, look: fn(&mut Canary, u64) -> Observed) -> Tick {
    tick_with_disk(canary, within, look, Path::new("."), Path::new("/"))
}

fn tick_with_disk(canary: &mut Canary, within: std::time::Duration, look: fn(&mut Canary, u64) -> Observed, disk: &Path, host_root: &Path) -> Tick {
    let now = now_unix();
    let elapsed = match canary.cursor.last_check_unix {
        0 => canary.interval_sec.max(1) as f64,
        previous => (now.saturating_sub(previous)).max(1) as f64,
    };
    let first_check = canary.cursor.last_check_unix == 0;

    let mut observed = match observed_within(canary, now, within, look) {
        Ok(observed) => observed,
        Err(why) => {
            canary.cursor.last_check_unix = now;
            let mut metrics = Map::new();
            metrics.insert("unanswered".into(), why.into());
            return Tick {
                metrics,
                alerts: Vec::new(),
                completed: None,
            };
        }
    };
    if canary.metrics.iter().any(|name| super::host::MEASUREMENTS.iter().any(|(metric, _)| name == metric))
        || canary.alerts.iter().any(|spec| super::host::MEASUREMENTS.iter().any(|(_, rule)| spec.name() == *rule))
    {
        observed.host = super::host::read(host_root, disk);
    }
    let mut metrics = compute(canary, &observed, elapsed);
    let stopped = canary.status == super::state::KILLED;
    let alerts = match stopped {
        true => Vec::new(),
        false => evaluate_alerts(canary, &observed, &metrics, now, first_check),
    };
    if !alerts.is_empty() && let Some(runtime) = observed.runtime_sec {
        metrics.insert("runtime_sec".into(), runtime.into());
    }
    let completed = match stopped {
        true => None,
        false => evaluate_completion(canary, &observed, &metrics),
    };

    canary.cursor.last_check_unix = now;
    canary.checks += 1;

    Tick {
        metrics,
        alerts,
        completed,
    }
}

static STILL_LOOKING: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

fn observed_within(
    canary: &mut Canary,
    now: u64,
    within: std::time::Duration,
    look: fn(&mut Canary, u64) -> Observed,
) -> Result<Observed, String> {
    if !matches!(canary.target_type.as_str(), "file" | "directory") {
        return Ok(look(canary, now));
    }
    let looking = |held: &str, still: bool| {
        let mut set = STILL_LOOKING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match still {
            true => set.insert(held.to_string()),
            false => set.remove(held),
        }
    };
    if !looking(&canary.id, true) {
        return Err(format!(
            "this check read nothing: the read of {} an earlier check began has still not \
             answered, so another was not started beside it",
            canary.target
        ));
    }
    let mut held = canary.clone();
    let (answer, answered) = std::sync::mpsc::channel();
    let id = canary.id.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("canary-read-{}", canary.name))
        .spawn(move || {
            let observed = look(&mut held, now);
            looking(&id, false);
            let _ = answer.send((held, observed));
        });
    if let Err(err) = spawned {
        looking(&canary.id, false);
        return Err(format!("this check read nothing: a reader for {} could not be started: {err}", canary.target));
    }
    match answered.recv_timeout(within) {
        Ok((held, observed)) => {
            *canary = held;
            Ok(observed)
        }
        Err(_) => Err(format!(
            "this check read nothing: {} did not answer within {} s, so it was left to answer \
             while the other canaries were checked",
            canary.target,
            within.as_secs_f64()
        )),
    }
}

#[derive(Clone, Debug, Default)]
struct Observed {
    host: BTreeMap<String, Value>,
    present: bool,
    alive: Option<bool>,
    cpu_percent: Option<f64>,
    memory_mb: Option<f64>,
    runtime_sec: Option<u64>,
    size: Option<u64>,
    mtime_unix: Option<u64>,
    lines: u64,
    matches: u64,
    gained_matches: u64,
    captured: Option<i64>,
    extra_matches: BTreeMap<String, u64>,
    tail: Vec<String>,
    grew_by: u64,
    file_count: Option<u64>,
    dir_size_bytes: Option<u64>,
    newest_file_age_sec: Option<u64>,
    walk_truncated: bool,
    http_status: Option<u64>,
    http_latency_ms: Option<u64>,
    connection_state: Option<&'static str>,
    rate_limit_remaining: Option<i64>,
    disk_used_percent: Option<f64>,
}

pub fn read_refused(canary: &Canary) -> Option<String> {
    if !matches!(canary.target_type.as_str(), "file" | "directory") {
        return None;
    }
    let Some(grant) = canary.continuous_read_grant() else {
        return Some(format!(
            "Canary `{}` holds no recorded read grant for {}. It was stopped rather than read \
             unguarded. The operator must kill it and create it again.",
            canary.name, canary.target
        ));
    };
    let now_resolves = std::fs::canonicalize(&canary.target)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| canary.target.clone());
    (!grant.covers(&now_resolves)).then(|| {
        format!(
            "Canary `{}` was stopped: its target {} now resolves to {now_resolves}, which the \
             read grant approved at creation does not cover, so reading it would read \
             something nobody approved.",
            canary.name, canary.target
        )
    })
}

fn observe(canary: &mut Canary, now: u64) -> Observed {
    let mut observed = Observed::default();
    if let Some(reason) = read_refused(canary) {
        canary.status = super::state::KILLED.to_string();
        canary.killed_by = Some("daemon".to_string());
        canary.reason = Some(reason);
        return observed;
    }
    if canary.status == super::state::KILLED {
        return observed;
    }
    match canary.target_type.as_str() {
        "process" => observe_process(canary, &mut observed),
        "job" => observe_job(canary, &mut observed),
        "file" => observe_file(canary, &mut observed, now),
        "directory" => observe_directory(canary, &mut observed, now),
        "http" => observe_http(canary, &mut observed),
        _ => {}
    }
    if canary.cursor.last_output_unix == 0 {
        canary.cursor.last_output_unix = canary.created_unix.max(now);
    }
    observed
}

fn observe_job(canary: &Canary, out: &mut Observed) {
    let now = crate::tools::jobs::running_now(&canary.target);
    out.alive = match now {
        None if crate::tools::jobs::unknown_since_a_restart(&canary.target) => None,
        _ => Some(now.is_some_and(|now| now.alive)),
    };
    out.present = out.alive != Some(false);
    out.runtime_sec = now.map(|now| now.runtime_sec);
    out.disk_used_percent = disk_used_percent(Path::new("/"));
}

fn observe_process(canary: &mut Canary, out: &mut Observed) {
    let Ok(pid) = canary.target.trim().parse::<u32>() else {
        out.alive = Some(false);
        return;
    };
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
    let Some(stat) = stat else {
        out.alive = Some(false);
        return;
    };

    let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
        out.alive = Some(false);
        return;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let at = |n: usize| fields.get(n - 3).copied();

    let state = at(3).unwrap_or("?");
    out.alive = Some(state != "Z" && state != "X");
    out.present = out.alive == Some(true);

    let ticks_per_sec = clock_ticks();
    let utime: u64 = at(14).and_then(|v| v.parse().ok()).unwrap_or(0);
    let stime: u64 = at(15).and_then(|v| v.parse().ok()).unwrap_or(0);
    let ticks = utime + stime;

    if canary.cursor.cpu_ticks > 0 && ticks_per_sec > 0.0 {
        let elapsed = (now_unix().saturating_sub(canary.cursor.last_check_unix)).max(1) as f64;
        let used = ticks.saturating_sub(canary.cursor.cpu_ticks) as f64 / ticks_per_sec;
        out.cpu_percent = Some((used / elapsed * 100.0 * 10.0).round() / 10.0);
    }
    canary.cursor.cpu_ticks = ticks;

    if let Some(starttime) = at(22).and_then(|v| v.parse::<u64>().ok())
        && ticks_per_sec > 0.0
        && let Some(uptime) = read_uptime()
    {
        let started_at = starttime as f64 / ticks_per_sec;
        out.runtime_sec = Some((uptime - started_at).max(0.0) as u64);
    }

    out.memory_mb = read_rss_mb(pid);
    out.disk_used_percent = disk_used_percent(Path::new("/"));
}

fn clock_ticks() -> f64 {
    // SAFETY: sysconf with a valid name, no pointers involved.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if ticks > 0 { ticks as f64 } else { 100.0 }
}

fn read_uptime() -> Option<f64> {
    std::fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn read_rss_mb(pid: u32) -> Option<f64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some((kb / 1024.0 * 10.0).round() / 10.0)
}

fn still_where_it_was_checked(path: &Path) -> bool {
    std::fs::canonicalize(path).is_ok_and(|real| real == path)
}

fn opened_where_it_was_checked(path: &Path) -> Option<(std::fs::File, std::fs::Metadata)> {
    #[cfg(test)]
    tests::before_the_target_opens(path);
    let file = crate::tools::exec::open_checked_file(path).ok()?;
    let meta = file.metadata().ok()?;
    Some((file, meta))
}

fn observe_file(canary: &mut Canary, out: &mut Observed, now: u64) {
    let path = Path::new(&canary.target);
    let Some((file, meta)) = opened_where_it_was_checked(path) else {
        out.lines = canary.cursor.lines;
        out.matches = canary.cursor.matches;
        out.captured = canary.cursor.captured;
        out.disk_used_percent = disk_used_percent(path.parent().unwrap_or(Path::new(".")));
        return;
    };
    out.present = true;
    let size = meta.len();
    out.size = Some(size);
    out.mtime_unix = mtime_unix(&meta);
    out.disk_used_percent = disk_used_percent(path);

    if size < canary.cursor.offset {
        canary.cursor.offset = 0;
    }
    let scan_to = size.min(canary.cursor.offset + MAX_SCAN_BYTES);
    out.grew_by = scan_to.saturating_sub(canary.cursor.offset);

    let patterns = extra_patterns(canary);
    let extract = canary
        .extract_pattern
        .as_deref()
        .and_then(|p| Regex::new(p).ok());

    if out.grew_by > 0
        && let Ok(scanned) = scan(
            &file,
            canary.cursor.offset,
            scan_to,
            extract.as_ref(),
            &patterns,
        )
    {
        canary.cursor.lines += scanned.lines;
        canary.cursor.matches += scanned.matches;
        out.gained_matches = scanned.matches;
        if scanned.captured.is_some() {
            canary.cursor.captured = scanned.captured;
        }
        out.extra_matches = scanned.extra;
        canary.cursor.offset = scan_to;
        canary.cursor.last_output_unix = now;
    }

    out.lines = canary.cursor.lines;
    out.matches = canary.cursor.matches;
    out.captured = canary.cursor.captured;

    if canary.metrics.iter().any(|m| m == "tail_lines") {
        out.tail = tail(&file, size);
    }

    if Some(canary.cursor.size) == out.size {
        canary.cursor.unchanged = canary.cursor.unchanged.saturating_add(1);
    } else {
        canary.cursor.unchanged = 0;
    }
    canary.cursor.size = size;
}

fn extra_patterns(canary: &Canary) -> Vec<(String, Regex)> {
    let from_alerts = canary
        .alerts
        .iter()
        .filter(|spec| spec.name() == "error_pattern")
        .filter_map(|spec| spec.0.pattern.as_deref());
    let from_completion = canary
        .completion
        .iter()
        .filter(|spec| spec.name() == "pattern_found")
        .filter_map(|spec| spec.0.pattern.as_deref());

    let mut out: Vec<(String, Regex)> = Vec::new();
    for raw in from_alerts.chain(from_completion) {
        if out.iter().any(|(name, _)| name == raw) {
            continue;
        }
        if let Ok(compiled) = Regex::new(raw) {
            out.push((raw.to_string(), compiled));
        }
    }
    out
}

struct Scanned {
    lines: u64,
    matches: u64,
    captured: Option<i64>,
    extra: BTreeMap<String, u64>,
}

fn scan(
    mut file: &std::fs::File,
    from: u64,
    to: u64,
    extract: Option<&Regex>,
    extra_patterns: &[(String, Regex)],
) -> std::io::Result<Scanned> {
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::new(file.take(to.saturating_sub(from)));

    let mut out = Scanned {
        lines: 0,
        matches: 0,
        captured: None,
        extra: extra_patterns.iter().map(|(k, _)| (k.clone(), 0)).collect(),
    };
    let mut line = String::new();
    loop {
        line.clear();
        let mut raw = Vec::new();
        let read = reader.read_until(b'\n', &mut raw)?;
        if read == 0 {
            break;
        }
        line.push_str(&String::from_utf8_lossy(&raw));
        out.lines += 1;

        if let Some(pattern) = extract
            && let Some(captures) = pattern.captures(&line)
        {
            out.matches += 1;
            if let Some(number) = captures
                .get(1)
                .and_then(|m| m.as_str().trim().parse::<i64>().ok())
            {
                out.captured = Some(number);
            }
        }
        for (name, pattern) in extra_patterns {
            if pattern.is_match(&line)
                && let Some(count) = out.extra.get_mut(name)
            {
                *count += 1;
            }
        }
    }
    Ok(out)
}

fn tail(mut file: &std::fs::File, size: u64) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};

    const WINDOW: u64 = 64 * 1024;
    let from = size.saturating_sub(WINDOW);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut buffer = Vec::new();
    if file.take(WINDOW).read_to_end(&mut buffer).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(TAIL_LINES);
    lines.split_off(start)
}

fn mtime_unix(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn observe_directory(canary: &mut Canary, out: &mut Observed, now: u64) {
    let root = Path::new(&canary.target);
    if !root.is_dir() || !still_where_it_was_checked(root) {
        out.disk_used_percent = disk_used_percent(root.parent().unwrap_or(Path::new(".")));
        return;
    }
    out.present = true;
    out.disk_used_percent = disk_used_percent(root);

    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut newest = 0u64;
    let mut visited = 0u64;
    let mut queue = vec![root.to_path_buf()];

    while let Some(dir) = queue.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            visited += 1;
            if visited > MAX_DIR_ENTRIES {
                out.walk_truncated = true;
                break;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                queue.push(entry.path());
            } else {
                files += 1;
                bytes += meta.len();
                if let Some(mtime) = mtime_unix(&meta) {
                    newest = newest.max(mtime);
                }
            }
        }
        if out.walk_truncated {
            break;
        }
    }

    out.file_count = Some(files);
    out.dir_size_bytes = Some(bytes);
    out.newest_file_age_sec = (newest > 0).then(|| now.saturating_sub(newest));

    let previous = canary.cursor.size;
    out.grew_by = bytes.saturating_sub(previous);
    if bytes == previous {
        canary.cursor.unchanged = canary.cursor.unchanged.saturating_add(1);
    } else {
        canary.cursor.unchanged = 0;
        canary.cursor.last_output_unix = now;
    }
    canary.cursor.size = bytes;
    out.size = Some(bytes);
}

fn observe_http(canary: &mut Canary, out: &mut Observed) {
    let started = std::time::Instant::now();
    let held = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::config::load_for_cwd(&cwd).ok());
    let agent = crate::tools::web::configured_user_agent(held.as_ref());
    match http_probe(&canary.target, &agent) {
        Ok(probe) => {
            out.present = true;
            out.http_status = Some(probe.status);
            out.http_latency_ms = Some(started.elapsed().as_millis() as u64);
            out.connection_state = Some("connected");
            out.rate_limit_remaining = probe.rate_limit_remaining;
        }
        Err(reachable) => {
            out.http_latency_ms = Some(started.elapsed().as_millis() as u64);
            out.connection_state = Some(if reachable { "error" } else { "disconnected" });
        }
    }
    out.disk_used_percent = disk_used_percent(Path::new("/"));
}

struct HttpProbe {
    status: u64,
    rate_limit_remaining: Option<i64>,
}

fn http_probe(url: &str, user_agent: &str) -> Result<HttpProbe, bool> {
    let request = async {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .timeout(std::time::Duration::from_secs(10))
            .user_agent(user_agent)
            .build()
            .map_err(|_| true)?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|err| !(err.is_connect() || err.is_timeout()))?;
        let rate_limit_remaining = ["x-ratelimit-remaining", "ratelimit-remaining"]
            .iter()
            .find_map(|name| response.headers().get(*name))
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<i64>().ok());
        Ok(HttpProbe {
            status: response.status().as_u16() as u64,
            rate_limit_remaining,
        })
    };
    crate::tools::web::block_on(request).unwrap_or(Err(true))
}

fn disk_alert_scope(canary: &Canary) -> String {
    match canary.target_type.as_str() {
        "file" | "directory" => format!("filesystem containing {} (or its nearest existing ancestor)", canary.target),
        _ => "host root filesystem /".into(),
    }
}

fn disk_used_percent(path: &Path) -> Option<f64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let c_path = CString::new(probe.as_os_str().as_bytes()).ok()?;
    // SAFETY: a valid NUL-terminated path outlives the call, which initializes the zeroed statvfs.
    let (total, available) = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        (
            stat.f_blocks as f64 * stat.f_frsize as f64,
            stat.f_bavail as f64 * stat.f_frsize as f64,
        )
    };
    if total <= 0.0 {
        return None;
    }
    Some(((total - available) / total * 1000.0).round() / 10.0)
}

fn compute(canary: &mut Canary, observed: &Observed, elapsed: f64) -> Map<String, Value> {
    let total = super::declared_total(&canary.completion);

    let rate = observed.gained_matches as f64 / elapsed * canary.interval_sec.max(1) as f64;
    let rate = (rate * 100.0).round() / 100.0;
    canary.cursor.push_rate(rate);
    let rolling = if canary.cursor.rates.is_empty() {
        0.0
    } else {
        let sum: f64 = canary.cursor.rates.iter().sum();
        (sum / canary.cursor.rates.len() as f64 * 100.0).round() / 100.0
    };
    let items_complete = canary
        .cursor
        .captured
        .unwrap_or(canary.cursor.matches as i64);
    let progress = total.filter(|t| *t > 0.0).map(|t| {
        let percent = items_complete as f64 / t * 100.0;
        (percent.clamp(0.0, 100.0) * 10.0).round() / 10.0
    });

    let mut out = Map::new();
    for name in &canary.metrics {
        let value = match name.as_str() {
            "alive" => observed.alive.map_or(Value::Null, Value::from),
            "exit_code" => Value::Null,
            "cpu_percent" => observed.cpu_percent.map_or(Value::Null, Value::from),
            "memory_mb" => observed.memory_mb.map_or(Value::Null, Value::from),
            "runtime_sec" => observed.runtime_sec.map_or(Value::Null, Value::from),
            "size_bytes" => observed.size.map_or(Value::Null, Value::from),
            "size_delta" => Value::from(observed.grew_by),
            "line_count" => Value::from(observed.lines),
            "pattern_count" => Value::from(observed.matches),
            "last_modified_sec" => observed
                .mtime_unix
                .map_or(Value::Null, |m| Value::from(now_unix().saturating_sub(m))),
            "tail_lines" => Value::from(observed.tail.join("\n")),
            "rate" => Value::from(rate),
            "rolling_avg_rate" => Value::from(rolling),
            "rate_trend" => Value::from(trend(&canary.cursor.rates)),
            "progress_percent" => progress.map_or(Value::Null, Value::from),
            "eta_sec" => eta(items_complete, total, rolling, canary.interval_sec)
                .map_or(Value::Null, Value::from),
            "items_complete" => Value::from(items_complete),
            "items_remaining" => total.map_or(Value::Null, |t| {
                Value::from((t - items_complete as f64).max(0.0) as i64)
            }),
            "http_status" => observed.http_status.map_or(Value::Null, Value::from),
            "http_latency_ms" => observed.http_latency_ms.map_or(Value::Null, Value::from),
            "connection_state" => observed.connection_state.map_or(Value::Null, Value::from),
            "rate_limit_remaining" => observed
                .rate_limit_remaining
                .map_or(Value::Null, Value::from),
            "file_count" => observed.file_count.map_or(Value::Null, Value::from),
            "dir_size_bytes" => observed.dir_size_bytes.map_or(Value::Null, Value::from),
            "newest_file_age_sec" => observed
                .newest_file_age_sec
                .map_or(Value::Null, Value::from),
            name if super::host::MEASUREMENTS.iter().any(|(metric, _)| *metric == name) => observed.host.get(name).cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        };
        out.insert(name.clone(), value);
    }

    if observed.walk_truncated {
        out.insert("truncated".into(), Value::Bool(true));
    }

    if let Some(percent) = progress {
        if canary.cursor.progress == Some(percent) {
            canary.cursor.progress_unchanged = canary.cursor.progress_unchanged.saturating_add(1);
        } else {
            canary.cursor.progress_unchanged = 0;
        }
        canary.cursor.progress = Some(percent);
    }

    out
}

fn trend(rates: &[f64]) -> &'static str {
    if rates.len() < 4 {
        return "stable";
    }
    let middle = rates.len() / 2;
    let mean = |slice: &[f64]| slice.iter().sum::<f64>() / slice.len() as f64;
    let older = mean(&rates[..middle]);
    let newer = mean(&rates[middle..]);
    if older <= 0.0 {
        return if newer > 0.0 { "increasing" } else { "stable" };
    }
    let change = (newer - older) / older;
    if change > 0.10 {
        "increasing"
    } else if change < -0.10 {
        "decreasing"
    } else {
        "stable"
    }
}

fn eta(items_complete: i64, total: Option<f64>, rolling: f64, interval_sec: u32) -> Option<u64> {
    let total = total?;
    if rolling <= 0.0 {
        return None;
    }
    let remaining = (total - items_complete as f64).max(0.0);
    let intervals = remaining / rolling;
    Some((intervals * interval_sec.max(1) as f64) as u64)
}

fn evaluate_alerts(
    canary: &mut Canary,
    observed: &Observed,
    metrics: &Map<String, Value>,
    now: u64,
    first_check: bool,
) -> Vec<Fired> {
    let mut fired = Vec::new();
    let total = super::declared_total(&canary.completion);

    if matches!(canary.target_type.as_str(), "file" | "directory") {
        let absent = canary.cursor.absent.saturating_add(1);
        canary.cursor.absent = if observed.gained_matches > 0 {
            0
        } else {
            absent
        };
    }
    let absent_checks = canary.cursor.absent;
    let rate = canary.cursor.rates.last().copied().unwrap_or(0.0);
    let items_complete = canary
        .cursor
        .captured
        .unwrap_or(canary.cursor.matches as i64);

    for spec in canary.alerts.clone() {
        let name = spec.name().to_string();
        let number = spec.0.number;
        let key = if canary.alerts.iter().filter(|other| other.name() == name).count() > 1 {
            format!("{name}:{}:{}", spec.0.number.map(|number| number.to_string()).unwrap_or_default(), spec.0.then)
        } else { name.clone() };
        if let Some((metric, _)) = super::host::MEASUREMENTS.iter().find(|(_, rule)| *rule == name) {
            let value = observed.host.get(*metric).and_then(Value::as_f64);
            let Some(value) = value else {
                let key = format!("unknown:{key}");
                if canary.cursor.fired.insert(key, 1).is_none() {
                    fired.push(Fired { then: "tell_ai".into(), alert: "metric_unknown".into(), alert_value: format!("{metric} is UNKNOWN: the host cannot read it; rule {name} was not evaluated. See the manual section \"Host measurements and actions\"."), threshold: None });
                }
                continue;
            };
            canary.cursor.fired.remove(&format!("unknown:{key}"));
            let met = number.is_some_and(|threshold| if name.ends_with("_below") { value < threshold } else { value > threshold });
            let streak = canary.streak_mut(&key);
            *streak = if met { streak.saturating_add(1) } else { 0 };
            if *streak == 1 {
                fired.push(Fired { then: spec.0.then.clone(), alert: name, alert_value: format!("{metric}={value}"), threshold: number.map(|n| n.to_string()) });
            }
            continue;
        }
        let condition: Option<(String, Option<String>)> = match name.as_str() {
            "process_dead" => (observed.alive == Some(false))
                .then(|| ("alive=false".to_string(), Some("alive=true".to_string()))),
            "runtime_over" => observed
                .runtime_sec
                .filter(|ran| number.is_some_and(|n| *ran as f64 >= n))
                .map(|ran| {
                    (
                        format!("runtime_sec={ran}"),
                        number.map(|n| format!("runtime_over={n}")),
                    )
                }),
            "no_output_for_sec" => {
                let quiet = now.saturating_sub(canary.cursor.last_output_unix);
                (number.is_some_and(|n| quiet as f64 >= n)).then(|| {
                    (
                        format!("quiet_for_sec={quiet}"),
                        number.map(|n| format!("no_output_for_sec={n}")),
                    )
                })
            }
            "file_deleted" => (!first_check && !observed.present && canary.target_type == "file")
                .then(|| (format!("target={}", canary.target), None)),
            "file_stalled" => {
                let unchanged = canary.cursor.unchanged;
                (number.is_some_and(|n| unchanged as f64 >= n)).then(|| {
                    (
                        format!("unchanged_checks={unchanged}"),
                        number.map(|n| format!("file_stalled={n}")),
                    )
                })
            }
            "rate_below" => (number.is_some_and(|n| rate < n)).then(|| {
                (
                    format!("rate={rate}"),
                    number.map(|n| format!("rate_below={n}")),
                )
            }),
            "rate_zero" => (rate == 0.0).then(|| ("rate=0".to_string(), None)),
            "rate_above" => (number.is_some_and(|n| rate > n)).then(|| {
                (
                    format!("rate={rate}"),
                    number.map(|n| format!("rate_above={n}")),
                )
            }),
            "progress_stalled" => {
                let stalled = canary.cursor.progress_unchanged;
                (number.is_some_and(|n| stalled as f64 >= n)).then(|| {
                    (
                        format!("progress_unchanged_checks={stalled}"),
                        number.map(|n| format!("progress_stalled={n}")),
                    )
                })
            }
            "eta_exceeded" => {
                let age = canary.age_secs(now);
                metrics
                    .get("eta_sec")
                    .and_then(Value::as_u64)
                    .filter(|estimate| age > *estimate && *estimate > 0)
                    .map(|estimate| {
                        (
                            format!("age_sec={age}"),
                            Some(format!("eta_sec={estimate}")),
                        )
                    })
            }
            "pattern_found" => (observed.gained_matches > 0)
                .then(|| (format!("pattern_count={}", observed.matches), None)),
            "pattern_absent_too_long" => {
                number.is_some_and(|n| absent_checks as f64 >= n).then(|| {
                    (
                        format!("checks_without_a_match={absent_checks}"),
                        number.map(|n| format!("pattern_absent_too_long={n}")),
                    )
                })
            }
            "error_pattern" => spec
                .0
                .pattern
                .as_deref()
                .and_then(|p| observed.extra_matches.get(p).copied().map(|c| (p, c)))
                .filter(|(_, count)| *count > 0)
                .map(|(pattern, count)| (format!("matches={count}"), Some(format!("/{pattern}/")))),
            "http_error" => observed
                .http_status
                .filter(|status| *status >= 400)
                .map(|status| (format!("http_status={status}"), Some(">=400".to_string()))),
            "http_latency_high" => observed
                .http_latency_ms
                .filter(|ms| number.is_some_and(|n| *ms as f64 > n))
                .map(|ms| {
                    (
                        format!("http_latency_ms={ms}"),
                        number.map(|n| format!("http_latency_high={n}")),
                    )
                }),
            "connection_lost" => (observed.connection_state == Some("disconnected"))
                .then(|| ("connection_state=disconnected".to_string(), None)),
            "rate_limit_hit" => observed
                .rate_limit_remaining
                .filter(|remaining| *remaining <= 0)
                .map(|remaining| {
                    (
                        format!("rate_limit_remaining={remaining}"),
                        Some("0".into()),
                    )
                }),
            "disk_full" => observed
                .disk_used_percent
                .filter(|used| number.is_some_and(|n| *used > n))
                .map(|used| {
                    (
                        format!("disk_used_percent={used}; measured {}", disk_alert_scope(canary)),
                        number.map(|n| format!("disk_full={n}")),
                    )
                }),
            "dir_oversized" => observed
                .dir_size_bytes
                .filter(|bytes| number.is_some_and(|n| *bytes as f64 > n))
                .map(|bytes| {
                    (
                        format!("dir_size_bytes={bytes}"),
                        number.map(|n| format!("dir_oversized={n}")),
                    )
                }),
            "completion_reached" => total.filter(|t| items_complete as f64 >= *t).map(|t| {
                (
                    format!("items_complete={items_complete}"),
                    Some(format!("declared_total={t}")),
                )
            }),
            "target_gone" => (!observed.present && !first_check)
                .then(|| (format!("target={}", canary.target), None)),
            _ => None,
        };

        let holding = condition.is_some();
        let streak = canary.streak_mut(&key);
        *streak = if holding { streak.saturating_add(1) } else { 0 };

        let Some((alert_value, threshold)) = condition else {
            continue;
        };
        if canary.cursor.streak.get(&key).copied().unwrap_or(0) > 1 {
            continue;
        }
        *canary.cursor.fired.entry(name.clone()).or_insert(0) += 1;
        fired.push(Fired {
            then: spec.0.then.clone(),
            alert: name,
            alert_value,
            threshold,
        });
    }

    fired
}

fn evaluate_completion(
    canary: &Canary,
    observed: &Observed,
    metrics: &Map<String, Value>,
) -> Option<String> {
    let _ = metrics;
    let total = super::declared_total(&canary.completion);
    let items_complete = canary
        .cursor
        .captured
        .unwrap_or(canary.cursor.matches as i64);

    for spec in &canary.completion {
        let met = match spec.name() {
            "process_exit" => matches!(canary.target_type.as_str(), "process" | "job") && observed.alive == Some(false),
            "items_reached" => total.is_some_and(|t| items_complete as f64 >= t),
            "pattern_found" => spec
                .0
                .pattern
                .as_deref()
                .is_some_and(|p| observed.extra_matches.get(p).copied().unwrap_or(0) > 0),
            "file_stalled" => spec
                .0
                .number
                .is_some_and(|n| canary.cursor.unchanged as f64 >= n),
            _ => false,
        };
        if met {
            return Some(spec.name().to_string());
        }
    }

    if canary.checks > 0 && !observed.present {
        return match canary.target_type.as_str() {
            "process" | "job" => Some("process_exit".to_string()),
            "file" => Some("target_removed".to_string()),
            _ => None,
        };
    }

    None
}

impl Canary {
    fn streak_mut(&mut self, name: &str) -> &mut u32 {
        self.cursor.streak.entry(name.to_string()).or_insert(0)
    }
}

pub fn report_payload(canary: &Canary, metrics: &Map<String, Value>) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("canary_id".into(), canary.id.clone().into());
    payload.insert("canary_name".into(), canary.name.clone().into());
    payload.insert("metrics".into(), Value::Object(metrics.clone()));
    payload.insert("interval_sec".into(), canary.interval_sec.into());
    payload
}

pub fn alert_payload(canary: &Canary, fired: &Fired) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("canary_id".into(), canary.id.clone().into());
    payload.insert("canary_name".into(), canary.name.clone().into());
    payload.insert("alert".into(), fired.alert.clone().into());
    payload.insert("fired_at".into(), canary.last_check.clone().unwrap_or_else(crate::events::clock::now_iso8601).into());
    payload.insert("alert_value".into(), fired.alert_value.clone().into());
    if let Some(threshold) = &fired.threshold {
        payload.insert("threshold".into(), threshold.clone().into());
    }
    payload
}

pub fn complete_payload(
    canary: &Canary,
    criteria: &str,
    final_metrics: &Map<String, Value>,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("canary_id".into(), canary.id.clone().into());
    payload.insert("canary_name".into(), canary.name.clone().into());
    payload.insert("criteria".into(), criteria.into());
    payload.insert("final_metrics".into(), Value::Object(final_metrics.clone()));
    payload
}

pub fn killed_payload(canary: &Canary, killed_by: &str, reason: &str) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("canary_id".into(), canary.id.clone().into());
    payload.insert("canary_name".into(), canary.name.clone().into());
    payload.insert("killed_by".into(), killed_by.into());
    payload.insert("reason".into(), reason.into());
    payload
}

pub fn queued(event_type: &str, mut payload: Map<String, Value>) -> Value {
    payload.entry("canary_event_id").or_insert_with(|| Value::from(format!("canary_{}", crate::session::live::new_id())));
    json!({ "type": event_type, "payload": Value::Object(payload), "ts": crate::events::clock::now_iso8601() })
}

fn keep_events(canary: &mut super::state::Canary, events: &mut super::actions::Events) -> usize {
    for (kind, payload) in events {
        let queued = queued(kind, payload.clone());
        *payload = queued["payload"].as_object().unwrap().clone();
        canary.pending.push(queued);
    }
    let routine = |queued: &Value| queued["type"] == "canary_report" && queued["payload"].get("control_action").is_none();
    let excess = canary.pending.iter().filter(|queued| routine(queued)).count().saturating_sub(1000);
    let mut left = excess;
    canary.pending.retain(|queued| {
        if left > 0 && routine(queued) { left -= 1; false } else { true }
    });
    excess
}

pub(crate) fn save_events(layout: &crate::storage::Layout, policy: crate::storage::perms::Policy, canary: &mut super::state::Canary, events: &mut super::actions::Events) -> std::io::Result<()> {
    let dropped = keep_events(canary, events);
    super::state::save(layout, policy, canary)?;
    if dropped > 0 {
        crate::daemon::log::note(layout, &format!("Canary {}: dropped {dropped} routine canary_report event(s); reports.jsonl keeps their measurements. Alerts, controls and terminal receipts stay queued.", canary.name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_http_canary_names_itself_with_the_configured_user_agent() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
        let url = format!("http://{}/health", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("the probe connects");
            let mut head = [0u8; 2048];
            let read = stream.read(&mut head).unwrap_or(0);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            String::from_utf8_lossy(&head[..read]).to_lowercase()
        });
        let config = crate::config::from_str_for_test("[web]\nuser_agent = \"canary-probe-7\"\n");
        let agent = crate::tools::web::configured_user_agent(Some(&config));
        let probe = super::http_probe(&url, &agent);
        let head = seen.join().expect("the listener answered");
        assert_eq!(probe.map(|p| p.status).ok(), Some(200), "the control: the probe reached the listener");
        assert!(
            head.contains("user-agent: canary-probe-7"),
            "web.user_agent = \"canary-probe-7\" and the canary probe named itself otherwise:\n{head}"
        );
        assert_ne!(
            crate::tools::web::configured_user_agent(None),
            "canary-probe-7",
            "the control: the default agent is not the configured one"
        );
    }
    use crate::tools::canary::state::{ACTIVE, Cursor};
    use crate::tools::canary::{AlertSpec, CompletionSpec};

    fn temp(name: &str) -> std::path::PathBuf {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-canary-sample-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp");
        path
    }

    #[test]
    fn a_target_replaced_by_a_link_is_not_read_through_it() {
        let dir = temp("linkswap");
        let outside = temp("linkswap-outside");
        let secret = outside.join("held.txt");
        std::fs::write(&secret, "THE OUTSIDE FILE'S OWN WORDS\n").unwrap();
        let log = dir.join("log.txt");
        std::fs::write(&log, "an ordinary line\n").unwrap();
        let target = std::fs::canonicalize(&log).unwrap().display().to_string();
        let mut canary = watcher("file", &target);
        canary.metrics = vec!["tail_lines".into()];
        let control = observe(&mut canary, 1);
        assert!(control.tail.iter().any(|line| line.contains("ordinary line")), "the control: the canary did not read its own target: {:?}", control.tail);
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&secret, &log).unwrap();
        let mut fresh = watcher("file", &target);
        fresh.metrics = vec!["tail_lines".into()];
        let swapped = observe(&mut fresh, 2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
        assert!(
            !swapped.tail.iter().any(|line| line.contains("OUTSIDE FILE")),
            "a canary read a file outside its target through a link put where its target was: {:?}",
            swapped.tail
        );
    }

    type TargetHook = Option<Box<dyn Fn(&Path)>>;

    std::thread_local! {
        static BEFORE_THE_TARGET_OPENS: std::cell::RefCell<TargetHook> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn before_the_target_opens(path: &Path) {
        BEFORE_THE_TARGET_OPENS.with(|hook| if let Some(hook) = hook.borrow().as_ref() { hook(path) });
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_the_check_is_not_read_through_it() {
        let dir = temp("folderswap");
        let outside = temp("folderswap-outside");
        std::fs::write(outside.join("held.txt"), "THE OUTSIDE FILE'S OWN WORDS\n").unwrap();
        let folder = dir.join("x");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("held.txt"), "an ordinary line\n").unwrap();
        let target = std::fs::canonicalize(folder.join("held.txt")).unwrap().display().to_string();
        let mut canary = watcher("file", &target);
        canary.metrics = vec!["tail_lines".into()];
        canary.extract_pattern = Some("(OWN|ordinary)".into());
        let control = observe(&mut canary, 1);
        assert!(control.tail.iter().any(|line| line.contains("ordinary line")), "the control: the canary did not read its own target: {:?}", control.tail);
        let (moved, swapped_folder, link_to) = (dir.join("x-kept"), folder.clone(), outside.clone());
        BEFORE_THE_TARGET_OPENS.with(|hook| *hook.borrow_mut() = Some(Box::new(move |_| {
            if swapped_folder.is_symlink() { return; }
            std::fs::rename(&swapped_folder, &moved).unwrap();
            std::os::unix::fs::symlink(&link_to, &swapped_folder).unwrap();
        })));
        let mut fresh = watcher("file", &target);
        fresh.metrics = vec!["tail_lines".into()];
        fresh.extract_pattern = Some("(OWN|ordinary)".into());
        let swapped = observe(&mut fresh, 2);
        BEFORE_THE_TARGET_OPENS.with(|hook| *hook.borrow_mut() = None);
        let swap_happened = folder.is_symlink();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
        assert!(swap_happened, "the control: the folder was not swapped for a link before the canary opened its target");
        let seen = format!("{swapped:?}");
        eprintln!("canary over a folder swapped after its check: present {} matches {} tail {:?}", swapped.present, swapped.matches, swapped.tail);
        assert!(
            !swapped.present && swapped.matches == 0 && !seen.contains("OUTSIDE FILE"),
            "a canary read a file outside its target through a folder swapped for a link after the check: {seen}"
        );
    }

    #[test]
    fn fixture_host_readings_reach_samples_and_both_sides_of_every_rule() {
        fn empty_host_observation(_: &mut Canary, _: u64) -> Observed { Observed::default() }
        let root = temp("host-readings");
        std::fs::create_dir_all(root.join("proc")).unwrap();
        for (device, name, value) in [("hwmon0", "coretemp", "72000"), ("hwmon1", "amdgpu", "81000")] {
            let path = root.join("sys/class/hwmon").join(device);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("name"), name).unwrap();
            std::fs::write(path.join("temp1_input"), value).unwrap();
        }
        std::fs::write(root.join("proc/loadavg"), "3.25 2 1 1/10 20").unwrap();
        std::fs::write(root.join("proc/meminfo"), "MemAvailable: 2048 kB\n").unwrap();
        let mut canary = watcher("job", "unstarted");
        canary.metrics = super::super::host::MEASUREMENTS.iter().map(|(metric, _)| metric.to_string()).collect();
        let measured = tick_with_disk(&mut canary, std::time::Duration::from_secs(10), empty_host_observation, &root, &root).metrics;
        for (metric, expected) in [("cpu_temperature_c", 72.0), ("gpu_temperature_c", 81.0), ("system_load", 3.25), ("free_memory_mb", 2.0)] {
            assert_eq!(measured[metric], json!(expected), "{metric} was not sampled from the fixture");
        }
        assert!(measured["free_disk_bytes"].as_f64().is_some_and(|v| v > 0.0));
        canary.metrics.clear();
        for met in [true, false] {
            canary.cursor = Cursor::default();
            canary.alerts = super::super::host::MEASUREMENTS.iter().map(|(metric, rule)| {
                let value = measured[*metric].as_f64().unwrap();
                let delta = if rule.ends_with("_below") == met { 1.0 } else { -1.0 };
                let threshold = if *metric == "free_disk_bytes" { if met { 1e40 } else { 0.0 } } else { value + delta };
                AlertSpec::parse(&format!("{rule}={threshold} => stop")).unwrap()
            }).collect();
            let fired = tick_with_disk(&mut canary, std::time::Duration::from_secs(10), empty_host_observation, &root, &root).alerts;
            assert_eq!(fired.len(), if met { 5 } else { 0 }, "host rule comparison met={met}: {fired:?}");
            assert!(fired.iter().all(|fired| fired.alert != "metric_unknown" && fired.then == "stop"), "readable alert-only rules were not evaluated: {fired:?}");
        }
        canary.metrics = super::super::host::MEASUREMENTS.iter().map(|(metric, _)| metric.to_string()).collect();
        std::fs::remove_dir_all(&root).unwrap();
        let absent = tick_with_disk(&mut canary, std::time::Duration::from_secs(10), empty_host_observation, &root, &root);
        assert!(absent.metrics.values().all(Value::is_null));
        assert_eq!(absent.alerts.len(), 5);
        assert!(absent.alerts.iter().all(|fired| fired.alert == "metric_unknown" && fired.then == "tell_ai"));
        assert!(tick_with_disk(&mut canary, std::time::Duration::from_secs(10), empty_host_observation, &root, &root).alerts.is_empty());
    }

    #[test]
    fn unknown_host_rules_tell_once_and_never_satisfy_a_threshold() {
        let mut canary = watcher("job", "missing");
        canary.alerts = super::super::host::MEASUREMENTS.iter().map(|(_, rule)| AlertSpec::parse(&format!("{rule}=0 => stop")).unwrap()).collect();
        let observed = Observed::default();
        let first = evaluate_alerts(&mut canary, &observed, &Map::new(), 1, true);
        assert_eq!(first.len(), 5);
        assert!(first.iter().all(|f| f.alert == "metric_unknown" && f.then == "tell_ai" && f.alert_value.contains("UNKNOWN")));
        assert!(evaluate_alerts(&mut canary, &observed, &Map::new(), 2, false).is_empty());
        let host = super::super::host::MEASUREMENTS.iter().map(|(metric, _)| (metric.to_string(), json!(10.0))).collect();
        let known = Observed { host, ..Default::default() };
        let fired = evaluate_alerts(&mut canary, &known, &Map::new(), 3, false);
        assert_eq!(fired.len(), 3);
        assert!(fired.iter().all(|f| f.alert.ends_with("_above") && f.then == "stop"));
        let again = evaluate_alerts(&mut canary, &observed, &Map::new(), 4, false);
        assert_eq!(again.len(), 5, "each recovered sensor must report its next outage");
        assert!(again.iter().all(|f| f.alert == "metric_unknown" && f.then == "tell_ai"));
        assert!(evaluate_alerts(&mut canary, &observed, &Map::new(), 5, false).is_empty());
    }

    #[test]
    fn does_the_disk_alert_statement_name_the_measured_filesystem() {
        let job = watcher("job", "job");
        let file = watcher("file", "/project/log");
        assert_eq!(disk_alert_scope(&job), "host root filesystem /");
        let mut job = job;
        job.alerts = vec![AlertSpec::parse("disk_full=95").unwrap()];
        let observed = Observed { disk_used_percent:Some(99.0), ..Default::default() };
        let fired = evaluate_alerts(&mut job, &observed, &Map::new(), 1, false);
        assert!(fired.iter().any(|alert| alert.alert_value.contains("host root filesystem /")), "{fired:?}");
        assert!(disk_alert_scope(&file).contains("/project/log"));
        assert!(super::super::WHAT_EVERY_SESSION_IS_TOLD.contains("host root filesystem"));
    }

    fn watcher(target_type: &str, target: &str) -> Canary {
        Canary {
            id: format!("c_test_{:?}", std::thread::current().id()),
            name: "watch".into(),
            agent: None,
            session: "s_test".into(),
            project: None,
            target_type: target_type.into(),
            target: target.into(),
            granted_target: Some(
                std::fs::canonicalize(target)
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| target.to_string()),
            ),
            interval_sec: 5,
            metrics: Vec::new(),
            extract_pattern: None,
            alerts: Vec::new(),
            completion: vec![CompletionSpec::parse("file_stalled=99").unwrap()],
            report_to: "session".into(),
            status: ACTIVE.into(),
            created_at: crate::events::clock::iso8601(0),
            created_unix: now_unix(),
            last_check: None,
            checks: 0,
            reports: 0,
            cursor: Cursor::default(),
            final_metrics: Map::new(),
            completed_by: None,
            killed_by: None,
            reason: None,
            pending: Vec::new(),
        }
    }

    #[test]
    fn a_target_that_does_not_answer_holds_one_check_for_its_bound_and_not_the_sampler() {
        let root = temp("hung");
        let log = root.join("hung.log");
        std::fs::write(&log, "one\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.id = "c_hung".into();
        fn hung(_: &mut Canary, _: u64) -> Observed {
            std::thread::sleep(std::time::Duration::from_secs(5));
            Observed::default()
        }
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let first = tick_with(&mut c, std::time::Duration::from_millis(300), hung);
            let second = tick_with(&mut c, std::time::Duration::from_millis(300), hung);
            let _ = done.send((first, second, c));
        });
        let (first, second, c) = finished
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("a check on a target that does not answer held the sampler past its bound, and every other canary waits behind it");
        let said = |tick: &Tick| tick.metrics.get("unanswered").and_then(Value::as_str).unwrap_or_default().to_string();
        assert!(said(&first).contains("did not answer within"), "{:?}", first.metrics);
        assert!(said(&second).contains("has still not answered"), "a second read was started on a target the first is still waiting on: {:?}", second.metrics);
        for tick in [&first, &second] {
            assert!(tick.alerts.is_empty() && tick.completed.is_none(), "a check that read nothing alerted or completed: {:?}", tick.metrics);
        }
        assert_eq!(c.checks, 0, "a check that read nothing was counted as a check");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_growing_file_is_scanned_forward_not_from_the_start() {
        let root = temp("forward");
        let log = root.join("build.log");
        std::fs::write(&log, "Document 1 complete\n").unwrap();

        let mut c = watcher("file", log.to_str().unwrap());
        c.extract_pattern = Some(r"Document \d+ complete".into());
        c.metrics = vec![
            "size_bytes".into(),
            "size_delta".into(),
            "line_count".into(),
            "pattern_count".into(),
        ];

        let first = tick(&mut c);
        assert_eq!(first.metrics["pattern_count"], json!(1));
        assert_eq!(first.metrics["line_count"], json!(1));
        let offset_after_first = c.cursor.offset;
        assert_eq!(offset_after_first, 20);

        std::fs::write(&log, "Document 1 complete\nDocument 2 complete\nnoise\n").unwrap();
        let second = tick(&mut c);
        assert_eq!(second.metrics["pattern_count"], json!(2), "cumulative");
        assert_eq!(second.metrics["line_count"], json!(3));
        assert_eq!(
            second.metrics["size_delta"],
            json!(26),
            "only the new bytes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_truncated_file_is_rescanned_rather_than_skipped() {
        let root = temp("rotate");
        let log = root.join("app.log");
        std::fs::write(&log, "aaaa\nbbbb\ncccc\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.metrics = vec!["line_count".into()];
        tick(&mut c);
        assert_eq!(c.cursor.offset, 15);

        std::fs::write(&log, "d\n").unwrap();
        let after = tick(&mut c);
        assert_eq!(c.cursor.offset, 2, "restarted from the front");
        assert_eq!(
            after.metrics["line_count"],
            json!(4),
            "cumulative over a life"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_exit_code_that_cannot_be_known_is_null_not_zero() {
        let mut c = watcher("process", "1");
        c.metrics = vec!["alive".into(), "exit_code".into()];
        let out = tick(&mut c);
        assert_eq!(out.metrics["exit_code"], Value::Null);
        assert_eq!(out.metrics["alive"], json!(true), "pid 1 is always running");
    }

    #[test]
    fn a_dead_process_completes_the_canary() {
        let mut c = watcher("process", "4294967290");
        c.completion = vec![CompletionSpec::parse("process_exit").unwrap()];
        c.metrics = vec!["alive".into()];
        let out = tick(&mut c);
        assert_eq!(out.metrics["alive"], json!(false));
        assert_eq!(out.completed.as_deref(), Some("process_exit"));
    }

    #[test]
    fn a_container_job_this_daemon_has_no_record_of_is_unknown_not_exited() {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let unknown = format!("{:032x}{:032x}", seed, std::process::id());
        let mut c = watcher("job", &unknown);
        c.completion = vec![CompletionSpec::parse("process_exit").unwrap()];
        c.alerts = vec![AlertSpec::parse("process_dead").unwrap()];
        c.metrics = vec!["alive".into()];
        for check in ["first", "second"] {
            let out = tick(&mut c);
            assert_eq!(out.metrics["alive"], Value::Null, "{check} check: a container job this daemon has no record of, as after a restart, was read as dead");
            assert!(out.completed.is_none(), "{check} check: a container job whose state is unknown completed its canary as exited: {:?}", out.completed);
            assert!(out.alerts.is_empty(), "{check} check: a container job whose state is unknown fired {:?}", out.alerts);
        }

        let ended = format!("{:032x}{:032x}", seed.wrapping_add(1), std::process::id());
        crate::tools::jobs::a_container(&ended, "s_1", 4294967290);
        let mut known = watcher("job", &ended);
        known.completion = vec![CompletionSpec::parse("process_exit").unwrap()];
        known.metrics = vec!["alive".into()];
        let out = tick(&mut known);
        assert_eq!(out.metrics["alive"], json!(false), "the control failed: a container job this daemon saw end was not read as ended");
        assert_eq!(out.completed.as_deref(), Some("process_exit"), "the control failed: a container job this daemon saw end did not complete its canary");
    }

    #[test]
    fn a_reminder_fires_once_when_the_running_time_passes_it_and_not_before() {
        let mut due = watcher("process", "1");
        due.alerts = vec![AlertSpec::parse("runtime_over=1").unwrap()];
        let first = tick(&mut due);
        assert_eq!(first.alerts.len(), 1, "pid 1 has run for more than a second");
        assert_eq!(first.alerts[0].alert, "runtime_over");
        assert_eq!(first.alerts[0].threshold.as_deref(), Some("runtime_over=1"));
        assert!(first.metrics.get("runtime_sec").is_some_and(Value::is_number), "an alert lost its measured runtime when runtime was not a selected metric: {:?}", first.metrics);
        assert!(tick(&mut due).alerts.is_empty(), "a reminder is given once");

        let mut early = watcher("process", &std::process::id().to_string());
        early.alerts = vec![AlertSpec::parse("runtime_over=604800").unwrap()];
        assert!(tick(&mut early).alerts.is_empty());
    }

    #[test]
    fn an_alert_fires_once_not_on_every_check_after() {
        let mut c = watcher("process", "4294967290");
        c.alerts = vec![AlertSpec::parse("process_dead").unwrap()];
        c.metrics = vec!["alive".into()];

        let first = tick(&mut c);
        assert_eq!(first.alerts.len(), 1);
        assert_eq!(first.alerts[0].alert, "process_dead");
        assert_eq!(first.alerts[0].alert_value, "alive=false");

        let second = tick(&mut c);
        assert!(second.alerts.is_empty(), "still dead, already said so");
        assert_eq!(c.cursor.fired.get("process_dead"), Some(&1));
    }

    #[test]
    fn a_target_with_no_output_is_quiet_since_its_creation_not_since_the_epoch() {
        for (target_type, target) in [("process", "4294967290"), ("job", "bg_none"), ("http", "http://127.0.0.1:9/")] {
            let mut c = watcher(target_type, target);
            c.alerts = vec![AlertSpec::parse("no_output_for_sec=3600").unwrap()];
            let tick = tick(&mut c);
            assert!(
                tick.alerts.iter().all(|fired| fired.alert != "no_output_for_sec"),
                "{target_type}: a canary created now has not been quiet for an hour: {:?}",
                tick.alerts.iter().map(|fired| &fired.alert_value).collect::<Vec<_>>()
            );
            c.cursor.last_output_unix = c.created_unix.saturating_sub(7200);
            let created = c.created_unix;
            let late = super::evaluate_alerts(&mut c, &Observed::default(), &Map::new(), created, false);
            assert!(late.iter().any(|fired| fired.alert == "no_output_for_sec" && fired.alert_value == "quiet_for_sec=7200"), "{target_type}: control");
        }
    }

    #[test]
    fn a_capture_group_is_the_item_count_and_a_bare_pattern_is_the_match_count() {
        let root = temp("items");
        let log = root.join("out.log");
        std::fs::write(&log, "Processed 417 of 1000\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.extract_pattern = Some(r"Processed (\d+) of".into());
        c.completion = vec![CompletionSpec::parse("items_reached=1000").unwrap()];
        c.metrics = vec![
            "items_complete".into(),
            "items_remaining".into(),
            "progress_percent".into(),
        ];
        let out = tick(&mut c);
        assert_eq!(out.metrics["items_complete"], json!(417));
        assert_eq!(out.metrics["items_remaining"], json!(583));
        assert_eq!(out.metrics["progress_percent"], json!(41.7));

        let mut counting = watcher("file", log.to_str().unwrap());
        counting.extract_pattern = Some(r"Processed \d+ of".into());
        counting.metrics = vec!["items_complete".into()];
        assert_eq!(tick(&mut counting).metrics["items_complete"], json!(1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_rate_of_zero_has_no_eta_rather_than_an_infinite_one() {
        assert_eq!(eta(10, Some(100.0), 0.0, 5), None);
        assert_eq!(eta(10, None, 4.0, 5), None, "no total, no estimate");
        assert_eq!(eta(10, Some(100.0), 4.5, 5), Some(100));
    }

    #[test]
    fn the_trend_needs_a_real_change_not_a_wobble() {
        assert_eq!(trend(&[5.0, 5.0, 5.0, 5.0]), "stable");
        assert_eq!(trend(&[5.0, 5.0, 5.2, 5.1]), "stable", "a wobble");
        assert_eq!(trend(&[1.0, 1.0, 5.0, 6.0]), "increasing");
        assert_eq!(trend(&[9.0, 8.0, 1.0, 1.0]), "decreasing");
        assert_eq!(trend(&[3.0]), "stable", "too little to say");
    }

    #[test]
    fn only_the_declared_metrics_are_reported() {
        let root = temp("declared");
        let log = root.join("x.log");
        std::fs::write(&log, "one\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.metrics = vec!["size_bytes".into()];
        let out = tick(&mut c);
        assert_eq!(out.metrics.len(), 1);
        assert!(out.metrics.contains_key("size_bytes"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stalled_file_completes_on_the_declared_number_of_checks() {
        let root = temp("stall");
        let log = root.join("s.log");
        std::fs::write(&log, "x\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.completion = vec![CompletionSpec::parse("file_stalled=2").unwrap()];
        c.metrics = vec!["size_bytes".into()];

        assert_eq!(tick(&mut c).completed, None, "first sight of the file");
        assert_eq!(tick(&mut c).completed, None, "unchanged once");
        assert_eq!(
            tick(&mut c).completed.as_deref(),
            Some("file_stalled"),
            "unchanged twice"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_is_removed_does_not_complete_as_stalled() {
        let root = temp("removed");
        let log = root.join("r.log");
        std::fs::write(&log, "x\n").unwrap();
        let mut c = watcher("file", log.to_str().unwrap());
        c.completion = vec![CompletionSpec::parse("file_stalled=5").unwrap()];
        c.metrics = vec!["size_bytes".into()];

        assert_eq!(tick(&mut c).completed, None, "the control failed: first sight of the file");
        std::fs::remove_file(&log).unwrap();
        let completed = tick(&mut c).completed;
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            completed.as_deref(),
            Some("target_removed"),
            "a watched file that was deleted was reported as {completed:?}"
        );
    }

    #[test]
    fn each_event_payload_carries_its_named_fields() {
        let c = watcher("file", "/tmp/x");
        let mut metrics = Map::new();
        metrics.insert("alive".into(), json!(true));

        let report = report_payload(&c, &metrics);
        for field in ["canary_id", "canary_name", "metrics", "interval_sec"] {
            assert!(report.contains_key(field), "{field}");
        }
        let alert = alert_payload(
            &c,
            &Fired {
                then: "tell_ai".into(),
                alert: "process_dead".into(),
                alert_value: "exit_code=0".into(),
                threshold: Some("alive=true".into()),
            },
        );
        for field in [
            "canary_id",
            "canary_name",
            "alert",
            "alert_value",
            "threshold",
            "fired_at",
        ] {
            assert!(alert.contains_key(field), "{field}");
        }
        let complete = complete_payload(&c, "process_exit", &metrics);
        for field in ["canary_id", "canary_name", "criteria", "final_metrics"] {
            assert!(complete.contains_key(field), "{field}");
        }
        let killed = killed_payload(&c, "agent", "no longer needed");
        for field in ["canary_id", "canary_name", "killed_by", "reason"] {
            assert!(killed.contains_key(field), "{field}");
        }
    }

    #[test]
    fn every_queued_event_validates_against_the_schema() {
        let c = watcher("file", "/tmp/x");
        let mut metrics = Map::new();
        metrics.insert("size_bytes".into(), json!(42));

        let events = [
            ("canary_report", report_payload(&c, &metrics)),
            (
                "canary_alert",
                alert_payload(
                    &c,
                    &Fired {
                        then: "tell_ai".into(),
                        alert: "file_stalled".into(),
                        alert_value: "unchanged_checks=3".into(),
                        threshold: Some("file_stalled=3".into()),
                    },
                ),
            ),
            (
                "canary_complete",
                complete_payload(&c, "file_stalled", &metrics),
            ),
            ("canary_killed", killed_payload(&c, "operator", "done")),
        ];
        for (event_type, payload) in events {
            let event = crate::events::Event::new(
                0,
                crate::events::clock::iso8601(0).to_string(),
                "s_test".to_string(),
                event_type,
                payload,
            );
            crate::events::validate(&event).unwrap_or_else(|e| panic!("{event_type}: {e:?}"));
        }
    }
}
