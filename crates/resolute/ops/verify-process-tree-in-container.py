#!/usr/bin/env python3
import json
import os
from pathlib import Path
import subprocess
import shutil
import tempfile

root = Path(__file__).resolve().parents[3]
env = os.environ.copy()
env["CARGO_BUILD_JOBS"] = "8"
target = env.get("CARGO_TARGET_DIR", "")
if not target or not Path(target).is_absolute() or Path(target).resolve().is_relative_to(root):
    raise SystemExit("Set CARGO_TARGET_DIR to the assigned absolute build directory outside this checkout before measuring this gate.")
if not shutil.which("podman", path=env.get("PATH")):
    raise SystemExit("podman is required to measure this gate. Install the container runtime before running it.")
image = "localhost/resolute-attack-tools"
available = subprocess.run(["podman", "image", "exists", image], cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
if available.returncode:
    raise SystemExit("The attack-tools container image is unavailable. Run sh crates/resolute/ops/verify-escape-ledger-in-containers.sh to prepare it and measure both gates.")
command = ["cargo", "test", '--lib', "--no-run", "--target", "x86_64-unknown-linux-musl", "--message-format=json"]
built = subprocess.run(command, cwd=root, env=env, stdout=subprocess.PIPE, text=True)
if built.returncode:
    for line in built.stdout.splitlines():
        try:
            item = json.loads(line)
        except ValueError:
            continue
        if item.get("reason") == "compiler-message":
            print(item["message"].get("rendered", item["message"]["message"]), flush=True)
    raise SystemExit(built.returncode)
executables = []
for line in built.stdout.splitlines():
    try:
        item = json.loads(line)
    except ValueError:
        continue
    if item.get("reason") == "compiler-artifact" and item.get("executable") and item.get("profile", {}).get("test"):
        executables.append(item["executable"])
if len(executables) != 1:
    raise SystemExit("cargo did not identify exactly one test executable")
with tempfile.TemporaryDirectory() as stage:
    executable = Path(stage) / "gate"
    executable.write_bytes(Path(executables[0]).read_bytes())
    executable.chmod(0o755)
    Path(stage).chmod(0o755)
    measured = subprocess.run([
        "podman", "run", "--rm", "--privileged", "--log-driver=k8s-file",
        "-e", "RESOLUTE_REQUIRE_SANDBOX=1", "-v", f"{stage}:/t:ro",
        "--tmpfs", "/tmp", "-w", "/tmp", image,
        "/bin/sh", "-c", 'chmod 755 / && exec /t/gate --exact "$1" --nocapture', "sandbox-drive", 'sandbox::run::process_tree_runtime::process_tree_preserves_operator_identity_and_only_the_bind_capability',
    ], cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(measured.stdout, end="", flush=True)
    if measured.returncode == 0 and "test result: ok. 1 passed;" not in measured.stdout:
        raise SystemExit("the container did not measure the selected gate")
raise SystemExit(measured.returncode)
