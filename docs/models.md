# Models

The configs under [deploy/aws/](../deploy/aws/) serve the models in the
tables here, each with what it does, its engine, its license and its
size. Every value comes from the two catalogs,
[demo-catalog.toml](../deploy/aws/demo-catalog.toml) and
[cpu-catalog.toml](../deploy/aws/cpu-catalog.toml), or from the pinned
files. Those are the interim registry's metadata under
[pins/registry/](../pins/registry/) and the tables under
[pins/](../pins/). A machine serves only the models its
config lists under `[[serve]]`, and any catalog can list others.

Every catalog model these configs serve is under the MIT or Apache-2.0
license, as its catalog entry's `license` says. Sizes are the sum of a
model's files, in GB of 10^9 bytes. Model weights never go into this
repository.

## The GPU configs

| Model ID | Does | Engine | License | Size | Served by |
| --- | --- | --- | --- | --- | --- |
| `deepseek-v4.1-flash` | Chat | llama.cpp | MIT | 500.7 GB | `6529-ai.toml`, `h100x8-test.toml` |
| `mimo-v2.6-flash` | Chat | llama.cpp | MIT | 167.4 GB | `6529-ai.toml`, `a100-test.toml` |
| `qwen3-coder-next` | Chat, for code | llama.cpp | Apache-2.0 | 48.4 GB | All four GPU configs |
| `qwen3.8-27b` | Chat, and questions about images | llama.cpp | Apache-2.0 | 29.5 GB | All four GPU configs |
| `z-image-turbo` | Images, 1024 by 1024 | stable-diffusion.cpp | Apache-2.0 | 20.7 GB | All four GPU configs |
| `whisper-large-v3-turbo` | Speech to text | whisper.cpp | MIT | 0.6 GB | All four GPU configs |

The four GPU configs are `6529-ai.toml` for 8 H200 GPUs, `a100-test.toml`
for 8 A100 GPUs, `h100-test.toml` for one H100 and `h100x8-test.toml` for
8 H100 GPUs. [deploy/aws/README.md](../deploy/aws/README.md) gives each
one's instance type and how the models share the GPUs. Each model's files
come from one Hugging Face repository, at the revision its URLs name:

| Model ID | Hugging Face repository | Files |
| --- | --- | --- |
| `deepseek-v4.1-flash` | `unsloth/DeepSeek-V4.1-Flash-1017-GGUF` | 9 GGUF shards, `UD-Q4_K_XL`, a 4-bit quantization |
| `mimo-v2.6-flash` | `ggml-org/MiMo-V2.6-Flash-RL-GGUF` | 2 GGUF shards, MXFP4 |
| `qwen3-coder-next` | `Qwen/Qwen3-Coder-Next-GGUF` | 4 GGUF shards, `Q4_K_M` |
| `qwen3.8-27b` | `ggml-org/Qwen3.8-27B-GGUF` | `Q8_0`, 28.6 GB, and the vision projector in BF16, 0.9 GB |
| `z-image-turbo` | `Comfy-Org/z_image_turbo` | The diffusion model in BF16, 12.3 GB; the Qwen3 4B text encoder, 8.0 GB; the VAE, 0.3 GB |
| `whisper-large-v3-turbo` | `ggerganov/whisper.cpp` | `ggml-large-v3-turbo-q5_0.bin` |

The service refuses to start `deepseek-v4.1-flash`, though both configs
list it. The eighth of its nine shards fails the GGUF layout check that
runs before llama.cpp starts. Its tensor `per_layer_token_embd.weight`
has ggml type 43, and the file holds 6,144,182,800 bytes more than
llama.cpp b12110's size for that type gives the tensor. The registry
entry `deepseek-v4.1-flash-q6k-engram` is the same model with that
shard replaced, and `registry-deepseek-h100x8.toml` serves it.

[demo-models.tsv](../deploy/aws/demo-models.tsv) pins the same files as
`demo-catalog.toml`: each file's URL, SHA-256 and size. A unit test in
`ai-models` fails when the two differ.

## The CPU config

`cpu-test.toml` serves four small models from `cpu-catalog.toml`:

| Model ID | Does | Engine | License | Size | Files |
| --- | --- | --- | --- | --- | --- |
| `qwen3-4b` | Chat | llama.cpp | Apache-2.0 | 2.5 GB | `Qwen3-4B-Q4_K_M.gguf` from `Qwen/Qwen3-4B-GGUF` |
| `z-image-turbo-q4` | Images, 512 by 512 | stable-diffusion.cpp | Apache-2.0 | 6.5 GB | The diffusion model in `Q4_0` from `leejet/Z-Image-Turbo-GGUF`, Qwen3 4B Instruct in `Q4_K_M` from `unsloth/Qwen3-4B-Instruct-2507-GGUF` as its text encoder, and the same VAE as `z-image-turbo` |
| `whisper-large-v3-turbo` | Speech to text | whisper.cpp | MIT | 0.6 GB | The same file as in the GPU configs |
| `qwen3-4b-embeddings` | Embeddings | llama.cpp | Apache-2.0 | 2.5 GB | The same file as `qwen3-4b` |

The catalogs give `qwen3-4b`, `qwen3-coder-next` and `qwen3.8-27b` the
capability `tools`, which the chat page shows as "uses tools"
(install/tools.md).

`qwen3-4b-embeddings` is the chat model's file served for
`/v1/embeddings`, with `--pooling mean`: vectors that test the route,
not those of a model trained for embeddings. It takes a second copy of
the file, in its own folder. `cpu-catalog.toml` pins each of its files by
URL, SHA-256 and size. Two
of them, the `z-image-turbo-q4` files that the GPU catalog lacks, appear
in no table under `pins/` and not in `demo-models.tsv`.

## The registry configs

These configs have no catalog: each serves models from the interim
registry on IPFS by name, below under "Copies on 6529's IPFS origin".
`registry-cpu.toml` names none itself, and serves the models
`REGISTRY_SERVE` names at launch.

| Config | Model | Does | Engine | License | Size |
| --- | --- | --- | --- | --- | --- |
| `registry-h100x8.toml` | `glm-5.3-flash` | Chat, and questions about images | llama.cpp | MIT | 182.0 GB |
| `registry-deepseek-h100x8.toml` | `deepseek-v4.1-flash-q6k-engram` | Chat | llama.cpp | MIT | 459.2 GB |
| `registry-a100x8.toml` | `gpt-oss-120b` | Chat | llama.cpp | Apache-2.0 | 63.4 GB |
| `registry-one-gpu.toml` | `qwen3-vl-8b` | Chat, and questions about images | llama.cpp | Apache-2.0 | 9.9 GB |
| `registry-one-gpu.toml` | `z-image-turbo` | Images, 1024 by 1024 | stable-diffusion.cpp | Apache-2.0 | 20.7 GB |
| `registry-one-gpu.toml` | `whisper-large-v3-turbo` | Speech to text | whisper.cpp | MIT | 0.6 GB |
| `firecracker-test.toml`, `mac-test.toml` | `qwen3-4b-gguf` | Chat | llama.cpp | Apache-2.0 | 2.5 GB |
| `registry-vllm-one-gpu.toml` | `foundation-sec-8b-reasoning-safetensors` | Chat, with its reasoning | vLLM | Apache-2.0 and the Llama 3.1 Community License | 16.1 GB |
| `registry-vllm-4gpu.toml` | `qwen3.8-27b-uncensored-cyber-safetensors` | Chat, with its reasoning, tool calls and questions about images | vLLM | Apache-2.0 | 55.6 GB |

The registry's `z-image-turbo` and `whisper-large-v3-turbo` hold the same
files as the GPU catalog's entries of those names, and `qwen3-4b-gguf`
the same file as `cpu-catalog.toml`'s `qwen3-4b`. On the network a
registry model's ID is its manifest's SHA-256, so it is a model of its
own, apart from the catalog's.

## Text to speech

The registry's `chatterbox-turbo` reads text aloud, and the chat page uses
it to read a reply. No config under `deploy/aws/` names it; serve it by
name, with **Fetch and serve** on the Provider screen or
`6529-ai-cli registry serve chatterbox-turbo`, beside a chat model.

| Model | Does | Engine | License | Size |
| --- | --- | --- | --- | --- |
| `chatterbox-turbo` | Text to speech, in English, in one voice | llama.cpp | MIT | 1.0 GB |

