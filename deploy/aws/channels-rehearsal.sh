#!/usr/bin/env bash
# A rehearsal of the 6529 chain's payment channels between two computers:
# a provider that serves qwen3-0.6b at a price, and a buyer that pays it
# through channels. Each computer runs this script as root, on Ubuntu 24.04
# x86_64 with no GPU, from a clone of this repository, against one
# validator's chain API. Both can run on one computer, each with its own
# DATA and API_PORT; start the buyer once the provider has printed
# `PASS build`:
#
#   sudo ROLE=provider CHAIN_API=URL NETWORK_ID=0x... REGISTRY_GATEWAYS=URL deploy/aws/channels-rehearsal.sh
#   sudo ROLE=buyer PROVIDER=0x... CHAIN_API=URL NETWORK_ID=0x... deploy/aws/channels-rehearsal.sh
#
# It builds 6529 AI (and llama.cpp on the provider) from the pins, starts
# the service with [chain] on, makes a throwaway wallet, waits for it to be
# funded, and runs its side of the flow. Each step prints one line:
# `PASS step: detail`, `FAIL step: why` (and the script stops) or
# `SKIP step: why`. Everything goes to $DATA/rehearsal.log too, and the
# service logs to $DATA/service.log.
#
# The provider: wallet, model, PROVIDER_REGISTER and SERVING_GRANT in one
# step, MODEL_REGISTER, then it serves at PRICE_IN and PRICE_OUT and claims
# by itself until STAY minutes pass or $DATA/stop appears.
# The buyer: wallet, waits for the provider's key to count, checks that the
# priced model refuses it without a channel, opens channel A, sends
# REQUESTS paid requests, waits for the provider's claim, closes A with the
# provider's close, then opens channel B, pays one request on it and waits
# for B to settle by itself after its end date and the chain's grace.
#
# Settings, by environment:
#   ROLE                provider or buyer
#   CHAIN_API           the chain API: HTTPS, or http://127.0.0.1:PORT
#   CHAIN_FORWARD       host:port of a plain-HTTP chain API on another
#                       computer; the script forwards 127.0.0.1:57800 to it
#                       with socat and uses that as CHAIN_API
#   NETWORK_ID          the chain's NETWORK_ID
#   PROVIDER            (buyer) the provider's wallet address
#   REGISTRY_GATEWAYS   (provider) IPFS gateways for the model's files,
#                       space-separated HTTPS base URLs
#   TRANSPORT           tor (the default) or direct
#   ANNOUNCE            (provider, direct) its address, /ip4/IP/tcp/4529
#   LISTEN              (provider, direct) the address it listens on, such
#                       as /ip4/127.0.0.1/tcp/4529: TCP and QUIC on port
#                       4529 of every interface unless set
#   PRICE_IN, PRICE_OUT (provider) $fake6529 per million tokens: 10, 100
#   AMOUNT_A, HOURS_A   (buyer) channel A: 1 $fake6529 for 2 hours, or
#                       168 hours with CHAIN_CLOCK=1
#   AMOUNT_B, HOURS_B   (buyer) channel B: 0.1 $fake6529 for 1 hour, or 24
#                       hours with CHAIN_CLOCK=1
#   REQUESTS            (buyer) paid requests on channel A: 5
#   FUND_WAIT           minutes to wait for the wallet's funds: 120; 0
#                       goes on without funds, for a dry run
#   REQUIRE_CHANNELS    1, the default: stop unless the chain runs payment
#                       channels; 0 goes on, for a dry run on a chain
#                       without them
#   DISCOVER_WAIT       (buyer) minutes to wait for the provider: 180
#   SETTLE_WAIT         (buyer) minutes past B's settling to wait: 120;
#                       0 skips the wait
#   SETTLE_MAX          (buyer) the most minutes to wait for it in all: 300;
#                       when the minutes to B's settling plus SETTLE_WAIT
#                       pass it, the wait is reported and skipped
#   STAY                (provider) minutes to keep serving: 600
#   CHAIN_CLOCK         1 for a test chain whose clock runs faster than
#                       real time: the service takes "now" for the chain's
#                       times from the newest block, and reads the chain
#                       every 30 s; the channels' hours are the chain's,
#                       and the buyer waits up to SETTLE_MAX minutes for B
#                       to settle. Never on a live chain
#   DATA                the service's data folder: /opt/6529-ai-rehearsal
#   API_PORT            the service's API port on 127.0.0.1: 8000
set -uo pipefail
# A root shell from a remote runner, such as SSM's, may set no HOME.
export HOME="${HOME:-/root}"
ROLE="${ROLE:?ROLE=provider or ROLE=buyer}"
NETWORK_ID="${NETWORK_ID:?NETWORK_ID=0x..., the NETWORK_ID of the chain}"
DATA="${DATA:-/opt/6529-ai-rehearsal}"
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
TRANSPORT="${TRANSPORT:-tor}"
FUND_WAIT="${FUND_WAIT:-120}"
MODEL=qwen3-0.6b
mkdir -p "$DATA"
chmod 700 "$DATA"
LOG="$DATA/rehearsal.log"
exec > >(tee -a "$LOG") 2>&1
say() { printf '%s  %s\n' "$(date -u +%FT%TZ)" "$*"; }
pass() { say "PASS $*"; }
skip() { say "SKIP $*"; }
fail() {
  say "FAIL $*"
  exit 1
}
CLI=("$REPO/target/release/6529-ai-cli" --data "$DATA")

