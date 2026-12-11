# Architecture

6529 AI is one service, `6529-ai`, that runs open-weights models and the
four other offers on one computer, and a command line, `6529-ai-cli`, that
talks to it. The service starts each engine as a program of its own,
runs sessions through a backend for each system, and sends every
session's traffic through the egress proxy. Everything here is the code
as it is; [specification.md](specification.md) describes the whole
design, including the parts that wait for the chain.

## What runs

| Process | Started by | Listens on | Does |
| --- | --- | --- | --- |
| `6529-ai`, the service | You, or systemd on the AWS setup | 127.0.0.1 and [::1] at the config's `port`; in gateway mode also `listen`; with `[network]` on and something to offer, an onion service on Tor, or TCP and UDP port 4529 on every IPv4 address on `direct` | Reads the config, fetches models, starts and watches everything below, serves the API and the chat page, and runs the network's libp2p host and Tor client |
| `llama-server`, `whisper-server`, `sd-server` | The service, one process per served model | 127.0.0.1, on a port the operating system picks at each start | Run the models |
| `vllm serve`, with one more process for each GPU it runs on | The service, one process group per served vLLM model, on Linux with an NVIDIA GPU | 127.0.0.1, on a port the operating system picks at each start | Runs a chat model from safetensors, for many requests at once |
| A pytorch model's engine | A task inside the service process, one per served pytorch model | 127.0.0.1, on a port the operating system picks at each start, with a key of its own | Sends each image request to the model's session, as the next section says |
| Kubo, as `ipfs daemon` | The service, when the IPFS offer is on | RPC API on 127.0.0.1:45001, for the service's secret only; gateway on 127.0.0.1:45080; port 4001 on every address, for other IPFS peers | Pins and serves IPFS content |
| `6529-ai sandbox-helper` | systemd, as `6529-ai-sandbox.service`, once you turn it on; the Linux packages install it off | A Unix socket, `/run/6529-ai-sandbox/sandbox.sock`, for root and the service's group | Runs as root, puts up the sessions' network and runs their sandboxes for a service that runs as its own user, within its own config (`ai_host::helper`) |
| gVisor's `runsc` | The service, or the sandbox helper when the offer's `helper` names it, for each session | Nothing | Runs one VM or hosting session |
| The egress proxy | A task inside the service process | 127.0.0.1:3128, and also port 3128 on the session range's .255.254 while the VM or hosting offer runs | Carries sessions' traffic to the internet and records each request |
| `6529-ai-cli` | You | Nothing | Calls the management API with the owner token, reads the machine with `probe`, opens the page signed in with `open`, or writes the registry's files with `registry build` |

`api_port`, `gateway_port` and `swarm_port` in `[offers.ipfs]` move Kubo's
three ports, and `listen` in `[offers.internet_access]` puts the proxy on
that one address instead. On the network's `tor` transport, the default
in local mode, a computer that offers anything runs an onion service. It
listens on no address of its own: Arti, in the service, keeps its
connections to the Tor network. On `direct` or `both`, `listen` in
`[network]` names the network's addresses. Left out, a computer that
offers anything listens on TCP and UDP port 4529 on every IPv4 address, and
one that offers nothing listens on no address and only dials out.

Each of these starts when its offer is turned on, at the service's start
or later from the page, and stops when the offer is turned off. The
service itself keeps running.

The service never downloads an engine, Kubo, runsc, Firecracker or a
guest image; the config names where each one is. vLLM is a Python
program. `vllm-install.sh`, which the Linux CUDA packages carry and the
person runs as root, makes a Python environment for it in
`/opt/6529-ai/vllm`. It installs the wheels
[pins/vllm.tsv](../pins/vllm.tsv) pins by URL and SHA-256, and adds
`vllm` under `[engines]`. On AWS,
[bootstrap.sh](../deploy/aws/bootstrap.sh) builds the engines from the
sources pinned in [pins/engines.tsv](../pins/engines.tsv). It installs
Kubo, runsc and Firecracker from the releases pinned in
[pins/binaries.tsv](../pins/binaries.tsv). For Firecracker it also runs
[deploy/guest/build.sh](../deploy/guest/build.sh), which builds the guest
kernel and image from the inputs in [pins/guest.tsv](../pins/guest.tsv).
When the config names `vllm` under `[engines]`, it runs
`vllm-install.sh` too.

The engines stay separate programs. The service links none of their code,
starts each one as a child process, and talks to it over HTTP on loopback.
It polls each engine's health every second while it starts and every 10
seconds once it answers. llama-server answers `/health` with HTTP 503
while it loads; whisper-server and sd-server load before they listen, so
any answer at `/` means ready. vLLM listens only once its model is
loaded and its graphs compiled, and answers `/health` with HTTP 200, or
503 when its engine process has died. An engine that answered once and then stops
answering is marked unhealthy and still gets requests. One that exits is
started again after 1 second, then 2, doubling up to 60 seconds; a run of
5 minutes or more sets the wait back to 1 second. On shutdown the service
sends each engine SIGTERM and kills it after 15 seconds. vLLM runs in a
process group of its own, and both signals go to the group, so the
processes that hold its GPUs end with it. The group also gets SIGKILL
when vLLM exits by itself. On Windows the service kills each engine at
once.

For the VM and hosting offers the service also runs `ip`, `nft`, `sysctl`,
`mount`, `umount`, `mkfs.ext4`, `mkdir`, `rmdir`, `sh` for cgroup files,
`fallocate`, and `runsc`, or `firecracker` and Firecracker's `jailer`. With `[guard] low_priority` it runs
`ionice` on Linux and `powershell.exe` on Windows to lower its own
priority. whisper-server runs ffmpeg itself, because the service starts it
with `--convert`.

### Firecracker

With `backend = "firecracker"`, each session is a microVM with its own
Linux kernel. `crates/ai-host/src/firecracker.rs` starts one `firecracker`
process per session and configures it through its API socket. Inside the
VM runs `ai6529-init` from `crates/ai-guest`, the image's init and guest
agent, and the host reaches the agent over vsock
(`crates/ai-host/src/agent.rs` has the protocol).

[deploy/guest/build.sh](../deploy/guest/build.sh) builds what a session
boots, from the inputs in [pins/guest.tsv](../pins/guest.tsv):

- `vmlinux`: Linux 6.18.63 from kernel.org, configured from
  Firecracker 1.18.0's guest config with vsock, overlayfs, cgroups and
  the kernel's `ip=` setting built in, and no modules;
- `rootfs.ext4`: Debian 13 from snapshot.debian.org at 10 November 2026,
  with a shell, coreutils, Python, git, curl, CA certificates, procps and
  e2fsprogs, a user `agent` with ID 1000, no setuid files, and
  `ai6529-init` at `/sbin/ai6529-init`.

The guest kernel has `CONFIG_VMGENID`, from Firecracker's config, so it
reseeds its random number generator when Firecracker loads a
snapshot.

On aarch64 the same script builds `Image`, the uncompressed kernel Apple's
Virtualization framework boots, and the same image for arm64. The kernel
takes Firecracker's aarch64 config, with PCI, the virtio console and the
virtio random number generator added.

