#!/usr/bin/env bash
# Puts together the folder 6529 publishes for the guest: both guest
# archives, and beside them the source they were built from.
#
#   deploy/guest/source.sh X86_OUT ARM_OUT RELEASE
#
# X86_OUT and ARM_OUT are the folders deploy/guest/build.sh filled on
# x86_64 and on aarch64. RELEASE must not exist yet. It ends up holding:
#
#   6529-ai-guest-x86_64.tar.zst, 6529-ai-guest-arm64.tar.zst
#   LICENSES.txt     each package in the images and its licenses
#   README.txt       what the folder holds and how to check it
#   SHA256SUMS       the SHA-256 of every other file in the folder
#   source/linux/    the kernel source archive pins/guest.tsv names,
#                    Firecracker's two configs it starts from, and the
#                    whole config each kernel was built with
#   source/debian/   the packages in each image, and the Debian source
#                    package of each, from the same snapshot.debian.org
#                    snapshot, checked back to its pinned release file
#   source/build/    build.sh, this script, their Python helpers and
#                    pins/guest.tsv as the commit COMMIT has them
#   source/licenses/ the GPL version 2 and the Apache License 2.0, and
#                    each package's copyright file from the images
#   source/README.txt
#
# Run it on Linux with python3 and curl. Downloads are kept in WORK/cache
# (RELEASE.work unless WORK is set) and checked before use. With KUBO set
# to a Kubo program, it also prints the IPFS CID of the folder, of
# source/ and of each archive, made the way 6529's IPFS origin makes them,
# and writes them to RELEASE.cids. Environment: COMMIT, the repository
# commit the archives were built from, which the README names.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
X86="${1:?usage: deploy/guest/source.sh X86_OUT ARM_OUT RELEASE}"
ARM="${2:?usage: deploy/guest/source.sh X86_OUT ARM_OUT RELEASE}"
REL="${3:?usage: deploy/guest/source.sh X86_OUT ARM_OUT RELEASE}"
COMMIT="${COMMIT:?set COMMIT to the commit the archives were built from}"
PINS="$REPO/pins/guest.tsv"

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ ! -e "$REL" ] || die "$REL exists already"
for f in "$X86/6529-ai-guest-x86_64.tar.zst" "$ARM/6529-ai-guest-arm64.tar.zst" \
  "$X86/kernel.config" "$ARM/kernel.config" "$X86/sources.txt" "$ARM/sources.txt" \
  "$X86/manifest.txt" "$ARM/manifest.txt" "$X86/copyright" "$ARM/copyright"; do
  [ -e "$f" ] || die "$f is missing; run deploy/guest/build.sh into that folder first"
done
python3 -I "$REPO/deploy/guest/inputs.py" verify "$X86" "$ARM"
mkdir -p "$REL"
REL="$(cd "$REL" && pwd)"
WORK="${WORK:-$REL.work}"
mkdir -p "$WORK/cache"

pin() { # name column -> the value in pins/guest.tsv
  awk -F'\t' -v n="$1" -v c="$2" 'NR == 1 {for (i = 1; i <= NF; i++) col[$i] = i; next}
    $1 == n {print $col[c]}' "$PINS"
}

matches() { # file sha256 bytes
  [ -f "$1" ] && [ "$(stat -c %s "$1")" = "$3" ] && echo "$2  $1" | sha256sum -c --quiet --status
}

fetch() { # name -> path of the checked download
  local name=$1 url sha bytes dest
  url=$(pin "$name" url)
  sha=$(pin "$name" sha256)
  bytes=$(pin "$name" bytes)
  [ -n "$url" ] && [ -n "$sha" ] || die "pins/guest.tsv has no url or sha256 for $name"
  dest="$WORK/cache/$name/$(basename "$url")"
  if ! matches "$dest" "$sha" "$bytes"; then
    mkdir -p "$(dirname "$dest")"
    curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 3 -o "$dest.part" "$url"
    mv "$dest.part" "$dest"
    matches "$dest" "$sha" "$bytes" \
      || die "$name: $url has SHA-256 $(sha256sum "$dest" | cut -d' ' -f1); pins/guest.tsv says $sha"
  fi
  echo "$dest"
}

# --- The archives. ----------------------------------------------------------------
cp "$X86/6529-ai-guest-x86_64.tar.zst" "$ARM/6529-ai-guest-arm64.tar.zst" "$REL/"

