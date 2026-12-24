# 6529 AI

6529 AI runs AI models on your own computer and gives AI agents
sandboxes to work in. Computers in the 6529 network can serve models
and compute to each other directly or over Tor. You can run a model
locally without connecting to the 6529 chain.

## The network

You can offer spare GPUs and CPUs to other computers in the network.
A provider signs a receipt for the part of a reply it served. The
computer that requested the reply keeps the receipt.

The 6529 chain records providers, serving keys and model entries.
The service connects to a validator only if you enable `[chain]` in
the config. It reads those records and lists the chain's model entries
at `GET /ai/v1/chain/models`. It gets its own model list from IPFS.

The CLI and the management API draft `PROVIDER_REGISTER`,
`PROVIDER_UPDATE`, `SERVING_GRANT` and `MODEL_REGISTER` for your wallet
to sign. You can also keep a wallet in the service. It encrypts the
key under a passphrase in the data folder. You can then register the
computer from **Network** and see the wallet's balance in $fake6529,
a test currency with no monetary value.

A provider can set prices in `[network]`. For a priced request, the
buyer needs an open payment channel with that provider. The buyer
signs vouchers for a running total. The provider can claim the amount
on the latest voucher, less any amount already paid. Both parties can
sign a close to settle the channel.

On 24 December 2026, at finalized height 112,527, the 6529 chain
supported `CHANNEL_OPEN`, `CHANNEL_CLAIM` and `CHANNEL_CLOSE_COOP`
under [Rule Set 19](https://github.com/6529-Collections/6529-validator/blob/bd0c6069bf03b4440a83034741d14a91654fd318/docs/rule-19-operations.md).
The service refuses to open a channel if the connected validator
omits `CHANNEL_OPEN` from `GET /v1/ops`. The check at height 112,527
read that list without making a payment.

The [6529 AI specification](docs/specification.md#3-on-chain-objects)
also describes planned work, including challenges to a provider's
receipts.

## What works today

### Models on your own computer

One service serves chat, code, vision, images, speech to text, text to
speech and embeddings. Apps reach it through an OpenAI-compatible API on
127.0.0.1, and you chat with it in your browser, which can read a reply
aloud. The models run in llama.cpp,
whisper.cpp and stable-diffusion.cpp, on the GPU through Metal, CUDA or
Vulkan, or on the CPU. On a Mac with Apple silicon and macOS 14 or
later, chat models in MLX's format run in MLX, which the Mac app carries.
On Linux with NVIDIA GPUs, chat models in safetensors can also run in
vLLM, which installs separately.

With a model on your computer and no tool turned on, a prompt goes to the
model's engine on your computer and nowhere else. A model on another
provider, or from a company whose API key you add, gets your prompts too.

### Sandboxes for AI agents

Agents get sessions of their own to work in, on all three systems:

- on Linux, a Firecracker microVM or a gVisor sandbox;
- on a Mac or Windows, a Linux VM for each session.

On Linux, Firecracker runs under its jailer where the host allows it: in
a chroot, as a user of its own. Later sessions of an image start from a
snapshot of a booted guest. A session there can start from a container
image named by its digest, such as one of Docker Hub's. 6529 AI pulls it
through a proxy that refuses addresses that aren't public, checks every
layer against the digest, and makes gVisor's root folder or
Firecracker's image of it. A session can save checkpoints. It can also
sleep with its memory and wake where it left off: on Linux, and on a Mac
with macOS 14 or later while its screen is unlocked. Where the config
allows it, a gVisor session can have a whole NVIDIA GPU, through
gVisor's nvproxy.

A session's one way out is the egress proxy. Getting out another way
needs a bug in gVisor, in Firecracker or KVM, or in the VM runner and the
hypervisor on a Mac or Windows. [Limits](#limits) gives what an escape
from each one reaches.

### What a session sends out

Everything a session sends to the internet goes through the egress proxy.
By default it refuses addresses that aren't public, and port 25. A
provider's `[offers.internet_access.policy]` can change both.

The proxy records each request, refused ones too, until the session's
records reach their size limit. Past it, the proxy refuses the session's
requests without recording them. Each record carries the SHA-256 of the
one before it, so changing or removing a record in the middle breaks the
chain. A file cut short, or a changed last record, still checks on its
own. Only the head taken before the change shows it: the number of
records and the last one's SHA-256, which the session's own record keeps
when the session ends. The records are neither signed nor published, and
the provider who keeps them can rewrite a whole file and its chain.

### Tools, and apps that use them

The chat page's models can read web pages, search, work in a folder you
pick and run code in a session. Each tool is off until you turn it on.
Apps on your computer that speak the Model Context Protocol (MCP), such as
Claude Code, can use the same tools through 6529 AI's MCP server, and
the chat page can use your own MCP servers.

A write, a delete or a run of code waits until you approve it on the
page, unless you let that tool run for that app from then on. Each tool
you turn on sends what the model asks of it. A site gets the page's
address, the search company whose key you added gets the query, and an
MCP server gets its call's arguments.

### Computers serving each other

Computers that run 6529 AI can serve each other. The page's Network
section, under Provider, sets how this computer takes part:

- whether it uses other providers' models, and whether it serves its
  own;
- whether it connects through Tor or directly;
- which of its models it offers, and whom it serves: anyone, accounts
  that prove themselves, or a list of accounts;
- the providers it uses, each with its state and round trip. You add
  one by its contact address, and remove one, with no restart.

Each change that shows this computer to more of the network asks first,
and says what the other side sees. Chat marks a model that another
computer serves "(on another computer)". The config's `[network]` holds
the same settings, and the page's choices win over it. Models come by
name from a registry on IPFS, and the service keeps a file only when its
size and SHA-256 match the registry's. On 5 December 2026, on three AWS
instances in two regions, set up through the page's routes, a reply went
on from the second provider when the first was killed mid-stream.

The network has these limits today:

- A provider can serve a model for free. If the provider sets a price
  and the requester has no channel, the provider refuses the request.
  The requester tries its next provider. The provider list comes from the config and
  the page, and with `[chain]` on, from the 6529 chain's provider
  records too. On 5 December 2026, a build with `[chain]` on listed
  provider 1 from the chain, reached it over Tor and got an embedding.
- A provider reads every prompt it serves, and nothing checks that its
  reply came from the model it names. In the design, receipts and
  audits on the 6529 chain check this, and neither is built.

### The fit check

Before a model starts, the fit check adds up its files and the memory
its engine holds beside them, such as a chat model's KV cache. It
compares the sum with what this computer can give models, and holds back
a model that doesn't fit, with the numbers. On a Mac with 16 GB, in
`0.1.0-rc.7`'s release test, it held back `sdxl-base-1.0`. It said:
"with their working memory it and qwen3-0.6b need about 12.3 GB
together, and this Mac has about 11.5 GB for models". The figures are
estimates, from the flags the service passes the engine and the model
file's headers.

### Updates

6529 AI updates itself from 6529's signed release list. Linux archives
require a manual update. The updater installs a release only when:

- both signatures on the list match the keys built into the updater;
- the list is no older than the last one it held;
- the file's size and SHA-256 match.

On Windows and the Mac it also checks the code signature. When a new
release doesn't answer within 10 minutes of its install, the updater goes
back to the one before, where the list allows it.

6529 signs the list with two keys in AWS KMS. Starting with
`0.1.0-rc.12`, 6529 AI requires the ECDSA and ML-DSA-87 signatures.
In `0.1.0-rc.11`, it checks the second signature and logs the result,
but accepts the list with the first signature alone. The builds are
not reproducible. A valid signature identifies the publisher. It
cannot tell you how the package was built.

## Screenshot

![The chat page: Qwen3-4B on an AWS c7i.8xlarge with no GPU answers a request for a Python function, at 34.7 tokens a second](docs/images/chat.png)

Qwen3-4B, a 2.5 GB model, on 29 November 2026 on an AWS `c7i.8xlarge`
with 32 vCPUs and no GPU, through an SSM port forward to the instance's
127.0.0.1. The
screenshot came from a test instance set up by
[deploy/aws/bootstrap.sh](deploy/aws/bootstrap.sh) with no account
linked.

## Status

6529 AI is available as a test release. It has had no security audit.
The VM and hosting offers run other people's code on your machine, so read
[SECURITY.md](SECURITY.md#known-limits) before you offer a machine to
anyone.

## Download

[6529.io/ai](https://6529.io/ai) lists the current packages, their
sizes and their release notes. The signed release list includes each
file's SHA-256. These are the packages, sizes and test machines for
`0.1.0-rc.11`.

| System | Package | Models run on | Sessions run in | Where `0.1.0-rc.11` ran |
| --- | --- | --- | --- | --- |
| macOS 13.3 or later, Apple silicon | `.dmg`, 265 MB, signed and notarized | The GPU, through Metal | A Linux VM, through Apple's Virtualization framework | EC2 `mac2.metal`, an M1 with 16 GB, macOS 15.8.3 |
| Windows 10 1809, Windows Server 2019 or later, x64 | Setup `.exe`, 101 MB, signed | The CPU, or the GPU through Vulkan, which no test has run | A Linux VM, through OpenVMM | EC2 `c8i.xlarge`, Windows Server 2025 with nested virtualization, no GPU |
| Linux on x86_64 or 64-bit ARM, glibc 2.34 or later, systemd | `.deb` and `.tar.gz`, 92 to 146 MB; with CUDA 1.03 to 1.26 GB | The CPU, or an NVIDIA GPU through CUDA 12.9 | gVisor, through the sandbox helper; Firecracker on x86_64 with KVM | EC2 with Ubuntu 24.04 and 22.04: `c8i` and `c7g`, and an NVIDIA L4 on `g6.xlarge` and a T4G on `g5g.xlarge` |

On 7 December 2026 a fresh install of `0.1.0-rc.11` on each of these
served `qwen3-0.6b` from the registry, which answered a chat. A session
ran on each system: in gVisor on the arm64 `.deb`, in Firecracker with
the x86_64 `.tar.gz`'s programs, and in a Linux VM from the Mac's signed
disk image and from the Windows installer. The update from
`0.1.0-rc.10` installed on Linux, the Mac and Windows. With `[chain]`
on, the amd64 `.deb` made a chain wallet and refused to open a payment
channel. Rule Set 12, in force on that date, had no channels. Two
Linux computers on this release and one on `0.1.0-rc.10` served each other over the
network, each reply with a signed receipt. A provider among them that
set a price refused a request with no channel, and the next provider
served it. No package has run on Windows 10 or 11, on a
GPU on Windows, on a Mac older than macOS 15.8, or on a Linux other
than Ubuntu.
[deploy/release/README.md](deploy/release/README.md#the-packages-tests)
has every test of every package. The guides for each system are in
[docs/install/](docs/install/getting-started.md).

[CHANGELOG.md](CHANGELOG.md) lists what each release changed, and where
each change of `0.1.0-rc.11` ran in its release test.

## Limits

- The VM and hosting offers run other people's code. On Linux the
  sandbox helper runs sessions with root's rights, so a gVisor escape is
  root on the host. Under its jailer, a Firecracker escape is a process
  with no capabilities, running as the VM's own user, and a flaw in KVM,
  or in a kernel call Firecracker's filters allow, still reaches the
  host. On a Mac or Windows an escape has the rights of the user 6529 AI
  runs as.
- A provider on the network reads every prompt it serves, and can
  answer from any model.
- The egress records are not signed, and whoever keeps them can rewrite
  them.
- The fit check's numbers are estimates, from the engine's flags and
  the model file's headers, so a model it lets through can still run
  short of memory.
- This client has no commands for provider bonds or requests for bids.
  Nobody signs the index of the model registry on IPFS.
- The updater trusts the publisher keys in `crates/ai-releases`.
  A change to those keys reaches each subsequent build.

[SECURITY.md](SECURITY.md#known-limits) has the full list, and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#not-built) every part that
isn't built.

## How it works

```mermaid
flowchart LR
  page["Chat page, apps, agents"] -->|"OpenAI API on 127.0.0.1"| svc["6529-ai service"]
  svc --> engines["Engines: llama.cpp, whisper.cpp, stable-diffusion.cpp, MLX, vLLM"]
  svc --> sessions["Sessions: gVisor, Firecracker, Linux VMs"]
  sessions --> egress["Egress proxy, chained records"]
  egress --> internet(("Internet"))
  svc --> kubo["Kubo, for IPFS"]
  svc <-->|"Tor, or QUIC and TCP"| peers["Other providers"]
```

- One service, `6529-ai`, reads the machine, says which of five offers
  it suits, and runs the ones you turn on: inference, VMs, hosting,
  IPFS and internet access. `6529-ai-cli probe` prints what it found.
- The engines are separate programs that the service starts, watches
  and reaches over loopback. It links none of their code.
- The commands that need root are planned in `ai-host`: the network,
  mount and cgroup steps in its `privileged` module, and runsc's and
  the jailer's command lines in `gvisor.rs` and `jailer.rs`. `runner.rs`
  runs them. In the Linux packages that happens in the sandbox helper,
  which runs only the commands it planned; on the AWS setup the service
  itself runs as root while the VM or hosting offer is on.
- Engine sources and the programs the offers run are pinned by SHA-256
  and size in [pins/](pins/README.md), and model files are checked
  against the registry's SHA-256 and size. Nothing is used until both
  match.
- The workspace forbids `unsafe` code, and each dependency is pinned in
  `Cargo.lock` and checked by `cargo deny`.

## Documentation

| Read | To |
| --- | --- |
| [Getting started](docs/install/getting-started.md) | Install, sign in, fetch a model that fits, and chat |
| [Install guides](docs/install/) | Windows, macOS and Linux; tools in the chat page, closed models, LoRAs, IPFS, the network and privacy |
| [Architecture](docs/ARCHITECTURE.md) | The processes, each crate, a request's path, and the trust model |
| [Specification](docs/specification.md) | What 6529 AI does, with what is built marked |
| [Building](docs/BUILDING.md) | Build the service and the engines, the config, and each platform |
| [Testing](docs/TESTING.md) | Every test suite, what it covers and how to run it |
| [Updates](docs/updates.md) | The signed release list and the updater |
| [Benchmarks](docs/benchmarks.md) | The benchmark suite, and its results on AWS machines |
| [Reviewing](REVIEWING.md) | Review the code, its tests and its claims, in order |
| [Security](SECURITY.md) | Report a vulnerability, and every known limit |
| [All documentation](docs/README.md) | Every page, and which one takes precedence when two disagree |

## Build and test

You need Rust through rustup (`rust-toolchain.toml` pins 1.96.0), a C
compiler, Git and Python 3; [BUILDING.md](docs/BUILDING.md#prerequisites)
says what each system needs.

```bash
git clone https://github.com/6529-Collections/6529-ai.git && cd 6529-ai
cargo build --release --locked
cargo test --workspace --locked
target/release/6529-ai-cli probe
```

The build puts the service and the command line in `target/release/`:
`6529-ai` and `6529-ai-cli`, with `.exe` on Windows. On Windows, a few
tests run Unix tools such as `true`: put Git for Windows' `usr\bin`
folder on PATH before `cargo test`, as GitHub's Windows runners have it.
`probe` reads the machine and lists the offers it suits, with no service
running. CI runs the tests on Linux, Windows and
macOS. The tests that need Linux, root, a GPU or a network are in
[TESTING.md](docs/TESTING.md). To run the service, write a config and
build the engines as [BUILDING.md](docs/BUILDING.md) describes.

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) says how to report a bug and send
a change, and everyone who takes part follows the [code of
conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately, as
[SECURITY.md](SECURITY.md#report-a-vulnerability) describes.

## License

Apache License 2.0: see [LICENSE](LICENSE) and [NOTICE](NOTICE). Some
files are copied from the 6529 validator, under the same license, and
NOTICE names them. The engines, the programs the offers run and the
models are separate works under their own licenses, listed in
[pins/](pins/README.md).
