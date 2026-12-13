#!/bin/sh
set -eu
binary=$1
only=${2:-}
startup=${3:-}
mode=${4:-}
ctl() {
    if timeout --foreground -k 1s 5s systemctl --user "$@"; then
        return 0
    else
        result=$?
        case "$result" in
            124|137) echo "User-manager command systemctl --user $* timed out after 5s. Its owner can repair the user manager and retry." >&2 ;;
            *) echo "User-manager command systemctl --user $* failed with exit $result. Its owner can repair the diagnostic above and retry." >&2 ;;
        esac
        return "$result"
    fi
}
refresh() {
    fragment=$1
    if [ -L "$fragment" ]; then
        echo "Skipped linked user unit $fragment. Its owner can replace it with an owned regular unit before retrying resolute setup systemd-refresh." >&2
        return 1
    fi
    [ -f "$fragment" ] || return 0
    if ! grep -Fqx "ExecStart=$binary daemon start" "$fragment"; then
        if [ "$mode" != managing-unit ]; then
            echo "Cannot refresh $fragment: its ExecStart differs from $binary daemon start. The account owner can set ExecStart to that installed binary, then run resolute setup systemd-refresh." >&2
            return 1
        fi
        echo "The managing unit $fragment has a different ExecStart. Refreshing compatible settings while preserving that command. The updater will still request its restart and verify the running binary, or roll back if readiness fails." >&2
    fi
    case "$fragment" in
        /usr/lib/systemd/user/*|/lib/systemd/user/*) return 0 ;;
    esac
    temporary=$(mktemp "$fragment.refresh.XXXXXX") || return 1
    if ! awk '
        function complete() {
            if (!notify) print "NotifyAccess=main"
            if (!store) print "FileDescriptorStoreMax=4"
            if (!marker) print "Environment=RESOLUTE_UNIT=%N"
        }
        /^\[/ {
            if (service) complete()
            service=($0 == "[Service]")
        }
        service && /^[[:space:]]*RestrictSUIDSGID[[:space:]]*=/ { next }
        service && /^[[:space:]]*NotifyAccess[[:space:]]*=/ {
            split($0, pair, "="); value=pair[2]; gsub(/[[:space:]]/, "", value)
            if (value != "main" && value != "all" && value != "exec") $0="NotifyAccess=main"
            notify=1
        }
        service && /^[[:space:]]*FileDescriptorStoreMax[[:space:]]*=/ {
            split($0, pair, "="); value=pair[2]; gsub(/[[:space:]]/, "", value)
            if (value !~ /^[0-9]+$/ || value+0 < 4) $0="FileDescriptorStoreMax=4"
            store=1
        }
        service && /^Environment=RESOLUTE_UNIT=%N$/ { marker=1 }
        { print }
        END { if (service) complete() }
    ' "$fragment" > "$temporary"; then
        rm -f "$temporary"
        return 1
    fi
    chmod --reference="$fragment" "$temporary" || { rm -f "$temporary"; return 1; }
    if cmp -s "$fragment" "$temporary"; then
        rm -f "$temporary"
    else
        backup=$fragment.before-refresh
        if [ -e "$backup" ] || [ -L "$backup" ]; then
            if [ ! -f "$backup" ] || [ -L "$backup" ]; then
                echo "Cannot refresh $fragment: $backup is not a regular backup. The account owner can move that obstruction aside, then retry resolute setup systemd-refresh." >&2
                rm -f "$temporary"
                return 1
            fi
        else
            ln "$fragment" "$backup" || { rm -f "$temporary"; return 1; }
        fi
        if [ -L "$fragment" ]; then
            echo "Skipped linked user unit $fragment, which changed during refresh. Its owner can repair the unit before retrying." >&2
            rm -f "$temporary"
            return 1
        fi
        mv -f "$temporary" "$fragment" || { rm -f "$temporary"; return 1; }
        changed=1
    fi
}
changed=0
if [ -n "$startup" ]; then
    refresh "$startup"
    [ "$changed" -eq 0 ] || exit 2
    exit 0
fi
units=$(ctl list-unit-files --type=service --no-legend --no-pager) || exit 1
printf '%s\n' "$units" | {
failed=0
while read -r service rest; do
    if [ -n "$only" ]; then
        [ "$service" = "$only.service" ] || continue
    else
        case "$service" in
            resolute.service|resolute-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f].service) ;;
            *) continue ;;
        esac
    fi
    if ! fragment=$(ctl show --property=FragmentPath --value "$service"); then failed=1; continue; fi
    if ! refresh "$fragment"; then failed=1; continue; fi
    if ! ctl daemon-reload; then failed=1; continue; fi
    [ -z "$only" ] || continue
    socket=${service%.service}.socket
    if ctl is-enabled "$service" >/dev/null 2>&1 || ctl is-enabled "$socket" >/dev/null 2>&1; then
        ctl restart "$service" --no-block || failed=1
    fi
done
exit "$failed"
}
