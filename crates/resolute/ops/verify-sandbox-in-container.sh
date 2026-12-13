#!/bin/sh

set -eu

CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="$(CDPATH='' cd -- "$CRATE/../.." && pwd)"
TARGET=x86_64-unknown-linux-musl
IMAGE="${RESOLUTE_TEST_IMAGE:-docker.io/library/bash:5@sha256:61962062d969cb46dfc2bad061d36342406fa485f64f246aa7e95693ca07df1f}"
TOOLS="netcat-openbsd~=1.234 python3~=3.14 minisign~=0.12 git~=2.54 nodejs~=24 make~=4.4 curl~=8 wget~=1 parallel~=20260322 perl~=5.42"
PROGRAMS="sh bash cat ls kill python3 nc minisign git node make curl wget chmod mkfifo parallel perl sem"
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}"
SUITES="a_program_without_a_shebang_is_refused_gate session_disk_and_mount_guards_gate sandbox_namespaces sandbox_confinement seccomp_filter plugin_filesystem_confinement sandbox_escape_gate session_tools_run_in_their_own_namespaces_gate project_home_boundary_gate skill_temp_boundary_gate sandbox_local_services_gate a_granted_folder_swapped_for_a_link_is_never_bound_gate a_native_tool_is_confined_to_its_project_gate a_refused_present_ceiling_prevents_spawn_gate sandbox_promises_gate the_reported_holder_is_the_namespace_the_tool_enters_gate managed_tool_persistence_gate approved_paths_landlock_gate folder_grants_enforcement_gate evidence_bash_gate git_read_launch_gate"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v podman >/dev/null 2>&1 ||
    die "podman not found. It is the only way to reach a host that grants namespaces from here."

MANAGER="$(podman info --format '{{.Host.CgroupManager}}' 2>/dev/null)" ||
    die "podman info did not answer, so this account's podman cannot be checked before measuring."
[ "$MANAGER" = systemd ] ||
    die "podman runs this account's containers under the $MANAGER cgroup manager, which cannot delegate the cpu, memory and pids controllers the resource rows measure. Rootless podman needs a systemd user session for that: run 'loginctl enable-linger $(id -un)' as root, or run this script from an account that has one. Nothing was measured."

