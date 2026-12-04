#!/bin/sh
# Sets up vLLM for 6529 AI on Linux with an NVIDIA GPU: a Python
# environment in /opt/6529-ai/vllm that holds the wheels vllm.tsv pins for
# this computer's processor, each one downloaded by its URL and kept only
# when its SHA-256 matches, and `vllm` under [engines] in the config. The
# service then serves the models whose engine is vLLM. The CUDA packages
# carry this script and the table in /opt/6529-ai/share, and nothing of
# vLLM itself: the wheels come from PyPI, 4.2 GB for x86_64, and make an
# environment of 9.4 GB. Run it as root:
#
#   sudo /opt/6529-ai/share/vllm-install.sh
#
# It needs Python 3.12 with its venv module and headers, python3.12-venv
# and python3.12-dev on Debian and Ubuntu, a C and a C++ compiler,
# build-essential, and NVIDIA's driver 580 or later, which vLLM's CUDA 13
# libraries need. Run it again after an upgrade: it makes the environment
# again only when the table's rows for this processor changed. apt purge,
# or uninstall.sh, deletes the environment with the rest of 6529 AI.
#
# APP, CONF and PINS move the environment's parent folder, the config it
# adds the line to (empty: none) and the table, as the AWS setup does.
set -eu

APP="${APP:-/opt/6529-ai}"
CONF="${CONF-/etc/6529-ai/6529-ai.toml}"
PINS="${PINS:-$APP/share/vllm.tsv}"
PYTHON="${PYTHON:-python3.12}"
VENV="$APP/vllm"
# vLLM's CUDA 13 libraries need it (NVIDIA's CUDA 13.0 release notes).
MIN_DRIVER=580

log() { echo "vllm-install: $*"; }
die() { echo "vllm-install: $*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || [ -n "${NO_ROOT:-}" ] || die "run it as root: sudo $0"
[ "$(uname -s)" = Linux ] || die "vLLM here runs on Linux"
arch=$(uname -m)
case "$arch" in x86_64 | aarch64) ;; *) die "vllm.tsv pins wheels for x86_64 and aarch64, and this is $arch" ;; esac
[ -f "$PINS" ] || die "no table of wheels at $PINS"

driver=$(nvidia-smi --query-gpu=driver_version --format=csv,noheader 2>/dev/null | head -n 1 || true)
[ -n "$driver" ] || die "no NVIDIA driver answers here: vLLM needs an NVIDIA GPU and its driver $MIN_DRIVER or later"
[ "${driver%%.*}" -ge "$MIN_DRIVER" ] 2>/dev/null \
  || die "NVIDIA's driver here is $driver, and vLLM needs $MIN_DRIVER or later: update the driver"

"$PYTHON" -I -c 'import sys, venv; sys.exit(sys.version_info[:2] != (3, 12))' 2>/dev/null \
  || die "it needs Python 3.12 with its venv module as $PYTHON: on Debian and Ubuntu, apt install python3.12-venv"
# At a model's first start Triton, which runs vLLM's kernels, and
# FlashInfer build small programs: they need a C and a C++ compiler, and
# Python's headers.
for c in cc c++; do
  command -v "$c" >/dev/null \
    || die "vLLM builds kernels with a C and a C++ compiler at a model's first start: on Debian and Ubuntu, apt install build-essential"
done
"$PYTHON" -I -c 'import os, sys, sysconfig; sys.exit(not os.path.exists(os.path.join(sysconfig.get_paths()["include"], "Python.h")))' \
  || die "vLLM builds kernels against Python 3.12's headers: on Debian and Ubuntu, apt install python3.12-dev"

# The rows for this processor, without the header: name, version, arch,
# URL, SHA-256, bytes, license.
rows=$(awk -F'\t' -v a="$arch" 'NR > 1 && $3 == a' "$PINS")
[ -n "$rows" ] || die "$PINS has no wheels for $arch"
version=$(printf '%s\n' "$rows" | awk -F'\t' '$1 == "vllm" {print $2}')
[ -n "$version" ] || die "$PINS has no vllm wheel for $arch"
stamp=$(printf '%s\n' "$rows" | sha256sum | cut -d' ' -f1)

if [ -x "$VENV/bin/vllm" ] && [ "$(cat "$VENV/.pins" 2>/dev/null)" = "$stamp" ]; then
  log "vLLM $version is installed in $VENV already, from the same wheels"
else
  count=$(printf '%s\n' "$rows" | wc -l)
  bytes=$(printf '%s\n' "$rows" | awk -F'\t' '{s += $6} END {printf "%.1f", s / 1e9}')
  log "installing vLLM $version in $VENV: $count wheels, $bytes GB to download"
  rm -rf "$VENV"
  "$PYTHON" -I -m venv "$VENV"
  req="$VENV/requirements.txt"
  # A direct URL with its hash: pip fetches that file alone, and stops
  # unless its SHA-256 matches. No dependency is looked up beside them.
  printf '%s\n' "$rows" | awk -F'\t' '{print $1 " @ " $4 " --hash=sha256:" $5}' >"$req"
  "$VENV/bin/python" -I -m pip install --no-deps --require-hashes --no-input --no-cache-dir \
    --disable-pip-version-check --quiet -r "$req" || die "pip stopped before vLLM was whole; run this again"
  # What the environment holds, with each wheel's license.
  { head -n 1 "$PINS"; printf '%s\n' "$rows"; } >"$VENV/wheels.tsv"
  printf '%s\n' "$stamp" >"$VENV/.pins"
fi

got=$(VLLM_NO_USAGE_STATS=1 DO_NOT_TRACK=1 "$VENV/bin/vllm" --version 2>/dev/null | tail -n 1 || true)
[ "$got" = "$version" ] || die "$VENV/bin/vllm says its version is \"$got\", and the table pins $version"
log "vLLM $version is ready: $VENV/bin/vllm"

[ -n "$CONF" ] || exit 0
[ -f "$CONF" ] || die "no config at $CONF; add vllm = \"$VENV/bin/vllm\" under [engines] in yours"
line="vllm = \"$VENV/bin/vllm\""
if grep -Eq '^[[:space:]]*vllm[[:space:]]*=' "$CONF"; then
  log "$CONF names a vllm program already, and keeps it"
elif grep -Eq '^[[:space:]]*\[engines\][[:space:]]*$' "$CONF"; then
  sed -i "/^[[:space:]]*\[engines\][[:space:]]*\$/a $line" "$CONF"
  log "added $line under [engines] in $CONF"
else
  printf '\n[engines]\n%s\n' "$line" >>"$CONF"
  log "added [engines] with $line to $CONF"
fi
if command -v systemctl >/dev/null && systemctl is-active --quiet 6529-ai; then
  systemctl restart 6529-ai
  log "restarted 6529-ai, which now serves vLLM's models"
fi
