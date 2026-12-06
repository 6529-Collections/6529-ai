# Roadmap

After `0.1.0-rc.7`, the app's next work is in how it serves models, runs
sessions and gives models tools, as planned on 29 November 2026. None of
it is built unless its entry says so. The network and the chain have
their own plans in [specification.md](specification.md), which wins
where the two disagree.

## Serving models

- More of pytorch models. Built: a catalog's image models that make
  images from a seed, run in a gVisor session on the CPU
  ([install/pytorch-models.md](install/pytorch-models.md)). The plan:
  - a GPU for their sessions, now that a gVisor session can have one;
  - the model kept loaded between requests: each request starts Python
    and PyTorch in the session again, and one to a model of 3 small
    layers took 2.7 seconds on AWS;
  - models that take a prompt, and other outputs than images;
  - registry models on `pytorch`, which the service still refuses;
  - an image with PyTorch for VM sessions on a Mac, on Windows and in
    Firecracker.
- MLX on Macs. Built: the Mac app carries MLX and mlx-lm with a Python
  runtime, and serves a registry or catalog model whose engine is `mlx`
  on Apple silicon with macOS 14 or later
  ([install/macos.md](install/macos.md#mlx)). The plan:
  - MLX built from its pinned source, which needs Xcode's Metal compiler
    on the build Mac; the package carries MLX's own wheels today;
  - more models in MLX's format in the registry, where the benchmark
    shows them faster than their GGUF build;
  - MLX's kernels for the M5's neural accelerators, which the wheels for
    macOS 14 leave out.
- Faster answers from llama.cpp. Built: for each model, a draft model
  that the fit check counts, a KV cache type, prompt reuse
  (`--cache-reuse`), and slots sized from the room the fit check finds.
  Each is on by default only where [benchmarks.md](benchmarks.md) shows
  a gain, and `[speed]` turns each off (specification, 1.3). The plan:
  - the same runs on a Mac and on Windows, which get none of the
    defaults until then;
  - larger models with their drafts, on larger GPUs. Of the two models
    measured with a draft, only qwen3-vl-8b answered sooner;
  - a test of whether prompt reuse keeps a conversation's answers right.
    It changed the wording of every later reply in the tests;
  - an 8-bit cache for a model where it keeps the answers and a smaller
    cache buys something, such as more slots. In the tests it was slower
    on every model, and changed answers on two of three.
- Output in a given shape. The service passes a chat request's body to
  llama-server unchanged, so llama-server's own `response_format` and
  `json_schema` handling applies. No test checks it for each model. The
  plan is those tests, and a line for each model in
  [models.md](models.md).
- Tool calls for each model. Which models in the catalog call tools
  correctly through llama-server's chat templates is not tested. The plan
  is a test per model and the result in [models.md](models.md).
- `POST /v1/responses`, which the specification's endpoint table lists
  as not built.
- Images over the network. Chat sends images to a model with a vision
  file on this computer. The plan is a test that a request with an image
  reaches a provider's model on the network and back.
- Speech from text. Built: `POST /v1/audio/speech`, which llama.cpp's
  `/tts` answers, and the registry's `chatterbox-turbo`, which the chat
  page uses to read a reply aloud ([models.md](models.md)). The plan:
  - a voice from a recording of a speaker, for the models that take one,
    such as `qwen3-tts-1.7b-base`, which the service refuses today;
  - MP3 and Opus replies: the service makes WAV and bare samples;
  - speech on the network: a provider offers no text-to-speech model;
  - more languages: `chatterbox`, the multilingual model, fails each
    request in llama.cpp b12110's server.
- Request rates per app key. An app key limits the models, days and web
  origins it names, not how many requests it sends. The egress proxy
  already limits requests per minute for its clients.

## Sessions

- Sleep and wake on a Mac. Built and tested: a session slept and woke
  on an EC2 Mac at an unlocked screen
  ([sleeping-sessions.md](sleeping-sessions.md)), and a sleep at a locked
  screen is refused. The plan: a Mac's sleeping session that moves by its
  sealed copy.
- Firecracker on its own hardware. `0.1.0-rc.7` tested Firecracker only on an
  instance with nested virtualization. The plan is the same tests on a
  bare-metal instance.
- Sleeping sessions that wake on another provider.
  [sleeping-sessions.md](sleeping-sessions.md) describes it; `0.1.0-rc.7` built
  only this computer's own sessions.
- A session's image from a container image. Built on Linux: a session
  names a container image by its digest, and the service pulls it and
  makes gVisor's root folder or Firecracker's ext4 file of it
  ([install/linux.md](install/linux.md), specification.md 13.7). The
  plan:
  - images made on a Mac and on Windows, whose pull refuses today;
  - credentials for registries that refuse anonymous pulls;
  - deleting an image through the API;
  - the image's entrypoint and environment as a session's defaults.
- Storage that outlives a hosting session, with a size limit and a price
  in the hosting offer.
- A GPU in a Firecracker session through VFIO. It takes a VFIO device in
  Firecracker, which 1.18.0 lacks, an IOMMU, a whole GPU for each VM,
  the NVIDIA driver in the guest, and KVM, which bare-metal GPU instances
  have. gVisor sessions get GPUs through nvproxy.
- Sessions for chats that run code, started before a chat asks.
  Firecracker's warm pool keeps guests restored from a template paused,
  but no session is made for a chat until it runs code.

## Tools

- A code interpreter. Run code already runs Python in a session for each
  chat ([install/tools.md](install/tools.md)). The plan is files in and
  out: a file the person attaches goes into `/workspace`, and files the
  code writes come back as downloads, with images and tables shown in the
  chat.
- A browser tool: a headless browser inside a session, its traffic
  through the tools' proxy and recorded there, so a model can read pages
  that need scripts.
- Agents that keep going: a work session that sleeps and wakes on a
  schedule or an event, such as a new message, and keeps its checkpoints.
- Rules for each app key's tools: which tools it can call, which need
  approval on this computer each time, and a page listing each call from the
  proxy's records.

## Testing

"Where `0.1.0-rc.7` ran" in
[deploy/release/README.md](../deploy/release/README.md) says what `0.1.0-rc.7`'s
tests ran on and what they didn't run. Each test that didn't run is a
task for the next release.
