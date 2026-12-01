#!/usr/bin/python3 -I
"""Privileged entry point. The GUI itself always runs as the desktop user."""
import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import autologin
import services


def main():
    if os.geteuid() != 0:
        raise ValueError("此操作需要机器人管理员授权。")
    parser = argparse.ArgumentParser()
    subs = parser.add_subparsers(dest="action", required=True)
    for action in ("enable", "disable", "enable-now"):
        subs.add_parser(action).add_argument("unit")
    task = subs.add_parser("register")
    for field in ("name", "user", "script"):
        task.add_argument(field)
    for action in ("grant", "serve-units"):
        subs.add_parser(action).add_argument("units", nargs="+")
    auto = subs.add_parser("autologin-enable")
    auto.add_argument("user")
    auto.add_argument("session", nargs="?")
    subs.add_parser("autologin-disable")
    subs.add_parser("autologin-status")
    a = parser.parse_args()
    if a.action == "grant":
        names = services.grant_scope(a.units)
        for name in names:
            services.inspect(name)
        os.execv("/usr/bin/simba-server",
                 ["simba-server", "grant-units", "--watch-input", "--", *names])
    if a.action == "serve-units":
        services.serve(sys.stdin.buffer, sys.stdout.buffer, a.units)
        return
    if a.action == "register":
        result = services.register(a.name, a.user, a.script)
    elif a.action in {"enable", "disable", "enable-now"}:
        result = services.set_boot(a.unit, a.action != "disable", a.action == "enable-now")
    elif a.action == "autologin-enable":
        result = autologin.enable(a.user, a.session)
    elif a.action == "autologin-disable":
        result = autologin.disable()
    else:
        result = autologin.status()
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
