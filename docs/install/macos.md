# Install 6529 AI on a Mac

6529 AI runs open-weights AI models on your Mac's GPU, through Metal, and
uses models that other computers on the 6529 AI network offer. You chat
with them in a page in your browser, and apps on your Mac reach them
through an OpenAI-compatible API on 127.0.0.1. It comes as an app, 6529
AI, that you drag to Applications. The first time you open it, it sets
the service up to run in the background whenever you are logged in, with
an icon in the menu bar that stops and starts it. It needs no
administrator password.

These steps install `0.1.0-rc.11`, the eleventh release candidate, a
test release. 6529 signed its disk image and Apple notarized it on 7
December 2026. On an EC2 Mac with an Apple M1 and macOS 15.8.3,
Gatekeeper accepted the downloaded disk image and the app in it as
"Notarized Developer ID". Copied to Applications and set up from
Terminal, the app ran the service as a LaunchAgent and the menu bar
icon, and a model served there answered a chat request. VMs ran 4
seconds after Download and turn on, with the guest 6529 publishes. A
session in a Linux VM ran a command, fetched through the proxy, and
made and restored a checkpoint (Sessions, below). Update now over
`0.1.0-rc.10` from 6529.io installed `0.1.0-rc.11`, and kept the
models, the settings and the page's sign-in. Without
Xcode's command line tools, `0.1.0-rc.5` to `0.1.0-rc.8` can't update
themselves (Updates, below). An earlier build of the disk image,
opened by a script that clicks as a person would, asked its question in
a dialog and opened the page signed in. Nobody has run it on an older
macOS yet.

## What you need

- A Mac with Apple silicon, M1 or later. Macs with Intel processors
  can't run it.
- macOS 13.3 or later.
- 0.7 GB of disk for 6529 AI, 0.46 GB of it MLX (below), and room for
  the models you serve: from
  0.6 GB for a small one to over 100 GB for the largest. A model must
  fit in the Mac's memory beside everything else that runs.
- Speech to text needs `ffmpeg`, which the app doesn't carry: `brew
  install ffmpeg` with Homebrew. Without it, whisper-server exits as it
  starts, and the service starts it again every minute, with "engine
  restarting: exited (exit status: 0)" in the log.
- Reading chat replies aloud takes `chatterbox-turbo`, 1.0 GB of disk,
  and needs no other program. In a build from `main` on an EC2 Mac with
  an M1 and 16 GB, its engine held 2.2 GB of memory at most, and spoke
  23 seconds of audio in 19 seconds. With `0.1.0-rc.10` on the same kind
  of Mac it spoke 21.9 seconds in 17.8 seconds.

If you installed a 6529 AI release candidate from a `.pkg` before,
remove it first: `sudo /usr/local/6529-ai/share/uninstall.sh`. The app
refuses to set up beside it and says so.

## Download and check the disk image

Download `6529-ai-0.1.0-rc.11-macos-arm64.dmg` and `SHA256SUMS` from the same
release. In Terminal, in the folder you saved them to:

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing
```

It must print `6529-ai-0.1.0-rc.11-macos-arm64.dmg: OK`. If it prints
`FAILED`, delete the file and don't open it.

6529 signs the disk image and the app with its Developer ID, and Apple
notarizes both, so macOS checks them itself when you open them. A copy
someone changed after 6529 signed it fails that check: Gatekeeper said
"a sealed resource is missing or invalid" for an app with one line
added to its script. The check doesn't tell you who signed: a copy that
another developer changed and signed again opens too. The SHA-256 above
is what ties your copy to 6529's release.

## Install

1. Open the disk image. Its window shows **6529 AI** and **Applications**.
2. Drag **6529 AI** onto **Applications**.
3. Eject the disk image, then open **6529 AI** from Applications or
   Launchpad. The first time, macOS asks: "“6529 AI” is an app
   downloaded from the Internet. Are you sure you want to open it?",
   and says that Apple checked it for malicious software and found
   none. Choose **Open**.
4. 6529 AI asks whether a 6529 validator runs on this Mac too:
   - **Alone**, when no validator runs on it.
   - **Beside a validator**, when a 6529 validator runs on it too. 6529
     AI then runs below normal priority, so the validator's work goes
     first.
   - **Quit** sets nothing up.

   We recommend a separate computer for the validator. On one computer,
   a flaw in an engine that an attacker exploits can reach the
   validator's keys, and a busy model can slow the validator's votes.
   Others can also link your validator to your 6529 AI by when the
   computer is on.
