#!/usr/bin/env bash
# Builds 6529 AI for one release target from pinned sources, and stages the
# tree its package installs:
#   - 6529-ai and 6529-ai-cli, built from this repository with the Rust
#     toolchain rust-toolchain.toml pins, and on macOS 6529-ai-app, the
#     program of the app package-macos.sh builds;
#   - llama-server, whisper-server and sd-server, built from the commits in
#     pins/engines.tsv with the target's GPU backend;
#   - Kubo from pins/binaries.tsv, and on the CUDA targets the CUDA runtime
#     and cuBLAS libraries from NVIDIA's archives pinned there;
#   - on Linux, gVisor's runsc and the helpers it runs from pins/binaries.tsv,
#     for VM and hosting sessions;
#   - on macOS, the VM runner 6529-ai-vm (deploy/release/macos/vm), and
#     the MLX engine: a Python runtime from pins/binaries.tsv with the
#     wheels pins/mlx.tsv pins, mlx-lm from its source in
#     pins/engines.tsv, and deploy/release/macos/mlx/serve.py;
#   - on Windows, OpenVMM built from its source in pins/engines.tsv;
#   - the license texts, the two default configs and build-info.json.
#
#   deploy/release/build.sh TARGET
#
# TARGET is one of:
#   macos-arm64         macOS on Apple silicon, the engines with Metal
#   linux-x86_64-cpu    Linux on x86_64, the engines on the CPU
#   linux-x86_64-cuda   Linux on x86_64, the engines with CUDA 12
#   linux-arm64-cpu     Linux on 64-bit ARM, the engines on the CPU
#   linux-arm64-cuda    Linux on 64-bit ARM, the engines with CUDA 12
#   windows-x64-cpu     Windows on x64, the engines on the CPU
#   windows-x64-vulkan  Windows on x64, the engines with Vulkan
#
# Run it on the target's own system: macOS for macOS, Linux on the
# target's processor for Linux, Git Bash on Windows.
# deploy/release/README.md lists the tools each one needs.
#
# Environment, all optional:
#   OUT      the work folder; target/release-pkg in the repository unless set
#   CACHE    where downloads are kept; $OUT/cache unless set
#   JOBS     parallel build jobs; one per processor unless set
#   REGISTRY_INDEX, REGISTRY_GATEWAYS, REGISTRY_PEERS and NETWORK_NAME
#   go into the default configs; release.py config says how.
#
# No package carries the Linux guest that VM sessions boot on a Mac and on
# Windows. It is Linux and Debian, under the GPL among other licenses, and
# 6529 publishes it apart from the app, with its source beside it
# (deploy/guest/). The app downloads it the first time sessions are turned
# on, and accepts only the archive pins/guest.tsv names.
#
# The staged tree ends up in $OUT/stage/TARGET. Each download must match the
# SHA-256 and size of its pin, and the script stops at the first that
# doesn't. It keeps to the bash 3.2 that macOS ships.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TARGET="${1:-}"
OUT="${OUT:-$REPO/target/release-pkg}"
CACHE="${CACHE:-$OUT/cache}"
VERSION=$(awk -F'"' '/^version/ {print $2; exit}' "$REPO/Cargo.toml")

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

case "$TARGET" in
  macos-arm64) OS=macos ;;
  linux-x86_64-cpu | linux-x86_64-cuda | linux-arm64-cpu | linux-arm64-cuda) OS=linux ;;
  windows-x64-cpu | windows-x64-vulkan) OS=windows ;;
  *) die "usage: build.sh TARGET, one of macos-arm64, linux-x86_64-cpu, linux-x86_64-cuda, linux-arm64-cpu, linux-arm64-cuda, windows-x64-cpu, windows-x64-vulkan" ;;
esac

# --- The build machine must be the target's system. ----------------------------
host_os=$(uname -s)
host_arch=$(uname -m)
case "$OS:$host_os" in
  macos:Darwin | linux:Linux | windows:MINGW* | windows:MSYS*) ;;
  *) die "$TARGET builds on its own system; this one is $host_os" ;;
esac
case "$TARGET:$host_arch" in
  macos-arm64:arm64 | linux-x86_64-*:x86_64 | linux-arm64-*:aarch64 | windows-*:x86_64) ;;
  *) die "$TARGET needs a $(echo "$TARGET" | cut -d- -f2) machine; this one is $host_arch" ;;
esac

if [ "$OS" = macos ]; then
  JOBS="${JOBS:-$(sysctl -n hw.ncpu)}"
else
  JOBS="${JOBS:-$(nproc)}"
