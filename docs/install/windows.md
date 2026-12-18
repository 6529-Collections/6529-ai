# Install 6529 AI on Windows

6529 AI runs open-weights AI models on your computer, and uses models
that other computers on the 6529 AI network offer. You chat with them in
a page in your browser, and apps on your computer reach them through an
OpenAI-compatible API on 127.0.0.1. The installer puts 6529 AI in
Program Files and starts it in the background whenever the computer
starts, with an icon in the taskbar's notification area that stops and
starts it.

These steps install `0.1.0-rc.11`, the eleventh release candidate, a
test release. Its signed installer ran on a fresh Windows Server 2025
on an AWS computer with no GPU, and every program of it the test looked
at carried a valid signature with a timestamp. It installed silently
with sessions on and asked for the restart Windows Hypervisor Platform
needs. It fetched and served a model from the registry, which answered
a chat 21 seconds after the request to serve it. The test clicked the tray
icon's Stop and Start with the mouse. Tools in Chat worked, and a
session in a Linux VM through OpenVMM made and restored a checkpoint.
Then it uninstalled. Over `0.1.0-rc.10` from 6529.io, Update now
installed `0.1.0-rc.11` by itself, and kept the models, the settings
and the page's sign-in.

## What you need

- Windows 10 version 1809 or later, Windows 11, or Windows Server 2019 or
  later, on a 64-bit Intel or AMD processor. Windows on ARM can't run it.
  Every package test so far ran on Windows Server 2025, none on Windows
  10 or 11, on a GPU, or by clicking through Setup's screens. A build
  from `main` ran speech on Windows Server 2022.
- A processor with AVX2: Intel since 2013, AMD since 2015. The installer
  doesn't check. From `0.1.0-rc.5` on, Provider, Start
  then says "This processor can't run models.", and models from other
  companies and IPFS still work.
