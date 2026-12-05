# Troubleshooting

6529 AI names a problem in the page, or in its log, in the words each
heading quotes, and the fix follows the heading. The service writes its
log to the terminal it runs in, or where your system's install page
says; [windows.md](windows.md), [macos.md](macos.md) and
[linux.md](linux.md) name the place.

## The page

### "Sign in to start." or "These screens need a sign-in link."

This browser isn't signed in. In a terminal on this computer, run
`6529-ai-cli open`. A sign-in lasts 7 days from its last use, or until
you sign out. A restart keeps it from `0.1.0-rc.2` on; with
`0.1.0-rc.1` a restart needs a new link.

### "That sign-in link was used already, or is more than 24 hours old."

Each link works once. Run `6529-ai-cli open` for a new one.

### "6529-ai-cli: cannot read ...run\api.json"

The service isn't running, or runs with another data folder. Start it,
or give the folder: `6529-ai-cli --data DIR open`.

### "Could not reach the API. Check that 6529 AI is running."

The page lost the service. Start it again, then reload the page and sign
in again.

## Models

### A Mac freezes when 6529 AI starts, or a model says "Not started"

Before the service starts a served model, it checks that the model fits
the memory this computer gives models, beside the models it started
before. That is the page's estimate. On a Mac it is the GPU's part of
the memory, with 5 GB kept for macOS and other apps. That comes to about
2.7 GB on an 8 GB Mac, 9.7 GB on a 16 GB Mac and 14.6 GB on a 24 GB Mac.
A model that
doesn't fit isn't started, and nothing of it downloads. It stays served,
and its row under Start and Models says **Not started**, why, and what
to do, such as "It needs about 6.6 GB, and this Mac gives models about
2.7 GB. Choose a smaller model, or start it anyway."

The service also counts what each model's engine holds beside its files
while it works. That is a chat model's context, 16,384 tokens on a Mac
with more than 12 GB, and the 2 GB an image model's engine keeps for
making an image. With that, the models served at once can take all of
the GPU's part of the memory, about 11.5 GB on a 16 GB Mac. So
`qwen3-0.6b` and `sdxl-base-1.0` don't both start on a 16 GB Mac,
though their files, 7.6 GB, fit the 9.7 GB. The row says "With their
working memory it and qwen3-0.6b need about 12.0 GB together, and this
Mac has about 11.5 GB for models. Stop another model, or start it
anyway." Started anyway, the image model runs out of GPU memory as it
makes an image.

- **Stop serving** it, or stop another model. A model left out this way
  starts once the models stopped leave room for it.
- **Start anyway** asks first: "This model needs more memory than this
  computer gives models. It may slow the computer down or freeze it."
  **Serve anyway** starts it, now and at each start after, until you
  stop serving it.

**Fetch and serve** and **Serve here** ask the same question for a model
that doesn't fit. In Terminal, `6529-ai-cli registry serve NAME`
refuses such a model, and `6529-ai-cli registry serve NAME --anyway`
serves it. A program that uses the API gets HTTP 409 with
`does_not_fit`, and serves it anyway with `"force": true`.

Releases up to `0.1.0-rc.5` start every served model at each start, and
check nothing. Deleting the app keeps the data folder, and `served.json`
in it lists the models you served. So a model too big for the Mac
freezes it again at each start and each login, after a reinstall too.
To take the models out of that list by hand:

1. If 6529 AI runs, stop it with **Stop 6529 AI** in its menu bar icon,
   or in Terminal:

   ```bash
   launchctl bootout gui/$(id -u)/io.6529.ai
   ```

   On a Mac that is short of memory, the menu and Terminal can take
   minutes to answer.
2. Delete the list:

   ```bash
   rm "$HOME/Library/Application Support/6529-ai/served.json"
   ```

   The models' files stay in the data folder, so serving one again
   downloads nothing.
3. Open 6529 AI, which starts the service again, and serve a model that
   fits this Mac's estimate.

On Windows and Linux, `served.json` is in the data folder that
[windows.md](windows.md) and [linux.md](linux.md) name.

### "No GPU: models up to about 5.5 GB run on the CPU, slowly."

The service found no NVIDIA, AMD or Apple GPU. Small models still run,
on the CPU. The models served at once can take half the memory
together. The page suggests models up to 5.5 GB, since bigger ones run
more slowly. A computer without a GPU does better using models from
other providers: [use-the-network.md](use-the-network.md).

### "Bigger than this computer's estimate of ..."