fi
EXE=""
if [ "$OS" = windows ]; then
  EXE=.exe
  # Git Bash rewrites arguments and variables that start with / for native
  # programs; the multiaddrs in REGISTRY_PEERS do. native() below converts
  # the paths that need it.
  export MSYS_NO_PATHCONV=1 MSYS2_ENV_CONV_EXCL='*'
fi
# NVIDIA's packages put nvcc here.
case "$TARGET" in *-cuda) export PATH="/usr/local/cuda/bin:$PATH" ;; esac
PY=python3
[ "$OS" = windows ] && PY=python
WORK="$OUT/work"
STAGE="$OUT/stage/$TARGET"

# Native Windows programs (cmake, cargo, python) take Windows paths.
native() { if [ "$OS" = windows ]; then cygpath -m "$1"; else printf '%s' "$1"; fi; }

# --- Downloads, checked against their pins. -------------------------------------
sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}
size_of() { wc -c <"$1" | tr -d ' '; }
matches() { # file sha256 bytes
  [ -f "$1" ] && [ "$(size_of "$1")" = "$3" ] && [ "$(sha256_of "$1")" = "$2" ]
}

fetch() { # dest sha256 bytes url [mirror]
  local dest=$1 sha=$2 bytes=$3 u
  shift 3
  matches "$dest" "$sha" "$bytes" && return 0
  mkdir -p "$(dirname "$dest")"
  for u in "$@"; do
    [ "$u" = - ] && continue
    log "downloading $u"
    # curl is a native program on Windows, so it takes a Windows path.
    if curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 3 -o "$(native "$dest.part")" "$u"; then
      mv "$dest.part" "$dest"
      matches "$dest" "$sha" "$bytes" && return 0
      log "$(basename "$dest") from $u differs from its pin"
    fi
  done
  die "$(basename "$dest"): no download matched SHA-256 $sha and $bytes bytes"
}

engine_pin() { # name -> "commit url sha256 bytes"
  awk -F'\t' -v n="$1" '$1 == n {print $5, $6, $7, $8}' "$REPO/pins/engines.tsv"
}
binary_pin() { # name -> "release url mirror sha256 bytes"
  awk -F'\t' -v n="$1" '$1 == n {print $4, $5, $6, $7, $8}' "$REPO/pins/binaries.tsv"
}

engine_source() { # name -> unpacks the pinned source into $WORK/src/<name>
  local name=$1 commit url sha bytes archive src="$WORK/src/$1"
  read -r commit url sha bytes <<EOF
$(engine_pin "$name")
EOF
  [ -n "${sha:-}" ] || die "pins/engines.tsv has no hash for $name"
  if [ "$(cat "$src/.commit" 2>/dev/null)" = "$commit" ]; then return 0; fi
  archive="$CACHE/$name/$name-$commit.tar.gz"
  fetch "$archive" "$sha" "$bytes" "$url"
  rm -rf "$src"
  mkdir -p "$src"
  # llama.cpp's archive holds symbolic links that Windows can't make, in
  # folders no build reads; tar reports them and goes on.
  tar -xzf "$archive" -C "$src" --strip-components=1 --no-same-owner 2>"$src.tar.log" || [ "$OS" = windows ]
  # Those reports aside, the source must be there.
  [ -f "$src/CMakeLists.txt" ] || [ -f "$src/Cargo.toml" ] || [ -f "$src/pyproject.toml" ] \
    || die "$name: unpacking $(basename "$archive") failed; see $src.tar.log"
  if [ "$name" = stable-diffusion.cpp ]; then
    # GitHub's archives leave submodules out; ggml has its own pin.
    engine_source stable-diffusion.cpp-ggml
    rm -rf "$src/ggml"
    cp -R "$WORK/src/stable-diffusion.cpp-ggml" "$src/ggml"
  fi
  echo "$commit" >"$src/.commit"
}

