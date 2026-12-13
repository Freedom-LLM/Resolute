#!/bin/sh

set -eu


VERSION="${RESOLUTE_VERSION:-latest}"
INSTALL_DIR="${RESOLUTE_INSTALL_DIR:-${HOME:+$HOME/.local/bin}}"
BASE_URL="${RESOLUTE_BASE_URL:-__FL_RELEASE_BASE_URL__}"
LIBC="${RESOLUTE_LIBC:-musl}"

FL_MINISIGN_PUBKEY="__FL_MINISIGN_PUBKEY__"
RELEASED_AS="__FL_RELEASE_VERSION__"

check_release_location() {
    case "$BASE_URL" in
        __FL_RELEASE_BASE_URL__*)
            die "This installer has no release location embedded, so there is nothing to download from. Set RESOLUTE_BASE_URL to a location you trust, or use a released installer." ;;
    esac
}


say()  { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }


detect_arch() {
    machine="$(uname -m)"
    case "$machine" in
        x86_64|amd64)  echo "x86_64" ;;
        aarch64|arm64) echo "aarch64" ;;
        i386|i686|armv7l|armv6l)
            die "Architecture '$machine' is 32-bit. Resolute has no 32-bit support." ;;
        *)
            die "Architecture '$machine' is not supported. Resolute ships x86-64 and ARM64 binaries only." ;;
    esac
}

check_os() {
    [ "$(uname -s)" = "Linux" ] ||
        die "Resolute runs on Linux. This machine reports '$(uname -s)'."
}


MIN_RAM_GB=4
MIN_DISK_GB=20

check_ram() {
    [ -r /proc/meminfo ] || return 0
    kb="$(awk '/^MemTotal:/ {print $2; exit}' /proc/meminfo 2>/dev/null || true)"
    [ -n "$kb" ] || return 0
    gb=$((kb / 1024 / 1024))
    if [ "$gb" -lt "$MIN_RAM_GB" ]; then
        warn "This machine has ${gb}GB RAM. Resolute recommends ${MIN_RAM_GB}GB minimum. Installation will continue, but performance may be degraded."
    fi
}

check_disk() {
    data_root="$1"
    target="$1"
    while [ ! -d "$target" ] && [ "$target" != "/" ]; do
        target="$(dirname "$target")"
    done
    kb="$(df -Pk "$target" 2>/dev/null | awk 'NR==2 {print $4; exit}' || true)"
    [ -n "$kb" ] || return 0
    gb=$((kb / 1024 / 1024))
    if [ "$gb" -lt "$MIN_DISK_GB" ]; then
        warn "This machine has ${gb}GB free on $target, where Resolute keeps its data ($data_root). Resolute recommends ${MIN_DISK_GB}GB minimum. Installation will continue, but you may run out of space."
    fi
}

check_kernel() {
    release="$(uname -r)"
    major="${release%%.*}"
    rest="${release#*.}"
    minor="${rest%%[!0-9]*}"
    case "$major:$minor" in
        :*|*:|*[!0-9:]*) return 0 ;;
    esac
    if [ "$major" -lt 5 ] || { [ "$major" -eq 5 ] && [ "$minor" -lt 12 ]; }; then
        warn "Kernel $release is older than 5.12. Resolute's namespace sandbox needs what Linux 5.12 added, so on this kernel tools run with reduced protection; resolute doctor says which protection is active. Upgrade the kernel to 5.12 or newer before relying on Resolute here."
    fi
}

check_namespaces() {
    userns=yes
    [ -e /proc/self/ns/user ] || userns=no
    if [ -r /proc/sys/kernel/unprivileged_userns_clone ] &&
       [ "$(cat /proc/sys/kernel/unprivileged_userns_clone)" = "0" ]; then
        userns=no
    fi
    if [ -r /proc/sys/user/max_user_namespaces ] &&
       [ "$(cat /proc/sys/user/max_user_namespaces)" = "0" ]; then
        userns=no
    fi
    if [ "$userns" = "yes" ] && command -v unshare >/dev/null 2>&1 &&
       ! unshare -Ur true >/dev/null 2>&1; then
        userns=no
    fi

    if [ "$userns" = "no" ]; then
        warn "Namespaces unavailable: this kernel does not allow unprivileged user namespaces, so tool processes cannot run in namespaces of their own. Where the kernel offers Landlock ABI 3 or newer (Linux 6.2 onward), Resolute confines them with it instead; elsewhere the permission prompts, the classifier and the tool budget stand in for it. \`resolute setup\` says whether namespaces can be enabled for Resolute on this machine; then run \`resolute doctor\` to confirm it."
        return 0
    fi

    missing=""
    [ -e /proc/self/ns/mnt ] || missing="$missing mount"
    [ -e /proc/self/ns/net ] || missing="$missing network"
    [ -e /proc/self/ns/pid ] || missing="$missing PID"
    [ -z "$missing" ] ||
        warn "Kernel does not support these namespaces:$missing. The sandbox will be degraded."

    grep -q '^Seccomp:' /proc/self/status 2>/dev/null ||
        warn "Kernel does not support seccomp. The sandbox cannot filter syscalls."
}


