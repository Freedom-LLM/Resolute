#!/bin/sh
set -eu

kind="$1"
expected="$2"
installed_root="${3:-}"
canonical_sha256=0d96a4ff68ad6d4b6f1f30f713b18d5184912ba8dd389f86aa7710db079abcb0
canonical_bytes=34523
canonical_origin='GNU upstream AGPL-3.0 plaintext'
case "$kind" in
    deb) notice="$installed_root/usr/share/doc/resolute/copyright"; third="$installed_root/usr/share/doc/resolute/THIRD-PARTY-LICENSES" ;;
    rpm) notice="$installed_root/usr/share/licenses/resolute/LICENSE"; third="$installed_root/usr/share/licenses/resolute/THIRD-PARTY-LICENSES" ;;
    *) printf 'FAIL unknown package kind: %s\n' "$kind"; exit 1 ;;
esac

failed=0
scratch_notice="$(mktemp)"
trap 'rm -f "$scratch_notice"' EXIT HUP INT TERM
if [ -f "$expected/LICENSE" ] && [ -r "$expected/LICENSE" ]; then
    source_digest="$(sha256sum "$expected/LICENSE")"
    if [ "${source_digest%% *}" != "$canonical_sha256" ]; then
        printf 'FAIL shipped LICENSE is not canonical AGPL-3.0; restore exact text from %s, do not regenerate the pin from this file\n' "$canonical_origin"
        failed=1
    fi
else
    printf 'FAIL shipped LICENSE missing or unreadable; restore canonical AGPL-3.0 from %s\n' "$canonical_origin"
    failed=1
fi
if [ -f "$notice" ] && [ -r "$notice" ]; then
    if [ "$kind" = deb ]; then
        head -c "$canonical_bytes" "$notice" > "$scratch_notice"
        installed_digest="$(sha256sum "$scratch_notice")"
    else
        installed_digest="$(sha256sum "$notice")"
    fi
    if [ "${installed_digest%% *}" = "$canonical_sha256" ]; then
        printf 'PASS installed canonical AGPL-3.0 %s sha256=%s bytes=%s\n' "$notice" "$canonical_sha256" "$canonical_bytes"
    else
        printf 'FAIL installed AGPL text %s is not canonical AGPL-3.0; install exact text from %s\n' "$notice" "$canonical_origin"
        failed=1
    fi
else
    printf 'FAIL installed AGPL text %s missing or unreadable; preserve it under installer policy\n' "$notice"
    failed=1
fi
if [ "$kind" = deb ] && [ -f "$notice" ] && [ -r "$notice" ] && [ -f "$expected/LICENSE" ] && [ -r "$expected/LICENSE" ] && [ -f "$expected/THIRD-PARTY-LICENSES" ] && [ -r "$expected/THIRD-PARTY-LICENSES" ]; then
    {
        cat "$expected/LICENSE"
        printf '\n\n%s\n%s\n\n' \
            "================================================================" \
            "Third-party notices for the code compiled into this binary."
        cat "$expected/THIRD-PARTY-LICENSES"
    } > "$scratch_notice"
    combined_digest="$(sha256sum "$scratch_notice")"
    installed_digest="$(sha256sum "$notice")"
    if [ "${installed_digest%% *}" = "${combined_digest%% *}" ]; then
        printf 'PASS installed copyright composition is exactly LICENSE, separator and third-party notices\n'
    else
        printf 'FAIL installed copyright composition differs; restore exact LICENSE, separator and third-party notices without inserted or appended text\n'
        failed=1
    fi
fi
if [ ! -f "$expected/THIRD-PARTY-LICENSES" ] || [ ! -r "$expected/THIRD-PARTY-LICENSES" ]; then
    printf 'FAIL expected third-party notices missing or unreadable; restore the attribution input\n'
    exit 1
fi
third_digest="$(sha256sum "$expected/THIRD-PARTY-LICENSES")"
if [ ! -e "$third" ]; then
    printf 'FAIL installed third-party notices %s missing; preserve the claimed notice path\n' "$third"
    failed=1
elif [ -f "$third" ] && [ -r "$third" ]; then
    installed_digest="$(sha256sum "$third")"
    if [ "${installed_digest%% *}" = "${third_digest%% *}" ]; then
        printf 'PASS installed third-party notices %s\n' "$third"
    else
        printf 'FAIL installed third-party notices %s changed; preserve the claimed notice path\n' "$third"
        failed=1
    fi
else
    printf 'FAIL installed third-party notices %s missing, unreadable or changed; preserve the claimed notice path\n' "$third"
    failed=1
fi
exit "$failed"