# --- Engines. ---------------------------------------------------------------------
# Every target builds the engines static, so each is one program, and for
# a processor family, never for the build machine's own processor.
# OpenMP is off on every target: its runtime is one more library to
# carry (libgomp, Microsoft's vcomp140.dll), and ggml's own thread pool
# takes its place.
common_flags() {
  printf '%s\n' -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_CCACHE=OFF \
    -DGGML_OPENMP=OFF
  case "$TARGET" in
    linux-x86_64-* | windows-*)
      # x86-64 with AVX2, FMA and F16C: Intel since 2013 (Haswell), AMD
      # since 2015 (Excavator) and every Zen.
      printf '%s\n' -DGGML_SSE42=ON -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_BMI2=ON -DGGML_FMA=ON -DGGML_F16C=ON \
        -DGGML_AVX512=OFF -DGGML_AVX_VNNI=OFF
      ;;
    linux-arm64-*)
      # ARMv8.2 with dot products and half floats: Graviton 2 and later,
      # Ampere Altra, Raspberry Pi 5. A Raspberry Pi 4 lacks them.
      printf '%s\n' -DGGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16
      ;;
    macos-arm64)
      # Every Apple silicon Mac, M1 on; macOS 13.3 or later. The Metal
      # shaders go into each program.
      printf '%s\n' -DGGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16 -DCMAKE_OSX_DEPLOYMENT_TARGET=13.3 \
        -DGGML_METAL_EMBED_LIBRARY=ON
      ;;
  esac
  case "$TARGET" in
    linux-*-cuda)
      # No CMAKE_CUDA_ARCHITECTURES: ggml's own list for distributed builds,
      # which with CUDA 12.9 holds device code for Blackwell's 120a and
      # 121a (GB10, the DGX Spark) and PTX from 75 (Turing) on.
      # ggml would link the builder's libnccl.so.2. The package carries
      # the CUDA runtime and cuBLAS alone.
      printf '%s\n' -DGGML_CUDA_NCCL=OFF
      # The CUDA libraries go in ../lib beside the engines' folder.
      printf '%s\n' "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON" "-DCMAKE_INSTALL_RPATH=\$ORIGIN/../lib"
      ;;
    windows-*)
      # The C runtime goes into each program, so none needs Microsoft's
      # Visual C++ runtime installed.
      printf '%s\n' -DCMAKE_POLICY_DEFAULT_CMP0091=NEW -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
      ;;
  esac
}

gpu() { # llama|whisper|sd -> the GPU flags for this target
  local on
  case "$TARGET" in
    macos-arm64) on=METAL ;;
    linux-*-cuda) on=CUDA ;;
    windows-x64-vulkan) on=VULKAN ;;
    *) on="" ;;
  esac
  case "$1:$on" in
    sd:) printf '%s\n' -DSD_CUDA=OFF -DSD_METAL=OFF -DSD_VULKAN=OFF ;;
    sd:CUDA) printf '%s\n' -DSD_CUDA=ON -DSD_CUDA_CUTLASS_PATH= ;;
    sd:*) printf '%s\n' "-DSD_$on=ON" ;;
    *:) printf '%s\n' -DGGML_CUDA=OFF -DGGML_METAL=OFF -DGGML_VULKAN=OFF ;;
    *:*) printf '%s\n' "-DGGML_$on=ON" ;;
  esac
}

build_engine() { # name cmake-target flags...
  local name=$1 target=$2 src bld bin f
  shift 2
  src="$WORK/src/$name"
  bld="$WORK/build/$TARGET/$name"
  engine_source "$name"
  local flags=()
  while IFS= read -r f; do flags+=("$f"); done <<EOF
$(common_flags)
EOF
  local gen=(-G Ninja)
  # The Visual Studio generator finds MSVC without vcvars.
  [ "$OS" = windows ] && gen=(-G "Visual Studio 17 2022" -A x64)
  log "$name: building $target for $TARGET"
  mkdir -p "$bld"
  cmake -S "$(native "$src")" -B "$(native "$bld")" "${gen[@]}" "${flags[@]}" "$@" >"$bld/cmake.log" 2>&1 \
    || die "$name: cmake failed; see $bld/cmake.log"
  cmake --build "$(native "$bld")" --config Release --target "$target" -j "$JOBS" >"$bld/build.log" 2>&1 \
    || die "$name: build failed; see $bld/build.log"
  bin="$bld/bin/$target$EXE"
  [ -f "$bin" ] || bin="$bld/bin/Release/$target$EXE"
  [ -f "$bin" ] || die "$name: no $target$EXE under $bld/bin"
  install -d "$STAGE/engines"
  cp "$bin" "$STAGE/engines/$target$EXE"
  chmod 755 "$STAGE/engines/$target$EXE"
}

build_engines() {
  local f gpu_flags=()
  while IFS= read -r f; do gpu_flags+=("$f"); done <<EOF
$(gpu llama)
EOF
  # No OpenSSL: the service fetches the models, so llama-server never
  # needs HTTPS. No web UI: the build would download a prebuilt one, and
  # the service has its own page. The archive has no git history, so the
  # release tag (b12110) and commit go in by hand for --version.
  local tag commit
  tag=$(awk -F'\t' '$1 == "llama.cpp" {print $4}' "$REPO/pins/engines.tsv")
  commit=$(engine_pin llama.cpp | cut -d' ' -f1)
  build_engine llama.cpp llama-server "${gpu_flags[@]}" -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF \
    -DLLAMA_OPENSSL=OFF -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF \
    "-DLLAMA_BUILD_NUMBER=${tag#b}" "-DLLAMA_BUILD_COMMIT=$(printf %.8s "$commit")"
  build_engine whisper.cpp whisper-server "${gpu_flags[@]}" -DWHISPER_BUILD_TESTS=OFF -DWHISPER_CURL=OFF \
    -DWHISPER_SDL2=OFF
  gpu_flags=()
  while IFS= read -r f; do gpu_flags+=("$f"); done <<EOF
$(gpu sd)
EOF
  build_engine stable-diffusion.cpp sd-server "${gpu_flags[@]}" -DSD_SERVER_BUILD_FRONTEND=OFF -DSD_WEBP=OFF \
    -DSD_WEBM=OFF
}

