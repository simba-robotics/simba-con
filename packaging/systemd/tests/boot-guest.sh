#!/usr/bin/env bash
# Run as root in a disposable, booted Debian/Ubuntu VM with systemd and iproute2.
# Pass an initial server .deb, a newer server .deb, and a native simba-client binary.
set -euo pipefail
[[ $# == 3 && $EUID == 0 ]] || { echo "Usage (guest root): $0 INITIAL.deb UPGRADE.deb CLIENT" >&2; exit 2; }
systemd-detect-virt --vm --quiet || { echo 'This fixture requires a disposable VM.' >&2; exit 1; }
base=$(realpath "$1"); upgrade=$(realpath "$2"); client=$(realpath "$3")
unit=simba-server.service
[[ $(systemctl show -p LoadState --value "$unit") == not-found && -x $client ]]
for package in "$base" "$upgrade"; do [[ $(dpkg-deb -f "$package" Package) == simba-server ]]; done
dpkg --compare-versions "$(dpkg-deb -f "$upgrade" Version)" gt "$(dpkg-deb -f "$base" Version)"
[[ -z $(loginctl list-sessions --no-legend) ]]
export SYSTEMD_PAGER=cat

# A mask placed before installation must leave a fully configured, inactive package.
systemctl mask "$unit"
dpkg -i "$base"
[[ $(systemctl is-enabled "$unit" || :) == masked ]]
! systemctl is-active --quiet "$unit" || exit 1
systemctl unmask "$unit"
dpkg -i "$upgrade"
[[ $(systemctl is-enabled "$unit" || :) == disabled ]]
! systemctl is-active --quiet "$unit" || exit 1
dpkg --purge simba-server

dpkg -i "$base"
systemctl is-enabled --quiet "$unit"
systemctl is-active --quiet "$unit"
# User stopped the process but kept boot enabled. An upgrade must preserve both choices.
systemctl stop "$unit"
dpkg -i "$upgrade"
systemctl is-enabled --quiet "$unit"
! systemctl is-active --quiet "$unit" || exit 1
systemctl disable "$unit"
dpkg -i "$upgrade"
[[ $(systemctl is-enabled "$unit" || :) == disabled ]]
! systemctl is-active --quiet "$unit" || exit 1
systemctl enable --now "$unit"
pid=$(systemctl show -p MainPID --value "$unit")
[[ $pid != 0 ]]

# Add a LAN after the gateway is running. Browse and authenticate from a separate host namespace.
ns=simba-boot-peer
ip netns add "$ns"
trap 'ip netns del "$ns"; ip link del simba-boot0 2>/dev/null || true' EXIT
ip link add simba-boot0 type veth peer name eth0 netns "$ns"
ip addr add 192.0.2.1/24 dev simba-boot0
ip link set simba-boot0 up
ip -n "$ns" link set lo up
ip -n "$ns" addr add 192.0.2.2/24 dev eth0
ip -n "$ns" link set eth0 up
for attempt in {1..4}; do
    records=$(ip netns exec "$ns" "$client" discover --seconds 2 --json)
    if python3 -c 'import json,sys; sys.exit(not any(p["address"] == "192.0.2.1:47918" and not p["direct"] for p in json.load(sys.stdin)))' <<<"$records"; then break; fi
    [[ $attempt != 4 ]] || { echo "Late LAN was not discovered: $records" >&2; exit 1; }
done
fingerprint=$(simba-server --state-dir /var/lib/simba-connect fingerprint)
[[ $(ip netns exec "$ns" "$client" fingerprint 192.0.2.1) == "$fingerprint" ]]
[[ $(systemctl show -p MainPID --value "$unit") == "$pid" ]]
[[ -z $(loginctl list-sessions --no-legend) ]]
echo 'PASS: mask, first install, stopped/disabled upgrades, late LAN discovery and QUIC identity without a user login'
