#!/bin/sh
# Removes 6529 AI that install.sh put on this computer: stops the service
# and deletes the programs, the unit and the command line's link. The
# config, the data folder with your models and keys, and the user ai6529
# stay unless you add --purge:
#
#   sudo /opt/6529-ai/share/uninstall.sh [--purge]
#
# --purge also deletes /etc/6529-ai, /var/lib/6529-ai, the sandbox
# helper's /var/lib/6529-ai-sandbox and the user, and the place for chats'
# folders, /var/lib/6529-ai-folders, with its group when it is empty. That
# can't be undone. A .deb install is removed with apt instead.
set -eu

[ "$(id -u)" = 0 ] || { echo "error: run it as root: sudo $0 $*" >&2; exit 1; }
if dpkg-query -W -f '${Status}' 6529-ai 2>/dev/null | grep -q 'install ok'; then
  echo "error: the .deb installed 6529 AI; remove it with: sudo apt remove 6529-ai (or apt purge)" >&2
  exit 1
fi
systemctl disable --now 6529-ai.service >/dev/null 2>&1 || true
# The helper ends every session as it stops.
systemctl disable --now 6529-ai-sandbox.service >/dev/null 2>&1 || true
rm -f /etc/systemd/system/6529-ai.service /etc/systemd/system/6529-ai-sandbox.service /usr/local/bin/6529-ai-cli
systemctl daemon-reload
rm -rf /opt/6529-ai
if [ "${1:-}" = --purge ]; then
  rm -rf /etc/6529-ai /var/lib/6529-ai /var/lib/6529-ai-sandbox
  if getent passwd ai6529 >/dev/null; then userdel ai6529; fi
  if getent group ai6529 >/dev/null; then groupdel ai6529 2>/dev/null || true; fi
  if [ -d /var/lib/6529-ai-folders ] && ! rmdir /var/lib/6529-ai-folders 2>/dev/null; then
    echo "6529 AI: kept /var/lib/6529-ai-folders, which still holds chats' folders, and its group 6529-ai-folders; delete them when you no longer need them: sudo rm -r /var/lib/6529-ai-folders && sudo groupdel 6529-ai-folders"
  elif getent group 6529-ai-folders >/dev/null; then
    groupdel 6529-ai-folders 2>/dev/null || true
  fi
  echo "6529 AI: removed, with its config, its data folder and the user ai6529"
else
  echo "6529 AI: removed; the config in /etc/6529-ai and the data folder /var/lib/6529-ai stay"
fi