need() {
    command -v "$1" >/dev/null 2>&1 ||
        die "'$1' is required to install Resolute but was not found. Install it, or use the manual binary download: $BASE_URL"
}

no_temporary_space() {
    die "Could not make a temporary file for the download in ${TMPDIR:-/tmp}. Set TMPDIR to a directory you can write to and run the installer again."
}

how_to_get() {
    printf 'apk add %s on Alpine, apt install %s on Debian and Ubuntu, dnf install %s on Fedora' "$1" "$1" "$1"
}

need_an_install_dir() {
    [ -n "$INSTALL_DIR" ] ||
        die "HOME is not set, so there is no ~/.local/bin to install into. Set HOME, or set RESOLUTE_INSTALL_DIR to the directory to install into, and run the installer again."
}

need_a_download_tool() {
    command -v curl >/dev/null 2>&1 && return 0
    if command -v wget >/dev/null 2>&1; then
        command wget --help 2>&1 | grep -q -- '--https-only' && return 0
        die "The wget on this machine cannot be told to refuse a download that leaves HTTPS (it is BusyBox's), and this installer downloads only over HTTPS. Install curl ($(how_to_get curl)) and run the installer again."
    fi
    die "Neither curl nor wget was found, and the installer downloads the release with one of them. Install curl ($(how_to_get curl)), or GNU wget, and run the installer again."
}

need_minisign() {
    command -v minisign >/dev/null 2>&1 ||
        die "'minisign' is required to verify the download and was not found, so nothing was downloaded. Install minisign ($(how_to_get minisign)) and run the installer again, or download and verify manually: $BASE_URL"
}

over_https() {
    case "$1" in
        https://*) return 0 ;;
        *) return 1 ;;
    esac
}

REDIRECT_HOPS=5
WENT_OFF_HTTPS=""
WHY_IT_FAILED=""
ANSWERED=""
ANSWERED_AFTER=0
ANSWERED_AT=""

origin_of() {
    printf '%s\n' "$1" | sed 's|^\(https://[^/]*\).*|\1|'
}

why_wget_stopped() {
    case "$1" in
        4) printf 'wget could not reach the server (a network failure, or a host name that does not resolve)' ;;
        5) printf 'wget could not verify the server'"'"'s certificate' ;;
        *) printf 'wget stopped with exit status %s' "$1" ;;
    esac
}

