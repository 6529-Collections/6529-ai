#!/usr/bin/env bash
# Builds the VM runner of 6529 AI on a Mac, 6529-ai-vm, from main.swift
# beside this script, and signs it ad hoc with the entitlement Apple's
# Virtualization framework needs, com.apple.security.virtualization
# (6529-ai-vm.entitlements):
#
#   deploy/release/macos/vm/build.sh OUT
#
# It writes OUT/6529-ai-vm, an arm64 program for macOS 13.3 or later. It
# needs swiftc, which the Xcode Command Line Tools carry, the same tools
# the Rust build links with; it uses no Swift package. The release's
# signing replaces the ad-hoc signature with a Developer ID, with the
# same entitlements file and the hardened runtime (deploy/release/README.md).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:?usage: deploy/release/macos/vm/build.sh OUT}"
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] || die "the VM runner builds on macOS, where swiftc and the Virtualization framework are"
command -v swiftc >/dev/null || die "swiftc not found: install the Xcode Command Line Tools (xcode-select --install)"
mkdir -p "$OUT"
swiftc -O -swift-version 5 -target arm64-apple-macos13.3 -framework Virtualization \
  -o "$OUT/6529-ai-vm" "$HERE/main.swift"
codesign --force --sign - --options runtime --entitlements "$HERE/6529-ai-vm.entitlements" "$OUT/6529-ai-vm"
codesign -d --entitlements - "$OUT/6529-ai-vm" 2>/dev/null | grep -q com.apple.security.virtualization \
  || die "$OUT/6529-ai-vm lacks com.apple.security.virtualization after signing"
echo "built $OUT/6529-ai-vm"