It is Resemble AI's Chatterbox Turbo as ggml-org converted it to GGUF.
The model takes 482 MB in `Q8_0`. Its speech file takes 555 MB in `F16`,
and holds the voice encoder, the code predictor and the vocoder. llama.cpp
b12110 answers for it at `/tts`, and the service at `/v1/audio/speech`
([specification.md](specification.md), 2.2). Its one voice is called
`default`, and it speaks at 24,000 samples a second.

It ran on a c7i.4xlarge, 16 vCPUs and no GPU, on 5 December 2026. It
spoke a sentence of 67 characters as 5.0 seconds of audio in 3.6
seconds, and 250 characters as 14.3 seconds in 8.9 seconds. Served with
`-c 4096 -np 1`, as the service serves it, it held 2,599 MiB resident
once it had spoken. Whisper large-v3-turbo wrote both back word for word.
Through the service on Windows Server 2022, on the same instance type,
it spoke 357 characters in two pieces as 21.0 seconds of audio in 21.2
seconds, at most 2,212 MiB resident. Whisper wrote them back word for
word too. On 5 December 2026 it ran on an EC2 Mac, an M1 with 16 GB
and macOS 15.8.3, with the engine built for Metal. There 67 characters
made 4.0 seconds of audio, and the same 357 characters as on Windows
made 23.0 seconds in 18.7 seconds, at most 2,092 MiB resident. Whisper
on the Mac wrote both back word for word.

Three more speech models in the registry run on llama.cpp's speech code,
and the service refuses two of them, with the reason, as it refuses a
model it can't start:

- `chatterbox`, the multilingual model: llama.cpp b12110's server
  answers each request for it with "failed to process TTS prompt", on
  the same c7i.4xlarge.
- `qwen3-tts-1.7b-base`: it has no voice of its own. Without a recording
  of a speaker, which the speech route doesn't take, it speaks in a voice
  it picks at random for each request. Its words were right: Whisper
  wrote both sentences back word for word, in about the time they take
  to say, at 11 GB resident with llama-server's own context.

The registry's other speech models run on PyTorch, which the service
doesn't serve from the registry: `ming-3.0-tts-0.5b`, `moss-tts-v1.5`,
`moss-tts-local-v1.5`, `qwen3-tts-1.7b-customvoice`,
`qwen3-tts-1.7b-voicedesign`, `vibevoice-1.5b` and
`vibevoice-realtime-0.5b`.

## A vLLM model beside a llama.cpp model

On Linux the service gives llama-server a context of 16,384 tokens, or
4,096 where the GPUs the model runs on have 12 GiB or less in all,
unless the model's `[[serve]]` entry sets `context`. llama-server then
takes about what the fit check counts. On an NVIDIA L4 of 24 GB, with
the CUDA `.deb` of `0.1.0-rc.9`, `qwen3-0.6b` held 2,660 MiB; with
`0.1.0-rc.8`, which gave no context, it took its own 40,960 tokens and
held 5,372 MiB.

The check counts a vLLM model at its share of each GPU, 0.90 unless its
`--gpu-memory-utilization` says, and a model that doesn't fit isn't
started. On that L4 it held back `qwen3-0.6b` beside
`foundation-sec-8b-reasoning-safetensors` at a context of 8,192 tokens,
which holds 19.7 GB, and the log said so:

```text
qwen3-0.6b: not started: with their working memory it and foundation-sec-8b-reasoning-safetensors need about 24.7 GB together, and this computer has about 24.2 GB for models; Start anyway in the page, or 6529-ai-cli registry serve qwen3-0.6b --anyway, starts it
```

With `0.1.0-rc.8` the same pair started, and the vLLM model found 0.18
GiB for its KV cache, where it needed 1.0 GiB, and failed again and
again. Two ways let both run:

- give the llama.cpp model a smaller context in a `[[serve]]` entry of
  its own. With `context = 4096`, `qwen3-0.6b` held 1,304 MiB, and the
  vLLM model started beside it with a KV cache of 3.56 GiB, 29,184
  tokens;
- serve the vLLM model on a GPU of its own, with `gpus` in its
  `[[serve]]` entry.

A smaller `--gpu-memory-utilization` helps only while the share still
holds the weights, 2 GiB of buffers and one request's whole context.
Below that the check counts what the model would need, and refuses it.

## vLLM and llama.cpp on one GPU

