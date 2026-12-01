#!/usr/bin/env bash
# Exercise physical-seat commands on a private software compositor and loopback network.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --inside ]]; then
    cargo build --locked -p simba-session -p simba-seat
    cargo test --locked -p simba-seat --test control --no-run
    exec unshare --map-current-user --keep-caps --net -- "$PWD/scripts/smoke-seat.sh" --inside
fi
ip link set lo up
unset SWAYSOCK I3SOCK WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY DBUS_SESSION_BUS_ADDRESS
private=$(mktemp -d)
export XDG_RUNTIME_DIR="$private" XDG_CONFIG_HOME="$private/config" XDG_SEAT=seat0
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman
printf '%s\n' 'xwayland disable' > "$private/sway.conf"
setpriv --inh-caps=-all --ambient-caps=-all --bounding-set=-all sway -c "$private/sway.conf" > "$private/sway.log" 2>&1 &
sway_pid=$!
cleanup() { kill "$sway_pid" 2>/dev/null || true; wait "$sway_pid" 2>/dev/null || true; rm -rf "$private"; }
trap cleanup EXIT
shopt -s nullglob
for ((i=0; i<100; i++)); do
    ipc=("$private"/sway-ipc.*.sock)
    if (( ${#ipc[@]} == 1 )); then break; fi
    if ! kill -0 "$sway_pid" 2>/dev/null; then cat "$private/sway.log" >&2; exit 1; fi
    sleep 0.05
done
[[ ${#ipc[@]} == 1 ]] || { cat "$private/sway.log" >&2; exit 1; }
export SWAYSOCK="${ipc[0]}" WAYLAND_DISPLAY=wayland-1 SIMBA_TEST_PRIVATE_SEAT=1
cargo test --locked --offline -p simba-seat --test control -- --ignored --nocapture
