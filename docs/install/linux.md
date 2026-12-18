# Install 6529 AI on Linux

6529 AI runs open-weights AI models on your computer, on its processor or
on an NVIDIA GPU, and uses models that other computers on the 6529 AI
network offer. You chat with them in a page in your browser, and apps on
the computer reach them through an OpenAI-compatible API on 127.0.0.1.
The packages install 6529 AI as a systemd service that starts with the
computer.

These steps install `0.1.0-rc.11`, the eleventh release candidate, a
test release. On AWS each of its eight packages installed on a fresh
computer and served a model, which answered a chat. The CPU `.deb` and
`.tar.gz` ran on x86_64 and on 64-bit ARM, the x86_64 CUDA packages on
an NVIDIA L4 and those for ARM on an NVIDIA T4G. On x86_64 the `.deb`
and the `.tar.gz` served each other and a computer on `0.1.0-rc.10`
over the network, each reply with a signed receipt. The arm64 `.deb`
ran a session in gVisor through the
sandbox helper, which made a checkpoint and restored it. The `6529-ai`
and runsc of the x86_64 `.tar.gz` ran sessions in Firecracker and from
container images. With `[chain]` on, the amd64 `.deb` made a chain
wallet, and refused to open a payment channel, since the chain's rule
version runs none. Over `0.1.0-rc.10` from 6529.io, the amd64 `.deb`
installed `0.1.0-rc.11` by itself with Update now, and kept the models,
the settings and the page's sign-in. Nobody has run a package on a
distribution other than Ubuntu.

## Choose a package

| Your computer | Package |
| --- | --- |
| x86_64, with an NVIDIA GPU and its driver | `6529-ai-cuda_0.1.0-rc.11_amd64.deb`, or `6529-ai-0.1.0-rc.11-linux-x86_64-cuda.tar.gz` |
| x86_64, no NVIDIA GPU | `6529-ai_0.1.0-rc.11_amd64.deb`, or `6529-ai-0.1.0-rc.11-linux-x86_64-cpu.tar.gz` |
| 64-bit ARM, with an NVIDIA GPU and its driver, such as an NVIDIA DGX Spark | `6529-ai-cuda_0.1.0-rc.11_arm64.deb`, or `6529-ai-0.1.0-rc.11-linux-arm64-cuda.tar.gz` |
| 64-bit ARM, no NVIDIA GPU | `6529-ai_0.1.0-rc.11_arm64.deb`, or `6529-ai-0.1.0-rc.11-linux-arm64-cpu.tar.gz` |

The `.deb` is for Debian, Ubuntu and their derivatives. The `.tar.gz`
installs the same files on any distribution with systemd. `uname -m`
prints `x86_64` or `aarch64`.

From `0.1.0-rc.4` on, the CUDA package for ARM runs models on the GPU of
an NVIDIA DGX Spark, or of another 64-bit ARM computer with an NVIDIA
GPU. The arm64 package of `0.1.0-rc.3` ran them on a Spark's processor
alone. The CUDA package for ARM ran on an AWS computer with an NVIDIA
T4G. Nobody has run it
on a DGX Spark: AWS offers no computer with its GB10.

A computer that runs the CPU `.deb`, such as a DGX Spark set up with
`0.1.0-rc.3`, moves to the CUDA package by installing it by hand once:
`sudo apt install ./6529-ai-cuda_0.1.0-rc.11_arm64.deb`. Each `.deb`
updates only from its own package's file ([updates.md](../updates.md),
section 2.7), so the CPU package never brings the CUDA one. The CUDA
package conflicts with the CPU one and replaces it, so apt removes the
CPU package as it installs the CUDA one. On an AWS computer with an
NVIDIA T4G, the move from `0.1.0-rc.3`'s arm64 CPU `.deb` kept the
served model and its files, the page's sign-in and an app key. The
config kept its lines and gained the session tables of `0.1.0-rc.4`,
and the model then ran on the GPU. apt keeps the CPU package's record as
removed. If that CPU package came from `0.1.0-rc.4` or earlier, don't
purge it with `apt purge 6529-ai` afterwards: its purge script deletes
`/etc/6529-ai`, `/var/lib/6529-ai` and the user `ai6529`, which the CUDA
package uses. From `0.1.0-rc.5` on, the purge script
keeps them while the other package is installed, and says so.