# The service's API with its owner token: api METHOD PATH [JSON]. Prints the
# JSON answer, or exits 1 with it.
api() {
  python3 - "$DATA/run/api.json" "$@" <<'PY'
import json, sys, urllib.request, urllib.error
info = json.load(open(sys.argv[1]))
method, path = sys.argv[2], sys.argv[3]
data = sys.argv[4].encode() if len(sys.argv) > 4 else None
req = urllib.request.Request(info["url"].rstrip("/") + path, data=data, method=method, headers={
    "Authorization": "Bearer " + info["token"], "Content-Type": "application/json"})
try:
    with urllib.request.urlopen(req, timeout=600) as r:
        print(r.read().decode())
except urllib.error.HTTPError as e:
    print(e.read().decode())
    sys.exit(1)
PY
}

# A field of a JSON document on standard input: jget '.a.b'.
jget() { jq -r "$1"; }

# Waits up to $1 minutes, every 30 s, until the command $2 succeeds.
wait_for() {
  local minutes="$1"
  shift
  local until=$(($(date +%s) + minutes * 60))
  while ! "$@"; do
    [ "$(date +%s)" -lt "$until" ] || return 1
    sleep 30
  done
}

build() {
  say "packages"
  apt-get -o DPkg::Lock::Timeout=600 update -q >/dev/null
  DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=600 install -yq build-essential cmake ninja-build pkg-config libssl-dev \
    clang python3 curl jq socat openssl >/dev/null || fail "packages: apt-get failed"
  if ! command -v cargo >/dev/null && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    local toolchain
    toolchain=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$REPO/rust-toolchain.toml")
    curl -fsSL --proto '=https' --tlsv1.2 https://sh.rustup.rs | sh -s -- -y --profile minimal \
      --default-toolchain "$toolchain" >/dev/null || fail "build: rustup failed"
  fi
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
  say "6529 AI at $(git -C "$REPO" rev-parse HEAD)"
  (cd "$REPO" && cargo build --release --locked -p ai-service -p ai-cli -j "$(nproc)") >"$DATA/build.log" 2>&1 ||
    fail "build: cargo failed; see $DATA/build.log"
  if [ "$ROLE" = provider ] && [ ! -x "$DATA/llama.cpp/build/bin/llama-server" ]; then
    say "llama.cpp from pins/engines.tsv"
    local url sha
    read -r url sha < <(awk -F'\t' '$1 == "llama.cpp" {print $6, $7}' "$REPO/pins/engines.tsv")
    curl -fsSL --proto '=https' --retry 3 -o "$DATA/llama.tar.gz" "$url" || fail "build: llama.cpp download"
    echo "$sha  $DATA/llama.tar.gz" | sha256sum -c - >/dev/null || fail "build: llama.cpp SHA-256 differs"
    mkdir -p "$DATA/llama.cpp"
    tar -xzf "$DATA/llama.tar.gz" -C "$DATA/llama.cpp" --strip-components=1 --no-same-owner
    cmake -S "$DATA/llama.cpp" -B "$DATA/llama.cpp/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DGGML_CUDA=OFF \
      -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF >"$DATA/llama-build.log" 2>&1 &&
      cmake --build "$DATA/llama.cpp/build" --target llama-server -j "$(nproc)" >>"$DATA/llama-build.log" 2>&1 ||
      fail "build: llama.cpp; see $DATA/llama-build.log"
  fi
  pass "build: $(git -C "$REPO" rev-parse --short HEAD)"
}

