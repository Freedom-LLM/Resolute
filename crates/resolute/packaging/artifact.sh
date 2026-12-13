#!/bin/sh

artifact_name() {
    _version="$1"
    case "$2" in
        x86_64-unknown-linux-musl | x86_64 | amd64)
            echo "resolute-v$_version-x86_64-linux-musl" ;;
        aarch64-unknown-linux-musl | aarch64 | arm64)
            echo "resolute-v$_version-aarch64-linux-musl" ;;
        x86_64-unknown-linux-gnu)
            echo "resolute-v$_version-x86_64-linux-gnu" ;;
        aarch64-unknown-linux-gnu)
            echo "resolute-v$_version-aarch64-linux-gnu" ;;
        *) return 1 ;;
    esac
}

built_by_cargo() {
    sed -n 's/.*"executable":"\([^"]*\/resolute\)".*/\1/p' "$1" | tail -n 1
}
