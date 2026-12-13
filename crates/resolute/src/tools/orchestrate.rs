use serde_json::{Map, Value, json};

use crate::sandbox::run;

pub const RUNTIMES: &[&str] = &["podman", "docker"];

pub const UNAVAILABLE: &str =
    "Orchestrate tool unavailable: neither docker nor podman is installed. The operator installs one; say so and do not retry.";

fn build_timeout_secs(cwd: &std::path::Path) -> u64 {
    crate::config::limits::container_build_timeout_secs(
        crate::config::held::for_the_session(cwd).ok().as_ref(),
    )
}

fn action_timeout_secs(cwd: &std::path::Path) -> u64 {
    crate::config::limits::container_action_timeout_secs(
        crate::config::held::for_the_session(cwd).ok().as_ref(),
    )
}

pub fn runtime() -> Option<&'static str> {
    #[cfg(test)]
    if MOCK_INVOKE.with(|mock| mock.borrow().is_some()) { return Some("podman"); }
    RUNTIMES.iter().copied().find(|name| on_path(name))
}

fn on_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    on_path_in(&path, program)
}

fn on_path_in(path: &std::ffi::OsStr, program: &str) -> bool {
    std::env::split_paths(path).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file() && is_executable(&candidate)
    })
}

fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[derive(Debug)]
pub struct Produced {
    pub result: Map<String, Value>,
    pub timed_out: bool,
}

impl Produced {
    fn of(result: Map<String, Value>, done: &run::Completed) -> Produced {
        Produced {
            result,
            timed_out: done.timed_out,
        }
    }

    fn cut_short() -> Produced {
        Produced {
            result: Map::new(),
            timed_out: true,
        }
    }
}

fn deadline_note(done: &run::Completed, seconds: u64) -> String {
    format!("\n... killed: the container command exceeded {} ...", done.what_it_ran_past(seconds))
}

fn require_runtime(found: Option<&'static str>) -> Result<&'static str, &'static str> {
    found.ok_or(UNAVAILABLE)
}

pub const SESSION_LABEL: &str = "resolute.session";
const CREATED_TAG_LABEL: &str = "resolute.created-tag";

pub fn remove_the_sessions_containers(
    session_id: &str,
    cwd: &std::path::Path,
) -> Result<usize, String> {
    let Some(runtime) = runtime() else {
        return Ok(0);
    };
    let filter = format!("label={SESSION_LABEL}={session_id}");
    let listed = invoke(runtime, &["ps", "-aq", "--filter", &filter], cwd, action_timeout_secs(cwd))?;
    if listed.exit_code != Some(0) {
        return Err(format!(
            "the containers this session started could not be listed, so they were not \
             removed: {}",
            tail(&listed.stderr)
        ));
    }
    let ids: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    if !ids.is_empty() {
        let mut argv: Vec<&str> = vec!["rm", "-f"];
        argv.extend(ids.iter().map(String::as_str));
        let removed = invoke(runtime, &argv, cwd, action_timeout_secs(cwd))?;
        if removed.exit_code != Some(0) {
            return Err(format!("the session's containers could not be removed: {}", tail(&removed.stderr)));
        }
    }
    let images = invoke(runtime, &["images", "-q", "--filter", &filter], cwd, action_timeout_secs(cwd))?;
    if images.exit_code != Some(0) {
        return Err(format!("the session's images could not be listed: {}", tail(&images.stderr)));
    }
    let image_text = String::from_utf8_lossy(&images.stdout);
    let mut image_ids: Vec<&str> = image_text.lines().map(str::trim).filter(|id| !id.is_empty()).collect();
    image_ids.sort_unstable();
    image_ids.dedup();
    for image in image_ids {
        let inspected = invoke(runtime, &["image", "inspect", image], cwd, action_timeout_secs(cwd))?;
        if inspected.exit_code != Some(0) { continue; }
        let data: Value = serde_json::from_slice(&inspected.stdout).map_err(|error| format!("Cannot confirm image ownership: {error}; no image was removed."))?;
        let Some(info) = data.as_array().and_then(|values| values.first()) else { continue; };
        let labels = &info["Config"]["Labels"];
        if labels[SESSION_LABEL].as_str() != Some(session_id) { continue; }
        let Some(created) = labels[CREATED_TAG_LABEL].as_str() else { continue; };
        let tags = info["RepoTags"].as_array();
        if tags.is_some_and(|tags| tags.iter().any(|tag| tag.as_str().is_none_or(|tag| tag != created && tag.strip_prefix("localhost/") != Some(created) && tag.strip_prefix("docker.io/library/") != Some(created)))) { continue; }
        let removed = invoke(runtime, &["image", "rm", "--", image], cwd, action_timeout_secs(cwd))?;
        if removed.exit_code != Some(0) {
            return Err(format!("the session image remains referenced and was not removed: {}", tail(&removed.stderr)));
        }
    }
    Ok(ids.len())
}

pub const STOPPED_AT_SHUTDOWN: &str = "containers_stopped_at_shutdown";

const AROUND_A_DAEMON_STOP_SECS: u64 = 30;

pub(crate) fn a_container_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn stop_for_a_shutdown(
    layout: &crate::storage::Layout,
    policy: crate::storage::perms::Policy,
    session_id: &str,
) -> Option<String> {
    let runtime = runtime()?;
    let cwd = layout.root();
    let filter = format!("label={SESSION_LABEL}={session_id}");
    let listed = match invoke(runtime, &["ps", "-q", "--no-trunc", "--filter", &filter], cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(listed) if listed.exit_code == Some(0) => listed,
        Ok(listed) => return Some(format!("session {session_id}: its running containers could not be listed, so they were left running: {}", tail(&listed.stderr))),
        Err(why) => return Some(format!("session {session_id}: {why} Its containers were left running.")),
    };
    let ids: Vec<String> = String::from_utf8_lossy(&listed.stdout).lines().map(str::trim).filter(|id| a_container_id(id)).map(str::to_string).collect();
    if ids.is_empty() {
        return None;
    }
    let mut argv: Vec<&str> = vec!["stop", "-t", "5"];
    argv.extend(ids.iter().map(String::as_str));
    match invoke(runtime, &argv, cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(stopped) if stopped.exit_code == Some(0) => {}
        Ok(stopped) => return Some(format!("session {session_id}: its containers could not be stopped and are still running: {}", tail(&stopped.stderr))),
        Err(why) => return Some(format!("session {session_id}: {why} Its containers are still running.")),
    }
    Some(keep_the_stopped(layout, policy, session_id, &ids))
}

fn keep_the_stopped(layout: &crate::storage::Layout, policy: crate::storage::perms::Policy, session_id: &str, ids: &[String]) -> String {
    let record = layout.session(session_id).join(STOPPED_AT_SHUTDOWN);
    let mut kept_ids: Vec<String> = crate::storage::atomic::read_record_text(&record).unwrap_or_default().lines().map(str::trim).filter(|id| a_container_id(id)).map(str::to_string).collect();
    for id in ids {
        if !kept_ids.contains(id) {
            kept_ids.push(id.clone());
        }
    }
    let kept = crate::storage::atomic::write_replace(&record, format!("{}\n", kept_ids.join("\n")).as_bytes(), policy, crate::storage::perms::Class::Data);
    match kept {
        Ok(()) => format!("session {session_id}: stopped {} container(s) ({}); they start again when the session is resumed", ids.len(), ids.join(" ")),
        Err(error) => format!("session {session_id}: stopped {} container(s), but which ones could not be kept ({error}), so a resume will not start them: {}", ids.len(), ids.join(" ")),
    }
}

pub fn stop_what_a_killed_daemon_left(layout: &crate::storage::Layout, policy: crate::storage::perms::Policy) -> Vec<String> {
    let Some(runtime) = runtime() else {
        return Vec::new();
    };
    let cwd = layout.root();
    let filter = format!("label={SESSION_LABEL}");
    let listed = match invoke(runtime, &["ps", "-q", "--no-trunc", "--filter", &filter], cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(listed) if listed.exit_code == Some(0) => listed,
        Ok(listed) => return vec![format!("the running session containers could not be listed, so any a stopped daemon left are still running: {}", tail(&listed.stderr))],
        Err(why) => return vec![format!("{why} Any session containers a stopped daemon left are still running.")],
    };
    let running: Vec<String> = String::from_utf8_lossy(&listed.stdout).lines().map(str::trim).filter(|id| a_container_id(id)).map(str::to_string).collect();
    if running.is_empty() {
        return Vec::new();
    }
    let format = format!("{{{{.Id}}}} {{{{index .Config.Labels \"{SESSION_LABEL}\"}}}}");
    let mut argv: Vec<&str> = vec!["inspect", "--format", &format];
    argv.extend(running.iter().map(String::as_str));
    let labels = match invoke(runtime, &argv, cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(labels) => labels,
        Err(why) => return vec![format!("{why} The session containers a stopped daemon left could not be read and are still running.")],
    };
    let mut by_session: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for line in String::from_utf8_lossy(&labels.stdout).lines() {
        let Some((id, session_id)) = line.trim().split_once(' ') else { continue; };
        let here = layout.session(session_id);
        if a_container_id(id) && here.is_dir() && here.file_name().is_some_and(|name| name == session_id) && !crate::session::live::open_in_this_process(session_id) && crate::session::live::running_in_another_process(layout, policy, session_id).is_none() {
            by_session.entry(session_id.to_string()).or_default().push(id.to_string());
        }
    }
    if by_session.is_empty() {
        return Vec::new();
    }
    let mut argv: Vec<&str> = vec!["stop", "-t", "5"];
    argv.extend(by_session.values().flatten().map(String::as_str));
    let sessions: Vec<&str> = by_session.keys().map(String::as_str).collect();
    match invoke(runtime, &argv, cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(stopped) if stopped.exit_code == Some(0) => {}
        Ok(stopped) => return vec![format!("the containers of session(s) {} could not be stopped and are still running: {}", sessions.join(" "), tail(&stopped.stderr))],
        Err(why) => return vec![format!("{why} The containers of session(s) {} are still running.", sessions.join(" "))],
    }
    by_session.iter().map(|(session_id, ids)| keep_the_stopped(layout, policy, session_id, ids)).collect()
}

pub fn start_after_a_shutdown(session_dir: &std::path::Path, cwd: &std::path::Path) -> Option<String> {
    let record = session_dir.join(STOPPED_AT_SHUTDOWN);
    let text = crate::storage::atomic::read_regular_text(&record).ok()?;
    let started = start_the_recorded(session_dir, cwd, &text);
    let _ = std::fs::remove_file(&record);
    started
}

fn resumed_storage_guard(raw: &Value) -> Result<(), String> {
    if raw.pointer("/HostConfig/ReadonlyRootfs").and_then(Value::as_bool) != Some(true)
        || !raw.get("Mounts").and_then(Value::as_array).is_some_and(|mounts| mounts.iter().all(|mount| mount.get("RW").and_then(Value::as_bool) == Some(false) && mount.get("Type").and_then(Value::as_str) == Some("tmpfs"))) {
        return Err("Container restart refused: its project mounts, unknown mount types, or writable storage cannot be safely reattached after source handles have been released. The operator must remove the stopped container in their own shell and recreate it with Orchestrate run; read-only calls and stop remain available.".into());
    }
    Ok(())
}

fn start_the_recorded(session_dir: &std::path::Path, cwd: &std::path::Path, text: &str) -> Option<String> {
    let ids: Vec<&str> = text.lines().map(str::trim).filter(|id| a_container_id(id)).collect();
    if ids.is_empty() {
        return None;
    }
    let Some(runtime) = runtime() else {
        return Some(format!("{} container(s) this session ran were stopped when the daemon stopped, and no container runtime is installed now to start them: {}", ids.len(), ids.join(" ")));
    };
    if let Err(why) = crate::sandbox::disk::require_write(cwd, 0, Some(cwd)) { return Some(format!("Containers remain stopped: {why}")); }
    for id in &ids {
        match inspect_json(runtime, id, cwd) {
            Ok(Inspected::Json(raw)) => if let Err(why) = resumed_storage_guard(&raw) { return Some(why); },
            _ => return Some("Container restart refused: storage could not be inspected. The operator must inspect or remove the stopped container in their own shell and recreate it with Orchestrate run.".into()),
        }
    }
    let mut argv: Vec<&str> = vec!["start"];
    argv.extend(ids.iter().copied());
    Some(match invoke(runtime, &argv, cwd, AROUND_A_DAEMON_STOP_SECS) {
        Ok(started) if started.exit_code == Some(0) => {
            let session_id = session_dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            for id in &ids {
                if let Some(pid) = main_pid(id, cwd) {
                    crate::tools::jobs::a_container(id, &session_id, pid);
                }
            }
            format!("Started again the {} container(s) this session ran, stopped when the daemon stopped.", ids.len())
        }
        Ok(started) => format!("The {} container(s) this session ran, stopped when the daemon stopped, could not be started again: {}", ids.len(), tail(&started.stderr)),
        Err(why) => format!("The container(s) this session ran, stopped when the daemon stopped, could not be started again: {why}"),
    })
}

pub fn run(
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Orchestrate: `action` is required")?;
    let runtime = require_runtime(runtime())?;

    match action {
        "build" => build(runtime, args, cwd, session_id),
        "run" => start(runtime, args, cwd, session_id),
        "stop" => stop(runtime, args, cwd, session_id),
        "pause" | "unpause" => pause(runtime, args, cwd, session_id, action).map_err(|why| format!("{why} See the manual section \"Host measurements and actions\".")),
        "inspect" => inspect(runtime, args, cwd, session_id),
        "exec" => exec(runtime, args, cwd, session_id),
        other => Err(format!(
            "Orchestrate: `{other}` is not an action. Use build, run, stop, pause, unpause, inspect or exec. See the manual section \"Host measurements and actions\"."
        )),
    }.map(|mut produced| {
        produced.result.insert("runtime".into(), json!(runtime));
        produced
    }).map_err(|why| format!("Orchestrate is using {runtime}. {why}"))
}

struct BuildingTag(String);

impl BuildingTag {
    fn being_built() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
        static BEING_BUILT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
        BEING_BUILT.get_or_init(Default::default)
    }

    fn claim(tag: &str) -> Option<BuildingTag> {
        Self::being_built()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(tag.to_string())
            .then(|| BuildingTag(tag.to_string()))
    }
}

impl Drop for BuildingTag {
    fn drop(&mut self) {
        Self::being_built().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.0);
    }
}

fn image_volume_paths(image: &Value) -> Result<Vec<String>, String> {
    let config = image.get("Config").and_then(Value::as_object).ok_or("Orchestrate: image write paths cannot be verified. The operator must repair image metadata or select an image with readable Config metadata.")?;
    match config.get("Volumes") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(paths)) if paths.len() <= 1024 => paths.keys().map(|path| {
            if !path.starts_with('/') || path.contains([':', ',', '\n', '\r']) || path.chars().any(char::is_control) || std::path::Path::new(path).components().any(|part| matches!(part, std::path::Component::ParentDir | std::path::Component::CurDir)) {
                return Err("Orchestrate: an image VOLUME path cannot safely name a bounded tmpfs. The operator must repair that image's VOLUME metadata.".into());
            }
            Ok(path.clone())
        }).collect(),
        _ => Err("Orchestrate: image write paths cannot be verified. The operator must repair image metadata or select an image with readable Config.Volumes.".into()),
    }
}

