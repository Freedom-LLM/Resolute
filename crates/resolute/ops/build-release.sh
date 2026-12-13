#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
DIST="$CRATE/dist"
VERSION="v$(cat "$CRATE/VERSION")"

WITH_GLIBC=no
[ "${1:-}" = "--with-glibc" ] && WITH_GLIBC=yes

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-rust-lld}"

REQUIRED_TARGETS="x86_64-unknown-linux-musl"
BEST_EFFORT_TARGETS="aarch64-unknown-linux-musl"
if [ "$WITH_GLIBC" = "yes" ]; then
    REQUIRED_TARGETS="$REQUIRED_TARGETS x86_64-unknown-linux-gnu"
    BEST_EFFORT_TARGETS="$BEST_EFFORT_TARGETS aarch64-unknown-linux-gnu"
fi
TARGETS="$REQUIRED_TARGETS $BEST_EFFORT_TARGETS"

is_required() {
    for _r in $REQUIRED_TARGETS; do
        [ "$_r" = "$1" ] && return 0
    done
    return 1
}

NOT_BUILT=""
note_not_built() { NOT_BUILT="$NOT_BUILT
  $1 — $2"; }

command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH."

SIGNING_KEY="${RESOLUTE_MINISIGN_PUBKEY:-}"
[ -n "$SIGNING_KEY" ] ||
    die "Set RESOLUTE_MINISIGN_PUBKEY to the public key ops/sign-release.sh will sign this release with: the second line of the .pub file 'minisign -G' wrote. A release checks its own signature, and every skill and agent package it is asked to trust, against the key it was built with. Built without one, 'resolute version --verify' says it cannot verify itself and no package it installs can read as core-verified."
case "$SIGNING_KEY" in
    RW*) ;;
    *) die "RESOLUTE_MINISIGN_PUBKEY is not a minisign public key; one begins with RW. It is the second line of the .pub file, not the file's name and not the secret key." ;;
esac
[ "${#SIGNING_KEY}" -eq 56 ] ||
    die "RESOLUTE_MINISIGN_PUBKEY is ${#SIGNING_KEY} characters and a minisign public key is 56. It is the second line of the .pub file, on its own."
export RESOLUTE_MINISIGN_PUBKEY="$SIGNING_KEY"
NEXT_SIGNING_KEY="${RESOLUTE_MINISIGN_NEXT_PUBKEY:-}"
if [ -n "$NEXT_SIGNING_KEY" ]; then
    case "$NEXT_SIGNING_KEY" in
        RW*) ;;
        *) die "RESOLUTE_MINISIGN_NEXT_PUBKEY must be the next key's public base64 line, beginning with RW." ;;
    esac
    [ "${#NEXT_SIGNING_KEY}" -eq 56 ] || die "RESOLUTE_MINISIGN_NEXT_PUBKEY must contain one 56-character public key."
    [ "$NEXT_SIGNING_KEY" != "$SIGNING_KEY" ] || die "The next signing key must differ from the current key."
fi
export RESOLUTE_MINISIGN_NEXT_PUBKEY="$NEXT_SIGNING_KEY"
PREVIOUS_SIGNING_KEYS="${RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS:-}"
SEEN_SIGNING_KEYS=" $SIGNING_KEY $NEXT_SIGNING_KEY "
for previous_key in $PREVIOUS_SIGNING_KEYS; do
    case "$previous_key" in
        RW*) ;;
        *) die "Every previous signing key must be its public base64 line, beginning with RW." ;;
    esac
    [ "${#previous_key}" -eq 56 ] || die "Every previous signing key must contain 56 characters."
    case "$SEEN_SIGNING_KEYS" in
        *" $previous_key "*) die "The embedded signing-key order must not repeat a key." ;;
    esac
    SEEN_SIGNING_KEYS="$SEEN_SIGNING_KEYS$previous_key "
done
export RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS="$PREVIOUS_SIGNING_KEYS"



RELEASES_ON_GITHUB="https://github.com/Freedom-LLM/Resolute/releases"
RELEASE_LOCATION="${RESOLUTE_RELEASE_BASE_URL:-$RELEASES_ON_GITHUB}"
case "$RELEASE_LOCATION" in
    https://*) ;;
    *) die "RESOLUTE_RELEASE_BASE_URL is set to $RELEASE_LOCATION, which is not an https:// address. A release asks its release location for newer versions only over HTTPS and refuses every other address, so a binary built with it could never update. Set it to the https:// address of the releases page, or unset it for $RELEASES_ON_GITHUB." ;;
esac
export RESOLUTE_RELEASE_BASE_URL="${RELEASE_LOCATION%/}"

