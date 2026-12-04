#!/bin/bash
# The script of "6529 AI.app", Contents/Resources/6529-ai-app.sh, which the
# app's program, Contents/MacOS/6529-ai-app (crates/ai-mac-app), runs with
# /bin/bash each time the app opens. It sets 6529 AI up for the person who
# opens the app, as a LaunchAgent of theirs, and opens the page signed in.
# It needs no administrator password: everything it writes is in the
# person's home folder.
#
# The first time, it asks in a dialog whether a 6529 validator runs on this
# Mac, and copies the matching default config, Contents/Resources/6529-ai/
# config/alone.toml or validator.toml, to ~/Library/Application Support/
# 6529-ai/6529-ai.toml, the data folder's config. Its engine and Kubo paths
# then point into this app. Each time, it:
#   - keeps the config, and points each engine or Kubo path that names a
#     6529 AI app's own copy at this app's copy (the app moved);
#   - writes ~/Library/LaunchAgents/io.6529.ai.plist, which runs the service
#     in this app with that config, its log in ~/Library/Logs/6529-ai.log;
#   - loads it with launchctl bootstrap gui/UID, or loads it again when the
#     file changed (a moved app or a new version), or starts it when it is
#     loaded and not running;
#   - writes and loads ~/Library/LaunchAgents/io.6529.ai.updater.plist,
#     the updater (docs/updates.md, section 8.4), which runs this app's
#     6529-ai-cli update install-ready every 15 minutes and at login;
#   - writes and loads ~/Library/LaunchAgents/io.6529.ai.menu.plist, which
#     runs this app's program with "menu" at login: the menu bar icon
#     (crates/ai-tray), with Open page, Stop 6529 AI and Start 6529 AI. It
#     starts the icon again when you had chosen Quit menu;
#   - waits up to 60 seconds for the service, and opens the page with
#     6529-ai-cli open.
# launchd runs the agent whenever this person is logged in, from login.
#
# It sets nothing up from a disk image or from macOS's temporary copy of a
# downloaded app (App Translocation): both go away, and the agent would
# name a program that is gone. It says to drag the app to Applications.
#
# From Terminal, with the person logged in at the screen, the choice can
# be given instead of asked: 6529-ai-app alone|validator. It is used only
# when no config exists yet.
set -uo pipefail
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH

LABEL=io.6529.ai
UPDATER_LABEL=io.6529.ai.updater
BUNDLE_ID=io.6529.ai.app
APP=$(cd "$(dirname "$0")/../.." && pwd -P)
RES="$APP/Contents/Resources/6529-ai"
UID_=$(id -u)
DATA="$HOME/Library/Application Support/6529-ai"
CONFIG="$DATA/6529-ai.toml"
AGENT="$HOME/Library/LaunchAgents/$LABEL.plist"
LOGFILE="$HOME/Library/Logs/6529-ai.log"
JOB="gui/$UID_/$LABEL"
UPDATER_AGENT="$HOME/Library/LaunchAgents/$UPDATER_LABEL.plist"
UPDATER_JOB="gui/$UID_/$UPDATER_LABEL"
UPDATER_LOG="$HOME/Library/Logs/6529-ai-updater.log"
MENU_LABEL=io.6529.ai.menu
MENU_AGENT="$HOME/Library/LaunchAgents/$MENU_LABEL.plist"
MENU_JOB="gui/$UID_/$MENU_LABEL"
MENU_LOG="$HOME/Library/Logs/6529-ai-menu.log"
VERSION=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist" 2>/dev/null || echo unknown)

