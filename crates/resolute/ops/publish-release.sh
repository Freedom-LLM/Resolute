#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
DIST="$CRATE/dist"
RELEASES_ON_GITHUB="https://github.com/Freedom-LLM/Resolute/releases"
RELEASE_BASE_URL="${RESOLUTE_RELEASE_BASE_URL:-$RELEASES_ON_GITHUB}"
GITHUB_API="https://api.github.com"
API="${RESOLUTE_GITHUB_API:-$GITHUB_API}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

REPLACE=no
for given in "$@"; do
    case "$given" in
        --replace-assets) REPLACE=yes ;;
        *) die "publish-release.sh takes one option, --replace-assets, and was given another argument, which is not repeated here in case it is a token. The token is read from RESOLUTE_GITHUB_TOKEN or from the file RESOLUTE_GITHUB_TOKEN_FILE names, never from an argument, because an argument is visible to every user on this machine while the script runs." ;;
    esac
done

command -v curl >/dev/null 2>&1 ||
    die "curl is required to talk to GitHub and was not found. Install it (Debian: apt install curl) and run this again."
command -v python3 >/dev/null 2>&1 ||
    die "python3 is required to read GitHub's JSON answers and was not found. Install it (Debian: apt install python3) and run this again."

case "$API" in
    https://*) ;;
    *) die "RESOLUTE_GITHUB_API is set to $API, which is not an https:// address, and the token is sent to it. Unset it for $GITHUB_API." ;;
esac
API="${API%/}"

REPOSITORY="$(printf '%s\n' "${RELEASE_BASE_URL%/}" | sed -n 's|^https://github\.com/\([A-Za-z0-9_.-]*/[A-Za-z0-9_.-]*\)/releases$|\1|p')"
[ -n "$REPOSITORY" ] ||
    die "RESOLUTE_RELEASE_BASE_URL is $RELEASE_BASE_URL, which is not a GitHub releases page (an https address on github.com ending in /<owner>/<repository>/releases), and this script publishes to GitHub only. Unset it for $RELEASES_ON_GITHUB, or publish a release hosted elsewhere by that host's own means."

if [ -n "${RESOLUTE_GITHUB_TOKEN:-}" ]; then
    TOKEN="$RESOLUTE_GITHUB_TOKEN"
elif [ -n "${RESOLUTE_GITHUB_TOKEN_FILE:-}" ]; then
    [ -f "$RESOLUTE_GITHUB_TOKEN_FILE" ] && [ -r "$RESOLUTE_GITHUB_TOKEN_FILE" ] ||
        die "RESOLUTE_GITHUB_TOKEN_FILE names $RESOLUTE_GITHUB_TOKEN_FILE, which is not a file this user can read."
    case "$(stat -c '%a' "$RESOLUTE_GITHUB_TOKEN_FILE")" in
        ?00) ;;
        *) die "$RESOLUTE_GITHUB_TOKEN_FILE can be read by other users (mode $(stat -c '%a' "$RESOLUTE_GITHUB_TOKEN_FILE")), and it holds a token that can publish releases. Make it readable by its owner alone (chmod 600) and run this again." ;;
    esac
    TOKEN="$(head -n 1 "$RESOLUTE_GITHUB_TOKEN_FILE" | tr -d '\r\n')"
else
    die "No GitHub token: set RESOLUTE_GITHUB_TOKEN_FILE to the root-only file holding it, or RESOLUTE_GITHUB_TOKEN. It is a fine-grained token with contents:write on $REPOSITORY, and nothing was sent to GitHub."
fi
[ -n "$TOKEN" ] || die "The GitHub token is empty, so nothing was sent to GitHub."

[ -f "$CRATE/VERSION" ] || die "No VERSION file at $CRATE/VERSION, so which release to publish is unknown."
RELEASE_VERSION="$(tr -d '\r\n' < "$CRATE/VERSION")"
TAG="v$RELEASE_VERSION"
FOLDER="$DIST/publish/$TAG"
[ -d "$FOLDER" ] ||
    die "$FOLDER does not exist. Run ops/sign-release.sh, which lays the release out there, and then this again."

