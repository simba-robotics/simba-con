#!/usr/bin/env bash
# Install the system gateway and its desktop settings tool on a systemd Linux host.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
usage() { echo 'Usage: install-server-systemd.sh [--destdir STAGING_DIRECTORY] [PATH_TO_SIMBA_SERVER]'; }
stage=
if [[ ${1:-} == --help || ${1:-} == -h ]]; then usage; exit 0; fi
if [[ ${1:-} == --destdir ]]; then
    [[ $# -ge 2 && -d $2 ]] || { usage >&2; exit 2; }
    stage=$(cd "$2" && pwd -P)
    [[ $stage != / ]] || { echo 'Use a staging directory other than /.' >&2; exit 2; }
    shift 2
fi
[[ $# -le 1 ]] || { usage >&2; exit 2; }
binary=${1:-$repo/target/release/simba-server}
[[ -f $binary && -x $binary ]] || { echo "Missing executable: $binary" >&2; exit 1; }
unit=simba-server.service
if [[ -z $stage ]]; then
    [[ $EUID == 0 && -d /run/systemd/system ]] || { echo 'Run as root on a booted systemd host.' >&2; exit 1; }
    exec 9>/run/lock/simba-server-install.lock
    flock 9
    prior_state=$(systemctl show -p LoadState --value "$unit")
fi
settings=$repo/tools/server-settings
pending=
trap '[[ -z $pending ]] || rm -f -- "$pending"' EXIT
# Rename complete files into place. Running gateways can keep using the old inode.
changed=false
place() {
    local mode=$1 source=$2 out="$stage$3"
    if [[ -f $out && ! -L $out && $(stat -c %a "$out") == "${mode#0}" ]] &&
        [[ -n $stage || $(stat -c %u:%g "$out") == 0:0 ]] && [[ $(sha256sum < "$source") == "$(sha256sum < "$out")" ]]; then
        return
    fi
    [[ -d $(dirname "$out") ]] || install -d "$(dirname "$out")"
    pending=$(mktemp -- "$out.XXXXXX")
    install -m "$mode" -- "$source" "$pending"
    mv -fT -- "$pending" "$out"
    pending=
    changed=true
}
for file in gui.py autologin.py keyring_control.py services.py; do
    place 0644 "$settings/$file" "/usr/lib/simba-connect/server-settings/$file"
done
place 0644 "$repo/LICENSE" /usr/share/doc/simba-server/copyright
place 0755 "$settings/admin.py" /usr/lib/simba-connect/server-settings/admin.py
place 0755 "$settings/simba-server-settings" /usr/bin/simba-server-settings
place 0644 "$settings/org.simbaconnect.ServerSettings.desktop" /usr/share/applications/org.simbaconnect.ServerSettings.desktop
place 0644 "$settings/org.simbaconnect.server-settings.policy" /usr/share/polkit-1/actions/org.simbaconnect.server-settings.policy
changed=false
place 0755 "$binary" /usr/bin/simba-server
place 0644 "$repo/packaging/systemd/$unit" "/usr/lib/systemd/system/$unit"
if [[ -z $stage ]]; then
    systemctl daemon-reload
    if [[ $prior_state == not-found ]]; then
        systemctl enable --now "$unit"
    elif $changed && [[ $(systemctl show -p LoadState --value "$unit") != masked ]]; then
        systemctl try-restart "$unit"
    fi
fi
