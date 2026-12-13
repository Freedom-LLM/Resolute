#!/bin/sh
name_user_units_left_behind() {
    { getent passwd 2>/dev/null || cat /etc/passwd; } | while IFS=: read -r _user _x _uid _gid _gecos _home _shell; do
        for _name in $(resolute_user_units "$_home"); do
            echo "$_home/.config/systemd/user/$_name.service still starts /usr/bin/resolute, which this removal deletes, so systemd would start nothing there. As $_user: systemctl --user disable --now $_name.socket $_name.service, then remove it and the $_name.socket beside it."
        done
    done
}

restart_enabled_user_daemons() {
    _runtime_base=${1:-/run/user}
    _checker=${2:-/usr/bin/resolute}
    _wait=${3:-15s}
    _walk=${4:-45s}
    if timeout -k 1s "$_walk" /bin/sh -s -- "$_runtime_base" "$_checker" "$_wait" <<'ACCOUNT_REFRESH'
set -u
runtime=$1
checker=$2
wait=$3
accounts=$(mktemp) || exit 1
trap 'rm -f "$accounts"' EXIT
trap 'exit 143' HUP INT TERM
if timeout --foreground -k 1s 5s getent passwd > "$accounts" 2>/dev/null; then
    :
else
    echo "Account lookup did not complete; using only the local password database for this refresh. The administrator can repair the account directory service before refreshing directory accounts." >&2
    cat /etc/passwd > "$accounts" || exit 1
fi
awk -F: '!seen[$1]++' "$accounts" | while IFS=: read -r user x uid gid gecos home shell; do
    case "$uid" in ''|*[!0-9]*) continue ;; esac
    if inspection=$(timeout --foreground -k 1s 5s "$checker" setup systemd-check-home "$home" "$uid" 2>&1); then
        :
    else
        result=$?
        if [ -n "$inspection" ]; then printf 'Account %s: %s\n' "$user" "$inspection" >&2; fi
        case "$result" in
            124) echo "Account $user: unit inspection timed out after 5s. Its owner can inspect the home mount and retry resolute setup systemd-refresh." >&2 ;;
            137) echo "Account $user: unit inspection was killed (exit 137); its maximum wait was 5s. Its owner or administrator can inspect the process and home mount before retrying." >&2 ;;
            1) ;;
            *) echo "Account $user: unit inspection failed with exit $result. Its owner or administrator can repair the diagnostic above and retry resolute setup systemd-refresh." >&2 ;;
        esac
        continue
    fi
    if [ ! -S "$runtime/$uid/bus" ]; then
        echo "The user manager of $user is offline. Resolute will refresh its unit as that user on its next daemon start." >&2
        continue
    fi
    if ! command -v runuser >/dev/null 2>&1; then
        echo "Cannot refresh $user: the administrator can install util-linux for runuser. No user's daemon was run as root." >&2
        continue
    fi
    if timeout --foreground -k 1s "$wait" runuser -u "$user" -- env -i HOME="$home" USER="$user" LOGNAME="$user" \
        PATH=/usr/bin:/bin XDG_RUNTIME_DIR="$runtime/$uid" \
        DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/$uid/bus" \
        /usr/bin/resolute setup systemd-refresh; then
        :
    else
        result=$?
        case "$result" in
            124) echo "The daemon refresh of $user timed out after $wait. Package configuration continues. Its owner can inspect the user service and retry resolute setup systemd-refresh." >&2 ;;
            137) echo "The daemon refresh of $user was killed (exit 137); its maximum wait was $wait. Package configuration continues. Its owner can inspect the process or manager before retrying." >&2 ;;
            *) echo "The daemon refresh of $user failed with exit $result. Package configuration continues. Its owner can repair the unit or manager diagnostic above and retry resolute setup systemd-refresh." >&2 ;;
        esac
    fi
done
ACCOUNT_REFRESH
    then
        :
    else
        _result=$?
        case "$_result" in
            124) echo "The account refresh walk stopped at its $_walk overall limit (plus at most 1s forced-kill grace). Remaining accounts were not refreshed. Package configuration continues; account owners can refresh their own units on their next daemon start, or after the administrator repairs slow account or home lookups." >&2 ;;
            137) echo "The account refresh walk was killed (exit 137); its overall limit was $_walk plus 1s forced-kill grace. Package configuration continues. The administrator can inspect the process and account directory service before retrying." >&2 ;;
            *) echo "The account refresh walk failed with exit $_result. Package configuration continues; the administrator can repair the diagnostic above before account owners retry resolute setup systemd-refresh." >&2 ;;
        esac
    fi
    return 0
}
