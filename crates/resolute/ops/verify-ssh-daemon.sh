#!/usr/bin/env bash
set -euo pipefail

mode=${1:?The operator must select native, namespace or container.}
gate=${2:?The operator must supply the built platform_channel_gate binary.}
export RUST_TEST_THREADS=2
SUITES=ssh_daemon
export SUITES

if [[ "$mode" == container ]]; then
    daemon=${3:?The operator must supply the built Resolute executable.}
    baked=${4:?The operator must supply the absolute CARGO_BIN_EXE_resolute path baked into the test.}
    image=${RESOLUTE_SSH_DAEMON_IMAGE:-localhost/resolute-ssh-daemon-tools}
    [[ "$baked" == /* && -x "$gate" && -x "$daemon" ]] || {
        echo "The operator must provide both executable artifacts and their compiled absolute daemon path." >&2
        exit 2
    }
    exec podman run --rm --privileged --network none \
        -v "$(readlink -f "$0"):/t/ssh-daemon-runner:ro" -v "$(readlink -f "$gate"):/t/ssh_daemon:ro" \
        -v "$(readlink -f "$daemon"):$baked:ro" "$image" bash /t/ssh-daemon-runner namespace /t/ssh_daemon
fi

if [[ "$mode" == native ]]; then
    : "${RESOLUTE_SSH_DAEMON_FIXTURE:?The operator must supply the disposable peer manifest for a separate private host.}"
    : "${RESOLUTE_SSH_DAEMON_OPERATOR_HOME:?The operator must supply the disposable sshtester passwd home.}"
    if [[ "$(id -un)" != sshtester ]]; then
        echo "The operator must run native mode as the disposable sshtester account." >&2
        exit 2
    fi
    account_home=$(getent passwd "$(id -u)" | cut -d: -f6)
    if [[ "$account_home" != "$RESOLUTE_SSH_DAEMON_OPERATOR_HOME" || "${account_home##*/}" != operator || -e "$account_home/.ssh" || -L "$account_home/.ssh" ]]; then
        echo "The operator must use a disposable passwd home named operator with no existing .ssh directory." >&2
        exit 2
    fi
    exec nice -n 19 "$gate" ssh_daemon --nocapture --test-threads=1
fi
if [[ "$mode" != namespace || ! -f /run/.containerenv ]]; then
    echo "The operator must run namespace mode in a disposable privileged container, or select native mode." >&2
    exit 2
fi
if [[ "${RESOLUTE_SSH_DAEMON_ISOLATED_NETNS:-}" != 1 ]]; then
    exec unshare --net env RESOLUTE_SSH_DAEMON_ISOLATED_NETNS=1 bash "$0" namespace "$gate"
fi

for program in nsenter ip ssh-keygen sshd ssh-agent ssh-add python3 useradd chroot; do
    command -v "$program" >/dev/null || { echo "The operator must add $program to the disposable fixture image." >&2; exit 2; }
done
stage=$(mktemp -d /home/resolute-ssh-daemon-XXXXXXXX)
peer_ns="approved-peer-$$"
peer_netns="/run/netns/$peer_ns"
enter_peer_network_only() {
    nsenter --net="$peer_netns" -- "$@"
}
server=
cleanup() {
    gate_status=$?
    if [[ "$gate_status" -ne 0 && -r "$stage/sshd.log" ]]; then
        cat "$stage/sshd.log" >&2 || true
    fi
    if [[ -n "$server" ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" 2>/dev/null || true
    fi
    ip netns delete "$peer_ns" 2>/dev/null || true
}
trap cleanup EXIT
chmod 755 "$stage"
operator_home="$stage/operator"
useradd -M -d "$operator_home" -p x sshtester
uid=$(id -u sshtester)
gid=$(id -g sshtester)
install -d -m 700 -o "$uid" -g "$gid" "$operator_home"
ip netns add "$peer_ns"
ip link add ssh-daemon type veth peer name ssh-server
ip link set ssh-server netns "$peer_ns"
ip link set lo up
ip addr add 10.203.0.1/30 dev ssh-daemon
ip link set ssh-daemon up
enter_peer_network_only ip link set lo up
enter_peer_network_only ip addr add 10.203.0.2/30 dev ssh-server
enter_peer_network_only ip link set ssh-server up

ssh-keygen -q -t ed25519 -N '' -f "$stage/host"
ssh-keygen -q -t ed25519 -N '' -f "$stage/client"
chown "$uid:$gid" "$stage/client"
chmod 600 "$stage/client"
mkdir -p /run/sshd
port=$(enter_peer_network_only python3 -c 'import socket; s=socket.socket(); s.bind(("10.203.0.2", 0)); print(s.getsockname()[1])')
other_port=$(enter_peer_network_only python3 - "$port" <<'PY'
import socket
import sys
while True:
    with socket.socket() as listener:
        listener.bind(("10.203.0.2", 0))
        chosen = listener.getsockname()[1]
    if chosen != int(sys.argv[1]):
        print(chosen)
        break
PY
)
cat > "$stage/sshd.conf" <<CFG
ListenAddress 10.203.0.2
Port $port
HostKey $stage/host
PidFile $stage/sshd.pid
AuthorizedKeysFile $stage/client.pub
AllowUsers sshtester
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
AllowTcpForwarding no
AllowAgentForwarding no
PermitTTY no
X11Forwarding no
UsePAM no
StrictModes yes
LogLevel VERBOSE
CFG
chmod 644 "$stage/client.pub" "$stage/host.pub"
touch "$stage/sshd.log"
chmod 644 "$stage/sshd.log"
enter_peer_network_only /usr/sbin/sshd -D -E "$stage/sshd.log" -f "$stage/sshd.conf" &
server=$!
python3 - "$port" <<'PY'
import socket
import sys
import time
for _ in range(50):
    try:
        with socket.create_connection(("10.203.0.2", int(sys.argv[1])), timeout=.2):
            break
    except OSError:
        time.sleep(.1)
else:
    raise SystemExit("The disposable sshd did not start. The operator can inspect the fixture sshd.log.")
PY
python3 - "$stage" "$port" "$other_port" <<'PY'
import json
from pathlib import Path
import sys
stage = Path(sys.argv[1])
(stage / "peer.json").write_text(json.dumps(dict(host="10.203.0.2", port=int(sys.argv[2]),
    other_port=int(sys.argv[3]), user="sshtester", key=str(stage / "client"),
    host_public=str(stage / "host.pub"), server_log=str(stage / "sshd.log"), namespace=True)))
PY
mkdir -p "$stage/resolute-home"
chown "$uid:$gid" "$stage/resolute-home"
chroot --userspec="$uid:$gid" / env -u HOME TMPDIR=/var/tmp RESOLUTE_TEST_SCRATCH_BASE=/var/tmp \
    RESOLUTE_SSH_DAEMON_OPERATOR_HOME="$operator_home" RESOLUTE_HOME="$stage/resolute-home" RESOLUTE_SSH_DAEMON_FIXTURE="$stage/peer.json" RESOLUTE_REQUIRE_SANDBOX=1 \
    nice -n 19 /bin/sh -ec '
for suite in $SUITES; do
    /t/$suite --test-threads=1 --nocapture ssh_daemon
done
'