download() {
    from="$1"; into="$2"
    WENT_OFF_HTTPS=""
    WHY_IT_FAILED=""
    ANSWERED=""
    ANSWERED_AFTER=0
    ANSWERED_AT="$from"
    rm -f "$into.landed" "$into.said"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https' --proto-redir '=https' --max-redirs "$REDIRECT_HOPS" --tlsv1.2 -w '%{url_effective} %{http_code} %{num_redirects}' -o "$into" "$from" >"$into.landed" 2>"$into.said" &&
            { rm -f "$into.landed" "$into.said"; return 0; }
        landed=""
        { read -r landed ANSWERED ANSWERED_AFTER || true; } < "$into.landed" 2>/dev/null || true
        ANSWERED_AT="${landed:-$from}"
        WHY_IT_FAILED="$(tr -d '\r' < "$into.said" 2>/dev/null | sed -n '/^curl: ([0-9]*)/{p;q;}')"
        [ -n "$WHY_IT_FAILED" ] || WHY_IT_FAILED="$(tr -d '\r' < "$into.said" 2>/dev/null | sed '/^[[:space:]]*$/d' | head -n 1)"
        rm -f "$into.landed" "$into.said"
        over_https "${landed:-$from}" || WENT_OFF_HTTPS="$landed"
        return 1
    fi
    hops=0
    while :; do
        over_https "$from" || { WENT_OFF_HTTPS="$from"; return 1; }
        wget -q -S --https-only --max-redirect=0 -O "$into" "$from" 2>"$into.landed" &&
            { rm -f "$into.landed"; return 0; }
        stopped=$?
        answer="$(sed -n 's/^ *\(HTTP\/[0-9.]* [0-9][0-9]*.*\)$/\1/p' "$into.landed" | tail -n 1 | tr -d '\r')"
        status="$(printf '%s\n' "$answer" | sed -n 's/^HTTP\/[0-9.]* \([0-9][0-9]*\).*/\1/p')"
        next="$(sed -n 's/^ *Location: *//p' "$into.landed" | tail -n 1 | tr -d '\r')"
        rm -f "$into.landed"
        ANSWERED="$status"
        ANSWERED_AFTER="$hops"
        ANSWERED_AT="$from"
        case "$status" in
            301|302|303|307|308)
                [ -n "$next" ] || { WHY_IT_FAILED="the server answered $answer with no address to go to"; return 1; } ;;
            '') WHY_IT_FAILED="$(why_wget_stopped "$stopped")"; return 1 ;;
            *) WHY_IT_FAILED="the server answered $answer"; return 1 ;;
        esac
        [ "$hops" -lt "$REDIRECT_HOPS" ] ||
            { WHY_IT_FAILED="it was redirected more than $REDIRECT_HOPS times, the most the installer follows"; return 1; }
        case "$next" in
            /*) next="$(origin_of "$from")$next" ;;
        esac
        hops=$((hops + 1))
        from="$next"
    done
}

refuse_what_left_https() {
    [ -n "$WENT_OFF_HTTPS" ] || return 0
    die "$1 was redirected to $WENT_OFF_HTTPS, which is not HTTPS, so the installer did not follow it and nothing was downloaded from it. The release location sent it there: report it to whoever publishes $BASE_URL, or, if you set RESOLUTE_BASE_URL yourself, set it to a location that serves every hop over HTTPS."
}

fetch() {
    fetch_url="$1"; fetch_dest="$2"; fetch_hint="${3:-}"
    over_https "$fetch_url" ||
        die "Refusing to download over anything but HTTPS: $fetch_url. Set RESOLUTE_BASE_URL to an https:// location."
    download "$fetch_url" "$fetch_dest" && return 0
    refuse_what_left_https "$fetch_url"
    die "Download failed: $fetch_url${WHY_IT_FAILED:+ ($WHY_IT_FAILED)}${fetch_hint:+. $fetch_hint}"
}

fetch_the_build() {
    case "$LIBC" in
        gnu) fetch "$1" "$2" "This installer asked for the glibc build (RESOLUTE_LIBC=gnu), and a release publishes one only when it was built with build-release.sh --with-glibc. Unset RESOLUTE_LIBC for the musl build every release publishes." ;;
        *)
            case "${arch:-}" in
                aarch64) fetch "$1" "$2" "The ARM64 build is best-effort, and a release can be published without one. Name a release that has it with RESOLUTE_VERSION=v<version> on the sh side of the pipe, or build from source." ;;
                *) fetch "$1" "$2" ;;
            esac ;;
    esac
}

fetch_quiet() {
    over_https "$1" || return 1
    download "$1" "$2" && return 0
    refuse_what_left_https "$1"
    return 1
}

as_release_tag() {
    case "$1" in
        v*) echo "$1" ;;
        *) echo "v$1" ;;
    esac
}

refuse_an_unknown_latest() {
    [ "$ANSWERED" = 404 ] || return 0
    case "${ANSWERED_AFTER:-0}" in
        0) die "$BASE_URL/latest/download/latest.txt answered 404 at its first address: this release is not published for anonymous download. The repository is not public, or no release is published yet, and from outside the two answer alike. Ask the Resolute maintainer to make the repository public and publish the release assets, then run the installer again, or install from source. To install a release you know is published, name it with RESOLUTE_VERSION=v<version> on the sh side of the pipe. Nothing was installed." ;;
        *) die "The latest release at $BASE_URL has no latest.txt among its assets: $BASE_URL/latest/download/latest.txt was redirected to $ANSWERED_AT, which answered 404, so the release does not say which version it is. Report it to whoever publishes $BASE_URL. To install a release you know is published, name it with RESOLUTE_VERSION=v<version> on the sh side of the pipe. Nothing was installed." ;;
    esac
}

resolve_version() {
    if [ "$VERSION" != "latest" ]; then
        as_release_tag "$VERSION"
        return
    fi
    tmp="$(mktemp)" || no_temporary_space
    if fetch_quiet "$BASE_URL/latest/download/latest.txt" "$tmp"; then
        tag="$(tr -d '\r\n' < "$tmp")"
    else
        tag=""
    fi
    rm -f "$tmp"
    [ -n "$tag" ] || refuse_an_unknown_latest
    [ -n "$tag" ] || die "Could not determine the latest Resolute version from $BASE_URL/latest/download/latest.txt${WHY_IT_FAILED:+ ($WHY_IT_FAILED)}. To install a release you know is published, name it with RESOLUTE_VERSION=v<version> on the sh side of the pipe. Nothing was installed."
    as_release_tag "$tag"
}

older_than() {
    a="${1#v}"; b="${2#v}"
    a_core="${a%%-*}"; b_core="${b%%-*}"
    a_pre=""; b_pre=""
    case "$a" in *-*) a_pre="${a#*-}" ;; esac
    case "$b" in *-*) b_pre="${b#*-}" ;; esac
    i=1
    while [ "$i" -le 3 ]; do
        x="$(printf '%s' "$a_core" | cut -d. -f"$i")"; y="$(printf '%s' "$b_core" | cut -d. -f"$i")"
        x="${x:-0}"; y="${y:-0}"
        case "$x$y" in *[!0-9]*) return 1 ;; esac
        [ "$x" -lt "$y" ] && return 0
        [ "$x" -gt "$y" ] && return 1
        i=$((i + 1))
    done
    [ -n "$a_pre" ] && [ -z "$b_pre" ] && return 0
    [ -z "$a_pre" ] && return 1
    [ -z "$b_pre" ] && return 1
    [ "$a_pre" = "$b_pre" ] && return 1
    a_num="${a_pre##*[!0-9]}"; b_num="${b_pre##*[!0-9]}"
    if [ -n "$a_num" ] && [ -n "$b_num" ] && [ "${a_pre%"$a_num"}" = "${b_pre%"$b_num"}" ]; then
        [ "$a_num" -lt "$b_num" ]
        return
    fi
    [ "$(printf '%s\n%s\n' "$a_pre" "$b_pre" | sort | head -n 1)" = "$a_pre" ]
}

released_with() {
    case "$RELEASED_AS" in
        __FL_*|'') return 1 ;;
    esac
    printf '%s\n' "${RELEASED_AS#v}"
}

refuse_a_step_back() {
    offered="$1"
    [ "$VERSION" = "latest" ] || return 0
    if floor="$(released_with)" && older_than "$offered" "$floor"; then
        die "$BASE_URL/latest/download/latest.txt names ${offered}, which is older than ${floor}, the release this installer came with, so nothing was installed. A release location serving an older latest is out of date or not to be trusted. To install that older release on purpose, hand the installer RESOLUTE_VERSION=${offered}, on the sh side of the pipe: curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 $BASE_URL/latest/download/install.sh | RESOLUTE_VERSION=${offered} sh"
    fi
    [ -x "$INSTALL_DIR/resolute" ] || return 0
    installed="$("$INSTALL_DIR/resolute" --version 2>/dev/null | sed -n 's/^resolute //p' | head -n 1)"
    [ -n "$installed" ] || return 0
    if older_than "$offered" "$installed"; then
        die "$BASE_URL/latest/download/latest.txt names ${offered}, which is older than the ${installed} installed at $INSTALL_DIR/resolute, so nothing was replaced. To install that older release on purpose, hand the installer RESOLUTE_VERSION=${offered}, on the sh side of the pipe: curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 $BASE_URL/latest/download/install.sh | RESOLUTE_VERSION=${offered} sh"
    fi
}

VERIFY_FAILED="Signature or checksum verification failed. The downloaded binary may be corrupted or tampered with. Aborting."

verify_signature() {
    binary="$1"; sig="$2"; name="${3:-}"

    case "$FL_MINISIGN_PUBKEY" in
        __FL_MINISIGN_PUBKEY__*)
            die "This installer has no signing key embedded and cannot verify the download. Do not use it. Get a released installer." ;;
    esac

    if ! command -v minisign >/dev/null 2>&1; then
        die "'minisign' is required to verify the download and was not found. Install minisign, or download and verify manually: $BASE_URL"
    fi

    said="$(minisign -Vm "$binary" -x "$sig" -P "$FL_MINISIGN_PUBKEY" 2>&1)" ||
        die "$VERIFY_FAILED"
    [ -n "$name" ] || return 0
    signed_for="$(printf '%s\n' "$said" | sed -n 's/^Trusted comment: //p' | head -n 1)"
    [ "$signed_for" = "Resolute $name" ] ||
        die "The signature is genuine and was made for '${signed_for:-nothing named}', not for $name, which is what was asked for. Nothing was installed. Report the release location, since it serves one release's file under another's name."
}

need_checksum_tool() {
    command -v sha256sum >/dev/null 2>&1 && return 0
    command -v shasum >/dev/null 2>&1 && return 0
    die "Neither sha256sum nor shasum was found, so the checksum published beside the download cannot be checked, and the installer does not install without it. Install coreutils (it provides sha256sum), or perl (it provides shasum), and run the installer again."
}

verify_checksum() {
    binary="$1"; expected="$2"

    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$binary" | cut -d' ' -f1)"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$binary" | cut -d' ' -f1)"
    else
        need_checksum_tool
    fi

    [ "$actual" = "$expected" ] || die "$VERIFY_FAILED"
}


existing_install() {
    command -v resolute 2>/dev/null || true
}

programs_run_in() {
    probe="$1/.resolute-runs-here.$$"
    printf '#!/bin/sh\nexit 0\n' > "$probe" 2>/dev/null || return 0
    chmod 0755 "$probe" 2>/dev/null
    if "$probe" 2>/dev/null; then
        rm -f "$probe"
        return 0
    fi
    rm -f "$probe"
    return 1
}

staged_copy_is_the_verified_one() {
    if command -v sha256sum >/dev/null 2>&1; then
        staged_sum="$(sha256sum "$1" | cut -d' ' -f1)"
    elif command -v shasum >/dev/null 2>&1; then
        staged_sum="$(shasum -a 256 "$1" | cut -d' ' -f1)"
    else
        need_checksum_tool
    fi
    [ "$staged_sum" = "$2" ] && return 0
    rm -f "$1"
    die "The binary staged at $1 no longer matches the checksum that was verified, so something changed it in $(dirname "$1") after it was copied there. Nothing was replaced. Install into a directory only you can write (RESOLUTE_INSTALL_DIR), find what writes there, and run the installer again."
}

refuse_a_directory_others_can_write() {
    listing="$(ls -ldnL "$1" 2>/dev/null)"
    mode="$(printf '%s' "$listing" | cut -c1-10)"
    owner="$(printf '%s' "$listing" | awk '{print $3}')"
    why=""
    remedy="Choose a directory only you can write with RESOLUTE_INSTALL_DIR"
    case "$mode" in
        d????w????|d???????w?)
            case "$mode" in
                *t|*T) ;;
                *) why="mode $mode, without the sticky bit"; remedy="$remedy, or remove the others' write with chmod go-w $1" ;;
            esac ;;
    esac
    if [ -z "$why" ] && [ -n "$owner" ] && [ "$owner" != "0" ] && [ "$owner" != "$(id -u)" ]; then
        why="it belongs to account $owner, which can write it whatever its mode"
    fi
    [ -z "$why" ] && return 0
    if [ "${RESOLUTE_INSTALL_DIR_SHARED:-}" = "1" ]; then
        warn "$1 can be written by other accounts ($why); installing there because RESOLUTE_INSTALL_DIR_SHARED=1 says it is shared on purpose."
        return 0
    fi
    die "$1 can be written by other accounts ($why), so one of them could replace the binary between its check and its move into place. Nothing was installed. $remedy; if the directory is shared on purpose and you trust every account that can write it, run the installer again with RESOLUTE_INSTALL_DIR_SHARED=1 on the sh side of the pipe."
}

place_binary() {
    verified="$1"; final="$2"; expected_version="$3"; expected_sum="$4"
    staged="$final.new"
    rm -f "$staged"
    cp "$verified" "$staged" ||
        { rm -f "$staged"; die "Could not copy the verified binary into $(dirname "$final"). Nothing was replaced."; }
    chmod 0755 "$staged"
    staged_copy_is_the_verified_one "$staged" "$expected_sum"
    reported="$("$staged" --version 2>&1)" || {
        rm -f "$staged"
        if ! programs_run_in "$(dirname "$final")"; then
            die "$(dirname "$final") is on a filesystem that does not let programs run from it (mounted noexec), so the downloaded binary cannot run there ($reported). Nothing was replaced. Set RESOLUTE_INSTALL_DIR to a directory where programs can run."
        fi
        die "The downloaded binary does not run on this machine ($reported). Nothing was replaced. If this machine needs a glibc build, set RESOLUTE_LIBC=gnu, which works only where the release was built with build-release.sh --with-glibc; a default release publishes the musl build alone."
    }
    case "$reported" in
        *resolute*) ;;
        *)
            rm -f "$staged"
            die "The downloaded binary answered '$reported' to --version, which is not Resolute naming itself. Nothing was replaced." ;;
    esac
    [ "$reported" = "resolute ${expected_version#v}" ] || {
        rm -f "$staged"
        die "The downloaded binary says it is '$reported', and this installer resolved version ${expected_version#v} and fetched it under $expected_version. Nothing was replaced. Report the release location, since what it serves under that version is another build."
    }
    staged_copy_is_the_verified_one "$staged" "$expected_sum"
    mv -f "$staged" "$final" ||
        { rm -f "$staged"; die "Could not move the verified binary into place at $final."; }
}

SYSTEM_CONFIG=/etc/resolute/config.toml

data_root_named_by_the_system() {
    [ -r "$SYSTEM_CONFIG" ] || return 0
    awk '
        /^[[:space:]]*\[/ { exit }
        /^[[:space:]]*data_root[[:space:]]*=/ {
            sub(/^[^=]*=[[:space:]]*/, "")
            if (match($0, /^"[^"]*"/) || match($0, /^\047[^\047]*\047/)) print substr($0, 2, RLENGTH - 2)
            exit
        }' "$SYSTEM_CONFIG" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//'
}