assets=0
for held in "$FOLDER"/*; do
    [ -e "$held" ] || continue
    name="$(basename "$held")"
    [ -f "$held" ] || die "$FOLDER holds $name, which is not a file, and a GitHub release's assets are files."
    case "$name" in
        *.sha256|*.minisig|latest.txt|install.sh) ;;
        *)
            [ -f "$held.minisig" ] ||
                die "$name has no .minisig beside it in $FOLDER, so this release was not signed. Run ops/sign-release.sh and then this again. Nothing was sent to GitHub."
            [ -f "$held.sha256" ] ||
                die "$name has no .sha256 beside it in $FOLDER. Run ops/sign-release.sh and then this again. Nothing was sent to GitHub." ;;
    esac
    assets=$((assets + 1))
done
[ "$assets" -gt 0 ] || die "$FOLDER is empty. Run ops/sign-release.sh and then this again."
[ -f "$FOLDER/install.sh" ] ||
    die "$FOLDER holds no install.sh, so the one-command install would find no installer in this release. Run ops/sign-release.sh and then this again."

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT INT TERM
umask 077
printf 'Authorization: Bearer %s\n' "$TOKEN" > "$WORK/authorization"
unset TOKEN RESOLUTE_GITHUB_TOKEN

ask() {
    method="$1"; url="$2"; shift 2
    curl -sS --proto '=https' --tlsv1.2 -X "$method" \
        -H @"$WORK/authorization" \
        -H 'Accept: application/vnd.github+json' \
        -o "$WORK/answer" -w '%{http_code}' "$@" "$url" ||
        die "GitHub could not be reached at $url. Nothing further was sent."
}

field() {
    python3 -c 'import json, sys; value = json.load(open(sys.argv[1])).get(sys.argv[2], ""); print(value if isinstance(value, (str, int)) else "")' "$WORK/answer" "$1"
}

said() {
    python3 -c 'import json, sys
try: print(json.load(open(sys.argv[1])).get("message", ""))
except Exception: print("")' "$WORK/answer"
}

status="$(ask GET "$API/repos/$REPOSITORY/git/ref/tags/$TAG")"
case "$status" in
    200) ;;
    404) die "The tag $TAG is not on $REPOSITORY. The maintainer must push the tag naming the matching source to $REPOSITORY first (git push origin $TAG), only from a repository whose history holds only the published source: pushing a tag uploads every commit it reaches. GitHub would otherwise make the tag itself from the default branch, and the release would carry binaries under a tag that does not name the source they were built from. No release was created." ;;
    401|403) die "GitHub refused the token ($status: $(said)). It needs contents:write on $REPOSITORY. No release was created." ;;
    *) die "GitHub answered $status asking for the tag $TAG: $(said). No release was created." ;;
esac

for held in "$FOLDER"/*; do
    [ "$(basename "$held")" = latest.txt ] || basename "$held"
done > "$WORK/order"
[ -f "$FOLDER/latest.txt" ] && echo latest.txt >> "$WORK/order"

https_upload_address() {
    upload="${1%%\{*}"
    case "$upload" in
        https://*) ;;
        *) return 1 ;;
    esac
}

upload_as() {
    misstored=""
    status="$(ask POST "$upload?name=$2" -H 'Content-Type: application/octet-stream' --data-binary @"$1")"
    [ "$status" = 201 ] || {
        refused="GitHub answered $status uploading $2: $(said)."
        return 1
    }
    stored="$(field name)"
    [ "$stored" = "$2" ] && return 0
    misstored="$(field id)"
    refused="GitHub stored $2 under the name $stored, which is not the name its .sha256, the installer and the pages give."
    return 1
}

status="$(ask GET "$API/repos/$REPOSITORY/releases/tags/$TAG")"
case "$status" in
    200)
        address="$(field html_url)"
        [ "$REPLACE" = yes ] ||
            die "The release for $TAG already exists at $address, so nothing was uploaded. To replace its assets with the files in $FOLDER, run this again with --replace-assets."
        https_upload_address "$(field upload_url)" ||
            die "GitHub gave $(field upload_url) as the address to upload assets to, which is not https://, and the token would be sent there. Nothing was uploaded; the release at $address is unchanged."
        python3 -c 'import json, sys
for asset in json.load(open(sys.argv[1])).get("assets", []): print(asset["id"], asset["name"])' "$WORK/answer" > "$WORK/existing-assets"
        while read -r name; do
            for stale in $(awk -v n="$name.replacing" '$2 == n {print $1}' "$WORK/existing-assets"); do
                status="$(ask DELETE "$API/repos/$REPOSITORY/releases/assets/$stale")"
                [ "$status" = 204 ] || die "GitHub answered $status removing $name.replacing, left by an earlier replacement, from $address: $(said). $name itself is unchanged."
            done
            upload_as "$FOLDER/$name" "$name.replacing" || {
                if [ -n "$misstored" ]; then
                    status="$(ask DELETE "$API/repos/$REPOSITORY/releases/assets/$misstored")"
                    if [ "$status" = 204 ]; then
                        refused="$refused That asset was deleted again."
                    else
                        refused="$refused It could not be deleted (GitHub answered $status: $(said)); delete $stored from the release at $address by hand."
                    fi
                fi
                die "$refused The release at $address still serves its old $name, and every asset before it in this run was already replaced; run this again with --replace-assets to finish."
            }
            fresh="$(field id)"
            for old in $(awk -v n="$name" '$2 == n {print $1}' "$WORK/existing-assets"); do
                status="$(ask DELETE "$API/repos/$REPOSITORY/releases/assets/$old")"
                [ "$status" = 204 ] || die "GitHub answered $status removing the old $name from $address: $(said). The new one is there as $name.replacing; run this again with --replace-assets to finish."
            done
            printf '{"name": "%s"}\n' "$name" > "$WORK/rename.json"
            status="$(ask PATCH "$API/repos/$REPOSITORY/releases/assets/$fresh" -H 'Content-Type: application/json' --data-binary @"$WORK/rename.json")"
            [ "$status" = 200 ] || die "GitHub answered $status renaming $name.replacing to $name on $address: $(said). The release has no $name until it is renamed; run this again with --replace-assets to finish."
            say "  replaced $name"
        done < "$WORK/order"
        say ""
        say "Replaced the assets of: $address"
        exit 0 ;;
    404) ;;
    401|403) die "GitHub refused the token ($status: $(said)). It needs contents:write on $REPOSITORY. No release was created." ;;
    *) die "GitHub answered $status asking for the release of $TAG: $(said). No release was created." ;;
esac

status="$(ask GET "$API/repos/$REPOSITORY/releases?per_page=100")"
[ "$status" = 200 ] || die "GitHub answered $status listing the releases of $REPOSITORY: $(said). No release was created."
left="$(python3 -c 'import json, sys
for release in json.load(open(sys.argv[1])):
    if release.get("draft") and release.get("tag_name") == sys.argv[2]:
        print(release.get("html_url", ""))
        break' "$WORK/answer" "$TAG")"
[ -z "$left" ] ||
    die "A draft release for $TAG is already on $REPOSITORY ($left), left by a publish that did not finish. Delete that draft on the releases page, then run this again. No release was created."

newer="$(python3 -c 'import json, re, sys
def order(tag):
    shown = tag.lstrip("v").split("+")[0]
    core, _, pre = shown.partition("-")
    if not re.fullmatch(r"[0-9]+(\.[0-9]+)*", core): return None
    stem = pre.rstrip("0123456789")
    number = pre[len(stem):]
    return ([int(part) for part in core.split(".")] + [0, 0, 0])[:3], pre == "", stem.lower(), int(number) if number else -1
mine = order(sys.argv[2])
for release in json.load(open(sys.argv[1])):
    theirs = order(release.get("tag_name", ""))
    if mine and theirs and not release.get("draft") and theirs > mine:
        print(release["tag_name"])
        break' "$WORK/answer" "$TAG")"

make_latest=true
[ -f "$FOLDER/latest.txt" ] || make_latest=false
[ -z "$newer" ] || make_latest=false
python3 -c 'import json, sys; print(json.dumps({"tag_name": sys.argv[1], "name": "Resolute " + sys.argv[1], "draft": True}))' "$TAG" > "$WORK/release.json"
status="$(ask POST "$API/repos/$REPOSITORY/releases" -H 'Content-Type: application/json' --data-binary @"$WORK/release.json")"
[ "$status" = 201 ] || die "GitHub answered $status creating the release for $TAG: $(said). Nothing was uploaded."
draft="$(field id)"
say "  created the release for $TAG as a draft, which no installer or update check can see"

abandon() {
    reason="$1"
    status="$(ask DELETE "$API/repos/$REPOSITORY/releases/$draft")"
    if [ "$status" = 204 ]; then
        die "$reason The draft was deleted, so nothing was published and the latest release is unchanged."
    fi
    die "$reason The draft could not be deleted either (GitHub answered $status), so it is still on the releases page, unpublished; delete it there before running this again. The latest release is unchanged."
}

https_upload_address "$(field upload_url)" ||
    abandon "GitHub gave $(field upload_url) as the address to upload assets to, which is not https://, and the token would be sent there. Nothing was uploaded."

while read -r name; do
    upload_as "$FOLDER/$name" "$name" ||
        abandon "$refused"
    say "  uploaded $name"
done < "$WORK/order"

python3 -c 'import json, sys; print(json.dumps({"draft": False, "make_latest": sys.argv[1]}))' "$make_latest" > "$WORK/publish.json"
status="$(ask PATCH "$API/repos/$REPOSITORY/releases/$draft" -H 'Content-Type: application/json' --data-binary @"$WORK/publish.json")"
[ "$status" = 200 ] || abandon "GitHub answered $status publishing the draft: $(said). Every asset had been uploaded."
address="$(field html_url)"
if [ "$make_latest" = true ]; then
    say "  published it as the latest release"
elif [ -n "$newer" ]; then
    say "  published it, not marked latest, since $newer is newer and stays the latest release"
else
    say "  published it, not marked latest, since this release has no latest.txt"
fi

say ""
say "Published: $address"