mkdir -p "$HOME/Library/Logs"
log() { printf '%s INFO  6529 AI.app: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >>"$LOGFILE"; }

# alert TEXT: a dialog with OK, for what stops the setup.
alert() {
  log "$1"
  osascript - "$1" >/dev/null 2>&1 <<'EOF'
on run argv
  activate
  display alert "6529 AI" message (item 1 of argv) as critical buttons {"OK"} default button "OK"
end run
EOF
}

# ask DEFAULT: the dialog that asks whether a validator runs on this Mac;
# prints "alone" or "validator", or nothing when the person chose Quit.
# It shows the app's icon. Should that fail for any reason but Quit
# (error -128), the same dialog comes again with macOS's note icon, so a
# missing icon file never counts as Quit.
ask() {
  local text answer
  text="6529 AI runs open-weights AI models on this Mac's GPU, and you chat with them in a page in your browser. It runs in the background whenever you are logged in. It offers nothing to others until you turn an offer on in the page.

Does a 6529 validator run on this Mac too?

Alone: no validator runs on this Mac.

Beside a validator: 6529 AI runs below normal priority, so the validator's work goes first.

We recommend a separate computer for the validator. On one computer, a flaw in an engine that an attacker exploits can reach the validator's keys, and a busy model can slow the validator's votes. Others can also link your validator to your 6529 AI by when the computer is on."
  answer=$(osascript - "$text" "$1" "$APP/Contents/Resources/6529-ai.icns" 2>/dev/null <<'EOF'
on run argv
  activate
  set choices to {"Quit", "Beside a validator", "Alone"}
  try
    set r to display dialog (item 1 of argv) with title "6529 AI" buttons choices default button (item 2 of argv) cancel button "Quit" with icon (POSIX file (item 3 of argv))
    return button returned of r
  on error number n
    if n is -128 then return ""
  end try
  try
    set r to display dialog (item 1 of argv) with title "6529 AI" buttons choices default button (item 2 of argv) cancel button "Quit" with icon note
    return button returned of r
  on error number -128
    return ""
  end try
end run
EOF
  )
  case "$answer" in
    Alone) echo alone ;;
    "Beside a validator") echo validator ;;
  esac
}

# place: lasting, disk-image or translocated, for this app's folder.
place() {
  local mnt
  case "$APP" in */AppTranslocation/*) echo translocated; return ;; esac
  # df's sixth column on: the mount point, which may hold spaces.
  mnt=$(df -P "$APP" 2>/dev/null | tail -n 1 | sed -E 's/^([^ ]+ +){5}//')
  if [ -n "$mnt" ] && mount | grep -F " on $mnt (" | grep -q 'read-only'; then
    echo disk-image
    return
  fi
  echo lasting
}

# toml_string TEXT: TEXT as a TOML basic string's contents.
toml_string() { printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'; }
# xml_text TEXT: TEXT for a plist <string>.
xml_text() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

# fix_paths FILE: each engine or Kubo path in FILE that names a 6529 AI
# app's own copy (".../Contents/Resources/6529-ai/engines/llama-server"
# and so on) is pointed at this app's copy. A path to a program of your
# own stays. Prints how many lines changed.
fix_paths() {
  local prefix tmp n
  prefix="$(toml_string "$RES")/"
  tmp="$1.new"
  awk -v prefix="$prefix" -v countfile="$tmp.count" '
    BEGIN { changed = 0 }
    {
      line = $0
      if (line ~ /^[ \t]*(llama_server|whisper_server|sd_server|kubo)[ \t]*=[ \t]*".*"[ \t]*$/) {
        key = line
        sub(/^[ \t]*/, "", key)
        sub(/[ \t]*=.*$/, "", key)
        if (key == "kubo") suffix = "kubo/ipfs"
        else { name = key; sub(/_server$/, "", name); suffix = "engines/" name "-server" }
        value = line
        sub(/^[^"]*"/, "", value)
        sub(/"[ \t]*$/, "", value)
        tail = "/Contents/Resources/6529-ai/" suffix
        if (length(value) > length(tail) && substr(value, length(value) - length(tail) + 1) == tail && value != prefix suffix) {
          print key " = \"" prefix suffix "\""
          changed++
          next
        }
      }
      print line
    }
    END { print changed > countfile }
  ' "$1" >"$tmp" || { rm -f "$tmp" "$tmp.count"; echo 0; return 1; }
  n=$(cat "$tmp.count")
  rm -f "$tmp.count"
  if [ "$n" -gt 0 ]; then
    chmod 600 "$tmp" && mv "$tmp" "$1"
  else
    rm -f "$tmp"
  fi
  echo "$n"
}

agent_plist() {
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- 6529 AI $(xml_text "$VERSION"): the service, run by 6529 AI.app whenever you are logged in.
     "6529 AI.app/Contents/Resources/uninstall.sh" removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$(xml_text "$RES/bin/6529-ai")</string>
    <string>--config</string>
    <string>$(xml_text "$CONFIG")</string>
  </array>
  <key>AssociatedBundleIdentifiers</key>
  <array><string>$BUNDLE_ID</string></array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>StandardOutPath</key><string>$(xml_text "$LOGFILE")</string>
  <key>StandardErrorPath</key><string>$(xml_text "$LOGFILE")</string>
</dict>
</plist>
EOF
}