# --- 6529-ai and 6529-ai-cli, and on macOS the app's program, 6529-ai-app. --------------
build_service() {
  local cargo_dir="$WORK/cargo-$OS" crates=(-p ai-service -p ai-cli)
  [ "$OS" = macos ] && crates+=(-p ai-mac-app)
  [ "$OS" = windows ] && crates+=(-p ai-tray)
  log "6529-ai: building $VERSION"
  # A build of another version or other features links its programs
  # anew. On Windows a program's file in deps/ carries no hash of the
  # version and features it was built with, so after a build with others
  # cargo can take it as fresh and the stage gets the other build's
  # program. The two Windows targets share the folder and its programs.
  local stamp="$VERSION ${CARGO_FEATURES:-}"
  if [ "$(cat "$cargo_dir/programs-of" 2>/dev/null)" != "$stamp" ]; then
    rm -f "$cargo_dir/release/6529-ai$EXE" "$cargo_dir/release/6529-ai-cli$EXE" "$cargo_dir/release/6529-ai-app" \
      "$cargo_dir/release/6529-ai-tray$EXE" \
      "$cargo_dir"/release/deps/6529_ai*
  fi
  (
    cd "$REPO"
    case "$OS" in
      windows) export RUSTFLAGS="-C target-feature=+crt-static" ;;
      macos) export MACOSX_DEPLOYMENT_TARGET=13.3 ;;
    esac
    # CARGO_FEATURES builds the end to end tests' releases alone, such as
    # "ai-service/test-feed ai-cli/test-feed"; release.py manifest refuses
    # a test-feed build's packages.
    cargo build --release --locked "${crates[@]}" ${CARGO_FEATURES:+--features "$CARGO_FEATURES"} -j "$JOBS" \
      --target-dir "$(native "$cargo_dir")" >"$WORK/cargo-$TARGET.log" 2>&1
  ) || die "6529-ai: build failed; see $WORK/cargo-$TARGET.log"
  printf '%s' "$stamp" >"$cargo_dir/programs-of"
  install -d "$STAGE/bin"
  cp "$cargo_dir/release/6529-ai$EXE" "$cargo_dir/release/6529-ai-cli$EXE" "$STAGE/bin/"
  chmod 755 "$STAGE/bin/6529-ai$EXE" "$STAGE/bin/6529-ai-cli$EXE"
  # The command line, which prints the mark in its --version, trusts the
  # end to end tests' key exactly when the build asked for it.
  local want=no got=no
  case " ${CARGO_FEATURES:-} " in *test-feed*) want=yes ;; esac
  grep -q "6529 AI TEST-FEED build" "$STAGE/bin/6529-ai-cli$EXE" && got=yes
  [ "$want" = "$got" ] || die "6529-ai: the staged command line's test-feed mark is $got, but the build asked $want"
  # package-macos.sh makes it the app's program, Contents/MacOS/6529-ai-app.
  if [ "$OS" = macos ]; then
    install -m 755 "$cargo_dir/release/6529-ai-app" "$STAGE/bin/6529-ai-app"
  fi
  # The tray icon on Windows (crates/ai-tray).
  if [ "$OS" = windows ]; then
    install -m 755 "$cargo_dir/release/6529-ai-tray.exe" "$STAGE/bin/6529-ai-tray.exe"
  fi
}

# --- Kubo, for the IPFS offer. ----------------------------------------------------
install_kubo() {
  local row release url mirror sha bytes archive tmp
  case "$TARGET" in
    macos-arm64) row=kubo-darwin-arm64 ;;
    linux-x86_64-*) row=kubo ;;
    linux-arm64-*) row=kubo-aarch64 ;;
    windows-*) row=kubo-windows-amd64 ;;
  esac
  read -r release url mirror sha bytes <<EOF
