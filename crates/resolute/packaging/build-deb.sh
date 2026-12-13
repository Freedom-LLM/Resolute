#!/bin/sh

set -eu
umask 022

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
DIST="$CRATE/dist"
VERSION="$(cat "$CRATE/VERSION")"
DEB_ARCH="${1:-amd64}"

case "$VERSION" in
    *-*) DEB_VERSION="$(printf '%s' "$VERSION" | tr 'A-Z' 'a-z' | tr '-' '~')-1" ;;
    *)   DEB_VERSION="$VERSION-1" ;;
esac

case "$DEB_ARCH" in
    amd64|arm64) ;;
    *)
        printf 'error: architecture must be amd64 or arm64, not "%s". A deb names its architecture the Debian way and carries the musl build only.\n' "$DEB_ARCH" >&2
        exit 1 ;;
esac

. "$CRATE/packaging/artifact.sh"
ARTIFACT="$(artifact_name "$VERSION" "$DEB_ARCH")" || {
    printf 'error: architecture must be amd64 or arm64, not "%s".\n' "$DEB_ARCH" >&2
    exit 1
}

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

. "$CRATE/packaging/readback.sh"

command -v dpkg-deb >/dev/null 2>&1 || die "dpkg-deb not found. Install the 'dpkg' package."
[ -f "$DIST/$ARTIFACT" ] || die "$DIST/$ARTIFACT does not exist. Run ops/build-release.sh first."
[ -f "$DIST/$ARTIFACT.sha256" ] ||
    die "$DIST/$ARTIFACT has no checksum beside it, so it was not written by ops/build-release.sh and what it is has not been checked. Run ops/build-release.sh."
( cd "$DIST" && sha256sum -c --status "$ARTIFACT.sha256" ) ||
    die "$DIST/$ARTIFACT no longer matches the checksum written when it was built, so it changed after the build. Nothing was packaged."
[ -f "$DIST/$ARTIFACT.minisig" ] ||
    die "$DIST/$ARTIFACT has no signature beside it. Run ops/sign-release.sh before packaging: the package carries the binary's signature as /usr/bin/resolute.minisig, which 'resolute version --verify' reads, and a package made before signing installs a binary that cannot verify itself."
[ -n "${RESOLUTE_MINISIGN_PUBKEY:-}" ] ||
    die "Set RESOLUTE_MINISIGN_PUBKEY to the release public key before packaging."
VERIFIER="${RESOLUTE_PACKAGE_VERIFIER:-${CARGO_TARGET_DIR:-$CRATE/target}/debug/resolute-release-verifier}"
[ -x "$VERIFIER" ] ||
    die "The trusted release verifier is missing. Build it from the trusted checkout with cargo build --bin resolute-release-verifier, or set RESOLUTE_PACKAGE_VERIFIER to that trusted build."
"$VERIFIER" "$DIST/$ARTIFACT" "$DIST/$ARTIFACT.minisig" ||
    die "$DIST/$ARTIFACT does not verify against the release public key set, or its signer was revoked. Nothing was packaged. Obtain the matching signature from an unrevoked release signer."

ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT INT TERM
chmod 0755 "$ROOT"

mkdir -p "$ROOT/DEBIAN" \
         "$ROOT/usr/bin" \
         "$ROOT/usr/lib/systemd/user" \
         "$ROOT/usr/share/doc/resolute"

install -D -m 0644 "$CRATE/packaging/apparmor/resolute" "$ROOT/usr/share/resolute/apparmor/resolute"

install -m 0755 "$DIST/$ARTIFACT" "$ROOT/usr/bin/resolute"
install -m 0644 "$DIST/$ARTIFACT.minisig" "$ROOT/usr/bin/resolute.minisig"
install -m 0644 "$CRATE/packaging/systemd/resolute.service" "$ROOT/usr/lib/systemd/user/resolute.service"
install -m 0644 "$CRATE/packaging/systemd/resolute.socket"  "$ROOT/usr/lib/systemd/user/resolute.socket"
[ -f "$CRATE/LICENSE" ] ||
    die "$CRATE/LICENSE missing. Resolute ships AGPL-3.0 and a package must carry its license."
[ -f "$CRATE/THIRD-PARTY-LICENSES" ] ||
    die "$CRATE/THIRD-PARTY-LICENSES missing. Run from the repository root: python3 ops/gen_third_party_licenses.py"
