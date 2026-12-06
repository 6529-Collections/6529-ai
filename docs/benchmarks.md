# Benchmarks

`6529-ai-cli bench` measures a running 6529 AI with a fixed suite of
chat, images, speech to text, sessions and the fit check. Every number
here comes from one run of it. Each run's file is in
[benchmarks/](benchmarks/), with the machine, the versions and every
setting, and `6529-ai-cli bench table` prints the tables from those
files.

## Results on 29 November 2026

Four AWS machines ran the suite against 6529 AI `0.1.0-rc.7` as 6529.io
publishes it, one model at a time. The three Linux machines installed
its `.deb` with [deploy/aws/bench.sh](../deploy/aws/bench.sh), which
checks the release list's signature and the package's SHA-256 first. The
Mac is an EC2 mac2.metal, an Apple M1 with 16 GiB of memory, and ran
the app its disk image had installed. Its probe found no instance type,
so the tables call it `macos aarch64`. Every package carried llama.cpp
`b12110`, whisper.cpp `v1.9.5` and stable-diffusion.cpp
`master-1068-fc350be`. The command line that ran the bench was built
from this repository. No Windows machine and no arm64 CUDA machine ran
the suite, and vLLM ran only its chat part, on 30 November. Memory is in
GB of 10^9 bytes.

