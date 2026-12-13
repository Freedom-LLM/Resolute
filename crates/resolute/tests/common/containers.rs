#![allow(dead_code)]

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const A_PROBE_ANSWERS_WITHIN: Duration = Duration::from_secs(120);

pub const A_STEP_ANSWERS_WITHIN: Duration = Duration::from_secs(900);

pub struct Answered {
    pub ok: bool,
    pub said: String,
}

#[derive(Clone, Debug)]
pub struct Unanswered {
    pub why: String,
    pub timed_out: bool,
}

pub const A_STOPPED_CALL_EXITS_WITHIN: Duration = Duration::from_secs(5);

fn shown(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|part| part.to_string_lossy().into_owned())
        .collect::<Vec<String>>()
        .join(" ")
}

pub fn did_not_answer(within: Duration, command: &Command) -> String {
    format!(
        "the container runtime did not answer within {} s: `{}` was still running, so it was stopped",
        within.as_secs(),
        shown(command)
    )
}

pub fn did_not_answer_and_could_not_be_stopped(within: Duration, command: &Command) -> String {
    format!(
        "the container runtime did not answer within {} s: `{}` was still running and could not be stopped from this account, so it was left running",
        within.as_secs(),
        shown(command)
    )
}

fn signal_the_group(group: u32, through_sudo: bool) {
    let mut kill = if through_sudo {
        let mut sudo = Command::new("sudo");
        sudo.args(["-n", "kill"]);
        sudo
    } else {
        Command::new("kill")
    };
    let _ = kill
        .args(["-KILL", "--", &format!("-{group}"), &group.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}


fn exited_within(child: &mut std::process::Child, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn drained(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = sent.send(bytes);
    });
    received
}

pub fn bounded(command: &mut Command, within: Duration) -> Result<Answered, String> {
    bounded_stopping_with(command, within, A_STOPPED_CALL_EXITS_WITHIN, signal_the_group).map_err(|unanswered| unanswered.why)
}

pub fn bounded_stopping_with(command: &mut Command, within: Duration, grace: Duration, stop: impl Fn(u32, bool)) -> Result<Answered, Unanswered> {
    let timed_out = |why: String| Unanswered { why, timed_out: true };
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut busy = 0;
    let mut child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) && busy < 40 => {
                busy += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                return Err(Unanswered {
                    why: format!("{} could not be run: {err}", command.get_program().to_string_lossy()),
                    timed_out: false,
                });
            }
        }
    };
    let out = drained(child.stdout.take());
    let err = drained(child.stderr.take());
    let deadline = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let wait = Duration::from_secs(5);
                let mut said = String::from_utf8_lossy(&out.recv_timeout(wait).unwrap_or_default()).into_owned();
                said.push_str(&String::from_utf8_lossy(&err.recv_timeout(wait).unwrap_or_default()));
                return Ok(Answered { ok: status.success(), said });
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                stop(child.id(), false);
                if exited_within(&mut child, grace) {
                    return Err(timed_out(did_not_answer(within, command)));
                }
                stop(child.id(), true);
                if exited_within(&mut child, grace) {
                    return Err(timed_out(did_not_answer(within, command)));
                }
                return Err(timed_out(did_not_answer_and_could_not_be_stopped(within, command)));
            }
        }
    }
}

pub fn runs_an_image(runtime: &Path, image: &str, within: Duration) -> Result<(), Unanswered> {
    let mut command = Command::new(runtime);
    command.args(["run", "--rm", image, "true"]);
    let answered = bounded_stopping_with(&mut command, within, A_STOPPED_CALL_EXITS_WITHIN, signal_the_group)?;
    if answered.ok {
        Ok(())
    } else {
        Err(Unanswered {
            why: format!("`{} run --rm {image} true` failed: {}", runtime.display(), answered.said.trim()),
            timed_out: false,
        })
    }
}

pub fn a_runtime_that_runs_an_image(image: &str, within: Duration) -> Result<PathBuf, Unanswered> {
    let candidates = runtimes_on_path();
    if candidates.is_empty() {
        return Err(Unanswered {
            why: "no container runtime on PATH can run an image: no podman or docker is on PATH".to_string(),
            timed_out: false,
        });
    }
    let mut refused = Vec::new();
    for runtime in candidates {
        match runs_an_image(&runtime, image, within) {
            Ok(()) => return Ok(runtime),
            Err(unanswered) => refused.push(unanswered),
        }
    }
    Err(Unanswered {
        why: format!(
            "no container runtime on PATH can run an image: {}",
            refused.iter().map(|unanswered| unanswered.why.as_str()).collect::<Vec<&str>>().join("; ")
        ),
        timed_out: refused.iter().any(|unanswered| unanswered.timed_out),
    })
}

pub const NOBODY: &str = "65534";

pub const CANNOT_RUN_A_NON_ROOT_SHELL: &str =
    "the container runtime cannot run a shell as a non-root user in the image, so every step this gate runs as that user would fail before it reached Resolute, and the failure would read as the product's";

pub const RUN_IT_WHERE: &str = "this gate with a container runtime that runs a non-root user's shell in the image (rootful podman, where rootless podman on this account cannot)";

pub fn runtimes_on_path() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .flat_map(|dir| [dir.join("podman"), dir.join("docker")])
                .filter(|candidate| candidate.is_file())
                .collect()
        })
        .unwrap_or_default()
}

pub fn why_a_non_root_shell_will_not_run(runtime: &Path, image: &str, user: &str, extra: &[&str]) -> Option<String> {
    why_a_non_root_shell_will_not_run_within(runtime, image, user, extra, A_PROBE_ANSWERS_WITHIN)
}

pub fn why_a_non_root_shell_will_not_run_within(runtime: &Path, image: &str, user: &str, extra: &[&str], within: Duration) -> Option<String> {
    let mut command = Command::new(runtime);
    command.args(["run", "--rm", "--user", user]).args(extra).args([image, "sh", "-c", "true"]);
    match bounded(&mut command, within) {
        Ok(answered) if answered.ok => None,
        Ok(answered) => Some(format!(
            "{CANNOT_RUN_A_NON_ROOT_SHELL}: `{} run --user {user} {image} sh -c true` failed saying `{}`",
            runtime.display(),
            answered.said.trim()
        )),
        Err(why) => Some(why),
    }
}

pub fn a_runtime_that_runs_a_non_root_shell(images: &[&str], user: &str) -> Result<PathBuf, String> {
    a_runtime_among_that_runs_a_non_root_shell(runtimes_on_path(), images, user, A_PROBE_ANSWERS_WITHIN)
}

pub fn a_runtime_among_that_runs_a_non_root_shell(candidates: Vec<PathBuf>, images: &[&str], user: &str, within: Duration) -> Result<PathBuf, String> {
    if candidates.is_empty() {
        return Err("no podman or docker is on PATH".to_string());
    }
    let mut refused = Vec::new();
    for runtime in candidates {
        let why: Vec<String> = images
            .iter()
            .filter_map(|image| why_a_non_root_shell_will_not_run_within(&runtime, image, user, &[], within))
            .collect();
        if why.is_empty() {
            return Ok(runtime);
        }
        refused.extend(why);
    }
    Err(refused.join("; "))
}