$(binary_pin "$row")
EOF
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row $row"
  archive="$CACHE/$row/$(basename "$url")"
  # The mirror first, as bootstrap.sh does: dist.ipfs.tech timed out from
  # AWS on 14 November 2026. Only the hash decides.
  fetch "$archive" "$sha" "$bytes" "$mirror" "$url"
  tmp="$WORK/unpack/$row"
  rm -rf "$tmp"
  mkdir -p "$tmp"
  case "$archive" in
    *.zip) "$PY" -I -m zipfile -e "$(native "$archive")" "$(native "$tmp")" ;;
    *) tar -xzf "$archive" -C "$tmp" --no-same-owner ;;
  esac
  [ -f "$tmp/kubo/ipfs$EXE" ] || die "kubo: no kubo/ipfs$EXE in $(basename "$archive")"
  install -d "$STAGE/kubo" "$STAGE/licenses/kubo"
  cp "$tmp/kubo/ipfs$EXE" "$STAGE/kubo/"
  chmod 755 "$STAGE/kubo/ipfs$EXE"
  # Kubo's macOS and Linux archives hold the program alone; licenses/kubo
  # holds the license files of its Windows archive, the same release.
  if ls "$tmp/kubo/LICENSE"* >/dev/null 2>&1; then
    cp "$tmp/kubo/LICENSE"* "$STAGE/licenses/kubo/"
  else
    cp "$REPO/deploy/release/licenses/kubo/"* "$STAGE/licenses/kubo/"
  fi
  echo "$release" >"$WORK/kubo-$TARGET.release"
}

# --- gVisor, for VM and hosting sessions, on Linux. --------------------------------
# runsc and the four helpers it runs from gvisor-bin/ beside it. The
# archive's checkpointgofer, runsc-netgofer, runsc-metric-server and
# containerd shim are left out: sessions use none of them, and they would
# add 112 MB.
GVISOR_HELPERS="gvisor_sentry gvisor-sentry-prewarmer gvisor-proc-umounter runsc-fd-parking"
install_gvisor() {
  local row release url mirror sha bytes archive tmp f
  case "$TARGET" in
    linux-x86_64-*) row=gvisor ;;
    linux-arm64-*) row=gvisor-aarch64 ;;
  esac
  read -r release url mirror sha bytes <<EOF
$(binary_pin "$row")
EOF
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row $row"
  archive="$CACHE/$row/$(basename "$url")"
  fetch "$archive" "$sha" "$bytes" "$url" "$mirror"
  tmp="$WORK/unpack/$row"
  rm -rf "$tmp"
  mkdir -p "$tmp"
  tar -xjf "$archive" -C "$tmp" --no-same-owner
  install -d "$STAGE/sandbox/gvisor-bin" "$STAGE/licenses/gvisor"
  [ -f "$tmp/runsc" ] || die "gvisor: no runsc in $(basename "$archive")"
  install -m 755 "$tmp/runsc" "$STAGE/sandbox/runsc"
  for f in $GVISOR_HELPERS; do
    [ -f "$tmp/gvisor-bin/$f" ] || die "gvisor: no gvisor-bin/$f in $(basename "$archive")"
    install -m 755 "$tmp/gvisor-bin/$f" "$STAGE/sandbox/gvisor-bin/$f"
  done
  cp "$REPO/deploy/release/licenses/gvisor/"* "$STAGE/licenses/gvisor/"
  echo "$release" >"$WORK/gvisor-$TARGET.release"
}

# --- The VM runner, for VM and hosting sessions, on macOS. ------------------------
install_vm() {
  bash "$REPO/deploy/release/macos/vm/build.sh" "$STAGE/bin" >"$WORK/vm-runner.log" 2>&1 \
    || die "the VM runner: build failed; see $WORK/vm-runner.log"
}

