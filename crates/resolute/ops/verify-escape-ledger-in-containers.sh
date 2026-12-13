#!/bin/sh
set -eu
OPS="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
failed=0
for script in verify-sandbox-in-container.sh verify-egress-bridge-in-container.sh verify-plugin-egress-in-container.sh verify-process-tree-in-container.py verify-tool-tree-in-container.py verify-privilege-and-ring-in-container.py; do
    printf '\n--- %s\n' "$script"
    case "$script" in
        *.py) interpreter=python3 ;;
        *) interpreter=sh ;;
    esac
    if "$interpreter" "$OPS/$script"; then
        printf '%s: measured successfully\n' "$script"
    else
        printf '%s: INCOMPLETE OR BREACHED — not a clean sheet\n' "$script" >&2
        failed=1
    fi
done
[ "$failed" -eq 0 ] || exit 1
printf 'All escape-ledger and container enforcement drives completed.\n'
