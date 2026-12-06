#!/bin/bash
# Checks 6529 AI.app on a Mac, as the person who uses it, logged in at the
# screen (the LaunchAgent needs that session). The app must be in
# /Applications, and this person must have no 6529 AI set up yet: no
# config and no LaunchAgent.
#
#   deploy/release/test-macos-app.sh [alone|validator] [MODEL]
#
# It answers the app's first question with the argument, alone unless
# given, instead of the dialog, then checks that:
#   - the app's Info.plist names its icon, Contents/Resources/6529-ai.icns;
#   - the LaunchAgent io.6529.ai is loaded and runs the service in the app,
#     and the config in the data folder points the engines and Kubo there;
#   - the LaunchAgent io.6529.ai.menu runs the app's program with "menu",
#     the menu bar icon, and its log shows the menu;
#   - 6529-ai-cli stop and start, which the menu runs, stop the service
#     and start it again;
#   - test-install.sh passes: the page, the command line, MODEL (qwen3-0.6b
#     unless given) fetched and answering a chat request, the sign-in link;
#   - launchctl kickstart -k restarts the service, which then lists MODEL;
#   - a second open changes nothing and leaves the service running;
#   - the app moved to ~/Applications and opened there points the agent and
#     the engine paths at its new place, and back again;
#   - a copy on a disk image sets nothing up;
#   - uninstall.sh --data removes the agents, the data folder and the log,
#     and leaves no process of the app, the menu bar icon's included.
# With DMG set to the disk image the app came from, it first checks that
# the app's updater accepts that disk image with Xcode's command line tools
# out of reach (DEVELOPER_DIR names no folder) and the network denied
# (sandbox-exec), as on most Macs and on one offline: `6529-ai-cli update
# check-disk-image`, the updater's own check.
# It prints each check and exits 1 at the first that fails.
set -uo pipefail
PATH=/usr/bin:/bin:/usr/sbin:/sbin

CHOICE="${1:-alone}"
MODEL="${2:-qwen3-0.6b}"
case "$CHOICE" in alone | validator) ;; *) echo "usage: test-macos-app.sh [alone|validator] [MODEL]" >&2; exit 2 ;; esac
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP="/Applications/6529 AI.app"
MOVED="$HOME/Applications/6529 AI.app"
DATA="$HOME/Library/Application Support/6529-ai"
CONFIG="$DATA/6529-ai.toml"
AGENT="$HOME/Library/LaunchAgents/io.6529.ai.plist"
LOGFILE="$HOME/Library/Logs/6529-ai.log"
JOB="gui/$(id -u)/io.6529.ai"
MENU_AGENT="$HOME/Library/LaunchAgents/io.6529.ai.menu.plist"
MENU_JOB="gui/$(id -u)/io.6529.ai.menu"
MENU_LOG="$HOME/Library/Logs/6529-ai-menu.log"

ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; exit 1; }
# runs_from TEXT: a process of this person's has TEXT in its command line.
# ps runs alone first, so the grep's own command line isn't among them.
runs_from() {
  local procs
  procs=$(ps -U "$(id -u)" -o command=)
  grep -qF "$1" <<<"$procs"
}
pid() { launchctl print "$JOB" 2>/dev/null | awk '$1 == "pid" {print $3; exit}'; }
program() { /usr/libexec/PlistBuddy -c 'Print :ProgramArguments:0' "$AGENT" 2>/dev/null; }
cli() { "$1/Contents/Resources/6529-ai/bin/6529-ai-cli" "${@:2}"; }
# open_app APP [ARG]: the app's program, as a double-click runs it.
open_app() { "$1/Contents/MacOS/6529-ai-app" "${@:2}"; }
# engine_paths_in APP: every engine and Kubo path in the config points into APP.
engine_paths_in() {
  local tree="$1/Contents/Resources/6529-ai/" n
  n=$(grep -c -F -e "llama_server = \"${tree}engines/llama-server\"" -e "whisper_server = \"${tree}engines/whisper-server\"" \
    -e "sd_server = \"${tree}engines/sd-server\"" -e "kubo = \"${tree}kubo/ipfs\"" "$CONFIG")
  [ "$n" = 4 ]
}
wait_service() { # APP: the service answers the command line within 60 s
  for _ in $(seq 1 60); do cli "$1" status >/dev/null 2>&1 && return 0; sleep 1; done
  return 1
}

[ "$(id -u)" != 0 ] || fail "run it as the person who uses the app, not as root"
[ -x "$APP/Contents/MacOS/6529-ai-app" ] || fail "no $APP: drag it from the disk image to Applications first"
[ ! -e "$CONFIG" ] || fail "$CONFIG exists: this person has 6529 AI set up already; run uninstall.sh --data first"
[ ! -e "$AGENT" ] || fail "$AGENT exists: run uninstall.sh first"
[ ! -e "$MOVED" ] || fail "$MOVED exists: remove it first"