fn build(
    runtime: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let image = runtime_positional(args, "image", "build")?;
    let offline = builds_offline(cwd);
    if offline && runtime == "docker" {
        return Err(DOCKER_BUILDS_ARE_NOT_OFFLINE.to_string());
    }
    let tag = if image.rsplit('/').next().is_some_and(|part| part.contains(':')) { image.to_string() } else { format!("{image}:latest") };
    let _building = BuildingTag::claim(&tag).ok_or_else(|| format!("Orchestrate: another session is building image tag `{image}` now. Choose a new tag, or build again once that build has ended."))?;
    let prior = invoke(runtime, &["image", "inspect", image], cwd, action_timeout_secs(cwd))?;
    if prior.exit_code == Some(0) {
        return Err(format!("Orchestrate: image tag `{image}` already exists and will not be replaced. Choose a new tag so session cleanup cannot orphan an operator image."));
    }
    let why = String::from_utf8_lossy(&prior.stderr).to_ascii_lowercase();
    if !why.contains("no such image") && !why.contains("image not known") && !why.contains("does not exist") {
        return Err(format!("Orchestrate: cannot confirm that tag `{image}` is unused: {}. The operator restores access to the runtime; until then use a tag confirmed unused another way, or say so.", tail(&prior.stderr)));
    }
    let (memory, cpus, _) = container_policy_limits(cwd);
    let mut argv = vec!["build".to_string(), "--network=none".into(), format!("--memory={memory}m"), "--cpu-period=100000".into(), format!("--cpu-quota={}", cpus.saturating_mul(100000))];
    if offline { argv.push("--pull=never".into()); }
    if let Some(session) = session_id {
        argv.extend(["--label".into(), format!("{SESSION_LABEL}={session}"), "--label".into(), format!("{CREATED_TAG_LABEL}={tag}")]);
    }
    argv.extend(["-q".into(), "-t".into(), image.into(), ".".into()]);
    let done = invoke_with(
        runtime,
        &borrow(&argv),
        cwd,
        build_timeout_secs(cwd),
        if offline { OFFLINE_BUILD_ENVIRONMENT } else { &[] },
    )?;
    let mut out = Map::new();
    let success = done.exit_code == Some(0);
    out.insert("success".into(), json!(success));
    out.insert("policy".into(), json!(container_build_policy_description(cwd)));
    if success {
        out.insert("image_id".into(), json!(first_line(&done.stdout)));
    } else {
        out.insert("image_id".into(), Value::Null);
        let mut stderr = tail(&done.stderr);
        if done.timed_out {
            stderr.push_str(&deadline_note(&done, build_timeout_secs(cwd)));
        }
        if offline {
            stderr.push('\n');
            stderr.push_str(AN_OFFLINE_BUILD_FETCHES_NOTHING);
        }
        out.insert("stderr".into(), json!(stderr));
    }
    Ok(Produced::of(out, &done))
}

fn start(
    runtime: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let image = runtime_positional(args, "image", "run")?;
    crate::sandbox::disk::require_write(cwd, 0, Some(cwd)).map_err(|why| format!("Orchestrate: {why}"))?;
    let inspected = invoke(runtime, &["image", "inspect", "--", image], cwd, action_timeout_secs(cwd))?;
    if inspected.exit_code != Some(0) {
        return Err(format!("Orchestrate is using {runtime}. The operator runs `{runtime} pull {image}` in their own shell to fetch a missing image, then retries Orchestrate; the tool never pulls implicitly. Images must write only to the bounded scratch paths, or the operator must select a compatible image. {}", tail(&inspected.stderr)));
    }
    let metadata: Value = serde_json::from_slice(&inspected.stdout).map_err(|why| format!("Orchestrate: the operator must repair image metadata: {why}"))?;
    let metadata = metadata.as_array().and_then(|images| images.first()).ok_or("Orchestrate: the operator must select an image with readable metadata.")?;
    let image_volumes = image_volume_paths(metadata)?;

    if let Some(command) = args.get("command").and_then(Value::as_str) {
        one_program_word(command)?;
    }
    if !map_arg(args, "ports").is_empty() {
        return Err("Orchestrate: published ports require container networking, which is disabled. Omit ports, or use an explicitly approved Bash container command when the operator wants networking.".into());
    }
    let (memory, cpus, pids) = container_policy_limits(cwd);
    let mut argv = container_run_arguments_with_volumes(runtime, memory, cpus, pids, container_disk_mb(cwd), &image_volumes);
    argv.extend(container_identity_arguments(runtime, container_run_as_root(cwd)));
    argv.extend(container_cap_add(cwd).into_iter().map(|capability| format!("--cap-add={capability}")));
    if let Some(session) = session_id {
        argv.push("--label".into());
        argv.push(format!("{SESSION_LABEL}={session}"));
    }
    for (host, container) in map_arg(args, "ports") {
        argv.push("-p".into());
        argv.push(a_loopback_port_binding(&host, &container)?);
    }
    let mut held_volumes = Vec::new();
    for (host, container) in map_arg(args, "volumes") {
        if image_volumes.iter().any(|path| std::path::Path::new(path).starts_with(&container) || std::path::Path::new(&container).starts_with(path)) {
            return Err("Orchestrate: a project mount overlaps an image VOLUME tmpfs. The operator must choose a non-overlapping project mount or repair the image's VOLUME paths.".into());
        }
        container_side_of(&host, &container)?;
        let mounted = host_side_of(&host, &container, cwd)?;
        let mut held = HeldVolume::open(&mounted, cwd)?;
        held.destination = container.clone();
        argv.push("-v".into());
        argv.push(format!("{mounted}:{container}"));
        held_volumes.push(held);
    }
    let held_volumes = std::sync::Arc::new(held_volumes);
    argv.push("--".into());
    argv.push(image.to_string());
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        argv.push(command.to_string());
    }

    argv[0] = "create".into();
    argv.retain(|argument| argument != "-d");
    let done = invoke(runtime, &borrow(&argv), cwd, action_timeout_secs(cwd))?;
    if done.exit_code != Some(0) {
        if done.timed_out {
            return Err(format!(
                "Orchestrate: `{runtime} run` was killed: it exceeded {}. {}",
                done.what_it_ran_past(action_timeout_secs(cwd)),
                tail(&done.stderr)
            ));
        }
        return Err(format!(
            "Orchestrate: `{runtime} run` failed: {}. {} Orchestrate is using {runtime}. The operator runs `{runtime} pull {image}` in their own shell to fetch a missing image, then retries Orchestrate; the tool never pulls implicitly. Images must write only to the bounded scratch paths, or the operator must select a compatible image.",
            tail(&done.stderr), container_policy_description(cwd)
        ));
    }
    let container_id = first_line(&done.stdout);
    if !held_volumes.is_empty() && !matches!(inspect_json(runtime, &container_id, cwd), Ok(Inspected::Json(ref raw)) if held_volumes.iter().all(|volume| volume.matches_created(raw))) {
        let removed = invoke(runtime, &["rm", "-f", "--", &container_id], cwd, action_timeout_secs(cwd)).is_ok_and(|done| done.exit_code == Some(0));
        return Err(format!("Orchestrate: project volume identity changed before start. Removal confirmed: {removed}. The operator must restore stable project volume paths and remove this owned container `{container_id}` if removal failed before retrying."));
    }
    let starting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let identity = std::sync::Arc::new(std::sync::Mutex::new(None::<(u32, u64)>));
    let volumes = !held_volumes.is_empty();
    if volumes {
        let watch = || -> Result<(), String> {
            let roots = held_volumes.iter().map(HeldVolume::source).collect();
            let watched_volumes = held_volumes.clone();
            let runtime = runtime.to_string();
            let id = container_id.clone();
            let project = cwd.to_path_buf();
            let registry = crate::daemon::registry::registry_of_this_worker();
            let held = crate::config::held::held_now();
            let launching = starting.clone();
            let alive = identity.clone();
            crate::sandbox::disk::watch_external(cwd, roots, move || {
                let _held_open = &watched_volumes;
                launching.load(std::sync::atomic::Ordering::SeqCst) || alive.lock().unwrap_or_else(|why| why.into_inner()).is_some_and(|(pid, started)| crate::sandbox::kill::start_time_of(pid) == Some(started))
            }, move |why| {
                let _registry = crate::daemon::registry::CarriedRegistry::into_this_thread(registry.clone());
                let _held = held.clone().map(|(project, config)| crate::config::held::hold_for_this_session(&project, config));
                crate::output::tell_whoever_acted(why);
                run::proxied(&runtime, &["kill", "--", &id], &project, 5).is_ok_and(|done| done.exit_code == Some(0))
            }).map_err(|why| why.to_string())
        };
        let watched = watch();
        if let Err(why) = watched {
            let _ = invoke(runtime, &["rm", "-f", "--", &container_id], cwd, action_timeout_secs(cwd));
            starting.store(false, std::sync::atomic::Ordering::SeqCst);
            return Err(format!("Orchestrate: container was not started because its writable volumes could not be watched: {why}. The operator must restore project reserve space and filesystem permissions before retrying"));
        }
    }
    let launched = invoke(runtime, &["start", "--", &container_id], cwd, action_timeout_secs(cwd));
    let accepted = launched.as_ref().is_ok_and(|done| done.exit_code == Some(0));
    let observed = if accepted && volumes {
        match inspect_json(runtime, &container_id, cwd) {
            Ok(Inspected::Json(raw)) => raw.pointer("/State/Pid").and_then(Value::as_u64).and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid > 0)
                .and_then(|pid| verified_container_process(pid, &container_id))
                .filter(|(pid, started)| held_volumes.iter().all(|volume| volume.matches_started(*pid)) && crate::sandbox::kill::start_time_of(*pid) == Some(*started)),
            _ => None,
        }
    } else { None };
    if !accepted || (volumes && observed.is_none()) {
        if volumes { let _ = invoke(runtime, &["kill", "--", &container_id], cwd, action_timeout_secs(cwd)); }
        let removed = invoke(runtime, &["rm", "-f", "--", &container_id], cwd, action_timeout_secs(cwd)).is_ok_and(|done| done.exit_code == Some(0));
        if removed { starting.store(false, std::sync::atomic::Ordering::SeqCst); }
        return Err(format!("Orchestrate: container start, project volume identity, or process attribution failed. Removal confirmed: {removed}. The operator must restore stable project volume paths and use a local runtime whose inspect PIDs name container init processes in Resolute's PID namespace, with distinct mount namespaces and per-container cgroups containing their complete IDs. Check `{runtime} ps -a` and remove this owned container `{container_id}` if removal was not confirmed before retrying."));
    }
    *identity.lock().unwrap_or_else(|why| why.into_inner()) = observed;
    starting.store(false, std::sync::atomic::Ordering::SeqCst);
    let mut out = Map::new();
    out.insert("container_id".into(), json!(container_id));
    out.insert("policy".into(), json!(container_policy_description(cwd)));
    container_readback(runtime, &container_id, cwd, true, &mut out);
    Ok(Produced::of(out, &done))
}

fn stop(
    runtime: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let id = runtime_positional(args, "container_id", "stop")?;
    if let Some(cut_short) = this_sessions(runtime, id, cwd, session_id, "stop")? {
        return Ok(cut_short);
    }
    let done = invoke(runtime, &["stop", "--", id], cwd, action_timeout_secs(cwd))?;
    let mut out = Map::new();
    out.insert("stopped".into(), json!(done.exit_code == Some(0)));
    container_readback(runtime, id, cwd, false, &mut out);
    if done.exit_code == Some(0) { super::jobs::container_stopped(out.get("container_id").and_then(Value::as_str).unwrap_or(id)); }
    if done.exit_code != Some(0) {
        let mut stderr = tail(&done.stderr);
        if done.timed_out {
            stderr.push_str(&deadline_note(&done, action_timeout_secs(cwd)));
        }
        out.insert("stderr".into(), json!(stderr));
    }
    Ok(Produced::of(out, &done))
}

fn pause(runtime: &str, args: &Map<String, Value>, cwd: &std::path::Path, session_id: Option<&str>, action: &str) -> Result<Produced, String> {
    let id = runtime_positional(args, "container_id", action)?;
    if let Some(cut_short) = this_sessions(runtime, id, cwd, session_id, action)? { return Ok(cut_short); }
    let done = invoke(runtime, &[action, "--", id], cwd, action_timeout_secs(cwd))?;
    if done.exit_code == Some(0) { super::jobs::container_paused(id, action == "pause"); }
    let result = [("paused".into(), json!(action == "pause" && done.exit_code == Some(0))), ("success".into(), json!(done.exit_code == Some(0))), ("stderr".into(), json!(tail(&done.stderr)))].into_iter().collect();
    Ok(Produced::of(result, &done))
}

fn inspect(
    runtime: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let id = runtime_positional(args, "container_id", "inspect")?;
    let raw = match inspect_json(runtime, id, cwd)? {
        Inspected::Json(value) => value,
        Inspected::TimedOut => return Ok(Produced::cut_short()),
    };
    started_by(&raw, id, session_id, "inspect")?;
    let mut out = Map::new();
    for (field, key) in [
        ("state", "State"),
        ("config", "Config"),
        ("network", "NetworkSettings"),
    ] {
        if let Some(value) = raw.get(key) {
            out.insert(field.into(), value.clone());
        }
    }
    if out.is_empty() {
        return Err(format!(
            "Orchestrate: `{runtime} inspect {id}` returned nothing recognizable."
        ));
    }
    container_readback(runtime, id, cwd, false, &mut out);
    Ok(Produced {
        result: out,
        timed_out: false,
    })
}

fn exec(
    runtime: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    session_id: Option<&str>,
) -> Result<Produced, String> {
    let id = runtime_positional(args, "container_id", "exec")?;
    let command = required(args, "command", "exec")?;
    match inspect_json(runtime, id, cwd)? {
        Inspected::Json(raw) => {
            started_by(&raw, id, session_id, "exec")?;
            networking_off(&raw, id)?;
        }
        Inspected::TimedOut => return Ok(Produced::cut_short()),
    }
    let done = invoke(
        runtime,
        &["exec", "--", id, "sh", "-c", command],
        cwd,
        action_timeout_secs(cwd),
    )?;
    let mut out = Map::new();
    out.insert("exit_code".into(), json!(done.exit_code.unwrap_or(-1)));
    out.insert("stdout".into(), json!(tail(&done.stdout)));
    let mut stderr = tail(&done.stderr);
    if done.timed_out {
        stderr.push_str(&deadline_note(&done, action_timeout_secs(cwd)));
    }
    out.insert("stderr".into(), json!(stderr));
    Ok(Produced::of(out, &done))
}

const CONTAINER_LOG_BYTES: usize = 64 * 1024;
const SHORT_CONTAINER_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

fn bounded_container_logs(stdout: &[u8], stderr: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(stdout).into_owned();
    if !stderr.is_empty() { text.push('\n'); text.push_str(&String::from_utf8_lossy(stderr)); }
    let mut from = text.len().saturating_sub(CONTAINER_LOG_BYTES);
    while !text.is_char_boundary(from) { from += 1; }
    text[from..].to_string()
}

