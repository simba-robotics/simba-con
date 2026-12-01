#!/usr/bin/env python3
"""Collect the FreeRDP SDL viewer and recursively imported DLLs from MSYS2 UCRT64."""
from pathlib import Path
import argparse
import re
import shutil
import subprocess

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("prefix", type=Path)
p.add_argument("out", type=Path)
a = p.parse_args()
a.out.mkdir(parents=True, exist_ok=True)
binaries = {f.name.lower(): f for f in (a.prefix / "bin").iterdir() if f.is_file()}
viewer = next((binaries[n] for n in ("sdl-freerdp.exe", "sdl-freerdp3.exe") if n in binaries), None)
if not viewer:
    p.error("Install mingw-w64-ucrt-x86_64-freerdp first")
pending, seen = [viewer], set()
while pending:
    src = pending.pop()
    if src in seen:
        continue
    seen.add(src)
    shutil.copy2(src, a.out / src.name)
    headers = subprocess.check_output(["objdump", "-p", src], text=True, errors="replace")
    for dll in re.findall(r"DLL Name:\s*(\S+)", headers):
        if dll.lower() in binaries:
            pending.append(binaries[dll.lower()])
# Include notices from the clean build environment with the redistributable runtime.
shutil.copytree(a.prefix / "share/licenses", a.out / "licenses", dirs_exist_ok=True)
