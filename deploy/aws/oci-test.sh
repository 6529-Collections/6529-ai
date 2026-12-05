#!/usr/bin/env bash
# Runs a 6529-ai of its own with the VM offer on gVisor and the hosting
# offer on Firecracker, and tests sessions from container images named by
# digest, one line per check:
# - a pull by digest makes a root folder for gVisor and an ext4 file for
#   Firecracker, and a second pull fetches nothing;
# - a reference with a tag is refused;
# - a session on each backend, named by the container image alone, runs
#   the image's own programs as user 1000, with the image's files, its
#   workspace and no setuid file;
# - the session record keeps the digest the image was named by.
# It pulls IMAGES, space-separated references with digests, from their
# registries through the pulls' proxy, so the machine needs the internet.
# With HELPER=1 the sessions run through the sandbox helper, which makes
# the images in its own folder. Run it as root on x86_64 Linux with KVM,
# jq, curl and e2fsprogs (debugfs and mkfs.ext4), nothing else on port
# 8000 or 10.65.0.0/16, and, with HELPER=1, no 6529 AI installed:
#
#   sudo BIN=target/release/6529-ai RUNSC=/usr/local/bin/runsc \
#     FIRECRACKER=/usr/local/bin/firecracker KERNEL=OUT/vmlinux \
#     IMAGE=OUT/rootfs.ext4 IMAGES="docker.io/library/alpine@sha256:..." \
#     deploy/aws/oci-test.sh
#
# OUT is the Linux guest: what deploy/guest/build.sh makes, or the files of
# the archive pins/guest.tsv names. The image's ai6529-init goes into each
# ext4 image the test makes. It keeps its data in a folder of its own under
# /tmp, and deletes it at the end unless a check failed or KEEP=1.
set -uo pipefail
BIN="${BIN:?set BIN to the 6529-ai to test}"
RUNSC="${RUNSC:?set RUNSC}"
FIRECRACKER="${FIRECRACKER:?set FIRECRACKER}"
KERNEL="${KERNEL:?set KERNEL to the guest kernel}"
IMAGE="${IMAGE:?set IMAGE to the guest image}"
IMAGES="${IMAGES:?set IMAGES to the references to pull, each with its digest}"
HELPER="${HELPER:-0}"
WORK=$(mktemp -d /tmp/oci.XXXXXX)
DATA=$WORK/data
IMGDIR=$WORK/images
CFG=$WORK/6529-ai.toml
SOCK=$WORK/helper/sandbox.sock
STATE=/var/lib/6529-ai-sandbox
GUEST_NAME=debian-13-x86_64.ext4
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }
ms() { date +%s%3N; }

mkdir -p "$DATA" "$IMGDIR"
# An ext4 image from a container image takes ai6529-init from the guest's
# image, under this name in the same images folder.
cp "$IMAGE" "$IMGDIR/$GUEST_NAME"
if [ "$HELPER" = 1 ]; then
  mkdir -p "$STATE/images"
  cp "$IMAGE" "$STATE/images/$GUEST_NAME"
fi
cat >"$CFG" <<EOF
mode = "local"
data_dir = "$DATA"
port = 8000
[offers.vm]
enabled = true
backend = "gvisor"
runsc = "$RUNSC"
images_dir = "$IMGDIR"
max_sessions = 4
[offers.vm.session]
cpu_millis = 1000
memory_mb = 512
disk_mb = 1024
pids = 128
[offers.hosting]
enabled = true
backend = "firecracker"
firecracker = "$FIRECRACKER"
kernel = "$KERNEL"
images_dir = "$IMGDIR"
max_sessions = 2
[offers.hosting.session]
cpu_millis = 1000
memory_mb = 512
disk_mb = 1024
pids = 128
[offers.internet_access]
enabled = true
EOF

start_helper() {
  [ "$HELPER" = 1 ] || return 0
  mkdir -p "$(dirname "$SOCK")"
  "$BIN" sandbox-helper --config "$CFG" --socket "$SOCK" >>"$WORK/helper.log" 2>&1 &
  for _ in $(seq 1 50); do [ -S "$SOCK" ] && return 0; sleep 0.2; done
  bad "the sandbox helper never listened on $SOCK"
}
api() { # METHOD PATH [BODY]
  curl -sS -m 1800 -X "$1" -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    "http://127.0.0.1:8000$2" ${3:+--data "$3"}
}
running() { # OFFER
  api GET /ai/v1/offers 2>/dev/null | jq -e --arg o "$1" '.offers[] | select(.offer==$o) | .state=="running"' \
    >/dev/null 2>&1
}
start_service() {
  if [ "$HELPER" = 1 ]; then
    AI_6529_SANDBOX_HELPER=$SOCK "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  else
    "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  fi
  for _ in $(seq 1 240); do
    TOKEN=$(jq -r .token "$DATA/run/api.json" 2>/dev/null)
    running vm && running hosting && return 0
    sleep 0.5
  done
  bad "the VM and hosting offers never both ran; see $WORK/service.log"
}
stop_all() {
  pkill -f -- "--config $CFG"
  for _ in $(seq 1 120); do pgrep -f -- "--config $CFG" >/dev/null || return 0; sleep 0.5; done
  bad "a service or helper still runs 60 s after it was told to stop"
}
run() { # SESSION COMMAND...: the command's standard output
  # One argument a line into jq, which would read "-c" among its own
  # options.
  api POST "/ai/v1/vm/sessions/$1/exec" "$(printf '%s\n' "${@:2}" | jq -R . | jq -sc '{argv: .}')" | jq -r .stdout
}