fn container_readback(runtime: &str, id: &str, cwd: &std::path::Path, wait: bool, out: &mut Map<String, Value>) {
    out.insert("runtime".into(), json!(runtime));
    out.insert("status".into(), json!("unknown"));
    out.insert("exit_code".into(), Value::Null);
    let until = std::time::Instant::now() + if wait { SHORT_CONTAINER_WAIT } else { std::time::Duration::ZERO };
    loop {
        match inspect_json(runtime, id, cwd) {
            Ok(Inspected::Json(raw)) => {
                if let Some(id) = raw["Id"].as_str() { out.insert("container_id".into(), json!(id)); }
                let state = &raw["State"];
                let status = state["Status"].as_str().unwrap_or("unknown");
                out.insert("status".into(), json!(status));
                if matches!(status, "exited" | "dead") {
                    out.insert("exit_code".into(), state["ExitCode"].clone());
                    break;
                }
                if !wait || status != "running" || std::time::Instant::now() >= until { break; }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Ok(Inspected::TimedOut) => { out.insert("status_note".into(), json!("The runtime did not answer the state read before its timeout. The operator checks the runtime in their own shell.")); break; }
            Err(why) => { out.insert("status_note".into(), json!(why)); break; }
        }
    }
    match invoke(runtime, &["logs", "--tail", "200", "--", id], cwd, action_timeout_secs(cwd)) {
        Ok(logs) if logs.exit_code == Some(0) => { out.insert("logs".into(), json!(bounded_container_logs(&logs.stdout, &logs.stderr))); }
        Ok(logs) => {
            out.insert("logs".into(), json!(""));
            out.insert("logs_note".into(), json!(format!("{runtime} logs did not complete. The operator checks `{runtime} logs {id}` in their own shell: {}", bounded_container_logs(&logs.stdout, &logs.stderr))));
        }
        Err(why) => { out.insert("logs".into(), json!("")); out.insert("logs_note".into(), json!(why)); }
    }
}

fn this_sessions(
    runtime: &str,
    id: &str,
    cwd: &std::path::Path,
    session_id: Option<&str>,
    action: &str,
) -> Result<Option<Produced>, String> {
    match inspect_json(runtime, id, cwd)? {
        Inspected::Json(raw) => started_by(&raw, id, session_id, action).map(|()| None),
        Inspected::TimedOut => Ok(Some(Produced::cut_short())),
    }
}

fn started_by(raw: &Value, id: &str, session_id: Option<&str>, action: &str) -> Result<(), String> {
    let label = raw
        .get("Config")
        .and_then(|config| config.get("Labels"))
        .and_then(|labels| labels.get(SESSION_LABEL))
        .and_then(Value::as_str);
    match (label, session_id) {
        (Some(label), Some(session)) if label == session => Ok(()),
        _ => Err(format!(
            "Orchestrate: refusing to {action} container `{id}`: this session did not start it. \
             Orchestrate acts only on containers a session started with `run`, which carry the \
             label {SESSION_LABEL}=<session id>; any other container on this machine belongs to \
             someone else, and what runs in it is theirs."
        )),
    }
}

fn networking_off(raw: &Value, id: &str) -> Result<(), String> {
    match raw.pointer("/HostConfig/NetworkMode").and_then(Value::as_str) {
        Some("none") => Ok(()),
        mode => Err(format!(
            "Orchestrate: refusing to exec in container `{id}`: its network mode is {}. Orchestrate runs commands only in \
             containers with networking off, because the egress allowlist does not read commands inside a container. \
             A container this session starts with `run` has networking off; start one that way and exec there, or the \
             operator runs the command in their own shell.",
            mode.map_or_else(|| "not reported by the runtime".to_string(), |mode| format!("`{mode}`"))
        )),
    }
}

pub const LOOPBACK: &str = "127.0.0.1";

fn a_loopback_port_binding(host: &str, container: &str) -> Result<String, String> {
    let port = |text: &str| text.parse::<u16>().ok().filter(|port| *port > 0);
    let host_port = match host.rsplit_once(':') {
        Some(("127.0.0.1" | "localhost", tail)) => port(tail),
        Some(_) => None,
        None => port(host),
    };
    let (number, protocol) = container.split_once('/').unwrap_or((container, "tcp"));
    let container_ok = port(number).is_some() && matches!(protocol, "tcp" | "udp");
    match (host_port, container_ok) {
        (Some(host_port), true) => Ok(format!("{LOOPBACK}:{host_port}:{container}")),
        _ => Err(format!(
            "Orchestrate: refusing to publish `{host}` -> `{container}`. A published port is \
             bound on this machine's loopback address only, so the host side is a port number \
             (or {LOOPBACK}:<port>) and the container side is a port number with an optional \
             /tcp or /udp. Binding another address would open the container to every network \
             this machine is on."
        )),
    }
}

fn container_side_of(host: &str, container: &str) -> Result<(), String> {
    if container.starts_with('/') && !container.contains(':') && !container.contains(',') {
        return Ok(());
    }
    Err(format!(
        "Orchestrate: refusing to mount `{host}` at `{container}`. The container side is an \
         absolute path inside the container and nothing else: a `:` or `,` would pass mount \
         options to the runtime, which this typed interface does not let a call set."
    ))
}

enum Inspected {
    Json(Value),
    TimedOut,
}

fn inspect_json(runtime: &str, id: &str, cwd: &std::path::Path) -> Result<Inspected, String> {
    let done = invoke(
        runtime,
        &["inspect", "--", id],
        cwd,
        action_timeout_secs(cwd),
    )?;
    if done.exit_code != Some(0) {
        if done.timed_out {
            return Ok(Inspected::TimedOut);
        }
        let stderr = tail(&done.stderr);
        if let Some(reason) = unreachable(&stderr) {
            return Err(format!("Orchestrate: {reason}"));
        }
        return Err(format!("Orchestrate: no container `{id}`: {stderr}"));
    }
    let text = String::from_utf8_lossy(&done.stdout);
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("Orchestrate: `{runtime} inspect` did not return JSON: {err}"))?;
    Ok(Inspected::Json(match value {
        Value::Array(mut items) if !items.is_empty() => items.remove(0),
        other => other,
    }))
}

fn unreachable(stderr: &str) -> Option<String> {
    let lower = stderr.to_lowercase();
    if lower.contains("permission denied while trying to connect")
        || lower.contains("dial unix")
        || lower.contains("connect: permission denied")
    {
        return Some(format!(
            "the container runtime is installed but this account cannot reach its socket. \
             The operator adds this account to the runtime's group or sets up rootless podman; say so and do not retry. ({})",
            first_line(stderr.as_bytes())
        ));
    }
    if lower.contains("cannot connect to the docker daemon")
        || lower.contains("is the docker daemon running")
        || lower.contains("connection refused")
    {
        return Some(format!(
            "the container runtime is installed but its daemon is not running. \
             The operator starts it; say so and do not retry. ({})",
            first_line(stderr.as_bytes())
        ));
    }
    None
}

pub(crate) fn status_of(id: &str, cwd: &std::path::Path) -> Option<String> {
    let runtime = require_runtime(runtime()).ok()?;
    state_field(runtime, id, cwd, "Status")
}

pub(crate) fn main_pid(id: &str, cwd: &std::path::Path) -> Option<u32> {
    let runtime = require_runtime(runtime()).ok()?;
    let Ok(Inspected::Json(value)) = inspect_json(runtime, id, cwd) else {
        return None;
    };
    let full = value.get("Id").or_else(|| value.get("ID"))?.as_str().filter(|full| id.len() >= 12 && full.starts_with(id))?;
    value.get("State")?.get("Pid")?.as_u64().filter(|pid| *pid > 0).and_then(|pid| u32::try_from(pid).ok()).and_then(|pid| verified_container_process(pid, full).map(|(pid, _)| pid))
}

fn state_field(runtime: &str, id: &str, cwd: &std::path::Path, key: &str) -> Option<String> {
    let Ok(Inspected::Json(value)) = inspect_json(runtime, id, cwd) else {
        return None;
    };
    value.get("State")?.get(key)?.as_str().map(str::to_string)
}

#[cfg(test)]
type MockInvoke = Box<dyn FnMut(&[&str]) -> run::Completed>;

#[cfg(test)]
thread_local! {
    static MOCK_INVOKE: std::cell::RefCell<Option<MockInvoke>> = const { std::cell::RefCell::new(None) };
    static MOCK_ENVIRONMENT: std::cell::RefCell<Vec<(String, Option<String>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn invoke(
    runtime: &str,
    args: &[&str],
    cwd: &std::path::Path,
    timeout: u64,
) -> Result<run::Completed, String> {
    invoke_with(runtime, args, cwd, timeout, &[])
}

const A_DEAD_PROXY: &str = "http://127.0.0.1:9";

const OFFLINE_BUILD_ENVIRONMENT: &[(&str, Option<&str>)] = &[
    ("HTTP_PROXY", Some(A_DEAD_PROXY)), ("HTTPS_PROXY", Some(A_DEAD_PROXY)), ("http_proxy", Some(A_DEAD_PROXY)),
    ("https_proxy", Some(A_DEAD_PROXY)), ("ALL_PROXY", Some(A_DEAD_PROXY)), ("all_proxy", Some(A_DEAD_PROXY)),
    ("NO_PROXY", None), ("no_proxy", None),
];

const DOCKER_BUILDS_ARE_NOT_OFFLINE: &str = "Orchestrate: [network] egress_allowlist is set, and Docker's daemon pulls base images and fetches ADD URLs itself, outside that allowlist, so Orchestrate does not build with Docker here. Nothing ran. The operator builds the image in their own shell, or installs Podman, which Orchestrate prefers and runs offline under an allowlist.";

const AN_OFFLINE_BUILD_FETCHES_NOTHING: &str = "This build ran offline because [network] egress_allowlist is set: the runtime pulled no image and fetched no URL. An image named by FROM, by COPY --from or by RUN --mount from must already be in the local image store: the operator pulls or loads it in their own shell (for example `podman pull <image>`). An ADD URL is not fetched: copy the file into the build folder and ADD it from there.";

pub(crate) fn builds_offline(cwd: &std::path::Path) -> bool {
    let held = crate::config::held::for_the_session(cwd).map_or_else(|_| crate::security::egress::Allowlist::from_unreadable_configuration(), |config| crate::security::egress::from_config(&config));
    [held, crate::security::bridge::allowlist_for(cwd)].iter().any(|allowlist| allowlist.is_configured() || allowlist.configuration_is_unreadable())
}

fn run_with_its_environment<'a>(runtime: &'a str, args: &[&str], environment: &[(&str, Option<&str>)]) -> (&'a str, Vec<String>) {
    if environment.is_empty() { return (runtime, args.iter().map(|arg| arg.to_string()).collect()); }
    let removed = environment.iter().filter(|(_, value)| value.is_none()).flat_map(|(name, _)| ["-u".to_string(), name.to_string()]);
    let set = environment.iter().filter_map(|(name, value)| value.map(|value| format!("{name}={value}")));
    let program = std::iter::once(runtime.to_string()).chain(args.iter().map(|arg| arg.to_string()));
    ("/usr/bin/env", removed.chain(set).chain(program).collect())
}

fn invoke_with(
    runtime: &str,
    args: &[&str],
    cwd: &std::path::Path,
    timeout: u64,
    environment: &[(&str, Option<&str>)],
) -> Result<run::Completed, String> {
    #[cfg(test)]
    if let Some(done) = MOCK_INVOKE.with(|mock| mock.borrow_mut().as_mut().map(|invoke| { MOCK_ENVIRONMENT.with(|seen| *seen.borrow_mut() = environment.iter().map(|(name, value)| (name.to_string(), value.map(str::to_string))).collect()); invoke(args) })) { return Ok(done); }
    crate::sandbox::manifest::check_exec("Orchestrate", runtime)?;

    let (program, args) = run_with_its_environment(runtime, args, environment);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = run::proxied(program, &args, cwd, timeout);
    done.map_err(|err| {
        format!(
            "Orchestrate: could not run `{runtime}`: {err}. If it is installed but its \
             daemon is not running, start it and try again."
        )
    })
}

fn required<'a>(args: &'a Map<String, Value>, name: &str, action: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("Orchestrate: action `{action}` requires `{name}`."))
}

fn runtime_positional<'a>(
    args: &'a Map<String, Value>,
    name: &str,
    action: &str,
) -> Result<&'a str, String> {
    let value = required(args, name, action)?;
    reject_flag(name, value)?;
    Ok(value)
}

fn reject_flag(name: &str, value: &str) -> Result<(), String> {
    if !value.trim_start().starts_with('-') {
        return Ok(());
    }
    Err(format!(
        "Orchestrate: `{name}` may not begin with `-`. The container runtime would read \
         `{value}` as one of its own options rather than as a {name}, which would set \
         container settings this typed interface exists to control. Pass the {name} \
         itself; there is no argument here for passing runtime flags."
    ))
}

fn namespace_pids(status: &str) -> Option<Vec<u32>> {
    let line = status.lines().find_map(|line| line.strip_prefix("NSpid:"))?;
    line.split_whitespace().map(str::parse).collect::<Result<Vec<u32>, _>>().ok().filter(|pids| !pids.is_empty() && pids.iter().all(|pid| *pid > 0))
}

fn direct_container_init(status: &str, daemon: &str) -> bool {
    matches!((namespace_pids(status), namespace_pids(daemon)), (Some(container), Some(daemon)) if container.len() == daemon.len() + 1 && container.last() == Some(&1))
}

fn container_group_names(group: &str, id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && group.lines().filter_map(|line| line.splitn(3, ':').nth(2)).flat_map(|path| path.split('/')).any(|part| {
            part == id || part == format!("docker-{id}.scope") || part == format!("libpod-{id}.scope") || part == format!("libpod-{id}")
        })
}

#[cfg(test)]
thread_local! { static PROCESS_VIEW: std::cell::RefCell<Option<(u32, String)>> = const { std::cell::RefCell::new(None) }; }

fn process_belongs_to_container(pid: u32, id: &str) -> bool {
    #[cfg(test)]
    if let Some(group) = PROCESS_VIEW.with(|held| held.borrow().as_ref().filter(|(observed, _)| *observed == pid).map(|(_, group)| group.clone())) {
        return container_group_names(&group, id);
    }
    let status = match std::fs::read_to_string(format!("/proc/{pid}/status")) { Ok(status) => status, Err(_) => return false };
    let daemon_status = match std::fs::read_to_string("/proc/self/status") { Ok(status) => status, Err(_) => return false };
    if !direct_container_init(&status, &daemon_status) { return false; }
    let group = match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) { Ok(group) => group, Err(_) => return false };
    let container = std::fs::read_link(format!("/proc/{pid}/ns/mnt"));
    let daemon = std::fs::read_link("/proc/self/ns/mnt");
    matches!((container, daemon), (Ok(container), Ok(daemon)) if container != daemon) && container_group_names(&group, id)
}

fn verified_container_process(pid: u32, id: &str) -> Option<(u32, u64)> {
    let started = crate::sandbox::kill::start_time_of(pid)?;
    (process_belongs_to_container(pid, id) && crate::sandbox::kill::start_time_of(pid) == Some(started)).then_some((pid, started))
}

struct HeldVolume {
    opened: std::fs::File,
    destination: String,
}

impl HeldVolume {
    fn open(mounted: &str, cwd: &std::path::Path) -> Result<Self, String> {
        let refusal = |why: String| format!("Orchestrate: cannot hold volume `{mounted}`: {why}. The operator must choose an existing regular file or directory inside this project and restore its permissions before retrying.");
        let root = crate::sandbox::spawn::checked_session_project(cwd).map_err(|why| refusal(why.to_string()))?;
        let relative = std::path::Path::new(mounted).strip_prefix(&root.path).map_err(|why| refusal(why.to_string()))?;
        let directory = super::beneath::descriptor_path(&root.opened);
        let source = directory.join(relative);
        let opened = super::beneath::directory_beneath(&directory, &source)
            .or_else(|_| super::beneath::open_read_beneath(&directory, &source))
            .map_err(|why| refusal(why.to_string()))?;
        let held = Self { opened, destination: String::new() };
        if let Some(why) = crate::sandbox::protected::protected_place_in_a_project(&held.source()).or_else(|| crate::sandbox::protected::protected_inside(&held.source())) {
            return Err(format!("Orchestrate: {why}"));
        }
        Ok(held)
    }

    fn matches(&self, metadata: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.opened.metadata().is_ok_and(|held| (held.dev(), held.ino()) == (metadata.dev(), metadata.ino()))
    }

    fn matches_created(&self, raw: &Value) -> bool {
        raw.get("Mounts").and_then(Value::as_array).is_some_and(|mounts| mounts.iter().any(|mount| {
            mount.get("Type").and_then(Value::as_str) == Some("bind")
                && mount.get("Destination").and_then(Value::as_str) == Some(self.destination.as_str())
                && mount.get("Source").and_then(Value::as_str).and_then(|source| std::fs::metadata(source).ok()).is_some_and(|metadata| self.matches(&metadata))
        }))
    }

    fn matches_started(&self, pid: u32) -> bool {
        let root = std::path::PathBuf::from(format!("/proc/{pid}/root"));
        let full = root.join(self.destination.trim_start_matches('/'));
        super::beneath::directory_beneath(&root, &full)
            .or_else(|_| super::beneath::open_read_beneath(&root, &full))
            .and_then(|opened| opened.metadata()).is_ok_and(|metadata| self.matches(&metadata))
    }

    fn source(&self) -> std::path::PathBuf {
        use std::os::fd::AsRawFd;
        std::path::PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), self.opened.as_raw_fd()))
    }
}

