#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}"
SUITES="plugin_egress_gate a_plugin_gets_its_approved_confinement_gate a_new_plugin_installs_and_answers_gate"
IMAGE="${RESOLUTE_TEST_IMAGE:-docker.io/library/python:3.12-slim}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

test_executable() {
    _suite="$1"
    _listing="$(mktemp)"
    ( cd "$CRATE" && cargo test --no-run --target "$TARGET" --test "$_suite" --message-format=json ) > "$_listing" ||
        { rm -f "$_listing"; die "the $_suite suite did not build for $TARGET. A suite that did not build has no binary to run, and a binary left from an earlier build is not this tree."; }
    _exe="$(sed -n 's/.*"executable":"\([^"]*\/'"$_suite"'-[0-9a-f]*\)".*/\1/p' "$_listing" | tail -1)"
    rm -f "$_listing"
    [ -n "$_exe" ] && [ -x "$_exe" ] ||
        die "cargo built $_suite for $TARGET and did not say where the binary is."
    printf '%s\n' "$_exe"
}

command -v podman >/dev/null 2>&1 ||
    die "podman not found. It is the only way to reach a host that grants both namespaces from here."

say "Building the binary and $SUITES for $TARGET"
( cd "$CRATE" && cargo build --target "$TARGET" --bin resolute >/dev/null )

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT INT TERM

for suite in $SUITES; do
    built="$(test_executable "$suite")"
    say "  $suite: $built"
    cp "$built" "$STAGE/$suite"
done

BAKED="$BUILT/$TARGET/debug/resolute"
[ -x "$BAKED" ] || die "$BAKED is missing"
cp "$BAKED" "$STAGE/resolute-cli"
cp "$BUILT/$TARGET/debug/resolute" "$STAGE/resolute"
chmod 755 "$STAGE"/*
cp "$CRATE/ops/plugin-sdk-requirements.txt" "$STAGE/plugin-sdk-requirements.txt"
mkdir "$STAGE/wheels"
while read -r digest address; do
    [ -n "$digest" ] || continue
    wheel="$STAGE/wheels/${address##*/}"
    curl -fsSL --proto '=https' -o "$wheel" "$address" ||
        die "$address could not be fetched on this host. The container installs the MCP Python SDK without an index, so every wheel in ops/plugin-sdk-wheels.txt must be fetched here first; check this host's access to files.pythonhosted.org."
    printf '%s  %s\n' "$digest" "$wheel" | sha256sum -c --quiet - ||
        die "$address did not match the sha256 that ops/plugin-sdk-wheels.txt pins for it, so it was not staged. A maintainer regenerates that file and ops/plugin-sdk-requirements.txt together when the SDK moves."
done < "$CRATE/ops/plugin-sdk-wheels.txt"

say ""
say "Running $SUITES inside $IMAGE, privileged"
say ""

podman run --rm \
    --log-driver=k8s-file \
    --privileged \
    -e RESOLUTE_REQUIRE_SANDBOX=1 \
    -v "$STAGE:/t:ro" \
    -v "$STAGE/resolute-cli:$BAKED:ro" \
    -w /work --tmpfs /work:exec --tmpfs /tmp:exec \
    "$IMAGE" \
    sh -c '
        set -eu
        export HOME=/root
        if [ -w /sys/fs/cgroup/cgroup.subtree_control ] &&
           [ -z "$(cat /sys/fs/cgroup/cgroup.subtree_control)" ]; then
            mkdir -p /sys/fs/cgroup/init
            echo $$ > /sys/fs/cgroup/init/cgroup.procs
            echo "+cpu +memory +pids" > /sys/fs/cgroup/cgroup.subtree_control
            echo "delegated: $(cat /sys/fs/cgroup/cgroup.subtree_control)"
        fi
        mkdir -p /kernel-control-alias
        mount --bind /sys/fs/cgroup /kernel-control-alias
        failed=0
        for suite in '"$SUITES"'; do
            if [ "$suite" = a_new_plugin_installs_and_answers_gate ]; then
                python3 -m pip install --quiet --disable-pip-version-check --no-index --find-links /t/wheels --require-hashes --only-binary=:all: --target /work/sdk -r /t/plugin-sdk-requirements.txt ||
                    { echo "error: the pinned MCP Python SDK in ops/plugin-sdk-requirements.txt could not be installed in the container, so the confined plugin row was not measured. A maintainer regenerates that file (every package pinned with ==, every wheel with its sha256) when the image or the SDK moves." >&2; failed=1; continue; }
                PYTHONPATH=/work/sdk RESOLUTE_REQUIRE_PACKAGES=1 /t/$suite --test-threads=1 --nocapture --exact a_new_plugins_tool_is_called_in_a_session_from_its_confined_install || failed=1
            else
                /t/$suite --test-threads=1 --nocapture || failed=1
            fi
        done
        exit $failed
    '

say ""
say "A plugin's declared network permission is enforced: one declaring \`full\`"
say "reached an allowlisted origin through the door and was refused an unlisted"
say "one there, and one declaring \`none\` was stopped by the syscall filter -"
say "which is a different answer from having no route, and reads as one."

say "The full-filesystem plugin kept its private process view and could not change"
say "its delegated process ceiling through the cgroup control mount or its bind alias."

say "A plugin made by \`resolute plugins new\` was started confined in a session from its install, and its tool answered the model."