. "$CRATE/packaging/artifact.sh"
. "$CRATE/packaging/readback.sh"
. "$CRATE/packaging/toolchain.sh"

artifact_for() {
    artifact_name "$(cat "$CRATE/VERSION")" "$1" || die "No artifact name for target '$1'."
}

assert_static() {
    binary="$1"
    command -v file >/dev/null 2>&1 || command -v ldd >/dev/null 2>&1 ||
        die "Neither file nor ldd is on this host, so nothing here can tell whether $binary is statically linked. A release must not be built where its own checks cannot run."
    if command -v file >/dev/null 2>&1; then
        case "$(file -b "$binary")" in
            *static-pie*|*statically\ linked*) return 0 ;;
            *) die "$binary is not statically linked. The musl build must have zero runtime dependencies." ;;
        esac
    fi
    if command -v ldd >/dev/null 2>&1; then
        ldd "$binary" 2>&1 | grep -q 'not a dynamic executable\|statically linked' ||
            die "$binary is not statically linked."
    fi
}

assert_runs_here() {
    _binary="$1"
    _target="$2"
    case "$_target" in
        "$(uname -m)"-*) ;;
        *) say "  not run here: $_target is not this machine's architecture"; return 0 ;;
    esac
    _said="$("$_binary" --version 2>&1)" ||
        die "$_binary was built for this machine and does not run on it ($_said). A release must not ship a binary its own build host cannot start."
    case "$_said" in
        *"$(cat "$CRATE/VERSION")"*) say "  runs: $_said" ;;
        *) die "$_binary answers '$_said' to --version and this tree is $VERSION." ;;
    esac
}

assert_carries_key() {
    _binary="$1"
    _target="$2"
    grep -aqF -- "$SIGNING_KEY" "$_binary" ||
        die "$_binary does not carry the signing key it was built with, so a release made from it could not verify itself or any package it is asked to trust."
    grep -aqF -- "$RESOLUTE_RELEASE_BASE_URL" "$_binary" ||
        die "$_binary does not carry the release location it was built with, so it would ask somewhere else for its updates."
    case "$_target" in
        "$(uname -m)"-*) ;;
        *) return 0 ;;
    esac
    _said="$("$_binary" version --verify 2>&1 || true)"
    case "$_said" in
        *"No signature file found"*) say "  carries the signing key" ;;
        *) die "$_binary answers 'version --verify' before it is signed with: $_said. A binary that carries its key answers that no signature is beside it yet." ;;
    esac
}

assert_no_build_paths() {
    command -v strings >/dev/null 2>&1 ||
        die "strings is not on this host, so nothing here can read what paths $1 carries. A release must not be built where its own checks cannot run."
    _read="$(mktemp)"
    strings -n 6 "$1" > "$_read" 2>/dev/null ||
        { rm -f "$_read"; die "strings could not read $1, so whether it names its build host is unknown."; }
    _lines=$(wc -l < "$_read")
    [ "$_lines" -ge 1000 ] && grep -qF resolute "$_read" ||
        { rm -f "$_read"; die "strings read $_lines line(s) out of $1 and none naming resolute, so what it read is not this binary."; }
    _bad=0
    for _prefix in "${CARGO_HOME:-$HOME/.cargo}" "$HOME" "$ROOT"; do
        [ -n "$_prefix" ] || continue
        _n=$(grep -cF "$_prefix" "$_read" || true)
        [ "${_n:-0}" -eq 0 ] || {
            say "  $_n occurrence(s) of $_prefix"
            _bad=$((_bad + _n))
        }
    done
    _who=$(id -un 2>/dev/null || printf '%s' "${USER:-}")
    case "$_who" in
        ""|you|user|op|g|gm|anyone|operator)
            die "this build runs as '$_who', which is one of the placeholder names the \
home-shaped path check treats as an example rather than a machine. Every path naming \
this host would be excused. Build as another user." ;;
    esac
    _n=$(grep -E "(^|[^A-Za-z0-9_])(/home/|/Users/|/root/)[A-Za-z0-9._-]+/" "$_read" |
        grep -cvE "/home/(you|user|op|g|gm|anyone|operator)/" || true)
    [ "${_n:-0}" -eq 0 ] || {
        say "  $_n home-shaped path(s) from no variable this script knows"
        _bad=$((_bad + _n))
    }
    rm -f "$_read"
    [ "$_bad" -eq 0 ] ||
        die "$1 carries $_bad path(s) naming the machine it was built on. \
The remapping did not cover them; a release must not name its build host."
}

mkdir -p "$DIST"
say "Resolute $VERSION"
assert_pinned_toolchain "$CRATE/Dockerfile"
say ""

