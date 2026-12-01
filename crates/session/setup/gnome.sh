#!/bin/sh
# Configure a preinstalled GDM and GNOME Remote Desktop 47+ after the
# administrator has installed the persistent per-port filter in the README.
set -eu
usage() { echo "usage: simba-session setup-gnome ABSOLUTE_CERT_PEM ABSOLUTE_PRIVATE_KEY_PEM" >&2; exit 2; }
[ "$#" = 2 ] || usage
case "$1" in /*) ;; *) usage;; esac
case "$2" in /*) ;; *) usage;; esac
[ "$(id -u)" = 0 ] || { echo "run setup-gnome as administrator" >&2; exit 1; }
test -s "$1" && test -s "$2" || { echo "TLS certificate and key must already exist" >&2; exit 1; }

# Check an active equivalent of the supplied nftables template. Fail closed
# if we cannot identify both explicit drop rules in an input base chain.
nft -n -j list table inet simba_rdp_loopback | /usr/bin/python3 -Ic '
import json,sys
items=json.load(sys.stdin)["nftables"]
chain=any(e.get("chain",{}).get("name")=="input" and
          e["chain"].get("hook")=="input" for e in items)
seen=set()
for e in items:
    rule=e.get("rule",{})
    if rule.get("chain")!="input": continue
    expr=rule.get("expr",[])
    if len(expr)!=3 or "drop" not in expr[2]: continue
    a=expr[0].get("match",{}); b=expr[1].get("match",{})
    if a.get("op")!="!=" or a.get("left")!={"meta":{"key":"iifname"}} or a.get("right")!="lo": continue
    payload=b.get("left",{}).get("payload",{})
    if payload.get("field")=="dport" and b.get("op")=="==" and b.get("right")==3389:
        seen.add(payload.get("protocol"))
if not chain or seen!={"tcp","udp"}: sys.exit("install and activate the bundled loopback nftables filter first")
'
if systemctl is-active --quiet xrdp; then
    echo "stop the dedicated xrdp backend before changing the RDP service" >&2; exit 1
fi
# The machine gate opens only the graphical greeter. Personal PAM credentials stay in GDM.
grdctl --system rdp set-port 3389
grdctl --system rdp disable-port-negotiation
grdctl --system rdp set-tls-cert "$1"
grdctl --system rdp set-tls-key "$2"
# grdctl accepts a username argument and reads the password from standard input.
/usr/bin/python3 -I - <<'PYGATE'
import os, pathlib, re, secrets, subprocess, tempfile
directory = pathlib.Path("/etc/simba-connect")
directory.mkdir(mode=0o755, exist_ok=True)
file = directory / "gdm-gate.key"
try:
    fd = os.open(file, os.O_RDONLY | os.O_NOFOLLOW)
except FileNotFoundError:
    with tempfile.NamedTemporaryFile(dir=directory) as temp:
        temp.write(secrets.token_hex(32).encode())
        temp.flush()
        os.fsync(temp.fileno())
        try:
            os.link(temp.name, file)
        except FileExistsError:
            pass
    fd = os.open(file, os.O_RDONLY | os.O_NOFOLLOW)
with os.fdopen(fd, "r", encoding="ascii") as handle:
    st = os.fstat(handle.fileno())
    if st.st_uid != 0 or (st.st_mode & 0o077):
        raise SystemExit("GDM gate file must be root-owned and private")
    gate = handle.read(65)
if not re.fullmatch("[a-f0-9]{64}",gate):
    raise SystemExit("invalid GDM gate file")
try:
    subprocess.run(["grdctl", "--system", "rdp", "set-credentials", "simba-gdm-gate"],
                   input=gate + "\n", text=True, timeout=15, check=True)
except (subprocess.TimeoutExpired, subprocess.CalledProcessError):
    raise SystemExit("grdctl could not set the dedicated machine credential")
PYGATE
install -d -m 0755 /etc/systemd/system/simba-server.service.d
printf '%s\n' '[Service]' 'LoadCredential=simba-gdm-gate:/etc/simba-connect/gdm-gate.key' > /etc/systemd/system/simba-server.service.d/gdm-gate.conf
systemctl daemon-reload
grdctl --system rdp enable
systemctl enable --now gnome-remote-desktop.service
/usr/bin/python3 -I - <<'PYREADY'
import socket, sys, time
deadline = time.monotonic() + 12
while time.monotonic() < deadline:
    try:
        with socket.create_connection(("127.0.0.1", 3389), timeout=.5):
            break
    except OSError:
        time.sleep(.25)
else:
    sys.exit("GNOME Remote Desktop did not open localhost:3389; check journalctl -u gnome-remote-desktop")
PYREADY
systemctl try-restart simba-server.service
grdctl --system status
