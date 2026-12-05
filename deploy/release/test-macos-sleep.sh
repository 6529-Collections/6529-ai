#!/bin/bash
# Checks that a Mac session sleeps and wakes where it left off, through the
# API of 6529 AI.app, as the person who uses it, logged in at an unlocked
# screen: Apple's Virtualization framework saves a VM with a key it keeps
# for that user, and refuses while the screen is locked. It needs macOS 14
# or later, the app set up for this person (a first open, or
# test-macos-app.sh's first steps), jq (macOS 15 ships it), and the
# internet for the Linux guest the first time.
#
#   deploy/release/test-macos-sleep.sh
#
# It turns the VM offer on, agrees to the Linux guest's download if this
# person hasn't, and prints one line per check:
#   - the screen is unlocked;
#   - a session started with a sleep policy, whose main process counts in
#     memory, sleeps, and its state file is on the disk;
#   - after launchctl kickstart -k restarts the service, it still sleeps;
#   - it wakes, the same process counts on, and the guest's clock is within
#     2 seconds of the Mac's;
#   - a second wake of the same generation is refused with `woken`;
#   - it sleeps and wakes again, as generation 2;
#   - a session started without a sleep policy is refused a sleep;
#   - every session ends.
# It exits 1 if any check failed. It keeps to the bash 3.2 macOS ships.
set -uo pipefail
PATH=/usr/bin:/bin:/usr/sbin:/sbin

APP="/Applications/6529 AI.app"
DATA="$HOME/Library/Application Support/6529-ai"
JOB="gui/$(id -u)/io.6529.ai"
URL=
TOKEN=
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }
ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }
api() { # METHOD PATH [BODY]
  curl -sS -m 600 -X "$1" -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    "$URL$2" ${3:+--data "$3"}
}
connect() { # reads the service's address and token, which a restart writes again
  local i
  for i in $(seq 1 120); do
    URL=$(jq -r .url "$DATA/run/api.json" 2>/dev/null)
    TOKEN=$(jq -r .token "$DATA/run/api.json" 2>/dev/null)
    [ -n "$URL" ] && [ "$URL" != null ] && api GET /ai/v1/offers >/dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}
vm_state() { api GET /ai/v1/offers | jq -r '.offers[] | select(.offer=="vm") | .state'; }
count() { api POST "/ai/v1/vm/sessions/$1/exec" '{"argv":["cat","/workspace/count"]}' | jq -r .stdout; }
state() { api GET "/ai/v1/vm/sessions/$1" | jq -r .state; }
finish() {
  for id in $(api GET /ai/v1/vm/sessions | jq -r '.data[].id' 2>/dev/null); do
    api POST "/ai/v1/vm/sessions/$id/stop" >/dev/null
  done
  printf '%d passed, %d failed\n' "$pass" "$fail"
  [ "$fail" = 0 ]
  exit $?
}

[ "$(id -u)" != 0 ] || { echo "run it as the person who uses the app, not as root" >&2; exit 2; }
major=$(sw_vers -productVersion | cut -d. -f1)
[ "$major" -ge 14 ] || { echo "macOS $(sw_vers -productVersion): a session's sleep needs macOS 14 or later" >&2; exit 2; }
# This user's session at the screen, as the backend reads it: present, on
# the console, and not locked.
at_screen=$(ioreg -n Root -d1 -a | plutil -extract IOConsoleUsers json -o - - 2>/dev/null \
  | jq -r --argjson uid "$(id -u)" '[.[] | select(.kCGSSessionUserIDKey == $uid and .kCGSSessionOnConsoleKey == true
      and (.CGSSessionScreenIsLocked // false) == false)] | length')
if [ "$at_screen" != 1 ]; then
  bad "$(whoami) isn't at an unlocked screen; log in at the screen, unlock it, and run this again"
  finish
fi
ok "macOS $(sw_vers -productVersion), $(whoami) at an unlocked screen"
connect || { bad "the service doesn't answer; open $APP first"; finish; }

if [ "$(vm_state)" != running ]; then
  api GET /ai/v1/guest | jq -e '.accepted' >/dev/null || api POST /ai/v1/guest >/dev/null
  api POST /ai/v1/offers/vm '{"enabled": true}' >/dev/null
  for _ in $(seq 1 300); do [ "$(vm_state)" = running ] && break; sleep 2; done
fi
[ "$(vm_state)" = running ] && ok "the VM offer runs" || { bad "the VM offer is $(vm_state)"; finish; }
IMAGE=$(api GET /ai/v1/vm/images | jq -c '[.data[] | select(.kind == "ext4" and (.name | startswith("debian-13")))][0]')
[ "$IMAGE" != null ] || { bad "no Linux guest image in the images folder"; finish; }
start_one() { # ID ARGV_JSON EXTRA_JSON
  api POST /ai/v1/vm/sessions "$(jq -nc --arg id "$1" --argjson i "$IMAGE" --argjson argv "$2" --argjson x "$3" \
    '{id: $id, image: {digest: $i.digest, path: $i.name}, process: {argv: $argv},
      limits: {cpu_millis: 1000, memory_bytes: 536870912, disk_bytes: 1073741824, pids: 128}} + $x')"
}

COUNT='i=0; while :; do i=$((i+1)); echo "$$ $i" > /workspace/count; sleep 0.1; done'
t0=$(ms)
made=$(start_one a "$(jq -nc --arg s "$COUNT" '["sh", "-c", $s]')" '{"sleep": {}}')
[ "$(jq -r .id <<<"$made")" = a ] && ok "a starts with a sleep policy in $(($(ms) - t0)) ms" || { bad "a: $made"; finish; }
sleep 3
before=$(count a)
t0=$(ms)
slept=$(api POST /ai/v1/vm/sessions/a/sleep)
if [ "$(jq -r .state <<<"$slept")" = asleep ]; then
  ok "a sleeps in $(($(ms) - t0)) ms: $(jq -c '.asleep | {generation, diskBytes, memoryBytes, tookMs}' <<<"$slept")"
else
  bad "a didn't sleep: $slept"
  finish
fi
launchctl kickstart -k "$JOB" || bad "launchctl kickstart -k $JOB"
connect || bad "the service didn't come back after the restart"
[ "$(state a)" = asleep ] && ok "a still sleeps after the service restarted" || bad "a is $(state a) after the restart"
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
diff=$((guest - $(ms)))
[ "${diff#-}" -lt 2000 ] && ok "a's clock is $diff ms from the Mac's" || bad "a's clock is $diff ms from the Mac's"
again=$(api POST /ai/v1/vm/sessions/a/wake '{"generation":1}')
[ "$(jq -r .error.code <<<"$again")" = woken ] && ok "a second wake of generation 1 is refused" || bad "a second wake: $again"
t0=$(ms)
slept=$(api POST /ai/v1/vm/sessions/a/sleep)
[ "$(jq -r .asleep.generation <<<"$slept")" = 2 ] && ok "a sleeps again as generation 2 in $(($(ms) - t0)) ms" \
  || bad "a's second sleep: $slept"
t0=$(ms)
woke=$(api POST /ai/v1/vm/sessions/a/wake '{"generation":2}')
[ "$(jq -r .state <<<"$woke")" = running ] && ok "a wakes from generation 2 in $(($(ms) - t0)) ms" \
  || bad "a's second wake: $woke"
start_one b '["sleep","100000"]' '{}' >/dev/null
refused=$(api POST /ai/v1/vm/sessions/b/sleep)
[ "$(jq -r .error.code <<<"$refused")" = not_supported ] && ok "b, started without a sleep policy, is refused a sleep" \
  || bad "b's sleep: $refused"
finish