# The registry index's CID: the raw CIDv1 of pins/registry/index.json.
index_cid() {
  python3 - "$REPO/pins/registry/index.json" <<'PY'
import base64, hashlib, sys
d = hashlib.sha256(open(sys.argv[1], "rb").read()).digest()
print("b" + base64.b32encode(bytes([1, 0x55, 0x12, 0x20]) + d).decode().lower().rstrip("="))
PY
}

configure() {
  if [ -n "${CHAIN_FORWARD:-}" ]; then
    pkill -f "socat TCP-LISTEN:57800" || true
    nohup socat TCP-LISTEN:57800,fork,reuseaddr,bind=127.0.0.1 "TCP:$CHAIN_FORWARD" >/dev/null 2>&1 &
    CHAIN_API=http://127.0.0.1:57800
  fi
  CHAIN_API="${CHAIN_API:?CHAIN_API, or CHAIN_FORWARD=host:port}"
  {
    echo 'mode = "local"'
    echo "data_dir = \"$DATA\""
    echo "port = ${API_PORT:-8000}"
    if [ "$ROLE" = provider ]; then
      echo '[engines]'
      echo "llama_server = \"$DATA/llama.cpp/build/bin/llama-server\""
      echo '[registry]'
      echo "index = \"$(index_cid)\""
      printf 'gateways = [%s]\n' "$(for g in ${REGISTRY_GATEWAYS:?REGISTRY_GATEWAYS=URL}; do printf '"%s", ' "$g"; done | sed 's/, $//')"
    fi
    echo '[network]'
    echo 'enabled = true'
    echo "transport = \"$TRANSPORT\""
    if [ "$ROLE" = provider ]; then
      echo 'offer = ["*"]'
      echo "price_in_per_m = \"${PRICE_IN:-10}\""
      echo "price_out_per_m = \"${PRICE_OUT:-100}\""
      [ -n "${ANNOUNCE:-}" ] && echo "announce = [\"$ANNOUNCE\"]"
      [ -n "${LISTEN:-}" ] && echo "listen = [\"$LISTEN\"]"
    fi
    [ "$TRANSPORT" = direct ] && echo 'dial_private_addrs = true'
    echo '[chain]'
    echo 'enabled = true'
    echo "api = \"$CHAIN_API\""
    echo "network_id = \"$NETWORK_ID\""
    if [ "${CHAIN_CLOCK:-0}" = 1 ]; then
      echo 'clock = "chain"'
      echo 'refresh_seconds = 30'
    else
      echo 'refresh_seconds = 60'
    fi
  } >"$DATA/ai.toml"
  pkill -f "6529-ai --config $DATA/ai.toml" || true
  sleep 1
  nohup "$REPO/target/release/6529-ai" --config "$DATA/ai.toml" >>"$DATA/service.log" 2>&1 &
  wait_for 2 test -s "$DATA/run/api.json" || fail "service: it didn't start; see $DATA/service.log"
  chain_read() { [ "$(api GET /ai/v1/chain | jget '.network')" = "$NETWORK_ID" ]; }
  wait_for 5 chain_read || fail "chain: not read from $CHAIN_API: $(api GET /ai/v1/chain | jget '.problem')"
  local c
  c=$(api GET /ai/v1/chain)
  pass "chain: rule version $(echo "$c" | jget .ruleVersion), runs $(echo "$c" | jq -c .runs)"
  if [ "$(echo "$c" | jget .runs.channels)" != true ]; then
    [ "${REQUIRE_CHANNELS:-1}" = 0 ] || fail "chain: its rule version doesn't run payment channels"
    skip "channels: the chain's rule version doesn't run them; going on, REQUIRE_CHANNELS=0"
  fi
}