install -m 0644 "$CRATE/THIRD-PARTY-LICENSES" \
        "$ROOT/usr/share/doc/resolute/THIRD-PARTY-LICENSES"
{
    cat "$CRATE/LICENSE"
    printf '\n\n%s\n%s\n\n' \
        "================================================================" \
        "Third-party notices for the code compiled into this binary."
    cat "$CRATE/THIRD-PARTY-LICENSES"
} > "$ROOT/usr/share/doc/resolute/copyright"
chmod 0644 "$ROOT/usr/share/doc/resolute/copyright"

cat > "$ROOT/DEBIAN/control" <<EOF
Package: resolute
Version: $DEB_VERSION
Section: utils
Priority: optional
Maintainer: Freedom LLM <security@freedomllm.ai>
Architecture: $DEB_ARCH
Installed-Size: $(du -sk --exclude=DEBIAN "$ROOT" | cut -f1)
Description: Resolute agentic LLM runtime
 Daemon-first agentic runtime with a single static binary core, an MCP client
 and server, and a skill engine. Statically linked against musl, so it has no
 runtime dependencies on the host.
 .
 The daemon runs as a systemd user service. After installing, run
 "resolute setup" to configure it.
EOF

{
    printf '#!/bin/sh\nset -e\n'
    tail -n +2 "$CRATE/packaging/data-root.sh"
    tail -n +2 "$CRATE/packaging/user-units.sh"
    tail -n +2 "$CRATE/packaging/apparmor/manage.sh"
    cat <<'EOF'
if [ "$1" = "configure" ]; then
    resolute_profile_install /usr/share/resolute/apparmor/resolute || true
    restart_enabled_user_daemons || true
    next_steps
    echo "Config and data live in $(where_config_and_data_live)."
fi
exit 0
EOF
} > "$ROOT/DEBIAN/postinst"

{
    printf '#!/bin/sh\nset -e\n'
    tail -n +2 "$CRATE/packaging/stop-daemons.sh"
    tail -n +2 "$CRATE/packaging/data-root.sh"
    tail -n +2 "$CRATE/packaging/user-units.sh"
    tail -n +2 "$CRATE/packaging/apparmor/manage.sh"
    cat <<'EOF'
case "$1" in
    upgrade)
        stop_every_daemon
        [ -z "$STOPPED" ] || say_how_to_start_again || true
        ;;
    remove|deconfigure)
        stop_every_daemon removal
        resolute_profile_remove
        echo "Config and data are preserved and are not removed. They live in $(where_config_and_data_live)."
        name_user_units_left_behind || true
        ;;
esac
exit 0
EOF
} > "$ROOT/DEBIAN/prerm"

{
    printf '#!/bin/sh\nset -e\n'
    tail -n +2 "$CRATE/packaging/stop-daemons.sh"
    cat <<'EOF'
case "$1" in
    upgrade)
        stop_every_daemon
        [ -z "$STOPPED" ] || say_how_to_start_again || true
        ;;
esac
exit 0
EOF
} > "$ROOT/DEBIAN/preinst"

chmod 0755 "$ROOT/DEBIAN/postinst" "$ROOT/DEBIAN/prerm" "$ROOT/DEBIAN/preinst"

mkdir -p "$DIST"
OUT="$DIST/resolute_$(printf '%s' "$DEB_VERSION" | tr '~' '.')_${DEB_ARCH}.deb"
if command -v fakeroot >/dev/null 2>&1; then
    fakeroot dpkg-deb --build "$ROOT" "$OUT" >/dev/null
else
    dpkg-deb --root-owner-group --build "$ROOT" "$OUT" >/dev/null
fi

assert_no_build_host "$OUT" "Package: resolute" dpkg-deb --info "$OUT"

UNPACKED="$ROOT/unpacked"
dpkg-deb -x "$OUT" "$UNPACKED" ||
    refuse_package "$OUT" "$(basename "$OUT") could not be unpacked, so the binary it carries cannot be compared with the one that was built."
cmp -s "$UNPACKED/usr/bin/resolute" "$DIST/$ARTIFACT" ||
    refuse_package "$OUT" "$(basename "$OUT") carries a /usr/bin/resolute that is not $ARTIFACT, the binary that was built and checksummed."
cmp -s "$UNPACKED/usr/bin/resolute.minisig" "$DIST/$ARTIFACT.minisig" ||
    refuse_package "$OUT" "$(basename "$OUT") does not carry $ARTIFACT.minisig as /usr/bin/resolute.minisig, so the binary it installs cannot verify itself."

write_checksum "$OUT"

printf '%s (%s bytes)\n' "$OUT" "$(wc -c < "$OUT")"
