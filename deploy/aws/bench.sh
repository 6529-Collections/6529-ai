#!/bin/bash
# Runs the benchmark of docs/benchmarks.md on a fresh Ubuntu machine, as
# root: installs a published 6529 AI release from 6529.io, builds this
# repository's command line, and runs `6529-ai-cli bench` against the
# installed service with the minute of audio the page uses.
#
#   sudo VERSION=0.1.0-rc.7 SRC=/path/to/6529-ai deploy/aws/bench.sh
#
# Environment, all optional:
#   VERSION   the release to install; 0.1.0-rc.7 unless set
#   SRC       this repository's source; the folder above this script
#   OUT       the bench's JSON file; bench-<instance type>-<date>.json in
#             WORK unless set
#   WORK      the folder for downloads; /var/tmp/6529-ai-bench unless set
#   SESSIONS  0 skips sessions; else the sandbox helper and the VM offer
#             are turned on first
#   BENCH     more options for `6529-ai-cli bench`, such as "--skip image"
#   CLI       a 6529-ai-cli built from this repository already, so the
#             script builds none
#
# The release list is checked against the release keys built into the
# command line before its hashes are used, and the package against the
# list's SHA-256 before it installs. The whisper.cpp archive that holds
# the audio is checked against pins/engines.tsv.
set -euo pipefail

VERSION="${VERSION:-0.1.0-rc.7}"
SRC="${SRC:-$(cd "$(dirname "$0")/../.." && pwd)}"
WORK="${WORK:-/var/tmp/6529-ai-bench}"
SESSIONS="${SESSIONS:-1}"
BENCH="${BENCH:-}"
DATA=/var/lib/6529-ai
SITE=https://6529.io/ai

log() { printf '%s bench.sh: %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { log "$*"; exit 1; }
[ "$(id -u)" = 0 ] || die "run it as root: it installs a package"
[ -f "$SRC/Cargo.toml" ] || die "no repository at $SRC; set SRC"
mkdir -p "$WORK"
cd "$WORK"

log "installing the build tools"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/dev/null
apt-get install -y -q curl ca-certificates build-essential pkg-config python3 ffmpeg acl >/dev/null

if [ -z "${CLI:-}" ]; then
  if ! command -v cargo >/dev/null 2>&1 && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    log "installing rustup; the build takes the toolchain rust-toolchain.toml pins"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none >/dev/null
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
  log "building 6529-ai-cli from $SRC"
  commit=$(git -C "$SRC" rev-parse --short=12 HEAD 2>/dev/null || cat "$SRC/.commit" 2>/dev/null || echo unknown)
  (cd "$SRC" && AI_6529_BENCH_COMMIT="$commit" cargo build --release --locked -p ai-cli)
  CLI="$SRC/target/release/6529-ai-cli"
fi
[ -x "$CLI" ] || die "no command line at $CLI"

log "checking 6529's release list"
curl -fsSLo releases.json "$SITE/releases.json"
curl -fsSLo releases.json.sig "$SITE/releases.json.sig"
"$CLI" update check --feed "$WORK/releases.json" || die "the release list failed its check"

case "$(dpkg --print-architecture)" in
  amd64 | arm64) arch=$(dpkg --print-architecture) ;;
  *) die "no 6529 AI package for $(dpkg --print-architecture)" ;;
esac
pkg="6529-ai_${VERSION}_${arch}.deb"
command -v nvidia-smi >/dev/null 2>&1 && pkg="6529-ai-cuda_${VERSION}_${arch}.deb"
sha=$(python3 -I -c '
import json, sys
lst = json.load(open(sys.argv[1]))
for r in lst["releases"]:
    if r["version"] == sys.argv[2]:
        for f in r["files"]:
            if f["name"] == sys.argv[3]:
                print(f["sha256"])
' releases.json "$VERSION" "$pkg")
[ -n "$sha" ] || die "the release list has no $pkg in $VERSION"
log "downloading $pkg"
curl -fsSLo "$pkg" "$SITE/download/$VERSION/$pkg"
echo "$sha  $pkg" | sha256sum -c --quiet || die "$pkg doesn't match the list's SHA-256"
apt-get install -y -q "./$pkg" >/dev/null

for _ in $(seq 1 60); do
  [ -s "$DATA/run/api.json" ] && break
  sleep 2
done
[ -s "$DATA/run/api.json" ] || die "the service didn't start: journalctl -u 6529-ai"
URL=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["url"])' "$DATA/run/api.json")
TOKEN=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["token"])' "$DATA/run/api.json")
log "6529 AI $VERSION runs at $URL"

if [ "$SESSIONS" != 0 ]; then
  log "turning on the sandbox helper and the VM offer"
  systemctl enable --now 6529-ai-sandbox
  curl -fsS -o /dev/null -X POST "$URL/ai/v1/offers/vm" -H "Authorization: Bearer $TOKEN" \
    -H 'Content-Type: application/json' -d '{"enabled": true}' || log "the VM offer didn't start; bench skips sessions"
fi

log "fetching whisper.cpp's sample, the minute's source"
row=$(grep '^whisper.cpp	' "$SRC/pins/engines.tsv")
url=$(cut -f6 <<<"$row")
want=$(cut -f7 <<<"$row")
curl -fsSL -o whisper.tar.gz "$url"
echo "$want  whisper.tar.gz" | sha256sum -c --quiet || die "the whisper.cpp archive doesn't match pins/engines.tsv"
tar -xzf whisper.tar.gz --wildcards '*/samples/jfk.wav' --strip-components 2

log "running the bench"
args=(--data "$DATA" bench --audio "$WORK/jfk.wav" --build-info /opt/6529-ai/build-info.json)
[ -n "${OUT:-}" ] && args+=(--out "$OUT")
[ "$SESSIONS" = 0 ] && args+=(--skip sessions)
# BENCH is split into words on purpose: it holds options.
# shellcheck disable=SC2206
args+=($BENCH)
"$CLI" "${args[@]}"
