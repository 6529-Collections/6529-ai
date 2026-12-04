# Your own LoRAs for images

A LoRA is a small file of changes to an image model's weights, trained
to give it a style or a subject, such as watercolor or one person's
drawings. 6529 AI applies one you add to the images you make with an
image model this computer serves. The Image screen picks the LoRA and its
strength, and the `/v1/images/generations` route takes it in an
extension field. Below: adding one and using it, which models take which
LoRAs, and what the service checks.

## Before you start

- The page signed in. The page lists and adds LoRAs only when signed
  in, since they are this computer's own.
  [getting-started.md](getting-started.md), step 1, shows how.
- An image model this computer serves, such as `sdxl-base-1.0` from the
  registry. A model from the network, or one on another company's API,
  takes no LoRA.
- The LoRA as a `.safetensors` file of at most 1 GiB, made for the base
  model you use. The watercolor LoRA tested here, rank 4 on SDXL's U-Net,
  takes 11.9 MB. Its size grows in step with the rank, so the same LoRA
  at rank 256 would take about 760 MB.

## Which models take which LoRAs

A LoRA works only on a model whose weights have the layout it was
trained on: its base family. An SDXL LoRA changes SDXL's U-Net and
nothing in FLUX.2 klein. The picker lists a model's own family's LoRAs.

| Model, as the API names it | Family |
| --- | --- |
| `sdxl-base-1.0` | SDXL |
| `illustrious-xl-v2.0` | SDXL |
| `flux2-klein-4b` | FLUX.2 klein 4B |
| `z-image-turbo`, `z-image` | Z-Image |
| `qwen-image-2512` | Qwen-Image |
| `ernie-image-turbo` | ERNIE-Image |
| `hidream-o1-image`, `hidream-o1-image-dev` | HiDream-O1-Image |
| `longcat-image` | LongCat-Image |
| `ming-image-0.1-design` | Ming-Image |
| `moss-image-sft` | MOSS-Image |
| `ovis-image` | Ovis-Image |

`sdxl-base-1.0` is Stability AI's SDXL base itself. `illustrious-xl-v2.0`
is a fine-tune of SDXL: its checkpoint holds SDXL base's 2,515 tensors,
with the same names and shapes, SDXL's second text encoder among them.
Its model card doesn't name the base. Each other model is an
architecture of its own, as its repository names it, so its family is
its own. A model this table doesn't name, such as one from a catalog of
your own, has no known family. The picker then lists every LoRA, and
says that one made for another family can spoil the image.

A file can also be for Stable Diffusion 1.x, 2.x or 3, or FLUX.1. No
registry model takes those today.

## Add a LoRA

1. Open **Image**. Under the form, the card **Your LoRAs** lists the
   LoRAs kept here.
2. Under **Add a LoRA**, pick the file. **Name** fills in with the
   file's name; change it to the name the picker shows.
3. Leave **Family** at **Read it from the file**, or pick one.
4. Click **Add the LoRA**. The page sends the file to the service, which
   checks it and keeps it. The strip at the top then shows one of these:
   - "Watercolor is added, for SDXL, as its file says."
   - "My LoRA is added. Its file doesn't say which family it is for; set
     it with Change."

The service reads the family from the file's tensors first. The width of
the U-Net's cross-attention is 768 in Stable Diffusion 1.x, 1024 in 2.x
and 2048 in SDXL. Then it reads the trainer's metadata,
`modelspec.architecture` or `ss_base_model_version`. Metadata can be
wrong: a public SDXL LoRA says `sd_1.5` there, and the tensors place it
in SDXL.

## Make an image with it

1. In **Image**, pick the model. The **LoRA** picker lists the LoRAs of
   its family, and those whose family is unknown.
2. Pick the LoRA. **Strength** shows under it, from 0 to 2: 1 applies it
   as trained, 0 not at all.
3. Describe the image and click **Make the image**. Its caption names the
   LoRA and the strength, as in "(1024 x 1024, sdxl-base-1.0, Watercolor
   at 0.80, 17 s)".

A LoRA's own page names any trigger words its trainer gave it, for the
prompt.

## Rename, change or delete one

In **Your LoRAs**, **Change** renames a LoRA and sets its family, or
**Not sure** for none. **Delete** asks first, then deletes the file. A
file that an engine still holds open on Windows goes when the service
next starts; the list drops it at once.

