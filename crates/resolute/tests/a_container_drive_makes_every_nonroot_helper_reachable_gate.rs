use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const IDENTITY_DROPPING_ROWS: [&str; 3] = [
    "sandbox::run::process_tree_runtime::process_tree_preserves_operator_identity_and_only_the_bind_capability",
    "tool_tree_preserves_operator_identity_and_only_the_bind_capability",
    "a_setuid_program_cannot_raise_a_fallback_tools_privilege",
];

const INSIDE_THE_CONTAINER: [&str; 21] = [
    "chmod", "chown", "su", "runuser", "setpriv", "mkdir", "ln", "cat", "grep", "readlink", "cp", "rm", "sed", "awk", "apk", "python3", "nc", "tee",
    "head", "tail", "id",
];

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn executable(path: &Path, body: &str) {
    std::fs::write(path, body).expect("a stub");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("an executable stub");
}

const RECORDER: &str = "#!/bin/sh\nprintf '%s' \"${0##*/}\" >> \"$DRIVE_LOG\"\nfor word; do printf ' %s' \"$word\" >> \"$DRIVE_LOG\"; done\nprintf '\\n' >> \"$DRIVE_LOG\"\n";

const SWITCHER: &str = "#!/bin/sh\nwho=root\ncommand=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -s|--shell) shift ;;\n    -c|--command) shift; command=\"$1\" ;;\n    -*) ;;\n    *) who=\"$1\" ;;\n  esac\n  shift\ndone\nhelper=\"${command%% *}\"\nprintf 'switch %s %s %s %s\\n' \"$who\" \"$helper\" \"$(/usr/bin/stat -c %a \"${helper%/*}\" 2>/dev/null || echo absent)\" \"$(/usr/bin/stat -c %a \"$helper\" 2>/dev/null || echo absent)\" >> \"$DRIVE_LOG\"\n";

const HELPER: &str = "#!/bin/sh\nprintf 'launch %s %s %s' \"$0\" \"$(/usr/bin/stat -c %a \"${0%/*}\")\" \"$(/usr/bin/stat -c %a \"$0\")\" >> \"$DRIVE_LOG\"\nfor word; do printf ' %s' \"$word\" >> \"$DRIVE_LOG\"; done\nprintf '\\n' >> \"$DRIVE_LOG\"\n";

const CARGO: &str = r#"#!/bin/sh
name=resolute
json=no
while [ $# -gt 0 ]; do
  case "$1" in
    --test) shift; name="$1" ;;
    --message-format=json) json=yes ;;
  esac
  shift
done
[ "$json" = yes ] || exit 0
helper="$DRIVE_HELPERS/$name-0123abcd"
cp "$DRIVE_HELPER" "$helper"
chmod 700 "$helper"
printf '{"reason":"compiler-artifact","profile":{"test":true},"executable":"%s"}\n' "$helper"
"#;

const COMPILER: &str = "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && { shift; : > \"$1\"; chmod 700 \"$1\"; }; shift; done\n";

const PODMAN: &str = r#"#!/usr/bin/env python3
import os, re, sys, subprocess
args = sys.argv[1:]
if args[:1] == ["info"]:
    print("systemd" if any("CgroupManager" in word for word in args) else "")
    sys.exit(0)
if not args or args[0] != "run" or "--name" in args:
    sys.exit(0)
caller = open(f"/proc/{os.getppid()}/cmdline", "rb").read().split(b"\0")
drive = next((os.path.basename(part.decode()) for part in caller if part.decode().endswith((".sh", ".py"))), "unknown")
stage = next((value.split(":")[0] for flag, value in zip(args, args[1:]) if flag == "-v" and value.split(":")[1:2] == ["/t"]), None)
at = next((index for index in range(1, len(args)) if args[index] == "-c" and os.path.basename(args[index - 1]) == "sh"), None)
direct = next((index for index, word in enumerate(args) if word.startswith("/t/")), None)
scratch = os.environ["DRIVE_SCRATCH"]
os.makedirs(f"{scratch}/tmp", exist_ok=True)
os.makedirs(f"{scratch}/work", exist_ok=True)
places = {"t": stage or f"{scratch}/absent", "tmp": f"{scratch}/tmp", "work": f"{scratch}/work"}
moved = lambda text: re.sub(r"(?<![\w./-])/sys/fs/cgroup(?=/|\b)", f"{scratch}/cgroup", re.sub(r"(?<![\w./-])/(t|tmp|work)(?=/|\b)", lambda found: places[found.group(1)], text))
command = ["/bin/sh", "-c", moved(args[at + 1]), *args[at + 2:]] if at is not None else [moved(args[direct]), *args[direct + 1:]]
with open(os.environ["DRIVE_LOG"], "a") as log:
    log.write(f"run {drive}\n")
kept = lambda path: path in ("/dev/null", "/dev/stdout", "/dev/stderr") or path.startswith("/dev/fd/") or os.path.normpath(path).startswith(f"{scratch}/")
reached = [found.group(1) for found in re.finditer(r"(?:\d*>>?\|?|(?<![\w-])cd)[ \t]*[\"']?(/[^\s;|&)\"'<>]*)", command[2])] if at is not None else []
outside = [path for path in reached if not kept(path)]
if outside:
    with open(os.environ["DRIVE_LOG"], "a") as log:
        log.write(f"refused {outside[0]}\n")
    sys.exit(125)
