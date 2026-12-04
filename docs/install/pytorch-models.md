# Your own PyTorch image model

6529 AI serves an image model that runs on its own Python code with
PyTorch, such as one you trained. The model's code runs in a session of
the VM offer whose internet policy allows no host, and the service sends
that session each request. The model makes images from a seed and a step
count, and you list it in a catalog of your own. It runs on Linux, in
gVisor.

## Before you start

- Linux with the VM offer on, in gVisor, as
  [linux.md](linux.md#run-sessions) sets it up.
- The model's files on this computer: its weights, anything else its
  code reads, and the Python file that makes images, which you write
  after the image.
- Memory for its session. The session takes the cores and memory the VM
  offer allows one session: `memory_mb` in `[offers.vm.session]`, 2,048
  MiB unless set. The fit check counts that memory against this
  computer's. A test model of 94.5 million parameters, with a decoder to
  512 by 512, made one image in 2,048 MiB and was killed making two at
  once. At 4,096 MiB it made two.

## Make the image the session boots

The session boots the image named `pytorch` in the VM offer's images
folder. Debian 13 builds PyTorch for the CPU in its own archive, so
mmdebstrap makes the image from Debian's signed packages:

```bash
sudo apt update
sudo apt install mmdebstrap debian-archive-keyring
sudo mmdebstrap --variant=minbase --include=python3,python3-torch,python3-numpy trixie /var/lib/6529-ai-sandbox/images/pytorch
sudo mkdir -p /var/lib/6529-ai-sandbox/images/pytorch/workspace
echo 'agent:x:1000:1000:agent:/workspace:/bin/sh' | sudo tee -a /var/lib/6529-ai-sandbox/images/pytorch/etc/passwd
echo 'agent:x:1000:' | sudo tee -a /var/lib/6529-ai-sandbox/images/pytorch/etc/group
```

On a fresh Ubuntu 24.04 on AWS, mmdebstrap made it in 41 seconds, and it
takes 1.2 GB. `/var/lib/6529-ai-sandbox/images` is the images folder of
the Linux packages' sandbox helper. A service that runs its
sessions itself keeps its images in `host/images` in its data folder, or
in the folder `images_dir` names in `[offers.vm]`. To boot an image of
another name, set `pytorch_image` in `[engines]`.

## Write the file that makes images

The model's code is one Python file with a function `sample`:

```python
def sample(seed, n, steps, files):
    ...
```

- `seed` is a whole number, `n` the number of images, from 1 to 4, and
  `steps` the step count, from 1 to 1000.
- `files` maps each of the model's file names to its path in the
  session.
- It returns `n` images, as a list or as one array whose first axis is
  the images. Each image is PNG bytes, or pixels with values from 0 to
  255: height by width by 3 for RGB, or height by width for gray. Pixels
  can be nested lists, a NumPy array or a PyTorch tensor.

Before the call, the service's runner seeds Python's, NumPy's and
PyTorch's random numbers with `seed`, and sets PyTorch's threads to the
session's cores. What the code prints goes to the end of the error a
failed request gets, and stays out of the images.

This file samples a latent diffusion model with DDIM. Its classes come
from `my_model.py`, a file kept beside it, which Python finds there:

```python
import json
import torch
from my_model import UNet, Decoder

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
```

The schedule, the latents' shape and the decoder's scaling are the test
model's. Take yours from your own sampling script.

Save the weights sampling reads, such as the EMA weights' state dict,
with `torch.save`. A checkpoint saved during training also holds the
optimizer's state, which sampling never reads. `torch.load` with
`weights_only=True` loads tensors and refuses other objects. Without it,
loading a pickled `.pt` file can run code, and that code runs in the
model's session with the model's own.

## List it in a catalog

Put the files in the model's folder, `models/<id>` in the data folder:
`/var/lib/6529-ai/models/my-model` for the Linux packages. Then list
each file in a catalog with its SHA-256 and size, which `sha256sum` and
`stat -c %s` print. A file with no `url` must be in that folder already:
the service checks its SHA-256 and never downloads it.

```toml
[[model]]
id = "my-model"
engine = "pytorch"
modality = "image"
license = "LicenseRef-Mine"

[[model.file]]
name = "sample.py"
role = "code"
sha256 = "..."
bytes = 1834

[[model.file]]
name = "my_model.py"
role = "extra"
sha256 = "..."
bytes = 9120

[[model.file]]
name = "unet-ema.pt"
role = "weights"
sha256 = "..."
bytes = 372000000
```

The file that defines `sample` takes the role `code`, and the model has
exactly one. Other Python files it imports take `extra`, and weights
take `weights` or `extra`. Name the catalog in the config, and serve the
model:

```toml
catalog = "catalog.toml"

[[serve]]
model = "my-model"
```

At its next start the service checks the files and lists the model in
`/v1/models`, with the capability `unconditional`. It makes the model's
session at the first request.

## Make images

On the page, open **Image** and pick the model. **Seed** and **Steps**
take the place of the description and the size. An empty seed draws a
random one, and the caption names the seed, so you can make the same
image again.

Through the API, a request takes an app key or the owner token.
`run/api.json` in the data folder holds the API's address and the owner
token; set `DATA` to the data folder:

```bash
API=$(jq -r .url "$DATA/run/api.json")
TOKEN=$(jq -r .token "$DATA/run/api.json")
curl -sS "$API/v1/images/generations" -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' -d '{"model": "my-model", "seed": 7, "steps": 50, "n": 1}'
```

The reply is OpenAI's, `data[].b64_json`, with `x6529` naming the seed,
the steps, the seconds the request took, the session, the image and its
PyTorch version. Left out, `seed` is drawn at random, `steps` is 50 and
`n` is 1. A request can carry `prompt` and `size`, which the model
ignores. HTTP 400 answers `n` over 4, `steps` over 1000, a LoRA, and a
`response_format` other than `b64_json`.

## What the model's code can reach

The code runs as user 1000 in the session. It reads the model's files,
writes in `/workspace`, and uses the session's cores and memory. Beside
its image, the session holds a copy of the model's files and the runner,
and no other file of this computer's. Its internet policy allows no host,
and its one route out is the recording proxy, which refuses each
connection. On AWS a name, a documentation address and the cloud's
metadata service were each refused from inside a session.

A run that passes the session's memory is killed, and the request gets
HTTP 500 that says so. A run past `pytorch_timeout_secs` in `[engines]`,
600 seconds unless set, gets SIGTERM from inside the session, and
SIGKILL 5 seconds later if it still runs. The service then ends the
session, so nothing the run started keeps running, and the request gets
HTTP 504 with `timeout`. The next request makes the session
again. The session also ends when the model stops being served or the
service stops.

Session IDs that start with `pt-` belong to these sessions. An app key
or another computer can't start one, and before each request the service
checks that the session it runs in is the one it made.

Within those bounds the code can make wrong or harmful images, use every
core and all the memory of its session, and fill its workspace up to the
session's disk limit. gVisor stands between the session and this
computer, with the limits
[ARCHITECTURE.md](../ARCHITECTURE.md#a-malicious-agent-inside-a-session)
lists for any session.

## How requests run

One request runs at a time, and the others wait their turn. Each request
starts Python in the session, loads the model's code and files, and
makes its images, so loading the model is part of every request.

## What was tested

On 29 November 2026, `deploy/aws/pytorch-test.sh` ran on an AWS
c7i.8xlarge, with sessions of 8 cores, with the sandbox helper and
without it. The test model of 94.5 million parameters, with random
weights, made one 512 by 512 image at 50 steps in 13 to 14 seconds. Its
first request, which makes its session, took 33 to 36 seconds.
[TESTING.md](../TESTING.md#pytorch-models) gives each run. A Mac,
Windows, Firecracker, a GPU, and a model served to others on the network
are untested.
