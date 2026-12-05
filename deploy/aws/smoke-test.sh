#!/usr/bin/env bash
# Sends real requests through 6529-ai's one API on this instance and prints
# one line per check: the chat page, status, a request without a key, chat
# with each chat model, code, an image, a question about that image, speech
# to text, and text to speech, written down again by the speech model. It picks models this computer serves from the API's own
# list by modality, so it works for the GPU demo and for a CPU test alike.
# Then, for each other offer the config turns on: IPFS (Kubo's RPC API
# refuses a call without the service's secret; pin a small file added
# through Kubo with it, and prove it), a gVisor or Firecracker session that
# fetches a page through the recording proxy while a direct connection
# fails, is checkpointed, suspended and resumed, and proxy credentials
# issued, used and recorded. With [network] on, it sends a request on each
# route to a model that only another computer serves: chat, streamed chat,
# a completion, a tool call and its result, embeddings, an image and speech
# to text. Run
# it as root, on Linux or macOS:
#
#   sudo deploy/aws/smoke-test.sh
#
# It reads the URL and the owner token from the service's run/api.json.
# The generated image is kept at $DATA/run/smoke.png.
set -uo pipefail
DATA="${DATA:-/opt/6529-ai}"
API_JSON="$DATA/run/api.json"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }
# Seconds since 1970 with a fraction, on Linux and macOS alike.
now() { python3 -c 'import time; print(time.time())'; }
since() { python3 -c "import time; print(round(time.time() - $1, 1))"; }

# The sample from the whisper.cpp source archive that bootstrap.sh keeps,
# written to $1.
sample_wav() {
  set -- "$1" "$DATA"/cache/whisper.cpp/whisper.cpp-*.tar.gz
  python3 -I - "$1" "$2" <<'EOF' 2>/dev/null
import sys, tarfile
out, archive = sys.argv[1], sys.argv[2]
with tarfile.open(archive) as t:
    m = next(m for m in t.getmembers() if m.name.endswith("/samples/jfk.wav"))
    open(out, "wb").write(t.extractfile(m).read())
EOF
}

URL=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["url"].rstrip("/"))' "$API_JSON") || {
  echo "no $API_JSON: is 6529-ai running?"
  exit 1
}
TOKEN=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["token"])' "$API_JSON")
AUTH=(-H "Authorization: Bearer $TOKEN")

