"""Manage existing KWin outputs with one atomic KScreen configuration per transition."""
import json
import subprocess
import sys
import time


def doctor(*args):
    return subprocess.check_output(["kscreen-doctor", *args], text=True, timeout=8)


def outputs():
    return {item["name"]: item for item in json.loads(doctor("--json"))["outputs"] if item["connected"]}


def size(mode):
    return f'{mode["size"]["width"]}x{mode["size"]["height"]}'


def current(output):
    if output.get("enabled", True):
        return next((m for m in output["modes"] if m["id"] == output["currentModeId"]), None)
    return None


def settings(output, mode, position):
    prefix = f'output.{int(output["id"])}.'
    if mode is None:
        return [prefix + "disable"]
    ident = str(mode["id"])
    if not ident or not all(c.isascii() and (c.isalnum() or c in "-_") for c in ident):
        raise ValueError("unsupported KScreen mode identifier")
    return [prefix + "enable", prefix + "mode." + ident,
            prefix + f'position.{int(position["x"])},{int(position["y"])}']


def restore_settings(before, live):
    previous = current(before)
    if previous is None:
        return settings(live, None, before["pos"])
    modes = [m for m in live["modes"] if size(m) == size(previous)]
    if not modes:
        raise ValueError(f'{live["name"]} no longer offers the previous mode')
    best = min(modes, key=lambda m: abs(m["refreshRate"] - previous["refreshRate"]))
    return settings(live, best, before["pos"])


def change(args):
    initial = outputs()
    if args == ["list"]:
        for name, output in initial.items():
            modes = ", ".join(dict.fromkeys(size(m) for m in output["modes"]))
            active = current(output)
            print(f"{name}  {size(active) if active else 'inactive'}  modes {modes}")
        return
    if len(args) == 3 and args[0] == "fixed":
        source, dest, wanted = None, args[1], args[2]
    elif len(args) == 4 and args[0] == "switch" and args[1] != args[2]:
        _, source, dest, wanted = args
    else:
        raise ValueError("KWin supports list, fixed OUTPUT WxH, switch FROM TO WxH; provide a virtual connector in the compositor or DRM driver")
    target = initial[dest]
    old = initial[source] if source else None
    if old and (current(old) is None or "enabled" not in old):
        raise ValueError(f"{source} must be active and support disabling")
    matches = [m for m in target["modes"] if size(m) == wanted]
    if not matches:
        raise ValueError(f"{dest} does not advertise {wanted}")
    mode = min(matches, key=lambda m: abs(m["refreshRate"] - 60))
    apply = settings(target, mode, (old or target)["pos"])
    if old:
        apply += settings(old, None, old["pos"])
    try:
        doctor(*apply)
        for _ in range(10):
            now = outputs()
            live = current(now[dest])
            if live and size(live) == wanted and (not old or current(now[source]) is None):
                print(f"{source} → {dest} {wanted}" if old else f"{dest} {wanted}")
                return
            time.sleep(.06)
        raise ValueError("KWin did not confirm the requested output state")
    except (KeyError, ValueError, subprocess.SubprocessError) as error:
        # Re-read the live IDs. Refuse to disable a working destination if its
        # previous source has disappeared during a physical hotplug.
        live = outputs()
        restore = []
        if old:
            restore += restore_settings(old, live[source])
        elif current(target) is None and not any(current(other) for name, other in live.items() if name != dest):
            raise ValueError(f"{error}; keeping the only available output enabled") from error
        restore += restore_settings(target, live[dest])
        doctor(*restore)
        raise ValueError(f"could not apply the requested display layout: {error}") from error


if __name__ == "__main__":
    try:
        change(sys.argv[1:])
    except (KeyError, OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"KScreen: {error}")