wallet() {
  if [ ! -s "$DATA/wallet.pass" ]; then
    (umask 077 && openssl rand -base64 24 >"$DATA/wallet.pass")
  fi
  if [ "$(api GET /ai/v1/chain/wallet | jget .exists)" = true ]; then
    "${CLI[@]}" chain wallet unlock <"$DATA/wallet.pass" >/dev/null || fail "wallet: it doesn't unlock"
  else
    "${CLI[@]}" chain wallet create <"$DATA/wallet.pass" >/dev/null || fail "wallet: it wasn't made"
  fi
  ADDRESS=$(api GET /ai/v1/chain/wallet | jget .address)
  pass "wallet: $ADDRESS (fund it with the chain's currency)"
}

balance() { api GET /ai/v1/chain/wallet | jget '.balance // "0"'; }
funded() {
  local w
  w=$(api GET /ai/v1/chain/wallet)
  if [ "$(echo "$w" | jq '.held // [] | length')" -gt 0 ]; then
    say "credits held for the wallet: claiming them"
    api POST /ai/v1/chain/wallet/send '{"action":"claim"}' >/dev/null || return 1
  fi
  [ "$(echo "$w" | jget '.balance // "0"')" != 0 ]
}

fund() {
  if [ "$FUND_WAIT" = 0 ]; then
    skip "funds: not waited for, FUND_WAIT=0; the wallet holds $(api GET /ai/v1/chain/wallet | jget .balanceText)"
    return
  fi
  wait_for "$FUND_WAIT" funded || fail "funds: none reached $ADDRESS in $FUND_WAIT minutes"
  pass "funds: $(api GET /ai/v1/chain/wallet | jget .balanceText) at the finalized block"
}

provider() {
  "${CLI[@]}" registry fetch "$MODEL" >/dev/null || fail "model: the fetch failed"
  "${CLI[@]}" registry serve "$MODEL" >/dev/null || fail "model: serve failed"
  ready() { api GET /ai/v1/status | jq -e ".models | index(\"$MODEL\")" >/dev/null; }
  wait_for 10 ready || fail "model: $MODEL isn't ready; see $DATA/service.log"
  pass "model: $MODEL served at ${PRICE_OUT:-100} out and ${PRICE_IN:-10} in, \$fake6529 per million tokens"
  "${CLI[@]}" chain wallet provider --wait || fail "provider: the setup stopped"
  local w
  w=$(api GET /ai/v1/chain/wallet)
  pass "provider: number $(echo "$w" | jget .provider.number), key listed $(echo "$w" | jget .keyListed), active from $(echo "$w" | jget .keyActiveFrom) ms"
  if [ "$(api GET /ai/v1/chain | jget .runs.models)" = true ]; then
    local r
    if r=$(api POST /ai/v1/chain/wallet/send "{\"action\":\"model\",\"model\":\"$MODEL\"}"); then
      pass "model entry: MODEL_REGISTER $(echo "$r" | jget .txId)"
    elif echo "$r" | grep -q chain_holds_it; then
      pass "model entry: the registry lists $MODEL already"
    else
      fail "model entry: $r"
    fi
  else
    skip "model entry: the rule version runs no model registry"
  fi
  say "PROVIDER READY $ADDRESS: give it to the buyer as PROVIDER"
  local until=$(($(date +%s) + ${STAY:-600} * 60)) claimed=0
  while [ "$(date +%s)" -lt "$until" ] && [ ! -e "$DATA/stop" ]; do
    local served
    served=$(api GET /ai/v1/chain/channels | jq -c '[.served[] | {channelId, chargedText, paidText, claimableText, ended, claimTx}]')
    say "served channels: $served"
    local n
    n=$(echo "$served" | jq '[.[] | select(.paidText != "0")] | length')
    if [ "$n" -gt "$claimed" ]; then
      pass "claim: $n channels have paid this provider"
      claimed=$n
    fi
    sleep 60
  done
  say "provider done"
}

