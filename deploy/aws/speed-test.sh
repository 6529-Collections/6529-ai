#!/bin/bash
# Measures llama.cpp's settings with `6529-ai-cli bench`, for the speed
# tables of docs/benchmarks.md, on a fresh Ubuntu machine, as root. It
# installs a published release with bench.sh, then serves one chat model
# at a time from the config, once for each line of PLAN, restarts the
# service, and runs the bench's chat, turns and answers parts against it.
# It runs the plan REPEATS times, line after line, so a slow minute of
# the machine falls on every setting alike.
#
#   sudo PLAN=deploy/aws/speed-plan-cpu.tsv SRC=/path/to/6529-ai deploy/aws/speed-test.sh
#
# Environment:
#   PLAN       the plan: one line a run, its fields separated by tabs: the
#              run's label, the model, and the [[serve]] entry's other
#              lines, joined by " ; ". In those lines {gguf:NAME} stands
#              for the path of registry model NAME's first GGUF file.
#              Lines that start with # are notes.
#   VERSION    the release to install; 0.1.0-rc.9.1 unless set
#   SRC        this repository's source; the folder above this script
#   REPEATS    how many times the plan runs; 3 unless set
#   BUILD_SERVICE  1 builds the service from SRC and runs it in place of
#              the package's, so the plan can use [[serve]] fields that
#              no release has yet
#   RESULTS    an S3 URL, such as s3://BUCKET/results/NAME, where each
#              run's file goes as it is written; left out, the files stay
#              in WORK
#   RESULTS_REGION  the bucket's region, for the AWS CLI
#   WORK       the folder for downloads and results; /var/tmp/6529-ai-speed
#              unless set
#   BENCH      more options for every bench run
set -euo pipefail

VERSION="${VERSION:-0.1.0-rc.9.1}"
SRC="${SRC:-$(cd "$(dirname "$0")/../.." && pwd)}"
REPEATS="${REPEATS:-3}"
WORK="${WORK:-/var/tmp/6529-ai-speed}"
BENCH="${BENCH:-}"
PLAN="${PLAN:?set PLAN to a plan file}"
case "$PLAN" in /*) ;; *) PLAN="$SRC/$PLAN" ;; esac
CONF=/etc/6529-ai/6529-ai.toml
DATA=/var/lib/6529-ai

log() { printf '%s speed-test.sh: %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { log "$*"; exit 1; }
[ "$(id -u)" = 0 ] || die "run it as root: it installs a package and restarts the service"
[ -f "$PLAN" ] || die "no plan at $PLAN"
mkdir -p "$WORK"

# A fresh image runs unattended upgrades at boot, which hold dpkg's lock;
# apt waits for it instead of failing.
echo 'DPkg::Lock::Timeout "900";' >/etc/apt/apt.conf.d/99-6529-ai-lock-timeout

log "installing $VERSION and building the command line"
SESSIONS=0 VERSION="$VERSION" SRC="$SRC" WORK="$WORK" OUT="$WORK/install.json" \
  BENCH="--skip chat,image,speech" bash "$SRC/deploy/aws/bench.sh"
export PATH="$HOME/.cargo/bin:$PATH"
CLI="$SRC/target/release/6529-ai-cli"

if [ "${BUILD_SERVICE:-0}" = 1 ]; then
  log "building the service from $SRC"
  (cd "$SRC" && cargo build --release --locked -p ai-service)
  systemctl stop 6529-ai
  install -m 755 "$SRC/target/release/6529-ai" /opt/6529-ai/bin/6529-ai
  systemctl start 6529-ai
fi
cp "$CONF" "$WORK/package.toml"

api() {
  python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$DATA/run/api.json" "$1"
}

wait_api() {
  for _ in $(seq 1 90); do
    if [ -s "$DATA/run/api.json" ] && curl -fsS -o /dev/null "$(api url)/ai/v1/status" -H "Authorization: Bearer $(api token)"; then
      return 0
    fi
    sleep 2
  done
  die "the service doesn't answer: journalctl -u 6529-ai"
}

# Prints the engine's state of registry model $1: ready, failed, or the
# state while it starts.
state() {
  curl -fsS "$(api url)/ai/v1/registry/$1" -H "Authorization: Bearer $(api token)" |
    python3 -I -c 'import json,sys; v=json.load(sys.stdin); print(v.get("notStarted") and "held" or v.get("engineState") or "none")'
}

wait_ready() {
  for _ in $(seq 1 600); do
    case "$(state "$1")" in
      ready) return 0 ;;
      failed | held) return 1 ;;
    esac
    sleep 3
  done
  return 1
}

serve() {
  curl -fsS -o /dev/null -X POST "$(api url)/ai/v1/registry/$1/serve" -H "Authorization: Bearer $(api token)" \
    -H 'Content-Type: application/json' -d "{\"on\": $2}"
}

upload() {
  [ -n "${RESULTS:-}" ] || return 0
  aws ${RESULTS_REGION:+--region "$RESULTS_REGION"} s3 cp --only-show-errors "$1" "$RESULTS/$(basename "$1")" ||
    log "could not upload $1"
}

# Every model the plan names, the {gguf:NAME} drafts included, downloaded once
# through the registry, so each run's start reads files already here.
wait_api
models=$(grep -v '^#' "$PLAN" | cut -f2 | sort -u)
drafts=$(grep -v '^#' "$PLAN" | grep -o '{gguf:[a-z0-9.-]*}' | sed 's/^{gguf://; s/}$//' | sort -u || true)
for m in $models $drafts; do
  log "fetching $m"
  serve "$m" true
  wait_ready "$m" || die "$m didn't start: $(state "$m")"
  serve "$m" false
done

gguf_of() {
  find "$DATA/registry/$1" -name '*.gguf' ! -name 'mmproj*' | sort | head -1
}

nvidia-smi >"$WORK/nvidia-smi.txt" 2>&1 || true
journalctl -u 6529-ai --no-pager -n 0 >/dev/null 2>&1 || true
for round in $(seq 1 "$REPEATS"); do
  n=0
  while IFS=$'\t' read -r label model fields; do
    case "$label" in '' | '#'*) continue ;; esac
    n=$((n + 1))
    lines=${fields//; /$'\n'}
    for d in $drafts; do
      lines=${lines//"{gguf:$d}"/$(gguf_of "$d")}
    done
    { cat "$WORK/package.toml"; printf '\n[[serve]]\nmodel = "%s"\n%s\n' "$model" "$lines"; } >"$CONF"
    log "round $round, run $n: $label, $model"
    systemctl restart 6529-ai
    sleep 2
    wait_api
    out="$WORK/speed-$(hostname -s)-r$round-$n-${label// /_}.json"
    if ! wait_ready "$model"; then
      log "$label: $model didn't start: $(state "$model")"
      journalctl -u 6529-ai --no-pager -n 60 >"$out.log" || true
      upload "$out.log"
      continue
    fi
    # The engine's command line, from the service's log, beside the run.
    journalctl -u 6529-ai --no-pager -n 400 | grep -E 'llama-server|n_slots|draft|cache_reuse|KV' >"$out.log" || true
    # shellcheck disable=SC2086 # BENCH holds options
    "$CLI" --data "$DATA" bench --no-serve --chat "$model" --skip image,speech,sessions \
      --turns 6 --answers --label "$label" --build-info /opt/6529-ai/build-info.json --out "$out" $BENCH || log "$label: the bench failed"
    upload "$out"
    upload "$out.log"
  done <"$PLAN"
done
cp "$WORK/package.toml" "$CONF"
systemctl restart 6529-ai
log "done"
