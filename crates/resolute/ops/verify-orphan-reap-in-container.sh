#!/bin/sh
set -eu
CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}"
IMAGE="${RESOLUTE_TEST_IMAGE:-docker.io/library/bash:5}"
command -v podman >/dev/null 2>&1 || { printf '%s\n' 'podman is required to measure namespace containment without a delegated cgroup'; exit 1; }
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT INT TERM
(cd "$CRATE" && cargo build --target "$TARGET" --bin resolute)
(cd "$CRATE" && cargo test --no-run --target "$TARGET" --test a_daemon_stop_leaves_no_session_tool_running_gate --message-format=json) > "$STAGE/build.json"
EXE="$(sed -n 's/.*"executable":"\([^"]*\/a_daemon_stop_leaves_no_session_tool_running_gate-[0-9a-f]*\)".*/\1/p' "$STAGE/build.json" | tail -1)"
test -n "$EXE" && test -x "$EXE"
cp "$EXE" "$STAGE/gate"
cp "$BUILT/$TARGET/debug/resolute" "$STAGE/resolute"
chmod 755 "$STAGE" "$STAGE/gate" "$STAGE/resolute"
podman run --rm --privileged --cgroupns=host \
    -e RESOLUTE_REQUIRE_SANDBOX=1 \
    -v /sys/fs/cgroup:/sys/fs/cgroup:ro \
    -v "$STAGE:/t:ro" \
    -v "$STAGE/resolute:$BUILT/$TARGET/debug/resolute:ro" \
    --tmpfs /tmp --tmpfs /work -w /work "$IMAGE" \
    sh -c 'set -eu; export HOME=/root; if [ ! -x /bin/bash ]; then ln -s "$(command -v bash)" /bin/bash; fi; /t/gate children_after_their_tool_already_exited --test-threads=1 --nocapture'
printf '%s\n' 'Completed-root session and daemon stops measured in a namespace-capable container with its cgroup filesystem read-only.'