"$CRATE/ops/build-dashboard.sh"
( cd "$ROOT" && git rev-parse --verify --quiet HEAD >/dev/null ) ||
    die "$ROOT is not a git checkout with a commit, so whether the dashboard just rebuilt \
is the one committed cannot be told. Build a release from a clone of the repository."
if ! ( cd "$ROOT" && git diff --quiet HEAD -- crates/resolute/assets/dashboard ); then
    die "the dashboard the source builds is not the dashboard this tree carries. \
crates/resolute/assets/dashboard changed when it was rebuilt from dashboard/, so the \
binary would embed a bundle no committed source produces. Commit the rebuilt bundle."
fi
( cd "$ROOT" && git diff --quiet HEAD ) ||
    die "$ROOT has changes that are not committed, so the source archive a release ships \
would not be the source its binaries were built from. Commit them or build from a clean clone."
SOURCE_ARCHIVE="resolute-$(cat "$CRATE/VERSION")-source.tar.gz"
rm -f "$DIST/$SOURCE_ARCHIVE" "$DIST/$SOURCE_ARCHIVE.sha256"
( cd "$ROOT" && git archive --format=tar.gz --prefix="resolute-$(cat "$CRATE/VERSION")/" -o "$DIST/$SOURCE_ARCHIVE" HEAD ) ||
    die "the source archive could not be written. A release offers its complete source beside \
its binaries, as the GNU AGPL asks, so nothing was built without it."
write_checksum "$DIST/$SOURCE_ARCHIVE"
say "  $DIST/$SOURCE_ARCHIVE"
say ""

target_installed() {
    rustup target list --installed 2>/dev/null | grep -qx "$1" && return 0
    target_sysroot="$(rustc --print sysroot 2>/dev/null)" || return 1
    [ -n "$target_sysroot" ] && [ -d "$target_sysroot/lib/rustlib/$1/lib" ]
}

for target in $TARGETS; do
    name="$(artifact_for "$target")"
    rm -f "$DIST/$name" "$DIST/$name.sha256" "$DIST/$name.minisig"

    if ! target_installed "$target"; then
        is_required "$target" &&
            die "Target '$target' is not installed. Run: rustup target add $target"
        note_not_built "$target" "the Rust target is not installed (rustup target add $target)"
        say "Skipping $target — target not installed"
        continue
    fi

    say "Building $target"
    remap="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
    remap="$remap --remap-path-prefix=$ROOT=/build"
    sysroot="$(rustc --print sysroot)" ||
        die "rustc could not name its sysroot, so the paths of its standard library sources cannot be remapped. Check the toolchain with rustup show."
    commit="$(rustc -vV | sed -n 's/^commit-hash: //p')"
    remap="$remap --remap-path-prefix=$sysroot/lib/rustlib/src/rust=/rustc/$commit"
    log="$(mktemp)"
    messages="$(mktemp)"
    if ! ( cd "$CRATE" && RUSTFLAGS="${RUSTFLAGS:-} $remap" \
             cargo build --release --locked --target "$target" --bin resolute \
             --message-format=json-render-diagnostics ) >"$messages" 2>"$log"
    then
        rm -f "$messages"
        if is_required "$target"; then
            cat "$log" >&2
            rm -f "$log"
            die "The build of required target '$target' failed."
        fi
        reason="$(grep -m1 -E 'failed to find tool|^error(\[|:)' "$log" |
                  sed 's/^warning: [^:]*: //' | cut -c1-160)"
        [ -n "$reason" ] || reason="the build failed and printed no error line"
        say "  could not build $target — $reason"
        note_not_built "$target" "$reason"
        rm -f "$log"
        continue
    fi
    rm -f "$log"

    built="$(built_by_cargo "$messages")"
    rm -f "$messages"
    [ -n "$built" ] || die "cargo reported success and named no resolute binary it built for $target, so which file is this build's is not known."
    [ -f "$built" ] || die "cargo reported success but $built does not exist."

    assert_no_build_paths "$built"

    case "$target" in
        *-musl) assert_static "$built" ;;
    esac

    assert_runs_here "$built" "$target"

    assert_carries_key "$built" "$target"

    cp "$built" "$DIST/$name"
    chmod 0755 "$DIST/$name"

    write_checksum "$DIST/$name"
    say "  $DIST/$name  ($(wc -c < "$DIST/$name") bytes)"
done

say ""
if [ -n "$NOT_BUILT" ]; then
    say "NOT BUILT — these targets produced no artifact:$NOT_BUILT"
    say ""
    say "ARM64 is experimental and best-effort, so this is not a failed release."
    say "It IS a release with fewer artifacts than the download page may offer."
    say ""
fi
say "Artifacts in $DIST. Signing belongs to the release process; these are unsigned."
