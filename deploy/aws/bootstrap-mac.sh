#!/usr/bin/env bash
# Sets up 6529 AI on an EC2 Mac (mac-m4pro.metal and the other Apple
# silicon types, on AWS's macOS image). It builds the engines from the
# commits pinned in pins/engines.tsv with Metal, and 6529-ai from this
# repository, then runs 6529-ai as a launchd daemon that downloads its
# models and puts the API on 127.0.0.1:8000. MLX is not built: the service
# has no MLX engine, though pins/engines.tsv records its sources.
#
# Run it as root from a copy of this repository's source; launch.sh's
# startup script does. It needs the Xcode command line tools and Homebrew,
# which AWS's macOS images carry, and installs CMake, Ninja, pkg-config,
# OpenSSL and ffmpeg with Homebrew as the image's user:
#
#   sudo deploy/aws/bootstrap-mac.sh
#
# As bootstrap.sh does on Linux, it runs a copy of the config with the
# launch's values (run-config.py), and with [network] on links this
# computer's serving key to a test account unless TEST_WALLET=0.
#
# It is safe to run again: an archive whose hash matches is kept, and an
# engine is rebuilt only when its pinned commit changes. It keeps to the
# bash 3.2 that macOS ships.
set -euo pipefail
[ "$(id -u)" = 0 ] || exec sudo -E "$0" "$@"

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DATA="${DATA:-/opt/6529-ai}"
JOBS="${JOBS:-$(sysctl -n hw.ncpu)}"
CONFIG="${CONFIG:-$REPO/deploy/aws/mac-test.toml}"
case "$CONFIG" in /*) ;; *) CONFIG="$REPO/$CONFIG" ;; esac
# The image's own user runs Homebrew, which refuses root, and the service.
RUN_AS="${RUN_AS:-ec2-user}"
BREW="${BREW:-/opt/homebrew/bin/brew}"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# A file passes when its size and SHA-256 match the pin.
matches() { # file sha256 bytes
  [ -f "$1" ] && [ "$(stat -f %z "$1")" = "$3" ] && [ "$(shasum -a 256 "$1" | cut -d' ' -f1)" = "$2" ]
}

offer_on() { # name -> whether [offers.<name>] has enabled = true
  awk -v t="[offers.$1]" '/^\[/ {s = $0} s == t && /^enabled[[:space:]]*=[[:space:]]*true/ {f = 1} END {exit !f}' "$CONFIG"
}

network_on() { # whether [network] has enabled = true
  awk '/^\[/ {t = $0} t == "[network]" && /^enabled[[:space:]]*=[[:space:]]*true/ {f = 1} END {exit !f}' "$CONFIG"
}

# --- The disk: the APFS container grows to the whole EBS volume. --------------
# AWS's guide for EC2 Macs runs these steps after a larger root volume.
grow_disk() {
  local disk container
  disk=$(diskutil list physical external | awk 'NR == 1 {print $1}')
  container=$(diskutil list physical external | awk '/Apple_APFS/ {print $NF; exit}')
  if [ -z "$disk" ] || [ -z "$container" ]; then
    log "no external APFS container to grow"
    return 0
  fi
  yes | diskutil repairDisk "$disk" >/dev/null 2>&1 || true
  if diskutil apfs resizeContainer "$container" 0 >/dev/null 2>&1; then
    log "the APFS container $container takes the whole volume: $(df -h / | awk 'NR == 2 {print $2}')"
  else
    log "could not grow $container; the disk stays $(df -h / | awk 'NR == 2 {print $2}')"
  fi
}

# --- The config the service runs: the committed one, with the launch's values. --
announce_addrs() { # this computer's public and private IPv4, from EC2's metadata service, as multiaddrs
  local token ip out=""
  token=$(curl -fsS -m 5 -X PUT http://169.254.169.254/latest/api/token \
    -H 'X-aws-ec2-metadata-token-ttl-seconds: 300' 2>/dev/null) || return 0
  for what in public-ipv4 local-ipv4; do
    ip=$(curl -fsS -m 5 -H "X-aws-ec2-metadata-token: $token" "http://169.254.169.254/latest/meta-data/$what" 2>/dev/null) || continue
    case "$ip" in *[!0-9.]* | "") continue ;; esac
    out="$out/ip4/$ip/tcp/4529 /ip4/$ip/udp/4529/quic-v1 "
  done
  echo "$out"
}

write_run_config() {
  local out="${CONFIG%.toml}.run.toml"
  if network_on && [ -z "${ANNOUNCE:-}" ]; then
    ANNOUNCE=$(announce_addrs)
  fi
  ANNOUNCE="${ANNOUNCE:-}" python3 -I "$REPO/deploy/aws/run-config.py" "$CONFIG" "$out" \
    || die "the launch's values don't fit $CONFIG; see the line above"
  CONFIG="$out"
}

# --- Tools. -------------------------------------------------------------------
install_tools() {
  xcode-select -p >/dev/null 2>&1 \
    || die "the Xcode command line tools are missing: install them with xcode-select --install"
  [ -x "$BREW" ] || die "Homebrew is not at $BREW: install it, or set BREW to where it is"
  log "installing build tools with Homebrew"
  # Homebrew wants a working folder its user can read.
  (cd / && sudo -u "$RUN_AS" "$BREW" install --quiet cmake ninja pkg-config openssl@3 ffmpeg >/dev/null)
}

# --- Engines: fetched by commit, checked against pins/engines.tsv, built. -----
engine_pin() { # name -> "commit url sha256 bytes"
  awk -F'\t' -v n="$1" '$1 == n {print $5, $6, $7, $8}' "$REPO/pins/engines.tsv"
}

fetch_engine() { # name -> path of the checked archive
  local name=$1 commit url sha bytes dest
  read -r commit url sha bytes < <(engine_pin "$name")
  [ -n "${sha:-}" ] || die "pins/engines.tsv has no hash for $name"
  dest="$DATA/cache/$name/$name-$commit.tar.gz"
  if ! matches "$dest" "$sha" "$bytes"; then
    mkdir -p "$(dirname "$dest")"
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 3 -o "$dest.part" "$url"
    mv "$dest.part" "$dest"
    matches "$dest" "$sha" "$bytes" || die "$name: the archive's size or SHA-256 differs from pins/engines.tsv"
  fi
  echo "$dest"
}

unpack() { # archive dir
  rm -rf "$2"
  mkdir -p "$2"
  tar -xzf "$1" -C "$2" --strip-components=1 --no-same-owner
}

build_engine() { # name cmake-target cmake-flags...
  local name=$1 target=$2 commit archive src
  shift 2
  src="$DATA/src/$name"
  commit=$(engine_pin "$name" | cut -d' ' -f1)
  if [ -x "$src/build/bin/$target" ] && [ "$(cat "$src/.commit" 2>/dev/null)" = "$commit" ]; then
    log "$name: already built at $(printf %.10s "$commit")"
    return
  fi
  log "$name: building $target at $(printf %.10s "$commit") with Metal"
  archive=$(fetch_engine "$name")
  unpack "$archive" "$src"
  if [ "$name" = stable-diffusion.cpp ]; then
    # GitHub's archives leave submodules out; ggml has its own pin.
    archive=$(fetch_engine stable-diffusion.cpp-ggml)
    unpack "$archive" "$src/ggml"
  fi
  # The Metal shaders go into the program, so it needs no Xcode at run time.
  cmake -S "$src" -B "$src/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DGGML_METAL_EMBED_LIBRARY=ON \
    -DOPENSSL_ROOT_DIR="$(sudo -u "$RUN_AS" "$BREW" --prefix openssl@3)" "$@" >"$src/cmake.log"
  cmake --build "$src/build" --target "$target" -j "$JOBS" >"$src/build.log" \
    || die "$name: build failed; see $src/build.log"
  echo "$commit" >"$src/.commit"
}

build_engines() {
  # LLAMA_USE_PREBUILT_UI=OFF: else llama.cpp's build downloads the latest
  # web UI from Hugging Face, unpinned, into llama-server.
  build_engine llama.cpp llama-server -DGGML_METAL=ON -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF
  build_engine whisper.cpp whisper-server -DGGML_METAL=ON -DWHISPER_BUILD_TESTS=OFF
  build_engine stable-diffusion.cpp sd-server -DSD_METAL=ON \
    -DSD_SERVER_BUILD_FRONTEND=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF
}

# --- Kubo: the release archive pinned in pins/binaries.tsv for macOS. ----------
install_kubo() {
  local release url mirror sha bytes program dest archive u tmp
  read -r release url mirror sha bytes program < <(awk -F'\t' '$1 == "kubo-darwin-arm64" {print $4, $5, $6, $7, $8, $10}' "$REPO/pins/binaries.tsv")
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row kubo-darwin-arm64"
  dest="$DATA/bin/kubo"
  if [ "$(cat "$dest/.release" 2>/dev/null)" = "$release" ] && [ -x "$dest/ipfs" ]; then
    log "kubo: $release already installed"
    return
  fi
  archive="$DATA/cache/kubo/$(basename "$url")"
  mkdir -p "$(dirname "$archive")"
  # The GitHub release goes first, as in bootstrap.sh: dist.ipfs.tech
  # timed out from AWS on 14 November 2026. Only the hash decides.
  for u in "$mirror" "$url"; do
    matches "$archive" "$sha" "$bytes" && break
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 3 -o "$archive.part" "$u" && mv "$archive.part" "$archive" \
      || log "kubo: no download from $u"
  done
  matches "$archive" "$sha" "$bytes" || die "kubo: the archive's size or SHA-256 differs from pins/binaries.tsv"
  log "kubo: installing $release"
  tmp=$(mktemp -d)
  tar -xzf "$archive" -C "$tmp" --no-same-owner
  rm -rf "$dest"
  mkdir -p "$dest"
  cp -a "$tmp/$(dirname "$program")/." "$dest/"
  rm -rf "$tmp"
  [ -x "$dest/ipfs" ] || die "kubo: $program is not in the archive"
  echo "$release" >"$dest/.release"
  chmod -R a+rX,go-w "$dest"
}

# --- 6529-ai: built from this repository with the toolchain it pins. --------------
build_service() {
  export RUSTUP_HOME="$DATA/rust/rustup" CARGO_HOME="$DATA/rust/cargo"
  export PATH="$CARGO_HOME/bin:$PATH"
  if ! command -v rustup >/dev/null; then
    log "installing rustup"
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 https://sh.rustup.rs \
      | sh -s -- -y -q --profile minimal --default-toolchain none
  fi
  rustup toolchain install "$(awk -F'"' '/^channel/ {print $2}' "$REPO/rust-toolchain.toml")" --profile minimal >/dev/null
  log "building 6529-ai"
  (cd "$REPO" && cargo build --release --locked -p ai-service -p ai-cli --features ai-cli/test-wallet -j "$JOBS" >"$DATA/cargo-build.log" 2>&1) \
    || die "6529-ai build failed; see $DATA/cargo-build.log"
  mkdir -p "$DATA/bin"
  install -m 755 "$REPO/target/release/6529-ai" "$REPO/target/release/6529-ai-cli" "$DATA/bin/"
}

# --- One service: a launchd daemon. ---------------------------------------------
install_service() {
  local d group
  group=$(id -gn "$RUN_AS")
  for d in run db logs models registry account ipfs; do
    mkdir -p "$DATA/$d"
    chown "$RUN_AS:$group" "$DATA/$d"
  done
  mkdir -p "$DATA/keys"
  chown "$RUN_AS:$group" "$DATA/keys"
  chmod 700 "$DATA/keys"
  # The service keeps served.json and offers.json in the data folder itself.
  # Its group may add files there, and the sticky bit stops it from
  # renaming or deleting root's: bin/, src/ and the cache.
  chown "root:$group" "$DATA"
  chmod 1775 "$DATA"
  # whisper-server's --convert runs Homebrew's ffmpeg.
  cat >/Library/LaunchDaemons/6529-ai.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>Label</key><string>6529-ai</string>
  <key>ProgramArguments</key>
  <array><string>$DATA/bin/6529-ai</string><string>--config</string><string>$CONFIG</string></array>
  <key>UserName</key><string>$RUN_AS</string>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$DATA/logs/6529-ai.log</string>
  <key>StandardErrorPath</key><string>$DATA/logs/6529-ai.log</string>
</dict>
</plist>
EOF
  launchctl bootout system/6529-ai >/dev/null 2>&1 || true
  launchctl bootstrap system /Library/LaunchDaemons/6529-ai.plist
}

# --- A test account for the network: no wallet signs on a test machine. -------
link_test_wallet() {
  [ "${TEST_WALLET:-1}" != 0 ] && network_on || return 0
  local key="$DATA/secrets/test-wallet.key"
  mkdir -p "$DATA/secrets"
  chmod 700 "$DATA/secrets"
  if [ ! -s "$key" ]; then
    (umask 077 && python3 -I -c 'import secrets; print(secrets.token_hex(32))' >"$key")
  fi
  for _ in $(seq 1 60); do
    [ -s "$DATA/run/api.json" ] && break
    sleep 2
  done
  if "$DATA/bin/6529-ai-cli" --data "$DATA" account link-test-wallet "$key"; then
    log "this computer serves on the network for its test account within 15 seconds"
  else
    log "linking the test account failed; the network section of the smoke test will say why"
  fi
}

write_run_config
grow_disk
install_tools
build_engines
offer_on ipfs && install_kubo
build_service
install_service
log "6529-ai started: the API and the chat page on 127.0.0.1:8000; it downloads its models now"
link_test_wallet
log "logs: $DATA/logs/6529-ai.log   test: sudo $REPO/deploy/aws/smoke-test.sh"
