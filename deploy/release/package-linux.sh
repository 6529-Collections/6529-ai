#!/usr/bin/env bash
# Builds the Linux packages, a .tar.gz with install.sh and a .deb, from
# the tree build.sh staged:
#
#   deploy/release/build.sh linux-x86_64-cpu
#   deploy/release/package-linux.sh linux-x86_64-cpu
#
# TARGET is linux-x86_64-cpu, linux-x86_64-cuda, linux-arm64-cpu or
# linux-arm64-cuda. It writes, in $OUT/dist:
#   6529-ai-VERSION-TARGET.tar.gz   a folder with install.sh and the files
#   6529-ai[-cuda]_VERSION_ARCH.deb the same files for apt, with the
#                                   updater's units (docs/updates.md)
# and each one's build-info.json beside it, for release.py manifest. Both
# install the same tree: /opt/6529-ai, the unit, the config in
# /etc/6529-ai and the data folder /var/lib/6529-ai (linux/setup.sh).
# It needs dpkg-deb, which Debian and Ubuntu carry.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${OUT:-$REPO/target/release-pkg}"
TARGET="${1:-}"
VERSION=$(awk -F'"' '/^version/ {print $2; exit}' "$REPO/Cargo.toml")
L="$REPO/deploy/release/linux"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }
case "$TARGET" in
  linux-x86_64-cpu) ARCH=amd64 DEB="6529-ai_${VERSION}_amd64.deb" ;;
  linux-x86_64-cuda) ARCH=amd64 DEB="6529-ai-cuda_${VERSION}_amd64.deb" ;;
  linux-arm64-cpu) ARCH=arm64 DEB="6529-ai_${VERSION}_arm64.deb" ;;
  linux-arm64-cuda) ARCH=arm64 DEB="6529-ai-cuda_${VERSION}_arm64.deb" ;;
  *) die "usage: package-linux.sh linux-x86_64-cpu|linux-x86_64-cuda|linux-arm64-cpu|linux-arm64-cuda" ;;
esac
STAGE="$OUT/stage/$TARGET"
WORK="$OUT/work/pkg-$TARGET"
DIST="$OUT/dist"
[ -f "$STAGE/build-info.json" ] || die "no staged tree at $STAGE: run deploy/release/build.sh $TARGET first"
command -v dpkg-deb >/dev/null || die "dpkg-deb is missing: apt-get install dpkg"

rm -rf "$WORK"
mkdir -p "$WORK" "$DIST"
# Package files must also work under the unprivileged service account.
# Leave the builder's stage and output directories at their original modes.
umask 022

# --- The tree both packages install under /opt/6529-ai. ----------------------------
tree="$WORK/tree"
mkdir -p "$tree/share"
cp -R "$STAGE/." "$tree/"
install -m 755 "$L/setup.sh" "$L/cpu-check.sh" "$L/uninstall.sh" "$L/folders.sh" "$tree/share/"
install -m 644 "$L/6529-ai.service" "$L/6529-ai-sandbox.service" "$tree/share/"
# The CUDA packages carry vLLM's installer and the wheels it pins, 110 KB,
# and nothing of vLLM: it is opt-in, and downloads its wheels itself.
case "$TARGET" in
  *-cuda)
    install -m 755 "$L/vllm-install.sh" "$tree/share/"
    install -m 644 "$REPO/pins/vllm.tsv" "$tree/share/"
    ;;
esac

# The stage may have been built under a different umask.
chmod -R u=rwX,go=rX "$tree"

# --- The .tar.gz. --------------------------------------------------------------------
name="6529-ai-$VERSION-$TARGET"
mkdir -p "$WORK/tar/$name"
cp -R "$tree/." "$WORK/tar/$name/"
install -m 755 "$L/install.sh" "$WORK/tar/$name/install.sh"
tar -C "$WORK/tar" --owner=0 --group=0 --numeric-owner -czf "$DIST/$name.tar.gz" "$name"
cp "$STAGE/build-info.json" "$DIST/$name.tar.gz.build-info.json"
echo "wrote $DIST/$name.tar.gz ($(du -h "$DIST/$name.tar.gz" | cut -f1))"

# --- The .deb. -----------------------------------------------------------------------
pkg=6529-ai
conflicts=6529-ai-cuda
case "$TARGET" in *-cuda) pkg=6529-ai-cuda conflicts=6529-ai ;; esac
deb="$WORK/deb"
mkdir -p "$deb/opt/6529-ai" "$deb/lib/systemd/system" "$deb/usr/bin" "$deb/DEBIAN"
cp -R "$tree/." "$deb/opt/6529-ai/"
install -m 644 "$L/6529-ai.service" "$deb/lib/systemd/system/6529-ai.service"
# The sandbox helper, off until the person turns it on.
install -m 644 "$L/6529-ai-sandbox.service" "$deb/lib/systemd/system/6529-ai-sandbox.service"
# The updater's units, in the .deb alone: a .tar.gz install updates by hand.
install -m 644 "$L/6529-ai-update.service" "$L/6529-ai-update.timer" "$L/6529-ai-update.path" "$deb/lib/systemd/system/"
ln -s /opt/6529-ai/bin/6529-ai-cli "$deb/usr/bin/6529-ai-cli"
glibc=$(sed -n 's/.*"min_glibc": "\(2\.[0-9]*\)".*/\1/p' "$STAGE/build-info.json")
size=$(du -sk "$deb/opt" | cut -f1)
gpu=""
case "$TARGET" in
  *-cuda) gpu=" Its engines run on NVIDIA GPUs through CUDA 12.9, and need NVIDIA's driver 575 or later." ;;
esac
# Debian sorts a version with ~ before the same version without it, so
# 0.1.0~rc.1 comes before 0.1.0. With the release's own 0.1.0-rc.1, -rc.1
# would be a Debian revision, and dpkg would put it after 0.1.0.
debversion=$(printf '%s' "$VERSION" | sed 's/-/~/')
cat >"$deb/DEBIAN/control" <<EOF
Package: $pkg
Version: $debversion
Architecture: $ARCH
Maintainer: The 6529 AI Authors
Installed-Size: $size
Depends: libc6 (>= ${glibc:-2.34}), libstdc++6, libgcc-s1, debconf (>= 0.5) | debconf-2.0, passwd
Recommends: acl, ffmpeg, nftables, iproute2, e2fsprogs
Conflicts: $conflicts
Replaces: $conflicts
Section: misc
Priority: optional
Description: open-weights AI models on this computer, and the 6529 AI network
 6529 AI runs open-weights models from the interim registry on IPFS and
 serves them through an OpenAI-compatible API and a page on 127.0.0.1. It
 also uses models that other computers on the 6529 AI network offer.$gpu
 It runs as the systemd service 6529-ai, as the user ai6529, with its data
 in /var/lib/6529-ai. VM and hosting sessions run in gVisor through the
 sandbox helper, 6529-ai-sandbox, which runs as root and is off until you
 turn it on.
EOF
install -m 644 "$L/debian/templates" "$deb/DEBIAN/templates"
install -m 755 "$L/debian/config" "$L/debian/postinst" "$L/debian/prerm" "$L/debian/postrm" "$deb/DEBIAN/"
dpkg-deb --root-owner-group -Zxz --build "$deb" "$DIST/$DEB" >/dev/null
cp "$STAGE/build-info.json" "$DIST/$DEB.build-info.json"
echo "wrote $DIST/$DEB ($(du -h "$DIST/$DEB" | cut -f1))"
