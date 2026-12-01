#!/bin/sh
# Executed by sesman as the PAM-authenticated user inside xorgxrdp.
set -eu
case "${DISPLAY:-}" in :[0-9]*) ;; *) echo "missing local xorgxrdp display" >&2; exit 1;; esac
: "${XDG_RUNTIME_DIR:?PAM must provision the user runtime directory}"
: "${XDG_SESSION_ID:?PAM must register the desktop with logind}"
[ -S "$XDG_RUNTIME_DIR/bus" ] || { echo "user D-Bus socket unavailable" >&2; exit 1; }

# Plasma and systemd's graphical session targets are per uid. Enter only when
# this PAM account has no other graphical session or running Plasma target.
sessions=$(loginctl list-sessions --no-legend --no-pager)
for sid in $(printf '%s\n' "$sessions" | awk '{print $1}'); do
    [ "$sid" != "$XDG_SESSION_ID" ] || continue
    [ "$(loginctl show-session "$sid" -p User --value)" = "$(id -u)" ] || continue
    case "$(loginctl show-session "$sid" -p Type --value)" in
        x11|wayland) echo "use a dedicated remote account; another graphical session is active" >&2; exit 1;;
    esac
done
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
if systemctl --user is-active --quiet plasma-workspace.target; then
    echo "a Plasma desktop is already running for this account" >&2; exit 1
fi
# The native KWin X11 windowed backend takes the xorgxrdp DISPLAY as its
# parent. Plasma applications subsequently receive KWin's Wayland socket.
unset WAYLAND_DISPLAY WAYLAND_SOCKET
systemctl --user unset-environment WAYLAND_DISPLAY WAYLAND_SOCKET
export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_DESKTOP=KDE
exec /usr/bin/startplasma-wayland
