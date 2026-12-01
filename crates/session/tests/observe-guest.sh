#!/bin/sh
# Run inside a disposable Ubuntu guest with the fixture account simbarobot.
# Writes both sesman decisions and the lifetime of the user's identified xterm.
set -eu
test "$(id -u)" = 0
test -d /home/simbarobot
test ! -e /home/simbarobot/.xsession || { echo "prepare a fresh fixture account" >&2; exit 1; }
cat >/home/simbarobot/.xsession <<'DESKTOP'
#!/bin/sh
echo "APP_LAUNCHED pid=$$ display=$DISPLAY" >> "$HOME/.simba-pam-e2e"
exec /usr/bin/xterm -fa monospace -title SimbaReconnectMarker -e /bin/sh -c 'echo persistent robot terminal; exec sleep 900'
DESKTOP
chown simbarobot:simbarobot /home/simbarobot/.xsession
chmod 0700 /home/simbarobot/.xsession
tail -n0 -F /var/log/xrdp-sesman.log &
watcher=$!
trap 'kill "$watcher" 2>/dev/null || true' EXIT
while sleep 1; do
    [ -f /home/simbarobot/.simba-pam-e2e ] || continue
    marker=$(cat /home/simbarobot/.simba-pam-e2e)
    procs=$(ps -u simbarobot -o pid=,comm= | awk '$2=="xterm"{app=$0} $2=="Xorg"{server=$0} END{print app,server}')
    echo "PAMTEST_STATE $marker | $procs"
done
