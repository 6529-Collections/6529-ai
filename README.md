# 6529 AI

6529 AI runs open-weights AI models on your own computer and gives AI
agents the compute they need. One service serves chat, code, vision,
images, speech to text and embeddings, through an OpenAI-compatible API
on 127.0.0.1 and a chat page in your browser. The models run in
llama.cpp, whisper.cpp and stable-diffusion.cpp, on the GPU through
Metal, CUDA or Vulkan, or on the CPU. On Linux with NVIDIA GPUs, chat
models in safetensors can run in vLLM too, an install of its own. With a
model on your computer and no tool turned on, a prompt goes to its
engine there and nowhere else. A model from another provider, or from a
company whose key you add, gets your prompts too.

Agents get sessions of their own to work in, on all three systems: a
Firecracker microVM or a gVisor sandbox on Linux, and a Linux VM for
each session on a Mac and on Windows. On Linux, Firecracker runs under
its jailer where the host allows it, in a chroot as a user of its own,
and later sessions of an image start from a snapshot of a booted guest.
A session takes checkpoints, and on Linux it can sleep with its memory
and wake where it left off. Where the config allows it, a gVisor session
can have a whole NVIDIA GPU, through gVisor's nvproxy.

A session's one way out is the egress proxy. Getting out another way
needs a bug in gVisor, in Firecracker or KVM, or in the VM runner and
the hypervisor on a Mac or Windows. A gVisor escape is root on the host.
Under its jailer, a Firecracker escape is a process with no
capabilities, as a user of the VM's own. A flaw in KVM, or in a kernel
call Firecracker's filters allow, still reaches the host. On a
Mac or Windows an escape has the rights of the user 6529 AI runs as.

The chat page's models can read web pages, search, work in a folder you
pick and run code in a session, each tool off until you turn it on.
Apps on your computer that speak the Model Context Protocol (MCP), such
as Claude Code, can use the same tools through 6529 AI's MCP server, and
Chat can use your own MCP servers. A write, a delete or a run of code
waits for your yes in the page, unless you let that tool run for that
app from then on. Each tool you turn on sends what the model asks of
it. A site gets the page's address, the search company whose key you
added gets the query, and an MCP server gets its call's arguments.

Computers that run 6529 AI can serve each other with no central server
between them. Each connects to the providers its config lists, over Tor
unless the config says direct, and each provider limits whom it serves.
Models come by name from a registry on IPFS, and the service keeps a
file only when its size and SHA-256 match the registry's. On 14
November 2026, on seven AWS instances in two regions, a reply moved to
another provider when the first was killed mid-stream. Requests are
free. Payment and the parts that need the 6529 chain are not built, and
the page in `0.1.0-rc.9` leaves the network out. A provider reads every
prompt it serves, and nothing checks that its reply came from the model
it names.

Everything a session sends to the internet goes through the egress
proxy. By default it refuses addresses that aren't public, and port 25;
a provider's `[offers.internet_access.policy]` can change both. It
records each request, refused ones too, until the session's records
reach their size limit, and past it refuses the session's requests
without recording them. Each record carries the SHA-256 of the one
before it, so a record changed or taken out of the middle breaks the
chain. A file cut short, or a changed last record, still checks on its
own: only a head read before the change shows it. The records are
neither signed nor published, and the provider who keeps them can
rewrite a whole file and its chain.

Before a model starts, the fit check adds up its files and the memory
its engine holds beside them, such as a chat model's KV cache. It
compares the sum with what this computer can give models. A model that
doesn't fit is held back with the numbers. On a Mac with 16 GB the
service said: "with their working memory it and qwen3-0.6b need about
12.3 GB together, and this Mac has about 11.5 GB for models". The
figures are estimates, from the flags the service passes the engine and
the model file's headers.

