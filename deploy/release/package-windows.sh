#!/usr/bin/env bash
# Builds the Windows installer from the two trees build.sh staged, the
# CPU one and the Vulkan one. Run it in Git Bash:
#
#   deploy/release/build.sh windows-x64-cpu
#   deploy/release/build.sh windows-x64-vulkan
#   deploy/release/package-windows.sh [STEP]
#
# It writes $OUT/dist/6529-ai-VERSION-windows-x64-setup.exe with Inno
# Setup 6's compiler, ISCC, which it looks for in Program Files unless
# ISCC names it, and each stage's build-info.json beside it for
# release.py manifest. windows/6529-ai.iss says what the installer does.
#
# STEP is one of:
#   all        the default: lays out the installer's files and builds it,
#              with nothing signed
#   layout     lays out the files in $OUT/work/pkg-windows-x64/src, and
#              has Inno Setup write its uninstaller, uninst-*.e32, into
#              .../uninstaller for signing; builds no installer
#   installer  builds the installer from the files layout left, once
#              their programs and the uninstaller are signed
# sign-remote.sh windows runs layout, signs the programs and the
# uninstaller through the signing workflow, runs installer, and signs the
# installer.
set -euo pipefail
export MSYS_NO_PATHCONV=1

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${OUT:-$REPO/target/release-pkg}"
STEP="${1:-all}"
VERSION=$(awk -F'"' '/^version/ {print $2; exit}' "$REPO/Cargo.toml")
WORK="$OUT/work/pkg-windows-x64"
DIST="$OUT/dist"
NAME="6529-ai-$VERSION-windows-x64-setup.exe"
ISCC="${ISCC:-/c/Program Files (x86)/Inno Setup 6/ISCC.exe}"
src="$WORK/src"
uninstaller="$WORK/uninstaller"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }
case "$STEP" in all | layout | installer) ;; *) die "usage: package-windows.sh [all|layout|installer]" ;; esac
case "$(uname -s)" in MINGW* | MSYS*) ;; *) die "package-windows.sh runs in Git Bash on Windows" ;; esac
[ -x "$ISCC" ] || die "Inno Setup's compiler is not at $ISCC: install Inno Setup 6, or set ISCC"
for t in cpu vulkan; do
  [ -f "$OUT/stage/windows-x64-$t/build-info.json" ] || die "no staged tree for windows-x64-$t: run build.sh windows-x64-$t first"
done

layout() {
  local cpu="$OUT/stage/windows-x64-cpu" vulkan="$OUT/stage/windows-x64-vulkan" f t p
  # The service, the command line and OpenVMM don't depend on the
  # engines' backend, so both stages must hold the same ones.
  for f in bin/6529-ai.exe bin/6529-ai-cli.exe bin/6529-ai-tray.exe bin/openvmm.exe; do
    cmp -s "$cpu/$f" "$vulkan/$f" || die "$f differs between the two stages: build both from one checkout"
  done
  rm -rf "$WORK"
  mkdir -p "$src/engines" "$src/config" "$src/share" "$src/build-info" "$DIST"
  cp -R "$cpu/bin" "$cpu/kubo" "$cpu/licenses" "$src/"
  cp -R "$cpu/engines" "$src/engines/cpu"
  cp -R "$vulkan/engines" "$src/engines/vulkan"
  for t in cpu vulkan; do
    for p in alone validator; do
      cp "$OUT/stage/windows-x64-$t/config/$p.toml" "$src/config/$t-$p.toml"
    done
    cp "$OUT/stage/windows-x64-$t/build-info.json" "$src/build-info/windows-x64-$t.json"
  done
  cp "$REPO/deploy/release/windows/service.ps1" "$REPO/deploy/release/windows/sessions.ps1" "$src/share/"
}

# The icon and the wizard's pictures, which icons/make_icons.py draws from
# 6529's glyph. Both steps pass the same ones, since the uninstaller that
# layout has signed carries the icon.
icons="$REPO/deploy/release/icons"
[ -f "$icons/6529-ai.ico" ] && [ -f "$icons/wizard-164x314.png" ] && [ -f "$icons/wizard-small-55.png" ] \
  || die "the icons are missing from $icons: run python -I deploy/release/icons/make_icons.py"

iscc() { # extra ISCC arguments...
  "$ISCC" /Q "/DVERSION=$VERSION" "/DSRC=$(cygpath -w "$src")" "/DOUT=$(cygpath -w "$WORK")" \
    "/DICONS=$(cygpath -w "$icons")" "$@" "$(cygpath -w "$REPO/deploy/release/windows/6529-ai.iss")"
}

finish() {
  cp "$WORK/$NAME" "$DIST/$NAME"
  for t in cpu vulkan; do
    cp "$OUT/stage/windows-x64-$t/build-info.json" "$DIST/$NAME.windows-x64-$t.build-info.json"
  done
  # A record of an earlier signing describes another file.
  rm -f "$DIST/$NAME.signed.json"
  echo "wrote $DIST/$NAME ($(du -h "$DIST/$NAME" | cut -f1))"
}

case "$STEP" in
  all)
    layout
    iscc || die "ISCC failed"
    finish
    ;;
  layout)
    layout
    mkdir -p "$uninstaller"
    # With a signed uninstaller asked for and no signing tool, ISCC writes
    # the uninstaller into this folder, asks for it to be signed, and stops.
    if iscc "/DSIGNED_UNINSTALLER_DIR=$(cygpath -w "$uninstaller")" >"$WORK/layout-iscc.log" 2>&1; then
      die "ISCC built an installer instead of asking for its uninstaller to be signed; see $WORK/layout-iscc.log"
    fi
    grep -q "Signed uninstaller mode is enabled" "$WORK/layout-iscc.log" \
      || die "ISCC failed; see $WORK/layout-iscc.log"
    shopt -s nullglob
    u=("$uninstaller"/uninst-*.e32)
    [ "${#u[@]}" = 1 ] || die "ISCC left ${#u[@]} uninstallers in $uninstaller, not one"
    echo "laid out $src"
    echo "to sign: the programs under it, and ${u[0]}"
    ;;
  installer)
    [ -d "$src/bin" ] || die "nothing laid out in $src: run package-windows.sh layout first"
    shopt -s nullglob
    u=("$uninstaller"/uninst-*.e32)
    [ "${#u[@]}" = 1 ] || die "$uninstaller holds ${#u[@]} uninstallers, not one: run package-windows.sh layout"
    iscc "/DSIGNED_UNINSTALLER_DIR=$(cygpath -w "$uninstaller")" \
      || die "ISCC failed; it refuses an uninstaller in $uninstaller that carries no signature"
    finish
    ;;
esac
