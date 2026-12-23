#!/bin/sh
# Installs 6529 AI from this folder, the unpacked .tar.gz, as a systemd
# service, starts it, and prints the page's sign-in link. Run it as root:
#
#   sudo ./install.sh [--alone | --beside-validator]
#
# Without either flag it asks, when it runs in a terminal, and takes
# --alone when it doesn't. It puts the programs in /opt/6529-ai, the
# config in /etc/6529-ai, the data folder in /var/lib/6529-ai, the unit in
# /etc/systemd/system/6529-ai.service and a link to the command line in
# /usr/local/bin. The sandbox helper's unit goes beside the service's, off
# until you turn it on. /opt/6529-ai/share/uninstall.sh removes them.
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
APP=/opt/6529-ai
placement=""

die() { echo "error: $*" >&2; exit 1; }
for a in "$@"; do
  case "$a" in
    --alone) placement=alone ;;
    --beside-validator) placement=validator ;;
    -h | --help) sed -n '2,12p' "$0" | cut -c3-; exit 0 ;;
    *) die "unknown argument $a; see --help" ;;
  esac
done

[ "$(id -u)" = 0 ] || die "run it as root: sudo $0 $*"
command -v systemctl >/dev/null || die "this install needs systemd, and systemctl is not here"
[ -f "$HERE/build-info.json" ] || die "run it from the unpacked folder: build-info.json is not beside it"

# Keep the package manager's service and its automatic updates together.
if command -v dpkg-query >/dev/null; then
  if dpkg-query -S "$APP/bin/6529-ai" >/dev/null 2>&1; then
    die "A Debian package owns 6529 AI. Use the .deb to update it. Remove the package before switching to the archive."
  elif [ "$?" -ne 1 ]; then
    die "Could not check which Debian package owns 6529 AI. Check dpkg before you try again."
  fi
fi

# --- This package must fit the machine. -------------------------------------------
arch=$(uname -m)
target=$(sed -n 's/^  "target": "\(.*\)",$/\1/p' "$HERE/build-info.json")
case "$target:$arch" in
  linux-x86_64-*:x86_64 | linux-arm64-*:aarch64) ;;
  *) die "this package is for $target, and this computer is $arch" ;;
esac
need=$(sed -n 's/.*"min_glibc": "2\.\([0-9]*\)".*/\1/p' "$HERE/build-info.json")
have=$(ldd --version 2>/dev/null | head -n 1 | sed -n 's/.* 2\.\([0-9]*\)$/\1/p')
if [ -n "$need" ] && [ -n "$have" ] && [ "$have" -lt "$need" ]; then
  die "6529 AI needs glibc 2.$need or later, and this system has 2.$have: Ubuntu 22.04 or Debian 12 or later"
fi

# --- The choice of spec section 1.1: alone, or beside a validator. -----------------
if [ -z "$placement" ]; then
  if [ -t 0 ]; then
    cat <<'EOF'
Does a 6529 validator run on this computer too?

  1) No: 6529 AI alone on this computer.
  2) Yes: 6529 AI beside a validator. 6529 AI then runs below normal
     priority, so the validator's work goes first.

We recommend a separate computer for the validator. On one computer, a
flaw in an engine that an attacker exploits can reach the validator's
keys, and a busy model can slow the validator's votes. Others can also link
your validator to your 6529 AI by when the computer is on.

EOF
    printf 'Choose 1 or 2 [1]: '
    read -r answer
    case "${answer:-1}" in
      1) placement=alone ;;
      2) placement=validator ;;
      *) die "answer 1 or 2" ;;
    esac
  else
    placement=alone
  fi
fi

# --- The files. ------------------------------------------------------------------
if systemctl is-active --quiet 6529-ai.service; then
  systemctl stop 6529-ai.service
fi
install -d -m 755 "$APP"
for d in bin engines lib kubo sandbox licenses config share; do
  rm -rf "${APP:?}/$d"
  if [ -d "$HERE/$d" ]; then
    cp -R "$HERE/$d" "$APP/$d"
    # Both the person unpacking the archive and root can have a private umask.
    chmod -R u=rwX,go=rX "$APP/$d"
  fi
done
install -m 644 "$HERE/build-info.json" "$APP/build-info.json"
chown -R root:root "$APP"
chmod -R go-w "$APP"
install -m 644 "$APP/share/6529-ai.service" /etc/systemd/system/6529-ai.service
install -m 644 "$APP/share/6529-ai-sandbox.service" /etc/systemd/system/6529-ai-sandbox.service
ln -sfn "$APP/bin/6529-ai-cli" /usr/local/bin/6529-ai-cli

exec "$APP/share/setup.sh" "$placement"
