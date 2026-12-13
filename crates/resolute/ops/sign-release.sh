#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
DIST="$CRATE/dist"
SECRET_KEY="${RESOLUTE_SECRET_KEY:-$HOME/.minisign/resolute.key}"
RELEASES_ON_GITHUB="https://github.com/Freedom-LLM/Resolute/releases"
RELEASE_BASE_URL="${RESOLUTE_RELEASE_BASE_URL:-$RELEASES_ON_GITHUB}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v minisign >/dev/null 2>&1 ||
    die "minisign not found. Install it (Debian: apt install minisign) — it is the whole signing mechanism."
[ -d "$DIST" ] || die "$DIST does not exist. Run ops/build-release.sh first."
[ -f "$SECRET_KEY" ] ||
    die "No signing key at $SECRET_KEY. Generate one with 'minisign -G -s $SECRET_KEY', or set RESOLUTE_SECRET_KEY."
case "$RELEASE_BASE_URL" in
    https://*) ;;
    *) die "RESOLUTE_RELEASE_BASE_URL is set to $RELEASE_BASE_URL, which is not an https:// address. The installer and the updater download only over HTTPS and refuse every other address, so a release published there could not be installed or updated from. Set it to the https:// address of the releases page, or unset it for $RELEASES_ON_GITHUB." ;;
esac
RELEASE_BASE_URL="${RELEASE_BASE_URL%/}"

[ -f "$CRATE/VERSION" ] || die "No VERSION file at $CRATE/VERSION, so which release these artifacts belong to is unknown."
RELEASE_VERSION="$(tr -d '\r\n' < "$CRATE/VERSION")"
[ -n "$RELEASE_VERSION" ] || die "$CRATE/VERSION is empty. An empty latest.txt sends every installer resolving 'latest' to a URL with no version in it."
PACKAGE_VERSION="$(printf '%s' "$RELEASE_VERSION" | tr 'A-Z' 'a-z' | tr '-' '.')"
RPM_VERSION="$(printf '%s' "$RELEASE_VERSION" | tr '-' '.')"

PUBDIR="$(mktemp -d)"
trap 'rm -rf "$PUBDIR"' EXIT INT TERM
PUBFILE="$PUBDIR/resolute.pub"

minisign -Q -R -s "$SECRET_KEY" -p "$PUBFILE" >/dev/null 2>&1 ||
    die "Could not derive the public key from $SECRET_KEY. If the key has a password, minisign will have prompted for it."

PUBKEY="$(sed -n '2p' "$PUBFILE")"
[ -n "$PUBKEY" ] || die "Derived an empty public key from $SECRET_KEY."

say "Signing with public key:"
say "  $PUBKEY"
say ""

signed_with_this_key() {
    minisign -V -m "$1" -x "$1.minisig" -P "$PUBKEY" >/dev/null 2>&1
}

signed=0
for artifact in "$DIST"/*; do
    case "$artifact" in
        *.sha256|*.minisig|*/install.sh|*/latest.txt) continue ;;
    esac
    [ -f "$artifact" ] || continue

    name="$(basename "$artifact")"
    case "$name" in
        "resolute-v$RELEASE_VERSION-"*|"resolute_${PACKAGE_VERSION}-"*|"resolute-$RPM_VERSION-"*|"resolute-$RELEASE_VERSION-source.tar.gz") ;;
        *) die "$DIST holds $name, which is not an artifact of $RELEASE_VERSION. Signing it would publish it with this release; move it out of $DIST." ;;
    esac
    [ -f "$artifact.sha256" ] ||
        die "$name has no checksum beside it, so it was not written by ops/build-release.sh or packaging/, and what it is has not been checked. Build it with those scripts."
    ( cd "$DIST" && sha256sum -c --status "$name.sha256" ) ||
        die "$name no longer matches the checksum written when it was built, so it changed after the build. Refusing to sign it."

    ( cd "$DIST" && sha256sum "$name" > "$name.sha256" )

    done_to_it="signed"
    if [ -f "$artifact.minisig" ] && signed_with_this_key "$artifact"; then
        done_to_it="signature kept"
    else
        rm -f "$artifact.minisig"
        minisign -S -s "$SECRET_KEY" -m "$artifact" \
            -t "Resolute $name" >/dev/null ||
            die "Signing failed for $name."
    fi

    if [ -n "${RESOLUTE_REVOCATIONS_FILE:-}" ]; then
        command -v python3 >/dev/null 2>&1 || die "python3 is needed to attach signed key-revocation metadata."
        python3 - "$RESOLUTE_REVOCATIONS_FILE" "$artifact.minisig" "$PUBKEY" <<'PYMETA' || die "The signed revocation metadata could not be attached. Repair its body and signature before retrying."