Under **Models**, a model larger than what this computer is estimated to
run says so. **Serve here** asks before it serves it, as above. The
engine has the last word: a model too big for the memory fails to
start, or runs slowly.

### "Served beside ..., it would need about ..." or a model stays "Restarting"

Each model served here has its own engine, which holds the whole model
in memory, so the models served at once must fit the estimate together.
On a Mac with 51.5 GB shared with the GPU, the estimate is about 32.9
GB. `qwen3.8-27b`, 29.5 GB, and `nemotron-3-nano-omni-30b`, 25.4 GB,
each fit, and together need about 54.9 GB. The row of the one not
served says so. Serving it asks first, and once served anyway, its
engine can't load and its row says "Restarting" again and again. Stop
serving one of them under **Models**, and the other starts.

### "The image model ran out of GPU memory. Stop other models, or try a smaller image."

The Image tab says this, with HTTP 503, when the GPU couldn't get the
memory an image needed. sd-server sometimes returns a black picture in
that case, and 6529 AI shows this message in its place. A chat or
speech model says the same with its
own name. After such a failure the engine can make nothing until it
starts again, so 6529 AI stops it 2 seconds later and starts it again by
itself after a pause of 1 second or more. Its row under **Models** says
**Restarting** with the same words, then **Starting** while the engine
loads the model, then **Serving**. "The GPU failed a task for the image
model." is the same stop for another reason, which the service's log
gives in the engine's own lines.

On a Mac, macOS lets the GPU use two thirds of the memory on a Mac with
32 GB or less, and three quarters on a larger one. Every model served
here, and every app that runs a model, shares that part. To make room:

- Stop serving the other models under **Models**, and quit apps that
  hold a model in memory, such as Ollama or LM Studio.
- Choose a smaller **Size** on the Image tab. A smaller image takes less
  memory to make.
- Serve a smaller image model. `ernie-image-turbo`, 24.1 GB, is bigger
  than the page's estimate on a Mac with 32 GB or less, and fits one with
  36 GB only alone.

From `0.1.0-rc.5` on, a Mac runs an image model's text
encoder on the CPU when the model's files are more than 85% of the GPU's
part. The encoder's weights, 7.7 GB of `ernie-image-turbo`'s 24.1 GB,
then stay out of that part. The CPU reads each new description more slowly
than the GPU would: an estimate of a few seconds, which nobody has timed.

In `0.1.0-rc.4` and earlier the Image tab said only "The API answered
500 Internal Server Error.", and every image failed until 6529 AI
started again. Restart 6529 AI after making room.

### "Can't run here", with a reason

This install has no engine for the model. Its row says why:

| Reason | Means |
| --- | --- |
| It runs on pytorch, which this service doesn't run. | No engine of 6529 AI runs that model |
| This service has no route for speech. | The model makes something no route of the API serves, such as speech or labels |
| This install has no llama.cpp program; it needs [engines] llama_server in the config. | The engine exists, but this install doesn't name its program |
| This processor can't run 6529 AI's engines, which need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5; it lacks asimddp, fphp and asimdhp. | No engine runs on this processor, as the next section says |

The API refuses to serve such a model, with HTTP 409.

### "This processor can't run models."

6529 AI's engines are built for 64-bit ARM processors with ARMv8.2's
dot-product and half-float instructions, and for x86-64 processors with
AVX2. This processor lacks some of them. **What it lacks**, under the
sentence on Start, names them as Linux does: `asimddp`, `fphp` and
`asimdhp` on ARM, `avx2`, `fma`, `f16c` and `bmi2` on x86-64. A Raspberry
Pi 4 is such a computer, and so are Intel Celeron, Pentium and Atom
processors without AVX2.

No engine starts here, so no model runs on this computer. A model served
before says the same in its row, and the API refuses to serve one with
HTTP 409. Models from other companies with your own key
([closed-models.md](closed-models.md)), models from other providers on
the network, and IPFS need no engine, and work. To run models, use
another computer, such as a Raspberry Pi 5, an AWS Graviton 2 or later,
or an x86-64 computer with AVX2. The Linux install warns about such a
processor, from `0.1.0-rc.5` on; the Windows installer
doesn't check.

### "Download failed", with a reason

The model's files didn't come. The reason is the gateway's or the
check's answer. HTTP 404 means the gateway doesn't have the file. A
SHA-256 or size that differs from the manifest means the file was wrong,
and the service kept nothing. Press **Try again**, or **Stop serving** to
drop the model. `[registry]` in the config lists the gateways the service
asks.

