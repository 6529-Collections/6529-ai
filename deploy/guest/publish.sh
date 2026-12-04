#!/usr/bin/env bash
# Adds the Linux guest's folder, as deploy/guest/source.sh made it, to an
# IPFS node and pins it there, once its CIDs are the ones pins/guest.tsv
# names. Run it on the IPFS node that keeps the guest, as the node's user,
# with IPFS_PATH set, as deploy/ipfs/pin-from-urls.sh runs. For 6529's
# releases that node is 6529's IPFS origin:
#
#   publish.sh RELEASE.tar GUEST.tsv
#
# RELEASE.tar holds the folder as release/, and GUEST.tsv is pins/guest.tsv
# of the commit whose app packages accept that guest. The script unpacks
# the tar into a new folder beside it and checks every file against the
# folder's SHA256SUMS, and each archive against its pinned SHA-256 and
# size. It adds the folder without pinning it, with the settings model
# files get here (CIDv1, raw leaves, SHA-256, 1 MiB chunks), and compares
# the folder's CID, source/'s and each archive's with the pins. Only when
# all match does it pin the folder, and copy it into the node's files at
# /6529-ai/guest/<folder CID>. A mismatch stops it with both CIDs, and the
# blocks it added go at the node's next garbage collection.
#
# Never unpin a guest folder: every release whose pins name it fetches
# its guest from it.
set -euo pipefail

TAR="${1:?usage: publish.sh RELEASE.tar GUEST.tsv}"
PINS="${2:?usage: publish.sh RELEASE.tar GUEST.tsv}"
log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v ipfs >/dev/null || die "ipfs not found; run this where the node's Kubo is"
pin() { # name column -> the value in GUEST.tsv
  awk -F'\t' -v n="$1" -v c="$2" 'NR == 1 {for (i = 1; i <= NF; i++) col[$i] = i; next}
    $1 == n {print $col[c]}' "$PINS"
}
for row in 6529-ai-guest-x86_64.tar.zst 6529-ai-guest-arm64.tar.zst guest-source guest-folder; do
  [ -n "$(pin "$row" cid)" ] || die "$PINS has no CID for $row"
done

W="$(cd "$(dirname "$TAR")" && pwd)/guest-publish-$(date -u +%Y%m%dT%H%M%SZ)"
mkdir "$W"
tar -xf "$TAR" -C "$W"
R="$W/release"
[ -f "$R/SHA256SUMS" ] || die "$TAR holds no release/SHA256SUMS"
(cd "$R" && sha256sum -c --quiet --strict SHA256SUMS) || die "a file in $TAR differs from its SHA256SUMS"
for a in 6529-ai-guest-x86_64.tar.zst 6529-ai-guest-arm64.tar.zst; do
  sha=$(sha256sum "$R/$a" | cut -d' ' -f1)
  size=$(stat -c %s "$R/$a")
  [ "$sha" = "$(pin "$a" sha256)" ] && [ "$size" = "$(pin "$a" bytes)" ] \
    || die "$a has SHA-256 $sha and $size bytes; $PINS says $(pin "$a" sha256) and $(pin "$a" bytes)"
done
log "every file matches SHA256SUMS and the pins; adding the folder"

folder=$(ipfs add -Q -r --pin=false --cid-version=1 --raw-leaves --chunker=size-1048576 "$R")
resolve() { ipfs resolve "/ipfs/$folder/$1" | sed 's|^/ipfs/||'; }
check() { # row cid
  [ "$2" = "$(pin "$1" cid)" ] || die "$1: this node made $2; $PINS says $(pin "$1" cid). Nothing was pinned"
}
check guest-folder "$folder"
check guest-source "$(resolve source)"
check 6529-ai-guest-x86_64.tar.zst "$(resolve 6529-ai-guest-x86_64.tar.zst)"
check 6529-ai-guest-arm64.tar.zst "$(resolve 6529-ai-guest-arm64.tar.zst)"
ipfs pin add "$folder" >/dev/null
ipfs files mkdir -p /6529-ai/guest
ipfs files stat "/6529-ai/guest/$folder" >/dev/null 2>&1 || ipfs files cp "/ipfs/$folder" "/6529-ai/guest/$folder"
rm -rf "$W"
log "pinned $folder, in the node's files as /6529-ai/guest/$folder"
