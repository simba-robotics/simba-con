#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

app=org.simbaconnect.Client
work=target/flatpak
manifest=packaging/flatpak/$app.yml
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "simba-client"))')
arch=$(flatpak --default-arch)
mkdir -p "$work" dist/flatpak
cargo vendor --locked "$work/vendor" >/dev/null
flatpak-builder --disable-rofiles-fuse --force-clean --state-dir="$work/state" --repo="$work/repo" \
  "$work/app" "$manifest"

# Verify in the end-user runtime, where SDK-only libraries are unavailable.
flatpak build --runtime "$work/app" simba-client --version
flatpak build --runtime "$work/app" python3 -c \
  'import ctypes; assert ctypes.CDLL("/app/bin/libsimba_rdp_view.so").simba_desktop_run_v2'
flatpak build --runtime "$work/app" sdl-freerdp3 /version
bundle="dist/flatpak/simba-client-$version-$arch.flatpak"
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  "$work/repo" "$bundle.tmp" "$app" stable
mv -f -- "$bundle.tmp" "$bundle"
sha256sum "$bundle"