# A channel's default hours: $1 on this computer's clock, $2 on a chain
# clock that runs fast, about 56 and 8 real minutes at 180 times real time.
chain_hours() { if [ "${CHAIN_CLOCK:-0}" = 1 ]; then echo "$2"; else echo "$1"; fi; }

# The buyer's paying channel with `id` from the channels list.
paying() { api GET /ai/v1/chain/channels | jq -c ".paying[] | select(.channelId == \"$1\")"; }

# Opens a channel of $1 $fake6529 for $2 hours to the provider, and waits
# for it to be open. Sets CHANNEL.
open_channel() {
  local r
  r=$(api POST /ai/v1/chain/wallet/send "{\"action\":\"open\",\"to\":\"$PROVIDER\",\"amount\":\"$1\",\"hours\":$2}") ||
    fail "open: $r"
  local tx
  tx=$(echo "$r" | jget .txId)
  CHANNEL=$(api GET /ai/v1/chain/channels | jq -r ".paying[] | select(.openTx == \"$tx\") | .channelId")
  is_open() { [ "$(paying "$CHANNEL" | jget .state)" = open ]; }
  wait_for 20 is_open || fail "open: channel $CHANNEL isn't open: $(paying "$CHANNEL")"
  pass "open: $CHANNEL, CHANNEL_OPEN $tx, $1 \$fake6529 for $2 hours"
}

# One chat request. Prints its charge, the channel's total, the account
# that served it and the start of the reply; on a refusal, prints the
# API's error and returns 1.
paid_request() {
  local r
  if ! r=$(api POST /v1/chat/completions "{\"model\":\"$MODEL\",\"messages\":[{\"role\":\"user\",\"content\":\"Name one color.\"}],\"max_tokens\":32,\"chat_template_kwargs\":{\"enable_thinking\":false}}"); then
    echo "$r"
    return 1
  fi
  echo "$r" | jq -r '"\(.x6529.charge // 0) \(.x6529.cumulative // 0) \(.x6529.provider.account // "") \(.choices[0].message.content | gsub("\\s+"; " ") | .[0:40])"'
}

# A paid request on the open channel, served by the provider at a charge
# above 0. Prints what paid_request prints.
paid_by_provider() {
  local out charge cumulative account
  out=$(paid_request) || {
    echo "the request failed: $out"
    return 1
  }
  read -r charge cumulative account _ <<<"$out"
  [ "$account" = "$PROVIDER" ] || {
    echo "served by $account, not the provider"
    return 1
  }
  [ "$charge" != 0 ] || {
    echo "the receipt charges nothing"
    return 1
  }
  echo "$out"
}

