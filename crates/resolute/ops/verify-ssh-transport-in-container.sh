#!/bin/sh
set -eu
CRATE="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
IMAGE="${RESOLUTE_SSH_TEST_IMAGE:-localhost/resolute-ssh-tools}"
ENGINE="${RESOLUTE_CONTAINER_ENGINE:-podman}"
if [ "$#" -ne 5 ]; then
    printf '%s\n' 'Usage: verify-ssh-transport-in-container.sh <host-offer-test> <library-test> <resolute> <ssh-shim-test> <tcp-shim-test>' >&2
    printf '%s\n' 'The operator must build all five artifacts from the current tree in one target directory. This runner never builds Rust targets.' >&2
    exit 2
fi
for binary in "$@"; do
    if [ ! -x "$binary" ]; then
        printf 'The artifact %s is not executable. The operator must rebuild that target.\n' "$binary" >&2
        exit 2
    fi
done
command -v "$ENGINE" >/dev/null 2>&1 || { printf '%s\n' 'The container engine is missing. The operator must install Podman or select the approved house wrapper with RESOLUTE_CONTAINER_ENGINE.' >&2; exit 2; }
if ! "$ENGINE" image exists "$IMAGE"; then
    "$ENGINE" build -t "$IMAGE" -f "$CRATE/ops/ssh-transport-tools.Containerfile" "$CRATE/ops"
fi
GATE="$(readlink -f "$1")"
LIBRARY="$(readlink -f "$2")"
EXECUTABLE="$(readlink -f "$3")"
SSH_SHIM="$(readlink -f "$4")"
TCP_SHIM="$(readlink -f "$5")"
"$ENGINE" run --rm -i --privileged --network none \
    -e RESOLUTE_REQUIRE_SANDBOX=1 -e RESOLUTE_TEST_EXECUTABLE=/t/resolute \
    -e TMPDIR=/var/tmp -e RUST_TEST_THREADS=2 \
    -v "$GATE:/t/ssh_host_key_offer_gate:ro" -v "$LIBRARY:/t/ssh_transport:ro" -v "$EXECUTABLE:/t/resolute:ro" \
    -v "$SSH_SHIM:/t/ssh_transport_shim_gate:ro" -v "$TCP_SHIM:/t/tcp_connect_shim_gate:ro" \
    "$IMAGE" sh -ec '
        mkdir -p /run/sshd
        ip address add 10.203.0.1/32 dev lo
        ip link set lo up
        useradd -m -p x transport-owner
        exec chroot --userspec="$(id -u transport-owner):$(id -g transport-owner)" / /usr/bin/env -u HOME /bin/sh -s
    ' <<'INNER'
set -eu
for program in /usr/bin/ssh /usr/sbin/sshd /usr/bin/ssh-agent /usr/bin/ssh-add /usr/bin/ssh-keygen /usr/bin/git /usr/bin/rsync /usr/bin/sftp /usr/bin/scp; do
    test -x "$program" || { printf "The image lacks %s. The operator must rebuild the SSH test image.\n" "$program" >&2; exit 2; }
done
/t/resolute __ssh-host-key ORDER NONE NONE || { printf '%s\n' 'The Resolute artifact cannot run in this image. The operator must provide matching libc or Linux-musl artifacts.' >&2; exit 2; }
/usr/bin/ssh -V
SUITES="ssh_host_key_offer_gate ssh_transport ssh_transport_shim_gate tcp_connect_shim_gate"
for suite in $SUITES; do
    case "$suite" in
        ssh_transport)
            /t/$suite --test-threads=2 --nocapture security::restricted_agent::tests:: security::ssh_known_hosts::tests:: security::ssh_transport::service_gate::
            ;;
        *)
            /t/$suite --test-threads=2 --nocapture
            ;;
    esac
done
printf '%s\n' 'Measured real daemon authentication, filtered agent, strict host keys, approved client families, framed bridge and TCP shim with required namespace confinement.'
INNER
