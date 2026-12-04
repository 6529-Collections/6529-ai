#!/usr/bin/env bash
# Pins model files on an IPFS node from their pinned URLs, checking each
# file's size and SHA-256. A file up to BIG bytes (8 GB unless set) streams
# straight into `ipfs add`. A larger one first downloads to a folder beside
# OUT in PARTS byte ranges at once (8 unless set), each resuming after a
# broken connection, because one connection is slow and one broken
# connection in a long stream would leave a partial file. The parts then
# stream in order through the hash and `ipfs add` in one read, and are
# deleted. A file whose size or SHA-256 differs from the pin is unpinned.
# Parts that did not all arrive are kept, so a second run resumes them.
#
# Run it as the IPFS node's user, with IPFS_PATH set:
#
#   pin-from-urls.sh LIST.tsv OUT.tsv
#
# LIST.tsv has one file a line: model, file name, URL, SHA-256, bytes, and
# an optional git blob SHA-1, separated by tabs. A small file that Hugging
# Face keeps in git, not LFS, has no published SHA-256: its SHA-256 column
# is empty, and the file is checked by its git blob SHA-1 instead. OUT.tsv
# gets one line a file (model, file name, CID, result) and one line a model
# (model, "dir", the directory's CID, "ok").
#
# Every CID is made the same way, so anyone can reproduce it with any Kubo:
# CIDv1, raw leaves, SHA-256, fixed 1 MiB chunks, balanced DAG with Kubo's
# default 174 links a node. Each model's files are grouped in the node's MFS
# at /6529-ai/models/<model>/, and that directory is pinned too.
set -uo pipefail

LIST=$1
OUT=$2
ADD=(ipfs add -Q --pin=true --cid-version=1 --raw-leaves --chunker=size-1048576)
BIG="${BIG:-8000000000}"
PARTS="${PARTS:-8}"
DL="$(dirname "$OUT")/download"
log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }

# Downloads URL in PARTS ranges at once, each into FILE.partK and resumed
# from its own length. A part longer than its range (a server that ignored
# the range) is thrown away and fetched again.
fetch_parts() { # url bytes file
  local url=$1 bytes=$2 f=$3 size k start end pids=()
  size=$(((bytes + PARTS - 1) / PARTS))
  for k in $(seq 0 $((PARTS - 1))); do
    start=$((k * size))
    end=$((start + size - 1))
    [ "$end" -lt "$bytes" ] || end=$((bytes - 1))
    (
      want=$((end - start + 1))
      for _ in $(seq 1 30); do
        have=$(stat -c %s "$f.part$k" 2>/dev/null || echo 0)
        if [ "$have" -gt "$want" ]; then
          rm -f "$f.part$k"
          have=0
        fi
        [ "$have" = "$want" ] && break
        curl -fsSL --proto '=https' --connect-timeout 30 -r "$((start + have))-$end" "$url" >>"$f.part$k" || sleep 15
      done
    ) &
    pids+=($!)
  done
  wait "${pids[@]}"
}

parts_bytes() { # file -> the bytes of its parts on disk
  stat -c %s "$1".part* 2>/dev/null | awk '{s += $1} END {print s + 0}'
}

cat_parts() { # file -> its parts, in order
  local k
  for k in $(seq 0 $((PARTS - 1))); do
    cat "$1.part$k" || return 1
  done
}

# The git blob SHA-1 of the content on stdin: SHA-1 over "blob <bytes>",
# a NUL byte and the content, as git and Hugging Face compute it.
git_sha1() { # bytes
  { printf 'blob %s\0' "$1"; cat; } | sha1sum | cut -d' ' -f1
}

