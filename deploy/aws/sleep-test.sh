#!/usr/bin/env bash
# Runs a 6529-ai of its own with the VM offer on Firecracker, and tests
# sleeping sessions through the API, one line per check:
# - a session whose main process counts in memory sleeps, the service
#   stops and starts again, and the session wakes and counts on, with the
#   guest's clock the host's;
# - a second wake of the same generation is refused with `woken`;
# - a session with a time limit of 60 seconds and a sleep policy sleeps at
#   the limit, and one with an idle time of 60 seconds sleeps when idle;
# - an exec on a sleeping session wakes it;
# - a sleeping session ends, its files with it;
# - with Firecracker's jailer beside FIRECRACKER, the VM offer says each
#   VM runs under it.
# With HELPER=1 it runs the sessions through the sandbox helper, which it
# stops and starts again with the service. Run it as root on Linux with
# KVM, jq and curl, nothing else on port 8000 or 10.65.0.0/16, and, with
# HELPER=1, no 6529 AI installed, since the helper keeps its sessions and
# images under /var/lib/6529-ai-sandbox:
#
#   sudo BIN=target/release/6529-ai FIRECRACKER=/usr/local/bin/firecracker \
#     KERNEL=OUT/vmlinux IMAGE=OUT/rootfs.ext4 deploy/aws/sleep-test.sh
#
# OUT is what deploy/guest/build.sh makes from this tree: the image's
# ai6529-init must be this build's. It keeps its data in a folder of its
# own under /tmp, and deletes it at the end.
#
# With BEFORE=path, the first service, the one that puts session a to
# sleep, is that build instead: an older release, so the test shows a
# session asleep across an update wakes in BIN.
set -uo pipefail
BIN="${BIN:?set BIN to the 6529-ai to test}"
FIRECRACKER="${FIRECRACKER:?set FIRECRACKER}"
KERNEL="${KERNEL:?set KERNEL to the guest kernel}"
IMAGE="${IMAGE:?set IMAGE to the guest image}"
HELPER="${HELPER:-0}"
BEFORE="${BEFORE:-$BIN}"
# A short folder: a jailed VM's sockets sit in its chroot under the
# sessions folder, and their paths must fit the kernel's 107 bytes. Under
# /tmp/6529-ai-sleep-test.XXXXXX/data they took 111, and the service ran
# Firecracker without its jailer.
WORK=$(mktemp -d /tmp/st.XXXXXX)
DATA=$WORK/data
IMAGES=$WORK/images
CFG=$WORK/6529-ai.toml
SOCK=$WORK/helper/sandbox.sock
STATE=/var/lib/6529-ai-sandbox
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }
ms() { date +%s%3N; }

mkdir -p "$DATA" "$IMAGES"
cp "$IMAGE" "$IMAGES/guest.ext4"
if [ "$HELPER" = 1 ]; then
  # The helper boots images from its own folder.
  mkdir -p "$STATE/images"
  cp "$IMAGE" "$STATE/images/guest.ext4"
fi
cat >"$CFG" <<EOF
mode = "local"
data_dir = "$DATA"
port = 8000
[offers.vm]
enabled = true
backend = "firecracker"
firecracker = "$FIRECRACKER"
kernel = "$KERNEL"
images_dir = "$IMAGES"
max_sessions = 4
[offers.vm.session]
cpu_millis = 1000
memory_mb = 512
disk_mb = 256
pids = 128
[offers.internet_access]
enabled = true
EOF

start_helper() { # [PROGRAM]
  [ "$HELPER" = 1 ] || return 0
  mkdir -p "$(dirname "$SOCK")"
  "${1:-$BIN}" sandbox-helper --config "$CFG" --socket "$SOCK" >>"$WORK/helper.log" 2>&1 &
  for _ in $(seq 1 50); do [ -S "$SOCK" ] && return 0; sleep 0.2; done
  bad "the sandbox helper never listened on $SOCK"
}
api() { # METHOD PATH [BODY]
  curl -sS -X "$1" -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    "http://127.0.0.1:8000$2" ${3:+--data "$3"}
}
start_service() { # [PROGRAM]
  local bin="${1:-$BIN}"
  if [ "$HELPER" = 1 ]; then
    AI_6529_SANDBOX_HELPER=$SOCK "$bin" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  else
    "$bin" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  fi
  # The token is read each time: a service that starts again writes a new
  # one over the last.
  for _ in $(seq 1 240); do
    TOKEN=$(jq -r .token "$DATA/run/api.json" 2>/dev/null)
    api GET /ai/v1/offers 2>/dev/null | jq -e '.offers[] | select(.offer=="vm") | .state=="running"' >/dev/null 2>&1 \
      && return 0
    sleep 0.5
  done
  bad "the VM offer never ran; see $WORK/service.log"
}
stop_all() {
  pkill -f -- "--config $CFG"
  # Until they have exited: a helper that is still stopping removes its
  # socket at its end, and a new one listens at the same path.
  for _ in $(seq 1 120); do pgrep -f -- "--config $CFG" >/dev/null || return 0; sleep 0.5; done
  bad "a service or helper still runs 60 s after it was told to stop"
}
make_session() { # ID ARGV_JSON EXTRA_JSON
  api POST /ai/v1/vm/sessions "$(jq -nc --arg id "$1" --arg d "$DIGEST" --argjson argv "$2" --argjson x "$3" \
    '{id:$id, image:{digest:$d, path:"guest.ext4"}, process:{argv:$argv}} + $x')"
}
count() { api POST "/ai/v1/vm/sessions/$1/exec" '{"argv":["cat","/workspace/count"]}' | jq -r .stdout; }
state() { api GET "/ai/v1/vm/sessions/$1" | jq -r .state; }