The script also makes `6529-ai-guest-x86_64.tar.zst` or
`6529-ai-guest-arm64.tar.zst`: the kernel, the image and the build's
manifest in one tar, compressed with zstd, the same bytes from every
build. [deploy/guest/source.sh](../deploy/guest/source.sh) puts both
archives in one folder beside their source, and 6529 publishes that
folder on IPFS. No package carries the guest: the service downloads the
archive for its processor the first time sessions start, which
[The Linux guest](#the-linux-guest) below describes.

The kernel and the image's file system are made inside a Debian build
root from the same snapshot, so the compiler and `mke2fs` are pinned with
the packages. `manifest.txt` beside them lists every package. Two
c7i.metal-24xl instances built the same bytes for the kernel, the image
and `ai6529-init` from the same source, with the script, Rust and the
cargo home in different folders on each. A build from nothing took 108
seconds there.

#### Firecracker's jailer

Each VM's Firecracker starts through `jailer`, from the same Firecracker
release, which `crates/ai-host/src/jailer.rs` drives. For each VM the
jailer:

1. makes the chroot `<sessions_dir>/.jail/firecracker/<jail ID>/root`,
   copies Firecracker's program into it, and makes `/dev/kvm` and
   `/dev/net/tun` there. The program comes to it as a link,
   `.jail/files/firecracker`. A session's jail ID is `s` and 20 hex
   digits of the SHA-256 of its ID: 80 bits, too many to search for
   another session ID with the same one. A template's is `t` and its
   key, and a warm pool VM's is `p`, the service's process ID and a
   count. These keep the chroot's sockets within Linux's 108 bytes, for
   a sessions folder of up to 45 characters. With a longer one the
   jailer counts as one that can't run;
2. makes the cgroup `ai6529/<jail ID>` with the session's CPU quota, its
   memory plus 64 MiB with no swap, and the VM's threads, and moves
   itself into it;
3. enters a mount namespace of its own and pivots into the chroot. It
   clones Firecracker into a new PID namespace, in which Firecracker is
   PID 1, and exits;
4. drops to a user and group of the VM's own: 6,529,000 plus the
   session's slot in the range, so no two running sessions share one. A
   VM of no session's, a template's or one in the warm pool, takes the
   next of 65,536 IDs from 6,545,384 (6,529,000 plus 16,384). A
   session that takes a pool VM keeps that VM's ID. Firecracker then
   applies its default seccomp filters to each of its threads.

The jailer needs root, and cgroup v2 with the `cpu`, `memory` and `pids`
controllers, so it runs in the sandbox helper, or in a service that runs
as root. `firecracker_jailer` in `[offers.vm]` or `[offers.hosting]` says
what happens where it can't run. Left out, it is `"required"` for an
offer that the config file's `[network]` makes to others: every session
is refused, and the offer shows as failed with the reason. Otherwise it
is `"if-possible"`: this computer's own sessions run as before, without
the jailer, and the offer's detail on the Provider page and the log say
so. Sessions from the network are refused then, also after serving is
turned on in the page, which changes no config. `"if-possible"` written
in the config runs them without the jailer too, and `"off"` turns the
jailer off.

Before any VM starts, the backend checks its folder: a Firecracker that
answers on the folder's API socket, or a process in its cgroup, means a
live VM holds it, and the start fails. Names are unique, so this trips
only on a VM that something before left running. It keeps one VM from
deleting another's chroot and binding its sockets.

Before the jailer runs, the backend puts hard links into the chroot:
- the image as `rootfs.ext4`;
- the workspace as `workspace.ext4`, owned by the VM's user;
- the kernel as `vmlinux`, for a boot;
- a snapshot's files, for a restore or a wake.

The image, the kernel and a template's files are root's, so the VM's
user can read them and not change them.

An image or kernel on another file system than the sessions folder is
copied once into `.jail/files/` and linked from there. The session's tap
device belongs to the VM's user. With vsock egress, so does the socket
the guest's connections to the proxy arrive on. The backend watches the
VM through its cgroup's `cgroup.events`. It ends the VM by writing to
`cgroup.kill`, which ends everything in its PID namespace, then removes
the cgroup and the chroot.

Every VM, jailed or not, names its files relative to its folder:
`rootfs.ext4`, `workspace.ext4` and the vsock socket `v.sock`. Without
the jailer the folder is the session's own, and Firecracker runs there as
the service's user. So a snapshot of one VM loads in another VM's folder,
which the templates below rely on. A session put to sleep by an earlier
release names its files by their full paths. A jailed wake of it links
them into the chroot at those paths.

#### Templates and the warm pool

With `firecracker_snapshots`, on unless `false`, a new session starts
from a snapshot of a booted guest instead of booting
(`crates/ai-host/src/template.rs`). A snapshot holds the VM's vCPUs and
memory, and names its disks. So one template serves one key, made of:
- Firecracker's program and the kernel, by SHA-256;
- the image, by its path, size and time;
- the VM's vCPUs, memory and workspace size;
- whether the VM has a network device;
- the proxy's address and the agent's port.

A key that changes, as when the guest's pin or Firecracker's release
does, names another template. The old template of the same image is
deleted when the new one is built.

Only a session in the offer's own shape, its `[offers.vm.session]` or
`[offers.hosting.session]` limits, starts from a template. A session
that asks for other limits boots, so a requester can't have one template
built after another by asking for odd sizes. One template builds at a
time, and the templates folder keeps at most 8: a new one takes the
place of the one used least recently that no session of this run uses.

1. The first session of a key boots, and starts the template's build in
   the background. The template's VM boots the image with
   `ai6529.template=1` and no `ip=` setting. It gets a sparse stand-in
   for the workspace, of the same size. With a tap device, it gets a
   spare one that isn't in the firewall's set. Its init mounts no
   workspace and makes no session cgroup, and the agent waits.
2. Once the agent answers, it syncs and drops the guest's caches. The
   backend pauses the VM and writes a full snapshot to
   `host/sessions/.templates/<key>/`. Its files, `template.vmstate` and
   `template.memory`, are read-only, and root's under the jailer. The
   memory file's zeros become holes.
3. Each later session of the key starts a Firecracker in its own folder
   or chroot. It loads the template, with the session's tap device and
   `v.sock` in place of the template's. The VM's memory maps the
   template's file copy-on-write, so pages are read as the guest touches
   them.
4. Firecracker gives the guest a new VM generation ID at the load, and
   the guest's kernel reseeds its random number generator on it. The
   backend resumes the VM and sends the agent `adopt`. It carries the
   host's clock, 64 bytes from the host's random number generator, the
   session's ID, its process limit and its address. The agent then:
   - adds the bytes to the kernel's pool and has it reseed
     (`RNDRESEEDCRNG`), through the image's perl or python3;
   - writes a new `/etc/machine-id` from the reseeded generator, and
     reads it back;
   - sets the host name and the clock;
   - gives `eth0` its address and route;
   - drops the caches, mounts the workspace and makes the session's
     cgroup.

   Then the main process starts, as after a boot. The reseed at the new
   generation ID is the kernel's own. The agent's reseed, the machine ID
   and the host name are the guest's, and the adoption fails unless each
   takes; only a clock that stays as it was is a note in the log. An
   image with neither perl nor python3 can't reseed, so its guests fail
   there.
5. A restore that fails falls back to a boot, and the log says why. So
   does a session whose image's `ai6529-init` predates templates. A
   guest that fails its adoption at the reseed, the machine ID or the
   host name answers so, since every guest of its template would. No
   later session starts from that template, its warm pool ends, and the
   next service tries it again. A template that can't be built is tried
   again when the service starts again.

`firecracker_warm_pool`, 0 unless set and at most 16, keeps that many
restored, paused guests ready for each template a session has used. Each
loaded the template with a sparse stand-in workspace. With a tap device,
each holds a spare tap device of its own. A session that takes one gets:
- its workspace, linked in place of the stand-in and swapped in with
  `PATCH /drives/workspace`;
- the spare tap device, renamed to the session's and given its address;
- the session's own cgroup, at its limits, which the VM's process moves
  into, since a cgroup can't be renamed;
- the adoption above.

The pool then fills again in the background. Each paused guest holds a
Firecracker process and the pages it touched while it loaded. The
hand-over costs more than the load it saves, so on the test machine of
[TESTING.md](TESTING.md) a guest from the pool started later than a
restore from the template. Templates and the pool are this computer's
cache, in its sessions folder.

### Apple's Virtualization framework

On a Mac each session is a Linux VM of its own, on Apple's Virtualization
framework. The framework is Objective-C, and the workspace denies unsafe
Rust, so a small Swift program, the VM runner `6529-ai-vm`, drives it
([deploy/release/macos/vm](../deploy/release/macos/vm)). It runs as the
person's own user, one process per VM. `crates/ai-host/src/vz.rs` writes
a session's `vm.json` and starts `6529-ai-vm run vm.json`:

1. The runner checks every field of the config against its own limits:
   this Mac's cores less one, its memory less 2 GiB, absolute paths to
   files that are there, and folders only this user reaches. It refuses
   a field it doesn't know.
2. It boots the kernel with the image read-only as `/dev/vda` and the
   workspace as `/dev/vdb`, a virtio console written to `console.log`, a
   random number generator and a vsock device. The VM gets no network
   device, shared folder, display or other device.
3. It prints `{"event":"started"}` on its standard output, and joins two
   kinds of connection over vsock. The service reaches the guest agent
   through the Unix socket `v.sock`, with Firecracker's `CONNECT <port>`
   handshake. The guest's connections to the proxy go to the Unix socket
   `v.sock_3128`.
4. When its standard input closes, or the guest powers off, it stops the
   VM and exits.

The service hands each connection on `v.sock_3128` to the egress proxy
(`Egress::serve_connection`) as a connection from the session's address,
so the proxy's lists and records work as they do on Linux. In the guest,
`ai6529-init` brings up the loopback device with the proxy's address on
it, and the agent listens there and carries each connection to the
host's vsock port 3128. The guest formats a blank workspace and unpacks a
restored checkpoint itself. Everything that talks to the agent is
`crates/ai-host/src/vm.rs`, which Firecracker uses too.

The app carries the runner beside the service, in `bin/`. The VM offer
boots the Linux guest, and links its image into its images folder as
`debian-13-arm64.ext4` when it starts.

### The Linux guest

`crates/ai-api/src/guest.rs` keeps the guest a session offer boots on a
Mac, on Windows, and with Firecracker on x86_64 Linux and no `kernel` in
the config. The build takes `pins/guest.tsv` in with `include_str!`, so
the service accepts only the archive whose SHA-256, size and CID that
file gave it. The first time sessions are turned on, the page asks, then
sends `POST /ai/v1/guest`, which keeps the person's agreement in
`guest/accepted` in the data folder and starts the download.

1. The offer shows as starting, with how far the download has come in
   its detail. A task waits for the guest and then starts the offer, so
   the lock every offer's start and stop shares isn't held meanwhile.
2. The archive comes through the registry's code. `ai_models::Fetcher`
   resumes a partial file, and keeps it only when its size and SHA-256
   match. It reads the archive from Kubo by CID while the IPFS offer
   runs, and from `[registry]`'s gateways otherwise or when Kubo fails.
   Kubo doesn't pin it.
3. The archive is unpacked with `ruzstd`, a zstd decoder in Rust, and the
   `tar` crate, into `guest/<id>.unpack/`. Any file that isn't the
   kernel, the image or `manifest.txt`, or whose size or SHA-256 differs
   from its own row, stops it. The folder becomes `guest/<id>/`, with a
   `ready` marker, and the archive goes. `<id>` is the archive's
   SHA-256's first 16 hex digits.
4. The offer links the image into its images folder, or copies it where
   a link can't be made, and starts. Other folders in `guest/`, from an
   earlier build's pin, are deleted.

## The crates

Every crate is under `crates/`. Each dependency is pinned with `=` in its
crate's `Cargo.toml`, `Cargo.lock` is committed, and
`rust-toolchain.toml` pins Rust 1.96.0. The workspace denies unsafe code,
and no crate allows it.

| Crate | Does |
| --- | --- |
| `ai-types` | Data types every crate shares: the five offers and their states, the machine profile, the model descriptor, engines and modalities, API errors. No I/O |
| `ai-probe` | Reads the machine: CPU, memory, GPUs, disks, virtualization, battery, operating system and cloud. Turns that into a suggestion and its limits for each offer |
| `ai-models` | Reads the catalog, and reads and builds the interim registry's index and manifests. Downloads model files by URL, from IPFS gateways or through the local Kubo, and keeps a file only when its size and SHA-256 match its pin |
| `ai-engines` | Builds each engine's command line, starts the engines on loopback ports, watches their health, restarts them, and checks upstreams |
| `ai-store` | SQLite at `db/ai.sqlite` in the data folder: app keys and API keys, stored as SHA-256 only, and a settings table that nothing uses |
| `ai-keys` | This computer's Ed25519 serving key, and the account's authorization of serving keys: EIP-712 hashing, secp256k1 recovery of the signing wallet, drafts and signed authorizations in `account/`. Copied from the 6529 validator's code, with the changes `copied.tsv` lists |
| `ai-pay` | Paying a provider inside a stream, as the chain's part A sets it out. It reads no chain. `ai-net` signs and checks its vouchers, each for 0 |
| `ai-receipts` | Receipts in the form the chain's part B checks. `ai-net` signs them as a provider, and checks and keeps them as a requester |
| `ai-chain` | Module 0x10's transactions and records: their canonical encoding, txId and signed bytes, a client of a validator's chain API, the drafts of this computer's provider record, serving key and model entries, and the wallet that signs them, sealed under a passphrase |
| `ai-api` | The HTTP server: the OpenAI-compatible `/v1` routes, the management API under `/ai/v1/`, the page's sign-in and the account routes, the chat page, the Host, key, Origin and CSRF checks, and the running state of each offer |
| `ai-mcp` | The Model Context Protocol: JSON-RPC messages, a server's checks of each POST, a client over HTTP or as a command, and the stdio bridge of `6529-ai-cli mcp` |
| `ai-web` | The chat page: HTML, CSS and JavaScript modules with no build step, compiled into the binary |
| `ai-host` | The VM and hosting offers: sessions in gVisor or Firecracker, or a Mac's or Windows' Linux VMs; their network, workspaces and checkpoints, and a gVisor session's GPU. The commands that need root, all but `runsc` and `firecracker`, are in `privileged.rs` |
| `ai-guest` | `ai6529-init`, the init and guest agent inside a VM session's image, built as a static binary for the image |
| `ai-egress` | The internet access offer: the egress proxy, its policies, credential routes, and the egress records |
| `ai-storage` | The IPFS offer: runs Kubo, keeps the pin list within the storage limit, and answers proof-of-holding challenges |
| `ai-guard` | Lowers the service's CPU and I/O priority, and polls a validator's pressure signal |
| `ai-net` | The network without the chain: a libp2p host over Tor, TCP and QUIC, providers from a list, failover, a provider's lists and limits, typed receipts, vouchers, and the session, hold and egress protocols. `copied.tsv` lists the validator's code in it |
| `ai-service` | The service binary, `6529-ai`: the config, startup order, the offers' tasks, turning each offer on and off, logging and shutdown |
| `ai-cli` | The command-line binary, `6529-ai-cli`, which also builds the registry's manifests and index |
| `ai-mac-app` | `6529-ai-app`, the macOS app's program, which runs the app's setup script with `/bin/bash` |

`ai-pay` holds the `AiVoucher` and `AiChannelClose` typed data, Ed25519
and secp256k1 pay keys, the payer's credit window and vouchers, the
provider's meter, and the payer's checks of a receipt's charge.
`ai-receipts` holds the `AiReceipt` and `AiHourLeaf` typed data, their
encodings and digests, and the chain's list tree. It also holds a
provider's hour book, which numbers each receipt on disk before it signs
it, and a requester's store of held receipts and their checks.

Most crates use `ai-types`; `ai-keys`, `ai-pay`, `ai-receipts`,
`ai-chain`, `ai-net`, `ai-guest` and `ai-mac-app` don't.
Beside it, the crates below `ai-api` use another crate of the workspace
in five places. `ai-engines` reads catalog entries from `ai-models`.
`ai-net` checks authorizations with `ai-keys`, and proofs of holding
with `ai-storage`. `ai-chain` hashes and signs with `ai-keys`. `ai-host` takes the proxy's certificate authority
from `ai-egress`. `ai-guest`, the guest's init, uses `ai-host` for the
agent protocol and the checkpoint's tar writer. `ai-api` uses every
library crate, and `ai-service` uses every crate but `ai-web`, `ai-cli`,
`ai-guest` and `ai-mac-app`.


### OpenVMM

On Windows each session is a Linux VM of its own, through OpenVMM,
Microsoft's virtual machine monitor, on Windows Hypervisor Platform.
`crates/ai-host/src/openvmm.rs` starts one `openvmm.exe` per running
session, as the person's own user. The command line it builds gives the
VM the x86_64 kernel, the image read-only and the workspace as virtio
disks on PCI Express ports, the serial console into `console.log`, and
vsock. The VM has no network device. OpenVMM exits when the guest powers
off, reboots or crashes, and when its standard input closes, which is how
the backend stops a VM it can't reach.

OpenVMM's vsock listens on an AF_UNIX socket, `host\v\<slot>\v` in the
data folder. The host writes `CONNECT <port>\n` and reads `OK <port>\n`,
as with Firecracker, so the backend shares the guest agent's side with
the other VM backends (`vm.rs`). The guest's connections to the proxy
arrive on `v_3128` beside it, and the service hands each to the egress
proxy as on a Mac. Rust's standard library and tokio have no AF_UNIX
sockets on Windows, so `crates/ai-host/src/uds.rs` opens them with
socket2 and hands them to tokio as TCP streams, which Windows drives
through the same calls.

[deploy/release/build.sh](../deploy/release/build.sh) builds
`openvmm.exe` for the Windows targets from the source in
[pins/engines.tsv](../pins/engines.tsv), offline. It uses the crates of
the release's vendor archive and the protoc in
[pins/binaries.tsv](../pins/binaries.tsv). The installer puts it in
`bin\openvmm.exe`, and its task "sessions" turns Windows Hypervisor
Platform on with `share\sessions.ps1`. The VM offer boots the Linux
guest, as on a Mac.
### The chat page

The service serves each file under `crates/ai-web/static/` at its path,
`static/app.js` at `/app.js`. `index.html` loads `app.js` as a module,
and it imports the rest; the browser runs the files in git as they are.
The page signs in with a one-time link, as the 6529 validator's page
does, and never keeps the owner token. Chat, Image and Speech call `/v1`
with the session's cookie, or with an app key pasted into the page, which
refuses anything that doesn't start with `6529ai_`. Provider and Keys
call the management API under `/ai/v1/` with the cookie only; without a
session they say that these screens need a sign-in link. Every request
that changes something carries the session's CSRF token. Provider's
Machine section reads `/ai/v1/status` every 10 seconds while it is open,
and has each offer's switch. While an offer starts or stops, it reads
`/ai/v1/offers` every 3 seconds. The Network section reads
`/ai/v1/network` every 10 seconds, and the Models section reads the
registry every 3 seconds while a fetch runs. The other screens read
when they open, or when you press Read again.

The page has the 6529 validator's look. `static/assets/` holds the
validator's stylesheet, icons, 6529 glyph and fonts. The glyph and fonts
are unchanged, and the stylesheet and icons lose only the validator's
comments, which cite its design records. `static/grant.js` is the
validator's signing flow, changed for 6529 AI.
`crates/ai-web/copied.tsv` records each file's source commit, both
SHA-256 hashes and what changed, and a test fails when a file differs
from its row. `crates/ai-keys/copied.tsv` and `crates/ai-net/copied.tsv`
do the same for the Rust files copied from the validator, in `ai-keys`,
`ai-api`, `ai-cli` and `ai-net`. `static/ai.css` adds what
only the chat page has, from the validator's colors and sizes.
`static/api-types.d.ts` declares the management API's answers in
TypeScript. A test in `ai-api` generates it from the Rust types that
write them, and TypeScript checks the modules' JSDoc types against it.
[ui-words.md](ui-words.md) has the rules for the screens' words.

While the MCP server is on, the page keeps one request to
`/ai/v1/mcp/approvals` open at a time, for up to 25 seconds. Each call an
app waits on shows at the top of every screen, with Allow, Allow from
now on and Refuse. `mcp.js` holds the part with no DOM, which
Node tests, and `mcp-settings.js` draws Settings' two MCP cards and that
box.

## How a request moves

### A chat request

1. A client sends `POST /v1/chat/completions` to
   `http://127.0.0.1:<port>`, with `Authorization: Bearer <key>` and a JSON
   body that names a `model`. The chat page and the OpenAI SDKs send the
   same request.
2. On the local surface the service checks the Host header first. It must
   be `127.0.0.1:<port>` or `[::1]:<port>`; anything else gets HTTP 403
   `invalid_host`. This stops a web page whose name resolves to 127.0.0.1
   from reaching the API under its own name.
3. The service reads the key. Locally the owner token is compared in
   constant time. Any other key must start with `6529ai_` and is looked up
   by its SHA-256 in the store, and it must be neither revoked nor
   expired. No key, or an unknown one, gets HTTP 401.
4. A request with no key can carry the page's session cookie, which the
   service takes in place of the owner token, on the local surface only.
   If the request carries an Origin header, the origin must be the
   service's own, or one the key lists; else HTTP 403. With the cookie,
   a request other than GET also needs the session's CSRF token and the
   page's own Origin, else HTTP 403. Paths under `/ai/` need the owner
   token or the session, else HTTP 403. Two paths need no key:
   `/ai/v1/identity`, which the command line uses, as "What each part
   trusts" below says, and `GET /ai/v1/session`, which tells the page
   whether it is signed in.
5. The service reads the body, up to 64 MiB locally and 1 MiB on the
   gateway. It finds the engine serving that model with that modality.
   The answer is HTTP 404 when there is none, 403 when the key's model
   list leaves the model out, and 503 when the engine is not ready.
6. For a local engine the service sends the client's body unchanged to
   `http://127.0.0.1:<engine port>/v1/chat/completions`. It sends only
   `Content-Type` and the engine's own key. No header of the client's
   goes on, so the client's key and cookies never reach the engine. The
   client it uses follows no redirect and ignores proxy settings.
7. For an upstream, the service removes the `x6529` field, puts in the
   model's name at the upstream, and sends the request to the catalog's
   `base_url` with the upstream's key. It follows no redirect, so the key
   never goes to another host.
8. The reply streams back as it arrives, with the engine's status,
   `Content-Type` and `Cache-Control`. Server-Sent Events pass through
   chunk by chunk.
9. The service logs the method, path, status and time of each `/v1` and
   `/ai/` request, never a header or the body.

`/v1/completions`, `/v1/embeddings` and `/v1/images/generations` take the
same path. `/v1/audio/transcriptions` takes OpenAI's multipart form. For
whisper-server the service rebuilds the form for whisper-server's
`/inference`, keeping `file`, `language`, `prompt`, `temperature` and the
response format. For an upstream it passes the form on with the
upstream's model name.

A closed model added in Settings, such as `openai/gpt-4o`, takes another
path on the local surface. `ai-api`'s `upstreams` finds the company and
its key, and the service sends the chat to the company's base URL from
this computer, with no Tor and no relay. OpenAI, Google and other
OpenAI-compatible APIs get the body with the company's model name and
without `x6529`, and the reply streams back unchanged. `anthropic.rs`
turns the body into Anthropic's Messages shape and each reply event back
into OpenAI's chunks. A company's error comes back in the service's own
words, with anything like the key taken out of the company's message.

The chat page's tools take a third path. The page runs the loop: it
sends the model the definitions from `GET /ai/v1/tools`, and for each
call the model makes it sends one request under `/ai/v1/tools/`.
`ai-api`'s `tools` module runs that one call and answers with the
result, quoted for the model by `tools/quote.rs`. Pages are read
through the tools' own `ai_egress` proxy, started on 127.0.0.1 at the
first read, with TLS recording on for its one client. A chat's folder is
reached through `tools/folder.rs`, which checks each path with its links
against the folder and the data folder. `tools/run.rs` keeps one
session for each chat that runs code, made through the VM offer like any
other, and stops it after 15 minutes without a run.

In gateway mode the same routes also answer on `listen`, with three
differences: no Host check, no owner token, and no `/ai/` path, which gets
HTTP 404. The gateway speaks plain HTTP.

### An MCP call

1. An app on this computer, such as Claude Code, sends `POST /mcp` with
   `Authorization: Bearer <app key>` and one JSON-RPC message. Claude
   Desktop and other apps that start servers as commands run
   `6529-ai-cli mcp`, which sends each line of its standard input as one
   such POST and writes the answers back, one a line.
2. The Host check comes first, as for every request. `/mcp` exists on
   the local surface only. It takes POST alone; GET and DELETE get HTTP
   405, since the server keeps no sessions and opens no stream of its
   own.
3. The key must be an app key made with the `mcp` scope, live, and the
   MCP server must be on in Settings. The owner token and the page's
   session get HTTP 403. A request with another site's Origin needs a key
   that lists it, and `/mcp` answers no browser's cross-origin check.
4. `ai_mcp::server::read_post` reads the message and its headers. A
   2026-07-28 request carries its version and the client's capabilities
   in `_meta`, and `MCP-Protocol-Version`, `Mcp-Method` and, for
   `tools/call`, `Mcp-Name` must repeat its body, else HTTP 400 with the
   JSON-RPC error those versions name. A 2025 client opens with
   `initialize` and gets its own version back, or 2025-11-25; the answer
   mints no `Mcp-Session-Id`. A notification gets HTTP 202.
5. `tools/list` gives the tools that are on and able to run in Tools in
   Chat, the folder tools only for the folders shared with MCP, and
   `ask_model` only when the person turned it on. `tools/call` checks the
   arguments, then for `write_file`, `delete_file` and `run_code` asks
   `mcp::approvals` unless the person let that key's calls of that tool
   run from then on. The call waits for the person's answer in the page:
   50 seconds when it answers as JSON, 5 minutes as a stream.
6. The call runs through the same function as the chat page's route for
   that tool, and its text for the model is the result: what came from
   outside between two markers with a random tag. `run_code` runs in the
   key's own session, `chat-mcpkey<id>`. `ask_model` sends one request to
   this listener's own `/v1/chat/completions` with the caller's key.
7. When the client takes `text/event-stream`, the answer is a stream:
   a progress notification when the call starts waiting and every 10
   seconds after, when the client gave a progress token, and the result
   last. Otherwise it is one JSON answer.

The person's own MCP servers take the other direction. The page adds
one with `POST /ai/v1/mcp/servers`; `mcp::servers` connects with
`ai_mcp::client`, tries `server/discover` and falls back to
`initialize`, lists the tools and keeps the server only then. Chat gives
the model the tools that are on, named `mcp_<server>_<tool>`, and sends
each call the person allowed as `POST /ai/v1/mcp/servers/{id}/call`. A
server elsewhere is reached through the tools' proxy, one on loopback
directly, and a command through its standard input and output.

### A request over the network

With `[network]` on, a request for a model that no engine on this
computer serves for that route goes to the 6529 AI network: chat,
completions, embeddings, images or speech to text. The specification's
section 4.6 has the protocol; this is the path through the code.

The providers come from three sources: `providers` in `[network]`, the
providers the page adds, and with `[chain]` on the chain's provider
records (`ChainDesk` in `crates/ai-api/src/chain.rs`). `ai-net`'s
`sources` module puts them together and follows them while the host
runs.
Each entry has the shape of the chain's provider record: a contact of 1
to 3 addresses, `/p2p/<peer ID>` optional, and the account when known.
An entry from the chain also lists the record's keys active at the
finalized block's time in `keys`, and a document signed by another key
is refused.
`ai-net`'s `listed` module dials each entry at its contact every 10
seconds while no connection is up. It asks the provider on
`/6529/ai/1/docs` for its own document and offers on each new
connection and every 5 minutes, and keeps them when the document names
the peer that answered and the entry's account.

1. The request passes the same Host, key, Origin and size checks as any
   request on its route. `crates/ai-api/src/network.rs` finds the model
   among the network's models of the route's modality: by
   `<name>@<8 hex>`, by name, by the whole ID in hex, or by a registry
   manifest's CID. A key whose model list names none of its names gets
   HTTP 403. A transcription's form becomes JSON of its fields, and the
   audio file travels beside it (`crates/ai-api/src/speech.rs`).
2. `ai-net` ranks the providers whose standing offers name that model:
   the one `x6529.provider` pins, then those with no failure in the last
   10 minutes, then those with a connection up, then the faster first
   token.
3. It dials the first one, when no connection is up, and opens one stream
   on `/6529/ai/1/infer`. On the `tor` transport it dials the provider's
   onion address through Arti, in an isolation group that provider's
   onion service alone uses, and gives the dial 60 seconds. Over Tor it
   dials only the first provider it tries; failover then moves only among
   providers with a connection up. The `open` frame carries the route, the request
   with the provider's name for the model, two random salts, and, when
   the offer asks and `prove_account` is on, a proof of this computer's
   account. A transcription's audio follows `accepted` in `data` frames.
4. The provider answers `accepted` within 3 seconds, or the requester
   cancels and tries the next. The first tokens must come within twice
   the offer's time to first token, and at least 8 seconds. After that, 5
   seconds without tokens cancels the stream. When no other provider is
   left to try, these become 120 seconds and 60 seconds, so a slow
   provider that still works gets to finish. A whole reply, such as an
   image, has twice the offer's time to first token to start, and at
   least 60 seconds, or 10 minutes with no one left.
5. A chat or a completion that breaks or stalls goes on with the next
   provider. Its request carries the reply so far as an unfinished
   assistant message, or at the end of the completion's prompt. The
   client's stream gets a chunk whose `x6529` says `continued`, and the
   chat page says "Continued on another provider". A reply that holds a
   tool call can't go on that way, and ends with an error.
6. A whole reply, an embedding, an image or a transcript, comes in
   `data` frames and is kept in memory, at most 64 MiB, until its
   receipt is in. One that breaks off is thrown away, and the next
   provider starts again. An engine's error, such as HTTP 400, moves on
   to the next provider too.
7. At most 3 providers are tried, and none after 30 seconds. Then the
   client gets the last engine's error as it came, or HTTP 503
   `no_provider`, or HTTP 502 `provider_refused` when every provider
   refused, with each one's reason.
8. The API waits for the first piece of the reply before it answers, so
   a request no provider serves gets an HTTP error. A stream that fails
   later ends with an error chunk. A chat or a completion streams OpenAI
   chunks, tool-call deltas as the provider's engine sent them, or sends
   one reply with the tool calls put together when the request didn't
   ask to stream. A whole reply goes back with the engine's status and
   content type. The `x6529` object names the provider's peer and account
   and holds its signed receipt, which the requester checked against what
   it sent and received, and the last provider's typed receipt. It is in
   the last chunk, at the top of a JSON reply, or in the `X-6529` header
   of any other.

To a provider whose identify lists `/6529/ai/2/infer`, the requester
opens that protocol in place of `/6529/ai/1/infer`, and two things run
beside the steps above:
- **Vouchers.** `open` carries a voucher for 0 that the requester's pay
  key, `keys/pay.key`, signs on a tab: a random ID in place of a
  channel, kept in memory. Up to 16 requests to one serving key run at
  once on 16 tabs, and a request past that carries no voucher. The
  provider binds a new tab to the key that signed and checks each
  voucher with `ai-pay`'s meter.
- **The typed receipt.** Right after `final` the provider signs the
  chain's `AiReceipt` in its hour book, `receipts/hours/` in its data
  folder, and sends it. The requester checks it against the offer's
  serving key, the provider's document, the request, the reply's bytes,
  the counts it saw and its own clock (`crates/ai-net/src/receipts.rs`,
  `check`), and its money fields against the tab. It keeps one that
  passes in `receipts/held.jsonl`, answers with an `ack` voucher that
  names it, and keeps the tab for its next request. Once a minute the
  provider signs the leaf of each hour that ended, and the requester
  asks for the path of each receipt whose hour ended 10 minutes before,
  on `/6529/ai/1/receipt`.

A request a provider on `/6529/ai/1/infer` served, such as one on
0.1.0-rc.9.1, is recorded as served `without` a typed receipt. `GET
/ai/v1/network/receipts` lists the receipts kept and those requests, and
`GET /ai/v1/network` counts them in `receipts`.

### Serving on the network

The models `offer` in `[network]` lists are offered to others: catalog
or registry models of any modality, or with `["*"]` every model an
engine here serves. `crates/ai-service/src/network.rs` checks every 15
seconds:

1. the latest authorization for this network signed on this computer,
   in `account/`, or carried in the provider document of another computer
   that `providers` lists, that lists this computer's serving key. When
   the one signed last here is for another network, or names none, the
   Network section and the log say the wallet must sign it again for this
   network;
2. which offered models' engines take requests now, and each one's
   modality and ID: a catalog model's from its catalog entry, and a
   registry model's, its manifest's SHA-256, from the registry's index;
3. for a registry model whose index entry sets the territories bit, its
   manifest's territories. A model whose license excludes one of the
   countries `territory` names from serving is not offered, and the log
   says why once. With no `territory` in the config it is offered, and
   the log warns once.

On `tor` and `both`, `ai-net` launches an onion service at start, with
its key kept in `tor/state/` in the data folder so the address stays,
and the document gives its address, `/onion3/<address>:4529`, first. On
`tor` it gives nothing else, not even Kubo's addresses. Once a minute
`ai-net` launches the service again, with the same key, if it stopped or
Arti calls it broken.

With an authorization, `ai-net` signs a provider document and an offer
for each model left with the serving key, and answers
`/6529/ai/1/docs` with them, and with no other computer's. It signs
again when either changes, and every 5 minutes and 5 seconds. Nothing
goes to anyone unasked. Without an
authorization, the Network section says why it waits. On a test machine
with no wallet, `6529-ai-cli account link-test-wallet FILE` signs one
with a test account's secret. The command exists only in a build with
ai-cli's `test-wallet` feature, as the AWS test builds; release packages
leave it out.

While the document names the IPFS offer, it also gives Kubo's addresses
in `ipfsAddrs`, each ending in Kubo's own peer ID. They are the addresses
`announce_addrs` names when `announce` is on, or else the document's own
hosts at Kubo's swarm port. Other computers' registry fetches have their
Kubo dial them.

A request on `/6529/ai/1/infer` from a peer on this network passes the
provider's lists and limits: the denylists, the allowlists,
`require_account`, `max_concurrent`, `max_concurrent_each` and
`requests_per_minute`. The provider refuses a route its model's modality
doesn't answer. `ai-api`'s `LocalEngines` sends the request to the engine
as the local API sends one on that route. A chat or a completion goes
with `stream` on, and the engine's Server-Sent Events become `tokens`
frames, tool-call deltas included. Any other reply, and an engine's
error on any route, is read whole, at most 64 MiB, and goes back as
`reply` and `data` frames. A transcription's form is rebuilt from the
request's fields and the audio, for whisper-server or an upstream, as
the local route builds it. At the end the provider signs a receipt with
the serving key, and on `/6529/ai/2/infer` a typed receipt after it. A request that the requester cancels, or whose
connection closes, stops the engine's request.

### A session on another provider

With `[network]` on, a requester starts a VM or hosting session on
another provider through its own API, and the provider runs it as it runs
its owner's sessions. The specification's section 4.6 has the protocol.

1. A provider whose `[network]` lists `vm` or `hosting` in `offers`
   names that offer in its provider document while the offer runs.
   `crates/ai-service/src/network.rs` checks every 15 seconds which of
   the four listed offers run.
2. `POST /ai/v1/network/sessions` on the requester takes the body of
   `POST /ai/v1/vm/sessions`, with `provider`, a peer ID, or without it
   the first provider whose document names the offer the session needs.
   `crates/ai-api/src/network_offers.rs` checks the body. `ai-net` draws
   the session's secret, 32 random bytes, and writes it to
   `keys/sessions.json` before anything goes out. It then sends a `start`
   call on `/6529/ai/1/session` with the public half of the session key,
   the Ed25519 key whose secret that is, and the key's signature over the
   call. The call's request carries `checkpointKey`, a hash of the
   secret that the session's checkpoints are encrypted under, and with
   `restoreFrom` the key of the checkpoint it names when this computer
   holds one. A proof of this computer's account goes with it only when
   the provider's document says `requireAccount`.
3. The provider checks the signature, the account proof if any, its
   lists and its limits. It names the session `n-` and 32 hex digits of a
   hash of the key, and of the account when the start proved one.
   `NetworkSessions` hands the call to the VM or hosting offer. That
   checks the image, the limits and the policy as for a session started
   on the provider's own API, and keeps the requester's account or peer
   with the session. It refuses a process whose user or group
   `session_uids` in `[network]` doesn't list, only 1000 unless set.
4. `GET`, `exec`, `checkpoint`, `suspend`, `stop` and `DELETE` under
   `/ai/v1/network/sessions/<peer>/<id>` send the matching calls, each
   signed with the session's key over the call, its nonce and both peer
   IDs. The provider answers only when the key makes the ID the call
   names. `GET /ai/v1/network/sessions` asks each provider this computer
   holds a secret for, naming the sessions with a signature for each.
   The secrets outlast a restart of the service, which brings a new peer
   ID, so this computer reaches its sessions after one. A stop or a
   forget drops the session's secret, and so does a list that leaves the
   session out 20 minutes or more after its start. Each answer that
   names a checkpoint leaves that checkpoint's key in
   `keys/sessions.json`, where it stays after the secret goes.
5. `POST /ai/v1/network/sessions/<peer>/<id>/ports` with a `port` opens a
   listener on a free port of 127.0.0.1. Each connection to it opens a
   `port` call, and the provider connects to that port at the session's
   own address on its link. `GET /ai/v1/network/forwards` lists the
   forwards, and `DELETE /ai/v1/network/forwards/<port>` closes one.

The provider's Sessions section shows each such session with the account
or peer it runs for, and its Network section lists the sessions served
for others.

### A proof of holding over the network

1. A provider whose `[network]` lists `ipfs` in `offers` names it in its
   document while Kubo runs.
2. `POST /ai/v1/network/hold` on the requester takes `provider`, `cid`,
   and optionally `blocks` (8) and `answerWithinMs` (30,000). The page's
   Other providers section sends it. `ai-net` draws a 32-byte seed and
   sends the challenge on `/6529/ai/1/hold`, asking for the DAG's nodes
   when it hasn't checked that root before.
3. The provider checks the root is on its pin list, lists the DAG from
   Kubo offline, and sends each chosen block, then `answered`, then the
   dag-pb nodes it read.
4. The requester walks the DAG from those nodes, each checked against its
   CID, or from the order it kept from an earlier check, and runs
   `ai_storage::verify_with_index`. The answer is `held`, `failed` with
   the fault, or `unchecked` when the DAG can't be walked here.

### A session's traffic through another provider's proxy

A session whose policy names a peer in `egress_provider` keeps its VM
host's proxy as its first hop, and its connections leave from the other
provider's address.

1. When the session starts, `HostOffer` sends `open` on
   `/6529/ai/1/egress` with the session's ID and its allowlist,
   denylist, requests a minute and bytes a day. The other provider's
   `NetworkEgress` registers the client `net-<tag>-<session>` with its
   proxy, under a password nobody holds, so the client reaches that proxy
   through the tunnel only. A start that can't open the tunnel fails.
2. The VM host registers the session with its own proxy by its address,
   with an exit, `NetExit`, for that provider.
3. Each request from the session passes the VM host's proxy as any other
   does: identified, checked and recorded, and read when it is plain HTTP
   or under TLS recording. Where the proxy would resolve the host and
   connect, it asks the exit. `ai-net` sends `connect` with the host and
   port, and the stream then carries the connection.
4. The other provider's proxy checks its policy and the session's, then
   resolves the host, checks each address, connects, and records the
   connection in `host/egress/sessions/net-<tag>-<session>.jsonl`, as a
   `CONNECT`. A refusal comes back with its HTTP status, and the session
   gets that status from its own proxy.
5. When the session ends, the VM host sends `close`, and keeps the head
   of the other provider's records in the session's record, under
   `egress_provider`, beside the head of its own in `egress`.

### A sign-in

1. At start the service makes a one-time token, writes the link
   `http://127.0.0.1:<port>/login?token=<64 hex digits>` to
   `run/login-url`, and logs the file's path, never the link.
   `6529-ai-cli open` asks `POST /ai/v1/session/login-url` with the owner
   token for a fresh one, checks that it points at the address in
   `run/api.json`, prints it and opens it in the default browser.
2. `GET /login?token=...` with a token the service made, unused and less
   than 24 hours old, answers HTTP 303 to `/` with the cookie
   `ai6529_session_<port>`: `HttpOnly`, `SameSite=Strict`, `Path=/`,
   7 days. The token is spent. Any other token, or a second use, answers
   HTTP 303 to `/?login=refused`. A request whose `Sec-Fetch-Site` is
   `cross-site` answers HTTP 303 to `/?login=elsewhere` and leaves the
   token unspent.
3. The page reads `GET /ai/v1/session`, which answers `{authenticated,
   csrf}` to any caller, and sends the CSRF token in `X-CSRF-Token` with
   every request that changes something.
4. Each use extends the session to 7 days. At most 16 unused links and 64
   sessions are kept, oldest out first. The sessions outlast a restart:
   `ui/sessions.json` in the data folder, 0600 on Unix, holds each one's
   SHA-256 of the cookie's value, its CSRF token and when it ends. A use
   rewrites the file once the session's end has moved an hour past the
   file's, so a crash costs a session at most an hour. Unused links live
   in memory only.

### An authorization

1. `GET /ai/v1/account` makes this computer's serving key the first time:
   32 bytes from the operating system's random source, kept in
   `keys/serving.key` through a temporary file and a hard link, so an
   existing key is never replaced.
2. `POST /ai/v1/account/draft` names the account and the keys. The draft
   is for one network: the one running here, else the one `[network]
   name` names, by its NETWORK_ID in the message's `networkId`. Each key
   is this computer's, one the account's latest authorization for this
   network lists, or another computer's join code for this network, whose
   proof the service checks. The service writes the typed data, its
   digest and each key's proof to `account/<account>-<authVersion>.json`,
   with `authVersion` one above the account's latest signed here for any
   network.
3. The page checks the typed data itself (`checkTypedData` in
   `grant.js`): the domain, the types, the sentence, the account, the
   network `GET /ai/v1/account` named, and exactly the keys it asked for.
   Only then does it call `eth_signTypedData_v4` in the wallet.
4. `POST /ai/v1/account/authorization` takes the signature. The service
   checks the draft is unchanged and for this network, and recovers the
   signer, with `v` 27 or 28 and a low `s`. It refuses any address but
   the account's, checks each key's proof for this network under
   ZIP-215, and marks the file `SIGNED`. Nothing is sent anywhere.

### A model download

1. At start the service reads the config and the catalog. It refuses to
   start when a served catalog model's engine program is not in
   `[engines]`, or when a served model is not in the catalog and the
   config has no `[registry]` to fetch it from.
2. It starts the served models smallest first, so small models answer
   while large ones download. `parallel_downloads`, 2 unless set, limits
   how many models check or download their files at once.
3. A model's files go in `models/<model id>/`. A file that is there with
   the pinned size, and a marker file beside it that matches the pinned
   SHA-256, the size and the file's modification time, counts as checked
   without hashing it again. Any other file with the right size is hashed
   in full. A file that does not match is deleted.
4. Before any download the service checks the free space. A download that
   would leave less than `disk_reserve_gb`, 20 GB unless set, is refused.
5. Downloads are HTTPS only. A redirect is followed only to another HTTPS
   URL, and at most 10 times. A file of 1 GiB or more downloads in
   `download_connections` parts at once, 8 unless set, each over its own
   range request into one partial file. A file beside it records how far
   each part got, so a restart resumes each part. A server that answers a
   range with anything but that range gets one stream instead.
6. One stream resumes a partial file with a range request. A server that
   reports a size other than the pin's, or sends more bytes than the pin,
   is refused at once.
7. When every byte is in, the service hashes the whole file. It keeps the
   file only when the size and SHA-256 match the pin, renames it into
   place and writes the marker. A mismatch deletes the partial file. After
   a network error the service tries again, up to 5 tries in all, waiting
   2 seconds and then twice as long each time.
8. For a llama.cpp model, the service then reads the header of each GGUF
   file llama-server loads: the "model" file, its shards and the "vision"
   file. It gives each tensor the size that the pinned llama.cpp, b12110,
   gives its type, and refuses the file unless its tensors fill it. Each
   tensor must start at a multiple of the alignment, 32 bytes unless
   `general.alignment` sets it. The first starts the data section, and
   each next one follows the one before after at most the alignment's
   padding. After the last, the file holds at most that padding. It also
   refuses a type ID that b12110 doesn't read, and a split model whose
   `split.count`, `split.no` or file names disagree with the files it
   lists. The refusal names the file, the tensor, its type ID and the
   size b12110 gives that type, on the page and in the log, and the
   engine doesn't start.
9. The engine then starts with the model's files, placed on its command
   line by each file's role in the catalog.

llama.cpp itself checks only that a file is long enough for its tensors.
A file whose writer gave a type ID another size than b12110 does then
loads, and llama.cpp reads that tensor in the wrong format. A fork of
llama.cpp writes type 43 as MXFP8, 33 bytes for each 32 values, where
b12110's type 43 is F8_E4M3, 1 byte a value. A tensor of 196.6 billion
values in such a file leaves about 6.1 GB unread at its end, which the
check refuses. The check catches a type whose size disagrees. A type ID
of the same size and another meaning passes, and the model answers with
nonsense.

The check reads headers only, and the file's length from the file
system. A debug build on Windows Server 2025 read the 8.4 MB header of a
2.1 GB Ministral 3 3B GGUF in 0.21 seconds, and passed it and a Qwen3-4B
GGUF. Unit tests write small GGUF files that break each rule, and check
the numbers from the header of a 202,758,032,592-byte shard written with
MXFP8 as type 43. Nobody has run the check on that shard itself yet.

While the guard backs off, no download starts and running ones stop
reading until it ends.

### An image from a pytorch model

A pytorch model is one that runs on its own Python code
(`docs/install/pytorch-models.md`). Its catalog entry names one file with
the role `code`, which defines `sample(seed, n, steps, files)`.

1. When the inference offer serves it, the service checks its files by
   SHA-256, as for any catalog model, and a file with no URL must be in
   the model's folder already. The fit check counts the memory of one
   session of the VM offer, `memory_mb` in `[offers.vm.session]`, since
   the model's session takes all of it. Then the service starts the
   model's engine, a
   task in its own process (`ai-api`'s `pytorch` module), on a loopback
   port with a key of 24 random bytes. The model is ready from then on;
   its session doesn't exist yet.
2. An image request goes through the image route as for any local
   engine, and reaches the engine with the engine's key. The engine reads
   `n`, `seed` and `steps`, and nothing else of the request. One request
   runs at a time; the next waits for the lock.
3. At the first request, the engine makes the model's session. It writes
   a checkpoint tar of the runner (`pytorch_runner.py`, built into the
   service) and the model's files, each owned by user 1000 with time 0,
   so the same files give the same SHA-256. The work folder's
   `checkpoint.json` records it, and the tar is written again only when
   the runner or a file changes, which deletes the one before. The VM
   offer then starts session `pt-<model>` from that checkpoint, booting
   the image `[engines] pytorch_image` names. The session gets the
   offer's most for one session, and an internet policy that allows no
   host. The engine runs `python3 -c
   "import torch"` there, and refuses with the reason when it fails.
4. For each request, the engine runs `python3 -I` on the runner in the
   session, under coreutils' `timeout` with `pytorch_timeout_secs` as its
   limit, and the request as JSON on its input. A run past the limit gets
   SIGTERM, and SIGKILL 5 seconds later; the engine then ends the session
   and answers HTTP 504 with `timeout`. The runner sends its own output
   to standard error, loads the model's code, seeds Python's, NumPy's
   and PyTorch's random numbers, calls `sample`, and writes each image as
   base64 of a PNG on standard output. The engine checks that each one
   starts with PNG's signature and that there are `n`, and answers in
   OpenAI's shape, with `x6529` giving the seed, the steps and the
   seconds.
5. Before each run the engine checks that the session under its ID is
   the one it made. A session ended from elsewhere, as from the Provider
   screen, or one that isn't its own, is made again by the next request.
   When the VM offer can't say, the session stays and the request gets
   HTTP 503.
   When the model is removed, or the service stops, the engine ends the
   session.

### A registry model

The interim registry names models by CID on IPFS, so a model needs no
catalog entry and no URL. The config's `[registry]` names the index's CID
and the IPFS gateways to try. The packages keep the config across an
update. When its CID is one an earlier release's default config named,
the service reads its own release's index in place of it
(`SHIPPED_INDEXES` in `crates/ai-service/src/config.rs`), so an updated
install lists the models added since. A CID no release shipped stays.

1. The service reads the index the first time it needs it: from the
   local Kubo while the IPFS offer runs, then from each gateway at
   `<gateway>/ipfs/<cid>`. It keeps the bytes only when they hash to the
   CID; another source is tried when they don't. `index_file` names a
   local file in place of the CID.
2. A model's manifest comes the same way, by the `manifestCid` the index
   gives. It must hash to that CID and to `manifestSha256`, be canonical
   JSON, and agree with the index on what the model reads, makes and
   runs on, its license class and its size.
3. The manifest's first engine that the service knows decides the
   engine, and its `fileRoles` give each file's role on the engine's
   command line. A file with no role, such as the license, is kept in
   the folder and passed to no engine. vLLM reads the whole folder, and
   its roles say which files are weights, `config.json`, the tokenizer
   and the chat template. A vLLM manifest with `requiresModelCode` true
   doesn't serve: the service never starts vLLM with
   `--trust-remote-code`. Nor does a manifest whose `args` pass a flag
   that isn't on its engine's list: `REGISTRY_ARGS` in
   `crates/ai-models/src/registry.rs`, as the specification's section
   3.2 gives it. A manifest can't set an engine's address, port, key,
   files or load format, or add `--trust-remote-code`. The person's own
   catalog and config `args` are not checked.
4. The files go in `registry/<name>/` in the data folder. Kubo fetches
   them while the IPFS offer runs, if the missing files fit under
   `storage_gb` and the license allows pinning in the config's
   `territory` (below). The service first waits up to 2 minutes for
   Kubo's API to answer, since the offer hands out Kubo's client while
   Kubo starts. Kubo dials the configured `peers`, and the Kubo
   addresses in the documents of the network's providers that offer
   IPFS, at most 64 of those, all at once. Before each file, the index
   and each manifest, it dials them again once 5 minutes have passed
   since a dial that reached one of them, or 30 seconds since one that
   reached none. With gateways configured, Kubo must get the first
   missing file's root block within 30 seconds, or the files come
   from the gateways. Through Kubo the files come by `cat`, resuming from
   the partial file's length, and each one is then pinned as `model
   <name>`. Otherwise, or when Kubo fails, each file comes from the
   gateways in turn, as a catalog file comes from its URL. A file of
   64 MiB or more comes in `download_connections` parts over range
   requests, and a restart resumes it. The index and a manifest wait 15
   seconds for Kubo when gateways can send them, and 60 when none can.
5. Each file is kept only when its size and SHA-256 match the manifest,
   and a marker beside it records the check, as for a catalog model. A
   llama.cpp model's GGUF headers are then checked against b12110's type
   sizes before its engine starts, as for a catalog model.
6. While the IPFS offer runs, the files that came from the gateways, or
   were on disk already, then go into Kubo. That runs in a task of its
   own: the fetch ends first, and the engine starts meanwhile. The fetch's
   status says `adding its files to Kubo` until it ends. For each file
   that isn't pinned for the model yet and fits in the space left under
   `storage_gb`, Kubo first hashes it with `only-hash`, which stores
   nothing. The layout is the one the index's `cidProfile` names: 174
   links a node for profile 2, 1,024 for profile 1, both with CIDv1, raw
   leaves and 1 MiB chunks. Only when that CID is the manifest's does
   Kubo add the file, and the service pin it as `model <name>`. A file
   whose CID differs stays out of Kubo, and the status and the log say
   so.

The service turns Kubo's filestore on, unless `filestore = false` in
`[offers.ipfs]`, and adds the file with `nocopy`. Kubo then keeps a
reference to the file and an offset for each block in place of the
block's bytes, so the model takes its size once. Kubo takes references
only to files inside the folder that holds its repository, which is the
data folder. It reads each block from the file whenever it is asked for
one, and checks it against its CID. A file changed or deleted in the
model's folder then fails those reads, and so does every proof of
holding that draws its blocks. With `filestore = false`, Kubo adds the
file as a copy in its own store, so the model takes its size on disk
twice, as the files that come through Kubo do. With the filestore on,
Kubo's RPC API can make Kubo read any file in the data folder. The API
takes only the service's secret, which on Linux and macOS only root and
the service's user can read (an IPFS pin and a proof of holding, below).
SECURITY.md says how far that reaches.

A manifest's license can exclude territories, as ISO 3166-1 country
codes and `EU`, from pinning, serving or both:
`license.conditions.territories` lists them, and conditions bit 8 says
there are some. `territory` in the config names the countries this
computer runs in, and `ai_models::territory` compares the two. There
`EU` covers its 27 member states and the Union's parts with codes of
their own (`EU_PARTS`). `US` covers the United States' territories with
codes of their own (`US_PARTS`). `GB` covers Gibraltar and the Crown
Dependencies (`GB_PARTS`). When the license excludes one of them
from pinning, the model's files stay out of Kubo:

- they come from the gateways, never through Kubo, since Kubo hands any
  block it holds, pinned or not, to an IPFS peer that asks. With no
  gateway, the fetch fails and says so;
- no file is added to Kubo after the fetch, and the fetch's status says
  why;
- pins an earlier run took as `model <name>` are dropped. Kubo keeps the
  blocks until its garbage collection. `Registry::withdraw_excluded` also
  drops them, and has Kubo collect garbage, for every model with pins,
  on disk or not. It runs when Kubo starts, and when
  `POST /ai/v1/territory` sets the territory. It reads a manifest only
  when the index entry sets the territories bit. It fails closed: a
  model whose manifest it can't read, or that the index no longer names,
  loses its pins;
- a fetch through Kubo and an `AddJob` read the license again after they
  pin, the manifest last, against the territory as it is then, which the
  page can set while they run. If it now excludes the territory, they
  drop their pins and stop. The IPFS offer's stop aborts the territory's
  pass, as it does the pass of Kubo's start, through
  `Offers::add_ipfs_task`.

When it excludes one of them from serving, the network doesn't offer the
model (serving on the network, above). With no `territory` in the
config, both go ahead, and the log warns. The page's Models section
shows the refusal or the warning under the model, once its manifest has
been read.

A `[[serve]]` entry that the catalog lacks is a registry model. The
page's Provider screen, Models, lists the registry and fetches, serves or
stops serving a model; `6529-ai-cli registry` does the same. A model
served that way is kept in `served.json` and served again at every
start, with the engine's defaults. The service lists a registry model's
engine once its manifest is read; until the index or the manifest can be
read, it tries again every 60 seconds.

Before it fetches a served model or starts its engine, the inference
offer checks that the model fits the memory this computer gives models,
beside the models it started before (`crates/ai-service/src/fit.rs`).
The budget is `MachineProfile::model_budget` in `ai-types`, which the
API sends to the page, so the page's estimate and the check are one
rule. A model that doesn't fit stays served and isn't started, and
`ai_api::Offers` keeps why for the page. Serving one asks first, and a
serve with `force` keeps the model in `start-anyway.json`, which the
check lets through.

`6529-ai-cli registry build` makes the manifests and the index from a
table of files, such as [pins/ipfs.tsv](../pins/ipfs.tsv), and a
metadata file per registry entry, as [pins/registry/](../pins/registry/)
holds them. Several entries can take their files from one folder of the
table, such as a model's 4-bit and 8-bit files. The build fails when a
file of such a folder is in none of them. It prints each one's CID.
Each must fit one raw IPFS block of 1 MiB, so its CID is the SHA-256 of
its bytes; the tool computes it, and needs no Kubo. Adding the files to
an IPFS node with CIDv1 and raw leaves gives the same CIDs, and 6529's
IPFS origin holds the index and the manifests of `pins/registry/` under
them.

### A VM or hosting session

When the VM or hosting offer starts, on Linux only:

1. The service checks that `runsc`, or `firecracker`, the `kernel` and
   `/dev/kvm`, are where the config says.
2. It reads the machine's routes and addresses and picks the session
   range: `session_network` from the config, or the first of
   10.65.0.0/16, 10.165.0.0/16, 172.30.0.0/16 and 100.100.0.0/16 that
   the machine's own network leaves free. The log says which and why.
3. It puts the proxy's address, the range's .255.254, on a dummy
   interface named `ai6529-proxy`. It writes the firewall to
   `host/ai6529.nft` and loads it with `nft -f`, as the table
   `inet ai6529`.

Then a caller with the owner token starts a session with
`POST /ai/v1/vm/sessions`:

1. The body names an `image` (a digest and a folder inside the images
   folder), a `process` (argv, environment, working folder, user and
   group, 1000 unless set), and optionally `limits`, `policy`, `id` and
   `restoreFrom`. `kind` is `work` or `decision` for the VM offer, and
   `service` for hosting.
2. The service refuses limits above the offer's `[offers.vm.session]` or
   `[offers.hosting.session]`, an image path outside the images folder,
   and a session past `max_sessions` (HTTP 429). It checks the digest's
   form and records it, but does not hash the image.
3. The session gets the next free /30 of the range. Counting from the
   range's first address, session `n` takes the four addresses from
   `4n`: the host side of its link is `4n + 1`, and the session is
   `4n + 2`.
4. When the egress proxy listens at the session's proxy address, the
   service registers the session with the proxy by its address, under the
   requester's `policy`.
5. The gVisor backend makes the session's folder in `host/sessions/<id>/`.
   It makes `workspace.ext4`, a sparse file of the disk limit, formats it
   with `mkfs.ext4`, from a checkpoint when one is named, and mounts it
   `nosuid,nodev`. It makes a network namespace `ai6529-<n>` with one
   veth pair, and adds the pair of host-side interface and session
   address to the firewall's `sessions` set.
6. It writes an OCI bundle. The process runs as the user and group from
   the request, with only `CAP_NET_BIND_SERVICE` and no new privileges.
   The bundle sets the CPU quota, memory with no swap, and a process
   limit. It mounts the workspace at `/workspace`, and uses the image as
   the root, with writes going to an overlay in memory. The proxy variables
   (`HTTP_PROXY`, `HTTPS_PROXY` and their lowercase forms) point at the
   proxy. When the session's policy sets `record_tls`, the bundle also
   mounts the proxy's certificate authority for the session, read-only,
   and points the trust variables at it, as
   [HTTPS under TLS recording](#https-under-tls-recording) says. Then it
   runs `runsc create` and `runsc start`.
7. `POST /ai/v1/vm/sessions/<id>/exec` runs a command with `runsc exec`,
   10 minutes unless the request sets `timeoutMs`, and at most an hour.
   `POST .../checkpoint` runs `sync`, pauses the session, writes a tar of
   the workspace to `host/checkpoints/<sha256>.tar`, and resumes it.
   While the IPFS offer runs, the service also adds the tar to Kubo, as
   the next section says. The reply is the checkpoint's record: its
   SHA-256, size and time, `stored` as `ipfs` or `local`, its `cid`, and
   for a local one the `local_reason`.
   `POST .../stop` stops the session, removes its sandbox, network and
   workspace, and closes its egress records. The reply carries the
   session record, with the records' count and head. Checkpoints stay.

The firewall lets a session's interface reach one address and port, the
proxy's, and lets in replies to connections the host opened. It rejects
everything else from a session at once, and the forward chain rejects
traffic to or from every session interface. With forwarding off, a packet
for an address beyond the host would never reach the input chain. So the
prerouting chain first sends every packet from a session's link to the
proxy's address, keeping its port. The input chain then rejects it with a
TCP reset or an ICMP error, unless it is for the proxy's port.
`crates/ai-host/tests/fixtures/ai6529.nft` is the ruleset for the default
range; a unit test compares the generated ruleset with it.

A Firecracker session differs from step 5 on:

- The backend formats `workspace.ext4` the same way but never mounts it
  on the host. It makes a tap device `fc6529t<n>` in place of the
  namespace and veth pair. A cgroup under `/sys/fs/cgroup/ai6529/` holds
  the `firecracker` process to the session's CPU quota, its memory plus
  64 MiB, and the VM's threads. Under the jailer the jailer makes that
  cgroup, named after the VM's jail.
- `start` takes a warm pool's guest or restores the session's template
  when there is one, as [Templates and the warm pool](#templates-and-the-warm-pool)
  says. Otherwise it runs `firecracker`, through the jailer when it is
  on, and gives it the kernel, the image as a read-only root, the
  workspace, the tap and a vsock device. The guest's address comes from
  the kernel command line, with the `ai6529.*` arguments the init reads.
- `ai6529-init` puts an overlay held in the guest's memory over the
  image, and mounts the workspace at `/workspace` with `nosuid,nodev`. It
  makes the cgroup `session` with the session's process limit, opens
  ports below 1024 to every user, and starts the agent on vsock port
  6529.
- The backend waits until the agent runs `true` as the session's user,
  then starts the main process over a connection that stays open while
  it runs. Its exit code is the session's. When it ends, the VM keeps
  running until the session stops, so commands still run in it.
- Every command runs through `ai6529-init exec`, which joins the
  `session` cgroup, raises the open-file limit to 65,536, sets no new
  privileges and drops to the session's user and group. A command whose
  `timeoutMs` passes has its process group killed.
- A checkpoint freezes the `session` cgroup, and the agent writes the
  tar inside the guest, in the same format and order as the host writes
  a gVisor session's. The same files give the same SHA-256 on either
  backend. A checkpoint of a stopped session boots the VM again, without
  the main process, so the host never reads the workspace's file system.
- `stop` asks the agent to power the VM off. The agent sends SIGTERM to
  every process, SIGKILL after half of the 10-second grace period,
  unmounts the workspace and reboots, which ends `firecracker`. The host
  kills `firecracker` if it is still there after the grace period.

### A session with a GPU

A gVisor session on Linux can hold one whole NVIDIA GPU while it runs,
through gVisor's nvproxy, when the offer's `gpu` table allows it. `local
= true` gives GPUs to this computer's own sessions, those started with the
owner token or an app key. `network = true` gives them to sessions other
computers start over the network. Both are off unless set, in
`[offers.vm.gpu]` and `[offers.hosting.gpu]` each. The config check
refuses the table with Firecracker, and the offer's start refuses it on a
Mac and on Windows.

When the offer starts, the service reads the driver and the GPUs
(`crates/ai-host/src/gpu.rs`). With the sandbox helper, the helper reads
them at its own start, from its own config, and its `Hello` hands the
service the GPUs it gives each offer.

1. The kernel module's version, from `/sys/module/nvidia/version`.
2. `runsc nvproxy list-supported-drivers`. A driver that isn't on the
   list stops the offer, with the reason in the offer's state. On the
   g4dn.xlarge in [TESTING.md](TESTING.md), with the image's driver, it
   began: "offers.vm.gpu: not supported: this computer's NVIDIA driver is
   620.70.06, and /usr/local/bin/runsc's nvproxy supports only
   535.129.03, ...". The pinned runsc, 20261109.0, lists 34 versions,
   from 535.129.03 to 620.51.03.
3. `nvidia-smi --query-gpu=index,uuid,name,memory.total,pci.bus_id,mig.mode.current`,
   and each GPU's device minor from
   `/proc/driver/nvidia/gpus/<bus>/information`. `/dev/nvidiactl`,
   `/dev/nvidia-uvm` and each GPU's `/dev/nvidia<minor>` must be there.
4. The driver's user-space files for the `compute` and `utility`
   capabilities, and `nvidia-smi`. They are `libcuda`, `libnvidia-ml`,
   `libnvidia-ptxjitcompiler`, `libnvidia-nvvm` and five more, each of
   the driver's own version. Each comes from the first of
   `/usr/lib/x86_64-linux-gnu`, `/usr/lib/aarch64-linux-gnu`, `/usr/lib64`
   and `/usr/lib` that has it, with every link to it there.

Sessions get the GPUs `devices` names, by nvidia-smi's index or by UUID.
Left out, they get every GPU that no `[[serve]]` entry places a model on
with `gpus`. The service starts every engine with
`CUDA_DEVICE_ORDER=PCI_BUS_ID`, so CUDA in the engine counts GPUs by PCI
bus, as nvidia-smi does. An index in `gpus` then names the GPU of that
index in nvidia-smi, on a computer with GPUs of different models too. A
GPU in MIG mode never: gVisor 20261109.0's nvproxy doesn't support MIG,
so every grant is a whole GPU. The config refuses a GPU that
`devices` and a `[[serve]]` entry's `gpus` both name.

A session asks with `gpu` in `POST /ai/v1/vm/sessions`: `{}` for the
first free GPU, or `{"device": "0"}` or the GPU's UUID. The service
(`crates/ai-api/src/gpus.rs`):

1. refuses unless the offer gives GPUs to the caller: `local` for the
   owner token and app keys, `network` for a session from the network;
2. refuses a start with a sleep policy;
3. takes the first GPU asked for that no session holds, in either offer,
   and answers HTTP 429 when every one is held;
4. holds all of the GPU's memory in the fit check (`Fit::hold` in
   `crates/ai-service/src/fit.rs`), and refuses when the models started
   need that memory. Their files must stay within 85% of the GPUs'
   memory less 85% of what sessions hold. With their working memory, they
   must stay within the GPUs' memory less what sessions hold. While the session runs, a model that
   doesn't fit beside the hold isn't started;
5. puts the grant, the GPU's index, UUID, name, memory and the driver's
   version, in the session's spec and record, as `gpu`.

The gVisor backend checks the grant against its own list of GPUs, and
takes the GPU for the session: it refuses a GPU another session holds.
The VM and hosting offers' backends share one map of the GPUs' holders,
in the service and in the sandbox helper, so a GPU both offers list is
one session's in either.
The bundle then gets:

- `linux.devices` with `/dev/nvidiactl`, `/dev/nvidia-uvm` and the GPU's
  `/dev/nvidia<minor>`. gVisor turns nvproxy on for a bundle that lists
  `/dev/nvidiactl`, and the service passes runsc no `--nvproxy` flag, so a
  session without a GPU runs without nvproxy and has no NVIDIA device file;
- a read-only bind of the session's own folder, `nvidia/` in its session
  folder, at `/usr/local/nvidia`, then each driver file, read-only, onto
  an empty file of its name there, under `lib64/` and `bin/`;
- `LD_LIBRARY_PATH=/usr/local/nvidia/lib64` and `/usr/local/nvidia/bin` at
  the end of `PATH`, unless the request sets them.

A session that boots the image of this computer's programs gets the
device files only: the computer's `/usr` has the driver's files on the
loader's own path. nvproxy allows the driver capabilities `compute` and
`utility`, gVisor's default, since the service passes no
`--nvproxy-allowed-driver-capabilities`.

A session with a GPU can't sleep: the API and the backend refuse. A
suspend works, and frees the GPU; the page's resume asks for the same GPU
again. When the session ends, its GPU and its hold are free.

runsc makes a bind mount's missing mount point in the image's folder on
the host before it makes the root read-only. Every gVisor session leaves
an empty `/workspace` there if the image lacks it. A session with a GPU
also leaves an empty `/usr/local/nvidia` and empty `/dev/nvidiactl`,
`/dev/nvidia-uvm` and `/dev/nvidia<minor>` files. A session never sees
the files under `/dev`, which is a tmpfs inside the sandbox. An image's
digest in `GET /ai/v1/vm/images` changes once they are there.

### A GPU in a Firecracker session

A Firecracker VM would get a GPU by VFIO passthrough: the host hands the
whole PCI device to the VM, and the NVIDIA driver inside the guest runs
it. That takes:

- a VFIO device in Firecracker. Firecracker 1.18.0's PCI support,
  `--enable-pci`, is a transport for its own virtio devices, so the VFIO
  device is new code in Firecracker;
- an IOMMU, turned on in firmware and on the kernel's command line, and
  the GPU bound to `vfio-pci` in an IOMMU group of its own. That takes
  it from the host's NVIDIA driver, and so from the engines;
- one whole GPU for each VM, as a gVisor grant is. Splitting one takes
  MIG with its own VFIO devices, or NVIDIA's vGPU, which is licensed
  software;
- a reset between VMs that clears the GPU's state: a function level
  reset, or a reset of its PCI bus, which some GPUs and boards do badly.
  What a reset does to the GPU's memory is up to the GPU;
- the VM's memory pinned for the GPU's DMA, so it is never overcommitted
  or ballooned, and a session that never sleeps, since a snapshot can't
  hold a passed-through device's state;
- the NVIDIA kernel module for the guest kernel, Linux 6.18.63, which is
  built without modules today, and the driver's user-space files in the
  guest image that 6529 publishes;
- KVM, which bare-metal GPU instances have. The g4dn.xlarge in
  [TESTING.md](TESTING.md#gpu-sessions), a VM itself, has no `/dev/kvm`.

Together that is a change to Firecracker, to the guest and to the hosts
it runs on. The config refuses a `gpu` table with `backend =
"firecracker"`, and gVisor sessions get their GPUs through nvproxy.

### Suspending and resuming a session

A session that waits, for a person's approval or for its agent's next
wake, can give up its sandbox and keep only its workspace.
`POST /ai/v1/vm/sessions/<id>/suspend`:

1. stops the session, so nothing writes to the workspace after the
   checkpoint;
2. writes the workspace's tar to `host/checkpoints-new/`, and moves it
   to `host/checkpoints/<sha256>.tar`. For a session from the network
   it first checks the requester's `checkpoint_mb_each`; past it, the
   tar is deleted, the session starts again, and the reply is HTTP 507
   with `over_storage_limit`;
3. while the IPFS offer runs, encrypts the tar with its own key into a
   file beside it. It adds that file to Kubo with CIDv1, raw leaves,
   SHA-256 and 1 MiB chunks, unpinned, and deletes it. Then it pins the
   CID through the pin list as "checkpoint of session `<id>`", within
   `storage_gb`. The key comes from the tar's SHA-256 and the session's
   `checkpointKey`, or `keys/checkpoint.key` for a session of this
   computer's own API. When the IPFS offer isn't running, the encrypted
   file is bigger than the space left under `storage_gb`, or Kubo fails,
   the checkpoint stays on this host only, and its `local_reason` says
   why;
4. removes the sandbox, its network and its workspace, closes its egress
   records and frees its address, as stop does;
5. writes `host/suspended/<id>.json`, which is also the reply: the
   session's spec, its internet policy, the checkpoint's record with its
   SHA-256 and CID, the session record with the egress records' head, and
   the time in `suspendedMs`. The spec holds the image as a path inside
   the images folder, the process with its environment, and the limits.

A checkpoint that fails leaves the session stopped with its workspace,
and a second suspend tries again. `GET /ai/v1/vm/suspended` lists the
records, and `DELETE /ai/v1/vm/suspended/<id>` forgets one; its
checkpoint stays here and on IPFS.

A session resumes through `POST /ai/v1/vm/sessions`, with `restoreFrom`
naming the checkpoint: `{"sha256": "<64 hex>", "cid": "<CID>",
"key": "<64 hex>"}`. The SHA-256 is required. The CID is needed only
when the tar is not in this host's checkpoints folder. It says where to
fetch the encrypted file from, and the SHA-256 says what the tar must
be. `key` is the checkpoint's own key; left out, the service derives it
from the SHA-256 and the session's own key, which opens this
computer's own checkpoints. A requester on the network adds the key it
kept. A session from the network takes a tar already on this host only
when `host/checkpoints.json` shows that its key opened that tar before.

1. When the tar is not on this host, or not for this requester, the
   service asks Kubo for the CID's bytes, which Kubo fetches from the
   IPFS network when it doesn't hold them. The service opens them with
   the key, 64 KiB at a time, and hashes the tar as it writes it to a
   temporary file. It stops past the session's disk limit, or a
   requester's room under `checkpoint_mb_each`, and gives up when
   nothing arrives for 120 seconds. It keeps the tar as
   `host/checkpoints/<sha256>.tar` only when it opened and its SHA-256
   is the one the request names, and deletes it otherwise.
2. Before it makes a sandbox, the service refuses a tar larger than the
   session's disk limit. Then it reads every entry's header. It refuses
   the tar for an entry that is not a file, a folder or a symlink, for an
   absolute path or one with `..`, and for an entry under a symlink.
3. The backend unpacks the tar into the session's staging folder with
   the same checks, entry by entry. It drops setuid and setgid bits and
   builds the workspace image with `mkfs.ext4 -d`.
4. The new session's record names the tar in `restored_from`: its
   SHA-256, and the CID when the tar came through IPFS.

Under the ID of a session suspended on this host, with that session's
checkpoint, the new session resumes it. `restored_from` then names the
suspended session and the head of its egress records, the proxy goes on
recording in the same file after that head, and the suspended record is
removed. Under that ID, any other create is refused with HTTP 409 until
the record is forgotten, and so is a request for proxy credentials.

On another host the same request starts a session from the CID, with the
image at the same path in that host's images folder. Its record names
the checkpoint only, since the suspended record stays where it was
written.

The tests run checkpoints, suspend and resume against a stand-in for
Kubo, and a backend that keeps each workspace in a folder and packs and
unpacks it with `ai-host`'s own tar code. [What has run](#what-has-run)
says which of these ran on a real host.

### An IPFS pin and a proof of holding

1. When the IPFS offer starts, the service finds Kubo's `ipfs` program,
   from `kubo` in the config or the PATH. It runs `ipfs init --empty-repo`
   once, in `ipfs/` in the data folder. Each time the offer starts, the
   service writes its settings into Kubo's config, then runs `ipfs
   daemon`, and restarts it when it exits or stops answering.
2. The settings keep the RPC API and the gateway on 127.0.0.1. The
   gateway serves only what Kubo holds. UPnP port mapping, relays and
   local network discovery are off.
3. The RPC API takes one credential. The first time, the service draws
   32 random bytes and keeps them in hex in `keys/kubo-api.secret`. At
   each start of the offer it writes `API.Authorizations` with that
   secret alone, as `bearer:<secret>` for `/api/v0`, over any entry added
   by hand. It sends `Authorization: Bearer <secret>` on every call. On
   Unix the secret file and Kubo's config are 0600. Once Kubo answers,
   the service calls `id` without the secret, and stops a Kubo that
   answers that call too.
4. With `announce` off, the default, Kubo works as a DHT client and
   announces nothing, so the IPFS network gets no record that ties this
   machine's address to what it pins. With `announce = true` it
   announces what it pins, never its non-public addresses.
5. `POST /ai/v1/ipfs/pins` with a `cid` and a `requestedBy` reads the
   size the CID's root block declares. It refuses a CID whose declared
   size is more than the space left under `storage_gb`, and one that is
   not SHA-256 with a raw or dag-pb root.
6. It has Kubo pin the CID, which fetches it from the IPFS network, then
   measures the real size. When that is more than the space left, it
   unpins the CID and refuses with HTTP 507. Otherwise it adds the pin to
   `db/pins.json`. An unpin takes the pin off that list, and puts it back
   when Kubo refuses, so the next unpin tries again.
7. `POST /ai/v1/ipfs/prove` takes a challenge: the `root` CID, a 32-byte
   `seed` in hex, the number of `blocks` (at most 64), and
   `answerWithinMs`. Both sides list the blocks under the root in one
   fixed order, and the seed picks which ones to return.
8. The service reads those blocks from Kubo's own store, offline, never
   from the network, and returns each block's CID and bytes. A root that
   is not on the pin list answers HTTP 404 `not_pinned`, and a missing
   block HTTP 409 `not_held`.

A verifier hashes each block against its CID and checks the time.
`ai_storage::verify` is that check. On this machine, whoever holds the
owner token asks for a proof, and checks it. A proof from another
provider goes over the network, and the service checks it (above).
Nothing in the service sends challenges on a schedule.

### Internet access through the egress proxy

The proxy knows a client in one of two ways:

- A session of this machine, by its source address, registered when the
  session starts. The firewall's `sessions` set stops a session from
  sending with another session's address.
- A client anywhere else, by a username and password that
  `POST /ai/v1/egress/sessions` issues. The password is shown once, and
  the proxy keeps only its SHA-256.

For each request:

1. The proxy identifies the client, or answers HTTP 407.
2. It refuses the request when the client's records can't be written.
3. It checks the provider's policy, then the client's. The provider
   refuses the ports in `deny_ports`, which is port 25 unless set, any
   port missing from `allow_ports` when that is set, and hosts in
   `deny_hosts`. The client's policy has an allowlist, a denylist,
   requests a minute and bytes a day.
4. It resolves the host, checks each address, and connects only to an
   address the provider allows. With `refuse_non_public`, the default, it
   refuses loopback, private, link-local, shared and reserved addresses,
   so a name that resolves to 127.0.0.1 or 169.254.169.254 is refused as
   the literal would be.
5. Plain HTTP is forwarded without hop-by-hop headers, so the
   `Proxy-Authorization` password never reaches the site. HTTPS goes
   through `CONNECT`, and the proxy sees only the host, port, timing and
   byte counts, unless the client has TLS recording on (below). A client
   over its byte cap is cut off at that byte.
6. Each request from a known client, refused or not, adds a line to
   `host/egress/sessions/<id>.jsonl`. The line holds the time, method,
   host, port, path for a request the proxy reads, status, bytes each
   way, and the reason for a refusal or a cut. For a request it reads it
   also holds the SHA-256 of each body, and with `record_bodies` the
   bodies themselves go in `host/egress/bodies/`. Each line carries the
   SHA-256 of the line before it. The head, the number of records and the
   SHA-256 of the last line, changes when any line changes.

`GET /ai/v1/egress/sessions/<id>` returns the head and the last 50
records. `DELETE` on the same path ends a client's access and returns the
final head.

### HTTPS under TLS recording

A client whose policy sets `record_tls` has its HTTPS read and recorded.
[TLS-RECORDING.md](../crates/ai-egress/TLS-RECORDING.md) has the details;
in short:

1. When the client registers, the proxy makes an ECDSA P-256 certificate
   authority for it, in memory, valid for 30 days. With an allowlist
   that names hosts, its name constraints permit those hosts only. The
   provider's `allow_tls_recording = false` refuses the registration.
2. A gVisor session gets the authority at `/etc/6529-ai/`, over the
   image's system trust bundles, and in `SSL_CERT_FILE` and the other
   variables tools read. Issued credentials carry its certificate in
   `tlsCa`.
3. On a `CONNECT`, after the usual checks, the proxy opens TLS to the
   site and checks its certificate against the operating system's roots.
   It then answers 200 and checks that the client's TLS names the same
   host.
4. It finishes the client's handshake with a certificate for the host,
   signed by the client's authority, and reads HTTP/1.1 inside. HTTP/2
   is never offered.
5. A request inside that names another host gets HTTP 421. Each other
   request is checked as plain HTTP is, and served through a credential
   route when one of the client's routes has its host and path. Its
   record carries `tls: "recorded"`.
6. A site that asks for a client certificate, a client that refuses the
   proxy's certificate, and a client that offers no HTTP/1.1 can't be
   read. The client's `tls_unrecordable` refuses them, the default, or
   tunnels them, and `tls_passthrough` tunnels hosts from the start. The
   record says which, and why, in `tls_reason`.

Ending the client's access drops the authority's key. Nothing writes it
to disk.

### A request through a credential route

A credential route lets a session call an outside API without holding
the API's credential, such as a token for a code host. You add a route
with `POST /ai/v1/egress/routes`, or in the page's Provider screen: a
name, an HTTPS base URL, where the API takes the secret, and the secret.
The secret goes in `Authorization: Bearer <secret>`, in a header you
name, or in a query parameter you name. `POST /ai/v1/egress/sessions`
gives a session routes by name, in `routes`.

The session calls `http://<proxy>/<route>/<path>` with its proxy
credentials. It can send that request to the proxy as to any server, or
through the proxy as `curl -x` does: the proxy takes a request addressed
to its own address and port as a route request. The proxy then takes
these steps:

1. It refuses a route the session wasn't given, or that doesn't exist,
   with HTTP 403. Both get the same answer, so a session can't probe for
   route names.
2. It refuses a path that would leave the base URL, with HTTP 400. Such
   a path has a `.` or `..` segment, raw or percent-encoded, even behind
   an encoded slash or before a `;`. A backslash, an empty segment and a
   bad escape are refused too.
3. It checks the provider's policy and the session's against the base
   URL's host and port, resolves the host, and refuses an address that
   isn't public, as for any request.
4. It opens TLS to the host and checks the certificate against the
   operating system's root certificates.
5. It drops the hop-by-hop headers, `Proxy-Authorization` among them,
   and every value the session put where the secret goes. It sets `Host`
   to the base URL's, and adds the secret.
6. It sends the request to the base URL with the session's path after
   it, and streams the answer back.

The record names the route, and holds the path the API got without the
secret, the status and the bytes each way. In place of the secret it
keeps `credential_sha256`: the SHA-256 of the header value, or of the
`name=value` query pair, that carried it. A request refused before TLS
has no such hash, since no secret left the proxy.

The routes and their secrets live in `secrets/egress-routes.json` in the
data folder, away from the records, so a copy of the records for an
audit holds no secret. The service writes the file through a new file
renamed over the old one. On Unix the folder is 0700 and the file 0600.
`GET /ai/v1/egress/routes` lists the routes without their secrets.
`DELETE /ai/v1/egress/routes/<name>` removes one and takes it from every
session that had it, so a route added later by the same name is given to
no one. No answer of the API holds a secret, and nothing logs one.
Nothing compares a secret either: the proxy only sends it on.

Under TLS recording, a route also serves an HTTPS request the session
sends to the route's base URL itself. The request's host and port must
be the base URL's, and its path at or under the base URL's path. The
proxy adds the secret and records the route as above.

Routes work, and can be added, listed and removed, only while the
internet access offer is on. A VM or hosting session of this machine
can't be given routes yet; only issued credentials can.

The tests run the proxy against a local HTTPS server whose certificate
they make at test time. Each test file is in [TESTING.md](TESTING.md).

### Turning an offer on or off

The Provider screen's switches call `POST /ai/v1/offers/{offer}` with
`{"enabled": true}` or `false`. Like every route under `/ai/`, it answers
only the owner token or a signed-in session, on 127.0.0.1 and [::1]: an
app key gets HTTP 403, and gateway mode has no such route. `crates/ai-service/src/offers.rs`
does the work:

1. The service writes the choice to `offers.json` in the data folder,
   through a new file it renames over the old one. If that fails, it
   answers HTTP 500 and changes nothing.
2. One lock covers every start and stop, the ones at the service's start
   included, so they run one at a time.
3. Turning an offer off shows it `stopping`, stops what it runs, then
   shows it `off`:
   - inference stops preparing models, stops every engine and forgets the
     models, so `/v1/models` lists none and chat on this computer stops.
     A download stopped there resumes at the next start;
   - VMs or hosting end each of the offer's sessions, as
     `POST /ai/v1/vm/sessions/<id>/stop` does, and keep their
     checkpoints. With neither offer left, the service takes the
     sessions' network and firewall down;
   - IPFS stops Kubo. Its repository, `ipfs/`, and `db/pins.json` stay
     for the next start;
   - internet access stops the proxy and ends every client's access,
     issued credentials and sessions alike. Their records stay.
4. Turning an offer on runs the same start as at the service's start,
   with the config's settings for that offer, or the defaults where the
   config has no table. It checks the settings first, as the config
   check does. An offer that can't start shows `failed` with the reason,
   such as VMs on Windows, Kubo not found, or no model in `[[serve]]`. An
   offer that runs or starts already is left alone; one that failed is
   cleared away and started again.
5. The answer is the offer's state once it is no longer starting or
   stopping, or after 10 seconds.

The sessions' network comes up with the first of VMs and hosting, and
goes down with the last. While it is up and the config names no
`listen`, the proxy also listens where sessions reach it. The firewall's
address for the proxy is settled when the network comes up. With
`listen` set, turn internet access on before VMs or hosting, or sessions
reach no proxy until both are off and on again. A session that
starts while internet access is off stays without it after internet
access is turned on.

The tests turn internet access, IPFS against the stand-in for Kubo, and
inference with an engine that already runs, off and on again. Turning
VMs or hosting off has run only against a fake sandbox, and taking the
sessions' network up and down while the service runs has not run.

## The data folder

The data folder is `data_dir` in the config, else `AI_6529_DATA`, else
`%LOCALAPPDATA%\6529-ai` on Windows, `~/Library/Application
Support/6529-ai` on macOS, and `$XDG_DATA_HOME/6529-ai` or
`~/.local/share/6529-ai` on Linux. The command line takes `--data`, else
`AI_6529_DATA`, else the same platform folder. It does not read the
config.

| Path | Holds | Written when |
| --- | --- | --- |
| `6529-ai.toml` | The config, when `--config` is not given | You write it |
| `offers.json` | Each offer switched on or off in the page, such as `{"ipfs": true}` | A switch in the page, or `POST /ai/v1/offers/{offer}` |
| `network.json` | How this computer takes part in the network, chosen on the page, such as `{"use": true, "serve": false}`, and what the page set beside it: `transport`, `offer`, `whom` (`requireAccount`, `allowAccounts`), the `providers` it added, and the keys of providers from the config `removed` on this computer. It wins over `enabled`, `transport`, `offer`, `offers`, `require_account` and `allow_accounts` in `[network]` | A choice on Provider, Start or Network, `POST /ai/v1/network`, `POST /ai/v1/network/settings`, or a provider added or removed with `POST /ai/v1/network/providers` and `.../providers/remove` |
| `territory.json` | The countries this computer runs in, set on the page, such as `["DE"]`. It wins over `territory` in the config | Save beside the territory under Provider, Machine, or `POST /ai/v1/territory` |
| `run/api.json` | The API's URL, the owner token, the process ID and the API version. On Unix `run/` is mode 0700 and the file 0600. Removed on a clean stop | Every start; the owner token is new each time |
| `run/login-url` | A one-time sign-in link, 0600 on Unix. A stop leaves it, and its token dies with the process | Every start |
| `keys/serving.key` | This computer's Ed25519 serving key: its secret and public key in hex. On Unix `keys/` is 0700 and the file 0600 | The first time the account is read or drafted, or the network starts with something to offer |
| `keys/peer.key` | A provider's libp2p peer key on the network, with its peer ID. On Unix 0600, like the serving key | The network starts with a model or another offer to make |
| `keys/sessions.json` | The secret of each session this computer runs on another provider, with the provider's peer ID and the session's ID, and the key of each of their checkpoints by SHA-256, in hex. On Unix 0600, like the serving key | A session starts on another provider, or one ends, or an answer names a checkpoint |
| `keys/checkpoint.key` | The key this computer's own sessions' checkpoints are encrypted under on IPFS: 32 random bytes in hex. On Unix 0600, like the serving key | The VM or hosting offer first starts |
| `tor/state/` | Arti's state: its guards, its vanguards, and in its keystore the onion service's key under the nickname `ai-net`. Arti keeps it closed to other users, and refuses a folder from the data folder down that others can write | The network starts on `tor` or `both` |
| `tor/cache/` | Arti's directory cache, a SQLite database | Tor connects |
| `keys/kubo-api.secret` | The secret Kubo's RPC API takes: 32 random bytes in hex. On Unix 0600, like the serving key | The IPFS offer first starts |
| `account/<account>-<n>.json` | A draft or signed authorization: its network's NETWORK_ID, typed data, digest, each key's proof, and once signed the wallet's signature. `.typed-data.json` beside it holds the typed data alone, for signing tools | A draft; its signature |
| `run/engines/<model id>/` | Each engine's working folder | An engine starts |
| `ui/port.json` | The local port, drawn once from 40,000 to 49,151 | The config has no `port` |
| `db/ai.sqlite` | Keys, as SHA-256, with names, models, origins and expiry | First start |
| `models/<model id>/<file>` | A checked model file | A download passes |
| `models/<model id>/<file>.verified` | The SHA-256, size and modification time of the checked file | A file is checked |
| `models/<model id>/<file>.part` and `.segments` | A download under way, and how far each part got | During a download |
| `registry/<name>/<file>` | A registry model's checked file, with the same `.verified`, `.part` and `.segments` files beside it | A fetch from the registry |
| `served.json` | The registry models served from the page or the command line, such as `["qwen3-4b-gguf"]` | Serve here or Stop serving, or `6529-ai-cli registry serve` |
| `start-anyway.json` | The served models that start even when they don't fit this computer's memory, in the same form | Serve anyway, or `6529-ai-cli registry serve NAME --anyway`; Stop serving takes a model out |
| `db/pins.json` | The IPFS pin list: each CID, its size, who asked and when | A pin, or a checkpoint while the IPFS offer runs |
| `ipfs/` | Kubo's repository. Its `config` holds Kubo's private key and the RPC API's secret, 0600 on Unix | The IPFS offer starts |
| `logs/kubo.log` | Kubo's output | The IPFS offer runs |
| `host/egress/sessions/<id>.jsonl` | Egress records, one file per client. A session on another VM host whose connections come through the egress tunnel is the client `net-<tag>-<session>` | The internet access offer runs |
| `host/egress/bodies/` | Bodies of the requests the proxy reads, plain HTTP and HTTPS under TLS recording, by SHA-256, for clients that ask for them | `record_bodies` is on |
| `secrets/egress-routes.json` | Credential routes, each with its secret in plain text. On Unix `secrets/` is 0700 and the file 0600 | A route is added or removed |
| `upstreams.json` | The closed models' APIs added in Settings: each one's ID, kind, name, base URL, chosen models, the model list last read and the names seen in Choose models, never a key | A company is added or removed, its models chosen, or its list read, once a day by itself |
| `tools.json` | Which chat tools are on, and the folders picked for chats, by ID and path | A tool is turned on or off in Settings, or a chat picks a folder |
| `loras/<sha256>.safetensors` | A LoRA the owner added on the Image screen, named by its SHA-256 once its safetensors header passed the check | A LoRA is added; deleted with it |
| `loras/loras.json` | Each LoRA's ID, name, family, size and when it was added. A file no entry names goes at the next start | A LoRA is added, changed or deleted |
| `keys/search-<provider>.key` | The search API key for Brave Search or Tavily, in plain text, with a closed model's key's permissions | A key is saved in Settings; deleted when it is removed |
| `tools/egress/sessions/chat-tools.jsonl` | The tools' proxy records: each page read, with its host, path and status, and each request to an MCP server that isn't on this computer | A tool reads a page, or Chat reaches such a server |
| `mcp.json` | Whether the MCP server is on, the folders shared with MCP clients by ID, whether `ask_model` is offered, and for each app key's ID the tools its calls run without asking | A change under MCP in Settings, or Allow from now on |
| `mcp-servers.json` | The person's MCP servers: each one's ID, name, address or command and arguments, its environment variables' names, whether it and each tool are on, and the tools that run without asking. Never a token | A server is added, changed or removed |
| `keys/mcp-server-<id>.json` | A server's token, or a command's environment variables, in plain text, with a closed model's key's permissions | The server is added; deleted when it is removed, or at a start when no server in the list names it |
| `mcp/<id>/` | The working folder of a server that runs as a command | The server first runs |
| `keys/upstream-<id>.key` | That company's API key, in plain text. On Unix 0600, like the serving key; on Windows the data folder's ACL, which the service sets again first | The company is added; deleted when it is removed |
| `host/ai6529.nft` | The sessions' firewall | The VM or hosting offer starts |
| `host/images/` | Images sessions can boot. `images_dir` names another folder | You put them there |
| `host/images/oci-<hex>`, `oci-<hex>.ext4` and `.oci-<hex>*.oci.json` | An image made from a container image, for gVisor and for Firecracker, and the record of its reference, digests and layers | A pull of a container image, with no sandbox helper |
| `host/oci/blobs/sha256/<hex>` | A container image's layers, by SHA-256, at most 16 GiB | A pull |
| `host/oci/egress/` | The pulls' proxy's records of each request | A pull |
| `host/sessions/<id>/` | A session's workspace image and staging folder. For gVisor also its mount point, OCI bundle and `runsc.pid`, and under TLS recording `trust/`. For Firecracker `console.log`, and without the jailer its sockets. `workspaces_dir` names another folder | A session runs |
| `host/sessions/.templates/<key>/` | A Firecracker template: `template.vmstate`, `template.memory`, `key.json` and the template's `console.log` | The first session of a key starts with `firecracker_snapshots` on |
| `host/sessions/.jail/` | The jailer's chroots, one per running VM, and in `files/` copies of images and kernels from another file system | A VM runs under the jailer |
| `host/sessions/.pool/` | The warm pool's VMs without the jailer, and every pool VM's console log | `firecracker_warm_pool` is above 0 |
| `host/checkpoints/<sha256>.tar` | Checkpoints, and tars fetched by CID for a restore | A checkpoint is taken, or a fetched tar matches its SHA-256 |
| `host/checkpoints-new/` | Checkpoints and fetched tars before the host keeps them, and the encrypted files on their way to Kubo. Emptied when the VM or hosting offer starts | A checkpoint, a fetch or an add to Kubo |
| `host/checkpoints.json` | For each checkpoint of a session from the network: a hash of each key that opened it, its size, and the requesters it counts against | Such a checkpoint is kept or restored |
| `host/suspended/<id>.json` | A suspended session's spec, environment included, its policy, its checkpoint's SHA-256 and CID, and its record | A suspend; removed when the session resumes here or is forgotten |

The service's own log goes to stderr, with a UTC time on each line, at
the level `AI_6529_LOG` sets: error, warn, info, debug or trace, info
unless set. Each engine's output goes into the same log, line by line, under the
model's ID.

Sessions also make things outside the data folder. A gVisor session
makes runsc's state in `/run/ai6529/runsc`, a cgroup `/ai6529/<id>`, a
network namespace `/run/netns/ai6529-<n>` and a veth pair `v6529h<n>`
and `v6529g<n>`. A Firecracker session makes a tap device `fc6529t<n>`
and a cgroup under `/sys/fs/cgroup/ai6529/`. Both offers share the dummy
interface `ai6529-proxy` and the nftables table `inet ai6529`. A clean
stop removes the table and the interface.

On AWS, bootstrap.sh uses `/opt/6529-ai` as the data folder and adds its
own files there. `cache/` holds downloaded archives and `src/` the engine
builds. `bin/` holds the service, the command line, Kubo, runsc and
Firecracker, and `rust/` the toolchain. For Firecracker it puts the
guest kernel in `host/kernels/` and the guest image in `host/images/`.

## The config

The config is a TOML file. The service reads it once, at start, and
refuses to start on an unknown key, a wrong value, or a combination that
can't run. Relative paths in it are read from the config's own folder.
The examples are in [deploy/aws/](../deploy/aws/):

- [6529-ai.toml](../deploy/aws/6529-ai.toml), the GPU demo, with
  comments on its keys;
- [cpu-test.toml](../deploy/aws/cpu-test.toml), all five offers on a
  machine without a GPU;
- [a100-test.toml](../deploy/aws/a100-test.toml),
  [h100-test.toml](../deploy/aws/h100-test.toml) and
  [h100x8-test.toml](../deploy/aws/h100x8-test.toml), smaller GPU layouts;
- [firecracker-test.toml](../deploy/aws/firecracker-test.toml), VM and
  hosting sessions in Firecracker on a bare-metal instance;
- [registry-cpu.toml](../deploy/aws/registry-cpu.toml),
  [registry-one-gpu.toml](../deploy/aws/registry-one-gpu.toml),
  [registry-h100x8.toml](../deploy/aws/registry-h100x8.toml),
  [registry-a100x8.toml](../deploy/aws/registry-a100x8.toml) and
  [mac-test.toml](../deploy/aws/mac-test.toml), which serve models from
  the interim registry with no catalog.

| Key or table | Holds |
| --- | --- |
| `mode` | `"local"`, or `"gateway"`, which needs `listen` |
| `data_dir`, `catalog`, `port`, `listen` | Where the data folder and the catalog are, and where to listen. The catalog can be left out when every served model comes from the registry |
| `disk_reserve_gb`, `parallel_downloads`, `download_connections` | Download limits: 20, 2 and 8 unless set. `download_connections` is from 1 to 64 |
| `territory` | The countries this computer runs in, as ISO 3166-1 alpha-2 codes, such as `["DE"]`, checked against registry models' licenses. Left out, such models get a warning |
| `[engines]` | `llama_server`, `whisper_server` and `sd_server`: the engine programs |
| `[[serve]]` | One model to serve: `model`, and optionally `gpus`, `context`, `parallel`, `args`, or `url` for an engine that already runs on loopback. A model the catalog lacks is a registry model |
| `[registry]` | `index`, the index's CID, or `index_file`; `gateways`, the IPFS gateways' base URLs, each HTTPS or plain HTTP to loopback; `peers`, multiaddrs Kubo dials first |
| `[offers.inference]` | `enabled`. Left out, inference is on when `[[serve]]` lists a model |
| `[offers.ipfs]` | `enabled`, `kubo`, `storage_gb`, `announce`, `announce_addrs`, `api_port`, `gateway_port`, `swarm_port`, `filestore` (on unless `false`) |
| `[offers.vm]`, `[offers.hosting]` | `enabled`, `backend`, `runsc`, `platform`, `firecracker`, `kernel`, `firecracker_vsock`, `firecracker_jailer`, `jailer`, `firecracker_snapshots`, `firecracker_warm_pool`, `images_dir`, `workspaces_dir`, `max_sessions`, `session` limits, `privileged_prefix`, `session_network` |
| `[offers.vm.gpu]`, `[offers.hosting.gpu]` | `local` and `network`, off unless set, and `devices`, the GPUs by index or UUID: every GPU no `[[serve]]` entry places a model on, unless set. [A session with a GPU](#a-session-with-a-gpu) |
| `[offers.internet_access]` | `enabled`, `listen`, and `policy` with `deny_hosts`, `deny_ports`, `allow_ports`, `refuse_non_public`, `max_kept_body_bytes`, `max_session_records_bytes` (256 MiB unless set), `max_session_kept_bytes` (1 GiB) and `allow_tls_recording` |
| `[guard]` | `low_priority`, `pressure_url`, `poll_seconds` |
| `[metrics]` | `enabled` turns `GET /metrics` on, for the owner token, the page's session and app keys with the `metrics` scope; `without_key` also answers a request with no key. Both off unless set |
| `[chain]` | `enabled`, off unless set. `api`, the chain API's base URL, HTTPS or plain HTTP to loopback. `network_id`, else the network the API's first answer names; drafts for a wallet need it set. `refresh_seconds`, `max_lag_minutes` and `max_fee`, 300, 60 and "0.1" unless set |
| `[chain]`, its clock | `clock`, `computer` unless set. `chain` takes "now" from the newest block, at the chain's pace, for a test chain whose clock runs fast; never a live chain. A short `refresh_seconds` keeps it close |
| `[network]` | `enabled`, `show_in_page` (on unless set), `name` (`6529-ai-test-1` unless set), `listen`, `announce`, `providers`, `offer` (models from `[[serve]]`, registry models served from the page, or `"*"` for all), `offers` (any of `vm`, `hosting`, `ipfs` and `internet-access`), `prove_account`, `dial_private_addrs` (off unless set) |
| `[network]`, a provider's lists and limits | `allow_accounts`, `deny_accounts`, `allow_peers`, `deny_peers`, `require_account`, and `max_concurrent`, `max_concurrent_each` and `requests_per_minute`, 8, 2 and 30 unless set. `session_uids`, `[1000]` unless set, and `checkpoint_mb_each`, 8,192 |
| `[network]`, a provider's prices | `price_in_per_m` and `price_out_per_m`, in $fake6529 per million tokens, free unless set. A priced model is served only on a payment channel of the 6529 chain |

`providers` in `[network]` lists the providers to use, each a contact
address, or a table with `contact`, 1 to 3 addresses, and `account`.
`show_in_page = false` in `[network]` hides the network from the page;
its routes answer as before. The release's configs set it to `true`. A
`[network]` section that matches, line for line, the one release.py
wrote from `0.1.0-rc.1` to `0.1.0-rc.9.1` reads as `true`, so an update
that keeps such a config shows the network too, still off. A section
its owner changed keeps its `false`.
`transport` in `[network]` is `tor` unless set in local mode, `direct`
unless set in gateway mode, or `both`. `allow_direct` lets a computer on
`tor` dial a provider whose contact gives no onion address.

`crates/ai-service/src/config.rs`, `offer_config.rs` and `network.rs` hold every key,
its default, and the check behind each refusal. Each table gives its
offer's settings; `storage_gb` is 10 unless set, the limit Kubo itself
sets. Each offer but inference is off unless its table turns it on. On
Windows the service refuses a config that turns on the VM or hosting
offer.

`offers.json` in the data folder holds the switches' positions, and the
service applies it over the config at every start. When both set an
offer, `offers.json` wins; the config's `enabled` decides only for an
offer never switched in the page. The service never writes the config.

The catalog is a second TOML file that lists models, as
[demo-catalog.toml](../deploy/aws/demo-catalog.toml) and
[cpu-catalog.toml](../deploy/aws/cpu-catalog.toml) do. Each `[[model]]`
has an `id`, an `engine` (`llama-cpp`, `whisper-cpp`,
`stable-diffusion-cpp` or `upstream`), a `modality` (`chat`,
`embeddings`, `image` or `speech-to-text`), a `license`, and either files
or an upstream. `args` adds engine flags the model needs, and
`capabilities` can say `vision` for an upstream model that reads
images. Each `[[model.file]]` has a `name`, a `role`, an HTTPS
`url`, a `sha256` and a size in `bytes`. A file's role says which engine
flag gets it. An upstream names its `base_url`, its `model` name there,
and `key_env` or `key_file`, where the service reads the key at start.
The key itself never goes in the catalog.

## Trust model

### What each part trusts

- The service trusts its config and catalog. The catalog's SHA-256 is the
  only thing that decides whether a downloaded file is right, so a wrong
  hash in the catalog gets a wrong file accepted.
- The service trusts the registry index whose CID the config names, as it
  trusts the catalog. Whoever published that index decides which models
  it lists and which hashes their manifests pin. Nothing signs the index.
  The CID binds its bytes, so no gateway or IPFS peer can change what it
  says.
- The service trusts the engine programs, Kubo, runsc, Firecracker and
  the guest kernel that the config names, and runs them with its own
  user's rights.
- Kubo trusts a call to its RPC API that carries the service's secret,
  and refuses any other. Root and the service's user can read the secret,
  in `keys/kubo-api.secret` and in Kubo's config; so can anyone who reads
  the data folder on Windows.
- The service takes `territory` in the config on the provider's word. A
  config that leaves it out, or names the wrong country, gets a registry
  model pinned and offered where its license doesn't apply.
- The service trusts the files in its data folder. A model file that
  keeps its pinned size and the modification time in its marker is not
  hashed again, so anyone who can write to `models/` can replace a file
  without the service noticing. `offers.json` decides which offers
  start, so anyone who can write it turns offers on at the next start.
- The page trusts its session cookie, and the service trusts a cookie
  only from its own list of sessions. The service trusts nothing the
  page says about the account: it checks every signature itself.
- A signed-in session, like the owner token, can turn any offer on or
  off: start Kubo, whose port 4001 is open to the network, or end every
  session and stop chat on this computer.
- The command line trusts `run/api.json`. Before it sends the owner token
  it checks the service's identity: it sends a random 32-byte challenge
  to `/ai/v1/identity` and expects the HMAC-SHA256 of it keyed with the
  token. A program that took the port without the token can't answer.
- The engines trust the service: they get requests only from it, over
  loopback. llama-server also checks a random key the service gives it in
  `LLAMA_API_KEY`, which other programs on the machine don't have.
  whisper-server and sd-server take no key.
- The egress proxy trusts a session's source address, because the
  firewall's `sessions` set ties each address to its own interface.
- For a credential route, the egress proxy trusts the operating system's
  root certificates. Anyone who can get a certificate for the route's
  host from an authority the system trusts can pose as the API and
  receive the secret.
- On the AWS setup with the VM or hosting offer on, the service runs as
  root, and so do the engines, Kubo, and runsc or Firecracker, which it
  starts. Without those two offers, bootstrap.sh runs it as the system
  user `ai`. bootstrap.sh reads the config for this, not `offers.json`.
  Turning VMs and hosting off in the page leaves the service running as
  root. A service run as `ai` can't start them from the page: it has no
  root, and bootstrap.sh installed neither runsc nor Firecracker.

### An attacker on the network

- The local API listens on 127.0.0.1 and [::1] only. Nothing on the
  network reaches it unless something on the machine forwards the port,
  as the AWS setup does through an SSM session.
- A web page on another site can't use the local API by rebinding its
  name to 127.0.0.1: the Host check refuses its name. A page can't use a
  key unless the key lists the page's origin.
- Downloads use HTTPS, and the operating system checks each server's
  certificate (`ai_models::tls`). Windows checks it with CryptoAPI,
  which fetches a root Microsoft trusts and the store lacks yet; macOS
  with the Security framework; Linux with webpki and the system's roots. An
  attacker who breaks that, or controls the model host, still can't get
  a file accepted unless its SHA-256 matches the pin. They can waste the
  download and make it fail.
- Upstream keys go only to an HTTPS `base_url`, or plain HTTP on
  loopback, and never follow a redirect.
- The gateway speaks plain HTTP on `listen`. Anyone on the path between
  a client and the gateway can read its API key, prompts and replies.
  Put a TLS proxy in front of it. The gateway has no rate limit.
- Kubo listens on port 4001 on every address, and serves the blocks it
  holds to any IPFS peer that connects, with `announce` on or off. The
  peers it contacts see its address.
- A checkpoint pinned in Kubo is among those blocks, encrypted with its
  own key. A peer that asks for its CID learns its size and that this
  computer holds it, and reads nothing of the workspace without the key.
- So is every registry file pinned for a model. A peer that asks for one
  learns that this computer holds it. On the network, the provider
  document gives Kubo's addresses and peer ID to every peer while the
  IPFS offer runs there, so anyone on the network can connect and ask.
- The egress proxy's address on the session range is reachable only from
  the sessions and the machine itself: the firewall drops packets to it
  from any other interface. A proxy that `listen` puts on another address
  takes proxy passwords in plain HTTP.

### A web page in the owner's browser

- A page on another site can't sign you in: a sign-in link it opens
  has `Sec-Fetch-Site: cross-site`, and the service redirects without
  spending the token. Wrong tokens cost nothing, so no page can lock you
  out by guessing.
- It can't use the session: the cookie is `SameSite=Strict`, so the
  browser doesn't send it with another site's requests, and the Host
  check refuses a name rebound to 127.0.0.1. A change also needs the
  CSRF token, which only the page reads, and the page's own Origin.
- The session's limit: a program on this computer that can read the
  browser's cookies can use the session for up to 7 days from its last
  use, or until you sign out. A restart doesn't end it.

### The account and the serving key

The provider is the holder of a 6529 account. The account's wallet signs
an authorization that lists the serving keys allowed to serve for it,
one per computer, at most 64. The authorization is the validator's grant,
with the domain name "6529 AI", its own sentence, the NETWORK_ID of the
one network it serves on, and no shares or reference block.

- The wallet signs typed data the page checked, and the service keeps it
  only when the signature recovers to the account. A signature by any
  other wallet is refused.
- The message names one network in `networkId`, so the wallet shows it,
  and an authorization signed for one network counts on no other: rebuilt
  with another NETWORK_ID, its signature recovers to another address.
  Without the chain, NETWORK_ID comes from the network's name alone, so
  two networks given the same name share their authorizations.
- Each key carries a proof, the key's Ed25519 signature over the account,
  the network family and the network. No account can list a key whose
  computer didn't offer it to that account on that network.
- The authorization can't move NFTs or funds: it is typed data under a
  domain with no chain ID and no contract, so no chain executes it.
- While this computer serves on the network, its provider document
  carries the authorization, and every computer on the network checks it.
  It lets this computer's key sign provider documents, offers and
  receipts there, and nothing else.
- The service doesn't check the account: whether the wallet holds TDH,
  or which wallets are consolidated with it.

### A stolen machine

A thief who has the machine, or its data folder, has its secrets in
plain text. `keys/serving.key` holds the serving key, and `run/api.json`
the owner token. `run/login-url` holds any sign-in link,
`secrets/egress-routes.json` every credential route's secret, and
`keys/sessions.json` the secret of each session this computer runs on
another provider, with its checkpoints' keys. `keys/checkpoint.key`
opens the checkpoints of this computer's own sessions on IPFS.

- With the serving key they can sign as this computer: join codes, and on
  the network its provider documents, offers, receipts and account
  proofs. That lasts until an authorization that leaves the key out
  reaches the network. The key alone can't sign an authorization or move
  NFTs or funds; only the account's wallet can.
- With the owner token or a link they can use the whole API, drafts
  included. A draft does nothing until the account's wallet
  signs it.
- With `keys/sessions.json` they reach those sessions from any computer
  on the network: run commands in them, read and copy their workspaces,
  forward their ports, suspend and stop them. A session started while
  the provider asked for an account also needs a proof of that account,
  which the serving key gives them while an authorization lists it.
  Nothing revokes a session's secret; stopping the session ends what it
  reaches.
- The holder stops the stolen key from another computer of the account:
  Keys, Stop a lost computer's key. The new authorization reaches the
  network in the provider documents of a computer that still serves, and
  every computer that takes it drops the stolen key's documents. "Stop
  every key" lists no key, so no provider document can carry it: until
  the chain carries authorizations, that stop reaches nobody.
- On Windows `keys/serving.key` takes the data folder's permissions. The
  default data folder under `%LOCALAPPDATA%` is the user's own; another
  program running as that user can read the key on any system.

### A malicious agent inside a session

The agent controls every process in its session. It can't call the
management API: the session never gets the owner token, and no network
path from the session reaches the API.

- With `backend = "gvisor"`, each session runs in gVisor, which handles
  the session's system calls in user space instead of passing them to
  the host kernel. With the VM or hosting offer on, the service and runsc
  run as root, so a flaw that lets code out of gVisor's sandbox lands on
  a host where root processes run.
- With `backend = "firecracker"`, each session is a VM with its own
  kernel, and KVM's hardware virtualization stands between it and the
  host. The session reaches the host only through Firecracker's emulated
  devices: the serial console, a block device for the image, one for the
  workspace, the network card and vsock. Firecracker applies its own
  seccomp filters to each of its threads.
- Under the jailer, a flaw in Firecracker gives the session a process
  with no capabilities, running as the VM's own user. Its chroot holds
  the VM's image, workspace, kernel or snapshot, and sockets, and nothing
  else, so no other session's files. The image, the kernel and a
  template's files are root's and read-only to it. It is in a PID
  namespace where no other process is visible, and in a cgroup at the
  session's limits. From there it reaches the host kernel through
  Firecracker's seccomp filters. A flaw in KVM, or in a kernel call
  those filters allow, still reaches the host. The jailer's user IDs,
  from 6,529,000, need no account on the host. Another program that runs
  under one of them can reach that VM's files and processes. The IDs of
  VMs of no session's repeat after 65,536 of them, so a session that has
  held a warm pool VM's ID that long shares it with a newer VM.
- The jailer leaves Firecracker in the host's network namespace, where
  the session's tap device is. A flaw in Firecracker that its seccomp
  filters let open a socket reaches the host's network and its loopback
  services as the VM's user. A namespace of the VM's own would need the
  tap device moved into it and a link back to the host, as gVisor's
  sessions have; that is not built.
- Without the jailer, as with `firecracker_jailer = "off"` or where it
  can't run, Firecracker runs as the service's user: root on the AWS
  setups. A flaw in Firecracker or KVM then gives the session that
  user's rights on the host. Sessions from the network run so only when
  the config says `"if-possible"` or `"off"` itself.
- A session that starts from a template, or from the warm pool, shares
  memory pages with every session of that template until it writes to
  them: Firecracker maps the template's file copy-on-write. The file
  holds a guest that booted for no session, with no session's data or
  keys in it.
- Shared pages open a cache side channel between those sessions, of any
  requester. A session can flush a shared page from the CPU's cache and
  time its next read of it (Flush+Reload). A fast read means another
  session read the page in between, so it learns which code of the
  guest's kernel or programs another session ran, and when. It learns
  nothing of what another session wrote, since a write copies the page.
  A computer whose sessions mustn't share pages sets
  `firecracker_snapshots = false`.
- Before such a guest runs anything of the session's, its kernel has
  reseeded twice. The first reseed is the kernel's own, at the new VM
  generation ID Firecracker gives each load. The second is the agent's,
  after it adds 64 bytes from the host. The agent also writes a new
  machine ID and the session's host name. If any of these fails, the
  guest refuses the session and the session boots. So
  `/dev/urandom`, `getrandom`, the boot ID and the new machine ID differ
  between two sessions of one template. The template test in
  [TESTING.md](TESTING.md) found all four different in each of its runs.
- What the guest's kernel made before the snapshot is shared, though.
  That is the layout KASLR chose, the init's and the agent's stack
  canaries, and the secrets the kernel draws once at boot, such as its
  hash tables' seeds. A session that learns these in its own guest knows them for
  every guest of its template. That helps only an attack on a guest's
  own kernel or agent from inside that guest, which the session already
  controls. The ACPI tables, the MAC address `06:65:29:ff:ff:fe` and the
  devices' places are the same in each guest too.
- Inside the session, processes run as user 1000 unless the request sets
  another, with no new privileges. In gVisor they keep only
  `CAP_NET_BIND_SERVICE`. In Firecracker they have no capabilities, every
  port is open to them, and the image has no setuid files. Writes outside
  `/workspace` go to memory. The session never writes the image; runsc
  itself leaves empty mount points in a gVisor image's folder, as
  [A session with a GPU](#a-session-with-a-gpu) says. In a VM, the
  guest kernel and the agent run as root inside it. A process that gets
  root in the guest controls the VM, and still meets KVM and Firecracker
  at its edge.
- The session's only route out is the egress proxy. The firewall rejects
  any other packet from the session's interface, and forwards nothing to
  or from it. The smoke test checks that a direct connection fails within
  4 seconds.
- Through the proxy, the agent can't reach loopback, private, link-local
  or shared addresses. That covers the service's API, Kubo's RPC API and
  the cloud's metadata service at 169.254.169.254. It can't use port 25.
- The agent can reach any public address on any other port, through
  `CONNECT`. On a machine with a public address of its own, that includes
  this machine's own services on that address, such as Kubo's port 4001
  or a gateway. Everything it sends leaves from the provider's address.
- Under TLS recording the proxy reads the agent's HTTPS. A tunnel's TLS
  must name the `CONNECT`'s host, and a request inside it that names
  another host is refused, so the agent can't reach a host its policy
  refuses under another's name. The agent can't reach the certificate
  authority's key, which stays in the service's memory, but every tool
  in the session trusts the authority.
- Every request leaves a line in the session's egress records. The chain
  of SHA-256 shows a change only to someone who kept an earlier head. The
  provider can rewrite the whole file, and nothing signs or publishes the
  head.
- Given a credential route, the agent can send the route's API any
  method and any path under the base URL, with the provider's secret
  added, until its access ends or the route is removed. The proxy never
  hands it the secret. An API that puts the secret in its answer, as an
  endpoint that echoes request headers does, hands it over.
- CPU, memory, processes and the workspace's size are capped per
  session, as `[offers.vm.session]` or `[offers.hosting.session]` sets.
  `/tmp` and writes to the root filesystem are held in memory. In a
  Firecracker VM that memory is the VM's own. For gVisor, no test in this
  repository checks that it counts against the session's memory limit.
- A checkpoint comes from inside the session, and a tar fetched by CID
  comes from whoever added it to IPFS. Either way a restored workspace
  is the caller's data, and every restore checks it the same way. It
  checks the SHA-256 the request names, then every entry's header before
  a sandbox is made, then each entry again as it unpacks. It refuses hard
  links, devices, pipes, absolute paths, paths with `..` and entries
  under a symlink, and drops setuid and setgid bits. The tar holds
  symlinks as links, and the restore never follows them.
- What the restored files do is not checked. They run inside the new
  session, as the session's user, like anything else in its workspace.

### A malicious agent with a GPU

A session granted a GPU reaches the host's NVIDIA kernel driver, and
through it the GPU and the host memory the driver maps for the GPU. The
driver decides what the session can do there.

- gVisor's nvproxy passes the session's ioctls on `/dev/nvidiactl`,
  `/dev/nvidia-uvm` and its GPU's `/dev/nvidia<minor>`, and its mappings
  of GPU memory, to the host's NVIDIA kernel driver. It passes only the
  ioctls it has a handler for in the driver's version, and translates the
  parameters of those that carry pointers or file descriptors. It refuses
  the rest with EINVAL, and the sandbox's seccomp filter allows only
  those ioctl numbers. What it passes runs in the host's kernel: a flaw
  in the driver that one of those calls reaches gives the session the
  host's kernel, whatever gVisor stops elsewhere.
- The GPU reads and writes the host memory the driver maps for it. A
  flaw in how the driver maps a session's memory for the GPU reaches
  the host's memory.
- The session has one GPU's device file, so the driver serves it that
  GPU alone. Only a computer with one GPU has run it, so no test shows
  that a session can't reach a second GPU it wasn't granted.
- The service doesn't clear a GPU's memory when a session ends, and
  relies on the driver giving each new allocation cleared memory. On the
  T4 with driver 580.178.04 in TESTING.md, a session read back the 4 GiB
  that the session before it had filled with one byte value, and found
  none of it. NVIDIA doesn't document this as a guarantee, and nothing in
  6529 AI checks it on other GPUs or drivers.
- A session alone on its GPU shares no GPU cores, caches or GPU memory
  with other sessions. It shares the host's PCIe bus, CPU, memory, power
  and cooling, as any session does. Through NVML, which `nvidia-smi`
  uses, it reads its own GPU's clocks, power and temperature.
- A GPU that an engine and a session both use, when a served model has
  no `gpus` and spreads over every GPU, runs their work by time slicing.
  Time slicing isolates neither memory nor timing: each can take memory
  the other then lacks, and each can time its own work to learn about the
  other's. The fit check counts the session's hold against the models,
  as an estimate, and enforces nothing on the GPU.
- A session from the network gets a GPU only where the provider set
  `network = true` for that offer. Payment isn't built, so nothing
  charges for one. The sandbox helper checks a grant against its own
  GPUs, but can't tell a session from the network from a local one, and
  trusts the service on that.

### A malicious app with an app key

An app key is made with the owner token, `6529-ai-cli keys create` or
`POST /ai/v1/keys`. It lasts 30 days unless set, and at most 90.

- The app can call `/v1` for the models its key lists, or every model
  when the key lists none, until the key expires or is revoked. A model
  outside its list answers HTTP 403, and `/v1/models` leaves it out.
- It can't use the management API: every path under `/ai/` but
  `/ai/v1/identity` and `GET /ai/v1/session` answers HTTP 403 to a
  key. A key with the `mcp` scope also reaches `/mcp` ("An MCP client
  using 6529 AI" below). It can't make keys or see
  sessions.
- Its request body reaches the engine as it sent it, up to 64 MiB, with
  whatever fields the engine reads. Nothing limits its rate or how many
  requests it runs at once, so it can keep the engines busy.
- A key whose model list includes an upstream model spends the
  provider's account at that upstream.
- App keys and API keys are one table. In gateway mode an app key also
  works on the public address.
- A program on the same machine can call whisper-server and sd-server
  on their loopback ports directly, with no key, if it finds the ports.
- On Windows, `run/api.json` is not limited to its owner. It takes the
  data folder's permissions, and the default data folder under
  `%LOCALAPPDATA%` is the user's own. Another program running as the
  same user can read the owner token on any system.
- The chat page keeps an app key you paste, and your chats, in the
  browser's local storage for its address, such as
  `http://127.0.0.1:8000`. Another program that later serves pages at
  that same address and port can read them. The page never keeps the
  owner token: it refuses any key that doesn't start with `6529ai_`.
- A key with the `metrics` scope reads `GET /metrics` while the config
  turns it on, and with it what the next section lists. `6529-ai-cli
  keys create NAME --metrics` makes one that uses no model.

### What GET /metrics reveals

`GET /metrics` is off unless the config's `[metrics] enabled` turns it
on, and it answers on the loopback port only. Whoever reads it, with the
owner token, the page's session or a key with the `metrics` scope, learns:

- which models this computer serves, with each engine's state, restarts,
  resident memory and, on NVIDIA GPUs, GPU memory;
- how many requests went to each model and route, with their HTTP
  statuses and error codes. A scraper that reads every 15 seconds sees
  when someone chats, makes an image or transcribes, and with which
  model;
- the spread of each model's reply times, time to first token and
  tokens a second, which hints at how long the replies were;
- the fit check's limits and free room, the sessions running, asleep and
  suspended, how many sessions hold GPU memory and how much, and the
  bytes the egress proxy carried for sessions.

No label holds a prompt, a reply, a file path, a key, an address or a
session's ID. A model name a request gave that this computer doesn't
serve shows as an empty label, so a caller can't write text into the
metrics through it. Requests this computer serves for others on the
network are not counted.

With `[metrics] without_key = true` the metrics answer any program that
reaches 127.0.0.1 or [::1] without a key. On a computer that other people
also sign in to, each of them can read them. A web page in a browser can
send the request but can't read the reply. The service answers HTTP 403
to an `Origin` other than its own, and sends no CORS header, so the
browser keeps any other reply from the page.

### An MCP client using 6529 AI

An MCP client is an app on this computer, such as Claude Desktop or
Claude Code, that calls 6529 AI's tools at `/mcp` with an app key made
with the `mcp` scope. `/mcp` answers no app until the person turns the
MCP server on under MCP in Settings.

- `/mcp` is on the local surface only, behind the Host check; a gateway
  has none. It takes an app key with the `mcp` scope and nothing else.
  The owner token and the page's session get HTTP 403, so every call
  comes from a key the person sees in Keys and can revoke.
- A key gets the tools that are on and able to run in Tools in Chat.
  It gets the folder tools only for the folders the person shared with
  MCP, and `ask_model` only when the person turned it on. A path in a
  shared folder is checked as in Chat: one that leads out of the folder
  or into the data folder is refused.
- `write_file`, `delete_file` and `run_code` wait for the person's yes in
  the page, which shows the change, the file or the code as Chat's own
  question does. The person can let one key's calls of one tool run
  without asking; `mcp.json` keeps that list, and Settings shows and
  changes it. Nobody answers while the page is closed: a call waits 50
  seconds as JSON or 5 minutes as a stream, then answers that the person
  hasn't answered. It stays waiting for 10 minutes, and once allowed,
  the same call, with the same key, tool, folder and arguments, runs
  when it comes again. A call that names no folder gets the one shared
  folder, so after the person shares another, the same arguments ask
  again. A refused call is refused at once for 10 minutes, so an
  app's retries reach the person once. A key can have at most 10 calls
  waiting at once.
- `read_page`, `web_search`, `list_files` and `read_file` run without
  asking. In Chat a page read or a search asks first while a folder is
  open, since an address can carry the folder's text out. Over MCP it
  doesn't: the app holds the folder's text already, and reaches the
  internet itself. Pages and searches go through the tools' proxy, which
  refuses addresses that aren't public and records each request. A search spends
  the person's search API key, and nothing limits how many calls a key
  makes.
- `run_code` runs in one session per key, `chat-mcpkey<id>`, from the
  image and with the hosts Chat's runs get, through the internet access
  proxy's rules. It stops after 15 minutes without a run.
- `ask_model` sends one request to this listener's `/v1` with the
  caller's own key, so the key's model list holds. A key that can use
  an upstream model spends the person's account there.
- What a tool brings back reaches the app's model between two markers
  with a random tag, as in Chat, and the server's instructions and the
  tools' descriptions call it data. The limit: the app's model can still
  follow text inside the markers, and the app decides what it does with
  each result. An app that runs every call its model asks for turns a
  page's words into calls; the person's yes is what stops a write, a
  delete or code.
- The key travels in a header over loopback. A program that can read
  the app's config has it: `claude_desktop_config.json` holds it in
  plain text. `6529-ai-cli mcp` reads it from `AI_6529_MCP_KEY` or a
  file, never the command line, and checks the service's identity before
  it sends it, as every other command does. With `--url` it makes no
  check, so a program that took the port gets the key.

### An MCP server 6529 AI connects to

The person adds their own MCP servers under MCP servers in Chat in
Settings, by address or as a command, and Chat gives their tools to
models.

- A tool's result can carry words written to steer the model. It
  reaches the model quoted between markers with a random tag, under a
  line that names the server and calls it data. As with pages, a model
  can still follow text inside the markers. Every call asks the person
  first, and shows the server, the tool and its arguments. That question
  is what stops a result from talking the model into a call that changes
  something, and a tool the person let run without asking skips it.
- A server can describe its tools falsely. A tool's name and
  description reach the model in its definition, with a line saying its
  results are data, and a description can carry instructions the model
  reads. Its
  hints, such as `readOnlyHint`, are shown and never trusted: whether
  the page asks depends only on the person's choice for that tool. The
  person's yes covers the arguments they see, not what the server does
  with them. The service checks each tool's shape. A name is 1 to 128
  letters, digits, `_`, `-` and `.`, and an input schema is of type
  object, under 64 KiB. A description is cut to 4,000 characters, and a
  server's list to 200 tools, with 20 reasons kept for the tools left
  out and a count of the rest. The client reads at most 8 MiB of any
  answer, a whole stream included. A call gives at most 64 KiB of text,
  and content that isn't text is named and left out. A server can change its tools between two
  reads; a call to a tool the last read didn't list is refused.
- A server's token is kept in `keys/mcp-server-<id>.json`, 0600 on
  Unix and under the data folder's ACL on Windows, which the service
  sets again first. It never goes back to the page or into a log. When
  a server repeats it, or a command repeats an environment value, the
  client puts `[redacted]` in its place before anything is logged, kept
  or shown, for values of 8 characters or more. The token goes only to
  the address the person gave: no client here follows a
  redirect, and plain `http://` is refused but for loopback. A server
  elsewhere is reached through the tools' proxy, which refuses addresses
  that aren't public, so a public name that resolves to one is refused
  too. It records each request's host, path and status. The proxy reads that
  HTTPS to record it, so the token passes through the service's own
  proxy in memory.
- A server on loopback is reached directly. Whatever listens on that
  port answers as the server.
- A command runs on this computer as the service's account: the person's
  own on Windows and macOS, `ai6529` under the service's unit on Linux.
  It gets its arguments, the environment variables the person gave, and
  the few a program needs to start, such as `PATH` and the home and
  temporary folders, and none of the service's others. It can do what
  that account can, read the data folder and the owner token included,
  so adding a command trusts it as much as running it in a terminal.
  Only the person can add one, through the management API.
- A server sees each call's arguments, which hold what the model put in
  them, chat text included.

### A malicious model host

The model host is whoever serves a catalog URL, and any host it
redirects to. For a registry model, it is each IPFS gateway the config
names and each IPFS peer Kubo fetches from.

- It can't get a file accepted that differs from the pin. The service
  hashes every byte before it renames the file into place, and deletes a
  file that differs.
- It can refuse, stall or send wrong bytes. Wrong bytes fail the file at
  once; a refusal or a stall fails it after 5 tries. The engine for that
  model then does not start.
- It sees this machine's address, the files it fetches, and a
  `User-Agent` of `6529-ai/` and the version. A gateway sees which
  registry models this machine fetches, by their CIDs.
- A gateway that sends wrong bytes for the index or a manifest gets them
  refused, and the next gateway is asked. One that sends a wrong file
  costs the download, and the next gateway starts it over.
- A file that matches its pin is the file the pin's author recorded,
  which is not the same as a harmless file. The engines parse the model
  files, and a flaw in that parsing runs as the service's user, which is
  root on the AWS setup with the VM or hosting offer on.

### A malicious pytorch model

A pytorch model's code, and a pickled file it loads, run as the model's
author wrote them. The service runs them only in the model's session,
on this computer's own VM offer, where the code is an agent as
[A malicious agent inside a session](#a-malicious-agent-inside-a-session)
describes one.

- The session's policy is fixed at no host. The proxy refuses every
  connection from the session, so the code reaches no address but the
  proxy's, and the service's API stays out of its reach.
- Beside its image, the session holds a copy of the model's files and
  the runner, and no other file of this computer's. Its workspace is the
  model's own: the code can write there, and a later request finds what
  it wrote until the session ends.
- Its memory, cores, processes and disk are the session's limits. One
  request runs at a time, so a request that runs long holds up the next
  until `pytorch_timeout_secs`. Then coreutils' `timeout`, inside the
  session, sends the run SIGTERM, and SIGKILL 5 seconds later. gVisor
  can't pass on the kill the host's `runsc exec` gets, so this is what
  stops the run. The engine then ends the session, and with it any
  process the run started, such as one it moved out of `timeout`'s
  process group, which the signals miss. Ending a gVisor session
  destroys its sandbox and every process in it, and ending a VM session
  stops the VM. That also covers a run whose host wait ran out, 15
  seconds past the limit, because it ignored both signals or `timeout`
  itself was killed. In the AWS runs no process of the session was left
  on the host afterwards.
- A run that ends within the limit returns its own exit code. The host
  waits the limit, the 5 seconds to SIGKILL and 10 more before it gives
  up, so it never cuts a run that `timeout` let finish. Exit 137 counts
  as a timeout only when the run itself, from the exec, lasted the
  limit. A run killed for memory earlier says so, however long its
  session took to make.
- Session IDs starting `pt-` are the engines'. The VM offer refuses one
  from an app key or another computer. Before each run, the engine checks
  that the session under its ID started from its checkpoint, for this
  computer's owner. It makes its own again when the session is gone or
  isn't its own. When the VM offer can't say, as while the session
  sleeps, the engine keeps the session and answers HTTP 503.
- Its answer is untrusted. The engine reads only a JSON object of PNGs
  in base64, checks their signature and count, and passes the images
  on. The API and the page treat them as images: the page shows them
  through `data:` URLs with the PNG's type.
- What it makes isn't checked: an image can be anything a PNG can hold.
- The engine's key keeps other local programs from sending it requests
  behind the API's back. A program that runs as the service's user can
  read the key from the service's memory, as for `llama-server`'s.

### Peers on the network

On the `tor` transport, the default in local mode, peers meet through
Tor. A provider's document gives its onion address alone. A requester
reaches it in a circuit no other provider's dial shares, so neither side
sees the other's IP address. On `direct`, the default in
gateway mode and in the AWS configs, each side of a connection sees the
other's IP address. On `both`, a provider's document gives both.

What a provider learns about a requester:

- its IP address on `direct`, or when the requester's `allow_direct`
  dials a provider with no onion address. Over Tor, nothing of where it
  is;
- its peer ID. A computer that offers nothing makes a fresh peer key at
  each start of the service, so its peer ID changes then. One that also
  offers keeps its stable peer key, which its provider document names;
- every request's whole content, prompts, images and audio files
  included, and the reply;
- its account, when the provider asks for proof and the requester's
  `prove_account` is on. The proof names the account and one of its
  serving keys, and it is signed for that one request and that provider;
- what model it uses, and when and how much.

What a malicious provider can do to a requester:

- answer with anything. No audit checks a reply, and the model's ID says
  only which files the provider's catalog or the registry's manifest
  names. The receipt binds the provider to the reply it sent, and
  nothing more;
- send a whole reply of up to 64 MiB, which the requester holds in
  memory until its receipt is in, or tool calls the caller's agent then
  runs. 6529 AI runs no tool; the caller decides what a tool call does;
- keep, read or pass on the prompts it gets. Nothing stops it;
- refuse, stall or break off, which costs the requester time. A provider
  has 3 seconds to answer, twice its claimed time to first token and at
  least 8 seconds for the first token, then 5 seconds between tokens. The
  requester then goes on with the next provider. After 3 providers or 30
  seconds it gets an error;
- claim a fast time to first token, or a model it doesn't serve, to be
  tried first. The requester ranks providers by its own measurements once
  it has some;
- name another computer's peer ID and addresses in its document. The
  requester refuses a document that doesn't name the peer that answered,
  and never dials the addresses a document gives: only the contact its
  list gives. It cancels a stream accepted by another key than the
  offer's.

What any peer on the network can do:

- read the document and offers of any provider it can reach, with the
  account and the addresses in them, by asking on `/6529/ai/1/docs`. A
  provider answers one peer at most once a second. No computer passes a
  document it holds on to others, so a peer learns of a provider only
  from a list it was given;
- ask any provider for service. Requests are free; a provider's lists
  and limits are what stop it, and a peer that proves no account can
  change peer IDs to get around per-peer limits. A transcription makes
  the provider hold up to 25 MiB of audio in memory for each request it
  admits;
- use a provider's upstream, when its `offer` is `["*"]` or names an
  upstream model: the provider's own key then pays for others' requests.

What a provider trusts: the account's authorization, which it checks with
the wallet's EIP-712 signature, and nothing about the requester beyond
the proof it asks for. It never checks TDH, NIC or a balance.

### Sessions, pins and tunnels between providers

A session on another provider runs under that provider's control:

- The VM host reads everything in the session: its workspace, its
  environment, each command and its output, and every request it sends
  out, since its proxy is the session's first hop. It can stop, change
  or copy the session and its checkpoints. Nothing checks that it runs
  the image the request named; the image's digest is the requester's
  word, as on one machine.
- It learns the requester's account only when its document asks for
  one, and the requester's peer ID and address with every call. A list
  names every session the requester holds a secret for there, so the
  provider learns they are one requester's.
- It never gets a session's secret. Each call carries the session key's
  signature, bound to the call, its nonce and both peer IDs, and the
  provider keeps only the session's ID, a hash of the key. A computer
  without the secret hears `not_found`, as for a session that doesn't
  exist. A signed call can't be sent again by another peer, but the
  requester's own peer can send it twice; the provider keeps no list of
  nonces.

An internet access provider at the far end of a tunnel learns the VM
host's peer ID and address, and its account when it asks for one. It
learns the session's ID, and each connection's host, port, timing and
bytes. Plain
HTTP passes through its proxy in the clear. It can refuse, cut or answer
for a connection, and keep or rewrite its records, which no one signs.
Its address is the one sites see, so it answers for the session's
traffic to them, and its own policy is the limit on that.

A proof of holding shows that the provider produced the chosen blocks
within the deadline. It doesn't show that the provider keeps a copy of
its own, as the specification's section 1.4 says. The provider learns
the root and the seed in the same frame, and sends the DAG's nodes after
the answer, so they take none of its time.

## What has run

[TESTING.md](TESTING.md) lists every test. Beyond the unit and
integration tests, these paths have run on real systems:

- On an AWS g6e.4xlarge, one NVIDIA L40S of 46,068 MiB, with
  `registry-vllm-one-gpu.toml`: `vllm-install.sh` installed vLLM 0.34.0
  from `pins/vllm.tsv` in 2.5 minutes, 9.4 GB, and `pip check` found
  nothing missing. The service read the registry's index and manifests
  from the stand-in gateway and hashed the model's 16.1 GB in 10
  seconds. vLLM was ready 2 minutes 22 seconds after it started, its
  graphs compiled and FlashInfer's kernels built. Of its 40.49 GiB vLLM
  gave the weights 15.01 GiB and the KV cache 23.92 GiB, and took the
  model's whole 131,072 tokens of context. [models.md](models.md) has
  its throughput beside llama.cpp's on the same GPU.
- On an AWS g5.12xlarge, 4 NVIDIA A10G GPUs, with
  `registry-vllm-4gpu.toml`: vLLM split Qwen3.8-27B-Uncensored-Cyber's
  55.6 GB over the four GPUs with tensor parallel, read through the
  folder of links its prefixed files need. Through the service's
  `/v1/chat/completions` it called a tool, used the tool's answer,
  streamed the call, and read an image.

- On an AWS CPU instance under Ubuntu 24.04, the smoke test sent chat, an
  image, a question about it and speech to text through the API. It
  pinned and proved a CID through Kubo, ran a gVisor session that fetched
  a page through the egress proxy, and checked that a direct connection
  from the session fails.
- On a c7i.metal-24xl under Ubuntu 24.04, with `firecracker-test.toml`,
  the smoke test ran a Firecracker session through the API. The session
  fetched a page through the egress proxy, a direct connection failed at
  once, and a checkpoint went to Kubo. The session was suspended and
  resumed from its CID with its workspace's file. On the same machine
  the gVisor and the Firecracker test in `linux_backends.rs` passed.
  [deploy/aws/README.md](../deploy/aws/README.md) has the times.
- On a c7i.metal-24xl under Ubuntu 24.04, the Firecracker tests in
  `firecracker_snapshots.rs` and `linux_backends.rs` passed with and
  without the jailer. `sleep-test.sh` woke a session that a build of the
  release before had put to sleep, in 216 to 259 ms.
- On Windows Server 2025, the service started with the internet access
  offer on, and the command line made and listed an app key. The service
  refused a request with no key (HTTP 401), one with the Host header
  `localhost:<port>` (HTTP 403), and an app key on the management API
  (HTTP 403). Its proxy fetched `http://example.com/` with issued
  credentials, refused `127.0.0.1`, and recorded both.
- On Windows Server 2025, MCP ran both ways with this build. The MCP
  TypeScript SDKs, 1.32.2 on 2025-11-25 and the 2.4.0 client on
  2026-07-28, and Claude Code 2.1.296 called the tools at `/mcp` over
  HTTP and through `6529-ai-cli mcp`. Writes waited for the person's
  answer, given in the page and through the management API. Chat's
  model called a tool of the MCP project's reference server after the
  person's yes, and Chat's client reached that server as a command and
  over HTTP.
- On Windows Server 2025, every screen of the chat page ran in a browser
  at 1024 and 375 pixels wide, in both themes. The service ran with
  internet access on and IPFS on the tests' stand-in for Kubo. Sessions
  showed only the API's refusal, since they need Linux.
- On Windows Server 2025, the Provider screen's switches and `curl`
  turned internet access off and on: its port closed and opened again,
  and credentials issued before the switch stopped working. VMs, IPFS
  without Kubo, and inference with no model showed as failed with their
  reasons. After a restart, each offer was as `offers.json` said, over
  the config's `enabled`. The page ran at 1440 and 390 pixels wide.
- On Windows Server 2025, two services on the `tor` transport, each with
  its own data folder, made a network through Tor alone. The provider
  served a stand-in for llama-server for a test account, and the
  requester named the provider's onion address in `bootstrap`, the
  setting `providers` took the place of. Six chat
  requests to the requester's API came back from the provider.
  `6529-ai-cli network` printed `transport tor: peers see Tor, never
  this computer's IP address` on both, and the requester listed the
  provider at its onion address. BUILDING.md, under "Over Tor", has the
  configs and the times.
- On Windows Server 2025, `6529-ai-cli open --print` gave a sign-in
  link, and curl used it once: HTTP 303 with the session cookie, then
  HTTP 303 to `/?login=refused` on a second use. With the cookie, curl
  read `/ai/v1/keys` and `/v1/models`, and a change without the CSRF
  token, or from another Origin, got HTTP 403. In a browser, the page
  signed in and drafted an authorization, and a stand-in wallet signed
  it with a test key. The service kept it. A signature by another test
  key got HTTP 400 and was not kept.
- On Windows Server 2025, with internet access on, the API added
  credential routes to `https://httpbin.org` with dummy secrets: one for
  each place a secret goes, and one to `https://localhost`. Through the
  proxy, with issued credentials, curl got httpbin.org's echo of each
  request. The dummy secret was in `Authorization`, in `X-Api-Key` or in
  the query, in place of the values curl had sent. The route to
  localhost got HTTP 403 as not a public address, a path with `..` or
  `%2e%2e` got HTTP 400, and a session not given the route got HTTP 403.
  The dummy secrets were in `secrets/egress-routes.json` and nowhere else
  in the data folder or the service's log. In a browser, the Provider
  screen added a route to `https://postman-echo.com`, gave it to new
  credentials, and removed it. The next call through it got HTTP 403.
- On Windows Server 2025, with internet access on, the API issued
  credentials with `record_tls` and `record_bodies`, and returned the
  authority's certificate in `tlsCa`. Through the proxy, curl 8.19.0
  with Schannel fetched `https://example.com/` trusting only that
  certificate, with `--ssl-revoke-best-effort`, and sent it a POST. The
  records held both requests with their paths, statuses and body hashes,
  and the kept bodies matched. Without `--ssl-revoke-best-effort` curl
  refused the certificate after the handshake, and without `--cacert`
  during it; both tunnels were recorded. After `DELETE` the credentials
  got HTTP 407, and no file in the data folder held a private key. Node
  24.16.0's `fetch` with `NODE_EXTRA_CA_CERTS`, and Python with OpenSSL
  3.0.16 and `SSL_CERT_FILE` trusting an authority constrained to
  `example.com`, fetched the same page the same way. The Provider screen
  issued credentials with the mode on and showed the certificate.
- On Windows Server 2025, the service ran with `[registry]` naming the
  index under `pins/registry/` by its CID, and one gateway. The gateway
  was a script on loopback that served that index, its manifests and the
  model files of a local cache by CID. The service read and checked the
  index, and `6529-ai-cli registry fetch` fetched `whisper-ggml`, 148 MB,
  and `qwen3-4b-gguf`, 2.5 GB in eight range requests at once, each
  checked against its manifest. Serving `whisper-ggml` turned inference
  on, and the model failed with the reason: the config named no
  whisper-server. In a browser, the Provider screen's Models section
  listed the index's models, fetched `ministral-3-3b-gguf` with its
  progress, filtered by output, and stopped serving `whisper-ggml` after
  asking, at 1440 and 390 pixels wide.
- On Windows Server 2025, with a Xeon 6975P-C of 24 cores and no GPU,
  three services ran on 127.0.0.1 on one network: two providers and a
  requester, the requester connected over QUIC. Each provider's engine
  was a stand-in for llama-server, attached with `url`. The first
  provider's authorization was drafted through the API and signed by
  EIP-712's example signer, a test key. The second was added with its
  join code, and served once the first provider's document carried the
  new authorization. The requester listed the model as
  `qwen3-4b@69d9ad7a` with 2 providers, streamed chat with curl and from
  the chat page, and the Network section showed both providers. Killing
  the first provider's process mid-stream moved the reply to the second,
  with `continued` in the stream. The page's Keys screen showed the
  authorization as published.
- On the same machine, a provider served Qwen3-4B Q4_K_M from a
  llama-server built from the pinned llama.cpp sources, on the CPU with
  24 threads. A request for 256 tokens at temperature 0 gave 252 tokens
  in 9.3 s straight from llama-server, and in 9.0 s through the
  requester's API and the network, both on loopback.
- On Windows Server 2025, two services ran on 127.0.0.1 on one network: a
  provider with `offer = ["*"]` and a requester that named it in
  `bootstrap`, the setting `providers` took the place of. The provider's
  four engines, a chat, an embeddings, an image and a speech model, were
  one stand-in program attached with
  `url`, which answered as llama-server, sd-server and whisper-server do.
  `6529-ai-cli account link-test-wallet` linked the provider to a test
  account, and `6529-ai-cli network` on the requester listed the four
  models with their modalities. The smoke test's network section, run
  against the requester in Git Bash, passed every check. A chat, a
  stream, a tool call and its result, embeddings, an image and a
  transcript each came back from the provider with its receipt.
- On AWS on 14 November 2026, seven instances in two regions formed one
  network. They were CPU instances on Intel and Graviton, a bare-metal
  instance with Firecracker, one L40S, 8 H100s, 8 A100s, and an EC2 Mac
  with an Apple M2. Each fetched its models by name from the interim
  registry, through 6529's IPFS origin's gateway, and checked each file
  against its manifest: GLM-5.3 Flash's 182 GB, gpt-oss-120b's 63 GB,
  and smaller models. The smoke test passed on all seven, and on five of
  them sent every `/v1` route to models only other instances served.
  gVisor sessions on the Intel and Graviton instances were checkpointed,
  suspended to IPFS and resumed. A provider killed mid-stream handed the
  stream to another, with `continued`. The Intel CPU instance started a
  Firecracker session on the bare-metal instance over the network and
  forwarded a port to its web server. A gVisor session on the Intel
  instance sent its traffic out through the bare-metal instance's proxy.
  A proof of holding of a 2.5 GB model file pinned on the bare-metal
  instance came back `held`. TLS recording and a credential route ran
  against httpbin.org. [deploy/aws/README.md](../deploy/aws/README.md)
  has the numbers.
- On Windows Server 2025, the Sessions section ran in a browser against
  the tests' stand-ins. It suspended a session to the stand-in for Kubo,
  resumed it and forgot another, at 1440 and 390 pixels wide.

The network has not run behind NAT, between computers of one account,
or with more than one provider of a model failing at once. On AWS every
instance had a public address and its own test account.

On AWS, the Kubo of each instance with the IPFS offer on connected to
6529's IPFS origin but got no block from it in 90 seconds, so every
registry file came from the origin's gateway. The GPU configs
`registry-one-gpu.toml`, `registry-h100x8.toml` and
`registry-a100x8.toml` have not run with the IPFS offer on.

These have run only against stand-ins in the tests, or not at all:

- gateway mode, and pass-through to a real upstream;
- `announce = true`;
- fetching a registry model through Kubo, a fetch that dials other
  providers' Kubo, and adding a registry file to Kubo by reference after
  a gateway fetch;
- the secret on Kubo's RPC API;
- the license's territories against `territory`;
- `privileged_prefix`;
- the validator's pressure signal;
- suspending a session on another provider.

## Not built

- Firecracker's snapshots of a running VM's memory. A Firecracker
  session suspends and resumes as a gVisor one does: its workspace is
  kept, and its processes start again.
- Firecracker's jailer, which would run each `firecracker` process in a
  chroot as an unprivileged user.
- A GPU for a session anywhere but in gVisor on Linux: in Firecracker,
  as [A GPU in a Firecracker session](#a-gpu-in-a-firecracker-session)
  says, on a Mac, or on Windows. A GPU split between sessions, by MIG or
  otherwise, and a session with more than one GPU.
- A GPU named in the network's provider documents: a requester learns
  whether a provider gives sessions GPUs only when it asks for one.
- A root folder of its own for each gVisor session, so runsc's mount
  points would land there and never in the image's folder.
- Restart policies, health checks and inbound ports for hosting
  sessions. `crates/ai-host/src/service.rs` has them, but nothing outside
  `ai-host` calls it, so a hosting session runs its process with no
  restart and no port reachable from outside.
- The VM and hosting offers on macOS and Windows.
- vLLM beyond chat on NVIDIA GPUs: its embeddings and transcription,
  AMD GPUs through ROCm, GGUF files, a model over more than one machine,
  and a Python other than 3.12, which `pins/vllm.tsv` pins wheels for.
  The service reads no CUDA out-of-memory line from vLLM's output as a
  GPU fault, so it doesn't restart vLLM for one.
- MLX built from its source: the Mac app carries MLX's own wheels,
  because its Metal kernels build only with Xcode's Metal compiler. MLX
  for images and for models that read images, and MLX in
  `deploy/aws/bootstrap-mac.sh`, which builds the other engines with
  Metal and ran on an EC2 Mac with an Apple M2.
- Unpinning through the API, and challenges sent on a schedule.
- Encrypting a checkpoint before it goes to IPFS, which the
  specification's section 13.7 asks for a sealed champion's work
  session. Checkpoints go to IPFS as plain tars.
- Under TLS recording: HTTP/2 and WebSockets, the authority in a
  Firecracker session, the session record naming the authority, and
  replaying a session from its records.
- Payment, audits, and the parts of the network that need the chain:
  reading the providers from their records, bonds, requests for bids,
  and proofs of first contact. The specification's sections 3 to 6 describe them,
  and its section 4.6 says what stands in for them today.
- Tor bridges and pluggable transports, for a network that blocks Tor:
  where Tor can't connect, a computer on `tor` reaches no peer. The
  validator's bridge ladder is not copied.
- Tor's proof of work for onion services, which Arti 0.47 has as an
  experimental feature only.
- Standing offers with limits and prices for the VM, hosting, IPFS and
  internet access offers. A provider document names those offers and
  nothing more, so a requester learns a provider's limits only when it
  asks.
- Signatures on proofs of holding and on egress records, which the
  specification's section 1.4 asks for.
- `/v1/responses`, here or on the network, and `n` or `best_of` above 1
  on the network.
- OAuth for MCP, on either side. An MCP server that needs an OAuth
  sign-in can't be added, and an app reaches `/mcp` with an app key
  only.
- MCP's resources, prompts, sampling and elicitation: only tools pass,
  both ways.
- Answering an app's MCP call from anywhere but the page, such as the
  tray icon or the menu bar icon.
- A network model's capabilities: `/v1/models` lists none, so the chat
  page doesn't know that a network model reads images.
- The on-chain model registry. The interim registry on IPFS stands in
  for it: its index is not signed, and it has no default list.
- Storing a registry file that came through Kubo once: Kubo keeps its
  blocks, and the model's folder a copy. Only files from a gateway go
  into Kubo by reference.
- Adding the registry's index and manifests to the local Kubo. Only a
  model's files are pinned, so each provider reads the index and the
  manifests from its configured gateways or peers, such as 6529's IPFS
  origin.
- Checking a license's territories anywhere but before pinning and
  before offering on the network: the local API and gateway mode serve a
  model whatever its license says about `territory`. Only the countries
  are checked, none of a license's other conditions, such as revenue or
  user limits.
- A network request of more than 1 MiB of JSON, such as a chat with a
  1024 by 1024 PNG in it, which the network refuses with HTTP 413.
- Checking a gateway's bytes block by block, as CAR responses, so a
  wrong byte fails at once. Today a whole file is hashed once it is in.
- Publishing the account's authorization anywhere but in provider
  documents on the network.
- Signing an authorization on a phone, which needs a page at
  `6529.io/ai/authorize` that doesn't exist.
- The serving key in the operating system's keystore, which the
  specification's section 9.2 asks for. It is a plain file today.
- The validator's pressure signal: the guard polls it, and the validator
  does not serve it yet.