| Computer | Runs on | Memory | OS | Version | Date |
| --- | --- | --- | --- | --- | --- |
| c8i.xlarge | CPU, 4 threads | 8.2 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.7` | 2026-11-29 |
| c7g.xlarge | CPU, 4 threads | 8.1 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.7` | 2026-11-29 |
| macos aarch64 | Apple M1 GPU | 17.2 GB | macOS 15.8.3 | `0.1.0-rc.7` | 2026-11-29 |
| g6.xlarge | NVIDIA L4 | 16.1 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.7` | 2026-11-29 |

| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |
| --- | --- | --- | --- | --- | --- | --- |
| c8i.xlarge | qwen3-0.6b | 1 | 0.12 | 24.6 | 24.2 | 0 |
| c8i.xlarge | qwen3-0.6b | 8 | 0.93 | 13.7 | 52.1 | 0 |
| c8i.xlarge | qwen3-0.6b | 32 | 28.68 | 13.8 | 54.1 | 0 |
| c7g.xlarge | qwen3-0.6b | 1 | 0.04 | 111.5 | 107.7 | 0 |
| c7g.xlarge | qwen3-0.6b | 8 | 0.41 | 48.0 | 177.3 | 0 |
| c7g.xlarge | qwen3-0.6b | 32 | 8.40 | 47.9 | 187.5 | 0 |
| macos aarch64 | qwen3-0.6b | 1 | 0.04 | 79.4 | 78.1 | 0 |
| macos aarch64 | qwen3-0.6b | 8 | 0.13 | 62.4 | 237.3 | 0 |
| macos aarch64 | qwen3-0.6b | 32 | 6.65 | 62.0 | 236.7 | 0 |
| macos aarch64 | qwen3-4b-gguf | 1 | 0.14 | 22.8 | 22.4 | 0 |
| macos aarch64 | qwen3-4b-gguf | 8 | 0.92 | 12.6 | 46.8 | 0 |
| macos aarch64 | qwen3-4b-gguf | 32 | 33.27 | 12.6 | 47.2 | 0 |
| g6.xlarge | qwen3-0.6b | 1 | 0.04 | 287.6 | 264.2 | 0 |
| g6.xlarge | qwen3-0.6b | 8 | 0.03 | 189.9 | 693.6 | 0 |
| g6.xlarge | qwen3-0.6b | 32 | 2.49 | 183.6 | 659.2 | 0 |
| g6.xlarge | qwen3-4b-gguf | 1 | 0.04 | 85.5 | 83.8 | 0 |
| g6.xlarge | qwen3-4b-gguf | 8 | 0.08 | 69.3 | 263.9 | 0 |
| g6.xlarge | qwen3-4b-gguf | 32 | 6.11 | 68.9 | 259.5 | 0 |

| Computer | Model | Seconds per image | Error |
| --- | --- | --- | --- |
| macos aarch64 | sdxl-base-1.0 | 123.7, 61.8 | - |
| g6.xlarge | sdxl-base-1.0 | 6.4, 4.2 | - |

| Computer | Model | Seconds per minute of audio | Error |
| --- | --- | --- | --- |
| c8i.xlarge | whisper-large-v3-turbo | 87.2, 86.9 | - |
| c7g.xlarge | whisper-large-v3-turbo | 87.9, 87.6 | - |
| macos aarch64 | whisper-large-v3-turbo | 6.9, 6.6 | - |
| g6.xlarge | whisper-large-v3-turbo | 0.9, 0.7 | - |

| Computer | Image | Cold start, median s | First command, median s | Sleep, median s | Wake, median s |
| --- | --- | --- | --- | --- | --- |
| c8i.xlarge | this-computer | 4.06 | 0.01 | 0.04 | 4.07 |
| c7g.xlarge | this-computer | 4.08 | 0.01 | 0.05 | 4.09 |
| macos aarch64 | debian-13-arm64.ext4 | 0.62 | 0.00 | - | - |
| g6.xlarge | this-computer | 4.09 | 0.01 | 0.06 | 4.11 |

| Computer | Model | Fit check | Its words | Ready, s | Ran |
| --- | --- | --- | --- | --- | --- |
| c8i.xlarge | qwen3-0.6b | fits | - | 9.0 | yes |
| c8i.xlarge | qwen3-4b-gguf | fits | - | - | no: the service started again while the model loaded, as process 9697 after 7177; its log says why, such as a process the kernel killed for lack of memory |
| c8i.xlarge | sdxl-base-1.0 | does_not_fit | sdxl-base-1.0 needs more memory than this computer gives models: it needs about 6.9 GB, and this computer gives models about 4.1 GB; to serve it anyway, send "force": true | - | no: the fit check held it back |
| c8i.xlarge | whisper-large-v3-turbo | fits | - | 6.0 | yes |
| c7g.xlarge | qwen3-0.6b | fits | - | 9.0 | yes |
| c7g.xlarge | qwen3-4b-gguf | fits | - | - | no: the service started again while the model loaded, as process 9777 after 7193; its log says why, such as a process the kernel killed for lack of memory |
| c7g.xlarge | sdxl-base-1.0 | does_not_fit | sdxl-base-1.0 needs more memory than this computer gives models: it needs about 6.9 GB, and this computer gives models about 4.1 GB; to serve it anyway, send "force": true | - | no: the fit check held it back |
| c7g.xlarge | whisper-large-v3-turbo | fits | - | 6.0 | yes |
| macos aarch64 | qwen3-0.6b | fits | - | 30.0 | yes |
| macos aarch64 | qwen3-4b-gguf | fits | - | 39.0 | yes |
| macos aarch64 | sdxl-base-1.0 | fits | - | 87.1 | yes |
| macos aarch64 | whisper-large-v3-turbo | fits | - | 30.0 | yes |
| g6.xlarge | qwen3-0.6b | fits | - | 9.0 | yes |
| g6.xlarge | qwen3-4b-gguf | fits | - | 24.0 | yes |
| g6.xlarge | sdxl-base-1.0 | fits | - | 60.1 | yes |
| g6.xlarge | whisper-large-v3-turbo | fits | - | 9.0 | yes |

"Ready, s" is the time from the serve call until the engine answered,
the download included when the model's files weren't on the machine. On
the c8i.xlarge and the c7g.xlarge the files were there from two earlier
runs of the suite; on the other two machines each model downloaded first.

### Chat

llama-server ran each chat model with 4 slots, as its log says. Four
streams run at once and the rest wait for a slot, so at 8 and 32 streams
each stream's rate is the same, and the time to first token grows with
the wait. On the g6.xlarge the median time to first token of qwen3-0.6b
was 0.03 s at 8 streams and 2.49 s at 32. In these runs the service
passed llama-server no context size on Linux, so it took each model's
own, 40,960 tokens, and 16,384 on the Mac. From `0.1.0-rc.9` on, it
passes 16,384 on Linux too, or 4,096 with 12 GiB or less.

### The 8 GB machines

On the c8i.xlarge and the c7g.xlarge, 8.1 to 8.2 GB each, the fit check
let qwen3-4b-gguf start. It counts the model's 2.5 GB of files and the
working memory of a smaller context than the 40,960 tokens llama-server
took. Seconds into the load the kernel killed llama-server for lack of
memory, and systemd stopped the service with the result `oom-kill` and
started it again 10 seconds later. The model was still in `served.json`,
so the service loaded it again and was killed again. The bench ended the
loop by stopping the model's serve between two starts, and recorded
the restart as the model's result. Both machines did this in each of
their three runs. The fit check held sdxl-base-1.0 back on both: it
needs about 6.9 GB, and these machines give models about 4.1 GB. From
`0.1.0-rc.9` on, a computer with 12 GiB or less gives a chat model a
context of 4,096 tokens. The bench hasn't run on these machines since.

### Images and speech

The first image on each machine took longer than the second: 123.7 s
and 61.8 s on the M1, 6.4 s and 4.2 s on the L4. On 4 CPU threads a
minute of audio took 87 to 88 s to transcribe, longer than the audio
itself. The M1 took 6.6 to 6.9 s, and the L4 0.7 to 0.9 s.

### Sessions

On Linux each session ran in gVisor through the sandbox helper, booting
this computer's own programs. A session started in about 4.1 s, slept in
0.04 to 0.06 s and woke in about 4.1 s. On the Mac each session is a
Linux VM in Apple's Virtualization framework, and started in 0.62 s.
The Mac's screen was locked, and the framework keeps the key that saves
a VM in the login keychain, so the Mac's run used `--wakes 0` and put
no session to sleep.

## vLLM and llama.cpp on one L4, 30 November 2026

A g6.xlarge with one NVIDIA L4 ran the chat part of the suite, one
engine at a time, with one model in two formats. llama.cpp served
foundation-sec-8b-reasoning as a Q8_0 GGUF, and vLLM 0.34.0 as BF16
safetensors, once in BF16 and once with `--quantization fp8`, which
quantizes the weights to FP8 as they load. The service was built from
the branch that adds vLLM, before vLLM reached a release, and reported
`0.1.0-rc.7`. The runs used `--no-serve`, with only that model served
and ready. After the chat template the prompt came to 370 tokens.

| Engine | Settings | GPU memory at ready |
| --- | --- | --- |
| llama.cpp, Q8_0 | 32 slots, a context of 32,768 tokens: 1,024 a slot | 12,044 MiB |
| vLLM, BF16 | Up to 64 sequences at once, 0.90 of the GPU's memory | 19,752 MiB |
| vLLM, FP8 | The same, with `--quantization fp8` | 19,830 MiB |

### llama.cpp, Q8_0

| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |
| --- | --- | --- | --- | --- | --- | --- |
| g6.xlarge | foundation-sec-8b-reasoning-q8_0 | 1 | 0.07 | 30.5 | 30.2 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-q8_0 | 8 | 0.95 | 25.2 | 170.7 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-q8_0 | 32 | 2.29 | 15.3 | 383.1 | 0 |

### vLLM, BF16

| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |
| --- | --- | --- | --- | --- | --- | --- |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 1 | 0.07 | 16.9 | 16.8 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 8 | 0.22 | 16.1 | 125.9 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 32 | 0.62 | 14.2 | 428.5 | 0 |

### vLLM, FP8

| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |
| --- | --- | --- | --- | --- | --- | --- |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 1 | 0.05 | 27.8 | 27.8 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 8 | 0.13 | 26.9 | 210.8 | 0 |
| g6.xlarge | foundation-sec-8b-reasoning-safetensors | 32 | 0.23 | 23.7 | 727.9 | 0 |

Every request of the three runs got its 128 tokens. llama.cpp's 32 slots
of 1,024 tokens held each stream's prompt and reply, so no stream waited
for a slot. vLLM streams a reasoning model's reasoning as
`delta.reasoning`, and llama.cpp as `delta.reasoning_content`. The bench
and `GET /metrics` count both as text.

## MLX and llama.cpp on an M1, 5 December 2026

The EC2 mac2.metal, an Apple M1 with 16 GiB of memory and macOS 15.8.3,
ran the chat part of the suite with one model in two formats, one engine
at a time. The model was Qwen3-4B: `qwen3-4b-gguf` is llama.cpp's Q4_K_M
build, and `qwen3-4b-mlx-4bit` Qwen's 4-bit MLX build. The service and both
engines came from `deploy/release/build.sh macos-arm64` on the commit
that adds MLX, before any release had it; it still reported
`0.1.0-rc.9.1`. MLX was 0.32.5 and mlx-lm 0.32.2, with the Python
runtime and wheels the package carries. The bench served each model
with the service's defaults: llama.cpp with its own 4 slots, MLX with 4
requests at once, both sharing 16,384 tokens of context. After the chat
template the prompt came to 58 tokens, and every reply ran to its 128
tokens. The file is
[2026-12-05-mac2.metal-mlx.json](benchmarks/2026-12-05-mac2.metal-mlx.json).

| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |
| --- | --- | --- | --- | --- | --- | --- |
| macos aarch64 | qwen3-4b-gguf | 1 | 0.14 | 22.5 | 22.1 | 0 |
| macos aarch64 | qwen3-4b-gguf | 8 | 0.73 | 12.7 | 47.7 | 0 |
| macos aarch64 | qwen3-4b-gguf | 32 | 33.13 | 12.6 | 47.5 | 0 |
| macos aarch64 | qwen3-4b-mlx-4bit | 1 | 0.16 | 22.2 | 21.8 | 0 |
| macos aarch64 | qwen3-4b-mlx-4bit | 8 | 0.33 | 15.1 | 59.2 | 0 |
| macos aarch64 | qwen3-4b-mlx-4bit | 32 | 26.14 | 15.1 | 59.2 | 0 |

| Computer | Model | Fit check | Its words | Ready, s | Ran |
| --- | --- | --- | --- | --- | --- |
| macos aarch64 | qwen3-4b-gguf | fits | - | 21.1 | yes |
| macos aarch64 | qwen3-4b-mlx-4bit | fits | - | 12.0 | yes |

One stream wrote 22.5 tokens a second on llama.cpp and 22.2 on MLX.
The suite's requests set `max_tokens`, so MLX ran 4 of them at once; one
without it takes MLX's whole context and runs alone. With 4 requests
running at once MLX wrote 59.2 tokens a second in all,
24% more than llama.cpp's 47.7, and at 8 streams its first token came in
0.33 s, against 0.73 s. Both files were on the Mac, so "Ready" is the
engine's start alone.

The suite's prompt is short. The same service then sent each engine a
prompt of 11,908 tokens, and one of 14,908 tokens whose first 11,892 it
had seen, each for a reply of up to 64 tokens. MLX then took one of
15,708 tokens, 14,892 of them seen:

| Engine | 11,908 new tokens | 3,016 new after 11,892 seen | 816 new after 14,892 seen | Peak memory |
| --- | --- | --- | --- | --- |
| llama.cpp | 80.9 s | 35.9 s | - | 2.43 GB of footprint, 4.99 GB resident with the model's file mapped |
| MLX | 98.4 s | 36.9 s | 12.3 s | 5.65, 6.76 and 7.35 GB of footprint, the weights in it |

llama.cpp keeps a cache of the whole context from its start. MLX grows
each request's cache as it needs it, and keeps the caches of earlier
prompts to use again: with the suite's short prompts its footprint
peaked at 2.58 GB. The fit check counts MLX's caches for the whole
context twice, and 1 GiB besides: 8.36 GB with this model's files
([specification.md](specification.md), section 2.3).

The app's page keeps `qwen3-4b-gguf` in its short list where both can
run: for one chat MLX was no faster.

## llama.cpp's settings, 5 December 2026

Three AWS machines ran the chat, turns and answers parts of the suite
against 6529 AI `0.1.0-rc.9.1` as 6529.io publishes it, once for each
of llama-server's settings below.
[deploy/aws/speed-test.sh](../deploy/aws/speed-test.sh) installed the
package with bench.sh, gave llama-server each setting through the
`args` of a `[[serve]]` entry, started the service again, and ran
`6529-ai-cli bench --no-serve --turns 6 --answers`. The packages carry
llama.cpp `b12110`. Each machine ran its plan up to three times, one
setting after another, so a slow minute of a machine falls on every
setting alike. The instances stopped at 16:54 UTC, before the end of
their third round: the c7g.2xlarge ran most settings three times, and
the c8i.2xlarge most of them twice and some once. The tables give the
median of the runs, and in brackets the lowest and the highest. Each
run's file is in [benchmarks/2026-12-05/](benchmarks/2026-12-05/).

| Computer | Runs on | Memory | OS | Version | Date |
| --- | --- | --- | --- | --- | --- |
| c8i.2xlarge | CPU, 8 threads, Intel Xeon 6975P-C | 16.5 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.9.1` | 2026-12-05 |
| c7g.2xlarge | CPU, 8 threads, Neoverse-V1 | 16.4 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.9.1` | 2026-12-05 |
| g6.xlarge | NVIDIA L4, 24.2 GB, driver 620.70.06 | 16.1 GB | Ubuntu 24.04.5 LTS | `0.1.0-rc.9.1` | 2026-12-05 |

The models are the registry's `qwen3-4b-gguf`, Qwen3 4B in Q4_K_M,
2.5 GB; `qwen3-0.6b`, in Q8_0, 0.6 GB; and `qwen3-vl-8b`, Qwen3-VL 8B
Instruct in Q8_0, 8.7 GB, with a vision file of 1.2 GB. `qwen3-0.6b`
is the draft for the other two. The settings:

| Settings | What llama-server got beside the service's flags |
| --- | --- |
| llama.cpp's own | `-c 16384` alone: 4 slots that share one cache of 16,384 tokens, keys and values in 16 bits |
| qwen3-0.6b as a draft | `-md` with qwen3-0.6b's file, and `--spec-type draft-simple`, which drafts up to 3 tokens a step |
| qwen3-0.6b as a draft, up to 8 tokens | The same, and `--spec-draft-n-max 8` |
| 8-bit cache, q8_0 | `-ctk q8_0 -ctv q8_0` |
| `--cache-reuse 64` | `--cache-reuse 64`: llama-server moves a run of 64 tokens or more that it finds further on in its cache |
| 8 slots, 16 slots | `-np 8` or `-np 16`, `-kvu --kv-unified-per-slot 16384`, and a cache of 16,384 tokens for every 4 slots |

"Draft tokens kept" is the share of the tokens a draft proposed that
the model kept, from llama-server's `timings`. "Later turns' first
token" is the median time to first token of the conversation's turns 2
to 6, and the next column the prompt tokens llama-server computed for
them, of about 3,300.

### c8i.2xlarge

qwen3-4b-gguf:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 2 | 14.6 (14.5 to 14.6) | 26.7 (26.5 to 26.9) | 27.7 (27.6 to 27.8) | 55.27 (54.88 to 55.65) | 2.69 (2.67 to 2.72) | 709 | - | 0 |
| qwen3-0.6b as a draft | 2 | 9.7 (9.6 to 9.7) | 15.6 (15.5 to 15.6) | 16.3 (16.2 to 16.3) | 97.39 (97.39 to 97.40) | 3.42 (3.41 to 3.43) | 721 | 52% | 0 |
| qwen3-0.6b as a draft, up to 8 tokens | 2 | 6.6 (6.5 to 6.6) | 9.6 (9.5 to 9.6) | 10.0 (9.9 to 10.0) | 157.78 (157.34 to 158.22) | 3.12 (3.11 to 3.13) | 693 | 29% | 0 |
| 8-bit cache, q8_0 | 2 | 14.7 (14.7 to 14.7) | 26.8 (26.6 to 26.9) | 28.0 (27.9 to 28.1) | 55.34 (55.17 to 55.50) | 3.42 (3.41 to 3.43) | 742 | - | 0 |
| `--cache-reuse 64` | 1 | 14.5 | 26.9 | 27.8 | 54.96 | 1.12 | 157 | - | 0 |
| 8 slots | 1 | 14.4 | 23.7 | 27.1 | 39.26 | 2.67 | 709 | - | 0 |

qwen3-0.6b:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 1 | 43.3 | 93.8 | 96.1 | 16.14 | 0.39 | 513 | - | 0 |
| 8-bit cache, q8_0 | 1 | 44.4 | 95.3 | 95.8 | 16.26 | 0.76 | 592 | - | 0 |

### c7g.2xlarge

qwen3-4b-gguf:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 3 | 29.2 (28.9 to 29.6) | 41.9 (35.1 to 43.0) | 45.9 (43.5 to 46.1) | 33.85 (33.63 to 35.90) | 2.65 (2.65 to 2.66) | 772 | - | 2 |
| qwen3-0.6b as a draft | 3 | 19.7 (19.4 to 19.7) | 25.4 (25.3 to 25.8) | 27.3 (27.2 to 27.4) | 57.80 (57.72 to 58.25) | 3.04 (3.04 to 3.06) | 725 | 52% | 0 |
| qwen3-0.6b as a draft, up to 8 tokens | 3 | 12.6 (12.6 to 12.7) | 15.2 (15.2 to 15.3) | 15.7 (15.7 to 15.7) | 100.26 (100.08 to 100.41) | 2.97 (2.97 to 2.98) | 732 | 28% | 0 |
| 8-bit cache, q8_0 | 3 | 28.5 (28.4 to 28.9) | 41.0 (35.5 to 41.0) | 42.0 (42.0 to 42.0) | 38.07 (37.99 to 38.29) | 2.79 (2.79 to 2.79) | 708 | - | 3 |
| `--cache-reuse 64` | 3 | 29.0 (29.0 to 29.6) | 41.7 (36.0 to 42.7) | 45.7 (45.7 to 45.9) | 34.26 (33.77 to 34.37) | 0.68 (0.67 to 0.68) | 157 | - | 1 |
| 8 slots | 2 | 29.8 (29.6 to 29.9) | 39.8 (39.8 to 39.9) | 48.7 (48.5 to 48.9) | 23.51 (22.63 to 24.39) | 2.66 (2.65 to 2.66) | 772 | - | 0 |

qwen3-0.6b:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 2 | 162.9 (162.0 to 163.8) | 294.5 (293.7 to 295.3) | 303.0 (300.5 to 305.4) | 5.17 (5.15 to 5.18) | 0.27 (0.26 to 0.27) | 521 | - | 2 |
| 8-bit cache, q8_0 | 2 | 157.3 (155.5 to 159.1) | 281.3 (279.3 to 283.3) | 279.2 (274.8 to 283.6) | 5.61 (5.54 to 5.67) | 0.32 | 533 | - | 1 |

On the c7g.2xlarge, 9 of the 2,079 requests failed with HTTP 503
"did not answer": the service couldn't reach its own llama-server.
Each was sent in the moment the previous streamed reply ended, with
llama.cpp's own settings, the 8-bit cache or prompt reuse. The
c8i.2xlarge and the L4 had none.

### g6.xlarge, an NVIDIA L4

qwen3-4b-gguf:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 3 | 84.4 (84.2 to 86.0) | 259.2 (258.5 to 267.2) | 254.0 (251.8 to 261.2) | 6.24 (6.05 to 6.26) | 0.04 | 660 | - | 0 |
| qwen3-0.6b as a draft | 3 | 82.1 (81.7 to 83.7) | 229.3 (228.2 to 230.5) | 229.4 (227.8 to 229.6) | 6.99 (6.91 to 7.03) | 0.04 | 681 | 53% | 0 |
| qwen3-0.6b as a draft, up to 8 tokens | 3 | 61.5 (61.3 to 62.3) | 175.0 (174.9 to 178.4) | 167.4 (167.0 to 169.2) | 9.56 (9.29 to 9.56) | 0.04 (0.04 to 0.04) | 722 (679 to 722) | 29% | 0 |
| 8-bit cache, q8_0 | 3 | 79.8 (79.6 to 80.5) | 241.8 (239.7 to 245.4) | 239.0 (237.2 to 240.8) | 6.60 (6.54 to 6.67) | 0.04 (0.04 to 0.04) | 775 | - | 0 |
| `--cache-reuse 64` | 3 | 84.2 (84.0 to 84.6) | 258.2 (257.4 to 259.8) | 254.1 (253.5 to 255.1) | 6.24 (6.21 to 6.25) | 0.03 | 157 | - | 0 |
| 16 slots | 3 | 84.1 (84.1 to 84.6) | 378.0 (374.3 to 381.2) | 598.4 (592.7 to 598.9) | 0.39 (0.39 to 0.40) | 0.04 (0.04 to 0.04) | 660 | - | 0 |

qwen3-vl-8b:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 3 | 29.7 (29.7 to 29.7) | 106.8 (106.0 to 106.9) | 105.8 (104.3 to 105.9) | 14.71 (14.70 to 14.92) | 0.05 (0.05 to 0.05) | 137 | - | 0 |
| qwen3-0.6b as a draft | 3 | 38.6 (38.2 to 38.8) | 113.0 (106.4 to 113.9) | 108.8 (108.6 to 109.9) | 14.70 (14.20 to 14.76) | 0.05 | 137 | 33% | 0 |
| 8-bit cache, q8_0 | 3 | 29.1 (29.1 to 29.1) | 103.4 (103.1 to 103.9) | 102.4 (102.3 to 103.3) | 15.14 (15.04 to 15.21) | 0.05 (0.05 to 0.05) | 137 | - | 0 |

qwen3-0.6b:

| Settings | Runs | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | First token, 32 streams, s | Later turns' first token, s | Prompt tokens computed, later turns | Draft tokens kept | Errors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| llama.cpp's own | 3 | 280.6 (280.3 to 283.9) | 680.0 (674.9 to 686.3) | 649.5 (643.8 to 653.2) | 2.54 (2.51 to 2.55) | 0.01 | 515 | - | 0 |
| 8-bit cache, q8_0 | 3 | 259.0 (255.0 to 260.8) | 637.0 (632.0 to 640.2) | 609.0 (603.7 to 613.9) | 2.68 (2.65 to 2.74) | 0.01 (0.01 to 0.02) | 591 | - | 0 |

### Answers

The answers part compares each run's 50 replies with the first run of
llama.cpp's own settings on the same computer. It counts the replies
with the same text, and those right or wrong alike. The last
column compares the conversation's 6 replies the same way. Where runs
of one setting differ, the cell gives the lowest and the highest. Runs
with llama.cpp's own settings gave the same text on every reply, on
each computer.

| Computer | Model | Settings | Right, of 50 | Same text, of 50 | Same verdict, of 50 | Same conversation replies, of 6 |
| --- | --- | --- | --- | --- | --- | --- |
| c7g.2xlarge | qwen3-0.6b | llama.cpp's own | 38 | 50 | 50 | 6 |
| c7g.2xlarge | qwen3-0.6b | 8-bit cache, q8_0 | 37 | 38 | 47 | 0 |
| c7g.2xlarge | qwen3-4b-gguf | llama.cpp's own | 41 | 50 | 50 | 6 |
| c7g.2xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft | 41 | 50 | 50 | 0 |
| c7g.2xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft, up to 8 tokens | 41 | 50 | 50 | 0 |
| c7g.2xlarge | qwen3-4b-gguf | 8-bit cache, q8_0 | 40 | 45 | 47 | 1 |
| c7g.2xlarge | qwen3-4b-gguf | `--cache-reuse 64` | 41 | 50 | 50 | 1 |
| c7g.2xlarge | qwen3-4b-gguf | 8 slots | 41 | 50 | 50 | 6 |
| c8i.2xlarge | qwen3-0.6b | llama.cpp's own | 39 | 50 | 50 | 6 |
| c8i.2xlarge | qwen3-0.6b | 8-bit cache, q8_0 | 39 | 35 | 50 | 1 |
| c8i.2xlarge | qwen3-4b-gguf | llama.cpp's own | 42 | 50 | 50 | 6 |
| c8i.2xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft | 42 | 50 | 50 | 0 |
| c8i.2xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft, up to 8 tokens | 42 | 50 | 50 | 0 |
| c8i.2xlarge | qwen3-4b-gguf | 8-bit cache, q8_0 | 41 | 47 | 49 | 0 |
| c8i.2xlarge | qwen3-4b-gguf | `--cache-reuse 64` | 42 | 50 | 50 | 1 |
| c8i.2xlarge | qwen3-4b-gguf | 8 slots | 42 | 50 | 50 | 6 |
| g6.xlarge | qwen3-0.6b | llama.cpp's own | 38 | 50 | 50 | 6 |
| g6.xlarge | qwen3-0.6b | 8-bit cache, q8_0 | 38 | 39 | 48 | 0 |
| g6.xlarge | qwen3-4b-gguf | llama.cpp's own | 40 | 50 | 50 | 6 |
| g6.xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft | 40 | 50 | 50 | 0 |
| g6.xlarge | qwen3-4b-gguf | qwen3-0.6b as a draft, up to 8 tokens | 40 | 50 | 50 | 0 |
| g6.xlarge | qwen3-4b-gguf | 8-bit cache, q8_0 | 41 | 49 | 49 | 0 |
| g6.xlarge | qwen3-4b-gguf | `--cache-reuse 64` | 40 | 50 | 50 | 1 |
| g6.xlarge | qwen3-4b-gguf | 16 slots | 40 | 50 | 50 | 6 |
| g6.xlarge | qwen3-vl-8b | llama.cpp's own | 50 | 50 | 50 | 6 |
| g6.xlarge | qwen3-vl-8b | qwen3-0.6b as a draft | 50 | 50 | 50 | 1 to 2 |
| g6.xlarge | qwen3-vl-8b | 8-bit cache, q8_0 | 50 | 50 | 50 | 0 |

### What each setting did

- **A draft model.** qwen3-0.6b made qwen3-vl-8b answer at 38.6 tokens
  a second on the L4, where it gave 29.7, and the model kept 33% of the
  draft's tokens. It made qwen3-4b-gguf slower on every machine: 82.1
  tokens a second against 84.4 on the L4, 19.7 against 29.2 on the
  c7g.2xlarge, and 9.7 against 14.6 on the c8i.2xlarge, with 52% of its
  tokens kept. Drafting up to 8 tokens kept 28% to 29% of them, and was
  slower still.
- **An 8-bit cache.** On the L4 it was slower for every model: 79.8
  tokens a second against 84.4 for qwen3-4b-gguf at 1 stream. On the
  c7g.2xlarge it was up to 9% slower, and on the c8i.2xlarge as fast
  as the 16-bit cache. It changed answers. qwen3-0.6b gave 35 to 39 of
  its 50 replies in the same text, and on two machines a different
  verdict on 2 or 3 of them. qwen3-4b-gguf differed on 1 to 5 replies,
  and qwen3-vl-8b gave the same 50.
- **Prompt reuse.** Over the five later turns llama-server computed 157
  prompt tokens, where it otherwise computed 709 to 772. The difference
  is the replies sent back: Qwen3's chat template renders an earlier
  reply without the empty reasoning block it puts before each new
  answer, so the cache matches only up to the reply's start. The later
  turns' first token came after 0.68 s instead of 2.65 s on the
  c7g.2xlarge, 1.12 s instead of 2.69 s on the c8i.2xlarge, and 0.03 s
  instead of 0.04 s on the L4.
  Each later reply's wording changed, from the second turn on.
  llama-server turns reuse off for a model with a vision file, such as
  qwen3-vl-8b, which computed 137 tokens over its later turns without
  it.
- **Slots.** On the L4, 16 slots took qwen3-4b-gguf from 254 to 598
  tokens a second in all at 32 streams, and the median time to first
  token there from 6.24 s to 0.39 s. At 8 streams it rose from 259 to
  378, and at 1 stream it didn't change. No reply changed. On the CPU,
  8 slots added 6% at 32 streams on the c7g.2xlarge and nothing on the
  c8i.2xlarge, where the total at 8 streams fell from 26.7 to 23.7
  tokens a second.

Every setting that changes what the model computes changed the
conversation's longer replies at temperature 0: the draft, the 8-bit
cache and reuse. The short answers changed only with the 8-bit cache.

### What the service turns on

`ai_engines::speed` holds the defaults, and the service logs the
settings each model starts with (specification, 1.3).

| Computer | Setting | For | Measured |
| --- | --- | --- | --- |
| Linux with CUDA | Slots sized from the room the fit check finds | Every llama.cpp chat model | 16 slots took the L4's total at 32 streams from 254 to 598 tokens a second, and changed no reply |
| Linux with CUDA | qwen3-0.6b as the draft | qwen3-vl-8b, by its file's SHA-256 | 38.6 tokens a second at 1 stream against 29.7, and the same 50 answers |
| Linux on the CPU | Prompt reuse, from 64 tokens | Every llama.cpp chat model | The later turns' first token 2.4 to 3.9 times sooner |

No model gets an 8-bit cache by default: it was slower on every model
on the L4, and changed answers on two of the three. A Mac and Windows
get none of these defaults, since neither ran the benchmark.

### The defaults, on the service built from this repository

The service built from this repository's source ran its defaults
against everything off: `draft = false`, `cache_reuse = false` and
`[speed] slots = false`. Each setting ran three times, with the plans
[speed-plan-cpu-defaults.tsv](../deploy/aws/speed-plan-cpu-defaults.tsv)
and
[speed-plan-gpu-defaults.tsv](../deploy/aws/speed-plan-gpu-defaults.tsv)
on new instances of the same three types. The values are the medians
of the three runs, which were within 7% of each other. The slots are
those the service chose, as its log says.

| Computer | Model | Settings | Slots | Tokens/s, 1 stream | Total tokens/s, 8 streams | Total tokens/s, 32 streams | Later turns' first token, s |
| --- | --- | --- | --- | --- | --- | --- | --- |
| c8i.2xlarge | qwen3-4b-gguf | Everything off | 4 | 15.0 | 26.9 | 27.9 | 2.71 |
| c8i.2xlarge | qwen3-4b-gguf | The defaults: prompt reuse | 4 | 15.0 | 26.9 | 27.9 | 1.13 |
| c7g.2xlarge | qwen3-4b-gguf | Everything off | 4 | 29.2 | 42.0 | 43.6 | 2.66 |
| c7g.2xlarge | qwen3-4b-gguf | The defaults: prompt reuse | 4 | 29.5 | 42.7 | 43.6 | 0.67 |
| g6.xlarge | qwen3-4b-gguf | Everything off | 4 | 82.8 | 253.3 | 247.7 | 0.04 |
| g6.xlarge | qwen3-4b-gguf | The defaults: slots sized | 16 | 82.9 | 357.4 | 596.1 | 0.04 |
| g6.xlarge | qwen3-4b-gguf | 32 slots, set in the config | 32 | 83.3 | 355.9 | 843.8 | 0.04 |
| g6.xlarge | qwen3-4b-gguf | 32 slots and an 8-bit cache, set in the config | 32 | 79.1 | 340.3 | 788.8 | 0.05 |
| g6.xlarge | qwen3-vl-8b | Everything off | 4 | 29.7 | 106.7 | 105.7 | 0.05 |
| g6.xlarge | qwen3-vl-8b | The defaults: the draft, slots sized | 4 | 38.6 | 112.4 | 109.1 | 0.05 |
| g6.xlarge | qwen3-vl-8b | The defaults with `draft = false` | 8 | 29.6 | 177.4 | 174.2 | 0.05 |
| g6.xlarge | qwen3-vl-8b | 16 slots, set in the config | 16 | 29.6 | 183.6 | 305.5 | 0.05 |

On the L4, qwen3-vl-8b's draft and its cache leave too little room for
more slots, so the service keeps llama-server's 4. The model then
answers one stream 30% sooner than with everything off, and 8 or 32
streams at about the same rate. With `draft = false` it gets 8 slots,
and 8 streams get 66% more tokens a second in all. A computer that serves several
people at once gains more from `draft = false`. With 16 slots set in
the config, the draft didn't fit, and the service started the model
without it: "with its working memory it needs about 28.6 GB, and this
computer has about 24.2 GB for models".

The defaults changed no answer of the answers part. Where a draft or
prompt reuse ran, the conversation's later replies changed their
wording, as in the runs above. Slots alone changed no reply.

## What the suite measures

`6529-ai-cli bench` runs on the computer that runs the service, and talks
to the service through its API with the owner token, as the command
line's other commands do. By default it serves each model of the suite
from the interim registry, waits until its engine is ready, runs that
model's part, and stops serving it before the next model. Each model then
has the memory to itself. With `--no-serve` it uses the models already
served and changes nothing.

| Part | Default model | What it sends | What it reports |
| --- | --- | --- | --- |
| Chat | `qwen3-0.6b`, then `qwen3-4b-gguf` | The same prompt of 43 words, `max_tokens` 128, temperature 0, seed 6529, `ignore_eos`, streamed with its usage. 1 stream three times in a row, then 8 and 32 streams at once | Time to first token, tokens a second per stream, and total tokens a second |
| Image | `sdxl-base-1.0` | 512 by 512 pixels, 20 steps, seed 6529, the same prompt, twice | Seconds per image |
| Speech | `whisper-large-v3-turbo` | Exactly 60 seconds of audio, in English, twice | Seconds per minute of audio |
| Sessions | The image Chat's tools would boot | 3 sessions started one after another, then one session put to sleep and woken 3 times | Seconds to start, to run `true`, to sleep and to wake |
| Fit check | Every model above | The serve itself | `fits`, or `does_not_fit` with the service's words |

The numbers mean:

- **Time to first token** is the seconds from sending a chat request to
  the first streamed chunk with text, reasoning or a tool call. It
  includes the wait for a free slot in llama.cpp, the prompt's
  processing, and the API's own time. The tables give the median of the
  level's requests.
- **Tokens a second per stream** is one reply's tokens after its first,
  divided by the seconds from its first token to its last. It leaves the
  prompt's time out. The tokens are the reply's
  `usage.completion_tokens`. The tables give the median.
- **Total tokens a second** is every reply's tokens in a round, divided
  by the seconds from the round's first request to its last reply's end.
  With one stream it is the median of the three rounds.
- `ignore_eos` is llama.cpp's request field that makes a reply run to
  `max_tokens`, so every reply has 128 tokens. The file records each
  reply's count, and the minimum and maximum of each level.
- **Seconds per image** and **per minute of audio** are the seconds of
  one request, from sending it to the whole reply. The first of the two
  includes whatever the engine does on its first request. The bench
  checks that the image is a PNG and that the transcript has text.
- **Sessions** are timed through `POST /ai/v1/vm/sessions`, `.../exec`,
  `.../sleep` and `.../wake`, each until the API answers. The bench boots
  the image the chat tools pick: this computer's own programs where the
  backend runs them, else the Debian guest.
- **The fit check's verdict** is what the service answered when the bench
  served the model: started, or held back as too big for the memory this
  computer gives models.

Two more parts run only when asked, each with every chat model:

| Part | Option | What it sends | What it reports |
| --- | --- | --- | --- |
| Turns | `--turns N`, up to 6 | One conversation of N turns about planning a walk, after a system message of about 250 tokens. Each turn sends the whole conversation again, as the chat page does. Temperature 0, at most 256 tokens a reply | Each turn's time to first token, and the prompt tokens llama-server computed and took from its cache |
| Answers | `--answers` | 50 questions with one right answer each, one at a time: 30 short ones, and 20 about one line of a register of about 3,000 tokens. Temperature 0, at most 48 tokens a reply | Each reply's text, and whether it holds the expected answer as a word of its own |

Both parts turn thinking off where the chat template takes
`enable_thinking`. The turns part sends each earlier reply back without
its reasoning, as the chat page does, and reads llama-server's
`timings` for the prompt's tokens. The register lists 120 invented
parcels, each with a place, a weight and a shelf, and each of the 20
questions asks for one parcel's weight or shelf. The answers aren't
streamed.

`--label NAME` gives the run a name for the service's settings, such as
`q8_0 cache`, which the tables put beside the computer. `bench table`
compares each answers part with the first run in its list on the same
computer with the same model: how many replies have the same text, and
how many are right or wrong alike.

The minute of audio is `samples/jfk.wav` from the whisper.cpp source
archive that [pins/engines.tsv](../pins/engines.tsv) pins: 11 seconds of
speech, 16 kHz mono, repeated from its start and cut to exactly 60
seconds. The file records the SHA-256 of the sample and of the minute.

Each run's file holds the service's version, and from the package's
`build-info.json` the commit, the target and the engines' tags and
commits. It holds the machine's instance type, OS release, kernel,
processor, memory and GPUs with NVIDIA's driver, each model's files by
path, size and SHA-256, every setting, and every request's own numbers.

## Run it yourself

You need 6529 AI installed and running, a model registry its config
names, which the release packages' configs do, and a Rust toolchain.
`bench` is in this repository's command line and in no published
package yet, so you build it:

1. Build the command line from this repository:

   ```bash
   cargo build --release --locked -p ai-cli
   ```

2. Fetch the sample, and check it against the hash in
   `pins/engines.tsv`:

   ```bash
   curl -fsSL -o whisper.tar.gz https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/d1be6fde11ac6e0407606b4e42fe72d34add8037
   echo "645445da884df6dbd52b30f82d7be7c01d1767c938714e477e786b88d529e9f4  whisper.tar.gz" | sha256sum -c
   tar -xzf whisper.tar.gz --wildcards '*/samples/jfk.wav' --strip-components 2
   ```

3. Run the suite. On Linux, as root, with the package's data folder:

   ```bash
   sudo target/release/6529-ai-cli --data /var/lib/6529-ai bench --audio jfk.wav --build-info /opt/6529-ai/build-info.json
   ```

   It prints a line per level as it goes, and at the end the tables
   below for this run and the file's name, such as
   `bench-c8i.xlarge-2026-11-29.json`. A part that can't run is in the
   file's `skipped` list with the reason, such as "the VM offer isn't
   running". Sessions need the sandbox helper and the VM offer on
   ([install/linux.md](install/linux.md)).

4. Print your run's tables beside the published runs':

   ```bash
   target/release/6529-ai-cli bench table docs/benchmarks/*.json bench-*.json
   ```

`6529-ai-cli --help` lists the options: other models, other numbers of
streams, `--tokens`, `--sessions`, and `--skip` for a part. A run with
other options is a different suite, and the file says so in `settings`.

[deploy/aws/bench.sh](../deploy/aws/bench.sh) does all of this on a fresh
Ubuntu machine. It builds the command line, checks the release list's
signature, and installs a published release from 6529.io once the
package matches the list's SHA-256. Then it turns on the sandbox helper
and the VM offer, fetches the sample and runs the suite.
