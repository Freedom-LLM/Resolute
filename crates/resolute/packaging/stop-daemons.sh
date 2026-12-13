#!/bin/sh
runs_the_daemon() {
    tr '\000' '\n' 2>/dev/null < "$1" | awk '
        seen_daemon && ($0 == "start" || $0 == "restart") { found = 1; exit }
        { seen_daemon = ($0 == "daemon") }
        END { exit !found }'
}

resolute_daemons() {
    for proc in /proc/[0-9]*; do
        runs_the_daemon "$proc/cmdline" || continue
        exe="$(readlink "$proc/exe" 2>/dev/null)" || exe=""
        case "$exe" in
            /usr/bin/resolute|"/usr/bin/resolute (deleted)") ;;
            "")
                case "$(tr '\000' '\n' < "$proc/cmdline" 2>/dev/null | head -1)" in
                    resolute|/usr/bin/resolute|/bin/resolute) ;;
                    *) continue ;;
                esac ;;
            *) continue ;;
        esac
        echo "${proc#/proc/}"
    done
}

resolute_user_units() {
    for _unit in "$1/.config/systemd/user/resolute.service" "$1"/.config/systemd/user/resolute-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f].service; do
        [ -f "$_unit" ] || continue
        grep -q '^ExecStart=/usr/bin/resolute ' "$_unit" 2>/dev/null || continue
        basename "$_unit" .service
    done
    return 0
}

unit_running() {
    sed -n 's|.*/\(resolute\(-[0-9a-f]\{8\}\)\{0,1\}\)\.service$|\1|p' "$1" 2>/dev/null | head -n 1
}

started_again() {
    STOPPED_UNITS="$(printf '%s\n' "$STOPPED_UNITS" | awk -v who="$1" -v unit="$2" '
        NF == 0 { next }
        $1 == who { found = 1; for (i = 2; i <= NF; i++) if ($i == unit) unit = ""; if (unit != "") $0 = $0 " " unit }
        { print }
        END { if (!found) print who " " unit }')"
}

record_the_unit_to_be_started_again() {
    _ran_under="$(unit_running "$2")"
    started_again "$1" "${_ran_under:-resolute}"
}

say_how_to_start_again() {
    printf '%s\n' "$STOPPED_UNITS" | while read -r _who _units; do
        [ -n "$_who" ] || continue
        _sockets=""
        for _unit in $_units; do _sockets="$_sockets $_unit.socket"; done
        echo "Package configuration restarts enabled services automatically. If that fails, $_who can recover with: systemctl --user daemon-reload && systemctl --user start${_sockets}"
    done
}

owner_of() {
    uid="$(awk '/^Uid:/ {print $2; exit}' "/proc/$1/status" 2>/dev/null)"
    [ -n "$uid" ] || return 1
    getent passwd "$uid" | cut -d: -f1
}

stop_every_daemon() {
    STOPPED=""
    STOPPED_UNITS=""
    running="$(resolute_daemons)"
    if [ -z "$running" ]; then
        echo "No Resolute daemon is running from /usr/bin/resolute."
        return 0
    fi
    for pid in $running; do
        user="$(owner_of "$pid")" || user=""
        uid="$(id -u "$user" 2>/dev/null)" || uid=""
        _stop="resolute.socket resolute.service"
        _own="$(unit_running "/proc/$pid/cgroup")"
        record_the_unit_to_be_started_again "${user:-uid-$uid}" "/proc/$pid/cgroup"
        if [ -n "$_own" ] && [ "$_own" != resolute ]; then
            _stop="$_stop $_own.socket $_own.service"
        fi
        if [ -n "$uid" ] && [ -S "/run/user/$uid/bus" ] &&
           command -v runuser >/dev/null 2>&1 && command -v systemctl >/dev/null 2>&1; then
            if [ "${1:-}" = removal ]; then
                for _name in $(resolute_user_units "$(getent passwd "$user" | cut -d: -f6)"); do
                    case " $_stop " in
                        *" $_name.service "*) ;;
                        *) _stop="$_stop $_name.socket $_name.service" ;;
                    esac
                done
            fi
            XDG_RUNTIME_DIR="/run/user/$uid" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" \
                timeout -k 1s 15s runuser -u "$user" -- systemctl --user stop $_stop --no-block \
                >/dev/null 2>&1 || true
        fi
        kill -TERM "$pid" 2>/dev/null || true
        echo "Stopping the Resolute daemon of ${user:-uid $uid} (pid $pid)."
    done
    waited=0
    while [ -n "$(resolute_daemons)" ] && [ "$waited" -lt 315 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    left="$(resolute_daemons)"
    if [ -n "$left" ]; then
        for pid in $left; do
            echo "The Resolute daemon of $(owner_of "$pid" || echo "an unknown user") (pid $pid) was asked to stop and is still running after ${waited}s." >&2
        done
        if [ "${1:-}" = removal ]; then
            _not_done="Resolute was not removed."
        else
            _not_done="The binary was not replaced."
        fi
        echo "$_not_done 'resolute daemon stop' sends the same request and would wait again, so end each one with 'kill -KILL <pid>' as root or as its user; the sessions it held are recorded as in flight and 'resolute resume' picks them up. Then run this again:" >&2
        for pid in $left; do
            echo "  kill -KILL $pid" >&2
        done
        return 1
    fi
    echo "Every Resolute daemon running from /usr/bin/resolute has stopped. Package configuration restarts enabled services after an upgrade."
    STOPPED=yes
    return 0
}
