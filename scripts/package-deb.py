#!/usr/bin/env python3
"""Build native Linux .deb files. Optional prebuilt inputs are architecture-checked."""
import argparse
from pathlib import Path
import os
import platform
import re
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
LINK = ROOT / "crates/link/deploy"
UNIT = "usr/lib/systemd/system"
ARCHES = {"x86_64": ("amd64", "Advanced Micro Devices X86-64"), "aarch64": ("arm64", "AArch64")}


def copy(root, source, dest, mode=0o644):
    target = root / dest
    target.parent.mkdir(exist_ok=True, parents=True)
    shutil.copyfile(source, target)
    target.chmod(mode)
    return target


def package(role, arch, artifacts, out, version):
    name = f"simba-{role}"
    programs = [name, "simba", "simba-session", "simba-media", "simba-seat"] if role == "server" else [name]
    presenter = artifacts / "libsimba_rdp_view.so"
    libs = [presenter] if role == "client" and presenter.is_file() else []
    glibc = (2, 17)
    with tempfile.TemporaryDirectory() as td:
        stage = Path(td)
        for elf in [*(artifacts / prog for prog in programs), *libs]:
            if not elf.is_file():
                raise SystemExit(f"Missing artifact: {elf}")
            hdr = subprocess.check_output(["readelf", "-h", elf], text=True, env={**os.environ, "LC_ALL": "C"})
            if not re.search(rf"Machine:\s*{re.escape(ARCHES[arch][1])}\s*$", hdr, re.MULTILINE):
                raise SystemExit(f"{elf} does not match {arch}")
            symbols = subprocess.check_output(["readelf", "-V", elf], text=True)
            glibc = max([glibc, *(tuple(map(int, v.split("."))) for v in re.findall(r"\bGLIBC_(\d+\.\d+)", symbols))])
            dest = "usr/lib/simba-connect" if elf in libs else "usr/bin"
            installed = copy(stage, elf, f"{dest}/{elf.name}", 0o755)
            # Native strip is optional when inspecting prebuilt cross-arch artifacts.
            if platform.machine() == arch and shutil.which("strip"):
                subprocess.run(["strip", "--strip-debug", installed], check=True)

        deps = [f"libc6 (>= {'.'.join(map(str, glibc))})", "libgcc-s1"]
        extra = []
        if role == "server":
            deps.extend(["init-system-helpers (>= 1.56)", "python3 (>= 3.9)", "iproute2"])
            extra.append("Recommends: python3-tk, pkexec | policykit-1")
            extra.append("Suggests: gnome-keyring, xrdp, xorgxrdp, gnome-remote-desktop, nftables, ppp, python3-gi, gir1.2-gstreamer-1.0, xdg-desktop-portal, gstreamer1.0-pipewire, gstreamer1.0-tools, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-plugins-ugly, gstreamer1.0-libav")
            copy(stage, ROOT / "packaging/linux/simba-seat.desktop", "etc/xdg/autostart/simba-seat.desktop")
            copy(stage, ROOT / "scripts/setup-robot", "usr/sbin/simba-setup", 0o755)
            subprocess.run([ROOT / "scripts/install-server-systemd.sh", "--destdir", stage,
                            stage / "usr/bin/simba-server"], check=True)
            for script in ["postinst", "prerm", "postrm"]:
                copy(stage, ROOT / "packaging/linux" / script, f"DEBIAN/{script}", 0o755)
            copy(stage, ROOT / "crates/session/setup/simba-rdp-loopback.nft", "usr/share/simba-connect/simba-rdp-loopback.nft")
            copy(stage, LINK / "simba-ncm.service", f"{UNIT}/simba-ncm.service")
        else:
            extra.append("Recommends: libvulkan1, gstreamer1.0-tools, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-libav")
            deps.extend(["python3", "libxkbcommon0", "libxkbcommon-x11-0", "libfontconfig1", "libwayland-client0", "libx11-6", "libxcb1"])
            # On Linux the native fallback viewer supplies the runtime codec libraries.
            deps.append("freerdp3-sdl | freerdp3-x11")
            for dest in ["usr/share/applications/simba-client.desktop", "etc/xdg/autostart/simba-client.desktop"]:
                copy(stage, ROOT / "packaging/linux/simba-client.desktop", dest)
            if libs:
                deps.extend(["libfreerdp3-3", "libfreerdp-client3-3", "libwinpr3-3"])

        # Identical USB PPP helpers must be co-installable. Keep each role's
        # copy and unit in private package-specific directories.
        link_dest = f"usr/lib/{name}/link"
        if role == "server":
            copy(stage, LINK / "simba-dbc-enable@.service", f"{UNIT}/simba-dbc-enable@.service")
            copy(stage, ROOT / "crates/session/README.md", "usr/share/doc/simba-server/SESSIONS.md")
            copy(stage, LINK / "ncm", f"{link_dest}/ncm", 0o755)
            ncm = stage / UNIT / "simba-ncm.service"
            ncm.write_text(ncm.read_text().replace("/usr/lib/simba/link", f"/{link_dest}"))
        managed = copy(stage, LINK / "simba-direct@.service", f"{UNIT}/simba-direct-{role}@.service")
        managed.write_text(managed.read_text().replace("/usr/lib/simba/link", f"/{link_dest}").replace("ROLE", role))
        for helper in ["dbc-ppp", "dbc-up", "dbc-down", "dedicated-link"]:
            copy(stage, LINK / helper, f"{link_dest}/{helper}", 0o755)
        dbc_name = f"simba-dbc-{role}@"
        unit = copy(stage, LINK / "simba-dbc@.service", f"{UNIT}/{dbc_name}.service")
        unit.write_text(unit.read_text().replace("/usr/lib/simba/link", f"/{link_dest}").replace("ROLE=auto", f"ROLE={role}"))
        rules = (LINK / "70-simba-dbc.rules").read_text().splitlines()
        wanted = 'KERNEL=="ttyDBC*"' if role == "server" else 'KERNEL=="ttyUSB*"'
        rule = next(line for line in rules if wanted in line)
        example = stage / f"usr/share/{name}/70-simba-dbc-{role}.rules"
        example.parent.mkdir(exist_ok=True, parents=True)
        example.write_text(rule.replace("simba-dbc@", dbc_name) + "\n")
        copy(stage, ROOT / "packaging/INSTALL.md", f"usr/share/doc/{name}/INSTALL.md")
        if role == "client":
            copy(stage, ROOT / "LICENSE", f"usr/share/doc/{name}/copyright")

        (stage / "DEBIAN").mkdir(exist_ok=True)
        ctrl = [f"Package: {name}", f"Version: {version}", f"Architecture: {ARCHES[arch][0]}",
                "Maintainer: Simba Connect maintainers <maintainers@localhost>",
                "Section: net", "Priority: optional", "Depends: " + ", ".join(deps), *extra,
                f"Description: Simba Connect native robot desktop {role}"]
        (stage / "DEBIAN/control").write_text("\n".join(ctrl) + "\n")
        file = out / f"{name}_{version}_{ARCHES[arch][0]}.deb"
        with tempfile.TemporaryDirectory(dir=out) as tmpout:
            archive = Path(tmpout) / file.name
            subprocess.run(["dpkg-deb", "--root-owner-group", "-Zgzip", "-z3", "--build", stage, archive], check=True)
            archive.replace(file)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--arch", choices=ARCHES, default=platform.machine())
    p.add_argument("--role", choices=["server", "client", "both"], default="both")
    p.add_argument("--artifacts", type=Path, help="Directory containing already compiled native binaries")
    p.add_argument("--out", type=Path, default=ROOT / "dist/deb")
    p.add_argument("--version", default=VERSION)
    args = p.parse_args()
    if not re.fullmatch(r"[0-9][0-9A-Za-z.+~-]*", args.version):
        p.error("invalid package version")
    roles = ["server", "client"] if args.role == "both" else [args.role]
    if not args.artifacts:
        if args.arch != platform.machine():
            p.error("build on the target architecture or pass cross-built --artifacts")
        packages = []
        if "server" in roles:
            packages += ["simba-server", "simba-link", "simba-session", "simba-media", "simba-seat"]
        if "client" in roles:
            packages += ["simba-client"]
        subprocess.run(["cargo", "build", "--locked", "--release", *(v for x in packages for v in ("-p", x))], cwd=ROOT, check=True)
    args.out.mkdir(exist_ok=True, parents=True)
    artifacts = args.artifacts or Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release"
    for role in roles:
        package(role, args.arch, artifacts, args.out, args.version)


if __name__ == "__main__":
    main()