fn host_side_of(
    host: &str,
    container: &str,
    cwd: &std::path::Path,
) -> Result<String, String> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match crate::tools::paths::normalize(host, cwd, home.as_deref()) {
        Ok(inside) => {
            if let Some(automation) = git_automation_in(&inside, cwd)? {
                return Err(format!(
                    "Orchestrate: refusing to mount `{host}` at `{container}`. It holds {}, Git's own folder, \
                     whose hooks and config the operator's git runs later on this machine, outside every \
                     sandbox, so a container that writes there writes a program for the host. Mount a folder \
                     of the project that holds no `.git`, or copy what the container needs into one first.",
                    automation.display()
                ));
            }
            if let Some(why) = crate::sandbox::protected::protected_place_in_a_project(&inside).or_else(|| crate::sandbox::protected::protected_inside(&inside)) {
                return Err(format!("Orchestrate: {why}"));
            }
            inside.to_str().map(str::to_string).ok_or_else(|| {
                format!(
                    "Orchestrate: `{}` is not valid UTF-8, so it cannot be passed on as the path that was checked. Rename it to UTF-8, or work on it yourself.",
                    inside.display()
                )
            })
        }
        Err(crate::tools::paths::PathError::Escape { resolved, .. }) => {
            Err(format!(
                "Orchestrate: refusing to mount `{host}` at `{container}`. It resolves to \
                 {resolved}, outside this project, and a container that mounts it reads and \
                 writes there with this account's full access - past the project confinement \
                 this tool declares and past the sandbox every other tool runs under. Mount a \
                 path inside the project, or copy what the container needs into the project \
                 first."
            ))
        }
        Err(other) => Err(format!(
            "Orchestrate: refusing to mount `{host}` at `{container}`: {other}"
        )),
    }
}

const MOST_FOLDERS_CHECKED_FOR_GIT: usize = 100_000;

fn git_automation_in(mounted: &std::path::Path, cwd: &std::path::Path) -> Result<Option<std::path::PathBuf>, String> {
    let project = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if let Some(above) = mounted.ancestors().take_while(|folder| folder.starts_with(&project)).find(|folder| folder.file_name().is_some_and(|name| name == ".git")) {
        return Ok(Some(above.to_path_buf()));
    }
    let unlisted = |folder: &std::path::Path, why: std::io::Error| format!("Orchestrate: refusing to mount `{}`: `{}` cannot be read to check it holds no `.git` ({why}). Make it readable, or mount a folder that does not hold it.", mounted.display(), folder.display());
    let (top, names) = match crate::storage::listing::HeldFolder::opened_and_listed(mounted) {
        Ok(listed) => listed,
        Err(why) if matches!(why.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return Ok(None),
        Err(why) => return Err(unlisted(mounted, why)),
    };
    let mut waiting: Vec<(std::rc::Rc<crate::storage::listing::HeldFolder>, std::ffi::OsString, std::path::PathBuf)> = Vec::new();
    let mut listed = Some((std::rc::Rc::new(top), mounted.to_path_buf(), names));
    let mut checked = 0usize;
    loop {
        let (folder, at, names) = match listed.take() {
            Some(held) => held,
            None => {
                let Some((parent, name, at)) = waiting.pop() else {
                    break;
                };
                let inside = parent.opened_inside(&name).map_err(|why| unlisted(&at, why))?;
                let names = inside.names_listed().map_err(|why| unlisted(&at, why))?;
                (std::rc::Rc::new(inside), at, names)
            }
        };
        checked += 1;
        if checked > MOST_FOLDERS_CHECKED_FOR_GIT {
            return Err(format!(
                "Orchestrate: refusing to mount `{}`: it holds more than {MOST_FOLDERS_CHECKED_FOR_GIT} folders, too many to check that none is Git's own `.git`. Mount a narrower folder of the project.",
                mounted.display()
            ));
        }
        for name in names {
            let name = name.map_err(|why| unlisted(&at, why))?;
            if name == ".git" {
                return Ok(Some(at.join(name)));
            }
            if folder.kind_of_entry(&name).map_err(|why| unlisted(&at.join(&name), why))?.is_dir() {
                waiting.push((std::rc::Rc::clone(&folder), name.clone(), at.join(&name)));
            }
        }
    }
    Ok(None)
}

fn map_arg(args: &Map<String, Value>, name: &str) -> Vec<(String, String)> {
    let Some(map) = args.get(name).and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .map(|(key, value)| {
            let text = match value {
                Value::String(s) => s.clone(),
                other => other.to_string().trim_matches('"').to_string(),
            };
            (key.clone(), text)
        })
        .collect()
}

fn borrow(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn tail(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_string()
}

pub const COMMAND_NOTE: &str = "For `run`: one program word the container starts, such as `nginx`; it is \
     not given a shell, so it takes no arguments and no spaces. For `exec`: a shell line run with \
     `sh -c` in a container this session started.";

fn one_program_word(command: &str) -> Result<(), String> {
    if !command.trim().chars().any(char::is_whitespace) {
        return Ok(());
    }
    Err(format!(
        "Orchestrate: `run` starts one program and gives it no shell, so `{command}` would be \
         looked for as a program with that whole name and the container would fail to start. \
         Give one program word, or start the container and send the line with `exec`, which \
         runs it in a shell. Nothing was started."
    ))
}

pub const ACTIONS: &[&str] = &["build", "run", "stop", "pause", "unpause", "inspect", "exec"];

fn required_fields(action: &str) -> Option<&'static [&'static str]> {
    match action {
        "build" | "run" => Some(&["image"]),
        "stop" | "pause" | "unpause" | "inspect" => Some(&["container_id"]),
        "exec" => Some(&["container_id", "command"]),
        _ => None,
    }
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return Err("Orchestrate: `action` is required".to_string());
    };
    let Some(needed) = required_fields(action) else {
        return Err(format!(
            "Orchestrate: `{action}` is not an action. Use build, run, stop, pause, unpause, inspect or exec. See the manual section \"Host measurements and actions\"."
        ));
    };
    let missing: Vec<&str> = needed
        .iter()
        .copied()
        .filter(|name| {
            args.get(*name)
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty())
        })
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "Orchestrate: action `{action}` requires {}.",
            missing.join(", ")
        ));
    }
    for name in needed.iter().copied().filter(|name| *name != "command") {
        if let Some(value) = args.get(name).and_then(Value::as_str) {
            reject_flag(name, value)?;
        }
    }
    if action == "run"
        && let Some(command) = args.get("command").and_then(Value::as_str)
    {
        one_program_word(command)?;
    }
    Ok(())
}

fn container_run_as_root(cwd: &std::path::Path) -> bool {
    crate::config::held::for_the_session(cwd).ok().and_then(|config| config.get("limits.container_run_as_root").and_then(|entry| entry.node.as_bool())).unwrap_or(false)
}

fn container_identity_arguments(runtime: &str, as_root: bool) -> Vec<String> {
    // SAFETY: geteuid and getegid read the calling account without borrowed memory.
    let (uid, gid) = if as_root { (0, 0) } else { unsafe { (libc::geteuid(), libc::getegid()) } };
    let mut argv = vec![format!("--user={uid}:{gid}")];
    if runtime == "podman" { argv.push("--userns=keep-id".into()); }
    argv
}

#[cfg(test)]
fn container_run_arguments(runtime: &str, memory: u64, cpus: u64, pids: u64, disk: u64) -> Vec<String> {
    container_run_arguments_with_volumes(runtime, memory, cpus, pids, disk, &[])
}

fn container_run_arguments_with_volumes(runtime: &str, memory: u64, cpus: u64, pids: u64, disk: u64, volumes: &[String]) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::from(["/tmp".to_string(), "/var/tmp".into(), "/run".into(), "/var/cache".into(), "/var/log".into()]);
    paths.extend(volumes.iter().filter(|path| path.as_str() != "/dev/shm").cloned());
    let slice = disk.saturating_mul(1024 * 1024) / (paths.len() as u64 + 1);
    let mut argv = vec!["run".into(), "-d".into(), "--network=none".into(), format!("--memory={memory}m"), format!("--cpus={cpus}"), format!("--pids-limit={pids}"), "--pull=never".into(), "--log-driver=none".into(), "--read-only".into(), "--cap-drop=ALL".into(), "--security-opt=no-new-privileges".into(), format!("--shm-size={slice}")];
    if runtime == "podman" { argv.push("--read-only-tmpfs=false".into()); }
    for path in paths {
        argv.push("--tmpfs".into());
        argv.push(format!("{path}:rw,nosuid,nodev,size={slice}"));
    }
    argv
}

fn container_cap_add(cwd: &std::path::Path) -> Vec<String> {
    crate::config::held::for_the_session(cwd).ok()
        .and_then(|config| config.get("limits.container_cap_add").cloned())
        .and_then(|entry| if let crate::config::value::Node::Array(items) = entry.node { Some(items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()) } else { None })
        .unwrap_or_default()
}

fn container_disk_mb(cwd: &std::path::Path) -> u64 {
    crate::config::held::for_the_session(cwd).ok()
        .and_then(|config| config.get("limits.container_disk_mb").and_then(|entry| entry.node.as_integer()))
        .unwrap_or(256).max(1) as u64
}

fn container_policy_limits(cwd: &std::path::Path) -> (u64, u64, u64) {
    let config = crate::config::held::for_the_session(cwd).ok();
    let value = |key: &str, fallback| config.as_ref().and_then(|config| config.get(key)).and_then(|entry| entry.node.as_integer()).and_then(|value| u64::try_from(value).ok()).filter(|value| *value > 0).unwrap_or(fallback);
    (value("limits.container_memory_mb", 512), value("limits.container_cpus", 1), value("limits.container_pids_limit", 100))
}

fn container_build_policy_description(cwd: &std::path::Path) -> String {
    let (memory, cpus, _) = container_policy_limits(cwd);
    let offline = if builds_offline(cwd) { " Because [network] egress_allowlist is set, the build runs offline: the runtime pulls no image and fetches no ADD URL, so every image the build names must already be in the local image store." } else { " The runtime itself fetches a missing FROM base image, any image named by COPY --from or RUN --mount from, and any ADD URL, from any host." };
    format!("Container build networking is disabled; the builder is asked for {memory} MiB and {cpus} CPU(s). The operator can raise limits.container_memory_mb and limits.container_cpus in configuration. The runtime's image storage is not covered by Resolute's run-time scratch bound; the operator must provision and monitor the selected runtime's image store.{offline}")
}