# --- MLX, for chat models on Apple silicon, on macOS. -----------------------------
# engines/mlx is a folder the service runs as one engine: the Python
# runtime of pins/binaries.tsv's row python-darwin-arm64, the wheels of
# pins/mlx.tsv installed by name, version and SHA-256, mlx-lm
# copied from its source archive in pins/engines.tsv, and serve.py, which
# puts the service's checks in front of mlx-lm's server. MLX comes as its
# own wheels, mlx and mlx-metal: its Metal kernels build only with
# Xcode's Metal compiler, which the command line tools lack. Nothing in
# the folder is fetched or compiled when it runs: the .pyc files are
# written here, checked by hash of nothing (unchecked-hash), and the
# service starts Python with -B, so it writes none into the signed app.
# The wheels' licenses are listed in pins/mlx.tsv; their own license files
# stay in each one's .dist-info, and licenses/mlx holds Python's, mlx-lm's
# and the table.
MLX_PY=python3.12
install_mlx() {
  local release url mirror sha bytes archive dest="$STAGE/engines/mlx" lib req name ver lic f tag
  read -r release url mirror sha bytes <<EOF
$(binary_pin python-darwin-arm64)
EOF
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row python-darwin-arm64"
  archive="$CACHE/python-darwin-arm64/python-$release.tar.gz"
  fetch "$archive" "$sha" "$bytes" "$url"
  rm -rf "$dest"
  install -d "$dest"
  tar -xzf "$archive" -C "$dest" --strip-components=1 --no-same-owner
  lib="$dest/lib/$MLX_PY"
  [ -x "$dest/bin/$MLX_PY" ] && [ -d "$lib" ] || die "python: no bin/$MLX_PY in $(basename "$archive")"
  # The wheels, each checked against its row before pip sees it; pip then
  # checks each one's hash again and fetches nothing.
  install -d "$CACHE/mlx-wheels"
  req="$WORK/mlx-requirements.txt"
  : >"$req"
  while IFS=$'\t' read -r name ver url sha bytes lic; do
    [ "$name" = name ] && continue
    f="$CACHE/mlx-wheels/$(basename "$url")"
    fetch "$f" "$sha" "$bytes" "$url"
    printf '%s==%s --hash=sha256:%s\n' "$name" "$ver" "$sha" >>"$req"
  done <"$REPO/pins/mlx.tsv"
  log "mlx: installing $(($(wc -l <"$REPO/pins/mlx.tsv") - 1)) wheels into $MLX_PY"
  # Ignore extra wheel sources from the environment and pip configuration files.
  PIP_CONFIG_FILE=/dev/null "$dest/bin/$MLX_PY" -I -m pip --isolated install \
    --no-deps --require-hashes --no-index --find-links "$CACHE/mlx-wheels" --no-input --no-cache-dir \
    --disable-pip-version-check --no-compile --quiet -r "$req" >"$WORK/mlx-pip.log" 2>&1 \
    || die "mlx: pip failed; see $WORK/mlx-pip.log"
  engine_source mlx-lm
  [ -f "$WORK/src/mlx-lm/mlx_lm/server.py" ] || die "mlx-lm: no mlx_lm/server.py in its source"
  cp -R "$WORK/src/mlx-lm/mlx_lm" "$lib/site-packages/mlx_lm"
  tag=$(awk -F'\t' '$1 == "mlx-lm" {print $4}' "$REPO/pins/engines.tsv")
  printf '__version__ = "%s"\n' "${tag#v}" >"$lib/site-packages/mlx_lm/_version.py"
  # What the engine never runs: pip, the GUI toolkit, the tests, the
  # wheels' own programs, whose first lines name this build's folder, and
  # the headers and CMake files for building against MLX.
  "$dest/bin/$MLX_PY" -I -m pip uninstall --yes --quiet pip >/dev/null 2>&1 || die "mlx: pip uninstall failed"
  rm -rf "$lib/test" "$lib/idlelib" "$lib/tkinter" "$lib/turtledemo" "$lib/ensurepip" "$lib/lib2to3" \
    "$lib/lib-dynload/"_tkinter* "$dest"/lib/tcl9* "$dest"/lib/tk9* "$dest"/lib/itcl* "$dest"/lib/thread* \
    "$dest"/lib/libtcl9* "$dest"/lib/libtk9* "$dest/share" "$lib/site-packages/mlx/include" \
    "$lib/site-packages/mlx/lib/cmake" "$lib/site-packages/mlx/share"
  find "$lib" -type d \( -name tests -o -name test \) -prune -exec rm -rf {} +
  # 6529's signing workflow refuses an app that holds a link. The service
  # runs bin/python3, a link to bin/$MLX_PY in the runtime's archive, so
  # the program itself takes that name; lib/pkgconfig, with two more
  # links, only serves builds against Python.
  rm -f "$dest/bin/python3"
  mv "$dest/bin/$MLX_PY" "$dest/bin/python3"
  find "$dest/bin" -mindepth 1 ! -name python3 -exec rm -f {} +
  rm -rf "$dest/lib/pkgconfig"
  # The workflow also signs arm64 programs alone. A wheel's universal
  # file, such as protobuf's, keeps its arm64 half.
  while IFS= read -r -d '' f; do
    case "$(file -b "$f")" in
      "Mach-O universal"*)
        lipo "$f" -thin arm64 -output "$f.arm64" && mv "$f.arm64" "$f" || die "mlx: lipo failed on ${f#"$dest"/}"
        ;;
    esac
  done < <(find "$dest" -type f -print0)
  find "$lib" -name __pycache__ -type d -prune -exec rm -rf {} +
  "$dest/bin/python3" -I -m compileall -q -j "$JOBS" --invalidation-mode unchecked-hash "$lib" \
    >"$WORK/mlx-compile.log" 2>&1 || die "mlx: compileall failed; see $WORK/mlx-compile.log"
  install -m 644 "$REPO/deploy/release/macos/mlx/serve.py" "$dest/serve.py"
  "$dest/bin/python3" -I -B -c 'import mlx.core, mlx_lm.server' \
    || die "mlx: the engine's Python can't import mlx_lm.server"
  install -d "$STAGE/licenses/mlx"
  cp "$lib/LICENSE.txt" "$STAGE/licenses/mlx/LICENSE-python.txt"
  cp "$WORK/src/mlx-lm/LICENSE" "$STAGE/licenses/mlx/LICENSE-mlx-lm.txt"
  cp "$REPO/pins/mlx.tsv" "$STAGE/licenses/mlx/wheels.tsv"
}

