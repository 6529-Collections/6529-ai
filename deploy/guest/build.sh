#!/usr/bin/env bash
# Builds the guest kernel and image for VM sessions from the inputs pinned
# in pins/guest.tsv, for the processor of the machine it runs on, and
# prints the SHA-256 of what it made. On x86_64, for Firecracker:
#
#   OUT/vmlinux       a Linux kernel from kernel.org's source, configured
#                     from Firecracker's own x86_64 guest config
#   OUT/rootfs.ext4   Debian from snapshot.debian.org, with ai6529-init from
#                     this repository as its init
#   OUT/manifest.txt  the inputs, the compiler, and every Debian package
#   OUT/6529-ai-guest-x86_64.tar.zst
#                     the three files above in one tar, compressed with
#                     zstd: what 6529 publishes and the app downloads
#
# On 64-bit ARM (aarch64), for Apple's Virtualization framework on a Mac,
# the kernel is OUT/Image, the uncompressed form that framework boots,
# configured from Firecracker's aarch64 guest config with the devices that
# framework gives a VM added: PCI, the virtio console and the virtio
# random number generator. The image is the same Debian, for arm64, and
# the archive is OUT/6529-ai-guest-arm64.tar.zst.
#
# For the source bundle (deploy/guest/source.sh) it also leaves
# OUT/kernel.config, the kernel's whole config, OUT/sources.txt, the
# Debian source package and version of every package in the image, and
# OUT/copyright/, each package's copyright file from the image.
#
# Run it as root on Linux, with mmdebstrap, the Debian archive keyring and
# rustup installed (Ubuntu 24.04: apt-get install mmdebstrap
# debian-archive-keyring):
#
#   sudo deploy/guest/build.sh OUT
#
# The kernel and the image's file system are made inside a Debian build
# root from the same snapshot, so the compiler and e2fsprogs are pinned
# too. ai6529-init is built here with the Rust toolchain that
# rust-toolchain.toml names, for the processor's linux-musl target, so it
# is one static file. Downloads are kept in WORK/cache (OUT/work unless
# WORK is set) and checked against pins/guest.tsv before use.
set -euo pipefail

# Use dedicated, initially empty output and work folders. An interrupted
# run or an older cache needs inspection. Leave it in place and choose
# fresh folders. Linux needs Python 3.10+ and util-linux unshare.
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  [ "$(id -u)" = 0 ] || { echo "The guest build needs root on Linux." >&2; exit 1; }
  here="$(cd "$(dirname "$0")" && pwd -P)"
  previous=$(readlink /proc/self/ns/mnt)
  exec unshare --mount --propagation private -- python3 -I "$here/guard.py" run \
    "${1:?usage: deploy/guest/build.sh OUT}" "${WORK-}" "$previous"
fi

# guard.py runs this function in the private namespace with both folders locked.
build_guest() {
guard() { python3 -I "$REPO/deploy/guest/guard.py" "$@"; }
guard check
JOBS="${JOBS:-$(nproc)}"
PINS="$REPO/pins/guest.tsv"

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "run this as root: mmdebstrap and the build root need it"
# Each processor's rows in pins/guest.tsv: the kernel config, and what the
# build makes. The kernel's source and Debian's release files serve both.
case "$(uname -m)" in
  x86_64)
    ARCH=x86_64 TARGET=x86_64-unknown-linux-musl
    KERNEL_ROW=kernel-config KERNEL_MAKE=vmlinux KERNEL_FILE=vmlinux KERNEL_OUT=vmlinux
    ARCHIVE=6529-ai-guest-x86_64.tar.zst
    OUT_ROWS="vmlinux:vmlinux rootfs.ext4:rootfs.ext4 $ARCHIVE:$ARCHIVE"
    ;;
  aarch64)
    ARCH=aarch64 TARGET=aarch64-unknown-linux-musl
    KERNEL_ROW=kernel-config-arm64 KERNEL_MAKE=Image KERNEL_FILE=arch/arm64/boot/Image KERNEL_OUT=Image
    ARCHIVE=6529-ai-guest-arm64.tar.zst
    OUT_ROWS="Image:Image-arm64 rootfs.ext4:rootfs-arm64.ext4 $ARCHIVE:$ARCHIVE"
    ;;
  *) die "pins/guest.tsv pins inputs for x86_64 and aarch64, not $(uname -m)" ;;
esac
command -v mmdebstrap >/dev/null || die "mmdebstrap not found (apt-get install mmdebstrap)"
KEYRING=/usr/share/keyrings/debian-archive-keyring.gpg
[ -f "$KEYRING" ] || die "$KEYRING not found (apt-get install debian-archive-keyring)"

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
      || die "$name: $url has SHA-256 $(sha256sum "$dest" | cut -d' ' -f1) and $(stat -c %s "$dest") bytes; pins/guest.tsv says $sha and $bytes"
  fi
  echo "$dest"
}