home_of_the_daemon() {
    if [ -n "${RESOLUTE_HOME:-}" ]; then
        printf '%s\n' "$RESOLUTE_HOME"
        return 0
    fi
    root="$(data_root_named_by_the_system)"
    if [ -n "$root" ]; then
        printf '%s\n' "$root"
        return 0
    fi
    printf '%s\n' "${HOME:-~}/.resolute"
}

digest_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        printf '%s' "$1" | sha256sum | cut -c1-8
    else
        printf '%s' "$1" | shasum -a 256 | cut -c1-8
    fi
}

unit_of_the_daemon() {
    unit_home="$(home_of_the_daemon)"
    unit_default="${HOME:+$HOME/.resolute}"
    if [ -n "$unit_default" ]; then
        if [ "$unit_home" = "$unit_default" ]; then
            printf 'resolute\n'
            return 0
        fi
        if [ -e "$unit_home" ] && [ -e "$unit_default" ] &&
           [ "$(readlink -f "$unit_home")" = "$(readlink -f "$unit_default")" ]; then
            printf 'resolute\n'
            return 0
        fi
    fi
    printf 'resolute-%s\n' "$(digest_of "$unit_home")"
}

pid_the_installed_binary_reports() {
    installed="$(existing_install)"
    [ -n "$installed" ] || return 1
    said="$("$installed" --json daemon status </dev/null 2>/dev/null)" || return 1
    case "$said" in
        *'"state":'*) ;;
        *) return 1 ;;
    esac
    printf '%s\n' "$said" | sed -n 's/.*"pid":\([0-9][0-9]*\).*/\1/p'
}

