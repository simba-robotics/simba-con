#!/usr/bin/env python3
"""Generate a macOS app ZIP/Homebrew cask or Windows WinGet portable ZIP/manifests."""
import argparse
import hashlib
from pathlib import Path
import plistlib
import re
import shutil
import struct
import subprocess
import tempfile
import tomllib
import zipfile
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
PROJECT_LICENSE = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["license"]


def validate_executable(path, target, arch):
    """Check the concrete CPU type of these single-architecture release bundles."""
    with path.open("rb") as stream:
        header = stream.read(64)
        if target == "windows" and header[:2] == b"MZ" and len(header) == 64:
            stream.seek(struct.unpack_from("<I", header, 0x3c)[0])
            coff = stream.read(6)
            if len(coff) == 6 and coff[:4] == b"PE\x00\x00":
                if struct.unpack_from("<H", coff, 4)[0] == {"arm64": 0xaa64, "x64": 0x8664}[arch]:
                    return
        if target == "macos" and header[:4] == bytes.fromhex("cffaedfe"):
            if struct.unpack_from("<I", header, 4)[0] == {"arm64": 0x100000c, "x64": 0x1000007}[arch]:
                return
    raise SystemExit(f"{path} is not a {target} {arch} executable")

def arguments():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("platform", choices=("macos", "windows"))
    p.add_argument("--exe", type=Path, required=True, help="Release simba-client executable for this platform")
    p.add_argument("--version", required=True)
    p.add_argument("--license", default=PROJECT_LICENSE, help="Project license label for WinGet")
    p.add_argument("--archive-only", action="store_true", help="Build a local ZIP without release URLs or distribution manifests")
    p.add_argument("--url-prefix", help="HTTPS release asset directory without trailing slash")
    p.add_argument("--homepage")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--arch", choices=("arm64", "x64"), required=True)
    p.add_argument("--presenter", type=Path, help="Matching optional native presenter library")
    p.add_argument("--viewer-dir", type=Path, help="Windows viewer runtime folder containing the FreeRDP exe, DLLs and notices")
    a = p.parse_args()
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", a.version):
        p.error("release version must have three numeric components")
    if not a.archive_only and not (a.homepage and a.url_prefix):
        p.error("provide --homepage and --url-prefix for manifests, or use --archive-only")
    for url in filter(None, (a.homepage, a.url_prefix)):
        u = urlsplit(url)
        if u.scheme != "https" or not u.netloc or u.query or u.fragment or not re.fullmatch(r"https://[a-zA-Z0-9._~/:%+-]+", url):
            p.error("use clean HTTPS project/release URLs")
    if not re.fullmatch(r"[0-9A-Za-z().+ /_-]{1,128}", a.license):
        p.error("invalid license label")
    if not a.exe.is_file():
        p.error("compiled client is missing")
    validate_executable(a.exe, a.platform, a.arch)
    if a.platform == "windows" and (a.viewer_dir is None or not any((a.viewer_dir / exe).is_file() for exe in ("wfreerdp.exe", "sdl-freerdp.exe", "sdl-freerdp3.exe"))):
        p.error("a native FreeRDP runtime is required for Windows")
    a.out.mkdir(exist_ok=True, parents=True)
    return a


def mac(stage, a):
    app = stage / "Simba Connect.app/Contents"
    executable = app / "MacOS/simba-client"
    executable.parent.mkdir(parents=True)
    shutil.copyfile(a.exe, executable)
    executable.chmod(0o755)
    info = dict(CFBundleIdentifier="org.simbaconnect.client", CFBundleName="Simba Connect", CFBundleExecutable="simba-client",
                CFBundlePackageType="APPL", CFBundleShortVersionString=a.version, CFBundleVersion=a.version,
                NSLocalNetworkUsageDescription="Find robot desktops on USB and the local network.",
                NSBonjourServices=["_simba-con._udp"], NSHighResolutionCapable=True)
    (app / "Info.plist").write_bytes(plistlib.dumps(info))
    resources = app / "Resources"
    resources.mkdir()
    shutil.copyfile(ROOT / "LICENSE", resources / "LICENSE")
    if a.presenter:
        shutil.copy2(a.presenter, executable.parent / "libsimba_rdp_view.dylib")
    if shutil.which("codesign"):
        subprocess.run(["codesign", "--force", "--sign", "-", app.parent], check=True)


def main():
    a = arguments()
    filename = f"simba-client-{a.platform}-{a.arch}-{a.version}.zip"
    release = a.out / filename
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp) / "contents"
        stage.mkdir()
        if a.platform == "macos":
            mac(stage, a)
        else:
            shutil.copytree(a.viewer_dir, stage, dirs_exist_ok=True)
            shutil.copyfile(ROOT / "LICENSE", stage / "LICENSE")
            shutil.copy2(a.exe, stage / "simba-client.exe")
            if a.presenter:
                shutil.copy2(a.presenter, stage / "simba_rdp_view.dll")
        with zipfile.ZipFile(release, "w", compression=zipfile.ZIP_DEFLATED) as z:
            for f in sorted(stage.rglob("*")):
                if f.is_file():
                    z.write(f, f.relative_to(stage))
    with release.open("rb") as f:
        sha = hashlib.file_digest(f, "sha256").hexdigest()
    if a.archive_only:
        print(f"{release} SHA256={sha}")
        return
    url = a.url_prefix.rstrip("/") + "/" + filename
    if a.platform == "macos":
        cask = a.out / "Casks/simba-connect.rb"
        cask.parent.mkdir(exist_ok=True)
        arch = "arm64" if a.arch == "arm64" else "x86_64"
        cask.write_text(f'''cask "simba-connect" do
  version "{a.version}"
  sha256 "{sha}"
  url "{url}"
  name "Simba Connect"
  desc "Native robot desktop client"
  homepage "{a.homepage}"
  depends_on arch: :{arch}
  depends_on formula: "freerdp"
  app "Simba Connect.app"
  binary "#{{appdir}}/Simba Connect.app/Contents/MacOS/simba-client"
end
''')
    else:
        d = a.out / "manifests/s/SimbaConnect/Client" / a.version
        d.mkdir(exist_ok=True, parents=True)
        identity = f"PackageIdentifier: SimbaConnect.Client\nPackageVersion: {a.version}\n"
        for file, body in {
            "": "DefaultLocale: en-US\nManifestType: version\n",
            ".locale.en-US": f"PackageLocale: en-US\nPublisher: Simba Connect\nPackageName: Simba Connect Client\nLicense: {a.license}\nPackageUrl: {a.homepage}\nShortDescription: Native robot desktop client\nManifestType: defaultLocale\n",
            ".installer": f"InstallerType: zip\nNestedInstallerType: portable\nArchiveBinariesDependOnPath: true\nNestedInstallerFiles:\n  - RelativeFilePath: simba-client.exe\n    PortableCommandAlias: simba-client\nInstallers:\n  - Architecture: {a.arch}\n    InstallerUrl: {url}\n    InstallerSha256: {sha.upper()}\nManifestType: installer\n",
        }.items():
            (d / f"SimbaConnect.Client{file}.yaml").write_text(identity + body + "ManifestVersion: 1.9.0\n")
    print(f"{release} SHA256={sha}")


if __name__ == "__main__":
    main()
