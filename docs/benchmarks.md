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