runs_resolute() {
    [ -d "/proc/$1" ] || return 0
    exe="$(readlink "/proc/$1/exe" 2>/dev/null || true)"
    case "$exe" in
        */resolute|*/resolute" (deleted)") return 0 ;;
    esac
    [ -z "$exe" ] && started_as_resolute "/proc/$1/cmdline" && return 0
    return 1
}

started_as_resolute() {
    program="$(tr '\0' '\n' < "$1" 2>/dev/null | head -n 1)"
    case "$program" in
        resolute|*/resolute) return 0 ;;
    esac
    return 1
}

refuse_if_daemon_running() {
    if ! pid="$(pid_the_installed_binary_reports)"; then
        home="$(home_of_the_daemon)"
        pidfile="$home/resolute.pid"
        [ -r "$pidfile" ] || return 0
        pid="$(cat "$pidfile" 2>/dev/null || true)"
    fi
    [ -n "$pid" ] || return 0
    kill -0 "$pid" 2>/dev/null || return 0
    runs_resolute "$pid" || return 0
    unit="$(unit_of_the_daemon)"
    if command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet "$unit.service" 2>/dev/null; then
        die "Daemon is running. Stop it first with 'systemctl --user stop $unit.socket $unit.service', since systemd runs it here and its socket would start it again, then run this installer again (pid $pid)."
    fi
    die "Daemon is running. Stop it first with 'resolute daemon stop', which ends the process this check found (pid $pid), then run this installer again."
}