# --- The updater's check of the disk image. ----------------------------------------------
if [ -n "${DMG:-}" ]; then
  [ -f "$DMG" ] || fail "DMG names no file: $DMG"
  if out=$(sandbox-exec -p '(version 1)(allow default)(deny network*)' \
    env DEVELOPER_DIR=/nonexistent "$APP/Contents/Resources/6529-ai/bin/6529-ai-cli" update check-disk-image "$DMG" 2>&1); then
    ok "with no developer tools and no network, the updater accepts the disk image: ${out##*: }"
  else
    fail "with no developer tools and no network, the updater refuses the disk image: $out"
  fi
fi

# --- The icon. ------------------------------------------------------------------------
icon=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$APP/Contents/Info.plist" 2>/dev/null)
[ "$icon" = 6529-ai ] || fail "the app's Info.plist names the icon '$icon', not 6529-ai"
[ "$(head -c 4 "$APP/Contents/Resources/6529-ai.icns" 2>/dev/null)" = icns ] \
  || fail "the app has no icon file at Contents/Resources/6529-ai.icns"
ok "the app's Info.plist names its icon, Contents/Resources/6529-ai.icns"

# --- The first open. ----------------------------------------------------------------
t0=$(date +%s)
open_app "$APP" "$CHOICE" || fail "the app's first open exited $?; $LOGFILE says why"
ok "the first open, answered $CHOICE, set up and opened the page in $(($(date +%s) - t0)) s"
plutil -lint "$AGENT" >/dev/null || fail "$AGENT is not a valid plist"
[ "$(program)" = "$APP/Contents/Resources/6529-ai/bin/6529-ai" ] || fail "the agent runs $(program)"
launchctl print "$JOB" | grep -q 'state = running' || fail "$JOB is not running"
first=$(pid)
ok "the LaunchAgent $JOB runs the service in the app, pid $first"
engine_paths_in "$APP" || fail "the config's engine and Kubo paths don't all point into $APP"
if [ "$CHOICE" = validator ]; then
  grep -qx 'low_priority = true' "$CONFIG" || fail "the config has no low_priority = true"
else
  ! grep -q '^\[guard\]' "$CONFIG" || fail "the config for alone has a [guard] section"
fi
[ "$(stat -f %Lp "$DATA")" = 700 ] || fail "the data folder's mode is $(stat -f %Lp "$DATA"), not 700"
ok "the config for $CHOICE points the engines and Kubo into the app; the data folder is the person's only"

# --- The menu bar icon. ---------------------------------------------------------------
plutil -lint "$MENU_AGENT" >/dev/null || fail "$MENU_AGENT is not a valid plist"
[ "$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:0' "$MENU_AGENT")" = "$APP/Contents/MacOS/6529-ai-app" ] \
  && [ "$(/usr/libexec/PlistBuddy -c 'Print :ProgramArguments:1' "$MENU_AGENT")" = menu ] \
  || fail "$MENU_AGENT doesn't run the app's program with menu"
for _ in $(seq 1 30); do grep -q 'shown, menu: ' "$MENU_LOG" 2>/dev/null && break; sleep 1; done
launchctl print "$MENU_JOB" | grep -q 'state = running' || fail "$MENU_JOB is not running; $MENU_LOG says why"
grep -q 'shown, menu: ' "$MENU_LOG" || fail "the menu bar icon didn't show its menu within 30 s; $MENU_LOG says why"
ok "the LaunchAgent $MENU_JOB runs the menu bar icon: $(grep 'menu: ' "$MENU_LOG" | tail -n 1 | sed 's/^.*menu: //')"

# --- Stop and Start, as the menu runs them. -----------------------------------------------
cli "$APP" stop || fail "6529-ai-cli stop"
launchctl print "$JOB" >/dev/null 2>&1 && fail "$JOB is still loaded after 6529-ai-cli stop"
cli "$APP" service | grep -qx '6529 AI is stopped.' || fail "6529-ai-cli service doesn't say stopped: $(cli "$APP" service)"
ok "6529-ai-cli stop booted the service out of launchd"
cli "$APP" start || fail "6529-ai-cli start"
wait_service "$APP" || fail "the service did not answer within 60 s of 6529-ai-cli start"
ok "6529-ai-cli start loaded the service again, pid $(pid)"

# --- The service, a model and a chat. -------------------------------------------------
bash "$HERE/test-install.sh" "$DATA" "$MODEL" || fail "test-install.sh"

# --- A restart. --------------------------------------------------------------------------
launchctl kickstart -k "$JOB" || fail "launchctl kickstart -k $JOB"
wait_service "$APP" || fail "the service did not answer within 60 s of a restart"
[ "$(pid)" != "$first" ] || fail "the service's pid is the same after the restart"
for _ in $(seq 1 60); do cli "$APP" models 2>/dev/null | grep -q "$MODEL" && break; sleep 2; done
cli "$APP" models | grep -q "$MODEL" || fail "$MODEL is not listed 120 s after the restart"
ok "launchctl kickstart -k restarted the service, pid $(pid), and it lists $MODEL"