import json, os, pathlib, subprocess, sys, tempfile
record_path, signature_path = map(pathlib.Path, sys.argv[1:3])
record = json.loads(record_path.read_text())
if set(record) not in ({"body", "signature"}, {"body", "signatures"}) or not isinstance(record.get("body"), str):
    raise ValueError("a revocation record needs its signed body and proofs")
proofs = [record["signature"]] if "signature" in record else record["signatures"]
if not isinstance(proofs, list) or not proofs or not all(isinstance(v, str) for v in proofs):
    raise ValueError("the revocation proofs must be a nonempty list of signatures")
body = json.loads(record["body"])
if set(body) != {"revoked"} or not isinstance(body["revoked"], list) or not all(isinstance(v, str) for v in body["revoked"]):
    raise ValueError("the signed body needs only its revoked public-key list")
keys = os.environ.get("RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS", "").split()
keys += os.environ.get("RESOLUTE_MINISIGN_PUBKEY", sys.argv[3]).split()
keys += os.environ.get("RESOLUTE_MINISIGN_NEXT_PUBKEY", "").split()
with tempfile.TemporaryDirectory() as directory:
    message = pathlib.Path(directory) / "body"
    message.write_bytes(record["body"].encode())
    signatures = []
    for index, proof in enumerate(proofs):
        path = pathlib.Path(directory) / str(index)
        path.write_text(proof)
        signatures.append(path)
    for key in keys:
        if key in body["revoked"]:
            continue
        if not any(subprocess.run(["minisign", "-Vq", "-m", str(message), "-x", str(proof), "-P", key], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0 for proof in signatures):
            raise ValueError("every still-trusted embedded key must sign the revocation body")
base = "\n".join(signature_path.read_text().splitlines()[:4]) + "\n"
metadata = "release-revocations: " + json.dumps(record, separators=(",", ":")) + "\n"
if len((base + metadata).encode()) > 65536:
    raise ValueError("the signature metadata exceeds its byte limit")
signature_path.write_text(base + metadata)
PYMETA
    fi

    minisign -V -m "$artifact" -x "$artifact.minisig" -P "$PUBKEY" >/dev/null 2>&1 ||
        die "The signature just written for $name does not verify. Refusing to publish."

    case "$name" in
        *.tar.gz|*.deb|*.rpm) ;;
        *)
            grep -aqF -- "$PUBKEY" "$artifact" ||
                die "$name was not built with the key signing it, so it could not verify itself or any package it is asked to trust. Build it with RESOLUTE_MINISIGN_PUBKEY=$PUBKEY ops/build-release.sh."
            grep -aqF -- "$RELEASE_BASE_URL" "$artifact" ||
                die "$name was not built with the release location $RELEASE_BASE_URL, so it would ask somewhere else for its updates. Build it with RESOLUTE_RELEASE_BASE_URL=$RELEASE_BASE_URL ops/build-release.sh."
            case "$name" in
                *"-$(uname -m)-"*)
                    said="$("$artifact" version --verify 2>&1)" ||
                        die "$name, signed just now, does not verify itself: $said" ;;
            esac ;;
    esac

    say "  $name  $done_to_it + checksummed"
    signed=$((signed + 1))
done

[ "$signed" -gt 0 ] || die "No artifacts found in $DIST to sign."