5. macOS says "Background Items Added: “6529 AI” added items that can
   run in the background": that is the 6529 AI service. Your browser
   opens the page, signed in.

A copy of 6529 AI opened from the disk image sets nothing up, since
the service would stop when you eject the disk image. A copy opened
from Downloads before you move it, as when you download the app itself,
sets nothing up either: macOS runs it from a temporary folder that goes
away at the next restart. Either way, 6529 AI says to drag it to
Applications and open it there.

If the service doesn't answer within 60 seconds, 6529 AI says so. Its
log, `~/Library/Logs/6529-ai.log`, says why.

## Use it

[getting-started.md](getting-started.md) takes you from here to a first
chat with a model on this computer. In short:

- **Open the page** with **6529 AI** in Applications or Launchpad, or
  with **Open page** in its menu bar icon. A sign-in link works once,
  within 24 hours, and the app makes a new one each time. Opening the
  app also starts the service if it isn't running.
- **Serve a model.** On the page's Provider screen, under Models, choose
  a model and **Serve here**. The first model you serve turns inference
  on. `qwen3-4b-gguf` is a chat model of 2.5 GB; it downloads,
  then its engine starts on the GPU.
- **Chat.** Models served here are listed in chat. Models that other
  computers offer join the list once you turn the 6529 AI network on in
  the page, as [use-the-network.md](use-the-network.md) says. Their
  names end in "(on another computer)".
- **Offer to others.** 6529 AI offers nothing to others until you turn
  an offer on in the page, and nothing goes on the network until you
  turn it on. [link-account.md](link-account.md) links this
  Mac to your 6529 account, which serving on the network needs.
