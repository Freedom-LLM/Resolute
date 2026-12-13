#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
TAG="${RESOLUTE_BUILD_IMAGE_TAG:-resolute-build-image-check}"
VERSION="$(cat "$CRATE/VERSION")"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v podman >/dev/null 2>&1 ||
    die "podman not found. Building the image is the only way to answer whether \
someone with nothing but this repository can build the product."

say "Building $CRATE/Dockerfile"
podman build -f "$CRATE/Dockerfile" -t "$TAG" "$ROOT" ||
    die "the build image does not build the product, so building from source as \
the documentation describes does not work."

STAGE="$(mktemp -d)"
CONTAINER=""
cleanup() {
    if [ -n "$CONTAINER" ]; then
        podman rm "$CONTAINER" >/dev/null 2>&1 || true
    fi
    rm -rf "$STAGE"
}
trap cleanup EXIT INT TERM

CONTAINER="$(podman create "$TAG")"
podman cp "$CONTAINER:/build/target/$TARGET/release/resolute" "$STAGE/resolute" ||
    die "the image built and carries no binary at target/$TARGET/release/resolute."
chmod +x "$STAGE/resolute"

say "Running what it built"
REPORTED="$("$STAGE/resolute" --version)" ||
    die "the binary the image built does not run. A build that reports success and \
produces something that cannot start is worse than one that fails."

case "$REPORTED" in
    *"$VERSION"*) say "$REPORTED" ;;
    *) die "the binary reports '$REPORTED' and this tree is $VERSION." ;;
esac

command -v file >/dev/null 2>&1 || command -v ldd >/dev/null 2>&1 ||
    die "Neither file nor ldd is on this host, so nothing here can tell whether the binary the image built is statically linked. A build image must not be verified where its own checks cannot run."
if command -v file >/dev/null 2>&1; then
    case "$(file -b "$STAGE/resolute")" in
        *static-pie*|*statically\ linked*) say "statically linked" ;;
        *) die "the binary the image built is not statically linked." ;;
    esac
else
    case "$(ldd "$STAGE/resolute" 2>&1 || true)" in
        *"statically linked"*|*"not a dynamic executable"*) say "statically linked" ;;
        *) die "the binary the image built is not statically linked." ;;
    esac
fi

ROWS="$(grep -v '^[[:space:]]*$' "$CRATE/ops/MUSL_LIB_ROWS")" ||
    die "$CRATE/ops/MUSL_LIB_ROWS names no library test, so nothing here measures the $TARGET build's C library. Whoever emptied it names the rows again."
COUNT="$(printf '%s\n' "$ROWS" | wc -l | tr -d ' ')"
say "Running the $COUNT library rows of ops/MUSL_LIB_ROWS in the $TARGET build"
RAN="$(podman run --rm -e RESOLUTE_REQUIRE_SANDBOX=1 "$TAG" \
    cargo test --release --locked --target "$TARGET" --lib -- --exact $ROWS 2>&1)" ||
    die "a library row of ops/MUSL_LIB_ROWS fails in the $TARGET build, so the release binary's C library does not do what the suite measured on the development build (the birth-time row: the release binary's project identities rest on a reader nothing measured). Whoever owns the failing row fixes the code it measures. The test said:
$RAN"
for ROW in $ROWS; do
    case "$RAN" in
        *"test $ROW ... ok"*) ;;
        *) die "the row $ROW of ops/MUSL_LIB_ROWS did not run in the $TARGET build, so nothing here measured it. Whoever renamed or removed that test names it again in ops/MUSL_LIB_ROWS. It said:
$RAN" ;;
    esac
done
case "$RAN" in
    *"test result: ok. $COUNT passed"*) say "the $TARGET build passes the $COUNT library rows of ops/MUSL_LIB_ROWS" ;;
    *) die "the $TARGET build did not pass exactly the $COUNT library rows of ops/MUSL_LIB_ROWS, so what ran is not what the list names. Whoever edited the list makes each row one exact test name. It said:
$RAN" ;;
esac

say "The build image builds the product and what it builds runs."
