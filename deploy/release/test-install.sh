#!/bin/bash
# Checks an installed 6529 AI on Linux or macOS: the service runs, the
# page answers, the command line reaches the service, a registry model
# downloads and answers a chat request, and the sign-in link comes out.
# Run it after an install with the data folder: on Linux as root, on
# macOS as the person the app set the service up for.
#
#   sudo deploy/release/test-install.sh /var/lib/6529-ai [MODEL]
#   deploy/release/test-install.sh ~/"Library/Application Support/6529-ai" [MODEL]
#
# MODEL is a chat model in the registry, qwen3-0.6b (639 MB) unless
# given. The config must name a gateway that serves the registry. It
# prints each check and exits 1 at the first that fails.
set -uo pipefail

DATA="${1:?usage: test-install.sh DATA_DIR [MODEL]}"
MODEL="${2:-qwen3-0.6b}"
CLI=""
for c in /usr/bin/6529-ai-cli /opt/6529-ai/bin/6529-ai-cli "/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-cli"; do
  [ -x "$c" ] && { CLI=$c; break; }
done
ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; exit 1; }
now() { date +%s; }

[ -n "$CLI" ] || fail "6529-ai-cli is not installed"
[ -s "$DATA/run/api.json" ] || fail "no $DATA/run/api.json: the service is not running"
URL=$(sed -n 's/.*"url": *"\([^"]*\)".*/\1/p' "$DATA/run/api.json")
TOKEN=$(sed -n 's/.*"token": *"\([^"]*\)".*/\1/p' "$DATA/run/api.json")
[ -n "$URL" ] && [ -n "$TOKEN" ] || fail "$DATA/run/api.json has no url or token"
ok "the service runs at $URL"

code=$(curl -s -o /dev/null -w '%{http_code}' "$URL/")
[ "$code" = 200 ] || fail "the page answered HTTP $code"
ok "the page answers HTTP 200 at $URL/"

"$CLI" --data "$DATA" status >/tmp/6529-status.txt 2>&1 || { cat /tmp/6529-status.txt; fail "6529-ai-cli status"; }
ok "6529-ai-cli status:"
sed 's/^/      /' /tmp/6529-status.txt

"$CLI" --data "$DATA" registry serve "$MODEL" || fail "6529-ai-cli registry serve $MODEL"
start=$(now)
answer=""
while [ $(($(now) - start)) -lt 1200 ]; do
  answer=$(curl -s --max-time 120 "$URL/v1/chat/completions" -H "Authorization: Bearer $TOKEN" \
    -H 'Content-Type: application/json' \
    -d "{\"model\": \"$MODEL\", \"messages\": [{\"role\": \"user\", \"content\": \"Name the capital of France in one word. /no_think\"}], \"max_tokens\": 64}")
  case "$answer" in *'"choices"'*) break ;; esac
  sleep 10
done
case "$answer" in *'"choices"'*) ;; *) "$CLI" --data "$DATA" status; fail "no answer from $MODEL within 20 minutes: $answer" ;; esac
ok "$MODEL answered $(($(now) - start)) seconds after serve, download included:"
printf '      %s\n' "$(printf '%s' "$answer" | cut -c1-600)"

link=$("$CLI" --data "$DATA" open --print | head -n 1)
case "$link" in "$URL/login?token="*) ;; *) fail "open --print gave $link" ;; esac
ok "6529-ai-cli open --print gives a sign-in link on $URL"