# --- The kernel. ----------------------------------------------------------------
S="$REL/source"
mkdir -p "$S/linux" "$S/debian" "$S/build" "$S/licenses/copyright"
KVER=$(pin linux release)
log "the kernel's source, Linux $KVER"
cp "$(fetch linux)" "$S/linux/"
cp "$(fetch kernel-config)" "$S/linux/firecracker-x86_64.config"
cp "$(fetch kernel-config-arm64)" "$S/linux/firecracker-aarch64.config"
cp "$X86/kernel.config" "$S/linux/config-x86_64"
cp "$ARM/kernel.config" "$S/linux/config-aarch64"
tar -xJf "$S/linux/linux-$KVER.tar.xz" -O "linux-$KVER/COPYING" >"$S/licenses/COPYING-linux"
tar -xJf "$S/linux/linux-$KVER.tar.xz" -O "linux-$KVER/LICENSES/preferred/GPL-2.0" >"$S/licenses/GPL-2.0"

# --- How it was built. --------------------------------------------------------------
cp "$REPO/deploy/guest/inputs.py" "$REPO/deploy/guest/guard.py" \
  "$REPO/deploy/guest/build.sh" "$REPO/deploy/guest/source.sh" "$REPO/deploy/guest/debian_sources.py" \
  "$PINS" "$REPO/rust-toolchain.toml" "$S/build/"
echo "$COMMIT" >"$S/build/COMMIT"
cp "$REPO/LICENSE" "$S/licenses/Apache-2.0"

# --- Debian. ---------------------------------------------------------------------
cp "$X86/manifest.txt" "$S/debian/manifest-x86_64.txt"
cp "$ARM/manifest.txt" "$S/debian/manifest-aarch64.txt"
sort -u "$X86/sources.txt" "$ARM/sources.txt" >"$S/debian/sources.txt"
log "the Debian source packages of $(wc -l <"$S/debian/sources.txt") source package versions"
python3 -I "$REPO/deploy/guest/debian_sources.py" fetch --sources "$S/debian/sources.txt" --out "$WORK/debian" \
  --archive "$(pin debian url)" "$(fetch debian)" --archive "$(pin debian-security url)" "$(fetch debian-security)"
cp -R "$WORK/debian/." "$S/debian/"
# The copyright files of both images; a package in both has the same one.
for f in "$X86/copyright/"* "$ARM/copyright/"*; do
  [ -e "$S/licenses/copyright/$(basename "$f")" ] || cp "$f" "$S/licenses/copyright/"
done
python3 -I "$REPO/deploy/guest/debian_sources.py" licenses --copyright "$S/licenses/copyright" --out "$WORK/licenses.tsv"

# --- What the folder holds. --------------------------------------------------------
sha_of() { sha256sum "$1" | cut -d' ' -f1; }
{
  echo "Each package in 6529 AI's Linux guest images and its licenses, from"
  echo "the License: fields of its copyright file, which source/licenses/copyright/"
  echo "holds whole. The kernel is Linux $KVER, under the GNU General Public"
  echo "License, version 2 only, with the syscall note (source/licenses/COPYING-linux)."
  echo "ai6529-init, the images' init, is 6529 AI's own, under the Apache"
  echo "License 2.0 (source/licenses/Apache-2.0)."
  echo
  column -t -s "$(printf '\t')" "$WORK/licenses.tsv"
} >"$REL/LICENSES.txt"

cat >"$S/README.txt" <<EOF
The source of 6529 AI's Linux guest

This folder is the source of the two guest archives beside it,
6529-ai-guest-x86_64.tar.zst and 6529-ai-guest-arm64.tar.zst. 6529 built
them from the 6529 AI repository at commit $COMMIT
with build/build.sh, from the inputs build/guest.tsv pins.

linux/
  linux-$KVER.tar.xz          the kernel's source, from kernel.org
  firecracker-*.config         Firecracker's guest configs, which the
                               build starts from (build/guest.tsv)
  config-x86_64, config-aarch64
                               each kernel's whole config, as built
debian/
  manifest-*.txt               what build.sh made, with every Debian
                               package in each image and its version
  sources.txt                  the source package of each, and its version
  <package>_<version>/         that source package: its .dsc and the
                               files it names, from snapshot.debian.org
  sources.tsv                  each file's SHA-256, and what it was
                               checked against
build/                         build.sh, source.sh, guard.py, inputs.py, debian_sources.py,
                               guest.tsv and rust-toolchain.toml, as the
                               commit in build/COMMIT has them
