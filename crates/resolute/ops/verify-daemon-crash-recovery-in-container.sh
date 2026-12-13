#!/bin/sh
set -eu
CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}"
IMAGE="${RESOLUTE_TEST_IMAGE:-docker.io/library/bash:5}"
command -v podman >/dev/null 2>&1 || { printf '%s\n' 'podman is required to measure daemon crash recovery with writable cgroup delegation'; exit 1; }
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT INT TERM
(cd "$CRATE" && cargo build --target "$TARGET" --bin resolute < /dev/null)
(cd "$CRATE" && cargo test --no-run --target "$TARGET" --test a_daemon_stop_leaves_no_session_tool_running_gate --message-format=json < /dev/null) > "$STAGE/build.json"
EXE="$(sed -n 's/.*"executable":"\([^"]*\/a_daemon_stop_leaves_no_session_tool_running_gate-[0-9a-f]*\)".*/\1/p' "$STAGE/build.json" | tail -1)"
test -n "$EXE" && test -x "$EXE"
cp "$EXE" "$STAGE/gate"
cp "$BUILT/$TARGET/debug/resolute" "$STAGE/resolute"
chmod 755 "$STAGE" "$STAGE/gate" "$STAGE/resolute"
run_container() {
    podman run --rm --privileged --cgroupns=host --pid=private --network=none \
    -e RESOLUTE_REQUIRE_SANDBOX=1 \
    -e RESOLUTE_RECOVERY_GATE="${RESOLUTE_RECOVERY_GATE:-a_recorded_cgroup_from_a_killed_daemon}" \
    -v /sys/fs/cgroup:/sys/fs/cgroup:rw \
    -v "$STAGE:/t:ro" \
    -v "$STAGE/resolute:$BUILT/$TARGET/debug/resolute:ro" \
    --tmpfs /tmp --tmpfs /work -w /work "$IMAGE" \
    sh -c 'set -eu; export HOME=/root; if [ ! -x /bin/bash ]; then ln -s "$(command -v bash)" /bin/bash; fi; exec /t/gate "$RESOLUTE_RECOVERY_GATE" --test-threads=1 --nocapture'
}
run_status=0
if [ -n "${RESOLUTE_CONTAINER_LOCK:-}" ]; then
    { flock 9 && run_container 9<&-; } 9< "$RESOLUTE_CONTAINER_LOCK" > "$STAGE/run.log" 2>&1 || run_status=$?
else
    run_container > "$STAGE/run.log" 2>&1 || run_status=$?
fi
cat "$STAGE/run.log"
test "$run_status" -eq 0
grep -q 'test result: ok. 1 passed;' "$STAGE/run.log"
printf 'Daemon tool recovery measured in a writable cgroup container: %s\n' "${RESOLUTE_RECOVERY_GATE:-a_recorded_cgroup_from_a_killed_daemon}"
