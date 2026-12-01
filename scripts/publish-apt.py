#!/usr/bin/env python3
"""Generate a new signed APT snapshot locally. Deployment is a separate step."""
import argparse
import datetime as dt
import email.utils
import gzip
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--packages", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True, help="New snapshot directory")
    p.add_argument("--key", required=True, help="Full fingerprint of a signing key in the active GnuPG keyring")
    p.add_argument("--suite", default="stable")
    a = p.parse_args()
    if not re.fullmatch(r"(?:[0-9A-Fa-f]{40}|[0-9A-Fa-f]{64})", a.key):
        p.error("supply the full key fingerprint")
    if not re.fullmatch(r"[a-z][a-z0-9-]*", a.suite) or a.out.exists():
        p.error("choose a valid suite and a fresh output directory")
    debs = sorted(a.packages.glob("*.deb"))
    if not debs:
        p.error("no .deb files found")
    a.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=a.out.parent) as temp:
        work = Path(temp) / "repo"
        pool = work / "pool/main"
        pool.mkdir(parents=True)
        dists = work / "dists" / a.suite
        indexes = {}
        for source in debs:
            if not re.fullmatch(r"[a-zA-Z0-9_.+~-]+\.deb", source.name):
                p.error(f"invalid package filename {source.name}")
            contents = subprocess.check_output(["dpkg-deb", "-f", source], text=True).strip()
            arch = subprocess.check_output(["dpkg-deb", "-f", source, "Architecture"], text=True).strip()
            if arch not in ("amd64", "arm64"):
                p.error(f"unsupported binary architecture {arch}")
            target = pool / source.name
            shutil.copyfile(source, target)
            indexes.setdefault(arch, []).append(
                f"{contents}\nFilename: pool/main/{source.name}\nSize: {target.stat().st_size}\nSHA256: {digest(target)}\n"
            )
        for arch, blocks in indexes.items():
            directory = dists / f"main/binary-{arch}"
            directory.mkdir(parents=True)
            payload = ("\n".join(blocks) + "\n").encode()
            (directory / "Packages").write_bytes(payload)
            (directory / "Packages.gz").write_bytes(gzip.compress(payload, mtime=0))
        date = email.utils.format_datetime(dt.datetime.now(dt.timezone.utc), usegmt=True)
        metadata = ["Origin: Simba Connect", "Label: Simba Connect", f"Suite: {a.suite}", f"Codename: {a.suite}",
                    f"Date: {date}", f"Architectures: {' '.join(sorted(indexes))}", "Components: main", "SHA256:"]
        for index in sorted(dists.rglob("Packages*")):
            metadata.append(f" {digest(index)} {index.stat().st_size} {index.relative_to(dists)}")
        release = dists / "Release"
        release.write_text("\n".join(metadata) + "\n")
        gpg = ["gpg", "--batch", "--local-user", a.key, "--digest-algo", "SHA256"]
        subprocess.run([*gpg, "--output", dists / "InRelease", "--clearsign", release], check=True)
        subprocess.run([*gpg, "--armor", "--output", dists / "Release.gpg", "--detach-sign", release], check=True)
        keyring = work / "simba-archive-keyring.gpg"
        keyring.write_bytes(subprocess.check_output(["gpg", "--batch", "--export", a.key]))
        subprocess.run(["gpgv", "--keyring", keyring.resolve(), dists / "InRelease"], check=True)
        work.rename(a.out)
    print(a.out)


if __name__ == "__main__":
    main()
