#!/usr/bin/env bash
# Converts the models in PLAN.jsonl on the IPFS origin, in the order the
# steps need. FILES.tsv lists their source files as the pin lists do
# (model, file name, sha256, bytes, git blob SHA-1). Run as root, with PIN_DIR (the folder
# of pin-from-urls.sh's out*.tsv files), IPFS_PATH and, unless it is "ipfs",
# IPFS_USER set:
#
#   run.sh PLAN.jsonl FILES.tsv
#
# The scripts sit in $W/bin. survey.py is not part of the run: it reads each
# model's config.json and safetensors headers to decide what goes in the plan.
# convert.py runs for hours and is safe to start again: it skips a model
# whose state file says it is done. When its log ends with "done in",
# verify.py "$W/records" checks every recorded CID against the node.
set -euo pipefail
W=${W:-$(dirname "$(dirname "$(realpath "$0")")")}
export W PIN_DIR IPFS_PATH
plan=$(realpath "$1")
files=$(realpath "$2")
"$W/bin/fetch-sources.sh"
nice -n 19 ionice -c3 "$W/bin/setup-venv.sh"
# The 80-band bank is checked against whisper-tiny's published filters.
I=(sudo -u "${IPFS_USER:-ipfs}" env IPFS_PATH="$IPFS_PATH" ipfs)
mkdir -p "$W/tmp"
"${I[@]}" files read /6529-ai/models/whisper-tiny/preprocessor_config.json >"$W/tmp/tiny-preprocessor_config.json"
"$W/venv/bin/python" -I "$W/bin/make-mel-filters.py" "$W/whisper-assets" "$W/tmp/tiny-preprocessor_config.json"
cd "$W"
setsid nohup python3 -I "$W/bin/convert.py" "$plan" "$files" >"$W/log-convert.txt" 2>&1 </dev/null &
echo "convert.py started; its log is $W/log-convert.txt"
