# Release builds

The scripts in this folder build the packages a community member
installs 6529 AI from, without a compiler. macOS gets a `.dmg` holding
an app, Windows an installer `.exe`, and Linux a `.tar.gz` and a `.deb`.
They build the service and the command line from this repository, at
the version in `Cargo.toml`. They build the engines from
the commits in [pins/engines.tsv](../../pins/engines.tsv), then write a
checksum file and a manifest of every package. A maintainer runs them for
each release.

[6529.io/ai](https://6529.io/ai) lists the test releases. 6529 signs
the Windows installer and the macOS disk image with its own identities,
which this repository never holds (Signing, below). A build of yours is
unsigned unless you sign it with identities of your own.

## The packages

These examples record the filenames and sizes of `0.1.0-rc.11`.
Use the version in `Cargo.toml` for a new build. The signed release
list gives the exact size of each published package.

| Package | System | Engines run on | Size of `0.1.0-rc.11` |
| --- | --- | --- | --- |
| `6529-ai-0.1.0-rc.11-macos-arm64.dmg` | macOS 13.3 or later, Apple silicon | The GPU, through Metal | 265 MB |
| `6529-ai-0.1.0-rc.11-windows-x64-setup.exe` | Windows 10 1809, Windows Server 2019 or later, x64 | The GPU through Vulkan, or the CPU, chosen at install | 101 MB |
| `6529-ai-0.1.0-rc.11-linux-x86_64-cpu.tar.gz`, `6529-ai_0.1.0-rc.11_amd64.deb` | Linux on x86_64 with glibc 2.34 or later and systemd | The CPU | 146 MB, 112 MB |
| `6529-ai-0.1.0-rc.11-linux-x86_64-cuda.tar.gz`, `6529-ai-cuda_0.1.0-rc.11_amd64.deb` | The same, with an NVIDIA GPU and its driver 575 or later | The GPU, through CUDA 12.9 | 1.26 GB, 1.05 GB |
| `6529-ai-0.1.0-rc.11-linux-arm64-cpu.tar.gz`, `6529-ai_0.1.0-rc.11_arm64.deb` | Linux on 64-bit ARM with glibc 2.34 or later and systemd | The CPU | 124 MB, 92 MB |
| `6529-ai-0.1.0-rc.11-linux-arm64-cuda.tar.gz`, `6529-ai-cuda_0.1.0-rc.11_arm64.deb` | The same, with an NVIDIA GPU and its driver 575 or later, such as NVIDIA's DGX Spark | The GPU, through CUDA 12.9 | 1.23 GB, 1.03 GB |

Sizes are in units of 1,000,000 bytes. Installed, the CPU packages take
0.2 to 0.4 GB and each CUDA package 1.6 to 1.7 GB. In the Mac app of
`0.1.0-rc.10`, `Contents/Resources/6529-ai` takes 682 MB, 457 MB of it
MLX's engine. A file name carries the
version as `Cargo.toml` gives it. Inside a `.deb`, `0.1.0-rc.14`
becomes `0.1.0~rc.14`. Debian sorts a version with `~` before the same
version without it, so 0.1.0 installs over the release candidate as an
upgrade.

Every package holds `6529-ai`, `6529-ai-cli`, `llama-server`,
`whisper-server`, `sd-server`, Kubo 0.43.1 from
[pins/binaries.tsv](../../pins/binaries.tsv), the license texts, the two
default configs and `build-info.json`. On macOS they are inside the app,
in `6529 AI.app/Contents/Resources/6529-ai`, beside MLX's engine in
`engines/mlx`: a Python runtime with MLX and mlx-lm, and `serve.py`. The CUDA packages also hold the
CUDA 12.9 runtime and cuBLAS libraries from NVIDIA's archives pinned
there, which make up most of their size. The Linux CUDA packages also
carry vLLM's installer, `share/vllm-install.sh`, and the table of wheels
it installs, `share/vllm.tsv`: 110 KB, and none of vLLM itself. The
person runs the installer to add vLLM ([BUILDING.md](../../docs/BUILDING.md),
Install vLLM). The Linux packages also hold
gVisor's `runsc` 20261109.0, from that file, in `sandbox/`, with the four
helpers it runs from `gvisor-bin/`: 75 MB unpacked. Beside them is the
unit of the sandbox helper, `6529-ai-sandbox.service`, which runs
sessions for the service and is off until the person turns it on. The archive's other
programs, 112 MB more, run no session and are left out. Firecracker is
left out: its pins are for x86_64 alone and its guest image is 428 MB,
so a Firecracker session needs a manual setup
([BUILDING.md](../../docs/BUILDING.md)).

Built from this repository on 22 November 2026, with gVisor, the CPU
`.deb` was 108 MB and the CPU `.tar.gz` 140 MB on x86_64, and 89 MB and
118 MB on arm64. Nobody built the CUDA packages with it; `build.sh` adds
gVisor to every Linux target.

`licenses/` holds 6529 AI's license and NOTICE, each engine's license
and the licenses it carries for code it includes, Kubo's, NVIDIA's for
the CUDA libraries, and `THIRD-PARTY-RUST.txt`. That file lists each
Rust crate compiled into the two programs, 588 to 607 by system, with
its license and the license files its package carries. 88 to 90 crates
carry no license file, and are listed with their license's SPDX name
alone.

Each installer asks the question of the specification's section 1.1:
6529 AI alone on the computer, or beside a validator, with the warning
that recommends a separate computer. On macOS the app asks it the first
time it opens. It then writes the config, starts the service and
opens or prints the page's sign-in link. The guides in
[docs/install/](../../docs/install/) walk a community member through it.

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Programs | `6529 AI.app/Contents/Resources/6529-ai`, the app in `/Applications` or wherever the person puts it | `C:\Program Files\6529 AI` | `/opt/6529-ai` |
| Config | `6529-ai.toml` in the data folder | `6529-ai.toml` in the programs' folder | `/etc/6529-ai/6529-ai.toml` |
| Data folder | `~/Library/Application Support/6529-ai` of the person who opens the app | `%LOCALAPPDATA%\6529-ai` of the user who installs | `/var/lib/6529-ai` |
| Runs as | That person | That user | The system user `ai6529`; sessions run through the sandbox helper, as root, once it is on |
| Started by | That person's LaunchAgent `io.6529.ai`, at login | The scheduled task "6529 AI", at boot, logon type S4U | The systemd unit `6529-ai.service` |
| Log | `~/Library/Logs/6529-ai.log` | `logs\6529-ai.log` in the data folder | `journalctl -u 6529-ai` |
| Removed by | `Contents/Resources/uninstall.sh` in the app, then the app to the Trash | Settings, Apps | `sudo apt remove 6529-ai`, or `/opt/6529-ai/share/uninstall.sh` |

The log files on macOS and Windows grow without a limit; nothing rotates
them.

### The macOS app

`6529 AI.app` is the whole of 6529 AI on a Mac, and sets itself up
without an administrator password. Its program,
`Contents/MacOS/6529-ai-app` from `crates/ai-mac-app`, runs the app's
script, `Contents/Resources/6529-ai-app.sh` from
[macos/app.sh](macos/app.sh), with `/bin/bash`. Run with `menu`, the
same program shows the menu bar icon (`crates/ai-tray`); a LaunchAgent
the script writes runs it so at login. The program is there
because macOS reads an app's processor from its program: with the
script there, a Mac without Rosetta asked to install Rosetta before it
opened the app. Each time the app opens, the script:

1. Refuses to go on when it runs from a disk image, or from App
   Translocation's temporary copy of a downloaded app that Finder hasn't
   moved. Both go away, and the LaunchAgent would name a program that is
   gone, so it says to drag the app to Applications. It also refuses
   when the launchd daemon of a `.pkg` release candidate is there.
2. The first time, with no `6529-ai.toml` in the data folder, asks the
   question in a dialog, **Alone** or **Beside a validator**, with
   **Quit**. **Beside a validator** is the default when the validator's
   LaunchAgent or daemon is on the Mac. It copies `config/alone.toml`
   or `config/validator.toml` there.
3. Points each engine and Kubo path in the config that names a 6529 AI
   app's own copy at this app's copy, so a moved app keeps working. A
   path to a program of the person's own stays.
4. Writes `~/Library/LaunchAgents/io.6529.ai.plist`, which runs
   `6529-ai --config` with that config. When the file changed, from a
   moved app or a new version, it unloads the old agent, waits up to 60
   seconds for the service to stop, and loads the new one with
   `launchctl bootstrap gui/UID`. It starts a loaded agent that doesn't
   run with `launchctl kickstart`.
5. Writes and loads `~/Library/LaunchAgents/io.6529.ai.updater.plist`,
   the updater, and `io.6529.ai.menu.plist`, which runs the app's
   program with `menu` at login. It starts the menu's agent when it is
   loaded and doesn't run, as after Quit menu.
6. Waits up to 60 seconds for the service, then runs `6529-ai-cli open`.

While the menu bar icon runs, macOS hands an open of the app from the
Finder to it. The icon then opens the app again in a new copy
(`open -n`), which runs the script as above.

Each refusal and failure ends in a dialog that says what to do, and
the script logs each step in the service's log. `6529-ai-app alone` or
`validator`, run in Terminal, answers the question without the dialog.
The LaunchAgent restarts the service when it exits with an error, and
names the app in `AssociatedBundleIdentifiers`. For the signed app,
macOS's "Background Items Added" says "“6529 AI” added items", and lists
the agent under the app and 6529 Collection LLC. For an unsigned build
it named the program, "6529-ai".
`Contents/Resources/uninstall.sh` unloads it and deletes it, and with
`--data` the data folder and the log.

The service runs while the person is logged in, from login. A Mac with
nobody logged in runs no 6529 AI. The `.pkg` that came before ran it as
a launchd daemon from boot. A daemon takes an administrator password to
set up, and a signed `.pkg` takes a Developer ID Installer identity,
which 6529's Apple certificate doesn't hold.

### The default config

`release.py config` writes two configs into each package, `alone.toml`
and `validator.toml`, and the installer, or the macOS app, copies one of
them. Both put the service in local mode with:

- the engines and Kubo the package carries. On macOS these are absolute
  paths into `/Applications/6529 AI.app`, which the app points at its
  own copy wherever it is;
- the interim registry on IPFS, so the page's Provider screen lists its
  models under Models, and the first model served there turns inference
  on. The index is the CID of `pins/registry/index.json` at the
  release's commit. An update keeps the config, so the service reads its
  own release's index in place of an index that an earlier release's
  config named, as `SHIPPED_INDEXES` in `crates/ai-service/src/config.rs`
  lists them. An index no release shipped stays;
- the 6529 AI network off, and in the page with `show_in_page = true`,
  where the person turns it on. It names no transport, so it connects
  through Tor until the person picks another on the page, and lists the
  providers in `NETWORK_PROVIDERS`, or none, beside those the person
  adds on the page. An update keeps the config: the service reads the
  `[network]` section that earlier releases wrote, with its
  `show_in_page = false`, as `true` while it matches line for line, as
  `SHIPPED_HIDDEN_NETWORK` in `crates/ai-service/src/config.rs` lists
  it;
- IPFS, internet access, VMs and hosting off until the person turns
  them on in the page;
- on Linux, `[offers.vm]` and `[offers.hosting]` with gVisor's `runsc`
  in `/opt/6529-ai/sandbox`. `release.py config` also writes these two
  tables alone, as `sandbox.toml`, and `setup.sh` adds them to a kept
  config from an earlier release that names neither offer. The service's
  unit names the sandbox helper's socket in `AI_6529_SANDBOX_HELPER`.
  The config doesn't, since a release from before the `helper` key would
  refuse a config with it after an update went back.

The config can't turn inference on by itself: the service refuses
`[offers.inference] enabled = true` with nothing in `[[serve]]`. Left
out, inference starts with the first model served from the page.

`validator.toml` adds `[guard] low_priority = true`, so the service and
every engine run below normal priority. `pressure_url` stays unset,
because the validator doesn't serve its pressure signal yet.

The registry's gateways are values 6529 gives at build time, never
committed:

| Variable | Goes into | Left out |
| --- | --- | --- |
| `REGISTRY_INDEX` | `[registry] index` | The CID of [pins/registry/index.json](../../pins/registry/index.json) |
| `REGISTRY_GATEWAYS` | `[registry] gateways`: HTTPS base URLs, space-separated | None, and the package fetches no registry model until IPFS is on. The build warns |
| `REGISTRY_PEERS` | `[registry] peers`: multiaddrs Kubo dials first | None |
| `NETWORK_NAME` | `[network] name` | The service's own, `6529-ai-test-1` |
| `NETWORK_PROVIDERS` | `[network] providers`: providers' contact multiaddrs, space-separated | None, so the network reaches nobody until the person lists a provider |

## Build machines

Build each package on its own system. The release candidates were built
with these tools:

| Package | Machine | Tools |
| --- | --- | --- |
| macOS | EC2 Mac `mac2-m2.metal`, macOS 15.8.2 | Xcode command line tools with Apple clang 17.0.0, Homebrew's CMake 4.5.0 and Ninja, Rust 1.96.0 through rustup. The VM runner needs the same tools' `swiftc`; Swift 6.2.4 built it on macOS 15.8.3 |
| Windows | Windows Server 2025 | Visual Studio 2022 Build Tools 17.14 with MSVC 14.44 and the Windows 11 SDK 10.0.26100, CMake 4.3.3, Vulkan SDK 1.4.363.1, Inno Setup 6.7.1, Rust 1.96.0 and, for OpenVMM, Rust 1.98.1, Python 3.12, Git Bash |
| Linux x86_64 | EC2 `c8i.24xlarge`, Ubuntu 22.04 | `build-essential` with GCC 11.4, CMake 3.22.1, Ninja, `xz-utils`, `bzip2`, `dpkg-dev`, Python 3.10, Rust 1.96.0; for CUDA, NVIDIA's `cuda-toolkit-12-9` from its apt repository |
| Linux arm64 | EC2 `c8g.8xlarge`, Ubuntu 22.04 | The same, without CUDA |
| Linux arm64 with CUDA | EC2 `c8g.16xlarge`, Ubuntu 22.04 | The same, with NVIDIA's `cuda-toolkit-12-9` from its sbsa repository |

The Linux packages are built on Ubuntu 22.04 because what the build
links against sets the oldest glibc the programs run on, 2.34 there. On
an older system apt or `install.sh` stops before anything is copied. The macOS builds
set 13.3 as the oldest macOS.

`bzip2` unpacks gVisor's release archive; Ubuntu 22.04's server image
has it, and the builds of 22 November 2026 installed it with the rest.

The Windows tools came from Chocolatey: `choco install innosetup
--version 6.7.1` and `choco install vulkan-sdk --version 1.4.363.1`.
OpenVMM needs Rust 1.97 or later, so build.sh builds it with the
toolchain `OPENVMM_TOOLCHAIN` names, 1.98.1, which rustup must have:
`rustup toolchain install 1.98.1`. build.sh stops rustup from fetching a
toolchain by itself. Building OpenVMM took 12 minutes on 48 threads of a
Xeon 6975P-C, once for both targets. On
Ubuntu, NVIDIA's apt repository comes from its `cuda-keyring_1.1-1_all.deb`
package, in the repository's `x86_64` folder or, for arm64, its `sbsa`
folder. The engines' source archives, Kubo and the CUDA libraries are
downloads the scripts check against their pins; nothing else a package
carries is downloaded.

## Build a release

On each build machine, from a clean checkout of the commit to release:

```bash
export REGISTRY_GATEWAYS="https://..."
deploy/release/build.sh linux-x86_64-cpu
deploy/release/package-linux.sh linux-x86_64-cpu
```

| Machine | Commands |
| --- | --- |
| macOS | `build.sh macos-arm64`, then `package-macos.sh` |
| Windows, in Git Bash, with `VULKAN_SDK` set | `build.sh windows-x64-cpu`, `build.sh windows-x64-vulkan`, then `package-windows.sh`, or `sign-remote.sh windows` for a signed installer |
| Linux x86_64 | `build.sh linux-x86_64-cpu` and `package-linux.sh linux-x86_64-cpu`; the same for `linux-x86_64-cuda` |
| Linux arm64 | `build.sh linux-arm64-cpu`, then `package-linux.sh linux-arm64-cpu`; the same for `linux-arm64-cuda` |

`build.sh` works in `target/release-pkg/` unless `OUT` names another
folder, and keeps its downloads in `cache/` there unless `CACHE` does. It
stages the package's tree in `stage/TARGET/`, and each package script
writes into `dist/`. A second run builds only what changed.

| Build, from nothing | Took |
| --- | --- |
| Linux arm64, on a `c8g.8xlarge` | 3 minutes |
| Linux x86_64 for the CPU, on a `c8i.24xlarge` | 3 minutes |
| Linux x86_64 with CUDA, on the same machine after the CPU build | 17 minutes, and 1 minute to pack |
| Linux arm64 with CUDA, on a `c8g.16xlarge` | 22 minutes, and 3 minutes to pack |
| Windows, each target, on 48 threads of a Xeon 6975P-C | 8 minutes for the CPU, 10 for Vulkan |
| macOS, on the M2 | 5 minutes |

Installing NVIDIA's CUDA toolkit with apt took 4 more minutes, on either
processor.

`build.sh` stops when a program loads a library the package doesn't
carry. On Linux that is anything beyond glibc, libstdc++ and libgcc, but
for the CUDA libraries on the CUDA targets. On macOS it is anything
outside `/usr/lib` and `/System`, and on Windows Microsoft's Visual C++
runtime. It records the oldest glibc or macOS the programs need in
`build-info.json`.

Then gather every package with its `.build-info.json` files in one
folder and write the checksums and the manifest:

```bash
python3 -I deploy/release/release.py manifest --dist DIST
```

It writes `SHA256SUMS` and `manifest.json`. The manifest lists each
package with its kind, version, source commit, targets, SHA-256 and
size, and how it is signed, from the `.signed.json` record that
`sign-remote.sh` leaves beside it, or `false`. Once for the release it
lists the engines' pinned commits, Kubo's release, the CUDA libraries'
versions, and each build's tools. It stops when the packages come from
different commits or from a tree with changes not committed;
`--allow-mixed` and `--allow-dirty` let a test through, and the manifest
then lists each commit. `SHA256SUMS` lists `manifest.json` too, so the
signature of `SHA256SUMS` (Signing, below) covers the manifest.

### How the engines are built

- **Static,** so each engine is one program; on Windows with the C
  runtime built in, so no package needs Microsoft's Visual C++ runtime
  installed.
- **For a processor family, never the build machine's own.** x86_64 needs
  AVX2, FMA and F16C: Intel since 2013 and AMD since 2015. ARM needs
  ARMv8.2 with dot products and half floats: AWS Graviton 2 and later,
  Ampere Altra, Raspberry Pi 5 and every Apple silicon Mac. A Raspberry
  Pi 4 can't run them. On a processor without these, the service starts
  no engine, and the page's Start says why, from `ai-probe`'s reading.
  `linux/cpu-check.sh`, which `setup.sh` runs, warns at a Linux install
  and lets it go on. The Windows installer doesn't check.
- **Without OpenMP.** Its runtime would be one more library to carry, and
  ggml's own thread pool takes its place.
- **Without llama-server's web UI and HTTPS.** llama.cpp's build
  downloads a prebuilt UI from Hugging Face unless told not to, and the
  service fetches the models itself.
- **CUDA** for ggml's own list of architectures, from Maxwell to
  Blackwell. Machine code ships for compute capability 8.6, 8.9, 12.0
  and 12.1: the RTX 3000 and 4000 series, the L40S and Blackwell. For
  the others, such as the A100 and the H100, the driver compiles the
  shipped PTX on first use and keeps it in its cache.
- **Windows uses Vulkan for the GPU.** One package then runs on NVIDIA,
  AMD and Intel GPUs, with no NVIDIA libraries to carry. CUDA is faster
  on NVIDIA GPUs, and would add the 0.9 GB of CUDA libraries that the
  Linux CUDA package carries. On a computer with no Vulkan device the
  Vulkan engines run on the CPU. The installer asks, and picks Vulkan
  when WMI lists a working PCI display adapter with its maker's driver
  and `vulkan-1.dll` is in System32, else the CPU engines. Microsoft's
  Basic Display Adapter, Basic Render Driver, Hyper-V video and Remote
  Display Adapter don't count: Windows Server 2025 ships `vulkan-1.dll`
  with only the Basic Display Adapter. The install log names each
  adapter and the verdict.

### Why Inno Setup for Windows

The installer's question, alone or beside a validator with its warning,
is one of Inno Setup's built-in wizard pages, and its uninstaller comes
with it. WiX would need a dialog written by hand and custom actions for
the scheduled task. Inno Setup also makes one `.exe` to download.

The installer, its uninstaller, its Start menu entry and the macOS app
show 6529's glyph. [icons/make_icons.py](icons/make_icons.py) draws the
icons and the wizard's pictures, at the sizes Inno Setup 6.7 picks from
for 100% to 250% scaling, from the glyph the page carries,
`crates/ai-web/static/assets/glyph-6529.svg`. It needs Python 3 alone,
and `python3 -I deploy/release/icons/make_icons.py --check` fails when a
committed picture differs from what it draws. The Ready to Install page
lists the folder and both answers.

The service runs from a scheduled task with logon type S4U, as the user
who installs, from boot, whether that user is logged on or not, and with
no window. A Windows service would need the service's code to answer
Windows' service manager, which it doesn't, and would run it as another
account whose data folder the command line doesn't find.

The installer also adds an inbound rule to Windows Defender Firewall,
"6529 AI: Kubo, for IPFS" in the group "6529 AI", for
`kubo\ipfs.exe` alone, on every network profile. Kubo takes IPFS peers'
connections on port 4001 while IPFS is on in the page. On Windows Server
2025 on AWS, a TCP connection from another computer to that port timed
out with the rule switched off, and went through with it on. Uninstall
removes the rule. Whether Windows 11 would ask the person at the desk
without the rule, nobody has tried.

## Signing

6529's code-signing identities live only in the secrets of a separate
GitHub repository, never in this one. They are the Apple Developer ID
certificate with the Apple ID that notarizes, and the Windows
certificate in Azure Key Vault. A workflow there signs 6529 AI's files
with them, and [sign-remote.sh](sign-remote.sh) sends it the files and
brings the signed ones back. `SIGNING_REPO` names that repository, and
`SIGNING_WORKFLOW` the workflow, `sign-6529-ai.yml` unless set. To sign
a build of your own, give a workflow of yours the same inputs and
outputs; sign-remote.sh's header comment lists them. 6529's release list
is signed apart from the packages, with a secp256k1 key in AWS KMS (The
release list, below).

GitHub starts a workflow by hand only when the signing repository's
default branch holds it; `SIGNING_REF` names the branch whose copy runs.

| What | Signed with | Step |
| --- | --- | --- |
| The Windows installer, its uninstaller, and the programs it installs: `6529-ai.exe`, `6529-ai-cli.exe`, `6529-ai-tray.exe`, `openvmm.exe`, the six engines and Kubo's `ipfs.exe` | Authenticode with 6529's certificate, SHA-256 and an RFC 3161 timestamp | `sign-remote.sh windows` |
| The seven macOS programs in `6529 AI.app` and the 36 Mach-O files of MLX's engine, then the app | `codesign` with 6529's Developer ID Application identity, the hardened runtime and a timestamp; the app notarized, its ticket stapled | `sign-remote.sh macos` |
| The macOS disk image, made again around the signed app | `codesign` with the same identity and a timestamp; notarized, its ticket stapled | `sign-remote.sh macos` |
| `releases.json`, 6529's release list, which 6529.io/ai and every release read | ECDSA on secp256k1, with the release key in AWS KMS | `release.py sign-feed` |

`SHA256SUMS`, which lists every package and `manifest.json`, is published
unsigned from 0.1.0-rc.3 on: the signed release list carries each file's
size and SHA-256. 0.1.0-rc.1's and 0.1.0-rc.2's `SHA256SUMS.sig` were signed
with an Ed25519 key in AWS KMS, whose public half is [release-key-ed25519.pub](release-key-ed25519.pub);
it signs nothing new. The Linux packages carry no signature of their own;
the signed release list covers them. An apt repository with a signed `Release` file
is not built.

The Developer ID Application identity signs everything the disk image
holds and the disk image itself, so 6529's certificate needs no
Developer ID Installer identity, which only a `.pkg` needs. Unsigned,
macOS refuses to open the app until you allow it in System Settings,
Privacy and Security, and Windows SmartScreen warns before the installer
runs.

### Sign a release

You need:

- `gh`, signed in with the right to start the signing repository's
  workflows, and `SIGNING_REPO` set to that repository as `OWNER/NAME`;
- the AWS CLI with its profiles. `SIGNING_PROFILE` names the one for a
  role that writes to the transfer bucket, which names `role_arn` and
  `source_profile`. `RELEASE_SIGNING_PROFILE` names the one for the one
  role that can sign with the release key, and `RELEASE_SIGNING_KEY`
  holds the key's ID or alias. `RELEASE_SIGNING_PQ_PROFILE` names the one
  for the role that can sign with the post-quantum key, and
  `RELEASE_SIGNING_PQ_KEY` holds that key's ID or alias,
  `alias/6529-ai-releases-pq`. `RELEASE_SIGNING_PQ_REGION` names its
  region when the profile names none;
- `SIGNING_BUCKET` set to the transfer bucket's name, which is never
  committed;
- OpenSSL 3.5 or later, the first with ML-DSA, which `release.py
  sign-feed` checks the co-signature with, and Python 3. On Windows, Git
  Bash, and `python` takes the place of `python3` below.

Then:

1. Check the transfer with `deploy/release/sign-remote.sh check`. It
   uploads a small file, fetches it back through a pre-signed link, and
   decrypts a file encrypted to a throwaway certificate. It starts no
   workflow. A run ends with:

   ```text
   01:12:37  a file encrypted to the throwaway certificate decrypted with its key
   01:12:37  the transfer works; the workflow itself was not started
   ```

2. On the Windows build machine, after `build.sh windows-x64-cpu` and
   `build.sh windows-x64-vulkan`, run `deploy/release/sign-remote.sh
   windows`. It runs `package-windows.sh layout`, which lays out the
   installer's files and has Inno Setup write its uninstaller,
   `uninst-6.7.1-HASH.e32`, for signing. One workflow run signs the nine
   programs and the uninstaller. The script checks each signature, puts
   the signed files in place, and writes their SHA-256 into the
   installer as `build-info\signed-programs.sha256`. Then
   `package-windows.sh installer` builds the installer, and a second run
   signs it. The result goes to `dist/`.
3. On the Mac, run `build.sh macos-arm64` and `package-macos.sh`. Copy
   the `.dmg` and its `.build-info.json` into `dist/` on the machine that
   signs, and run `deploy/release/sign-remote.sh macos`. One run signs
   the programs and the app, notarizes and staples the app, makes the
   disk image again around it, and signs, notarizes and staples the disk
   image. The script puts the signed `.dmg` in place of the unsigned one
   and prints what the run's macOS job says of each.
4. Copy the Linux packages and their `.build-info.json` files into the
   same `dist/`.
5. Write the checksums and the manifest:

   ```bash
   python3 -I deploy/release/release.py manifest --dist DIST
   ```

6. Install each signed package and run its install test. The workflow
   never runs the files it signs.

Each package script removes the `.signed.json` record of an earlier
signing, and `release.py manifest` refuses a record whose SHA-256 isn't
the package's.

### What each piece does

- **Each workflow run** takes a zip that `release.py bundle` writes:
  the files, and `build-info.json`, which lists each with its SHA-256
  and size, the version and the commit. The run checks the zip's SHA-256
  before anything else, and refuses a file the list doesn't name, a
  program the workflow doesn't know, and a build from a tree with
  changes not committed. It never runs a file it signs. It returns the
  signed files in a `.tar` encrypted to the throwaway certificate,
  because a public repository's run artifacts are public, and a `SHA256SUMS` of
  them. The workflow's header comment lists every check.
- **On macOS** the run takes the app out of the disk image and checks
  it. The volume "6529 AI" must hold the app and a link to
  `/Applications` and nothing else. The app's identifier must be
  `io.6529.ai.app`, its program `6529-ai-app` beside the script it
  runs, and it must hold no link. It signs each of the seven programs in `Contents/Resources/6529-ai`
  first, under its own identifier, `io.6529.ai.llama-server` and so on,
  and refuses any other program. Only the VM runner gets an entitlement.
  The other six need none: they are compiled ahead of time, and Metal
  builds the engines' shaders in Apple's own compiler service. It also
  signs the 36 Mach-O files of MLX's engine under `engines/mlx`, which
  it lists by path. Each is built for arm64 and signed with the hardened
  runtime, a timestamp and no entitlement, under the identifier
  `io.6529.ai.mlx.<path>`. Among them only `bin/python3` can be a
  program, and the workflow refuses two files with one identifier. `check_signable` in
  `build.sh` stops a macOS build that leaves a link in the app, or a
  program not built for arm64 alone, so such a build fails before it
  reaches the workflow. Then it signs the app, which
  signs its program with it and seals the script and every other file,
  notarizes the app and staples its ticket. It makes the disk image again around the
  signed app with the same volume name and link, signs, notarizes and
  staples it. Last it checks the result as macOS does when a person
  opens it. `spctl -a -t open --context context:primary-signature` on
  the disk image and `spctl -a -t exec` on the app in it must both say
  "Notarized Developer ID". `codesign --verify --strict --deep` must
  pass too. `build-info.json` in the app lists the programs as built:
  signing changes their bytes.
- **The VM runner**, the seventh program, `bin/6529-ai-vm`, needs the
  entitlement `com.apple.security.virtualization` from
  [macos/vm/6529-ai-vm.entitlements](macos/vm/6529-ai-vm.entitlements),
  and no `--deep` re-sign of the app after it. In `0.1.0-rc.10` and
  `0.1.0-rc.11`, as signed, it carries that entitlement alone. No package carries the
  Linux guest, so neither job meets a file of it.
- **The tray icon** on Windows is `bin/6529-ai-tray.exe`, a program of
  the Windows subsystem, and `release.py bundle` puts it into every
  Windows programs bundle. The workflow's Windows job signs it with the
  other programs. The Mac's menu bar icon is the app's own program,
  `6529-ai-app`, which the macOS job signs with the app.
- **The transfer bucket** blocks all public access, encrypts what it
  holds with S3's own keys, refuses connections without TLS, and deletes
  what it holds after 7 days.
  `sign-remote.sh` deletes each zip when the run ends. The pre-signed
  link works for 10 minutes, and is made with a fresh 15-minute session
  of the bucket's role, so it dies with that session.
- **The throwaway certificate** is an RSA key made for one call of
  `sign-remote.sh`, deleted when it ends.
- **The release key** is an ECDSA key on secp256k1 in AWS KMS, in
  6529's release-signing account, that signs
  nothing but 6529 AI's release list (The release list, below). Made on
  21 November 2026, on 6529's approval; its address is
  `0xe8FA289405f8Bd4227aec6256cCD412aE9d0a37B`. `release.py sign-feed` signs with it
  through the profile `RELEASE_SIGNING_PROFILE` names,
  after `aws kms get-public-key` shows it is the key in `release-key.pub`.
  The Ed25519 key that signed 0.1.0-rc.1's and 0.1.0-rc.2's `SHA256SUMS`
  signs nothing new.
- **The post-quantum key** is an ML-DSA-87 key in AWS KMS, in the same
  account, that co-signs nothing but 6529 AI's release list
  (docs/updates.md, section 3.5). Made on 6 December 2026; its key id is
  `0x2b508766bdbe8baaf07b42aeb8e7cbad855ff5cc`, and its public half is in
  [release-key-pq.pub](release-key-pq.pub). One role can sign with it,
  only with `ML_DSA_SHAKE_256`; the account's administrators can't.
  `release.py sign-feed` co-signs with it through the profile
  `RELEASE_SIGNING_PQ_PROFILE` names, after `aws kms get-public-key`
  shows it is the key in `release-key-pq.pub`. From `0.1.0-rc.12` on, a
  release refuses a list without a co-signature by this key that
  verifies. `0.1.0-rc.11` checks it and logs what it found, and releases
  before it ignore it.

### Check a release

From 0.1.0-rc.3, check a release against 6529's signed release list:
download `releases.json` and `releases.json.sig` from 6529.io/ai into a
folder, and the release's files into another, then run `release.py
verify-feed --feed FOLDER --files FILES`, or `6529-ai-cli update check
--feed FOLDER/releases.json` offline. The command line checks the list.
The Python command also checks the files you downloaded against that
list. Use OpenSSL 3.5 or later for Python's check of the co-signature.

For 0.1.0-rc.1 and 0.1.0-rc.2, [release-key-ed25519.pub](release-key-ed25519.pub)
is the Ed25519 key's public half,
`58fb7856a682e6352c4e03f65eb80fe9468f4c72c96b9a7709ff2be37d7c77c4` in
hex. Put `SHA256SUMS`, `SHA256SUMS.sig` and the files you downloaded in
one folder, then:

```bash
python3 -I deploy/release/release.py verify --dist FOLDER
```

It needs Python 3 and nothing else: it checks the Ed25519 signature
with its own code, then the SHA-256 of each listed file in the folder.
`release.py` keeps to Python 3.9's grammar, which macOS ships; it ran
on Python 3.12. A run on `0.1.0-rc.1`'s files, downloaded from the
releases bucket, printed, among its lines:

```text
SHA256SUMS: signed by the key in release-key-ed25519.pub
6529-ai-0.1.0-rc.1-macos-arm64.dmg: matches
6529-ai-0.1.0-rc.1-windows-x64-setup.exe: matches
6529-ai_0.1.0-rc.1_amd64.deb: matches
manifest.json: matches
```

A changed byte in `SHA256SUMS` gives "SHA256SUMS.sig is not a signature
of this SHA256SUMS by the key in ...: don't use these files", and in a
package "1 file(s) differ from the signed SHA256SUMS". Either exits 1.
OpenSSL 3 checks the signature too, and prints "Signature Verified
Successfully":

```bash
openssl pkeyutl -verify -pubin -inkey release-key-ed25519.pub -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig
```

`python3 -I deploy/release/release.py self-test` checks the Ed25519
code against RFC 8032's tests 1 and 2 and a signature the release key
made in KMS, each also with one bit changed.

### Limits

- **A signature says who published the files, never how they were
  built.** The builds are not reproducible. A release list that checks
  shows that someone who can sign with the release key listed these
  files.
- **The release key never leaves AWS KMS, and one AWS role can sign
  with it.** One user of 6529's AWS management account can take that
  role. The key's policy refuses signing to the account's
  administrators, and an organization policy denies them changes to
  the key's policy and the signer role.
- **The public key is as trustworthy as this repository.** Whoever can
  change `release-key.pub` and `ai_releases::RELEASE_KEYS` here can
  change the key you check against. No other place publishes it yet.
- **6529's Windows signature on `ipfs.exe` says that 6529 ships it.**
  Kubo 0.43.1's Windows build comes with no signature. 6529 checks it
  against its pin in `pins/binaries.tsv`, and doesn't build it.
- **The workflow can't look inside an Inno Setup installer** without
  running it. `sign-remote.sh` checks each program's signature before
  it builds the installer around them.
- **Gatekeeper's check of the macOS app names no publisher.** It accepts
  any notarized app with a valid Developer ID signature. An app that
  someone changed and signed again with their own Developer ID opens
  too. The signed release list ties the disk image to 6529's release, and
  the updater checks the app's Developer ID team against the app in
  place.
- **The list's sequence stops a rollback only for a reader that
  remembers.** A reader refuses a list whose sequence is lower than the
  highest it holds. A reader with no record of one accepts any list the
  release key signed, an older one too.

### What was tested

- The release key: `release.py sign` signed a test release's
  `SHA256SUMS` in KMS through the signer role, and
  `release.py verify` and OpenSSL 3.5.6 accepted it. One changed byte
  in a package or in `SHA256SUMS` was refused. The account's
  administrator role was refused when it asked KMS to sign.
- `sign-remote.sh check`, against the transfer bucket.
- `sign-remote.sh windows`, rehearsed on Windows Server 2025 with Inno
  Setup 6.7.1. The stages held small stand-in programs, the transfer
  used the real bucket, and a stand-in for `gh` ran the workflow's own
  Windows steps on this machine, with a throwaway certificate standing
  in for 6529's. Both runs completed, the installer was built around the
  signed uninstaller, and the Authenticode check refused the throwaway
  certificate, as it refuses any certificate Windows doesn't trust.
- The workflow's Windows checks refused a zip with a program its list
  didn't name, and a zip of the wrong kind. The workflow passes
  actionlint 1.7.12, and its shell steps pass ShellCheck 0.9.0.
- The workflow ran on GitHub on 16 November 2026. It signed a Windows
  installer, its programs and its uninstaller. It also signed and
  notarized the programs and app of the macOS `.pkg` that came before
  the disk image.
- The macOS job's steps for the disk image, on an EC2 Mac with macOS
  15.8.2, on a disk image from `package-macos.sh` that `release.py
  bundle` packed. An ad-hoc signature stood in for 6529's Developer ID,
  and notarize was false. Every other step passed, the encrypted result
  decrypted to the disk image its `SHA256SUMS` named, and the app from
  that disk image, with the hardened runtime, passed
  `test-macos-app.sh`.
- `release.py bundle` refused a file named as the disk image that
  wasn't one.
- `sign-remote.sh macos` on 16 November 2026, in Git Bash on Windows
  Server 2025, on the disk image built on the EC2 Mac. With
  `NOTARIZE=false` the run signed the programs, the app and the disk
  image, and `spctl` on the Mac rejected the disk image and the app as
  "Unnotarized Developer ID". The run that notarized took under 5
  minutes on GitHub, and the script wrote the `.signed.json` record
  that `release.py manifest` read.
- The signed disk image on the Mac, downloaded with Safari, so macOS
  marked it as downloaded. `spctl -a -t open --context
  context:primary-signature` and, for the app dragged to Applications,
  `spctl -a -t exec` both said "accepted, source=Notarized Developer
  ID", with the origin "Developer ID Application: 6529 Collection LLC".
  `codesign --verify --strict`, with `--deep` on the app, and `stapler
  validate` passed on both, and each of the six programs carries its identifier, the
  hardened runtime and a timestamp. A copy with one line added to its
  script was rejected: "a sealed resource is missing or invalid".
- `0.1.0-rc.1` on 16 November 2026: `sign-remote.sh windows` and
  `sign-remote.sh macos` signed its installer and its disk image, and
  `release.py sign` its release list. The signed installer installed
  silently on Windows Server 2025. `Get-AuthenticodeSignature` found a
  valid signature by "6529 Collection LLC" on the installer, and on the
  service, the command line, both `llama-server.exe`, `ipfs.exe` and
  the uninstaller as installed. The packages' tests, below, say how each ran.
- `0.1.0-rc.2` on 17 November 2026, the same way. Its installer, with
  6529's icon, went through the same two Windows runs. One run of the
  macOS job stopped when Apple's notary service didn't answer within its
  timeout, and the next run, 15 minutes later, signed and notarized it.
  Gatekeeper accepted the downloaded disk image and its app as
  "Notarized Developer ID".

## The release list

6529.io/ai lists the published releases, and 6529 AI updates itself, from
6529's signed release list: `releases.json` and `releases.json.sig`, the
6529 validator's format 1 in 6529 AI's domain (docs/updates.md is its
specification). The releases bucket, an S3 bucket that blocks public
access and whose name 6529 gives, holds:

| Key | Holds |
| --- | --- |
| `feed/releases.bundle.json` | The list and its signature, as one object: `{"version":1,"list":"<base64>","signature":"<base64>"}` |
| `releases/VERSION/FILE` | Each file the list names for that release |

The site reads them with its own AWS role, serves the list and its
signature at `https://6529.io/ai/releases.json` and `.sig` with the
header `X-Release-List-Pair`, and each release's files at
`/ai/download/VERSION/FILE`. Each release lists its packages,
`manifest.json`, `SHA256SUMS` and `NOTES.md`, its full notes. Its
`software_id` is keccak-256 of its `manifest.json`.

`release.py`'s commands for the list, each needing Python alone but
`sign-feed` with the release key and `publish`:

| Command | What it does |
| --- | --- |
| `feed --dist DIST --notes NOTES --channel test [--previous FEED]` | Checks the release in DIST against its `SHA256SUMS` and the notes check, and writes `FEED/releases.json.next` with it added to the list in `--previous`, at sequence max(now, previous + 1). Prints the new list's SHA-256 |
| `resign --feed FEED` | The same list, with a new sequence and date |
| `withdraw --feed FEED --version V [--unsafe REASON]` | A list that supersedes FEED's, without V or listing it unsafe; the list is never deleted |
| `sign-feed --feed FEED --expect-sha256 H` | Co-signs the list first (docs/updates.md, section 3.5). Then checks that the KMS key is the one in `release-key.pub`, has KMS sign the digest, converts the signature to a low `s`, checks it, and only then writes `releases.json` and `.sig` |
| `sign-feed ... --pq-secret-file PEM` | Co-signs a test list with a test ML-DSA-87 key in PEM. Required with `--secret-file`, and then only the test key from the seed `[0x65; 32]`. A `--test-key` list has no co-signature without it |
| `verify-feed --feed FEED [--files DIR]` | Checks both release signatures, the rules and the canonical bytes, then each file of the release found in DIR |
| `feed-bundle --feed FEED` | Writes `releases.bundle.json`, checked to decode back to the exact pair |
| `publish --feed FEED --bucket B --profile P` | Refuses the vote window (23:00 to 01:30 UTC), a sequence not above 6529.io's, and a real list without a valid co-signature; then one `put-object` with S3's SHA-256 check |
| `served --feed FEED` | Fetches both files from 6529.io with a fresh query string until both carry the bundle's pair header and its exact bytes, and the signature verifies |

Before any command reuses a release list, it checks both signatures.
This includes a dry run of `publish`. A missing or invalid co-signature
stops the command. Use a copy of the last list that passed both checks,
and check its sequence against the published one before signing.

`publish` compares the bundle with both files in its folder. It checks
the signed lists in the bucket and on the site, then uploads a copy of
the bytes it checked. Only `--first` allows an empty bucket, and then
both files on the site must return HTTP 404. The self-test uses a
stand-in for the bucket and the site.

Before signing or publishing, the tool refuses a list dated more than
five minutes ahead or more than 30 days ago. You can still check an
older pair with `verify-feed`. Checking a signature alone tells you
nothing about whether the list is current.

`--test-key` signs and checks with the test secret `[0x65; 32]`, and
`--secret-file FILE` with a test key's secret, for the end-to-end tests'
lists. From `0.1.0-rc.12` on, a test-feed build refuses a list without a
valid co-signature, so `sign-feed --secret-file` refuses to sign without
`--pq-secret-file` and the test ML-DSA-87 key (docs/TESTING.md, Automatic
updates). For these test lists alone, `verify-feed` checks only the form
of a co-signature. Only a test list can use `--import-ed25519 DIR`.
It reads the list in the format 0.1.0-rc.1's
and 0.1.0-rc.2's site read, checked with `release-key-ed25519.pub`, and adds its
releases; DIR also holds `manifests/VERSION/manifest.json` of each, for
its software ID.

`release.py self-test` runs a made-up release through `feed`, `sign-feed`,
`verify-feed`, `feed-bundle` and `withdraw` with the test key. It checks
each refusal: a changed byte, another key, notes over 1,000 characters or
empty, a reason of two lines, a version twice. A list `release.py` signed
is a test file of `crates/ai-releases`, which checks that the service
reads it, that its co-signature verifies, and that it writes the same
bytes. The self-test checks that `sign-feed --secret-file` refuses a list
without `--pq-secret-file`. With OpenSSL 3.5 or later, it also co-signs
with test ML-DSA-87 keys that OpenSSL makes. The member goes last, the
signature verifies over the list without it, a changed byte or another
key is refused, and `resign` leaves the member out. The key from the seed
`[0x65; 32]` has the test key's id, and an end-to-end test list is signed
when that key co-signs it and refused with another. Without OpenSSL 3.5,
those cases are skipped and say so.

## The Linux guest

No package carries the Linux guest that VM and hosting sessions boot on
a Mac, on Windows, and with Firecracker on x86_64 Linux. It is Linux and
Debian, under the GPL and other licenses, so 6529 publishes it on its
own, with its source beside it, and the packages stay under the Apache
License 2.0. [docs/guest-notices.md](../../docs/guest-notices.md) lists
what it holds.

| Where | What |
| --- | --- |
| [pins/guest.tsv](../../pins/guest.tsv) | Each archive's SHA-256, size and CID, and the CIDs of `source/` and of the folder. The service builds them in, and accepts only that guest |
| 6529's IPFS origin | The folder, pinned and in its files at `/6529-ai/guest/<folder CID>`. Kubo fetches the archive by CID, and the gateways in the default config's `[registry]` serve it over HTTPS at `/ipfs/<CID>` |
| The releases bucket, `guest/<folder CID>/` | A copy of the folder, from which the origin can add it again. The site serves nothing from there |

Every release whose pins name a folder fetches its guest from it, so a
folder stays pinned for good: the site's `/ai/download/VERSION/FILE`
serves only the newest release's files, and the guest never goes there.

### Publish a new guest

A new guest is needed when pins/guest.tsv's inputs change, or when
`crates/ai-guest`, `crates/ai-host` or the workspace version in
`Cargo.toml` change `ai6529-init`, which changes the image. A release's
cut sets a new version, so each release needs a new guest, built from
the commit that sets the version. It is published before the release
whose packages pin it is built.

1. **Build.** From the release commit on `main`, run
   `deploy/guest/build.sh` as root on x86_64 Linux and on aarch64 Linux.
   Each ends with one line for each file it made. "differs from
   pins/guest.tsv" for the kernel or the image means the source changed
   since the rows were recorded.
2. **Put the folder together.** On the x86_64 machine, with the aarch64
   build's OUT copied beside it:
   `COMMIT=<commit> KUBO=<Kubo 0.43.1> deploy/guest/source.sh X86_OUT ARM_OUT RELEASE`.
   It prints the folder's CIDs and sizes.
3. **Pin it in the repository.** Record the kernel's and image's rows,
   and the four rows the archives and the folder take, in
   pins/guest.tsv. Merge to `main`, then check the folder against them:
   `release.py guest-check --dir RELEASE`. It fails at a file that differs
   from `SHA256SUMS` or the pins, and prints each archive's CID.
4. **Add it to the origin.** Copy the folder as a tar, `tar -cf release.tar
   release`, to the origin, and run
   [deploy/guest/publish.sh](../guest/publish.sh) there as Kubo's user:
   `publish.sh release.tar guest.tsv`, with the commit's pins/guest.tsv.
   It pins the folder only when the origin's Kubo makes the CIDs the pins
   name, and stops with both CIDs otherwise.
5. **Keep a copy.** Upload each file of the folder to the releases bucket
   under `guest/<folder CID>/`, with its SHA-256, as a release's files go.
6. **Check what is served.** `release.py guest-served --gateway URL`, for
   each gateway the default config names, fetches both archives by CID
   and the folder's `SHA256SUMS`, and fails at a size or SHA-256 that
   differs.

## Release checklist

One release, in this order. Each step that can fail says what failure
looks like.

1. **Prerequisites.** The build machines of Build machines, and what
   Sign a release lists: `gh` with the right to start the signing
   repository's workflows, and the AWS profiles for the transfer bucket
   and the release key. Also a profile that writes to the releases
   bucket, and the bucket names, which this repository never holds. The release key must
   be in `release-key.pub` and in `ai_releases::RELEASE_KEYS`.
2. **Cut.** Set the version in `Cargo.toml`. Write the full notes in
   `NOTES.md` at the repository root. Give `--notes` a separate summary
   in plain text of at most 1,000 characters. `release.py feed` checks
   both files and refuses one that breaks the notes rules. Say
   plainly what automatic updates do and how to turn them off. Merge to
   `main` with every check of CONTRIBUTING.md passing. Then build the
   guest from that commit and pin it, steps 1 to 3 of Publish a new
   guest: the new version changes `ai6529-init`.
3. **Build.** On each machine, from a clean checkout of the commit, as
   Build a release says. When pins/guest.tsv names a guest that isn't
   published yet, publish it first, as Publish a new guest says: the
   packages download it from there. A test-feed build (`CARGO_FEATURES`)
   is for the end-to-end tests alone. `release.py manifest` refuses its
   packages without `--allow-test-feed`, and `release.py feed` lists them
   only on the channel `endtoend`, which `sign-feed` with 6529's key
   refuses.
4. **Sign.** The signing repository's macOS runners sign 6529's other
   products too: start no run while another product's signing waits,
   and ask 6529 when unsure. Then `sign-remote.sh windows` and `sign-remote.sh macos`, as
   Sign a release says.
5. **Check.** Copy every package, its `.build-info.json` files and
   `NOTES.md` into one folder, then `release.py manifest --dist DIST`.
   Install each package and run its install test (Testing a package),
   and the update tests of docs/TESTING.md.
6. **Publish**, once 6529 says go for this release:
   1. Upload each file of the release to `releases/VERSION/FILE` with its
      SHA-256 in base64, so S3 refuses bytes that differ, and read each
      back with `head-object --checksum-mode ENABLED`.
   2. Download the list and signature now served into `SERVED`. Run
      `release.py feed --dist DIST --notes NOTES --channel test
      --previous SERVED` with the options for this release. The tool
      keeps the previous minimum and refuses to lower it. It keeps the
      list of unsafe versions too. To give a later release a deadline,
      set `--deadline` in UTC (`YYYY-MM-DDTHH:MM:SSZ`) and
      `--deadline-reason` again. Each reason fits on one line of at
      most 300 characters. `--previous` drops both deadline fields even
      when the minimum stays the same.

      For `0.1.0-rc.14`, set `--severity normal` and omit `--reason`.
      Keep the minimum at `0.1.0-rc.12`. Stop if the served list has a
      different minimum or deadline. Keep the date when support for
      `0.1.0-rc.11` ended. Pass
      `--deadline 2026-12-27T04:06:33Z` and use these words for
      `--deadline-reason` on one line.

      > Update now. Support for 0.1.0-rc.11 ended on 27 December 2026 at 04:06:33 UTC because it can accept a release list with a single signature. It keeps running after that date. If automatic updates are off or unavailable, install the latest test release from https://6529.io/ai.

      The updater cannot restore `0.1.0-rc.11`. Test manual repair with
      an installer checked against both signatures before publishing.

      Before signing, compare the minimum and deadline in
      `DIST/feed/releases.json.next` with the served list. Verify the
      new deadline message. The entry for `0.1.0-rc.12` keeps its
      `urgent` severity and its original reason from the signed list.

      > It checks 6529's release list with a second signature built to resist future quantum computers. After it installs, the updater can't go back to an earlier release on its own.

      Signing and publishing require an urgent reason on `0.1.0-rc.12`
      or a deadline with a reason while that release is listed or sets
      the minimum. Use the SHA-256 that `feed` prints as `H`.
   3. `release.py sign-feed --feed DIST/feed --expect-sha256 H`.
   4. `release.py verify-feed --feed DIST/feed --files DIST`, and
      `6529-ai-cli update check --feed DIST/feed/releases.json` with the
      release's own command line. From `0.1.0-rc.12` on, it exits 0 only
      when the co-signature verifies with the key built into that release,
      and prints "post-quantum co-signature verified (key 0x...)". A list it
      refuses doesn't go out: the release would refuse it too.
   5. `release.py feed-bundle --feed DIST/feed`, then `release.py publish
      --feed DIST/feed --bucket BUCKET --profile PROFILE`.
   6. `release.py served --feed DIST/feed`, then check that 6529.io/ai
      names the release.
7. **Announce.** 6529 posts in the community's wave; the post says what
   changed, and for a release that updates itself, that it does.
8. **Watch.** Read what testers report for a day, and the result lines
   they post. A release that must not be run is withdrawn with `release.py
   withdraw --unsafe REASON`, signed and published as in step 6, with a
   fixed release marked `--severity urgent`.
9. **Records.** CHANGELOG.md names the commit and each package's
   SHA-256. "Where VERSION ran", under The packages' tests, and
   docs/TESTING.md say what each test showed.

Re-sign the list at least every 21 days with no new release, so no
updater sees a list more than 30 days old. `release.py resign --feed
FEED` writes the same list with a new sequence and date. Then follow
steps 6.3 to 6.6.

The bucket keeps every version of each object, and blocks public
access. The site reads `feed/*` and `releases/*` with its own role.

## Testing a package

`test-install.sh` on Linux and macOS, and `test-install.ps1` on Windows,
check an installed package. Each checks that the service runs, the page
answers and the command line reaches the service. It then serves a
registry model, sends it a chat request, and asks `6529-ai-cli open
--print` for a sign-in link.

On a Mac, `test-macos-app.sh` sets the app up and runs
`test-install.sh`. Then it checks a restart, a second open, a moved
app, a copy on a disk image, and `uninstall.sh`, as
[docs/TESTING.md](../../docs/TESTING.md) says.

## The packages' tests

The ten packages of `0.1.0-rc.11`, as those of each release candidate
before it, came from one commit and a clean tree, so `release.py
manifest` wrote `manifest.json` and `SHA256SUMS` with no
`--allow-dirty` or `--allow-mixed`. No package of `0.1.0-rc.3` to
`0.1.0-rc.11` is a test-feed build.
For `0.1.0-rc.11` and `0.1.0-rc.10` a `c8i.24xlarge` built both x86_64
targets, a `c8g.16xlarge` both arm64 targets, and an EC2 `mac2.metal`,
an M1 with macOS 15.8.3, the disk image. For `0.1.0-rc.9.1`, `0.1.0-rc.9` and
`0.1.0-rc.8` a `c8i.24xlarge` built both x86_64 targets, a
`c8g.16xlarge` both arm64 targets, and the `mac2.metal` of `0.1.0-rc.3`
the disk image. For
`0.1.0-rc.7` a `c8i.24xlarge` built the x86_64 targets and a
`c8g.8xlarge` the arm64 ones.
For `0.1.0-rc.6` a `c8i.24xlarge` built the x86_64 targets and a
`c8g.16xlarge` the arm64 ones, for `0.1.0-rc.5` a `c7i.24xlarge` the
x86_64 targets, and for `0.1.0-rc.4` a `c8i.24xlarge`. CHANGELOG.md
names the commit and each package's
SHA-256. The Linux packages were built on EC2 `c8g.8xlarge` instances
and, for x86_64, a `c8i.24xlarge` for `0.1.0-rc.1` and `0.1.0-rc.3`
and a `c7i.24xlarge` for `0.1.0-rc.2`. The macOS disk image was built
on a `mac2-m2.metal`, and for `0.1.0-rc.3` on a `mac2.metal` (an M1)
with macOS 15.8.3. The Windows installer was built on Windows Server
2025. Each machine had the tools under Build machines.

The records below name the commits each package came from.
`0.1.0-rc.11`'s, `c591e75`, adds the pins to `2c93dbe`, the head of
#42, and is a commit of #48, which GitHub keeps. #48's head, `76aecfa`,
merges main into it with the same tree, and main's squash merge of
#48, `c0b9def`, has that tree too.
`0.1.0-rc.10`'s, `6012f4f`, is the head of #35, which GitHub keeps;
main's squash merge of it, `12dcad3`, has the same tree.
`0.1.0-rc.9.1`'s, `ca91cbb`, is the head of #12; main's squash merge
of it, `5e987f4`, has the same tree. The release
candidates up to `0.1.0-rc.9` came from commits before this
repository's first public commit, so those commits are not in its
history. Each release's `build-info.json` and `manifest.json` name the
commit too, and the published files carry them.

### Where `0.1.0-rc.11` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request on each. Where the test timed it, on
Linux and Windows, it answered 10 to 21 seconds after the request to
serve it, its download included. On the
T4G it took 83 seconds with the `.deb` and 95 with the `.tar.gz`.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.11-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, the menu bar icon, a session in a Linux VM with this release's guest, a command and a fetch through the proxy in it, checkpoints, the updater's disk image check, and the page |
| `6529-ai-0.1.0-rc.11-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | A silent install with `/SESSIONS=1` and the restart, `test-install.ps1`, the programs' signatures, the tray icon, VM sessions from the gateway and through Kubo, tools in Chat, checkpoints, and the uninstall |
| `6529-ai_0.1.0-rc.11_amd64.deb` | EC2 `c8i.2xlarge` with Ubuntu 24.04, a second over `0.1.0-rc.10` on a `c8i.xlarge` with Ubuntu 24.04, and a third over `0.1.0-rc.10` with its network on | `test-install.sh`, `[chain]` off and on, a chain wallet, a channel the service refused, the page, and the network as computer A. On the second, and on the third, computer C of the network test, the update from `0.1.0-rc.10` |
| `6529-ai-0.1.0-rc.11-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` and runsc also on a `c8i.2xlarge` with nested virtualization | `test-install.sh` beside a validator and the network as computer B; `deploy/aws/sleep-test.sh` and `deploy/aws/oci-test.sh` |
| `6529-ai-cuda_0.1.0-rc.11_amd64.deb`, `6529-ai-0.1.0-rc.11-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4 and NVIDIA's driver | `test-install.sh` with each; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.11_arm64.deb`, `6529-ai-0.1.0-rc.11-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 for the `.deb`, and Ubuntu 22.04 for the `.tar.gz` | `test-install.sh` with each; with the `.deb`, a session in gVisor, its checkpoint and the checkpoint with pax headers; the `.tar.gz` beside a validator |
| `6529-ai-cuda_0.1.0-rc.11_arm64.deb`, `6529-ai-0.1.0-rc.11-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G and NVIDIA's driver | `test-install.sh` with each; 29 of 29 layers on the GPU |

On Windows, the installer carried 6529 Collection LLC's signature with a
timestamp, and so did every program the test looked at: `6529-ai.exe`,
`6529-ai-cli.exe`, the tray icon, `openvmm.exe`, `ipfs.exe`, both builds
of `llama-server.exe` and the uninstaller. The install with
`/SESSIONS=1` asked for its restart. `test-install.ps1` passed in 37
seconds. On the tray icon's menu, the test clicked Stop 6529 AI, Start
6529 AI and Open page with the mouse. VMs were refused until the guest
was accepted, then ran 7 seconds after Download and turn on. In a VM
from the gateway and in one through Kubo, a command ran and a fetch
went through the proxy, and the old guest folder was removed. Tools in
Chat passed their test. The uninstall removed the programs folder, the
tasks, the firewall rule and the processes, and kept the data folder.
`unins000.exe` reported exit code -1 to the test, as it did for
`0.1.0-rc.10`.

On the Mac, 6529's signing workflow had signed 43 programs in the app,
with the hardened runtime and a timestamp, then the app, and notarized
and stapled the app and the disk image. Gatekeeper accepted the disk
image and the app copied from it as "Notarized Developer ID", and both
carry a stapled ticket. `bin/6529-ai-vm` carried one entitlement,
`com.apple.security.virtualization`. `test-macos-app.sh` passed in 252
seconds, and the test checked the menu bar icon. VMs ran 4 seconds
after Download and turn on, with this release's guest. In a VM a
command ran, a fetch went through the proxy, and a checkpoint and the
checkpoint with pax headers restored. `6529-ai-cli update
check-disk-image` accepted this release's disk image with no developer
tools. The page ran in the Chromium of Playwright 1.60. The test left
out the speech part, which serves `chatterbox-turbo`, so Read aloud
wasn't checked.

**`[chain]` and payment channels**, on the amd64 `.deb`, against the
6529 chain. The checks ran with `[chain]` off, as installed, then on,
then off again. With it on, the service read rule version 12 and
finalized height 64460. The chain API's `/v1/ops` listed 80
operations, and none of them was `CHANNEL_OPEN` (0x1010),
`CHANNEL_CLAIM` (0x1012) or `CHANNEL_CLOSE_COOP` (0x1013). `GET
/ai/v1/chain` said the chain runs provider records and the model
registry, and no payment channels. `GET /ai/v1/chain/channels`
answered HTTP 200 with no channel. `POST /ai/v1/chain/wallet/create`
made a throwaway wallet with no $fake6529 in it. `POST
/ai/v1/chain/wallet/send` with `open`, for 0.01 $fake6529 to provider
2's account for 1 hour, got HTTP 409 `chain_refused`: "the chain's rule
version doesn't run payment channels yet". The wallet's view stayed as
before, and the service kept no channel. With the config put back byte
for byte at the end, the routes answered HTTP 503 `chain_off`. The
page, in Chromium 159, signed in and showed the network screens. Its
Payment channels card said "Paying a provider through a channel waits
for a rule version that runs them; the chain runs 12."

**Firecracker and container images.** The `6529-ai` and runsc of the
x86_64 CPU `.tar.gz` ran on a `c8i.2xlarge` with nested virtualization.
`deploy/aws/sleep-test.sh`, with Firecracker and this release's guest,
passed its 14 checks on its own and 14 through the sandbox helper.
`deploy/aws/oci-test.sh` passed its 26 checks on its own and 26 through
the helper.

**Checkpoints.** On the arm64 `.deb` a session's checkpoint in gVisor
restored, and so did the checkpoint with pax headers. On the Mac both
restored in a Linux VM. On Windows the checkpoint of a VM running
Linux 6.18.63 for x86_64 held 4,608 bytes, kept its SHA-256 by
`Get-FileHash`, and restored in a new VM. The checkpoint with pax
headers put its three files in a VM.

**The guest** these packages pin was built from `25e61bd`, the commit
that set the version, with Ubuntu 24.04: on a `c7i.8xlarge` for x86_64
in 253 seconds, and on a `c7g.8xlarge` for arm64 in 335. Its kernels
match the pins of `0.1.0-rc.10`'s; its images and archives differ by
`ai6529-init`. The folder holds 710,925,460 bytes, the x86_64 archive
75,259,351 and the arm64 one 74,607,961. The x86_64 half was built
twice from that commit, and both builds gave the same CIDs for the
folder, its source and both archives. `release.py guest-check` found
its 428 files as `SHA256SUMS` gives them. 6529's origin pinned the
folder, the releases bucket holds a copy of its 429 files, each
checked, and `release.py guest-served` fetched both archives from the
default gateway with their SHA-256s.

**The update from `0.1.0-rc.10`**, on a fresh Ubuntu 24.04 on a
`c8i.xlarge`, with the amd64 `.deb` of `0.1.0-rc.10` from 6529.io. Its
`[update] url` named a copy of the list signed for `0.1.0-rc.11`,
sequence 1796630855, at an address only that config named, with
`0.1.0-rc.11`'s files beside it. The release key in AWS KMS signed that
list at 08:07:35 UTC, and the ML-DSA-87 key co-signed it.
`0.1.0-rc.11`'s own `6529-ai-cli`, from the Windows build, printed
"post-quantum co-signature verified" for it. `0.1.0-rc.10`, which
checks no co-signature, took the list. Update now started at 08:11:56
UTC, and "Updated to 0.1.0-rc.11." came at 08:16:31, 275 seconds later.
After it:

- the config, `served.json`, `update.json` and the JSON files in
  `keys/` were as before, byte for byte, and one file was new:
  `keys/serving.key`, this computer's serving key;
- the app key made on `0.1.0-rc.10` chatted, and the page's sign-in
  from `0.1.0-rc.10` still signed in;
- the page showed the network screens, with the network off;
- the gVisor checkpoint made on `0.1.0-rc.10` restored with the same
  SHA-256, and its checkpoint with pax headers restored.

On the Mac, over the published disk image of `0.1.0-rc.10` with
Safari's quarantine mark, Update now started at 08:12:12 UTC and the
update finished 424 seconds later. The config, `served.json`,
`update.json` and the keys were as before, byte for byte, the app key
chatted, and the sign-in held. The page showed the network screens with
the network off. VMs ran with this release's guest, `0.1.0-rc.10`'s VM
checkpoint and the checkpoint with pax headers restored, and
`6529-ai-cli update check-disk-image` accepted the disk image offline
with no developer tools.

On a fresh Windows Server 2025 on a `t3.large`, over the published
installer of `0.1.0-rc.10`, Update now started at 08:12:40 UTC. Setup
ran from 08:13:43 to 08:14:37, and "Updated to 0.1.0-rc.11." came at
08:16:52, 252 seconds after the start. The files the test compares were
as before, byte for byte, and the app key chatted. The old sign-in held
and a new one worked, and the page showed the network screens with the
network off.

C, the network test's computer on `0.1.0-rc.10`, had its network on,
set through the page. Update now started at 08:56:56 UTC and the update
finished 180 seconds later. The config, `served.json`, `update.json`,
`network.json` and the checkpoint, pay, peer and serving keys were as
before, byte for byte. The network stayed on, using and serving as the
page had set it. The app key chatted, and the gVisor checkpoint and the
checkpoint with pax headers restored.

**The network** ran with the direct transport over TCP and QUIC on port
4529, between three AWS computers on one network. A, the amd64 `.deb`,
and B, the x86_64 `.tar.gz`, ran this release, and C the published
`.deb` of `0.1.0-rc.10`, which took the update afterwards. Each linked
its serving key to a throwaway account, and each was set up through the
page's routes. A's providers were B and C, B's were A and C, and C's
was A.

- B's requests to A, whole and streamed, and A's to B: each reply
  carried a typed receipt, signed by the provider's serving key. The
  requester kept it as held, with a charge of 0.
- A's requests to C and C's to A, whole and streamed: each reply carried
  a typed receipt too, held, with a charge of 0.
- A then set `price_in_per_m` to 10 and `price_out_per_m` to 100 in
  `[network]`, and restarted. B's request went to A, which refused it,
  as it came with no channel, and C served it, with C's receipt. C found
  no provider for `qwen3-0.6b` and answered HTTP 404 `model_not_found`:
  `0.1.0-rc.10` lists no priced offer.
- With A's prices taken out and its config back byte for byte, A served
  B's request again, with its receipt.

AWS reclaimed A, a spot instance, at 08:50:21 UTC, 48 seconds after the
network test ended, and the upload of its final log was lost. Its
earlier results were read from it at 08:12 UTC.

### Where `0.1.0-rc.10` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. A model from the registry
answered a chat request on each; on the L4, `qwen3-0.6b` answered 20
seconds after `registry serve`, its download included.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.10-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, the menu bar icon, a session in a Linux VM with this release's guest, checkpoints, MLX, speech, the page, `test-macos-sleep.sh`, and a sleep at a locked screen |
| `6529-ai-0.1.0-rc.10-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | A silent install with `/SESSIONS=1` and the restart, `test-install.ps1`, the tray icon, VM sessions from the gateway, tools in Chat, checkpoints, speech, Read aloud in Edge, and the uninstall |
| `6529-ai_0.1.0-rc.10_amd64.deb` | EC2 `c8i.2xlarge` with Ubuntu 24.04; a second on a `c8i.xlarge` with Ubuntu 24.04 | `test-install.sh`, checkpoints in gVisor, a session from a container image, speech, `[chain]`, `bench`, the page, and the network as computer A; on the second, the sign-in across a restart and the purge with a chat's folder left |
| `6529-ai-0.1.0-rc.10-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` and runsc also on a `c8i.2xlarge` with nested virtualization and Ubuntu 24.04 | `test-install.sh` beside a validator, `[chain]` off, the page, the network as computer B, the sign-in across a restart and the uninstall; `deploy/aws/sleep-test.sh` and `deploy/aws/oci-test.sh` |
| `6529-ai-cuda_0.1.0-rc.10_amd64.deb`, `6529-ai-0.1.0-rc.10-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | The `.deb` alone, with speech and `bench`, and the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.10_arm64.deb`, `6529-ai-0.1.0-rc.10-linux-arm64-cpu.tar.gz` | EC2 `c7g.2xlarge` with Ubuntu 24.04, and `c7g.xlarge` with Ubuntu 22.04 | The `.deb` alone, with checkpoints in gVisor and `bench` over 5 rounds; the `.tar.gz` beside a validator |
| `6529-ai-cuda_0.1.0-rc.10_arm64.deb`, `6529-ai-0.1.0-rc.10-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | The `.deb` alone and the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

On Windows, the uninstaller and every program the test looked at, the
tray icon, `openvmm.exe` and `ipfs.exe` among them, carried a valid
signature with a timestamp. The tray icon's menu showed its items, and
Stop 6529 AI and Start 6529 AI, clicked with the mouse, stopped and
started 6529 AI; Open page opened the page. The uninstall removed the
programs folder, the tasks and the firewall rule, and kept the data
folder.

On the Mac, Gatekeeper and `spctl` accepted the disk image and the app
copied from it as "Notarized Developer ID", and both carry a stapled
ticket. From this release, 6529's signing workflow signs the 36 Mach-O
files of MLX's engine, each named by its path. Before the release's own
run, the changed workflow signed, notarized and stapled a test build of
the app. `bin/6529-ai-vm` carried one entitlement,
`com.apple.security.virtualization`. The menu bar icon's menu read "6529
AI is running", "Serving ...", Open page, Stop 6529 AI and Quit menu,
and `6529-ai-cli stop` and `start`, which the menu runs, stopped and
started the service. VMs ran 4 seconds after Download and turn on, with
this release's guest. `6529-ai-cli update check-disk-image` accepted
this release's disk image with no developer tools and no network.
`test-macos-app.sh` passed in 327 seconds with one change. Its step for
a copy of the app on a disk image waited 30 seconds for the copy's
alert, and with this release's larger app the alert came about 2
minutes after the open. The script then waited until the alert was
closed by hand. The run that passed used a copy of the script that
waits up to 300 seconds, as the script in this repository does since
#36.

**Checkpoints.** The checks of `0.1.0-rc.9.1`'s test passed on both
`.deb`s in gVisor, and on the Mac and on Windows in a Linux VM: a
session's checkpoint restored, and so did the checkpoint with pax
headers.

**The guest** these packages pin was built from `b1fa13d`, the commit
that set the version, with Ubuntu 24.04: on a `c7i.8xlarge` for x86_64
in 295 seconds, and on a `c7g.8xlarge` for arm64 in 289. Its kernels
match the pins of `0.1.0-rc.9.1`'s; its images differ by
`ai6529-init`. The folder holds 710,926,901 bytes, the x86_64 archive
75,259,817 and the arm64 one 74,609,002. `release.py guest-check` found
its 428 files as `SHA256SUMS` gives them. 6529's origin pinned the
folder, the releases bucket holds a copy of its 429 files, each
checked, and `release.py guest-served` fetched both archives from the
default gateway with their SHA-256s.

**Firecracker and container images.** The `6529-ai` and runsc of the
x86_64 CPU `.tar.gz` ran on a `c8i.2xlarge` with nested virtualization
and Ubuntu 24.04. `deploy/aws/sleep-test.sh`, with Firecracker, its
jailer and this release's guest, passed its 14 checks on its own and 14
through the sandbox helper. `deploy/aws/oci-test.sh` passed its 26
checks on its own and 26 through the helper, with Alpine 3.21 and
Debian 12's slim image named by digest, in gVisor and in Firecracker.
On the amd64 `.deb`, a gVisor session started from a container image
named by its digest, through the sandbox helper.

**Speech.** `POST /v1/audio/speech` with `chatterbox-turbo` spoke two
texts as WAV: 14 words in 66 characters, and 66 words in 351. Whisper
then wrote the audio back as words:

| Computer | Audio | Made in | Loudness | Words written back |
| --- | --- | --- | --- | --- |
| The amd64 `.deb` on a `c8i.2xlarge` | 4.0 s, 22.3 s | 6.8 s, 28.9 s | -27.3, -27.9 dBFS | 14, 66 |
| The CUDA `.deb` on the L4 | 4.0 s, 20.1 s | 1.1 s, 3.4 s | -27.0, -26.8 dBFS | 14, 65 |
| The Mac, an M1 | 3.8 s, 21.9 s | 3.8 s, 17.8 s | -26.1, -27.8 dBFS | 14, 66 |
| Windows on a `c8i.xlarge`, 4 vCPUs | 4.4 s, 21.4 s | 15.4 s, 58.3 s | -26.6, -28.1 dBFS | 14, 65, on the amd64 `.deb` |

Whisper on the Mac ran with Homebrew's ffmpeg 9.1. On Windows, with no
`ffmpeg.exe` on the PATH, whisper-server didn't start, so the amd64
`.deb` wrote back the two WAVs made there. Without ffmpeg, on Windows
or on a Mac, whisper-server exits with status 0 as it starts, and the
service starts it again every minute, with "engine restarting: exited
(exit status: 0)" in the log. The guides say speech to text needs
ffmpeg.

**The page** ran in headless browsers that Playwright drove: Chromium
159 on the amd64 `.deb`, Chromium 148 on the Mac and Edge on Windows. It
signed in and showed the network screens with the network off, and Read
aloud played a reply. On Linux
the reply's audio came as HTTP 200, `audio/wav`, 120,988 bytes, and
played for 2.5 seconds. On the Mac, and in Edge on Windows, it played
for 2.2 seconds; there the test couldn't read the response's body.

**MLX.** The app's own Python, `engines/mlx/bin/python3`, ran
`serve.py` with `qwen3-4b-mlx-4bit`, which answered "Paris". With
`context = 65536` in its `[[serve]]` entry, the fit check held the model
back: "with its working memory it needs about 22.9 GB, and this Mac has
about 11.5 GB for models". No MLX engine started.

**A Mac session's sleep.** At the unlocked screen,
`test-macos-sleep.sh` passed every check. The session slept in 494 ms
and woke in about 10 seconds, and a second wake of the same sleep was
refused. It slept and woke again as generation 2, and a session with no
sleep policy was refused a sleep. After a reboot left the user at a
locked screen, with `autoLoginUserScreenLocked` set to 1, a session with
a sleep policy was refused a sleep with HTTP 400: "this Mac's screen is
locked, or this service's user isn't logged in at it ...". The session
ran on.

**The network** ran with the direct transport over TCP and QUIC on port
4529, between three AWS computers on one network. A, the amd64 `.deb`,
and B, the x86_64 `.tar.gz`, ran this release, and C the published
`.deb` of `0.1.0-rc.9.1`. Each linked its serving key to a throwaway
account through `POST /ai/v1/account/draft` and `/authorization`. A and
B turned the network on through the page's routes: `POST
/ai/v1/network/settings` for the direct transport and the offer, `POST
/ai/v1/network` to use and serve, and `POST /ai/v1/network/providers`.
C's config turned it on: `[network]` enabled, the direct transport, and
A and B as providers. A's providers were B and C, and B's was A.

- B's requests to A, whole and streamed, and A's to B: each reply
  carried `x6529.receipt`, with an Ed25519 signature of 64 bytes by the
  provider's serving key. The requester kept it as held, with a charge
  of 0.
- As a provider, A served 5 requests, signed 4 typed receipts, and got
  4 acks and 4 vouchers for 0.
- A's request to C was served with no receipt, and A kept it as served
  without one: "6529-ai/0.1.0-rc.9.1 speaks /6529/ai/1/infer only, and
  signs no typed receipt".
- C's request to A, an embedding with `all-minilm-l6-v2-q8_0`, 384
  numbers, was served.
- In the page on A and on B, in headless Chromium 159, a Chat reply
  from the other computer showed "Signed receipt kept; Receipt 0x...".
  The Network section's Receipts card listed them, "Kept here 2" and
  "Waiting for their hour's leaf 2", and on A also "Served with no
  signed receipt 1".

**The benchmark**, `6529-ai-cli bench` with `qwen3-0.6b`, at 1, 8 and
32 streams and with 6 turns:

- On the arm64 `.deb` on a `c7g.2xlarge`, over 5 rounds: 245 requests,
  none failed, and the journal held no HTTP 503 and no "did not answer".
  One stream wrote about 161 tokens a second, and 32 streams about 300
  in all.
- On the amd64 `.deb` on a `c8i.2xlarge`, over 2 rounds: 98 requests,
  none failed. One stream wrote 44 tokens a second.
- On the CUDA `.deb` on the L4, over 2 rounds: 98 requests, none
  failed. One stream wrote about 286 tokens a second, and 8 streams
  about 1,035 in all.

**`[chain]`**, on the amd64 `.deb`. As installed, with no `[chain]`
section, `/ai/v1/chain`, `/ai/v1/chain/providers` and
`/ai/v1/chain/models` answered HTTP 503 `chain_off`. A watch of the
service's connections saw no connection to the chain API's addresses
and no DNS query for its host. It used `ss`, an nftables log of the new
outbound flows of the service's cgroup, and `tcpdump` on DNS. With
`[chain] enabled = true` and `api` naming the 6529 chain's public
gateway, the service read the chain in 3 seconds. It found rule version
11, finalized height 61856, `currencyIsFake6529` true, and one
provider: provider 1, which the live test of 5 December registered,
active, with an onion contact. The model list said `runs` false, since
that rule version has no model list. With the config put back byte for
byte, the routes answered `chain_off` again.

**The update from `0.1.0-rc.9.1`**, on a fresh Ubuntu 24.04 with the
amd64 `.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.9.1` from 6529.io, the Mac's disk image with Safari's
quarantine mark, made an app key and signed the page in. Its `[update]
url` named a copy of the list signed for `0.1.0-rc.10`, sequence
1796551838, at an address only that config named, with
`0.1.0-rc.10`'s files beside it. Update now installed `0.1.0-rc.10` in
176 seconds on Linux, 267 on the Mac and 266 on Windows. On each:

- the config, `served.json`, `update.json` and the keys were as before,
  byte for byte, the app key made on `0.1.0-rc.9.1` chatted, and the
  page's sign-in from `0.1.0-rc.9.1` still signed in. On Windows a new
  sign-in worked too;
- the page showed the network screens, with the network off. On Linux
  `GET /ai/v1/session` said `network` false before the update and true
  after, and the config's `[network]` still said `enabled = false`;
- on Linux the gVisor checkpoint made on `0.1.0-rc.9.1` restored with
  the same SHA-256, and its checkpoint with pax headers restored. On the
  Mac both restored in a VM with this release's guest, and
  `6529-ai-cli update check-disk-image` accepted the disk image with no
  developer tools and no network.

C, the network test's computer on `0.1.0-rc.9.1`, whose `[network]`
section was changed for that test, took the same update in 142
seconds. The network stayed out of its page: `GET /ai/v1/session` said
`network` false, and the page had no Network section and no network
card. The update added one file, `keys/pay.key`, the receipts' pay key,
and its checkpoints restored. `dpkg --compare-versions` put
`0.1.0~rc.10` after `0.1.0~rc.9.1` and before `0.1.0`. The updates from
releases before `0.1.0-rc.9.1` weren't run.

### Where `0.1.0-rc.9.1` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request 10 to 21 seconds after `registry
serve`, its download included; on the T4G it took 93 and 95 seconds.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.9.1-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM with this release's guest, its checkpoint and restore, the checkpoint with pax headers restored in a VM, and the updater's disk image check |
| `6529-ai-0.1.0-rc.9.1-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | A silent install with `/SESSIONS=1`, `test-install.ps1`, the tray icon, VM sessions with this release's guest from the gateway and through Kubo, tools in Chat, a checkpoint, and the checkpoint with pax headers |
| `6529-ai_0.1.0-rc.9.1_amd64.deb` | EC2 `c8i.2xlarge` with Ubuntu 24.04 | `test-install.sh`, a session in gVisor through the sandbox helper with its checkpoint and restore, the checkpoint with pax headers, and the purge with a chat's folder left |
| `6529-ai-0.1.0-rc.9.1-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` also on a `c8i.2xlarge` with nested virtualization and Ubuntu 24.04 | `test-install.sh`, beside a validator; `deploy/aws/sleep-test.sh` with Firecracker, its jailer and this release's guest |
| `6529-ai-cuda_0.1.0-rc.9.1_amd64.deb`, `6529-ai-0.1.0-rc.9.1-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.9.1_arm64.deb`, `6529-ai-0.1.0-rc.9.1-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 and 22.04 | `test-install.sh`, the `.tar.gz` beside a validator, and with the `.deb` a session in gVisor with its checkpoint and restore, and the checkpoint with pax headers |
| `6529-ai-cuda_0.1.0-rc.9.1_arm64.deb`, `6529-ai-0.1.0-rc.9.1-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

Every package's test kept a page's sign-in across a restart and
uninstalled. The installer, its uninstaller and every program the test
looked at, the tray icon and `openvmm.exe` among them, carried a valid
signature by "6529 Collection LLC" with a timestamp. Setup with
`/SESSIONS=1` ended with 3010 after 70 seconds, and after the restart
VMs ran 7 seconds after Download and turn on. On the Mac, Gatekeeper
accepted the disk image and the app copied from it as "Notarized
Developer ID", and both carry a stapled ticket. Of the seven programs
only `bin/6529-ai-vm` had an entitlement,
`com.apple.security.virtualization`. VMs ran 3 seconds after Download
and turn on.

**Checkpoints.** A session made a checkpoint on both `.deb`s in gVisor,
and on the Mac and on Windows in a Linux VM. Its SHA-256, from
`sha256sum`, `shasum -a 256` or `Get-FileHash`, was the one the service
gave, and a new session restored it. On both `.deb`s a checkpoint of the
restored workspace had the first one's SHA-256. A checkpoint with pax
headers, one before a GNU long name, made by hand and put in the
service's checkpoint folder, started a session from its SHA-256. The
workspace held the tar's three files, each with its SHA-256, and no
other; ext4's own `lost+found` is left out of the count. The first run
on the amd64 `.deb` counted `lost+found` as a fourth file and failed
that check; every later run counted without it.

**The guest** these packages pin was built from `19e0b1d`, the commit
that set the version, on x86_64 and arm64. Its kernels match the pins of
`0.1.0-rc.9`'s; its images differ by `ai6529-init`. 6529's origin
pinned the folder, the releases bucket holds a copy of its 429 files,
each checked, and the default gateway served both archives with their
SHA-256s. On the Mac and on Windows the page refused VMs before the
guest was accepted, then downloaded it from 6529's gateway.

**Firecracker.** The `6529-ai` of the x86_64 CPU `.tar.gz` ran
`deploy/aws/sleep-test.sh` on a `c8i.2xlarge` with nested
virtualization, Firecracker 1.18.0 and its jailer, and this release's
guest. It passed its 15 checks on its own and 15 through the sandbox
helper.

**The update from `0.1.0-rc.9`**, on a fresh Ubuntu 24.04 with the amd64
`.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.9` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed the page in. Its config's `[registry] index` was set
to `0.1.0-rc.7`'s, as an install first made from `0.1.0-rc.7` has it,
and `0.1.0-rc.9` read that index: 297 entries, with
`foundation-sec-8b-reasoning-safetensors` on PyTorch. On Linux and the
Mac it also made a checkpoint, and refused the checkpoint with pax
headers: "members found describing a future member but no future member
found". Its `[update] url` named a copy of the list signed for
`0.1.0-rc.9.1`, sequence 1796434912, at an address only that config
named, with `0.1.0-rc.9.1`'s files beside it. Each offered
`0.1.0-rc.9.1`, and Update now downloaded it and the updater installed
it. The result, `Updated to 0.1.0-rc.9.1.`, came 211 seconds after
Update now on Linux, 182 on the Mac and 305 on Windows. On each:

- the config, `served.json`, `update.json` and the keys were as before,
  byte for byte, the app key made on `0.1.0-rc.9` chatted, and the
  page's sign-in from `0.1.0-rc.9` still signed in;
- the config still named `0.1.0-rc.7`'s index, and the service read its
  own release's, with `foundation-sec-8b-reasoning-safetensors` on vLLM;
- on Linux and the Mac, the checkpoint made on `0.1.0-rc.9` restored,
  on the Mac in a VM with this release's guest. On Linux a checkpoint of
  it had the same SHA-256. The checkpoint with pax headers restored as
  exactly its three files.

`dpkg --compare-versions` on Ubuntu 24.04 put `0.1.0~rc.9.1` after
`0.1.0~rc.9` and before `0.1.0~rc.10`. The Mac has Xcode's command line
tools, and `6529-ai-cli update check-disk-image` of this release accepted
its disk image with them out of reach and the network denied. The
updates from `0.1.0-rc.3` to `0.1.0-rc.8` weren't run.

### Where `0.1.0-rc.9` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request 10 to 21 seconds after `registry
serve`, its download included; on the T4G it took 94 seconds.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.9-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM with this release's guest and its checkpoint, tools in Chat through the API, MCP through both official SDKs, and this release's fixes |
| `6529-ai-0.1.0-rc.9-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | Installed silently with `/SESSIONS=1`, then `test-install.ps1`, the tray icon, a session in a Linux VM with this release's guest, tools in Chat through the API, MCP through both official SDKs, this release's fixes and the install folder check |
| `6529-ai_0.1.0-rc.9_amd64.deb` | EC2 `c8i.2xlarge` with Ubuntu 24.04 | `test-install.sh`, a session in gVisor through the sandbox helper that slept and woke, tools in Chat, MCP through both official SDKs, `GET /metrics`, `bench`, PyTorch models in gVisor, this release's fixes, and the purge with a chat's folder left |
| `6529-ai-0.1.0-rc.9-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` also on a `c8i.2xlarge` with nested virtualization and Ubuntu 24.04 | `test-install.sh` and `bench`, beside a validator; `deploy/aws/sleep-test.sh` with Firecracker, its jailer and this release's guest |
| `6529-ai-cuda_0.1.0-rc.9_amd64.deb`, `6529-ai-0.1.0-rc.9-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.9_arm64.deb`, `6529-ai-0.1.0-rc.9-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 and 22.04 | `test-install.sh`, the `.tar.gz` beside a validator, and with the `.deb` a session that slept and woke in gVisor, `bench`, and this release's sign-in, session IDs and helper restart |
| `6529-ai-cuda_0.1.0-rc.9_arm64.deb`, `6529-ai-0.1.0-rc.9-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

The installer, its uninstaller and every program the test looked at,
the tray icon and `openvmm.exe` among them, carried a valid signature by
"6529 Collection LLC" with a timestamp. Setup with `/SESSIONS=1` and
`/RESTARTEXITCODE=3010` ended with 3010 after 95 seconds, and its log
said "Need to restart Windows? Yes". After the restart VMs ran 8
seconds after Download and turn on.
On the Mac, Gatekeeper accepted the disk image and the app copied
from it as "Notarized Developer ID", and both carry a stapled ticket.
Of the seven programs only `bin/6529-ai-vm` had an entitlement,
`com.apple.security.virtualization`. VMs ran 3 seconds after Download
and turn on.

**This release's fixes**, on the amd64 `.deb`, and on the Mac and
Windows where they apply:

- The page signed in with a session in `Authorization: Session`. `GET
  /login` set no cookie, and the session in the old cookie alone got
  HTTP 401, on Linux, the Mac and Windows. In headless Chromium the page
  kept its session in the browser's storage, `document.cookie` was
  empty, and another loopback port received no cookie. On every Linux
  package the sign-in outlasted a restart.
- A checkpoint held the workspace's files and nothing from outside it:
  6 entries, on the `.deb` in gVisor and on the Mac in a Linux VM. It
  kept links as links, and a name that isn't UTF-8 in its bytes. Another app key's restore by its SHA-256 got HTTP 400.
- A session ID that differed from a running one's only in case got HTTP
  400 on Linux, the Mac and Windows, and started once the first had
  stopped.
- A second run of a session ID read none of the first run's internet
  records.
- Two downloads through a client's proxy credentials ended 3.6 and 6.1
  seconds after the credentials were deleted, which were then refused
  with HTTP 407.
- The folder tool wrote a file beside a link it hadn't made, on Linux,
  the Mac and Windows, and the link and its target were untouched.
- Setup refused a folder that a standard user owned, with exit code 7,
  and ran none of that folder's scripts. In a folder in Program Files
  its Stop task stopped the service and ran no script.
- After a restart of the sandbox helper alone, the service dropped the
  session the helper ended within 10 seconds, and a new one started, on
  x86_64 and 64-bit ARM.
- `apt purge` with a chat's folder left in `/var/lib/6529-ai-folders`
  finished and kept the folder.
- On the Mac, `6529-ai-cli update check-disk-image` accepted this
  release's signed disk image with `DEVELOPER_DIR` naming no folder and
  the network denied.

**One cut.** These packages come from `34e98ce`, the head of the pull
request that set the version and pinned the guest. Main's merge of it,
`37e12a4`, has the same tree. Before the cut, the same tests ran on
packages built from `9e046ee`, main's head with this release's fixes,
and on an installer from `1833909`. They found no fault in the code.
One Firecracker scenario failed because `deploy/aws/sleep-test.sh`
started the new sandbox helper while the old one was still stopping;
the cut's script waits for it.

**The guest** these packages pin was built from `f92b251`, the commit
that set the version, on x86_64 and arm64. Its kernels match the pins
of `0.1.0-rc.8`'s; its images differ by `ai6529-init`. 6529's origin
pinned the folder, the releases bucket holds a copy of its 429 files,
each checked, and the default gateway served both archives with their
SHA-256s. On the Mac and on Windows the page refused VMs before the
guest was accepted, then downloaded it from 6529's gateway.

**Firecracker.** The `6529-ai` of the x86_64 CPU `.tar.gz` ran
`deploy/aws/sleep-test.sh` on a `c8i.2xlarge` with nested
virtualization, Firecracker 1.18.0 and its jailer, and the guest built
from `f92b251`. It ran the 15 checks four ways: on its own, through the
sandbox helper, and both again with a session that the published
`0.1.0-rc.8` put to sleep, which woke here. 59 of the 60 passed. The
one that failed looked for a Firecracker process the moment the service
exited, and the last one exited 13 to 15 ms later. With the check
waiting for them, three runs on a fresh `c8i.2xlarge` passed 15 of 15.
Before the cut, a first wake on a fresh computer took up to 2.6 s and
crossed the clock check's limit of 2 s once. `0.1.0-rc.8` did the same
there, and warm both woke in 262 to 344 ms.

**GPUs**, on a `g6.xlarge` with an NVIDIA L4 and NVIDIA's driver
580.178.04, with the CUDA `.deb` built from `9e046ee`.
`deploy/aws/gpu-test.sh` passed every check with and without the
sandbox helper. A session held the L4 and ran CUDA's `vectorAdd`.
llama-server served `qwen3-0.6b` with a context of 16,384 tokens in
2,660 MiB, where `0.1.0-rc.8` took 5,372 MiB. With
`foundation-sec-8b-reasoning-safetensors` on vLLM at its default share
of 0.90, `qwen3-0.6b` with a context of 4,096 tokens started beside it,
and both answered with 20,732 of 23,034 MiB in use. With both at their
defaults the fit check counted 24.7 GB against the L4's 24.2 GB and
held one back with a message. `vllm-install.sh` took 170 seconds and
made 9.4 GB.

**The network**, before the cut: two amd64 `.deb`s built from
`9e046ee` in one AWS subnet, a `c8i.4xlarge` provider serving
`qwen3-0.6b` and `sdxl-base-1.0` and a `c8i.xlarge` requester,
connected direct. A chat, a streamed chat of 69 chunks, a completion
and an image went to the provider, each with one receipt that checked.
A requester that read 20 chunks, stopped reading for 20 seconds and
closed freed the provider's engine 0.16 seconds later, and the next chat
was served. The nightly test over Tor passed on `9e046ee`.

**MCP.** Claude Code, through an SSM port forward to an amd64 `.deb`
built from `9e046ee`, called `read_page`, `list_files` and `read_file`
on 6529 AI's server and answered from them. The same address answered
a request with no key with HTTP 401. `deploy/mcp/e2e.mjs` passed 25 of 25
with this release's `.deb`, disk image and installer.

**The update from `0.1.0-rc.8`**, on a fresh Ubuntu 24.04 with the
amd64 `.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.8` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list signed for `0.1.0-rc.9`, sequence 1796405893, at an address only
that config named, with `0.1.0-rc.9`'s files beside it. Each offered
`0.1.0-rc.9`, and Update now downloaded it and the updater installed it.
The result, `Updated to 0.1.0-rc.9.`, came 270 seconds after Update now
on Linux, 627 on the Mac and 444 on Windows. On each, the config,
`served.json` and `update.json` were as before, byte for byte, and the
app key made on `0.1.0-rc.8` chatted with `qwen3-0.6b` on
`0.1.0-rc.9`. The browser's sign-in from `0.1.0-rc.8` no longer signed
in, as the release's notes say, and a new sign-in worked. The Mac has
Xcode's command line tools. The updates from `0.1.0-rc.3` to
`0.1.0-rc.7` weren't run.

### Where `0.1.0-rc.8` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request 10 to 21 seconds after `registry
serve`, its download included; on the T4G it took 93 and 94 seconds.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.8-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM with this release's guest, tools in Chat through the API, and MCP through both official SDKs |
| `6529-ai-0.1.0-rc.8-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | Installed silently with `/SESSIONS=1`, then `test-install.ps1`, the tray icon, a session in a Linux VM with this release's guest, tools in Chat through the API, and MCP through both official SDKs |
| `6529-ai_0.1.0-rc.8_amd64.deb` | EC2 `c8i.2xlarge` with Ubuntu 24.04 | `test-install.sh`, a session in gVisor through the sandbox helper that slept and woke, tools in Chat, MCP through both official SDKs, `GET /metrics` and `bench` |
| `6529-ai-0.1.0-rc.8-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` also on a `c8i.2xlarge` with nested virtualization and Ubuntu 24.04 | `test-install.sh` and `bench`, beside a validator; `deploy/aws/sleep-test.sh` with Firecracker, its jailer and this release's guest |
| `6529-ai-cuda_0.1.0-rc.8_amd64.deb`, `6529-ai-0.1.0-rc.8-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.8_arm64.deb`, `6529-ai-0.1.0-rc.8-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 and 22.04 | `test-install.sh`, the `.tar.gz` beside a validator, and with the `.deb` a session that slept and woke in gVisor |
| `6529-ai-cuda_0.1.0-rc.8_arm64.deb`, `6529-ai-0.1.0-rc.8-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

With `6529-ai_0.1.0-rc.8_amd64.deb`, the `c8i.2xlarge` also ran
registry entries asking for refused flags, PyTorch models in gVisor, and
the purge with a chat's folder left.

The installer, its uninstaller and every program the test looked at,
the tray icon and `openvmm.exe` among them, carried a valid signature by
"6529 Collection LLC" with a timestamp. Setup with `/SESSIONS=1` and
`/RESTARTEXITCODE=3010` ended with 3010 after 75 seconds, and its log
said "Need to restart Windows? Yes". After the restart VMs ran 10
seconds after Download and turn on.
On the Mac, Gatekeeper accepted the disk image and the app copied
from it as "Notarized Developer ID", and `stapler validate` passed on
both. Of the seven programs only `bin/6529-ai-vm` had an entitlement,
`com.apple.security.virtualization`.

**One cut.** These packages come from `9cb9ea0`, the head of the pull
request that pinned the guest. Main's merge of it, `16e2917`, has the
same tree. Before the cut, the same tests ran on packages built from
`c10537e` and from `f0de90a`, main's head with the MCP fixes and the
template adoption fix. They found three faults in `0.1.0-rc.7`'s code,
which this release ships with and its notes give a way around:
- `apt purge` stops with exit status 128 from the `.deb`'s post-removal
  script while `/var/lib/6529-ai-folders` holds a chat's folder. The
  script prints a line where debconf reads its commands. With this
  release's `.deb`, a purge with a folder left failed so, and with the
  folder deleted the same purge finished and left nothing behind.
- On Linux llama-server takes the model's own context, and on a GPU more
  memory than the fit check counts. On an L4 `qwen3-0.6b` held 5,372 MiB,
  and `foundation-sec-8b-reasoning-safetensors` on vLLM beside it found
  0.18 GiB for its KV cache and didn't start.
- A restart of the sandbox helper alone ends the sessions that aren't
  asleep, while the service lists them as running; a GPU one of them held
  stays held, and new sessions get "every GPU this offer gives sessions
  is another session's". A restart of the service cleared it.

**The guest** these packages pin was built from `98b9418`, the commit
that set the version, on x86_64 and arm64. Its kernels match the pins
of `0.1.0-rc.7`'s; its images differ by `ai6529-init`. `release.py
guest-check` passed 428 files against the pins. 6529's origin pinned the
folder, the releases bucket holds a copy, and `release.py guest-served`
fetched both archives through the default gateway with their SHA-256s.
On the Mac the page refused VMs before the guest was accepted, then
downloaded it from 6529's gateway, and VMs ran 3 seconds later.

**Firecracker.** The `6529-ai` of the x86_64 CPU `.tar.gz` ran
`deploy/aws/sleep-test.sh` on a `c8i.2xlarge` with nested
virtualization, Firecracker 1.18.0 and its jailer, and the guest built
from `98b9418`. It passed all 15 checks four ways: on its own, through
the sandbox helper, and both again with a session that the published
`0.1.0-rc.7` put to sleep, which woke here. Every VM of this release ran
under the jailer, as users from 6,529,000 up. Sessions `b` and `c`
started from the template in 183 to 215 ms where `a` booted in 2.3 to
2.6 s; after `0.1.0-rc.7`'s `a` they booted, since `b` started the first
build. On a `c7i.metal-24xl`, packages from `f0de90a` passed the same
15 checks four ways and `firecracker_snapshots.rs`'s ignored tests. A
boot took a median of 594 ms from the request to a shell. A start from
the template took a median of 75 ms, or 90 ms under the jailer, and one
from the warm pool 123 ms, or 71 ms with no network device.

**GPUs**, on a `g6.xlarge` with an NVIDIA L4 and NVIDIA's driver
580.178.04, whose installer's SHA-256 matched the one gVisor 20261109.0
lists, with the CUDA `.deb` built from `c10537e`. `deploy/aws/gpu-test.sh`
passed every check with and without the sandbox helper. Through the
package's own units, started with `systemctl enable --now
6529-ai-sandbox` and `[offers.vm.gpu] local = true`, a session held the
L4 and ran CUDA's `vectorAdd`. With `foundation-sec-8b-reasoning-safetensors`
served on vLLM, a GPU session was refused: "needs about 21.7 GB of the
GPUs' 24.2 GB with working memory". With a session holding the GPU,
`registry serve qwen3-0.6b` was refused: "this computer gives models
about 0.0 GB, beside the 24.2 GB of GPU memory sessions hold"; once the
session ended it served. systemd restarted the helper twice. `vllm-install.sh`
took 162 to 171 seconds and made 9.4 GB. Through the service's
`/v1/chat/completions`, vLLM answered 1 stream at 16.8 tokens a second,
its first token in 0.18 s, and 8 at 15.2 tokens a second each.

**MCP.** Claude Code, through an SSM port forward to an x86_64 `.deb`
built from `f0de90a`, called `list_files`, `read_file` and `read_page`
on 6529 AI's server and answered from them. The same address answered a
request with no key with HTTP 401. `deploy/mcp/e2e.mjs` passed 25 of 25
with this release's `.deb`, disk image and installer.

**The update from `0.1.0-rc.7`**, on a fresh Ubuntu 24.04 with the
amd64 `.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.7` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list signed for `0.1.0-rc.8`, sequence 1796032253, at an address only
that config named, with `0.1.0-rc.8`'s files beside it. Each offered
`0.1.0-rc.8`, and Update now downloaded it and the updater installed it.
The result, `Updated to 0.1.0-rc.8.`, came 233 seconds after Update now
on Linux, 387 on the Mac and 281 on Windows. On each, the config,
`served.json`, `update.json` and the sign-ins were as before, byte for
byte. The app key made on `0.1.0-rc.7` chatted with `qwen3-0.6b` on
`0.1.0-rc.8`, and the browser stayed signed in. On the Mac the app in
Applications then passed `codesign --verify --deep --strict`, and
Gatekeeper accepted it as "Notarized Developer ID".

**The Mac update without developer tools**, on 1 December on the same
Mac. A tester's `0.1.0-rc.5` refused `0.1.0-rc.8` with "its disk image
carries no stapled notarization". The disk image is stapled: `stapler
validate`, `codesign` and `spctl` accept it, and the app in it. The
updaters of `0.1.0-rc.5` to `0.1.0-rc.8` run `xcrun stapler validate`,
which comes only with Xcode's command line tools and asks Apple's
CloudKit. The test Mac has the tools, so the update tests above passed.
With `DEVELOPER_DIR` naming no folder, `0.1.0-rc.5` and `0.1.0-rc.7`
from their published disk images refused `0.1.0-rc.8` with the tester's
line. With the tools back, Update now answered "0.1.0-rc.8 didn't
install here, so 6529 AI doesn't try it again by itself". With the
tools, Update now from the published `0.1.0-rc.5`, `0.1.0-rc.6` and
`0.1.0-rc.7` installed `0.1.0-rc.8` in 264, 325 and 202 seconds and
kept the config, `served.json`, `update.json` and the sign-ins byte for
byte. `0.1.0-rc.8` dragged over `0.1.0-rc.5` ran at once, and the app
key and the browser's sign-in made on `0.1.0-rc.5` still worked.
CHANGELOG.md has the fix, which the next release carries. The updates
from `0.1.0-rc.3` and `0.1.0-rc.4` weren't run.

### Where `0.1.0-rc.7` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request 10 to 21 seconds after `registry
serve`, its download included; on the T4G it took 83 and 92 seconds.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.7-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM, tools in Chat through the API, and the fit check |
| `6529-ai-0.1.0-rc.7-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | Installed silently with `/SESSIONS=1`, then `test-install.ps1`, the tray icon, a session in a Linux VM, and tools in Chat through the API |
| `6529-ai_0.1.0-rc.7_amd64.deb` | EC2 `c8i.xlarge` with Ubuntu 24.04 | `test-install.sh`, a session in gVisor through the sandbox helper, a session that slept and woke there, and tools in Chat through the API |
| `6529-ai-0.1.0-rc.7-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04; its `6529-ai` also on a `c8i.2xlarge` with nested virtualization and Ubuntu 24.04 | `test-install.sh`, beside a validator; `deploy/aws/sleep-test.sh` with Firecracker |
| `6529-ai-cuda_0.1.0-rc.7_amd64.deb`, `6529-ai-0.1.0-rc.7-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.7_arm64.deb`, `6529-ai-0.1.0-rc.7-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 and 22.04 | `test-install.sh`, the `.tar.gz` beside a validator, and with the `.deb` a session that slept and woke in gVisor |
| `6529-ai-cuda_0.1.0-rc.7_arm64.deb`, `6529-ai-0.1.0-rc.7-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

The installer, its uninstaller and every program the test looked at,
the tray icon and `openvmm.exe` among them, carried a valid signature by
"6529 Collection LLC" with a timestamp. Setup with `/SESSIONS=1` and
`/RESTARTEXITCODE=3010` ended with 3010 after 55 seconds, and its log
said "Need to restart Windows? Yes". On the Mac, Gatekeeper accepted the
disk image and the app copied from it as "Notarized Developer ID", and
`stapler validate` passed on both. Of the seven programs only
`bin/6529-ai-vm` had an entitlement, `com.apple.security.virtualization`.

**Three cuts.** These packages are the third cut of `0.1.0-rc.7`, from
`383e2d3`. The two before, from `539918d` and `4fdcb76`, were built,
signed and tested and never published, since the release test found a
bug in each:
- With `539918d`'s signed installer, tools in Chat's first run of code
  in a session failed. OpenVMM's process stopped 1.6 seconds into the
  VM's boot, after the guest's console said "MP-BIOS bug: 8254 timer not
  connected to IO-APIC", and its log said "thread 'basic_device_thread'
  panicked at vm\whp\src\lib.rs:655:40" with
  `TryFromIntError(PosOverflow)`. The service answered HTTP 502, and the
  next run booted. `4fdcb76` puts `no_timer_check` on OpenVMM's kernel
  command line. On a fresh Windows Server 2025 on a `c8i.xlarge` with
  nested virtualization, `539918d`'s installer booted 20 sessions' VMs in
  a row: none panicked, and 2 of the consoles showed the MP-BIOS line.
  The build of the fix, installed over it, booted 20 more, with
  `no_timer_check` on each command line, no MP-BIOS line and no panic.
- With `4fdcb76`'s amd64 `.deb`, after a gVisor session slept, `systemctl
  restart 6529-ai-sandbox 6529-ai` left the VM offer failed:
  "sandbox.sock is missing". systemd started the service 1 ms before the
  helper listened. On a fresh Ubuntu 24.04, 16 such restarts in a row
  failed 5 times, and 8 with a drop-in that waited for the socket all
  ran. `383e2d3` makes the helper's unit wait for its socket. With its
  amd64 `.deb`, 20 restarts in a row, 10 of them with a session asleep,
  all left VMs running.

`4fdcb76`'s signed installer passed the whole Windows test, its run of
code included. `4fdcb76` also lists RUSTSEC-2026-0620, published that
afternoon, under `deny.toml`'s ignored advisories: it concerns
curve25519-dalek's AVX-512 backend, which no 6529 AI build selects.

**The guest** these packages pin was built from `5e85657`, the commit
that set the version, and again from `539918d`, which pinned it, and
from `d7f9724`, the OpenVMM fix: every file matched pins/guest.tsv on
both processors. Against `0.1.0-rc.6`'s guest only `ai6529-init`
changed. On Windows and the Mac, the page refused VMs before the Linux
guest was accepted. It then downloaded the guest from 6529's gateway
with IPFS off, and VMs ran 9 seconds later on Windows and 4 on the Mac.
A session in a Linux VM, through OpenVMM on Windows and Apple's
Virtualization framework on the Mac, ran a command and fetched
`example.com` through the proxy. With IPFS on, Kubo found no copy of the
guest, and the service fetched it through the gateway again.

**Sleeping sessions on Linux.** On Ubuntu 24.04 the amd64 and arm64
`.deb` each ran a gVisor session through the sandbox helper, with a
sleep policy and a main process that counted in memory. Through the API
the sleep took 97 ms on amd64 and 133 ms on arm64, and kept 385 KB and
246 KB of the session's 512 MiB of memory, with 35 MB on the disk.
After `systemctl restart 6529-ai-sandbox 6529-ai` the session still
slept. It woke in 4.1 seconds, its process counted on, and its clock
was 21 and 26 ms from the host's. A second wake of generation 1 got
`woken`. The session fetched `example.com` through the proxy, slept
again as generation 2, and ended asleep. The `6529-ai` of the x86_64
CPU `.tar.gz` ran `deploy/aws/sleep-test.sh` on a `c8i.2xlarge` with
nested virtualization, Firecracker 1.18.0 and the pinned guest's kernel
and image. It passed all 11 checks, without the sandbox helper and with
it. The sleep took 9.2 and
6.4 seconds and the wake 0.35 and 0.33 seconds, and the session kept 40
MB of its 512 MiB of memory.

**No session slept on the Mac.** `539918d`'s signed, notarized disk
image, whose VM runner carries `com.apple.security.virtualization`, and
before it the unsigned build, each booted a session with a sleep
policy. Each save failed after 10 seconds with "Internal Virtualization
error. The virtual machine stopped unexpectedly." The system log showed
the framework's process refused a key: "SecKeyCreateRandomKey_ios
failed", -25308, `errKCInteractionNotAllowed`. The test Mac's user,
logged in by itself at boot, had a locked screen. Apple's framework
saves a VM with a key it keeps for the signed-in user, so a Mac
session's sleep and wake wasn't tested for `0.1.0-rc.7`, and the third
cut wasn't tried again. A session started without a sleep policy was
refused a sleep with `not_supported`.

**The fit check**, on the Mac with the signed disk image. The service
gave models 9.7 GB of files, and 11.5 GB
with their working memory, all of the GPU's part of the M1's memory.
`served.json` named `qwen3-0.6b` and `sdxl-base-1.0`, and neither model's
files were there. The image model was held back at start, by the
estimates: "with their working memory it and qwen3-0.6b need about 12.3
GB together, and this Mac has about 11.5 GB for models". Nothing of it
was fetched, and `qwen3-0.6b` chatted. With the chat model's file there,
serving the image model again got HTTP 409 with `does_not_fit` at 12.0
GB, and a restart held it back again. Served anyway, a 512 by 512 image
beside `qwen3-0.6b` got HTTP 503 with `out_of_memory` after 143 seconds
and no picture, where `0.1.0-rc.6` returned a black one with HTTP 200;
the service started sd-server again. With `qwen3-0.6b` stopped, the
image model alone made the image in 145 seconds, and it wasn't black.

The installed release accepted the signed list, sequence 1795979124, with
`6529-ai-cli update check --feed` offline, from the amd64 and arm64
`.deb` on Ubuntu 24.04.

**The update from `0.1.0-rc.6`**, on a fresh Ubuntu 24.04 with the amd64
`.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.6` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list signed for `0.1.0-rc.7`, at an address only that config named, with
`0.1.0-rc.7`'s files beside it. Each read the list through Tor and
offered `0.1.0-rc.7`, and Update now downloaded it and the updater
installed it. The result, `Updated to 0.1.0-rc.7.`, came 408 seconds
after Update now on Linux, 348 on the Mac and 280 on Windows. On Windows
it is the first update that installed by itself since `0.1.0-rc.5`:
Setup ended with 0 after 37 seconds, and the Update screen then said
"You're on the newest release". On the Mac a first try stopped before
Update now: `0.1.0-rc.6` got "no answer in time" when it read the list
through Tor, 100 seconds after Tor had its directory. The Mac, set up
again, read the list on the second try. The app in Applications then
passed `codesign --verify --deep --strict`, and Gatekeeper accepted it
as "Notarized Developer ID". On Linux, `0.1.0-rc.6` was installed with
apt, which added `acl` as the `.deb` recommends.

On each, the config, `served.json`, `update.json` and the sign-ins were
as before, byte for byte. The app key made on `0.1.0-rc.6` chatted with
`qwen3-0.6b` on `0.1.0-rc.7`, and the browser stayed signed in. The
updates from `0.1.0-rc.3`, `0.1.0-rc.4` and `0.1.0-rc.5` weren't run.

### Where `0.1.0-rc.6` ran

Each package went onto a computer with no 6529 AI on it. The Windows
installer and the Mac disk image ran signed. `qwen3-0.6b` from the
registry answered a chat request 10 to 21 seconds after `registry
serve`, its download included. On the T4G it took 83 and 95 seconds, as
the driver compiles the T4G's code from PTX at first use.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.6-macos-arm64.dmg` | EC2 `mac2.metal` (an M1 with 16 GB), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM, tools in Chat through the API, the fit check and LoRAs |
| `6529-ai-0.1.0-rc.6-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | Installed silently with `/SESSIONS=1`, then `test-install.ps1`, the tray icon, a session in a Linux VM, and tools in Chat through the API |
| `6529-ai_0.1.0-rc.6_amd64.deb` | EC2 `c8i.xlarge` with Ubuntu 24.04 | `test-install.sh`, a session in gVisor through the sandbox helper, and tools in Chat through the API |
| `6529-ai-0.1.0-rc.6-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge` with Ubuntu 22.04 | `test-install.sh`, beside a validator |
| `6529-ai-cuda_0.1.0-rc.6_amd64.deb`, `6529-ai-0.1.0-rc.6-linux-x86_64-cuda.tar.gz` | EC2 `g6.xlarge` with an NVIDIA L4, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |
| `6529-ai_0.1.0-rc.6_arm64.deb`, `6529-ai-0.1.0-rc.6-linux-arm64-cpu.tar.gz` | EC2 `c7g.xlarge` with Ubuntu 24.04 and 22.04 | `test-install.sh`, the `.tar.gz` beside a validator |
| `6529-ai-cuda_0.1.0-rc.6_arm64.deb`, `6529-ai-0.1.0-rc.6-linux-arm64-cuda.tar.gz` | EC2 `g5g.xlarge` with an NVIDIA T4G, Ubuntu 24.04 and 22.04 with NVIDIA's driver | `test-install.sh`, the `.tar.gz` beside a validator; 29 of 29 layers on the GPU |

The installer, its uninstaller and every program the test looked at,
the tray icon and `openvmm.exe` among them, carried a valid signature by
"6529 Collection LLC" with a timestamp. Setup with `/SESSIONS=1` and
`/RESTARTEXITCODE=3010` ended with 3010 after 62 seconds, and its log
said "Need to restart Windows? Yes". On the Mac, Gatekeeper accepted the
disk image and the app copied from it as "Notarized Developer ID", and
`stapler validate` passed on both. Of the seven programs only
`bin/6529-ai-vm` had an entitlement, `com.apple.security.virtualization`.

The guest these packages pin was built from `8b5818a`, the commit that
set the version, and again from `a18d297`, which pinned it: every file
matched pins/guest.tsv on both processors. Against `0.1.0-rc.5`'s guest
only `ai6529-init` changed. `3a18cd5`, the packages' commit, changed the
service and pages alone. On Windows and the Mac, the page refused VMs
before the Linux guest was accepted. It then downloaded the guest from
6529's gateway with IPFS off, and VMs ran 9 seconds later on Windows and
3 on the Mac. A session in a Linux VM, through OpenVMM on Windows and
Apple's Virtualization framework on the Mac, ran a command and fetched
`example.com` through the proxy. With IPFS on, Kubo found no copy of the
guest, and the service fetched it through the gateway again. On Ubuntu
24.04 the amd64 `.deb` ran a session in gVisor, which fetched
`example.com` and was refused `example.org`.

**The fit check and LoRAs**, on the Mac with the signed disk image,
quarantined as Safari leaves it. The service gave models 9.7 GB, 85%
of the GPU's part of the M1's memory. Serving `gpt-oss-20b`, 12.1 GB,
answered HTTP 409 with `does_not_fit`, and `served.json` stayed as it
was. Then `served.json` named `gpt-oss-20b` and `qwen3-0.6b`, as an
earlier release leaves it, and the service started again. It answered
within 3 seconds and held `gpt-oss-20b` with "it needs about 12.1 GB,
and this Mac gives models about 9.7 GB". It fetched nothing of that
model, and served `qwen3-0.6b`, which chatted. Stopping `gpt-oss-20b` took it out of `served.json`.
`sdxl-base-1.0` came from the registry through the gateway. The
watercolor LoRA of pins/test-inputs.tsv was added and read as SDXL, and
the same file cut at 5 MB was refused with `not_safetensors`. sd-server
ran with `--lora-apply-mode at_runtime`. With `sdxl-base-1.0` served
alone, a 512 by 512 image took 150 seconds without the LoRA and 66
seconds with it at 0.8, and the two differed. A prompt whose block named
a LoRA got HTTP 400, and after the LoRA was deleted, a request for it got
`lora_not_found`.

With `qwen3-0.6b` served beside `sdxl-base-1.0`, 7.6 GB of files under
the 9.7 GB, the same image came back with HTTP 200 after 142 seconds,
and black. sd-server's last step had met Metal's "Insufficient Memory
(00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)", and the
service started sd-server again. The fit check of `0.1.0-rc.6` counts
model files alone. On the same Mac, llama-server gave `qwen3-0.6b`'s
16,384 tokens a KV cache of 1,792 MiB and compute buffers of 417 MiB,
beside its 604 MiB on the GPU. sd-server held 6,624 MB of weights and
reserved up to 2,048 MiB to compute. Metal refused sd-server memory
as it decoded the image.

The installed release accepted the list 6529.io now serves, sequence
1795829987, with `6529-ai-cli update check --feed` offline, from the
amd64 and arm64 `.deb` on Ubuntu 24.04.

**The update from `0.1.0-rc.5`**, on a fresh Ubuntu 24.04 with the
amd64 `.deb`, the Mac, and a fresh Windows Server 2025. Each installed
`0.1.0-rc.5` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list signed for `0.1.0-rc.6`, at an address only that config named, with
`0.1.0-rc.6`'s files beside it. Each read the list through Tor and
offered `0.1.0-rc.6`. On Linux and the Mac, Update now downloaded it,
the updater installed it and passed its watch, and the result,
`Updated to 0.1.0-rc.6.`, came 226 seconds after Update now on Linux
and 183 on the Mac. The app in Applications then passed `codesign
--verify --deep --strict`, and Gatekeeper accepted it as "Notarized
Developer ID". On Linux, `0.1.0-rc.5` was installed with apt, which
added `acl` as the `.deb` recommends, so the place for chats' folders
kept its default ACL.

On Windows, `0.1.0-rc.5`'s Update screen said "Updates don't install by
themselves now. The automatic updater isn't set up on this computer.",
and Update now answered HTTP 409, although the installer had set the
updater up: `0.1.0-rc.5`'s service couldn't see it (CHANGELOG.md, "Windows
installs updates by itself again"). The signed installer of
`0.1.0-rc.6`, run by hand over it, ended with 0 after 72 seconds, and
`0.1.0-rc.6`'s Update screen then showed automatic updates on, with
nothing blocking them. Whether it installs the next release by itself
on Windows shows only once there is one.

On each, the config, `served.json`, `update.json` and the sign-ins were
as before, byte for byte. The app key made on `0.1.0-rc.5` chatted with
`qwen3-0.6b` on `0.1.0-rc.6`, and the browser stayed signed in. The
updates from `0.1.0-rc.3` and `0.1.0-rc.4` weren't run.

### Where `0.1.0-rc.5` ran

The Windows installer and the Mac disk image ran signed, each on a
computer with no 6529 AI on it. `qwen3-0.6b` from the registry answered
a chat request 10 to 20 seconds after `registry serve`, its download
included.

| Package | Computer | What ran |
| --- | --- | --- |
| `6529-ai-0.1.0-rc.5-macos-arm64.dmg` | EC2 `mac2.metal` (an M1), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | `test-macos-app.sh`, a session in a Linux VM, and tools in Chat through the API |
| `6529-ai-0.1.0-rc.5-windows-x64-setup.exe` | EC2 `c8i.xlarge` with nested virtualization, a fresh Windows Server 2025 with no GPU | Installed silently with `/SESSIONS=1`, then `test-install.ps1`, the tray icon, a session in a Linux VM, and tools in Chat through the API |
| `6529-ai_0.1.0-rc.5_amd64.deb` | EC2 `c7i.xlarge` with Ubuntu 24.04, and EC2 `c7i.large` with Debian 12, each as AWS gives it | Installed with `dpkg -i` and nothing added first, then `test-install.sh` on Ubuntu |
| `6529-ai_0.1.0-rc.5_arm64.deb` | EC2 `c7g.large` with Ubuntu 22.04 as AWS gives it | Installed with `dpkg -i` and nothing added first |

The installer, its uninstaller and every program the test looked at,
the tray icon and `openvmm.exe` among them, carried a valid signature by
"6529 Collection LLC" with a timestamp. Setup with `/SESSIONS=1` and
`/RESTARTEXITCODE=3010` turned Windows Hypervisor Platform on and ended
with 3010, and its log said "Need to restart Windows? Yes". On the Mac,
Gatekeeper accepted the disk image and the app copied from it as
"Notarized Developer ID", and `stapler validate` passed on both. Of the
seven programs only `bin/6529-ai-vm` had an entitlement,
`com.apple.security.virtualization`.

On each, the page refused VMs before the Linux guest was accepted, then
downloaded the guest from 6529's gateway with IPFS off: in 4 seconds on
the Mac and 8 on Windows. A session in a Linux VM, through Apple's
Virtualization framework on the Mac and OpenVMM on Windows, ran a
command and fetched `example.com` through the proxy. With IPFS on, Kubo
found no copy of the guest, and the service fetched it through the
gateway again.

Ubuntu 22.04 and 24.04 and Debian 12, as AWS gives them, each had the
`.deb`'s Depends: `libc6` (2.35, 2.39 and 2.36), `libstdc++6`,
`libgcc-s1`, `debconf` and `passwd`. None had `acl`. `dpkg -i` installed
the package on each, and the install said that `setfacl` was missing
and how to add it. After `apt-get install acl` and `folders.sh`, the
place for chats' folders had its default ACL.

The installed release accepted the list 6529.io now serves, sequence
1795491574, with `6529-ai-cli update check --feed` offline, from the
amd64 and arm64 `.deb` on Ubuntu 24.04.

**The update from `0.1.0-rc.4`**, on a fresh Windows Server 2025, a
fresh Ubuntu 24.04 with the amd64 `.deb`, and the Mac. Each installed
`0.1.0-rc.4` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list 6529.io now serves, at an address only that config named, with
`0.1.0-rc.5`'s files beside it. Each read the list through Tor and
offered `0.1.0-rc.5`, and Update now downloaded it. The updater
installed it and passed its watch. The result, `Updated to 0.1.0-rc.5.`,
came after 212 seconds on the Mac, 210 on Linux and 326 on Windows. On
each, the config, `served.json`, `update.json` and the sign-ins were as
before, byte for byte. The app key made on `0.1.0-rc.4` chatted with
`qwen3-0.6b` on `0.1.0-rc.5`, and the browser stayed signed in.

On Linux, `0.1.0-rc.4`'s updater installed the package with `dpkg -i`.
The image had no `acl`, so the place for chats' folders had no default
ACL afterwards. With a list that named the Linux packages alone, the
same update passed without `acl` and with it; with it, the place had its
default ACL. In one more try on a fresh Ubuntu 24.04, the Tor client of
`0.1.0-rc.4` didn't finish bootstrapping in 7 minutes ("Unable to
download a usable directory"), so that computer never read the list.
The try on the next fresh computer did.

The `.tar.gz` packages and the four CUDA packages of this commit
weren't installed. Those of `9f8ef1d`, the commit before it, differ in
the `.deb`'s Depends and the `.deb` updater's check. Each of them
installed on a fresh Ubuntu, served `qwen3-0.6b` and was removed. The
`.tar.gz` ran beside a validator, and the CUDA packages put 29 of 29
layers on an NVIDIA A10G (x86_64) and a T4G (arm64).

### Where `0.1.0-rc.4` ran

Each package of `0.1.0-rc.4` went onto a computer with no 6529 AI on it,
and the test of `0.1.0-rc.3` below ran. The Windows installer and the
Mac disk image ran signed. `qwen3-0.6b` from the registry answered a
chat request 10 to 37 seconds after `registry serve`, its download
included. On the T4G it took 94 and 95 seconds, as the driver compiles
the T4G's code from PTX at first use. On Windows and Linux a sign-in
outlasted a restart, and removing each package left nothing behind.

| Package | Computer | Choice | Also tested |
| --- | --- | --- | --- |
| `6529-ai-0.1.0-rc.4-macos-arm64.dmg` | EC2 `mac2.metal` (an M1), macOS 15.8.3, the disk image given the quarantine mark Safari gives a download | Alone, from Terminal; `test-macos-app.sh` | Closed models, IPFS, the list |
| `6529-ai-0.1.0-rc.4-windows-x64-setup.exe` | EC2 `t3.large`, a fresh Windows Server 2025 with no GPU | Alone, installed silently by a local administrator; the installer picked the CPU | Closed models, IPFS, the list |
| `6529-ai_0.1.0-rc.4_amd64.deb` | EC2 `c8i.xlarge`, Ubuntu 24.04 | Alone | Closed models, IPFS, a session, the list |
| `6529-ai-0.1.0-rc.4-linux-x86_64-cpu.tar.gz` | The same, on Ubuntu 22.04 | Beside a validator, the engine at nice 10 | |
| The two x86_64 CUDA packages | EC2 `g6.xlarge`, an NVIDIA L4, Ubuntu 24.04 (`.deb`) and 22.04 (`.tar.gz`), with NVIDIA's driver from AWS's Deep Learning Base AMI | Alone; beside a validator | 29 of 29 layers on the L4 |
| `6529-ai_0.1.0-rc.4_arm64.deb`, `6529-ai-0.1.0-rc.4-linux-arm64-cpu.tar.gz` | EC2 `c8g.xlarge`, Ubuntu 24.04 and 22.04 | Alone; beside a validator | The list (the `.deb`) |
| The two arm64 CUDA packages | EC2 `g5g.xlarge`, an NVIDIA T4G, Ubuntu 24.04 and 22.04, with NVIDIA's driver 595.112.07 from AWS's arm64 Deep Learning Base AMI | Alone; beside a validator | 29 of 29 layers on the T4G |

The Windows installer, its uninstaller and the programs the test looked
at carried a valid signature by "6529 Collection LLC". On the Mac,
Gatekeeper accepted the disk image and the app copied from it as
"Notarized Developer ID", and `stapler validate` passed on both.

The features of `0.1.0-rc.4`, through the API the page uses:

- **Closed models**, on the Mac, Windows and the amd64 `.deb`. A
  stand-in company on `127.0.0.1` that answers as OpenAI's API was added
  with a key, and one of its models chosen. A chat went to it whole and
  one streamed, then the company was removed. The company saw the
  person's key on every request, and the key file was gone afterwards.
- **IPFS**, on the same three: turned on as the page does, Kubo ran and
  kept and shared `qwen3-0.6b`, 639 MB, then turned off. On the t3.large
  with Windows, adding the model took about 4.5 minutes; on the Mac and
  on Linux, seconds. On Windows the installer's rule, "6529 AI: Kubo, for
  IPFS", let `kubo\ipfs.exe` in.
- **A session**, on the amd64 `.deb`, with `6529-ai-sandbox` turned on: a
  session of this computer's programs ran in gVisor as user 1000 and
  wrote its workspace. With internet access on and `example.com` on its
  list, it reached that site and was refused `example.org` with HTTP 403.

Each installed release accepted the list 6529.io now serves, sequence
1795359173, with `6529-ai-cli update check --feed` offline: on Windows,
the Mac, and the amd64 and arm64 `.deb`.

**The update from `0.1.0-rc.3`**, on a fresh Windows Server 2025, a fresh
Ubuntu 24.04 with the amd64 `.deb`, and the Mac. Each installed
`0.1.0-rc.3` from 6529.io, served `qwen3-0.6b`, chatted, made an app key
for it and signed a browser in. Its `[update] url` named a copy of the
list 6529.io now serves, at an address only that config named, with
`0.1.0-rc.4`'s files beside it. Each read the list through Tor and
offered `0.1.0-rc.4`, and Update now downloaded it. The updater
installed it and passed its watch. The result, `Updated to 0.1.0-rc.4.`,
came after 212 seconds on the Mac, 210 on Linux and 305 on Windows. On each, `served.json`, `update.json` and the
sign-ins were as before, byte for byte. The app key made on
`0.1.0-rc.3` chatted with `qwen3-0.6b` on `0.1.0-rc.4`, and the browser
stayed signed in. The config was unchanged on Windows and the Mac. On
Linux `0.1.0-rc.4` added its `[offers.vm]` and `[offers.hosting]` tables
and kept every line before them. The updater logged that it had no way
back to `0.1.0-rc.3`: a release installed by hand while the list already
offered a newer one never downloads its own package.

On a second Windows Server 2025 nothing pressed Update now. Its service
chose 17:45 UTC to download `0.1.0-rc.4`, downloaded it then, and the
updater installed it at its next run, 4 minutes later. The result,
`Updated to 0.1.0-rc.4.`, came at 17:52, with the same files kept and the
app key chatting.

On a second Ubuntu 24.04 with the amd64 `.deb`, nothing pressed Update
now either. Its service read the list at 14:56 UTC and drew a time inside
the 23:00 to 01:30 UTC vote window, so it said it would download at
about 01:30. It downloaded `0.1.0-rc.4` from 01:30 to 01:32. The
updater's timer run at 01:41 installed it, and the result,
`Updated to 0.1.0-rc.4.`, came at 01:43. As with Update now, the config
gained the two tables, the other files were kept byte for byte, the app
key chatted and the browser stayed signed in.

On an EC2 `g5g.xlarge` with an NVIDIA T4G, `0.1.0-rc.3`'s arm64 CPU
`.deb` with a served model moved to `0.1.0-rc.4`'s arm64 CUDA `.deb`,
installed by hand with apt, which removed the CPU package. The model's
files, `served.json`, the sign-in and an app key were kept, and the
config gained the session tables of `0.1.0-rc.4`. The model then ran on
the T4G.

### Where the CUDA packages for 64-bit ARM ran

`6529-ai-cuda_0.1.0-rc.3_arm64.deb` and
`6529-ai-0.1.0-rc.3-linux-arm64-cuda.tar.gz` were built for a test on an
EC2 `c8g.16xlarge`, from commit `a879a6b` on `main`, after `0.1.0-rc.3`
was published. No release carries them. Each went onto a fresh EC2
`g5g.xlarge`: a Graviton2 with an NVIDIA T4G (compute capability 7.5,
15 GB), running AWS's arm64 Deep Learning Base AMI with NVIDIA's driver
595.112.07.

| Package | Computer | Choice |
| --- | --- | --- |
| `6529-ai-cuda_0.1.0-rc.3_arm64.deb` | Ubuntu 24.04 | Alone |
| `6529-ai-0.1.0-rc.3-linux-arm64-cuda.tar.gz` | Ubuntu 22.04 | Beside a validator; the engine at nice 10 |

Both passed the test of `0.1.0-rc.3` below. The service ran, and
`qwen3-0.6b` answered a chat request 83 and 95 seconds after `registry
serve`, its download included. A sign-in outlasted a restart, and
removing the package left no file, user or unit behind. `llama-server
--list-devices` listed `CUDA0: NVIDIA T4G (14912 MiB)`. The engines
loaded the CUDA runtime and cuBLAS from `/opt/6529-ai/lib` and the
driver's own `libcuda.so.1`. While the model was served, `nvidia-smi`
showed the service's `llama-server` holding 5,276 MiB of the GPU's
memory. The same `llama-server`, run with `-lv 4` on the same model file,
printed "offloaded 29/29 layers to GPU", with a model buffer of 604 MiB
and a KV cache of 4,480 MiB on CUDA0.

The packages carry the T4G's code as PTX alone, which NVIDIA's driver
compiles on first use. The engine took about 42 seconds to start, and
the first prompt of 21 tokens took 33 seconds; the model then generated
178 to 181 tokens a second. A GB10 gets code compiled for it, `sm_121a`.
Nobody has run the packages on a DGX Spark: AWS offers no computer with
a GB10.

### Where `0.1.0-rc.3`'s automatic updates ran

The end-to-end test of docs/TESTING.md, Automatic updates, ran with
test-feed builds of `0.1.0-rc.3`, `0.1.0-rc.3.1` and `0.1.0-rc.3.2`, and
lists signed with the test key. The lists and files lay in a test
location that only the test computers' `[update] url` named. The service
fetched both through its own Tor client.

| Computer | Package | Cases |
| --- | --- | --- |
| EC2 `t3.large`, Ubuntu 24.04 | The amd64 `.deb`, from `ee2bf1b` | 1 to 5 passed |
| The same, installed again | The amd64 `.deb`, from `319f87b` | 3 to 5 passed |
| A second `t3.large`, Ubuntu 24.04 | The amd64 `.deb`, from `a5edaa2`, with the way back's rule of the validator | 6, then 3 to 5 passed |
| EC2 `t3.large`, a fresh Windows Server 2025, installed silently by a local administrator | The installer, from `a4e8b3d`, not signed | 1 and 2 passed |
| A second Windows Server 2025 | The installers from `a5edaa2`, `a72bc64` and `68ee62f`, signed through 6529's workflow | 3 failed and found the fault `1610917` fixes; 5 and 6 passed |
| EC2 `mac2-m2.metal`, macOS 15.8.2 | The app, from `319f87b`, not signed | The app set up the updater's agent, the service checked the list, and the uninstall removed both agents and their folders |
| A third Windows Server 2025 | The installers from `1610917`, `a051ef4` and `8c87328`, signed | 3 and 4 passed |
| The same Mac | The disk images from `a5edaa2`, `a72bc64` and `68ee62f`, signed and notarized; an unsigned `0.1.0-rc.3.1` too | 1 to 5 passed |

Every case has passed on each system, with packages signed as a release
is, except case 6 on the Mac, which keeps the app it replaces and so
always has a way back.

On Ubuntu:

1. **Refusals.** A list with another list's signature: "Couldn't check
   for updates. The release list at ...: its signature is not 6529's.
   6529 AI keeps working." The service kept the list it held. A list
   naming a wrong SHA-256 for the `.deb` of `0.1.0-rc.3.1`, then Update
   now: the file came twice through Tor and was removed, "didn't match
   the list twice", and nothing installed. The list before it: "...is
   older than the one 6529 AI holds".
2. **The switch.** With `6529-ai-cli update auto off`, a list with the
   right SHA-256 downloaded nothing for 4 minutes, and the updater's
   timer run did nothing. Turned on, the download began at once and
   matched.
3. **The update.** The updater's next timer run installed
   `0.1.0-rc.3.1` with `dpkg -i`, watched it for 2 minutes and wrote
   `result.json`: `UPDATED`, "Updated to 0.1.0-rc.3.1." The service of
   `0.1.0-rc.3.1` then downloaded its own `.deb` for going back.
4. **Update now and going back.** With `0.1.0-rc.3.2` offered as urgent,
   Update now wrote `update/now`, and `6529-ai-update.path` ran the
   updater at once. It cut `0.1.0-rc.3.1`'s probation short and installed
   `0.1.0-rc.3.2`, whose service exits as it starts. After its 10-minute
   watch the updater installed the kept `.deb` of `0.1.0-rc.3.1` and
   watched it for 2 minutes. Then the updater wrote `ROLLED_BACK`:
   "0.1.0-rc.3.2 didn't run properly, so 6529 AI went back to
   0.1.0-rc.3.1. Settings changed since 0.1.0-rc.3.2 was installed are
   back as they were." From `319f87b`,
   `status.json` named the refusal before that 2-minute watch, and the
   service removed the download of `0.1.0-rc.3.2` and never fetched it
   again.
5. **Removal.** `apt purge` left no file in `/opt/6529-ai`, `/etc/6529-ai`,
   `/var/lib/6529-ai` or `/var/lib/6529-ai-updater`, and no unit.
6. **No way back.** With `0.1.0-rc.3.2` already listed when `0.1.0-rc.3`
   was installed, the service never downloaded its own `.deb`. Update now
   installed `0.1.0-rc.3.2`. After its watch the updater wrote
   `FAILED`: "0.1.0-rc.3.2 didn't run properly, and going back to
   0.1.0-rc.3 failed: no package of 0.1.0-rc.3 is kept on this computer,
   and 6529 AI hasn't downloaded it." On the same computer, installed
   again with `0.1.0-rc.3` the newest, the service downloaded its own
   `.deb` 3 minutes after its first list, as its record drew. Cases 3
   to 5 passed. The way back from `0.1.0-rc.3.2` was the copy
   of `0.1.0-rc.3.1` the updater had installed.

The updater's log, its unit's journal and the service's update lines
held no token, sign-in link, key or secret. `/var/lib/6529-ai-updater`
was mode 0711, owned by root, and its `kept/` and `work/` folders 0700.

On Windows, the installer registered `\6529 AI\Service` as the
administrator and `\6529 AI\Update` as SYSTEM. The administrator's
account without elevation, as the service runs, could read and run the
updater's task:

1. **Refusals.** Another list's signature, a wrong SHA-256 with Update
   now, and the list before: as on Ubuntu, through Tor. Then the unsigned
   installer of `0.1.0-rc.3.1`, with its right SHA-256. The updater's
   timer run copied it and refused it: "0.1.0-rc.3.1 couldn't be
   installed: its Authenticode signature is NotSigned." Then a copy
   signed by a certificate named "Not 6529", which that computer alone
   was made to trust. Update now started the updater's task at once, and
   it refused the copy: "its signer is Not 6529, not 6529 Collection
   LLC." Each time the service removed the download.
2. **The switch.** Off, nothing downloaded for 5 minutes; on, the
   download began at once.

The updater's log held no token, link or key.
`%ProgramData%\6529-ai-updater` and `Program Files\6529 AI Updater`
allowed SYSTEM and the administrators alone, and `shown\` let the user
read it.

With the signed installers, on a second computer:

3. **The update.** The service of `0.1.0-rc.3` downloaded its own
   installer, and later `0.1.0-rc.3.1`. The updater ran Setup, which
   ended with code 0, but its `service.ps1`, run as SYSTEM, couldn't
   register the user's task again: Windows answered "Access is denied",
   and the service never started. After the watch the updater went back
   to `0.1.0-rc.3`, whose Setup met the same refusal. The updater wrote
   `FAILED`: "0.1.0-rc.3.1 didn't run properly, and 0.1.0-rc.3 didn't
   answer within 10 minutes after it." Since `1610917`, `service.ps1` run as SYSTEM
   keeps the task and starts it; run so by hand on that computer, it
   started the service.
5. **Removal.** The uninstaller, silent, left no task, no
   `Program Files\6529 AI` or `6529 AI Updater`, and no
   `%ProgramData%\6529-ai-updater`; the data folder stayed, as a silent
   uninstall leaves it.
6. **No way back.** As on Ubuntu: the updater checked the signed
   `0.1.0-rc.3.2`, logged that no installer of `0.1.0-rc.3` was kept,
   installed it, and wrote "0.1.0-rc.3.2 didn't run properly, and going
   back to 0.1.0-rc.3 failed: no installer of 0.1.0-rc.3 is kept on this
   computer, and 6529 AI hasn't downloaded it."

On a third Windows computer, with installers carrying `1610917`:

3. **The update.** The service of `0.1.0-rc.3` downloaded its own
   installer 4 minutes after its first list. `0.1.0-rc.3.1` came as
   urgent; the updater's task ran its Setup as SYSTEM, `service.ps1`
   kept the user's task and started the service, and after the watch the
   result was "Updated to 0.1.0-rc.3.1."
4. **Update now and going back.** Update now started the updater's task
   at once. It cut the probation short and installed `0.1.0-rc.3.2`. After
   the watch it ran the kept installer of `0.1.0-rc.3.1`, and the result
   was "0.1.0-rc.3.2 didn't run properly, so 6529 AI went back to
   0.1.0-rc.3.1." `status.json` was idle, naming the refusal. The
   updater's logs held no token, link or key, and the uninstaller left no
   task and no folder.

On the Mac, a `mac2-m2.metal` with macOS 15.8.2, and ec2-user logged in
at the screen:

1. **Refusals.** The signed and notarized `0.1.0-rc.3` downloaded with
   Safari's quarantine mark: Gatekeeper accepted the disk image and the
   app as "Notarized Developer ID". Another list's signature was refused.
   The unsigned `0.1.0-rc.3.1`, with its right SHA-256: Update now
   started the updater's agent at once, and it refused the disk image,
   which carries no stapled notarization.
2. **The switch.** Off, a list naming the signed `0.1.0-rc.3.1` brought
   no download for 5 minutes; on, the download began at once and took
   the place of the unsigned one.
3. **The update.** The updater's agent, at its next run, put the new app
   in place and wrote "Updated to 0.1.0-rc.3.1."
4. **Update now and going back.** Update now started the agent at once.
   It installed `0.1.0-rc.3.2`, whose service exits as it starts, and
   after the watch put the app it had kept back in place: "0.1.0-rc.3.2
   didn't run properly, so 6529 AI went back to 0.1.0-rc.3.1." The app in
   Applications passed `codesign --verify --deep --strict`.
5. **Removal.** `uninstall.sh --data` left neither LaunchAgent, nor the
   updater's folder, nor the data folder.

### Where `0.1.0-rc.3` ran

Each package of `0.1.0-rc.3`, signed where it carries a signature, went
onto a computer with no 6529 AI on it, with the choices of `0.1.0-rc.2`
below. The test served `qwen3-0.6b` from the registry, and it answered a
chat request 10 to 31 seconds after `registry serve`, its 639 MB
download included. Each Linux install answered `"network": false` to
`GET /ai/v1/session`. On Windows and Linux the test then signed a
browser in through a one-time link, restarted the service, and read `GET
/ai/v1/session` with the same cookie: still signed in, with the same
CSRF token. Last, the test removed the package.

| Package | Computer | Choice | Where the model ran |
| --- | --- | --- | --- |
| `6529-ai-0.1.0-rc.3-macos-arm64.dmg` | EC2 `mac2.metal` (an M1), macOS 15.8.3, the disk image downloaded with curl and given the quarantine mark Safari gives a download | Alone, from Terminal; `test-macos-app.sh` | Not looked at |
| `6529-ai-0.1.0-rc.3-windows-x64-setup.exe` | EC2 `t3.large`, a fresh Windows Server 2025 with no GPU, ISRG Root X1 in no certificate store | Alone, installed silently by a local administrator, the engines left to the installer, which picked the CPU | The CPU |
| The six Linux packages | As for `0.1.0-rc.1` below | As there | `llama-server --list-devices` listed the L4 as `CUDA0` for both CUDA packages |

Every test passed. On Windows the installer, its uninstaller and the
programs the test looked at carried a valid signature by "6529
Collection LLC". The task `\6529 AI\Service` ran the service as the
local administrator who installed, and the updater's task `\6529
AI\Update` was ready, as SYSTEM. The silent uninstall removed both
tasks, the updater's folders and the programs, and kept the data folder;
`unins000.exe` again reported exit code -1 while its `/LOG` said
"Uninstallation process succeeded". On the Mac, Gatekeeper accepted the
disk image and the app copied from it as "Notarized Developer ID", with
the origin "Developer ID Application: 6529 Collection LLC". `codesign
--verify --strict` and `stapler validate` passed on both, and each of
the six programs carries its identifier, the hardened runtime and a
timestamp. `test-macos-app.sh` then passed, as for `0.1.0-rc.1` below.

Then each installed release read, offline, the list that 6529.io now
serves, signed with the release key in KMS. `6529-ai-cli update check
--feed releases.json` printed "signed by a key this release trusts;
sequence 1795321353" and the three releases the list holds. It ran with
the installed command line on the Windows computer and with the command
line in the app in Applications on the Mac. It ran too with that of the
amd64 and arm64 `.deb`, each on a fresh EC2 instance with Ubuntu 24.04.
`release.py verify-feed` checked the same list against the eight
packages and against the files downloaded back from the releases
bucket.

### Where `0.1.0-rc.2` ran

Each package, signed where it carries a signature, went onto a computer
with no 6529 AI on it, on the systems and with the choices of
`0.1.0-rc.1` below. The test served `qwen3-0.6b` from the registry, and
it answered a chat request 10 to 35 seconds after `registry serve`, its
639 MB download included. Each install answered `"network": false` to
`GET /ai/v1/session`. On Windows and Linux the test then signed a
browser in through a one-time link, restarted the service, and read
`GET /ai/v1/session` with the same cookie: still signed in, with the
same CSRF token. On the Mac, `test-macos-app.sh` found the app's icon
named in its `Info.plist` and in its Resources. Last, the test removed
the package.

| Package | Computer | Choice | Where the model ran |
| --- | --- | --- | --- |
| `6529-ai-0.1.0-rc.2-macos-arm64.dmg` | EC2 `mac2-m2.metal`, macOS 15.8.2, the disk image downloaded with curl and given the quarantine mark Safari gives a download | Alone, from Terminal; `test-macos-app.sh` | The M2's GPU, 100% busy in `powermetrics` while two other models answered |
| `6529-ai-0.1.0-rc.2-windows-x64-setup.exe` | EC2 `t3.large`, a fresh Windows Server 2025 with no GPU, ISRG Root X1 in no certificate store | Alone, installed silently by a local administrator, the engines left to the installer, which picked the CPU | The CPU |
| The six Linux packages | As for `0.1.0-rc.1` below | As there | `llama-server --list-devices` listed the L4 as `CUDA0` for both CUDA packages |

Every test passed. On Linux, `ui/sessions.json` was mode 0600 and owned
by `ai6529`, and `apt purge` and `uninstall.sh --purge` left no file,
user or unit behind.

The Windows test is the fault `0.1.0-rc.1` had. The installer's log
named the one display adapter, Microsoft's Basic Display Adapter, as
"not a GPU for Vulkan", and chose the CPU engines, though `vulkan-1.dll`
was in System32. The model's fetch through the registry's gateway
worked, and afterwards ISRG Root X1 was in `LocalMachine\Root` and
`LocalMachine\AuthRoot`: Windows had fetched it when the service asked
it to check the gateway's certificate. The Start menu entry and the
uninstall entry named `share\6529-ai.ico` as their icon.

The page of the amd64 `.deb` also ran in headless Chromium, through
Playwright 1.65.2, on an EC2 `c8i.large` with Ubuntu 24.04. With a chat
renamed to a 113-character title, at 1280 by 800, the chat's row ended
at 247 pixels in the 264-pixel sidebar, with Rename at 183 to 215 and
Delete at 215 to 247. At 390 by 844, with the sidebar open, they sat at
219 to 283 in its 300 pixels. Then, with `qwen3-0.6b` served so chat
listed a model, the test answered the chat route itself with a stream
whose reply was "I'll look that up." and a `<tool_call>` to
`web_search`. The page showed that sentence, then "The model tried to
search the web. Chat in this version gives models no tools and no
internet, so nothing ran.", and the call's text under **What the model
sent**.

### Where `0.1.0-rc.1` ran

Each package, signed where it carries a signature, went onto a computer
with no 6529 AI on it. The test served `qwen3-0.6b` from the registry,
and it answered a chat request 10 to 22 seconds after `registry serve`,
its 639 MB download included. Each install answered `"network": false`
to `GET /ai/v1/session`, so the page left the network out, and
`"enabled": false` to `GET /ai/v1/network`. Last, the service was
restarted and the package removed.

| Package | Computer | Choice | Where the model ran |
| --- | --- | --- | --- |
| `6529-ai-0.1.0-rc.1-macos-arm64.dmg` | EC2 `mac2-m2.metal`, macOS 15.8.2, the disk image downloaded with curl and given the quarantine mark Safari gives a download | Alone, from Terminal | `llama-server --list-devices` listed the M2's GPU as `MTL0`; its use wasn't measured |
| `6529-ai-0.1.0-rc.1-windows-x64-setup.exe` | Windows Server 2025 with no GPU, a 6529 validator running: the build machine | Beside a validator, installed silently; the installer picked the Vulkan engines | The CPU, the service and the engine at below normal priority |
| `6529-ai_0.1.0-rc.1_amd64.deb` | EC2 `c8i.xlarge`, Ubuntu 24.04 | Alone | The CPU |
| `6529-ai-0.1.0-rc.1-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge`, Ubuntu 22.04 | Beside a validator | The CPU, at nice 10 and the idle I/O class |
| `6529-ai-cuda_0.1.0-rc.1_amd64.deb` | EC2 `g6.xlarge`, Ubuntu 24.04 with NVIDIA's driver from AWS's Deep Learning Base AMI | Alone | `llama-server --list-devices` listed the L4 as `CUDA0`; its memory use wasn't measured |
| `6529-ai-0.1.0-rc.1-linux-x86_64-cuda.tar.gz` | The same, on Ubuntu 22.04 | Beside a validator | The same, at nice 10 |
| `6529-ai_0.1.0-rc.1_arm64.deb` | EC2 `c8g.xlarge`, Ubuntu 24.04 | Alone | The CPU |
| `6529-ai-0.1.0-rc.1-linux-arm64-cpu.tar.gz` | EC2 `c8g.xlarge`, Ubuntu 22.04 | Beside a validator | The CPU, at nice 10 and the idle I/O class |

Every test passed. On Linux, `apt purge` and `uninstall.sh --purge` left
no file, user or unit behind. On Windows the signed installer and the programs the test looked at
carried a valid signature by "6529 Collection LLC".
The silent uninstall removed the task and the programs and kept the
data folder, as it does on purpose; `unins000.exe` again reported exit
code -1 while its `/LOG` said "Uninstallation process succeeded".
On the Mac, Gatekeeper accepted the disk image and the app copied from
it as "Notarized Developer ID", with the origin "Developer ID
Application: 6529 Collection LLC". `codesign --verify --strict` and
`stapler validate` passed on both, and each of the six programs
carries its identifier, the hardened runtime and a timestamp.
`test-macos-app.sh` then passed: the LaunchAgent, a restart, a second
open, a moved app, a copy on a disk image that set nothing up, and
`uninstall.sh --data`, which left no agent, data folder, log or
process.

### Where the 15 November release candidates ran

The release candidates built on 15 November 2026, eight packages with a
`.pkg` for macOS, and the macOS disk image built on 16 November, showed
the network in the page. Each package was installed, then the test read `GET /ai/v1/network`
before anything else ran. Every install answered `"enabled": false`
with `"use": false`, `"serve": false` and `"fromPage": false`, on
transport `tor`, so the page's first run starts with the network off.
`6529-ai-cli network` printed "the network is off: turn it on in the
page, under Provider, Start". The test scripts then served `qwen3-0.6b`
from the registry, and it answered 10 to 30 seconds after `registry
serve`, its 639 MB download included. Last, the service was restarted
and the package removed.

| Package | Computer | Choice | Where the model ran |
| --- | --- | --- | --- |
| macOS `.dmg`, before signing | EC2 `mac2-m2.metal`, macOS 15.8.2: the Mac that built it | Alone and beside a validator, in the app's dialog and from Terminal | The M2's GPU, which `llama-server --list-devices` lists as `MTL0` |
| macOS `.dmg`, signed and notarized | The same Mac, the disk image downloaded with Safari | Alone, in the app's dialog and from Terminal | The M2's GPU |
| Windows installer | Windows Server 2025 with no GPU: the build machine | Alone; the installer picked the Vulkan engines | The CPU, since Vulkan found no device |
| Windows installer | The same computer | Beside a validator, with the CPU engines | The CPU, the service and the engine at below normal priority |
| `6529-ai_0.1.0_amd64.deb` | EC2 `c8i.xlarge`, Ubuntu 24.04 | Alone | The CPU |
| `6529-ai-0.1.0-linux-x86_64-cpu.tar.gz` | EC2 `c8i.xlarge`, Ubuntu 22.04 | Beside a validator | The CPU, at nice 10 and the idle I/O class |
| `6529-ai-cuda_0.1.0_amd64.deb` | EC2 `g6.xlarge`, Ubuntu 24.04 with NVIDIA's driver 595.112 | Alone | The L4: `nvidia-smi` showed `llama-server` holding 5,372 MiB of its memory |
| `6529-ai_0.1.0_arm64.deb` | EC2 `c8g.xlarge`, Ubuntu 24.04 | Alone | The CPU |
| `6529-ai-0.1.0-linux-arm64-cpu.tar.gz` | EC2 `c8g.xlarge`, Ubuntu 22.04 | Beside a validator | The CPU, at nice 10 and the idle I/O class |

Every test passed. The Linux computers had never had 6529 AI on them,
and `apt purge` and `uninstall.sh --purge` left no file, user or unit
behind. On the Mac, `uninstall.sh --data` left no LaunchAgent, data
folder, log or process. While the model there wrote 1,044 tokens at 97.5
a second, `powermetrics` showed the GPU 100% active, and 811 tokens at
98.8 a second from the signed engines, which run with the hardened
runtime. Beside a validator, the service ran at nice 10. On Windows the
silent uninstall removed the task, the programs and the Start menu
entry, and kept the data folder, as it does on purpose. Its `/LOG` said
"Uninstallation process succeeded" each time, while PowerShell's
`Start-Process -Wait` reported exit code -1 for `unins000.exe`.

### A Mac session's sleep, 5 December 2026

On the EC2 Mac (Apple M1, macOS 15.8.3), `0.1.0-rc.9.1`'s disk image,
SHA-256 `ed3a8775...51b85f`, copied to Applications and opened as its
user, with the screen unlocked. Gatekeeper accepted the app as
"Notarized Developer ID", and its VM runner carries
`com.apple.security.virtualization`. The service fetched the arm64
guest, 0.1 GB, and checked it in 3.3 seconds.
[test-macos-sleep.sh](test-macos-sleep.sh) passed all 12 checks:
- a session with one core, 512 MiB and a sleep policy started in 4.9
  seconds, and its process counted in memory;
- it slept in 0.46 seconds through the API, the save taking 381 ms, into
  a state file of 15.5 MB;
- after `launchctl kickstart -k` restarted the service, it still slept,
  and it woke in 10.2 seconds;
- the same process, pid 112, counted on from 30, its count at the sleep,
  and the guest's clock was 29 ms from the Mac's;
- a second wake of generation 1 got `woken`;
- it slept again as generation 2 in 0.41 seconds, and woke in 0.30;
- a session started without a sleep policy got `not_supported` for a
  sleep.

The system log showed the framework's key made each time, and no
`errKCInteractionNotAllowed`. `0.1.0-rc.7`'s test had failed because
macOS logged the user in at boot and locked the screen at once, as
`autoLoginUserScreenLocked` in `/Library/Preferences/com.apple.loginwindow`
asked. The test turned that off for its run and on again after it.

After a reboot that left the user at a locked screen, a build of the
branch with the refusal, run as that user with the app's config and its
signed VM runner, started a session with a sleep policy. Its sleep got
HTTP 400 with "this Mac's screen is locked", the session stayed
running, and its process counted from 31 to 43 in the next second.

### The network over Tor between installed packages

This test, on the 15 November release candidates, linked a provider
and a requester, each an installed package, through Tor, with every step
on the routes the page uses. `0.1.0-rc.1` leaves the network out of the
page, and nobody has run the network between its packages.

1. The provider: the amd64 `.deb` on an EC2 `c8i.xlarge` with Ubuntu
   24.04. `test-install.sh` served `qwen3-0.6b`, and `POST
   /ai/v1/network` with `{"use": true, "serve": true}` turned the network
   on as a provider.
2. On it, `openssl rand -hex 32` made a wallet key for this test alone,
   and `6529-ai-cli account link-test-wallet` linked the computer to that
   throwaway account. Those packages still had the command; packages
   built since leave it out, so a test needs a CLI built with ai-cli's
   `test-wallet` feature. The command drafts through `POST
   /ai/v1/account/draft`, signs the digest with `ai_keys::eip712::sign`
   as the API's tests do, and posts the signature to `POST
   /ai/v1/account/authorization`. The signed typed data names
   `networkId`. The key never left that computer, which was then
   terminated.
3. The requester: the Windows installer on the Windows build machine,
   installed silently beside a validator with the CPU engines. The
   provider's entry, as `6529-ai-cli network` printed it there, went
   under `[network]` in the installed config: `[[network.providers]]`
   with the onion contact and the account. Then the scheduled task
   restarted, and `POST /ai/v1/network` with `{"use": true, "serve":
   false}` turned the network on.
4. Streaming chat requests for `qwen3-0.6b@a3874b68` went to
   `/v1/chat/completions` on the requester's 127.0.0.1.

| Step | Took |
| --- | --- |
| The provider's Tor, connected | 1.1 s |
| The provider, serving for the account after the signature | 15 to 30 s, the poll's interval |
| The provider's onion service, reachable | 361 s after the network went on |
| The requester's Tor, connected | 3.1 s |
| The provider's model, listed on the requester | 495 s after the network went on |
| The round trip that libp2p's ping measured | 663 ms |
| The first token of 6 one-word answers | 1.36 to 1.75 s |
| 2 answers of two sentences | First token 1.58 and 1.67 s, whole reply 3.6 and 3.4 s |
| After the requester's service restarted | The network came back on from `network.json`. The model was listed after 255 s, and 3 answers had first tokens of 1.36 to 1.72 s |

Every request was answered. On the requester, `6529-ai-cli network`
showed the provider "reached" with `qwen3-0.6b`, its peer on this
network with a 663 ms round trip, and "sent 8". On the provider it
showed "onion service degraded-reachable", "serving 1 model for" the
test account, one peer, and "served 8". `GET /ai/v1/network` said the
same on both ends: the listed provider `reached` and `sent` 8 on the
requester, serving `on` and `served` 8 on the provider.

Most of the 495 s went to dialing the onion service. The first dials
found no answer within 100 s, or Tor said "Onion Service not found",
while the service's descriptor reached Tor's directory. Over ten starts
of a requester against these providers, the model was listed 33 to 495
s after the network started, five of them within 201 s. A fresh
provider's onion service became reachable after 330, 331 and 361 s in
three installs. Where identify answered at once, the document came
within 5 s of the connection.

Two earlier runs found two faults in the network, both fixed in the
build above:

- A connection sat unused for 4 minutes. The requester connected to the
  provider's onion service, then asked for nothing until the connection
  dropped 250 s later. The provider was reached 435 s after the network
  went on. Neither side serves the other before identify answers, and
  libp2p's identify asks again only after 5 minutes when a request gets
  no answer. Identify now asks every 30 s, and the log says when a
  request goes unanswered. The next run logged "identify got no answer
  from ...: Timeout error while opening a substream; it asks again in 30
  s" 9 s after its connection came up. That requester had the document
  90 s after connecting.
- Every request failed on a slow circuit. Its round trip took 4 to 10 s,
  and all 8 chat requests ended in "no answer to open: nothing for 3 s",
  while the provider counted 5 of them served. With no other provider
  left to try, the requester now waits up to 120 s for `accepted`, as it
  does for the first token. After a restart gave that requester a
  circuit with a 1.2 s round trip, 3 answers came with first tokens of
  1.77 to 2.20 s.

### What was not tested

- The page of `0.1.0-rc.2` ran in headless Chromium for its chat list and
  a tool call, as above, on Linux only. The tests read `GET
  /ai/v1/session`'s `"network": false`, and the page's Node tests check
  what it hides then.
- Nobody has watched a model load slowly in the page with `0.1.0-rc.2`
  or `0.1.0-rc.3`, or run their installers on a computer with a GPU.
  Nobody has seen the Mac app's first question with its icon: the Mac
  test answers it from Terminal.
- Nobody clicked through the Windows and Linux installers' screens or
  the page. Those tests ran the installers silently, with the choices as
  arguments, and called the page's routes with the owner token. The
  account was linked with the test command, never through a browser
  wallet. On the Mac a VNC client on the Mac itself, driven by a script,
  clicked as a person would. It downloaded the signed disk image with
  Safari, opened it and dragged the app onto Applications. It opened the
  app from Spotlight, chose **Open** in Gatekeeper's question and
  **Alone** in the app's, and Safari opened the page signed in. It sent a chat
  message in the page, which `qwen3-0.6b` answered. It then logged out,
  which stopped the service, and logged in, which started it. It also
  opened the app on the disk image, and the app downloaded as a zip and
  left in Downloads, which macOS ran from App Translocation's temporary
  folder; each refused to set up. Nobody has run the app on a Mac at a
  desk.
- The Tor test ran between an AWS instance and the Windows build
  machine, with one provider. Nobody has run it from a home connection,
  with a Mac or Linux requester, with Windows as the provider, or across
  two providers where one fails.
- No test restarted the Windows or Linux computers to see the service
  start at boot. The Mac was restarted: macOS logged its user in, and
  the LaunchAgent started the service at that login.
- No package has run on Windows 10 or 11, on a GPU on Windows, on a Mac
  older than macOS 15.8, or on a Linux other than Ubuntu.
- A Mac session's sleep at a locked screen. The release test of
  `0.1.0-rc.7` tried one, and Apple's framework refused the key it saves
  a VM with (`errKCInteractionNotAllowed`). At an unlocked screen a
  session slept and woke ("A Mac session's sleep, 5 December 2026",
  above). From `0.1.0-rc.10` on the service refuses such a sleep, and
  that release's signed app refused one in its release test.
- The release tests of `0.1.0-rc.7`, `0.1.0-rc.9`, `0.1.0-rc.9.1`,
  `0.1.0-rc.10` and `0.1.0-rc.11` ran Firecracker only in a VM with nested virtualization. Those of `0.1.0-rc.8` ran it
  there with the release's package, and on a `c7i.metal-24xl` with
  packages of an earlier commit of its code, where the warm pool's test
  ran a guest with no network device. The service's own Firecracker
  sessions with no network device ran only in those tests.
- No GPU session has run on 64-bit ARM, on more than one GPU, or on a
  computer with GPUs of two models, and vLLM has run on x86_64 alone.
- Windows Setup's install folder check ran in a silent install, with
  the folder in `/DIR`. Nobody has chosen a folder in Setup's own
  screens since the check came in.
- The release tests of `0.1.0-rc.9` ran the network between two
  computers connected direct, and no provider whose account had revoked
  its key. The network's own tests cover both, and its test over Tor
  runs every night.
- The approval card's change in `0.1.0-rc.9`, which shows a tool call's
  full arguments, ran in the page's JavaScript tests only.
- The release tests of `0.1.0-rc.9.1` ran no network between installed
  packages, no GPU session, no vLLM and no MCP through the official
  SDKs. Of their code only the network's libraries changed, libp2p
  0.57.1 and safelog 0.10.2, and the network's own tests ran on them in
  CI on Ubuntu, Windows and macOS.
- The release tests of `0.1.0-rc.10` ran the network with the direct
  transport alone, between AWS computers on one network: not through
  Tor between installed packages, and not behind a home router. Every
  receipt stayed held, waiting for its hour's leaf, so no receipt's
  check after its hour closed has run. Speech to text didn't run on
  Windows, which had no `ffmpeg.exe`. MLX ran on macOS 15.8.3 on an M1
  alone, and not on macOS 14. The 6529 chain's records were read, and
  none was written from an installed package. No GPU session, vLLM, MCP
  through the official SDKs or Claude Desktop ran, and the updates from
  releases before `0.1.0-rc.9.1` weren't run.
- The release tests of `0.1.0-rc.11` sent no paid request. The 6529
  chain ran rule version 12, which runs no channel operation, so no
  channel opened, and no voucher, claim or close reached the chain. The
  wallet they made held no $fake6529, so no claim, transfer or provider
  setup ran from an installed package, and the `[chain]` test wrote
  nothing to the chain. B's `[chain]` off check didn't run: the check's
  script needs Python 3.11's `tomllib`, and Ubuntu 22.04 has Python
  3.10. A's final log was lost when AWS reclaimed it after the network
  test. Read aloud and MLX weren't run again, and the Mac's test left
  out text to speech. The network ran with the direct transport alone,
  between AWS computers on one network.