# Runs a command and sends its output through the hash, the byte count and
# ipfs add at once; prints the CID. The hash (the SHA-256, or the git blob
# SHA-1 when $want_sha1 is set) and the count land in $hashfile and
# $sizefile.
add_from() {
  rm -f "$hashfile.done" "$sizefile.done"
  "$@" \
    | tee >(if [ -n "$want_sha1" ]; then git_sha1 "$bytes"; else sha256sum | cut -d' ' -f1; fi >"$hashfile"
            touch "$hashfile.done") \
          >(wc -c >"$sizefile"; touch "$sizefile.done") \
    | "${ADD[@]}"
  # The hash and the count run in their own processes and can finish after
  # ipfs add on a large file; wait for both before comparing.
  for _ in $(seq 1 1800); do
    [ -e "$hashfile.done" ] && [ -e "$sizefile.done" ] && break
    sleep 1
  done
}

declare -A models=()
: >"$OUT"
while IFS= read -r line; do
  # Tabs are whitespace to `read`, which merges two in a row and so loses an
  # empty column; the unit separator is not.
  IFS=$'\x1f' read -r model name url sha bytes sha1 <<<"${line//$'\t'/$'\x1f'}"
  [ -n "$model" ] || continue
  want_sha1=""
  [ -z "$sha" ] && want_sha1=${sha1:-}
  if [ -z "$sha" ] && [ -z "$want_sha1" ]; then
    log "FAILED $model/$name: the list gives no hash"
    printf '%s\t%s\t\tfailed\n' "$model" "$name" >>"$OUT"
    continue
  fi
  expect=${sha:-$want_sha1}
  hashfile=$(mktemp)
  sizefile=$(mktemp)
  log "adding $model/$name ($bytes bytes)"
  if [ "$bytes" -gt "$BIG" ]; then
    mkdir -p "$DL"
    f="$DL/$name"
    free=$(df --output=avail -B1 "$DL" | tail -1)
    if [ "$free" -lt $((bytes - $(parts_bytes "$f") + 20000000000)) ]; then
      log "FAILED $model/$name: not enough free disk to download it first"
      printf '%s\t%s\t\tfailed\n' "$model" "$name" >>"$OUT"
      continue
    fi
    fetch_parts "$url" "$bytes" "$f"
    if [ "$(parts_bytes "$f")" != "$bytes" ]; then
      log "FAILED $model/$name: the parts did not all arrive; a second run resumes them"
      printf '%s\t%s\t\tfailed\n' "$model" "$name" >>"$OUT"
      continue
    fi
    cid=$(add_from cat_parts "$f")
    rm -f "$f".part*
  else
    cid=$(add_from curl -fsSL --proto '=https' --retry 3 "$url")
  fi
  got_sha=$(cat "$hashfile")
  got_bytes=$(tr -d ' ' <"$sizefile")
  rm -f "$hashfile" "$sizefile" "$hashfile.done" "$sizefile.done"
  if [ -z "$cid" ]; then
    log "FAILED $model/$name: no CID"
    printf '%s\t%s\t\tfailed\n' "$model" "$name" >>"$OUT"
    continue
  fi
  if [ "$got_sha" != "$expect" ] || [ "$got_bytes" != "$bytes" ]; then
    log "MISMATCH $model/$name: sha256 $got_sha size $got_bytes; unpinning $cid"
    ipfs pin rm "$cid" >/dev/null 2>&1
    printf '%s\t%s\t%s\tmismatch\n' "$model" "$name" "$cid" >>"$OUT"
    continue
  fi
  ipfs files mkdir -p "/6529-ai/models/$model"
  ipfs files rm "/6529-ai/models/$model/$name" >/dev/null 2>&1
  ipfs files cp "/ipfs/$cid" "/6529-ai/models/$model/$name"
  models[$model]=1
  printf '%s\t%s\t%s\tok\n' "$model" "$name" "$cid" >>"$OUT"
  log "ok $model/$name $cid"
done <"$LIST"

for model in "${!models[@]}"; do
  dir=$(ipfs files stat --hash "/6529-ai/models/$model")
  ipfs pin add "$dir" >/dev/null
  printf '%s\tdir\t%s\tok\n' "$model" "$dir" >>"$OUT"
  log "directory $model $dir"
done
log "done"
