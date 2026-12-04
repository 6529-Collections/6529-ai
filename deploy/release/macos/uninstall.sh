#!/bin/bash
# Removes 6529 AI's background service from this Mac for you: stops the
# service and deletes your LaunchAgents, ~/Library/LaunchAgents/io.6529.ai.plist,
# the updater's io.6529.ai.updater.plist with the updater's folder, and the
# menu bar icon's io.6529.ai.menu.plist.
# Your data folder, with the config, your models and keys, stays unless
# you add --data:
#
#   "/Applications/6529 AI.app/Contents/Resources/uninstall.sh" [--data]
#
# --data also deletes ~/Library/Application Support/6529-ai and
# ~/Library/Logs/6529-ai.log. That can't be undone. Run it as yourself,
# without sudo. Then drag 6529 AI from Applications to the Trash.
set -euo pipefail
PATH=/usr/bin:/bin:/usr/sbin:/sbin

LABEL=io.6529.ai
uid=$(id -u)
case "${1:-}" in "" | --data) ;; *) echo "uninstall.sh: --data or nothing, not $1" >&2; exit 2 ;; esac
if [ "$uid" = 0 ]; then
  echo "uninstall.sh: run it as the person who set 6529 AI up, without sudo" >&2
  exit 2
fi
agent="$HOME/Library/LaunchAgents/$LABEL.plist"
data="$HOME/Library/Application Support/6529-ai"

# The programs folder the agent ran, which may be another copy of the app.
res=""
if [ -f "$agent" ]; then
  prog=$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:0' "$agent" 2>/dev/null || true)
  case "$prog" in */bin/6529-ai) res=${prog%/bin/6529-ai} ;; esac
fi
launchctl bootout "gui/$uid/$LABEL" >/dev/null 2>&1 || true
for _ in $(seq 1 60); do
  launchctl print "gui/$uid/$LABEL" >/dev/null 2>&1 || break
  sleep 1
done
rm -f "$agent"
echo "6529 AI: stopped the service and removed $agent"
# The updater's agent, and its folder with the release it kept for going back.
launchctl bootout "gui/$uid/$LABEL.updater" >/dev/null 2>&1 || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.updater.plist"
rm -rf "$HOME/Library/Application Support/6529 AI"
echo "6529 AI: removed the updater's LaunchAgent and its folder"
# The menu bar icon's agent; booting it out ends the icon.
launchctl bootout "gui/$uid/$LABEL.menu" >/dev/null 2>&1 || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.menu.plist" "$HOME/Library/Application Support/6529-ai/tray.lock"
echo "6529 AI: removed the menu bar icon and its LaunchAgent"
# Engines the service started, if any outlived it.
if [ -n "$res" ]; then
  ps -U "$uid" -o pid=,command= | while read -r pid cmd; do
    case "$cmd" in "$res"/*) kill "$pid" 2>/dev/null || true ;; esac
  done
fi
if [ "${1:-}" = --data ]; then
  rm -rf "$data" "$HOME/Library/Logs/6529-ai.log" "$HOME/Library/Logs/6529-ai-updater.log" "$HOME/Library/Logs/6529-ai-menu.log"
  echo "6529 AI: deleted the data folder $data and the log"
else
  echo "6529 AI: kept the data folder $data"
fi
echo "6529 AI: now drag 6529 AI from Applications to the Trash"
