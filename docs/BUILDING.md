# Building and running 6529 AI

You build the service and the command line from source with Cargo, and
the engines from their pinned sources. A config then names the engines,
the models to serve and the offers, and the service runs on Linux, on
Windows and on a Mac. A full install on one AWS instance is one script,
[deploy/aws/bootstrap.sh](../deploy/aws/bootstrap.sh).

To install 6529 AI without building it, use a package: the guides under
[install/](install/) have one for each system. The packages are built
from the same pinned sources ([deploy/release/README.md](../deploy/release/README.md)).

## Where it has been built and run

- The workspace builds, and every test passes, on Windows Server 2025
  with Rust 1.96.0 and the MSVC toolchain. The service has run there with
  the internet access offer on, and turned it off and on through the
  page and through `curl`.
- The service has run on Ubuntu 24.04 on AWS, built by
  [bootstrap.sh](../deploy/aws/bootstrap.sh), with all five offers on
  instances with no GPU: on x86_64, and on arm64 on Graviton. On GPU
  instances it ran with the engines built with CUDA, on one L40S, 8
  H100s and 8 A100s.
- On an EC2 Mac with an Apple M2, macOS 15.8.2,
  [bootstrap-mac.sh](../deploy/aws/bootstrap-mac.sh) built the engines
  with Metal in 3 minutes, and 6529-ai in 1 minute 27 seconds. The
  service served a model on the M2's GPU.
- [deploy/release/](../deploy/release/README.md) built the release
  candidates of every package. The Windows one built on Windows Server
  2025, with the engines for the CPU and for Vulkan. The Linux ones built
  on Ubuntu 22.04, on x86_64 with and without CUDA and on arm64, and the
  macOS one on that EC2 Mac. That README says where each package was
  installed and tested.