## What you need

- glibc 2.34 or later, and systemd: Ubuntu 22.04, Debian 12, Fedora 35,
  RHEL 9 or later. `ldd --version` prints the glibc version.
- On x86_64, a processor with AVX2: Intel since 2013, AMD since 2015. On
  ARM, ARMv8.2 with dot products: AWS Graviton 2 and later, Ampere
  Altra, Raspberry Pi 5. A Raspberry Pi 4 can't run models:
  [On a processor that can't run models](#on-a-processor-that-cant-run-models)
  says what you see there.
- For a CUDA package, NVIDIA's driver 575 or later, which CUDA 12.9
  needs: `nvidia-smi` prints its version. Without the driver the CUDA
  engines don't start, and the install says so. The package carries the
  CUDA libraries it needs.
- sudo.
- Disk: 0.3 GB for the CPU packages and 1.7 GB for a CUDA package, and
  room for the models you serve, from 0.6 GB to over 100 GB.
- Speech to text needs ffmpeg. The `.deb` recommends it, so apt installs
  it unless told not to.
- Reading chat replies aloud takes `chatterbox-turbo`, 1.0 GB of disk,
  and needs no other program. In a build from `main` on a c7i.4xlarge,
  16 x86_64 vCPUs on AWS, its engine held 2.7 GB of memory once it had
  spoken, and spoke faster than the words take to say. With
  `0.1.0-rc.10`'s amd64 `.deb` on a c8i.2xlarge it made 22.3 seconds of
  speech in 28.9 seconds, and with the CUDA `.deb` on an NVIDIA L4, 20.1
  seconds in 3.4.
- The place for chats' folders needs `setfacl`, from the `acl` package,
  which the server images of Ubuntu 22.04 and 24.04 and Debian 12 lack. The `.deb` recommends it, so apt
  installs it unless told not to; without it the install says how to add
  it ([Chats' folders](#chats-folders)).

## Download and check the package

Download the package and `SHA256SUMS` from the same release, then in
their folder:

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

It must print the package's name and `OK`. If it prints `FAILED`, delete
the file and don't install it.

## Install the .deb

```bash
sudo apt install ./6529-ai_0.1.0-rc.11_amd64.deb
```

apt asks whether a 6529 validator runs on this computer too:

- **alone**: no validator runs here.
- **validator**: a validator runs here too. 6529 AI then runs below
  normal priority, so the validator's work goes first.

We recommend a separate computer for the validator. On one computer, a
flaw in an engine that an attacker exploits can reach the validator's
keys, and a busy model can slow the validator's votes. Others can also link
your validator to your 6529 AI by when the computer is on.

An install with no terminal to ask in takes **alone**. To answer
beforehand:

```bash
echo "6529-ai 6529-ai/placement select validator" | sudo debconf-set-selections
```

## Install the .tar.gz

```bash
tar -xzf 6529-ai-0.1.0-rc.11-linux-x86_64-cpu.tar.gz
sudo ./6529-ai-0.1.0-rc.11-linux-x86_64-cpu/install.sh
```

It checks that the package fits the computer, asks the same question,
and takes `--alone` or `--beside-validator` instead. Without a terminal,
and without either flag, it takes `--alone`.

## Sign in to the page

Either install ends by starting the service and printing a sign-in link:

```text
6529 AI: open this link in a browser on this computer to sign in to the page:
http://127.0.0.1:47213/login?token=...
The page is at http://127.0.0.1:47213. This one-time link works once, within 24 hours.
Open it in the browser you use, on this computer.
6529 AI: for a new link later: sudo -u ai6529 6529-ai-cli --data /var/lib/6529-ai open --print
```

Open it in a browser on the same computer. The port is drawn at the
first start and kept. A link works once, so the last line gives the
command for a new one.

The page listens on 127.0.0.1 only. On a computer without a screen,
forward its port over SSH from the computer you browse on, with the same
port number on both ends, since the service refuses any other address:

```bash
ssh -L 47213:127.0.0.1:47213 you@server
```

If no link appears, the service didn't start within 60 seconds:
`journalctl -u 6529-ai` says why.

## On a processor that can't run models

6529 AI's engines are built for the processors above. On one without
their instructions, such as a Raspberry Pi 4's Cortex-A72, which is
ARMv8.0, an engine would stop at its first model. From `0.1.0-rc.5` on, the
install checks the Features line of `/proc/cpuinfo`,
or its flags line on x86_64, and on a Raspberry Pi 4 prints this before
it starts the service:

```text
6529 AI: this processor can't run models. 6529 AI's engines need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5, and this one lacks asimddp, fphp and asimdhp. A Raspberry Pi 4 is ARMv8.0.
6529 AI: the install goes on. Models from other companies, added in the page's Settings, and IPFS need no engine, and work here.
```

The install goes on, and the service starts no engine. On the page,
Provider, Start says "This processor can't run models." and why, and
lists no model to serve. Models from other companies, which Settings
adds with your own key ([closed-models.md](closed-models.md)), and IPFS
work as on any other computer. `0.1.0-rc.4` and the releases before it
install without the warning, and their engines can't start on such a
processor.

The warning and the page's words come from the tests, with the
`/proc/cpuinfo` of a Raspberry Pi 4 and of AWS Graviton 2 and 3. Nobody
has run them on a Raspberry Pi 4.

## Use it

[getting-started.md](getting-started.md) takes you from here to a first
chat with a model on this computer. In short:

- **Serve a model.** On the page's Provider screen, under Models, choose
  a model and **Serve here**. The first model you serve turns inference
  on. `qwen3-4b-gguf` is a chat model of 2.5 GB; it downloads,
  then its engine starts.
- **Chat.** Models served here are listed in chat. Models that other
  computers offer join the list once you turn the 6529 AI network on in
  the page, as [use-the-network.md](use-the-network.md) says. Their
  names end in "(on another computer)".
- **Offer to others.** 6529 AI offers nothing to others until you turn
  an offer on in the page, and nothing goes on the network until you
  turn it on. [link-account.md](link-account.md) links this
  computer to your 6529 account, which serving on the network needs.
- **Run sessions.** A session is a sandbox on this computer for
  commands of yours or of an agent of yours. [Run sessions](#run-sessions)
  says how.
- **Share your models over IPFS.** On the Provider screen, IPFS keeps
  the models you download in IPFS and shares them with other computers,
  as [ipfs.md](ipfs.md) says, with what it exposes. Kubo runs as
  `ai6529`, under the service's systemd limits, with its repository in
  `/var/lib/6529-ai/ipfs`. With `ufw` on, `sudo ufw allow 4001` lets
  peers in.

The command line reads the data folder, which only the service's user
reads, so run it as that user: `sudo -u ai6529 6529-ai-cli --data
/var/lib/6529-ai status`. `6529-ai-cli --help` lists every command.

## Run sessions

A session is a sandbox on this computer that runs commands for you, or
for an agent or app of yours. It runs in gVisor, which handles the
session's system calls in user space instead of passing them to the
computer's kernel, inside its own network that leads only to 6529 AI's
recording proxy. You make one in the page, run commands in it, and give
it internet access to the hosts you name. A Mac and Windows run sessions
too, from `0.1.0-rc.5` on, each in a Linux VM of its own
([macos.md](macos.md#sessions), [windows.md](windows.md#sessions)).

### Turn on the sandbox helper

Sessions need a network namespace, a firewall and a loop mount each,
which only root can make, and the service runs as `ai6529`. The
packages install a second service for them, the sandbox helper, which
runs as root, and leave it off. To turn it on:

```bash
sudo systemctl enable --now 6529-ai-sandbox
```

Then, in the page's Provider screen, under Machine, switch **VMs** on,
and **Internet access** if a session needs the internet. Until the
helper runs, VMs shows as failed, with the command above as the reason.

The helper takes requests only from root and the service's group, on a
socket in `/run/6529-ai-sandbox`. It boots only the images in its own
folder, `/var/lib/6529-ai-sandbox/images`, within the limits in
`/etc/6529-ai/6529-ai.toml`: 2 cores, 2,048 MiB of memory, 4,096 MiB of
disk and 4 sessions unless that file says otherwise. While it runs, any
program that runs as `ai6529`, an engine exploited through a model file
included, can start sessions and run commands in them.
[SECURITY.md](../../SECURITY.md) lists what else that gives it. `sudo
systemctl disable --now 6529-ai-sandbox` turns the helper off and ends
every session.

A restart of the helper alone, `sudo systemctl restart 6529-ai-sandbox`,
ends every session that isn't asleep. The service asks the helper every
10 seconds which run of it answers, and when a new one does, it stops
the sessions the old one ran and frees the GPUs they held. In
`0.1.0-rc.8` and the releases before it the service still listed those
sessions as running, and a GPU one of them held stayed held. On those,
restart the service after the helper:

```bash
sudo systemctl restart 6529-ai-sandbox 6529-ai
```

An upgrade of the `.deb` restarts both, in that order.

### Choose an image

The Sessions section lists the images. **This computer's programs,
read-only** is this computer's `/usr`, with `python3`, `git`, `curl` and
whatever else you installed, under an `/etc` of its own that holds no
password file or key of this computer's. It needs a computer whose `/bin`
links into `/usr`, as Ubuntu 22.04, Debian 12 and later have. Nothing in
it downloads.

For an image of its own, put a root file system in a folder of the
images folder. On Ubuntu 24.04, mmdebstrap makes a small Ubuntu one with
Python, git and curl:

```bash
sudo apt install mmdebstrap
sudo mmdebstrap --variant=minbase --include=python3,git,curl,ca-certificates noble /var/lib/6529-ai-sandbox/images/ubuntu
```

On AWS it made a 213 MB image on x86_64 and a 238 MB one on arm64, each
in under a minute. The page lists it as `ubuntu` the next time the
Sessions section opens.

### An image from a container image

A session can start from a container image, such as one of Docker
Hub's, named by its digest. The service pulls it, checks every layer
against the digest, and the helper makes the image of it in its own
images folder. The page has no button for it: pull it with an app key
made with **Sessions** ticked (below), and the port your page uses:

```bash
curl -s http://127.0.0.1:47213/ai/v1/vm/images -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' -d '{"oci": "docker.io/library/debian@sha256:<64 hex digits>"}'
```

A tag, such as `debian:bookworm-slim`, is refused, since it can name
other bytes tomorrow. `docker buildx imagetools inspect
debian:bookworm-slim` prints the digest it names today. The answer
lists the image as `oci-` and the digest's hex digits, and the Sessions
section then lists it. A session's request can also name the container
image in place of a digest and a path, as `"image": {"oci":
"docker.io/library/debian@sha256:..."}`, and the service pulls it first
when it isn't here.

On an AWS c7i.metal-24xl on 5 December 2026, Alpine 3.21 took 3.0 to 6.9
seconds to pull and make, and Debian 12's slim image 5.6 to 6.3 seconds,
for gVisor and Firecracker at once. What else holds:
- The session runs the process its request names, as its user, 1000
  unless the request says otherwise. The image's entrypoint, environment,
  user and working folder don't apply.
- Setuid and setgid bits are dropped, so `sudo` and `su` in an image
  don't make anyone root.
- The pull is anonymous, so only public images come. It goes through a
  proxy of its own that refuses addresses that aren't public, and records
  each request in `host/oci/egress/` in the data folder.
- An image takes at most as many bytes as a session's disk, 4,096 MiB
  unless the config says otherwise. Layers are kept in `host/oci/blobs/`, at most
  16 GiB of them, or one pull's if that is more. Nothing deletes an
  image: remove from the helper's images folder `oci-<digest>` and
  `.oci-<digest>.oci.json`, and for Firecracker `oci-<digest>.ext4` and
  `.oci-<digest>.ext4.oci.json`.

### Make a session and run commands

Under Provider, Sessions, **Make a session** takes the image, the
cores, the memory and disk in MiB, and a time limit in minutes, 60
unless you change it. At the time limit the service suspends the session,
so its workspace waits as a checkpoint until you resume it. A session of
this computer's programs started in 4 seconds on an AWS m7i.xlarge.

Each session in **Sessions here** has a command box. It runs one command
at a time with the image's `sh -c`, in `/workspace`, as the session's
user, for up to 10 minutes, and shows the exit code and what the command
printed when it ends. It is not a terminal: a program that asks for
input, or redraws the screen, as an editor does, doesn't work there, and
`cd` lasts for that command only. A terminal would need a stream that
stays open and a terminal in the page, and every command here is one API
request, which the service logs and the page shows whole.

**Save a checkpoint** keeps a copy of `/workspace`. **Suspend** stops the
session and keeps its workspace as a checkpoint; **Resume**, under
Suspended sessions, starts it again from that copy, and **Forget** drops
the record and keeps the copy. **Stop** ends the session and deletes its
workspace; its checkpoints stay.

### Give a session internet access

A session reaches no host until you list one. Under Provider, Internet
access, **Sessions on this computer** shows each session's list. Type the
hosts it can reach, such as `pypi.org, *.pythonhosted.org`, and
**Save**: its next connection follows the new list. `*` lets it reach
every host the provider's rules allow. **Connection log** shows each
connection the proxy took or refused, with the host, the status and the
bytes, newest first. Any other way out fails at once: the firewall
refuses a connection that doesn't go through the proxy.

**Credentials for outside APIs**, lower in the same section, keeps a
token of yours for one API, such as a code host's. Tick it for a session,
and the session calls `http://<proxy>/<name>/<path>`: the proxy adds the
token on its way to the API, so the session never holds it. The session
can still use the API through the route, with any method and path, until
you untick it.

**TLS recording** is off unless you tick it when you make the session,
and can't change while it runs. Off, the proxy records only the host,
the port, the times and the bytes of each HTTPS connection. On, the
proxy reads every HTTPS request and answer, passwords and API keys
included, and records each one, with a certificate authority it made for
that session alone.

### From an app or an agent

An app key made with **Sessions** ticked, under Keys, starts sessions
through the API and reaches only the ones it started. It can change their
lists of hosts, and can't give them a credential route. `GET
/ai/v1/vm/images` lists the images with their digests, and:

```bash
curl -s http://127.0.0.1:47213/ai/v1/vm/sessions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' -d '{"image": {"digest": "sha256:...", "path": "this-computer"},
  "process": {"argv": ["sleep", "2147483647"]}, "timeLimitSecs": 3600}'
```

starts one, with the port your page uses. `POST
/ai/v1/vm/sessions/<id>/exec` with `{"argv": ["sh", "-c", "ls"]}` runs a
command and answers its `code`, `stdout` and `stderr`. The
[specification](../specification.md), section 2.4, lists the routes.

### What was tested

On AWS, the x86_64 and arm64 `.deb` and `.tar.gz` installed on fresh
Ubuntu 24.04. On each, through the API the page uses:

- a session of this computer's programs ran `python3` and `git` as user
  1000, and had no `/etc/shadow`;
- `https://example.com` was refused and logged until the session's list
  named it, then reached and logged;
- a direct connection, around the proxy, failed at once;
- a credential route added a token the session never sent;
- TLS recording read an HTTPS request's path;
- a checkpoint, a suspend and a resume kept a file;
- a time limit of 60 seconds suspended a session;
- an app key reached its own session, and got HTTP 404 for one it didn't
  start.

The release testing of `0.1.0-rc.4` ran a session from the amd64 `.deb`
of the release, with the helper turned on. It ran in gVisor as user 1000
and wrote its workspace. With internet access on and `example.com` on
its list, it reached that site and was refused `example.org` with HTTP
403, and its connection log held both.

`apt purge` and `uninstall.sh --purge`, with sessions running, left no
file, user, unit, interface, firewall table, mount or process behind. Nobody has run
sessions on another distribution, or from the CUDA packages.

## Where things are

| What | Where |
| --- | --- |
| The programs | `/opt/6529-ai` |
| The config | `/etc/6529-ai/6529-ai.toml` |
| The data folder: models, keys, settings | `/var/lib/6529-ai`, readable by `ai6529` alone |
| The log | `journalctl -u 6529-ai` |
| What starts it | The systemd unit `6529-ai.service` |
| The updater, from the `.deb` | `6529-ai-update.timer`, every 15 minutes, and `6529-ai-update.path`; its folder `/var/lib/6529-ai-updater` |
| The sandbox helper | The systemd unit `6529-ai-sandbox.service`, off until you turn it on; its socket in `/run/6529-ai-sandbox` |
| Sessions' images and workspaces | `/var/lib/6529-ai-sandbox`: `images/` readable by every user, `sessions/` by root alone |
| Chats' folders | `/var/lib/6529-ai-folders`, owned by root and the group `6529-ai-folders`, mode 2770 |

### Chats' folders

The unit lets the service write in one place outside its data folder:
`/var/lib/6529-ai-folders`, for the folders chats' models work in
([tools.md](tools.md)). The install makes it, owned by root and the group
`6529-ai-folders`, setgid and mode 2770, and puts `ai6529` in that group.
When you install with `sudo`, it puts you in the group too, and says:

```text
6529 AI: added alice to the group 6529-ai-folders, so alice can work with chats' folders in /var/lib/6529-ai-folders; it counts from alice's next login
```

After your next login you can open, change and add files there, and the
files the service writes there are yours to change: it gives them mode
0660 and its new folders 2770. A default ACL on the place, which needs
`setfacl` from the `acl` package, gives the group read and write on what
anyone makes there, whatever their umask. Without `setfacl` the install
makes the place without that ACL, and says:

```text
6529 AI: setfacl is missing: it comes with the acl package. Until it is installed, a folder you make in /var/lib/6529-ai-folders gets your umask's mode, and with the usual umask 022 the service can't write in it. To set the place up with it: sudo apt install acl && sudo /opt/6529-ai/share/folders.sh
```

An automatic update installs with `dpkg -i`, which installs no
recommended package and shows you none of the install's lines. So after
an update on a computer without `acl`, the place has no default ACL and
nothing said so. When `command -v setfacl` prints nothing, `acl` isn't
installed and the place has no default ACL; the command above adds
both.

A file moved in from
elsewhere keeps its own mode and ACL, so the service can write it only when that mode lets the group. The group reaches nothing else. It never
reaches the sandbox helper's socket, which the group `ai6529` reaches,
so being in it lets nobody drive the helper, which runs as root. Anyone
you add to the group reads and changes every chat's folder there.

The service runs as the system user `ai6529`, which the install makes.
An attacker who exploits a flaw in an engine through a model file or a
request gets that user's rights. Those reach the data folder, with its
keys, but not your home folder, which the unit hides from the service. The service
listens on 127.0.0.1 only, so other computers can't reach the page or
the API. On the network
it uses the Tor transport unless you choose another. Over Tor it
connects out and listens on no port, and the providers it uses see a
Tor relay's address instead of yours. On `direct` or `both` it listens
where `listen` in `[network]` says, or, with no `listen`, on TCP and
UDP port 4529 while it serves. On `direct` every computer it connects to sees this
computer's IP address, and on `both` every one it reaches without Tor
does. Either way, the providers it uses read every prompt you send
them. With IPFS on, whatever the transport, Kubo takes peers on port
4001, or the one `swarm_port` names, and those peers see this
computer's IP address.

6529 AI after `0.1.0-rc.11` offers a hybrid handshake. Between two
computers that both offer it, a connection's keys mix an ML-KEM-768
secret in beside X25519. Someone who records the traffic now and later
breaks X25519 with a quantum computer still can't read it, unless
ML-KEM-768 falls too. A connection with a computer on `0.1.0-rc.11` or
earlier, or over QUIC, uses X25519 alone. The Peers card
in the Network section says which each connection uses. Tor's own
circuits stay classical: over Tor the handshake runs inside the Tor
stream, and what Tor hides, where this computer is, rests on Tor's
classical keys.

The config holds the install's choice, and an upgrade keeps it. The
service reads it at start: after an edit, `sudo systemctl restart
6529-ai`.

## Stop and start 6529 AI

Linux has no menu bar or tray icon. The service is the systemd unit
`6529-ai`, which only root can stop or start:

```bash
sudo systemctl stop 6529-ai
sudo systemctl start 6529-ai
```

A stopped service starts again when the computer starts. The updater
leaves it stopped when it installs a release meanwhile. On Linux,
`6529-ai-cli stop` and `6529-ai-cli start` refuse and name these
commands.

On Ubuntu 24.04 on a 64-bit ARM computer with the `0.1.0-rc.4` `.deb`,
`sudo systemctl stop 6529-ai` left no process of the service and
`sudo systemctl start 6529-ai` started it again.

## Updates

From `0.1.0-rc.3`, 6529 AI updates itself. Once an hour the service asks
6529.io for 6529's signed release list, through Tor. When a newer release is out,
it downloads this computer's file of it 30 minutes to 12 hours later, or
within 30 minutes for an urgent one. A separate program, the updater, checks that 6529 signed the list and
that the file's SHA-256 is the one the list names. It installs the release while 6529 AI is idle, whatever other programs do:
no chat or other request in the last 5 minutes, and no model
downloading or starting. Nothing installs from 23:00 to 01:30 UTC,
when a 6529 validator votes. If the new release doesn't answer within 10
minutes, stops answering or can't start a model the previous release
served, the updater tries to restore that release. It needs a copy it
can verify, and both the signed list and the updater must allow it.

If you run `0.1.0-rc.11`, update as soon as `0.1.0-rc.12` is available.
Choose **Update now** on the **Update** screen if your installation
supports automatic updates. Support for `0.1.0-rc.11` ends seven days
after 6529 publishes `0.1.0-rc.12`. Your copy keeps running after that.

**If the update to `0.1.0-rc.12` fails, the updater can't restore
`0.1.0-rc.11`.** Earlier releases accept a list with only one signature.
From `0.1.0-rc.12` on, 6529 AI requires both signatures.

To install `0.1.0-rc.12` by hand or repair a failed update to it, wait
until [6529.io/ai](https://6529.io/ai) lists `0.1.0-rc.12` or a newer
release. Install the newest release there over your existing copy.
Keep your data folder, including your models and settings.

If the updater detects that you installed the same release again by
hand, it pauses automatic installs. When a newer release comes out,
choose **Update now** or install that release by hand.

- The page's **Settings** tab, **About**, has the two switches: **Check for
  new releases** and **Install updates automatically**. Turning one off
  takes effect at once. `6529-ai-cli update auto off` does the same.
- The **Update** screen, which the indicator beside the tabs opens, says
  what is happening and when. **Update now** installs the newest release
  at once.
- What leaves this computer: each hour's check, two requests to 6529.io
  for the list and its signature, through Tor, and this computer's file
  of each newer release. Nothing that names this computer.

If you run `0.1.0-rc.1` or `0.1.0-rc.2`, install the newest release
by hand over your copy. Follow the steps above with that release's files.
[updates.md](../updates.md) says how each part works and what it holds
against.

The `.deb` updates itself. When a new `.deb` needs a package this
computer lacks, the updater installs nothing and 6529 AI runs on. The
Update screen names the package: "0.1.0-rc.6 needs the package acl: run
sudo apt install acl, then Update now." The release installs once the
package is there. A `.tar.gz` install updates by hand: install
each release's `.tar.gz` as above. `sudo systemctl disable --now
6529-ai-update.timer` turns the updater off, and it stays off through
upgrades.

## If a model loads slowly

A model about the size of the computer's memory can stay **Starting**
for many minutes on a slow disk, such as a cloud volume that reads 125
MB/s. The engine maps the model file into memory and, with less memory
free than the file's size, reads parts of it again and again. The row
under Models says how much the engine has read from disk so far; a count
past the model's size means this. Move `/var/lib/6529-ai` to a faster
disk, or choose a smaller model. [troubleshooting.md](troubleshooting.md)
gives the numbers from one such computer.

## Uninstall

For the `.deb`, `sudo apt remove 6529-ai` (or `6529-ai-cuda`) stops the
service and the sandbox helper, ending every session, and removes the
programs. It keeps the config, the data folder, the sessions' images and
the user. `sudo apt purge 6529-ai` deletes those too, with your models,
keys and images; that can't be undone.

For the `.tar.gz`, `sudo /opt/6529-ai/share/uninstall.sh` does the same
as remove, and `--purge` the same as purge.

Purge keeps `/var/lib/6529-ai-folders` and its group when the folder still
holds anything, since chats' folders hold your files, and says so:

```text
6529 AI: kept /var/lib/6529-ai-folders, which still holds chats' folders, and its group 6529-ai-folders; delete them when you no longer need them: sudo rm -r /var/lib/6529-ai-folders && sudo groupdel 6529-ai-folders
```

An empty one goes, with the group.

In `0.1.0-rc.8` and the releases before it, the `.deb`'s purge stopped
with an error while the folder held anything. dpkg said the post-removal
script "returned error exit status 128", and the package stayed half
purged. With one of those, delete the folder, or move what you keep out
of it, first:

```bash
sudo rm -r /var/lib/6529-ai-folders
sudo apt purge 6529-ai
```

The same two commands finish a purge that stopped this way. The
`.tar.gz`'s `uninstall.sh --purge` keeps the folder as it says, with no
error.