inside = {"PATH": os.environ["DRIVE_INSIDE"], "DRIVE_LOG": os.environ["DRIVE_LOG"], "HOME": scratch}
subprocess.run(command, env=inside, cwd=f"{scratch}/work", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
"#;

fn traversable_by_others(mode: &str) -> bool {
    if let Ok(octal) = u32::from_str_radix(mode, 8) {
        return mode.chars().all(|c| c.is_ascii_digit()) && octal & 0o001 != 0;
    }
    mode.split(',').any(|clause| {
        let who: String = clause.chars().take_while(|c| "ugoa".contains(*c)).collect();
        let rest = &clause[who.len()..];
        let others = who.is_empty() || who.contains('o') || who.contains('a');
        others && (rest.starts_with('+') || rest.starts_with('=')) && rest[1..].contains(['x', 'X'])
    })
}

fn readable_and_runnable_by_others(mode: &str) -> bool {
    u32::from_str_radix(mode, 8).is_ok_and(|octal| octal & 0o005 == 0o005)
}

#[derive(Debug, Default)]
struct Run {
    drive: String,
    root_opened: bool,
    nonroot: Vec<String>,
    faults: Vec<String>,
}

fn read_runs(log: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for line in log.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["run", drive] => runs.push(Run { drive: drive.to_string(), ..Run::default() }),
            ["chmod", rest @ ..] => {
                let mut operands = rest.iter().filter(|word| !word.starts_with('-') || word.starts_with("-x") || word.starts_with("-r"));
                let mode = operands.next().copied().unwrap_or_default();
                if let Some(run) = runs.last_mut() && operands.any(|target| *target == "/") {
                    run.root_opened |= traversable_by_others(mode);
                }
            }
            ["refused", target] => {
                if let Some(run) = runs.last_mut() {
                    run.faults.push(format!("the stub refused to run this container script on the host: it writes to or enters {target}, outside the drive's scratch directory, so map that path in the stub or change the drive"));
                }
            }
            ["switch", who, helper, directory, file] if *who != "root" && *who != "0" => {
                if let Some(run) = runs.last_mut() {
                    run.nonroot.push(format!("{who} runs {helper}"));
                    if !run.root_opened { run.faults.push(format!("{who} runs {helper} before / is traversable")); }
                    if !readable_and_runnable_by_others(directory) || !readable_and_runnable_by_others(file) {
                        run.faults.push(format!("{who} runs {helper} from a stage it cannot reach (directory {directory}, helper {file})"));
                    }
                }
            }
            ["launch", helper, directory, file, rest @ ..] if rest.iter().any(|word| IDENTITY_DROPPING_ROWS.contains(word)) => {
                if let Some(run) = runs.last_mut() {
                    let row = rest.iter().find(|word| IDENTITY_DROPPING_ROWS.contains(word)).unwrap();
                    run.nonroot.push(row.to_string());
                    if !run.root_opened { run.faults.push(format!("{row} drops to a nonroot identity before / is traversable")); }
                    if !readable_and_runnable_by_others(directory) || !readable_and_runnable_by_others(file) {
                        run.faults.push(format!("{row} drops to a nonroot identity in a stage it cannot reach (directory {directory}, helper {file} at {helper})"));
                    }
                }
            }
            _ => {}
        }
    }
    runs
}