# WAIT_READY=MINUTES first waits, up to that long, until every engine is
# ready or failed, for a model that 6529-ai is still downloading or loading.
if [ "${WAIT_READY:-0}" -gt 0 ]; then
  for _ in $(seq 1 $((WAIT_READY * 2))); do
    waiting=$(curl -s --max-time 10 "$URL/ai/v1/status" "${AUTH[@]}" | python3 -c '
import json, sys
try:
    e = json.load(sys.stdin).get("engines") or []
except ValueError:
    e = [{}]
print(" ".join(str(x.get("model")) + "=" + str(x.get("state")) for x in e if x.get("state") not in ("ready", "failed")))')
    [ -z "$waiting" ] && break
    [ "$waiting" = "${last_waiting:-}" ] || echo "waiting for $waiting"
    last_waiting=$waiting
    sleep 30
  done
fi

# Prints "model | seconds | tokens a second | first 160 characters of the reply".
# With EXPECT set, the reply must also match that regular expression, ignoring
# case: a reply that isn't empty can still be nonsense.
chat() { # json-body on stdin
  local start out
  start=$(now)
  out=$(curl -s --max-time 900 "$URL/v1/chat/completions" "${AUTH[@]}" -H 'Content-Type: application/json' -d @-)
  python3 -c '
import json, re, sys, time
start = float(sys.argv[1]); raw = sys.stdin.read()
try:
    d = json.loads(raw)
    full = " ".join((d["choices"][0]["message"].get("content") or "").split())
    text = full[:160]
    if not text:
        # A thinking model can spend every token on hidden reasoning; that is no answer.
        print("empty reply: " + raw[:300]); sys.exit(1)
    expect = sys.argv[2]
    if expect and not re.search(expect, full, re.IGNORECASE):
        print(str(d.get("model")) + ": the reply does not match /" + expect + "/: " + text); sys.exit(1)
    tps = (d.get("timings") or {}).get("predicted_per_second")
    model, secs, rate = d.get("model"), time.time() - start, tps and round(tps)
    print(f"{model} | {secs:.1f} s | {rate} tok/s | {text}")
except Exception:
    print("no reply: " + raw[:300]); sys.exit(1)
' "$start" "${EXPECT:-}" <<<"$out"
}

question() { # model text -> chat request body
  python3 -c 'import json, sys; print(json.dumps({"model": sys.argv[1], "messages": [{"role": "user", "content": sys.argv[2]}], "max_tokens": 2000, "temperature": 0, "chat_template_kwargs": {"enable_thinking": False}}))' "$1" "$2"
}

# The page and the service.
if curl -sf --max-time 10 "$URL/" | grep -qi "<title>6529 AI"; then ok "chat page served at /"; else bad "chat page not served at /"; fi
code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$URL/v1/models")
if [ "$code" = 401 ]; then ok "a request without a key gets 401"; else bad "a request without a key got $code"; fi
if s=$(curl -sf --max-time 10 "$URL/ai/v1/status" "${AUTH[@]}"); then
  ok "status: $(python3 -c '
import json, sys
d = json.load(sys.stdin)
states = ", ".join(str(e.get("model")) + "=" + str(e.get("state")) for e in d.get("engines") or [])
gpus = (d.get("machine") or {}).get("gpus") or []
print(str(len(gpus)) + " GPUs; engines: " + states)' <<<"$s")"
else
  bad "status did not answer"
fi

# The models this computer serves, picked by modality from the API's list.
# The network's models come after, under "The 6529 AI network".
models=$(curl -s --max-time 10 "$URL/v1/models" "${AUTH[@]}")
pick() { # what -> model id(s)
  python3 -c '
import json, sys
what = sys.argv[1]
data = [m for m in json.loads(sys.stdin.read())["data"] if m.get("owned_by") != "network"]
chat = [m["id"] for m in data if m.get("modality") == "chat"]
if what == "chat": print(" ".join(chat))
elif what == "code": print(next((i for i in chat if "coder" in i), chat[0] if chat else ""))
elif what == "vision": print(next((m["id"] for m in data if "vision" in (m.get("capabilities") or [])), ""))
elif what == "image": print(next((m["id"] for m in data if m.get("modality") == "image"), ""))
elif what == "speech": print(next((m["id"] for m in data if m.get("modality") == "speech-to-text"), ""))
elif what == "voice": print(next((m["id"] for m in data if m.get("modality") == "text-to-speech"), ""))
' "$1" <<<"$models" 2>/dev/null
}
ok "models: $(python3 -c 'import json, sys; print(", ".join(m["id"] + " (" + str(m.get("modality")) + ")" for m in json.load(sys.stdin)["data"]))' <<<"$models" 2>/dev/null)"

for model in $(pick chat); do
  [ "$model" = "$(pick code)" ] && [ "$(pick chat | wc -w)" -gt 1 ] && continue
  # A small model can leave out both words and still answer well; nonsense
  # has none of these.
  if r=$(question "$model" "In two sentences: what is an NFT, and why would someone hold one for a long time?" | EXPECT='token|blockchain|digital' chat); then
    ok "chat $r"
  else
    bad "chat $model: $r"
  fi
done

code_model=$(pick code)
if [ -n "$code_model" ]; then
  if r=$(question "$code_model" "Write a Python function is_prime(n), with a docstring, and nothing else." | EXPECT="def is_prime" chat); then
    ok "code $r"
  else
    bad "code $code_model: $r"
  fi
fi

# An image, then a question about it if a model can see.
img="$DATA/run/smoke.png"
image_model=$(pick image)
if [ -n "$image_model" ]; then
  start=$(date +%s)
  curl -s --max-time 1800 "$URL/v1/images/generations" "${AUTH[@]}" -H 'Content-Type: application/json' \
    -d "{\"model\": \"$image_model\", \"prompt\": \"A small robot painting a portrait of a cat in a sunlit studio, oil painting\", \"n\": 1}" \
    | python3 -c 'import base64, json, sys; open(sys.argv[1], "wb").write(base64.b64decode(json.load(sys.stdin)["data"][0]["b64_json"]))' "$img" 2>/dev/null
  if [ -s "$img" ] && head -c 8 "$img" | grep -q PNG; then
    ok "image $image_model: $(wc -c <"$img" | tr -d ' ') bytes in $(($(date +%s) - start)) s, $img"
    vision_model=$(pick vision)
    if [ -n "$vision_model" ]; then
      body=$(python3 -c '
import base64, json, sys
url = "data:image/png;base64," + base64.b64encode(open(sys.argv[1], "rb").read()).decode()
print(json.dumps({"model": sys.argv[2], "messages": [{"role": "user", "content": [
    {"type": "text", "text": "Describe this image in one sentence."},
    {"type": "image_url", "image_url": {"url": url}}]}], "max_tokens": 2000, "temperature": 0}))' "$img" "$vision_model")
      if r=$(EXPECT="robot|cat|paint" chat <<<"$body"); then ok "vision $r"; else bad "vision $vision_model: $r"; fi
    fi
  else
    bad "image $image_model: no PNG came back"
  fi
fi

# Speech to text, on the sample that ships with whisper.cpp.
speech_model=$(pick speech)
if [ -n "$speech_model" ]; then
  wav="$(mktemp -d)/jfk.wav"
  sample_wav "$wav"
  start=$(now)
  r=$(curl -s --max-time 300 "$URL/v1/audio/transcriptions" "${AUTH[@]}" -F "file=@$wav" -F "model=$speech_model" -F response_format=json \
    | python3 -c 'import json, sys; print(" ".join(json.load(sys.stdin)["text"].split()))' 2>/dev/null)
  if [ -n "$r" ]; then
    ok "speech $speech_model: $(since "$start") s: $r"
  else
    bad "speech $speech_model: no transcript"
  fi
  rm -rf "$(dirname "$wav")"
fi

# Text to speech: two sentences spoken, checked by their length and level,
# and written down again by the speech-to-text model when one is served.
voice_model=$(pick voice)
if [ -n "$voice_model" ]; then
  said="The quick brown fox jumps over the lazy dog. Speech models turn written words into sound."
  out="$(mktemp -d)/said.wav"
  start=$(now)
  code=$(curl -s --max-time 600 -o "$out" -w '%{http_code}' "$URL/v1/audio/speech" "${AUTH[@]}" \
    -H 'Content-Type: application/json' \
    -d "$(python3 -c 'import json, sys; print(json.dumps({"model": sys.argv[1], "input": sys.argv[2], "voice": "alloy"}))' "$voice_model" "$said")")
  secs=$(since "$start")
  # The WAV's seconds and its level: RMS and peak in dBFS. Speech of these
  # 16 words takes several seconds, and silence measures below -60 dBFS.
  if level=$(python3 -I - "$out" <<'EOF' 2>&1
import array, math, sys, wave
w = wave.open(sys.argv[1])
assert w.getnchannels() == 1 and w.getsampwidth() == 2, "not 16-bit mono"
a = array.array("h", w.readframes(w.getnframes()))
seconds = len(a) / w.getframerate()
rms = math.sqrt(sum(x * x for x in a) / max(1, len(a)))
db = lambda v: 20 * math.log10(max(v, 1) / 32768)
peak = max((abs(x) for x in a), default=0)
print(f"{seconds:.1f} s at {w.getframerate()} Hz, RMS {db(rms):.1f} dBFS, peak {db(peak):.1f} dBFS")
assert seconds >= 3, f"only {seconds:.1f} s"
assert db(rms) > -45, f"RMS {db(rms):.1f} dBFS: near silence"
EOF
  ); then
    ok "voice $voice_model: HTTP $code in $secs s: $level"
    if [ -n "$speech_model" ]; then
      heard=$(curl -s --max-time 300 "$URL/v1/audio/transcriptions" "${AUTH[@]}" -F "file=@$out" -F "model=$speech_model" -F response_format=json \
        | python3 -c 'import json, sys; print(" ".join(json.load(sys.stdin)["text"].split()))' 2>/dev/null)
      # Most of the words must come back: the transcript's spelling and
      # punctuation may differ.
      if python3 -c '
import re, sys
words = lambda t: re.findall(r"[a-z]+", t.lower())
said, heard = words(sys.argv[1]), set(words(sys.argv[2]))
found = sum(w in heard for w in said)
print(f"{found} of {len(said)} words")
sys.exit(0 if found >= 0.8 * len(said) else 1)' "$said" "$heard" >/dev/null; then
        ok "voice $voice_model, written down by $speech_model: $heard"
      else
        bad "voice $voice_model, written down by $speech_model: \"$heard\" lacks the words said"
      fi
    fi
  else
    bad "voice $voice_model: HTTP $code: $level $(head -c 300 "$out")"
  fi
  rm -rf "$(dirname "$out")"
fi

# --- The other offers, through the management API. ---------------------------
# api METHOD PATH [JSON] sets $body to the reply and $code to its HTTP status.
api() {
  local out
  out=$(curl -s --max-time 300 -w '\n%{http_code}' -X "$1" "$URL$2" "${AUTH[@]}" -H 'Content-Type: application/json' \
    ${3:+-d "$3"})
  code=${out##*$'\n'}
  body=${out%$'\n'*}
}
field() { # a Python expression on d, the JSON on stdin -> its value
  python3 -c 'import json, sys; d = json.load(sys.stdin); v = eval(sys.argv[1]); print("" if v is None else v)' "$1" \
    2>/dev/null
}

api GET /ai/v1/offers
offers=$body
if [ "$code" = 200 ]; then
  ok "offers: $(field '", ".join(o["offer"] + "=" + o["state"] for o in d["offers"])' <<<"$offers")"
else
  bad "offers did not answer ($code)"
fi
state() { field "next(o for o in d['offers'] if o['offer'] == '$1')['state']" <<<"$offers"; }
reason() { field "next(o for o in d['offers'] if o['offer'] == '$1').get('reason')" <<<"$offers"; }
for offer in vm hosting ipfs internet-access; do
  [ "$(state "$offer")" != failed ] || bad "the $offer offer failed: $(reason "$offer")"
done
# bootstrap.sh puts the command line in $DATA/bin; a package puts it on PATH.
CLI="$DATA/bin/6529-ai-cli"
[ -x "$CLI" ] || CLI=$(command -v 6529-ai-cli || echo "$CLI")
if out=$("$CLI" --data "$DATA" offers 2>&1); then
  ok "6529-ai-cli offers prints $(wc -l <<<"$out" | tr -d ' ') lines"
else
  bad "6529-ai-cli offers: $out"
fi

# IPFS: Kubo's RPC API refuses a call without the secret the service keeps
# in $DATA/keys/kubo-api.secret. Then a small file added through that API
# with the secret, pinned through 6529-ai, and a proof of holding whose
# block hashes to the CID.
if [ "$(state ipfs)" = running ]; then
  kubo_api=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["Addresses"]["API"].split("/")[4])' \
    "$DATA/ipfs/config")
  secret_file="$DATA/keys/kubo-api.secret"
  [ -s "$secret_file" ] || bad "ipfs: no secret for Kubo's RPC API in $secret_file"
  # kubo COMMAND [CURL OPTIONS...] calls Kubo's RPC API with the secret. It
  # goes to curl on standard input, so no command line that other users
  # can list holds it.
  kubo() {
    local cmd=$1
    shift
    printf 'Authorization: Bearer %s\n' "$(cat "$secret_file" 2>/dev/null)" \
      | curl -s --max-time 60 -X POST -H @- "$@" "http://127.0.0.1:$kubo_api/api/v0/$cmd"
  }
  code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 10 -X POST "http://127.0.0.1:$kubo_api/api/v0/id")
  if [ "$code" = 403 ]; then
    ok "ipfs: Kubo's RPC API refuses a call without the secret (HTTP 403)"
  else
    bad "ipfs: a call to Kubo's RPC API without the secret got HTTP $code, not 403"
  fi
  sample=$(mktemp)
  printf '6529 AI smoke test, %s\n' "$(date -u +%FT%TZ)" >"$sample"
  cid=$(kubo "add?pin=false&cid-version=1&raw-leaves=true" -F "file=@$sample" | field 'd["Hash"]')
  api POST /ai/v1/ipfs/pins "{\"cid\": \"$cid\", \"requestedBy\": \"smoke-test\"}"
  if [ "$code" = 201 ] && [ "$(field 'd["cid"]' <<<"$body")" = "$cid" ]; then
    ok "ipfs: pinned $cid, $(field 'd["bytes"]' <<<"$body") bytes"
  else
    bad "ipfs: pinning ${cid:-nothing} answered $code: ${body:0:300}"
  fi
  api GET /ai/v1/ipfs/pins
  if [ "$(field "any(p['cid'] == '$cid' for p in d['data'])" <<<"$body")" = True ]; then
    ok "ipfs: the pin is listed"
  else
    bad "ipfs: the pin is not listed: ${body:0:300}"
  fi
  seed=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
  api POST /ai/v1/ipfs/prove "{\"root\": \"$cid\", \"seed\": \"$seed\", \"blocks\": 8, \"answerWithinMs\": 10000}"
  if [ "$code" = 200 ] && python3 -c '
import base64, hashlib, json, sys
cid, sample = sys.argv[1], open(sys.argv[2], "rb").read()
answer = json.load(sys.stdin)
# A CIDv1 in base32 (the "b" prefix): version, codec and the multihash,
# whose last 32 bytes are the SHA-256 of the block.
raw = base64.b32decode(cid[1:].upper() + "=" * (-len(cid[1:]) % 8))
block = base64.b64decode(answer["blocks"][0]["data"])
sys.exit(0 if hashlib.sha256(block).digest() == raw[-32:] and block == sample else 1)
' "$cid" "$sample" <<<"$body"; then
    ok "ipfs: the proof of holding came back, and its block hashes to the CID"
  else
    bad "ipfs: the proof failed ($code): ${body:0:300}"
  fi
  rm -f "$sample"
fi

# A session: a page through the recording proxy, seen in its records, a
# direct connection that fails, a checkpoint, and a suspend and resume. It
# boots the image bootstrap.sh made for the config's backend: the
# Firecracker guest image, or a busybox root for gVisor.
images="$DATA/host/images"
image=""
if [ -f "$images/ai6529-guest.ext4" ]; then
  image=ai6529-guest.ext4 isolation=Firecracker digest_of="$images/ai6529-guest.ext4"
  get='"curl", "-sS", "-m", "30"' direct="curl -sS -m 5"
elif [ -x "$images/busybox/bin/busybox" ]; then
  image=busybox isolation=gVisor digest_of="$images/busybox/bin/busybox"
  get='"wget", "-q", "-O", "-"' direct="wget -q -T 5 -O -"
fi
if [ "$(state vm)" = running ] && [ -n "$image" ]; then
  sid="smoke-$(date +%s)"
  digest="sha256:$(sha256sum "$digest_of" | cut -d' ' -f1)"
  spec="\"kind\": \"work\", \"image\": {\"digest\": \"$digest\", \"path\": \"$image\"}, \"process\": {\"argv\": [\"sleep\", \"3600\"]}"
  start=$(now)
  api POST /ai/v1/vm/sessions "{\"id\": \"$sid\", $spec}"
  if [ "$code" = 201 ] && [ "$(field 'd["record"]["backend"]' <<<"$body")" = "${isolation,,}" ]; then
    ok "vm: session $sid runs in $isolation, started in $(python3 -c "import time; print(round(time.time() - $start, 2))") s; its traffic is recorded: $(field 'd["egressRecorded"]' <<<"$body")"
    api POST "/ai/v1/vm/sessions/$sid/exec" "{\"argv\": [$get, \"http://example.com/\"], \"timeoutMs\": 60000}"
    if [ "$(field 'd["code"]' <<<"$body")" = 0 ] && field 'd["stdout"]' <<<"$body" | grep -q "Example Domain"; then
      ok "vm: the session fetched http://example.com/ through the proxy"
    else
      bad "vm: the fetch through the proxy failed ($code): ${body:0:300}"
    fi
    api GET "/ai/v1/egress/sessions/$sid"
    if [ "$(field "any(r['host'] == 'example.com' and r['status'] == 200 for r in d['records'])" <<<"$body")" = True ]; then
      ok "vm: its records show the request: $(field 'd["head"]["records"]' <<<"$body") record(s), head $(field 'd["head"]["sha256"][:16]' <<<"$body")"
    else
      bad "vm: the request is not in its records ($code): ${body:0:300}"
    fi
    # The name is looked up here, so the session tries the site's own
    # address with no proxy, and its network must refuse it at once.
    ip=$(getent ahostsv4 example.com | awk 'NR == 1 {print $1}')
    start=$(date +%s)
    api POST "/ai/v1/vm/sessions/$sid/exec" "{\"argv\": [\"sh\", \"-c\",
      \"unset http_proxy HTTP_PROXY https_proxy HTTPS_PROXY; $direct http://$ip/\"], \"timeoutMs\": 30000}"
    took=$(($(date +%s) - start))
    if [ -n "$ip" ] && [ "$code" = 200 ] && [ "$(field 'd["code"]' <<<"$body")" != 0 ] && [ "$took" -lt 4 ]; then
      ok "vm: a direct connection from the session to $ip fails, in $took s"
    else
      bad "vm: a direct connection to ${ip:-the site} did not fail at once ($code, $took s): ${body:0:300}"
    fi
    api POST "/ai/v1/vm/sessions/$sid/exec" '{"argv": ["sh", "-c", "echo kept > /workspace/smoke.txt"]}'
    api POST "/ai/v1/vm/sessions/$sid/checkpoint" '{}'
    if [ "$code" = 200 ]; then
      ok "vm: checkpoint $(field 'd["sha256"][:16]' <<<"$body"), $(field 'd["bytes"]' <<<"$body") bytes"
    else
      bad "vm: the checkpoint failed ($code): ${body:0:300}"
    fi
    api POST "/ai/v1/vm/sessions/$sid/suspend" '{}'
    if [ "$code" = 200 ]; then
      sha=$(field 'd["checkpoint"]["sha256"]' <<<"$body")
      cid=$(field 'd["checkpoint"]["cid"]' <<<"$body")
      ok "vm: suspended to checkpoint ${sha:0:16}${cid:+, on IPFS as $cid}"
      restore="{\"sha256\": \"$sha\"${cid:+, \"cid\": \"$cid\"}}"
      api POST /ai/v1/vm/sessions "{\"id\": \"$sid\", $spec, \"restoreFrom\": $restore}"
      if [ "$code" = 201 ]; then
        api POST "/ai/v1/vm/sessions/$sid/exec" '{"argv": ["cat", "/workspace/smoke.txt"]}'
        if [ "$(field 'd["stdout"]' <<<"$body")" = kept ]; then
          ok "vm: resumed $sid, and its workspace kept its file"
        else
          bad "vm: the resumed session lost its file ($code): ${body:0:300}"
        fi
      else
        bad "vm: the resume answered $code: ${body:0:300}"
      fi
    else
      bad "vm: the suspend answered $code: ${body:0:300}"
    fi
    api POST "/ai/v1/vm/sessions/$sid/stop" '{}'
    if [ "$code" = 200 ] && [ "$(field 'd["restored_from"]["suspended"]' <<<"$body")" = "$sid" ]; then
      ok "vm: the session ended after $(field 'd["run_ms"]' <<<"$body") ms; its record names the session it resumed"
    else
      bad "vm: ending the session answered $code: ${body:0:300}"
    fi
  else
    bad "vm: the session did not start in $isolation ($code): ${body:0:400}"
  fi
fi

# Internet access for a session elsewhere: credentials, one request with
# them, and the request in its records.
if [ "$(state internet-access)" = running ]; then
  proxy=$(field 'd["internetAccess"]["listen"]' <<<"$offers")
  pid="smoke-proxy-$(date +%s)"
  api POST /ai/v1/egress/sessions "{\"id\": \"$pid\"}"
  password=$(field 'd["password"]' <<<"$body")
  got=$(curl -s -o /dev/null -w '%{http_code}' --max-time 60 -x "http://$proxy" --proxy-user "$pid:$password" \
    http://example.com/)
  if [ "$got" = 200 ]; then
    ok "internet access: http://example.com/ through $proxy with issued credentials"
  else
    bad "internet access: the proxy answered $got"
  fi
  api GET "/ai/v1/egress/sessions/$pid"
  records=$(field 'd["head"]["records"]' <<<"$body")
  if [ "${records:-0}" -ge 1 ]; then
    ok "internet access: $records record(s) for $pid"
  else
    bad "internet access: no records for $pid ($code)"
  fi
  api DELETE "/ai/v1/egress/sessions/$pid"
  if [ "$code" = 200 ]; then ok "internet access: $pid's access ended"; else bad "internet access: ending it answered $code"; fi
fi

# --- The 6529 AI network. ----------------------------------------------------
# With [network] on: this computer's place on the network, then a request
# on each route to a model that only another computer serves. Each reply's
# x6529 must name another computer's peer and hold its signed receipt.
# WAIT_NETWORK=MINUTES (5 unless set) waits that long for another
# computer's models. EXPECT_NETWORK=1 counts none as a failure even with no
# peer, as on a computer given PROVIDERS it never reached.
api GET /ai/v1/network
net=$body
if [ "$code" = 200 ] && [ "$(field 'd["enabled"]' <<<"$net")" = True ]; then
  me=$(field 'd["status"]["peerId"]' <<<"$net")
  serving=$(field 'd["status"]["serving"]["state"]' <<<"$net")
  ok "network: $(field 'd["status"]["network"]' <<<"$net") as peer $me, $(field 'len(d["status"]["peers"])' <<<"$net") peer(s), serving: $serving"
  if [ "$serving" = waiting ]; then
    bad "network: this computer doesn't serve: $(field 'd["status"]["serving"]["detail"]' <<<"$net")"
  fi
  netpick() { # what -> the network's model IDs of that kind; any -> all of them
    python3 -c '
import json, sys
kinds = {"chat": "chat", "embeddings": "embeddings", "image": "image", "speech": "speech-to-text"}
what = sys.argv[1]
data = [m for m in json.loads(sys.stdin.read())["data"] if m.get("owned_by") == "network"]
print(" ".join(m["id"] for m in data if what == "any" or m.get("modality") == kinds[what]))' "$1" <<<"$netmodels" 2>/dev/null
  }
  # served_elsewhere: the reply's JSON on stdin; prints the provider and the
  # receipts, or why the reply didn't come from another computer.
  served_elsewhere() {
    python3 -c '
import json, sys
me = sys.argv[1]
try:
    x = json.load(sys.stdin).get("x6529") or {}
except ValueError:
    print("no JSON reply"); sys.exit(1)
peer = (x.get("provider") or {}).get("peer") or ""
if x.get("tier") != "network" or not peer or peer == me or not x.get("receipts"):
    print("x6529 is " + json.dumps(x)[:300]); sys.exit(1)
print("served by peer ..." + peer[-8:] + " with " + str(len(x["receipts"])) + " receipt(s)")' "$me"
  }
  netmodels=""
  for _ in $(seq 1 $((${WAIT_NETWORK:-5} * 6))); do
    netmodels=$(curl -s --max-time 10 "$URL/v1/models" "${AUTH[@]}")
    [ -n "$(netpick any)" ] && break
    sleep 10
  done
  peers=$(curl -s --max-time 10 "$URL/ai/v1/network" "${AUTH[@]}" | field 'len(d["status"]["peers"])')
  if [ -z "$(netpick any)" ]; then
    if [ "${peers:-0}" -gt 0 ] || [ "${EXPECT_NETWORK:-0}" = 1 ]; then
      bad "network: no model from another computer after ${WAIT_NETWORK:-5} minutes, with $peers peer(s)"
    else
      ok "network: no other computer has joined, so there is nothing to request from one; EXPECT_NETWORK=1 counts that as a failure"
    fi
  else
    ok "network: models from other computers: $(netpick any)"
  fi
  netpost() { # path, the JSON body on stdin -> the reply
    curl -s --max-time 900 "$URL$1" "${AUTH[@]}" -H 'Content-Type: application/json' -d @-
  }

  for model in $(netpick chat); do
    out=$(question "$model" "In two sentences: what is an NFT, and why would someone hold one for a long time?" \
      | netpost /v1/chat/completions)
    text=$(python3 -c 'import json, sys; print(" ".join((json.load(sys.stdin)["choices"][0]["message"].get("content") or "").split())[:120])' <<<"$out" 2>/dev/null)
    if who=$(served_elsewhere <<<"$out") && [ -n "$text" ]; then
      ok "network chat $model: $who: $text"
    else
      bad "network chat $model: ${who:-} ${out:0:300}"
    fi
  done

  chat_model=$(netpick chat | cut -d' ' -f1)
  if [ -n "$chat_model" ]; then
    # Streamed: the chunks carry text, and the last before [DONE] the x6529.
    if r=$(question "$chat_model" "Count from 1 to 5." | python3 -c '
import json, sys
b = json.load(sys.stdin); b["stream"] = True; b["stream_options"] = {"include_usage": True}; print(json.dumps(b))' \
      | curl -sN --max-time 900 "$URL/v1/chat/completions" "${AUTH[@]}" -H 'Content-Type: application/json' -d @- \
      | python3 -c '
import json, sys
me = sys.argv[1]
chunks = [json.loads(l[6:]) for l in sys.stdin.read().split("\n") if l.startswith("data: {")]
text = "".join(c["choices"][0]["delta"].get("content") or "" for c in chunks if c.get("choices"))
x = next((c["x6529"] for c in reversed(chunks) if c.get("x6529", {}).get("receipts")), None)
if not text or not x or x["provider"]["peer"] == me:
    print("text " + repr(text[:80]) + ", x6529 " + json.dumps(x)[:200]); sys.exit(1)
print(str(len(chunks)) + " chunks: " + " ".join(text.split())[:80])' "$me"); then
      ok "network stream $chat_model: $r"
    else
      bad "network stream $chat_model: $r"
    fi
    # A completion: a prompt with no chat template.
    out=$(printf '{"model": "%s", "prompt": "The capital of France is", "max_tokens": 16, "temperature": 0}' "$chat_model" \
      | netpost /v1/completions)
    text=$(python3 -c 'import json, sys; print(" ".join(json.load(sys.stdin)["choices"][0]["text"].split())[:80])' <<<"$out" 2>/dev/null)
    if who=$(served_elsewhere <<<"$out") && [ -n "$text" ]; then
      ok "network completion $chat_model: $who: $text"
    else
      bad "network completion $chat_model: ${who:-} ${out:0:300}"
    fi
    # A tool call, and its result sent back.
    if r=$(python3 - "$URL" "$TOKEN" "$chat_model" "$me" <<'EOF'
import json, sys, urllib.request
url, token, model, me = sys.argv[1:]
def post(body):
    req = urllib.request.Request(url + "/v1/chat/completions", json.dumps(body).encode(),
        {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(req, timeout=900))
tools = [{"type": "function", "function": {"name": "get_weather", "description": "The weather now in a city",
    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}}}]
messages = [{"role": "user", "content": "What is the weather in Oslo now? Use the tool."}]
common = {"model": model, "tools": tools, "max_tokens": 1000, "temperature": 0,
    "chat_template_kwargs": {"enable_thinking": False}}
first = post(dict(common, messages=messages, tool_choice="required"))
calls = first["choices"][0]["message"].get("tool_calls") or []
if not calls or calls[0]["function"]["name"] != "get_weather":
    print("no get_weather call: " + json.dumps(first["choices"][0])[:300]); sys.exit(1)
args = json.loads(calls[0]["function"]["arguments"])
messages += [{"role": "assistant", "content": None, "tool_calls": calls},
    {"role": "tool", "tool_call_id": calls[0]["id"], "content": json.dumps({"celsius": 18, "sky": "clear"})}]
second = post(dict(common, messages=messages))
answer = " ".join((second["choices"][0]["message"].get("content") or "").split())
if "18" not in answer:
    print("the answer leaves out the tool's 18: " + answer[:200]); sys.exit(1)
print("get_weather(" + json.dumps(args) + "), then: " + answer[:100])
EOF
    ); then
      ok "network tool call $chat_model: $r"
    else
      bad "network tool call $chat_model: $r"
    fi
  fi

  for model in $(netpick embeddings); do
    out=$(printf '{"model": "%s", "input": ["a cat sat on the mat", "the stock market fell"]}' "$model" \
      | netpost /v1/embeddings)
    dims=$(python3 -c 'import json, sys; d = json.load(sys.stdin)["data"]; print(len(d[0]["embedding"]) if len(d) == 2 and d[1]["embedding"] else "")' <<<"$out" 2>/dev/null)
    if who=$(served_elsewhere <<<"$out") && [ -n "$dims" ]; then
      ok "network embeddings $model: 2 vectors of $dims numbers, $who"
    else
      bad "network embeddings $model: ${who:-} ${out:0:300}"
    fi
  done

  for model in $(netpick image); do
    start=$(date +%s)
    out=$(printf '{"model": "%s", "prompt": "A lighthouse on a cliff at dusk, oil painting", "n": 1}' "$model" \
      | netpost /v1/images/generations)
    png=$(python3 -c '
import base64, json, sys
b = base64.b64decode(json.load(sys.stdin)["data"][0]["b64_json"])
print(len(b) if b[:8] == b"\x89PNG\r\n\x1a\n" else "")' <<<"$out" 2>/dev/null)
    if who=$(served_elsewhere <<<"$out") && [ -n "$png" ]; then
      ok "network image $model: a PNG of $png bytes in $(($(date +%s) - start)) s, $who"
    else
      bad "network image $model: ${who:-} ${out:0:300}"
    fi
  done

  for model in $(netpick speech); do
    wav="$(mktemp -d)/jfk.wav"
    sample_wav "$wav"
    out=$(curl -s --max-time 300 "$URL/v1/audio/transcriptions" "${AUTH[@]}" -F "file=@$wav" -F "model=$model" \
      -F response_format=json)
    text=$(python3 -c 'import json, sys; print(" ".join(json.load(sys.stdin)["text"].split()))' <<<"$out" 2>/dev/null)
    if who=$(served_elsewhere <<<"$out") && [ -n "$text" ]; then
      ok "network speech $model: $who: $text"
    else
      bad "network speech $model: ${who:-} ${out:0:300}"
    fi
    rm -rf "$(dirname "$wav")"
  done
fi

echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
