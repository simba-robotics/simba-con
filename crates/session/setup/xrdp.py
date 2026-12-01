"""Configure a dedicated distro xrdp installation for the Simba loopback broker."""
import argparse
import configparser
import fcntl
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path("/etc/xrdp")


def sections(text):
    chunks = [["", []]]
    names = set()
    for line in text.splitlines(keepends=True):
        heading = re.fullmatch(r"\s*\[([^]\r\n]+)\]\s*", line)
        if heading:
            name = heading.group(1).lower()
            if name in names:
                raise ValueError("duplicate configuration section " + name)
            names.add(name)
            chunks.append([name, [line]])
        else:
            chunks[-1][1].append(line)
    return chunks


def configure(text, updates, keep=None):
    """Preserve distro paths, comments and sesman's repeated param= entries."""
    updates = {name: dict(values) for name, values in updates.items()}
    result = []
    for name, lines in sections(text):
        if keep is not None and name not in keep:
            continue
        values = updates.pop(name, None)
        if not values:
            result.extend(lines)
            continue
        patched = {k.lower() for k in values}
        result.append(lines[0].rstrip("\r\n") + "\n")
        result.extend(f"{key}={value}\n" for key, value in values.items())
        for line in lines[1:]:
            if line.partition("=")[0].strip().lower() not in patched:
                result.append(line)
    if updates:
        raise ValueError(f"missing required sections: {', '.join(updates)}")
    return "".join(result)


def profiles(xrdp, sesman, plasma_launcher=None):
    # Exclude distribution-supplied VNC/RDP proxy profiles that prompt for a
    # destination. Only xorgxrdp on the local sesman is selectable.
    xrdp = configure(xrdp, {
        "globals": {"port": "tcp://127.0.0.1:3389", "security_layer": "tls", "autorun": "Xorg"},
        "xorg": {"name": "Xorg", "lib": "libxup.so", "ip": "127.0.0.1", "port": "-1",
                 "username": "ask", "password": "ask", "code": "20"}
    }, {"", "globals", "logging", "loggingperlogger", "channels", "xorg"})
    sesman_settings = {
        "security": {"AllowRootLogin": "false", "AllowAlternateShell": "false"},
        "sessions": {"Policy": "Default", "KillDisconnected": "false", "DisconnectedTimeLimit": "0"}
    }
    # 0.9 uses TCP to reach sesman. 0.10 uses a Unix-domain socket.
    if any(n == "globals" and any(re.match(r"\s*ListenPort\s*=\s*\d+\s*$", l, re.I)
                                   for l in lines) for n, lines in sections(sesman)):
        sesman_settings["globals"] = {"ListenAddress": "127.0.0.1"}
    if plasma_launcher:
        sesman_settings.setdefault("globals", {}).update({
            "EnableUserWindowManager": "false", "DefaultWindowManager": str(plasma_launcher)
        })
    return xrdp, configure(sesman, sesman_settings)


def replace(path, data):
    st = path.stat()
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        temp_path = Path(tmp.name)
        try:
            os.fchown(tmp.fileno(), st.st_uid, st.st_gid)
            os.fchmod(tmp.fileno(), stat.S_IMODE(st.st_mode))
            tmp.write(data)
            tmp.flush()
            os.fsync(tmp.fileno())
            os.replace(temp_path, path)
        finally:
            temp_path.unlink(missing_ok=True)


def desktop_launcher(desktop):
    wayland = desktop == "plasma-wayland-nested"
    binary = Path({"xfce": "/usr/bin/startxfce4", "plasma-wayland-nested": "/usr/bin/startplasma-wayland",
                   "plasma-x11": "/usr/bin/startplasma-x11"}[desktop])
    entries = Path("/usr/share/wayland-sessions" if wayland else "/usr/share/xsessions")
    for entry in entries.glob("*.desktop"):
        parsed = configparser.ConfigParser(interpolation=None, strict=False)
        parsed.read(entry)
        command = parsed.get("Desktop Entry", "Exec", fallback="").split()
        if command and Path(command[-1]).name == binary.name and os.access(binary, os.X_OK):
            if wayland:
                result = subprocess.run(["/usr/bin/kwin_wayland", "--help"], capture_output=True)
                if result.returncode or b"--x11-display" not in result.stdout:
                    raise ValueError("KWin must include its nested X11 backend for this profile")
            return binary
    raise ValueError(f"install the distro {desktop} session ({binary.name} and its desktop entry)")


def process(apply, root=ROOT, desktop=None):
    paths = [root / name for name in ("xrdp.ini", "sesman.ini")]
    for path in paths:
        if not path.is_file() or path.is_symlink():
            raise ValueError(f"expected regular distro configuration at {path}")
    old = [p.read_bytes() for p in paths]
    nested = desktop == "plasma-wayland-nested"
    launcher = desktop_launcher(desktop) if desktop else None
    script = root / "simba-startplasma-wayland.sh"
    new = [text.encode() for text in profiles(*(v.decode() for v in old), plasma_launcher=script if nested else launcher)]
    if not apply:
        for p, a, b in zip(paths, old, new):
            if a != b:
                print(f"{p}: would configure for local authenticated Xorg sessions")
        return
    if os.geteuid() != 0:
        raise ValueError("run setup-xrdp --apply as root")
    backup = None
    changed = []
    if nested:
        source = os.environ.get("SIMBA_PLASMA_WRAPPER")
        if not source:
            source = Path(__file__).with_name("plasma-wayland.sh").read_text()
        content = source.encode()
        try:
            with script.open("xb") as stream:
                stream.write(content)
                stream.flush()
                os.fchmod(stream.fileno(), 0o755)
        except FileExistsError:
            if script.is_symlink() or script.read_bytes() != content or not os.access(script, os.X_OK):
                raise ValueError(f"unrecognized existing launcher at {script}")
    try:
        for path, before, after in zip(paths, old, new):
            if before == after:
                continue
            if backup is None:
                backup = Path(tempfile.mkdtemp(prefix="simba-backup-", dir=root))
                print(f"original configurations in {backup}")
            shutil.copy2(path, backup / path.name)
            replace(path, after)
            changed.append((path, before))
    except Exception:
        for path, before in reversed(changed):
            replace(path, before)
        raise
    print("configuration ready; activate on an idle backend with systemctl enable --now xrdp-sesman xrdp")
    print("already running services read these settings on restart; check ss -lnt on port 3389")


def main():
    parser = argparse.ArgumentParser(prog="simba-session setup-xrdp")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--desktop", choices=["xfce", "plasma-x11", "plasma-wayland-nested"])
    args = parser.parse_args()
    if args.apply:
        with (ROOT / ".simba-setup.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            process(True, desktop=args.desktop)
    else:
        process(False, desktop=args.desktop)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit(str(error))
