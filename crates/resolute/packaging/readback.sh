#!/bin/sh

refuse_package() {
    _artifact="$1"
    shift
    rm -f "$_artifact" "$_artifact.sha256"
    printf 'error: %s\n' "$*" >&2
    printf '       The package has been deleted; nothing is left in dist/ for the signer to find.\n' >&2
    exit 1
}

read_back() {
    _artifact="$1"
    _proof="$2"
    shift 2
    _label="$(basename "$_artifact")"
    if ! _read="$("$@" 2>&1)"; then
        refuse_package "$_artifact" "$_label could not be read back. '$*' failed:
$_read
       A package that cannot be read back cannot be checked, and an unchecked package does not ship."
    fi
    printf '%s\n' "$_read" | grep -qF -- "$_proof" ||
        refuse_package "$_artifact" "$_label read back without '$_proof' in it, so what '$*' printed is not this package:
$_read"
    printf '%s\n' "$_read"
}

assert_no_build_host() {
    _artifact="$1"
    _label="$(basename "$_artifact")"
    _text="$(read_back "$@")" || exit 1
    _bad=""
    for _needle in "$(hostname 2>/dev/null)" "$(uname -n 2>/dev/null)" \
                   "${USER:-}" "${LOGNAME:-}" "${HOME:-}" "${CARGO_HOME:-}"; do
        [ -n "$_needle" ] || continue
        [ "${#_needle}" -gt 2 ] || continue
        printf '%s' "$_text" | grep -qF -- "$_needle" && _bad="$_bad $_needle"
    done
    printf '%s' "$_text" | grep -qE '(^|[^A-Za-z0-9_])(/home/|/Users/|/root/)[A-Za-z0-9._-]+/' &&
        _bad="$_bad <home-shaped-path>"
    [ -z "$_bad" ] ||
        refuse_package "$_artifact" "$_label names the machine it was built on:$_bad
       A package must not carry the build host. Override the field or remap the path."
}

write_checksum() {
    _dir="$(dirname "$1")"
    _name="$(basename "$1")"
    ( cd "$_dir" && sha256sum "$_name" > "$_name.sha256" ) ||
        { printf 'error: could not write a checksum for %s\n' "$_name" >&2; exit 1; }
    ( cd "$_dir" && sha256sum -c --status "$_name.sha256" ) ||
        { printf 'error: the checksum written for %s does not verify against it\n' "$_name" >&2; exit 1; }
}
