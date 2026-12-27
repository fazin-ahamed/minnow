#!/bin/bash
# Run a command between two private network namespaces. No host network changes.
set -eu
if [[ ${1:-} != --inside ]]; then
    if (( $# == 0 )); then echo "Use --verify, --backup, --mptcp[-failover|-tcp|-disabled|-filtered] or a test command" >&2; exit 2; fi
    if [[ $1 == --verify || $1 == --backup || $1 =~ ^--mptcp(-failover|-tcp|-disabled|-filtered)?$ ]]; then
        runner=$(cargo test --locked --release --no-run --message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    event=json.loads(line)
    if event.get("executable") and event.get("profile",{}).get("test"):
        print(event["executable"])')
        test -x "$runner"
        export MINNOW_LAB=$1
        set -- "$runner" --exact engine::tests::link_lab --ignored --nocapture
    fi
    exec unshare --user --map-root-user --net --mount --pid --fork --kill-child bash "$0" --inside "$@"
fi
shift
[[ $$ -eq 1 ]] || exit 2
home=$(mktemp -d)
trap 'rm -rf -- "$home"' EXIT
export HOME="$home" XDG_DATA_HOME="$home/data" XDG_CONFIG_HOME="$home/conf" XDG_CACHE_HOME="$home/cache" XDG_RUNTIME_DIR="$home/run"
mkdir -p "$HOME/Downloads" "$XDG_DATA_HOME/minnow" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
ip link set lo up
unshare --net sleep infinity &
peer=$!
# Child PIDs here are relative to our PID namespace. Open a proc mount for nsenter.
mount --make-rprivate /
mount -t proc proc /proc
while [[ $(readlink /proc/self/ns/net) = "$(readlink "/proc/$peer/ns/net")" ]]; do sleep .01; done
remote() { nsenter --net --target "$peer" -- "$@"; }
rx_bytes() { awk -v iface="$1:" '$1 == iface { print $2 }' /proc/net/dev; }
remote ip link set lo up
remote ip address add 198.18.0.1/24 dev lo
for i in {2..9}; do remote ip address add 198.18.0.$i/32 dev lo; done
for i in 1 2; do
    ip link add name link$i type veth peer name seed$i netns "$peer"
    ip address add 10.75.$i.1/24 dev link$i
    ip link set link$i up
    ip route add default via 10.75.$i.2 dev link$i metric $i
    remote ip address add 10.75.$i.2/24 dev seed$i
    remote ip link set seed$i up
    remote tc qdisc add dev seed$i root tbf rate $((40/i))mbit burst 96kb latency 80ms
    # Accept return traffic for peers reachable on either link.
    echo 2 > "/proc/sys/net/ipv4/conf/link$i/rp_filter"
done
if [[ ${MINNOW_LAB:-} == --mptcp* ]]; then
    # Only touch the isolated client and seed namespaces.
    ip mptcp limits set subflows 2 add_addr_accepted 0
    ip mptcp endpoint add 10.75.2.1 dev link2 subflow
    remote ip mptcp limits set subflows 2 add_addr_accepted 0
    if [[ $MINNOW_LAB == --mptcp-disabled ]]; then
        echo 0 > /proc/sys/net/mptcp/enabled
    elif [[ $MINNOW_LAB == --mptcp-filtered ]]; then
        # Simulate an access network that drops SYNs with the MPTCP option.
        iptables -A OUTPUT -p tcp --dport 6881 --tcp-option 30 -j DROP
    fi
fi
remote python3 scripts/local-swarm.py "$HOME" &
for i in {1..100}; do
    if [[ -s "$HOME/lab.torrent" ]]; then break; fi
    sleep .05
done
test -s "$HOME/lab.torrent"
if [[ ${MINNOW_LAB:-} == --backup || ${MINNOW_LAB:-} == --mptcp-failover ]]; then
    (while [[ ! -e "$HOME/start" ]]; do sleep .05; done
     sleep 2
     ip link set link1 down
     rx_bytes link2 > "$HOME/cut") &
fi
"$@"
if [[ -n ${MINNOW_LAB:-} ]]; then
    echo "$(cat "$HOME/expected")  $HOME/Downloads/Minnow lab.bin" | sha256sum --check
fi
if [[ ${MINNOW_LAB:-} == --mptcp* ]]; then
    test "$(wc -l < "$HOME/accepted")" -eq 1
    first=$(rx_bytes link1)
    second=$(rx_bytes link2)
    echo "One peer connection, received $first and $second bytes on the two links."
    (( first > 1048576 ))
    if [[ $MINNOW_LAB == --mptcp || $MINNOW_LAB == --mptcp-failover ]]; then
        (( second > 1048576 ))
    else
        (( second < 1048576 ))
    fi
    if [[ $MINNOW_LAB == --mptcp-failover ]]; then
        cut=$(cat "$HOME/cut")
        (( cut > 1048576 && second - cut > 1048576 ))
    elif [[ $MINNOW_LAB == --mptcp-filtered ]]; then
        iptables -nvL OUTPUT | awk '$3 == "DROP" && $1 > 0 { seen=1 } END { exit !seen }'
    fi
fi