fn drive_the_ledger(root: &Path) -> String {
    let scratch = resolute::storage::scratch::root().join(format!("drive-reach-{}-{}", std::process::id(), resolute::session::live::new_id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let (tools, inside, helpers, target, temporary) = (scratch.join("tools"), scratch.join("inside"), scratch.join("helpers"), scratch.join("target"), scratch.join("temporary"));
    for directory in [&tools, &inside, &helpers, &target.join("x86_64-unknown-linux-musl/debug"), &temporary] {
        std::fs::create_dir_all(directory).expect("a scratch directory");
    }
    let log = scratch.join("drive.log");
    std::fs::write(&log, "").expect("a drive log");
    executable(&tools.join("podman"), PODMAN);
    executable(&tools.join("cargo"), CARGO);
    executable(&tools.join("cc"), COMPILER);
    executable(&scratch.join("helper"), HELPER);
    executable(&target.join("x86_64-unknown-linux-musl/debug/resolute"), HELPER);
    for name in INSIDE_THE_CONTAINER {
        executable(&inside.join(name), if ["su", "runuser", "setpriv"].contains(&name) { SWITCHER } else { RECORDER });
    }
    let output = Command::new("sh")
        .arg(root.join("ops/verify-escape-ledger-in-containers.sh"))
        .env("PATH", format!("{}:{}", tools.display(), std::env::var("PATH").unwrap_or_default()))
        .env("CARGO_TARGET_DIR", &target)
        .env("TMPDIR", &temporary)
        .env("DRIVE_LOG", &log)
        .env("DRIVE_SCRATCH", &scratch)
        .env("DRIVE_INSIDE", &inside)
        .env("DRIVE_HELPERS", &helpers)
        .env("DRIVE_HELPER", scratch.join("helper"))
        .env_remove("RESOLUTE_TEST_IMAGE")
        .stdin(Stdio::null())
        .output()
        .expect("the ledger aggregate starts");
    let said = std::fs::read_to_string(&log).expect("the drive log");
    let _ = std::fs::remove_dir_all(&scratch);
    println!("{}{}\n{said}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    said
}

fn faults_of(root: &Path) -> (Vec<Run>, Vec<String>) {
    let runs = read_runs(&drive_the_ledger(root));
    let mut faults: Vec<String> = runs.iter().flat_map(|run| run.faults.iter().map(move |fault| format!("{}: {fault}", run.drive))).collect();
    let launched: BTreeSet<&str> = runs.iter().flat_map(|run| run.nonroot.iter().map(String::as_str)).collect();
    for row in IDENTITY_DROPPING_ROWS {
        if !launched.contains(row) { faults.push(format!("no drive launched {row}, so its reachability was not measured")); }
    }
    if !runs.iter().any(|run| run.drive == "verify-sandbox-in-container.sh" && run.nonroot.iter().any(|launch| launch.starts_with("nobody runs "))) {
        faults.push("the sandbox drive never switched to nobody, so the escape ledger's nonroot start was not measured".to_string());
    }
    (runs, faults)
}

#[test]
fn every_container_drive_makes_root_and_its_stage_reachable_before_a_nonroot_helper_starts() {
    let (runs, faults) = faults_of(&crate_root());
    assert!(runs.len() >= 6, "the ledger drives made {} container runs, so the stubs did not carry them to their measurements: {runs:?}", runs.len());
    assert!(faults.is_empty(), "a container drive starts a nonroot helper it has not made reachable, so that measurement aborts before it tests anything:\n{}", faults.join("\n"));
}

fn stub_runs(tag: &str, script: &str) -> (PathBuf, String) {
    let scratch = resolute::storage::scratch::root().join(format!("drive-stub-{tag}-{}-{}", std::process::id(), resolute::session::live::new_id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("inside")).expect("a scratch directory");
    executable(&scratch.join("podman"), PODMAN);
    let log = scratch.join("drive.log");
    std::fs::write(&log, "").expect("a drive log");
    let status = Command::new(scratch.join("podman"))
        .args(["run", "--rm", "image", "sh", "-c", script])
        .env("DRIVE_LOG", &log)
        .env("DRIVE_SCRATCH", scratch.join("container"))
        .env("DRIVE_INSIDE", scratch.join("inside"))
        .stdin(Stdio::null())
        .status()
        .expect("the stub starts");
    let said = format!("{status}\n{}", std::fs::read_to_string(&log).expect("the drive log"));
    (scratch, said)
}

#[test]
fn the_stub_refuses_a_container_script_that_writes_or_enters_outside_its_scratch() {
    let outside = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("drive-outside-{}-{}", std::process::id(), resolute::session::live::new_id()));
    std::fs::create_dir_all(&outside).expect("a directory outside the stub's scratch");
    let written = outside.join("written");
    let entered = outside.join("entered");
    let (kept_scratch, kept) = stub_runs("kept", "echo kept > /tmp/kept; echo dropped 2>/dev/null >/dev/null");
    let kept_file = std::fs::read_to_string(kept_scratch.join("container/tmp/kept"));
    let (write_scratch, write) = stub_runs("write", &format!("echo escaped > {}", written.display()));
    let (enter_scratch, enter) = stub_runs("enter", &format!("cd {} && echo escaped > entered", outside.display()));
    let (escaped_write, escaped_enter) = (written.exists(), entered.exists());
    for scratch in [&kept_scratch, &write_scratch, &enter_scratch, &outside] {
        let _ = std::fs::remove_dir_all(scratch);
    }
    assert_eq!(kept_file.ok().as_deref(), Some("kept\n"), "the control failed: a write to a mapped path did not run inside the scratch: {kept}");
    assert!(!kept.contains("refused"), "the control failed: a write to a mapped path or the null device was refused: {kept}");
    assert!(!escaped_write && write.contains(&format!("refused {}", written.display())), "the stub ran a redirect to {} on the host: {write}", written.display());
    assert!(!escaped_enter && enter.contains(&format!("refused {}", outside.display())), "the stub entered {} on the host and wrote there: {enter}", outside.display());
}

#[test]
fn control_a_mode_that_opens_root_to_others_is_told_from_one_that_does_not() {
    for opens in ["755", "0755", "711", "a+rx", "o+x", "+x", "go+rX", "u+w,o+x"] {
        assert!(traversable_by_others(opens), "{opens} opens / to others and was not seen to");
    }
    for closed in ["570", "750", "u+x", "g+x", "o-x", "a+r", "o=r"] {
        assert!(!traversable_by_others(closed), "{closed} leaves / closed to others and was taken as opening it");
    }
}