- An account that can install programs: the installer asks Windows for
  administrator rights. From `0.1.0-rc.5` on, a
  standard account can install it with an administrator's name and
  password at that prompt; its service then runs only while it is
  signed in, as [Standard accounts](#standard-accounts) says.
- 0.4 GB of disk for 6529 AI, and room for the models you serve: from
  0.6 GB for a small one to over 100 GB for the largest.
- For the GPU: an NVIDIA, AMD or Intel GPU with its maker's current
  driver, which brings Vulkan. Without one, the models run on the
  processor.
- Speech to text needs `ffmpeg.exe` on the PATH. The installer doesn't
  carry it. Without it, whisper-server exits as it starts, and the
  service starts it again every minute, with "engine restarting: exited
  (exit status: 0)" in the log.
- Reading chat replies aloud takes `chatterbox-turbo`, 1.0 GB of disk,
  and needs no other program. In a build from `main` on a c7i.4xlarge,
  16 vCPUs on AWS with Windows Server 2022, its engine held 2.3 GB of
  memory at most, and spoke 21 seconds of audio in 21 seconds. With
  `0.1.0-rc.10` on a c8i.xlarge, 4 vCPUs with Windows Server 2025, it
  spoke 21.4 seconds in 58.3 seconds.
- For sessions, from `0.1.0-rc.5` on: a processor with
  hardware virtualization turned on in the firmware settings, and
  Windows 11 or Windows Server 2022 or later. OpenVMM's makers don't
  support Windows 10. Sessions need 0.46 GB more disk in the data
  folder for the Linux guest, and 0.53 GB while it downloads. Each
  session's workspace takes up to its disk limit, 4 GB unless the config
  sets another.

## Download and check the installer

Download `6529-ai-0.1.0-rc.11-windows-x64-setup.exe` and `SHA256SUMS` from the
same release. In PowerShell, in the folder you saved them to:

```powershell
Get-FileHash .\6529-ai-0.1.0-rc.11-windows-x64-setup.exe
Select-String windows-x64-setup SHA256SUMS
```

The two SHA-256 values must be the same. If they differ, delete the
file and don't run it.

The installer is signed by 6529 Collection LLC. When you open it,
Windows asks whether to let it make changes, and names that publisher.
If it names another publisher, or "Unknown publisher", don't run it.

## Install

1. Open the installer and let it make changes to your computer.
2. Keep the folder it suggests, `C:\Program Files\6529 AI`, or choose
   another.
3. **How this computer is used.** Choose whether a 6529 validator runs
   on this computer too:
   - **No: 6529 AI alone on this computer.**
   - **Yes: 6529 AI beside a validator.** 6529 AI then runs below normal
     priority, so the validator's work goes first.

   We recommend a separate computer for the validator. On one computer,
   a flaw in an engine that an attacker exploits can reach the
   validator's keys, and a busy model can slow the validator's votes.
   Others can also link your validator to your 6529 AI by when the
   computer is on.
4. **Where the models run.** The installer picks **On the GPU, through
   Vulkan** when Windows lists a GPU with its maker's driver and Vulkan
   is installed, and **On the CPU only** otherwise. Microsoft's Basic
   Display Adapter, which Windows uses when no GPU driver is installed,
   and the adapter of a remote session don't count. The page says what
   it found.
5. **Select Additional Tasks**, from `0.1.0-rc.5` on.
   Tick **Turn on Windows Hypervisor Platform** to run sessions, each in
   a Linux VM of its own (see Sessions below). The box is unticked unless
   you ticked it in an install before. Setup then turns on that Windows
   feature, and Windows has to restart to finish.
6. **Ready to Install** lists the folder and your answers. Choose
   **Install**. It takes under a minute.
7. Leave **Open the 6529 AI page** ticked and choose **Finish**. Your
   browser opens the page, signed in. If you turned on Windows
   Hypervisor Platform, Setup first asks to restart Windows; sessions run
   once it has.

If the page doesn't open, the service didn't start within 60 seconds.
Its log, `%LOCALAPPDATA%\6529-ai\logs\6529-ai.log`, says why.

## Use it

[getting-started.md](getting-started.md) takes you from here to a first
chat with a model on this computer. In short:

- **Open the page** from the Start menu: **6529 AI**, or with **Open
  page** in its tray icon. A sign-in link works once, within 24 hours,
  and each makes a new one. From `0.1.0-rc.5` on, the
  Start menu entry also shows the tray icon when it doesn't show.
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
- **Sessions.** In `0.1.0-rc.4` the page's Sessions and Internet access
  sections say that sandboxes run on Linux only. From `0.1.0-rc.5` on,
  sessions run here, as the next section says.
- **Share your models over IPFS.** On the Provider screen, IPFS keeps
  the models you download in IPFS and shares them with other computers,
  as [ipfs.md](ipfs.md) says, with what it exposes. The installer let
  Kubo, `kubo\ipfs.exe`, through Windows Defender Firewall for that, so
  Windows doesn't ask when IPFS turns on.

## The tray icon

From `0.1.0-rc.5` on, 6529 AI shows its icon, 6529's
glyph on a black square, in the notification area at the right end of
the taskbar while you are signed in. A gray ring in its lower right
corner means the service is stopped. Windows first puts a new icon under
the arrow beside the clock; drag it from there onto the taskbar to keep
it in sight. Click it for its menu, the same as on a Mac:

| Item | What it does |
| --- | --- |
| "6529 AI is running" | The service's state: running, starting or stopped. While it runs, the line under it names the models this computer serves |
| "Update: ..." | The Update screen's news, while there is any. It opens the page |
| **Open page** | Opens the page signed in, as `6529-ai-cli open` does |
| **Stop 6529 AI** | Stops the service and the models it runs. While it stops, the item says "Stopping 6529 AI" |
| **Start 6529 AI** | Starts the service again. The page answers within a minute |
| **Quit menu (6529 AI keeps running)** | Removes the icon and leaves the service as it is |

Neither Stop nor Start needs an administrator. **Start 6529 AI** runs the
scheduled task `\6529 AI\Service`. **Stop 6529 AI** runs the task
`\6529 AI\Stop`, which runs as SYSTEM and ends the service with the
engines it started, and nothing else. When your account is an
administrator's, Windows starts the service with the administrators'
rights, and that first process waits, holding them, while a copy
without them runs the service. Your own programs can't end the first
process, so a task of SYSTEM's does it. The installer lets your account, and no other, run those two
tasks. `6529-ai-cli.exe stop` and `start` do the same in PowerShell. A
stopped service stays stopped until you choose **Start 6529 AI** or the
computer starts again, and the updater leaves it stopped when it
installs a release.

The task `\6529 AI\Tray` starts the icon when you sign in. After **Quit
menu**, **6529 AI** in the Start menu shows the icon again and opens the
page. When a menu item fails, a line under the state says why, and
`%LOCALAPPDATA%\6529-ai\logs\6529-ai-tray.log` has the icon's log.

On Windows Server 2025 on AWS, a test installer of this release set the
icon up. It started when the account that installed 6529 AI signed in.
Clicks on its menu, made with the mouse by a script in that account's
session, did what the table says. Stop left no process of the service.
That ran for the account while it was an administrator, through its
token without the administrators' rights, and again after it was made a
standard account. An account made standard after the install keeps its
task, which then needs the right to log on as a batch job. Administrators
and Performance Log Users have it. Installing again from that account
sets it up as [Standard accounts](#standard-accounts) says.
Another standard account couldn't run either task. Setup over the
earlier test build, and the updater's install as SYSTEM, each started
the icon again.

## Sessions

From `0.1.0-rc.5` on, the VM and hosting offers run
agents' sessions on Windows: work sessions, and apps kept running. Each
session runs in a Linux VM of its own, through OpenVMM, Microsoft's
virtual machine monitor, on Windows Hypervisor Platform, the part of
Windows that lets a program run VMs. The installer carries OpenVMM. The
VMs boot the Linux guest, which the page downloads the first time you
turn sessions on, as [The Linux guest](#the-linux-guest) says.

1. Turn on Windows Hypervisor Platform: tick **Turn on Windows
   Hypervisor Platform** in the installer, or turn on **Windows
   Hypervisor Platform** in **Turn Windows features on or off**. Restart
   Windows when asked.
2. On the page's Provider screen, turn on **VMs**, and **Internet
   access** for sessions that reach the internet. The first time, the
   page asks "Download the Linux guest?": choose **Download and turn
   on**.
3. In the Sessions section, start a session from the image
   `debian-13-x86_64.ext4`, which the VM offer links from the guest into
   `%LOCALAPPDATA%\6529-ai\host\images` as it starts, and run commands
   in it.

While Windows Hypervisor Platform is off, the VM offer fails at start
with: "Sessions need Windows Hypervisor Platform, which is off. Run the
6529 AI installer again and choose Turn on Windows Hypervisor Platform,
or turn it on in Windows Features; Windows restarts to finish."

What protects this computer from a session, and the limits:

- **The VM.** Hardware virtualization stands between the session and
  Windows, through the same hypervisor Hyper-V uses. OpenVMM runs as
  you, with no administrator rights, one `openvmm.exe` for each running
  session. A flaw in OpenVMM's device emulation or in the hypervisor
  gives a session your rights on this computer, the same as the
  service's.
- **The way out.** A session's VM has no network device. Its programs
  reach the internet only through the internet access offer's proxy,
  over the VM's vsock, so the proxy records each connection and applies
  the session's lists. With internet access off, a session has no way
  out. A connection that skips the proxy fails at once.
- **The sockets.** The service reaches each VM through AF_UNIX sockets
  in `%LOCALAPPDATA%\6529-ai\host\v`. Your account, the administrators
  and SYSTEM can open them, so a program of yours can run commands in
  your sessions.
- **The limits.** A session gets whole cores: its CPU limit rounded
  down, and at least one. It also gets its memory, its workspace's size
  and its process count.
- **TLS recording.** Under TLS recording the guest trusts the proxy's
  certificate authority, which the service writes into it at each boot.
  A session that runs as root in its guest can change that.

Sessions have run on Windows Server 2025 on an AWS computer under nested
virtualization. A VM booted and ran its first command 2.2 to 3.6 seconds
after the start. Four VMs ran at once, and a user who isn't an
administrator ran them. They haven't run on an AMD processor.

### The Linux guest

Sessions boot a Linux guest: Linux 6.18.63 and Debian 13 with a shell,
Python, git and curl, and `ai6529-init`, 6529 AI's own program, as its
init. The installer doesn't carry it. Linux and most of the programs in
Debian are under the GPL. 6529 publishes the guest apart from 6529 AI,
with its source beside it, so the installer itself stays under the
Apache License 2.0. [guest-notices.md](../guest-notices.md) lists each
part and its license.

The first time you turn VMs or hosting on, the Provider screen asks
before the guest downloads. Under "Download the Linux guest?" it says
how big the guest is, that it is under the GPL, and where its source and
licenses are. **Download and
turn on** fetches it and starts the offer. The offer's row says how far
the download has come. The x86_64 guest is a 75.2 MB download and takes
459 MB on disk.

- **Where it comes from.** 6529 AI fetches the guest's archive by its
  IPFS CID. It comes through Kubo while IPFS is on, and through the
  gateways in the config's `[registry]` otherwise, or when Kubo can't
  find it. 6529 AI keeps the archive only when its size and SHA-256
  match the ones this build was made with. It then unpacks it, checks
  the kernel and the image against their own SHA-256, and deletes the
  archive.
- **Where it goes.** `%LOCALAPPDATA%\6529-ai\guest`, in a folder named
  after the archive's SHA-256.
- **When a download fails.** The offer fails with the reason, such as
  "the Linux guest didn't download: ... Check that this computer is
  online, then try again". **Try again** in its row downloads it again,
  from where it stopped when the bytes so far were right.
- **After an update.** An update of 6529 AI that pins another guest
  fetches it the next time sessions start, without asking again, and
  removes the old one.

A guest fetched through Kubo isn't pinned, so this computer doesn't
offer it to others. Kubo still holds the blocks it read, and serves them
to any IPFS peer that asks, until its next garbage collection.

## Command line

The command line is `C:\Program Files\6529 AI\bin\6529-ai-cli.exe`, not
on the PATH. `6529-ai-cli.exe status` shows the service and its models,
and `6529-ai-cli.exe --help` lists every command.

## Where things are

| What | Where |
| --- | --- |
| The programs | `C:\Program Files\6529 AI` |
| The config | `C:\Program Files\6529 AI\6529-ai.toml` |
| The data folder: models, keys, settings | `%LOCALAPPDATA%\6529-ai` |
| The log | `%LOCALAPPDATA%\6529-ai\logs\6529-ai.log` |
| The Linux guest sessions boot, once downloaded | `%LOCALAPPDATA%\6529-ai\guest` |
| Each session's workspace, console log and OpenVMM's log | `%LOCALAPPDATA%\6529-ai\host\sessions\<session>` |
| What starts it | The scheduled task "\6529 AI\Service" in Task Scheduler |
| The tray icon | `C:\Program Files\6529 AI\bin\6529-ai-tray.exe`, which the task "\6529 AI\Tray" starts at sign-in; its log `%LOCALAPPDATA%\6529-ai\logs\6529-ai-tray.log` |
| What stops it for the tray icon | The task "\6529 AI\Stop", run as SYSTEM when you choose Stop 6529 AI |
| The updater | The task "\6529 AI\Update", run as SYSTEM every 15 minutes; its program in `C:\Program Files\6529 AI Updater`, its folder `%ProgramData%\6529-ai-updater` |

The task runs the service as you, at every start of the computer,
whether you are logged on or not, with no window. The service and its
engines run with your account's rights: an attacker who exploits a flaw
in an engine through a model file or a request gets them too.

When your account is an administrator's, Task Scheduler gives a task
that runs whether you are logged on or not your account's full token.
It does so at high integrity, with no UAC prompt, and at the task's
limited run level too. In `0.1.0-rc.4` the service ran with it: on
Windows Server 2025 its process had the Administrators group enabled
and high integrity. From `0.1.0-rc.5` on, the service, started
with a full token, starts itself again with a normal user's token and
waits. That copy runs the service, and the engines, Kubo and OpenVMM it
starts run with its token. That token is your account's at medium
integrity, with the Administrators group for deny only and none of the
administrators' privileges, as your programs have before UAC elevates
them. The first process keeps the full token
while it waits. It reads only its arguments, starts the copy and passes
on its exit code. The updater's install of that release, as SYSTEM, is
enough: the task stays as it was, and the new program lowers itself. On
Windows Server 2025 on AWS, after the updater's install of a test build
over `0.1.0-rc.4`, the copy showed medium integrity and the first
process high. After a restart and an administrator's install, a model
answered a chat, IPFS reached its peers and a session ran a command,
while llama-server, Kubo and OpenVMM showed medium integrity too.

This is the protection UAC gives your own programs, with UAC's limits.
Microsoft doesn't count UAC as a security boundary. A program that runs
as you at medium integrity can't change Windows or other accounts' files
by itself. It can still read and change your own files and your part of
the registry. The programs you run elevated read those, so it can reach
the administrators' rights through them, or through a flaw in UAC.

The service listens on 127.0.0.1 only, so other computers can't reach the
page or the API. On the network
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

The config holds the installer's choices and changes only when you edit
it; the service reads it at start. To change your answer to the
installer's questions, uninstall, delete the config if it is left, and
install again.

## Standard accounts

From `0.1.0-rc.5` on, a standard account can install
6529 AI. Open the installer from that account. Windows asks for an
administrator's name and password, and Setup runs as that administrator.
Setup asks Windows which account opened it and sets 6529 AI up for that
account: the service, the tray icon and the data folder in that
account's profile. The administrator's account gets none of them.

Only an administrator's account can register a task that runs whether
it is signed in or not, and only for itself. A standard account's
service therefore runs only while that account is signed in:

- It starts when the account signs in and stops when it signs out.
- After a restart it doesn't run until the account signs in. Models
  served to others, IPFS and sessions wait with it.
- The task runs `bin\6529-ai-tray.exe service`, which starts the service
  with no window. The service and its engines run with the account's
  own token, at medium integrity.

To run the service whether anyone is signed in or not, install from an
administrator's account instead. Granting the standard account the right
to log on as a batch job doesn't help. On Windows Server 2025, the
account itself and an administrator were refused such a task for a
standard account that held that right. SYSTEM was refused one for any
other account.

On Windows Server 2025 on AWS, a standard account opened a test
installer of this release, and an administrator's name and password went
into Windows' prompt. Setup set the service, the icon and the data
folder up for the standard account. Its service and icon ran with its
own token at medium integrity, and the icon's **Stop 6529 AI**, **Start
6529 AI** and **Open page** worked. After a restart the service started
when the account signed in, and its desktop showed no window but the
taskbar's.

## Updates

From `0.1.0-rc.3`, 6529 AI updates itself. Once an hour the service asks
6529.io for 6529's signed release list, through Tor. When a newer release is out,
it downloads this computer's file of it 30 minutes to 12 hours later, or
within 30 minutes for an urgent one. A separate program, the updater, checks that 6529 signed the list and
that the file carries 6529 Collection LLC's signature. It installs the release while 6529 AI is idle, whatever other programs do:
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
  takes effect at once. `6529-ai-cli.exe update auto off` does the same.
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

`0.1.0-rc.5` doesn't update itself on Windows. Its Update screen says
"The automatic updater isn't set up on this computer" although the
installer set it up: its service couldn't see the updater. Install the
next release by hand once, over it, as above; it keeps the config, the
models and the sign-ins.

The updater runs only when 6529 AI is in its own folder,
`C:\Program Files\6529 AI`. Installed elsewhere, it updates by hand, and
the page says so.

## Install without the screens

From an administrator's PowerShell:

```powershell
.\6529-ai-0.1.0-rc.11-windows-x64-setup.exe /VERYSILENT /PLACEMENT=validator /ENGINES=cpu
```

`/PLACEMENT` is `alone` or `validator`, and `/ENGINES` is `auto`,
`vulkan` or `cpu`. From `0.1.0-rc.5` on, `/SESSIONS=1`
turns on Windows Hypervisor Platform. When Windows must restart to
finish, Setup with `/NORESTART` leaves the restart to you, and exits
with code 0, or with 3010 when you also give Inno Setup's
`/RESTARTEXITCODE=3010`. A silent install never turns it on without `/SESSIONS=1`,
whatever an install before chose, so the updater never does. Unless given, an install over an earlier one keeps its
answers, and a first install takes `alone` and `auto`, which picks as the
screen does. `/NOSTART=1` leaves the service stopped. The install's log, which `/LOG=FILE` writes, names each
display adapter and whether it counts as a GPU for Vulkan. The page
doesn't open after a silent install.

## Uninstall

In Settings, Apps, choose **6529 AI** `0.1.0-rc.11` and **Uninstall**. The
uninstaller stops the service and the tray icon, removes the tasks, the programs, the
updater's folders and the Start menu entry, then asks whether to delete the data folder too.
For a standard account's install in `C:\Program Files\6529 AI`, that is
the standard account's data folder. Installed elsewhere, the uninstaller
doesn't know that folder and leaves it; delete it by hand.
It leaves Windows Hypervisor Platform on, since other programs use it
too. Turn it off in Windows Features if nothing else needs it. Keep
it to keep your models for a later install; deleting it can't be undone.
