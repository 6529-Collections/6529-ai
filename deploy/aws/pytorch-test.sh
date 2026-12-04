#!/usr/bin/env bash
# Runs a 6529-ai of its own with the VM offer on gVisor, serves pytorch
# models from it, and tests them through the API, one line per check:
# - a small model, made on this computer with random weights, serves
#   /v1/images/generations, and lists "unconditional" in /v1/models;
# - the same seed gives the same PNG, another seed another, n = 2 gives
#   two images, and n = 5 is refused;
# - the model's session reaches no host, by name or by address;
# - a model whose code raises an error answers 500 with the error's line;
# - a session ended from the API is made again by the next request;
# - a model whose code never returns answers HTTP 504 at the time limit,
#   TIMEOUT seconds (60 unless set), with its session ended and no process
#   of it left on the host, even when the code ignores SIGTERM; the next
#   request makes the session again;
# - with BIG=1, a model of about 93 million parameters at 64 by 64
#   latents, with a decoder to 512 by 512, makes images at 50 DDIM steps,
#   and the script prints the seconds each took. SESSION_MB sets each
#   session's memory, 8192 unless set.
# No weights come from anywhere: the script makes them, with PyTorch, in
# the image the sessions boot.
#
# Run it as root on Linux, with jq, curl and mmdebstrap, nothing else on
# port 8000 or 10.65.0.0/16, and, with HELPER=1, no 6529 AI installed,
# since the helper keeps its sessions and images under
# /var/lib/6529-ai-sandbox:
#
#   sudo BIN=target/release/6529-ai RUNSC=/opt/6529-ai/bin/gvisor/runsc deploy/aws/pytorch-test.sh
#
# The image, Debian 13 with python3-torch and python3-numpy, takes a few
# minutes to make and is kept in IMAGE_CACHE for the next run. The rest
# lives in a folder of its own under /tmp, deleted at the end.
set -uo pipefail
BIN="${BIN:?set BIN to the 6529-ai to test}"
RUNSC="${RUNSC:?set RUNSC to the runsc program of gVisor}"
HELPER="${HELPER:-0}"
BIG="${BIG:-0}"
SESSION_MB="${SESSION_MB:-8192}"
TIMEOUT="${TIMEOUT:-60}"
IMAGE_CACHE="${IMAGE_CACHE:-/var/cache/6529-ai-pytorch-test/pytorch}"
WORK=$(mktemp -d /tmp/6529-ai-pytorch-test.XXXXXX)
DATA=$WORK/data
IMAGES=$DATA/host/images
CFG=$WORK/6529-ai.toml
SOCK=$WORK/helper/sandbox.sock
STATE=/var/lib/6529-ai-sandbox
GEN=$WORK/gen
pass=0
fail=0
ok() { printf 'ok    %s\n' "$*"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$*"; fail=$((fail + 1)); }

# --- The image: Debian 13 with PyTorch for the CPU, as Debian builds it. ---
if [ ! -x "$IMAGE_CACHE/usr/bin/python3" ]; then
  echo "making the image in $IMAGE_CACHE"
  rm -rf "$IMAGE_CACHE"
  mkdir -p "$(dirname "$IMAGE_CACHE")"
  mmdebstrap --variant=minbase --include=python3,python3-torch,python3-numpy trixie "$IMAGE_CACHE" \
    >"$WORK/mmdebstrap.log" 2>&1 || { bad "mmdebstrap failed; see $WORK/mmdebstrap.log"; exit 1; }
  mkdir -p "$IMAGE_CACHE/workspace"
  grep -q '^agent:' "$IMAGE_CACHE/etc/passwd" || echo 'agent:x:1000:1000:agent:/workspace:/bin/sh' >>"$IMAGE_CACHE/etc/passwd"
  grep -q '^agent:' "$IMAGE_CACHE/etc/group" || echo 'agent:x:1000:' >>"$IMAGE_CACHE/etc/group"
fi
mount --bind /proc "$IMAGE_CACHE/proc"
ok "the image has PyTorch $(chroot "$IMAGE_CACHE" python3 -c 'import torch; print(torch.__version__)' 2>/dev/null | tail -1)"
umount "$IMAGE_CACHE/proc"

# --- The models' code, and their weights made in the image. ---------------
mkdir -p "$GEN"
cat >"$GEN/tiny_sample.py" <<'EOF'
"""A small unconditional model for 6529 AI's tests: random weights, DDIM."""
import json
import torch
from torch import nn


class Denoiser(nn.Module):
    def __init__(self):
        super().__init__()
        self.time = nn.Linear(1, 32)
        self.inp = nn.Conv2d(4, 32, 3, padding=1)
        self.mid = nn.Conv2d(32, 32, 3, padding=1)
        self.out = nn.Conv2d(32, 4, 3, padding=1)

    def forward(self, x, t):
        h = torch.nn.functional.silu(self.inp(x) + self.time(t.view(-1, 1) / 1000)[:, :, None, None])
        return self.out(torch.nn.functional.silu(self.mid(h)))


class Decoder(nn.Module):
    def __init__(self):
        super().__init__()
        self.net = nn.Sequential(
            nn.ConvTranspose2d(4, 32, 4, 2, 1), nn.SiLU(),
            nn.ConvTranspose2d(32, 16, 4, 2, 1), nn.SiLU(),
            nn.ConvTranspose2d(16, 3, 4, 2, 1), nn.Tanh(),
        )

    def forward(self, z):
        return self.net(z)


def ddim(model, x, steps):
    betas = torch.linspace(1e-4, 0.02, 1000)
    alphas = torch.cumprod(1 - betas, 0)
    ts = torch.linspace(999, 0, steps).long()
    for i, t in enumerate(ts):
        a = alphas[t]
        a_prev = alphas[ts[i + 1]] if i + 1 < len(ts) else torch.tensor(1.0)
        eps = model(x, t.float().expand(x.shape[0]))
        x0 = (x - (1 - a).sqrt() * eps) / a.sqrt()
        x = a_prev.sqrt() * x0 + (1 - a_prev).sqrt() * eps
    return x


def sample(seed, n, steps, files):
    print("tiny: sampling", n, "images")  # standard output must not reach the answer
    unet, decoder = Denoiser(), Decoder()
    unet.load_state_dict(torch.load(files["unet.pt"], weights_only=True))
    decoder.load_state_dict(torch.load(files["decoder.pt"], weights_only=True))
    stats = json.load(open(files["stats.json"]))
    g = torch.Generator().manual_seed(seed)
    with torch.no_grad():
        z = ddim(unet, torch.randn(n, 4, 8, 8, generator=g), steps)
        img = decoder(z * stats["std"] + stats["mean"])
    return ((img.permute(0, 2, 3, 1) + 1) * 127.5).clamp(0, 255).round().to(torch.uint8)
EOF
cat >"$GEN/broken_sample.py" <<'EOF'
def sample(seed, n, steps, files):
    raise ValueError("this model is broken on purpose")
EOF
cat >"$GEN/hang_sample.py" <<'EOF'
"""Never returns on steps 1, and on steps 3 ignores SIGTERM too; else one
gray pixel for each image."""
import signal


def sample(seed, n, steps, files):
    if steps == 3:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
    while steps in (1, 3):
        pass
    return [[[128]]] * n
EOF
cat >"$GEN/big_sample.py" <<'EOF'
"""An unconditional latent diffusion model of about 93 million parameters
for 6529 AI's timing test: a UNet at 64 by 64 by 4 latents, DDIM, and a
decoder to 512 by 512. Its weights are random."""
import json
import math
import torch
from torch import nn
from torch.nn import functional as F


def norm(c):
    return nn.GroupNorm(8, c)


class Res(nn.Module):
    def __init__(self, cin, cout, temb):
        super().__init__()
        self.n1, self.c1 = norm(cin), nn.Conv2d(cin, cout, 3, padding=1)
        self.t = nn.Linear(temb, cout) if temb else None
        self.n2, self.c2 = norm(cout), nn.Conv2d(cout, cout, 3, padding=1)
        self.skip = nn.Conv2d(cin, cout, 1) if cin != cout else nn.Identity()

    def forward(self, x, t=None):
        h = self.c1(F.silu(self.n1(x)))
        if self.t is not None:
            h = h + self.t(t)[:, :, None, None]
        return self.skip(x) + self.c2(F.silu(self.n2(h)))


class UNet(nn.Module):
    def __init__(self, base=144, mults=(1, 2, 3, 4)):
        super().__init__()
        temb = base * 4
        self.base = base
        self.temb = nn.Sequential(nn.Linear(base, temb), nn.SiLU(), nn.Linear(temb, temb))
        self.inp = nn.Conv2d(4, base, 3, padding=1)
        chans, c = [base], base
        self.down = nn.ModuleList()
        for i, m in enumerate(mults):
            for _ in range(2):
                self.down.append(Res(c, base * m, temb))
                c = base * m
                chans.append(c)
            if i + 1 < len(mults):
                self.down.append(nn.Conv2d(c, c, 3, stride=2, padding=1))
                chans.append(c)
        self.mid = nn.ModuleList([Res(c, c, temb), Res(c, c, temb)])
        self.up = nn.ModuleList()
        for i, m in reversed(list(enumerate(mults))):
            for _ in range(3):
                self.up.append(Res(c + chans.pop(), base * m, temb))
                c = base * m
            if i > 0:
                self.up.append(nn.Upsample(scale_factor=2))
        self.out = nn.Sequential(norm(c), nn.SiLU(), nn.Conv2d(c, 4, 3, padding=1))

    def forward(self, x, t):
        half = self.base // 2
        freqs = torch.exp(-math.log(10000) * torch.arange(half) / half)
        e = t[:, None].float() * freqs[None]
        t = self.temb(torch.cat([e.sin(), e.cos()], 1))
        h, skips = self.inp(x), []
        skips.append(h)
        for layer in self.down:
            h = layer(h, t) if isinstance(layer, Res) else layer(h)
            skips.append(h)
        for layer in self.mid:
            h = layer(h, t)
        for layer in self.up:
            if isinstance(layer, Res):
                h = layer(torch.cat([h, skips.pop()], 1), t)
            else:
                h = layer(h)
        return self.out(h)


class Decoder(nn.Module):
    def __init__(self, chans=(384, 384, 192, 96)):
        super().__init__()
        self.inp = nn.Conv2d(4, chans[0], 3, padding=1)
        self.mid = nn.ModuleList([Res(chans[0], chans[0], 0), Res(chans[0], chans[0], 0)])
        self.ups = nn.ModuleList()
        c = chans[0]
        for i, cout in enumerate(chans):
            self.ups.append(Res(c, cout, 0))
            self.ups.append(Res(cout, cout, 0))
            c = cout
            if i < 3:
                self.ups.append(nn.Upsample(scale_factor=2))
                self.ups.append(nn.Conv2d(c, c, 3, padding=1))
        self.out = nn.Sequential(norm(c), nn.SiLU(), nn.Conv2d(c, 3, 3, padding=1))

    def forward(self, z):
        h = self.inp(z)
        for layer in self.mid:
            h = layer(h)
        for layer in self.ups:
            h = layer(h)
        return torch.tanh(self.out(h))


def sample(seed, n, steps, files):
    unet, decoder = UNet(), Decoder()
    unet.load_state_dict(torch.load(files["unet-ema.pt"], weights_only=True))
    decoder.load_state_dict(torch.load(files["vae-decoder.pt"], weights_only=True))
    stats = json.load(open(files["latent-stats.json"]))
    betas = torch.linspace(1e-4, 0.02, 1000)
    alphas = torch.cumprod(1 - betas, 0)
    ts = torch.linspace(999, 0, steps).long()
    g = torch.Generator().manual_seed(seed)
    with torch.no_grad():
        x = torch.randn(n, 4, 64, 64, generator=g)
        for i, t in enumerate(ts):
            a = alphas[t]
            a_prev = alphas[ts[i + 1]] if i + 1 < len(ts) else torch.tensor(1.0)
            eps = unet(x, t.expand(n))
            x0 = ((x - (1 - a).sqrt() * eps) / a.sqrt()).clamp(-4, 4)
            x = a_prev.sqrt() * x0 + (1 - a_prev).sqrt() * eps
        img = decoder(x * stats["std"] + stats["mean"])
    return ((img.permute(0, 2, 3, 1) + 1) * 127.5).clamp(0, 255).round().to(torch.uint8)
EOF
cat >"$GEN/make.py" <<'EOF'
"""Makes each model's weights with random values, seeded, in OUT/<model>/."""
import json, os, shutil, sys
import torch
sys.path.insert(0, os.path.dirname(__file__))
out, big = sys.argv[1], sys.argv[2] == "1"
torch.manual_seed(6529)

def save(model, dirname, files):
    d = os.path.join(out, dirname)
    os.makedirs(d, exist_ok=True)
    for name, obj in files.items():
        path = os.path.join(d, name)
        if name.endswith(".json"):
            json.dump(obj, open(path, "w"))
        else:
            torch.save(obj, path)
    shutil.copy(os.path.join(os.path.dirname(__file__), model), os.path.join(d, "sample.py"))

import tiny_sample
save("tiny_sample.py", "tiny", {"unet.pt": tiny_sample.Denoiser().state_dict(),
     "decoder.pt": tiny_sample.Decoder().state_dict(), "stats.json": {"mean": 0.0, "std": 1.0}})
os.makedirs(os.path.join(out, "hang"), exist_ok=True)
shutil.copy(os.path.join(os.path.dirname(__file__), "hang_sample.py"), os.path.join(out, "hang", "sample.py"))
os.makedirs(os.path.join(out, "broken"), exist_ok=True)
shutil.copy(os.path.join(os.path.dirname(__file__), "broken_sample.py"), os.path.join(out, "broken", "sample.py"))
if big:
    import big_sample
    unet, dec = big_sample.UNet(), big_sample.Decoder()
    count = lambda m: sum(p.numel() for p in m.parameters())
    print(f"big: UNet {count(unet) / 1e6:.1f}M parameters, decoder {count(dec) / 1e6:.1f}M")
    save("big_sample.py", "big", {"unet-ema.pt": unet.state_dict(), "vae-decoder.pt": dec.state_dict(),
         "latent-stats.json": {"mean": 0.0, "std": 1.0}})
EOF
rm -rf "$IMAGE_CACHE/tmp/gen"
cp -r "$GEN" "$IMAGE_CACHE/tmp/gen"
mount --bind /proc "$IMAGE_CACHE/proc"
chroot "$IMAGE_CACHE" python3 /tmp/gen/make.py /tmp/gen/out "$BIG" >"$WORK/make.log" 2>&1 \n  || bad "making the weights failed: $(tail -3 "$WORK/make.log")"
umount "$IMAGE_CACHE/proc"
mkdir -p "$DATA/models" "$IMAGES"
mv "$IMAGE_CACHE/tmp/gen/out/"* "$DATA/models/"
rm -rf "$IMAGE_CACHE/tmp/gen"
cp -a "$IMAGE_CACHE" "$IMAGES/pytorch"
if [ "$HELPER" = 1 ]; then
  mkdir -p "$STATE/images"
  rm -rf "$STATE/images/pytorch"
  cp -a "$IMAGE_CACHE" "$STATE/images/pytorch"
fi

# --- The catalog: each file by its SHA-256, with no URL. --------------------
python3 - "$DATA/models" "$WORK/catalog.toml" "$BIG" <<'EOF'
import hashlib, os, sys
models, out, big = sys.argv[1], sys.argv[2], sys.argv[3] == "1"
roles = {"sample.py": "code", "stats.json": "extra", "latent-stats.json": "extra"}
lines = []
for model in ["tiny", "broken", "hang"] + (["big"] if big else []):
    lines += ["[[model]]", f'id = "{model}"', 'engine = "pytorch"', 'modality = "image"', 'license = "MIT"', ""]
    for name in sorted(os.listdir(os.path.join(models, model))):
        data = open(os.path.join(models, model, name), "rb").read()
        lines += ["[[model.file]]", f'name = "{name}"', f'role = "{roles.get(name, "weights")}"',
                  f'sha256 = "{hashlib.sha256(data).hexdigest()}"', f"bytes = {len(data)}", ""]
open(out, "w").write("\n".join(lines))
EOF
SERVE='[[serve]]
model = "tiny"
[[serve]]
model = "broken"
[[serve]]
model = "hang"'
[ "$BIG" = 1 ] && SERVE="$SERVE
[[serve]]
model = \"big\""
cat >"$CFG" <<EOF
mode = "local"
data_dir = "$DATA"
catalog = "$WORK/catalog.toml"
port = 8000
[engines]
pytorch_image = "pytorch"
pytorch_timeout_secs = $TIMEOUT
$SERVE
[offers.vm]
enabled = true
backend = "gvisor"
runsc = "$RUNSC"
max_sessions = 4
[offers.vm.session]
cpu_millis = 8000
memory_mb = $SESSION_MB
disk_mb = 4096
pids = 512
EOF

start_helper() {
  [ "$HELPER" = 1 ] || return 0
  mkdir -p "$(dirname "$SOCK")"
  "$BIN" sandbox-helper --config "$CFG" --socket "$SOCK" >>"$WORK/helper.log" 2>&1 &
  for _ in $(seq 1 50); do [ -S "$SOCK" ] && return 0; sleep 0.2; done
  bad "the sandbox helper never listened on $SOCK"
}
api() { # METHOD PATH [BODY]
  curl -sS -X "$1" -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    "http://127.0.0.1:8000$2" ${3:+--data "$3"}
}
start_service() {
  if [ "$HELPER" = 1 ]; then
    AI_6529_SANDBOX_HELPER=$SOCK "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  else
    "$BIN" --config "$CFG" >>"$WORK/service.log" 2>&1 &
  fi
  for _ in $(seq 1 240); do
    TOKEN=$(jq -r .token "$DATA/run/api.json" 2>/dev/null)
    api GET /ai/v1/offers 2>/dev/null | jq -e '.offers[] | select(.offer=="vm") | .state=="running"' >/dev/null 2>&1 \
      && return 0
    sleep 0.5
  done
  bad "the VM offer never ran; see $WORK/service.log"
}
stop_all() {
  pkill -f "$BIN --config $CFG"
  [ "$HELPER" = 1 ] && pkill -f "$BIN sandbox-helper --config $CFG"
  sleep 3
}
generate() { # BODY OUTFILE: prints the HTTP status
  curl -sS -o "$2" -w '%{http_code}' -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
    --max-time 1900 "http://127.0.0.1:8000/v1/images/generations" --data "$1"
}
png_size() { # FILE.json INDEX: "WIDTHxHEIGHT" of the PNG
  jq -r ".data[$2].b64_json" "$1" | base64 -d | python3 -c 'import struct, sys
b = sys.stdin.buffer.read()
print("%dx%d" % struct.unpack(">II", b[16:24]) if b[:8] == b"\x89PNG\r\n\x1a\n" else "not a PNG")'
}

start_helper
start_service
for _ in $(seq 1 120); do
  ready=$(api GET /v1/models | jq -r '[.data[] | select(.state == "ready") | .id] | length')
  [ "${ready:-0}" -ge 3 ] && break
  sleep 1
done
caps=$(api GET /v1/models | jq -c '.data[] | select(.id == "tiny") | .capabilities')
[[ $caps == *unconditional* ]] && ok "tiny lists $caps" || bad "tiny's capabilities: $caps"

R=$WORK/replies
mkdir -p "$R"
t0=$(date +%s%3N)
code=$(generate '{"model":"tiny","seed":7,"steps":10}' "$R/a.json")
first=$(($(date +%s%3N) - t0))
if [ "$code" = 200 ] && [ "$(png_size "$R/a.json" 0)" = 64x64 ]; then
  ok "tiny made a 64x64 PNG in $first ms, its session made first: $(jq -c .x6529 "$R/a.json")"
else
  bad "tiny's first image: HTTP $code $(head -c 600 "$R/a.json")"
fi
t0=$(date +%s%3N)
generate '{"model":"tiny","seed":7,"steps":10}' "$R/b.json" >/dev/null
again=$(($(date +%s%3N) - t0))
[ "$(jq -r '.data[0].b64_json' "$R/a.json")" = "$(jq -r '.data[0].b64_json' "$R/b.json")" ] \
  && ok "seed 7 again gives the same PNG, in $again ms" || bad "seed 7 gave two different PNGs"
generate '{"model":"tiny","seed":8,"steps":10}' "$R/c.json" >/dev/null
[ "$(jq -r '.data[0].b64_json' "$R/a.json")" != "$(jq -r '.data[0].b64_json' "$R/c.json")" ] \
  && ok "seed 8 gives another PNG" || bad "seeds 7 and 8 gave the same PNG"
code=$(generate '{"model":"tiny","seed":9,"steps":5,"n":2,"prompt":"ignored"}' "$R/d.json")
[ "$code" = 200 ] && [ "$(jq '.data | length' "$R/d.json")" = 2 ] && ok "n = 2 gives 2 images" \
  || bad "n = 2: HTTP $code $(head -c 300 "$R/d.json")"
code=$(generate '{"model":"tiny","n":5}' "$R/e.json")
[ "$code" = 400 ] && ok "n = 5 is refused: $(jq -r .error.message "$R/e.json")" || bad "n = 5: HTTP $code"

session=$(jq -r .x6529.session "$R/a.json")
policy=$(api GET "/ai/v1/vm/sessions/$session" | jq -c .policy.allow)
[ "$policy" = "[]" ] && ok "session $session's policy allows no host" || bad "session $session's policy: $policy"
probe='import socket, urllib.request
for what, f in [("example.com by name", lambda: urllib.request.urlopen("http://example.com", timeout=5)),
                ("192.0.2.1 by address", lambda: socket.create_connection(("192.0.2.1", 80), timeout=5)),
                ("the metadata service", lambda: socket.create_connection(("169.254.169.254", 80), timeout=5))]:
    try:
        f(); print("REACHED", what)
    except Exception as e:
        print("refused", what, type(e).__name__)'
out=$(api POST "/ai/v1/vm/sessions/$session/exec" "$(jq -nc --arg c "$probe" '{argv:["python3","-c",$c]}')" | jq -r .stdout)
if grep -q REACHED <<<"$out" || ! grep -q refused <<<"$out"; then bad "the session reached out: $out"; else ok "the session reaches nothing: $(tr '\n' ';' <<<"$out")"; fi

code=$(generate '{"model":"broken","seed":1}' "$R/f.json")
msg=$(jq -r .error.message "$R/f.json")
[ "$code" = 500 ] && [[ $msg == *"broken on purpose"* ]] && ok "a model that raises answers 500: ${msg:0:200}" \
  || bad "broken: HTTP $code $msg"

api POST "/ai/v1/vm/sessions/$session/stop" >/dev/null
code=$(generate '{"model":"tiny","seed":7,"steps":10}' "$R/g.json")
[ "$code" = 200 ] && [ "$(jq -r '.data[0].b64_json' "$R/a.json")" = "$(jq -r '.data[0].b64_json' "$R/g.json")" ] \
  && ok "after its session was ended, tiny made it again and the same PNG" || bad "after the stop: HTTP $code $(head -c 300 "$R/g.json")"

for steps in 1 3; do
  t0=$(date +%s%3N)
  code=$(generate "{\"model\":\"hang\",\"steps\":$steps}" "$R/h$steps.json")
  secs=$((($(date +%s%3N) - t0) / 1000))
  msg=$(jq -r .error.message "$R/h$steps.json")
  what="a run that never returns"
  [ "$steps" = 3 ] && what="a run that ignores SIGTERM"
  if [ "$code" = 504 ] && [[ $msg == *"passed its $TIMEOUT s limit"* ]]; then
    ok "$what answers 504 after $secs s: ${msg:0:120}"
  else
    bad "$what: HTTP $code after $secs s: $(head -c 300 "$R/h$steps.json")"
  fi
  gone=$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:8000/ai/v1/vm/sessions/pt-hang")
  [ "$gone" = 404 ] && ok "its session pt-hang was ended" || bad "pt-hang after the timeout: HTTP $gone"
  if pgrep -af "pt-hang" | grep -v pgrep >/dev/null; then
    bad "a process of pt-hang is left on the host: $(pgrep -af pt-hang | head -3)"
  else
    ok "no process of pt-hang is left on the host"
  fi
  code=$(generate '{"model":"hang","steps":2}' "$R/h$steps-after.json")
  [ "$code" = 200 ] && ok "the next request made the session again" || bad "after the timeout: HTTP $code $(head -c 300 "$R/h$steps-after.json")"
done

if [ "$BIG" = 1 ]; then
  ok "$(grep -h "parameters" "$WORK/make.log")"
  for run in 1 2; do
    t0=$(date +%s%3N)
    code=$(generate '{"model":"big","seed":1,"steps":50}' "$R/big$run.json")
    ms=$(($(date +%s%3N) - t0))
    if [ "$code" = 200 ] && [ "$(png_size "$R/big$run.json" 0)" = 512x512 ]; then
      ok "big made a 512x512 PNG at 50 steps in $ms ms (run $run): $(jq -c .x6529 "$R/big$run.json")"
    else
      bad "big, run $run: HTTP $code $(head -c 600 "$R/big$run.json")"
    fi
  done
  code=$(generate '{"model":"big","seed":2,"steps":50,"n":2}' "$R/big3.json")
  [ "$code" = 200 ] && ok "big made 2 images at 50 steps: $(jq -c .x6529 "$R/big3.json")" || bad "big, n = 2: HTTP $code $(head -c 600 "$R/big3.json")"
fi

stop_all
grep -q "session pt-tiny ended" "$WORK/service.log" && ok "the service ended tiny's session when it stopped" \
  || bad "no line says tiny's session ended; see $WORK/service.log"
echo "$pass passed, $fail failed"
[ "$fail" = 0 ] && rm -rf "$WORK" || echo "kept $WORK"
[ "$fail" = 0 ]