start_helper "$BEFORE"
start_service "$BEFORE"
DIGEST=$(api GET /ai/v1/vm/images | jq -r '.data[] | select(.name=="guest.ext4") | .digest')
COUNT='i=0; while :; do i=$((i+1)); echo "$$ $i" > /workspace/count; sleep 0.1; done'
t0=$(ms)
make_session a "$(jq -nc --arg s "$COUNT" '["sh","-c",$s]')" '{}' >/dev/null
ok "a starts in $(($(ms) - t0)) ms"
sleep 3
before=$(count a)
t0=$(ms)
slept=$(api POST /ai/v1/vm/sessions/a/sleep)
if [ "$(jq -r .state <<<"$slept")" = asleep ]; then
  ok "a sleeps in $(($(ms) - t0)) ms: $(jq -c '.asleep | {diskBytes, memoryBytes, memoryKeptBytes}' <<<"$slept")"
else
  bad "a didn't sleep: $slept"
fi
stop_all
# By process name: a jailed Firecracker runs as the copy in its chroot. A
# VM the service ran, such as a template's, exits a few milliseconds after
# the service, so the check gives it 10 s.
for _ in $(seq 1 20); do pgrep firecracker >/dev/null || break; sleep 0.5; done
if pgrep firecracker >/dev/null; then
  bad "a Firecracker process runs 10 s after the service stopped, while a sleeps"
else
  ok "no VM runs while a sleeps"
fi
start_helper
start_service
if [ -x "$(dirname "$FIRECRACKER")/jailer" ]; then
  detail=$(api GET /ai/v1/offers | jq -r '.offers[] | select(.offer=="vm") | .detail')
  case "$detail" in
    *"runs under its jailer"*) ok "each VM runs under Firecracker's jailer" ;;
    *) bad "the VM offer runs Firecracker without its jailer: $detail" ;;
  esac
fi
[ "$(state a)" = asleep ] && ok "a sleeps on after the service started again" || bad "a is $(state a) after the restart"
t0=$(ms)
woke=$(api POST /ai/v1/vm/sessions/a/wake '{"generation":1}')
[ "$(jq -r .state <<<"$woke")" = running ] && ok "a wakes in $(($(ms) - t0)) ms" || bad "a didn't wake: $woke"
after=$(count a)
sleep 1
later=$(count a)
if [ "${after%% *}" = "${before%% *}" ] && [ "${later##* }" -gt "${after##* }" ] && [ "${after##* }" -ge "${before##* }" ]; then
  ok "a's process counts on: $before, then $after, then $later"
else
  bad "a's count: $before, then $after, then $later"
fi
guest=$(api POST /ai/v1/vm/sessions/a/exec '{"argv":["date","+%s%3N"]}' | jq -r .stdout)
host=$(ms)
diff=$((guest - host))
[ "${diff#-}" -lt 2000 ] && ok "a's clock is $diff ms from the host's" || bad "a's clock is $diff ms from the host's"
again=$(api POST /ai/v1/vm/sessions/a/wake '{"generation":1}')
[ "$(jq -r .error.code <<<"$again")" = woken ] && ok "a second wake of generation 1 is refused" || bad "a second wake: $again"

# From the request to a shell that answers. a booted; with templates on,
# b and c start from the template a's start had made.
for s in b c; do
  t0=$(ms)
  case $s in
    b) make_session b '["sleep","100000"]' '{"timeLimitSecs":60,"sleep":{}}' >/dev/null ;;
    c) make_session c '["sleep","100000"]' '{"sleep":{"idleSecs":60}}' >/dev/null ;;
  esac
  out=$(api POST "/ai/v1/vm/sessions/$s/exec" '{"argv":["true"]}' | jq -r .code)
  [ "$out" = 0 ] && ok "$s starts and runs a command in $(($(ms) - t0)) ms" || bad "$s's first command: $out"
done
sleep 130
reason=$(api GET /ai/v1/vm/sessions/b | jq -r .asleep.reason)
[ "$reason" = "its time limit of 1 minute ran out" ] && ok "b sleeps at its time limit" || bad "b: $(state b), $reason"
reason=$(api GET /ai/v1/vm/sessions/c | jq -r .asleep.reason)
[ "$reason" = "it was idle for 1 minute" ] && ok "c sleeps when idle" || bad "c: $(state c), $reason"
t0=$(ms)
out=$(api POST /ai/v1/vm/sessions/b/exec '{"argv":["echo","awake"]}' | jq -r .stdout)
[ "$out" = awake ] && ok "an exec wakes b and runs, in $(($(ms) - t0)) ms" || bad "an exec on b: $out"

api POST /ai/v1/vm/sessions/a/sleep >/dev/null
for s in a b c; do api POST "/ai/v1/vm/sessions/$s/stop" >/dev/null; done
left=$(api GET /ai/v1/vm/sessions | jq '.data | length')
[ "$left" = 0 ] && ok "every session ended, a while asleep" || bad "$left sessions are left"
stop_all
rm -rf "$WORK"
[ "$HELPER" = 1 ] && rm -f "$STATE/images/guest.ext4"
echo "$pass passed, $fail failed"
[ "$fail" = 0 ]