On Windows, `0.1.0-rc.1` fails every **Fetch and serve** on a computer
that has never visited a site under Let's Encrypt's root, ISRG Root X1,
with "error sending request for url" and HTTP 502. Windows installs that
root when a program first asks Windows to check such a site, and
`0.1.0-rc.1` read the roots Windows had already, once. Install
`0.1.0-rc.2` or later, which has Windows check each site's certificate
and so gets the root.

### "The list of models needs [registry] in the config"

This install names no registry index. `[registry]` in the config needs
`index`, the index's CID, and `gateways`, at least one IPFS gateway.

### A model stays "Fetching" at the same size

A large file downloads in parts, and the row's count moves when a part
is saved. After the last part, the service reads the whole file to check
its SHA-256, which takes a while for a file of many GB; the count stays
put meanwhile.

### A model stays "Starting: Loading the model into memory"

The engine reads the model's files into memory before it answers. The
row says how long it has taken, and on Linux how much the engine has read
from disk so far. A model about the size of the computer's memory loads
slowly from a slow disk. The engine maps the file into memory, and when
less memory is free than the file's size, it reads parts of it again and
again. On an AWS g6.xlarge with 16 GB of memory, `gemma-4-26b-a4b`, 15.6
GB, took 13 minutes to load from a disk that reads 125 MB/s, and read 21
GB from it. From the same computer's NVMe disk it loaded in 70 seconds.
Put the data folder on a faster disk, or choose a smaller model.

## IPFS

[ipfs.md](ipfs.md) says what IPFS does. Kubo writes its own log to
`logs/kubo.log` in the data folder.

### "Failed: Kubo not found: ..."

The config's `kubo` path names no program. Every package carries Kubo
and its default config names it, so this follows a config written by
hand, or a moved `/Applications` app on a Mac before the app opened
again. Open the app once, or set `kubo` under `[offers.ipfs]` to the
`ipfs` program.

### "Failed: another IPFS node (...) holds the API port, not this one (...)"

Another Kubo, such as IPFS Desktop, answers on 127.0.0.1:45001. Stop it,
or set `api_port` under `[offers.ipfs]` to a free port. 6529 AI never
uses Kubo's own ports, 5001 and 8080.

### "Failed: Kubo exited: ...; see the Kubo log"

Kubo stopped at start. `logs/kubo.log` says why. A repository from an
older Kubo needs a migration, which 6529 AI doesn't run by itself: with
IPFS off, delete the `ipfs` folder in the data folder, and turn IPFS on
again. Kubo then makes a new repository, with a new peer ID, and the
models on disk go in again.

### A model says "Kept out: Its files are not in IPFS: they need ..."

The model is bigger than the room left under the storage limit. Raise
the limit beside **Storage limit**, or remove another model. The model
goes in at the next start of IPFS, or its next fetch.

### "the pins hold ... bytes, more than a limit of ... bytes"

The new storage limit is below what the pins take. Remove a model first,
or choose a limit at least that big.

### "the pins are gone, but Kubo's garbage collection failed: ..."

The model is out of IPFS, but Kubo still holds its blocks, and hands
them to peers that ask. Press **Remove** again, or turn IPFS off and on.

### Kubo is connected to no peers, or lists no addresses

Kubo reaches the IPFS network over the internet, and lists the addresses
others reach it at once peers have seen it, within a minute or two of
its start. With no peers after that, a firewall or proxy keeps Kubo from
connecting out on TCP and UDP. Your downloads then come from the
gateways, and nobody gets your models from this computer.

## The network

### "The config lists no provider, so requests have nowhere to go."

`providers` in `[network]` is empty. Add the contact address of a
provider on the same network. `6529-ai-cli network`, run on that
computer, prints the entry to add.

### "No peer is connected yet."

The network runs, but hasn't reached a listed provider. Check that the
provider runs, that `name` in `[network]` is the same on both, that its
contact address in `providers` is right, and that its port is open to
you. On the **Network** section, the **Providers** card says why each
listed provider wasn't reached.

### "No listed provider has answered yet."

A listed provider is connected, but this computer holds no document of
it. The **Providers** card gives the reason: the provider serves
nothing yet, or its document names another peer or another account
than the list's.

### "Waiting: It serves nobody until your 6529 account is linked, below."

Serving needs your account's signature. Press **Link this computer** in
the **Your 6529 account** card: [link-account.md](link-account.md).

