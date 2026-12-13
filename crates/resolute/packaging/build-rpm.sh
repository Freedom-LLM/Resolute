#!/bin/sh

set -eu
umask 022

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
DIST="$CRATE/dist"
VERSION="$(cat "$CRATE/VERSION")"
RPM_VERSION="$(printf '%s' "$VERSION" | tr '-' '~')"
RPM_ARCH="${1:-x86_64}"

case "$RPM_ARCH" in
    x86_64|aarch64) ;;
    *)
        printf 'error: architecture must be x86_64 or aarch64, not "%s". An rpm names its architecture the RPM way and carries the musl build only.\n' "$RPM_ARCH" >&2
        exit 1 ;;
esac

. "$CRATE/packaging/artifact.sh"
ARTIFACT="$(artifact_name "$VERSION" "$RPM_ARCH")" || {
    printf 'error: architecture must be x86_64 or aarch64, not "%s".\n' "$RPM_ARCH" >&2
    exit 1
}

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

. "$CRATE/packaging/readback.sh"

command -v rpmbuild >/dev/null 2>&1 ||
    die "rpmbuild not found. Install 'rpm' (Debian) or 'rpm-build' (Fedora/RHEL)."
[ -f "$DIST/$ARTIFACT" ] || die "$DIST/$ARTIFACT does not exist. Run ops/build-release.sh first."
command -v rpm2cpio >/dev/null 2>&1 && command -v cpio >/dev/null 2>&1 ||
    die "rpm2cpio and cpio are needed to read the built package back and compare the binary it carries with the one that was built. Install them."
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

TOP="$(mktemp -d)"
trap 'rm -rf "$TOP"' EXIT INT TERM
mkdir -p "$TOP/BUILD" "$TOP/RPMS" "$TOP/SOURCES" "$TOP/SPECS"

cp "$DIST/$ARTIFACT" "$TOP/SOURCES/resolute"
cp "$DIST/$ARTIFACT.minisig" "$TOP/SOURCES/resolute.minisig"
cp "$CRATE/packaging/apparmor/resolute" "$TOP/SOURCES/resolute.apparmor"
cp "$CRATE/packaging/systemd/resolute.service" "$TOP/SOURCES/"
cp "$CRATE/packaging/systemd/resolute.socket"  "$TOP/SOURCES/"
[ -f "$CRATE/LICENSE" ] ||
    die "$CRATE/LICENSE missing. Resolute ships AGPL-3.0 and a package must carry its license."
[ -f "$CRATE/THIRD-PARTY-LICENSES" ] ||
    die "$CRATE/THIRD-PARTY-LICENSES missing. Run from the repository root: python3 ops/gen_third_party_licenses.py"
cp "$CRATE/LICENSE" "$TOP/SOURCES/LICENSE"
cp "$CRATE/THIRD-PARTY-LICENSES" "$TOP/SOURCES/THIRD-PARTY-LICENSES"

cat > "$TOP/SPECS/resolute.spec" <<EOF
Name:           resolute
Version:        $RPM_VERSION
Release:        1%{?dist}
Summary:        Resolute agentic LLM runtime
License:        AGPL-3.0-only AND OFL-1.1
Source0:        resolute
Source1:        resolute.service
Source2:        resolute.socket
Source3:        LICENSE
Source4:        THIRD-PARTY-LICENSES
Source5:        resolute.minisig
Source6:        resolute.apparmor
BuildArch:      $RPM_ARCH

AutoReqProv:    no

%description
Daemon-first agentic runtime with a single static binary core, an MCP client
and server, and a skill engine. Statically linked against musl, so it has no
runtime dependencies on the host.

The daemon runs as a systemd user service. After installing, run
"resolute setup" to configure it.

%install
install -D -m 0644 %{SOURCE6} %{buildroot}/usr/share/resolute/apparmor/resolute
install -D -m 0755 %{SOURCE0} %{buildroot}/usr/bin/resolute
install -D -m 0644 %{SOURCE5} %{buildroot}/usr/bin/resolute.minisig
install -D -m 0644 %{SOURCE1} %{buildroot}/usr/lib/systemd/user/resolute.service
install -D -m 0644 %{SOURCE2} %{buildroot}/usr/lib/systemd/user/resolute.socket
install -D -m 0644 %{SOURCE3} %{buildroot}/usr/share/licenses/resolute/LICENSE
install -D -m 0644 %{SOURCE4} %{buildroot}/usr/share/licenses/resolute/THIRD-PARTY-LICENSES

