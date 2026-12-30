#!/usr/bin/env bash
# Sets up the 6529 AI demo on one AWS GPU instance. It builds the pinned
# engines with CUDA and 6529-ai from this repository, fetches the pinned
# models and checks every hash, then runs 6529-ai as one service: it starts
# the engines and puts one OpenAI-compatible API and the chat page on
# 127.0.0.1:8000, loopback only: reach it through an SSM port-forwarding
# session (deploy/aws/README.md). With the IPFS offer on, Kubo also listens
# on port 4001 on every address, for IPFS peers, which launch.sh lets in
# from NETWORK_CIDR when [network] is on too. Kubo's RPC API stays on
# 127.0.0.1 and takes only the secret the service keeps in
# $DATA/keys/kubo-api.secret, which only the service's user and root read.
#
# When the config turns on the IPFS, VM or hosting offer, it also installs
# the pinned Kubo, gVisor or Firecracker release from pins/binaries.tsv,
# checked by SHA-256, and the host tools sessions need. For Firecracker it
# builds the guest kernel and image with deploy/guest/build.sh. When it
# names vllm under [engines], deploy/release/linux/vllm-install.sh puts
# the wheels pins/vllm.tsv pins in $DATA/vllm, as the CUDA packages do in
# /opt/6529-ai/vllm.
#
# The service runs a copy of the config, <config>.run.toml beside it, with
# the values launch.sh passes filled in by run-config.py: the network's
# peers, the addresses others reach this computer at, and the registry.
# With [network] on and TEST_WALLET not 0, it links this computer's
# serving key to a test account whose secret it makes and keeps in
# $DATA/secrets, so the computer serves on the network with no wallet.
#
# Run it as root from a copy of this repository's source, on Ubuntu 24.04 with the
# NVIDIA driver and the CUDA toolkit installed (the AWS Deep Learning Base GPU
# AMI has both):
#
#   sudo deploy/aws/bootstrap.sh
#
# It is safe to run again: files whose hashes already match are kept, and an
# engine is rebuilt only when its pinned commit changes.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DATA="${DATA:-/opt/6529-ai}"
JOBS="${JOBS:-$(nproc)}"
# GPU=none builds the engines without CUDA, for a test on a CPU-only machine.
GPU="${GPU:-cuda}"
# The service's config. With the demo's config, this script fetches the
# models itself while it builds; with another, 6529-ai fetches them.
CONFIG="${CONFIG:-$REPO/deploy/aws/6529-ai.toml}"
case "$CONFIG" in /*) ;; *) CONFIG="$REPO/$CONFIG" ;; esac
export PATH="/usr/local/cuda/bin:$PATH"

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# A file passes when its size and SHA-256 match the pin.
matches() { # file sha256 bytes
  [ -f "$1" ] && [ "$(stat -c %s "$1")" = "$3" ] && echo "$2  $1" | sha256sum -c --quiet --status
}

# --- Disk: the instance-store NVMe drives, striped, mounted at $DATA. -------
mount_data() {
  if mountpoint -q "$DATA"; then return; fi
  mapfile -t disks < <(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1}')
  mkdir -p "$DATA"
  if [ "${#disks[@]}" -eq 0 ]; then
    log "no instance-store drives; using the root volume for $DATA"
    return
  fi
  # An image that set the drives up already keeps them: AWS's Deep Learning
  # AMIs join them with LVM at /opt/dlami/nvme. 6529-ai takes a folder there.
  local used
  used=$(lsblk -nro MOUNTPOINT "${disks[0]}" | grep -m1 '^/' || true)
  if [ -n "$used" ]; then
    mkdir -p "$used/6529-ai"
    mount --bind "$used/6529-ai" "$DATA"
    log "the instance-store drives are mounted at $used already; $DATA is $used/6529-ai ($(df -h --output=size "$DATA" | tail -1 | tr -d ' '))"
    return
  fi
  local dev="${disks[0]}"
  if [ "${#disks[@]}" -gt 1 ]; then
    dev=/dev/md0
    [ -e "$dev" ] || mdadm --create "$dev" --run --level=0 --raid-devices="${#disks[@]}" "${disks[@]}"
  fi
  blkid "$dev" >/dev/null 2>&1 || mkfs.xfs -f -q "$dev"
  mount "$dev" "$DATA"
  log "mounted ${#disks[@]} instance-store drive(s) at $DATA ($(df -h --output=size "$DATA" | tail -1 | tr -d ' '))"
}

# --- What the config turns on, read with Python's TOML reader (3.11+). --------
offer_on() { # offer -> true when [offers.<offer>] has enabled = true
  python3 -I -c 'import sys, tomllib
o = tomllib.load(open(sys.argv[1], "rb")).get("offers", {}).get(sys.argv[2], {})
sys.exit(0 if o.get("enabled") else 1)' "$CONFIG" "$1"
}

offer_backend() { # offer -> its backend when it is on, else nothing
  python3 -I -c 'import sys, tomllib
o = tomllib.load(open(sys.argv[1], "rb")).get("offers", {}).get(sys.argv[2], {})
print(o.get("backend", "") if o.get("enabled") else "")' "$CONFIG" "$1"
}

host_offers_on() { offer_on vm || offer_on hosting; }

vllm_on() { # whether [engines] names a vllm program
  python3 -I -c 'import sys, tomllib
sys.exit(0 if tomllib.load(open(sys.argv[1], "rb")).get("engines", {}).get("vllm") else 1)' "$CONFIG"
}

# The stand-in gateway's port, when [registry] gateways lists it: the
# index and manifests of pins/registry/ before 6529's origin holds them.
standin_port() {
  python3 -I -c 'import sys, tomllib
for g in tomllib.load(open(sys.argv[1], "rb")).get("registry", {}).get("gateways", []):
    if g.startswith("http://127.0.0.1:"):
        print(g.rsplit(":", 1)[1].strip("/"))
        break' "$CONFIG"
}

network_on() { # whether [network] has enabled = true
  python3 -I -c 'import sys, tomllib
sys.exit(0 if tomllib.load(open(sys.argv[1], "rb")).get("network", {}).get("enabled") else 1)' "$CONFIG"
}

# --- The config the service runs: the committed one, with the launch's values. --
announce_addrs() { # this computer's public and private IPv4, from EC2's metadata service, as multiaddrs
  local token ip out=""
  token=$(curl -fsS -m 5 -X PUT http://169.254.169.254/latest/api/token \
    -H 'X-aws-ec2-metadata-token-ttl-seconds: 300' 2>/dev/null) || return 0
  for what in public-ipv4 local-ipv4; do
    ip=$(curl -fsS -m 5 -H "X-aws-ec2-metadata-token: $token" "http://169.254.169.254/latest/meta-data/$what" 2>/dev/null) || continue
    [[ $ip =~ ^[0-9]+(\.[0-9]+){3}$ ]] && out+="/ip4/$ip/tcp/4529 /ip4/$ip/udp/4529/quic-v1 "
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

served_demo_models() { # the models the config serves, when it uses deploy/aws/demo-catalog.toml
  python3 -I -c 'import sys, tomllib, pathlib
c = tomllib.load(open(sys.argv[1], "rb"))
if pathlib.Path(c.get("catalog", "")).name == "demo-catalog.toml":
    print("\n".join(s["model"] for s in c.get("serve", []) if "url" not in s))' "$CONFIG"
}
gvisor_on() { [ "$(offer_backend vm)" = gvisor ] || [ "$(offer_backend hosting)" = gvisor ]; }
firecracker_on() { [ "$(offer_backend vm)" = firecracker ] || [ "$(offer_backend hosting)" = firecracker ]; }

# --- Packages. ----------------------------------------------------------------
install_packages() {
  log "installing build tools"
  local extra=()
  # Sessions need network namespaces, a firewall and ext4 workspaces; the
  # smoke test boots a busybox image in gVisor, whose release is a bzip2
  # archive; deploy/guest/build.sh makes Firecracker's image from Debian.
  host_offers_on && extra+=(iproute2 nftables e2fsprogs)
  gvisor_on && extra+=(bzip2 busybox-static)
  firecracker_on && extra+=(mmdebstrap debian-archive-keyring)
  vllm_on && extra+=(python3.12-venv python3.12-dev)
  apt-get update -q
  DEBIAN_FRONTEND=noninteractive apt-get install -yq \
    build-essential cmake ninja-build pkg-config libssl-dev aria2 mdadm xfsprogs curl ca-certificates ffmpeg \
    "${extra[@]}" >/dev/null
  [ "$GPU" = none ] && return
  command -v nvcc >/dev/null || die "nvcc not found: this script needs the CUDA toolkit (use the Deep Learning Base GPU AMI)"
  nvidia-smi -L >/dev/null || die "nvidia-smi failed: no NVIDIA driver or GPU"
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
  rm -rf "$2"; mkdir -p "$2"
  tar -xzf "$1" -C "$2" --strip-components=1 --no-same-owner
}

build_engine() { # name cmake-target cmake-flags...
  local name=$1 target=$2; shift 2
  local commit src="$DATA/src/$name"
  commit=$(engine_pin "$name" | cut -d' ' -f1)
  if [ -x "$src/build/bin/$target" ] && [ "$(cat "$src/.commit" 2>/dev/null)" = "$commit" ]; then
    log "$name: already built at ${commit:0:10}"
    return
  fi
  log "$name: building $target at ${commit:0:10}"
  local cuda_arch=()
  [ "$GPU" = none ] || cuda_arch=(-DCMAKE_CUDA_ARCHITECTURES=native)
  local archive
  archive=$(fetch_engine "$name")
  unpack "$archive" "$src"
  if [ "$name" = stable-diffusion.cpp ]; then
    # GitHub's archives leave submodules out; ggml has its own pin.
    archive=$(fetch_engine stable-diffusion.cpp-ggml)
    unpack "$archive" "$src/ggml"
  fi
  cmake -S "$src" -B "$src/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    "${cuda_arch[@]}" "$@" >"$src/cmake.log"
  cmake --build "$src/build" --target "$target" -j "$JOBS" >"$src/build.log" \
    || die "$name: build failed; see $src/build.log"
  echo "$commit" >"$src/.commit"
}

build_engines() {
  local cuda=ON
  [ "$GPU" = none ] && cuda=OFF
  # LLAMA_USE_PREBUILT_UI=OFF: else llama.cpp's build downloads the latest
  # web UI from Hugging Face, unpinned, into llama-server.
  build_engine llama.cpp llama-server -DGGML_CUDA=$cuda -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF
  build_engine whisper.cpp whisper-server -DGGML_CUDA=$cuda -DWHISPER_BUILD_TESTS=OFF
  # SD_CUDA_CUTLASS_PATH empty: CUTLASS is a git submodule, missing from the
  # pinned source archive, and stable-diffusion.cpp builds without it.
  build_engine stable-diffusion.cpp sd-server -DSD_CUDA=$cuda -DSD_CUDA_CUTLASS_PATH= \
    -DSD_SERVER_BUILD_FRONTEND=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF
}

# --- Models: deploy/aws/demo-models.tsv, every file checked by SHA-256. -------
fetch_models() { # an awk condition on the model name ($1), such as '$1 !~ /^deepseek/'
  local cond=$1 tsv="$REPO/deploy/aws/demo-models.tsv" list
  list=$(mktemp)
  awk -F'\t' -v dir="$DATA/models" "NR > 1 && ($cond) {
      n = split(\$2, part, \"/\")
      printf \"%s\n  dir=%s/%s\n  out=%s\n  checksum=sha-256=%s\n\", \$5, dir, \$1, part[n], \$6
    }" "$tsv" >"$list"
  log "fetching $(awk -F'\t' "NR > 1 && ($cond) {s += \$7} END {printf \"%.0f GB\", s / 1e9}" "$tsv") of models"
  aria2c -q -i "$list" -j 4 -x 16 -s 16 -k 64M --file-allocation=none \
    --check-integrity=true --continue=true --auto-file-renaming=false \
    --summary-interval=0 --console-log-level=warn \
    || die "a model download failed or its SHA-256 differed; run the script again to resume"
  awk -F'\t' "NR > 1 && ($cond) {print \$1, \$2, \$7}" "$tsv" | while read -r model file bytes; do
    [ "$(stat -c %s "$DATA/models/$model/$(basename "$file")")" = "$bytes" ] \
      || die "$model/$(basename "$file"): size differs from the pin"
  done
  chmod -R a+rX,go-w "$DATA/models"
  rm -f "$list"
}

# --- 6529-ai: built from this repository with the toolchain it pins. --------------
build_service() {
  export RUSTUP_HOME="$DATA/rust/rustup" CARGO_HOME="$DATA/rust/cargo"
  export PATH="$CARGO_HOME/bin:$PATH"
  if ! command -v rustup >/dev/null; then
    log "installing rustup"
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain none
  fi
  rustup toolchain install "$(awk -F'"' '/^channel/ {print $2}' "$REPO/rust-toolchain.toml")" --profile minimal >/dev/null
  log "building 6529-ai"
  (cd "$REPO" && cargo build --release --locked -p ai-service -p ai-cli --features ai-cli/test-wallet -j "$JOBS" >"$DATA/cargo-build.log" 2>&1) \
    || die "6529-ai build failed; see $DATA/cargo-build.log"
  install -d "$DATA/bin"
  install -m 755 "$REPO/target/release/6529-ai" "$REPO/target/release/6529-ai-cli" "$DATA/bin/"
}

# --- Kubo, gVisor and Firecracker: release archives checked against pins/binaries.tsv.
binary_pin() { # name -> "release url mirror sha256 bytes program"
  awk -F'\t' -v n="$1" '$1 == n {print $4, $5, $6, $7, $8, $10}' "$REPO/pins/binaries.tsv"
}

install_binary() { # name -> the pinned release, unpacked in $DATA/bin/<name>
  local name=$1 row=$1 release url mirror sha bytes program dest archive u tmp
  # A row's name alone is the x86_64 release; another architecture's row
  # adds it, as kubo-aarch64.
  [ "$(uname -m)" = x86_64 ] || row="$name-$(uname -m)"
  read -r release url mirror sha bytes program < <(binary_pin "$row")
  [ -n "${sha:-}" ] || die "pins/binaries.tsv has no row $row, for $name on $(uname -m)"
  dest="$DATA/bin/$name"
  if [ "$(cat "$dest/.release" 2>/dev/null)" = "$release" ] && [ -x "$dest/$(basename "$program")" ]; then
    log "$name: $release already installed"
    return
  fi
  archive="$DATA/cache/$name/$(basename "$url")"
  mkdir -p "$(dirname "$archive")"
  # The mirror serves the same release; only the hash decides. It goes
  # first: Kubo's mirror is its GitHub release, and on 14 November 2026
  # dist.ipfs.tech timed out from AWS, about 2 minutes before the mirror
  # was tried.
  for u in "$mirror" "$url"; do
    matches "$archive" "$sha" "$bytes" && break
    [ "$u" = - ] && continue
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 3 -o "$archive.part" "$u" && mv "$archive.part" "$archive" \
      || log "$name: no download from $u"
  done
  matches "$archive" "$sha" "$bytes" || die "$name: the archive's size or SHA-256 differs from pins/binaries.tsv"
  log "$name: installing $release"
  tmp=$(mktemp -d)
  tar -xf "$archive" -C "$tmp" --no-same-owner
  rm -rf "$dest"
  mkdir -p "$dest"
  # Kubo's archive holds kubo/ipfs; gVisor's holds runsc and its helpers
  # in gvisor-bin/ beside it, which runsc looks for next to itself;
  # Firecracker's holds its program and tools in one folder.
  cp -a "$tmp/$(dirname "$program")/." "$dest/"
  rm -rf "$tmp"
  [ -x "$dest/$(basename "$program")" ] || die "$name: $program is not in the archive"
  echo "$release" >"$dest/.release"
  chmod -R a+rX,go-w "$dest"
}

# A busybox root filesystem for the smoke test's gVisor session: sh, wget
# and the few tools ai-host's sessions use. Agents' own images come by
# digest later.
make_test_image() {
  local image="$DATA/host/images/busybox"
  [ -x "$image/bin/busybox" ] && return
  log "making the smoke test's busybox image"
  rm -rf "$image"
  mkdir -p "$image"/{bin,etc,proc,dev,sys,tmp,workspace}
  install -m 755 /bin/busybox "$image/bin/busybox"
  for tool in sh cat echo env ls mkdir rm sleep sync tar true false wget; do
    ln -sf busybox "$image/bin/$tool"
  done
  printf 'root:x:0:0:root:/root:/bin/sh\nagent:x:1000:1000:agent:/workspace:/bin/sh\n' >"$image/etc/passwd"
  printf 'root:x:0:\nagent:x:1000:\n' >"$image/etc/group"
}

# The kernel and root file system Firecracker sessions boot, built from the
# inputs in pins/guest.tsv, where firecracker-test.toml looks for them.
make_guest_image() {
  # install_service gives host/ to the service user. The guest guard
  # needs root to own the build folders and their parents on every run.
  # Leave older host/guest and cache/guest trees in place for inspection.
  local out="$DATA/cache/guest-build"
  log "building the Firecracker guest's kernel and image"
  WORK="$out/work" "$REPO/deploy/guest/build.sh" "$out" >"$DATA/guest-build.log" 2>&1 \
    || die "guest build failed. Leave $out in place for inspection and see $DATA/guest-build.log"
  install -d "$DATA/host/kernels" "$DATA/host/images"
  install -m 644 "$out/vmlinux" "$DATA/host/kernels/vmlinux"
  install -m 644 "$out/rootfs.ext4" "$DATA/host/images/ai6529-guest.ext4"
  grep -E '/(vmlinux|rootfs[.]ext4)  ' "$DATA/guest-build.log" | while read -r line; do log "guest: $line"; done
}

install_offer_programs() {
  offer_on ipfs && install_binary kubo
  if gvisor_on; then
    install_binary gvisor
    make_test_image
  fi
  if firecracker_on; then
    install_binary firecracker
    # The release names its programs by version; the config names them
    # firecracker and, beside it, jailer.
    fc=$(basename "$(binary_pin firecracker | cut -d' ' -f6)")
    ln -sfn "$fc" "$DATA/bin/firecracker/firecracker"
    ln -sfn "jailer${fc#firecracker}" "$DATA/bin/firecracker/jailer"
    make_guest_image
  fi
  return 0
}

# --- vLLM: the pinned wheels, in a Python environment of its own. --------------------
install_vllm() {
  vllm_on || return 0
  log "installing vLLM from pins/vllm.tsv"
  APP="$DATA" CONF="" PINS="$REPO/pins/vllm.tsv" "$REPO/deploy/release/linux/vllm-install.sh" \
    >"$DATA/vllm-install.log" 2>&1 || die "the vLLM install failed; see $DATA/vllm-install.log"
  tail -n 1 "$DATA/vllm-install.log"
}

start_standin() {
  local port
  port=$(standin_port)
  [ -n "$port" ] || return 0
  systemctl stop registry-standin.service 2>/dev/null || true
  systemd-run --unit=registry-standin --property=DynamicUser=yes \
    python3 -I "$REPO/deploy/aws/registry-standin.py" "$REPO/pins/registry" "$port" >/dev/null
  log "the stand-in gateway serves pins/registry/ on 127.0.0.1:$port"
}

# --- One service: 6529-ai runs the engines, the offers and the API. ---------------
install_service() {
  install -d -o ai -g ai "$DATA/run" "$DATA/db" "$DATA/logs" "$DATA/models" "$DATA/ipfs" "$DATA/host" \
    "$DATA/registry" "$DATA/account"
  install -d -o ai -g ai -m 700 "$DATA/keys"
  chown -R ai:ai "$DATA/models"
  # The service also keeps served.json and offers.json in the data folder
  # itself. Its group may add files there, and the sticky bit stops it from
  # renaming or deleting root's: bin/, src/ and the cache.
  chown root:ai "$DATA"
  chmod 1775 "$DATA"
  local user=ai protect=strict
  if host_offers_on; then
    # The VM and hosting offers set up network namespaces, a firewall and
    # loop mounts, run runsc, and set file owners when they restore a
    # checkpoint: all need root. ai-host keeps all of those commands but
    # runsc in one module, crates/ai-host/src/privileged.rs.
    user=root
    protect=full
  fi
  cat >/etc/systemd/system/6529-ai.service <<EOF
[Unit]
Description=6529 AI: the engines and one OpenAI-compatible API
After=network-online.target
Wants=network-online.target

[Service]
User=$user
Group=$user
ExecStart=$DATA/bin/6529-ai --config $CONFIG
Restart=on-failure
RestartSec=10
LimitNOFILE=65536
NoNewPrivileges=yes
ProtectSystem=$protect
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=$DATA

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl enable --now 6529-ai.service
  # So 6529-ai-cli finds the service's data folder in any shell on the box.
  printf 'export AI_6529_DATA=%s\nexport PATH="%s/bin:$PATH"\n' "$DATA" "$DATA" >/etc/profile.d/6529-ai.sh
}

# --- A test account for the network: no wallet signs on a test machine. -------
link_test_wallet() {
  [ "${TEST_WALLET:-1}" != 0 ] && network_on || return 0
  local key="$DATA/secrets/test-wallet.key"
  install -d -m 700 "$DATA/secrets"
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
mount_data
install_packages
id ai >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin ai

# With the demo's catalog, every model the config serves but DeepSeek
# downloads while the engines and 6529-ai build. 6529-ai serves what is
# ready and fetches DeepSeek's 501 GB itself, so the other models answer
# first. With another catalog, 6529-ai fetches every model itself.
first=""
served=$(served_demo_models)
want=$(grep -v '^deepseek' <<<"$served" | paste -sd'|' - || true)
if [ -n "$want" ]; then
  fetch_models '$1 ~ /^('"$want"')$/' &
  first=$!
fi
build_engines
build_service
install_offer_programs
install_vllm
[ -z "$first" ] || wait "$first" || die "the first model downloads failed"
start_standin
install_service
log "6529-ai started: the API and the chat page on 127.0.0.1:8000"
link_test_wallet
if grep -q '^deepseek' <<<"$served"; then log "DeepSeek follows as 6529-ai downloads it"; fi
log "status: systemctl status 6529-ai   logs: journalctl -u 6529-ai -f   test: $REPO/deploy/aws/smoke-test.sh"