# A run cut off by a signal still stops what it started.
trap 'stop_all; exit 130' INT TERM
start_helper
start_service

tag=$(api POST /ai/v1/vm/images '{"oci":"docker.io/library/alpine:latest"}')
[ "$(jq -r .error.code <<<"$tag")" = invalid_request ] && ok "a reference with a tag is refused" \
  || bad "a tag: $tag"

n=0
for ref in $IMAGES; do
  n=$((n + 1))
  digest="${ref##*@}"
  t0=$(ms)
  pulled=$(api POST /ai/v1/vm/images "$(jq -nc --arg r "$ref" '{oci: $r}')")
  kinds=$(jq -r '[.data[].kind] | sort | join(",")' <<<"$pulled" 2>/dev/null)
  if [ "$kinds" = "ext4,folder" ]; then
    ok "$ref: pulled and made in $(($(ms) - t0)) ms: $(jq -c '[.data[] | {name: .name[0:20], kind, bytes}]' <<<"$pulled")"
  else
    bad "$ref: the pull gave $pulled"
    continue
  fi
  t0=$(ms)
  again=$(api POST /ai/v1/vm/images "$(jq -nc --arg r "$ref" '{oci: $r}')")
  [ "$(jq -r '.data | length' <<<"$again")" = 2 ] && ok "$ref: a second pull answers in $(($(ms) - t0)) ms" \
    || bad "$ref: a second pull gave $again"

  for kind in work service; do
    id="s$n-$kind"
    t0=$(ms)
    made=$(api POST /ai/v1/vm/sessions "$(jq -nc --arg id "$id" --arg k "$kind" --arg r "$ref" \
      '{id: $id, kind: $k, image: {oci: $r}, process: {argv: ["sleep", "100000"]}}')")
    backend=$(jq -r .record.backend <<<"$made")
    if [ "$(jq -r .record.image_digest <<<"$made")" != "$digest" ]; then
      bad "$id: its record's digest isn't $digest: $made"
      api POST "/ai/v1/vm/sessions/$id/stop" >/dev/null
      continue
    fi
    ok "$id ($backend) starts from $ref in $(($(ms) - t0)) ms, its record naming $digest"
    os=$(run "$id" cat /etc/os-release | grep -E '^PRETTY_NAME=' | cut -d= -f2-)
    [ -n "$os" ] && ok "$id runs the image's own files: $os" || bad "$id: no /etc/os-release"
    who=$(run "$id" id -u)
    [ "$who" = 1000 ] && ok "$id runs as user 1000" || bad "$id runs as user $who"
    wrote=$(run "$id" sh -c 'echo from-the-image > /workspace/x && cat /workspace/x')
    [ "$wrote" = from-the-image ] && ok "$id writes its workspace" || bad "$id's workspace: $wrote"
    suid=$(run "$id" sh -c 'find / -xdev -type f \( -perm -4000 -o -perm -2000 \) 2>/dev/null | head -5')
    [ -z "$suid" ] && ok "$id has no setuid or setgid file" || bad "$id has setuid files: $suid"
    # Each image's sessions end before the next image's start, within the
    # offers' session counts.
    api POST "/ai/v1/vm/sessions/$id/stop" >/dev/null
  done
done

for id in $(api GET /ai/v1/vm/sessions | jq -r '.data[].id'); do api POST "/ai/v1/vm/sessions/$id/stop" >/dev/null; done
listed=$(api GET /ai/v1/vm/images | jq -c '[.data[] | select(.oci != null) | {name: .name[0:20], kind}]')
ok "the images the pulls made: $listed"
stop_all
if [ "$HELPER" = 1 ]; then
  rm -rf "$STATE"/images/oci-* "$STATE"/images/.oci-* "$STATE/images/$GUEST_NAME"
fi
printf '%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ] && [ "${KEEP:-0}" != 1 ] && rm -rf "$WORK"
[ -d "$WORK" ] && echo "the data folder stays: $WORK"
[ "$fail" = 0 ]