can_ask() {
    ( : </dev/tty ) 2>/dev/null
}

package_owning() {
    held="$(readlink -f "$1" 2>/dev/null || printf '%s' "$1")"
    if command -v dpkg-query >/dev/null 2>&1; then
        owner="$(dpkg-query -S "$held" 2>/dev/null | sed -n 's/^\([^:]*\):.*/\1/p' | head -1)"
        [ -n "$owner" ] && { printf '%s\n' "$owner"; return 0; }
    fi
    if command -v rpm >/dev/null 2>&1; then
        owner="$(rpm -qf --qf '%{NAME}\n' "$held" 2>/dev/null | head -1)"
        case "$owner" in
            ""|*"not owned"*|*"No such"*) ;;
            *) printf '%s\n' "$owner"; return 0 ;;
        esac
    fi
    return 1
}

refuse_a_package_file() {
    owner="$(package_owning "$1")" || return 0
    die "$1 belongs to the $owner package, and the package manager removes or replaces it on the package's next removal or upgrade without knowing this installer changed it. Update it with apt or dnf, or set RESOLUTE_INSTALL_DIR to a directory of your own to install a second copy there."
}

choose_install_path() {
    found="$(existing_install)"
    [ -n "$found" ] && [ "$found" != "$INSTALL_DIR/resolute" ] || return 0
    if can_ask; then
        printf 'Existing Resolute found at %s. Update this location? [Y/n] ' "$found" >&2
        read -r reply </dev/tty || reply=""
        case "$reply" in
            ''|y|Y|yes|Yes) INSTALL_DIR="$(dirname "$found")" ;;
            *) warn "Installing to $INSTALL_DIR/resolute as well; $found stays, and whichever comes first on PATH is the one that runs." ;;
        esac
    elif [ -n "${RESOLUTE_INSTALL_DIR:-}" ]; then
        warn "Existing Resolute found at $found. Installing to $INSTALL_DIR/resolute as RESOLUTE_INSTALL_DIR asks; $found stays, and whichever comes first on PATH is the one that runs."
    else
        INSTALL_DIR="$(dirname "$found")"
        say "Existing Resolute found at $found. There is no terminal to ask on, so that copy is the one being updated. Set RESOLUTE_INSTALL_DIR to install somewhere else."
    fi
    refuse_a_package_file "$INSTALL_DIR/resolute"
}