# --- The Debian snapshot. --------------------------------------------------------
# The pin is the snapshot's signed release file, which holds the hashes of
# every package list, which hold the hash of every package.
SNAPSHOT=$(pin debian url)
SNAPSHOT=${SNAPSHOT%/dists/*}
SUITE=$(pin debian release)
STAMP=$(basename "$SNAPSHOT")
# Every timestamp in the build is the snapshot's, so two builds agree.
export SOURCE_DATE_EPOCH
SOURCE_DATE_EPOCH=$(date -u -d "$(sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3 \4:\5:\6/' <<<"$STAMP")" +%s)
export E2FSPROGS_FAKE_TIME=$SOURCE_DATE_EPOCH
inrelease=$(fetch debian)
log "Debian $SUITE at $STAMP: release file $(sha256sum "$inrelease" | cut -c1-16) matches the pin"
SECURITY=$(pin debian-security url)
SECURITY=${SECURITY%/dists/*}
security_release=$(fetch debian-security)
MIRRORS=("deb $SNAPSHOT $SUITE main" "deb $SECURITY $SUITE-security main")
# A snapshot's security release file expires a week after it was signed;
# the pin is what vouches for it here.
APTOPT=(--aptopt='Acquire::Check-Valid-Until "false"')

# --- The build root: Debian's compiler, e2fsprogs, tar and zstd. --------------
BUILDER="$WORK/builder"
unset GUEST_REBUILT
GUEST_BUILDER=$(guard check "$BUILDER")
inputs() { python3 -I "$REPO/deploy/guest/inputs.py" "$@"; }
builder_key=$(inputs key "$ARCH" "$SOURCE_DATE_EPOCH" "$inrelease" "$security_release")
if [ "$GUEST_BUILDER" = null ] || [ ! -x "$BUILDER/usr/bin/gcc" ] || [ ! -x "$BUILDER/usr/bin/zstd" ] \
  || [ "$(cat "$BUILDER/.snapshot" 2>/dev/null)" != "$builder_key" ]; then
  log "making the build root"
  guard remove "$BUILDER"
  mmdebstrap --quiet --variant=minbase --keyring="$KEYRING" "${APTOPT[@]}" --format=directory \
    --include=build-essential,bc,bison,flex,libelf-dev,libssl-dev,xz-utils,cpio,dwarves,e2fsprogs,libarchive13t64,zstd \
    "$SUITE" "$BUILDER" "${MIRRORS[@]}"
  GUEST_BUILDER=$(guard created)
  export GUEST_REBUILT=1
  echo "$builder_key" >"$BUILDER/.snapshot"
fi
export GUEST_BUILDER
guard check

in_builder() { # command... -> runs it in the build root, with /dev and /proc
  guard inside env -i LC_ALL=C.UTF-8 PATH=/usr/sbin:/usr/bin:/sbin:/bin SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" \
    E2FSPROGS_FAKE_TIME="$SOURCE_DATE_EPOCH" HOME=/root "$@"
}

# --- The kernel. ---------------------------------------------------------------
KERNEL_TAR=$(fetch linux)
KERNEL_CONFIG=$(fetch "$KERNEL_ROW")
KVER=$(pin linux release)
SRC="$BUILDER/build/linux-$KVER"
guard check "$SRC"
# The recipe changes the pinned config. Include the build root's snapshot too.
key=$(inputs key "$ARCH" "$builder_key" "$KERNEL_TAR" "$KERNEL_CONFIG" "$REPO/deploy/guest/build.sh")
reuse=$(inputs reuse "$key" "$KERNEL_FILE" "$SRC")
if [ "$reuse" != yes ]; then
  log "building Linux $KVER with $JOBS jobs"
  guard remove "$SRC"
  mkdir -p "$SRC"
  tar -xJf "$KERNEL_TAR" -C "$SRC" --strip-components=1 --no-same-owner
  cp "$KERNEL_CONFIG" "$SRC/.config"
  # What the init and the host need, on top of Firecracker's config. No
  # modules: everything is built in, and nothing makes a signing key that
  # would differ from build to build.
  enable=(VIRTIO_VSOCKETS VSOCKETS IP_PNP OVERLAY_FS CGROUPS CGROUP_PIDS DEVTMPFS TMPFS EXT4_FS VIRTIO_BLK
    VIRTIO_NET UNIX INET PROC_FS SYSFS UNIX98_PTYS DEBUG_INFO_NONE)
  case "$ARCH" in
    # VMGENID, which Firecracker's config has already, reseeds the
    # kernel's generator when Firecracker loads a snapshot.
    x86_64) enable+=(SERIAL_8250_CONSOLE VMGENID) ;;
    # Apple's Virtualization framework puts its virtio devices on PCI, its
    # console on virtio (hvc0), and the time of day in a PL031 clock, which
    # the kernel reads at boot so the guest checks certificates against
    # the right date.
    aarch64)
      enable+=(PCI PCI_HOST_GENERIC VIRTIO_PCI VIRTIO_CONSOLE HW_RANDOM HW_RANDOM_VIRTIO RTC_CLASS RTC_HCTOSYS
        RTC_DRV_PL031)
      ;;
  esac
  disable=(MODULES DEBUG_INFO_BTF DEBUG_INFO_DWARF_TOOLCHAIN_DEFAULT DEBUG_INFO_DWARF4 DEBUG_INFO_DWARF5)
  args=()
  for o in "${enable[@]}"; do args+=(--enable "$o"); done
  for o in "${disable[@]}"; do args+=(--disable "$o"); done
  in_builder sh -c 'cd "$1" && shift && scripts/config "$@" && make -s olddefconfig' sh "/build/linux-$KVER" "${args[@]}"
  for o in "${enable[@]}"; do
    grep -qx "CONFIG_$o=y" "$SRC/.config" || die "the kernel config lost CONFIG_$o=y"
  done
  in_builder make -s -C "/build/linux-$KVER" -j "$JOBS" "$KERNEL_MAKE" \
    KBUILD_BUILD_TIMESTAMP="@$SOURCE_DATE_EPOCH" KBUILD_BUILD_USER=ai6529 KBUILD_BUILD_HOST=ai6529 \
    KBUILD_BUILD_VERSION=1 >"$WORK/kernel-build.log" 2>&1 \
    || die "the kernel build failed; see $WORK/kernel-build.log"
  inputs save "$key" "$KERNEL_FILE" "$SRC"
fi
install -m 644 "$SRC/$KERNEL_FILE" "$OUT/$KERNEL_OUT"
install -m 644 "$SRC/.config" "$OUT/kernel.config"

# --- ai6529-init, from this repository. ------------------------------------
TOOLCHAIN=$(awk -F'"' '/^channel/ {print $2}' "$REPO/rust-toolchain.toml")
log "building ai6529-init with Rust $TOOLCHAIN"
rustup target add --toolchain "$TOOLCHAIN" "$TARGET" >/dev/null
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
(cd "$REPO" && RUSTFLAGS="--remap-path-prefix=$REPO=/src --remap-path-prefix=$CARGO_HOME=/cargo" \
  CARGO_TARGET_DIR="$WORK/target" cargo build --release --locked -q -p ai-guest --target "$TARGET")
INIT="$WORK/target/$TARGET/release/ai6529-init"
if readelf -l "$INIT" | grep -q 'program interpreter'; then
  die "$INIT is not a static binary"
fi

# --- The root file system. -----------------------------------------------------
# A shell, coreutils, Python, git, curl and CA certificates, as gVisor
# sessions' images carry, and e2fsprogs, with which ai6529-init formats a
# blank workspace. Nothing in it starts a service: ai6529-init is the only
# init, and it starts the agent and nothing else. mmdebstrap copies the
# builder's hostname and DNS settings. Give the image a fixed hostname
# and remove the DNS settings. Guests reach the proxy by IP address.
log "making the root file system"
ROOT_TAR="$WORK/rootfs.tar"
mmdebstrap --quiet --variant=minbase --keyring="$KEYRING" "${APTOPT[@]}" --format=tar \
  --include=python3,git,curl,ca-certificates,procps,e2fsprogs \
  --customize-hook='install -m 755 "'"$INIT"'" "$1/usr/sbin/ai6529-init"' \
  --customize-hook='echo "agent:x:1000:1000:agent:/workspace:/bin/bash" >>"$1/etc/passwd"' \
  --customize-hook='echo "agent:x:1000:" >>"$1/etc/group"' \
  --customize-hook='printf "127.0.0.1 localhost\n::1 localhost ip6-localhost ip6-loopback\n" >"$1/etc/hosts"' \
  --customize-hook='echo ai6529 >"$1/etc/hostname"' \
  --customize-hook='rm -f "$1/etc/resolv.conf"' \
  --customize-hook='mkdir -p "$1/workspace"' \
  --customize-hook='find "$1" -xdev -type f -perm /6000 -exec chmod ug-s {} +' \
  --customize-hook='chroot "$1" dpkg-query -W -f="\${Package} \${Version}\n" >"'"$WORK/packages.txt"'"' \
  --customize-hook='chroot "$1" dpkg-query -W -f="\${source:Package} \${source:Version}\n" >"'"$WORK/sources.txt"'"' \
  "$SUITE" "$ROOT_TAR" "${MIRRORS[@]}"
tar -tf "$ROOT_TAR" | awk '$0 == "etc/resolv.conf" || $0 == "./etc/resolv.conf" { found = 1 }
  END { exit found }' || die "the guest archive failed its DNS settings check"
sort -u "$WORK/sources.txt" >"$OUT/sources.txt"
# Each package's copyright file, as the image holds it, for the source
# bundle's licenses.
guard remove "$OUT/copyright"
mkdir -p "$OUT/copyright"
inputs collect "$ROOT_TAR" "$WORK/packages.txt" "$OUT/copyright"

# The image has room for the files and a quarter more. It is mounted
# read-only under an overlay, so it needs no journal.
bytes=$(stat -c %s "$ROOT_TAR")
mib=$(( (bytes * 5 / 4) / 1048576 + 64 ))
guard check
rm -f "$BUILDER/build/rootfs.tar" "$BUILDER/build/rootfs.ext4"
mkdir -p "$BUILDER/build"
cp "$ROOT_TAR" "$BUILDER/build/rootfs.tar"
in_builder mke2fs -q -F -t ext4 -O ^has_journal -m 0 -L ai6529-root \
  -U 6529a16e-0000-4000-8000-000000006529 -E hash_seed=6529a16e-0000-4000-8000-000000006529,root_owner=0:0 \
  -d /build/rootfs.tar /build/rootfs.ext4 "${mib}M"
install -m 644 "$BUILDER/build/rootfs.ext4" "$OUT/rootfs.ext4"
guard check
rm -f "$BUILDER/build/rootfs.tar" "$BUILDER/build/rootfs.ext4"

# --- What was made. -----------------------------------------------------------
{
  echo "linux $KVER for $ARCH, config $(basename "$(pin "$KERNEL_ROW" url)") from Firecracker $(pin "$KERNEL_ROW" release)"
  echo "debian $SUITE at $STAMP"
  echo "gcc: $(chroot "$BUILDER" gcc --version | head -1)"
  echo "e2fsprogs: $(chroot "$BUILDER" mke2fs -V 2>&1 | head -1)"
  echo "rustc: $(rustc +"$TOOLCHAIN" --version)"
  echo "ai6529-init $(sha256sum "$INIT" | cut -d' ' -f1)"
  echo "packages:"
  sed 's/^/  /' "$WORK/packages.txt"
} >"$OUT/manifest.txt"

# --- The archive 6529 publishes. ------------------------------------------------
# One tar of the kernel, the image and the manifest, with every owner, mode
# and time fixed, compressed with the build root's zstd at level 19 and a
# 64 MiB window, in one thread, so two builds give the same bytes. The
# app's decoder accepts windows of up to 100 MB.
log "making $ARCHIVE"
guard remove "$BUILDER/build/pack"
rm -f "$BUILDER/build/guest.tar.zst"
mkdir -p "$BUILDER/build/pack"
install -m 644 "$OUT/$KERNEL_OUT" "$OUT/rootfs.ext4" "$OUT/manifest.txt" "$BUILDER/build/pack/"
in_builder sh -c 'cd /build/pack && tar --format=ustar --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 \
  --numeric-owner --mode=0644 -cf - "$@" | zstd -q -f -19 --long=26 -T1 -o /build/guest.tar.zst' \
  sh "$KERNEL_OUT" manifest.txt rootfs.ext4
install -m 644 "$BUILDER/build/guest.tar.zst" "$OUT/$ARCHIVE"
guard check
rm -f "$BUILDER/build/pack/"{"$KERNEL_OUT",manifest.txt,rootfs.ext4} "$BUILDER/build/guest.tar.zst"
rmdir "$BUILDER/build/pack"

for pair in $OUT_ROWS; do
  f=${pair%%:*} row=${pair#*:}
  sha=$(sha256sum "$OUT/$f" | cut -d' ' -f1)
  size=$(stat -c %s "$OUT/$f")
  if [ "$sha" = "$(pin "$row" sha256)" ] && [ "$size" = "$(pin "$row" bytes)" ]; then
    verdict="matches pins/guest.tsv"
  else
    verdict="differs from pins/guest.tsv"
  fi
  printf '%s  %s  %s bytes  %s\n' "$sha" "$OUT/$f" "$size" "$verdict"
done
guard check
}