pub fn container_policy_description(cwd: &std::path::Path) -> String {
    let (memory, cpus, pids) = container_policy_limits(cwd);
    let disk = container_disk_mb(cwd);
    let slice = disk.saturating_mul(1024 * 1024) / 6;
    let capabilities = container_cap_add(cwd);
    let added = if capabilities.is_empty() { "none".to_string() } else { capabilities.join(", ") };
    let identity = if container_run_as_root(cwd) { "The operator selected container root with limits.container_run_as_root; rootful Docker can create root-owned project files requiring the operator's own shell to repair." } else { "The process uses the operator UID:GID, with Podman userns keep-id; an image requiring container root needs the operator-only limits.container_run_as_root setting." };
    format!("Container network is disabled; limits are {memory} MiB, {cpus} CPU(s), {pids} processes and {disk} MiB of scratch across /tmp, /var/tmp, /run, /var/cache, /var/log and /dev/shm ({slice} bytes each before adding distinct image VOLUME paths). The root filesystem is read-only; project volumes are writable and are the project's own disk, outside the container scratch bound, and are watched every 50 ms against limits.free_disk_reserve_mb. The watcher is installed after create and before start. A reserve breach requests runtime kill; run is refused below the byte or inode reserve. Image-declared VOLUME paths receive size-bounded tmpfs mounts, dividing the same limits.container_disk_mb across their distinct paths, the standard scratch paths and /dev/shm; no anonymous disk volume is used. A VOLUME tmpfs is held in the container's memory, counts against limits.container_memory_mb, and is emptied when the container stops; keep data that must persist on a project volume. Runtime log files are disabled. All Linux capabilities are dropped before operator-selected additions ({added}); no-new-privileges is set. An image that switches user at start needs its required capabilities in limits.container_cap_add; {identity} The operator can raise limits.container_memory_mb, limits.container_cpus, limits.container_pids_limit and limits.container_disk_mb in configuration. Podman is preferred, with Docker as fallback. Only images in the selected runtime's local store are run; no image is pulled implicitly.")
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn completed(stdout: &str, stderr: &str, code: i32) -> run::Completed {
        run::Completed { stdout: stdout.as_bytes().to_vec(), stderr: stderr.as_bytes().to_vec(), exit_code: Some(code), signal: None, timed_out: false, turn_ran_out: false, breach: None, throttled_us: 0 }
    }

    pub(crate) fn a_project_with(configuration: Option<&str>, tag: &str) -> (std::path::PathBuf, Option<crate::config::held::HeldForTheSession>) {
        let root = crate::storage::scratch::root().join(format!("offline-build-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let project = root.join("proj");
        for folder in [project.join(".resolute"), root.join("home"), root.join("system")] { std::fs::create_dir_all(folder).unwrap(); }
        let Some(configuration) = configuration else { return (project, None) };
        if configuration.parse::<toml_edit::DocumentMut>().is_err() {
            std::fs::write(project.join(".resolute/config.toml"), configuration).unwrap();
            return (project, None);
        }
        std::fs::write(root.join("home/config.toml"), configuration).unwrap();
        let paths = crate::config::load::Paths { system_dir: root.join("system"), user_dir: root.join("home"), project_dir: project.join(".resolute") };
        let loaded = crate::config::load(&paths).unwrap();
        let held = crate::config::held::hold_for_this_session(&project, loaded);
        (project, Some(held))
    }

    type Built = (Result<Produced, String>, Vec<Vec<String>>, Vec<(String, Option<String>)>);

    fn built(runtime: &str, project: &std::path::Path, image: &str, fails: bool) -> Built {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let recorded = seen.clone();
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |args| {
            recorded.borrow_mut().push(args.iter().map(|arg| arg.to_string()).collect());
            match args[0] {
                "image" => completed("", "Error: no such image", 1),
                "build" if fails => completed("", "Error: creating build container: image not known", 125),
                "build" => completed("sha256:feed", "", 0),
                other => panic!("unexpected runtime action {other}"),
            }
        })));
        MOCK_ENVIRONMENT.with(|environment| environment.borrow_mut().clear());
        let done = build(runtime, &args(&[("image", json!(image))]), project, None);
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
        let environment = MOCK_ENVIRONMENT.with(|environment| environment.borrow().clone());
        let calls = seen.borrow().clone();
        (done, calls, environment)
    }

    #[test]
    fn a_build_under_an_egress_allowlist_runs_offline_and_docker_builds_are_refused() {
        let mut wrong = Vec::new();
        for (label, configuration, offline) in [
            ("no allowlist", None, false),
            ("an empty allowlist", Some("[network]\negress_allowlist = []\n"), true),
            ("a listed host", Some("[network]\negress_allowlist = [\"api.example.com:443\"]\n"), true),
            ("an unreadable configuration", Some("[network\nthis is not TOML\n"), true),
        ] {
            let (project, _held) = a_project_with(configuration, &label.replace(' ', "-"));
            if builds_offline(&project) != offline { wrong.push(format!("{label}: builds_offline is {}", !offline)); }
            for fails in [false, true] {
                let (done, calls, environment) = built("podman", &project, &format!("offline-{}-{fails}", label.replace(' ', "-")), fails);
                let build = calls.iter().find(|call| call[0] == "build").cloned().unwrap_or_default();
                if build.contains(&"--pull=never".to_string()) != offline { wrong.push(format!("{label}: the build was asked {build:?}")); }
                let dead = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "ALL_PROXY", "all_proxy"].iter().all(|name| environment.contains(&(name.to_string(), Some(A_DEAD_PROXY.to_string()))));
                let unset = ["NO_PROXY", "no_proxy"].iter().all(|name| environment.contains(&(name.to_string(), None)));
                if (dead && unset) != offline || !offline && !environment.is_empty() { wrong.push(format!("{label}: the runtime was given {environment:?}")); }
                let told = done.as_ref().map(|produced| format!("{} {}", produced.result.get("stderr").cloned().unwrap_or_default(), produced.result.get("policy").cloned().unwrap_or_default())).unwrap_or_else(|why| why.clone());
                if fails && told.contains(AN_OFFLINE_BUILD_FETCHES_NOTHING) != offline { wrong.push(format!("{label}: a failed build said {told}")); }
                if told.contains("runs offline") != offline { wrong.push(format!("{label}: the build policy said {told}")); }
            }
            let (done, calls, _) = built("docker", &project, &format!("docker-{}", label.replace(' ', "-")), false);
            let refused = done.as_ref().err().is_some_and(|why| why == DOCKER_BUILDS_ARE_NOT_OFFLINE);
            if refused != offline || offline && !calls.is_empty() { wrong.push(format!("{label}: a Docker build gave {:?} after {calls:?}", done.map(|produced| produced.result))); }
            std::fs::remove_dir_all(project.parent().unwrap()).unwrap();
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn an_offline_build_environment_survives_an_operator_proxy_exception() {
        let (program, wrapped) = run_with_its_environment("sh", &["-c", "printf '%s|%s|%s|%s' \"$HTTPS_PROXY\" \"${no_proxy-unset}\" \"${NO_PROXY-unset}\" \"$ALL_PROXY\""], OFFLINE_BUILD_ENVIRONMENT);
        let done = std::process::Command::new(program).args(&wrapped).env("no_proxy", "*").env("NO_PROXY", "*").env("HTTPS_PROXY", "http://proxy.example:3128").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stdout), format!("{A_DEAD_PROXY}|unset|unset|{A_DEAD_PROXY}"), "a passed-through proxy exception or proxy reached the runtime of an offline build");
        let (program, unchanged) = run_with_its_environment("podman", &["build", "."], &[]);
        assert_eq!((program, unchanged), ("podman", vec!["build".to_string(), ".".to_string()]), "the control failed: a build with no allowlist is wrapped");
    }

    #[test]
    fn a_real_offline_build_pulls_no_missing_base_image() {
        if !on_path("podman") {
            crate::enforcement::stood_down("a real offline Podman build", Some("podman is not on PATH; the operator installs rootless Podman"), "cargo test --lib -- tools::orchestrate::tests::a_real_offline_build_pulls_no_missing_base_image");
            return;
        }
        let (project, _held) = a_project_with(Some("[network]\negress_allowlist = [\"api.example.com:443\"]\n"), "real");
        std::fs::write(project.join("Containerfile"), "FROM docker.io/library/busybox:1.31.0\nRUN true\n").unwrap();
        let absent = std::process::Command::new("podman").args(["image", "exists", "docker.io/library/busybox:1.31.0"]).status().is_ok_and(|status| !status.success());
        let done = build("podman", &args(&[("image", json!(format!("resolute-offline-probe-{}", std::process::id())))]), &project, None);
        let pulled = std::process::Command::new("podman").args(["image", "exists", "docker.io/library/busybox:1.31.0"]).status().is_ok_and(|status| status.success());
        std::fs::remove_dir_all(project.parent().unwrap()).unwrap();
        assert!(absent, "the control failed: the base image was already in the store, so this row cannot see a pull");
        assert!(!pulled, "an offline build pulled its missing base image: {:?}", done.map(|produced| produced.result));
        assert!(done.as_ref().is_ok_and(|produced| produced.result["success"] == false && produced.result["stderr"].as_str().is_some_and(|said| said.contains(AN_OFFLINE_BUILD_FETCHES_NOTHING))), "{:?}", done.map(|produced| produced.result));
    }

    #[test]
    fn a_trusted_container_stop_runs_while_the_foreground_pool_is_full() {
        use crate::tools::exec;
        for action in ["stop", "pause", "run", "build"] {
            let root = crate::storage::scratch::root().join(format!("reserved-control-{}-{action}-{:?}", std::process::id(), std::thread::current().id()));
            std::fs::create_dir_all(&root).unwrap();
            let layout = crate::storage::Layout::at(&root);
            let egress = crate::security::egress::Allowlist::default();
            let reached = std::rc::Rc::new(std::cell::Cell::new(false));
            let observed = reached.clone();
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |args| {
                match args[0] {
                    "inspect" => completed(r#"[{"State":{"Status":"exited","ExitCode":0},"Config":{"Labels":{"resolute.session":"s_owner"}}}]"#, "", 0),
                    "stop" | "pause" => { observed.set(true); completed("owned", "", 0) }
                    "logs" => completed("finished", "", 0),
                    other => panic!("unexpected runtime action {other}"),
                }
            })));
            let trusted = crate::mcp::ExternalCall {
                call_id:"canary_control".into(), client:"canary rule".into(),
                client_name:json!({"canary_id":"c_control", "rule":"runtime_over"}).to_string(),
                tool:"Orchestrate".into(), args:Map::new(),
            };
            let context = exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false,
                canary_control:exec::CanaryControl::from_call(&trusted), layout:&layout,
                project_path:root.to_str().unwrap(), session_id:"s_owner", call_id:"control",
                policy:Default::default(), agent:None, seq:0, project:None, reporting_enabled:false,
                queue_limits:Default::default(), egress:&egress, sandbox:false, granted_paths:Vec::new(), message_approval:None,
            };
            let started = std::time::Instant::now();
            let _deadline = crate::sandbox::kill::hold_to_the_turn_scoped(Some(started + std::time::Duration::from_secs(2)));
            let ran = exec::with_full_tool_pool(|| exec::run_on_ticket(
                exec::tickets_for(1).pop().unwrap(), "Orchestrate", &json!({"action":action,"container_id":"owned","image":"local-image"}), &root, Some(&context), Default::default(),
            ));
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
            let protective = matches!(action, "stop" | "pause");
            assert_eq!(reached.get(), protective, "{action}: {:?}", ran.error);
            assert_eq!(ran.success, protective, "{action}: {:?}", ran.error);
            if protective { assert!(started.elapsed() < std::time::Duration::from_secs(1)); }
            eprintln!("full foreground pool: {action} invoked={} elapsed={:?}", reached.get(), started.elapsed());
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn short_container_runs_return_final_status_bounded_logs_and_exit_code() {
        for runtime in ["docker", "podman"] {
            let mut inspection = 0;
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |args| {
                match args[0] {
                    "image" => {
                        assert_eq!(args, ["image", "inspect", "--", "local-image"]);
                        completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0)
                    }
                    "create" => {
                        for flag in ["--read-only", "--network=none", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--log-driver=none"] {
                            assert!(args.contains(&flag), "{args:?}");
                        }
                        assert!(!args.contains(&"-d"));
                        assert_eq!(args.last(), Some(&"local-image"));
                        completed("abc123", "", 0)
                    },
                    "start" => {
                        assert_eq!(args, ["start", "--", "abc123"]);
                        completed("abc123", "", 0)
                    }
                    "inspect" => {
                        inspection += 1;
                        completed(if inspection == 1 { r#"[{"State":{"Status":"running","Running":true,"ExitCode":0}}]"# } else { r#"[{"State":{"Status":"exited","Running":false,"ExitCode":7}}]"# }, "", 0)
                    }
                    "logs" => {
                        assert_eq!(args, ["logs", "--tail", "200", "--", "abc123"]);
                        completed(&format!("{}\nfinished", "é".repeat(100_000)), "diagnostic", 0)
                    }
                    other => panic!("unexpected runtime action {other}"),
                }
            })));
            let ran = start(runtime, &args(&[("image", json!("local-image"))]), std::path::Path::new("."), None).unwrap();
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
            assert_eq!(ran.result["status"], "exited");
            assert_eq!(ran.result["exit_code"], 7);
            assert_eq!(ran.result["runtime"], runtime);
            let logs = ran.result["logs"].as_str().unwrap();
            assert!(logs.contains("finished") && logs.contains("diagnostic"));
            assert!(logs.len() <= CONTAINER_LOG_BYTES);
        }
    }

    #[test]
    fn a_running_container_is_bounded_and_does_not_report_an_exit_code() {
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(|args| match args[0] {
            "image" => {
                assert_eq!(args, ["image", "inspect", "--", "local-image"]);
                completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0)
            }
            "create" => {
                for flag in ["--read-only", "--network=none", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--log-driver=none"] {
                    assert!(args.contains(&flag), "{args:?}");
                }
                assert!(!args.contains(&"-d"));
                assert_eq!(args.last(), Some(&"local-image"));
                completed("abc123", "", 0)
            },
            "start" => {
                assert_eq!(args, ["start", "--", "abc123"]);
                completed("abc123", "", 0)
            }
            "inspect" => completed(r#"[{"State":{"Status":"running","ExitCode":0}}]"#, "", 0),
            "logs" => completed("still working", "", 0),
            _ => panic!("unexpected runtime command"),
        })));
        let before = std::time::Instant::now();
        let ran = start("docker", &args(&[("image", json!("local-image"))]), std::path::Path::new("."), None).unwrap();
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
        assert!(before.elapsed() >= SHORT_CONTAINER_WAIT && before.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(ran.result["status"], "running");
        assert_eq!(ran.result["exit_code"], Value::Null);
        assert_eq!(ran.result["logs"], "still working");
    }

    #[test]
    fn stop_and_inspect_return_logs_and_the_containers_exit_code() {
        for stopping in [false, true] {
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(|args| match args[0] {
                "inspect" => completed(r#"[{"State":{"Status":"exited","ExitCode":0},"Config":{"Labels":{"resolute.session":"s_owner"}}}]"#, "", 0),
                "stop" => completed("abc123", "", 0),
                "logs" => completed("finished", "", 0),
                _ => panic!("unexpected runtime command"),
            })));
            let sent = args(&[("container_id", json!("abc123"))]);
            let ran = if stopping { stop("podman", &sent, std::path::Path::new("."), Some("s_owner")) } else { inspect("podman", &sent, std::path::Path::new("."), Some("s_owner")) }.unwrap();
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
            assert_eq!(ran.result["exit_code"], 0);
            assert_eq!(ran.result["status"], "exited");
            assert_eq!(ran.result["logs"], "finished");
        }
    }

    #[test]
    fn image_metadata_without_volume_declarations_keeps_the_root_read_only() {
        for metadata in [json!({"Config":{}}), json!({"Config":{"Volumes":null}})] {
            let paths = image_volume_paths(&metadata).unwrap();
            assert!(paths.is_empty());
            let arguments = container_run_arguments_with_volumes("podman", 256, 1, 64, 128, &paths);
            assert!(arguments.iter().any(|argument| argument == "--read-only"), "{arguments:?}");
        }
        for metadata in [json!({}), json!({"Config":null}), json!({"Config":{"Volumes":[]}})] {
            assert!(image_volume_paths(&metadata).is_err(), "{metadata}");
        }
        assert_eq!(image_volume_paths(&json!({"Config":{"Volumes":{"/data":{}}}})).unwrap(), vec!["/data"]);
    }

    #[test]
    fn a_missing_image_names_the_runtime_and_the_operators_pull_command() {
        for runtime in ["docker", "podman"] {
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(|_| completed("", "No such image", 1))));
            let why = start(runtime, &args(&[("image", json!("local-image"))]), std::path::Path::new("."), None).unwrap_err();
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
            assert!(why.contains(&format!("{runtime} pull local-image")) && why.contains("operator") && why.contains("own shell"), "{why}");
        }
    }

    #[test]
    fn does_the_resume_guard_refuse_unwatched_storage() {
        assert!(resumed_storage_guard(&json!({"HostConfig":{"ReadonlyRootfs":true},"Mounts":[]})).is_ok());
        assert!(resumed_storage_guard(&json!({"HostConfig":{"ReadonlyRootfs":true},"Mounts":[{"Type":"bind","RW":true}]})).is_err());
        assert!(resumed_storage_guard(&json!({"HostConfig":{"ReadonlyRootfs":false},"Mounts":[]})).is_err());
        assert!(resumed_storage_guard(&json!({})).is_err());
    }

    #[test]
    fn does_the_container_identity_guard_keep_project_files_operator_owned() {
        // SAFETY: geteuid and getegid read the calling account without borrowed memory.
        let identity = unsafe { format!("--user={}:{}", libc::geteuid(), libc::getegid()) };
        assert!(container_identity_arguments("docker", false).contains(&identity));
        let podman = container_identity_arguments("podman", false);
        assert!(podman.contains(&"--userns=keep-id".to_string()) && podman.contains(&identity));
        assert!(container_identity_arguments("docker", true).contains(&"--user=0:0".to_string()));
    }

    #[test]
    fn does_the_container_guard_bound_declared_volume_storage() {
        let paths = image_volume_paths(&json!({"Config":{"Volumes":{"/data":{},"/cache":{}}}})).unwrap();
        let argv = container_run_arguments_with_volumes("docker", 128, 1, 24, 60, &paths);
        let tmpfs = argv.windows(2).filter(|pair| pair[0] == "--tmpfs").map(|pair| pair[1].as_str()).collect::<Vec<_>>();
        for path in ["/data", "/cache"] { assert!(tmpfs.iter().any(|arg| *arg == format!("{path}:rw,nosuid,nodev,size=7864320"))); }
        assert!(argv.contains(&"--shm-size=7864320".into()));
        assert_eq!(tmpfs.len(), 7);
        let total = tmpfs.iter().map(|argument| argument.rsplit("size=").next().unwrap().parse::<u64>().unwrap()).sum::<u64>() + 7864320;
        assert_eq!(total, 60*1024*1024);
        let duplicate = image_volume_paths(&json!({"Config":{"Volumes":{"/tmp":{},"/dev/shm":{}}}})).unwrap();
        assert_eq!(container_run_arguments_with_volumes("docker",128,1,24,60,&duplicate), container_run_arguments("docker",128,1,24,60));
        assert!(image_volume_paths(&json!({"Config":{"Volumes":null}})).unwrap().is_empty());
        assert!(image_volume_paths(&json!({"Config":{"Volumes":{"/data:size=999":{}}}})).is_err());
        let policy = container_policy_description(std::path::Path::new("."));
        for phrase in ["container's memory", "limits.container_memory_mb", "emptied when the container stops", "data that must persist on a project volume"] {
            assert!(policy.contains(phrase), "{phrase}: {policy}");
        }
    }

    #[test]
    fn does_the_container_guard_refuse_project_writes_below_reserve() {
        let project = a_project("container-reserve");
        let _held = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=9223372036854775807\n"));
        let why = start("docker", json!({"image":"local-image","volumes":{".":"/work"}}).as_object().unwrap(), &project, Some("session-test")).unwrap_err();
        assert!(why.contains("free_disk_reserve_mb"), "{why}");
    }

    #[test]
    fn does_the_policy_guard_distinguish_build_from_run() {
        let project = a_project("container-policy");
        let build = container_build_policy_description(&project);
        let run = container_policy_description(&project);
        assert!(build.contains("image storage is not covered") && !build.contains("capabilities are dropped"), "{build}");
        for phrase in ["read-only", "container_disk_mb", "no-new-privileges", "container root"] { assert!(run.contains(phrase), "{run}"); }
    }

    #[test]
    fn does_the_container_guard_bound_disk_and_drop_privileges() {
        for runtime in ["podman", "docker"] {
            let argv = container_run_arguments(runtime, 128, 2, 24, 60);
            for flag in ["--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--network=none", "--pull=never", "--memory=128m", "--cpus=2", "--pids-limit=24", "--log-driver=none"] {
                assert!(argv.iter().any(|arg| arg == flag), "{runtime}: missing {flag}: {argv:?}");
            }
            let tmpfs = argv.windows(2).filter(|pair| pair[0] == "--tmpfs").map(|pair| pair[1].as_str()).collect::<Vec<_>>();
            for path in ["/tmp", "/var/tmp", "/run", "/var/cache", "/var/log"] {
                assert!(tmpfs.iter().any(|arg| arg.starts_with(&format!("{path}:")) && arg.contains("size=10485760")), "{runtime}: {tmpfs:?}");
            }
            assert!(argv.iter().any(|arg| arg == "--shm-size=10485760"));
            assert_eq!(argv.iter().any(|arg| arg == "--read-only-tmpfs=false"), runtime == "podman");
        }
    }

    fn volume_fixture_has_space(row: &str) -> bool {
        let free = crate::sandbox::disk::free_bytes_near(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/orchestrate-fixtures")).unwrap();
        if free < (10 * 1024 + 512) * 1024 * 1024u64 {
            crate::enforcement::stood_down(row, Some("the fixture filesystem needs at least 10.5 GiB free; the operator must free space before measuring"), "cargo test --lib tools::orchestrate:: -- --skip against_a_real_runtime --nocapture on a filesystem with at least 10.5 GiB free");
            return false;
        }
        true
    }

    #[test]
    fn a_container_volume_cannot_include_protected_project_data() {
        if !volume_fixture_has_space("a_container_volume_cannot_include_protected_project_data") { return; }
        for host in [".gnupg", "data/.gnupg", "data", "."] {
            let project = a_project("protected-volume");
            std::fs::create_dir_all(project.join(".gnupg")).unwrap();
            std::fs::create_dir_all(project.join("data/.gnupg")).unwrap();
            std::fs::create_dir_all(project.join("ordinary")).unwrap();
            std::fs::write(project.join(".gnupg/private"), "guarded-value").unwrap();
            std::fs::write(project.join("data/.gnupg/private"), "guarded-value").unwrap();
            for (source, expected) in [("ordinary", true), (host, false)] {
                let created = std::rc::Rc::new(std::cell::Cell::new(false));
                let observed = created.clone();
                MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
                    "image" => completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0),
                    "create" => { observed.set(true); completed("", "fixture stops before creating a container", 1) },
                    other => panic!("unexpected fixture action {other}"),
                })));
                let result = start("podman", json!({"image":"local-image","volumes":{source:"/work"}}).as_object().unwrap(), &project, None);
                MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
                assert_eq!(created.get(), expected, "a protected volume reached container create: {source}: {result:?}");
                let why = result.unwrap_err();
                if !expected { assert!(why.contains("protected") && why.contains("operator"), "{why}"); }
            }
        }
    }

    #[test]
    fn a_container_volume_uses_the_opened_source_after_a_path_swap() {
        if !volume_fixture_has_space("a_container_volume_uses_the_opened_source_after_a_path_swap") { return; }
        for runtime in ["podman", "docker"] {
            for file in [false, true] {
                for swapped in [false, true] {
                    let project = a_project("swapped-volume");
                    let outside = Project(project.with_extension("outside"));
                    let _ = std::fs::remove_dir_all(&outside.0);
                    std::fs::create_dir_all(&outside.0).unwrap();
                    std::fs::write(project.join("data/payload"), "ordinary-control").unwrap();
                    std::fs::write(outside.join("payload"), "outside-control").unwrap();
                    let host = if file { "data/payload" } else { "data" };
                    let root = project.0.clone();
                    let outside_path = outside.0.clone();
                    let source = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
                    let mounted = source.clone();
                    let started = std::rc::Rc::new(std::cell::Cell::new(false));
                    let observed = started.clone();
                    MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
                        "image" => completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0),
                        "create" => {
                            let mount = arguments.windows(2).find(|pair| pair[0] == "-v").unwrap()[1];
                            *mounted.borrow_mut() = mount.strip_suffix(":/work").unwrap().into();
                            if swapped {
                                std::fs::rename(root.join(host), root.join("kept-source")).unwrap();
                                std::os::unix::fs::symlink(if file { outside_path.join("payload") } else { outside_path.clone() }, root.join(host)).unwrap();
                            }
                            completed("fixture-container", "", 0)
                        },
                        "inspect" => completed(&json!([{"Mounts":[{"Type":"bind","Source":mounted.borrow().as_str(),"Destination":"/work"}],"State":{"Pid":0}}]).to_string(), "", 0),
                        "start" => { observed.set(true); completed("", "fixture stops at the start boundary", 1) },
                        "kill" | "rm" => completed("", "", 0),
                        other => panic!("unexpected fixture action {other}"),
                    })));
                    let result = start(runtime, json!({"image":"local-image","volumes":{host:"/work"}}).as_object().unwrap(), &project, None);
                    MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
                    assert!(result.is_err());
                    assert_eq!(started.get(), !swapped, "a substituted volume reached start or the ordinary control did not: runtime={runtime}, file={file}, swapped={swapped}, result={result:?}");
                    if swapped { assert!(result.unwrap_err().contains("volume identity changed")); }
                }
            }
        }
    }

    #[test]
    fn a_started_volume_is_compared_with_the_held_source() {
        if !volume_fixture_has_space("started volume identity comparison") { return; }
        for file in [false, true] {
            for swapped in [false, true] {
                let project = a_project("started-volume-identity");
                let process = FixtureProcess(std::process::Command::new("sleep").arg("30").spawn().unwrap());
                let pid = process.0.id();
                let _view = a_verified_process_view(pid);
                std::fs::write(project.join("data/payload"), "held-source").unwrap();
                let host = if file { "data/payload" } else { "data" };
                let destination = project.join(host);
                let root = project.0.clone();
                let mounted = destination.clone();
                let removed = std::rc::Rc::new(std::cell::Cell::new(false));
                let observed = removed.clone();
                let _reset = ClearVolumeRuntime;
                MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
                    "image" => completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0),
                    "create" => completed(&"a".repeat(64), "", 0),
                    "start" => {
                        if swapped {
                            std::fs::rename(root.join(host), root.join("held-source")).unwrap();
                            if file { std::fs::write(root.join(host), "replacement-source").unwrap(); }
                            else {
                                std::fs::create_dir(root.join(host)).unwrap();
                                std::fs::write(root.join(host).join("payload"), "replacement-source").unwrap();
                            }
                        }
                        completed(&"a".repeat(64), "", 0)
                    },
                    "inspect" => completed(&json!([{"Id":"a".repeat(64),"Mounts":[{"Type":"bind","Source":mounted,"Destination":mounted}],"State":{"Pid":pid,"Status":"exited","Running":false,"ExitCode":0}}]).to_string(), "", 0),
                    "logs" => completed("finished", "", 0),
                    "kill" => completed("", "", 0),
                    "rm" => { observed.set(true); completed("", "", 0) },
                    other => panic!("unexpected fixture action {other}"),
                })));
                let result = start("docker", json!({"image":"local-image","volumes":{host:destination}}).as_object().unwrap(), &project, None);
                drop(process);
                assert_eq!(result.is_ok(), !swapped, "file={file}, swapped={swapped}: {result:?}");
                assert_eq!(removed.get(), swapped, "a substituted started volume was not removed");
            }
        }
    }

    struct FixtureProcess(std::process::Child);

    impl Drop for FixtureProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn an_inspected_pid_in_the_host_tree_does_not_attribute_a_container() {
        if !volume_fixture_has_space("container PID attribution rows") { return; }
        let project = a_project("unattributed-volume");
        let process = FixtureProcess(std::process::Command::new("sleep").arg("30").spawn().unwrap());
        let pid = process.0.id();
        let destination = project.join("data");
        let mounted = destination.clone();
        let removed = std::rc::Rc::new(std::cell::Cell::new(false));
        let observed = removed.clone();
        let _reset = ClearVolumeRuntime;
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
            "image" => completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0),
            "create" | "start" => completed(&"a".repeat(64), "", 0),
            "inspect" => completed(&json!([{"Id":"a".repeat(64),"Mounts":[{"Type":"bind","Source":mounted,"Destination":mounted}],"State":{"Pid":pid,"Status":"exited","Running":false,"ExitCode":0}}]).to_string(), "", 0),
            "kill" => completed("", "", 0),
            "rm" => { observed.set(true); completed("", "", 0) },
            "logs" => completed("finished", "", 0),
            other => panic!("unexpected fixture action {other}"),
        })));
        let result = start("docker", json!({"image":"local-image","volumes":{"data":destination}}).as_object().unwrap(), &project, None);
        drop(process);
        assert!(result.is_err() && removed.get(), "an unrelated host process was accepted as the container: {result:?}");
    }

    struct ProcessView(Option<(u32, String)>);

    impl Drop for ProcessView {
        fn drop(&mut self) { PROCESS_VIEW.with(|held| held.replace(self.0.take())); }
    }

    fn a_verified_process_view(pid: u32) -> ProcessView {
        let previous = PROCESS_VIEW.with(|held| held.replace(Some((pid, format!("0::/user.slice/libpod-{}.scope", "a".repeat(64))))));
        ProcessView(previous)
    }

    #[test]
    fn container_group_membership_requires_the_complete_container_identity() {
        assert!(direct_container_init("NSpid: 23 1", "NSpid: 17"));
        assert!(!direct_container_init("NSpid: 23", "NSpid: 17"));
        assert!(!direct_container_init("NSpid: 23 9 1", "NSpid: 17"));
        assert!(!direct_container_init("NSpid: 23 2", "NSpid: 17"));
        let id = "a".repeat(64);
        for group in [format!("0::/system.slice/docker-{id}.scope"), format!("0::/user.slice/libpod-{id}.scope"), format!("2:cpu:/docker/{id}")] {
            assert!(container_group_names(&group, &id));
        }
        for group in ["0::/user.slice".to_string(), format!("0::/docker-{id}.scope-other"), format!("0::/docker-{}.scope", "b".repeat(64))] {
            assert!(!container_group_names(&group, &id));
        }
        assert!(!container_group_names(&format!("0::/docker-{id}.scope"), &id[..12]));
    }

    #[test]
    fn a_container_volume_stays_open_until_its_watcher_finishes() {
        if !volume_fixture_has_space("a_container_volume_stays_open_until_its_watcher_finishes") { return; }
        use std::os::unix::fs::MetadataExt;
        let project = a_project("volume-lifetime");
        std::fs::write(project.join("data/payload"), "ordinary-control").unwrap();
        let process = FixtureProcess(std::process::Command::new("sleep").arg("30").spawn().unwrap());
        let pid = process.0.id();
        let _view = a_verified_process_view(pid);
        let destination = project.join("data");
        let mounted = destination.clone();
        let source = std::rc::Rc::new(std::cell::RefCell::new(None));
        let observed = source.clone();
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
            "image" => completed(r#"[{"Config":{"Volumes":null}}]"#, "", 0),
            "create" => {
                let mount = arguments.windows(2).find(|pair| pair[0] == "-v").unwrap()[1];
                let canonical = mount.rsplit_once(':').unwrap().0;
                let expected = std::fs::metadata(canonical).unwrap();
                *observed.borrow_mut() = std::fs::read_dir(format!("/proc/{}/fd", std::process::id())).unwrap().filter_map(Result::ok).map(|entry| entry.path()).find(|path| std::fs::metadata(path).is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == (expected.dev(), expected.ino())));
                completed(&"a".repeat(64), "", 0)
            },
            "start" => completed(&"a".repeat(64), "", 0),
            "inspect" => completed(&json!([{"Mounts":[{"Type":"bind","Source":mounted,"Destination":mounted}],"State":{"Pid":pid,"Status":"exited","Running":false,"ExitCode":0}}]).to_string(), "", 0),
            "logs" => completed("finished", "", 0),
            other => panic!("unexpected fixture action {other}"),
        })));
        let result = start("podman", json!({"image":"local-image","volumes":{"data":destination}}).as_object().unwrap(), &project, None);
        MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
        assert!(result.is_ok(), "the ordinary volume did not launch: {result:?}");
        let source = source.borrow_mut().take().unwrap();
        let readable = std::fs::read_to_string(source.join("payload"));
        let metadata = std::fs::metadata(&source).unwrap();
        let identity = (metadata.dev(), metadata.ino());
        drop(process);
        assert_eq!(readable.unwrap(), "ordinary-control", "the runtime source was closed while its watcher was alive");
        assert!(source.starts_with(format!("/proc/{}/fd", std::process::id())), "the runtime source is not an owned descriptor: {source:?}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::fs::metadata(&source).is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == identity) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!std::fs::metadata(&source).is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == identity), "the volume descriptor outlived its container watcher");
    }

    #[test]
    fn the_hosts_tmp_is_not_mounted_as_if_it_were_the_sandboxs_scratch() {
        let project = a_project("hosttmp");
        let refused = host_side_of("/tmp", "/h", &project.0);
        assert!(
            refused.is_err(),
            "a container was given the host's /tmp, which the tool sandbox's private scratch is not: {refused:?}"
        );
        let inside = host_side_of("data", "/data", &project.0);
        assert!(inside.is_ok(), "the control: a folder inside the project was refused: {inside:?}");
    }

    #[test]
    fn a_volume_that_is_holds_or_sits_in_git_automation_is_refused() {
        let project = a_project("git-automation-volume");
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(project.join("vendor/lib")).unwrap();
        std::fs::write(project.join("vendor/lib/.git"), "gitdir: ../../.git/modules/lib\n").unwrap();
        std::fs::create_dir_all(project.join("src")).unwrap();
        for host in [".", ".git", ".git/hooks", "vendor"] {
            let refused = host_side_of(host, "/w", &project);
            assert!(refused.as_ref().is_err_and(|why| why.contains(".git") && why.contains("Mount a folder")), "a volume `{host}` mounts Git's own folder read-write into a container, whose writes the operator's git later runs on the host: {refused:?}");
        }
        for host in ["src", "data"] {
            let inside = host_side_of(host, "/w", &project);
            assert!(inside.is_ok(), "the control: a project folder that holds no `.git` was refused: {inside:?}");
        }
    }

    #[test]
    fn a_tag_one_build_holds_is_refused_to_a_second_until_the_first_ends() {
        let first = BuildingTag::claim("same-tag-for-two-builds:latest").expect("the control: the first build could not claim a free tag");
        assert!(BuildingTag::claim("same-tag-for-two-builds:latest").is_none(), "a second build claimed a tag the first was building");
        drop(first);
        assert!(BuildingTag::claim("same-tag-for-two-builds:latest").is_some(), "a tag stayed claimed after its build ended");
    }

    fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    struct Project(std::path::PathBuf);

    impl std::ops::Deref for Project {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn a_project(tag: &str) -> Project {
        let under = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join("orchestrate-fixtures");
        let dir = under.join(format!("resolute-orchestrate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).expect("a project tree");
        let dir = dir.canonicalize().expect("a canonical project root");
        assert!(
            !crate::sandbox::policy::declared_as_scratch(&dir),
            "the fixture project sits inside the scratch the sandbox declares writable, \
             so climbing out of it lands somewhere a volume is allowed to reach and the \
             refusals below would prove nothing"
        );
        Project(dir)
    }

    #[test]
    fn a_volume_inside_the_project_is_mounted_and_one_outside_is_refused() {
        let project = a_project("volumes");

        let inside = host_side_of("data", "/work", &project)
            .expect("the control failed: a directory inside the project was refused");
        assert!(
            inside.starts_with(project.to_str().expect("a printable root")),
            "an accepted volume was handed to the runtime as something other than the \
             path inside the project it resolved to: {inside}"
        );

        let refused = host_side_of("/etc", "/host-etc", &project)
            .expect_err("an absolute path outside the project was mounted");
        assert!(refused.contains("/etc"), "{refused}");
        assert!(refused.contains("outside this project"), "{refused}");
        assert!(
            refused.contains("Mount a path inside the project"),
            "a refusal must say what would be accepted: {refused}"
        );

        let climbed = host_side_of("../..", "/host", &project)
            .expect_err("a relative path that climbs out of the project was mounted");
        assert!(climbed.contains("outside this project"), "{climbed}");

    }

    #[test]
    fn the_volume_the_runtime_is_handed_is_the_confined_one() {
        let own = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools/orchestrate.rs"),
        )
        .expect("this file is readable");
        let loop_at = own
            .find("for (host, container) in map_arg(args, \"volumes\")")
            .expect("the volumes loop is gone, so this walk is watching nothing");
        let end = own[loop_at..].find("\n    argv.push(\"--\".into());").expect("the image argument must follow the volume loop");
        let body = &own[loop_at..loop_at + end];
        assert!(
            body.contains("host_side_of"),
            "the volumes loop builds the runtime argument without confining the host \
             side first, so every refusal beside this one is proved about a function \
             nothing calls:\n{body}"
        );
        assert!(
            !body.contains("{host}:{container}"),
            "the raw host argument is handed to the container runtime:\n{body}"
        );
        let ports_at = own
            .find("for (host, container) in map_arg(args, \"ports\")")
            .expect("the ports loop is gone, so the control below is watching nothing");
        let ports = &own[ports_at..ports_at + 200];
        assert!(
            ports.contains("a_loopback_port_binding(&host, &container)") && !ports.contains("{host}:{container}"),
            "the ports loop hands the model's host side to the runtime without binding it to \
             loopback first:\n{ports}"
        );
        assert!(
            body.contains("container_side_of(&host, &container)"),
            "the volumes loop no longer refuses mount options on the container side:\n{body}"
        );
    }

    #[test]
    fn a_volume_that_leaves_the_project_through_a_link_is_refused() {
        let project = a_project("volumelink");
        std::os::unix::fs::symlink("/etc", project.join("elsewhere")).expect("a link");

        let refused = host_side_of("elsewhere", "/work", &project).expect_err(
            "a link inside the project pointing out of it was mounted, so the confinement \
             reads names rather than destinations",
        );
        assert!(refused.contains("outside this project"), "{refused}");

    }

    #[test]
    fn the_missing_dependency_message_is_the_exact_declared_sentence() {
        assert_eq!(
            UNAVAILABLE,
            "Orchestrate tool unavailable: neither docker nor podman is installed. The operator installs one; say so and do not retry."
        );
    }

    #[test]
    fn podman_is_preferred_and_docker_is_the_alternative() {
        assert_eq!(RUNTIMES, &["podman", "docker"]);
    }

    fn refusal(call: Result<Produced, String>) -> String {
        match call {
            Err(err) => err,
            Ok(produced) if produced.timed_out => panic!(
                "the container runtime did not answer inside the tool's deadline, so \
                 this run proves nothing about how a missing container is reported. \
                 Under a full parallel suite the spawn alone can take longer than the \
                 deadline; the same call answers in milliseconds on an idle machine. \
                 Got: {produced:?}"
            ),
            Ok(produced) => {
                panic!("a request for a container that does not exist was ACCEPTED: {produced:?}")
            }
        }
    }

    #[test]
    fn a_host_with_no_runtime_refuses_by_name_rather_than_failing_obscurely() {
        assert_eq!(require_runtime(None), Err(UNAVAILABLE));
        assert_eq!(require_runtime(Some("docker")), Ok("docker"));
    }

    #[test]
    fn an_unknown_action_lists_the_five_that_exist() {
        let err = preflight(&json!({"action": "deploy"})).unwrap_err();
        for action in ["build", "run", "stop", "inspect", "exec"] {
            assert!(err.contains(action), "{err}");
        }
    }

    #[test]
    fn preflight_requires_what_each_action_needs() {
        assert!(preflight(&json!({"action": "build"})).is_err());
        assert!(preflight(&json!({"action": "build", "image": "app"})).is_ok());
        assert!(preflight(&json!({"action": "run", "image": "app"})).is_ok());
        assert!(preflight(&json!({"action": "stop"})).is_err());
        assert!(preflight(&json!({"action": "stop", "container_id": "abc"})).is_ok());
        assert!(preflight(&json!({"action": "inspect", "container_id": "abc"})).is_ok());
        let err = preflight(&json!({"action": "exec"})).unwrap_err();
        assert!(
            err.contains("container_id") && err.contains("command"),
            "{err}"
        );
        assert!(
            preflight(&json!({"action": "exec", "container_id": "a", "command": "ls"})).is_ok()
        );
    }

    #[test]
    fn every_positional_field_of_every_action_refuses_a_runtime_flag() {
        for action in ACTIONS {
            let fields = required_fields(action)
                .unwrap_or_else(|| panic!("`{action}` is declared and preflight refuses it"));
            for field in fields {
                let mut call = json!({ "action": action });
                for filled in fields {
                    call[*filled] = json!("ok");
                }
                call[*field] = json!("--network=host");
                let result = preflight(&call);
                if *field == "command" {
                    assert!(
                        result.is_ok(),
                        "`command` is read by the container's own shell after `-c`, where the \
                         runtime has stopped parsing options: {action}/{field}: {result:?}"
                    );
                    continue;
                }
                let err = result.expect_err(&format!(
                    "`{action}` accepted a `{field}` the runtime reads as one of its own options"
                ));
                assert!(
                    err.contains(field) && err.contains("may not begin with"),
                    "the refusal does not say which field was wrong: {err}"
                );
            }
        }
    }

    #[test]
    fn an_empty_string_is_not_a_supplied_argument() {
        assert!(preflight(&json!({"action": "stop", "container_id": "  "})).is_err());
    }

    #[test]
    fn port_and_volume_maps_become_the_flags_both_runtimes_take() {
        let mapped = map_arg(&args(&[("ports", json!({"8080": "80"}))]), "ports");
        assert_eq!(mapped, vec![("8080".to_string(), "80".to_string())]);
        let numeric = map_arg(&args(&[("ports", json!({"8080": 80}))]), "ports");
        assert_eq!(numeric, vec![("8080".to_string(), "80".to_string())]);
        assert!(map_arg(&args(&[]), "ports").is_empty());
    }

    #[test]
    fn a_long_log_keeps_both_ends_so_the_whole_thing_can_be_filed() {
        let long = "ERROR: the thing that failed early\n".to_string() + &"x".repeat(20_000);
        let kept = tail(long.as_bytes());
        assert!(
            kept.starts_with("ERROR: the thing that failed early"),
            "the head was dropped, which is where an early failure is"
        );
        assert!(kept.ends_with('x'), "the tail was dropped");
        assert_eq!(kept.len(), long.len(), "the log was cut somewhere");
        assert_eq!(tail(b"one\ntwo\n\n  "), "one\ntwo");
    }

    #[test]
    fn truncation_never_splits_a_multibyte_character() {
        let long = "é".repeat(20_000);
        let cut = tail(long.as_bytes());
        assert!(cut.contains('é'));
        assert_eq!(cut.chars().count(), 20_000, "a multibyte log was cut");
    }

    #[test]
    fn the_image_id_is_the_first_line_and_nothing_else() {
        assert_eq!(first_line(b"sha256:abc123\n"), "sha256:abc123");
        assert_eq!(first_line(b"  sha256:abc \n more\n"), "sha256:abc");
        assert_eq!(first_line(b""), "");
    }

    #[test]
    fn a_directory_named_like_the_runtime_is_not_the_runtime() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-orch-{:?}-{}",
            std::thread::current().id(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docker")).unwrap();
        assert!(!on_path_in(dir.as_os_str(), "docker"));

        let real = dir.join("podman");
        std::fs::write(&real, b"#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(on_path_in(dir.as_os_str(), "podman"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn impatient_project(seconds: u64) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!("orchestrate-wait-{seconds}"));
        let config = dir.join(".resolute");
        std::fs::create_dir_all(&config).expect("a project directory");
        std::fs::write(
            config.join("config.toml"),
            format!("[limits]\ncontainer_action_timeout_secs = {seconds}\n"),
        )
        .expect("the project config is written");
        dir
    }

    fn wait_for_the_store(budget: std::time::Duration) {
        let probe = impatient_project(3);
        let deadline = std::time::Instant::now() + budget;
        let mut attempts = 0;
        loop {
            attempts += 1;
            let call = run(
                &args(&[
                    ("action", json!("inspect")),
                    ("container_id", json!("resolute-store-probe")),
                ]),
                &probe, None);
            match call {
                Ok(produced) if produced.timed_out => {}
                _ => return,
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the container store did not answer once in {attempts} attempts across \
                 {budget:?}. Something is holding it for longer than any test should, \
                 so this run cannot say anything about container error reporting."
            );
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }

    #[test]
    fn against_a_real_runtime_a_missing_container_is_explained_not_crashed() {
        let Some(runtime) = runtime() else {
            crate::enforcement::may_stand_down(
                crate::enforcement::REQUIRE_BUILD_IMAGE,
                "a missing container explained against a real runtime",
                "neither docker nor podman is on PATH",
                "crates/resolute/ops/verify-build-image-in-container.sh",
            );
            return;
        };
        wait_for_the_store(std::time::Duration::from_secs(90));
        let err = refusal(run(
            &args(&[
                ("action", json!("inspect")),
                ("container_id", json!("resolute-no-such-container")),
            ]),
            std::path::Path::new("/tmp"),
            None,
        ));
        eprintln!("REAL RUNTIME SAID: {err}");
        assert!(err.starts_with(&format!("Orchestrate is using {runtime}. Orchestrate:")), "{err}");
        assert!(
            err.contains("no container")
                || err.contains("daemon is not running")
                || err.contains("cannot reach its socket"),
            "{err}"
        );
    }

    #[test]
    fn an_unreachable_runtime_is_never_reported_as_a_missing_container() {
        let refused = unreachable(
            "permission denied while trying to connect to the docker API at unix:///var/run/docker.sock",
        )
        .expect("a refused socket is a runtime problem");
        assert!(refused.contains("cannot reach its socket"), "{refused}");

        let down = unreachable(
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
        )
        .expect("a stopped daemon is a runtime problem");
        assert!(down.contains("daemon is not running"), "{down}");

        assert_eq!(unreachable("Error: No such object: abc123"), None);
    }

    #[test]
    fn a_published_port_is_bound_to_loopback_and_nothing_else_is_accepted() {
        assert_eq!(a_loopback_port_binding("8080", "80").unwrap(), "127.0.0.1:8080:80");
        assert_eq!(a_loopback_port_binding("localhost:8080", "80/udp").unwrap(), "127.0.0.1:8080:80/udp");
        assert_eq!(a_loopback_port_binding("127.0.0.1:9000", "9000/tcp").unwrap(), "127.0.0.1:9000:9000/tcp");
        for (host, container) in [
            ("0.0.0.0:18099", "80"),
            ("192.0.2.5:80", "80"),
            ("[::]:80", "80"),
            ("80", "80/sctp"),
            ("0", "80"),
            ("70000", "80"),
            ("8080", "80:81"),
            ("8080-8090", "80"),
        ] {
            let refused = a_loopback_port_binding(host, container).expect_err(&format!("{host} -> {container} was published"));
            assert!(refused.contains("loopback"), "{refused}");
        }
    }

    #[test]
    fn the_container_side_of_a_mount_is_a_path_and_carries_no_options() {
        assert!(container_side_of("data", "/work").is_ok());
        for container in ["/work:Z", "/work:rw,shared", "work", "/work,rshared"] {
            let refused = container_side_of("data", container).expect_err(container);
            assert!(refused.contains("mount options"), "{refused}");
        }
    }

    #[test]
    fn exec_enters_only_a_session_container_whose_networking_is_off() {
        let project = crate::storage::scratch::root().join(format!("orchestrate-exec-network-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&project).unwrap();
        let mut failures = Vec::new();
        for (mode, enters) in [(json!("none"), true), (json!("bridge"), false), (json!("host"), false), (json!("slirp4netns"), false), (json!("pasta"), false), (json!("container:abc123"), false), (json!("default"), false), (json!(""), false), (json!("None"), false), (Value::Null, false)] {
            let entered = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = entered.clone();
            let inspected = json!([{"State": {"Status": "running"}, "Config": {"Labels": {SESSION_LABEL: "s_owner"}}, "HostConfig": {"NetworkMode": mode}}]).to_string();
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |args| match args[0] {
                "inspect" => completed(&inspected, "", 0),
                "exec" => { seen.set(true); completed("reached", "", 0) }
                other => panic!("unexpected runtime action {other}"),
            })));
            let ran = run(&args(&[("action", json!("exec")), ("container_id", json!("labeled")), ("command", json!("echo reached"))]), &project, Some("s_owner"));
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
            match (&ran, enters) {
                (Ok(produced), true) if entered.get() && produced.result["stdout"] == json!("reached") => {}
                (Err(said), false) if !entered.get() && said.contains("networking off") && said.contains("start one that way") && said.contains("own shell") => {}
                _ => failures.push(format!("network mode {mode}: entered {}, {ran:?}", entered.get())),
            }
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(failures.is_empty(), "exec judged a container's networking wrongly: {failures:#?}");
    }

    #[test]
    fn only_a_container_labeled_for_this_session_is_acted_on() {
        let mine = json!({"Config": {"Labels": {SESSION_LABEL: "s_1"}}});
        assert!(started_by(&mine, "c", Some("s_1"), "exec").is_ok());
        let refused = started_by(&mine, "c", Some("s_2"), "exec").unwrap_err();
        assert!(refused.contains("this session did not start it"), "{refused}");
        assert!(started_by(&json!({"Config": {"Labels": null}}), "c", Some("s_1"), "stop").is_err());
        assert!(started_by(&mine, "c", None, "inspect").is_err(), "no session owns anything");
    }

    #[test]
    fn against_a_real_runtime_a_container_started_again_on_resume_is_a_job_its_canary_can_read() {
        let half = "a container started again on resume taken back as the session's job, against a real runtime";
        let script = "crates/resolute/ops/verify-build-image-in-container.sh";
        let Some(runtime) = runtime() else {
            crate::enforcement::may_stand_down(crate::enforcement::REQUIRE_BUILD_IMAGE, half, "neither docker nor podman is on PATH", script);
            return;
        };
        let session = format!("s_resumed_{}", std::process::id());
        let name = format!("resolute-resumed-{}", std::process::id());
        let started = std::process::Command::new(runtime)
            .args(["run", "-d", "--read-only", "--pull=never", "--label", &format!("{SESSION_LABEL}={session}"), "--name", &name, "docker.io/library/debian:12", "sleep", "300"])
            .output();
        let remove = || { let _ = std::process::Command::new(runtime).args(["rm", "-f", &name]).output(); };
        let Some(id) = started.ok().filter(|done| done.status.success()).map(|done| String::from_utf8_lossy(&done.stdout).trim().to_string()) else {
            remove();
            crate::enforcement::may_stand_down(crate::enforcement::REQUIRE_BUILD_IMAGE, half, "the runtime on PATH could not start a local debian:12 container for this account", script);
            return;
        };
        let _ = std::process::Command::new(runtime).args(["stop", "-t", "1", &name]).output();
        let dir = crate::storage::scratch::root().join(format!("orchestrate-resumed-{}", std::process::id())).join(&session);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(STOPPED_AT_SHUTDOWN), format!("{id}\n")).unwrap();
        let before = crate::tools::jobs::running_now(&id);
        let said = start_after_a_shutdown(&dir, &dir);
        let after = crate::tools::jobs::running_now(&id);
        remove();
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        assert!(before.is_none(), "the control failed: the container was a job of this process before the resume");
        assert!(said.as_deref().is_some_and(|said| said.starts_with("Started again")), "the control failed: the container was not started again: {said:?}");
        assert_eq!(after.map(|now| now.alive), Some(true), "a container started again on resume is not a job of its session, so its canary reads its state as unknown: {said:?}");
    }

    #[test]
    fn against_a_real_runtime_a_container_this_session_did_not_start_is_left_alone() {
        let half = "Orchestrate session ownership and pause/resume, against a real runtime";
        let script = "crates/resolute/ops/verify-build-image-in-container.sh";
        let Some(runtime) = runtime() else {
            crate::enforcement::may_stand_down(crate::enforcement::REQUIRE_BUILD_IMAGE, half, "neither docker nor podman is on PATH", script);
            return;
        };
        let name = format!("resolute-foreign-{}", std::process::id());
        let started = std::process::Command::new(runtime)
            .args(["run", "-d", "--name", &name, "docker.io/library/debian:12", "sleep", "300"])
            .output();
        if !started.as_ref().is_ok_and(|done| done.status.success()) {
            crate::enforcement::may_stand_down(
                crate::enforcement::REQUIRE_BUILD_IMAGE,
                half,
                "the runtime on PATH could not start a debian:12 container for this account",
                script,
            );
            return;
        }
        let project = crate::storage::scratch::root().join(format!("orchestrate-owner-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        let running = || {
            std::process::Command::new(runtime)
                .args(["inspect", "--format", "{{.State.Running}}", &name])
                .output()
                .map(|done| String::from_utf8_lossy(&done.stdout).trim() == "true")
                .unwrap_or(false)
        };
        for (action, extra) in [("exec", Some(("command", "echo reached"))), ("stop", None), ("pause", None), ("unpause", None), ("inspect", None)] {
            let mut call = vec![("action", json!(action)), ("container_id", json!(name))];
            if let Some((key, value)) = extra {
                call.push((key, json!(value)));
            }
            let refused = run(&args(&call), &project, Some("s_owner"));
            let said = match refused {
                Err(said) => said,
                Ok(produced) => {
                    let _ = std::process::Command::new(runtime).args(["rm", "-f", &name]).output();
                    panic!("`{action}` on a container this session did not start was carried out: {produced:?}");
                }
            };
            assert!(said.contains("this session did not start it"), "{action}: {said}");
        }
        assert!(running(), "the other owner's container was stopped");

        let own = run(
            &args(&[("action", json!("run")), ("image", json!("docker.io/library/debian:12")), ("command", json!("true"))]),
            &project,
            Some("s_owner"),
        );
        let own_id = match &own {
            Ok(produced) => produced.result["container_id"].as_str().unwrap_or_default().to_string(),
            Err(err) => String::from(err.as_str()),
        };
        let seen = run(&args(&[("action", json!("inspect")), ("container_id", json!(own_id))]), &project, Some("s_owner"));
        let held_name = format!("resolute-pause-{}", std::process::id());
        let label = format!("{SESSION_LABEL}=s_owner");
        let held = std::process::Command::new(runtime).args(["run", "-d", "--name", &held_name, "--label", &label, "docker.io/library/debian:12", "sleep", "300"]).output();
        let paused = run(&args(&[("action", json!("pause")), ("container_id", json!(held_name))]), &project, Some("s_owner"));
        let state_while_paused = std::process::Command::new(runtime).args(["inspect", "--format", "{{.State.Paused}}", &held_name]).output();
        let resumed = run(&args(&[("action", json!("unpause")), ("container_id", json!(held_name))]), &project, Some("s_owner"));
        let state_after_resume = std::process::Command::new(runtime).args(["inspect", "--format", "{{.State.Paused}}", &held_name]).output();
        let _ = std::process::Command::new(runtime).args(["rm", "-f", &name, &own_id, &held_name]).output();
        let _ = std::fs::remove_dir_all(&project);
        assert!(own.is_ok(), "the control failed: this session could not start its own container: {own:?}");
        assert!(seen.is_ok(), "the control failed: this session could not inspect the container it started: {seen:?}");
        assert!(held.as_ref().is_ok_and(|done| done.status.success()), "the owned pause fixture could not start: {held:?}");
        assert!(paused.as_ref().is_ok_and(|done| done.result["paused"] == json!(true)), "the owned container was not paused: {paused:?}");
        assert!(state_while_paused.as_ref().is_ok_and(|done| done.status.success() && String::from_utf8_lossy(&done.stdout).trim() == "true"), "the runtime did not confirm pause: {state_while_paused:?}");
        assert!(resumed.as_ref().is_ok_and(|done| done.result["success"] == json!(true)), "the owned container was not resumed: {resumed:?}");
        assert!(state_after_resume.as_ref().is_ok_and(|done| done.status.success() && String::from_utf8_lossy(&done.stdout).trim() == "false"), "the runtime did not confirm resume: {state_after_resume:?}");
    }

    fn actual_volume_runtime(runtime: &str, arguments: &[&str], cwd: &std::path::Path) -> run::Completed {
        crate::sandbox::manifest::check_exec("Orchestrate", runtime).unwrap();
        run::proxied(runtime, arguments, cwd, 30).expect("the real runtime command could not start")
    }

    struct ActualVolumeContainers {
        runtime: &'static str,
        project: std::path::PathBuf,
        session: String,
        created: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    }

    impl Drop for ActualVolumeContainers {
        fn drop(&mut self) {
            let mut owned = self.created.borrow().clone();
            let selected = format!("label={SESSION_LABEL}={}", self.session);
            let discovered = actual_volume_runtime(self.runtime, &["ps", "-a", "--no-trunc", "--filter", &selected, "--format", "{{.ID}}"], &self.project);
            assert!(discovered.exit_code == Some(0) || !owned.is_empty(), "fixture cleanup could not inspect its unique session label: {}: {}", self.session, String::from_utf8_lossy(&discovered.stderr));
            if discovered.exit_code == Some(0) {
                for id in String::from_utf8_lossy(&discovered.stdout).lines().map(str::trim).filter(|id| id.len() >= 12 && a_container_id(id)) {
                    if !owned.iter().any(|known| known.starts_with(id) || id.starts_with(known.as_str())) { owned.push(id.into()); }
                }
            }
            for id in &owned {
                let stopped = actual_volume_runtime(self.runtime, &["rm", "-f", "--", id], &self.project);
                if stopped.exit_code != Some(0) {
                    let _ = actual_volume_runtime(self.runtime, &["kill", "--", id], &self.project);
                    let removed = actual_volume_runtime(self.runtime, &["rm", "-f", "--", id], &self.project);
                    assert_eq!(removed.exit_code, Some(0), "an owned fixture container was not removed: {id}: {}", String::from_utf8_lossy(&removed.stderr));
                }
            }
        }
    }

    struct ClearVolumeRuntime;

    impl Drop for ClearVolumeRuntime {
        fn drop(&mut self) {
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = None);
        }
    }

    #[test]
    fn against_a_real_runtime_a_project_volume_keeps_the_held_inode_or_refuses_a_swap() {
        use std::os::unix::fs::PermissionsExt;
        let half = "real runtime project-volume bind and source-swap enforcement";
        let script = "crates/resolute/ops/verify-orchestrate-policy-on-host.sh";
        let fixture_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/orchestrate-fixtures");
        if crate::sandbox::disk::free_bytes_near(&fixture_root).unwrap() < (10 * 1024 + 512) * 1024 * 1024u64 {
            crate::enforcement::stood_down(half, Some("the fixture filesystem needs 10.5 GiB free; the operator must free space"), script);
            return;
        }
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        eprintln!("runtime parent security={:?} status={:?}", std::fs::read_to_string("/proc/self/attr/current"), status.lines().filter(|line| ["Uid:", "Gid:", "NSpid:", "NoNewPrivs:", "Seccomp:", "CapEff:"].iter().any(|field| line.starts_with(field))).collect::<Vec<_>>());
        for runtime in RUNTIMES.iter().copied() {
            if !on_path(runtime) {
                if runtime == "podman" {
                    crate::enforcement::stood_down("real rootless podman project-volume enforcement", Some("podman is not on PATH; the operator must install and configure rootless podman"), script);
                }
                continue;
            }
            let image = "docker.io/library/debian:stable-slim";
            let host = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            if runtime == "podman" {
                let mode = actual_volume_runtime(runtime, &["info", "--format", "{{.Host.Security.Rootless}}"], host);
                if mode.exit_code != Some(0) || String::from_utf8_lossy(&mode.stdout).trim() != "true" {
                    let why = format!("podman did not provide a rootless runtime: {}. The operator must restore rootless podman", String::from_utf8_lossy(&mode.stderr));
                    crate::enforcement::stood_down(&format!("{half} through rootless podman"), Some(&why), script);
                    continue;
                }
            }
            let inspected = actual_volume_runtime(runtime, &["image", "inspect", "--", image], host);
            if inspected.exit_code != Some(0) {
                let why = format!("{runtime} could not inspect its local {image}: {}. The operator must restore the runtime and fetch the fixture image explicitly", String::from_utf8_lossy(&inspected.stderr));
                crate::enforcement::stood_down(&format!("{half} through {runtime}"), Some(&why), script);
                continue;
            }
            for swap in [0, 1, 2] {
                let project = a_project(&format!("runtime-volume-{runtime}-{swap}"));
                let original = project.join("data");
                let moved = project.join("held-data");
                let replacement = project.join("replacement");
                std::fs::create_dir_all(&replacement).unwrap();
                for (folder, marker) in [(&original, "held-inode"), (&replacement, "replacement-inode")] {
                    std::fs::write(folder.join("marker"), marker).unwrap();
                    std::fs::write(folder.join("probe"), "#!/bin/sh\nexec sleep 30\n").unwrap();
                    std::fs::set_permissions(folder.join("probe"), std::fs::Permissions::from_mode(0o755)).unwrap();
                }
                let created = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
                let session = crate::session::live::new_id();
                let cleanup = ActualVolumeContainers { runtime, project: project.to_path_buf(), session: session.clone(), created: created.clone() };
                let create_arguments = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
                let captured_arguments = create_arguments.clone();
                let folder = project.to_path_buf();
                let recorded = created.clone();
                let swapped = std::rc::Rc::new(std::cell::Cell::new(false));
                let observed = swapped.clone();
                let _reset = ClearVolumeRuntime;
                MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| {
                    if (swap == 1 && arguments.first() == Some(&"create")) || (swap == 2 && arguments.first() == Some(&"start")) {
                        std::fs::rename(folder.join("data"), folder.join("held-data")).unwrap();
                        std::os::unix::fs::symlink(folder.join("replacement"), folder.join("data")).unwrap();
                        observed.set(true);
                    }
                    if arguments.first() == Some(&"create") {
                        *captured_arguments.borrow_mut() = arguments.iter().map(|argument| argument.to_string()).collect();
                        eprintln!("real volume create arguments={arguments:?} source={:?} probe={:?}", std::fs::metadata(folder.join("data")), std::fs::metadata(folder.join("data/probe")));
                        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
                        let source_mount = mounts.lines().filter_map(|line| { let fields = line.split_whitespace().collect::<Vec<_>>(); (fields.len() > 5 && folder.starts_with(fields[4])).then(|| (fields[4], fields[5])) }).max_by_key(|(path, _)| path.len());
                        eprintln!("real volume source mount={source_mount:?}");
                    }
                    let done = actual_volume_runtime(runtime, arguments, &folder);
                    if arguments.first() == Some(&"start") {
                        eprintln!("real volume start runtime={runtime} swap={swap} exit={:?} stderr={}", done.exit_code, String::from_utf8_lossy(&done.stderr));
                    }
                    if arguments.first() == Some(&"inspect")
                        && let Ok(raw) = serde_json::from_slice::<Value>(&done.stdout)
                    {
                        eprintln!("real volume runtime configuration user={} userns={} mounts={} apparmor={} runtime={}", raw[0]["Config"]["User"], raw[0]["HostConfig"]["UsernsMode"], raw[0]["Mounts"], raw[0]["AppArmorProfile"], raw[0]["OCIRuntime"]);
                        if let Some(pid) = raw.pointer("/0/State/Pid").and_then(Value::as_u64) {
                            eprintln!("real volume inspect runtime={runtime} swap={swap} pid={pid} state={} root={:?} fixture={:?}", raw[0]["State"], std::fs::metadata(format!("/proc/{pid}/root")), std::fs::metadata(format!("/proc/{pid}/root/fixture")));
                        }
                    }
                    if arguments.first() == Some(&"create") && done.exit_code == Some(0) {
                        let id = String::from_utf8_lossy(&done.stdout).trim().to_owned();
                        assert!(a_container_id(&id), "the real runtime returned an invalid container id: {id}");
                        recorded.borrow_mut().push(id);
                    }
                    if arguments.first() == Some(&"rm") && done.exit_code == Some(0) {
                        recorded.borrow_mut().retain(|id| !arguments.contains(&id.as_str()));
                    }
                    done
                })));
                let result = start(runtime, json!({"image":image,"command":"/fixture/probe","volumes":{"data":"/fixture"}}).as_object().unwrap(), &project, Some(&session));
                assert_eq!(swapped.get(), swap != 0, "the source-swap seam was not reached: {runtime}: {result:?}");
                match result {
                    Ok(produced) => {
                        let id = produced.result["container_id"].as_str().unwrap();
                        let read = actual_volume_runtime(runtime, &["exec", "--", id, "cat", "/fixture/marker"], &project);
                        assert_eq!(read.exit_code, Some(0), "the ordinary mounted-marker control could not be read: {runtime}: {}", String::from_utf8_lossy(&read.stderr));
                        assert_eq!(read.stdout, b"held-inode", "the real runtime mounted a substituted source: {runtime}, swap={swap}");
                        if swap != 0 { assert_eq!(std::fs::read_to_string(moved.join("marker")).unwrap(), "held-inode"); }
                    }
                    Err(why) => {
                        if swap == 0 {
                            let mut image_control = create_arguments.borrow().clone();
                            assert_eq!(image_control.pop().as_deref(), Some("/fixture/probe"));
                            image_control.extend(["/bin/sh", "-c", "sleep 30"].iter().map(|argument| argument.to_string()));
                            for with_volume in [true, false] {
                                let mut control_arguments = image_control.clone();
                                if !with_volume {
                                    let at = control_arguments.iter().position(|argument| argument == "-v").unwrap();
                                    assert!(control_arguments[at + 1].ends_with(":/fixture"));
                                    drop(control_arguments.drain(at..at + 2));
                                }
                                let arguments = control_arguments.iter().map(String::as_str).collect::<Vec<_>>();
                                let control = actual_volume_runtime(runtime, &arguments, &project);
                                eprintln!("supplemental image-binary create with_volume={with_volume} status={:?} stderr={}", control.exit_code, String::from_utf8_lossy(&control.stderr));
                                if control.exit_code == Some(0) {
                                    let id = String::from_utf8_lossy(&control.stdout).trim().to_string();
                                    assert!(a_container_id(&id));
                                    created.borrow_mut().push(id.clone());
                                    let began = actual_volume_runtime(runtime, &["start", "--", &id], &project);
                                    eprintln!("supplemental image-binary start with_volume={with_volume} status={:?} stderr={}", began.exit_code, String::from_utf8_lossy(&began.stderr));
                                    if began.exit_code == Some(0) {
                                        let command = if with_volume { "id; ls -ld / /fixture /fixture/probe; cat /fixture/marker; cat /proc/self/uid_map; cat /proc/self/gid_map; grep /fixture /proc/self/mountinfo" } else { "id; cat /proc/self/uid_map; cat /proc/self/gid_map" };
                                        let inspected = actual_volume_runtime(runtime, &["exec", "--", &id, "/bin/sh", "-c", command], &project);
                                        eprintln!("supplemental image-binary read with_volume={with_volume} status={:?} stdout={} stderr={}", inspected.exit_code, String::from_utf8_lossy(&inspected.stdout), String::from_utf8_lossy(&inspected.stderr));
                                    }
                                }
                            }
                        }
                        assert!(swap != 0, "the ordinary project-volume bind did not work on the real runtime: {runtime}: {why}");
                        assert!(why.contains("volume") && why.contains("operator"), "the swap refusal did not explain the repair: {why}");
                    }
                }
                drop(_reset);
                drop(cleanup);
            }
        }
    }

    #[test]
    fn a_volume_container_is_not_started_again_after_its_held_sources_are_gone() {
        if !volume_fixture_has_space("volume-container restart refusal") { return; }
        for (label, mounts, allowed) in [
            ("empty", json!([]), true),
            ("scratch", json!([{"Type":"tmpfs","RW":false}]), true),
            ("bind", json!([{"Type":"bind","RW":false,"Source":"/proc/1/fd/9","Destination":"/fixture"}]), false),
            ("missing", json!([{"RW":false,"Source":"/proc/1/fd/9","Destination":"/fixture"}]), false),
            ("unknown", json!([{"Type":"other","RW":false,"Source":"/proc/1/fd/9","Destination":"/fixture"}]), false),
        ] {
            let project = a_project(&format!("volume-resume-{label}"));
            let session = project.join("session");
            std::fs::create_dir_all(&session).unwrap();
            std::fs::write(session.join(STOPPED_AT_SHUTDOWN), "abc123\n").unwrap();
            let started = std::rc::Rc::new(std::cell::Cell::new(false));
            let called = started.clone();
            let _reset = ClearVolumeRuntime;
            MOCK_INVOKE.with(|mock| *mock.borrow_mut() = Some(Box::new(move |arguments| match arguments[0] {
                "inspect" => completed(&json!({"HostConfig":{"ReadonlyRootfs":true},"Mounts":mounts.clone(),"State":{"Pid":0}}).to_string(), "", 0),
                "start" => { called.set(true); completed("abc123", "", 0) },
                other => panic!("unexpected resume fixture action {other}"),
            })));
            let said = start_after_a_shutdown(&session, &project);
            assert_eq!(started.get(), allowed, "a stopped volume container was started after its source descriptors were released: {label}: {said:?}");
            if !allowed {
                assert!(said.as_deref().is_some_and(|why| why.contains("refused") && why.contains("operator")), "{said:?}");
            } else {
                assert!(said.as_deref().is_some_and(|why| why.starts_with("Started again")), "the no-volume restart control failed: {said:?}");
            }
        }
    }

}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn shutdown_records_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"not a container identifier\n", |path, fifo| {
            let root = path.parent().unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &root.join(STOPPED_AT_SHUTDOWN), || {
                assert!(start_after_a_shutdown(root, root).is_none());
                if !fifo { std::fs::write(root.join(STOPPED_AT_SHUTDOWN), b"not a container identifier\n").unwrap(); }
                Ok(())
            }).unwrap();
        });
    }
}