licenses/                      the GPL version 2 (GPL-2.0, COPYING-linux),
                               the Apache License 2.0, and each package's
                               copyright file from the images

To rebuild an archive, run build/build.sh as root on Linux on that
processor, x86_64 or aarch64, from a checkout of the 6529 AI repository
at that commit, with mmdebstrap, Debian's archive keyring and rustup
installed:

  sudo deploy/guest/build.sh OUT

It fetches the kernel source and each Debian package from the URLs in
pins/guest.tsv, checks each against its SHA-256 there, and builds the
kernel and the image's file system inside a Debian build root from the
same snapshot. It prints the SHA-256 of what it made, and whether that
matches the pins.

To build only the kernel, unpack linux-$KVER.tar.xz, copy the config
for your processor to .config, and run make vmlinux (x86_64) or
make Image (aarch64). The image's programs are Debian's own packages;
each source package here builds with dpkg-source -x and
dpkg-buildpackage, as Debian's own are built.

ai6529-init, the images' init, is 6529 AI's own program, under the
Apache License 2.0. Its source is in the 6529 AI repository at that
commit, in crates/ai-guest.
EOF

cat >"$REL/README.txt" <<EOF
6529 AI's Linux guest

6529 AI's VM sessions each boot this Linux guest: the arm64 archive on a
Mac, the x86_64 archive on Windows, and on Linux where Firecracker runs
the sessions. 6529 AI downloads the archive for its processor the first
time sessions are turned on, and keeps it only when its SHA-256 matches
the one the app was built with.

  6529-ai-guest-x86_64.tar.zst   vmlinux, rootfs.ext4 and manifest.txt
  6529-ai-guest-arm64.tar.zst    Image, rootfs.ext4 and manifest.txt
  LICENSES.txt                    each package and its licenses
  SHA256SUMS                      the SHA-256 of every other file here
  source/                         the source of both archives:
                                  source/README.txt says what it holds
                                  and how to rebuild them

Each archive is a tar compressed with zstd: zstd -d then tar -x, or
tar --zstd -xf. The kernel is Linux $KVER, under the GNU General Public
License, version 2. The image is Debian 13 with python3, git, curl,
ca-certificates, procps and e2fsprogs, whose packages are under the GPL
and other licenses, as LICENSES.txt lists. Its init, ai6529-init, is
6529 AI's own, under the Apache License 2.0.

To check the files: sha256sum -c SHA256SUMS
EOF

(cd "$REL" && find . -type f ! -name SHA256SUMS -printf '%P\n' | LC_ALL=C sort | xargs -d '\n' sha256sum) >"$WORK/SHA256SUMS"
mv "$WORK/SHA256SUMS" "$REL/SHA256SUMS"

log "x86_64 archive: $(sha_of "$REL/6529-ai-guest-x86_64.tar.zst")  $(stat -c %s "$REL/6529-ai-guest-x86_64.tar.zst") bytes"
log "arm64 archive:  $(sha_of "$REL/6529-ai-guest-arm64.tar.zst")  $(stat -c %s "$REL/6529-ai-guest-arm64.tar.zst") bytes"
log "source/: $(du -sb "$S" | cut -f1) bytes in $(find "$S" -type f | wc -l) files; the folder: $(du -sb "$REL" | cut -f1) bytes"

# --- The CIDs. --------------------------------------------------------------------
# CIDv1, raw leaves, SHA-256, 1 MiB chunks: as deploy/ipfs/pin-from-urls.sh
# adds model files on 6529's origin, so its Kubo gives the same CIDs.
if [ -n "${KUBO:-}" ]; then
  export IPFS_PATH="$WORK/ipfs"
  [ -d "$IPFS_PATH" ] || "$KUBO" init --empty-repo >/dev/null
  add() { "$KUBO" add -Q -r --only-hash --cid-version=1 --raw-leaves --chunker=size-1048576 "$1"; }
  {
    printf 'folder\t%s\t%s\n' "$(add "$REL")" "$(du -sb "$REL" | cut -f1)"
    printf 'source\t%s\t%s\n' "$(add "$S")" "$(du -sb "$S" | cut -f1)"
    for f in 6529-ai-guest-x86_64.tar.zst 6529-ai-guest-arm64.tar.zst; do
      printf '%s\t%s\t%s\t%s\n' "$f" "$(add "$REL/$f")" "$(stat -c %s "$REL/$f")" "$(sha_of "$REL/$f")"
    done
  } >"$REL.cids"
  cat "$REL.cids"
fi