The VM and hosting offers need Linux, macOS or Windows: gVisor and
Firecracker run on Linux, a Mac runs a Linux VM per session on Apple's
Virtualization framework, and Windows one through OpenVMM (see
[ARCHITECTURE.md](ARCHITECTURE.md#openvmm)). On a Mac and on Windows a
build from `cargo build` lacks the VM runner or `openvmm.exe`, so either
offer fails at start and names the file it lacks. Each downloads the
Linux guest the first time it starts, as
[ARCHITECTURE.md](ARCHITECTURE.md#the-linux-guest) says. On
another system it fails with "Sandboxes run on Linux, macOS and Windows;
this system runs none." The session routes answer HTTP 501 with it. Inference, IPFS and internet access have no
operating-system check. Built from source on Windows, the service has
run with internet access, and with inference from stand-in engines it
reached by `url`; no engine or Kubo built from source has run there. The
signed installer, which carries them, ran llama-server and Kubo on
Windows Server 2025, as [install/windows.md](install/windows.md) says.

## Prerequisites

- Rust through rustup. [rust-toolchain.toml](../rust-toolchain.toml)
  pins Rust 1.96.0 with rustfmt and clippy. `rustup toolchain install
  1.96.0` installs it, as bootstrap.sh does.
- A C compiler, because the build compiles SQLite, the `ring` crate and
  AWS-LC (`aws-lc-sys`, through libp2p's QUIC transport) from C. On
  Windows that is Microsoft's C++ build tools, which the Rust MSVC
  toolchain uses. On Ubuntu it is `build-essential`. The Windows machine
  the build ran on also had CMake on its PATH, so a build there without
  CMake is untested.
- Git, to get the source.
- For the engines, on Linux and macOS: CMake and Ninja, on macOS from
  Homebrew, and on Linux for GPUs the NVIDIA driver and the CUDA toolkit
  with `nvcc`. whisper-server needs ffmpeg.
- For the VM and hosting offers, on Linux only: gVisor's `runsc`, or
  Firecracker with KVM and a guest kernel and image, and iproute2,
  nftables, and e2fsprogs 1.43 or later. Root runs them: the service
  itself, or the sandbox helper, `6529-ai sandbox-helper`, when the
  offer's `helper`, or the environment variable `AI_6529_SANDBOX_HELPER`,
  names its socket. The Linux packages carry runsc and
  run it through the helper.
- For the IPFS offer: Kubo's `ipfs` program, a release that reads
  `API.Authorizations`, such as 0.43.1, which
  [pins/binaries.tsv](../pins/binaries.tsv) names. The service stops a
  Kubo that answers its RPC API without the service's secret.

## Build the service and the command line

From the repository's root:

```bash
cargo build --release --locked
```

`--locked` makes Cargo use `Cargo.lock` as it is. A build that would
change the lock file fails instead. The first build downloads the crates
from crates.io. The two programs land in `target/release/`: `6529-ai`
and `6529-ai-cli`, with `.exe` on Windows. Each prints its name and the
version in `Cargo.toml`:

```text
$ target/release/6529-ai --version
6529-ai 0.1.0-rc.10
$ target/release/6529-ai-cli --version
6529-ai-cli 0.1.0-rc.10
```

`6529-ai --help` and `6529-ai-cli --help` list every flag and command.
bootstrap.sh builds only these two packages, with
`cargo build --release --locked -p ai-service -p ai-cli`.

## Build the engines

These steps are what bootstrap.sh runs on Ubuntu 24.04, for the
machine it runs on. The release packages build the same
engines on Windows, macOS and Linux for any machine of their system,
static and without OpenMP; [deploy/release/build.sh](../deploy/release/build.sh)
holds those flags, and its README the reasons.
On macOS with Apple silicon, bootstrap-mac.sh runs the same steps with
Homebrew's CMake and Ninja, and Metal in place of CUDA, as the last
steps under Build the engines say. That ran on an Apple M2.

1. Install the build tools. bootstrap.sh runs `apt-get install` with
   `build-essential cmake ninja-build pkg-config libssl-dev aria2 mdadm
   xfsprogs curl ca-certificates ffmpeg`. aria2, mdadm and xfsprogs are
   for its own downloads and disks.
2. For each engine, take the commit, the archive's URL, its SHA-256 and
   its size from [pins/engines.tsv](../pins/engines.tsv). Download the
   archive, and stop if its size or SHA-256 differs from the row.
3. Unpack it into a new folder with `tar -xzf ARCHIVE -C DIR
   --strip-components=1 --no-same-owner`. GitHub's archives leave out
   submodules, so for stable-diffusion.cpp also unpack the
   `stable-diffusion.cpp-ggml` archive into its `ggml/` folder.
4. Configure and build one target, as bootstrap.sh does:

   ```bash
   cmake -S "$src" -B "$src/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
     "${cuda_arch[@]}" "$@" >"$src/cmake.log"
   cmake --build "$src/build" --target "$target" -j "$JOBS" >"$src/build.log"
   ```

   `cuda_arch` is `-DCMAKE_CUDA_ARCHITECTURES=native` with a GPU and
   empty without one. `$@` is the engine's flags:

   | Engine | Target | Flags |
   | --- | --- | --- |
   | llama.cpp | `llama-server` | `-DGGML_CUDA=ON -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF` |
   | whisper.cpp | `whisper-server` | `-DGGML_CUDA=ON -DWHISPER_BUILD_TESTS=OFF` |
   | stable-diffusion.cpp | `sd-server` | `-DSD_CUDA=ON -DSD_CUDA_CUTLASS_PATH= -DSD_SERVER_BUILD_FRONTEND=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF` |

   Without a GPU, `GPU=none` in bootstrap.sh, each `CUDA=ON` becomes
   `OFF`. `SD_CUDA_CUTLASS_PATH` is empty because CUTLASS is a submodule
   that the pinned archive leaves out, and stable-diffusion.cpp builds
   without it. `LLAMA_USE_PREBUILT_UI=OFF` stops llama.cpp's build from
   downloading the latest web UI from Hugging Face, which no pin covers;
   llama-server then has no web UI, which the service never uses.
5. Each program is then at `$src/build/bin/<target>`. Name it in the
   config's `[engines]` table.

bootstrap.sh keeps archives in `/opt/6529-ai/cache/<name>/` and builds in
`/opt/6529-ai/src/<name>/`, and builds an engine again only when its
pinned commit changes. A failed build leaves its output in
`$src/build.log`, and bootstrap.sh stops with
`error: <name>: build failed; see <path>`.

bootstrap-mac.sh builds the same targets from the same archives, in the
same folders, with `-DGGML_METAL_EMBED_LIBRARY=ON`, which puts the Metal
shaders into the program, and these flags:

| Engine | Flags |
| --- | --- |
| llama.cpp | `-DGGML_METAL=ON -DLLAMA_BUILD_TESTS=OFF -DLLAMA_USE_PREBUILT_UI=OFF` |
| whisper.cpp | `-DGGML_METAL=ON -DWHISPER_BUILD_TESTS=OFF` |
| stable-diffusion.cpp | `-DSD_METAL=ON -DSD_SERVER_BUILD_FRONTEND=OFF -DSD_WEBP=OFF -DSD_WEBM=OFF` |

MLX isn't compiled here. `install_mlx` in `deploy/release/build.sh`
makes the app's `engines/mlx`: the Python runtime of `pins/binaries.tsv`'s
row `python-darwin-arm64`, the wheels of `pins/mlx.tsv`, each checked by
its SHA-256 and size, mlx-lm from its source in `pins/engines.tsv`, and
`deploy/release/macos/mlx/serve.py`. MLX's Metal kernels build only with
Xcode's Metal compiler, so MLX comes as its own wheels, `mlx` and
`mlx-metal`. `python -I scripts/pin_mlx.py > pins/mlx.tsv` resolves
the wheels again for the versions `pins/engines.tsv` names, and stops at
a license with GPL in it.

## Install vLLM

vLLM is built by its project, not here: it serves chat models from their
safetensors on Linux with NVIDIA GPUs, many requests at once. It needs
NVIDIA's driver 580 or later, and Python 3.12 with its venv module and
headers, which Ubuntu 24.04 has as `python3.12-venv` and
`python3.12-dev`. At a model's first start vLLM builds kernels with a C
and a C++ compiler, `build-essential`, and the CUDA compiler its wheels
carry. The Linux CUDA packages carry the
installer and the table of wheels it installs,
[pins/vllm.tsv](../pins/vllm.tsv). As root:

```bash
sudo /opt/6529-ai/share/vllm-install.sh
```

It makes a Python environment in `/opt/6529-ai/vllm` and installs the
wheels for this processor, each by its URL with pip's
`--require-hashes`. It checks that `vllm --version` gives the pinned
version. Then it adds `vllm = "/opt/6529-ai/vllm/bin/vllm"` under
`[engines]` in `/etc/6529-ai/6529-ai.toml`, and restarts the service.
From a checkout, `APP`, `CONF` and `PINS` move the environment's parent
folder, the config, empty for none, and the table, as bootstrap.sh does
on AWS:

```bash
sudo APP=/opt/6529-ai CONF="" PINS=pins/vllm.tsv deploy/release/linux/vllm-install.sh
```

Run again, it makes the environment anew only when the table's rows for
this processor changed. `apt purge` deletes the environment with the
rest of 6529 AI.

## Build the guest

Firecracker and OpenVMM sessions boot a kernel and an ext4 image of their
own, and a VM on Apple's Virtualization framework boots the same, for
64-bit ARM. 6529 publishes them as the Linux guest, which the service
downloads, and the steps here build them from source.
[deploy/guest/build.sh](../deploy/guest/build.sh) builds both from the
inputs pinned in [pins/guest.tsv](../pins/guest.tsv), for the processor of
the machine it runs on. It needs Linux on x86_64 or aarch64, root,
rustup, and on Ubuntu 24.04:

```bash
sudo apt-get install mmdebstrap debian-archive-keyring
sudo deploy/guest/build.sh OUT
```

It keeps its downloads and its Debian build root in `OUT/work`, or in
`WORK` when that is set. Each download must match its row in
pins/guest.tsv, and the script stops with `error: NAME: URL has SHA-256
...` when one doesn't. It builds `ai6529-init` with the toolchain
rust-toolchain.toml names, for `x86_64-unknown-linux-musl` or
`aarch64-unknown-linux-musl`, which it adds with rustup. On aarch64 the
kernel is `OUT/Image`, configured from Firecracker's aarch64 guest config
with the devices Apple's Virtualization framework gives a VM. On x86_64
it ends with one line for each file it made, here with OUT as
`/root/guest/out`:

```text
37574689ffd5d456f5cf12b0d05ce469e683ef52b8fa7bb6f6a5b791834a9cf4  /root/guest/out/vmlinux  27788648 bytes  matches pins/guest.tsv
651e737bb2715c7e7488a7b1ffdb3fbc11dbe8b08ce298c05535a46f8de1c893  /root/guest/out/rootfs.ext4  430964736 bytes  matches pins/guest.tsv
252f33f11858402f1e1d16f51adece03caf741f1e8c0920566477cfee3374260  /root/guest/out/6529-ai-guest-x86_64.tar.zst  75259351 bytes  matches pins/guest.tsv
```

The third file is the archive 6529 publishes: the kernel, the image and
`manifest.txt` in a tar with every owner, mode and time fixed. The build
root's zstd compresses it at level 19, with a 64 MiB window, in one
thread. The script also leaves `kernel.config`, `sources.txt`
and `copyright/`, which the source bundle takes. On two `c7i.8xlarge`
and two `c7g.8xlarge` spot instances on 23 November 2026, a build took
271 to 299 seconds, and both builds on each processor made the same
archive.

### The folder 6529 publishes

[deploy/guest/source.sh](../deploy/guest/source.sh) puts both archives
in one folder with their source, from the two OUT folders build.sh
filled, one on each processor. It needs Linux with python3 and curl, and
with `KUBO` set to a Kubo program it prints the folder's CIDs:

```bash
COMMIT=$(git rev-parse HEAD) KUBO=/opt/kubo/ipfs deploy/guest/source.sh X86_OUT ARM_OUT RELEASE
```

`COMMIT` is the commit the archives were built from, which the source's
README names. The script fetches the kernel's source and each Debian
source package from the snapshot pins/guest.tsv names, checking each
against the pinned release file's hashes
([debian_sources.py](../deploy/guest/debian_sources.py)). On 23 November
2026 it fetched 85 source packages, 276 files, in under 30 seconds on
a `c7i.8xlarge`. The folder was 711 MB, 561 MB of it source. The rows
`guest-source` and `guest-folder` in pins/guest.tsv take the CIDs and
sizes it printed; [pins/README.md](../pins/README.md) says what each
pins.

The image holds `ai6529-init`, built from this repository, so any change
to `crates/ai-guest` or `crates/ai-host` changes its hash. So does the
workspace version in `Cargo.toml`, which goes into every crate's build:
setting `0.1.0-rc.5` changed `ai6529-init`'s SHA-256 and nothing else in
the image. "differs" then
means a source other than the one the pin was recorded from, or a build
that isn't reproducible. Two c7i.metal-24xl instances, with the script,
Rust and the cargo home in different folders on each, built the same
bytes. A build from nothing took 108 seconds there, and 21 seconds with
the build root and the kernel already made.
`OUT/manifest.txt` names the compiler, e2fsprogs, Rust and every Debian
package in the image.

Firecracker on x86_64 Linux, with no `kernel` in the config and no
sandbox helper, boots the Linux guest the service downloads. To boot
your own build, put the kernel where the config's `kernel` names it, and
the image in the images folder; a session names the image by its path
there and its SHA-256. bootstrap.sh does this when the config names
Firecracker, as `host/kernels/vmlinux` and
`host/images/ai6529-guest.ext4` in the data folder.

## The config

The service reads one TOML file, named with `--config`. Without it, the
service reads `6529-ai.toml` in the data folder. The config names the
data folder, the catalog of models, the engine programs, the models to
serve, and each offer's settings. ARCHITECTURE.md's
[config section](ARCHITECTURE.md#the-config) lists the keys, and the
files in [deploy/aws/](../deploy/aws/) are working examples:

- [cpu-test.toml](../deploy/aws/cpu-test.toml) serves four small models
  from [cpu-catalog.toml](../deploy/aws/cpu-catalog.toml), turns on the
  four other offers, and joins the network;
- [6529-ai.toml](../deploy/aws/6529-ai.toml) serves the GPU demo from
  [demo-catalog.toml](../deploy/aws/demo-catalog.toml), with comments on
  its keys.

Their paths point at `/opt/6529-ai`, where bootstrap.sh installs
everything. Change them for another machine.

A config with nothing to serve is enough to start the service. This one
ran on Windows, beside an empty `catalog.toml`:

```toml
mode = "local"
data_dir = "data"
catalog = "catalog.toml"
port = 8137

[offers.internet_access]
enabled = true
listen = "127.0.0.1:3138"
```

The service checks the whole config at start, and stops with one line
that names the file and the fault, such as:

```text
2026-11-22T22:54:24.978Z ERROR ipfs.toml: offers.ipfs.storage_gb, the most the node may store in GB, must be above 0
```

A pytorch model, one that runs on its own Python code, needs no engine
program: it runs in a session of the VM offer. `pytorch_image` in
`[engines]` names the image the session boots, "pytorch" unless set.
`pytorch_timeout_secs` is the longest one request runs, 600 seconds
unless set.
[install/pytorch-models.md](install/pytorch-models.md) makes the image
and lists the model.

## Serve models from the registry

The interim registry on IPFS lists models by CID, so a model needs no
catalog entry. `[registry]` names the index's CID and the IPFS gateways
to fetch from. [pins/README.md](../pins/README.md) gives the CID of the
index under `pins/registry/`, and `6529-ai-cli registry build` prints
the CID of one it builds. This config ran on Windows, with no catalog,
against a stand-in gateway on loopback that served `pins/registry/` and
the model files by CID. A real gateway is an HTTPS URL. While the IPFS
offer runs, Kubo
fetches the files instead and pins them, when it finds the first one's
root block within 30 seconds; else the gateways send them. On AWS the
`registry-*.toml` configs under [deploy/aws/](../deploy/aws/) fetched
models of up to 182 GB from 6529's IPFS origin's HTTPS gateway this
way, as [deploy/aws/README.md](../deploy/aws/README.md) says.

```toml
mode = "local"
port = 47812
data_dir = "data"
disk_reserve_gb = 5

[registry]
index = "bafkreig6qcrimlc6go2gkqdlbjlldcckr4j7f3uuzd3z7w2zwhrcywbaoi"
gateways = ["http://127.0.0.1:47811"]
```

The page's Provider screen lists the models under Models, with Fetch,
Serve here and Stop serving. The command line does the same. The list
holds every entry of the index, those whose engine the service doesn't
run among them; here it is cut after three of its 16 rows:

```text
$ 6529-ai-cli --data data registry list --output image
index bafkreig6qcrimlc6go2gkqdlbjlldcckr4j7f3uuzd3z7w2zwhrcywbaoi

NAME                     READS>MAKES       ENGINES               LICENSE      SIZE     HERE
da3-large-1.1            image>image       pytorch               permissive   1.6 GB   -
depth-anything-v2-small  image>image       pytorch               permissive   0.1 GB   -
ernie-image-turbo        text>image        stable-diffusion.cpp  permissive   24.1 GB  -
...
$ 6529-ai-cli --data data registry fetch whisper-large-v3-turbo
checking its files
0.5 GB of 0.6 GB through the gateways: ggml-large-v3-turbo-q5_0.bin
fetched whisper-large-v3-turbo: 1 file, 0.6 GB
$ 6529-ai-cli --data data registry serve qwen3-4b-gguf
qwen3-4b-gguf is served here from now on: its files are fetched and checked, then its engine starts. 6529-ai-cli status shows how it goes.
```

The service keeps a file only when its size and SHA-256 match the
model's manifest. A model the page or the command line serves is kept in
`served.json` in the data folder and served again at every start. On
that machine, with no `[engines]`, `6529-ai-cli status` then showed the
model as failed, with the reason
`it needs [engines] llama_server in the config`. A `[[serve]]` entry
whose model the catalog lacks names a registry model too.

## Turn offers on and off

Each offer has a switch on the page's Provider screen, under Machine.
`6529-ai-cli open` signs a browser in to the page with a one-time link,
as [install/link-account.md](install/link-account.md#sign-in-to-the-page)
says. The page never takes the owner token. A switch starts or stops its
offer at once, with no restart, and
leaves the other offers as they are. Turning off an offer that serves
something asks first, and says what ends: its sessions, its pins, its
proxy access or its models.

The config gives each offer's settings, and an offer with no table in
the config starts with the defaults:

- inference starts the models in `[[serve]]`, and fails with none;
- IPFS runs `ipfs` from the PATH, with a 10 GB limit;
- internet access listens on 127.0.0.1:3128;
- VMs and hosting fail on Linux until `[offers.vm]` or `[offers.hosting]`
  names a `backend`; on a Mac and on Windows they run their own backend
  when its files are there.

The service keeps each switch's position in `offers.json` in the data
folder, and applies it over the config at every start. When both set an
offer, `offers.json` wins: the config's `enabled` decides only for an
offer nobody has switched in the page. Delete the file, or the offer's
line in it, to go back to the config. The service never writes the
config.

The switch is `POST /ai/v1/offers/{offer}` with the owner token, and the
offers are `inference`, `vm`, `hosting`, `ipfs` and `internet-access`.
It answers with the offer's state once it has stopped, started or failed,
or after 10 seconds. On Windows, with the config above:

```text
$ TOKEN=<the token in data/run/api.json>
$ curl -s -X POST -H "Authorization: Bearer $TOKEN" -d '{"enabled": false}' http://127.0.0.1:8137/ai/v1/offers/internet-access
{"offer":"internet-access","state":"off"}
$ curl -s -X POST -H "Authorization: Bearer $TOKEN" -d '{"enabled": true}' http://127.0.0.1:8137/ai/v1/offers/internet-access
{"offer":"internet-access","state":"running","detail":"the recording proxy listens on 127.0.0.1:3138"}
```

Between the first two calls, nothing listened on 127.0.0.1:3138. An app
key gets HTTP 403. A choice the service can't save answers HTTP 500, and
the offer stays as it was.

## Join the network

The `[network]` table puts the service on the 6529 AI network, without
the chain: it uses models other providers serve, and offers the models
`offer` names. `transport` says how: `tor`, the default in local mode,
reaches peers through Tor and shows them an onion address; `direct`
uses TCP and QUIC and shows them this computer's IP address. A
requester lists the providers it uses in `providers`; a computer that
only serves needs no list. Configs of this shape ran on one Windows
computer, beside the catalog of the first one's model, over direct
connections on loopback, with an earlier build whose requester named the
provider in a `bootstrap` list. The provider:

```toml
mode = "local"
data_dir = "p-data"
catalog = "catalog.toml"
port = 41101

[[serve]]
model = "qwen3-4b"
url = "http://127.0.0.1:18090"

[network]
enabled = true
name = "6529-ai-smoke"
transport = "direct"
listen = ["/ip4/127.0.0.1/tcp/45291", "/ip4/127.0.0.1/udp/45291/quic-v1"]
offer = ["qwen3-4b"]
```

The requester, which serves nothing and lists the provider in
`providers`:

```toml
mode = "local"
data_dir = "r-data"
catalog = "catalog.toml"
port = 41102

[network]
enabled = true
name = "6529-ai-smoke"
transport = "direct"
providers = ["/ip4/127.0.0.1/udp/45291/quic-v1"]
```

1. Start the provider. Its log names its peer ID and each address it
   listens on, as `network: listening on <address>/p2p/<peer ID>`. A
   requester lists one of those addresses in `providers`, with its
   `/p2p/<peer ID>` or without it. `6529-ai-cli --data p-data network`
   prints the entry other computers list it with, but leaves out
   loopback addresses, so for this config it says the computer listens
   on loopback only.
2. Link the provider's serving key to your account on the Keys screen.
   Until you do, its log says `the network: not serving: no signed
   authorization lists this computer's serving key: link it on the Keys
   screen`. Within 15 seconds of the signature it says `the network:
   offering 1 of 1 models for <your account>`. On a test machine with no
   wallet, `6529-ai-cli --data p-data account link-test-wallet FILE`
   links it to a test account whose secret, 64 hex digits, is in FILE.
   Use a throwaway account that holds nothing. The command needs a CLI
   built with `cargo build --release --locked -p ai-cli --features
   test-wallet`.
3. Start the requester. Its `/v1/models` lists the model as
   `qwen3-4b@<8 hex>` with `owned_by` `network`, and chat lists it with
   "(on another computer)" after the name.
4. The Provider screen's Network section, on either computer, shows the
   peers, the providers on the list with each one's state and round
   trip, the models and the counts of requests. It adds and removes
   providers too, with no restart.

`offer` names models from `[[serve]]`, from the catalog or the registry,
of any modality: a chat model also answers `/v1/completions`, and an
embeddings, image or speech-to-text model its own route. With a
`[registry]`, it can name a registry model served from the page.
`offer = ["*"]` offers every model the computer serves, upstreams
included. A registry model goes on the network under its manifest's
SHA-256, so every provider that serves it from the same index offers
one model.

On a second Windows run of this kind, the provider served a chat, an
embeddings, an image and a speech model from one stand-in program with
`offer = ["*"]`. `6529-ai-cli --data r-data network` on the requester
then printed:

```text
4 models from other providers
ID                        MODALITY        PROVIDERS
standin-chat@3b0bdd34     chat            1
standin-embed@627a4f96    embeddings      1
standin-image@33c6fd4c    image           1
standin-whisper@03b96702  speech-to-text  1
```

On separate computers with `transport = "direct"`, leave `listen` out. A
computer that offers a model, or lists `offers`, then listens on TCP and
UDP port 4529 on every IPv4 address, and the firewall must let both in.
List the provider in each requester's `providers`, at an address the
requester can reach. Behind NAT, forward both ports to the provider, and
name the address others reach in `announce`: a provider's document gives
the addresses it listens on unless `announce` names others. Every
computer on one network uses the same `name`.

An entry in `providers` is one contact address, or a table shaped as the
chain's provider record: `contact`, 1 to 3 addresses, and `account`, the
wallet address the provider's document must carry.

```toml
[[network.providers]]
contact = ["/onion3/<the provider's onion address>:4529"]
account = "0x<the provider's account>"
```

A requester dials each listed provider at its contact addresses only,
and takes its document when the document names the peer that answered
and, with `account`, that account. Seven AWS instances in two regions
formed one network with an earlier build, which passed documents
between peers in place of the list. "The network run" in
[deploy/aws/README.md](../deploy/aws/README.md) has the results. None of
them was behind NAT, and each served for a test account of its own.

A second computer of the same account is added on the Keys screen of the
first, with its join code. The new authorization stays on the first
computer, and its provider document carries it, so the second computer
lists the first in `providers`. It serves once it has fetched the first
one's document, which it asks for as soon as it connects.

A computer gives its Kubo only the public addresses in other providers'
documents. Computers that reach each other's Kubo on private addresses,
on one home network or in one cloud's network, need
`dial_private_addrs = true` in `[network]`, as the AWS configs set. The
contact addresses in `providers` are dialed as listed either way.

Requests are free, and a provider serves anyone on the network unless its
config limits them. `allow_accounts`, `deny_accounts`, `allow_peers`,
`deny_peers` and `require_account` choose whom, and `max_concurrent`,
`max_concurrent_each` and `requests_per_minute` how much. A session
that another computer starts here runs as user and group 1000, unless
`session_uids` lists others, and its requester keeps at most
`checkpoint_mb_each` of checkpoints here, 8,192 MiB unless set. The
specification's section 4.6 has the rules, and SECURITY.md what a
provider and a requester learn about each other.

To make the other offers on the network, list them in `offers`:

```toml
[network]
enabled = true
offers = ["vm", "hosting", "ipfs", "internet-access"]
```

The provider document names each one while it runs on this computer,
under the same authorization as the models. Others then start sessions
here, check this computer's pins, and send their sessions' connections
out through its proxy, under the same lists and limits. On AWS a
requester started a Firecracker session on a provider with this list,
and forwarded a port to it. It checked a pin there, and sent a gVisor
session's traffic out through its proxy.
[deploy/aws/README.md](../deploy/aws/README.md) has the results under
"The network run". `firecracker-test.toml` and `registry-cpu.toml` list
all four.

### Over Tor

On `tor`, the default in local mode, a computer needs no open port and no
`listen`. A provider that offers anything runs an onion service, and
others reach it through Tor. These two configs ran on one Windows
computer, beside a catalog with one chat model that a stand-in program
on loopback served. The provider:

```toml
mode = "local"
data_dir = "p-data"
catalog = "catalog.toml"
port = 41201

[[serve]]
model = "standin-chat"
url = "http://127.0.0.1:18191"

[network]
enabled = true
name = "6529-ai-tor-run"
offer = ["standin-chat"]
```

Its log names its onion address at start, and says when Tor connects:

```text
network: listening on /onion3/<56 letters and digits>:4529/p2p/<peer ID>
network: Tor connected in 116.5 s
```

`6529-ai-cli --data p-data network` prints the same address in the entry
for other computers, after the line `transport tor: peers see Tor, never
this computer's IP address`. The requester lists it in `providers`. The
onion address alone is enough: Tor checks the onion service's key, and
libp2p's handshake gives the peer ID.

```toml
mode = "local"
data_dir = "r-data"
catalog = "catalog.toml"
port = 41202

[network]
enabled = true
name = "6529-ai-tor-run"
providers = ["/onion3/<the provider's onion address>:4529"]
```

That run used an earlier build, whose requester named the provider in a
`bootstrap` list, with its peer ID. On that run, the provider's Tor
connected in 116.5 s, while three other
Tor clients started on the same computer, and its onion service's
descriptor reached the directories 55 s later. The requester's Tor
connected in 12.1 s, and it reached the provider 52 s after that. The
first chat request took 10.3 s to its first token, and the next five 2.3
to 3.7 s. Arti keeps the directory, its guards and the onion service's
key in `tor/` in the data folder, so the onion address stays the same at
the next start. Both started again on the same folders: the provider
had the same address, and the requester reached it 44 s after its Tor
connected. Five requests took 2.0 to 2.8 s to their first token, and
`6529-ai-cli --data r-data network` showed a round trip of 759 ms to the
provider, which shows no address for the requester.

On `tor` the config refuses `listen`, `announce`, and a provider in
`providers` whose contact gives no onion address. `allow_direct = true`
lets this computer dial a provider whose contact gives no onion address;
that provider then sees its IP address. Where Tor is blocked, a computer on `tor` reaches no peer:
bridges are not built.

## Run on Linux

```bash
target/release/6529-ai --config 6529-ai.toml
```

The service logs to stderr. `AI_6529_LOG` sets the level: error, warn,
info or debug, and info unless set. It stops on Ctrl-C or SIGTERM: it
ends every session, takes down the sessions' network, and stops the
proxy, Kubo and the engines.

With inference, IPFS or internet access alone, any user can run it. The
VM and hosting offers make network namespaces, a firewall and loop
mounts, so the service runs as root while either is on, and so do the
engines and Kubo it starts. bootstrap.sh writes a systemd unit,
`/etc/systemd/system/6529-ai.service`, with `User=root` in that case and
`User=ai` otherwise.

`privileged_prefix` in `[offers.vm]` runs the root commands through a
prefix such as `["sudo", "-n"]` instead. The AWS setup runs as root, and
no test runs the offers through a prefix. Restoring a checkpoint sets
file owners from inside the service's own process, which needs root, so
a restore fails without it.

A session boots an image from the images folder, `host/images/` in the
data folder unless `images_dir` names another: an unpacked root
filesystem for gVisor, an ext4 file for Firecracker. bootstrap.sh makes
a busybox image there for gVisor's smoke test, in `make_test_image`, and
the Firecracker guest in `make_guest_image`.

Firecracker also needs `/dev/kvm`, which the service checks before the
offer starts, and runs one `firecracker` process per session. The
config's `firecracker` names the program, `/usr/local/bin/firecracker`
unless set, and `kernel` the guest kernel. Put Firecracker's `jailer`,
from the same release archive, beside it as `jailer`, or name it with
`jailer`. Run as root, or through the sandbox helper, with cgroup v2,
the service starts each `firecracker` through it. Otherwise each runs as
the service's user, if
[`firecracker_jailer`](ARCHITECTURE.md#firecrackers-jailer) allows
that.

## Run on Windows

From PowerShell, in the repository's root:

```powershell
.\target\release\6529-ai.exe --config C:\path\to\6529-ai.toml
```

The service stops on Ctrl-C, Ctrl-Break, closing the console window, or
Windows shutting down.

On Windows:

- The data folder is `%LOCALAPPDATA%\6529-ai` unless the config's
  `data_dir` or `AI_6529_DATA` names another.
- `run\api.json`, which holds the owner token, takes the data folder's
  permissions. On Unix the service makes it readable by its owner only,
  and on Windows it does not.
- With `[guard] low_priority = true`, the service runs PowerShell to set
  its own priority class to below normal.
- The IPFS offer looks for `ipfs.exe` on the PATH, or where `kubo` says.
  A build from source has run it on Windows only against the stand-in
  `ipfs` in the tests; the installer's own Kubo ran in its release tests.

## Use the command line

`6529-ai-cli` finds the service through `run/api.json` in the data
folder: `--data DIR`, else `AI_6529_DATA`, else the platform's folder. It
does not read the config, so give `--data` when the config sets
`data_dir`. On the Windows run above, from the config's folder:

```text
$ 6529-ai-cli --data data keys create test-app --models qwen3-4b --days 7
key 1  test-app
  6529ai_<the key>
expires 2026-11-20 09:12:16 UTC. It is shown only now: keep it somewhere safe.
$ 6529-ai-cli --data data keys list
ID  NAME      MODELS    EXPIRES (UTC)        STATE
1   test-app  qwen3-4b  2026-11-20 09:12:16  live
```

When the service is not running, every command but `probe` fails and
exits 1:

```text
$ 6529-ai-cli --data nowhere status
6529-ai-cli: cannot read nowhere\run\api.json: The system cannot find the path specified. (os error 3); is 6529-ai running?
```

`probe` reads the machine without the service.

`open` asks the service for a one-time link that signs a browser in to
the page, prints it, and opens it in the default browser; `open --print`
only prints it. [install/link-account.md](install/link-account.md) says
what the page does then.
