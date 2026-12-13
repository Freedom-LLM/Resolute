#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/containers.rs"]
mod containers;

use std::path::{Path, PathBuf};
use std::process::Command;

const ALPINE: &str = "docker.io/library/alpine:latest";
const DEBIAN: &str = "docker.io/library/debian:stable-slim";
const VERSION: &str = "1.0.0";
const ARTIFACT: &str = "resolute-v1.0.0-x86_64-linux-musl";
const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

const FAKE_CURL: &str = r#"#!/bin/sh
out=""; url=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
echo "FETCHED $url" >> /tmp/fetched
name="${url##*/}"
[ -f "/release/$name" ] || exit 22
cp "/release/$name" "$out"
"#;

const FAKE_MINISIGN: &str = "#!/bin/sh\necho 'Signature and comment signature verified'\necho \"Trusted comment: Resolute resolute-v1.0.0-$(uname -m)-linux-musl\"\nexit 0\n";

struct Stage {
    root: PathBuf,
    runtime: PathBuf,
    half: String,
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write(path: &Path, body: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    std::fs::write(path, body).expect("a file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("a mode");
}

fn staged(tag: &str, half: &str) -> Option<Stage> {
    let runtime = match containers::a_runtime_that_runs_an_image(ALPINE, containers::A_PROBE_ANSWERS_WITHIN) {
        Ok(runtime) => runtime,
        Err(unanswered) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &unanswered.why, "this gate on a host with podman that answers");
            return None;
        }
    };
    let root = resolute::storage::scratch::root().join(format!("installer-lacks-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let script = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("install/install.sh")).expect("the installer");
    let rendered = script.replace("FL_MINISIGN_PUBKEY=\"__FL_MINISIGN_PUBKEY__\"", &format!("FL_MINISIGN_PUBKEY=\"{KEY}\""));
    write(&root.join("src/install.sh"), &rendered, 0o755);
    write(&root.join("fake/curl"), FAKE_CURL, 0o755);
    write(&root.join("fake/minisign"), FAKE_MINISIGN, 0o755);
    let binary = format!("#!/bin/sh\ncase \"$1\" in --version) echo 'resolute {VERSION}' ;; *) echo \"resolute $*\" ;; esac\n");
    write(&root.join("release").join(ARTIFACT), &binary, 0o755);
    write(&root.join("release").join(format!("{ARTIFACT}.minisig")), "untrusted comment: new signature\n", 0o644);
    let digest = Command::new("sha256sum").arg(root.join("release").join(ARTIFACT)).output().expect("sha256sum runs");
    let digest = String::from_utf8_lossy(&digest.stdout).split_whitespace().next().expect("a digest").to_string();
    write(&root.join("release").join(format!("{ARTIFACT}.sha256")), &format!("{digest}  {ARTIFACT}\n"), 0o644);
    Some(Stage { root, runtime, half: half.to_string() })
}

fn in_container(stage: &Stage, image: &str, extra: &[&str], script: &str) -> Option<String> {
    let mut args: Vec<String> = vec!["run".into(), "--rm".into()];
    for (from, to) in [("src", "/src"), ("fake", "/fake"), ("release", "/release")] {
        args.push("-v".into());
        args.push(format!("{}:{to}:ro", stage.root.join(from).display()));
    }
    args.extend(extra.iter().map(|s| s.to_string()));
    args.extend([image.to_string(), "sh".into(), "-c".into(), script.to_string()]);
    let said = match containers::bounded(Command::new(&stage.runtime).args(&args), containers::A_STEP_ANSWERS_WITHIN) {
        Ok(answered) => answered.said,
        Err(why) => {
            enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, &stage.half, &why, "this gate on a host with podman that answers");
            return None;
        }
    };
    println!("--- {image}\n{said}");
    Some(said)
}

const ENV: &str = "RESOLUTE_BASE_URL=https://release.invalid RESOLUTE_VERSION=v1.0.0 RESOLUTE_INSTALL_AS_ROOT=1";

#[test]
fn a_wget_that_cannot_hold_a_download_to_https_is_named_before_anything_is_fetched() {
    let Some(stage) = staged("busybox-wget", "the installer on a machine whose only downloader is BusyBox wget") else { return };
    let Some(said) = in_container(&stage, ALPINE, &[], &format!("{ENV} sh /src/install.sh; echo EXIT=$?")) else { return };
    assert!(!said.contains("EXIT=0"), "the control failed: the install went through with no usable downloader:\n{said}");
    assert!(
        !said.contains("Download failed") && !said.contains("Could not determine the latest"),
        "on a machine whose wget cannot refuse a download that leaves HTTPS, the installer blamed the download instead of the tool:\n{said}"
    );
    assert!(said.contains("curl") && said.contains("apk add curl"), "the installer does not say what to install:\n{said}");
}

#[test]
fn a_machine_with_neither_curl_nor_wget_is_told_either_will_do() {
    let Some(stage) = staged("no-downloader", "the installer on a machine with neither curl nor wget") else { return };
    let Some(said) = in_container(&stage, DEBIAN, &[], &format!("{ENV} sh /src/install.sh; echo EXIT=$?")) else { return };
    assert!(!said.contains("EXIT=0"), "the control failed: the install went through with no downloader:\n{said}");
    assert!(said.contains("curl") && said.contains("wget") && said.contains("apt install curl"), "a machine with neither downloader is not told that curl (or wget) is what is missing and how to get it:\n{said}");
}

#[test]
fn a_missing_minisign_is_named_before_the_release_is_downloaded() {
    let Some(stage) = staged("no-minisign", "the installer on a machine without minisign") else { return };
    let Some(said) = in_container(&stage, ALPINE, &[], &format!("PATH=/fake-curl:$PATH; mkdir -p /fake-curl && cp /fake/curl /fake-curl/curl; {ENV} sh /src/install.sh; echo EXIT=$?; echo FETCHES=$(grep -c {ARTIFACT} /tmp/fetched 2>/dev/null || echo 0)")) else { return };
    assert!(said.contains("minisign") && !said.contains("EXIT=0"), "the control failed: the install did not stop on the missing minisign:\n{said}");
    assert!(said.contains("FETCHES=0"), "the installer downloaded the release before it found that it has no way to verify it:\n{said}");
}

#[test]
fn a_full_disk_leaves_no_partial_binary_beside_the_install() {
    let Some(stage) = staged("full-disk", "the installer on a full disk") else { return };
    let Some(said) = in_container(
        &stage,
        ALPINE,
        &["--tmpfs", "/inst:size=1m"],
        "RESOLUTE_INSTALL_SOURCED=1 . /src/install.sh; set +e; head -c 4000000 /dev/zero > /tmp/big; (place_binary /tmp/big /inst/resolute v1.0.0 \"$(sha256sum /tmp/big | cut -d' ' -f1)\"); echo EXIT=$?; echo LEFT=$(ls /inst)",
    ) else { return };
    assert!(said.contains("Nothing was replaced") && !said.contains("EXIT=0"), "the control failed: a copy onto a full disk did not stop:\n{said}");
    let left = said.lines().find_map(|line| line.strip_prefix("LEFT=")).map(str::trim).unwrap_or("unknown");
    assert!(left.is_empty(), "a copy that ran out of space left a partial binary beside the install: {left}\n{said}");
}

#[test]
fn an_unset_home_is_said_in_words_and_does_not_stop_an_install_given_a_directory() {
    let Some(stage) = staged("no-home", "the installer with HOME unset") else { return };
    let fakes = "mkdir -p /fb && cp /fake/curl /fake/minisign /fb/ && PATH=/fb:$PATH";
    let Some(bare) = in_container(&stage, ALPINE, &[], &format!("{fakes}; unset HOME; {ENV} sh /src/install.sh; echo EXIT=$?")) else { return };
    assert!(!bare.contains("parameter not set") && !bare.contains("unbound variable"), "with HOME unset the installer dies on a shell error instead of saying what it needs:\n{bare}");
    assert!(bare.contains("HOME") && bare.contains("RESOLUTE_INSTALL_DIR") && !bare.contains("EXIT=0"), "with HOME unset the installer does not say to set HOME or RESOLUTE_INSTALL_DIR:\n{bare}");
    let Some(given) = in_container(&stage, ALPINE, &[], &format!("{fakes}; unset HOME; mkdir -p /opt/rb; {ENV} RESOLUTE_INSTALL_DIR=/opt/rb sh /src/install.sh; echo EXIT=$?; ls /opt/rb")) else { return };
    assert!(given.contains("Installed /opt/rb/resolute") && !given.contains("parameter not set"), "with HOME unset and RESOLUTE_INSTALL_DIR given, the install did not go through:\n{given}");
}

#[test]
fn the_path_hint_is_written_for_the_shell_the_operator_logs_in_with() {
    let Some(stage) = staged("path-hint", "the installer's PATH hint") else { return };
    let Some(said) = in_container(
        &stage,
        ALPINE,
        &[],
        "RESOLUTE_INSTALL_SOURCED=1 . /src/install.sh; INSTALL_DIR=/opt/rb; for s in /bin/sh /usr/bin/fish /bin/tcsh; do SHELL=$s; echo \"== $s\"; warn_if_not_on_path 2>&1; done",
    ) else { return };
    let part = |shell: &str| said.split(&format!("== {shell}")).nth(1).unwrap_or_default().split("== ").next().unwrap_or_default().to_string();
    assert!(part("/bin/sh").contains("export PATH=\"/opt/rb:$PATH\""), "the control failed: a POSIX shell is not given `export`:\n{said}");
    assert!(part("/usr/bin/fish").contains("fish_add_path /opt/rb"), "a fish user is told to type `export`, which fish does not take:\n{said}");
    assert!(part("/bin/tcsh").contains("setenv PATH"), "a csh user is told to type `export`, which csh does not take:\n{said}");
}

#[test]
fn a_signature_that_cannot_be_replaced_does_not_stay_beside_the_new_binary() {
    let half = "the installer when the old signature cannot be replaced";
    let Some(stage) = staged("stale-signature", half) else { return };
    if let Some(why) = containers::why_a_non_root_shell_will_not_run(&stage.runtime, DEBIAN, containers::NOBODY, &[]) {
        enforcement::may_stand_down(enforcement::REQUIRE_PACKAGES, half, &why, containers::RUN_IT_WHERE);
        return;
    }
    let Some(said) = in_container(
        &stage,
        DEBIAN,
        &[],
        &format!(
            "useradd -m op >/dev/null 2>&1; mkdir -p /opt/rb && echo 'old binary' > /opt/rb/resolute && echo 'untrusted comment: old signature' > /opt/rb/resolute.minisig && chmod 0444 /opt/rb/resolute.minisig && chown -R op /opt/rb && chown root /opt/rb/resolute.minisig; mkdir -p /fb && cp /fake/curl /fake/minisign /fb/; su op -s /bin/sh -c 'PATH=/fb:$PATH {ENV} RESOLUTE_INSTALL_DIR=/opt/rb sh /src/install.sh'; echo EXIT=$?; echo SIG=$(cat /opt/rb/resolute.minisig 2>&1); echo BIN=$(head -c 40 /opt/rb/resolute)"
        ),
    ) else { return };
    assert!(said.contains("SIG=") && said.contains("BIN="), "the control failed: the install did not run to the end:\n{said}");
    let old_binary = said.contains("BIN=old binary");
    let old_signature = said.contains("SIG=untrusted comment: old signature");
    assert!(
        !(old_signature && !old_binary),
        "the new binary was installed and the old binary's signature was left beside it, so `resolute version --verify` checks the new binary against the wrong signature:\n{said}"
    );
}

#[test]
fn a_temporary_directory_that_cannot_be_made_is_said_with_the_way_round_it() {
    let Some(stage) = staged("read-only-tmp", "the installer with no writable temporary directory") else { return };
    let run = |extra: &str| {
        in_container(
            &stage,
            ALPINE,
            &["--read-only", "--read-only-tmpfs=false", "--tmpfs", "/opt/rb", "--tmpfs", "/scratch"],
            &format!("mkdir -p /opt/rb/fb && cp /fake/curl /fake/minisign /opt/rb/fb/; PATH=/opt/rb/fb:$PATH {ENV} RESOLUTE_INSTALL_DIR=/opt/rb {extra} sh /src/install.sh; echo EXIT=$?"),
        )
    };
    let Some(stuck) = run("") else { return };
    assert!(!stuck.contains("EXIT=0"), "the control failed: the install went through with no writable temporary directory:\n{stuck}");
    assert!(stuck.contains("TMPDIR") && stuck.contains("/tmp"), "with /tmp read-only the installer stops on mktemp's own words and does not say where it tried or to set TMPDIR:\n{stuck}");
    let Some(round) = run("TMPDIR=/scratch") else { return };
    assert!(round.contains("Installed /opt/rb/resolute"), "with TMPDIR pointed at a writable directory the install did not go through:\n{round}");
}
