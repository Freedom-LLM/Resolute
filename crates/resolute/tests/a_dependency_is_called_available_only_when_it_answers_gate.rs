#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn executable(path: &Path, body: &str) {
    std::fs::write(path, body).expect("a stub");
    let mut mode = std::fs::metadata(path).expect("metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(path, mode).expect("executable");
}

fn host_tool(name: &str) -> PathBuf {
    let found = Command::new("sh").args(["-c", &format!("command -v {name}")]).output().expect("sh runs");
    assert!(found.status.success(), "{name} is not on this host, so this gate cannot stage the installer's world");
    PathBuf::from(String::from_utf8_lossy(&found.stdout).trim())
}

struct Host {
    tools: PathBuf,
}

impl Host {
    fn with_podman(answers: bool) -> Self {
        let tools = resolute::storage::scratch::root().join(format!(
            "deps-answers-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&tools);
        std::fs::create_dir_all(&tools).expect("a tools directory");
        for tool in ["id", "awk", "cut", "tail"] {
            std::os::unix::fs::symlink(host_tool(tool), tools.join(tool)).expect("a tool");
        }
        executable(&tools.join("apt-get"), "#!/bin/sh\nexit 0\n");
        executable(&tools.join("sudo"), "#!/bin/sh\nexec \"$@\"\n");
        executable(&tools.join("git"), "#!/bin/sh\necho 'git version 2.43.0'\n");
        executable(&tools.join("git-lfs"), "#!/bin/sh\necho 'git-lfs/3.4.1'\n");
        executable(&tools.join("jupyter"), ANSWERING_JUPYTER);
        let podman = match answers {
            true => "#!/bin/sh\necho 'host: stub'\n".to_string(),
            false => "#!/bin/sh\necho 'Error: cannot connect to the Podman socket' >&2\nexit 125\n".to_string(),
        };
        executable(&tools.join("podman"), &podman);
        Self { tools }
    }

    fn run(&self) -> String {
        let output = Command::new("/bin/sh")
            .arg(crate_root().join("install/deps.sh"))
            .env_clear()
            .env("PATH", &self.tools)
            .env("EDITOR", "vi")
            .stdin(Stdio::null())
            .output()
            .expect("the dependency installer starts");
        let body = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        println!("exit: {:?}\n{body}", output.status.code());
        body
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tools);
    }
}

const ANSWERING_JUPYTER: &str = "#!/bin/sh\ncase \"$1\" in\n  kernelspec) printf 'Available kernels:\\n  python3    /usr/share/jupyter/kernels/python3\\n' ;;\nesac\nexit 0\n";

fn available_line(said: &str) -> String {
    said.lines().find(|line| line.trim_start().starts_with("available:")).unwrap_or_default().to_string()
}

#[test]
fn control_a_container_runtime_that_answers_is_called_available() {
    let said = Host::with_podman(true).run();
    assert!(said.contains("container runtime: podman answers"), "{said}");
    assert!(available_line(&said).contains("podman"), "the control failed: an answering runtime is not listed as available:\n{said}");
}

#[test]
fn a_container_runtime_that_does_not_answer_is_not_called_available() {
    let said = Host::with_podman(false).run();
    assert!(
        !available_line(&said).contains("podman") && !said.contains("already installed\ncontainer"),
        "podman is on PATH and does not answer, and the installer listed it as available, so the Orchestrate tool reads as ready and is not:\n{said}"
    );
    assert!(
        said.contains("installed and not answering: podman (Error: cannot connect to the Podman socket)"),
        "the installer did not say the runtime is there and silent, or why:\n{said}"
    );
}

#[test]
fn the_container_sandbox_drive_does_not_claim_a_check_it_does_not_make() {
    let script = reads::must_read(&crate_root().join("ops/verify-sandbox-in-container.sh"));
    let doctor_is_unchecked = script.lines().any(|line| line.contains("resolute doctor") && line.contains("|| true"));
    assert!(doctor_is_unchecked, "the control failed: the drive no longer prints the doctor rows unchecked, so this reading is stale");
    assert!(
        !script.contains("doctor sandbox rows green"),
        "the drive says its acceptance bar is the doctor rows green, and it pipes doctor through `|| true` and never checks them"
    );
}

#[test]
fn jupyter_on_path_without_nbconvert_or_a_kernel_is_not_called_ready() {
    for (stub, lacking) in [
        ("#!/bin/sh\ncase \"$1\" in\n  nbconvert) exit 1 ;;\nesac\nexit 0\n", "nbconvert does not answer"),
        ("#!/bin/sh\ncase \"$1\" in\n  kernelspec) echo 'Available kernels:' ;;\nesac\nexit 0\n", "no python3 kernel"),
    ] {
        let host = Host::with_podman(true);
        executable(&host.tools.join("jupyter"), stub);
        let said = host.run();
        assert!(!available_line(&said).contains("jupyter"), "a jupyter that cannot run a notebook was called available:\n{said}");
        assert!(said.contains(lacking) && said.contains("failed:") && said.contains("jupyter"), "the installer did not say what the Notebook tool lacks:\n{said}");
    }
    let host = Host::with_podman(true);
    let said = host.run();
    assert!(available_line(&said).contains("jupyter"), "the control: a jupyter that answers both is available:\n{said}");
}

#[test]
fn apt_is_asked_for_fresh_package_lists_before_anything_is_installed() {
    let host = Host::with_podman(true);
    let asked = host.tools.join("apt-asked");
    executable(&host.tools.join("apt-get"), &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", asked.display()));
    std::fs::remove_file(host.tools.join("git")).unwrap();
    let said = host.run();
    let calls = reads::absent_or_read(&asked);
    let first = calls.lines().next().unwrap_or_default().to_string();
    assert!(calls.lines().any(|line| line.starts_with("install")), "the control: nothing was installed, so the order was not measured: {calls:?}\n{said}");
    assert_eq!(first, "update", "apt installed before its package lists were refreshed: {calls:?}");
}

#[test]
fn a_machine_that_lacks_nothing_is_not_asked_for_root_or_a_package_refresh() {
    let host = Host::with_podman(true);
    let asked = host.tools.join("sudo-asked");
    executable(&host.tools.join("sudo"), &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexec \"$@\"\n", asked.display()));
    let said = host.run();
    assert!(said.contains("git: already installed") && said.contains("git-lfs: already installed") && said.contains("jupyter: already installed"), "the control: something was found missing, so no install was skipped: {said}");
    let calls = reads::absent_or_read(&asked);
    assert_eq!(calls, "", "a run with nothing to install asked sudo for: {calls:?}\n{said}");
    std::fs::remove_file(host.tools.join("git")).unwrap();
    let needed = host.run();
    let calls = reads::absent_or_read(&asked);
    assert!(calls.lines().next() == Some("apt-get update") && calls.lines().any(|line| line.starts_with("apt-get install")), "the control: a run with something to install did not refresh and install through sudo: {calls:?}\n{needed}");
}

#[test]
fn a_program_installed_here_is_said_to_be_installed_not_given_a_status_word() {
    let host = Host::with_podman(true);
    let git = host.tools.join("git");
    std::fs::remove_file(&git).unwrap();
    std::os::unix::fs::symlink(host_tool("chmod"), host.tools.join("chmod")).expect("chmod for the installed stub");
    executable(
        &host.tools.join("apt-get"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in install) printf '#!/bin/sh\\necho git version 2.43.0\\n' > '{0}'; chmod 755 '{0}' ;; esac\nexit 0\n",
            git.display()
        ),
    );
    let said = host.run();
    assert!(said.contains("Installing git"), "the control failed: git was not installed here, so nothing was measured:\n{said}");
    assert!(said.lines().any(|line| line == "git: installed"), "a program installed here is not said to be installed:\n{said}");
    assert!(!said.contains(": OK"), "a program installed here is reported with a status word:\n{said}");
}

#[test]
fn a_machine_without_git_lfs_is_offered_it_because_sharing_a_project_needs_it() {
    let host = Host::with_podman(true);
    let asked = host.tools.join("sudo-asked");
    executable(&host.tools.join("sudo"), &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexec \"$@\"\n", asked.display()));
    let present = host.run();
    assert!(present.contains("git-lfs: already installed"), "the control: a git-lfs on PATH is not found:\n{present}");
    std::fs::remove_file(host.tools.join("git-lfs")).unwrap();
    let lacking = host.run();
    let calls = reads::absent_or_read(&asked);
    assert!(calls.lines().any(|line| line == "apt-get install -y git-lfs"), "a machine without git-lfs was not offered it: {calls:?}\n{lacking}");
    assert!(lacking.contains("failed:") && lacking.contains("git-lfs"), "a git-lfs that did not land is not reported as failed:\n{lacking}");
}
