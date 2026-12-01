#!/bin/bash
# Run as root only in a disposable Linux VM booted with simba-ncm-fixture.
set -euo pipefail
grep -qw simba-ncm-fixture /proc/cmdline || { echo "requires the disposable VM kernel command line simba-ncm-fixture" >&2; exit 1; }
[[ $EUID == 0 ]] || exit 1
[[ -z $(ls /sys/class/udc 2>/dev/null) ]] || { echo "the fixture requires a VM with no existing UDC" >&2; exit 1; }
helper=${SIMBA_NCM_HELPER:-/usr/lib/simba-server/link/ncm}
scratch=$(mktemp -d)
space=simba-test
ip netns add "$space"
gateway= backend= tunnel=
cleanup() {
    for pid in "$gateway" "$backend" "$tunnel"; do [[ -z $pid ]] || kill "$pid" 2>/dev/null || true; done
    ip netns del "$space" || true
    "$helper" down || true
    rm -rf "$scratch"
}
trap cleanup EXIT
modprobe dummy_hcd
modprobe cdc_ncm
plug() {
    "$helper" up
    gadget=$(cat /sys/kernel/config/usb_gadget/simba/functions/ncm.simba/ifname)
    for ((i=0; i<100; i++)); do
        host=
        for dev in /sys/class/net/*; do
            if [[ $(basename "$(readlink -f "$dev/device/driver")") == cdc_ncm ]]; then host=${dev##*/}; break; fi
        done
        [[ -n $host ]] && break
        sleep .05
    done
    [[ -n $host ]]
    ip link set "$host" netns "$space"
    ip -n "$space" link set lo up
    ip -n "$space" link set "$host" up
    ip netns exec "$space" ip -6 addr replace fe80::2/64 dev "$host" nodad
    index=$(ip netns exec "$space" cat "/sys/class/net/$host/ifindex")
}
transmit() {
    for ((i=0; i<30; i++)); do
        if grep -q SHA-256 "$scratch/server.log" && ip netns exec "$space" ping -6 -c 1 -W 1 "fe80::1%$host" >/dev/null; then break; fi
        sleep .1
    done
    simba doctor
    ip netns exec "$space" simba-client doctor
    ip netns exec "$space" simba-client discover --seconds 3 --json > "$scratch/peers"
    cat "$scratch/peers"
    grep -Eq '"direct"[[:space:]]*:[[:space:]]*true' "$scratch/peers"
    ip netns exec "$space" env SIMBA_STATE_DIR="$scratch/client" simba-client tunnel "[fe80::1%$index]:47918" > "$scratch/port" &
    tunnel=$!
    for ((i=0; i<100; i++)); do
        [[ -s $scratch/port ]] && break
        kill -0 "$tunnel" || { cat "$scratch/server.log"; exit 1; }
        sleep .1
    done
    port=$(cat "$scratch/port")
    [[ $port == 127.0.0.1:* ]]
    reply=$(ip netns exec "$space" bash -c 'exec 4<>/dev/tcp/127.0.0.1/"$1"; echo ncm-direct >&4; read -t 5 -r answer <&4; echo "$answer"' -- "${port##*:}")
    [[ $reply == ncm-direct ]]
    expected=$(SIMBA_STATE_DIR="$scratch/client" simba-client identity)
    test -f "$scratch/robot/clients/$expected"
}

# First power-on: the USB link is present before the gateway starts.
plug
chmod 0755 "$scratch"
mkdir "$scratch/robot"
chown 65534:65534 "$scratch/robot"
ip link set lo up
busybox tcpsvd 127.0.0.1 3389 /bin/cat >/dev/null 2>&1 &
backend=$!
setpriv --reuid=65534 --regid=65534 --clear-groups simba-server --state-dir "$scratch/robot" serve --lan off >"$scratch/server.log" 2>&1 &
gateway=$!
transmit
kill "$tunnel"
wait "$tunnel" || true
tunnel=
"$helper" down
: > "$scratch/port"

# Hot replug: the running gateway sees a newly enumerated interface.
plug
transmit
[[ $(ls "$scratch/robot/clients" | wc -l) == 1 ]]
echo "PASS USB NCM: cold boot and hot replug, direct discovery, device enrollment and QUIC payload"