# --- What 6529's signing workflow refuses in the macOS app. -----------------------
# The workflow that signs the app with 6529's Developer ID refuses a link
# anywhere in the app and a program built for any processor but arm64,
# so the build stops at either once the stage is complete, not at the
# signing.
check_signable() {
  local links f
  [ -d "$STAGE" ] && [ -r "$STAGE" ] || die "check_signable: can't read $STAGE"
  links=$(find "$STAGE" -type l) || die "check_signable: find failed in $STAGE"
  [ -z "$links" ] || die "the app would hold links, which the signing workflow refuses: $links"
  while IFS= read -r -d '' f; do
    case "$(file -b "$f")" in
      Mach-O*) [ "$(lipo -archs "$f")" = arm64 ] || die "${f#"$STAGE"/} is built for $(lipo -archs "$f"), not arm64 alone" ;;
    esac
  done < <(find "$STAGE" -type f -print0)
}

# --- OpenVMM, for VM and hosting sessions, on Windows. -----------------------------
# OpenVMM is built from its pinned source with the crates of its release's
# vendor archive, offline, so the build fetches nothing. It needs Rust 1.97
# or later, newer than rust-toolchain.toml's, so it builds with
# OPENVMM_TOOLCHAIN; rustup must have it already, and fetches nothing
# itself. protoc, which its build runs, comes from its pin too.
OPENVMM_TOOLCHAIN=1.98.1
install_windows_vm() {
  local src="$WORK/src/openvmm" release url mirror sha bytes archive protoc cargo_dir="$WORK/cargo-openvmm" stamp
  engine_source openvmm
  if ! grep -q 'directory = "vendor"' "$src/.cargo/config.toml"; then
    read -r release url mirror sha bytes <<EOF
$(binary_pin openvmm-vendor)
EOF
    [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row openvmm-vendor"
    archive="$CACHE/openvmm-vendor/$(basename "$url")"
    fetch "$archive" "$sha" "$bytes" "$url"
    tar -xzf "$archive" -C "$src" --no-same-owner
    [ -f "$src/cargo_config" ] || die "openvmm: no cargo_config in $(basename "$archive")"
    printf '\n' >>"$src/.cargo/config.toml"
    cat "$src/cargo_config" >>"$src/.cargo/config.toml"
  fi
  read -r release url mirror sha bytes <<EOF
$(binary_pin protoc-win64)
EOF
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row protoc-win64"
  archive="$CACHE/protoc-win64/$(basename "$url")"
  fetch "$archive" "$sha" "$bytes" "$url"
  protoc="$WORK/unpack/protoc-win64"
  rm -rf "$protoc"
  mkdir -p "$protoc"
  "$PY" -I -m zipfile -e "$(native "$archive")" "$(native "$protoc")"
  [ -f "$protoc/bin/protoc.exe" ] || die "protoc: no bin/protoc.exe in $(basename "$archive")"
  stamp="$(cat "$src/.commit") $OPENVMM_TOOLCHAIN"
  if [ "$(cat "$cargo_dir/openvmm-of" 2>/dev/null)" != "$stamp" ]; then
    rm -f "$cargo_dir/release/openvmm.exe"
  fi
  log "openvmm: building $(cat "$src/.commit") with Rust $OPENVMM_TOOLCHAIN"
  (
    cd "$src"
    # Static C runtime, as the service's: a clean Windows lacks Visual
    # C++'s runtime DLLs. Nothing may download a toolchain.
    export RUSTUP_AUTO_INSTALL=0 RUSTUP_TOOLCHAIN="$OPENVMM_TOOLCHAIN" RUSTFLAGS="-C target-feature=+crt-static" \
      PROTOC="$(native "$protoc/bin/protoc.exe")"
    cargo build --release --locked --offline -p openvmm -j "$JOBS" --target-dir "$(native "$cargo_dir")" \
      >"$WORK/openvmm-$TARGET.log" 2>&1
  ) || die "openvmm: build failed; see $WORK/openvmm-$TARGET.log (rustup toolchain install $OPENVMM_TOOLCHAIN, if it is missing)"
  printf '%s' "$stamp" >"$cargo_dir/openvmm-of"
  install -d "$STAGE/bin" "$STAGE/licenses/openvmm"
  cp "$cargo_dir/release/openvmm.exe" "$STAGE/bin/openvmm.exe"
  cp "$src/LICENSE" "$STAGE/licenses/openvmm/LICENSE"
  "$PY" -I "$(native "$REPO/deploy/release/release.py")" licenses --target "$TARGET" --source "$(native "$src")" \
    --root openvmm --out "$(native "$STAGE/licenses/openvmm/THIRD-PARTY-RUST.txt")"
}

# --- CUDA's runtime and cuBLAS, for the CUDA targets. -----------------------------
install_cuda_libs() {
  local row release url mirror sha bytes archive tmp lib platform
  # NVIDIA names arm64 Linux's archives sbsa.
  case "$TARGET" in
    linux-x86_64-cuda) platform=linux-x86_64 ;;
    linux-arm64-cuda) platform=linux-sbsa ;;
  esac
  install -d "$STAGE/lib" "$STAGE/licenses/cuda"
  for row in "cuda-cudart-$platform" "cuda-cublas-$platform"; do
    read -r release url mirror sha bytes <<EOF