On 29 November 2026 `registry-vllm-one-gpu.toml` ran on a g6e.4xlarge,
one NVIDIA L40S of 46,068 MiB with driver 620.70.
[vllm-test.sh](../deploy/aws/vllm-test.sh) served
Foundation-Sec-8B-Reasoning three ways, one at a time, and measured each
through the service's own `/v1/chat/completions`:

- llama.cpp b12110 with `foundation-sec-8b-reasoning-q8_0`, 8-bit
  weights of 8.5 GB, 32 slots of 4,096 tokens: 24,603 MiB in use.
- vLLM 0.34.0 with `foundation-sec-8b-reasoning-safetensors`, 16-bit
  weights of 16.1 GB, up to 64 requests at once: 40,649 MiB.
- The same with `--quantization fp8`, which vLLM makes 8-bit weights of
  as it loads them: 40,403 MiB.

[bench-chat.py](../deploy/aws/bench-chat.py) sent each level four
times as many requests as it runs at once, each with a prompt of its
own of about 830 tokens, for 256 tokens at temperature 0, all streamed.
Every prompt starts with the system prompt the model's chat template
adds, about 320 tokens, which a prefix cache can reuse; the rest differs
from the first token on. "First token" is the time to the first text,
reasoning included.

| Engine | At once | First token, median | First token, 90% within | Tokens a second, each request | Tokens a second, in all |
| --- | --- | --- | --- | --- | --- |
| llama.cpp, 8-bit | 1 | 0.14 s | 0.15 s | 79.7 | 75.6 |
| llama.cpp, 8-bit | 8 | 0.21 s | 0.76 s | 44.9 | 278.3 |
| llama.cpp, 8-bit | 32 | 0.38 s | 2.72 s | 18.7 | 456.6 |
| vLLM, 16-bit | 1 | 0.05 s | 0.05 s | 46.3 | 46.1 |
| vLLM, 16-bit | 8 | 0.21 s | 0.31 s | 42.6 | 330.5 |
| vLLM, 16-bit | 32 | 0.46 s | 0.82 s | 33.1 | 998.7 |
| vLLM, 8-bit | 1 | 0.04 s | 0.04 s | 69.6 | 69.2 |
| vLLM, 8-bit | 8 | 0.15 s | 0.21 s | 64.7 | 500.1 |
| vLLM, 8-bit | 32 | 0.35 s | 0.61 s | 47.7 | 1,432.1 |

With one request at a time llama.cpp writes fastest: its 8-bit weights
are half the bytes of vLLM's 16-bit ones. From 8 at once vLLM serves
more in all. At 32 it serves 2.2 times as many tokens a second as
llama.cpp with 16-bit weights and 3.1 times with 8-bit ones. 90% of its
first tokens come within 0.82 s and 0.61 s, against llama.cpp's 2.72 s. vLLM wrote
all 256 tokens of every request. llama.cpp ended some at the end of
their text, and wrote 77% to 83% of the tokens asked for; its rates
count the tokens it wrote. Each level ran once.

## vLLM and llama.cpp on four GPUs

The same day `registry-vllm-4gpu.toml` ran on a g5.12xlarge, four
NVIDIA A10G GPUs of 23,028 MiB, with Qwen3.8-27B-Uncensored-Cyber, a
model with 16 layers of full attention and 48 of linear attention:

- llama.cpp b12110 with `qwen3.8-27b-uncensored-cyber-q8_0`, 8-bit
  weights of 28.6 GB and a vision projector, its layers spread over the
  four GPUs, 32 slots of 4,096 tokens: 42,672 MiB in use.
- vLLM 0.34.0 with `qwen3.8-27b-uncensored-cyber-safetensors`, 16-bit
  weights of 55.6 GB split over the four GPUs with tensor parallel, up to
  64 requests at once: 78,212 MiB.

bench-chat.py ran as on one GPU.

| Engine | At once | First token, median | First token, 90% within | Tokens a second, each request | Tokens a second, in all |
| --- | --- | --- | --- | --- | --- |
| llama.cpp, 8-bit | 1 | 1.12 s | 1.15 s | 17.0 | 15.9 |
| llama.cpp, 8-bit | 8 | 11.18 s | 106.6 s | 11.7 | 28.0 |
| llama.cpp, 8-bit | 32 | 13.05 s | 225.5 s | 4.2 | 65.8 |
| vLLM, 16-bit | 1 | 0.43 s | 0.43 s | 29.7 | 28.4 |
| vLLM, 16-bit | 8 | 2.03 s | 2.81 s | 22.5 | 153.1 |
| vLLM, 16-bit | 32 | 3.76 s | 7.65 s | 10.3 | 286.7 |

