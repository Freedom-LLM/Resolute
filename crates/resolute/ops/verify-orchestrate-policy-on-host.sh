#!/bin/sh
set -eu
: "${CARGO_TARGET_DIR:?Choose an isolated build directory}"
export RESOLUTE_REQUIRE_SANDBOX=1
timeout --kill-after=10s 1800s cargo test -p resolute --test a_container_receives_limits_and_session_ownership_gate -- --nocapture < /dev/null
row=tools::orchestrate::tests::against_a_real_runtime_a_project_volume_keeps_the_held_inode_or_refuses_a_swap
result="$(timeout --kill-after=10s 1800s cargo test -p resolute --lib -- --exact "$row" --nocapture < /dev/null 2>&1)" || {
    printf '%s\n' "$result" >&2
    exit 1
}
printf '%s\n' "$result"
case "$result" in
    *"test $row ... ok"*) ;;
    *) printf '%s\n' "The real project-volume row did not run. The maintainer must restore its exact test name in this script." >&2; exit 1 ;;
esac
case "$result" in
    *"test result: ok. 1 passed; 0 failed"*) ;;
    *) printf '%s\n' "The real project-volume measurement did not pass exactly once. The operator must restore the reported runtime or fixture image; the maintainer must fix a failed mount or swap refusal." >&2; exit 1 ;;
esac