$(binary_pin "$row")
EOF
    [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row $row"
    archive="$CACHE/$row/$(basename "$url")"
    fetch "$archive" "$sha" "$bytes" "$url"
    tmp="$WORK/unpack/$row"
    rm -rf "$tmp"
    mkdir -p "$tmp"
    tar -xJf "$archive" -C "$tmp" --strip-components=1 --no-same-owner
    cp "$tmp/LICENSE" "$STAGE/licenses/cuda/LICENSE-$row.txt"
  done
  # Each library under its soname, the name the engines ask for; cp
  # follows the archive's links to the real file.
  for lib in libcudart.so.12 libcublas.so.12 libcublasLt.so.12; do
    if [ -e "$WORK/unpack/cuda-cudart-$platform/lib/$lib" ]; then
      cp -L "$WORK/unpack/cuda-cudart-$platform/lib/$lib" "$STAGE/lib/$lib"
    else
      cp -L "$WORK/unpack/cuda-cublas-$platform/lib/$lib" "$STAGE/lib/$lib"
    fi
    chmod 644 "$STAGE/lib/$lib"
  done
}

# --- Licenses, configs and the build's record. -------------------------------------
stage_licenses() {
  local d="$STAGE/licenses"
  install -d "$d/llama.cpp" "$d/whisper.cpp" "$d/stable-diffusion.cpp"
  cp "$REPO/LICENSE" "$d/LICENSE-6529-ai.txt"
  cp "$REPO/NOTICE" "$d/NOTICE-6529-ai.txt"
  cp "$WORK/src/llama.cpp/LICENSE" "$d/llama.cpp/LICENSE"
  cp "$WORK/src/llama.cpp/licenses/"* "$d/llama.cpp/"
  cp "$WORK/src/whisper.cpp/LICENSE" "$d/whisper.cpp/LICENSE"
  cp "$WORK/src/stable-diffusion.cpp/LICENSE" "$d/stable-diffusion.cpp/LICENSE"
  cp "$WORK/src/stable-diffusion.cpp/thirdparty/LICENSE"* "$d/stable-diffusion.cpp/"
  "$PY" -I "$(native "$REPO/deploy/release/release.py")" licenses --target "$TARGET" \
    --out "$(native "$d/THIRD-PARTY-RUST.txt")"
}

stage_configs() {
  "$PY" -I "$(native "$REPO/deploy/release/release.py")" config --target "$TARGET" \
    --out "$(native "$STAGE/config")"
}

main() {
  (cd "$REPO" && "$PY" -IB crates/updater-6529/verify.py) || die "the shared updater source check failed"
  log "$TARGET: 6529 AI $VERSION, staging in $STAGE"
  rm -rf "$STAGE"
  mkdir -p "$STAGE" "$WORK" "$CACHE"
  build_engines
  build_service
  install_kubo
  case "$TARGET" in linux-*) install_gvisor ;; macos-*) install_vm && install_mlx ;; windows-*) install_windows_vm ;; esac
  case "$TARGET" in *-cuda) install_cuda_libs ;; esac
  stage_licenses
  stage_configs
  "$PY" -I "$(native "$REPO/deploy/release/release.py")" deps --target "$TARGET" --stage "$(native "$STAGE")"
  "$PY" -I "$(native "$REPO/deploy/release/release.py")" info --target "$TARGET" --stage "$(native "$STAGE")" \
    --kubo "$(cat "$WORK/kubo-$TARGET.release")" --gvisor "$(cat "$WORK/gvisor-$TARGET.release" 2>/dev/null)"
  case "$TARGET" in macos-*) check_signable ;; esac
  log "$TARGET: staged in $STAGE"
}

main
