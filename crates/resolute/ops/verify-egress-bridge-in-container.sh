#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}"
SUITES="egress_namespace_gate egress_claim_gate managed_tool_persistence_gate"
IMAGE="${RESOLUTE_TEST_IMAGE:-docker.io/library/python:3.12-slim}"
DOCKER="${RESOLUTE_DOCKER:-podman}"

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

$DOCKER version >/dev/null 2>&1 ||
    die "cannot reach a container runtime with: $DOCKER"

say "Building the binary and the egress suites for $TARGET"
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

PREPARING="resolute-egress-tools-$$"
$DOCKER run --name "$PREPARING" --network host "$IMAGE" \
    sh -c 'apt-get update >/dev/null && apt-get install -y --no-install-recommends git >/dev/null' ||
    { $DOCKER rm -f "$PREPARING" >/dev/null 2>&1; die "git, which the Git tool rows run, could not be installed in $IMAGE."; }
$DOCKER commit "$PREPARING" localhost/resolute-egress-tools >/dev/null
$DOCKER rm -f "$PREPARING" >/dev/null
IMAGE=localhost/resolute-egress-tools

say ""
say "Running the egress suites inside $IMAGE"
say ""

$DOCKER run --rm \
    --privileged \
    -e RESOLUTE_REQUIRE_SANDBOX=1 \
    -v "$STAGE:/t:ro" \
    -v "$STAGE/resolute-cli:$BAKED:ro" \
    -w /work --tmpfs /work:exec --tmpfs /tmp:exec \
    "$IMAGE" \
    sh -c '
        set -eu
        export HOME=/root
        echo "--- resolute doctor, the network egress row"
        /t/resolute doctor 2>&1 | grep -iA2 "network egress" || true
        echo ""
        failed=0
        for suite in '"$SUITES"'; do
            echo "--- $suite"
            if /t/$suite --test-threads=1 --nocapture; then :; else failed=1; fi
        done
        exit $failed
    '

say ""
say "The egress bridge is enforced in a container: a tool had no direct route,"
say "the allowlisted origin was reachable only through the door, and an unlisted"
say "origin was refused there and never dialed."