Here vLLM is faster at every level. Its tensor parallel puts all four
GPUs to work on each token, where llama.cpp's layers take turns. At 32
at once vLLM serves 4.4 times as many tokens a second. llama.cpp kept
requests waiting for their turn: one of its 128 got the service's HTTP
503, "did not answer", and counted as failed. Each level ran once.

## Flags that belong to a model

A catalog entry's `args` go on the engine's command line for that model,
on every machine. Both Z-Image Turbo entries pass `--steps 9 --cfg-scale
1.0`, the settings the model is distilled for, and set the image's size
with `-W` and `-H`. The configs add flags that belong to the machine:
`gpus`, `context`, `parallel`, and for `qwen3-coder-next` in
`h100-test.toml` and `h100x8-test.toml`, `--n-cpu-moe 999`, which keeps
its expert weights in system memory.

A registry manifest's `args` can pass only the flags the
specification's section 3.2 lists for its engine, such as `--steps` for
stable-diffusion.cpp or `--reasoning-parser` for vLLM, and the service
refuses to serve the model otherwise. The flags of a catalog entry and a
config are the person's own, and the service doesn't check them.

The service starts a `[[serve]]` model only when its files fit the
memory the computer gives models, beside the models started before it,
as the specification's section 2.3 says. An entry that names `gpus` is
not checked, since the config placed it, so the GPU configs above start
as they did. An entry with `start_anyway = true` starts whether it fits
or not.

## Speed settings for each model

On Linux the service gives a llama.cpp chat model the settings the
benchmark of 5 December 2026 kept ([benchmarks.md](benchmarks.md)):

| Model | With CUDA | On the CPU |
| --- | --- | --- |
| `qwen3-vl-8b` | `qwen3-0.6b` as its draft, and slots sized from the room that the draft leaves | Prompt reuse |
| Every other llama.cpp chat model | Slots sized from the room | Prompt reuse |

On one L4 the draft leaves room for llama-server's 4 slots alone:
qwen3-vl-8b answers one stream 30% sooner, and several streams at the
rate of 4 slots. With `draft = false` in its `[[serve]]` entry it gets
8 slots, and 66% more tokens a second at 8 streams, which serves
several people at once better. A model gets the draft by its `model`
file's SHA-256, so another entry with the same file gets it too. The draft comes from the catalog, else
from the registry, and the service fetches its 0.6 GB the first time.
Where neither has it, the model starts without one, and the log says
why. `draft = false`, `kv_cache`, `cache_reuse` and
`parallel` in a `[[serve]]` entry change one model's settings, and
`[speed]` turns each off for every model (specification, 1.3). A Mac
and Windows get none of them.

No model gets an 8-bit cache by default. The answers part of the
benchmark, 50 questions at temperature 0, compared it with the 16-bit
cache, model by model:

| Model | Computer | Same text, of 50 | Right or wrong alike, of 50 | Right, 16-bit and 8-bit |
| --- | --- | --- | --- | --- |
| `qwen3-0.6b` | c8i.2xlarge | 35 | 50 | 39, 39 |
| `qwen3-0.6b` | c7g.2xlarge | 38 | 47 | 38, 37 |
| `qwen3-0.6b` | g6.xlarge, an L4 | 39 | 48 | 38, 38 |
| `qwen3-4b-gguf` | c8i.2xlarge | 47 | 49 | 42, 41 |
| `qwen3-4b-gguf` | c7g.2xlarge | 45 | 47 | 41, 40 |
| `qwen3-4b-gguf` | g6.xlarge, an L4 | 49 | 49 | 40, 41 |
| `qwen3-vl-8b` | g6.xlarge, an L4 | 50 | 50 | 50, 50 |

`qwen3-vl-8b` kept its answers, and on the L4 the 8-bit cache made it
answer at 29.1 tokens a second, where the 16-bit cache gave 29.7. The
8-bit cache changed every model's longer replies, those of the
benchmark's conversation, as the draft and prompt reuse did.

## Copies on 6529's IPFS origin