updater_plist() {
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- 6529 AI's updater: installs a release the service downloaded, once every check passes.
     "6529 AI.app/Contents/Resources/uninstall.sh" removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key><string>$UPDATER_LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$(xml_text "$RES/bin/6529-ai-cli")</string>
    <string>update</string>
    <string>install-ready</string>
  </array>
  <key>AssociatedBundleIdentifiers</key>
  <array><string>$BUNDLE_ID</string></array>
  <key>RunAtLoad</key><true/>
  <key>StartInterval</key><integer>900</integer>
  <key>ProcessType</key><string>Background</string>
  <key>LowPriorityIO</key><true/>
  <key>StandardOutPath</key><string>$(xml_text "$UPDATER_LOG")</string>
  <key>StandardErrorPath</key><string>$(xml_text "$UPDATER_LOG")</string>
</dict>
</plist>
EOF
}

# The updater's agent: written beside the service's, loaded again when it
# changed. A failure here leaves the service running and says why in the log.
setup_updater() {
  local new="$UPDATER_AGENT.new"
  updater_plist >"$new" || { rm -f "$new"; log "could not write $UPDATER_AGENT"; return 0; }
  if ! cmp -s "$new" "$UPDATER_AGENT" 2>/dev/null; then
    launchctl bootout "$UPDATER_JOB" >/dev/null 2>&1
    mv "$new" "$UPDATER_AGENT"
    launchctl enable "$UPDATER_JOB" >/dev/null 2>&1
    if launchctl bootstrap "gui/$UID_" "$UPDATER_AGENT" >/dev/null 2>&1; then
      log "loaded the updater's LaunchAgent $UPDATER_AGENT"
    else
      log "macOS did not load the updater's LaunchAgent $UPDATER_AGENT; updates install by hand until it does"
    fi
  else
    rm -f "$new"
    launchctl print "$UPDATER_JOB" >/dev/null 2>&1 || launchctl bootstrap "gui/$UID_" "$UPDATER_AGENT" >/dev/null 2>&1
  fi
}

menu_plist() {
  cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- 6529 AI's menu bar icon, which shows whether the service runs, and stops and starts it.
     "6529 AI.app/Contents/Resources/uninstall.sh" removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key><string>$MENU_LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$(xml_text "$APP/Contents/MacOS/6529-ai-app")</string>
    <string>menu</string>
  </array>
  <key>AssociatedBundleIdentifiers</key>
  <array><string>$BUNDLE_ID</string></array>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProcessType</key><string>Interactive</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>StandardOutPath</key><string>$(xml_text "$MENU_LOG")</string>
  <key>StandardErrorPath</key><string>$(xml_text "$MENU_LOG")</string>
</dict>
</plist>
EOF
}

# The menu bar icon's agent: written beside the service's, loaded again
# when it changed, and started when it is loaded and doesn't run, as after
# Quit menu, which ends the icon with status 0 so launchd leaves it ended.
# A failure here leaves the service running and says why in the log.
setup_menu() {
  local new="$MENU_AGENT.new"
  menu_plist >"$new" || { rm -f "$new"; log "could not write $MENU_AGENT"; return 0; }
  if ! cmp -s "$new" "$MENU_AGENT" 2>/dev/null; then
    launchctl bootout "$MENU_JOB" >/dev/null 2>&1
    mv "$new" "$MENU_AGENT"
    launchctl enable "$MENU_JOB" >/dev/null 2>&1
    if launchctl bootstrap "gui/$UID_" "$MENU_AGENT" >/dev/null 2>&1; then
      log "loaded the menu bar icon's LaunchAgent $MENU_AGENT"
    else
      log "macOS did not load the menu bar icon's LaunchAgent $MENU_AGENT"
    fi
    return 0
  fi
  rm -f "$new"
  launchctl enable "$MENU_JOB" >/dev/null 2>&1
  if ! launchctl print "$MENU_JOB" >/dev/null 2>&1; then
    launchctl bootstrap "gui/$UID_" "$MENU_AGENT" >/dev/null 2>&1 || log "macOS did not load the menu bar icon's LaunchAgent $MENU_AGENT"
  elif ! launchctl print "$MENU_JOB" 2>/dev/null | grep -q 'state = running'; then
    launchctl kickstart "$MENU_JOB" >/dev/null 2>&1 && log "started the menu bar icon again"
  fi
}

loaded() { launchctl print "$JOB" >/dev/null 2>&1; }
running() { launchctl print "$JOB" 2>/dev/null | grep -q 'state = running'; }

