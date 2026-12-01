#!/usr/bin/env sh
set -eu
base=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
out=${1:-"$base/target/release"}
mkdir -p "$out"
case "$(uname -s)" in
  Darwin) flags="-dynamiclib -fPIC"; lib=libsimba_rdp_view.dylib ;;
  MINGW*|MSYS*) flags="-shared"; lib=simba_rdp_view.dll ;;
  *) flags="-shared -fPIC"; lib=libsimba_rdp_view.so ;;
esac
# FreeRDP uses pkg-config to supply its platform SDK and matching public headers.
${CC:-cc} $flags -std=c11 -D_DEFAULT_SOURCE -O2 -Wall -Wextra -fvisibility=hidden \
  $(pkg-config --cflags freerdp-client3 winpr3) "$base/crates/presenter/native/presenter.c" \
  $(pkg-config --libs freerdp-client3 winpr3) -o "$out/$lib"
