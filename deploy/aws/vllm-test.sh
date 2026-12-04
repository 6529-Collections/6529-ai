#!/usr/bin/env bash
# Tests vLLM through 6529-ai on an instance bootstrap.sh set up, and
# compares it with llama.cpp on the same GPUs. For each model it is given
# it serves that model alone, by writing one [[serve]] entry into the
# config the service runs and restarting the service, then waits until
# its engine is ready, runs smoke-test.sh, checks a vLLM engine's key on
# its own port, and runs bench-chat.py at 1, 8 and 32 requests at once.
# Run it as root:
#
#   sudo deploy/aws/vllm-test.sh MODEL[:PARALLEL[:CONTEXT[:ARGS]]] ...
#
# With a Linux CUDA package installed and vllm-install.sh run, give it the
# package's data folder: sudo DATA=/var/lib/6529-ai deploy/aws/vllm-test.sh ...
# "Alone" covers the config's [[serve]] entries: stop serving the models
# in served.json first, such as test-install.sh's, which share the GPU.
#
# PARALLEL becomes the entry's `parallel`, llama.cpp's slots or vLLM's
# --max-num-seqs; CONTEXT its `context`; ARGS, flags with commas between
# them such as --quantization,fp8, its `args`. The benchmark's lines go to
# $DATA/bench.jsonl, with the GPU memory nvidia-smi saw in use, and the
# service's log of each model's start to $DATA/vllm-test-<model>.log.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DATA="${DATA:-/opt/6529-ai}"
export AI_6529_DATA="$DATA"
log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ $# -gt 0 ] || die "usage: vllm-test.sh MODEL[:PARALLEL[:CONTEXT[:ARGS]]] ..."
RUN=$(systemctl cat 6529-ai.service | sed -n 's/^ExecStart=.*--config //p' | head -n 1)
[ -f "$RUN" ] || die "the 6529-ai unit names no config this script can find"
token() { python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["token"])' "$DATA/run/api.json"; }
# The service's address, from the same file: port 8000 on an instance
# bootstrap.sh set up, a port of its own from a package.
api_url() { python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["url"])' "$DATA/run/api.json"; }

serve_only() { # model parallel context args: the run config with that one [[serve]] entry
  python3 -I - "$RUN" "$1" "$2" "$3" "$4" <<'EOF'
import json, sys
path, model, parallel, context, args = sys.argv[1:]
lines, out, skipping = open(path, encoding="utf-8").read().splitlines(), [], False
for l in lines:
    s = l.strip()
    if s.startswith("["):
        skipping = s == "[[serve]]"
    if not skipping:
        out.append(l)
out += ["", "[[serve]]", f'model = "{model}"']
if parallel:
    out.append(f"parallel = {int(parallel)}")
if context:
    out.append(f"context = {int(context)}")
if args:
    out.append("args = " + json.dumps(args.split(",")))
open(path, "w", encoding="utf-8").write("\n".join(out) + "\n")
EOF
}

engine_state() { # model -> its engine's state and detail, from the status route
  curl -s --max-time 10 -H "Authorization: Bearer $(token)" "$(api_url)/ai/v1/status" 2>/dev/null \
    | python3 -I -c 'import json, sys
m = sys.argv[1]
try:
    e = next((x for x in json.load(sys.stdin).get("engines") or [] if x.get("model") == m), {})
except ValueError:
    e = {}
print(e.get("state", "none"), e.get("engine", ""), (e.get("detail") or "")[:160])' "$1"
}

for spec in "$@"; do
  IFS=: read -r model parallel context args <<<"$spec"
  log "$model: serving it alone (parallel ${parallel:-default}, context ${context:-default}, args ${args:-none})"
  serve_only "$model" "${parallel:-}" "${context:-}" "${args:-}"
  since=$(date -u '+%Y-%m-%d %H:%M:%S')
  systemctl restart 6529-ai.service
  started=$(date +%s)
  state=none
  # A model downloads and loads in this time; vLLM also compiles its
  # graphs at its first start.
  for _ in $(seq 1 90); do
    sleep 30
    read -r state engine detail < <(engine_state "$model") || true
    case "$state" in ready | failed) break ;; esac
  done
  journalctl -u 6529-ai.service --since "$since" --no-pager >"$DATA/vllm-test-$model.log" || true
  log "$model: $state after $(( $(date +%s) - started )) s, engine $engine ${detail:-}"
  [ "$state" = ready ] || { log "$model: not ready; see $DATA/vllm-test-$model.log"; continue; }
  used=$(nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits | paste -sd+ - | bc)
  log "$model: the GPUs hold $used MiB"

  WAIT_READY=0 "$REPO/deploy/aws/smoke-test.sh" || log "$model: smoke-test.sh reported a failure above"

  if [ "$engine" = vllm ]; then
    pid=$(pgrep -f "vllm serve" | head -n 1 || true)
    port=$(ss -ltnpH 2>/dev/null | awk -v p="pid=$pid," '$0 ~ p {split($4, a, ":"); print a[length(a)]; exit}')
    if [ -n "$port" ]; then
      code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 "http://127.0.0.1:$port/v1/models")
      log "vLLM on 127.0.0.1:$port: /v1/models without its key answers $code (401 expected)"
      code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 "http://127.0.0.1:$port/health")
      log "vLLM on 127.0.0.1:$port: /health answers $code"
      # vLLM's key covers /v1 and a few others; these two answer without it.
      code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 "http://127.0.0.1:$port/metrics")
      log "vLLM on 127.0.0.1:$port: /metrics without its key answers $code"
      code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 60 -H 'Content-Type: application/json' \
        -d "{\"model\": \"$model\", \"messages\": [{\"role\": \"user\", \"content\": \"Say hi.\"}], \"max_tokens\": 8}" \
        "http://127.0.0.1:$port/invocations")
      log "vLLM on 127.0.0.1:$port: /invocations without its key answers $code"
    else
      log "vLLM's port not found (pid ${pid:-none})"
    fi
  fi

  log "$model: benchmark"
  python3 -I "$REPO/deploy/aws/bench-chat.py" "$model" 1 8 32 \
    | python3 -I -c 'import json, sys
for line in sys.stdin:
    d = json.loads(line)
    d["gpu_mib_in_use"] = int(sys.argv[1])
    d["engine"] = sys.argv[2]
    d["args"] = sys.argv[3]
    print(json.dumps(d), flush=True)' "$used" "$engine" "${args:-}" | tee -a "$DATA/bench.jsonl"
done
log "done: $DATA/bench.jsonl"
