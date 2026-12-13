#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
SOURCE="$ROOT/dashboard"
EMBEDDED="$CRATE/assets/dashboard"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ -d "$SOURCE" ] ||
    die "$SOURCE does not exist. The binary embeds a compiled web bundle, and the \
source it is compiled from travels with it."

command -v npm >/dev/null 2>&1 ||
    die "npm is not on PATH. The binary embeds a compiled web bundle, so building a \
release needs Node and npm. Install Node 22 or later, or build a binary that carries \
the bundle already in $EMBEDDED with cargo build."

if [ ! -d "$SOURCE/node_modules" ]; then
    printf 'Installing the dashboard dependencies\n'
    ( cd "$SOURCE" && npm ci --ignore-scripts ) ||
        die "npm ci failed in $SOURCE. It installs the exact versions package-lock.json \
pins and needs a registry it can reach."
fi

printf 'Building the dashboard\n'
( cd "$SOURCE" && ./node_modules/.bin/tsc -b ) ||
    die "the dashboard did not type-check."

INCOMING="$(mktemp -d)"
trap 'rm -rf "$INCOMING"' EXIT INT TERM
( cd "$SOURCE" && ./node_modules/.bin/vite build --outDir "$INCOMING" --emptyOutDir ) ||
    die "the dashboard did not build."

for required in index.html assets/index.js assets/index.css; do
    [ -f "$INCOMING/$required" ] ||
        die "the build produced no $required, so replacing the embedded bundle would \
leave the binary unable to compile."
done
built_count="$(find "$INCOMING" -type f | wc -l)"
[ "$built_count" -gt 0 ] || die "the build produced no files."

replaceable() {
    [ -d "$EMBEDDED" ] || return 1
    find "$EMBEDDED" -type d ! -writable | grep -q . && return 1
    find "$EMBEDDED" -type f ! -writable | grep -q . && return 1
    return 0
}

if replaceable; then
    ( cd "$INCOMING" && find . -type d -exec mkdir -p "$EMBEDDED/{}" \; ) ||
        die "the bundle's directories could not be made under $EMBEDDED."
    ( cd "$INCOMING" && find . -type f -exec cp {} "$EMBEDDED/{}" \; ) ||
        die "the bundle's files could not be written into $EMBEDDED."
    ( cd "$EMBEDDED" && find . -type f | while read -r held; do
        [ -f "$INCOMING/$held" ] || rm -f "$held"
    done )
else
    OUTGOING="$EMBEDDED.outgoing.$$"
    if [ -e "$EMBEDDED" ]; then
        mv "$EMBEDDED" "$OUTGOING" ||
            die "$EMBEDDED cannot be replaced or written by this account. The bundle already \
there is untouched, so the binary still compiles; run this from an account that owns it."
    fi
    mkdir -p "$EMBEDDED" && cp -R "$INCOMING/." "$EMBEDDED/" ||
        die "the built bundle could not be placed at $EMBEDDED."
    rm -rf "$OUTGOING" 2>/dev/null ||
        printf 'note: %s holds the bundle this build replaced, is read by nothing, and could not be removed from this account. Remove it with the account that owns it.\n' "$OUTGOING" >&2
fi
owner="$(id -u)"
{ find "$EMBEDDED" -type f -user "$owner" -exec chmod 0664 {} + &&
    find "$EMBEDDED" -type d -user "$owner" -exec chmod 2775 {} +; } 2>/dev/null ||
    printf 'note: the group could not be given write on every file of %s from this account, so another account that rebuilds the bundle may be refused there. The account that owns those files runs: chmod -R g+w %s\n' "$EMBEDDED" "$EMBEDDED" >&2
shipped_count="$(find "$EMBEDDED" -type f | wc -l)"
[ "$shipped_count" -eq "$built_count" ] ||
    die "the build produced $built_count file(s) and $EMBEDDED holds $shipped_count, so what is embedded is not the build."
( cd "$INCOMING" && find . -type f | while read -r held; do
    cmp -s "$held" "$EMBEDDED/$held" || { printf 'error: %s in %s is not the file the build produced.\n' "$held" "$EMBEDDED" >&2; exit 1; }
done ) || exit 1

printf 'Embedded bundle in %s\n' "$EMBEDDED"
