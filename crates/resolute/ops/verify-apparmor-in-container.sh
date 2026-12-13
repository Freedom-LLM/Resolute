#!/bin/sh
set -eu
CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
command -v podman >/dev/null 2>&1 || {
    echo 'The operator must install podman to measure AppArmor loading without changing the host profile.' >&2
    exit 1
}
: "${CARGO_TARGET_DIR:?Set a private build directory}"
TARGET=x86_64-unknown-linux-musl
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT INT TERM
(cd "$CRATE" && cargo test --no-run --target "$TARGET" --test apparmor_isolation_gate --message-format=json < /dev/null) > "$STAGE/build.json"
EXE="$(sed -n 's/.*"executable":"\([^"]*\/apparmor_isolation_gate-[0-9a-f]*\)".*/\1/p' "$STAGE/build.json" | tail -1)"
test -n "$EXE" && test -x "$EXE"
cp "$EXE" "$STAGE/gate"
chmod 755 "$STAGE" "$STAGE/gate"
podman run --rm --privileged --security-opt apparmor=unconfined \
    -e RESOLUTE_REQUIRE_SANDBOX=1 -e RESOLUTE_APPARMOR_CONTAINER=1 \
    -v "$STAGE:/t:ro" \
    -v "$CRATE/packaging/apparmor:$CRATE/packaging/apparmor:ro" \
    docker.io/library/ubuntu:26.04 sh -ceu '
    apt-get update
    apt-get install -y apparmor
    /t/gate --exact the_kernel_can_load_and_remove_the_profile_in_a_container --nocapture
    '