## From the API

The routes are under `/ai/`, so they take the owner token or the page's
session, on the local address only. `run/api.json` in the data folder
holds the API's address and the owner token; set `DATA` to the data
folder. `--data-binary` sends the file as it is:

```bash
API=$(jq -r .url "$DATA/run/api.json")
TOKEN=$(jq -r .token "$DATA/run/api.json")
FILE=watercolor_v1_sdxl.safetensors
curl -sS -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/octet-stream' \
  --data-binary "@$FILE" "$API/ai/v1/loras?name=Watercolor"
```

It answers HTTP 201 with the LoRA. Its `id` is the file's SHA-256:

```json
{"id":"d375ae7e68e1377305c168b0550a0fda33925421f570f87870fb19278786e9ac","name":"Watercolor","family":"sdxl","familyName":"SDXL","familyFromFile":true,"bytes":11860808,"addedAt":1795601849}
```

`family` in the address sets the family: one of the IDs that `GET
/ai/v1/loras` lists under `families`, or `unknown`. Left out, the
service reads it from the file. `POST /ai/v1/loras/{id}` with `{"name",
"family"}` changes one, and `DELETE /ai/v1/loras/{id}` deletes it.

An image request names its LoRAs in `x6529.lora`, beside OpenAI's
fields. The model name stays the one `/v1/models` lists:

```bash
ID=d375ae7e68e1377305c168b0550a0fda33925421f570f87870fb19278786e9ac
curl -sS -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' "$API/v1/images/generations" \
  -d '{"model": "sdxl-base-1.0", "prompt": "a lighthouse on a cliff above the sea at dawn, a sailing boat, seagulls", "size": "1024x1024",
       "x6529": {"lora": [{"id": "'"$ID"'", "strength": 0.8}]}}' | jq -r '.data[0].b64_json' | base64 -d >lighthouse.png
```

A request takes up to 4 LoRAs, each with a strength from -2 to 2; it is
1 when left out. A negative strength pushes the image away from what the
LoRA learned. The OpenAI SDKs send the field through `extra_body`. An
app key on the local address can name a LoRA for any model it can use.

The service refuses these, and sends the engine nothing:

| HTTP | `code` | When |
| --- | --- | --- |
| 404 | `lora_not_found` | No LoRA with that ID here |
| 400 | `lora_mismatch` | The LoRA's family and the model's are both known, and differ |
| 400 | `lora_not_local` | The model is served on the network or by another company, or the request came to the gateway |
| 400 | `invalid_request` | A strength out of range, more than 4 LoRAs, one named twice, or a prompt whose `<sd_cpp_extra_args>` block names LoRAs |

## What the service checks, and what it doesn't

**A LoRA is data, and only safetensors passes.** A safetensors file is
an 8-byte length, a JSON header that lists each tensor's type, shape and
place, then the tensors' bytes. stable-diffusion.cpp reads those numbers
and runs nothing from the file. A `.ckpt`, `.pt` or `.bin` file is a
Python pickle, which can run code as Python loads it. The page refuses
such a file before it sends it, and the service refuses any file whose
first 8 bytes don't give a header length from 2 bytes to 16 MiB. The
header must be JSON with no key given twice, and each tensor's bytes
must match its type and shape. The tensors must fill the rest of the
file end to end, and at least one of them must be a LoRA's, such as
`lora_down` or `lora_A`. The service checks the header as the first
bytes arrive, keeps the file by its SHA-256, as
`loras/<SHA-256>.safetensors` in the data folder, and deletes what an
upload left half done. The check doesn't look inside the numbers: a
valid file of nonsense weights passes and makes nonsense images.
stable-diffusion.cpp's reader of those numbers is C++ that the 6529 AI
project didn't write, and a flaw in it is a flaw in the engine.

**Only the owner adds them.** The upload, list, change and delete
routes answer the owner token or the page's session, on 127.0.0.1 and
`[::1]` only. An app key gets HTTP 403, and a gateway has no such
routes.

