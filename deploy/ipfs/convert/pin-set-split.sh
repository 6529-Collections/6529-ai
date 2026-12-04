#!/usr/bin/env bash
# Streams a GGUF file from its pinned URL through set-split.py into the
# IPFS node, and pins two files: the copy with its split keys set, and the
# unchanged source. No byte of either touches the disk. A new model folder
# in MFS then holds the files of an existing one, copied by CID, with the
# patched file in place of the one of the same name. The source gets a
# folder of its own. Each folder's own block is pinned, and each file is
# pinned under its own CID.
#
# Run it as the IPFS node's user, with IPFS_PATH set and these variables:
#
#   URL SHA256 BYTES        the source, at a pinned revision, and its pin
#   SPLIT_NO SPLIT_COUNT    the values set-split.py writes
#   FROM MODEL NAME         /6529-ai/models/MODEL gets FROM's files, with
#                           the patched file as NAME
#   INPUT_MODEL INPUT_NAME  where the unchanged source goes
#   WORK                    a folder for set-split.py's record and rows.tsv
#   CONNECTIONS             range requests at once, 8 unless set
#
#   pin-set-split.sh
#
# Both files are added with the CID settings of ../pin-from-urls.sh. The
# source's 1 MiB blocks after the first are the patched file's too, so the
# node stores them once. When the source's SHA-256 or size differs from
# SHA256 and BYTES, or a step fails, the run unpins the CIDs it added and
# removes the two folders, which it makes only when neither exists.
# rows.tsv gets one line a file and one a folder, in the columns of
# pins/ipfs.tsv.
set -uo pipefail
: "${URL:?}" "${SHA256:?}" "${BYTES:?}" "${SPLIT_NO:?}" "${SPLIT_COUNT:?}" "${FROM:?}" "${MODEL:?}" "${NAME:?}"
: "${INPUT_MODEL:?}" "${INPUT_NAME:?}" "${WORK:?}"
BIN=$(dirname "$(realpath "$0")")
ADD=(ipfs add -Q --pin=true --cid-version=1 --raw-leaves --chunker=size-1048576 --max-file-links=174)
M=/6529-ai/models
added=()
made=0
log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
fail() {
  log "FAILED: $*"
  for c in "${added[@]}"; do
    [ -n "$c" ] && ipfs pin rm "$c" >/dev/null 2>&1 && log "unpinned $c"
  done
  if [ "$made" = 1 ]; then
    ipfs files rm -r "$M/$MODEL" "$M/$INPUT_MODEL" >/dev/null 2>&1 && log "removed $M/$MODEL and $M/$INPUT_MODEL"
  fi
  exit 1
}

mkdir -p "$WORK" && cd "$WORK" || exit 1
ipfs files ls "$M/$FROM" | grep -qxF "$NAME" || fail "$M/$FROM holds no $NAME to replace"
if ipfs files stat "$M/$MODEL" >/dev/null 2>&1 || ipfs files stat "$M/$INPUT_MODEL" >/dev/null 2>&1; then
  fail "$M/$MODEL or $M/$INPUT_MODEL exists already; this run makes both"
fi
rm -f input.fifo input.cid output.cid record.json rows.tsv
mkfifo input.fifo || fail "cannot make input.fifo"

log "streaming $BYTES bytes from the source into ipfs add twice"
"${ADD[@]}" <input.fifo >input.cid &
reader=$!
python3 -I "$BIN/set-split.py" --split-no "$SPLIT_NO" --split-count "$SPLIT_COUNT" --sha256 "$SHA256" \
  --bytes "$BYTES" --connections "${CONNECTIONS:-8}" --original-to input.fifo --record record.json "$URL" - \
  | "${ADD[@]}" >output.cid
status=("${PIPESTATUS[@]}")
# set-split.py opens the FIFO only once the header checks out, and the
# reader waits until it does.
[ "${status[0]}" = 0 ] || kill "$reader" 2>/dev/null
wait "$reader"
rstatus=$?
in_cid=$(cat input.cid)
out_cid=$(cat output.cid)
added=("$in_cid" "$out_cid")
log "set-split.py exited ${status[0]}, ipfs add ${status[1]} for the patched file and $rstatus for the source"
[ "${status[0]}" = 0 ] && [ "${status[1]}" = 0 ] && [ "$rstatus" = 0 ] && [ -n "$in_cid" ] && [ -n "$out_cid" ] \
  || fail "a step of the stream failed"
out_sha=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["sha256"])' record.json) \
  || fail "record.json has no SHA-256"
log "source $in_cid, patched $out_cid, patched SHA-256 $out_sha"

made=1
for m in "$MODEL" "$INPUT_MODEL"; do
  ipfs files mkdir -p "$M/$m" || fail "cannot make $M/$m"
done
for f in $(ipfs files ls "$M/$FROM"); do
  [ "$f" = "$NAME" ] && continue
  cid=$(ipfs files stat --hash "$M/$FROM/$f") || fail "cannot read $M/$FROM/$f"
  ipfs files cp "/ipfs/$cid" "$M/$MODEL/$f" || fail "cannot copy $f"
done
ipfs files cp "/ipfs/$out_cid" "$M/$MODEL/$NAME" || fail "cannot copy $NAME"
ipfs files cp "/ipfs/$in_cid" "$M/$INPUT_MODEL/$INPUT_NAME" || fail "cannot copy $INPUT_NAME"
printf '%s\t%s\t%s\t%s\t%s\n' "$MODEL" "$NAME" "$out_cid" "$out_sha" "$BYTES" "$INPUT_MODEL" "$INPUT_NAME" \
  "$in_cid" "$SHA256" "$BYTES" >rows.tsv
for m in "$MODEL" "$INPUT_MODEL"; do
  dir=$(ipfs cid base32 "$(ipfs files stat --hash "$M/$m")") || fail "cannot read $M/$m"
  ipfs pin add --recursive=false "$dir" >/dev/null || fail "cannot pin $dir"
  printf '%s\t(directory)\t%s\t\t\n' "$m" "$dir" >>rows.tsv
  log "folder $m $dir, its own block pinned"
done
for c in "$in_cid" "$out_cid"; do
  ipfs pin ls --type=recursive "$c" >/dev/null || fail "$c is not pinned"
done
log "done"