# --- A second open. --------------------------------------------------------------------
before_config=$(shasum -a 256 "$CONFIG")
before_agent=$(shasum -a 256 "$AGENT")
running=$(pid)
open_app "$APP" || fail "the second open exited $?"
[ "$(shasum -a 256 "$CONFIG")" = "$before_config" ] || fail "the second open changed the config"
[ "$(shasum -a 256 "$AGENT")" = "$before_agent" ] || fail "the second open changed the agent"
[ "$(pid)" = "$running" ] || fail "the second open restarted the service"
ok "a second open kept the config and the agent, and left the service running"

# --- A moved app. ----------------------------------------------------------------------
mkdir -p "$HOME/Applications"
mv "$APP" "$MOVED" || fail "could not move the app to $MOVED"
open_app "$MOVED" || fail "the open from $MOVED exited $?"
[ "$(program)" = "$MOVED/Contents/Resources/6529-ai/bin/6529-ai" ] || fail "after the move the agent runs $(program)"
engine_paths_in "$MOVED" || fail "after the move the config's paths don't all point into $MOVED"
runs_from "$MOVED/Contents/Resources/6529-ai/bin/6529-ai --config" || fail "no service runs from $MOVED"
ok "the app moved to ~/Applications and opened there runs the service from there, with the engines there"
mv "$MOVED" "$APP" || fail "could not move the app back"
open_app "$APP" || fail "the open after moving back exited $?"
[ "$(program)" = "$APP/Contents/Resources/6529-ai/bin/6529-ai" ] && engine_paths_in "$APP" \
  || fail "after moving back the agent or the config doesn't point into $APP"
ok "moved back to /Applications and opened, it points the agent and the config at /Applications again"

# --- A copy on a disk image. ---------------------------------------------------------------
img=$(mktemp -d)
mkdir "$img/src"
ditto "$APP" "$img/src/6529 AI.app" || fail "could not copy the app"
hdiutil create -quiet -volname "6529 AI test" -srcfolder "$img/src" -fs HFS+ -format UDZO "$img/test.dmg" || fail "hdiutil create"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$img/mnt" "$img/test.dmg" || fail "hdiutil attach"
before_agent=$(shasum -a 256 "$AGENT")
running=$(pid)
open_app "$img/mnt/6529 AI.app" &
opener=$!
# The app's script can start minutes after the open: with 0.1.0-rc.10's
# app on an M1, its alert came about 2 minutes after it.
for _ in $(seq 1 300); do grep -q 'runs from the disk image' "$LOGFILE" && break; sleep 1; done
# Its alert waits for an OK nobody clicks here. It can show after the log
# line, so the test closes it until the app has ended. It ends every
# osascript of this person's, so run the test where no other one runs.
for _ in $(seq 1 120); do
  pkill -U "$(id -u)" -x osascript 2>/dev/null
  kill -0 "$opener" 2>/dev/null || break
  sleep 1
done
# An app still running after that is stopped, so the wait has an end.
lingered=""
if kill -0 "$opener" 2>/dev/null; then
  lingered=1
  # open_app's subshell runs the app's program and its script as
  # children: every process run from the copy ends too.
  pkill -U "$(id -u)" -f "$img/mnt/6529 AI.app" 2>/dev/null
  kill "$opener" 2>/dev/null
fi
wait "$opener" 2>/dev/null
hdiutil detach -quiet "$img/mnt" || hdiutil detach -quiet -force "$img/mnt"
rm -rf "$img"
[ -z "$lingered" ] || fail "the copy on the disk image still ran 2 minutes after its alert was closed"
grep -q 'runs from the disk image' "$LOGFILE" || fail "the copy on the disk image did not say it runs from the disk image"
[ "$(shasum -a 256 "$AGENT")" = "$before_agent" ] && [ "$(pid)" = "$running" ] || fail "the copy on the disk image changed the agent"
ok "a copy on a disk image set nothing up and said to drag it to Applications"

# --- Uninstall. ---------------------------------------------------------------------------
"$APP/Contents/Resources/uninstall.sh" --data || fail "uninstall.sh --data"
left=""
[ -e "$AGENT" ] && left="$left $AGENT"
[ -e "$MENU_AGENT" ] && left="$left $MENU_AGENT"
launchctl print "$MENU_JOB" >/dev/null 2>&1 && left="$left $MENU_JOB"
runs_from "$APP/Contents/MacOS/6529-ai-app menu" && left="$left the menu bar icon"
[ -e "$DATA" ] && left="$left $DATA"
[ -e "$LOGFILE" ] && left="$left $LOGFILE"
launchctl print "$JOB" >/dev/null 2>&1 && left="$left $JOB"
runs_from "$APP/Contents/Resources/" && left="$left processes"
[ -z "$left" ] || fail "uninstall.sh --data left:$left"
ok "uninstall.sh --data removed the agents, the data folder and the log, and no process of the app runs"