restart_if_enabled() {
    command -v systemctl >/dev/null 2>&1 || return 0
    named="$(unit_of_the_daemon)"
    unit=""
    if systemctl --user is-enabled "$named.socket" >/dev/null 2>&1; then
        unit="$named.socket"
    elif systemctl --user is-enabled "$named.service" >/dev/null 2>&1; then
        unit="$named.service"
    fi
    [ -n "$unit" ] || return 0
    "$INSTALL_DIR/resolute" setup systemd-refresh ||
        warn "The updated user service could not be refreshed. The account owner can run resolute setup systemd-refresh after repairing the permissions reported above."
    return 0
}

warn_if_not_on_path() {
    case ":${PATH}:" in
        *":$INSTALL_DIR:"*) return 0 ;;
    esac
    warn "$INSTALL_DIR is not on your PATH. Add it to your shell profile:"
    case "${SHELL:-}" in
        *fish) say "    fish_add_path $INSTALL_DIR" ;;
        *csh) say "    setenv PATH \"$INSTALL_DIR:\$PATH\"" ;;
        *) say "    export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
    esac
}


refuse_root() {
    [ "$(id -u 2>/dev/null || echo 1)" = "0" ] || return 0
    [ "${RESOLUTE_INSTALL_AS_ROOT:-}" = "1" ] && return 0
    die "This installer is running as root. Resolute installs for the user who will run it, into that user's home, and as root it would be set up and run as root (under sudo, root-owned files can also land in your home). Run it again as that user, without sudo. To install for root on purpose, hand the setting to the installer through sudo with env: curl ... | sudo env RESOLUTE_INSTALL_AS_ROOT=1 sh (sudo drops a setting made before it), or, in a root shell, RESOLUTE_INSTALL_AS_ROOT=1 sh install.sh."
}

