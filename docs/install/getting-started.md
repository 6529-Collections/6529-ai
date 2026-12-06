# Get started on one computer

6529 AI runs open-weights AI models on your computer and gives you a chat
page for them in your browser. These steps take you from a fresh
install to your first chat, with a model running on this computer.

Everything runs on your own computer until you choose otherwise: the
6529 AI network stays off until you turn it on in the page.

## Before you start

- 6529 AI installed and running. The install pages for each system are
  [windows.md](windows.md), [macos.md](macos.md) and [linux.md](linux.md).
- Room on the disk for a model. The page shows each model's size before
  you fetch it, and the service keeps 20 GB free on that disk unless the
  config's `disk_reserve_gb` says otherwise.
- A browser on the same computer. The page answers on `127.0.0.1` only.

## 1. Open the page, signed in

In a terminal on this computer, run:

```bash
6529-ai-cli open
```

It prints a one-time link and opens it in your default browser:

```text
http://127.0.0.1:44449/login?token=<64 hex digits>
The page is at http://127.0.0.1:44449. This one-time link works once, within 24 hours.
Opened it in your browser, signed in.
```

The port is drawn once for each install, so yours differs. The top bar
then says **Signed in**. A link works once, within 24 hours, and the
sign-in lasts 7 days from its last use, or until you sign out. A
restart of the service or the computer keeps it.
`6529-ai-cli open --print` prints the link without opening a browser.
When the config sets `data_dir`, give `--data` with that folder.

If the page says **Sign in to start.**, the browser isn't signed in yet:
run the command again. [troubleshooting.md](troubleshooting.md) covers a
link that doesn't work.

## 2. Open Start

Chat opens first, and with no model it says **No model to chat with
yet.** Press **Get started**. It opens the Provider screen at **Start**,
which holds the whole first run. Its first card, **Run a model here**,
says what this computer can run, and gives a short list of models that
fit, each with **Fetch and serve**.

Two cards follow. **The 6529 AI network** says whether this computer
uses or serves models on the network, and starts on **Only this
computer**. **Your 6529 account** says what serving to others needs. A
config with `show_in_page = false` under `[network]` leaves both out.

The line under **Run a model here** says how big a model this computer
can run. It is an estimate from what the service read about the
machine:

| This computer has | The estimate |
| --- | --- |
| An NVIDIA or AMD GPU | 85% of the GPUs' memory together |
| A Mac with Apple silicon | 85% of the GPU's share of memory, or of the memory less 5 GiB if that is less: about 9.7 GB on a 16 GB Mac. The GPU's share is two thirds up to 32 GB, three quarters above |
| No GPU | 5.5 GB, or half the memory when that is less. The page says such models run slowly |

On a Mac where `sysctl iogpu.wired_limit_mb` sets the GPU's share, the
estimate uses that share.

The list holds up to five general chat models from the model registry
that fit the estimate, biggest first, each with its size and license. It
leaves out models made for one task, such as reading documents, and
models whose refusals were removed. **Models**, beside Start, lists
every model in the registry, and marks each one this install can't run
or that is bigger than the estimate.

## 3. Fetch and serve a model

Press **Fetch and serve** on a model. The service downloads its files
from the registry, checks each file's size and SHA-256 against the
model's manifest, and starts the engine for it. The row shows
**Fetching** and how much has come, and the headline says **... is
getting ready.** A model's files go into `registry/<name>/` in the data
folder.

When the engine is up, the row says **Serving** and the headline says
**... is ready.** The service keeps the choice in `served.json` and
serves the model again at every start, while it fits this computer's
memory beside the other models served.

A model that doesn't fit asks first: "This model needs more memory than
this computer gives models. It may slow the computer down or freeze
it." **Cancel** leaves it out, and **Serve anyway** serves it.

If the download fails, the row says **Download failed** with the
reason. **Try again** serves it anew, and **Stop serving** drops it.

## 4. Chat

Press **Open chat**. Pick the model at the top of the chat, type, and
press **Send**. Chats stay in this browser only. A model whose engine
isn't ready, or failed, stays out of the list until it works.

From `0.1.0-rc.10` on, the page can read replies aloud. To hear
replies, serve `chatterbox-turbo` too: find it under **Models**
and press **Fetch and serve**, or run `6529-ai-cli registry serve
chatterbox-turbo`. Each finished reply then has **Read aloud** beside
**Copy**. It reads the reply's words in English, in the model's one
voice, and leaves out code blocks and link addresses. It takes 1.0 GB
of disk.

Other programs on this computer can use the same models through the
OpenAI-compatible API at `/v1`, with an app key that you make on
**Keys**. That includes `/v1/audio/speech`, OpenAI's route for speech
from text, which answers in WAV.

## Next

These two use the network, which stays off until you turn it on in the
page:

- [use-the-network.md](use-the-network.md): use models other providers
  serve.
- [serve-and-offer.md](serve-and-offer.md): serve your models to others,
  and offer compute.

For every release:

- [closed-models.md](closed-models.md): chat with OpenAI's, Anthropic's
  or Google's models, or another OpenAI-compatible API's, with your own
  API key.
- [tools.md](tools.md): let models in Chat read web pages.
- [ipfs.md](ipfs.md): keep the models you download in IPFS and share
  them with other computers.
- [privacy.md](privacy.md): what others see, and what this computer does
  for them.

## What was tested

This flow ran on Windows Server 2025 with a fresh data folder. The page
signed in by a one-time link, and Start listed the models that fit a
machine with no GPU. **Fetch and serve** fetched `qwen3-4b-gguf` from a
stand-in IPFS gateway on loopback and started its engine. The engine was
a stand-in for llama-server that loads no model and answers with fixed
words, so no real model answered. A model the gateway lacked showed
**Download failed** with the gateway's answer. Nobody has clicked
**Fetch and serve** on macOS or Linux, or with a real llama-server on
Windows. The release tests serve registry models from a script through
the API.

`chatterbox-turbo` and `/v1/audio/speech` ran with a real llama-server
on AWS instances with Linux, Windows and macOS. In `0.1.0-rc.10`'s
release test, **Read aloud** played a reply's audio in a headless
browser on each of the three: Playwright's Chromium on Linux and on the
Mac, and Edge on Windows. The page's JavaScript tests cover the words it
reads and the pieces it asks for.
