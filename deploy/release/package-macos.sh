#!/usr/bin/env bash
# Builds the macOS disk image, a .dmg, from the tree build.sh staged:
#
#   deploy/release/build.sh macos-arm64
#   deploy/release/package-macos.sh
#
# It writes $OUT/dist/6529-ai-VERSION-macos-arm64.dmg, and the stage's
# build-info.json beside it for release.py manifest. The disk image, its
# volume named "6529 AI", holds a link to /Applications and the app:
#   6529 AI.app/Contents/MacOS/6529-ai-app     the app's program, the stage's
#                                              bin/6529-ai-app (crates/
#                                              ai-mac-app), which runs the
#                                              script below
#   6529 AI.app/Contents/Resources/6529-ai-app.sh
#                                              macos/app.sh, which sets the
#                                              service up as a LaunchAgent
#                                              and opens the page
#   6529 AI.app/Contents/Resources/6529-ai/    the rest of the staged tree:
#                                              the service, the command line,
#                                              the VM runner bin/6529-ai-vm,
#                                              the engines, Kubo, the
#                                              licenses, the two default
#                                              configs and build-info.json
#   6529 AI.app/Contents/Resources/uninstall.sh
#                                              removes the LaunchAgent, and
#                                              the data with --data
#   6529 AI.app/Contents/Resources/6529-ai.icns
#                                              the app's icon, from
#                                              icons/make_icons.py
#
# Nothing in it is signed beyond the ad-hoc signatures the linkers gave the
# programs, and the VM runner's, which carries the entitlement Apple's
# Virtualization framework needs (deploy/release/macos/vm/build.sh).
# sign-remote.sh macos sends the disk image to the signing workflow, which
# signs every program and the app with a Developer ID Application
# identity, notarizes and staples the app, makes the disk image again
# around it, and signs, notarizes and staples the disk image.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${OUT:-$REPO/target/release-pkg}"
TARGET=macos-arm64
STAGE="$OUT/stage/$TARGET"
VERSION=$(awk -F'"' '/^version/ {print $2; exit}' "$REPO/Cargo.toml")
WORK="$OUT/work/dmg-$TARGET"
DIST="$OUT/dist"
NAME="6529-ai-$VERSION-$TARGET.dmg"
VOLUME="6529 AI"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] || die "package-macos.sh runs on macOS, where hdiutil is"
[ -f "$STAGE/build-info.json" ] || die "no staged tree at $STAGE: run deploy/release/build.sh $TARGET first"
[ -f "$STAGE/bin/6529-ai-app" ] || die "the stage has no bin/6529-ai-app: run deploy/release/build.sh $TARGET again"
ICON="$REPO/deploy/release/icons/6529-ai.icns"
[ "$(head -c 4 "$ICON" 2>/dev/null)" = icns ] || die "no icon at $ICON: run python3 -I deploy/release/icons/make_icons.py"

rm -rf "$WORK"
app="$WORK/image/6529 AI.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources/6529-ai" "$DIST"

# --- The app. -----------------------------------------------------------------------
# macOS reads the app's processor from its program, so the program is the
# arm64 6529-ai-app; with a script there, a Mac without Rosetta asks for it.
cp -R "$STAGE/." "$app/Resources/6529-ai/"
mv "$app/Resources/6529-ai/bin/6529-ai-app" "$app/MacOS/6529-ai-app"
[ "$(lipo -archs "$app/MacOS/6529-ai-app")" = arm64 ] || die "6529-ai-app is not an arm64 program"
install -m 755 "$REPO/deploy/release/macos/app.sh" "$app/Resources/6529-ai-app.sh"
install -m 755 "$REPO/deploy/release/macos/uninstall.sh" "$app/Resources/uninstall.sh"
install -m 644 "$ICON" "$app/Resources/6529-ai.icns"
cat >"$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>6529 AI</string>
  <key>CFBundleDisplayName</key><string>6529 AI</string>
  <key>CFBundleIdentifier</key><string>io.6529.ai.app</string>
  <key>CFBundleExecutable</key><string>6529-ai-app</string>
  <key>CFBundleIconFile</key><string>6529-ai</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.3</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSUIElement</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright 2026 The 6529 AI Authors. Apache License 2.0.</string>
</dict>
</plist>
EOF
plutil -lint "$app/Info.plist" >/dev/null
bash -n "$app/Resources/6529-ai-app.sh"
bash -n "$app/Resources/uninstall.sh"
xattr -cr "$WORK/image"

# --- The disk image: the app, and a link to drag it onto. ----------------------------
ln -s /Applications "$WORK/image/Applications"
rm -f "$WORK/$NAME"
hdiutil create -volname "$VOLUME" -srcfolder "$WORK/image" -fs HFS+ -format UDZO -ov "$WORK/$NAME" >/dev/null

cp "$WORK/$NAME" "$DIST/$NAME"
cp "$STAGE/build-info.json" "$DIST/$NAME.build-info.json"
# A record of an earlier signing describes another file.
rm -f "$DIST/$NAME.signed.json"
echo "wrote $DIST/$NAME ($(du -h "$DIST/$NAME" | cut -f1))"