[pins/ipfs.tsv](../pins/ipfs.tsv) lists the CID of each model file that
6529's IPFS origin holds, with its SHA-256 and size, and a directory CID
for each model whose files are all there. It lists 2,541 files of 229
models, 11.02 TB, each model with its directory CID. 60 of those files
are GGUF and whisper.cpp files that 6529 made on the origin from the
safetensors files of 26 of the models, with
[deploy/ipfs/convert/](../deploy/ipfs/convert/). One more is
DeepSeek V4.1 Flash's eighth shard, which 6529 made from unsloth's Q6_K
copy of its engram table. The folder `deepseek-v4.1-flash-q6k-engram`
lists eight files of `deepseek-v4.1-flash` again, under the same CIDs,
so the origin holds 2,201 distinct files, 10.65 TB. It also lists 5 files
of 3 more models, whose gated Hugging Face repositories refused their
weights. It covers every file of the six GPU-config models. Of the
CPU config's files it covers `Qwen3-4B-Q4_K_M.gguf`, the Whisper file
and the VAE, under the same SHA-256 values. The other two
`z-image-turbo-q4` files are not there.
The catalog configs under `deploy/aws/` download from their catalogs'
URLs, and the registry configs from the origin.

[pins/registry/](../pins/registry/) is the interim registry built from
the same table: an index and a manifest for each of its 297 entries,
from 227 of those models. A folder that holds a model in two
quantizations, or in GGUF and in safetensors, makes two entries, such as
`gemma-4-31b-heretic-q4_k_m` and `gemma-4-31b-heretic-q8_0`. Each of the
26 converted models has a `-safetensors` entry and an entry for each
converted quantization, such as `whisper-tiny-f16`, whose manifest names
the conversion's tool, command and inputs. `deepseek-v4.1-flash-q6k-engram`
is DeepSeek V4.1 Flash with a new eighth shard. unsloth's own eighth
shard fails the GGUF layout check, so 6529 made one from unsloth's Q6_K
copy of the same table, and the manifest names that conversion too.
[pins/README.md](../pins/README.md) says how.
[pins/registry/left-out.tsv](../pins/registry/left-out.tsv) keeps the
old folder, `deepseek-v4.1-flash`, out, with the check's message. The
origin holds the index and every manifest, pinned. This is the index's
CID:

```text
bafkreid73rkfjtrh7bwhxhc6zg4ls3gvglqkjqexvgm2clv4r4kkh6r6wa
```

The origin has held it since 11 December 2026. It differs from the
index before it, `bafkreig2yufqgy3wepjto76f4ayoicncma5suncuen55fsezrc6ejkkohi`,
which `0.1.0-rc.8` to `0.1.0-rc.12` name, only in the plain words of
conditions bit 0, in the 269 manifests that use them. The origin still
holds that index, which it has held since 30 November 2026, and the one
before it,
`bafkreihfslqulryjjhbk6krjfmfglsumssnyao3gw6bz5n6m6pkdpfumwy`, which
`0.1.0-rc.7` names. Those two differ in two entries,
`foundation-sec-8b-reasoning-safetensors` and
`qwen3.8-27b-uncensored-cyber-safetensors`: in the newer they run on
vLLM, and in the older on PyTorch, which the registry doesn't serve.

A config whose `[registry]` names the index's CID, with a gateway or a Kubo
that reaches the origin, serves any entry with no catalog entry. Name it
in `[[serve]]`, or fetch and serve it from the Provider screen or with
`6529-ai-cli registry fetch NAME` and `registry serve NAME`:

```toml
[registry]
index = "bafkreid73rkfjtrh7bwhxhc6zg4ls3gvglqkjqexvgm2clv4r4kkh6r6wa"
gateways = ["<an IPFS gateway's URL>"]

[[serve]]
model = "qwen3-0.6b"
```

On 16 November 2026 the origin's own gateway served that day's index
back by its CID, on its loopback and over HTTPS, and over HTTPS every manifest,
each with the bytes the build made. The same day a p5en.48xlarge read
that index by its CID through that gateway, then fetched and served
`deepseek-v4.1-flash-q6k-engram`, which answered every test question
right. [deploy/aws/README.md](../deploy/aws/README.md) has the run. An
earlier index, of 227 entries, was read by its CID from a stand-in
gateway on loopback on Windows Server 2025, and `6529-ai-cli registry
list` listed all of them. On 14 November 2026 ipfs.io and dweb.link
answered a request for that index with HTTP 429, too many requests, and
4everland.io with HTTP 504.

