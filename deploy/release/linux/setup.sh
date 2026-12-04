#!/bin/sh
# Sets 6529 AI up as a systemd service once its files are in /opt/6529-ai,
# starts it, and prints the page's one-time sign-in link. install.sh and
# the .deb's postinst run it as root, with the installer's choice:
#
#   /opt/6529-ai/share/setup.sh alone|validator
#
# It makes the system user ai6529, which runs the service and owns the
# data folder /var/lib/6529-ai, and the place for chats' folders,
# /var/lib/6529-ai-folders (folders.sh). It writes /etc/6529-ai/6529-ai.toml from
# the choice when that file is missing, and keeps it when it is there, so
# an upgrade keeps your changes. The systemd unit must be installed first.
set -eu

APP=/opt/6529-ai
DATA=/var/lib/6529-ai
CONF=/etc/6529-ai/6529-ai.toml
placement="${1:-alone}"
case "$placement" in alone | validator) ;; *) echo "setup.sh: alone or validator, not $placement" >&2; exit 2 ;; esac

log() { echo "6529 AI: $*"; }

if ! getent passwd ai6529 >/dev/null; then
  getent group ai6529 >/dev/null || groupadd --system ai6529
  useradd --system --gid ai6529 --home-dir "$DATA" --no-create-home --shell /usr/sbin/nologin \
    --comment "6529 AI service" ai6529
  log "made the system user ai6529"
fi

if [ -x "$APP/share/folders.sh" ]; then
  "$APP/share/folders.sh"
fi

if [ ! -f "$CONF" ]; then
  install -d -m 755 /etc/6529-ai
  install -m 644 "$APP/config/$placement.toml" "$CONF"
  if [ "$placement" = alone ]; then
    log "wrote $CONF for 6529 AI alone on this computer"
  else
    log "wrote $CONF for 6529 AI beside a validator"
  fi
else
  log "kept $CONF as it is"
  # A config from a release before sessions came to the packages gets their
  # tables, unless it names either offer already.
  if [ -f "$APP/config/sandbox.toml" ] && ! grep -Eq '^[[:space:]]*\[offers\.(vm|hosting)\]' "$CONF"; then
    { echo; cat "$APP/config/sandbox.toml"; } >>"$CONF"
    log "added [offers.vm] and [offers.hosting] to $CONF, for sessions in gVisor"
  fi
fi

# The CUDA package's engines load NVIDIA's driver library, and its CUDA
# 12.9 libraries need driver 575 or later.
if [ -e "$APP/lib/libcudart.so.12" ]; then
  driver=$(nvidia-smi --query-gpu=driver_version --format=csv,noheader 2>/dev/null | head -n 1 || true)
  case "$driver" in
    "")
      log "no NVIDIA driver answers here, and the CUDA engines don't start without one:" \
        "install NVIDIA's driver 575 or later, or the CPU package instead"
      ;;
    *)
      if [ "${driver%%.*}" -lt 575 ] 2>/dev/null; then
        log "NVIDIA's driver here is $driver, and the CUDA engines need 575 or later: update the driver"
      fi
      ;;
  esac
fi

# The engines are built for ARMv8.2 with dot products, or for x86-64 with
# AVX2. On a processor without them the check warns, and the service starts
# no engine; the install goes on.
if [ -x "$APP/share/cpu-check.sh" ]; then
  "$APP/share/cpu-check.sh" || true
fi

systemctl daemon-reload
systemctl enable 6529-ai.service >/dev/null 2>&1
# The sandbox helper, when you turned it on, runs this release's program.
systemctl try-restart 6529-ai-sandbox.service >/dev/null 2>&1 || true
systemctl restart 6529-ai.service
log "started the service: systemctl status 6529-ai shows it, journalctl -u 6529-ai its log"

i=0
while [ ! -s "$DATA/run/api.json" ] && [ "$i" -lt 60 ]; do
  sleep 1
  i=$((i + 1))
done
if [ ! -s "$DATA/run/api.json" ]; then
  log "the service has not started within 60 seconds: journalctl -u 6529-ai says why" >&2
  exit 0
fi
log "open this link in a browser on this computer to sign in to the page:"
runuser -u ai6529 -- "$APP/bin/6529-ai-cli" --data "$DATA" open --print || true
log "for a new link later: sudo -u ai6529 6529-ai-cli --data $DATA open --print"
if ! systemctl is-enabled --quiet 6529-ai-sandbox.service 2>/dev/null; then
  log "VM and hosting sessions need the sandbox helper, which runs as root; to turn it on: sudo systemctl enable --now 6529-ai-sandbox"
fi