6529 AI updates itself from 6529's signed release list. The updater
installs a release only when the list's signature checks against the key
built into it, the list is no older than the last one it held, and the
file's size and SHA-256 match. On Windows and the Mac it also checks the
code signature. When a new release doesn't answer within its watch, the
updater goes back to the one before, where the list allows it. The key
is in AWS KMS, one role can sign with it, and the builds are not
reproducible: a good signature shows who published a release, never how
it was built.

## See it

![The chat page: Qwen3-4B on an AWS c7i.8xlarge with no GPU answers a request for a Python function, at 34.7 tokens a second](docs/images/chat.png)

Qwen3-4B, a 2.5 GB model, on 29 November 2026 on an AWS `c7i.8xlarge`
with 32 vCPUs and no GPU, through an SSM port forward to the instance's
127.0.0.1. The
screenshot came from a test instance set up by
[deploy/aws/bootstrap.sh](deploy/aws/bootstrap.sh) with no account
linked.

**Status:** `0.1.0-rc.9`, the ninth release candidate, is a test
release, published on 4 December 2026. It has had no security audit.
The VM and hosting offers run other people's code on your machine, so
read [SECURITY.md](SECURITY.md#known-limits) before you offer a machine
to anyone.

## Download

[6529.io/ai](https://6529.io/ai) has the packages and their notes, from
6529's signed release list, which carries each file's size and SHA-256.

| System | Package | Models run on | Sessions run in | Where `0.1.0-rc.9` ran |
| --- | --- | --- | --- | --- |
| macOS 13.3 or later, Apple silicon | `.dmg`, 101 MB, signed and notarized | The GPU, through Metal | A Linux VM, through Apple's Virtualization framework | EC2 `mac2.metal`, an M1 with 16 GB, macOS 15.8.3 |
| Windows 10 1809, Windows Server 2019 or later, x64 | Setup `.exe`, 100 MB, signed | The CPU, or the GPU through Vulkan, which no test has run | A Linux VM, through OpenVMM | EC2 `c8i.xlarge`, Windows Server 2025 with nested virtualization, no GPU |
| Linux on x86_64 or 64-bit ARM, glibc 2.34 or later, systemd | `.deb` and `.tar.gz`, 91 to 143 MB; with CUDA 1.03 to 1.26 GB | The CPU, or an NVIDIA GPU through CUDA 12.9 | gVisor, through the sandbox helper; Firecracker on x86_64 with KVM | EC2 with Ubuntu 24.04 and 22.04: `c8i` and `c7g`, an NVIDIA L4 and a T4G |

On 4 December 2026 a fresh install of `0.1.0-rc.9` on each of these
fetched `qwen3-0.6b` from the registry. Its first chat answer came 10
to 21 seconds after the request to serve it, its download included,
except on the T4G, where it took 94 seconds. A session ran on each
system, the Mac's from the signed disk image, and the update from
`0.1.0-rc.8` installed on Linux, the Mac and Windows. No package has
run on Windows 10 or 11, on a GPU on Windows, on a Mac older than macOS
15.8, or on a Linux other than Ubuntu, and no Mac session has slept.
[deploy/release/README.md](deploy/release/README.md#the-packages-tests)
has every test of every package. The guides for each system are in
[docs/install/](docs/install/getting-started.md).

`0.1.0-rc.9` fixes code that earlier releases shipped, and the three
known problems of `0.1.0-rc.8`. [CHANGELOG.md](CHANGELOG.md) lists each
fix. Where each ran in its release test:

| Fix | Systems | Where it ran |
| --- | --- | --- |
| The page signs in with no cookie, and once more after the update | Every system | Every package; the amd64 `.deb` also in headless Chromium |
| A checkpoint holds its workspace's files alone, and only its app key restores it | Every system | The amd64 `.deb` in gVisor, and the disk image in a Linux VM |
| One session at a time per ID, whatever its case | Every system | The `.deb` on x86_64 and on 64-bit ARM, the disk image and the installer |
| Ending a client's internet access closes its connections | Every system | The amd64 `.deb` |
| The folder tool writes through a temporary file it makes new | Every system | The amd64 `.deb`, the disk image and the installer |
| Setup refuses an install folder that users other than the administrators can change | Windows | The signed installer on Windows Server 2025 |
| The Mac updater checks a disk image with Gatekeeper alone | macOS | The signed disk image, with no developer tools and no network |
| llama-server's context, and the fit check beside vLLM | Linux with NVIDIA GPUs | AWS `g6.xlarge`, an NVIDIA L4, with a CUDA `.deb` of this release's code |
| The service drops the sessions a restarted sandbox helper ended | Linux | The `.deb` on x86_64 and on 64-bit ARM |
| `apt purge` with a chat's folder left | Linux | The amd64 `.deb` |
| The network's fixes | Every system | Two amd64 `.deb`s of this release's code in one AWS subnet, connected direct, and the network's own tests |

## Limits

- The VM and hosting offers run other people's code. On Linux the
  sandbox helper runs sessions with root's rights, so a gVisor escape is
  root on the host; under the jailer, Firecracker needs a second flaw to
  get there. On a Mac or Windows an escape has the rights of the user
  6529 AI runs as.
- A provider on the network reads every prompt it serves, and can
  answer from any model.
- The egress records are chained, not signed: whoever keeps them can
  rewrite them.
- The fit check's numbers are estimates, from the engine's flags and
  the model file's headers, so a model it lets through can still run
  short of memory.
- Chain registration of models, payment, provider bonds and requests
  for bids are not built. Until the chain carries them, a registry on
  IPFS whose index nobody signs stands in for the model list.
- The builds are not reproducible, and the release list's key is as
  trustworthy as this repository.

[SECURITY.md](SECURITY.md#known-limits) has the full list, and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#not-built) every part that
isn't built.

## How it works

```mermaid
flowchart LR
  page["Chat page, apps, agents"] -->|"OpenAI API on 127.0.0.1"| svc["6529-ai service"]
  svc --> engines["Engines: llama.cpp, whisper.cpp, stable-diffusion.cpp, vLLM"]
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
- Model files, engine sources and the programs the offers run are pinned
  by SHA-256 and size in [pins/](pins/README.md), and nothing is used
  until both match.
- The workspace forbids `unsafe` code, and each dependency is pinned in
  `Cargo.lock` and checked by `cargo deny`.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) gives each crate, each
request's path and the trust model.

## Documentation

| Read | To |
| --- | --- |
| [Getting started](docs/install/getting-started.md) | Install, sign in, fetch a model that fits, and chat |
| [Install guides](docs/install/) | Windows, macOS and Linux; tools in Chat, closed models, LoRAs, IPFS, the network and privacy |
| [Architecture](docs/ARCHITECTURE.md) | The processes, each crate, a request's path, and the trust model |
| [Specification](docs/specification.md) | What 6529 AI does, with what is built marked |
| [Building](docs/BUILDING.md) | Build the service and the engines, the config, and each platform |
| [Testing](docs/TESTING.md) | Every test suite, what it covers and how to run it |
| [Updates](docs/updates.md) | The signed release list and the updater |
| [Benchmarks](docs/benchmarks.md) | The benchmark suite, and its results on AWS machines |
| [Reviewing](REVIEWING.md) | Review the code, its tests and its claims, in order |
| [Security](SECURITY.md) | Report a vulnerability, and every known limit |
| [All documentation](docs/README.md) | Every page, and which one wins |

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
[TESTING.md](docs/TESTING.md). To run the service, [BUILDING.md](docs/BUILDING.md)
writes a config and builds the engines.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the
[code of conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately,
as [SECURITY.md](SECURITY.md#report-a-vulnerability) describes.

## License

Apache License 2.0: see [LICENSE](LICENSE) and [NOTICE](NOTICE). Some
files are copied from the 6529 validator, under the same license, and
NOTICE names them. The engines, the programs the offers run and the
models are separate works under their own licenses, listed in
[pins/](pins/README.md).
