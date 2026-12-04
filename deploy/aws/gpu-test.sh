#!/usr/bin/env bash
# Runs a 6529-ai of its own with the VM offer on gVisor and GPU grants on,
# and tests sessions with and without a GPU through the API, one line per
# check:
# - the offer reads the driver and the GPUs, and the driver is on the
#   pinned runsc's list;
# - a session with a GPU sees that GPU alone, and a CUDA program in it
#   passes;
# - a second session can't have the same GPU, and a session with one
#   can't sleep;
# - a session without a GPU finds no NVIDIA device file, and the CUDA
#   program fails in it;
# - what a session leaves in its GPU's memory, read by the next session on
#   that GPU (a measurement, printed, never a failure);
# - the GPU is free again once its session stops;
# - a runsc whose list lacks the driver makes the offer fail, with the
#   driver's version and the list in its reason.
# With HELPER=1 it runs the sessions through the sandbox helper. Run it as
# root on Linux with an NVIDIA GPU, jq and curl, nothing else on port
# 8000 or 10.65.0.0/16, and the test images unpacked as folders in IMAGES:
#
#   sudo BIN=target/release/6529-ai RUNSC=/usr/local/bin/runsc IMAGES=/srv \
#     deploy/aws/gpu-test.sh
#
# IMAGES/cuda-sample is the unpacked image of a CUDA program that exits 0
# when its CUDA work succeeds, CUDA_ARGV (default /cuda-samples/vectorAdd);
# TESTING.md names the image it ran with. IMAGES/ubuntu, if there, has
# /usr/local/bin/gpuleak for the memory check, built from
# deploy/aws/gpuleak.cu with nvcc; without it the check is skipped. The
# test keeps its data in a folder of its own under /tmp, and deletes it at
# the end.
set -uo pipefail
BIN="${BIN:?set BIN to the 6529-ai to test}"
RUNSC="${RUNSC:?set RUNSC to the pinned runsc}"
IMAGES="${IMAGES:?set IMAGES to the folder of unpacked images}"
CUDA_ARGV="${CUDA_ARGV:-/cuda-samples/vectorAdd}"
LEAK_MIB="${LEAK_MIB:-4096}"
HELPER="${HELPER:-0}"
WORK=$(mktemp -d /tmp/6529-ai-gpu-test.XXXXXX)
DATA=$WORK/data
CFG=$WORK/6529-ai.toml
SOCK=$WORK/helper/sandbox.sock
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }
note() { printf 'note  %s\n' "$*"; }
ms() { date +%s%3N; }

write_config() { # RUNSC
  cat >"$CFG" <<EOF
mode = "local"
data_dir = "$DATA"
port = 8000
[offers.vm]
enabled = true
backend = "gvisor"
runsc = "$1"
images_dir = "$IMAGES"
workspaces_dir = "$WORK/sessions"
max_sessions = 4
[offers.vm.session]
cpu_millis = 2000
memory_mb = 4096
disk_mb = 512
pids = 256
[offers.vm.gpu]
local = true
EOF
}
start_helper() {
  [ "$HELPER" = 1 ] || return 0
  mkdir -p "$(dirname "$SOCK")"
  "$BIN" sandbox-helper --config "$CFG" --socket "$SOCK" >>"$WORK/helper.log" 2>&1 &
  for _ in $(seq 1 50); do [ -S "$SOCK" ] && return 0; sleep 0.2; done
  bad "the sandbox helper never listened on $SOCK"
}
api() { # METHOD PATH [BODY]
  curl -sS -X "$1" -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    "http://127.0.0.1:8000$2" ${3:+--data "$3"}
}
vm_state() { api GET /ai/v1/offers | jq -r '.offers[] | select(.offer=="vm") | .state'; }
start_service() { # WANT: running or failed
  if [ "$HELPER" = 1 ]; then
    AI_6529_SANDBOX_HELPER=$SOCK "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  else
    "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  fi
  for _ in $(seq 1 240); do
    TOKEN=$(jq -r .token "$DATA/run/api.json" 2>/dev/null)
    [ "$(vm_state 2>/dev/null)" = "$1" ] && return 0
    sleep 0.5
  done
  return 1
}
stop_all() {
  pkill -f "$BIN --config $CFG"
  [ "$HELPER" = 1 ] && pkill -f "$BIN sandbox-helper --config $CFG"
  sleep 3
}
digest() { api GET /ai/v1/vm/images | jq -r --arg n "$1" '.data[] | select(.name==$n) | .digest'; }
make_session() { # ID IMAGE EXTRA_JSON
  api POST /ai/v1/vm/sessions "$(jq -nc --arg id "$1" --arg p "$2" --arg d "$(digest "$2")" --argjson x "$3" \
    '{id:$id, image:{digest:$d, path:$p}, process:{argv:["sleep","100000"]},
      limits:{cpu_millis:2000, memory_bytes:4294967296, disk_bytes:268435456, pids:128}} + $x')"
}
run() { # ID ARGV_JSON -> the exec's reply
  api POST "/ai/v1/vm/sessions/$1/exec" "$(jq -nc --argjson a "$2" '{argv:$a, timeoutMs:300000}')"
}
cuda_json=$(jq -nc --arg a "$CUDA_ARGV" '$a | split(" ")')