buyer() {
  PROVIDER="${PROVIDER:?PROVIDER=0x..., the wallet address of the provider}"
  PROVIDER=$(echo "$PROVIDER" | tr 'A-F' 'a-f')
  found() {
    api GET /ai/v1/chain/providers |
      jq -e ".providers[] | select((.account | ascii_downcase) == \"$PROVIDER\" and .skipped == null)" >/dev/null &&
      api GET /ai/v1/network | jq -e ".status.listed[]? | select(.source == \"chain\" and ((.account // \"\") | ascii_downcase) == \"$PROVIDER\" and (.models | index(\"$MODEL\")))" >/dev/null
  }
  wait_for "${DISCOVER_WAIT:-180}" found || fail "discover: $PROVIDER isn't usable from the chain; its key counts from the second hour boundary after its grant"
  pass "discover: $PROVIDER from the chain, serving $MODEL"
  local refused
  if refused=$(paid_request); then
    fail "unpaid: the priced model served a request with no channel"
  fi
  # The provider's refusal names the price and the channel; anything else,
  # such as no connection, is another failure.
  echo "$refused" | grep -qi 'priced\|channel' || fail "unpaid: refused for another reason: $refused"
  pass "unpaid: the priced model refused a request with no channel"
  local before
  before=$(balance)
  open_channel "${AMOUNT_A:-1}" "${HOURS_A:-$(chain_hours 2 168)}"
  local a=$CHANNEL i total=0
  for i in $(seq 1 "${REQUESTS:-5}"); do
    local out
    out=$(paid_by_provider) || fail "paid $i: $out"
    read -r charge cumulative _ <<<"$out"
    say "paid $i: charge $charge, channel total $cumulative: $out"
    total=$cumulative
  done
  pass "paid: ${REQUESTS:-5} requests on $a, receipts total $total base units"
  claimed() { [ "$(paying "$a" | jget .paidText)" != 0 ]; }
  wait_for 30 claimed || fail "claim: the provider claimed nothing on $a in 30 minutes"
  pass "claim: the provider claimed $(paying "$a" | jget .paidText) on $a"
  [ "$(paying "$a" | jget .closeHeld)" = true ] || fail "close: the provider sent no close for $a"
  local r
  r=$(api POST /ai/v1/chain/wallet/send "{\"action\":\"close\",\"channel\":\"$a\"}") || fail "close: $r"
  closed() { [ "$(paying "$a" | jget .state)" = closed ]; }
  wait_for 40 closed || fail "close: $a isn't closed at the finalized block: $(paying "$a")"
  pass "close: CHANNEL_CLOSE_COOP $(echo "$r" | jget .txId) paid the provider $(paying "$a" | jget .closeFinalText); balance $before -> $(balance)"
  open_channel "${AMOUNT_B:-0.1}" "${HOURS_B:-$(chain_hours 1 24)}"
  local b=$CHANNEL
  local out
  out=$(paid_by_provider) || fail "settle: the request on $b: $out"
  local settle
  settle=$(paying "$b" | jget .settleAt)
  local clock=""
  [ "${CHAIN_CLOCK:-0}" = 1 ] && clock=" by the chain's clock"
  pass "settle: $b paid one request; it settles by itself after $(date -u -d "@$((settle / 1000))" +%FT%TZ)$clock"
  if [ "${SETTLE_WAIT:-120}" = 0 ]; then
    skip "settled: SETTLE_WAIT=0"
    return
  fi
  local minutes=$(((settle / 1000 - $(date +%s)) / 60 + ${SETTLE_WAIT:-120}))
  # A chain clock that runs faster than real time says nothing of how many
  # real minutes the settling takes.
  [ "${CHAIN_CLOCK:-0}" = 1 ] && minutes=${SETTLE_MAX:-300}
  if [ "$minutes" -gt "${SETTLE_MAX:-300}" ]; then
    skip "settled: $b settles more than ${SETTLE_MAX:-300} minutes from now; the chain's grace sets when"
    return
  fi
  closed_b() { [ "$(paying "$b" | jget .state)" = closed ]; }
  wait_for "$minutes" closed_b || fail "settled: $b is still on the chain $minutes minutes on"
  pass "settled: $b returned its rest; balance now $(balance)"
}

build
configure
wallet
fund
case "$ROLE" in
provider) provider ;;
buyer) buyer ;;
*) fail "ROLE: provider or buyer" ;;
esac
say "done: send $LOG and $DATA/service.log"