main() {
    refuse_root
    need uname
    need_an_install_dir
    need_a_download_tool

    check_release_location
    check_os
    arch="$(detect_arch)"

    say "Resolute installer"
    say ""

    check_ram
    check_disk "$(home_of_the_daemon)"
    check_kernel
    check_namespaces

    need_checksum_tool
    need_minisign
    refuse_if_daemon_running
    choose_install_path

    version="$(resolve_version)"
    refuse_a_step_back "$version"
    target="${arch}-linux-${LIBC}"
    artifact="resolute-${version}-${target}"
    url="$BASE_URL/download/${version}/${artifact}"

    tmp="$(mktemp -d)" || no_temporary_space
    trap 'rm -rf "$tmp"; rm -f "$INSTALL_DIR/resolute.minisig.new" "$INSTALL_DIR/resolute.new"' EXIT INT TERM

    say "Downloading $artifact"
    fetch_the_build "$url" "$tmp/resolute"
    fetch "$url.minisig" "$tmp/resolute.minisig"
    fetch "$url.sha256" "$tmp/resolute.sha256"

    say "Verifying signature"
    verify_signature "$tmp/resolute" "$tmp/resolute.minisig" "$artifact"
    verify_checksum "$tmp/resolute" "$(cut -d' ' -f1 <"$tmp/resolute.sha256")"

    updating=no
    [ -f "$INSTALL_DIR/resolute" ] && updating=yes

    mkdir -p "$INSTALL_DIR" ||
        die "Could not create $INSTALL_DIR. Set RESOLUTE_INSTALL_DIR to a directory you can write to."
    [ -w "$INSTALL_DIR" ] ||
        die "$INSTALL_DIR is not writable by this user. Set RESOLUTE_INSTALL_DIR to a directory you can write to, or run the installer as a user who owns it."
    refuse_a_directory_others_can_write "$INSTALL_DIR"
    cp "$tmp/resolute.minisig" "$INSTALL_DIR/resolute.minisig.new" ||
        die "Could not write the signature into $INSTALL_DIR, so the binary and its signature could not be installed together. Nothing was replaced."
    place_binary "$tmp/resolute" "$INSTALL_DIR/resolute" "$version" "$(cut -d' ' -f1 <"$tmp/resolute.sha256")"
    if ! mv -f "$INSTALL_DIR/resolute.minisig.new" "$INSTALL_DIR/resolute.minisig"; then
        rm -f "$INSTALL_DIR/resolute.minisig.new"
        if rm -f "$INSTALL_DIR/resolute.minisig" && [ ! -e "$INSTALL_DIR/resolute.minisig" ]; then
            warn "The signature could not be kept beside $INSTALL_DIR/resolute, so 'resolute version --verify' will say none is there. The binary was verified before it was installed."
        else
            warn "$INSTALL_DIR/resolute.minisig is the previous binary's signature and could not be replaced or removed, so 'resolute version --verify' will check the new binary against it and fail. Remove that file. The binary was verified before it was installed."
        fi
    fi
    say "Installed $INSTALL_DIR/resolute ($version, $target)"

    warn_if_not_on_path
    say ""

    rm -rf "$tmp"
    trap - EXIT INT TERM

    if [ "$updating" = "yes" ]; then
        say "Config and data in $(home_of_the_daemon) are unchanged."
        restart_if_enabled
        say "Update complete. Run \`resolute setup\` if you want to reconfigure."
        return 0
    fi

    start_setup
}

start_setup() {
    if can_ask; then
        exec "$INSTALL_DIR/resolute" setup </dev/tty
    fi
    exec "$INSTALL_DIR/resolute" setup
}

[ "${RESOLUTE_INSTALL_SOURCED:-}" = "1" ] || main "$@"