write_config "$RUNSC"
start_helper
start_service running || bad "the VM offer never ran; see $WORK/service.log: $(api GET /ai/v1/offers | jq -c '.offers[] | select(.offer=="vm")')"
gpu=$(api GET /ai/v1/offers | jq -c .host.gpu)
if [ "$(jq '.devices | length' <<<"$gpu")" -ge 1 ]; then
  ok "the offer gives sessions $(jq -r '[.devices[] | "GPU \(.index), \(.name)"] | join(", ")' <<<"$gpu") on driver $(jq -r .driver <<<"$gpu")"
else
  bad "the offer lists no GPU: $gpu"
fi
note "$(api GET /ai/v1/offers | jq -r '.offers[] | select(.offer=="vm") | .detail')"

before=$(digest cuda-sample)
t0=$(ms)
g1=$(make_session g1 cuda-sample '{"gpu":{}}')
note "g1 started in $(($(ms) - t0)) ms"
uuid=$(jq -r '.record.gpu.uuid // empty' <<<"$g1")
[ -n "$uuid" ] && ok "g1 holds $(jq -r '.record.gpu | "GPU \(.index), \(.name), \(.memory_bytes) bytes"' <<<"$g1")" \
  || bad "g1 has no GPU: $g1"
listed=$(run g1 '["nvidia-smi","-L"]')
lines=$(jq -r .stdout <<<"$listed" | grep -c '^GPU ')
if [ "$lines" = 1 ] && jq -r .stdout <<<"$listed" | grep -q "$uuid"; then
  ok "nvidia-smi in g1 lists its GPU alone: $(jq -r .stdout <<<"$listed" | head -1)"
else
  bad "nvidia-smi -L in g1: $listed"
fi
cuda=$(run g1 "$cuda_json")
if [ "$(jq -r .code <<<"$cuda")" = 0 ]; then
  ok "$CUDA_ARGV in g1 exits 0: $(jq -r .stdout <<<"$cuda" | tail -1)"
else
  bad "$CUDA_ARGV in g1: $cuda"
fi
twin=$(make_session g2 cuda-sample '{"gpu":{}}')
jq -r '.error.message // empty' <<<"$twin" | grep -q "another session's" \
  && ok "g2 gets no GPU while g1 holds it: $(jq -r .error.message <<<"$twin")" || bad "g2: $twin"
slept=$(api POST /ai/v1/vm/sessions/g1/sleep)
jq -r '.error.message // empty' <<<"$slept" | grep -q "can't sleep" \
  && ok "g1 can't sleep: $(jq -r .error.message <<<"$slept")" || bad "g1's sleep: $slept"

make_session plain cuda-sample '{}' >/dev/null
look='for f in /dev/nvidiactl /dev/nvidia-uvm /dev/nvidia0 /dev/nvidia1 /usr/local/nvidia/lib64 /usr/local/nvidia/bin; do test -e $f && echo $f; done; true'
seen=$(run plain "$(jq -nc --arg s "$look" '["sh","-c",$s]')" | jq -r .stdout)
[ -z "$seen" ] && ok "a session without a GPU finds no NVIDIA device file" || bad "the session without a GPU sees: $seen"
none=$(run plain "$cuda_json")
[ "$(jq -r .code <<<"$none")" != 0 ] && ok "$CUDA_ARGV fails without a GPU: $(jq -r '.stdout + .stderr' <<<"$none" | grep -v '^$' | tail -1)" \
  || bad "$CUDA_ARGV ran without a GPU: $none"
api POST /ai/v1/vm/sessions/g1/stop >/dev/null
api POST /ai/v1/vm/sessions/plain/stop >/dev/null
held=$(api GET /ai/v1/offers | jq -c '[.host.gpu.devices[] | select(.heldBy != null)]')
[ "$held" = "[]" ] && ok "every GPU is free once its session stops" || bad "still held: $held"

if [ -x "$IMAGES/ubuntu/usr/local/bin/gpuleak" ]; then
  w=$(make_session w ubuntu '{"gpu":{}}')
  wrote=$(run w "[\"gpuleak\",\"write\",\"$LEAK_MIB\"]")
  note "w: $(jq -r '.stdout + .stderr' <<<"$wrote" | tr -d '\n')"
  api POST /ai/v1/vm/sessions/w/stop >/dev/null
  make_session r ubuntu '{"gpu":{}}' >/dev/null
  read_back=$(run r "[\"gpuleak\",\"read\",\"$LEAK_MIB\"]")
  note "r, on the same GPU after w ended: $(jq -r '.stdout + .stderr' <<<"$read_back" | tr -d '\n')"
  api POST /ai/v1/vm/sessions/r/stop >/dev/null
else
  note "no $IMAGES/ubuntu/usr/local/bin/gpuleak, so the memory check is skipped"
fi
after=$(digest cuda-sample)
note "cuda-sample's digest: $before before the sessions, $after after"
stop_all

# A runsc that lists other drivers than this computer's.
cat >"$WORK/runsc" <<EOF
#!/bin/sh
if [ "\$1" = nvproxy ]; then echo 535.288.01; echo 570.195.03; exit 0; fi
exec "$RUNSC" "\$@"
EOF
chmod 755 "$WORK/runsc"
write_config "$WORK/runsc"
start_helper
if start_service failed; then
  reason=$(api GET /ai/v1/offers | jq -r '.offers[] | select(.offer=="vm") | .reason')
  grep -q "supports only 535.288.01, 570.195.03" <<<"$reason" && ok "a driver runsc doesn't list fails the offer: $reason" \
    || bad "the offer failed for another reason: $reason"
else
  bad "the offer is $(vm_state) with a runsc that lacks the driver"
fi
stop_all
rm -rf "$WORK"
echo "$pass passed, $fail failed"
[ "$fail" = 0 ]
