"""Mutter DisplayConfig adapter for single-output robot seats."""
import re
import os
import subprocess
import tempfile
from pathlib import Path
import sys
import time

from gi.repository import Gio, GLib

SERVICE = "org.gnome.Mutter.DisplayConfig"
PATH = "/org/gnome/Mutter/DisplayConfig"


def state(proxy):
    serial, monitors, logical, props = proxy.call_sync(
        "GetCurrentState", None, Gio.DBusCallFlags.NO_AUTO_START, 3000, None
    ).unpack()
    return serial, {spec[0]: modes for spec, modes, _ in monitors}, logical, props


def current(modes):
    return next((m for m in modes if m[-1].get("is-current")), None)


def mode_size(mode):
    return f"{mode[1]}x{mode[2]}"


def apply(proxy, serial, method, connector, mode, geometry, properties):
    # Mutter applies all logical monitors in a single compositor transaction.
    x, y, scale, transform, primary = geometry
    args = GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (
        serial, method, [(x, y, scale, transform, primary, [(connector, mode, {})])], properties
    ))
    proxy.call_sync("ApplyMonitorsConfig", args, Gio.DBusCallFlags.NO_AUTO_START, 3000, None)


def provision(sizes, remove=False):
    listing = subprocess.check_output(["systemctl", "--user", "list-units", "--type=service", "--state=running",
        "--no-legend", "--plain", "org.gnome.Shell@*.service"], text=True)
    units = [l.split()[0] for l in listing.splitlines() if l.split()]
    if len(units) != 1 or not re.fullmatch(r"org\.gnome\.Shell@(gnome|user|wayland|ubuntu)\.service", units[0]):
        raise ValueError("could not identify one supported active GNOME Shell user unit")
    unit = units[0]
    config = Path(os.getenv("XDG_CONFIG_HOME", Path.home() / ".config"))
    path = config / "systemd/user" / (unit + ".d") / "95-simba-virtual-monitor.conf"
    marker = "# Managed by simba-session\n"
    if path.is_symlink() or path.exists() and not path.read_text().startswith(marker):
        raise ValueError(f"existing unmanaged file: {path}")
    if remove:
        path.unlink(missing_ok=True)
    else:
        if not 1 <= len(sizes) <= 4 or any(not re.fullmatch(r"[1-9][0-9]{1,3}x[1-9][0-9]{1,3}", s)
                or max(map(int,s.split("x"))) > 8192 for s in sizes):
            raise ValueError("expected one to four WIDTHxHEIGHT modes, maximum dimension 8192")
        helptext = subprocess.check_output(["/usr/bin/gnome-shell", "--help"], text=True)
        if "--virtual-monitor" not in helptext:
            raise ValueError("installed GNOME Shell does not support --virtual-monitor")
        content = subprocess.check_output(["systemctl", "--user", "cat", unit], text=True)
        commands = []
        section = None
        ours = False
        for line in content.splitlines():
            if line.startswith("# /"):
                ours = line[2:] == str(path)
            if ours: continue
            if line.startswith("["): section = line.strip()
            if section == "[Service]" and line.startswith("ExecStart="):
                command = line.split("=",1)[1].strip()
                if command: commands.append(command)
                else: commands.clear()
        if len(commands) != 1 or not re.fullmatch(r"/usr/bin/gnome-shell(?: (?:--mode=%i|--wayland|--display-server|--no-x11))*", commands[0]):
            raise ValueError("custom GNOME Shell start command; append --virtual-monitor in the existing unit configuration")
        path.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
        desired = marker + "[Service]\nExecStart=\nExecStart=" + commands[0] + "".join(" --virtual-monitor=" + s for s in sizes) + "\n"
        with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as tmp:
            tmp.write(desired)
        os.replace(tmp.name, path)
    subprocess.run(["systemctl", "--user", "daemon-reload"], check=True)
    print(f"updated {unit}; takes effect at next graphical login")


def run(args):
    if args[:1] == ["provision"]:
        return provision(args[1:])
    if args == ["unprovision"]:
        return provision([], remove=True)
    proxy = Gio.DBusProxy.new_for_bus_sync(Gio.BusType.SESSION, Gio.DBusProxyFlags.DO_NOT_AUTO_START,
        None, SERVICE, PATH, SERVICE, None)
    serial, monitors, logical, props = state(proxy)
    if args == ["list"]:
        for name, modes in monitors.items():
            active = current(modes)
            choices = ", ".join(dict.fromkeys(mode_size(m) for m in modes))
            print(f"{name}  {mode_size(active) if active else 'inactive'}  modes {choices}")
        return

    if len(args) == 3 and args[0] == "fixed":
        source, target, size = args[1], args[1], args[2]
    elif len(args) == 4 and args[0] == "switch" and args[1] != args[2]:
        _, source, target, size = args
    else:
        raise ValueError("GNOME supports list, fixed OUTPUT WxH, switch FROM TO WxH; expose a virtual connector using the compositor or board profile")
    if not re.fullmatch(r"[1-9][0-9]{0,4}x[1-9][0-9]{0,4}", size):
        raise ValueError("expected WIDTHxHEIGHT")
    if any(len(layout[5]) != 1 for layout in logical):
        raise ValueError("mirrored displays are outside the supported topology")
    layouts = {l[5][0][0]: l for l in logical}
    if source not in layouts or not set(layouts) <= {source, target}:
        raise ValueError("switch requires only the source and optionally its destination active")
    old_layout = layouts[source]
    if target not in monitors:
        raise ValueError(f"target {target} is not exposed by Mutter")
    size_matches = [m for m in monitors[target] if mode_size(m) == size]
    if not size_matches:
        raise ValueError(f"{target} does not advertise {size}")
    # Keep the existing logical scale where supported.
    preferred = min(size_matches, key=lambda m: abs(m[3] - 60))
    geometry = (0, 0, old_layout[2], old_layout[3], True)
    if geometry[2] not in preferred[5]:
        geometry = (*geometry[:2], preferred[4], *geometry[3:])
    original = current(monitors[source])
    if original is None:
        raise ValueError("could not determine initial display mode")
    properties = {}
    if props.get("supports-changing-layout-mode"):
        properties["layout-mode"] = GLib.Variant("u", props["layout-mode"])
    apply(proxy, serial, 0, target, preferred[0], geometry, properties)  # verify
    apply(proxy, serial, 1, target, preferred[0], geometry, properties)  # temporary
    for _ in range(10):
        _, now, active, _ = state(proxy)
        if (len(active) == 1 and len(active[0][5]) == 1 and active[0][5][0][0] == target
                and (mode := current(now[target])) and mode[0] == preferred[0]):
            print(f"{target} {size}")
            return
        time.sleep(0.05)
    serial, _, _, _ = state(proxy)
    saved = [(l[0], l[1], l[2], l[3], l[4], [(name, current(monitors[name])[0], {})])
             for name, l in layouts.items()]
    args = GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (serial, 1, saved, properties))
    proxy.call_sync("ApplyMonitorsConfig", args, Gio.DBusCallFlags.NO_AUTO_START, 3000, None)
    raise ValueError("Mutter did not confirm requested mode; restored initial layout")


if __name__ == "__main__":
    try:
        run(sys.argv[1:])
    except (GLib.Error, OSError, subprocess.CalledProcessError, ValueError) as exc:
        sys.exit(str(exc))