sed -e "s|^FL_MINISIGN_PUBKEY=\"__FL_MINISIGN_PUBKEY__\"|FL_MINISIGN_PUBKEY=\"$PUBKEY\"|" \
    -e "s|^RELEASED_AS=\"__FL_RELEASE_VERSION__\"|RELEASED_AS=\"$RELEASE_VERSION\"|" \
    -e "s|^BASE_URL=\"\${RESOLUTE_BASE_URL:-__FL_RELEASE_BASE_URL__}\"|BASE_URL=\"\${RESOLUTE_BASE_URL:-$RELEASE_BASE_URL}\"|" \
    "$CRATE/install/install.sh" > "$DIST/install.sh"
chmod 0755 "$DIST/install.sh"

grep -q '^FL_MINISIGN_PUBKEY="__FL_MINISIGN_PUBKEY__"' "$DIST/install.sh" &&
    die "The public key placeholder survived substitution. The published installer would fail closed."

grep -q "^FL_MINISIGN_PUBKEY=\"$PUBKEY\"" "$DIST/install.sh" ||
    die "The public key was not embedded in $DIST/install.sh. Refusing to publish an installer that cannot verify."

grep -q '^BASE_URL="${RESOLUTE_BASE_URL:-__FL_RELEASE_BASE_URL__}"' "$DIST/install.sh" &&
    die "The release location placeholder survived substitution. The published installer would fail closed."

grep -q "^BASE_URL=\"\${RESOLUTE_BASE_URL:-$RELEASE_BASE_URL}\"" "$DIST/install.sh" ||
    die "The release location was not embedded in $DIST/install.sh. Refusing to publish an installer with nothing to download from."

grep -q "^RELEASED_AS=\"$RELEASE_VERSION\"" "$DIST/install.sh" ||
    die "The release version was not embedded in $DIST/install.sh, so it could not refuse a latest older than this release."

grep -q '__FL_RELEASE_BASE_URL__\*)' "$DIST/install.sh" ||
    die "The fail-closed guard lost its placeholder. A published installer that cannot detect an unfilled location is worse than one that refuses."

say ""
say "  install.sh  rendered with the public key embedded"
say ""
PUBLISH="$DIST/publish"
RELEASE_FOLDER="$PUBLISH/v$RELEASE_VERSION"

lay_out_the_release() {
    rm -rf "$PUBLISH"
    mkdir -p "$RELEASE_FOLDER" ||
        die "Could not make $RELEASE_FOLDER, the folder a release is published from."
    for held in "$DIST"/*; do
        [ -f "$held" ] || continue
        cp "$held" "$RELEASE_FOLDER/" ||
            die "Could not copy $(basename "$held") into $RELEASE_FOLDER."
    done
    say "  publish/v$RELEASE_VERSION/  every artifact with its .sha256 and .minisig, latest.txt and install.sh, side by side, as the assets of one release"
}

say_how_to_publish() {
    say ""
    say "$signed artifact(s) signed. To publish: create the GitHub release for tag v$RELEASE_VERSION at $RELEASE_BASE_URL and upload every file in $RELEASE_FOLDER as its assets."
    say "Operators verify with: minisign -Vm <file> -P $PUBKEY"
}

LATEST_ARTIFACT="$(printf 'resolute-v%s-x86_64-linux-musl' "$RELEASE_VERSION")"
if [ ! -f "$DIST/$LATEST_ARTIFACT.minisig" ]; then
    rm -f "$DIST/latest.txt"
    printf 'warning: latest.txt is not written: it would name %s and no %s was signed here, so an installer resolving latest would find nothing to download. Publish this release as a pre-release, or clear "Set as the latest release", so the latest release stays the one before it.\n' "$RELEASE_VERSION" "$LATEST_ARTIFACT" >&2
    lay_out_the_release
    say_how_to_publish
    exit 0
fi
printf '%s\n' "$RELEASE_VERSION" > "$DIST/latest.txt"
[ "$(tr -d '\r\n' < "$DIST/latest.txt")" = "$RELEASE_VERSION" ] ||
    die "latest.txt did not read back as $RELEASE_VERSION."
say "  latest.txt  $RELEASE_VERSION"
lay_out_the_release
say_how_to_publish