### "Failed: The network didn't start: cannot listen on ..."

Another program holds the port, or the network's last run still holds
it. On Windows, this computer changed its choice on the page while it
was connected to a provider. The new network couldn't listen on the UDP
address the last one held, and stayed off until 6529 AI started again.
Restart 6529 AI. If it fails at start too, another program holds the
port: close it, or name another port in `listen` in `[network]`.

### A model "(on another computer)" fails in chat

The provider refused, stopped or dropped off, and no other provider of
the model took the request. Pick another model, or try again later.

## Linking the account

### "No wallet found in this browser."

The page found no browser wallet. Open the page in the browser that has
your wallet: `6529-ai-cli open --print` prints a link to paste there.

### "This request doesn't look like a 6529 AI authorization, so it wasn't sent to your wallet."

The page's own checks refused the draft, and nothing was signed. Restart
6529 AI and try again.

### "the signature is by 0x..., not by 0x..."

The wallet that signed isn't the account's. Switch to the account's
wallet and sign again.

## What was tested

Each message above is the page's or the service's own words. On Windows
Server 2025 these showed on the page: the sign-in messages, **Download
failed** with a gateway's HTTP 404, and **Can't run here** for pytorch
models. So did **Waiting** while serving before the link, and the
network's failure to listen again after a change.

**Not started** and the question before serving come from the
service's tests, which replay Macs of 8, 16 and 24 GB with the
registry's model sizes, and from the page's tests. On an EC2 Mac with an
Apple M1, 16 GB and macOS 15.8.3, a test build of the service started
with `qwen3-coder-30b-a3b`, 18.0 GB, and `qwen3-0.6b` in `served.json`.
It left the first out, saying "it needs about 18.0 GB, and this Mac
gives models about 9.7 GB", and began to fetch the second. Serving
`gemma-4-31b` there answered HTTP 409 with `does_not_fit`. An `rm` of
that test's `served.json`, in a data folder of its own, took the list
away. Nobody has seen any of it on an 8 GB Mac, and the page's question
hasn't been clicked in a browser.

"This processor can't run models." and the install's warning come from
the page's tests, the service's and the probe's, with the `/proc/cpuinfo`
of a Raspberry Pi 4. Nobody has seen them on a Raspberry Pi 4.

"The image model ran out of GPU memory." comes from the service's tests
and the page's. In them a stand-in for sd-server prints the lines a
tester's Mac printed and answers HTTP 500, and the next image after the
restart works. Nobody has seen it on a Mac. The GPU's part of a Mac's
memory was read on a Mac mini M1 with 16 GB and macOS 15.8: Metal
reported 11,453,251,584 bytes, two thirds. The parts for larger Macs are
not measured here.

The working memory the fit check counts follows what llama-server and
sd-server logged on an EC2 Mac with an Apple M1, 16 GB and macOS 15.8.3,
and the service's tests replay those numbers. There `qwen3-0.6b` and
`sdxl-base-1.0` served together made a black 512 by 512 image with HTTP
200, as Metal refused sd-server memory to decode it; each alone made its
image. In the service's tests a stand-in for sd-server prints those
lines and answers HTTP 200, and the request gets HTTP 503 with
`out_of_memory`. A test build ran on the same Mac with a data folder of
its own. With nothing fetched yet, it held `sdxl-base-1.0` at start,
saying "about 12.3 GB". Once the file of `qwen3-0.6b` was there,
serving the image model answered HTTP 409 with "about 12.0 GB", and a
restart held it again. Served anyway, its image came back after 141
seconds with HTTP 503 and `out_of_memory`, as sd-server met
"Insufficient Memory" decoding it. With `qwen3-0.6b` stopped, the next
image came back with HTTP 200, and it wasn't black.

The Windows fetch failure of `0.1.0-rc.1` showed on two fresh Windows
Server 2025 computers on AWS. On other fresh ones, `0.1.0-rc.2`,
`0.1.0-rc.3` and `0.1.0-rc.4` each fetched and served `qwen3-0.6b` with
ISRG Root X1 in no certificate store before, and Windows had added it to
the store after. The slow load is from one run of `0.1.0-rc.1` on the
AWS g6.xlarge named above. The words **Loading the model into memory**,
with the time and the bytes read, come from the page's tests and the
service's. Nobody has watched a slow load in the page with `0.1.0-rc.2`,
`0.1.0-rc.3` or `0.1.0-rc.4`.