- **Sessions.** Under Machine, turn on VMs, then make a session under
  Sessions: a Linux VM of its own for an agent's work, as
  [Sessions](#sessions) says.
- **Share your models over IPFS.** On the Provider screen, IPFS keeps
  the models you download in IPFS and shares them with other computers,
  as [ipfs.md](ipfs.md) says, with what it exposes. With the macOS
  firewall on and set to allow signed software, as it is unless you
  changed it, Kubo takes connections without a question.

The command line is in the app, not on the PATH. To run it as
`6529-ai-cli` in Terminal, add this line to `~/.zshrc`:

```bash
alias 6529-ai-cli='"/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-cli"'
```

`6529-ai-cli status` shows the service and its models, and `6529-ai-cli
--help` lists every command.

## The menu bar icon

From `0.1.0-rc.5` on, 6529 AI shows 6529's glyph in
the menu bar while you are logged in. The glyph is dimmed while the
service is stopped. Click it for its menu:

| Item | What it does |
| --- | --- |
| "6529 AI is running" | The service's state: running, starting or stopped. While it runs, the line under it names the models this computer serves |
| "Update: ..." | The Update screen's news, while there is any. It opens the page |
| **Open page** | Opens the page signed in, as `6529-ai-cli open` does |
| **Stop 6529 AI** | Stops the service and the models it runs. While it stops, the item says "Stopping 6529 AI" |
| **Start 6529 AI** | Starts the service again. The page answers within a minute |
| **Quit menu (6529 AI keeps running)** | Removes the icon and leaves the service as it is |

Neither Stop nor Start needs an administrator password. The service is
your own LaunchAgent, `io.6529.ai`, and the menu runs `6529-ai-cli stop`,
which boots it out of launchd, and `6529-ai-cli start`, which loads it
again. You can run both in Terminal too. A stopped service stays stopped
until you choose **Start 6529 AI**, open 6529 AI, or log in again, and
the updater leaves it stopped when it installs a release.

Your LaunchAgent `io.6529.ai.menu` starts the icon at login, and again
when it crashes. After **Quit menu**, the icon comes back when you open
6529 AI or log in again. Opening 6529 AI while the icon shows sets the
service up and opens the page, as before. When a menu item fails, a line
under the state says why, and `~/Library/Logs/6529-ai-menu.log` has the
icon's log.

On an EC2 Mac with an Apple M1 and macOS 15.8.3, an account logged in at
the screen opened a test build of this release, laid out as the app.
The first open set up the icon's LaunchAgent, and the icon showed its
menu. `6529-ai-cli stop`, which the menu runs, booted the service out of
launchd and left no process of it, and within 30 seconds the menu said
"6529 AI is stopped"; `6529-ai-cli start` brought both back. Opening the
app while the icon ran set the service up in a new copy of the app.
After a crash launchd started the icon again, and after a restart that
logged the account in by itself, the service and the icon ran, the icon
38 by 24 points in the menu bar. For a standard account logged in at
the screen, a script clicked the menu through screen sharing, as a
person at the screen would. **Stop 6529 AI** booted the service out,
and the menu then said "6529 AI is stopped". **Start 6529 AI** brought
it back. **Open page** opened the page in a new Safari tab. **Quit
menu** ended the icon and left the service running.

## Sessions

A session is a sandbox for an AI agent's work: its commands, its files and
its internet traffic. On a Mac each session is a Linux VM of its own, on
Apple's Virtualization framework, so hardware virtualization stands
between the session and your Mac. To run them, turn on VMs or hosting
under Machine on the Provider screen, then make a session under
Sessions. It needs no administrator password. Sessions run on a Mac
from `0.1.0-rc.5` on; in `0.1.0-rc.4` the Sessions section says
sandboxes run on Linux.

The first time you turn VMs or hosting on, the page asks before it
downloads the Linux guest that sessions boot, as
[The Linux guest](#the-linux-guest) says. Sessions start once it is on
your Mac.

- **What it runs.** The Linux guest's Debian 13 image for 64-bit ARM, with
  a shell, Python, git and curl. The image is read-only, under a layer in
  the VM's memory that the session's commands can write to. Its
  workspace, `/workspace`, is kept by checkpoints and suspends. When the
  VM offer starts, it links the image into its images folder as
  `debian-13-arm64.ext4`, which takes no space of its own.
- **Its limits.** The cores, memory, disk, processes and time limit you
  give it. A session gets whole cores: the number rounded down, and at
  least 1. Its workspace takes disk only as the session writes to it.
- **Its way out.** The VM has no network device. Its only way out is the
  internet access proxy. A session's connections to the proxy's address,
  10.65.255.254:3128, cross the VM's vsock to the service, which hands
  them to the proxy as that session's. It reaches only the hosts its list
  names, while internet access is on, and the proxy records each request.
  A connection to any other address fails at once.
- **What runs it.** The VM runner, `6529-ai-vm` in the app, runs each VM
  as you, beside the service. A flaw in the Virtualization framework, or
  in the runner, that a session exploits gives it your rights on this
  Mac. The GPU stays with the models you serve.

- **Sleep.** On macOS 14 and later, a session started with a sleep
  policy can sleep. Its VM's memory and state go to a file on your Mac,
  and it wakes where it left off, its processes and all. Apple's framework
  saves the VM with a key it keeps for you, so a session sleeps and wakes
  only while you are logged in at an unlocked screen, and only on this
  Mac. Unless you are at the screen with it unlocked, or when it can't
  tell, the service refuses a sleep or a wake, and the session stays as
  it was; a sleep at a session's time limit becomes a suspend. A Mac
  that logs you in by itself can lock the screen at that moment
  (`autoLoginUserScreenLocked` in
  `/Library/Preferences/com.apple.loginwindow`): unlock it before a
  session sleeps or wakes.

Not built on a Mac: reaching a session's ports from another computer,
since your Mac reaches no address in the VM. A suspend keeps the
workspace, as on Linux, and a resume starts the session's processes
afresh.

On an EC2 Mac with an Apple M1 and macOS 15.8.3, the service built from
this repository ran sessions through its API as the page makes them. A
session started in 0.69 seconds and ran commands as user 1000 in its own
kernel, with the loopback device as its only network device. It fetched
`https://example.com/`, which its list named, through the proxy, and got
HTTP 403 for a host its list left out. A connection that skipped the
proxy failed at once. Its checkpoint and suspend worked, and the proxy's
records held both requests. On 29 November 2026 a session also ran
from `0.1.0-rc.7`'s signed disk image on the same kind of Mac, and on
30 November from `0.1.0-rc.8`'s, and on 4 December from
`0.1.0-rc.9`'s. On 5 December one ran from `0.1.0-rc.9.1`'s, on 6
December from `0.1.0-rc.10`'s, and on 7 December from `0.1.0-rc.11`'s.

On 5 December 2026, `0.1.0-rc.9.1`'s signed, notarized app slept and
woke a session through its API, on an EC2 Mac with an Apple M1 and macOS
15.8.3. Its person was logged in at an unlocked screen
(deploy/release/test-macos-sleep.sh, 12 checks). The session had one
core and 512 MiB of memory and a process that counted in memory. It
slept in 0.46 seconds, into a state file of 15.5 MB. It slept on while
the service restarted, then woke in 10.2 seconds, with the same process
counting on from where it stopped and the guest's clock 29 ms from the
Mac's. A second wake of the same sleep was refused, and a second sleep
took 0.41 seconds and its wake 0.30 seconds.
At a locked screen on the same Mac, a build with the refusal refused a
session's sleep, and the session's process counted on. On 6 December
2026, `0.1.0-rc.10`'s app passed the same test at an unlocked screen, a
sleep taking 494 ms. After a reboot left its user at a locked screen, it
refused a session's sleep with HTTP 400: "this Mac's screen is locked,
or this service's user isn't logged in at it ...". The session ran on.
Sessions haven't
run on macOS 13 or 14. Every call to the Virtualization framework the
runner makes is in macOS 12 and later.

### The Linux guest

Sessions boot a Linux guest: Linux 6.18.63 and Debian 13, with
`ai6529-init`, 6529 AI's own program, as its init. The app doesn't
carry it. Linux and most of the programs in Debian are under the GPL.
6529 publishes the guest apart from the app, with its source beside it,
so the app itself stays under the Apache License 2.0.
[guest-notices.md](../guest-notices.md) lists each part and its license.

The first time you turn VMs or hosting on, the Provider screen asks
before the guest downloads. Under "Download the Linux guest?" it says
how big the guest is, that it is under the GPL, and where its source and
licenses are. **Download and
turn on** fetches it and starts the offer. The offer's row says how far
the download has come. The arm64 guest is a 74.6 MB download and takes
484 MB on disk.

- **Where it comes from.** The app fetches the guest's archive by its IPFS
  CID. It comes through Kubo while IPFS is on, and through the gateways
  in the config's `[registry]` otherwise, or when Kubo can't find it. The
  app keeps the archive only when its size and SHA-256 match the ones
  this app was built with. It then unpacks it, checks the kernel and the
  image against their own SHA-256, and deletes the archive.
- **Where it goes.** `guest/` in the data folder, in a folder named after
  the archive's SHA-256.
- **When a download fails.** The offer fails with the reason, such as
  "the Linux guest didn't download: ... Check that this computer is
  online, then try again". **Try again** in its row downloads it again,
  from where it stopped when the bytes so far were right.
- **After an update.** An update of 6529 AI that pins another guest
  fetches it the next time sessions start, without asking again, and
  removes the old one.

A guest fetched through Kubo isn't pinned, so your Mac doesn't offer it
to others. Kubo still holds the blocks it read, and serves them to any
IPFS peer that asks, until its next garbage collection.

## Where things are

| What | Where |
| --- | --- |
| The service, its engines, Kubo and the command line | `/Applications/6529 AI.app/Contents/Resources/6529-ai` |
| The VM runner | `bin/6529-ai-vm` in that folder |
| The MLX engine: its Python, MLX, mlx-lm and `serve.py` | `engines/mlx` in that folder |
| The Linux guest, once downloaded | `guest/` in the data folder |
| Sessions' images and workspaces | `host/images` and `host/sessions` in the data folder |
| The config | `~/Library/Application Support/6529-ai/6529-ai.toml` |
| The data folder: models, keys, settings | `~/Library/Application Support/6529-ai` |
| The models you serve, and those you start anyway | `served.json` and `start-anyway.json` in the data folder |
| The log | `~/Library/Logs/6529-ai.log` |
| What starts it | Your LaunchAgent `io.6529.ai`, `~/Library/LaunchAgents/io.6529.ai.plist` |
| The menu bar icon | Your LaunchAgent `io.6529.ai.menu`, which runs the app's own program at login; its log `~/Library/Logs/6529-ai-menu.log` |
| The updater | Your LaunchAgent `io.6529.ai.updater`, every 15 minutes while you are logged in; its folder `~/Library/Application Support/6529 AI` and log `~/Library/Logs/6529-ai-updater.log` |

The LaunchAgent runs the service as you, from when you log in until you
log out. While you are logged out, 6529 AI doesn't run. System Settings
lists it under General, Login Items (Login Items & Extensions on macOS
15), where you can switch it off. The service and its engines run with
your rights. An attacker who
exploits a flaw in an engine through a model file or a request gets them
too, and can change the config, which is yours. The service listens on
127.0.0.1 only, so other computers can't reach the page or the API. On
the network it uses the Tor transport unless you choose another. Over Tor it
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

The config holds your answer to 6529 AI's question, and the app keeps
it each time it opens. The service reads it at start: after an edit,
restart the service:

```bash
launchctl kickstart -k gui/$(id -u)/io.6529.ai
```

To answer the question again, delete the config and open 6529 AI.

If you move the app, open it once from its new place. It then points
the LaunchAgent and the config's engine paths there, and starts the
service again. Until then the service doesn't start at login, because
the LaunchAgent names the old place.

## Updates

From `0.1.0-rc.3`, 6529 AI updates itself. Once an hour the service asks
6529.io for 6529's signed release list, through Tor. When a newer release is out,
it downloads this computer's file of it 30 minutes to 12 hours later, or
within 30 minutes for an urgent one. A separate program, the updater, checks that 6529 signed the list and
that Apple notarized the file and the app is 6529's. It installs the release while 6529 AI is idle, whatever other programs do:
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

On a Mac without Xcode's command line tools, `0.1.0-rc.5` to
`0.1.0-rc.8` can't update themselves. Their updater checks the disk
image with `xcrun stapler`, which comes only with the tools, and refuses
the release for good: "0.1.0-rc.11 couldn't be installed: its disk image
carries no stapled notarization". The disk image is notarized and
stapled. Install the newest release by hand over the old app. The models
and settings stay, and the page signs in once more. From
`0.1.0-rc.9` on, the updater checks a disk image with Gatekeeper alone,
which every Mac has, so later
releases install by themselves there too.
In Terminal, `xcode-select -p` names a folder when the tools are there.
[updates.md](../updates.md) says how each part works and what it holds
against.

The updater runs as you, so it can replace the app only where your account
may: an administrator's account with the app in Applications can. On a
standard account the page says updates install by hand.

## MLX

From `0.1.0-rc.10` on, the app carries MLX, Apple's machine learning
library, and serves a model whose engine is `mlx` with it, on macOS 14
or later. In the registry that is
`qwen3-4b-mlx-4bit`, Qwen3-4B in Qwen's 4-bit MLX build, 2.2 GB: choose
it under Models and **Serve here**. On macOS 13 the page says the model
can't be served here, and why. Nobody has run it on macOS 13 yet.
`qwen3-4b-gguf`, the same model in llama.cpp's Q4_K_M build, stays in
the Start section's short list, and MLX's build doesn't show there.

On 6 December 2026, `0.1.0-rc.10`'s signed app on an EC2 Mac with an
M1 and macOS 15.8.3 served `qwen3-4b-mlx-4bit` on its own Python,
`engines/mlx/bin/python3`, and the model answered a chat. With
`context = 65536` in its `[[serve]]` entry, the fit check held it back:
"with its working memory it needs about 22.9 GB, and this Mac has about
11.5 GB for models". No MLX engine started. MLX hasn't run on macOS 14,
or on a Mac other than an M1.

On the test M1 with 16 GB, one chat wrote 22.2 tokens a second on MLX
and 22.5 on llama.cpp. MLX wrote 24% more in all with 4 requests at
once, each with `max_tokens`, and its engine was ready in 12.0 s,
against 21.1 s. A request without `max_tokens`, as Chat sends one, takes
MLX's whole context and runs alone. llama.cpp read
a prompt of 11,908 tokens in 80.9 s, and MLX in 98.4 s. MLX grows each
request's cache as it needs it, so with long chats it uses more memory.
Its footprint reached 7.35 GB with a prompt of 15,708 tokens. llama.cpp's
stayed at 2.43 GB, with its 2.5 GB file mapped beside it.
[benchmarks.md](../benchmarks.md) has the runs.

MLX's server, from mlx-lm, is a Python program. The app carries a Python
runtime for it, in `engines/mlx`, with MLX and mlx-lm and the 37 other
packages they need, each pinned by SHA-256. A server without Python, on
MLX's C++ or Swift library, isn't built; what it would save is Python's
share, measured here. Such a server carries MLX's library and its Metal
kernels too, 54 MB of the 162 MB that the engine adds to the disk image.
On the M1 Python took 4.5 s of an engine's cold start, about 10 s, and
140 MB of the memory beside qwen3-4b-mlx-4bit's 2.2 GB. A server of its
own would need code for each of the 122 model architectures mlx-lm runs,
their chat templates and their tool calls. With MLX, `0.1.0-rc.10`'s
disk image is 264 MB, where `0.1.0-rc.9.1`'s was 101 MB.

The service starts the engine as it starts llama.cpp: a program of its
own, on 127.0.0.1 at a port it draws, with a key it makes at each start.
`serve.py`, in front of mlx-lm's server, refuses a request without the
key, one that names another model, an adapter or a draft model, and an
image given by URL. So another program on this Mac can't use the engine,
or make it read a file or fetch a URL, without the key. A program
running as you can read the key from the engine's environment, as it can
llama.cpp's. Python starts with `-I -B`: it reads no `PYTHON*` variable
and no package of yours, and writes nothing into the app.

## If a model answers slowly

The GPU of a Mac uses the Mac's own memory. A model, its context and
every other app share it, and when they need more than there is, macOS
moves memory to disk and the model writes a token a second or slower.
Activity Monitor's Memory tab then shows the memory pressure in yellow
or red, and Swap Used above zero.

- Quit apps that hold a model in memory, such as Ollama or LM Studio,
  and stop serving the models you don't use, under Models.
- Choose a model well under the page's estimate for this Mac.
- A chat model gets a context of 16,384 tokens, or 4,096 on a Mac with
  12 GB of memory or less. A `[[serve]]` entry in the config with the
  model's name and `context` sets another, at the cost of more memory.
- On a Mac with little memory, the page's estimate keeps 5 GB for macOS,
  the browser and other apps. An 8 GB Mac runs models up to about 2.7 GB,
  such as `qwen3-0.6b`, and slowly at that.
- The service doesn't start a served model that doesn't fit the estimate
  beside the models it runs. Its row says **Not started** and why, and
  **Start anyway** starts it after a question, at the risk of a Mac that
  freezes. [troubleshooting.md](troubleshooting.md) says more, and how
  to clear the models an older release serves at each start.

On an M2 with 24 GB and nothing else running, `qwen3.5-9b`, 6.6 GB,
wrote 15.6 tokens a second, and `gemma-4-12b`, 7.2 GB, 12.0. The GPU was
100% busy, the engine held 7.7 GB and 9.4 GB, and macOS used no swap.

## Set it up from Terminal

With you logged in at the Mac's screen, since the LaunchAgent runs in
that session:

```bash
"/Applications/6529 AI.app/Contents/MacOS/6529-ai-app" alone
```

`validator` in place of `alone` sets it up beside a validator. The
answer counts only when there is no config yet. It then writes the
LaunchAgent, starts the service and opens the page, as the first open
does.

## Uninstall

```bash
"/Applications/6529 AI.app/Contents/Resources/uninstall.sh"
```

It stops the service, ends the menu bar icon and removes your
LaunchAgents. Your data folder
stays, with the config and your models, for a later install. It also
keeps the list of models you served, `served.json`, and a later install
serves them again at its first start. Add
`--data` to delete it and the log too; that can't be undone. Then drag
6529 AI from Applications to the Trash.

If you deleted the app first, the LaunchAgents are left and fail at
each login. Remove them with:

```bash
launchctl bootout gui/$(id -u)/io.6529.ai
launchctl bootout gui/$(id -u)/io.6529.ai.menu
launchctl bootout gui/$(id -u)/io.6529.ai.updater
rm ~/Library/LaunchAgents/io.6529.ai.plist ~/Library/LaunchAgents/io.6529.ai.menu.plist ~/Library/LaunchAgents/io.6529.ai.updater.plist
```
