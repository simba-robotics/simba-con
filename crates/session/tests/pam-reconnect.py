#!/usr/bin/env python3
"""Check a disposable appliance's xrdp/PAM session through a pinned Simba gateway."""
import argparse
import contextlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


def wait(check, message, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.15)
    raise RuntimeError(message)


@contextlib.contextmanager
def running(args, **kwargs):
    process = subprocess.Popen(args, **kwargs)
    try:
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def check(args):
    fixture = args.guest_log.read_text
    marker_pattern = re.compile(
        r"PAMTEST_STATE APP_LAUNCHED pid=(\d+) display=(:\d+\.\d+)\s*\|\s*(\d+) xterm\s+(\d+) Xorg")
    password = args.password_file.read_text().strip()
    if not password:
        raise ValueError("empty disposable test credential")
    with tempfile.TemporaryDirectory() as name, contextlib.ExitStack() as stack:
        temp = Path(name)
        env = {**os.environ, "SIMBA_STATE_DIR": str(temp / "client")}
        proxy = stack.enter_context(running(
            [args.client, "tunnel", args.gateway, "--trust", args.fingerprint],
            stdout=subprocess.PIPE, text=True, env=env))
        endpoint = proxy.stdout.readline().strip()
        if not re.fullmatch(r"127\.0\.0\.1:\d+", endpoint):
            raise RuntimeError("authenticated Simba tunnel failed to start")
        with (temp / "display").open("wb") as fd:
            stack.enter_context(running(
                [args.xvfb, "-displayfd", str(fd.fileno()), "-nolisten", "tcp",
                 "-screen", "0", "1280x800x24"], pass_fds=(fd.fileno(),),
                stderr=subprocess.DEVNULL))
        env["DISPLAY"] = ":" + wait(lambda: (temp / "display").read_text().strip(), "Xvfb failed")
        env.pop("XAUTHORITY", None)

        @contextlib.contextmanager
        def viewer(label, credential):
            options = [f"/v:{endpoint}", "/u:simbarobot", f"/p:{credential}", "/cert:ignore",
                       "/size:1024x768", "/bpp:32", "/sec:tls", "/log-level:INFO"]
            filename = temp / f"{label}.args"
            filename.write_text("\n".join(options) + "\n")
            filename.chmod(0o600)
            with (temp / f"{label}.log").open("w") as log, running(
                    [args.freerdp, "/args-from:file:" + str(filename)],
                    stdout=log, stderr=log, env=env) as process:
                yield process

        def since_here():
            offset = len(fixture(errors="replace"))
            return lambda: fixture(errors="replace")[offset:]

        recent = since_here()
        with viewer("wrong", password + "invalid"):
            wait(lambda: "AUTHFAIL: user=simbarobot" in recent(), "PAM did not reject the wrong password")
        recent = since_here()
        with viewer("first", password) as first:
            born = wait(lambda: re.search(r"Starting session: session_pid (\d+)", recent()),
                        "expected a fresh PAM session; reset the disposable fixture")
            app = wait(lambda: marker_pattern.search(recent()), "Xorg test window did not start")
            if app[1] != app[3] or first.poll() is not None:
                raise RuntimeError("the marker was not running as the connected user")
        recent = since_here()
        wait(lambda: marker_pattern.search(recent()), "the desktop disappeared on disconnect")
        recent = since_here()
        with viewer("second", password) as second:
            reconnect = rf"reconnected session: username simbarobot, display {re.escape(app[2])}, session_pid {born[1]}"
            wait(lambda: re.search(reconnect, recent()), "sesman did not reattach to its original session")
            after = wait(lambda: marker_pattern.search(recent()), "the application disappeared on reconnect")
            if after.groups() != app.groups() or second.poll() is not None or "++ created session" in recent():
                raise RuntimeError("the second connection did not preserve the application and X server")
            time.sleep(1)
        if "Remote framebuffer format" not in (temp / "second.log").read_text(errors="replace"):
            raise RuntimeError("FreeRDP did not initialize its remote framebuffer")
        print(f"PAM rejected invalid credentials and restored {app[2]}: "
              f"sesman {born[1]}, xterm {app[3]}, Xorg {app[4]}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", required=True)
    parser.add_argument("--fingerprint", required=True)
    parser.add_argument("--guest-log", required=True, type=Path)
    parser.add_argument("--password-file", required=True, type=Path)
    parser.add_argument("--client", default=shutil.which("simba-client") or "simba-client")
    parser.add_argument("--freerdp", default=shutil.which("xfreerdp3") or "xfreerdp3")
    parser.add_argument("--xvfb", default=shutil.which("Xvfb") or "Xvfb")
    check(parser.parse_args())