main() {
  local where choice default n err new reload=0 restart=0
  log "opened: $APP, version $VERSION"

  where=$(place)
  case "$where" in
    translocated)
      alert "macOS runs this copy of 6529 AI from a temporary folder, as it does for an app opened from the disk image or from Downloads, so the service would stop at the next restart. Drag 6529 AI to Applications and open it there."
      return 0 ;;
    disk-image)
      alert "This copy of 6529 AI runs from the disk image, so the service would stop when the disk image is ejected. Drag 6529 AI to Applications and open it there."
      return 0 ;;
  esac
  if [ -e /Library/LaunchDaemons/io.6529.ai.plist ]; then
    alert "An earlier 6529 AI, installed from a .pkg, runs as a system service on this Mac. Remove it first in Terminal: sudo /usr/local/6529-ai/share/uninstall.sh. Then open 6529 AI again."
    return 0
  fi
  for f in bin/6529-ai bin/6529-ai-cli config/alone.toml config/validator.toml; do
    if [ ! -f "$RES/$f" ]; then
      alert "This copy of 6529 AI lacks Contents/Resources/6529-ai/$f. Download it again."
      return 1
    fi
  done

  # ~/Library/Application Support is there on every Mac.
  [ -d "$DATA" ] || mkdir -m 700 "$DATA" || { alert "Could not make the data folder $DATA."; return 1; }
  if [ ! -f "$CONFIG" ]; then
    choice=""
    case "${1:-}" in alone | validator) choice=$1 ;; esac
    if [ -z "$choice" ]; then
      default="Alone"
      if [ -e "$HOME/Library/LaunchAgents/io.6529.validator.agent.plist" ] || [ -e /Library/LaunchDaemons/io.6529.validator.plist ]; then
        default="Beside a validator"
      fi
      choice=$(ask "$default")
    fi
    if [ -z "$choice" ]; then
      log "Quit in the first dialog: nothing set up"
      return 0
    fi
    if ! { cp "$RES/config/$choice.toml" "$CONFIG.new" && chmod 600 "$CONFIG.new" && fix_paths "$CONFIG.new" >/dev/null \
      && mv "$CONFIG.new" "$CONFIG"; }; then
      rm -f "$CONFIG.new"
      alert "Could not write the config $CONFIG."
      return 1
    fi
    log "wrote $CONFIG for 6529 AI $([ "$choice" = alone ] && echo alone || echo beside a validator)"
  else
    n=$(fix_paths "$CONFIG") || { alert "Could not update the engine paths in $CONFIG."; return 1; }
    if [ "$n" -gt 0 ]; then
      log "pointed $n engine and Kubo paths in $CONFIG at $RES"
      restart=1
    fi
  fi

  mkdir -p "$HOME/Library/LaunchAgents"
  new="$AGENT.new"
  agent_plist >"$new" || { rm -f "$new"; alert "Could not write $AGENT."; return 1; }
  if ! cmp -s "$new" "$AGENT" 2>/dev/null; then
    reload=1
  fi
  if [ "$reload" = 1 ] && loaded; then
    launchctl bootout "$JOB" >/dev/null 2>&1
    # launchd lets the job go once the service has stopped.
    for _ in $(seq 1 60); do loaded || break; sleep 1; done
    if loaded; then
      rm -f "$new"
      alert "The 6529 AI service did not stop within 60 seconds, so its new settings could not be loaded. Open 6529 AI again in a minute."
      return 1
    fi
  fi
  mv "$new" "$AGENT"
  launchctl enable "$JOB" >/dev/null 2>&1
  if ! loaded; then
    if ! err=$(launchctl bootstrap "gui/$UID_" "$AGENT" 2>&1); then
      alert "macOS did not load 6529 AI's background service ($err). If 6529 AI is switched off in System Settings, General, Login Items, switch it on and open 6529 AI again."
      return 1
    fi
    log "loaded the LaunchAgent $AGENT: the service runs $RES/bin/6529-ai"
  elif ! running || [ "$restart" = 1 ]; then
    launchctl kickstart -k "$JOB" >/dev/null 2>&1
    log "started the service again"
  fi

  setup_updater
  setup_menu

  for _ in $(seq 1 60); do
    if "$RES/bin/6529-ai-cli" status >/dev/null 2>&1; then
      "$RES/bin/6529-ai-cli" open >/dev/null 2>&1 || alert "The service runs, and 6529-ai-cli open could not open the page. Its log, ~/Library/Logs/6529-ai.log, says why."
      return 0
    fi
    sleep 1
  done
  alert "6529 AI has not started within 60 seconds. Its log, ~/Library/Logs/6529-ai.log, says why. If 6529 AI is switched off in System Settings, General, Login Items, switch it on and open 6529 AI again."
  return 1
}

main "$@"
