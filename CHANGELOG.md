# Changelog

Every change to 6529 AI that a user, a provider or a developer notices,
newest first. Versions follow Semantic Versioning from the first release.

## Unreleased: 0.1.0

6529 AI publishes release candidates for testing while 0.1.0 is in
development. The commits this page names through `0.1.0-rc.7` come from
the history before the public repository's first commit.

Changes for `0.1.0-rc.15`

- If 6529 AI cannot read a complete list of LoRA adapters, MCP servers or models from other companies, it keeps the saved files and pauses changes to the affected list.
- A failed switch between web search providers keeps the previous key. If a network change fails, the app keeps provider edits saved during the switch.
- When an app disconnects while 6529 AI is converting an Anthropic reply to the OpenAI format, 6529 AI closes the connection to Anthropic even if the reply has paused.
- On Linux, you can offer more computing capacity without disturbing the files that running sessions use. The sandbox helper now removes only session folders it created.

Changes for `0.1.0-rc.14`

- The web interface follows the browser language. Choose from 76 languages
  and regional variants, or return to the browser setting. The browser
  remembers your choice.
- Arabic, Hebrew, Persian and Urdu read from right to left. A beta notice
  appears when you use a language other than English.

Changes for `0.1.0-rc.13`

- 6529 AI uses [6529 Updater](https://github.com/6529-Collections/6529-updater)
  to check the size and SHA-256 of a package against the signed list.
  Before installing it, 6529 AI checks for active requests, models
  starting or downloading, virtual machines and hosting sessions.
- On Windows and Debian, when 6529 AI restores an earlier release, the
  updater tries to keep the checked installer for the next update.
  Keeping the file requires support for hard links.
- The Update screen shows support deadlines in UTC. If automatic
  recovery fails, reinstall by hand.
- In Chat, notes about tools and images sit above the message box.
- The service uses Arti 0.49. Its Tor directory cache and the local data
  store use the same SQLite library.
- The macOS build installs the pinned MLX wheels by version so that the
  app does not record the build folder in its Python packages.

Changes for `0.1.0-rc.12`

- `6529-ai-cli chain export provider|grant|model --account ADDRESS
  [--model NAME] [--out FILE]`, and `POST /ai/v1/chain/export`, write
  the transaction `chain draft` makes as a JSON file. A wallet that signs
  on another page, such as 6529.io's, posts it from there: the file holds
  the request the service sends the chain API's `POST /v1/draft`. A
  grant's file says when the grant lapses.
- Releases before `0.1.0-rc.12` accept a release list with only one
  signature. If the update fails, the updater cannot restore
  `0.1.0-rc.11`. Install the latest test release from
  [6529.io/ai](https://6529.io/ai).
- 6529 AI now requires both the ECDSA and the post-quantum ML-DSA-87
  signatures on the release list. It refuses a list dated more than
  five minutes ahead of this computer's clock. It also refuses a
  different list with the same sequence number.
- With `POST /ai/v1/chat-grants`, you can give an agent a `6529task_`
  key for one exact local chat request. You set how many times the
  agent can send that request and when the key expires.

The repository, for its public start:

- README.md opens with what 6529 AI runs and where, shows the chat page,
  and gives the newest release candidate's packages with where each
  ran, the limits, a diagram and a build from a fresh clone.
- CODE_OF_CONDUCT.md (the Contributor Covenant 2.1), REVIEWING.md (a
  reviewer's reading order), CLAUDE.md (which points to AGENTS.md), and
  `.github/CODEOWNERS` for the `6529seize-maintainers` team.
- CONTRIBUTING.md asks for a Developer Certificate of Origin sign-off on
  every commit, which GitHub's DCO app checks. It says how a change is
  merged: two rule sets on `main`, squash merges, and release tags that
  never move.
- SECURITY.md takes reports through GitHub's private vulnerability form
  or a direct message to the owner on 6529.io, and opens with a table of
  what 6529 AI protects, how, and where that stops.
- Issue forms in place of the Markdown templates, with blank issues off,
  and a pull request template with the security impact and the
  sign-off.
- CI: a docs and tools job with the new link check,
  `scripts/check_links.py`, and the writing check's new `--strict`. Also
  a release build from an empty cargo home, which fails on a git
  dependency. A nightly workflow runs a gVisor session as root, the Kubo
  tests and the Tor test, with Kubo and runsc from
  `scripts/fetch_pin.py`, which keeps a download only when it matches
  `pins/binaries.tsv`.
- docs/WRITING.md and `scripts/check_writing.py` follow 6529
  Provenance's versions. Three rules are new: present, then compare; do
  not answer objections nobody raised; no navigation prose. The check
  adds structural rules for openings, self-reference, defensive headings,
  slogans, pointer endings and negative closes, and opt-out comments that
  need a reason, with tests in `scripts/test_check_writing.py`. CI fails
  on the strict rules. Pages that opened by describing themselves, or
  called themselves "this page", say what the program does instead, and
  a bare release tag such as "rc.2" is a whole version.
- The release scripts name no 6529 resource. `sign-remote.sh` takes the
  signing repository, workflow, branch and AWS profile from
  `SIGNING_REPO`, `SIGNING_WORKFLOW`, `SIGNING_REF` and
  `SIGNING_PROFILE`, and `release.py sign-feed` needs
  `RELEASE_SIGNING_KEY` and `RELEASE_SIGNING_PROFILE` set. None of them
  has a default that names 6529's.

Today the code does this:

- One service, `6529-ai`, reads the machine and runs the offers that
  are on, behind one API on 127.0.0.1. Each offer turns on and off in the
  page, with no restart, and the choice outlasts a restart in
  `offers.json`. The config gives each offer's settings.
- Inference through llama.cpp, whisper.cpp and stable-diffusion.cpp,
  each a separate program the service starts and watches, with
  pass-through to closed model providers' APIs. The API is
  OpenAI-compatible: chat, completions, embeddings, images and speech to
  text.
- vLLM 0.34.0 for chat models in safetensors on Linux with NVIDIA GPUs,
  for many requests at once: `engine = "vllm"` in a catalog or a
  registry entry, over every GPU with tensor parallel, with prefix
  caching. It is opt-in: `sudo /opt/6529-ai/share/vllm-install.sh`, in
  the Linux CUDA packages, installs the wheels `pins/vllm.tsv` pins by
  SHA-256, about 4.2 GB, and adds it to the config. The fit check counts
  the part of each GPU vLLM takes.
- MLX 0.32.5 with mlx-lm 0.32.2 for chat models in MLX's format on a
  Mac with Apple silicon and macOS 14 or later: `engine = "mlx"` in a
  catalog or a registry entry, such as `qwen3-4b-mlx-4bit`. The Mac app
  carries it in `engines/mlx`, a Python runtime with the wheels
  `pins/mlx.tsv` pins by SHA-256, and its disk image grew from 101 MB
  in `0.1.0-rc.9.1` to 264 MB in `0.1.0-rc.10`. `serve.py` puts a key, a check of each request and a context
  its requests share in front of mlx-lm's server. The fit check counts
  twice its cache for the context. Windows, Linux and macOS 13 refuse an
  MLX model before anything is fetched. On an M1 one chat wrote 22.2
  tokens a second on MLX and 22.5 on llama.cpp, and 4 at once with
  `max_tokens` 24% more on MLX, so the page's short list keeps
  `qwen3-4b-gguf`.
- Closed models with your own key, for this computer alone. Settings,
  Models from other companies, adds OpenAI, Anthropic, Google or another
  OpenAI-compatible API after one request for its model list accepts
  the key. The key is kept in `keys/upstream-<id>.key`, 0600 on Unix and
  under the data folder's ACL on Windows, and the page never shows it
  again. The chosen models appear in Chat and `/v1/models` as
  `openai/gpt-4o (OpenAI)` and the like, stream, and answer to app keys
  that name them. Anthropic's API gets its own Messages shape, tools
  and tool calls included, and the other companies get tools as sent.
- MCP both ways, off until turned on. Apps on this computer, such as
  Claude Desktop and Claude Code, use the chat page's tools at `/mcp`
  with an app key made with the new `mcp` scope, over MCP 2026-07-28 or
  the 2025 versions. A write, a delete or a run of code waits for the
  person's yes in the page, unless they let that key's calls of that
  tool run from then on. `6529-ai-cli mcp` carries a stdio client's
  messages there. Chat adds the person's own MCP servers by address or
  as a command, and asks before each of their tools' calls unless the
  person said it needn't.
  Requests
  go from this computer straight to the company, not through Tor, and
  the 6529 AI network never offers these models
  (docs/install/closed-models.md). The service reads each company's
  model list about a minute after it starts and then about once a day,
  at a random minute. Settings counts the models a company added since
  Choose models was last opened, and marks a chosen model the company no
  longer lists, in Settings and in Chat, without unchoosing it.
- **A release list needs 6529's post-quantum co-signature**
  (docs/updates.md, section 3.5). From `0.1.0-rc.12` on, the service,
  the updater and `6529-ai-cli update check --feed` take a list only
  when its ML-DSA-87 co-signature by 6529's key verifies beside its ECDSA
  signature. Any other list is refused, and the Update screen says why;
  6529 AI keeps working. `0.1.0-rc.11` checks the co-signature and logs
  what it found. `release.py` co-signs each list with a key in AWS KMS
  and publishes none without it, and lists a test-feed build's packages
  only on the end-to-end tests' channel.
- **Your own LoRAs for images.** Signed in, the Image screen adds a
  LoRA as a `.safetensors` file of at most 1 GiB. The service keeps it
  by its SHA-256 in `loras/` in the data folder, and the screen lists,
  renames and deletes them. Its picker shows the LoRAs of the chosen
  model's base family, such as SDXL for `sdxl-base-1.0` and
  `illustrious-xl-v2.0`, with a strength slider.
  `/v1/images/generations` takes them in `x6529.lora`. The service
  refuses any file that isn't safetensors with LoRA tensors, and an
  image prompt that names a LoRA in sd-server's `<sd_cpp_extra_args>`,
  from every surface and from the network. LoRAs never reach the network
  or a gateway's callers (docs/install/loras.md).
- **Your own PyTorch image model.** A catalog model with `engine =
  "pytorch"` runs its own Python code, one file that defines
  `sample(seed, n, steps, files)`, in a session of the VM offer whose
  policy allows no host. The session boots the image
  `[engines] pytorch_image` names, starts from a checkpoint of the
  model's files, and takes one session's memory, which the fit check
  counts. `/v1/images/generations` takes `seed`, `steps` and `n` for it,
  and the Image screen shows Seed and Steps in place of the description.
  A catalog file can leave out its URL when it is in the model's folder
  already. Built for image models that take no prompt, and tested on
  Linux in gVisor (docs/install/pytorch-models.md). A run past
  `pytorch_timeout_secs` is stopped inside its session, the session is
  ended, and the request gets HTTP 504 with `timeout`.
- **App keys can no longer create sessions whose IDs start with `pt-`.**
  Those IDs are kept for pytorch models' sessions, and another computer
  can't create one either. A start that names one gets HTTP 400.
- **Tools in Chat.** Models in the signed-in chat page can read web
  pages, and search the web at Brave Search or Tavily with the person's
  own key. They can work with the files in a folder the person picks
  for a chat. They can also run Python or shell code in a session of the
  chat's own. Settings,
  Tools in Chat, turns each on. Every write, delete and run waits for
  the person's yes and shows the change or the code first, and so does
  every page read in a chat with a folder. A path that leads out of the
  folder, through `..` or a link, or into the data folder, is refused. A
  chat's session reaches only the hosts Settings lists, and stops after
  15 minutes without a run. The page runs the loop: it shows each call as a card, sends one request to
  `/ai/v1/tools/` for each, gives the result back, and stops after 10
  replies with calls or at Stop. Pages are read through a proxy of the
  tools' own, with the internet access proxy's code: it refuses
  non-public addresses and records each request's host, path and status
  in `tools/egress/`. A result reaches the model quoted between two
  markers with a random tag, under a line that names its source and
  calls it data. Apps on `/v1` keep sending their own tools, and the
  service runs none of them (docs/install/tools.md). The model list
  marks models known to call tools well with "uses tools", from a
  catalog's `tools` capability, and Chat warns when a model under 8
  billion parameters gets tools. With tools, a reply from a local or
  network model stops at a quarter of its context, at most 8,192
  tokens, and one cut there says so and can go on. On Linux the
  packages make `/var/lib/6529-ai-folders` for the group
  `6529-ai-folders`: the one place outside the data folder where the
  unit lets the service write. The install adds the user who ran `sudo`
  to the group, the folder box offers the place first, and purge keeps
  it while it holds files.
- A chat page at `/`: chat with streaming, images and speech, in plain
  HTML, CSS and JavaScript modules built into the binary, with the 6529
  validator's stylesheet and fonts. Signed in, its Provider and Keys
  screens show the machine and its offers, turn each offer on and off,
  and manage keys, sessions, IPFS pins and internet access.
- **A first run on the page.** Provider's Start section shows what this
  computer can run, and up to five registry models that fit, each with
  Fetch and serve. It offers three ways to take part in the network, says
  what each sends where, and links the account that serving needs. The network starts, stops
  and changes from the page, kept in `network.json`; the territory is set
  under Machine, kept in `territory.json`. Serving a registry model this
  install has no engine for answers HTTP 409. The user guide is in
  docs/install/.
- Sign-in by one-time link, the 6529 validator's design. The service
  writes a link to `run/login-url` at start, and `6529-ai-cli open`
  prints a fresh one and opens it. The page then works with a session
  cookie and a CSRF token. The page doesn't take or keep the owner
  token: it keeps app keys only.
- The provider is a 6529 account. Each computer makes an Ed25519
  serving key, and the account's wallet links it in the page with the
  validator's signing flow. The wallet signs an EIP-712 authorization
  named "6529 AI", which the page checks before and the service after.
  It names one network by its NETWORK_ID, in a `networkId` field the
  wallet shows, and each key's proof signs that ID too, so an
  authorization signed for one network counts on no other. Keys adds a
  computer by its join code, made on the same network, stops a lost
  computer's key, or stops every key. The signed authorization stays in
  `account/` in the data folder, and the network carries it in this
  computer's provider document while it serves there. One kept there for
  another network, or signed before authorizations named one, serves
  nowhere: Keys and the log say to sign it again for this network. The
  code is the validator's, copied with the changes
  `crates/ai-keys/copied.tsv` and `crates/ai-web/copied.tsv` list.
- Keys: an owner token, app keys limited by model, days and origin, and
  API keys in gateway mode. A web page on an origin a key lists can use
  that key: the service answers the browser's cross-origin check.
- **Metrics for Prometheus.** `GET /metrics` on the local port, off
  until `[metrics] enabled` turns it on, for the owner token or an app
  key with the new `metrics` scope: requests and errors by route and
  model, requests in flight, time to first token and tokens a second as
  histograms, engine memory, the fit check's free room, sessions and the
  egress proxy's bytes. `6529-ai-cli keys create NAME --metrics` makes a
  key for a scraper that uses no model. `deploy/metrics/` has a scrape
  config and a Grafana dashboard.
- **A benchmark.** `6529-ai-cli bench` runs a fixed suite against the
  service: chat at 1, 8 and 32 streams, an image, a minute of audio,
  sessions started and woken, and the fit check's verdicts. It writes one
  JSON file per run, and `bench table` prints such files as tables.
  docs/benchmarks.md has the results on AWS machines.
- Model downloads from pinned URLs, kept only when size and SHA-256
  match. Files of 1 GiB or more download over eight range requests at
  once, or the number `download_connections` sets from 1 to 64, and
  resume after a restart.
- Before llama-server starts, the service reads the header of each GGUF
  file it loads and checks the tensors against the type sizes of the
  pinned llama.cpp, b12110. It refuses a file whose tensors overlap,
  leave a gap, or leave more than the alignment's padding at its end. It
  also refuses a type ID b12110 doesn't read, and a split model whose
  `split.count`, `split.no` or file names disagree with its files. The
  refusal names the file, the tensor and its type, on the page and in
  the log. A 9-shard GGUF used to load and answer in gibberish. A fork of
  llama.cpp had written its type 43 as MXFP8, 33 bytes for each 32
  values, and b12110 reads type 43 as F8_E4M3, 1 byte a value. A type ID
  of the same size and another meaning still passes. `6529-ai-cli gguf
  check FILE [--size BYTES]` runs the same check on one file with no
  service, or on its header alone with `--size` the whole file's length.
- VM and hosting sessions in gVisor, or in Firecracker microVMs where
  the machine has KVM, with checkpoints, on a private address range the
  service picks clear of the host's own network.
- Firecracker sessions run end to end. `ai6529-init` (`crates/ai-guest`)
  is the guest's init and agent. It holds the image under an overlay in
  memory and keeps the session's processes in a cgroup at the process
  limit. It runs the host's commands over vsock, writes checkpoints in
  the same format as gVisor's, and powers the VM off. `deploy/guest/build.sh`
  builds the guest kernel, Linux 6.18.63, and a Debian 13 image from the
  inputs pinned in `pins/guest.tsv`, and two builds give the same bytes.
  Firecracker 1.18.0 is pinned in `pins/binaries.tsv`. The probe suggests
  Firecracker where KVM is usable, and the Provider screen shows which
  isolation each session runs in. `deploy/aws/firecracker-test.toml`
  runs the AWS test on a bare-metal instance.
- Sessions on a Mac. Each VM or hosting session is a Linux VM of its own
  on Apple's Virtualization framework, run by the VM runner `6529-ai-vm`,
  a Swift program in the app signed with the framework's entitlement. The
  VM has no network device. The guest's connections to the proxy cross
  its vsock to the service, which hands each to the proxy as that
  session's, so its lists and records work as on Linux. The guest formats
  its own workspace and unpacks a restored checkpoint itself.
  `deploy/guest/build.sh` builds the 64-bit ARM kernel and image, pinned
  in `pins/guest.tsv`, which the app downloads as the Linux guest (below).
  The probe suggests VMs and hosting on a Mac, and the page's
  Sessions section runs there. A session gets whole cores, its limit
  rounded down. On an EC2 Mac with an M1, a session started in under a
  second.
- Each session offer states its isolation, numbered as the
  specification's offer field: 1 Firecracker, 2 gVisor, 3 Apple's
  Virtualization framework. The session record carries it, a provider
  document gives it for its `vm` and `hosting` offers, and Other
  providers says what each provider's sessions run in. A computer from
  before this refuses a document that carries the field.
- A session's direct connection fails at once, in gVisor as in
  Firecracker. On a host that doesn't forward packets, the kernel used to
  drop a session's packet for the internet without a reply, so a tool
  that skipped the proxy hung until its own timeout. The firewall now
  sends every such packet to the proxy's address, where it is rejected.
- A Firecracker session's cgroup works on a stock Ubuntu host. Its
  plan now turns on the cpu controller at the cgroup root, which systemd
  leaves off unless a unit uses it.
- Firecracker sessions with no network device. With `firecracker_vsock =
  true` in the VM or hosting offer's config, a Firecracker VM reaches the
  internet access proxy over vsock, as on a Mac, and the host gets no tap
  device for it. It works without the sandbox helper only.
- Sleeping sessions, for this computer's own sessions in Firecracker and
  gVisor. `POST /ai/v1/vm/sessions/{id}/sleep` saves a session's memory,
  its VM or sandbox state and its workspace on this computer's disk, and
  `POST .../wake` runs its processes on from where they stopped, once
  for each sleep. A start's `sleep` policy lets the service put it to
  sleep at its time limit, when idle, and when the computer runs short of
  memory; a call on it wakes it. Sleeping sessions outlast restarts of
  the service and of the sandbox helper, and the page shows them with a
  Wake button. A VM's main process now runs detached from the agent's
  connections, so the guest image needs this release's `ai6529-init` to
  sleep. The sandbox helper's protocol is version 2. Not built: sleeping
  sessions from the network, copies on IPFS, waking on another provider,
  a Mac's and Windows' sessions (docs/sleeping-sessions.md).
- A GPU for a gVisor session on Linux. `local = true` in
  `[offers.vm.gpu]` or `[offers.hosting.gpu]` lets this computer's own
  sessions ask for a whole NVIDIA GPU with `gpu` in their start.
  `network = true` lets sessions from the network ask too. Both are off
  unless set. The session gets the GPU's device files and the driver's
  libraries through gVisor's nvproxy, and a session without one gets
  neither. The offer's start checks the driver against `runsc nvproxy
  list-supported-drivers` and fails with the driver's version and the
  list when it isn't there. Each GPU is one session's at a time, its
  memory counts against the models in the fit check, and a session with
  one can't sleep. The page's Sessions section offers a free GPU, shows
  each session's, and lists the GPUs with who holds them. MIG is not
  supported, since gVisor's nvproxy refuses it. The sandbox helper's
  `Hello` names the GPUs it gives each offer. Every engine counts GPUs in
  PCI bus order, as nvidia-smi does, so on a computer with GPUs of two
  models an index in `[[serve]] gpus` and a session's GPU name the same
  card. In the service and in the sandbox helper, the VM and hosting
  offers share one map of which session holds each GPU.
- Firecracker sessions start from templates. The first session of an
  image and shape boots, and has a snapshot of an idle guest made in
  `host/sessions/.templates/`. Later ones load it. The guest's agent then
  adopts it for the session: the host's clock and randomness, a reseed, a
  new machine ID, and the session's name, address, workspace and process
  limit. A guest whose reseed, machine ID or host name doesn't take
  refuses the session, which boots, and the host starts no more sessions
  from that template until it starts again. Only sessions in the offer's own limits start from one, and
  the host keeps at most 8. `firecracker_snapshots = false` turns it
  off, and `firecracker_warm_pool` keeps up to 16 restored, paused
  guests ready.
  The guest image needs this release's `ai6529-init`; an older one boots
  as before. The agent protocol is version 3.
- Firecracker under its jailer. Each VM's Firecracker runs in a chroot,
  as a user of its own, in a cgroup at the session's limits and a PID
  namespace of its own. `firecracker_jailer` is `required` by default
  for an offer that the config file makes on the network and
  `if-possible` otherwise, and the Provider page says when sessions run
  without it. Without it, sessions from the network run only when the
  config says `if-possible` itself.
- Suspend and resume. A session that waits can give up its sandbox:
  `POST /ai/v1/vm/sessions/{id}/suspend` stops it, saves its workspace as
  a checkpoint, frees the sandbox and keeps a record in
  `host/suspended/`. While the IPFS offer runs, every checkpoint is also
  added to Kubo and pinned within `storage_gb`, and its record carries
  the CID beside the SHA-256. A session resumes from the checkpoint's
  SHA-256 on this host, or from its CID on any host with IPFS. The tar
  must match the SHA-256 before anything unpacks. The Provider screen's
  Sessions section suspends, lists, resumes and forgets sessions.
  Changes for callers: `restoreFrom` is now `{"sha256", "cid"}`, where it
  was a SHA-256 string; `POST .../checkpoint` answers with the
  checkpoint's record, in place of its local path; a session record's
  `restored_from` is an object. A restore now refuses the whole tar for a
  hard link, a device, a pipe, an absolute path or an entry under a
  symlink, and drops setuid and setgid bits. It used to skip the first
  three, and unpack an absolute path inside the workspace.
- A menu bar icon on a Mac and a tray icon on Windows. Each shows whether
  the service runs and which models it serves, and has Open page, Stop
  6529 AI or Start 6529 AI, the update news, and Quit menu, which ends
  the icon alone. Neither Stop nor Start needs an administrator. On a Mac
  they boot the person's LaunchAgent out and load it again. On Windows,
  Start runs the task `\6529 AI\Service`. Stop runs the new task
  `\6529 AI\Stop` as SYSTEM, which ends the service and its engines. For
  an administrator's account Windows starts the service with the
  administrators' rights, and the person's own programs can't end that
  first process. The installer lets the person run both tasks. The new commands
  `6529-ai-cli stop`, `start` and `service` do the same in a terminal,
  and on Linux name the systemctl commands. The icon starts at login,
  from the LaunchAgent `io.6529.ai.menu` or the task `\6529 AI\Tray`.
  The Mac app's own program, `6529-ai-app menu`, shows it, so the Mac
  needs no new program to sign. Windows gains `bin\6529-ai-tray.exe`,
  with Tauri's tray-icon and tao, which 6529's signing workflow must
  accept too. The Start menu's 6529 AI now runs `6529-ai-tray.exe open`,
  which also shows the icon again after Quit menu. Settings, About says
  how to stop 6529 AI on each system. Tested on an EC2 Mac and on
  Windows Server 2025, where a script clicked every menu item.
- On Windows the service no longer runs with an administrator's full
  token. Task Scheduler gives the service's task, which runs whether the
  person is logged on or not, an administrator's full token at any run
  level. `0.1.0-rc.4`'s service ran at high integrity with the
  Administrators group enabled. `6529-ai.exe`, started with a full token,
  now starts itself again with a normal user's token, through the
  deelevate crate, and waits. That copy, at medium integrity with the
  Administrators group for deny only, runs the service, and the engines,
  Kubo and OpenVMM inherit its token. The task and the installer don't
  change for it, so the updater's install over `0.1.0-rc.4` lowers the
  service too. Its limits are UAC's, as SECURITY.md says.
- A standard account can install 6529 AI, with an administrator's name
  and password at Windows' prompt. Setup asks Windows which account
  opened it and sets the service, the tray icon and the data folder up
  for that account. Only an administrator's account can register a task
  that runs whether it is signed in or not, and only for itself. A
  standard account's service therefore runs from its sign-in to its
  sign-out, through `6529-ai-tray.exe service`,
  which shows no window. After a restart it waits for that sign-in.
- The Linux guest is a download of its own. Sessions boot its kernel and
  Debian image on a Mac, on Windows, and with Firecracker on x86_64 Linux
  and no kernel in the config. No package carries it, so the packages
  hold only code under the Apache License 2.0 and the separate programs
  NOTICE lists. 6529 publishes one zstd-compressed archive for each
  processor on IPFS, 75.2 MB for x86_64 and 74.6 MB for arm64. Beside
  them in one folder is their source, 561 MB in all: the kernel's, each
  of the 85 Debian source packages from the pinned snapshot, the configs
  and the build scripts. `pins/guest.tsv` gives each archive's SHA-256, size and
  CID, and the build takes them in. The first time sessions are turned
  on, the Provider screen asks "Download the Linux guest?", with the
  size, the license and a link to the source. The service then fetches
  the archive by CID, through Kubo or the registry's gateways, resuming a
  broken download, and keeps it only when its SHA-256 matches. It
  unpacks it into `guest/` in the data folder, each file checked against
  its own pin. A failed download fails the offer with the reason, and
  its row offers Try again. A build that pins another guest fetches it at
  the next start and deletes the old one. `GET` and `POST /ai/v1/guest`
  and `guest` in `GET /ai/v1/offers` give its state.
  `deploy/guest/source.sh` puts the folder together,
  `deploy/guest/publish.sh` pins it on 6529's IPFS origin, and
  `release.py guest-check` and `guest-served` check it.
  [docs/guest-notices.md](docs/guest-notices.md) lists its parts and
  their licenses.
- Sessions on Windows, each in a Linux VM of its own. OpenVMM,
  Microsoft's virtual machine monitor, runs each session's VM on Windows
  Hypervisor Platform, as the service's own user, with no administrator
  rights. It boots the Firecracker kernel and image, with no network
  device: the guest agent and the guest's proxy connections cross vsock,
  through AF_UNIX sockets in the data folder. A session gets whole cores,
  its CPU limit rounded down. The offer states isolation 5. The installer
  carries `openvmm.exe`, built from OpenVMM's pinned source offline. Its
  new task turns on Windows Hypervisor Platform and asks
  for a restart; a silent install does that only with `/SESSIONS=1`, so
  the updater never does. The probe suggests sessions on Windows when
  Windows Hypervisor Platform is on, and the offer says what is missing
  when it isn't. On a system with no backend the offers say "Sandboxes run
  on Linux, macOS and Windows; this system runs none." Signing
  needs 6529's signing workflow to sign `bin\openvmm.exe` too. Tested on
  Windows Server 2025 under AWS's nested virtualization; nobody has run
  it on Windows 10 or 11 yet.
- Sessions on your own Linux computer, from the page. The Linux
  packages carry gVisor's runsc 20261109.0 and four of its helpers, 75 MB
  unpacked, and the sandbox helper,
  `6529-ai-sandbox.service`. The helper runs as root with ten
  capabilities, is off until `sudo systemctl enable --now
  6529-ai-sandbox`, and takes a fixed set of requests on a socket that
  only root and the service's group reach. It checks each request
  against its own config and builds every command itself. The service
  still runs as `ai6529`, with no capability. The page's Sessions section
  makes a session from an image, with cores, memory, disk and a time
  limit. It runs one command at a time in the session and shows the
  output, and saves, suspends, resumes and forgets it. `this-computer`, an image of
  the computer's own programs, read-only, needs no download.
  `GET /ai/v1/vm/images` lists the images with their digests. A session
  started on this computer reaches no host until its list names one. The
  Internet access section changes that list while the session runs,
  gives it the credential routes of this computer's owner, and shows its
  connection log.
  An app key made with `sessions` does the same through the API, for the
  sessions it started. On a Mac and on Windows the sections and the API
  give one reason: "Sandboxes run on Linux in this release; Macs and
  Windows get them in a later release." Firecracker stays out of the packages: its pins
  are for x86_64 only, its guest image is 428 MB, and it runs without its
  jailer. Changes for callers: a session started through this computer's
  API with no `allow` in its policy reaches no host, where it reached
  every host the provider's policy allowed; `["*"]` asks for that. A
  session's view has `policy`, `routes`, `timeLimitSecs`, `endsMs` and
  `appKey`, and `POST /ai/v1/keys` takes `sessions`. A Mac turns no VM or
  hosting offer on, whatever its config says.
- Internet access for sessions through an egress proxy that applies
  the requester's policy and the provider's limits, and records every
  connection in a hash-chained log.
- Credential routes: the egress proxy adds a provider's secret, such
  as a code host's token, to a session's requests to an outside HTTPS
  API, so the session doesn't need it. A route is added in the page or
  with `POST /ai/v1/egress/routes`, given to issued proxy credentials by
  name, and recorded without its secret. The secrets live in
  `secrets/egress-routes.json` in the data folder. SECURITY.md lists
  what a route doesn't stop.
- TLS recording: with `record_tls` in a session's policy, the egress
  proxy makes a certificate authority for that session and ends the
  session's TLS with it. It opens its own TLS to the site, and records
  each HTTPS request as it records plain HTTP. A credential route also
  serves HTTPS to its host. A site that pins its certificate or wants a
  client certificate is refused or tunneled, as `tls_unrecordable` says,
  and the record says why. A gVisor session gets the authority in its
  trust store, and issued credentials carry its certificate in `tlsCa`.
  The provider's `allow_tls_recording = false` turns the mode off.
  Changes for callers: `ai_egress::Egress::register` returns a
  `RegisterError`, and a policy has `record_tls`, `tls_passthrough` and
  `tls_unrecordable`, which the page's types now require.
- IPFS through Kubo: pins by CID within size limits, and proofs of
  holding.
- An interim model registry on IPFS, until the chain carries
  registry entries. `[registry]` in the config names an index by its CID,
  the IPFS gateways to try and the Kubo peers to dial. The index names
  each model's manifest by CID and SHA-256, and the manifest pins each
  file by CID, SHA-256 and size. The service checks each of them against
  the one before, so a gateway can't change what it serves. A
  manifest's `args` can pass only the flags on its engine's list in the
  specification's section 3.2, such as `--steps` for
  stable-diffusion.cpp. So a manifest can't move an engine off loopback,
  change its key, files or load format, or start vLLM with
  `--trust-remote-code`. A `[[serve]]`
  entry the catalog lacks is a registry model and needs no URLs, and the
  catalog is now optional. Files come through Kubo while the IPFS offer
  runs, resumed at an offset and pinned within `storage_gb`; otherwise
  through the gateways, with range requests from 64 MiB and resume. A
  fetch waits for a Kubo that is still starting. It dials the peers
  again when a dial failed and before each file, and goes to the
  gateways when Kubo finds no copy of a file's first block in 30
  seconds. New routes:
  `GET /ai/v1/registry`, `GET /ai/v1/registry/{name}`, and `POST` to
  `.../fetch` and `.../serve`. The Provider screen's Models section and
  `6529-ai-cli registry` list, fetch, serve and stop serving registry
  models, and the choice is kept in `served.json`. `6529-ai-cli registry
  build` makes the manifests and the index from a pins table and a
  metadata file per entry. Several entries can share one folder, one
  per quantization or format, and a file can name its own source
  repository, or none. `pins/ipfs.tsv` lists every file 6529's IPFS
  origin pinned: 2,541 files of 229 models, 11.02 TB, and 5 files
  of 3 models whose gated repositories refused their weights. 60 of the
  files are GGUF and whisper.cpp files that the scripts in
  `deploy/ipfs/convert/` made on the origin from 26 of the safetensors
  models. `pins/registry/` holds 297 entries built from them, each with
  its license's conditions, and the origin holds that index and its
  manifests. The index's CID is
  `bafkreihfslqulryjjhbk6krjfmfglsumssnyao3gw6bz5n6m6pkdpfumwy`. A
  manifest's file role can be `extra`, for a file of no other role, and
  the manifest of converted files names the conversion: the tool, its
  commit, the command and the inputs by SHA-256. Each input is a file
  the origin pins. Every GGUF file of the index passed the GGUF layout
  check.
- **DeepSeek V4.1 Flash is back in the registry**, as
  `deepseek-v4.1-flash-q6k-engram`. unsloth's eighth shard stores the
  model's engram table in a type that mainline llama.cpp reads wrong, so
  its replies were nonsense, and the layout check refuses that shard.
  The new entry has unsloth's other eight shards, and an eighth that
  `deploy/ipfs/convert/set-split.py` made from unsloth's Q6_K copy of the
  same table by setting its split keys to shard 8 of 9. The program
  streamed the 161 GB file from Hugging Face into the origin's Kubo with
  nothing on disk. `pins/registry/left-out.tsv` keeps the old folder,
  `deepseek-v4.1-flash`, out. `registry-deepseek-h100x8.toml` serves the
  entry on 8 GPUs of 80 GB or more. On a p5en.48xlarge, 8 H200 GPUs, the
  service fetched its 459 GB through the origin's gateway in 20 minutes.
  The model then answered arithmetic, a capital, a translation and a
  code task right, at about 64 tokens a second.
- Registry files pass from provider to provider over IPFS. While the
  IPFS offer runs, a registry file from a gateway, or on disk already,
  goes into Kubo. It is pinned within `storage_gb`, in a task after the
  fetch. Kubo first hashes it with `only-hash` and the layout the index's
  `cidProfile` names, so a file whose CID differs from the manifest's
  never enters Kubo, and the fetch's status says why. The file goes in
  by reference through Kubo's filestore, so it takes its size on disk
  once, or as a copy with the new `filestore = false` in
  `[offers.ipfs]`. A provider document that names `ipfs` gives Kubo's addresses
  in the new field `ipfsAddrs`. A registry fetch has Kubo dial them,
  beside `[registry] peers` and all at once, before it tries a gateway. A
  computer without this change refuses a document that carries
  `ipfsAddrs`. launch.sh lets Kubo's port in from `NETWORK_CIDR` for a
  config with IPFS on, and bootstrap.sh fetches Kubo from its GitHub
  release before dist.ipfs.tech, which timed out from AWS. None of this
  has run on AWS yet.
- Kubo's RPC API takes a secret. The first time the service sets
  Kubo up, it draws 32 random bytes and keeps them in
  `keys/kubo-api.secret`, 0600 on Unix. It writes them into Kubo's
  `API.Authorizations` as the only entry, and sends them on every call,
  so Kubo refuses a call without them with HTTP 403. After each start the
  service checks that Kubo refuses such a call, and stops a Kubo that
  answers it. Kubo's config, which holds Kubo's private key and now the
  secret, is written 0600 on Unix; the service used to rewrite it with
  the default mode. The smoke test reads the secret, and checks the
  refusal. With the secret in place, Kubo's filestore is on by default.
  SECURITY.md says what that lets a caller of Kubo's RPC API read.
- **IPFS keeps and shares the models you download.** The page's IPFS
  section says what turning IPFS on does and exposes before it happens.
  On, the registry models on the computer go into Kubo within the
  storage limit, those fetched while IPFS was off included, one model
  whole or not at all. Kubo announces them in the public DHT, so another
  computer fetching the same model gets it from this one. The section
  lists the models in IPFS with the room they take and leave, shows
  Kubo's peers, addresses and traffic, and changes the limit and
  announcing. Remove takes a model out and has Kubo collect garbage. The
  page keeps its settings in the new `ipfs.json`, and no longer offers
  proofs of holding, whose route stays. A sharing computer pins the
  index and the model's manifest too, for peers with no gateway. Kubo
  runs as a DHT client, with AutoTLS off, 20 to 40 connections, 1 GB for
  libp2p, and only pins' roots announced. Without named addresses,
  announcing also uses a public relay and hole punching. The Windows
  installer lets Kubo through Windows Defender Firewall. On AWS, a
  computer with no gateway got a 639 MB model in 8 seconds from another,
  whose security group let nothing in. docs/install/ipfs.md has the rest.
- The GPU registry configs run the IPFS offer.
  `registry-one-gpu.toml`, `registry-h100x8.toml` and
  `registry-a100x8.toml` fetch their models through Kubo and pin them,
  within a `storage_gb` of 40, 250 and 80. They offer `ipfs` on the
  network, so launch.sh opens Kubo's port for them. None of this has run
  on AWS yet.
- A license's territories are checked. The new `territory` in the
  config names the countries the computer runs in, as ISO 3166-1 alpha-2
  codes. An excluded `EU` covers the member states and the Union's parts
  with codes of their own, such as `RE` and `AX`. An excluded `US`
  covers its territories with codes of their own, such as `PR` and `GU`.
  An excluded `GB` covers Gibraltar and the Crown Dependencies.
  Where a registry model's license excludes one of them from
  pinning, its files stay out of Kubo: they come from the gateways, and
  pins earlier runs took for it are dropped. They are also dropped when
  Kubo starts, and when the page sets the territory, including pins a
  fetch or an add under way takes then. With a territory stated, a
  model whose license can't be read loses its pins too. A pin Kubo fails
  to drop stays on the pin list, so the next pass tries it again. Where
  it excludes one from serving, the network doesn't offer it. The log
  says why, and the Models section shows it, from the new `territory`
  field of
  `GET /ai/v1/registry`. With no `territory`, both go ahead with a
  warning. A manifest must now list `territories` exactly when its
  conditions set bit 8, with real country codes.
- Downloads also take plain HTTP to this machine's loopback, for a
  local gateway, and try a file's mirrors in turn when one fails or
  sends wrong bytes. A file kept beside the weights, such as a license,
  takes the role `extra`, which no engine flag gets.
- The 6529 AI network, without the chain. With `[network]` on, the
  service runs its own libp2p host on a named network, through Tor or
  over direct QUIC and TCP, as the next entry says. Providers offer the
  models `offer` lists,
  from the catalog or the registry and of any modality, or every model
  they serve with `["*"]`, once the account's authorization lists the
  computer's serving key. A registry model's ID on the network is its
  manifest's SHA-256, so every provider that serves it offers one model.
  Providers sign a provider document and an offer per model, and hand
  them to computers that ask. A request for a model this computer
  doesn't serve goes to a provider its `providers` lists that offers it. That holds on every `/v1` route: chat with its
  tool calls, completions, embeddings, images and speech to text, whose
  audio goes up after the provider accepts. Each comes back with the
  provider's signed receipt. A provider that refuses, stalls or drops off
  hands the request to the next one, up to 3 providers and 30 seconds. A
  stream goes on from the reply so far, unless it holds a tool call; a
  whole reply, such as an image, starts again. Requests are free; a
  provider limits whom it serves with allowlists and denylists of
  accounts and peers, and how much with limits on requests at once and a
  minute. `/v1/models` lists the network's models with their modality
  and how many providers offer each. The Provider screen has a Network
  section, and chat marks network models. The new crate `ai-net` runs
  it. `deny.toml` ignores RUSTSEC-2024-0436 (paste, a build-time macro crate
  in libp2p's tree) and requires libp2p-gossipsub 0.50.1 or later.
- Tor on the network, by default at home. `transport` in
  `[network]` is `tor` unless set in local mode, `direct` in gateway
  mode, and `direct` in every AWS config. On `tor`, the service runs
  Arti 0.47.0, Tor's client in Rust, with its state in `tor/` in the data
  folder. A computer that offers anything publishes an onion service,
  with full vanguards, and its provider document gives its onion address
  alone. Requests go to providers' onion addresses through Tor, each
  provider in its own isolation group. Over Tor, failover moves only
  among providers with a connection up. Nothing on the network connects
  outside Tor unless `allow_direct` lets a requester dial a provider
  that gives no onion address. `both` gives an onion address and direct
  ones. A config on `tor` that names `listen` or `announce`, or lists a
  provider whose contact gives no onion address, is refused. The Network section and `6529-ai-cli
  network` say which transport runs and what peers see. The Tor
  transport, the onion service and onion addresses are the validator's,
  recorded in `crates/ai-net/copied.tsv`, and so is the patched
  saturating-time under `crates/ai-net/vendor/`, without which Arti
  never connects on Windows. `ai-store` moves to rusqlite 0.40.2, the
  version Arti takes. `deny.toml` ignores RUSTSEC-2026-0459 (SQLite's
  `-wal` read, in that version's bundled SQLite) and RUSTSEC-2023-0071
  (rsa, under Arti's keys). It allows BSD-2-Clause, CC0-1.0 and MPL-2.0
  for Arti's tree.
- Identify asks each connected peer again every 30 seconds, and the log
  says when a request got no answer. Neither side serves the other's
  requests until identify answers, and with libp2p's own interval of 5
  minutes a connection whose first request got no answer, as a new Tor
  connection's can, sat unused that long. `Timing::identify` sets the
  interval.
- With no other provider left to try, a requester waits up to 120 s for
  a provider's `accepted`, as it waits for the first token. It gave up
  after 3 s, and over a Tor circuit whose round trip took 4 to 10 s every
  request to the one listed provider failed, though the provider served
  most of them.
- `6529-ai-cli network` says to turn the network on in the page, under
  Provider, Start, when the page can; the config's `enabled` decides only
  until the page makes a choice.
- Sessions, proofs of holding and egress tunnels on the network. A
  provider lists in `[network] offers` which of `vm`, `hosting`, `ipfs`
  and `internet-access` it makes on the network. Its provider document
  names those that run. Three protocols run between computers,
  under the provider's lists and limits:
  - `/6529/ai/1/session` carries the local API's session calls, and a
    stream to a session's port. `POST /ai/v1/network/sessions` and the
    routes under it start and use sessions on other providers, and a
    session's port can be forwarded to this computer's loopback. Each
    session has its own secret, which the requester draws and keeps in
    `keys/sessions.json`. Every call carries the signature of the key the
    secret makes, over the call, its nonce and both peer IDs, and the
    provider keeps only the session's ID, a hash of that key. The
    requester reaches its sessions after the service starts again under a
    new peer ID. It proves its account only when the provider's document
    asks, and a session started with that proof is tied to the account. The
    provider's Sessions section says who each session runs for. Session
    IDs on the network are now `n-` and 32 hex digits. A provider without
    this change closes the stream on a request that carries session
    proofs.
  - `/6529/ai/1/hold` carries the challenge of the specification's
    section 1.4, and
    `POST /ai/v1/network/hold` checks another provider's pin: each block
    must be the one the seed chose and hash to its CID. The provider
    sends the DAG's nodes after the answer for a requester that hasn't
    checked that root before. The page's new Other providers section
    sends it.
  - `/6529/ai/1/egress`: a session whose policy names `egress_provider`
    sends its connections through that provider's proxy, so that
    provider's address is the one sites see. The VM host's proxy stays
    the first hop and records each request; the other proxy records each
    connection, and the session's record keeps the head of its records.
  The provider document's `offers` now takes the four offers beside
  inference, which a computer without this change refuses. The service
  now stops its offers before the network at shutdown, so a session's
  tunnel closes while the network is up.
- A checkpoint on IPFS is encrypted, and belongs to whoever made it.
  Before a checkpoint goes to Kubo, the tar is encrypted with
  XChaCha20-Poly1305 under STREAM, in 64 KiB segments, under a key of
  its own. That key comes from the tar's SHA-256 and the session's key.
  For a session from the network that is a hash of its secret, which the
  start carries as `checkpointKey`. For this computer's own sessions it
  is the new `keys/checkpoint.key`. A restore by CID opens the file with that key
  and checks the tar's SHA-256 as before. A requester keeps each of its
  checkpoints' keys in `keys/sessions.json` and adds it to a start that
  restores one, so a checkpoint restores on another provider, and after
  its session ended. A VM host restores a checkpoint from its disk for a
  requester only when the requester's key opened it before, as
  `host/checkpoints.json` records. Another requester's checkpoints, and
  the provider's own, are out of reach. Sessions write checkpoints to
  `host/checkpoints-new/`, and the host moves each into place. Changes
  for callers: `restoreFrom` takes `key`, the checkpoint's key in hex; a
  checkpoint's CID is now that of the encrypted file. A provider without
  this change refuses a start that carries `checkpointKey`, and one with
  it refuses a start without. Checkpoints added to IPFS before this
  change stay there unencrypted, and pinned.
- Disk limits a requester on the network can't pass. The egress proxy
  stops each session's records at `max_session_records_bytes`, 256 MiB
  unless set, and its kept bodies at `max_session_kept_bytes`, 1 GiB, and
  refuses past either with HTTP 507. A VM host keeps at most
  `checkpoint_mb_each` in `[network]`, 8,192 MiB unless set, of one
  requester's checkpoints, and refuses one past it with HTTP 507
  `over_storage_limit`; a suspend refused so starts the session again.
  What was written before stays.
- A session from the network runs as user and group 1000, unless
  `session_uids` in `[network]` lists others. A request for another is
  refused. This computer's own sessions still choose any user.
- This computer's Kubo dials a provider document's private, loopback and
  other non-public IPFS addresses, and its names, only with the new
  `dial_private_addrs = true` in `[network]`. Every AWS config sets it.
  A listed provider is dialed at its contact addresses whatever they
  are, and a document's own addresses never.
- Providers come from a list, and nothing is gossiped. `providers` in
  `[network]` takes the place of `bootstrap`, which the config now
  refuses as an unknown key. An entry is one contact address, or a table
  with `contact`, 1 to 3 multiaddrs whose `/p2p/<peer ID>` is optional,
  and `account`. That is the shape of the chain's provider record, which
  takes the list's place once the chain carries it. A requester dials each
  listed provider at its contact only, and fetches that provider's own
  document and offers over `/6529/ai/1/docs` on each new connection and
  every 5 minutes. It keeps the document when it names the peer that
  answered, and the entry's account when the entry names one.
  `/6529/ai/1/docs` answers with this computer's own document only, as
  `{"doc", "offers"}`. Gossipsub, the `docs` and `offers/<shard>`
  topics, the block list for peers that sent bad gossip, and the
  libp2p-gossipsub dependency are gone. A second computer of an account
  learns a newer authorization by listing the first. The Network
  section lists the providers the config names with each one's state,
  and `6529-ai-cli network` prints the entry other computers list this
  one with. In deploy/aws/, `PROVIDERS` takes the place of `BOOTSTRAP`.
- A provider's stated time to the first token counts only up to the
  waits for a lone provider. Whatever an offer states, a requester waits
  at most 120 s for a first token, and 10 minutes for the start of a
  whole reply. Ranking reads a stated figure as 60 s at most.
- The requester's API refuses `best_of` above 1 for a network model with
  HTTP 400, as it refuses `n`. Providers refused both already.
- The guard: while a validator on the same computer reports pressure,
  the service halves its engines' threads and pauses downloads.
- `6529-ai-cli`: status, models, keys, offers, a sign-in link to the
  page, a probe of the machine, and the network with the entry other
  computers list this one with and the listed providers' states. In a
  build with the `test-wallet` feature, as the AWS test builds and no
  release package does, `account link-test-wallet` links a test
  machine's serving key to a throwaway test account.
- An AWS test that builds everything from pinned sources on one
  instance and sends real requests through each offer. Every config
  turns the network on. launch.sh opens its port to a range you choose
  and passes the providers to use and the registry's index at launch,
  and the smoke test sends each route to models another instance
  serves. bootstrap-mac.sh builds the engines with Metal on an EC2 Mac.
  It installs Kubo from its own macOS pin, `kubo-darwin-arm64`, so a Mac
  runs the IPFS offer and fetches registry files through Kubo, which
  hasn't run on AWS yet. The `registry-*.toml` configs, `mac-test.toml` and
  `firecracker-test.toml` serve registry models only, and launch.sh
  takes Ubuntu's arm64 image for a Graviton type, where bootstrap.sh
  installs Kubo and gVisor from their own aarch64 pins. Seven instances
  in two regions, an EC2 Mac among them, formed one network on 14
  November 2026, and every smoke test passed.
- **Release packages, as release candidates.** macOS on Apple silicon
  gets a `.dmg` holding an app, with Metal, and Windows an installer
  `.exe` with the engines for Vulkan and for the CPU. Linux gets a
  `.tar.gz` and a `.deb`, on x86_64 with CUDA or for the CPU, and on
  arm64. `deploy/release/` builds them from the pinned sources, and
  writes `SHA256SUMS` and a manifest. Each installer, and the macOS app
  when it first opens, asks whether a validator runs on the computer
  too, and warns that a separate computer is recommended. It writes a
  config in local mode, starts the service, and opens or prints the
  sign-in link.
- **macOS gets a disk image with an app in place of the `.pkg`.** Only
  a Developer ID Installer identity signs a `.pkg`, and 6529's Apple
  certificate holds none, so the `.pkg` reached people unsigned. The
  disk image holds `6529 AI.app` and a link to Applications, and the app
  carries the service, the engines, Kubo and the command line. Opened
  from Applications, it asks the validator question in a dialog, writes
  the config into the data folder, sets the service up as the person's
  LaunchAgent `io.6529.ai` with no administrator password, and opens the
  page signed in. Each later open keeps the config, follows a moved app,
  and opens the page. From a disk image or a downloaded app macOS
  translocated, it sets nothing up and says to drag it to Applications.
  The service now runs while the person is logged in, from login, where
  the `.pkg`'s launchd daemon ran from boot. `uninstall.sh` in the app
  removes the LaunchAgent, and the data with `--data`. The app's
  program is `6529-ai-app`, from the new crate `ai-mac-app`, which runs
  the setup script: with the script as its program, a Mac without
  Rosetta asked to install Rosetta before it opened the app. The config leaves the network off
  until the page turns it on, over Tor, with the providers that
  `NETWORK_PROVIDERS` lists. `docs/install/` has a guide for each system. Kubo for
  Windows and NVIDIA's CUDA 12.9 runtime and cuBLAS are pinned in
  `pins/binaries.tsv`.
- **Release signing through a signing workflow.**
  `deploy/release/sign-remote.sh` sends a release's files to a
  workflow in a separate repository, which signs them with 6529's Apple and
  Windows identities and returns them encrypted to a throwaway
  certificate. On Windows it signs the programs and Inno Setup's
  uninstaller, builds the installer around them, then signs the
  installer. On macOS it signs every program in the app and the app,
  notarizes and staples the app, makes the disk image again around it,
  and signs, notarizes and staples the disk image, all with the
  Developer ID Application identity. On 16
  November 2026 the workflow signed a Windows installer built from
  commit `762cb90`, its nine programs and its uninstaller, and the
  programs and app of the macOS `.pkg` from `cc12d66`, which Apple
  notarized; the `.pkg` itself came back unsigned. The same day it
  signed and notarized the macOS disk image built from commit
  `f457911`, 95,453,096 bytes, SHA-256
  `65dcb38b849bfb25bcd2dfe0d402e5be82655ed457f3555d995e69eda8dcd084`.
  Downloaded with Safari on an EC2 Mac with macOS 15.8.2, it and its app
  passed Gatekeeper as "Notarized Developer ID", set the service up as a
  LaunchAgent, and served `qwen3-0.6b` on the GPU, which answered in the
  page. `release.py sign` signs `SHA256SUMS`, which
  lists `manifest.json`, with an Ed25519 key in AWS KMS.
  `release.py verify` checks a release with the public key in
  `deploy/release/release-key.pub` and Python alone. The manifest says
  how each package is signed. `sign.sh`, whose steps needed 6529's keys
  on the build machines, is gone.
- **The packages built on 15 November 2026 from commit `cc12d66`**
  installed, served a model, restarted and uninstalled on each system
  that deploy/release/README.md lists. Two of them chatted over Tor: the
  `.deb` on an AWS instance as the provider, the Windows installer as
  the requester. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-macos-arm64.pkg` | 87,119,506 | `dc5fe2d8498104f0c41073f84acaf9427d837acc8bcafc23fce945fc61fc00b4` |
  | `6529-ai-0.1.0-windows-x64-setup.exe` | 91,234,267 | `0d0b4eb9a7fa5627374e3efda14e62ed4ee973c5d3ae59daf68d60c6960227e0` |
  | `6529-ai-0.1.0-linux-x86_64-cpu.tar.gz` | 104,934,664 | `624a84c5beb0cb40052734378e4d97c83d7efa55fd13c82903415ac0aca36454` |
  | `6529-ai_0.1.0_amd64.deb` | 79,133,248 | `8df76ee6d1e63ed4b5959b8134f28e8bc669b360b4646bd800236359acfc479f` |
  | `6529-ai-0.1.0-linux-x86_64-cuda.tar.gz` | 1,218,195,364 | `b5f8df76b3da4f118b6484c89d52d264aa283567f4212a1f6fd908fc02700bde` |
  | `6529-ai-cuda_0.1.0_amd64.deb` | 1,018,818,448 | `fb3d7f720ff3b520fc9df141b102c2609b037023e2f67608dccba14eaf745677` |
  | `6529-ai-0.1.0-linux-arm64-cpu.tar.gz` | 86,393,697 | `d3c97404d0e26e948ed6f945db22658243c553b7bdfc6a86d429ce0871b26c52` |
  | `6529-ai_0.1.0_arm64.deb` | 62,486,380 | `fddaf17e33b6e197a2fdd5f6c2e08495e3f369c561d65a6fe340d71b54c3f46a` |
- **`0.1.0-rc.1`, the first release candidate, is a test release.** The
  workspace version is `0.1.0-rc.1`, as the validator names its test
  releases, and 0.1.0 stays for the final release. Every package's file
  name carries it. Inside a `.deb` the version is `0.1.0~rc.1`, which
  Debian sorts before 0.1.0, so 0.1.0 installs over it as an upgrade.
- **In `0.1.0-rc.1` everything runs on your own computer.** A new key,
  `show_in_page` in `[network]`, true unless set, decides whether the
  page shows the 6529 AI network, and `GET /ai/v1/session` answers it as
  `network`. The release's configs set it to false, and the network
  stays off. The page then shows no network choice and no network row
  on Start, no Network or Other providers section, and no account cards
  on Start and Keys. Start's and Chat's words speak of this computer
  alone. The network's and the account's routes answer as before. The
  AWS and developer configs leave the key out and keep showing the
  network.
- **The release feed.** `release.py feed` writes `feed/releases.json`,
  the list of releases 6529.io/ai reads from the releases bucket. It
  takes a release folder whose `SHA256SUMS` the release key signed, and
  lists each file with its system, SHA-256, size and the name its code
  signature shows.
  `release.py sign-feed` has the release key sign it in KMS, and
  `release.py verify-feed` checks it with `release-key.pub` and Python
  alone. deploy/release/README.md says how a release is published.
- **`0.1.0-rc.1` is published** in the releases bucket on 16 November
  2026. The feed lists it at sequence 1, on the channel `test`, with the
  notes "Release candidate 1: untested, expect problems." Its eight
  packages were built that day from commit
  `a6131872e8fcf2d0158bf61c75178559f33bb6c5`, with no change not
  committed. `release.py manifest` wrote the release list with neither
  `--allow-dirty` nor `--allow-mixed`. 6529's signing workflow
  signed the Windows installer, its uninstaller and the nine programs it
  installs, and signed and notarized the macOS disk image and the app in
  it. Each package went onto a computer with no 6529 AI on it, served
  `qwen3-0.6b`, answered a chat request and was removed, as
  deploy/release/README.md says under The packages' tests. Their
  SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.1-macos-arm64.dmg` | 95,473,194 | `46b3d3e27f79b71c492085edaa23ef8831a1b7b8cc3d0e0b6a7460d7b29ba878` |
  | `6529-ai-0.1.0-rc.1-windows-x64-setup.exe` | 91,319,072 | `5752da660f5070c2797bf9883370b50f7c6261492d8365fd58550d6953ef02fe` |
  | `6529-ai-0.1.0-rc.1-linux-x86_64-cpu.tar.gz` | 104,916,534 | `6f91492479d6deb5f20bf94c31a9de62207f4c659874c3eaeb5c4f3434ec7860` |
  | `6529-ai_0.1.0-rc.1_amd64.deb` | 79,124,092 | `17c3f64e93cbd81128da83843ce182fd72237dda771a5996dcccaf3699744d0c` |
  | `6529-ai-0.1.0-rc.1-linux-x86_64-cuda.tar.gz` | 1,218,223,213 | `c310c827d386469500c6a628f55f51f6e2b1fceefdcbc68a685c293c39b29a91` |
  | `6529-ai-cuda_0.1.0-rc.1_amd64.deb` | 1,019,140,332 | `ed7086c44e62676e2f9ede8383876b5e8b774a1f691604d60bab7ab9d017abda` |
  | `6529-ai-0.1.0-rc.1-linux-arm64-cpu.tar.gz` | 86,382,203 | `8d2175386fbf497a03d4e2c52a0feca93301aa8f3dcd17f6a390f989f7e647a5` |
  | `6529-ai_0.1.0-rc.1_arm64.deb` | 62,462,440 | `d75016768a38a90cb86b68c4ff8c2c7fbb67c36c97ff24997f7fcc8a5af875e2` |
- **llama-server is built without its web UI** in bootstrap.sh and
  bootstrap-mac.sh, whose llama.cpp build otherwise downloaded the latest
  UI from Hugging Face, which no pin covered.
- **The operating system checks every HTTPS server's certificate.** On a
  fresh Windows Server 2025, `0.1.0-rc.1` failed every Fetch and serve
  with "error sending request for url", which the API answered as HTTP
  502. The registry gateway's certificate chains to ISRG Root X1, which
  Windows adds to its store when a program first asks Windows to check
  such a chain. The service read the store once with
  `rustls-native-certs` and never asked. The model downloads, the
  registry's gateways, pass-through to closed model providers and their
  health checks now start from `ai_models::tls::internet_client`, which
  hands each chain to the system through `rustls-platform-verifier`
  0.7.1. Windows checks it with CryptoAPI, which fetches a root it
  lacks; macOS with the Security framework; Linux with webpki and the
  system's roots, as before. The egress proxy's own HTTPS, to credential
  routes and under TLS recording, does the same unless its config names
  roots. reqwest is built with `rustls-tls-manual-roots`, so a client
  built another way trusts no server. `deny.toml` names the four systems
  the workspace is built for, which leaves out the verifier's root list
  for WebAssembly.
- **The Windows installer picks Vulkan only with a GPU.** It picked
  Vulkan wherever `vulkan-1.dll` was in System32, and Windows Server 2025
  ships it with only Microsoft's Basic Display Adapter. It now asks WMI
  for the display adapters and preselects Vulkan when one is a working
  PCI device with its maker's driver and the Vulkan loader is there.
  Microsoft's basic, render, Hyper-V and remote adapters don't count. The
  page says what it found, the install log names each adapter and its
  verdict, and `/ENGINES=vulkan` or `cpu` still decides.
  `service.ps1 -Engines auto` uses the same rule.
- **The Windows installer and the Mac app show 6529's glyph.**
  `deploy/release/icons/make_icons.py`, with Python alone, draws the
  Mac app's `.icns`, the installer's `.ico` and the wizard's pictures
  from the page's `glyph-6529.svg`. Its `--check`, which CI runs,
  compares the committed pictures with what it draws. The installer, its
  uninstaller, the Start menu entry and the wizard's pages use them in
  place of Inno Setup's own. The app names its icon in `Info.plist`, and
  its first question shows it, or macOS's note icon when that fails.
  The installer's Ready to Install page lists both answers: how the
  computer is used and where the models run.
- **A long chat title no longer hides its Rename and Delete.** The chat
  list's grid column took the longest title's width, 454 pixels in a
  264-pixel sidebar. That pushed the chat's buttons out of the sidebar,
  at desktop and phone width. The column is now the sidebar's width, the title ends
  in an ellipsis, and the buttons keep their size.
- **The page's sign-in outlasts a restart.** The sign-in dialog says it
  lasts 7 days or until you sign out, but sessions lived in memory and a
  restart ended them. The service now keeps them in `ui/sessions.json`
  in the data folder, 0600 on Unix: each session's SHA-256, never the
  cookie's value, its CSRF token and when it ends. Whoever can read the
  file can already read the owner token in `run/api.json`, so it lets
  nobody in who couldn't get in before. A program that reads the
  browser's cookies now keeps a session's use across a restart, for the
  rest of its 7 days; SECURITY.md says so. Unused sign-in links still end
  with the run that made them.
- **A model that loads says so.** A served model whose engine starts
  said only "Starting". Its row under Models and on Start now says
  "Loading the model into memory" and for how long, and after 3 minutes
  why that can take long. On Linux it also gives what the engine has
  read from disk so far, from `/proc/PID/io`, which shows a model about
  the size of the memory being read again and again from a slow disk.
  `GET /ai/v1/registry` gives each model's `engineDetail` and
  `engineSince`, and the section reads the list again every 3 seconds
  while an engine starts.
- **A tool call reads as a note in chat.** Asked for today's weather,
  a model wrote its call to a web search into the reply, and the page
  showed the raw `<tool_call>` markup. The page sends models no tools,
  and llama-server then leaves such a call in the reply's text. The page
  now shows "The model tried to search the web. Chat in this version
  gives models no tools and no internet, so nothing ran.", or names the
  tool, and keeps what the model sent in a fold. It reads Qwen's and
  Hermes' `<tool_call>`, the `<function=...>` form, Kimi's, DeepSeek's,
  Mistral's `[TOOL_CALLS]` and Llama's `<|python_tag|>`, and a
  `tool_calls` field a server parsed. Calls never ran are left out of
  the history sent back with the next message.
- **On a Mac a chat model gets 16K tokens of context,** unless the
  config's `context` for it sets another. Without `-c`, llama.cpp takes
  the model's trained context and shrinks it only to fit the GPU's share
  of memory. On a Mac that is the memory macOS and every app use. On an M2 with 24
  GB, `qwen3.5-9b` got 174,592 tokens and `gemma-4-12b` 254,976, and
  their llama-server held 12.5 and 13.3 GB for models of 6.6 and 7.2
  GB. With 16,384 tokens it held 7.7 and 9.4 GB, and the speed stayed
  15.6 and 12.0 tokens a second, the GPU 100% busy. A tester's Mac with
  51.5 GB ran a 29.5 GB model at 0.9 tokens a second. Why is not known
  yet: so large a cache, beside memory another app held, can push a Mac
  into swap.
- **`0.1.0-rc.2`, the second release candidate,** carries the fixes
  above. The workspace version is `0.1.0-rc.2`, `0.1.0~rc.2` inside a
  `.deb`, and the install guides name its files.
- **`0.1.0-rc.2` is published** in the releases bucket on 17 November
  2026. The feed lists it first, at sequence 2, on the channel `test`,
  and keeps `0.1.0-rc.1`. Its eight packages were built that day from
  commit `0bef35ed9a8f6ebbcd246cd877df222b834a775c`, with no change not
  committed, and `release.py manifest` wrote the release list with
  neither `--allow-dirty` nor `--allow-mixed`. 6529's signing workflow
  signed the Windows installer, its uninstaller and the nine programs it
  installs, and signed and notarized the macOS disk image and the app in
  it. Each package went onto a computer with no 6529 AI on it, served
  `qwen3-0.6b`, answered a chat request and was removed, as
  deploy/release/README.md says under The packages' tests. The Windows
  installer did so on a fresh Windows Server 2025 whose store held no
  ISRG Root X1 until the service's fetch. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.2-macos-arm64.dmg` | 95,461,480 | `b9d0bbb8d72b18566a9db8ac4e4036ebd15e82d099ba863f567e5bddf90e2360` |
  | `6529-ai-0.1.0-rc.2-windows-x64-setup.exe` | 91,336,160 | `131a1c9adccdcafcedc61573d4d16036aac91db3334f1f7c7484cc7523dcf39a` |
  | `6529-ai-0.1.0-rc.2-linux-x86_64-cpu.tar.gz` | 104,948,737 | `3ea0c0aaebabe4a8a327b97507c7acc4d61383b4e3dc3c7dc3d7cbe820845765` |
  | `6529-ai_0.1.0-rc.2_amd64.deb` | 79,139,740 | `a785629bddafa0b506952b22086d7e0eafba8f89b50ea6849f5f8cd45b973939` |
  | `6529-ai-0.1.0-rc.2-linux-x86_64-cuda.tar.gz` | 1,218,227,281 | `98ece425e0dbe0d2c2822e31e3b9707917899ccf4086f1a38bbcc9d08f5e600b` |
  | `6529-ai-cuda_0.1.0-rc.2_amd64.deb` | 1,018,977,292 | `6510b6815d349e723256585e1afcbedaee072c1ace58cae6db9db93bb55a8020` |
  | `6529-ai-0.1.0-rc.2-linux-arm64-cpu.tar.gz` | 86,407,520 | `2a94ce1a320a3a509d9cb35eff29fa96db328313b8ef7831856ff2e63bd7f7fa` |
  | `6529-ai_0.1.0-rc.2_arm64.deb` | 62,498,276 | `56cec8b9cbb1986d69d827385946d41f6b5799267be6784c781216256e62004d` |
- **The Provider page keeps following a download while it is hidden.**
  Its Start section read itself again every 3 seconds while a model
  downloaded or its engine started, but stopped for good if the page was
  hidden at that moment, behind another window or with the screen
  asleep. A tester's page stayed at 1.3 GB of a 21.4 GB download for
  hours while the download went on and finished. Both sections that
  follow a download now share one rule (`static/poll.js`): while the page
  is hidden, or a question waits in the section, it looks again 3 seconds
  later, and it stops only when the section is drawn anew. In
  `0.1.0-rc.3`.
- **6529 AI updates itself** (docs/updates.md), as the 6529 validator
  does. The service fetches 6529's signed release list from 6529.io once
  an hour, through its own Tor client unless the network's transport is
  direct, keeps the newest list that verifies, and refuses a lower
  sequence or a bad signature quietly. With automatic updates on, the
  default, it downloads this computer's file of a newer release 30
  minutes to 12 hours later, or within 30 minutes for an urgent one,
  resumes after a drop or a restart, and keeps it only when its size and
  SHA-256 are the list's. On Windows and the `.deb` it also downloads its
  own release's package, once, to go back to, within 6 hours of a list
  naming that release the newest, as 6529.io serves the newest release's
  files alone. A separate program, the
  updater (`6529-ai-cli update install-ready`), runs every 15 minutes: as
  SYSTEM from the task `\6529 AI\Update` on Windows, as root from
  `6529-ai-update.timer` on Linux, and as you from the LaunchAgent
  `io.6529.ai.updater` on a Mac. It checks the list's signature and
  sequence again, the file's SHA-256 on its own copy, and the system's
  own check: Authenticode by 6529 Collection LLC, Apple's notarization
  and the app's team. It installs once nothing is running here: no
  request in flight or in the last 5 minutes, no model downloading or
  starting, and never from 23:00 to 01:30 UTC. Update now installs at
  once. It watches the new release for up to 10 minutes and on a 24-hour
  probation, and goes back to the release before, with the config as it
  was, when the release doesn't answer, stops answering, or can't start a
  model the release before served.
- **The release list is the 6529 validator's format 1,** signed with
  ECDSA on secp256k1 over `SHA-256("6529 AI releases v1" || 0 ||
  releases.json)`, and published as one object, `feed/releases.bundle.json`.
  The list of `0.1.0-rc.1` and rc.2's site, Ed25519 in its own format, is
  no longer written. The item "6529 AI's release-list key exists" below
  names the new key. `release.py` writes, signs, checks, re-signs and
  withdraws a list, writes the bundle, publishes it outside the
  validator's vote window, and checks what 6529.io serves.
  `SHA256SUMS` is published unsigned from `0.1.0-rc.3` on.
- **A Settings screen and an Update screen.** Settings, About shows the
  release that runs and the two switches, "Check for new releases" and
  "Install updates automatically", which take effect at once. The Update
  screen, which the indicator beside the tabs opens, says the state in
  the 6529 release standard's words, with the release's notes, this
  computer's file and its SHA-256, and Check now, Update now or Install
  now. A red state puts a banner on every screen, and the updater's last
  result shows in a strip until you close it. `6529-ai-cli update check`,
  `update check --feed FILE`, `update auto [on|off]` and `update now`
  say and do the same.
- **The Windows tasks are `\6529 AI\Service` and `\6529 AI\Update`.** The
  installer removes the task `\6529 AI` of `0.1.0-rc.1` and rc.2. An
  upgrade keeps the installer's answers, and `/NOSTART=1` keeps the
  service stopped.
- **`0.1.0-rc.3`** carries automatic updates. Releases before it don't
  read the list: install `0.1.0-rc.3` by hand once over them.
- **The Provider page says when models don't fit together.** Each
  served model's engine holds the whole model in memory, but the page
  checked only each model alone. A tester's Mac, with about 32.9 GB for
  models, served `qwen3.8-27b` (29.5 GB) and then
  `nemotron-3-nano-omni-30b` (25.4 GB), and the second showed
  "Restarting" with no reason. A model's row under Start and Models now
  says when it doesn't fit beside the models already served, how much
  they would need together, and which to stop (`tooBigBeside` in
  `static/first-run.js`). A served model whose download or engine failed
  holds no memory and isn't counted. In `0.1.0-rc.3`.
- **A model that keeps restarting says why.** The service keeps the
  reason an engine stopped, such as "exited (signal: 9 (SIGKILL))", but
  the page showed only "Restarting", and a tester's model sat at that word
  for hours. A restarting, failed or unhealthy model's row now gives the
  engine's reason, and a restarting one adds that it starts again by
  itself and that the service's log has the engine's own lines. In
  `0.1.0-rc.3`.
- **`nemotron-3-nano-omni-30b` says "Can't run here".** llama.cpp
  b12110, the engine this release pins, stops with an assertion every time
  it sets up the model's projector, which holds its image and audio
  encoder (`clip_graph_parakeet` in `ggml_view_3d`). A tester's Mac
  downloaded the 25.4 GB model and showed "Restarting" for hours.
  `ENGINE_ABORTS` in `crates/ai-models/src/registry.rs` lists models the
  pinned engine is known to abort on, with why; `IndexEntry::serving`
  refuses them, so the page says why before anyone downloads it, and
  `deploy/ai-page/build_models_page.py` marks it the same way on
  6529.io/ai/models. A test fails when the llama.cpp pin moves, so each
  entry is checked again with the new build. In `0.1.0-rc.3`.
- **6529 AI's release-list key exists.** On 6529's approval, the key was
  made on 21 November 2026 in AWS KMS (secp256k1), in the
  release-signing account, and only one role can sign with it. Its address is
  `0xe8FA289405f8Bd4227aec6256cCD412aE9d0a37B`. The key is in
  `deploy/release/release-key.pub` and in `ai_releases::RELEASE_KEYS`, and a
  test checks that the two agree. The Ed25519 key that signed 0.1.0-rc.1's
  and rc.2's `SHA256SUMS` signs nothing new. In `0.1.0-rc.3`.
- **Smaller suggestions and context on small Macs.** A tester's 8 GB
  MacBook Air froze in swap with a model served. On a Mac with 12 GB of
  memory or less, a chat model now gets a context of 4,096 tokens instead
  of 16,384, unless the config sets one: a small model's 16K-token cache is
  about as big as the model. The page's estimate keeps 5 GB for macOS, the
  browser and other apps (`MAC_RESERVE` in `static/first-run.js`), so an
  8 GB Mac's suggestions stop at about 2.7 GB instead of 4.8 GB. Macs with
  16 GB or more are unchanged. In `0.1.0-rc.3`.
- **`0.1.0-rc.3` is published** in the releases bucket on 22 November
  2026, the first release in the list of format 1. 6529.io serves
  `feed/releases.bundle.json` at sequence 1795321353, signed with the
  release key, with `0.1.0-rc.3` first on the channel `test` and
  `0.1.0-rc.2` and `0.1.0-rc.1` after it. Its eight packages were built
  on 21 November from commit `522ae91d0d6d37918dba81bee92d777e2a506fa1`,
  with no change not committed and no test feed, and `release.py
  manifest` wrote `manifest.json` and `SHA256SUMS` with neither
  `--allow-dirty` nor `--allow-mixed`. 6529's signing workflow signed the
  Windows installer, its uninstaller and the nine programs it installs,
  and signed and notarized the macOS disk image and the app in it. Each
  package went onto a computer with no 6529 AI on it, served
  `qwen3-0.6b`, answered a chat request and was removed, as
  deploy/release/README.md says under The packages' tests. The installed
  command line on Windows, the Mac and both `.deb` architectures read the
  signed list and accepted it. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.3-macos-arm64.dmg` | 96,351,383 | `9e192ab9944fff24a758b444e5ee931b1a3078441aa0d7956af8310b5e4b94e8` |
  | `6529-ai-0.1.0-rc.3-windows-x64-setup.exe` | 91,915,256 | `19935c8af35236943e7750d354f48377dae4705ccf3e2dfa1bbf7c3a1fdafcff` |
  | `6529-ai-0.1.0-rc.3-linux-x86_64-cpu.tar.gz` | 105,863,483 | `1bf58d6ac768cb2f1013d18755c07bcc52e63cfa24b8a42720c19848140df4f6` |
  | `6529-ai_0.1.0-rc.3_amd64.deb` | 79,781,504 | `e9d8f8b19f64300c799ccb791ee673da5a45b566cd0dc5a2ca3ac8af22809046` |
  | `6529-ai-0.1.0-rc.3-linux-x86_64-cuda.tar.gz` | 1,219,192,351 | `56557ebe6c094a4da5ca888ddb50b3ba92113ab93c5986e9fdbf876125c4fd54` |
  | `6529-ai-cuda_0.1.0-rc.3_amd64.deb` | 1,019,782,988 | `e071ba91d97c64370506a23ce8bbd9a1cd0266d9ce787f907ed5e6d4ca64e6c7` |
  | `6529-ai-0.1.0-rc.3-linux-arm64-cpu.tar.gz` | 87,341,338 | `28de1162153ec43471037a2274fc72b4c01df9d6fbbc89d94fa2c4c35c1302df` |
  | `6529-ai_0.1.0-rc.3_arm64.deb` | 63,073,496 | `c8b803065d33cb43894aeaf3026add1d9919456726720d97cce30a78229d10ab` |
- **`release.py publish --dry-run` hides the bucket's name.** The command
  it printed kept the bucket and left out `--key`.
- **"Once 6529 AI is idle", not "once nothing is running here".** The
  update screen, the Settings switch, the updater's status line and the
  guides said an update installs "once nothing is running here", which
  reads as the whole computer. It means 6529 AI itself: answering no
  request, none in the last 5 minutes, and no model downloading or
  starting, whatever other programs do. The words now say so. In
  `0.1.0-rc.4`.
- **A CUDA package for 64-bit ARM Linux,** for an NVIDIA DGX Spark and
  other ARM computers with an NVIDIA GPU. A tester's DGX Spark ran the
  arm64 `.deb`'s models on its processor alone. `build.sh
  linux-arm64-cuda` builds the engines with CUDA 12.9 as for x86_64, with
  ggml's list of architectures, which holds code compiled for the Spark's
  GB10 (`sm_121a`) and PTX from Turing on. `package-linux.sh
  linux-arm64-cuda` writes `6529-ai-cuda_VERSION_arm64.deb` and
  `6529-ai-VERSION-linux-arm64-cuda.tar.gz`, with NVIDIA's CUDA runtime
  and cuBLAS for arm64 (`linux-sbsa`), pinned in `pins/binaries.tsv`. On
  an AWS computer with an NVIDIA T4G, both served `qwen3-0.6b` with its 29
  layers on the GPU, as deploy/release/README.md says. Nobody has run them
  on a DGX Spark. In `0.1.0-rc.4`.
- **Each `.deb` updates from its own flavor's file.** The service and the
  updater took any `6529-ai-cuda` install for the x86_64 one, so an arm64
  CUDA install would have downloaded the amd64 file, which dpkg refuses on
  arm64. Both now read the package from dpkg's record and the
  architecture from their own program, and a test checks each pair of the
  four flavors. In `0.1.0-rc.4`.
- **`0.1.0-rc.4`** carries closed models with your own key, IPFS that
  keeps and shares your models, sessions on Linux with the sandbox
  helper, and the CUDA packages for 64-bit ARM. The workspace version is
  `0.1.0-rc.4`. Over `0.1.0-rc.3` it installs by itself; over
  `0.1.0-rc.1` or `0.1.0-rc.2`, install it by hand once.
- **`0.1.0-rc.4` is published** in the releases bucket on 22 November
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1795359173, signed with the release key, with `0.1.0-rc.4` first on the
  channel `test` and the three release candidates before it unchanged.
  Its ten packages were built that day from commit
  `43af5b9a13047b2ba3ebfdb8bd9b13d24713b30f`, with no change not
  committed and no test feed. `release.py manifest` wrote `manifest.json`
  and `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`.
  6529's signing workflow signed the Windows installer, its uninstaller and
  the programs it installs, and signed and notarized the macOS disk image
  and the app in it. Each package went onto a computer with no 6529 AI on
  it, served `qwen3-0.6b`, answered a chat request and was removed, and
  the new features ran where they run, as deploy/release/README.md says
  under The packages' tests. On Windows, the Mac and the amd64 `.deb`,
  `0.1.0-rc.3` from 6529.io installed `0.1.0-rc.4` by itself with Update
  now and kept the models and settings. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.4-macos-arm64.dmg` | 97,157,405 | `a2b2284132ab82994a55d20c74161dc87125e925b6bf6987366fdd864302414a` |
  | `6529-ai-0.1.0-rc.4-windows-x64-setup.exe` | 92,266,400 | `2ee3061ec34aed4e20b501f80070dca19a8a90b2781589e70d909c5529368ce6` |
  | `6529-ai-0.1.0-rc.4-linux-x86_64-cpu.tar.gz` | 139,874,263 | `ccddd16c7666e71f371a4c4520c99b07fcf0063cad8dd32377fa250b7adc260a` |
  | `6529-ai_0.1.0-rc.4_amd64.deb` | 108,546,532 | `7098483ff96e91d7564ea775f321ebd5ae1e2b1ef9f85a5638ae7bea9cf7fd4a` |
  | `6529-ai-0.1.0-rc.4-linux-x86_64-cuda.tar.gz` | 1,253,169,718 | `1a49e3b2d28fcebd9b6be1d4472911dee6cc01d0b91ba694a72d2b2bd07ec6bc` |
  | `6529-ai-cuda_0.1.0-rc.4_amd64.deb` | 1,048,682,636 | `eb50c41bdb11b9997bffae8fe524085ef25b1de3cd3236db9f0d4f5e8453c3c4` |
  | `6529-ai-0.1.0-rc.4-linux-arm64-cpu.tar.gz` | 118,478,940 | `78bbe088b4cd169082afc11785081da57338f87676026457bb614271fd17475e` |
  | `6529-ai_0.1.0-rc.4_arm64.deb` | 88,874,260 | `40a82b3c34893b67b113b4bbe8f6d0c757512d271f7616890e2346f0d84d5fe2` |
  | `6529-ai-0.1.0-rc.4-linux-arm64-cuda.tar.gz` | 1,224,895,630 | `ced507eeefc1db7fb04f02a7aa9421f0127e03a07d6798d3c58a1af760d8b31b` |
  | `6529-ai-cuda_0.1.0-rc.4_arm64.deb` | 1,033,077,072 | `e30a0045a9af032fd377004787850520116c7f85a813979f572ca0810d59b22e` |
- **A processor the engines can't run on says so.** A tester installed
  the arm64 `.deb` on a Raspberry Pi 4, and it "installed but then
  nothing". The engines are built for ARMv8.2 with dot products and half
  floats, and the Pi 4's Cortex-A72 is ARMv8.0, so an engine stops with
  SIGILL at its first model. The machine probe now lists the instructions
  the engines need that the processor lacks, in `cpu.missing_features`.
  It reads `asimddp`, `fphp` and `asimdhp` from `/proc/cpuinfo` on 64-bit
  ARM Linux, and asks the processor for `avx2`, `fma`, `f16c` and `bmi2`
  on x86-64. With one missing, the service starts no engine: a served model
  fails at once with the reason, before anything is fetched, and serving
  a registry model answers HTTP 409. Provider, Start says "This processor
  can't run models.", says why, and lists no model. Models from other
  companies and IPFS still work. The `.deb` and the `.tar.gz` print a
  warning at install and go on (`deploy/release/linux/cpu-check.sh`); the
  Windows installer doesn't check. Nobody has run it on a Raspberry Pi 4.
- **Purging the replaced `.deb` keeps what the other one uses.** The CPU
  package and the CUDA package share `/etc/6529-ai`, the data folders and
  the user `ai6529`. When one replaces the other, apt keeps the old one's
  record as removed, and `apt purge` of it later deleted all of those,
  with the models and keys the installed package was using. Its purge
  script now asks dpkg whether the other package is installed, and if so
  keeps them and says why. Packages of `0.1.0-rc.4` and earlier still
  have the old script, so purging one of those after the move deletes
  them.
- **An image model that runs out of GPU memory says so, and serves
  again.** On a tester's Mac, `ernie-image-turbo` answered HTTP 500 for
  every image. Once the GPU ran out of memory, ggml's Metal backend
  refused all later work until the engine's process ended, and nothing
  ended it. The service now reads Metal's out-of-memory and error-state
  lines in each engine's output, llama.cpp's and whisper.cpp's too
  (`GpuFault` in `crates/ai-engines`). It answers the request with HTTP
  503, `out_of_memory` and "The image model ran out of GPU memory. Stop
  other models, or try a smaller image.", takes no more requests, stops
  the engine 2 seconds later, and starts it again. The model's row says
  the same words while it restarts. Tested with a stand-in for sd-server
  that prints the tester's lines; nobody has seen it on a Mac.
- **A Mac's GPU gets two thirds of the memory up to 32 GB.** The probe
  gave every Mac's GPU three quarters of the memory. macOS gives two
  thirds to Macs of 32 GB and less, so that was 2 GiB too much on a 24
  GB Mac and 2.7 GiB on a 32 GB one. The page's estimate there was 16.4
  GB in place of 14.6 GB, and 21.9 GB in place of 19.5 GB, so 16 GB
  image models showed as fitting a 24 GB Mac. On a Mac mini M1 with 16
  GB, Metal reported 11,453,251,584 bytes, which the probe now gives to
  the byte; Macs of 36 GB and more are unchanged. `ernie-image-turbo`,
  24.1 GB, was and is too big for the estimate on Macs of 32 GB and
  less, and fits a 36 GB Mac's estimate when served alone.
- **A Mac runs a big image model's text encoder on the CPU.** When an
  image model's files are more than 85% of the GPU's part of memory,
  sd-server gets `--backend te=cpu`. The encoder's weights, 7.7 GB of
  `ernie-image-turbo`'s 24.1 GB, then stay out of that part. The encoder
  runs once for each description, a few seconds slower on the CPU by
  estimate; nobody has timed it.
- **`0.1.0-rc.5`** carries sessions on every system: on a Mac and on
  Windows each session is a Linux VM of its own, and on Linux gVisor
  runs them as before. The VMs, and Firecracker on x86_64 Linux, boot the
  Linux guest, which 6529 publishes apart from the packages and the page
  downloads the first time sessions are turned on. It also carries tools
  in Chat, the menu bar icon on a Mac and the tray icon on Windows, the
  Windows service at medium integrity, installs by a Windows standard
  account, the check for a processor the engines can't run on, the
  image engine's restart after the GPU runs out of memory, the Mac's
  GPU share, and the purge that keeps what the other `.deb` uses. The
  workspace version is `0.1.0-rc.5`. Over `0.1.0-rc.3` or `0.1.0-rc.4` it
  installs by itself; over `0.1.0-rc.1` or `0.1.0-rc.2`, install it by
  hand once.
- **Setup asks for the restart that Windows Hypervisor Platform needs.**
  Inno Setup asks the installer whether Windows must restart before the
  step after the files go in, and the installer turned the feature on in
  that later step. With **Turn on Windows Hypervisor Platform** ticked, or
  `/SESSIONS=1`, Setup therefore never asked to restart, and its log said
  "Need to restart Windows? No" while the feature waited for one. It now
  turns the feature on just before the files go in, from its temporary
  folder, and asks. `/RESTARTEXITCODE=3010` then makes a silent install
  exit with 3010. In `0.1.0-rc.5`.
- **The `.deb` recommends `acl` and doesn't depend on it.** `dpkg -i`,
  which the updater runs, doesn't install the packages a `.deb` depends
  on, and the server images of Ubuntu 22.04 and 24.04 and Debian 12 lack
  `acl`. Without it, the place for
  chats' folders has no default ACL, and the install prints how to add
  one: `sudo apt install acl && sudo /opt/6529-ai/share/folders.sh`. The `.deb` depends on `libc6`,
  `libstdc++6`, `libgcc-s1`, `debconf` and `passwd`, which the server
  images of Ubuntu 22.04 and 24.04 and Debian 12 have. In `0.1.0-rc.5`.
- **The `.deb`'s updater checks what a package needs before it installs
  it.** It reads the new `.deb`'s `Pre-Depends` and `Depends` with
  `dpkg-deb -f` and asks dpkg what is installed. When something is
  missing it installs nothing and 6529 AI runs on. The Update screen
  then says "0.1.0-rc.6 needs the package acl: run sudo apt install acl,
  then Update now." The release isn't refused: once the package is there, the
  next run or Update now installs it. In `0.1.0-rc.5`, for the updates
  that come after it.
- **`0.1.0-rc.5` is published** in the releases bucket on 24 November
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1795491574, signed with the release key, with `0.1.0-rc.5` first on the
  channel `test` and the four release candidates before it unchanged.
  Its ten packages were built on 23 November from commit
  `1723cc38a124cd9c8f21dd7477c926f9e781f8bf`, with no change not
  committed and no test feed. `release.py manifest` wrote `manifest.json`
  and `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`.
  6529's signing workflow signed the Windows installer, its uninstaller and
  the programs it installs, the tray icon and OpenVMM among them. It
  signed and notarized the macOS disk image and the app in it, whose VM
  runner carries the virtualization entitlement alone. A session in a Linux
  VM ran a command from the signed installer on Windows and from the
  signed disk image on a Mac. On Windows, the Mac and the amd64 `.deb`,
  `0.1.0-rc.4` from 6529.io installed `0.1.0-rc.5` by itself with Update
  now and kept the models and settings, as deploy/release/README.md says
  under The packages' tests. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.5-macos-arm64.dmg` | 98,792,340 | `be6d3a1c9fe5d3f1e95328b47a5ade7e9e38f0dccb98ba81791b3513d36c06ce` |
  | `6529-ai-0.1.0-rc.5-windows-x64-setup.exe` | 98,905,976 | `6ffa8578c7ae6fbffaa36ab04ef15ad58f5928676c6379a038b5755cca0ec9df` |
  | `6529-ai-0.1.0-rc.5-linux-x86_64-cpu.tar.gz` | 140,945,463 | `d82c7ea66f218c3926a6d49ce18dfc91effbfb7ea35a34905194ff6fd145ff96` |
  | `6529-ai_0.1.0-rc.5_amd64.deb` | 109,231,600 | `cffd873b90ee9bc400b94f8a6d619f0fdef5bf6c61404b8f9fd7c68df9ee6a63` |
  | `6529-ai-0.1.0-rc.5-linux-x86_64-cuda.tar.gz` | 1,254,196,823 | `b3611a1ebac058c1f179f071dc8f56b2cfe68ad58b4cf499c04bc86291f58f27` |
  | `6529-ai-cuda_0.1.0-rc.5_amd64.deb` | 1,049,153,900 | `53957df359228e9ab5c6b2e98715fa235231483938601709dc8b7818b1d96ce2` |
  | `6529-ai-0.1.0-rc.5-linux-arm64-cpu.tar.gz` | 119,462,144 | `9998bb47ad2ec583e41d1a8723526f0fed35d3143bc6e025ea85d7875fdc1eba` |
  | `6529-ai_0.1.0-rc.5_arm64.deb` | 89,507,836 | `463bcd3cd4d0aa1089bd6b3e49868b2e0c2734be99550f4d4ca6659ae60d75f4` |
  | `6529-ai-0.1.0-rc.5-linux-arm64-cuda.tar.gz` | 1,226,059,154 | `5d47ff1a6e748845fdce4f29263fd83229c072b6f69256e646e76d9e216820c7` |
  | `6529-ai-cuda_0.1.0-rc.5_arm64.deb` | 1,033,392,344 | `bb6f235ef6a318a249d06dcd577f28cd4970832ee914c21e1b887eaa115a51b4` |
- **A Mac no longer freezes at each start with a model too big for it.**
  A tester's 8 GB MacBook Air froze each time 6529 AI started, after a
  reinstall too. Deleting the app keeps the data folder, where
  `served.json` still named the model served before, and the service
  started its engine at once, with no check of its size; the page's
  estimate only warned. The service now checks each served model before
  it fetches it or starts its engine: its files must fit the memory this
  computer gives models, beside the models started before it. That
  budget is the page's estimate, now worked out in one place,
  `MachineProfile::model_budget` in `ai-types`, and sent to the page as
  `modelBudget`. A model that doesn't fit isn't started and stays served.
  Its row says "Not started" and why, such as "It needs about 6.6 GB, and
  this Mac gives models about 2.7 GB.", and offers Start anyway.
  Stopping another model starts it once it fits. Serving a model that
  doesn't fit asks first: "This model needs more memory than this
  computer gives models. It may slow the computer down or freeze it."
  The API answers HTTP 409 with `does_not_fit`. Serve anyway, `"force":
  true` and `6529-ai-cli registry serve NAME --anyway` serve it, and
  `start-anyway.json` keeps that for later starts, until the model stops
  being served. Without a GPU, the models served at once can take half
  the memory, and the page still suggests models up to 5.5 GB. A
  `[[serve]]` entry that names `gpus` isn't checked, so the GPU configs
  under `deploy/aws` start as before, and one with `start_anyway = true`
  starts anyway. The service's tests replay Macs of 8, 16 and 24 GB, and
  a test build on an EC2 Mac with 16 GB left an 18.0 GB model out at
  start. Nobody has run it on an 8 GB Mac.
- **A failed install is tried three times.** docs/updates.md gives a
  release three tries. The updater refused a release after one failed
  `dpkg -i`, or one Windows installer that ended with a failing code,
  unless the disk was full. Such a failure can pass, as when another
  program held a file. The updater now tries again at its next run, in
  15 minutes, or in an hour after a full disk, and refuses the release
  after the third try. After a first or second try the Update screen
  says that it tries the release again within 15 minutes, and after the
  third that it installs the next release by itself. In `0.1.0-rc.6`,
  for the updates that come after it.
- **`0.1.0-rc.6`** carries the fit check: a served model starts only
  when its files fit the memory this computer gives models, and serving
  one that doesn't asks first. It also carries your own LoRAs for image
  models on the Image screen and in the API, which sd-server applies as
  it computes on a Mac, and the updater's three tries at a failed
  install. The workspace version is `0.1.0-rc.6`. Over `0.1.0-rc.3` or
  `0.1.0-rc.4`, and over `0.1.0-rc.5` on Linux and the Mac, it installs
  by itself. Over `0.1.0-rc.5` on Windows, and over `0.1.0-rc.1` or
  `0.1.0-rc.2`, install it by hand once.
- **Windows installs updates by itself again.** From `0.1.0-rc.5` on,
  the service runs with a normal user's token. The updater's folder in
  Program Files lets only SYSTEM and the administrators read it, so the
  service couldn't see the updater's program and took it for missing. The
  Update screen said "The automatic updater isn't set up on this
  computer", and Update now was refused, on every Windows install of
  `0.1.0-rc.5`. The service now takes Windows' refusal to read that
  program as the program being there. `0.1.0-rc.5` on Windows can't
  install `0.1.0-rc.6` by itself: install it by hand once, over it, which
  keeps the config, the models and the sign-ins. In `0.1.0-rc.6`.
- **`0.1.0-rc.6` is published** in the releases bucket on 28 November
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1795829987, signed with the release key, with `0.1.0-rc.6` first on the
  channel `test` and the five release candidates before it unchanged.
  Its ten packages were built on 28 November from commit
  `3a18cd5fe519f2b982548446a1096daf5ebb1864`, with no change not
  committed and no test feed. `release.py manifest` wrote `manifest.json`
  and `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`. They
  pin the Linux guest built from the commit that set the version, whose
  folder 6529 publishes as
  `bafybeib7pocppg4q5ae23w6gluvddq2r7wcp6gj2vh7o6vx4bjbnngandm`.
  6529's signing workflow signed the Windows installer, its uninstaller and
  the programs it installs, and signed and notarized the macOS disk image
  and the app in it. Each package went onto a computer with no 6529 AI on
  it and served `qwen3-0.6b`. A session in a Linux VM ran a command from
  the signed installer on Windows and from the signed disk image on a
  Mac, where the fit check and a LoRA ran too. On the Mac and the amd64
  `.deb`, `0.1.0-rc.5` from 6529.io installed `0.1.0-rc.6` by itself
  with Update now and kept the models and settings. On Windows
  `0.1.0-rc.5` said its updater wasn't set up, and `0.1.0-rc.6`
  installed by hand over it kept them, as deploy/release/README.md says
  under The packages' tests. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.6-macos-arm64.dmg` | 98,915,269 | `287734098691e19f181177b0287b2a0e4e25d63fb0aa41f17f950c71b2c583a7` |
  | `6529-ai-0.1.0-rc.6-windows-x64-setup.exe` | 98,979,856 | `6781dc57ced4ff7453a33c4ae6796e6924672bd0d01b367f8ce918fa2fc6908d` |
  | `6529-ai-0.1.0-rc.6-linux-x86_64-cpu.tar.gz` | 141,038,320 | `520619d28a9c47774666f6c1ce1deac8a38027bedc3324959d806f4b9d0d7756` |
  | `6529-ai_0.1.0-rc.6_amd64.deb` | 109,316,688 | `50a4cbf8a5bca8197c4600499fbd8663afdea93de291a7b990f6f000dbb6302d` |
  | `6529-ai-0.1.0-rc.6-linux-x86_64-cuda.tar.gz` | 1,254,300,594 | `9018e2c56bc895567c09ccaf10629e4b4e749a81720c7e2db858f919d8596609` |
  | `6529-ai-cuda_0.1.0-rc.6_amd64.deb` | 1,049,283,996 | `262328f01b7f217cef1ae7f6a33f8c8b6658ad844da819bd09af53b1cd8ccdf8` |
  | `6529-ai-0.1.0-rc.6-linux-arm64-cpu.tar.gz` | 119,615,640 | `1857a85485e534eb8e90caaa7a9017ae6e344289e69dc36f6185ce4a296c414f` |
  | `6529-ai_0.1.0-rc.6_arm64.deb` | 89,593,472 | `ac530873defe991ab86fbd7313eb3e94b5c36a90b0acfab4a5da5493d973ac46` |
  | `6529-ai-0.1.0-rc.6-linux-arm64-cuda.tar.gz` | 1,226,075,355 | `bf756cf9abf1625998283306d4481a3c98ca9e635227ee08653c76cc83a53006` |
  | `6529-ai-cuda_0.1.0-rc.6_arm64.deb` | 1,033,659,180 | `532f97366241655738c5441facb0fcf0e95480bbd053d1d76813bff853e68cdd` |
- **Sleeping sessions are in main for the next release candidate,** with
  Firecracker sessions that have no network device. A VM session sleeps
  only in a guest whose `ai6529-init` is built from this code. The guest
  `pins/guest.tsv` names, the one `0.1.0-rc.6` builds, is older: in it a
  session runs as before, and a sleep is refused, until a rebuilt guest
  is pinned.
- **The fit check counts working memory, and a black image is refused.**
  On an EC2 Mac with an M1 and 16 GB, `qwen3-0.6b` served beside
  `sdxl-base-1.0`. Their files, 7.6 GB, fit the 9.7 GB that Mac gives
  models. Each 512 by 512 image came back black, with HTTP 200.
  llama-server held a KV cache of 1,792 MiB for its 16,384 tokens and
  compute buffers of 417 MiB, and Metal refused sd-server memory as it
  decoded the image. The fit check now also counts what each engine
  holds beside its files, from the flags the service passes it. For a
  chat model that is its KV cache, by its context, cache types and GGUF
  headers, and its compute buffers, by the batch and vocabulary. An
  image model counts 2 GiB, and a speech model 1 GiB. With that, the
  models served at once can take all of the GPU's memory, all of a Mac
  GPU's part of the memory, or 75% of the memory without a GPU,
  `room_bytes` in `modelBudget`. Before a registry model's download, 128
  KiB a token stands in for its headers, and the service checks the
  model again once its files are here. The pair isn't started together
  on a 16 GB Mac: "with their working memory it and qwen3-0.6b need
  about 12.0 GB together, and this Mac has about 11.5 GB for models".
  The check holds back more pairs of chat models on a 16 GB Mac than
  before, such as `qwen3-4b-gguf` beside `gemma-4-e2b`. An image whose
  engine printed a GPU fault before its reply now gets HTTP 503 with
  `out_of_memory`, "The image model ran out of GPU memory. Stop other
  models, or try a smaller image.", and no picture, even when sd-server
  answered HTTP 200; each image waits up to 500 ms after its reply for
  such a line. The service's tests replay that Mac's numbers and the
  M1's lines. A test build on the same Mac held the image model at
  start, by the estimates, and refused to serve it with HTTP 409 once
  the chat model's file was there. Served anyway, its image got HTTP 503
  and no picture; alone, the image model made one that wasn't black.
- **`0.1.0-rc.7`** carries sleeping sessions: a session sleeps with its
  memory and wakes where it stopped, in Firecracker and gVisor on Linux,
  and the Provider screen shows a sleeping session with Wake. On a Mac
  the VM runner saves and restores a session's VM, which needs macOS 14
  or later and the person's screen unlocked. Firecracker sessions can run
  with no network device. It also carries the fit check that counts each
  engine's working memory beside its files, and HTTP 503 with
  `out_of_memory` in place of a black image. The workspace version is
  `0.1.0-rc.7`. Over `0.1.0-rc.3`, `0.1.0-rc.4` or `0.1.0-rc.6`, and over
  `0.1.0-rc.5` on Linux and the Mac, it installs by itself. Over
  `0.1.0-rc.5` on Windows, and over `0.1.0-rc.1` or `0.1.0-rc.2`, install
  it by hand once. Its packages pin the Linux guest built from the commit
  that set the version, whose `ai6529-init` a VM session needs to sleep.
- **A session's VM on Windows no longer stops while it boots.** One of
  four did in the release test of `0.1.0-rc.7`, 1.6 seconds in. That was
  a fresh Windows Server 2025 on AWS with nested virtualization. The
  guest's kernel had failed its check of the timer's interrupt ("MP-BIOS
  bug: 8254 timer not connected to IO-APIC") and routed the timer another
  way. OpenVMM's Windows Hypervisor Platform backend then panicked on that
  interrupt's type (`TryFromIntError(PosOverflow)`). The next start
  booted. OpenVMM's kernel command line now carries `no_timer_check`,
  which Linux sets by itself when it finds Hyper-V, so the kernel skips
  that check. In `0.1.0-rc.7`.
- **VMs on Linux run after the sandbox helper starts again.** A restart
  of both used to leave them failed now and then. In the release test of
  `0.1.0-rc.7`, after `systemctl restart 6529-ai-sandbox 6529-ai`, the
  service's VM offer failed with "sandbox.sock is missing" and stayed
  failed until it was turned off and on. systemd counted the helper as
  started as soon as its process forked, and the service, ordered after
  it, looked for the socket 1 ms before the helper listened. Sixteen
  restarts in a row failed 5 times on Ubuntu 24.04. The helper's unit now
  counts as started only once its socket is there, within 30 seconds; 8
  restarts with that wait all ran. At boot the two units start in the
  same order, with the same race. In `0.1.0-rc.7`.
- **`0.1.0-rc.7` is published** in the releases bucket on 29 November
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1795979124, signed with the release key, with `0.1.0-rc.7` first on the
  channel `test` and the six release candidates before it unchanged.
  Its ten packages were built on 29 November from commit
  `383e2d3ebe8286e9fcc3e7746ebe43ec731eb89a`, with no change not
  committed and no test feed. `release.py manifest` wrote `manifest.json`
  and `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`. They
  pin the Linux guest built from the commit that set the version, whose
  folder 6529 publishes as
  `bafybeigxme5rks7guwsvlbtkbuk2itmegeri2eabch322fth2tpuwibbpi`.
  6529's signing workflow signed the Windows installer, its uninstaller and
  the programs it installs, and signed and notarized the macOS disk image
  and the app in it. Each package went onto a computer with no 6529 AI on
  it and served `qwen3-0.6b`. On both Linux processors a session slept
  and woke in gVisor through the sandbox helper, and Firecracker sessions
  slept and woke with the x86_64 package's program. A session in a Linux
  VM ran a command from the signed installer on Windows and from the
  signed disk image on a Mac. On the Mac the fit check held back the pair
  that had made black images. A Mac session's sleep wasn't tested: the test
  Mac's screen was locked. On Linux, the Mac and Windows, `0.1.0-rc.6`
  from 6529.io installed `0.1.0-rc.7` by itself with Update now and kept
  the models and settings. Two earlier cuts, `539918d` and `4fdcb76`, were
  signed and never published; their tests found the two bugs above, fixed
  in `4fdcb76` and `383e2d3`, as deploy/release/README.md says under The
  packages' tests. Their SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.7-macos-arm64.dmg` | 99,207,298 | `37c5ea80a79a0a3dd157e754dfed5108ec63dd5958088c7d730cfad0c4cb00a0` |
  | `6529-ai-0.1.0-rc.7-windows-x64-setup.exe` | 99,148,888 | `8baa04cf4afbbba805fbbf4bb17263dae83a0e16f63b931de26c553944005bea` |
  | `6529-ai-0.1.0-rc.7-linux-x86_64-cpu.tar.gz` | 141,524,639 | `7685d5d5accec4429d3e9d4a3043352ac4083a45be2c30e4d075a48514a9fa22` |
  | `6529-ai_0.1.0-rc.7_amd64.deb` | 109,623,584 | `342476ae15236c58b3e4a8415730b2399c2cd3a6386225f6556dcc8ec8cfdbaf` |
  | `6529-ai-0.1.0-rc.7-linux-x86_64-cuda.tar.gz` | 1,254,802,274 | `65e615077f82fdd9ee68541c1d143830572b8b831ccbcd7d9beb514179aeee93` |
  | `6529-ai-cuda_0.1.0-rc.7_amd64.deb` | 1,050,562,620 | `e6e1fc234e1ffdc2fd02d73a9a2d91caf28baec538e0187489d3d232baa97939` |
  | `6529-ai-0.1.0-rc.7-linux-arm64-cpu.tar.gz` | 120,006,201 | `db4f9ee8a61b0540535b47a5a39f1152e06b9c17352b675c8b700c76d27224aa` |
  | `6529-ai_0.1.0-rc.7_arm64.deb` | 89,812,744 | `d6f052c681c2313d343baa630d6bc951604003259007bebf5f24291d35bfdc9a` |
  | `6529-ai-0.1.0-rc.7-linux-arm64-cuda.tar.gz` | 1,226,494,522 | `8b153cc559bc3b71854d7a00ce3ff459ea878659feaabb5df7ba0c13a1a96b8d` |
  | `6529-ai-cuda_0.1.0-rc.7_arm64.deb` | 1,032,876,100 | `af7f37ea9ecad674c369395f5a30ad48589427d5d6f72bacbb540454db8e1c09` |
- **`0.1.0-rc.8`** carries MCP both ways, vLLM and GPUs for gVisor
  sessions on Linux with NVIDIA GPUs, PyTorch image models in a session
  that reaches no host, Firecracker templates and its jailer,
  `6529-ai-cli bench` and `GET /metrics`, and the fixes of a security
  review: registry entries pass an engine only the flags on its list, no
  Firecracker VM starts in a folder a live VM holds, serving to the
  network from the page needs the jailer, template builds are bounded, a
  PyTorch run past its limit is stopped inside its session, and engines
  count GPUs in PCI bus order. MCP diagnostics hold no secrets, and a
  one-time approval is bound to its folder. A template whose adoption
  can't give the guest its own randomness and identity boots the session
  in its place. The workspace version is `0.1.0-rc.8`. Over `0.1.0-rc.3`,
  `0.1.0-rc.4`, `0.1.0-rc.6` or `0.1.0-rc.7`, and over `0.1.0-rc.5` on
  Linux and the Mac, it installs by itself. Over `0.1.0-rc.5` on Windows,
  and over `0.1.0-rc.1` or `0.1.0-rc.2`, install it by hand once. Its
  packages pin the Linux guest built from the commit that set the
  version, whose `ai6529-init` templates need.
- **Three faults `0.1.0-rc.8` ships with, from `0.1.0-rc.7`'s code.** On
  Linux, `apt purge` stops with exit status 128 from the post-removal
  script while `/var/lib/6529-ai-folders` holds a chat's folder; deleting
  the folder first, or after, lets it finish. On a GPU, llama-server takes
  the model's own context and more memory than the fit check counts, so
  a vLLM model beside it can fail to start. A restart of the sandbox
  helper alone leaves the service listing the sessions it ended, and a
  GPU one of them held stays held until the service restarts. The Linux
  guide and docs/models.md say what to do.
- **`0.1.0-rc.8` is published** in the releases bucket on 30 November
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1796038377, signed with the release key, with `0.1.0-rc.8` first on the
  channel `test` and the seven release candidates before it unchanged.
  Its ten packages were built on 30 November from commit
  `9cb9ea0c88de3a3de65691f25a4d3d26e751bd02`; main's merge of it,
  `16e2917`, has the same tree. No change was left uncommitted and no
  test feed was used. `release.py manifest` wrote `manifest.json` and
  `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`. They pin
  the Linux guest built from `98b9418`, the commit that set the version,
  whose folder 6529 publishes as
  `bafybeihhji325bpiudwytj2e3an53cf3vsnfr4s3bcalwncefa5t64lrfe`.
  6529's signing workflow signed the Windows installer, its uninstaller and
  the programs it installs, and signed and notarized the macOS disk image
  and the app in it. Each package went onto a computer with no 6529 AI on
  it and served `qwen3-0.6b`. On Linux, the Mac and Windows,
  `0.1.0-rc.7` from 6529.io installed `0.1.0-rc.8` by itself with Update
  now and kept the models, settings and sign-ins. deploy/release/README.md,
  under The packages' tests, says what each test showed. The SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.8-macos-arm64.dmg` | 100,626,844 | `df76ca6c4d652b6c7bf2b26467d67120a851ef1b70c886d244f9bfc0e0de189b` |
  | `6529-ai-0.1.0-rc.8-windows-x64-setup.exe` | 99,990,736 | `5feafad09532cc7a7b186d51a0d7abbe198b5c60876cbe596a5275661c36aa8f` |
  | `6529-ai-0.1.0-rc.8-linux-x86_64-cpu.tar.gz` | 143,243,021 | `337f761fdbe26258eaa33d9b9364232520067e92c48be3f58e8b9c178386ace2` |
  | `6529-ai_0.1.0-rc.8_amd64.deb` | 110,520,996 | `a415830f2d4e67765c45552b39b2cf99f7059e7192ed081703e1d7458af14671` |
  | `6529-ai-0.1.0-rc.8-linux-x86_64-cuda.tar.gz` | 1,256,571,008 | `028a5e443b64f97c648abc3cfd82fdb9eb85355a2274daac09c4be680b28360a` |
  | `6529-ai-cuda_0.1.0-rc.8_amd64.deb` | 1,052,722,408 | `ba62dd74615e614cf6e217325b7d235f2d88ed845afa4f6b76b0d0baf3eb966a` |
  | `6529-ai-0.1.0-rc.8-linux-arm64-cpu.tar.gz` | 121,611,530 | `9a56b9be2a6477e5cd4b6ce5dbcba6a9ce499dd206480709e458ce3d3701bfd7` |
  | `6529-ai_0.1.0-rc.8_arm64.deb` | 90,838,572 | `4652cd7ba4a18e3d10ad3458f182456566a23bf6540d0d46e07287c5603dba03` |
  | `6529-ai-0.1.0-rc.8-linux-arm64-cuda.tar.gz` | 1,228,122,784 | `d272d60772b2e26a960f1c65890f84ea65ff2c61c6c70973a7f1ec981c969c3a` |
  | `6529-ai-cuda_0.1.0-rc.8_arm64.deb` | 1,033,158,188 | `bb30c16c80922b0bf9cfb4072ddf6fbf15c7e9276e41f7e5b834ff76ff8fe4db` |
- **The Mac updater needs no developer tools.** From `0.1.0-rc.5` to
  `0.1.0-rc.8` it checked a disk image with `xcrun stapler validate`
  before Gatekeeper. stapler comes only with Xcode or its command line
  tools, and it asks Apple's CloudKit, so on a Mac without the tools, or
  with no way to CloudKit, it failed on a stapled disk image. The updater
  then refused that release for good: "V couldn't be installed: its disk
  image carries no stapled notarization". The disk images of
  `0.1.0-rc.5` to `0.1.0-rc.8` are all stapled, and the updates passed
  their tests because the test Mac has the command line tools. On such a
  Mac those releases can't update themselves; installing the first
  release with this change by hand once ends it. The updater now asks
  Gatekeeper alone, `spctl -a -t open --context
  context:primary-signature`, which comes with every Mac, reads the
  stapled ticket with no network and must name "Notarized Developer ID".
  A test fails if the Mac updater runs a program that not every Mac has.
  `6529-ai-cli update check-disk-image FILE` runs the updater's check on
  a disk image, and `test-macos-app.sh`, given the release's disk image
  in `DMG`, runs it with the developer tools out of reach and the network
  denied. `release.py feed` refuses a disk image whose code signature
  holds no stapled ticket.
- **`0.1.0-rc.9`** fixes code that earlier releases shipped. A session's
  checkpoint holds its workspace's files alone: each entry is read
  without following links, links stay links, and names that aren't UTF-8
  keep their bytes. A checkpoint records which app key's sessions wrote
  it, and another app key can't start a session from it by its SHA-256
  alone. One session runs at a time per ID, whatever its case. Each run
  of a session keeps its own egress records. Unregistering a proxy
  client, or stopping its session, closes its open tunnels and
  connections. The page signs in with a session in
  `Authorization: Session`, kept in the browser's storage, and no cookie
  signs it in. The folder tool writes through a temporary file it makes
  new. On the network, a key a newer authorization leaves out is
  refused, and streamed replies stop at 16 MiB. App keys reach network
  models by ID only, and a reply whose receipt doesn't check isn't
  taken. A provider admits a stream before it holds anything for it,
  limits received documents and offers, and stops writing when the
  requester cancels. The Noise handshakes use snow 0.10.2, for
  RUSTSEC-2026-0626. Windows Setup runs its scripts from a temporary
  folder of its own and refuses an install folder that others than the
  administrators can change; the Stop task carries its command. The
  approval card for a call to the person's own MCP server shows the
  call's full arguments. The Mac updater checks a disk image with
  Gatekeeper alone. `apt purge` with a chat's folder left finishes,
  llama-server gets a context on Linux too, and the service drops the
  sessions a restarted sandbox helper ended. The release tools check
  each build record and signature, and publishing fails closed. The
  workspace version is `0.1.0-rc.9`. Over `0.1.0-rc.3` and later it
  installs by itself, except on a Mac without Xcode's command line tools,
  over `0.1.0-rc.5` on Windows, and over `0.1.0-rc.1` or `0.1.0-rc.2`,
  where it installs by hand once. After the update the page signs in
  once more. Its packages pin the Linux guest built from the commit that
  set the version.
- **`0.1.0-rc.9` is published** in the releases bucket on 4 December
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1796410274, signed with the release key, with `0.1.0-rc.9` first on the
  channel `test` and the eight release candidates before it unchanged.
  Its ten packages were built on 4 December from commit
  `34e98cefd3f0d29a99f8f93092a24dd9ff2bc3e5`; main's merge of it,
  `37e12a4`, has the same tree. No change was left uncommitted and no
  test feed was used. `release.py manifest` wrote `manifest.json` and
  `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`. They pin
  the Linux guest built from `f92b251`, the commit that set the version,
  whose folder 6529 publishes as
  `bafybeibdyugjwvdx3vsufbrfn7casqevz6errqxihv4urzvm3q7xs6ij2q`.
  6529's signing workflow signed the Windows installer, its uninstaller
  and the programs it installs, and signed and notarized the macOS disk
  image and the app in it. Each package went onto a computer with no
  6529 AI on it and served `qwen3-0.6b`. On Linux, the Mac and Windows,
  `0.1.0-rc.8` from 6529.io installed `0.1.0-rc.9` with Update now and
  kept the models and settings; the page signed in once more.
  deploy/release/README.md, under The packages' tests, says what each
  test showed. The SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.9-macos-arm64.dmg` | 100,811,469 | `2c7fed9a94f2567b07ce0df5941e1ac9ecaf4488c1c73876726279b7d31a25b6` |
  | `6529-ai-0.1.0-rc.9-windows-x64-setup.exe` | 100,100,680 | `d5965b065f8b89f561c52ba2f75f7221975d1fe40074344b4dda68d783683004` |
  | `6529-ai-0.1.0-rc.9-linux-x86_64-cpu.tar.gz` | 143,379,960 | `19b30669eb7bb9bc9a41040ad5510e40d6bab854915ad80640f0b9e84144c18f` |
  | `6529-ai_0.1.0-rc.9_amd64.deb` | 110,635,460 | `0763753493286c1c2742d093cb8088d1f9566c050def33de460e4d45f315c230` |
  | `6529-ai-0.1.0-rc.9-linux-x86_64-cuda.tar.gz` | 1,256,714,326 | `d31f9971c4a1ef6bd2f0482d8e0d143ab062cde0203935a7f03f2113111977a7` |
  | `6529-ai-cuda_0.1.0-rc.9_amd64.deb` | 1,052,460,316 | `9d99ca6daeeca0de1f81fdc5df1c3110276bf233d3ab853a19bc10375c2f982c` |
  | `6529-ai-0.1.0-rc.9-linux-arm64-cpu.tar.gz` | 121,742,652 | `9ede8872fc4df5c39c4be30577a5a32c8e119d35be6f59d2d1ec42d97ae0869d` |
  | `6529-ai_0.1.0-rc.9_arm64.deb` | 90,960,424 | `765c1420e9fd73ead70d382c59cbf09524696cd56b7eb630e4221a47bb235161` |
  | `6529-ai-0.1.0-rc.9-linux-arm64-cuda.tar.gz` | 1,228,357,937 | `970add9a2d56e0419707a4f5babb202f8f2d84bbfd749ae2481f01a98e3c33bf` |
  | `6529-ai-cuda_0.1.0-rc.9_arm64.deb` | 1,033,547,032 | `b17e6af8a11e16beddf6c1b3dca893dd00eab335ee5dcd18520f5489ed09772a` |
- **`0.1.0-rc.9.1`** fixes how an update reads the model registry, and
  moves six libraries to newer releases. An update keeps the config,
  whose `[registry] index` named the index of the release first
  installed; the service now reads its own release's index in place of
  any index an earlier release's config named (`SHIPPED_INDEXES`), and
  keeps an index someone chose. Checkpoints, and the guest agent's
  restore in a VM, read tars with tar 0.4.46, for GHSA-3pv8-6f4r-ffg2:
  0.4.45 applied a pax header's keys to a GNU long name after it. Every
  crate computes SHA-256 with sha2 0.11.1, and known-answer tests show
  each hash unchanged. toml 1.2.3, safelog 0.10.2, libp2p 0.57.1 and
  ed25519-zebra 5.0.1 come from Dependabot. The workspace version is
  `0.1.0-rc.9.1`, which the updater, `release.py` and dpkg order after
  `0.1.0-rc.9` and before `0.1.0-rc.10`. Over `0.1.0-rc.3` and later it
  installs by itself, in the cases of `0.1.0-rc.9`'s notes. Its packages
  pin a new Linux guest, built from `19e0b1d`, the commit that set the
  version.
- **`0.1.0-rc.9.1` is published** in the releases bucket on 5 December
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1796436334, signed with the release key, with `0.1.0-rc.9.1` first on
  the channel `test` and the nine release candidates before it
  unchanged. Its ten packages were built on 5 December from commit
  `ca91cbbe6dd6b2f4d31a0db10edb48bf80b3b998`, the head of #12, while its
  checks ran; main's squash merge of it, `5e987f4`, has the same tree,
  `414025d`. No change was left uncommitted and no test feed was used.
  `release.py manifest` wrote `manifest.json` and `SHA256SUMS` with
  neither `--allow-dirty` nor `--allow-mixed`. They pin the Linux guest
  built from `19e0b1d`, whose folder 6529 publishes as
  `bafybeih3yii3ls22s2hcj3xmrl4wtiobaqhp6kugjvima6h4vd4u7ctvci`. 6529's
  signing workflow signed the Windows installer, its uninstaller and the
  programs it installs, and signed and notarized the macOS disk image
  and the app in it. Each package went onto a computer with no 6529 AI
  on it and served `qwen3-0.6b`. On Linux, the Mac and Windows,
  `0.1.0-rc.9` from 6529.io installed `0.1.0-rc.9.1` with Update now and
  kept the models, the settings and the page's sign-in.
  deploy/release/README.md, under The packages' tests, says what each
  test showed. Where each change ran in its release test:

  | Change | Systems | Where it ran |
  | --- | --- | --- |
  | An update reads its own release's registry index | Every system | The update from `0.1.0-rc.9` on Linux, the Mac and Windows, with `0.1.0-rc.7`'s index in the config |
  | Checkpoints read with tar 0.4.46 | Every system | Both `.deb`s in gVisor, the disk image and the installer in a Linux VM, and the update from `0.1.0-rc.9` on each system |
  | A new Linux guest | macOS, Windows, Firecracker on Linux | The disk image and the installer in a Linux VM; Firecracker under its jailer on a `c8i.2xlarge` with nested virtualization |
  | sha2 0.11.1, every SHA-256 unchanged | Every system | Known-answer tests on sha2 0.10.9 and 0.11.1; checkpoints of `0.1.0-rc.9` restored here with the same SHA-256 |
  | toml, safelog, libp2p and ed25519-zebra | Every system | Every package's install test, the network's own tests in CI, and `ai-keys`', `ai-receipts`' and `ai-pay`'s tests |

  The SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.9.1-macos-arm64.dmg` | 100,867,389 | `ed3a87758cff20eb9ee09936a65a8a4ed529b1bf92b1840eb69a94450b51b85f` |
  | `6529-ai-0.1.0-rc.9.1-windows-x64-setup.exe` | 100,151,240 | `6159b155c13e50bd892528f24ba37ace61ab5925cbeea11a50c9bb8aad3f4828` |
  | `6529-ai-0.1.0-rc.9.1-linux-x86_64-cpu.tar.gz` | 143,448,854 | `bae0111695aff7b6b4eada674c6728bc6675b9aca6d9a13a5036b1d64a4d7c88` |
  | `6529-ai_0.1.0-rc.9.1_amd64.deb` | 110,687,228 | `c36d81744690040a9c729764eda739472c2b29d1196d151c8f94227066cc80d9` |
  | `6529-ai-0.1.0-rc.9.1-linux-x86_64-cuda.tar.gz` | 1,256,802,422 | `9d1a0ba6b43e34857582445d6b2238655bb10a291522087fbff33cd9768f5127` |
  | `6529-ai-cuda_0.1.0-rc.9.1_amd64.deb` | 1,052,693,352 | `470f48cfbf5d11b5205237fd00421c01709ed930a7de800b2cecc4234eabe40b` |
  | `6529-ai-0.1.0-rc.9.1-linux-arm64-cpu.tar.gz` | 121,817,880 | `720615913db709487d16a5f875b75bb9a530c6e85d719985d3cc77a488aa3e01` |
  | `6529-ai_0.1.0-rc.9.1_arm64.deb` | 90,973,072 | `973f9e569c90176864015a0d30ce476baf9c9149249d14c66ef6c06d751d3c21` |
  | `6529-ai-0.1.0-rc.9.1-linux-arm64-cuda.tar.gz` | 1,228,414,646 | `c541fb133382cdcc3d69ff4a94e0d7d60b71fb885290bab14fa0df045c7de5e8` |
  | `6529-ai-cuda_0.1.0-rc.9.1_arm64.deb` | 1,033,794,868 | `7cdaa235857d64006767046d591528d61df61f3f76e86e6570343d281cff5adf` |
- **`0.1.0-rc.10`** puts the 6529 AI network in the page, with a receipt
  the provider signs for the part of each reply it serves. Provider, Network sets
  what only the config set before: the transport, the models this
  computer offers, whom it serves and the providers it uses, and it shows
  each provider's state and round trip. The network stays off until it is
  turned on there. An update keeps the config: the page shows the network
  screens when the config's `[network]` section is the one earlier
  releases wrote, and keeps them hidden when its owner changed that
  section. Between two computers on this release, a provider signs a
  receipt for the part of a reply it served, with the model it names,
  the tokens in and out, and the times; when a second provider finishes
  a reply, each signs for its own part. The requester keeps it and checks it later, and it
  doesn't prove which model wrote the reply. The Network section's
  Receipts card lists them, and Chat marks a reply another computer
  served. Vouchers are signed for 0, so no money moves. A computer on
  `0.1.0-rc.9.1` serves this release and is served by it, with no
  receipt. Chat reads a reply aloud with `chatterbox-turbo`, a
  text-to-speech model from the registry, in llama.cpp's server on this
  computer, and apps can ask `POST /v1/audio/speech`. The Mac app carries
  MLX, as above. llama.cpp reuses prompts on the CPU, and on NVIDIA GPUs
  sizes its request slots from the memory free and uses a draft model for
  `qwen3-vl-8b`; each is a switch in the config's `[speed]` table. Each
  request to an engine on this computer opens its own connection. On
  64-bit ARM, a streamed request sent as the one before it ended
  sometimes failed with HTTP 503 "did not answer": 9 of 2,079 with
  `0.1.0-rc.9.1` in a benchmark on an AWS `c7g.2xlarge`. On Linux a
  session can start from a container image named by its digest, in
  gVisor or Firecracker, and a name with a tag alone is refused. On a Mac
  a session sleeps and wakes while its person is at an unlocked screen,
  and its sleep is refused while the screen is locked. With `[chain]` on,
  6529 AI reads the provider records and the model list of the 6529
  chain, which runs on $fake6529, a test currency of no value. `[chain]`
  is off unless the config turns it on, and off, no chain code runs. The
  tray icon on Windows and the menu bar icon on the Mac use tao 0.38 and
  tray-icon 0.28. 6529's signing workflow refuses an app that holds a
  link, or a program built for any processor but arm64. MLX's Python
  runtime brought three links and protobuf's universal
  `_message.abi3.so`, so `build.sh` names the runtime's program
  `bin/python3`, drops `lib/pkgconfig` and keeps the arm64 half of each
  universal file (#34). Its `check_signable` stops a macOS build at a
  link, or at a program not built for arm64 alone, once the stage is
  complete (#35). The signing workflow changed too: it signs MLX's 36
  Mach-O files under `engines/mlx`, which it lists by path. The workspace
  version is `0.1.0-rc.10`, and dpkg orders its `.deb`'s `0.1.0~rc.10`
  after `0.1.0~rc.9.1` and before `0.1.0`. Over `0.1.0-rc.3` and later it
  installs by itself, in the cases of `0.1.0-rc.9`'s notes. Its packages
  pin a new Linux guest, built from `b1fa13d`, the commit that set the
  version.
- **`0.1.0-rc.10` is published** in the releases bucket on 6 December
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1796556443, signed with the release key at 11:27 UTC and published at
  11:32 UTC. It lists `0.1.0-rc.10` first on the channel `test`, with its
  13 files, and the ten release candidates before it unchanged. 6529.io
  served the list and its signature byte for byte with the pair
  `b234f61cdf853e850d0df7be48a7d599`, and the signature checked.
  6529.io/ai names `0.1.0-rc.10` and links its files, and six of them
  downloaded from there matched: the installer, the disk image, the amd64
  `.deb`, `SHA256SUMS`, `manifest.json` and `NOTES.md`. The command line
  of `0.1.0-rc.9.1`, `6529-ai-cli update check --feed`, accepted the
  served list and listed `0.1.0-rc.10` first. A fresh install of the
  published `.deb` of `0.1.0-rc.9.1`, with its config as shipped,
  offered `0.1.0-rc.10` from 6529.io's list at that sequence. Its ten packages were built
  on 6 December from commit `6012f4f5cb4abd8652152626d4fb3df12788b3cd`,
  the head of #35; main's squash merge of it, `12dcad3`, has the same
  tree, `ac553c2`. No change was left uncommitted and no test feed was
  used. `release.py manifest` wrote `manifest.json` and `SHA256SUMS` with
  neither `--allow-dirty` nor `--allow-mixed`. They pin the Linux guest
  built from `b1fa13d`, whose folder 6529 publishes as
  `bafybeielbrvwwoceilolhfom7sokitr5cbbj7jtsbnwi7pzztlotzlj5ry`. 6529's
  signing workflow signed the Windows installer, its uninstaller and the
  programs it installs. It signed and notarized the macOS disk image and
  the app in it, and signed the app's 43 Mach-O files: the seven programs
  and MLX's 36. Each package went onto a computer with no 6529 AI on it
  and served a model from the registry, which answered a chat. On Linux,
  the Mac and Windows, `0.1.0-rc.9.1` from 6529.io installed
  `0.1.0-rc.10` with Update now and kept the models, the settings and the
  page's sign-in, and the page showed the network screens with the
  network off. deploy/release/README.md, under The packages' tests, says
  what each test showed. Where each change ran in its release test:

  | Change | Systems | Where it ran |
  | --- | --- | --- |
  | The network in the page, with signed receipts | Every system | Two computers on this release, the amd64 `.deb` and the x86_64 `.tar.gz`, set up through the page's routes, and a third on `0.1.0-rc.9.1`; the page in Chromium on Linux and the Mac |
  | Read aloud and `POST /v1/audio/speech` | Every system | The amd64 `.deb`, the CUDA `.deb` on an NVIDIA L4, the disk image and the installer; Read aloud in Chromium on Linux and the Mac, and in Edge on Windows |
  | MLX | macOS 14 or later | The signed disk image on an M1 with macOS 15.8.3: `qwen3-4b-mlx-4bit` answered, and the fit check held it back with a context of 65,536 tokens |
  | A connection per request to an engine, and llama.cpp's `[speed]` switches at their defaults | Every system | `bench` with `qwen3-0.6b`: 245 requests on the arm64 `.deb`, 98 on the amd64 `.deb` and 98 on the L4, none failed |
  | Sessions from container images | Linux | `deploy/aws/oci-test.sh` with the `6529-ai` and runsc of the x86_64 `.tar.gz`, 26 of 26 checks with and without the sandbox helper; a gVisor session on the amd64 `.deb` |
  | A Mac session's sleep, refused at a locked screen | macOS 14 or later | `test-macos-sleep.sh` with the signed app at an unlocked screen, and a sleep refused at a locked one |
  | `[chain]` | Every system | The amd64 `.deb`: off, no connection to the chain; on, the chain's provider records read |
  | tao 0.38 and tray-icon 0.28 | macOS, Windows | The menu bar icon's menu on the Mac; the tray icon's Stop and Start, clicked, on Windows |
  | A new Linux guest | macOS, Windows, Firecracker on Linux | The disk image and the installer in a Linux VM; `deploy/aws/sleep-test.sh` with Firecracker under its jailer on a `c8i.2xlarge` with nested virtualization |

  The SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.10-macos-arm64.dmg` | 263,749,288 | `79d0211248f9f3484b9be83201f6250cded8bc20e4217f750ca20892f0d0148e` |
  | `6529-ai-0.1.0-rc.10-windows-x64-setup.exe` | 100,791,088 | `356c69f9d028f57812a31ef8aec347a5ef22cfcdf29fcfc2abca830ef54ff27a` |
  | `6529-ai-0.1.0-rc.10-linux-x86_64-cpu.tar.gz` | 144,716,729 | `06e0f85aba0be89e3617ec8fd82c715f3dc53019fbc1b1212682a7a9b40eb963` |
  | `6529-ai_0.1.0-rc.10_amd64.deb` | 111,756,088 | `0c9f60578d6be494e330d84834396b94f58b30ed5ebf1006031956b6986f3acd` |
  | `6529-ai-0.1.0-rc.10-linux-x86_64-cuda.tar.gz` | 1,258,127,635 | `ad59436d3267c64d8e2acc2b83ad98b14f89f14648baf320931a3ff87b134c6c` |
  | `6529-ai-cuda_0.1.0-rc.10_amd64.deb` | 1,051,416,804 | `ba5ee78c500aa18ff53312c63d9b8b0595baf8dbd63e3eca9880757dd9263ca4` |
  | `6529-ai-0.1.0-rc.10-linux-arm64-cpu.tar.gz` | 122,933,642 | `9c4fef26adb07fe46f2d3ef1e26f438df0a77a888d84cf83a45fe64ecde3c6c3` |
  | `6529-ai_0.1.0-rc.10_arm64.deb` | 91,577,060 | `5800c1ec266dd97d1c1570da1d8654fb7b004355d521e52cefac595d8423a6fc` |
  | `6529-ai-0.1.0-rc.10-linux-arm64-cuda.tar.gz` | 1,229,556,638 | `f67e6ebf9349ae210d68e2a4e9aa722f154ada127b7c68a4f3b48afda65d799b` |
  | `6529-ai-cuda_0.1.0-rc.10_arm64.deb` | 1,034,081,224 | `1d5dbcd77dde9d7e40776ea4b8623c3e45245874bfc149371ee414f2b37200fa` |
- **`0.1.0-rc.11`** puts a $fake6529 wallet in the app, and builds paid
  requests over the 6529 chain's payment channels, which the chain
  doesn't run yet. With `[chain]` on, the service keeps a chain wallet:
  one secp256k1 key, sealed under its owner's passphrase in
  `keys/chain-wallet.json` with PBKDF2-HMAC-SHA256 over 600,000 rounds
  and XChaCha20-Poly1305. The page's chain cards and `6529-ai-cli chain
  wallet` make or import it, show its balance and the credits the chain
  holds for it, claim them (`PENDING_CLAIM`) and send $fake6529
  (`BALANCE_TRANSFER`). Put this computer on the chain signs the
  account's authorization of this computer's serving key with the
  wallet, and waits up to 4 minutes for this computer to serve on the
  network. It then sends `PROVIDER_REGISTER`, or `PROVIDER_UPDATE` for a
  record already there, and `SERVING_GRANT` once that one is final. A
  provider prices every model it offers with `price_in_per_m` and
  `price_out_per_m` in `[network]`, in $fake6529 for a million tokens.
  Offers carry the prices only when they are set, so a free offer reads
  and hashes as before. A requester opens a channel to the provider's
  account (`CHANNEL_OPEN`) for 1 hour to 90 days, under its pay key. It
  pays each request to a priced model with vouchers signed for the
  chain's NETWORK_ID, and the provider sends no token past what they
  cover. After each paid request the provider signs a close at what it
  charged, and the requester's Close sends the newest one
  (`CHANNEL_CLOSE_COOP`). While its wallet is unlocked, the provider
  claims its best voucher (`CHANNEL_CLAIM`) by itself once a channel's
  streams pause. `GET /ai/v1/chain/channels`, the page's Payment
  channels card and `6529-ai-cli chain channels` list both sides. The
  service reads the operations the chain runs from `/v1/ops`, and
  refuses to open a channel while they lack `CHANNEL_OPEN`. On 7
  December 2026 the chain ran rule version 12, with none of the three
  channel operations. A priced model refuses a request that comes with
  no channel, and the requester then tries its next provider.
  `deploy/aws/channels-rehearsal.sh` runs the provider's or the buyer's
  side of a paid exchange from a throwaway wallet on a fresh Ubuntu
  machine, or both sides on one machine. 6529's release list carries a
  second signature, by an ML-DSA-87 key in AWS KMS, as its last member
  (#42). `release.py sign-feed` adds it before the ECDSA signature, and
  a publish with the release key refuses a list without it. The service
  and the updater check it after the ECDSA signature and log what they
  find, and refuse no list on it. `6529-ai-cli update check
  --feed` prints the same line, and exits 1 when the list's
  co-signature doesn't verify with this release's key. `0.1.0-rc.3` to
  `0.1.0-rc.10` read a co-signed list as the list without that member.
  The workspace version is `0.1.0-rc.11`, and dpkg orders its `.deb`'s
  `0.1.0~rc.11` after `0.1.0~rc.10` and before `0.1.0`. Over
  `0.1.0-rc.3` and later it installs by itself, in the cases of
  `0.1.0-rc.9`'s notes. Its packages pin a new Linux guest, built from
  `25e61bd`, the commit that set the version.
- **`0.1.0-rc.11` is published** in the releases bucket on 7 December
  2026. 6529.io serves `feed/releases.bundle.json` at sequence
  1796635164, signed with the release key and co-signed with the
  ML-DSA-87 key at 09:19:24 UTC, and published at 15:52:39 UTC. It is
  the first list 6529 published with the co-signature. It lists
  `0.1.0-rc.11` first on the channel `test`, with its 13 files, and the
  eleven release candidates before it unchanged. 6529.io served the list
  and its signature byte for byte with the pair
  `7955c99c5096677588a7237693c79a24`, and the signature checked.
  `0.1.0-rc.11`'s `6529-ai-cli` verified the co-signature of the served
  list. 6529.io/ai names `0.1.0-rc.11` and links its files, and six of
  them downloaded from there matched: the installer, the disk image, the
  amd64 `.deb`, `SHA256SUMS`, `manifest.json` and `NOTES.md`. A fresh
  install of the published `.deb` of `0.1.0-rc.10`, with its config as
  shipped, read 6529.io's list at that sequence and offered
  `0.1.0-rc.11`. Its ten packages were built on 7 December from commit
  `c591e75ec0311a1f7c050dcd537092a078329fa1`, which adds the pins to
  `2c93dbe`, the head of #42. #48's head, `76aecfa`, merges main into it
  with the same tree, `2c65743`, and main's squash merge of #48,
  `c0b9def`, has that tree too. No change was left uncommitted and no
  test feed was used. `release.py manifest` wrote `manifest.json` and
  `SHA256SUMS` with neither `--allow-dirty` nor `--allow-mixed`. They pin
  the Linux guest built from `25e61bd`, whose folder 6529 publishes as
  `bafybeidzwrkmortwprlfhezfpgschib2o3e7k5c5rvgbp6wbrcah54574a`. 6529's
  signing workflow signed the Windows installer and the programs it
  installs. It signed 43 Mach-O files in the macOS app, then the app,
  and notarized and stapled the app and the disk image. Each package
  went onto a computer with no 6529 AI on it and served `qwen3-0.6b`
  from the registry, which answered a chat. On Linux, the Mac and
  Windows, `0.1.0-rc.10` from 6529.io installed `0.1.0-rc.11` with Update
  now from a co-signed copy of the list, in 275, 424 and 252 seconds.
  Each kept the config, the served models, the keys, the app key and the
  page's sign-in, and the page showed the network screens with the
  network off. A computer on `0.1.0-rc.10` with its network on took the
  same update in 180 seconds and kept the network on. Two computers on
  this release and one on `0.1.0-rc.10` served each other over the
  network, each reply with a signed receipt.
  deploy/release/README.md, under The packages' tests, says what each
  test showed. Where each change ran in its release test:

  | Change | Systems | Where it ran |
  | --- | --- | --- |
  | The chain wallet and the provider setup in one step | Every system | The amd64 `.deb` with `[chain]` on made a throwaway wallet with no $fake6529. No claim, transfer or provider setup ran from a package. Before the release, a build of #40 claimed a held credit and registered provider 2 |
  | Paid requests on payment channels | Every system | The amd64 `.deb`: an open to provider 2 refused with HTTP 409, as rule version 12 runs no channel operation. On the network, a provider with prices set refused a request with no channel, and the next provider served it |
  | The release list's co-signature | Every system | The published list: `0.1.0-rc.11`'s `6529-ai-cli` verified it, and a fresh `0.1.0-rc.10` read it and offered `0.1.0-rc.11`. The update tests' co-signed list installed on Linux, the Mac and Windows |
  | A new Linux guest | macOS, Windows, Firecracker on Linux | The disk image and the installer in a Linux VM; `deploy/aws/sleep-test.sh` with Firecracker on a `c8i.2xlarge` with nested virtualization |

  The SHA-256s:

  | Package | Bytes | SHA-256 |
  | --- | --- | --- |
  | `6529-ai-0.1.0-rc.11-macos-arm64.dmg` | 264,780,632 | `a4c6839edde78e40625bf8066ad6d61cc0e0519ce32a65f820e3257bb1057f5f` |
  | `6529-ai-0.1.0-rc.11-windows-x64-setup.exe` | 101,033,848 | `fc599f73e7f18a07e0116b0f90a7a395c602731f93bf8773941ef2e7002fcb27` |
  | `6529-ai-0.1.0-rc.11-linux-x86_64-cpu.tar.gz` | 146,047,380 | `1e95ae03d48fb6491f7243024e114def73c356cc231d16641eefd26018903602` |
  | `6529-ai_0.1.0-rc.11_amd64.deb` | 112,425,996 | `f1e93ff6e1570bbd0e25afd55d158c54358aae99c62eb87b53503c04e87d9ac6` |
  | `6529-ai-0.1.0-rc.11-linux-x86_64-cuda.tar.gz` | 1,259,369,622 | `0cc56f810ba7b08ad3b4f342001aa9b548693a33dbf85bd43ffc4a929431ab5c` |
  | `6529-ai-cuda_0.1.0-rc.11_amd64.deb` | 1,052,586,612 | `439fb27cf287d6ccfcac71e7da40815af57a858de8a3ab83a0182e2e90c3753c` |
  | `6529-ai-0.1.0-rc.11-linux-arm64-cpu.tar.gz` | 124,157,163 | `a78ed5f1cc24b8bdec8e1b565e7f4b016fc42192182d59ab1a92fe88e7936a48` |
  | `6529-ai_0.1.0-rc.11_arm64.deb` | 92,193,700 | `3f26b1ca3c1a9022b2c777eb6478d7b7dc70e4985b1edeb0179cf18790b9c1ac` |
  | `6529-ai-0.1.0-rc.11-linux-arm64-cuda.tar.gz` | 1,230,670,425 | `3a83b179b05bdc3f6669d72a2445edda8156d68dfc568f90136a98c7a4de7d22` |
  | `6529-ai-cuda_0.1.0-rc.11_arm64.deb` | 1,034,431,500 | `08f9dd8a3c7d7abc5ebb55e72b8845034560226042cad56261cefaf50d385d38` |
