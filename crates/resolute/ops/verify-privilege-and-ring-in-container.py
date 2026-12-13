#!/usr/bin/env python3
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parents[3]
env = os.environ.copy()
env["CARGO_BUILD_JOBS"] = "3"
env["CARGO_PROFILE_DEV_DEBUG"] = "0"
env["CARGO_PROFILE_TEST_DEBUG"] = "0"
target = env.get("CARGO_TARGET_DIR", "")
if not target or not Path(target).is_absolute() or Path(target).resolve().is_relative_to(root):
    raise SystemExit("Set CARGO_TARGET_DIR to the assigned absolute build directory outside this checkout before measuring the sandbox.")
if not shutil.which("podman", path=env.get("PATH")):
    raise SystemExit("Install podman before running the sandbox container measurements.")
compiler = shutil.which("cc", path=env.get("PATH"))
if not compiler:
    raise SystemExit("Install a C compiler with static linking support before running the setuid measurement.")

suite = "a_confined_program_keeps_its_privilege_and_network_bounds_gate"
built = subprocess.run(["cargo", "test", "--test", suite, "--no-run", "--target", "x86_64-unknown-linux-musl", "--message-format=json"], cwd=root, env=env, stdout=subprocess.PIPE, text=True)
executables = []
for line in built.stdout.splitlines():
    try:
        item = json.loads(line)
    except ValueError:
        continue
    if item.get("reason") == "compiler-message":
        print(item["message"].get("rendered", item["message"]["message"]), flush=True)
    if item.get("reason") == "compiler-artifact" and item.get("executable") and item.get("profile", {}).get("test"):
        executables.append(item["executable"])
if built.returncode:
    raise SystemExit(built.returncode)
if len(executables) != 1:
    raise SystemExit("Cargo did not identify exactly one sandbox test executable; no measurements ran.")

image = env.get("RESOLUTE_TEST_IMAGE", "docker.io/library/bash:5")
cases = [
    ("a_setuid_program_cannot_raise_a_fallback_tools_privilege", "setuid control gained privilege; confined program kept uid", False),
    ("a_namespaced_tool_with_no_network_cannot_open_an_io_uring", "a real user namespace refused all three io_uring calls", True),
]
with tempfile.TemporaryDirectory() as temporary:
    stage = Path(temporary)
    stage.chmod(0o755)
    gate = stage / "gate"
    gate.write_bytes(Path(executables[0]).read_bytes())
    gate.chmod(0o755)
    identity = stage / "identity"
    source = root / "crates/resolute/tests/fixtures/identity-probe.c"
    compiled = subprocess.run([compiler, "-static", "-O2", "-o", str(identity), str(source)])
    if compiled.returncode:
        raise SystemExit("The static identity helper did not compile. Install the compiler's static C library, then rerun the container drive.")
    profile = stage / "no-user-namespace.json"
    profile.write_text(json.dumps({"defaultAction": "SCMP_ACT_ALLOW", "syscalls": [{"names": ["unshare"], "action": "SCMP_ACT_ERRNO", "errnoRet": 1}]}))
    for case, measurement, namespaced in cases:
        isolation = ["--privileged"] if namespaced else ["--security-opt", f"seccomp={profile}"]
        command = ["podman", "run", "--rm", "--log-driver=k8s-file", *isolation,
                   "-e", "RESOLUTE_REQUIRE_SANDBOX=1", "-e", "RESOLUTE_SETUID_PROBE=/t/identity", "-v", f"{stage}:/t:ro",
                   "--tmpfs", "/tmp:rw,suid,exec,mode=1777", "-w", "/tmp", image,
                   "/bin/sh", "-c", 'chmod 755 / && exec /t/gate --exact "$1" --nocapture', "sandbox-drive", case]
        measured = subprocess.run(command, cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(measured.stdout, end="", flush=True)
        if measured.returncode:
            raise SystemExit(measured.returncode)
        if "test result: ok. 1 passed;" not in measured.stdout or measurement not in measured.stdout:
            raise SystemExit("The container returned success without the selected sandbox measurement.")
print("The setuid fallback and namespaced io_uring measurements both ran and passed.")