%files
%dir /usr/share/resolute
%dir /usr/share/resolute/apparmor
%dir /usr/share/licenses/resolute
/usr/share/resolute/apparmor/resolute
/usr/bin/resolute
/usr/bin/resolute.minisig
/usr/lib/systemd/user/resolute.service
/usr/lib/systemd/user/resolute.socket
%license /usr/share/licenses/resolute/LICENSE
%license /usr/share/licenses/resolute/THIRD-PARTY-LICENSES

%post
EOF
tail -n +2 "$CRATE/packaging/data-root.sh" >> "$TOP/SPECS/resolute.spec"
tail -n +2 "$CRATE/packaging/user-units.sh" >> "$TOP/SPECS/resolute.spec"
tail -n +2 "$CRATE/packaging/apparmor/manage.sh" >> "$TOP/SPECS/resolute.spec"
cat >> "$TOP/SPECS/resolute.spec" <<'EOF'
resolute_profile_install /usr/share/resolute/apparmor/resolute || true
restart_enabled_user_daemons || true
next_steps
echo "Config and data live in $(where_config_and_data_live)."

EOF

{
    printf '%%pre\n'
    tail -n +2 "$CRATE/packaging/stop-daemons.sh"
    cat <<'EOF'
if [ "$1" -ge 2 ]; then
    stop_every_daemon || exit 1
    [ -z "$STOPPED" ] || say_how_to_start_again || true
fi

EOF
    printf '%%preun\n'
    tail -n +2 "$CRATE/packaging/stop-daemons.sh"
    tail -n +2 "$CRATE/packaging/data-root.sh"
    tail -n +2 "$CRATE/packaging/user-units.sh"
    tail -n +2 "$CRATE/packaging/apparmor/manage.sh"
    cat <<'EOF'
if [ "$1" -eq 0 ]; then
    stop_every_daemon removal || exit 1
    echo "Config and data are left in place and are not removed. They live in $(where_config_and_data_live)."
    name_user_units_left_behind || true
fi

EOF
    printf '%%postun\n'
    tail -n +2 "$CRATE/packaging/apparmor/manage.sh"
    cat <<'EOF'
if [ "$1" -eq 0 ]; then
    resolute_profile_remove || exit 1
fi

%changelog
EOF
} >> "$TOP/SPECS/resolute.spec"

rpmbuild --define "_topdir $TOP" \
         --define "_buildhost ${RESOLUTE_BUILD_HOST:-unrecorded}" \
         --define "__os_install_post %{nil}" \
         -bb "$TOP/SPECS/resolute.spec" >/dev/null

mkdir -p "$DIST"
built="$(find "$TOP/RPMS" -name '*.rpm' -type f | head -1)"
[ -n "$built" ] || die "rpmbuild reported success but produced no .rpm."
OUT="$DIST/$(basename "$built" | tr '~' '.')"
cp "$built" "$OUT"

assert_no_build_host "$OUT" "Name        : resolute" rpm -qip "$OUT"
assert_no_build_host "$OUT" "scriptlet" rpm -qp --scripts "$OUT"

UNPACKED="$TOP/unpacked"
mkdir -p "$UNPACKED"
rpm2cpio "$OUT" > "$TOP/payload.cpio" ||
    refuse_package "$OUT" "$(basename "$OUT") could not be unpacked, so the binary it carries cannot be compared with the one that was built."
( cd "$UNPACKED" && cpio -idm --quiet < "$TOP/payload.cpio" ) ||
    refuse_package "$OUT" "$(basename "$OUT") could not be unpacked, so the binary it carries cannot be compared with the one that was built."
cmp -s "$UNPACKED/usr/bin/resolute" "$DIST/$ARTIFACT" ||
    refuse_package "$OUT" "$(basename "$OUT") carries a /usr/bin/resolute that is not $ARTIFACT, the binary that was built and checksummed."
cmp -s "$UNPACKED/usr/bin/resolute.minisig" "$DIST/$ARTIFACT.minisig" ||
    refuse_package "$OUT" "$(basename "$OUT") does not carry $ARTIFACT.minisig as /usr/bin/resolute.minisig, so the binary it installs cannot verify itself."

write_checksum "$OUT"

printf '%s (%s bytes)\n' "$OUT" "$(wc -c < "$OUT")"
