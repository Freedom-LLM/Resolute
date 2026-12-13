#!/bin/sh
data_root_the_system_names() {
    [ -r /etc/resolute/config.toml ] || return 0
    awk '
            /^[[:space:]]*\[/ { exit }
            /^[[:space:]]*data_root[[:space:]]*=/ {
                sub(/^[^=]*=[[:space:]]*/, "")
                if (match($0, /^"[^"]*"/) || match($0, /^\047[^\047]*\047/)) print substr($0, 2, RLENGTH - 2)
                exit
            }' /etc/resolute/config.toml | sed 's/^[[:space:]]*//; s/[[:space:]]*$//'
}

where_config_and_data_live() {
    _data_root="$(data_root_the_system_names)"
    if [ -n "$_data_root" ]; then
        printf '%s, which data_root in /etc/resolute/config.toml names' "$_data_root"
    else
        printf "each user's ~/.resolute/, or wherever RESOLUTE_HOME points for a user who sets it"
    fi
}

next_steps() {
    printf '\nResolute is installed at /usr/bin/resolute.\n\nNext, as the user who will run it (not root):\n\n'
    if [ -n "$(data_root_the_system_names)" ]; then
        printf '    resolute setup                        # first-run configuration and the user units\n\n'
        printf 'data_root in /etc/resolute/config.toml moves where the daemon listens, and the\n'
        printf 'packaged resolute.socket listens in the default data directory, so do not enable it:\n'
        printf 'a daemon it starts refuses to run. resolute setup writes and enables units that\n'
        printf 'listen where data_root puts the socket (resolute setup systemd does that step alone).\n'
    else
        printf '    resolute setup                        # first-run configuration\n\n'
        printf 'Setup asks "Start Resolute automatically on login?" (the default is no). Yes writes\n'
        printf 'the user units and switches them on; no leaves them off, and resolute run starts the\n'
        printf 'daemon when one is needed. Already-enabled units are refreshed and restarted\n'
        printf 'automatically during package configuration. Disabled units stay disabled.\n'
    fi
    printf '\nThe daemon runs per-user.\n'
}
