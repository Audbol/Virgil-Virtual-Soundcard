#!/usr/bin/env bash
# build-gxx.sh: builds Virgil's daemon (virgild), vd_tone and capi_smoke
# against virgil-dante's C interface with g++ alone, for a Linux computer
# without cmake (the shop's Raspberry Pi). The same sources, definitions and
# warnings as CMakeLists.txt beside it, which stays the reference.
#
#   tools/build-virgil/build-gxx.sh VIRGIL_SRC LIBVIRGIL_DANTE_A OUT
#
# VIRGIL_SRC holds Virgil's src/, include/ and top CMakeLists.txt (a sparse
# checkout, as for CMakeLists.txt: never third_party/ or bridge/).
# LIBVIRGIL_DANTE_A is the C interface as a static library for this
# computer; another computer can build it without a linker, for example
#   cargo rustc --release -p virgil-dante-capi --lib --crate-type staticlib \
#     --target aarch64-unknown-linux-gnu
# OUT gets virgild, vd_tone and capi_smoke. CXX, CC and JOBS (parallel
# compiles, default 1) may be set; run it under nice on a computer in use.
set -euo pipefail
if [ $# -ne 3 ]; then
  sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
S=$1
LIB=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
OUT=$3
HERE=$(cd "$(dirname "$0")" && pwd)
CXX=${CXX:-g++}
CC=${CC:-gcc}
JOBS=${JOBS:-1}
[ -f "$S/src/daemon/engine.cpp" ] || { echo "$S has no src/daemon/engine.cpp" >&2; exit 1; }
[ -f "$LIB" ] || { echo "no library at $LIB" >&2; exit 1; }
VERSION=$(sed -n 's/^project(virgil VERSION \([0-9]*[.][0-9]*[.][0-9]*\).*/\1/p' "$S/CMakeLists.txt")
mkdir -p "$OUT/obj" "$OUT/generated"
echo "Virgil $VERSION from $S"

# The control panel page as a header: the array embed.cmake writes.
python3 - "$S/src/daemon/ui/index.html" "$OUT/generated/ui_html.h" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
rows = "".join("".join(f"0x{b:02x}," for b in data[i:i + 16]) + "\n" for i in range(0, len(data), 16))
with open(sys.argv[2], "w") as f:
    f.write(f"#pragma once\n#include <cstddef>\n// Generated from {sys.argv[1]}.\n")
    f.write("static const unsigned char kUiHtml[] = {\n" + rows + "0x00};\n")
    f.write(f"static const std::size_t kUiHtmlSize = {len(data)};\n")
PY

# CMake's Release flags for GCC, C++17 with GNU extensions, and the warnings
# CMakeLists.txt asks for.
FLAGS=(-std=gnu++17 -O3 -DNDEBUG -Wall -Wextra -Wno-unused-parameter -pthread -I"$S/include")
CLIENT=(src/common/platform.cpp src/common/shm.cpp src/common/client.cpp src/common/resampler.cpp)
NET=(src/common/log.cpp src/common/net.cpp src/common/ptp.cpp src/common/config.cpp src/daemon/engine.cpp)
DAEMON=(src/daemon/main.cpp src/daemon/control.cpp src/daemon/diagnostics.cpp
  src/daemon/http_server.cpp src/daemon/remote_auth.cpp)

obj() { echo "$OUT/obj/$(basename "$1" .cpp).o"; }
running=()
# compile SOURCE EXTRA_FLAGS...: in the background, at most JOBS at once.
compile() {
  local src=$1
  shift
  echo "  $(basename "$src")"
  "$CXX" "${FLAGS[@]}" "$@" -c "$src" -o "$(obj "$src")" &
  running+=("$!")
  if [ "${#running[@]}" -ge "$JOBS" ]; then
    wait "${running[0]}"
    running=("${running[@]:1}")
  fi
}
for src in "${CLIENT[@]}" "${NET[@]}"; do compile "$S/$src"; done
for src in "${DAEMON[@]}"; do
  compile "$S/$src" -I"$OUT/generated" -DVIRGIL_VERSION="\"$VERSION\""
done
compile "$HERE/vd_tone.cpp"
for pid in "${running[@]}"; do wait "$pid"; done

# What the library and Rust's standard library need (cargo rustc --
# --print native-static-libs for aarch64-unknown-linux-gnu), and rt for
# Virgil's shared memory.
SYSLIBS=(-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc)
client_objs=()
for src in "${CLIENT[@]}"; do client_objs+=("$(obj "$src")"); done
daemon_objs=()
for src in "${DAEMON[@]}" "${NET[@]}"; do daemon_objs+=("$(obj "$src")"); done
echo "  linking"
"$CXX" -pthread -o "$OUT/virgild" "${daemon_objs[@]}" "${client_objs[@]}" "$LIB" "${SYSLIBS[@]}"
"$CXX" -pthread -o "$OUT/vd_tone" "$(obj vd_tone.cpp)" "${client_objs[@]}" -lrt
"$CC" -O2 -Wall -Wextra -pthread -I"$HERE/../../include" -o "$OUT/capi_smoke" \
  "$HERE/capi_smoke.c" "$LIB" "${SYSLIBS[@]}"
echo "Built $OUT/virgild, $OUT/vd_tone and $OUT/capi_smoke"
