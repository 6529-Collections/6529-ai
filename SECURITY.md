# Security policy

6529 AI runs other people's AI agents on a provider's machine and sends
their traffic to the internet. A flaw can give a stranger code execution
on someone's computer, read an agent's traffic, or let one agent reach
another. Report one privately, so that it can be fixed before it is
public.

## Report a vulnerability

Report privately, never in a public issue, pull request, chat or post.
Use either route:

- GitHub's private vulnerability reporting: the repository's
  **Security** tab, then
  [Report a vulnerability](https://github.com/6529-Collections/6529-ai/security/advisories/new).
  Only you and the repository's maintainers see the report. GitHub
  offers the form on public repositories only.
- A direct message to the owner, `@punk6529`, on 6529.io. It works
  whether or not the form does.

Keep the details out of public channels, waves included.

Please include:

- the commit you tested (`git rev-parse HEAD` prints it) and the
  platform;
- what an attacker can do, and what they need first. That can be an
  agent inside a session, a web page the provider visits, an app key, a
  position on the network, or a malicious model host or upstream;
- steps or a proof of concept against your own machine, never someone
  else's;
- whether you want credit, and under which name.

Never send a real API key, token or password. Test values are fine.

What happens next:

- We acknowledge a report within 3 working days and keep you told of
  progress.
- We agree a disclosure date with you. The default is 90 days after the
  report, or the day a fix ships if that is sooner.
- The fix lands on `main`, and the advisory follows on GitHub, with
  credit unless you ask otherwise.

There is no bug bounty.

## Supported versions

The newest release candidate on 6529.io/ai and the latest commit on
`main` are supported. From 0.1.0-rc.3, a release updates itself
(docs/updates.md); reports against an older release candidate are
answered for the newest.

## Scope

In scope: the code in this repository, and what it does on a provider's
machine and on the network.

- **Escaping a session.** Any way an agent inside a gVisor, Firecracker
  or other VM session reaches the host, another session, the host's network or the
  cloud's metadata service, other than through the egress proxy.
- **The egress proxy.** Bypassing the requester's policy or the provider's
  limits, or reaching private or link-local addresses through it. Writing
  a session's records or kept bodies past the provider's limits. Leaking
  credentials to the sites a session visits. Changing the egress records
  without breaking their hash chain. Getting a credential route's secret
  into a session, a record, a log or an answer of the API, using a route
  the session wasn't given, or sending a route's request outside its base
  URL. Under TLS recording: getting a certificate authority's key out of
  the proxy, getting a certificate for a host its name constraints don't
  permit, or reaching a host the policy refuses through a tunnel to
  another.
- **The API.** Using it without a valid owner token, app key, API key or
  session.
  An app key reaching beyond its models, days or origins. DNS rebinding,
  or a web page driving the local API. The management API answering on a
  public address in gateway mode.
- **The chat page.** Script running from model output, or from anything
  else the page displays.
- **Sign-in and the account.** Signing a browser in without a link, or
  using a session from another site. Getting the service to keep an
  authorization the account's wallet didn't sign, or reading the serving
  key without access to the data folder.
- **Model downloads.** Getting a file kept whose size or SHA-256 differs
  from its pin, or writing outside the models folder.
- **The model registry.** Getting the service to take an index whose
  bytes don't hash to the CID its config names. Getting it to take a
  manifest that doesn't match the index, from a gateway or a peer.
- **IPFS.** Answering a proof of holding without the challenged blocks, or
  pinning past the configured limits. Using Kubo's RPC API without the
  service's secret. Getting a registry model's files pinned, or the model
  offered on the network, where its license excludes the territory the
  config states.
- **Checkpoints and restores.** Getting a restore to unpack a tar whose
  SHA-256 differs from the one the request names. Getting it to write
  outside the session's workspace, or to make a device, a hard link or a
  setuid file. Restoring, from the network, a checkpoint another
  requester or the provider's owner made, reading a checkpoint on IPFS
  without its key, or keeping more checkpoints than the provider's limit
  for one requester.
- **Commands run as root.** Getting the service to run a command that
  `ai-host`'s `privileged` module didn't plan, or to plan one from an
  agent's input without checking it. Getting the sandbox helper to run a
  command or mount a host path it didn't plan, or to boot an image from
  outside its images folder. Getting it to set a limit past its config,
  or to answer anyone but root and the service's group.
- **Upstream keys.** A closed model provider's key reaching an agent, a
  log or anyone but that provider.
- **The 6529 AI network.** Getting a computer to keep a provider document
  whose authorization the account's wallet didn't sign, that names
  another network, or that doesn't list its signing key. Serving a
  request a provider's lists refuse. Reaching a provider's engine, API or files beyond the chat request.
  Growing a computer's memory or connections without bound from one peer.
  Forging a receipt, a typed receipt, an hourly leaf or a path to one,
  a voucher, or an account proof for a request. Reaching another
  requester's session, starting a session or a tunnel the provider's
  lists refuse, or getting a provider's proxy to connect where its policy
  or the session's refuses. Running a session from the network as a user
  the provider's `session_uids` doesn't list. Getting a computer to dial
  an address its providers list doesn't give, or getting its Kubo to
  dial a private or loopback address from a document without
  `dial_private_addrs`. Getting a requester to take a document for
  another peer than the one that answered, or for another account than
  its list names. Passing a proof of holding with a block the seed
  didn't choose.
- **The build.** CI, the pinned dependencies (`deny.toml`), the pinned
  downloads under `pins/`, and the scripts under `deploy/`.

Out of scope, but tell us if 6529 AI makes them worse:

- bugs in llama.cpp, whisper.cpp, stable-diffusion.cpp, MLX, mlx-lm,
  Kubo, gVisor, Firecracker, OpenVMM or Windows' hypervisor themselves
  (report those upstream);
- what a model says;
- attacks that need control of the provider's machine or account;
- flooding the service, and social engineering.

## What 6529 AI protects, and how

Each row names a threat, what stands against it today, and where that
stops. Known limits, below, gives each limit in full.

| Threat | What stops it | Limit |
| --- | --- | --- |
| An agent in a session reaches the host, another session or the host's network | Each session runs in gVisor, a Firecracker microVM, or a Linux VM of its own on a Mac or on Windows. Its one way out is the egress proxy | An escape needs a bug in gVisor, Firecracker, KVM, the Mac's VM runner or OpenVMM, or the hypervisor. It gives root on Linux, less under Firecracker's jailer, and the user's rights on a Mac or Windows (Running others' code) |
| A session reaches private addresses or the cloud's metadata service | By default the egress proxy resolves each name itself and refuses addresses that aren't public, and port 25 | A provider's policy can turn either off, and the proxy doesn't refuse the machine's own public address (The egress proxy) |
| Nobody can tell what a session did online | The proxy records each request, refused ones too, each record chained to the one before by its SHA-256 | Past a session's records limit the proxy refuses without recording. A file cut short checks on its own, and the provider can rewrite a whole file and its chain |
| A web page or another program on the computer drives the API | The local API listens on 127.0.0.1, refuses a Host header that isn't its own and checks which requests each key or session allows | Anyone who can read the data folder has the owner token and the serving key |
| An agent uses a chat grant for another request | The owner token or the page's session can issue a `6529task_` key. It covers one exact local chat request, with a use limit and an expiry | A program running as the engine's user can read the engine key and call the engine directly |
| A container image writes outside its root, or someone swaps its bytes | Every layer's SHA-256 is checked against the digest the reference names, and every entry against a checkpoint restore's rules, before the layer writes anything | A bug in those checks or in the decoders would write outside the images folder, as root under the sandbox helper. The digest doesn't vouch for what the image's programs do (Sessions from container images) |
| A wrong model file runs | A download is kept only when its size and SHA-256 match its pin | The pin is as good as its source: a catalog entry or registry manifest with a wrong hash gets a wrong file accepted |
| A model in Chat, or an app over MCP, changes files or runs code unseen | Every write, delete and run waits for your yes and shows the change or the code first. A path out of the chosen folder is refused | A web page a model reads can still steer it, and you can let an app's key skip the question (MCP) |
| An update installs something 6529 didn't publish | The updater installs only a release in 6529's signed release list, after it checks the list's signature, from 0.1.0-rc.12 its post-quantum co-signature, its sequence and the file's size and SHA-256 | The key in the code is as trustworthy as this repository, and on Linux the SHA-256 is the only check (Automatic updates) |
| A forger of Ed25519 signatures, such as a large quantum computer, forges a provider's receipts | On `/6529/ai/3/infer` the serving key's ML-DSA-65 key signs each typed receipt too, and the requester checks both signatures and keeps both | A provider on `/6529/ai/2/infer`, as 0.1.0-rc.10 is, signs with Ed25519 alone. The account's authorization and the provider document stay classical, and the chain reads Ed25519 alone (The 6529 AI network) |
| Someone records network traffic now, to read it once a quantum computer breaks X25519 | Connections between computers that both offer it run the hybrid handshake, whose keys mix an ML-KEM-768 secret in beside X25519. A `/noise` connection to a peer that offers it is closed | Connections with 0.1.0-rc.11 and earlier, and every QUIC connection, use X25519 alone. Tor's own circuits and who a peer is stay classical (The 6529 AI network) |
| A provider on the network claims an account it doesn't hold | Each provider document carries an authorization the account's wallet signed for that one network | A provider can answer from any model, and peers see each other's addresses unless the network runs over Tor |
| A champion is fed false text, or spends past its founder's wishes | It reads only its charter's sources, keeps them apart from its knowledge, keeps a document only when it cites a trusted source or enough untrusted ones that agree, and pays only listed payees within its caps | A trusted source that lies passes, the model can write a false document that cites a true input, and the founder's passphrase opens everything (Champions) |
| The chain API shows a false provider record or model entry | With `[chain]` on, a provider document counts only when a key the record lists signed it, and every API answer must name one network | The service checks no record's proof, so it trusts the API for which providers and models exist (The 6529 chain) |

## Known limits

Each limit is how the code behaves today. A report that shows one doing more harm than described here is
welcome.

### Running others' code

- **Sessions run with root's rights on the host, through the sandbox
  helper or the service.** They need network namespaces or taps, a
  firewall, cgroups and loop mounts. The Linux packages run the service
  as `ai6529`, with no capability, and its engines and Kubo with it; the
  sandbox helper, `6529-ai-sandbox.service`, runs runsc and the sessions'
  network as root. The helper's capabilities are bounded to
  `CAP_SYS_ADMIN`, `CAP_NET_ADMIN`, `CAP_NET_RAW`, `CAP_SETUID`,
  `CAP_SETGID`, `CAP_SETFCAP`, `CAP_DAC_OVERRIDE`, `CAP_CHOWN`,
  `CAP_FOWNER` and `CAP_FSETID`, which still amount to root:
  `CAP_SYS_ADMIN` alone can mount over any file. On AWS, bootstrap.sh
  runs the service itself as root while either offer is on, and so its
  engines, Kubo, runsc and Firecracker. In gVisor, a
  session's system calls are handled in user space, so an escape needs a
  gVisor bug. In Firecracker, a session runs its own kernel under KVM, so
  an escape needs a bug in Firecracker's emulated devices or in KVM.
  Either escape gives root on the host. On the AWS setup, bootstrap.sh
  picks root from the config, so the service stays root after the page
  turns both offers off. `privileged_prefix` in the config can run the
  network, firewall and mount commands through sudo instead. A
  checkpoint restore still needs the service itself to run as root, and
  no test runs the offers that way.
- **The service can ask the sandbox helper for whatever the helper's
  config allows.** With the helper on, the service and every program that
  runs as `ai6529` or in its group, an exploited engine included, can:
  - start sessions from any image in the helper's images folder, up to
    the config's limits and session count, as any user inside the
    sandbox;
  - run commands in them and read their output;
  - checkpoint their workspaces and get the tars;
  - make images in an offer's images folder from container images it
    sends, which the helper checks against their digests and unpacks as
    root, within that offer's disk limit;
  - put the sessions' network up in a range the machine's network leaves
    free, take it down, and end every session.

  It can't name a host path to mount, an image outside that folder, a
  program to run outside a sandbox, or a limit past the config's. The
  helper builds each command and sandbox config from its own checked
  values. The service did none of this before the helper was
  turned on, and `sudo systemctl disable --now 6529-ai-sandbox` takes it
  away. The tests check each refusal against a stand-in backend, and the
  AWS tests check that the socket refuses user `nobody`.
- **On a Mac, sessions run with your rights.** The VM runner,
  `6529-ai-vm`, runs each VM as the user the service runs as, through
  Apple's Virtualization framework, with no root. A session runs its own
  Linux kernel in the VM, so an escape needs a bug in the framework's
  emulated devices, in macOS's hypervisor or in the runner. It gives the
  session that user's rights on the Mac: their files, and the 6529 AI
  data folder with its keys. The runner checks the one request it takes,
  a VM config, against the Mac's cores and memory and against folders
  only that user reaches. Those checks stop a wrong request from the
  service, and no service an attacker controls, which can start the
  runner itself. The VM has no network device. Its only device that
  reaches the host is vsock, on which the runner takes the agent's port
  and the proxy's port alone.
- **On Windows, sessions run with the rights of the user who installed
  6529 AI.** The service starts one `openvmm.exe` per running session as
  that user, with the service's own token. When that user's account is
  an administrator's, that token has the administrators' rights (the
  installed service, below). A session runs its own kernel
  on Windows' hypervisor, so an escape needs a bug in OpenVMM's emulated
  devices or in the hypervisor. It gives that user's rights: the files,
  the models, the keys and the service's other programs. OpenVMM's
  makers don't say it is ready for this use, and it has no sandbox of its
  own around its process.
- **On Windows, a program of the user's own can reach every session.**
  The sockets OpenVMM's vsock uses are files in
  `%LOCALAPPDATA%\6529-ai\host\v`, which the user, the administrators
  and SYSTEM can open. Any program running as that user can run commands
  in a session as root in its guest, read its workspace, or connect to the
  proxy as that session.
- **Firecracker's jailer needs root and cgroup v2.** Where both are
  there, each VM's Firecracker runs in a chroot as a user of its own.
  It has a cgroup and a PID namespace of its own, and shares the host's
  network namespace. Where they aren't, an offer that the config file
  makes on the network runs no session. Otherwise this computer's own sessions
  run `firecracker` as the service's user in the host's file system,
  the network's are refused unless the config says `"if-possible"`
  itself, and the Provider page says so. A flaw in KVM reaches the host
  either way.
- **Sessions of one template share its guest's boot.** A Firecracker
  session that starts from a template has its own randomness, boot ID
  and machine ID. A guest that can't reseed or write its machine ID
  refuses the session, which then boots. It has the same kernel address
  layout and boot-time
  kernel secrets as every session of that template. Until a session
  writes a page of the template's memory, it shares that page with the
  template's other sessions, other requesters' too, and a cache side
  channel (Flush+Reload) tells it when they read it.
  `firecracker_snapshots = false` turns templates off.
- **A VM guest's software is as old as its snapshot.** The image of a
  Firecracker session, a Mac's or a Windows session holds Debian 13 as
  snapshot.debian.org had it on 10 November 2026. It gets no fixes until
  pins/guest.tsv names a later snapshot, 6529 builds and publishes the
  guest again, and a release of 6529 AI pins it.
- **The Linux guest is the one its pin names.** Sessions boot it on a
  Mac, on Windows, and with Firecracker on x86_64 Linux and no kernel in
  the config. The service downloads the guest's archive by its IPFS CID,
  and keeps it only when its size and SHA-256 match pins/guest.tsv as the
  build had it. A gateway or an IPFS peer that sends other bytes wastes
  the download, and nothing it sent is unpacked. Whoever can change
  pins/guest.tsv before a build can make that build accept another
  guest. The service hashes the kernel and the image once, as it unpacks
  them. A program running as the service's user can change them on disk
  after that, as it can change any program the service runs.
  [docs/guest-notices.md](docs/guest-notices.md) lists what the guest
  holds, and where its source is.
- **Downloading the guest tells others what this computer fetches.**
  Through a gateway, the gateway's operator sees this computer's address
  and the archive's CID. Through Kubo, the peers Kubo asks for its blocks
  see the CID, and Kubo serves the blocks it read to any peer that asks
  until its next garbage collection. The service doesn't pin the guest.
- **Inside a Firecracker VM, a Mac's or a Windows VM, the guest kernel is the
  session's only boundary between its user and root.** The init and the
  agent run as root in the guest. A session that gets root there can read or stop the
  agent and its other commands, and still meets KVM and Firecracker, the
  Virtualization framework, or OpenVMM and Windows' hypervisor, at the
  VM's edge.
- **A session's image is checked for the form of its digest only.** A
  start never hashes the image. The image list gives a folder's digest
  as the SHA-256 of its files, laid out as a checkpoint's tar, when the
  list is read. For the image of this computer's programs the digest
  names `/etc/os-release` and the package list, so a program changed in
  `/usr` outside the package manager keeps the digest.
- **The image of this computer's programs shows a session the
  computer's `/usr`.** The session reads every file under `/usr` that its
  user inside the sandbox can read, read-only. As root in the session,
  that is every file there, so it learns which programs and versions the
  computer has. It also gets `/etc/ssl/certs`,
  `/etc/alternatives`, `/etc/ld.so.cache` and four small files of `/etc`.
  It gets no other file of `/etc`, and nothing of `/home`, `/root`, `/var`
  or the data folder. A program in `/usr` that keeps a secret in its own
  folder shows it to the session.
- **Writes to `/tmp` and the root filesystem inside a gVisor session
  live in memory.** No test checks that they count against the session's
  memory limit. In a Firecracker VM they live in the guest's own memory,
  which the VM's size caps.
- **A session of this computer's owner picks its user, root included.**
  Processes run as user 1000 unless the request names another. A session
  that another computer starts runs as user and group 1000 only, and its
  provider refuses another, unless `session_uids` in `[network]` lists
  more. A provider that lists 0 lets requesters run as root. In gVisor
  such a process is root inside the sandbox with only
  `CAP_NET_BIND_SERVICE`. In Firecracker it is root in the guest, where
  it can stop the agent and send the host anything in the agent's place.
  As user 1000 it gets there only through a bug in the guest kernel or in
  gVisor, or a setuid program in the image.
- **A command's output waits in memory until the command ends,** in the
  service, and in the sandbox helper when it runs the session. It keeps up to 8 MiB of standard output and 8 MiB of standard
  error for each command running, and stops reading a pipe there. A
  command that goes on writing then gets EPIPE in gVisor, and is killed
  in Firecracker. A Firecracker checkpoint, which the guest writes, stops
  at twice the workspace's disk limit and 64 MiB.

### The egress proxy

- **It refuses addresses that aren't public, but not the machine's own
  public address.** On a host with a public address, a session can reach
  the host's services there, such as Kubo's port 4001. The same holds at
  the far end of an egress tunnel: a session on another computer reaches
  the internet access provider's own services on its public address.
- **Lists match a name by its text.** A pattern for a name doesn't stop
  another name for the same site, such as one under a DNS service that
  answers every name with the address in it. An IP address in the
  provider's `deny_hosts` is refused however a session reaches it, since
  the proxy checks each address it resolves. A session's own lists match
  the name it sent only.
- **A source address holds at most 256 connections to the proxy.** A
  connection past that is closed unanswered. Each tunnel takes two of the
  service's sockets, so one session can hold 512, and each other session
  as many.
- **Records and kept bodies stop at a limit for each session.** The
  proxy writes a record for every request, refused ones included, and
  nothing limits how fast a session sends them. A record holds the
  request's path whole. With `record_bodies`, which a requester on the
  network can set for its session, the proxy keeps each body of up to
  64 MiB. A session's
  records file stops at `max_session_records_bytes` in
  `[offers.internet_access.policy]`, 256 MiB unless set. Past it the
  proxy refuses the session's requests with HTTP 507 and records none of
  them, so the file can pass its limit by only one record for each
  request in flight. A session's kept bodies stop at
  `max_session_kept_bytes`, 1 GiB unless set. The body that would pass it
  isn't kept, and after it each request whose bodies the proxy would keep
  is refused with HTTP 507. Nothing limits all sessions together.
  Records and bodies of sessions that ended stay, and nothing deletes
  them, so a requester that starts session after session can still fill
  the data folder's disk, 1.25 GiB at a time. The tests check both
  limits against a site on loopback.
- **A session can connect to any public host on any port but 25,**
  unless `deny_ports` or `allow_ports` in
  `[offers.internet_access.policy]` say otherwise. Ports 465 and 587 are
  open, and the traffic leaves from the provider's address.
- **The proxy takes its passwords in plain HTTP.** A client of issued
  credentials sends them in a `Proxy-Authorization: Basic` header, to
  127.0.0.1:3128 unless `listen` names another address. On another
  address, anyone on the path between the client and the proxy can read
  them.
- **HTTPS is recorded as metadata only, unless the requester turns TLS
  recording on:** the host, the times and the bytes each way. The proxy
  doesn't see inside the tunnel.
- **With TLS recording on, the provider reads the session's HTTPS.** The
  proxy ends the session's TLS, so every request and answer passes
  through its memory in plain text, API keys, passwords and cookies
  included. The provider, root on the provider's machine, and anyone who
  can read the service's memory can read them while they pass. Records
  hold no headers, but with `record_bodies` each body stays in
  `host/egress/bodies/`, readable by anyone who can read the data folder.
  The provider's `allow_tls_recording = false` keeps the mode off.
- **A stolen certificate authority key signs certificates its client
  accepts.** The proxy makes one authority per session or issued
  credentials and keeps its key in memory only, never on disk, until
  access ends. Whoever reads the key from the service's memory, as root
  on the provider's machine can, can sign a certificate for a site that
  the client then trusts. In a gVisor session that holds until the
  session ends. On a computer where issued credentials' certificate was
  installed, it holds until someone removes the certificate, or 30 days
  after it was made, when it expires. With an allowlist that names hosts,
  the certificate's name constraints limit such certificates to those
  hosts, and every name under each, at clients that check them. Without
  one, or with `*`, they cover every name. To use such a certificate, the thief also has to be on the
  path between the client and the site.
- **Under TLS recording the client no longer checks the site's
  certificate itself.** The proxy checks it against the operating
  system's root certificates and refuses the `CONNECT` when it fails. An
  authority the provider's system trusts can issue a certificate for any
  site, and the session can't see it happen.
- **A gVisor session under TLS recording trusts the provider's roots.**
  The session's bundle, the roots of the provider's machine followed by
  the authority, covers the image's own system bundle while the session
  runs. Roots the image added itself are not trusted then.
- **The egress records are chained by SHA-256, but neither signed nor
  published.** The provider can rewrite a whole file and its chain.
- **A session given a credential route can use the credential.** It can
  call the route's API with any method and any path under the base URL,
  and the proxy adds the secret. That lasts until its access ends or the
  route is removed. Whatever the credential allows, the session can do
  through the route in that time.
- **The provider who runs the proxy holds every route's secret.** The
  secrets sit in plain text in `secrets/egress-routes.json` in the data
  folder. On Linux and macOS the file is readable by its owner only; on
  Windows it takes the data folder's permissions. The provider, root on
  the provider's machine, and anyone who can read the data folder can
  read them.
- **A route covers only an API that takes its credential in a header or
  a query parameter.** It can't sign requests with a secret, as AWS
  Signature Version 4 does, present a client certificate, or refresh a
  token that expires.
- **An API that echoes the request hands the secret to the session.** An
  endpoint that returns the request's headers or URL puts the secret in
  its answer, and in the kept response body when `record_bodies` is on.
- **A record keeps the SHA-256 of the header value or query pair that
  carried the secret.** Whoever reads the records can find a short or
  guessable secret from it by trying candidates. A random token of 128
  bits or more stays out of reach.
- **For a route's host, the proxy trusts the operating system's root
  certificates.** An authority the system trusts can issue a certificate
  for that host, and whoever holds it can receive the secret. Under TLS
  recording a route also adds its secret to an HTTPS request the session
  sends to the route's base URL itself.

### The API and the engines

- **The engines run with the service's own rights.** A model file that
  exploits a parser bug in an engine runs code as the service's user,
  root while the VM or hosting offer is on. The service loads only files
  whose SHA-256 matches the catalog or the registry's manifest, so the
  attack needs a bad catalog entry or a bad registry index.
- **A model file isn't hashed again while its size and modification time
  match its `.verified` marker.** Anyone who can write to the models
  folder can swap a file unnoticed.
- **The GGUF check compares type sizes only.** Before llama-server
  starts, the service refuses a GGUF file whose tensors don't fill it by
  the type sizes of the pinned llama.cpp, b12110. A file whose writer
  gives a type ID the same size as b12110 does, and another meaning,
  passes, and llama.cpp reads that tensor wrong. The check reads headers
  alone, so it doesn't stop a file that exploits a parser bug in
  llama.cpp. Its reader holds at most 65,536 tensor entries and reads at
  most 256 MiB of a header, so a hostile header can't make the service
  allocate without bound. It can make the service read those 256 MiB
  before the refusal.
- **whisper-server and sd-server take no key.** A local program that finds
  their loopback ports can use them directly, around an app key's model
  limits. llama-server, vLLM and the MLX engine check a key, which a
  program running as the service's user can read from the engine's
  environment.
- **The MLX engine runs wheels its projects built.** The Mac app's MLX
  engine is mlx-lm's server in a Python runtime, with 39 wheels from PyPI,
  MLX's own among them, pinned by SHA-256 in `pins/mlx.tsv`. Only mlx-lm
  comes from its pinned source, so a wheel that was bad when it was
  pinned runs with the service's user's rights. `serve.py` refuses a
  request that names another model, an adapter or a draft model, or an
  image by URL. A program with the key can't make the engine read
  another file or fetch a URL that way; it can still send any prompt.
- **Gateway mode has no TLS and no rate limit.** The public listener
  speaks plain HTTP. API keys, prompts and replies cross the network in
  the clear unless a TLS proxy sits in front of it.
- **App keys and API keys share one table,** so in gateway mode an app key
  also works on the public address.
- **An app key with the `sessions` scope runs code on this computer, in a
  sandbox.** Whoever holds it can start sessions within the offer's
  limits, run commands in them and read their workspaces. It can give
  them internet access to any host the provider's policy allows. It reaches
  only the sessions it started, and gives none a credential route; the
  API checks both, and the tests check each refusal. A key made before
  this scope existed has it off.
- **`GET /metrics` shows when and how the models are used.** Off unless
  the config's `[metrics] enabled` turns it on. Whoever holds the owner
  token, the page's session or a key with the `metrics` scope reads the
  models served, and each model's request counts, error codes and reply
  times. They also read the engines' memory, the fit check's room, the
  sessions counted and the egress proxy's bytes. A scraper sees when
  someone uses which model, to its scrape interval. No label holds a
  prompt, a reply, a path, a key or an address, and a model name the
  service doesn't serve shows as an empty label. With `[metrics]
  without_key = true` any program and any user that reaches the loopback
  port reads them without a key.
- **Nothing limits how fast a key sends requests, or how many it runs at
  once.** A key with no model list can use the upstream models and spend
  the provider's account with the upstream.
- **One speech request can hold the speech model for minutes.**
  `/v1/audio/speech` takes up to 4,096 characters. The service speaks
  them in pieces of at most 250, one after another, each stopped at
  1,000 audio frames. llama-server serves a text-to-speech model with
  one slot unless the config says, so a second request waits for the
  first. On a c7i.4xlarge, 250 characters took 8.9 seconds. By that one
  piece, a full request of 17 pieces takes about 2.5 minutes there, and
  longer on a smaller computer. A reply holds at most 64 MiB of audio.
  Any key whose model list allows the model can keep it busy.
- **The owner token turns offers on and off, with no restart.** Whoever
  holds it can start Kubo, which listens on port 4001 on every address,
  or end every session and stop the engines. The route answers on
  127.0.0.1 and [::1] only, never in gateway mode, and refuses app keys
  with HTTP 403. The choice is kept in `offers.json` in the data folder
  and wins over the config at the next start, so anyone who can write
  the data folder can turn offers on too.
- **On Windows, the owner token and the other secret files are guarded
  by the data folder's ACL alone.** Each file takes the folder's
  permissions. At each start the service gives the data folder an ACL of
  its own user, SYSTEM and the Administrators group, without its parent's,
  and the files take it. Administrators and every program that runs as
  the service's user can read them. When `icacls` fails, as on a file
  system without ACLs, the log says so and the folder keeps the
  permissions it had. The test of the ACL reads account names in English.
  On Linux and macOS the owner token's file is readable by its owner
  only.
- **The chat page loads without a key.** It is static, and every API call
  it makes needs a session or an app key. It keeps a pasted app key and
  the chats in the browser's local storage for its address and port,
  where a later program serving on that address and port can read them.
  It never keeps the owner token.
- **A session lasts 7 days from its last use,** or until you sign out,
  and a restart of the service doesn't end it. A program that can read
  the browser's cookies can use it as the owner token for that long. The
  service keeps its sessions in `ui/sessions.json` in the data folder:
  each session's SHA-256, never the cookie's value, its CSRF token and
  when it ends. The file is readable by its owner only on Linux and
  macOS, and takes the data folder's permissions on Windows. Whoever can
  read it can already read the owner token in `run/api.json`. Deleting
  the file while the service is stopped ends every session. A sign-in
  link in `run/login-url` works for 24
  hours; the file is readable by its owner only on Linux and macOS, and
  takes the data folder's permissions on Windows. `6529-ai-cli open`
  hands a fresh link to the browser on a command line, which other users
  of the same computer can read in the process list until the browser
  takes it. Whoever opens a link first gets its session.

### LoRAs for images

- **A LoRA file is read by sd-server's own C++ code.** The service checks
  the safetensors header: its JSON, each tensor's type, shape and place,
  and that the tensors fill the file. It doesn't check the numbers. A
  file that exploits a flaw in sd-server's reader runs code as the
  service's user, root while the VM or hosting offer is on. No pin
  vouches for a LoRA: the owner picks the file, so the attack needs the
  owner to add a hostile one.
- **Only safetensors passes,** so a pickle file (`.ckpt`, `.pt`, `.bin`),
  which can run code as Python loads it, never reaches the engine
  through the service. sd-server itself would read a `.ckpt` named in a
  request, with a C++ reader that runs no Python.
- **sd-server opens any path an `<sd_cpp_extra_args>` block in a prompt
  names as a LoRA.** The service refuses every image prompt whose block
  has a `lora` list, from any caller. It sends the engine the JSON it
  checked. sd-server takes no key, so a local program that reaches its
  loopback port can still name any file the service's user can read.
- **An app key on this computer's own address can apply the owner's
  LoRAs** to the models it may use. The gateway refuses `x6529.lora`,
  and a request from the network carries no `x6529`.
- **A kept LoRA isn't hashed again before each use.** It is named by its
  SHA-256 when added, and anyone who can write `loras/` in the data
  folder can swap the file unnoticed.
- **The disk check reads the free space once, before an upload.** Two
  uploads at once each see the same free space, so together they can
  leave up to 1 GiB less than `disk_reserve_gb`.

### Closed models added in Settings

Settings, Models from other companies, keeps a person's own API key for
OpenAI, Anthropic, Google or another OpenAI-compatible API, and passes
chats to that company (docs/install/closed-models.md).

- **The key is a plain file.** It is `keys/upstream-<id>.key` in the
  data folder, not encrypted and not in the system's keystore. On Linux
  and macOS the file is 0600: its owner, the service's user, and root
  can read it. On Windows it takes the data folder's ACL, which the
  service sets again before it writes a key: the service's user, SYSTEM
  and the Administrators group. Any program that runs as that user can
  read it, and so can a backup of the data folder. Removing the company
  deletes the file with an ordinary delete, so its bytes can stay on the
  disk, and the key keeps working at the company until it is revoked
  there.
- **The running service holds every key in memory.** Whoever can read
  the service's memory, such as an administrator or a crash dump, can
  read them.
- **Whoever can chat with these models spends the account.** The
  management API never returns a key. The owner token and the page's
  session can chat with these models, and so can an app key that names
  them or names no models. Nothing limits how often.
- **The key goes in a header to the company's base URL, and nowhere
  else.** The client follows no redirect, and every log line and API
  reply leaves the key out. For another OpenAI-compatible API, the base
  URL is the one the person typed: a wrong or hostile URL gets the key.
  Plain HTTP is allowed to `127.0.0.1`, `[::1]` and `localhost` only,
  where any program listening on that port gets the key.
- **A pattern takes the key out of the company's errors.** It removes
  the key itself, a word with a run of three stars, and a word that ends
  in the key's last 4 characters. A company that echoes the key in
  another form, such as encoded, would get it into the reply.
- **The test of the log covers the `log` crate.** A test captures every
  line every crate writes through `log`, at every level, and finds no
  key. A library that wrote through another logging system doesn't reach
  the service's log at all.
- **TLS trusts what the system trusts.** The certificate check is the
  operating system's. A root someone added to the system's store, such
  as an inspection proxy's, lets that proxy read the key and the
  prompts.
- **The company sees this computer's address every day.** The service
  asks each company added for its model list about once a day, with the
  key, even on a day nobody chats.
- **The company sees the prompts and this computer's IP address.** The
  service sends each request itself, with no Tor and no relay. When the
  service's environment names a proxy in `HTTPS_PROXY` or `ALL_PROXY`,
  the request goes through it, and the proxy sees the company's host
  name but not the key.
  For a plain-HTTP base URL on this computer, a proxy in `HTTP_PROXY` or
  `ALL_PROXY` would see the key too. The system's DNS resolver sees the
  company's host name.
- **Anthropic's replies with tool calls stay in memory.** The service
  keeps the content of the last 256, their text, thinking blocks and
  tool inputs, to send each back with its calls' results. It is never
  written to disk, and goes at a restart.
- **The network never offers these models.** They are never in the
  engines, which the provider document and offers are built from, and a
  gateway's public surface doesn't list or serve them. A config's own
  upstream, from the catalog, is a different thing and follows the
  network's rules for the upstream class.

### Tools in Chat

Models in Chat can use tools that the person turns on in Settings
(docs/install/tools.md). The page runs the loop and the service runs
each call.

- **A page can steer the model.** Text a tool brings back reaches the
  model between two markers with a random tag, under a line that calls
  it data from outside the chat. A model can still follow instructions
  inside them. A page can get a model to read another address with the
  person's words in it, and so send them to that site, or to answer
  with text the page chose. The page shows every call, with its
  address, and Stop ends them; nothing else stops such a read.
- **Whoever holds the sign-in runs the tools.** The tools' routes answer
  the owner token and the page's session only, and run a write or a
  delete without asking: the asking happens in the page. A program that
  holds either can read pages through the tools' proxy and read, write
  and delete files in any picked folder, as it can do anything else the
  management API does.
- **A chat's folder is reached by its paths, checked with their links.**
  A path that leads out of the folder, through `..` or a link, or into
  the data folder, is refused. The check and the read or write are two
  steps: a program on this computer that swaps a folder inside the
  chat's folder for a link between them can lead the read or write out.
  Reads and writes run with the service's rights.
- **Code a model wrote runs in a session.** Each run waits for the
  person's yes and shows the code first. It runs in the chat's session,
  with the VM offer's limits and its sandbox's limits, which the
  section Running others' code lists. The session reaches the hosts
  Settings lists, through the internet access proxy, so code can send
  what the model put in it to any of them.
- **The place for chats' folders on Linux is shared by its group.**
  `/var/lib/6529-ai-folders` is owned by root and the group
  `6529-ai-folders`, mode 2770. The service's user and whoever ran the
  install with `sudo` are in the group. Each member reads and
  changes every chat's folder there, and so does the service, and so a
  model through it. The group reaches nothing else: never the sandbox
  helper's socket, which the group `ai6529` reaches.
- **On Linux the unit keeps the service out of home folders.** The
  packages' unit gives it a read-only file system and no `/home`. The
  drop-in docs/install/tools.md gives for a folder under `/home` sets
  `ProtectHome=read-only`, which lets the service read whatever
  `ai6529` can read in every home folder, and write in the one folder
  it names.
- **A model reads everything in a chat's folder.** What it reads can go
  to the model's provider, as any chat does, and through a page read to
  a site. In a chat with a folder each page read asks first, and the
  page shows the address.
- **The tools' proxy refuses non-public addresses with the internet
  access proxy's code and rules.** It checks every address a name
  resolves to, and each redirect. A DNS answer that changes between the
  check and the connection is checked again, since the proxy checks the
  address it connects to. Its records name each request's host, path
  and status, in the data folder, readable by the service's user.
- **The tools' proxy reads inside their HTTPS.** It ends the tools'
  TLS with a certificate authority it makes at each start. The
  authority's key stays in the service's memory, and only the tools' own
  client trusts it. It checks each site's certificate against the operating system's
  roots, so a root someone added to that store passes.
- **A search key is a plain file.** It is `keys/search-<provider>.key`
  in the data folder, with a closed model's key's permissions and
  limits, above. Any program running as the service's user reads it,
  and so does a backup. The running service holds it in
  memory. A pattern takes it out of the provider's errors.
- **The proxy listens on 127.0.0.1.** Any program on this computer can
  connect to its port, and gets HTTP 407 without the password the
  service made at its start, which never leaves the service's memory.

### MCP

MCP is off until the person turns it on in Settings
([docs/install/mcp.md](docs/install/mcp.md)).

- **An app's key can skip the question.** An app's `write_file`,
  `delete_file` and `run_code` wait for the person's yes in the page,
  unless the person let that key's calls of that tool run from then on.
  An app that runs every call its model asks for can be talked into any
  call that doesn't ask, such as reading a page whose address carries
  the shared folder's words.
- **A model can follow words in what a tool brings back.** A page, a
  file, a command's output, a model's answer and a server's result reach
  the model between two markers, under a line that calls them data. The
  questions above are what keep such words from writing files or
  running code.
- **The person's own servers decide what their tools do.** Chat asks
  before each call unless the person turned that off for a tool. A
  tool's hints, such as "read only", never decide whether it asks. A
  server's descriptions of its tools reach the model too.
- **A server added as a command runs as 6529 AI's account,** the
  person's own on Windows and macOS and `ai6529` on Linux, and can do
  anything that account can, reading the data folder included. On Linux
  the service's unit hides `/home` and lets it write only in the data
  folder and `/var/lib/6529-ai-folders`.
- **Tokens for the person's servers are plain files,**
  `keys/mcp-server-<id>.json` in the data folder, readable by 6529 AI's
  account alone.

### The account and the serving key

- **The serving key is a plain file,** `keys/serving.key`, readable by
  its owner only on Linux and macOS. On Windows it takes the data
  folder's permissions. The specification's section 9.2 asks for the
  operating system's keystore, which is not built. Anyone who reads the
  file can sign as this computer.
- **The network carries the authorization only in provider documents.**
  A stop of a lost computer's key reaches the network in the document of
  a computer that still serves for the account. "Stop every key" lists no
  key, so no document carries it, and it reaches nobody until the chain
  carries authorizations.
- **Nothing checks the account.** The service, and every computer that
  reads a provider document, checks that the wallet signed. None checks
  the account's standing on 6529, its TDH (total days held) or its NIC
  rating, nor its balance or which wallets are consolidated with it.
- **A computer knows only the authorizations signed on it.** When another
  computer of the account signed a later one, this computer's next draft
  can take a number already used. Once a network reads them, two
  authorizations with one number void that number.
- **An authorization counts on one network,** the one whose NETWORK_ID
  its `networkId` names. On any other network the wallet's signature
  recovers to another address, and each key's proof fails. Without the
  chain that ID comes from `[network] name` alone: two networks given the
  same name, such as two test networks both left at `6529-ai-test-1`, are
  one network to their authorizations. A wallet shows `networkId` as 32
  bytes of hex, which few people check, so the page checks it against
  this computer's network before the wallet sees it.

### The model registry

- **Whoever publishes the index decides what a provider fetches.** The
  index names each model's manifest by CID and SHA-256, and the manifest
  pins each file. A provider who configures an index's CID takes every
  model and file it lists, as from a catalog. Nothing signs the index,
  and there is no default list.
- **The SHA-256 check limits what a gateway or an IPFS peer can do.** It
  can refuse, stall, or send wrong bytes, which the service refuses and
  then asks the next gateway for. It can't get a wrong index, manifest
  or file kept. It costs the download: a file is hashed whole once all
  of it is in, not block by block.
- **A gateway sees what this machine fetches,** by CID, and this
  machine's address. So do the IPFS peers Kubo fetches from.
- **An index from `index_file` is taken as it is.** Its manifests and
  files are still checked against it, but whoever can write that file
  decides what the registry lists.
- **A registry file that came through Kubo is kept twice,** in Kubo and
  in the model's folder, so the model takes twice its size while the IPFS
  offer runs. So is one added after a gateway fetch with
  `filestore = false`. A pin is checked against `storage_gb` by the
  manifest's sizes. With the filestore on, as it is unless
  `filestore = false`, a file from a gateway goes into Kubo by reference
  and takes its size once, at the cost the IPFS section below names.
- **A registry file in Kubo tells others that this computer holds it.**
  While the IPFS offer runs, every file of a fetched model goes into Kubo
  and is pinned, within `storage_gb`. Only a model whose license excludes
  the config's territory from pinning stays out. Kubo serves each such
  file to any IPFS peer that connects and asks for its CID, and that peer
  learns this machine has it. On the network, the provider document
  gives Kubo's addresses and peer ID to every peer while the IPFS offer
  runs there. With `announce` on, Kubo also publishes the CID beside this
  machine's address in the IPFS DHT. With the IPFS offer off, no file
  goes into Kubo.
- **A file added by reference stays in the model's folder.** With the
  filestore on, Kubo keeps where each block sits in the file. It
  checks the block against its CID each time it reads it, so it never
  serves changed bytes. Anyone who can write the model's folder can
  change or delete the file. Kubo then fails to read those blocks, and
  so does a proof of holding that draws one. The pin stays on the list.
- **A license's territories are checked against the provider's word.**
  Before it pins a registry model's files or offers the model on the
  network, the service compares the manifest's
  `license.conditions.territories` with the provider's territory. It
  reads the territory from the page's Provider screen, kept in
  `territory.json`, else from `territory` in the config. It doesn't find
  out where the computer is. With no `territory`, it pins and offers such
  a model, with a warning in the log and on the page. The
  check covers pinning and offering on the network only: this computer's
  own API, and in gateway mode its public address, still serve a model
  whose license excludes the territory from serving. A model excluded
  from pinning still comes from the gateways, and pins an earlier run
  took for it are dropped at its next fetch. Kubo keeps the blocks of a
  dropped pin until its garbage collection removes them, and hands them
  to any peer that asks until then. The manifest says which territories
  a license excludes, so whoever publishes the index decides that too.
  The tests check all of this against stand-ins for Kubo and a gateway.

### The 6529 AI network

- **Only `tor` keeps a computer's IP address from its peers.** With
  `transport = "tor"`, the default in local mode, a provider's document
  gives only its onion address. A requester reaches it through Tor, so
  neither side sees the other's IP address, and the swarm has no TCP or
  QUIC transport. With `direct`, the default in gateway mode and in the
  AWS configs, each side sees the other's IP address, and any peer that
  asks reads the addresses in a provider's document. `both` publishes a provider's
  address beside its onion address. `allow_direct` shows a requester's
  address to each provider that gives no onion address.
- **This computer dials the contacts its list gives.** It dials a listed
  provider at the contact addresses of its `providers` entry, whatever
  they are. It never dials the `addrs` a document gives, nor a peer its
  list doesn't name. Whoever writes the config, or with the chain the
  provider that posts its record, chooses where it connects. A contact without a peer
  ID takes whichever peer answers there. For an onion address that is
  the holder of the onion service's key. For a direct address it is
  whoever holds that address and port, and an entry with `account`
  refuses a document for another account; one without takes any valid
  document that names the peer that answered. Its Kubo dials the
  `ipfsAddrs` of the listed providers' documents before a registry
  fetch, only where they are public or onion addresses. An address in
  the loopback, private, link-local, shared, unique-local or another
  range reserved from the internet is left out. So is a name such as
  `/dns4/...`, which can resolve to anything. With `dial_private_addrs =
  true` in `[network]`, as the AWS configs set, Kubo gets them all, and
  a listed provider can then make this computer's Kubo open connections
  to hosts on its own network. The check reads the address as written: a
  public address that this machine's routes send to a private network is
  dialed. `[registry] peers` are dialed whatever they are. Kubo with
  `announce` off has no address filter of its own, so it dials what it
  finds itself, through the IPFS DHT; with `announce` on it refuses
  those ranges.
  On `tor` without `allow_direct`, this computer dials only onion
  addresses, and its Kubo dials none from documents.
- **Where both sides offer it, the hybrid handshake guards traffic
  recorded now against a later quantum computer.** On TCP and inside Tor
  streams, two computers that both offer `/6529/noise-mlkem768/1` run
  Noise's XX handshake. An ML-KEM-768 shared secret is its pre-shared
  key. Reading recorded traffic then takes breaking X25519 and
  ML-KEM-768 both. Its limits:
  - a peer on 0.1.0-rc.11 or earlier offers `/noise` alone, and the
    connection uses X25519 alone. The Peers card and the log say which
    one each connection uses;
  - QUIC connections stay classical: libp2p's QUIC runs TLS 1.3 with a
    key exchange this computer can't choose. A computer that offers the
    hybrid handshake dials a provider's TCP or onion addresses when its
    contact gives any, and doesn't fall back to QUIC when they fail, so
    blocking TCP can't force QUIC. A peer that dials it on QUIC gets QUIC;
  - the responder's identity travels under X25519 alone. Someone who
    records a connection and later breaks X25519 learns which peer was
    reached. The initiator's identity comes after the ML-KEM secret, and
    its X25519 key is fresh for each connection;
  - who a peer is rests on its Ed25519 peer key's signature and on
    X25519, as before. Someone who can break those while a connection is
    made can stand in the middle of it;
  - Tor's own circuits stay classical. Over Tor the hybrid handshake
    runs inside the Tor stream, and covers the bytes between the two
    computers. What Tor protects, which relays a circuit uses and where a
    computer is, rests on Tor's own X25519 and Ed25519 keys;
  - multistream-select's choice isn't authenticated. Someone between two
    computers that both offer the handshake can make them settle on
    `/noise`. Each side closes such a connection once the other's
    identify, sent inside it, lists the hybrid protocol, so the bytes
    sent before identify arrives travel under X25519 alone;
  - ML-KEM-768 comes from AWS-LC through aws-lc-rs. Its decapsulation and
    its check of an encapsulation key pass NIST's ACVP vectors in the
    tests.
- **Tor hides where a computer is, never who it is.** An onion
  provider's document names its account, its serving key and its stable
  peer ID. It also names its models, the hosts of its upstreams and its
  software version. A requester that proves its account names it. A
  provider reads every prompt it serves, over Tor as directly.
- **An onion provider's other traffic leaves from its own address.** It
  calls its upstreams, downloads model files and, with the internet
  access offer, connects for others' sessions, all directly. Its Kubo
  joins the public IPFS network directly. The document gives no Kubo
  address on Tor, but with `announce` on, Kubo publishes the CIDs it
  pins beside this machine's address in the IPFS DHT.
- **Vanguards narrow guard discovery, and stop no global observer.** A
  provider's Tor client runs Arti's full vanguards. They pin its
  onion-service circuits through two layers of chosen relays. A
  requester runs Arti's default, lite vanguards. An attacker who watches
  enough of the Tor network, or both ends of a circuit, can still match
  a request's timing to a home. Arti, Tor's client in Rust, has limits
  of its own.
- **An onion service takes 4 introductions a second, in bursts of 32,**
  and 4 streams per rendezvous circuit. Each introduction costs the
  provider a circuit before any of libp2p's limits runs. Tor's
  proof of work for onion services is not built: Arti 0.47 has it as an
  experimental feature only.
- **The onion service's key is a plain file** in Arti's keystore, in
  `tor/state/` in the data folder. Whoever reads it can run the onion
  address elsewhere, but can't sign the provider's documents without
  the serving key.
- **A requester's dial to one provider can't be matched to another by
  circuit.** Each onion service it dials gets its own Arti isolation
  group. Its Tor client keeps one set of guards for all of them, as Tor
  does.
- **A provider reads every request it serves,** prompts, images and
  audio files included, and can keep or pass them on. Nothing stops it.
- **A provider's own offer sets how long a requester waits for it.**
  The wait for a first token is twice the `ttftP95Ms` in the provider's
  signed offer, at least 8 s and at most 120 s. For the start of a whole
  reply, such as an image, it is at least 60 s and at most 10 minutes. In
  the order providers are tried, a figure above 60 s counts as 60 s. A
  provider with a connection up is tried before one without, so a
  provider that states a high figure can hold a request for 120 s, or 10
  minutes for a whole reply. By then the 30 s budget for trying
  providers has passed, and no other provider gets the request. With no
  other provider left to try, the requester waits 120 s for a first
  token, 60 s between tokens, and 10 minutes for a whole reply's start.
- **Nothing checks a reply.** No audit runs, and a model's ID only names
  the files the provider's catalog lists, or a registry manifest. A
  provider can answer from another model, or with anything, and claim a
  registry model's ID without its files. Its signed receipts bind it to
  the reply it sent. The requester keeps the typed ones and the provider
  keeps its own in its hour book; nothing else collects them.
- **A typed receipt shows what the provider signed, never what ran.** On
  `/6529/ai/2/infer` the provider's serving key signs the chain's
  `AiReceipt` after `final`. The requester checks that the key is the
  one the provider's signed offer names, and that the receipt commits to
  the request it sent and the reply bytes it got. It also checks the
  output count against the `tokens` frames it counted, and the input
  count against `final`. It checks the account and key place against the
  provider's document, and the times and hour against its own clock, 5
  minutes either way. A provider can't later deny a receipt it signed. What a
  receipt doesn't show:
  - that the model it names produced the reply. A provider can answer
    from any model and sign the ID of another;
  - the input count, beyond the engine's own figure: the requester takes
    any count up to the request's bytes plus 4,096;
  - the engine's build, which hashes the provider's program, version and
    model name as the provider states them;
  - the times, which come from the provider's clock;
  - that the provider applied the sampler settings it commits to.
- **An ML-DSA-65 signature stands beside the Ed25519 one where both
  computers offer it.** On `/6529/ai/3/infer` the serving key's ML-DSA-65
  key (FIPS 204) signs each typed receipt's digest too. That key is made
  from the serving key's secret, and the two keys sign each other's public
  key. The requester checks both signatures and the binding, keeps the
  binding beside its receipts, and refuses a second ML-DSA key for a
  serving key it holds one for. It keeps bindings for up to 4,096 serving
  keys after their receipts go. Past that, it drops the binding a receipt
  used longest ago, and a serving key's binding with receipts still held
  here goes last. On `/6529/ai/3/infer`, and from a serving
  key whose binding it holds, a receipt without the ML-DSA signature is
  recorded as `unchecked`. A forger of Ed25519 signatures, such as a
  large enough quantum computer, still can't make a receipt that passes
  both checks without breaking ML-DSA-65 too. What it leaves out:
  - providers on `/6529/ai/2/infer`, as 0.1.0-rc.10 is. Their receipts
    carry Ed25519 alone, and the page lists them as `Ed25519 only`;
  - the trust above the serving key. The account's authorization is a
    secp256k1 signature, and the provider document an Ed25519 one. A
    forger of those can bind an ML-DSA key of its own to a serving key
    that a requester hasn't seen before. Once such a forger exists, a
    requester's kept bindings are what tie a key to a provider;
  - hourly leaves and path answers, which the serving key signs with
    Ed25519 alone;
  - the chain: part B reads the Ed25519 signature alone, and vouchers
    and channel closes carry no ML-DSA signature (The 6529 chain);
  - the signature's bytes: ML-DSA-65 comes from AWS-LC through aws-lc-rs,
    whose key generation and checks pass NIST's ACVP vectors in the
    tests, and which signs with fresh randomness.
- **An hourly leaf is the provider's own word until the chain anchors
  it.** After each hour the provider's key signs a leaf over its
  receipts. From 10 minutes after the hour's end to 48 hours, the
  requester asks for each receipt's path to it on `/6529/ai/1/receipt`.
  `missing` records the provider's word that the receipt isn't under its
  signed leaf: an answer of `unknown` carries the leaf and no proof of
  what it leaves out. `conflict` records two leaves the key signed for
  one hour and key place. Both keep the signed objects as evidence. No
  chain holds the leaf, so a provider that signs one leaf and shows it to
  every requester passes. Nothing reads the evidence, and no challenge
  runs.
- **Vouchers carry no money.** A requester's vouchers each authorize 0,
  on a tab whose ID is 32 random bytes that name no channel on any chain,
  so nothing can redeem them. Offers carry no price. The pay key that
  signs them is a plain file, `keys/pay.key`, as the serving key is.
  Whoever reads it can sign vouchers for this computer. Once channels run
  on the chain, a voucher it signs pays out up to what its channel holds. A provider
  takes an opening voucher only from a request it admitted, and only once
  the voucher's signature checks. It binds a tab to the first pay key
  that signs on it, and keeps at most 4,096 tabs in memory, forgetting
  the one used longest ago. Each peer it admits can open new tabs, up to
  `requests_per_minute`, and so push out others' tabs. A new peer ID
  costs nothing, and the requesters of the tabs pushed out start new
  ones.
- **Receipts name each request's provider, model and size.** The
  requester keeps every typed receipt it takes in `receipts/held.jsonl`
  in the data folder, up to 100,000 and for 30 days. Each names the
  provider's account and peer, the model's ID, the token counts and the
  times.
  Whoever reads the data folder reads them, and `GET
  /ai/v1/network/receipts` lists them for the owner token and the page's
  session. A provider keeps its own receipts, with no prompt or reply, in
  `receipts/hours/` for 37 days.
- **A provider answers path requests from any peer on the network,** 16
  a second for one peer ID. An answer can make it build an hour's tree:
  up to 64 MiB for a key's full hour, and it keeps 2 built. A peer can
  come back under a new peer ID to ask sooner.
- **A provider's tool calls reach the caller as its engine sent them.**
  6529 AI runs no tool, and the caller's agent decides what to run. A
  provider can send any tool call, with any arguments, so an agent that
  runs tool calls from the network trusts every provider that offers the
  model.
- **Whole replies and uploads are held in memory.** A requester holds a
  whole reply, such as an image, until its receipts are in: at most 64 MiB
  for each request it sends. It waits 10 s for a typed receipt that
  doesn't come. A provider waits 10 s for a requester's `ack` after its
  typed receipt, with the request's place among `max_concurrent` freed
  and the stream still open. A provider holds a transcription's audio,
  at most 25 MiB, for each request it admits, up to `max_concurrent`. A
  requester that sends its audio slowly holds one of those places for up
  to 2 minutes, and a new peer ID gets two more.
- **Requests are free, and a provider is open by default.** Any peer on
  the network can send it requests, up to `max_concurrent` in all, 8
  unless set. Each requester gets `max_concurrent_each` at once and
  `requests_per_minute`, 2 and 30 unless set. A requester that proves
  no account is its peer ID, and a new peer ID costs nothing. To serve
  only known accounts, list them in `allow_accounts`.
- **A denylist of accounts stops only requesters that prove one.** A
  requester proves its account only to a provider that asks, so
  `deny_accounts` needs `require_account` or an allowlist to stop
  anyone.
- **Proving an account names it to the provider.** With `prove_account`
  on, as it is unless set off, a requester shows its account and one of
  its serving keys to every provider that asks.
- **Accounts and keys cost nothing to make.** A peer can sign documents
  for as many new accounts as it likes, and fill a computer's 4,096
  documents. New providers' documents are then ignored until those
  expire. A document names its own expiry, at most 30 minutes after its
  signing time, which can be 5 minutes ahead of the computer's clock.
  Without the chain, nothing prices an account.
- **The latest authorization seen counts,** so an older one can win
  where the newer one hasn't reached yet. A computer sees only the
  documents of the providers it lists, so a second computer of an
  account learns a newer authorization signed on the first only when it
  lists the first.
- **A provider hands its document to anyone who asks.** Any peer that
  reaches a provider can ask on `/6529/ai/1/docs`, and gets its
  document and offers, at most once a second for one peer. A peer can
  come back under a new peer ID to ask again sooner. A requester takes
  at most 256 KiB in one answer, a document over 16,384 bytes or an
  offer over 2,048 is refused, and nothing it takes goes on to any other
  computer.
- **`offer = ["*"]` offers every model an engine here serves,**
  upstreams included. Others' requests to an upstream model go out with
  the provider's own key, at the provider's cost. The provider document
  names each such upstream's host.
- **A test account's secret sits in a file.** `6529-ai-cli account
  link-test-wallet` signs an authorization with the secp256k1 secret in
  the file it names. The AWS bootstraps keep one in
  `/opt/6529-ai/secrets/`, readable by root only. Whoever reads it can
  sign for that account, so it must be a throwaway account that holds
  nothing.
- **On AWS, the network's port is open to a range you choose.** launch.sh
  lets TCP and UDP port 4529 in from `NETWORK_CIDR`, the VPC's range
  unless set. Any computer in that range that knows the network's name
  can send requests, which are free. With the IPFS offer on, it lets
  Kubo's port in from the same range: 4001, unless `swarm_port` sets
  another. Any computer there can then connect to Kubo and fetch the
  blocks it holds, checkpoints included, which are encrypted.
- **A provider's peer key is a plain file,** `keys/peer.key`, as the
  serving key is. Whoever reads it can take the provider's peer ID, but
  can't sign its documents without the serving key.
- **Gateway mode serves network models too.** A gateway's API keys reach
  the network through the gateway's computer.

### The 6529 chain

`[chain]` is off unless the config turns it on. The chain runs on
$fake6529 until $6529 replaces it, and it is one network: no separate
test network exists. With it on, the service
reads a validator's chain API every `refresh_seconds`, 300 unless set,
and the CLI and the management API can draft transactions there. The
page has no chain section yet.

- **The chain API is trusted for every record it serves.** The service
  reads provider records, serving keys and model entries through
  `/v1/state` and decodes their bytes itself. It doesn't check their
  proofs (`/v1/proof`) against a block root it trusts. An API that lies,
  or anyone between this computer and an API on plain HTTP, can show any
  record: a provider at any address, any serving key, or a model entry
  that was never registered. What still holds: a requester takes a
  provider document only when one of the record's active keys signed it.
  The account's authorization in the document must also recover to the
  record's account. So a forged record without that key's secret gets
  connection attempts and no document. The config takes the API's URL
  only as HTTPS, or as plain HTTP to this computer's loopback.
- **Every answer must name one network.** The service takes the
  NETWORK_ID that `network_id` gives, or else the one the API's first
  answer names, and refuses any later answer that names another. A
  service started against the wrong API keeps that API's network until
  it restarts. It drafts nothing for a wallet until `network_id` is set,
  so the wallet signs for the chain the operator named, never one the
  API chose.
- **An old block shows retired keys.** The service refuses a finalized
  block more than `max_lag_minutes` behind this computer's clock, 60
  unless set. It stops listing the chain's providers when its last good
  read turns older than that, without waiting for the next read. A key retired by a grant stops at the next
  hour boundary, so a requester can count a stolen key for up to that
  lag plus an hour after the retiring grant's block. The check rests on
  this computer's clock. `[chain] clock = "chain"` is for a test chain
  whose clock runs faster than real time, never a live one. The service
  then takes the API's word for the time, so an API that stops its
  blocks or lies about their time goes unnoticed. The providers list
  still empties once its last good read is `max_lag_minutes` old in
  real time.
- **The chain's providers aren't filtered.** A provider record costs
  only its fee and can name any address. The service doesn't filter
  providers by TDH, NIC or REP before it dials them, as the
  specification's design asks. It dials each address once in a read,
  for the oldest record that names it, and reads at most the newest 256
  records.
- **The wallet signs every transaction.** `POST /ai/v1/chain/draft`
  and the chain wallet's sends ask the node for a draft and encode
  the same transaction themselves. They refuse the draft unless the node's
  bytes and txId are their own. They also refuse a draft signed by any key
  but the account's wallet, or one with a sponsor, a tip, a `nonceLane`
  other than 0 or an Ethereum reference. It refuses a `maxFee` over `max_fee`,
  0.1 unless set. It refuses a validity window over a day, or one not
  open now by this computer's clock, within 10 minutes, so a node can't
  keep signed bytes to post weeks later.
  The wallet then signs typed data whose digest is the txId. A wallet
  that shows typed data shows each field. It can't tell that the
  service picked the right contact addresses or key, so the person who
  signs trusts this computer's service for those.
- **The chain wallet keeps its key in the data folder.** With
  `[chain]` on, the page and `6529-ai-cli chain wallet` make or import a
  secp256k1 key. The service seals it in `keys/chain-wallet.json` under
  the owner's passphrase: PBKDF2-HMAC-SHA256 with 600,000 rounds, then
  XChaCha20-Poly1305. A copy of the file alone
  gives the key only to whoever guesses the passphrase; PBKDF2 slows each
  guess, and a short or common passphrase still falls. Once unlocked, the
  key stays in the service's memory until it stops or the owner locks it,
  so whoever runs code as the service's user, or reads its memory, can
  sign with it then. It signs only drafts the service checked, as above,
  but those include transfers of everything the account holds: keep in it
  only the $fake6529 its fees need. The passphrase reaches the service in
  a request on the local API. Only the owner token or the page's session
  can call it. The CLI reads it from standard input and shows it as it is
  typed. No reply or log line carries the secret, and the service
  holds no copy of the passphrase.
- **Nothing is drafted unless the chain's currency is $fake6529.** The
  service reads the currency from the node's `/v1/ops` at each draft,
  and the draft route refuses every action while it is anything else. That
  check trusts the API too. If an API lies about the currency and the
  wallet signs anyway, the transaction spends from what the account
  holds on the chain that takes the signature. A transaction names its network in
  the txId, so a signature counts on one chain only.
- **The test wallet keeps a secret in a file.** `6529-ai-cli chain
  register FILE` signs with the secp256k1 secret in FILE, for test
  machines. It exists only in builds with the `test-wallet` feature,
  which release packages leave out. Whoever reads the file can sign for
  that account on every network, so it must be a throwaway account that
  holds nothing.
- **Payment channels follow a draft the chain hasn't adopted.** The
  channel operations and record are the stage 1 draft's, checked against
  its vectors, and no rule version in force runs them. A provider reads
  a channel at the head block, so it can serve against a channel a later
  block replaces, and then go unpaid. A requester signs vouchers a credit
  window ahead of what it was charged, 256 output tokens at the offer's
  price, which a provider can claim without serving them. The provider's
  close pays it that window too, since the chain refuses a close below
  what the provider claimed. The chain
  checks a claim's signature, not whether the service came, and the
  client checks no price against any other provider's. A requester can
  date a voucher up to 60 seconds past the provider's view of the
  chain's time, or 60 real seconds on a fast chain clock. That holds
  back the provider's claim of it as long.
- **A channel's vouchers and totals sit in the data folder.**
  `chain/channels.json` keeps each channel's progress and the provider's
  best voucher, so a voucher total is never signed lower after a
  restart and a provider can still claim. A copy of the file lets
  whoever holds it claim that voucher for the provider, which pays only
  the provider. Losing it loses the unclaimed vouchers. The requester's
  vouchers are signed with `keys/pay.key`, which can sign for every
  channel this computer opened, up to what each holds.
- **Vouchers and channel closes stay classical.** The chain reads the
  bytes of an `AiVoucher` and an `AiChannelClose` as they are. It checks
  one signature on each: the channel's pay key on a voucher, secp256k1
  or Ed25519, and the provider's wallet on a close, secp256k1. That
  signature alone decides what the chain pays. An ML-DSA signature sent
  beside a voucher, off the chain, would change nothing the chain does.
  Someone who can forge the pay key's signature claims the forged
  voucher with that signature alone. So 6529 AI sends none. Post-quantum
  vouchers need a chain format with a post-quantum pay key type, which
  doesn't exist yet.
- **A provider record is public for good.** PROVIDER_REGISTER puts the
  account, its offers, and its contact addresses in chain state, and no
  rule of the chain deletes them. The service drafts the onion address
  and the addresses this computer's provider document gives: on `tor`
  the onion address alone, on `direct` or `both` its IP addresses too.
  A grant puts each serving key there, and a model entry names its
  registrant's address.
- **Each serving key is seated by a proof of possession** for the
  account on the chain's NETWORK_ID, as the account's authorization's
  are. A grant keeps every key the record lists and adds this
  computer's, so one computer can't retire another's key by accident.
  The service doesn't retire keys: a stolen key is retired with a grant
  that leaves it out, which the service doesn't draft yet.

### Champions

- **The founder holds everything.** A founder-run champion's key and
  its encrypted stores' key open with its passphrase. The key file is
  sealed as the chain wallet's is. Once unlocked, the key stays in the
  service's memory until it stops or the founder stops the champion.
  Whoever runs code as the service's user can sign for it then.
- **The caps are the service's until the chain's rule runs.** The
  service counts each transaction's amount and most fee against the
  charter's daily cap before it signs. Until the chain runs its champion
  rule and holds the champion's record, a copy of the passphrase and the
  key file spends everything the champion holds. Once it does, the
  chain also stops what passes the record's cap in a UTC day; the
  founder sets that cap, and a stolen founder's key can raise it.
- **Poisoning.** A champion reads only its charter's sources, and quotes
  what they said to its model as data. A page can still steer the model.
  The service keeps a document only when it cites a trusted source or as
  many untrusted ones as the charter asks, and pays only addresses the
  charter lists. It doesn't check that a document follows from what it
  cites, and a trusted source that serves false text passes.
- **Encrypted stores.** Each file on IPFS is sealed with
  XChaCha20-Poly1305 under a key derived from the champion's wallet. The
  manifest shows each file's size and the store's number of documents.
  The key never changes, so whoever held it once reads every version.
  The files are plain text in the data folder, and the session's provider
  sees them while the champion works.
- **Reads leave this computer.** Without the VM and internet access
  offers, a champion's reads go through the tools' proxy, from this
  computer's address. With both, they run in a session that reaches only
  the sources' hosts.

### IPFS

- **Kubo joins the public IPFS network.** With IPFS on, Kubo bootstraps
  from the peers Kubo's AutoConf names, which it fetches from
  conf.ipfs-mainnet.org at start and once a day. It also asks the public
  Amino DHT as a client. Every peer it connects to sees this computer's
  IP address, and which CIDs it asks for: a model's files when this
  computer fetches the model. Kubo's traffic never goes through Tor,
  whatever the 6529 AI network's `transport` says.
- **Announcing publishes this computer's address beside each file it
  keeps.** The page turns announcing on the first time it turns IPFS on,
  after saying so. Kubo then provides the root CID of each pin, each file
  of a model, to the DHT with this computer's public addresses. Anyone
  can look up which computers hold a model's files, and find this one. A
  provider record lasts up to 48 hours, so the address stays listed that
  long after IPFS is off or a model is removed. Private and reserved
  addresses stay out of what Kubo announces, and Kubo dials none of them.
- **Kubo listens on port 4001, TCP and UDP, on every address,** and
  serves the blocks it holds to any peer that connects and asks, even
  with announcing off. It has no bandwidth limit: a peer can take as much
  of the uplink as the connection carries, until IPFS is off. It keeps
  no record of who took what beyond counters since its start, which the
  page shows. Its connection manager trims from 40 connections to 20,
  and libp2p's resource manager refuses inbound connections past 953;
  nothing else limits peers.
- **Behind a router, announcing uses a public relay.** Without
  `announce_addrs`, Kubo keeps a reservation on a public IPFS relay,
  another stranger's Kubo, and its announced addresses include that
  relay. A peer reaches it there, and both then try a direct connection
  through the router (hole punching). The relay sees the two peers and
  when they connect, and carries nothing but the setup, under
  libp2p's own encryption. Kubo opens no port on the router: UPnP is
  off. Relaying for others and mDNS on the local network are off too. So
  is AutoTLS, which would put this computer's address in a public DNS
  name and in the public certificate logs.
- **On Windows the installer lets Kubo through the firewall.** It adds an
  inbound rule to Windows Defender Firewall, group "6529 AI", for
  `kubo\ipfs.exe` in the install folder, on every network profile. So a
  public network, such as a coffee shop's, lets peers in too while IPFS
  is on. The rule names the program, so it lets in nothing while Kubo
  doesn't run. Uninstall removes it. A program that replaces `ipfs.exe`
  gets the rule, and that takes an administrator, as writing in Program
  Files does.
- **Removing a model takes its blocks out of Kubo.** Remove unpins its
  files and has Kubo collect garbage, which drops their blocks and their
  filestore references. Until the collection ends, and if it fails, Kubo
  still hands them out. The page says when it fails.
- **Kubo's RPC API takes one credential: the service's secret.** The
  service makes it the first time it sets Kubo up, 32 random bytes from
  the operating system. It keeps it in `keys/kubo-api.secret` in the data
  folder, and writes it into `API.Authorizations` in Kubo's config,
  `ipfs/config`, which also holds Kubo's private key. On Linux and macOS
  both files are readable by their owner only; on Windows they take the
  data folder's permissions. Kubo answers a call
  to 127.0.0.1:45001 without the secret with HTTP 403. After each start
  the service sends one such call, and stops a Kubo that answers it.
  Whoever reads either file can use the API as the service does: pin and
  unpin, change Kubo's config, stop Kubo. That is root, the service's own
  user and every program that runs as it, the engines and Kubo included,
  and on Windows anyone who can read the data folder. The service starts
  Kubo again after it stops, with the config it then finds. The tests
  check the secret against stand-ins for Kubo that refuse calls as Kubo
  does. On Ubuntu 22.04 on AWS, Kubo 0.43.1 itself refused a call without
  the secret, and took the service's, on 22 November 2026.
- **Kubo's gateway takes no credential.** Any program on this machine
  that connects to 127.0.0.1:45080 gets what Kubo holds, as any IPFS
  peer that asks on port 4001 does. Checkpoints are among it, encrypted.
- **With Kubo's filestore on, the RPC API reads the data folder.** The
  filestore is on unless `filestore = false` in `[offers.ipfs]`. A caller
  of the API can make Kubo read any file in the data folder that Kubo's
  user can read. It adds a reference to a part of a file with bytes it
  guesses, and Kubo serves that block only when the guess matches the
  file. Trying each value of a byte in turn reads the file, the serving
  key and the owner token included. That takes the secret, and whoever
  can read the secret can read those files directly: root, the service's
  user, and on Windows anyone who can read the data folder. So the
  filestore gives a caller nothing it doesn't have, and it is on by
  default. A Kubo release that ignores `API.Authorizations` would let any
  program on the machine do this; the service stops one that answers a
  call without the secret. The attack follows from how Kubo works, and
  nobody has tried it.
- **A pin is checked against the storage limit by the size its root block
  declares.** The real size is checked only after Kubo has fetched
  everything, so disk use can pass the limit while a pin runs.
- **A proof of holding is answered on demand only, and isn't signed.**
  Nothing sends challenges on a schedule. `POST /ai/v1/network/hold`
  checks another provider's answer, and its report shows what this
  computer saw; with no signature, it can't show anyone else. An answer
  shows that the provider produced the challenged blocks when asked, not
  where they came from.

### Sessions, proofs of holding and egress tunnels on the network

- **A VM host sees and controls a session it runs for another
  computer.** It reads the workspace, the environment, and each command
  with its input and output. It sees every request the session sends out,
  since its proxy is the session's first hop: plain HTTP in full, and
  HTTPS in full under TLS recording. It can stop, change or copy the
  session, its checkpoints and its records. Nothing checks that it boots
  the image the request named.
- **A session's secret is its only lock on the network.** Each session a
  requester starts on another provider has its own 32-byte secret. The
  requester keeps it in `keys/sessions.json` in its data folder: 0600 on
  Unix, the data folder's permissions on Windows. Every call on the session
  carries the signature of the key that secret makes, and the provider
  keeps only the session's ID, a hash of the key. Whoever copies the file
  reaches those sessions from any computer on the network until they
  end: runs commands in them, reads and copies their workspaces, forwards
  their ports, suspends and stops them. A session started while the
  provider asked for an account also needs a proof of that account.
  Nothing revokes a secret; stopping the session ends what it reaches.
  Whoever holds the VM host's owner token reaches every session through
  its API.
- **A signed session call can run twice from the requester's own peer.**
  The provider keeps no list of nonces. The signature names both peer
  IDs, which libp2p's Noise handshake proves, so no other peer can send
  the call again, and a requester's restart under a new peer ID voids
  its earlier calls. A requester that offers nothing keeps its peer key
  in memory only. One that also offers keeps it in `keys/peer.key`.
- **A session tied to an account goes out of reach if the provider stops
  asking for accounts.** A session whose start proved an account has the
  account in its ID. The requester proves its account only when the
  provider's document asks, so once the provider stops asking, its calls
  on such a session get `not_found` until the provider asks again.
- **A list names all of a requester's sessions on a provider.** It
  carries a signature for each session whose secret the requester holds
  there. The provider learns they are one requester's, even across the
  requester's restarts.
- **A requester's checkpoints on a VM host stop at a limit.** Each
  checkpoint and suspend keeps a tar of the session's workspace in
  `host/checkpoints/`. A start with `restoreFrom` keeps the tar it
  fetched through IPFS. Those of a requester's sessions count against
  `checkpoint_mb_each` in `[network]`, 8,192 MiB unless set. Past it
  the VM host refuses the checkpoint with HTTP 507 and deletes its tar;
  a suspend refused so starts the session again. The tar is written
  whole before the check, so the disk holds up to one more checkpoint
  while it runs. A requester is its account when it proves one, and else
  its peer ID, which costs nothing to change. One that proves no account
  gets a new limit with each peer ID. Nothing deletes a checkpoint, so a
  requester at its limit makes no more there until the provider deletes
  some of its tars from `host/checkpoints/` by hand.
- **A requester restores only its own checkpoints from the VM host's
  disk.** A start that restores a checkpoint carries the checkpoint's
  key. The VM host takes the tar from its disk only when that key opened
  it before, which it checks against a hash of each key. A checkpoint
  whose key the start lacks, another requester's or the provider's own,
  is answered as one that isn't there. The start can
  still name it by CID, and the restore then needs the key that opens
  what IPFS returns. Two requesters whose workspaces give the same tar each
  restore it with their own key. The provider's owner restores any
  checkpoint on the host, and reads every tar there.
- **A command run over the network holds up to 16 MiB of output in the
  VM host's memory while it runs,** for each command the provider's
  limits on requests at once let in.
- **A forwarded port is open to every program on the requester's
  computer.** `POST /ai/v1/network/sessions/<peer>/<id>/ports` listens on
  127.0.0.1 with no key, until `DELETE /ai/v1/network/forwards/<port>`
  closes it or the service stops.
- **An internet access provider sees each connection of a session that
  leaves through it.** It learns the VM host's peer ID and address, and
  the session's ID there. It sees each connection's host, port, timing
  and bytes. Plain HTTP passes its proxy in the clear, and HTTPS as
  ciphertext. It can refuse or cut a connection, answer plain HTTP in a
  site's place, and keep or rewrite its records, which no one signs.
- **The tunnel hides the VM host's address from sites, not the traffic
  from the VM host.** The VM host's proxy reads plain HTTP, and HTTPS
  under TLS recording, before the tunnel carries it.
- **A VM host can send any traffic the session's policy allows from the
  internet access provider's address.** The far proxy can't tell a real
  session from one a VM host makes up. Its own policy and the policy the
  VM host sends are the limits; to serve known VM hosts only, list their
  accounts in `allow_accounts`.
- **libp2p's encryption covers the stream between the two computers
  only.** It is Noise over TCP, or QUIC's TLS. The two ends see each
  other's address, and each end sees the plain HTTP it carries.
- **An internet access provider keeps at most 1,024 egress tunnels.**
  At the limit, a new tunnel closes the one idle longest. Its VM host
  opens it again at its next connection, which costs that connection a
  round trip. A peer that opens tunnels under new peer IDs keeps closing
  others' idle ones. When every tunnel carries a connection, a new one is
  refused.
- **Ending a tunnel's access lasts until the VM host's next
  connection.** `DELETE /ai/v1/egress/sessions/net-<tag>-<session>` ends
  it, and the VM host opens it again when the session connects next. To
  stop a VM host, list its peer in `deny_peers`, or its account in
  `deny_accounts` with `require_account` on.
- **A session never falls back to its VM host's address.** When the
  internet access provider can't be reached, the session doesn't start,
  or each connection fails with HTTP 502. An agent that needs the
  internet then has none.
- **A challenge costs the provider a walk of the DAG.** Each one lists
  the DAG from Kubo and reads the chosen blocks. A requester that asks
  also gets the DAG's dag-pb nodes, up to 64 MiB. `requests_per_minute`
  and `max_concurrent_each` bound how often one requester asks, and a
  requester that proves no account can change its peer ID.

### Checkpoints, suspend and restore

- **A checkpoint on IPFS is encrypted.** While the IPFS offer runs,
  every checkpoint and suspend adds the workspace's tar to Kubo,
  encrypted with XChaCha20-Poly1305 under a key of its own. That key
  comes from the tar's SHA-256 and a key of the session's. For a session
  another computer started, that is the session's checkpoint key, which
  that computer derives from the session's secret. For a session this
  computer's own API started, it is `keys/checkpoint.key` in the data
  folder. Kubo serves the encrypted file to any peer that asks, with
  announcing on or off. Whoever gets it learns its size, within 16 bytes
  for each 64 KiB, that it is a 6529 AI checkpoint, and that this
  computer holds it, and nothing of the files without the key. The VM host holds the session's checkpoint key in
  memory while the session runs, and the tar on its disk is not
  encrypted. A requester keeps each checkpoint's key in
  `keys/sessions.json`, where whoever reads the file can open those
  checkpoints from IPFS, and a provider that restores one learns the key
  of that checkpoint. Whoever reads `keys/checkpoint.key` can open this
  computer's own checkpoints. Past 4,096 keys the requester's file drops
  the oldest, and a checkpoint whose key is gone no longer restores from
  IPFS. No setting keeps one session's checkpoints off IPFS; only
  turning the IPFS offer off does.
- **A checkpoint stays pinned.** Unpinning through the API is not built,
  so each checkpoint pinned on IPFS stays on the pin list and counts
  against `storage_gb`. Forgetting a suspended session leaves its
  checkpoint pinned, and in `host/checkpoints/`.
- **A suspended session's record is plain JSON in the data folder,**
  `host/suspended/<id>.json`. It holds the session's command line and
  environment, which can hold an agent's secrets. It never goes to IPFS,
  and it takes the data folder's permissions.
- **A restore trusts the SHA-256 its caller names.** It refuses a tar
  that doesn't match it, and every entry that isn't a file, a folder or a
  symlink inside the workspace. It doesn't check what the files do: they
  run in the new session as its user. A tar the checks pass can hold one
  entry per 512 bytes, up to the session's disk limit, and the restore
  writes them all to the staging folder before `mkfs.ext4` builds the
  image.
- **A checkpoint already on this host is not hashed again before a
  restore.** It was hashed when it was written or fetched, and is found
  by its name. Anyone who can write `host/checkpoints/` can replace a tar
  under its name.

### Sessions from container images

- **A pull reaches the registry the requester names, from this
  computer.** `POST /ai/v1/vm/images`, or a session's `image.oci`, makes
  the service fetch from the host the reference names, from this
  computer's address. Each request goes through the pulls' own proxy,
  which refuses addresses that aren't public, after DNS and at each
  redirect. So a reference can't point a pull at this computer's own
  services, its network or a cloud's metadata endpoint, but the proxy
  doesn't refuse the machine's own public address. The owner token and
  app keys with the `sessions` scope can pull. A session from the network
  can start from an image already here, and can't start a pull. A pull
  sends no credentials, and the registry learns this computer's address
  and which image it asked for.
- **The digest decides which bytes, not what they do.** The service, and
  the sandbox helper again, check the index, the manifest and every
  layer against the digest the reference names. That stops a registry, a
  mirror or anyone in between from handing over other bytes. It says
  nothing of who published the image or what its programs do: they run in
  the session as its user, as any image's do. The image's own config,
  its entrypoint, environment and user, is not applied; the request's
  process runs.
- **The layers are unpacked as root.** With the sandbox helper on, the
  helper unpacks each layer into its images folder as root, and so does
  a service that runs as root. A service that runs as another user
  refuses to make an image, since every file in it would belong to that
  user, who can be the session's own, user 1000. Before a layer writes anything, every
  header is read. A device, a pipe, a sparse file, an absolute path, a
  path with `..`, an entry under a symlink, or a hard link to anything
  but a file in the root fails the whole image. tar 0.4.46 checks each
  entry's path again as it writes. A bug in these checks, or in the tar,
  gzip or zstd decoders, would let a crafted image write outside the
  images folder with root's rights. The service, and so every program
  that runs as `ai6529`, can ask the helper for such imports. Each stays
  within the offer's disk limit and its entries limit, whiteouts
  included. It runs only while the images folder's disk keeps twice that
  limit and 1 GiB free, and the helper's own folder the layers' bytes and
  1 GiB.
- **What a session reaches doesn't change.** A session from a container
  image runs in the same sandbox, with the same network, limits and
  workspace as any other. Its files are the image's: setuid and setgid
  bits are dropped, and extended attributes with file capabilities, so a
  process that starts as user 1000 can't become root through the image's
  files. A Firecracker session from such an image runs 6529's
  `ai6529-init` as its init, copied from the Linux guest's image.
- **A folder image's files keep their owners on the host.** gVisor's
  root folder holds each file with the user and group its layer gave,
  and the packaged helper's images folder is readable by every user. So
  a local account whose user ID matches a file's owner in an image, such
  as 1000, can change that file on the host, and later sessions boot the
  changed file under the same digest. An ext4 image is root's file, and
  its owners exist only inside it.
- **Images stay until deleted by hand.** No API deletes an image or a
  cached blob. The cache in `host/oci/blobs/` keeps at most 16 GiB, and
  the images folder keeps what each import wrote, an image's files once
  for gVisor and once more as an ext4 file for Firecracker.

### Sleeping sessions

- **A sleeping session's memory is a plain file on the host.** A
  Firecracker session's folder holds the guest's whole memory, with
  holes where it held zeros. A gVisor session's holds the sandbox's
  checkpoint. Whatever the session's processes held is there: tokens,
  keys of open TLS connections, the agent's notes. Nothing encrypts it.
  Anyone who reads the service's sessions folder, or the sandbox helper's,
  root included, reads it. It stays until the session wakes and sleeps
  again, or ends.
- **A Mac's saved VM opens only for its user.**
  Apple's framework encrypts a VM's saved state with a key it keeps for
  the signed-in user, and Apple says no other Mac or user can restore
  it. The key is used only while that user's screen is unlocked, so the
  service refuses a sleep or a wake unless that user is at the screen
  with it unlocked, or when it can't tell. Anyone who can
  run code as that user at an unlocked screen can restore it.
- **One wake per sleep holds on this host alone.** The backend marks a
  generation woken in the session's folder before the guest runs, and
  refuses to wake it again. Anyone who can write that folder can clear
  the mark, or copy the files away and load them in a Firecracker of
  their own. Two copies of the session then run, with one random state
  and one workspace.
- **A woken guest's randomness.** At each wake of a Firecracker session
  the agent adds 64 bytes from the host's `/dev/urandom` to the guest's
  pool and asks the kernel to reseed, through the image's perl or
  python3. The session's processes stay frozen until then, so none of
  them draws from the saved state, but the guest's kernel does for the
  moments between the VM's resume and the agent's call. An image with
  neither gets no forced reseed, and the wake's answer says so. Generators inside programs, such as a TLS library's,
  keep their state across the sleep.
- **A wake ends the session's open connections.** The proxy ended the
  session's access at the sleep, and each connection a program held
  fails at its next read or write.
- **A sleeping session's record is plain JSON in the data folder,**
  `host/asleep/<id>.json`, and the backend's beside the session's files.
  Both hold the session's command line and environment, as a suspended
  session's record does.

### GPUs in sessions

These hold when an offer's `gpu` table gives sessions a GPU. It is off
unless set.

- **The NVIDIA driver is the boundary.** gVisor's nvproxy passes a
  session's calls on its GPU's device files to the host's NVIDIA kernel
  driver, the ones it knows for that driver's version. A flaw in the
  driver that one of them reaches gives the session the host's kernel.
  The service accepts any driver the pinned runsc lists.
- **GPU memory isn't cleared by 6529 AI.** The service relies on the
  driver handing each new allocation cleared memory. On a Tesla T4 with
  driver 580.178.04 the next session read zeros where the last one had
  written; NVIDIA doesn't document this as a guarantee, and nothing
  checks it on other GPUs or drivers.
- **A GPU an engine and a session share isn't partitioned.** A served
  model without `gpus` spreads over every GPU, the one a session holds
  included. They then share it by time slicing, which keeps neither
  memory nor timing apart. The fit check counts the session's memory
  against the models, as an estimate, and enforces nothing on the GPU.
- **Whole GPUs only.** gVisor's nvproxy doesn't support MIG, so a GPU in
  MIG mode is never given to a session, and no GPU is split between
  sessions.
- **runsc writes mount points into image folders.** A session's start
  leaves an empty `/workspace` in its image's folder on the host. A
  session with a GPU also leaves an empty `/usr/local/nvidia` and empty
  NVIDIA device files under `/dev`. Each changes the image's digest. They hold
  no data, and sessions don't see the ones under `/dev`.
- **The sandbox helper can't tell who asked.** It checks a grant against
  its own GPUs, but whether a session came from the network is the
  service's to say. A process in the service's group can ask the helper
  for a GPU for any session.

### Automatic updates

docs/updates.md, section 10, says what each part holds against. In short:

- **The updater runs as SYSTEM on Windows and root on Linux,** and acts
  on what a user's service wrote. It checks the release list's signature
  and, from 0.1.0-rc.12 on, its post-quantum co-signature with the keys
  built into it, and the list's sequence against its own
  floor. On its own copy of the file, it checks the size, the SHA-256
  and, on Windows and the Mac, the code signature. A program running as
  the service's user can make the updater install a genuine, newer release 6529 listed, or stop
  updates; it can't make it install anything else.
- **On Windows the data folder is the user's.** The updater opens each
  file there with no link or junction followed. It holds each folder open
  without sharing deletion until its read ends, and writes nothing there.
- **On a Mac the updater runs as you.** It checks the disk image's
  notarization and the app's Developer ID team. That check holds against
  a service in error, not against a program running as you, which can
  change the app in place anyway.
- **The Linux check is the SHA-256 alone**, against the signed list.
- **The floor stops a rollback only once a list is held.** A fresh install
  takes any list the key signed. The updater acts on no list published
  more than 30 days ago.
- **The update check shows 6529.io that some computer checks.** Through
  Tor the site doesn't see this computer's address; it sees the fetch, its
  hour and the file names, which say the system.
- **Going back reaches the release before only,** when the list names no
  release between and allows it. It needs that release's package: on
  Windows and Linux the service downloads it while the list names it.
- **The watch can't see everything.** A release that answers and starts
  its models passes its watch and probation, even if a later request
  fails.

### The build

- **Engine source archives are pinned by their first download's hash.**
  GitHub makes each archive on request; `pins/README.md` describes how a
  changed archive is checked. Model files are pinned by the hashes
  Hugging Face publishes.
- **The AWS setup installs some tools unpinned.** `deploy/aws/bootstrap.sh`
  and `bootstrap-mac.sh` run rustup's installer from its website. They
  install the build tools, ffmpeg and the other packages they need from
  Ubuntu's archive or Homebrew, at whatever version is current there.
- **The builds are not reproducible.** The published releases are
  release candidates, and a good signature shows who published the
  files, never how they were built. The Windows installer and the macOS
  disk image are signed with 6529's identities, through a signing
  workflow whose repository holds them (deploy/release/README.md,
  Signing). The Linux packages carry no signature of their own: 6529's
  signed release list carries each file's size and SHA-256. To trust
  only what you have read, build from a commit you have read.
- **The release list's key is as trustworthy as this repository.** Each
  release carries the release-list key's public half
  (`ai_releases::RELEASE_KEYS`, and `deploy/release/release-key.pub` for
  `release.py`). Whoever can change that code can change the key a
  release trusts, and no other place publishes it yet. One AWS role can
  sign with the key, and one user can take that role. The account's
  administrators can't sign, and an organization policy denies them
  changes to the key's policy and the signer role. 0.1.0-rc.1's and
  0.1.0-rc.2's `SHA256SUMS.sig` were signed with an Ed25519 key,
  `release-key-ed25519.pub`; from 0.1.0-rc.3 on, `SHA256SUMS` is unsigned and
  the signed release list carries each file's SHA-256.
- **Releases before 0.1.0-rc.12 take a list on the ECDSA key alone.** Each
  list carries an ML-DSA-87 co-signature by a second key in AWS KMS
  (docs/updates.md, section 3.5). From 0.1.0-rc.12 on, the service, the
  updater and the command line take a list only when its ECDSA signature
  and its co-signature both verify, so a forger needs both keys. Releases
  0.1.0-rc.3 to 0.1.0-rc.11 take a list without it (0.1.0-rc.11 checks it
  and logs what it found): whoever can forge the ECDSA key can still sign
  a list that they take. Both keys are
  in 6529's release-signing account: the co-signature holds against a
  forged ECDSA signature, not against someone who can sign with both keys
  there.
- **macOS's check of the signed app names no publisher.** 6529 signs
  the macOS app and disk image with its Developer ID, and Apple
  notarizes both. Gatekeeper opens any notarized app with a valid
  Developer ID signature, so a copy that someone changed and signed
  again with their own Developer ID opens too. The signed release list
  is what ties a download to 6529's release, and the updater checks the
  app's Developer ID team against the app in place.
- **On macOS and Windows the installed service runs as the person who
  set it up,** and so do its engines. A flaw in an engine that a model
  file or a request exploits reaches that person's files. On Windows,
  the service's task runs whether the person is logged on or not. When
  that person's account is an administrator's, Task Scheduler gives that
  task the account's full token, at the task's limited run level too. In
  `0.1.0-rc.4` the service ran with it, at high integrity, so such a
  flaw reached the whole computer. From `0.1.0-rc.5` on,
  `6529-ai.exe`, started with a full token, starts itself again with the
  token Windows' Software Restriction rules make for a normal user,
  through the deelevate crate (`crates/ai-service/src/lower.rs`). That
  token has the Administrators group for deny only, none of the
  administrators' privileges, and medium integrity. That copy runs the service, and the engines,
  Kubo and OpenVMM inherit its token. The first process keeps the full
  token while it waits; it reads only its arguments. It has UAC's
  limits. Microsoft doesn't count UAC as a security boundary. A program
  at medium integrity as an administrator's account can change that
  person's files and registry, which their elevated programs read, or
  use a flaw in UAC, to reach the administrators' rights. A standard
  account's install runs the service with that account's own token, at
  medium integrity, only while it is signed in (`docs/install/windows.md`,
  Standard accounts).
- **On Windows the person stops the service through a task of
  SYSTEM's.** Stop 6529 AI in the tray icon and `6529-ai-cli stop` run
  the task `\6529 AI\Stop`. It runs `share\service.ps1 -Action
  stop-service` as SYSTEM, which ends the task `\6529 AI\Service` and
  every program running from the install folder but the tray icon and
  the command line. For an administrator's account the person's own
  programs can't end the service's first process, which holds the full
  token. The installer lets the person read and run that task
  and the service's task, and no other account but the administrators. The script is in
  Program Files, which only the administrators change. Anyone who can run
  programs as the person can stop and start the service this way. On Linux the
  packages run it as the system user `ai6529`, with home folders hidden
  from it, and the sandbox helper, when it is on, as root (Running
  others' code, above).
- **On macOS the service runs while its person is logged in.** The app
  sets it up as that person's LaunchAgent, which launchd starts at login
  and stops at logout, with no administrator password. Its config is in
  the person's data folder, so anything that runs as them, an exploited
  engine included, can change it: turn an offer on, or name another
  program as an engine. The `.pkg` before it kept the config in a
  folder that only root can change.
- **The CUDA packages carry NVIDIA's CUDA runtime and cuBLAS** as NVIDIA
  built them, checked against the SHA-256 NVIDIA publishes, which
  `pins/binaries.tsv` records.
- **One third-party crate is patched in the repository.** saturating-time
  0.5.0, under Arti, comes from `crates/ai-net/vendor/` with the 6529
  validator's fix for Windows, and `crates/ai-net/copied.tsv` records the
  change.
- **The bundled SQLite has RUSTSEC-2026-0459.** Arti's directory cache
  needs rusqlite 0.40, so `ai-store` uses it too, with SQLite 3.53.2,
  which can return stale memory when it opens a database beside a
  crafted `-wal` file. Both open only their own files in the data folder;
  `deny.toml` explains the exception.
- **The guard is off** unless the config turns it on.