test_executable() {
    _suite="$1"
    _listing="$(mktemp)"
    ( cd "$CRATE" && cargo test --locked --no-run --target "$TARGET" --test "$_suite" --message-format=json ) > "$_listing" ||
        { rm -f "$_listing"; die "the $_suite suite did not build for $TARGET. A suite that did not build has no binary to run, and a binary left from an earlier build is not this tree."; }
    _exe="$(sed -n 's/.*"executable":"\([^"]*\/'"$_suite"'-[0-9a-f]*\)".*/\1/p' "$_listing" | tail -1)"
    rm -f "$_listing"
    [ -n "$_exe" ] && [ -x "$_exe" ] ||
        die "cargo built $_suite for $TARGET and did not say where the binary is."
    printf '%s\n' "$_exe"
}

say "Building the sandbox binary for $TARGET"
( cd "$CRATE" && cargo build --locked --target "$TARGET" --bin resolute >/dev/null )

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT INT TERM

for suite in $SUITES; do
    built="$(test_executable "$suite")"
    cp "$built" "$STAGE/$suite"
done

LIB_LISTING="$STAGE/library.json"
( cd "$CRATE" && cargo test --locked --no-run --target "$TARGET" --lib --message-format=json ) > "$LIB_LISTING"
LIB_EXE="$(sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' "$LIB_LISTING" | tail -1)"
[ -n "$LIB_EXE" ] && [ -x "$LIB_EXE" ] || die "cargo did not identify the library test executable."
cp "$LIB_EXE" "$STAGE/disk-library"
rm -f "$LIB_LISTING"

BAKED="$BUILT/$TARGET/debug/resolute"
[ -x "$BAKED" ] || die "$BAKED is missing. Run: cargo build --target $TARGET"
cp "$BAKED" "$STAGE/resolute-cli"
cp "$BUILT/$TARGET/debug/resolute" "$STAGE/resolute"
{
    printf '#!/bin/sh\n'
    printf 'for program in %s; do command -v "$program" >/dev/null 2>&1 || echo "nobody cannot run $program."; done\n' "$PROGRAMS"
    printf 'minisign -v >/dev/null 2>&1 || echo "nobody cannot run minisign -v, so the release row cannot sign."\n'
    printf '/t/resolute doctor 2>&1 | grep -q "GREEN   Namespace support" || { echo "nobody cannot build a tool tree here, so the process, privilege and symlink rows would stand down:"; /t/resolute doctor 2>&1 | grep -iE -A3 namespace; }\n'
} > "$STAGE/preflight"
chmod 755 "$STAGE" "$STAGE"/*

PREPARING="resolute-attack-tools-$$"
INSTALLED="$(podman run --name "$PREPARING" --network host "$IMAGE" \
    sh -c "apk add --no-cache $TOOLS >/dev/null && apk info -v")" ||
    { podman rm -f "$PREPARING" >/dev/null 2>&1; die "the tools the suites run ($TOOLS) could not be installed in $IMAGE. Each is pinned to a release series; if the image's Alpine branch no longer serves one, move that pin to the series it serves and say so with the ledger."; }
podman commit -q "$PREPARING" localhost/resolute-attack-tools >/dev/null
podman rm -f "$PREPARING" >/dev/null
IMAGE=localhost/resolute-attack-tools
NAMES="$(printf '%s\n' $TOOLS | sed 's/[~=<>].*//' | tr '\n' '|' | sed 's/|$//')"
say "Installed for the suites, the exact builds this ledger measures with:"
printf '%s\n' "$INSTALLED" | grep -E "^($NAMES)-[0-9]" | sed 's/^/  /' || true

say ""
say "Running the sandbox suites inside $IMAGE"
say ""

podman run --rm \
    --log-driver=k8s-file \
    --privileged \
    -e RESOLUTE_REQUIRE_SANDBOX=1 \
    -v "$STAGE:/t:ro" \
    -v "$STAGE/resolute-cli:$BAKED:ro" \
    -w /work --tmpfs /work --tmpfs /tmp \
    "$IMAGE" \
    sh -c '
        set -eu
        export HOME=/root
        if [ ! -x /bin/bash ]; then
            ln -s "$(command -v bash)" /bin/bash
        fi
        refused() { echo "error: refused before measuring: $*" >&2; exit 3; }
        if [ -w /sys/fs/cgroup/cgroup.subtree_control ] &&
           [ -z "$(cat /sys/fs/cgroup/cgroup.subtree_control)" ]; then
            mkdir -p /sys/fs/cgroup/init 2>/dev/null &&
                echo $$ > /sys/fs/cgroup/init/cgroup.procs &&
                echo "+cpu +memory +pids" > /sys/fs/cgroup/cgroup.subtree_control ||
                refused "this container was given a cgroup it cannot divide, so the resource rows could not be measured."
        fi
        for controller in cpu memory pids; do
            grep -qw "$controller" /sys/fs/cgroup/cgroup.subtree_control ||
                refused "the $controller controller is not delegated to this container (delegated: $(cat /sys/fs/cgroup/cgroup.subtree_control))."
        done
        echo "delegated: $(cat /sys/fs/cgroup/cgroup.subtree_control)"
        if [ ! -d /etc/alternatives ]; then
            mkdir /etc/alternatives
            ln -s /bin/busybox /etc/alternatives/awk
            ln -sf /etc/alternatives/awk /usr/bin/awk
        fi
        chmod 777 /work
        chmod 755 /
        chmod a+rx "$(readlink -f "$(command -v python3)")" "$(readlink -f "$(command -v nc)")"
        chmod a+rX /usr/lib/libpython3* /usr/lib/libbsd.so* /usr/lib/libmd.so*
        chmod -R a+rX /usr/lib/python3*
        chown nobody /sys/fs/cgroup /sys/fs/cgroup/cgroup.procs /sys/fs/cgroup/init/cgroup.procs
        unready="$(su -s /bin/sh nobody -c /t/preflight 2>&1)" || unready="$unready (the check itself failed)"
        [ -z "$unready" ] || refused "$unready"
        echo "--- resolute doctor, sandbox rows"
        /t/resolute doctor 2>&1 | grep -iE "namespace|seccomp|resource limits" || true
        echo ""
        export RESOLUTE_TEST_EXECUTABLE=/t/resolute
        failed=0
        for suite in '"$SUITES"'; do
            echo "--- $suite"
            if [ "$suite" = sandbox_escape_gate ]; then
                su -s /bin/sh nobody -c "/t/$suite --exact every_attack_runs_and_the_ledger_has_no_unmeasured_rows --nocapture" >/tmp/suite.out 2>&1 || failed=1
            elif [ "$suite" = sandbox_local_services_gate ]; then
                /t/$suite landlock_abi_ --test-threads=1 --nocapture >/tmp/suite.out 2>&1 || failed=1
                /t/$suite --exact a_namespaced_tool_cannot_connect_to_operator_service_sockets_or_write_operator_job_queues --test-threads=1 --nocapture >>/tmp/suite.out 2>&1 || failed=1
                /t/$suite --exact a_namespaced_read_folder_grant_does_not_grant_operator_service_connections --test-threads=1 --nocapture >>/tmp/suite.out 2>&1 || failed=1
            else
                /t/$suite --test-threads=1 --nocapture >/tmp/suite.out 2>&1 || failed=1
            fi
            cat /tmp/suite.out
        done
        (
            export TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp PARALLEL_PROFILE_EXECUTABLE=/usr/bin/parallel
            failed=0
            for profile in default_profile_worker passed_xdg_worker; do
                for route in bounded process landlock evidence; do
                    selector=sandbox::run::parallel_home_gates::$profile
                    printf '"'"'\nprofile-cell=%s route=%s\n'"'"' "$profile" "$route"
                    receipt=/tmp/selected-gate.log
                    required=1
                    case "$route" in evidence) required=0;; esac
                    if PARALLEL_PROFILE_ROUTE="$route" RESOLUTE_REQUIRE_SANDBOX="$required" /t/disk-library --exact "$selector" --ignored --nocapture --test-threads=1 > "$receipt" 2>&1; then
                        grep -q '"'"'test result: ok. 1 passed; 0 failed; 0 ignored;'"'"' "$receipt" || failed=1
                        if [ "$required" = 0 ]; then
                            grep -Fq "Evidence'"'"'s TMPDIR is read-only by design, so GNU parallel cannot run" "$receipt" && grep -q "is not measured here:" "$receipt" || failed=1
                            printf '"'"'cell-outcome=UNMEASURED\n'"'"'
                        else
                            if grep -q '"'"'is not measured here:'"'"' "$receipt"; then failed=1; fi
                            printf '"'"'cell-outcome=GREEN\n'"'"'
                        fi
                    else failed=1; fi
                    cat "$receipt"
                    if [ "$required" = 0 ]; then
                        printf '"'"'\nrequired-negative-control=%s route=%s\n'"'"' "$profile" "$route"
                        if PARALLEL_PROFILE_ROUTE="$route" RESOLUTE_REQUIRE_SANDBOX=1 /t/disk-library --exact "$selector" --ignored --nocapture --test-threads=1 > "$receipt" 2>&1; then failed=1; fi
                        grep -q '"'"'test result: FAILED. 0 passed; 1 failed;'"'"' "$receipt" || failed=1
                        grep -q '"'"'RESOLUTE_REQUIRE_SANDBOX asks this run to measure'"'"' "$receipt" || failed=1
                        cat "$receipt"
                    fi
                done
                printf '"'"'\nunknown-route-negative-control=%s\n'"'"' "$profile"
                if PARALLEL_PROFILE_ROUTE=unknown RESOLUTE_REQUIRE_SANDBOX=1 /t/disk-library --exact "sandbox::run::parallel_home_gates::$profile" --ignored --nocapture --test-threads=1 > /tmp/selected-gate.log 2>&1; then failed=1; fi
                grep -q '"'"'unknown parallel profile route: unknown'"'"' /tmp/selected-gate.log || failed=1
                grep -q '"'"'test result: FAILED. 0 passed; 1 failed;'"'"' /tmp/selected-gate.log || failed=1
                cat /tmp/selected-gate.log
            done
            exit "$failed"
        ) || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library private_egress --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library --exact sandbox::run::parallel_home_gates::parent_components_in_passed_xdg_paths_are_refused_on_every_route --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library --exact sandbox::run::parallel_home_gates::trusted_profile_overlays_remain_readable_under_evidence_confinement --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library sandbox::netns::parallel_reset_gates:: --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library sandbox::spawn::parallel_mount_gates:: --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library --exact sandbox::evidence::tests::namespace_evidence --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library under_no_network_only_an_anonymous_local_stream_pair_is_made --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::disk::tests::does_the_reserve_guard_poll_on_the_real_filesystem --ignored --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact backup::tests::a_backup_keeps_the_free_disk_reserve_and_takes_back_what_it_wrote --ignored --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::netns::tests::session_tmp_is_pinned_without_a_user_folder_grant --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::namespace_automation_replacements_refuse_before_exec --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::namespace_configured_virtual_environment_blocks_host_runtime_changes --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::namespace_configured_runtime_prefix_blocks_host_runtime_changes --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::namespace_mount_stages_cover_automation_and_evidence --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp /t/disk-library --exact sandbox::evidence::tests::namespace_evidence --nocapture --test-threads=1 || failed=1
        TMPDIR=/var/tmp /t/disk-library --exact sandbox::evidence::tests::namespace_evidence_refuses_fifos_created_after_the_scan --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact session::turn::tests::approved_git_config_runs_in_the_namespace_tree --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact tools::process::tests::background_git_protection_follows_the_operator_answer --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact tools::process::tests::a_background_continue_of_a_conflicted_rebase_names_the_read_only_operation_state --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::a_git_metadata_ancestor_changed_before_open_never_supplies_a_mount --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::spawn::tests::approved_git_metadata_has_no_readonly_overlay --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact tools::paths::tests::git_automation_resolves_links_and_worktree_metadata --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact tools::exec::tests::a_sandboxed_continue_of_a_conflicted_rebase_names_the_read_only_operation_state --nocapture --test-threads=1 || failed=1
        /t/disk-library --exact sandbox::catastrophic::a_login_shell_reads_cdpath_from_the_home_it_runs_in::a_profile_in_the_confined_home_that_sets_cdpath_is_what_the_login_shell_says --nocapture --test-threads=1 || failed=1
        exit $failed
    '

say ""
say "Sandbox suites verified in a container. The two GNU parallel Evidence profile cells are"
say "UNMEASURED because Evidence TMPDIR is read-only by design; their required-measurement"
say "controls failed as required. Required positive gates passed with RESOLUTE_REQUIRE_SANDBOX=1."
say "The doctor rows above are printed for reading and are not checked by this script."
say "sandbox_local_services_gate ran its Landlock ABI and namespaced operator-service rows; its"
say "no-namespace rows need a host that refuses user namespaces."