**LoRAs stay on this computer.** The network never gets them: a request
for a model served on the network that names a LoRA is refused before
it leaves. A computer that serves others applies none: its gateway
refuses `x6529.lora`, and a request from the network carries no
`x6529`. stable-diffusion.cpp's OpenAI route also takes a LoRA's path
from an `<sd_cpp_extra_args>` block in the prompt, and opens any file it
names. So the service refuses a prompt whose block has a `lora` list,
from this computer, from the gateway and from the network alike. It
then sends the engine the JSON it checked, written anew. An app key on
this computer's own address can apply your LoRAs, as it can use the
model; no other caller can.

**They count against the disk reserve.** An upload whose size would
leave less free space than `disk_reserve_gb`, 20 GB unless the config
says otherwise, is refused with HTTP 507 before a byte is written. A
LoRA over 1 GiB is refused with HTTP 413 from its `Content-Length`.

## How sd-server applies a LoRA

The service passes each LoRA to sd-server the way its OpenAI route takes
one: an `<sd_cpp_extra_args>` block at the end of the prompt, whose
`lora` list gives each file's path and strength. Any settings block the
prompt already had stays in it. sd-server ignores `<lora:name:weight>`
tags in a prompt.

sd-server applies the list to that request alone. For a model of 16-bit
weights on a GPU of its own, such as SDXL on an L4, it merges each LoRA
into the weights before it samples. That took 0.04 to 0.05 seconds for
the watercolor LoRA. The next request without it gets the model's own
weights back: its image matched the one made before the LoRA, pixel for
pixel. On a Mac, Metal can't run that merge on the model's weights, so
the service starts sd-server with `--lora-apply-mode at_runtime`, and
the LoRA is applied as each step computes. sd-server does the same for
quantized weights anywhere. A `--lora-apply-mode` flag in the config's
`args` for the model wins.

## How it was tested

The unit and integration tests are in [TESTING.md](../TESTING.md).
The LoRA test ran on AWS on 25 November 2026, on a g6.4xlarge: one
NVIDIA L4 of 24 GB, 16 vCPUs, Ubuntu 24.04. sd-server was built with
CUDA from the pinned source, and 6529 AI from this repository. The
service served `sdxl-base-1.0` from a catalog entry with the registry's
file and its SHA-256. Two Apache-2.0 SDXL LoRAs came from Hugging Face
by the pins in [pins/test-inputs.tsv](../../pins/test-inputs.tsv): a
watercolor style and an embroidery style, 11.9 MB each.

- Both were added through the API and read as SDXL from their tensors.
  The watercolor file's metadata says `sd_1.5`.
- A PyTorch checkpoint's zip header, a header that isn't JSON and the
  watercolor file cut at 5 MB were refused with `not_safetensors`, and
  nothing of them was kept.
- Each image was 1024 by 1024, with the same prompt and sd-server's
  default seed, 42, and took 16.5 to 20.1 seconds, with or without
  LoRAs. Without a LoRA, the same image came twice, before and after
  the LoRA requests. With the watercolor LoRA at strength 1 the image
  turned into a watercolor on white paper. Its pixels differed from the
  plain image's by 83 of 255 on average, and 46% of them were near
  white, against none in the plain one. At 0.5 the difference was 40. The
  embroidery LoRA gave a stitched texture, a difference of 44, and both
  at 0.7 together a difference of 37.
- A strength of 3, and a prompt whose block named `/etc/hostname` as a
  LoRA, were refused before the engine. After a delete, the deleted
  LoRA's file was gone, and a request for it got `lora_not_found`.

The same test ran on an EC2 Mac with an M1 and 16 GB of memory, macOS
15.8, with sd-server built with Metal. Without a LoRA, the 1024 by 1024
image took 322 seconds. With the watercolor LoRA, sd-server's default
merge stopped the engine: "pre-allocated tensor ... in a buffer (MTL0)
that cannot run the operation (ADD)". The request got HTTP 503, and the
service started the engine again. With `--lora-apply-mode at_runtime`,
as the service now starts sd-server on a Mac, the watercolor LoRA at
0.8 turned the same prompt and seed into a watercolor in 341 seconds,
0.45 of them to apply it. That run used the commands under "From the
API" as they are written.

Not tested: Windows, a GPU of AMD or Intel, any family but SDXL, a LoRA
over 12 MB, LyCORIS formats, and the page in a browser. The page's
picker, slider and words are tested in Node.js, without a browser.