The same day, seven AWS instances fetched that index and the models of
the configs above from the origin's own HTTPS gateway, by CID, each
file checked against its manifest. That gateway sent 1 to 2 MB/s on each
range request, and about 66 MB/s over 64 at once, so GLM-5.3 Flash took
45 minutes. Kubo on the instances connected to the origin's Kubo, but
got no block from it, so no model has come through Kubo.
[deploy/aws/README.md](../deploy/aws/README.md) has the numbers.

The service fetches and serves an entry only when it has the engine and
an API route for it. It fetches none of the 103 entries whose engine is
`pytorch`, which the service doesn't run, and none whose output no route
serves, such as speech, video, music, labels or robot actions. Their
files are on the origin all the same, under the CIDs their manifests
give.

28 entries are under licenses with conditions beyond keeping the
license and the model's notices with every copy, class `conditional` in the index. Each
manifest's `license.conditions` gives them in numbers and in plain
words: revenue and user limits, territories where the license doesn't
apply, a name to show, and use restrictions. The conditions bind each
provider that serves or pins the model. Tencent Hunyuan's license
doesn't apply in the European Union, the United Kingdom or South Korea,
and MiniMax H3's in those and the United States, for serving or for
pinning. The service checks those territories against `territory` in
the config: where they cover it, it keeps the model's files out of Kubo
and the model off the network. The AWS configs set no `territory`, so
they pin and offer such a model with a warning.

18 models in the registry, 35 entries, had their refusals removed by
whoever published them. Most names say `abliterated`, `Uncensored` or
`heretic`, and [pins/README.md](../pins/README.md) names the four that
don't. Two security models are pinned beside them, `deephat-v1-7b` and
the `foundation-sec-8b-reasoning` entries.

## Pinned, and served by no config

[pins/models.tsv](../pins/models.tsv) lists model files downloaded into a
local cache and checked with `scripts/check_pins.py`. These are in no
catalog:

| Model | Files | License | Engine | Size |
| --- | --- | --- | --- | --- |
| `ministral-3-3b-gguf` | `Ministral-3-3B-Instruct-2512-Q4_K_M.gguf` | Apache-2.0 | llama.cpp | 2.1 GB |
| `whisper-ggml` | `ggml-base.bin` | MIT | whisper.cpp | 0.1 GB |
| `qwen3-4b-mlx-4bit` | Qwen3 4B for MLX in 4 bits, with its tokenizer and config files | Apache-2.0 | mlx-lm | 2.2 GB |

Two files in models.tsv are ones the configs serve.
`Qwen3-4B-Q4_K_M.gguf`, under `qwen3-4b-gguf`, is `qwen3-4b` in
`cpu-test.toml`. `ggml-large-v3-turbo-q5_0.bin`, under `whisper-ggml`, is
`whisper-large-v3-turbo`. The registry holds `qwen3-4b-mlx-4bit` too
(MLX on a Mac, below).

## MLX on a Mac

The Mac app serves a model whose engine is `mlx` in MLX, through
mlx-lm's server, on Apple silicon with macOS 14 or later. The registry
holds one: `qwen3-4b-mlx-4bit`, Qwen's own 4-bit MLX build of Qwen3-4B,
2.2 GB. It is the same model as `qwen3-4b-gguf`, which llama.cpp serves
on every system. The Windows and Linux apps, and a Mac with macOS 13,
refuse it before anything is fetched, and the page says why.

A catalog can list more, from a repository in MLX's format such as
Qwen's or mlx-community's. Its entry has `engine = "mlx"` and `modality
= "chat"`. Its weights are named `model*.safetensors`, with role `model`
or `shard`, `config.json` has role `config`, and the tokenizer's files
role `tokenizer`. mlx-lm 0.32.2 has a model class for 122
architectures; a repository that needs its own Python code doesn't run,
because the service never passes `--trust-remote-code`.

## Closed models

`demo-catalog.toml` ends with a commented example of an upstream: a
closed model that the service passes requests through to, with the
provider's API key read from an environment variable or a file. No config
under `deploy/aws/` serves one, and the tests run pass-through only
against a stand-in upstream. An upstream's `license` names the
provider's terms, such as `LicenseRef-OpenAI-Terms`.
