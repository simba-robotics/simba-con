#!/bin/sh
# Integration test for a dedicated EVDI card in an isolated Linux guest.
set -eu
card=${1:?pass an unused dedicated /dev/dri/cardN}
case "$card" in /dev/dri/card[0-9]*) ;; *) exit 2;; esac
node=${card##*/}
[ "$(basename "$(readlink -f "/sys/class/drm/$node/device/driver")")" = evdi ]
private=$(mktemp -d)
lease=
cleanup() {
    if [ -n "$lease" ]; then kill "$lease" 2>/dev/null || true; wait "$lease" 2>/dev/null || true; fi
    rm -f "$private/lease.log"
    rmdir "$private"
}
trap cleanup EXIT
for mode in 1280x720 1920x1080; do
    simba-session evdi "$card" "$mode" >"$private/lease.log" 2>&1 &
    lease=$!
    for interval in $(seq 1 80); do
        grep -q "$mode@60" "$private/lease.log" && break
        kill -0 "$lease" 2>/dev/null || { cat "$private/lease.log"; exit 1; }
        sleep .1
    done
    connector=$(awk -v m="$mode@60" '$2==m{print $1; exit}' "$private/lease.log")
    test -n "$connector"
    path="/sys/class/drm/$connector"
    grep -qx connected "$path/status"
    grep -qx "$mode" "$path/modes"
    edid-decode --check "$path/edid" | grep -q 'EDID conformity: PASS'
    kill -TERM "$lease"
    wait "$lease"
    lease=
    grep -qx disconnected "$path/status"
    echo "$connector: $mode at 60 Hz connected, validated, disconnected"
done
