# Sleeping sessions

Sleeping sessions are partly built. A session of this computer's own, in Firecracker or gVisor
on Linux, sleeps and wakes on the computer that runs it. It sleeps on a
call, at its time limit, when idle and when the computer runs short of
memory, and it wakes after a restart of the service as well as before
one. A Firecracker session can also run with no network device. Not
built: sleeping sessions from the network, copies on IPFS, waking on
another provider, Windows, lazy memory and diff snapshots. "What
runs today" below says what the code does and what its tests showed; the
rest of the page is the design, and each part says whether it is built.

A sleeping session is a VM session that a host has paused and saved: its
memory, its VM state and its workspace. While it sleeps it uses no CPU and
no RAM, only disk on its VM host and, if its requester wants a copy
elsewhere, IPFS storage. When it wakes, its processes run on from where
they stopped, on the same provider or on another one that matches it.
Today a suspend keeps the workspace alone, so a resume starts the
session's processes afresh (13.7).

It serves two groups. A person or an agent with a long job that spends
hours waiting, such as a coding agent waiting for a reply, keeps the job's
whole state without paying for a running VM. A provider holds more
sessions than fit in its RAM, since only the awake ones take memory.

AWS Lambda MicroVMs, launched on 22 June 2026, sell the same idea from one
operator. The design here takes what works in it, and puts the saved state, the
keys and the choice of host with the session's requester and the
network's providers.

It builds on these sections of [specification.md](specification.md):
- 4.6: sessions on the network, the session's secret, checkpoints' keys,
  and the provider's lists and limits;
- 13.4: wakes and their draws, for champions;
- 13.7: sessions, checkpoints encrypted on IPFS, suspend and resume, time
  limits, the egress proxy, and a work session that waits for a vote with
  no VM held.

It meets [credential-split.md](credential-split.md) where memory holds
credentials.

Figures carry the specification's labels: **[C]** cited from a source
listed at the end, **[D]** derived by arithmetic, and **[E]** an estimate
that nobody has measured. A measured figure names its machine. The
routes and fields under "What runs today" are the code's; the others
are proposals, and the code has none of them.

Here, a session wakes when its VM runs again from its saved
memory. A champion's wake, in the glossary's sense, is one run of a
champion, and the page always calls it "a champion's wake".

## What runs today

On a computer whose VM or hosting offer runs Firecracker or gVisor, a
session of this computer's own sleeps and wakes on these calls. They take
the owner token, the page's, or an app key with the `sessions` scope:

- `POST /ai/v1/vm/sessions/{id}/sleep` saves the session and ends its VM
  or sandbox. The session stays in `GET /ai/v1/vm/sessions` with the
  state `asleep`, and its `asleep` field gives its generation, when it
  slept, why, and what it holds of the disk.
- `POST /ai/v1/vm/sessions/{id}/wake`, with `{"generation": n}` or an
  empty body, runs it on from where it stopped. Each sleep is a
  generation, counted from 1, and a generation wakes once: a second wake
  of one is refused with HTTP 409 and the code `woken`.
- An exec, a checkpoint or a suspend of a sleeping session wakes it
  first, unless its policy's `wakeOnCall` is false. A list or a get
  leaves it asleep.
- `POST /ai/v1/vm/sessions/{id}/stop` ends a sleeping session and
  deletes its files. Its checkpoints stay.

A start that carries `sleep` lets the service put the session to sleep
of its own accord:

| Field | What it does |
| --- | --- |
| `sleep: {}` | At its time limit the session sleeps, where a suspend would end it. A sleep that fails falls back to the suspend |
| `idleSecs` | After this long with no call on the session, no connection through the proxy and CPU time under 2% of its limit, it sleeps. From 60 seconds to 30 days |
| `wakeOnCall` | False: only a wake call wakes it. True unless set |
| `wakeAtMs` | The service wakes it at this time, in Unix milliseconds |
| `keepDays` | The service ends it after this many days asleep: 7 unless set, and 30 at most |

The service checks every 30 seconds. The computer is short of memory
while the guard reports a validator under pressure, or while Linux
reports less than a tenth of its memory available. Then each check also
puts one session with a sleep policy to sleep, the one called longest
ago first.

In Firecracker a sleep runs in these steps:
1. The guest agent freezes the session's cgroup, flushes the workspace
   to its disk and drops the clean page cache.
2. Firecracker pauses the VM and writes a full snapshot, the guest's
   memory and the VM's state, as two files in the session's folder. Under
   the jailer it writes them in its chroot, and the host moves them into
   the session's folder. The host lifts the cgroup's memory limit while
   it writes, since the memory file's page cache counts against the
   cgroup.
3. The VM's process ends, its tap device and cgroup come down, and
   `fallocate --dig-holes` turns the memory file's zeros into holes.

A wake puts the tap device of the session's own slot and its cgroup
back. It starts a new Firecracker, through the jailer when it is on, with
the files linked into its chroot, and loads the snapshot paused. It marks
the generation woken, resumes the VM, and asks the agent to set the
guest's clock to the host's. The agent adds 64 bytes from the host's
`/dev/urandom` to the guest's pool, asks the kernel to reseed through the
image's perl, and thaws the processes. The guest kernel boots with
`init_on_free=1`.

In gVisor, `runsc checkpoint` writes the sandbox's memory, its root
overlay and its processes' state, leaving out committed pages of zeros,
and ends the container. The workspace's mount and the network namespace
come down. A wake mounts the workspace, puts the namespace back in the
session's slot, and `runsc restore` starts the sandbox from the
checkpoint. gVisor takes its clocks and random numbers from the host.

What holds across a sleep:
- A VM's main process runs detached from every connection, and the agent
  keeps its exit code, so the connections a snapshot resets don't end it.
  An image whose agent doesn't answer the hello it is sent at each boot,
  as a Linux guest built before this, runs its main process as before and
  can't sleep.
- A sleeping session keeps its slot in the session range, and its ID.
- The service keeps each sleeping session's record in
  `host/asleep/<id>.json` beside the checkpoints folder. The backend keeps
  its own, `sleep.json`, in the session's folder, and marks a generation
  woken there before the guest runs. Both outlast restarts of the
  service. The sandbox helper keeps sleeping sessions' folders when it
  starts, at a network up and when it stops.
- The proxy ends the session's access at a sleep, and the sleeping record
  keeps the head of its egress records. A wake opens access again under
  the same ID, and the records go on from that head.
- The page shows a sleeping session with its size on disk and a Wake
  button, and a running Firecracker or gVisor session with Put to sleep.
  The form that makes a session takes a sleep at the time limit and an
  idle time.

With `firecracker_vsock = true` in the VM or hosting offer's config, a
Firecracker session's VM has no network device, as on a Mac. Its guest
reaches the proxy over vsock: Firecracker carries each connection to the
Unix socket `<vsock>_3128` in the session's folder, where the service
hands it to the proxy as that session's. The host then gets no tap
device for the session, and the saved state names none. It works without
the sandbox helper only, since the helper's sessions' folders are root's
and the service can't listen in them.

Not built here: a session from the network doesn't sleep, and its start
takes no sleep policy. A session under TLS recording doesn't sleep, since
the proxy's authority for it lives in the service's memory. The commands
a session would run before a sleep and after a wake are not built.

The tests ran on a c7i.metal-24xl under Ubuntu 24.04, host kernel 7.0,
with Firecracker 1.18.0 and the guest kernel 6.18.63. There a session of
512 MiB and one core slept in 3.5 to 5.5 seconds and woke in 0.2
seconds. Its memory file kept 40 MB of its 512 MiB once the zeros were
holes, and the session held 57 MB of the disk in all. Firecracker held
526,804 KiB resident while the session ran, nearly all of its 512 MiB;
nobody has measured it without `init_on_free=1`. On the same machine
gVisor 20261109.0 checkpointed a sandbox of 512 MiB that ran a shell
loop. The checkpoint took 389 KB and 0.07 to 1.2 seconds, and the restore
4.1 to 4.3 seconds. A test through the API stopped and started the
service between a sleep and a wake, with the sandbox helper and without
it. Both times the wake took 0.25 seconds and the process counted on. [TESTING.md](TESTING.md) lists the tests and what each
showed.

## What Lambda MicroVMs do

Each Lambda MicroVM is a Firecracker VM for one agent or one user's
session [C]:
- A suspend keeps memory and disk. It happens on a call, or when no
  traffic reaches the VM's endpoint for the idle time its policy sets, at
  most 8 hours [C]. AWS calls a `/suspend` hook in the app first [C].
- A resume happens on a call, or when traffic reaches a suspended VM whose
  policy turns on auto-resume. Lambda holds the request until the resume
  and the app's `/resume` hook finish, and answers HTTP 502 when the
  resume fails [C]. Open connections are not promised to survive, and AWS
  tells apps to reconnect in the hook [C]. AWS publishes no resume time.
- A running VM pays per vCPU-second and per GB-second. A suspended one
  pays $0.08 per GB-month for its snapshot, plus $0.0038 per GB to write
  it and $0.00155 per GB to read it back, in AWS's N. Virginia region on
  ARM [C].
- A VM lives at most 8 hours, counted from its start over running and
  suspended time together, and the cap can't be raised [C]. One regional
  quota covers the memory of running and suspended VMs together. On 22
  November 2026 AWS's quota page gave 800 GB in most regions and 2,048 GB
  in seven [C].
- A new VM starts from an image, which is itself a snapshot taken after
  the app said it was ready. Every VM from one image starts with the same
  memory, so AWS tells apps to make their secrets after the start, and
  ships an OpenSSL patched for that [C].

For one VM of 1 vCPU and 2 GB, a 30-day month costs about $91 running and
$0.16 suspended, plus about 1 cent for each suspend and resume [D].

AWS doesn't document where snapshots are kept, who holds their keys, or
whether a VM resumes on the host it left [C].

## What a sleep saves

A sleep saves four files, beside today's checkpoint:

| File | What it holds | Size, for a session of 2 GiB memory and 4 GiB disk |
| --- | --- | --- |
| Memory | The guest's RAM: its kernel, the session's processes, the page cache, and every write to the image's root, which sits in an overlay in memory | 2 GiB in full. After zeros are dropped, 0.5 to 1.5 GiB [E] |
| VM state | Each vCPU's registers and each device's state | Under 1 MiB [E] |
| Workspace | The workspace's ext4 image, block for block | Its written blocks: up to 4 GiB, and 0.3 to 2 GiB for a repository with its dependencies [E] |
| Manifest | What a host needs to wake it: the backend, versions, CPU, image, sizes, each file's SHA-256 and CID, the generation, and the egress head | A few KiB [E] |

The memory estimate rests on a guest that runs a coding agent's harness,
git and a build for an hour. Nobody has measured one.

The workspace goes as an image because the guest's kernel holds the
file system's state in memory. A tar unpacked into a fresh file system,
as a resume does today, gives another layout under the same files, and
the woken kernel would write over it. So a sleeping session keeps its
image, and the checkpoint beside it stays the way back to a fresh start
on any backend.

Three steps shrink the memory file, and all three are built:
1. Before the snapshot, the guest agent drops the guest's clean page
   cache. Those pages come back from the disks when read.
2. The guest kernel boots with `init_on_free=1`, so freed pages hold
   zeros. Its cost in CPU time is not measured for sessions.
3. The host turns runs of zeros into holes in the file with `fallocate
   --dig-holes`.

The manifest, and copies of the files anywhere but the host's disk, are
not built.

For a copy on IPFS, each file is compressed with zstd before it is
sealed, since sealed bytes don't compress. Other providers have published
what compression and lazy loading give them: E2B pauses in about 4
seconds per GiB of RAM and resumes in about 1 second [C]. Vercel's
snapshots run from 200 MB to a few GB, and faster download and
decompression took its 75th-percentile restore from 40 seconds to under
one [C].

Sharing identical chunks between sessions is left out. Lambda's
container loading splits images into 512 KiB chunks and encrypts each
under a key from its own hash, and about 80% of new uploads add no chunk
it doesn't hold [C]. That encryption shows which sessions share a chunk,
and lets anyone who guesses a chunk confirm the guess, so this proposal
keeps a key per session.

## Who puts a session to sleep

A session sleeps when one of these asks, and only as its requester's
policy allows:
- The session's own policy, which its start request carries: an idle time,
  whether a call wakes it, and an optional time to wake. It also says how
  many days a host keeps the session asleep before it forgets it, on the
  model of Lambda's limit on time suspended [C]. Built, as `sleep`.
- Its requester, with a sleep call. On this computer that is the owner
  token, the page or an app key with the `sessions` scope: built. On the
  network it is a computer that holds the session's secret (4.6): not
  built.
- Its time limit. `timeLimitSecs` suspends a session; with a sleep
  policy, it puts the session to sleep, and the record says why. Built.
- Its provider, under its own limits. A provider short of RAM, or one
  whose guard reports a validator under pressure, puts sessions to sleep
  before it suspends or stops any, when their policies allow it. Built,
  with the threshold under "What runs today"; the limits `max_sleeping`
  and `sleep_mb_each` are not built.
- A champion's rules. A champion's work session sleeps while it waits for
  a vote, and a service sleeps while idle, where its charter allows. Not
  built.

A session is idle when four things hold for the policy's idle time:
1. no call on the session;
2. no open port stream;
3. no egress connection;
4. CPU time that grew by less than a set share of the session's
   limit, 2% in the code. Nobody has measured what share an idle agent's
   harness uses.

The host reads the CPU time from the cgroup of the VM's process, or of
the gVisor sandbox, so a session can't fake being busy or idle. Lambda
counts endpoint traffic alone, and tells apps that work without traffic
to turn auto-suspend off [C]. An agent's build runs for minutes with no
traffic, so CPU counts here. This computer's own sessions have no port
streams, so the code checks the other three.

## Waking

### What wakes a session

- A call on the session from a computer that holds its secret: a command,
  a port stream, a checkpoint or a wake call. A list or a get doesn't wake
  it. Built for this computer's own sessions: a command, a checkpoint, a
  suspend and a wake call.
- A connection to a port the session publishes. The host holds the
  connection while the session wakes, as Lambda holds a request [C], and
  closes it if the wake fails. Not built: the API publishes no port of
  this computer's own sessions.
- A message to an agent. It reaches the agent through one of the two
  above: the requester's port forward, or a published port.
- A schedule. The host wakes the session at the time its policy names.
  Built, as `wakeAtMs`. The requester's own computer can also wake it on
  a schedule of its own, since it holds the key.
- A champion's wake. The act that takes up a waiting task names the
  sleeping work session, and the drawn host wakes it (below). Not built.

### On the same provider

Built. The host keeps the files on its own disk, in the session's
folder. A wake:
1. starts the monitor and loads the VM state, with the memory file read
   from local disk as the guest touches it;
2. reopens the session's egress access and its tunnel to an internet
   access provider, as at a start;
3. asks the guest agent to set the guest's clock, add fresh randomness
   and let the session's processes run (below).

Firecracker loads a snapshot in as little as 4 ms [C]. The guest then
reads the pages it touches from the file. A wake of a session of 512 MiB
on the same host took 0.2 seconds, from the call to its processes
running, on the c7i.metal-24xl above.

The memory file stays on the disk while the woken VM runs, since
Firecracker maps it and reads from it for the VM's whole life [C]. The
next sleep writes a new one.

### On another provider

Not built: this needs the network's session protocol to carry a sleep,
and the sealed copies on IPFS below. Another provider fetches the files
from IPFS, opens them with keys the
requester sends, and wakes the session if it matches every condition
here:

| Condition | Firecracker | gVisor |
| --- | --- | --- |
| Monitor version | One that reads the snapshot's format version. Each Firecracker release declares the one version it supports [C] | The same `runsc` release that wrote it [C] |
| CPU | The same CPU model, or the same CPU template on hosts that template supports. Never between Intel and AMD [C] | Every CPU feature the source exposed. An annotation limits the features a session sees [C] |
| Host kernel | The same series. Firecracker calls a restore across host kernels unstable, with one exception on identical hardware [C] | No condition stated, and none tested |
| Guest kernel | Travels in the memory file | Not used: gVisor is the guest's kernel |
| Image | The same bytes, at the same path inside the host's images folder. From a container image, `oci-<digest>.ext4` has one name everywhere and its own bytes on each provider: `mkfs.ext4` gives each a UUID and times | The same root folder and mounts [C]. An image from a container image has the same files on every provider that pulled it |
| Paths | The disks at the same paths. The backend names them relative to the VM's folder, so a snapshot loads in another folder, and Firecracker 1.18 remaps the network and vsock [C] | The same mounts and network namespace path |

Firecracker's static CPU templates are T2, T2S, T2CL and C3 for Intel,
T2A for AMD Milan, and V1N1 for ARM. They have been deprecated since
version 1.5 in favor of custom templates, and none covers AMD Genoa or
Graviton 4 [C]. A template hides CPU features such as AVX-512 from the
guest. No figure is published for what that costs, and nobody has
measured it for sessions' work. A session boots with a template only
when its requester asks for one at its start, since a template can't be
added at a wake.

In practice a memory wake on another provider works between providers
that run the same machine. That means the same cloud instance type with
the same operating system release, or computers of one CPU model whose
owner keeps them alike. Fly.io, which runs the same kind of Firecracker
snapshots, cold-starts a machine when it moves to another host [C].
Modal ties each memory snapshot to the host's CPU features and software,
and needs about six snapshots per function [C]. Where no matching host
exists, the session resumes from its checkpoint, as today.

The fetch is the slow part. At 20 to 100 MB/s from IPFS peers [E], 1 GiB
of compressed files takes 11 to 54 seconds [D]. Two steps cut the wait:
- Lazy memory. Firecracker loads memory from a separate process over
  userfaultfd (UFFD): the guest's first touch of a page asks that process
  for it [C]. The sealed format keeps each 64 KiB segment of memory
  readable on its own, so the process fetches and opens only the segments
  the guest touches. The workspace image comes whole in the first
  version.
- Prefetch. The manifest lists the segments the session touched in
  its first seconds after its last wake. The waking host fetches those
  first. REAP measured that serverless functions touch 9% of their memory
  on average, and that fetching the recorded set first made cold starts
  3.7 times faster [C].

A UFFD process that dies leaves Firecracker waiting with no limit of
its own [C]. The host
watches it, gives a wake a time limit [E: 2 minutes], and stops the VM
when the limit passes, so a stalled fetch ends in a failed wake.

### Finding a provider that can wake it

A requester finds providers as it does today: from its providers list, or
from provider records on the chain once 6529 AI's transaction type is
there. It fetches each provider's document from the provider.
1. The document's `offers` names `vm` or `hosting`, and its `isolation`
   names the backend (4.6).
2. A new field, `wakes`, lists what the provider can wake: for each
   backend, the monitor's snapshot format version, the architecture, the
   CPU template's SHA-256 or the CPU model, and the host kernel series. It
   takes about 200 bytes of the document's 16,384 [E].
3. The requester compares `wakes` with the manifest it holds, and sends
   a start that names the sleeping session to the first match.
4. The provider checks the image's SHA-256 against its own file, as `GET
   /ai/v1/vm/images` lists them. When anything differs, it answers
   `failed` with the reason, and the requester tries the next.
5. With no match, the requester resumes the session from its checkpoint
   on any provider that has the image.

On the chain, a provider record carries the same `wakes` list, updated
when the provider upgrades, so requesters read it through a validator.
Sleeps, wakes and the files' CIDs stay off the chain. AI load never
reaches consensus.

## No operator in the middle

| | Lambda MicroVMs | Sleeping sessions |
| --- | --- | --- |
| Who keeps a suspended VM | AWS, in one region | The VM host, and IPFS hosts the requester chooses |
| Who holds the keys | Not documented | The requester: the keys come from the session's secret |
| How long it lives | 8 hours from its start, running and suspended together [C] | As long as someone keeps a copy and a matching host exists |
| Capacity | A regional quota over running and suspended memory [C] | Each provider's own limits |
| Who wakes it | AWS, on a call or on traffic to its endpoint [C] | Its VM host, on a call signed with the session's key, on traffic to a published port, or at a set time. Another provider, on a wake the requester signs |
| Where it wakes | Not documented | Its VM host, or any provider that matches it |
| Cost while asleep | Storage, plus fees to write and read [C] | Not decided |

### No cap on its life

A session sleeps for as long as a copy is kept. A month-old session wakes
like an hour-old one, with a larger jump of its clock. Two things age it:
- Releases. A Firecracker release that changes the snapshot format
  can't wake an older snapshot. A release of 6529 AI can carry each
  earlier Firecracker it still wakes with: the pinned 1.18.0 is 7,606,252
  bytes packed [C].
- Hosts. A host whose kernel or CPU changed no longer matches.

So a long sleep ends more often in a resume from the checkpoint, which
works across every change.

### Who keeps a sleeping session, and who pays

The VM host keeps the files on its disk while the session sleeps there,
which is built. It adds the sealed copies to its Kubo while its IPFS
offer runs, as it does with checkpoints (13.7), which is not built. The
requester's own Kubo can pin them too.
Asking another provider to pin a CID is not built. A requester checks
that a provider still holds the copy with a proof of holding
(`/6529/ai/1/hold`, 4.6).

Who pays for holding a sleeping session, and how much, is not decided.
The offer format already has a unit for it, a GB-day held (3.4).

### A provider that drops a sleeping session

A provider can delete a sleeping session at any time, and nothing stops
it. Its limits say how much it keeps: proposed `max_sleeping` sessions
and `sleep_mb_each` per requester, which are not built, and the keep time
of each session's policy, which is. A dropped session shows in the next
`list` as gone. Its requester then:
1. wakes the session on another matching provider from a copy on IPFS,
   when one is held;
2. otherwise resumes it from its checkpoint, losing only the processes'
   state;
3. otherwise has lost it.

Fly.io states the same limit for its own platform: a suspended machine's
snapshot can be lost at a deploy, a move or maintenance, and the machine
then cold-starts [C].

### Champions

A champion keeps nothing between wakes: its runner boots a fresh VM,
reads the state from IPFS and exits (13.7). Decision steps stay that way,
since a re-score replays a step from its recorded inputs, and a VM that
slept holds state no receipt records.

Work sessions and services can sleep:
- A work session that waits for a vote sleeps, where today it
  checkpoints and ends (13.7). The wait in `progress/<task>` names the
  manifest's CID beside the checkpoint's. The champion's wake that takes
  the answer draws a host. When the drawn host matches the manifest, it
  wakes the session. Otherwise it resumes from the checkpoint, as the
  specification says today. A re-score of a segment that began with a
  wake needs a host that matches it, which a draw doesn't promise.
- A service sleeps when idle and wakes on a connection. The specification
  pays a service's host for days its health checks pass. A sleeping
  service passes when it wakes and answers within a set time [E: 30
  seconds], and its host is paid for holding it while it sleeps. Neither
  rule is decided.

For a sealed champion, the committee releases the files' keys to the
drawn host as it releases a checkpoint's.

### Your own computer and a provider

Your computer and a provider match only when both run the same backend
and monitor release, on the same CPU model or template, under the same
host kernel series. A home computer and a cloud instance rarely do. So a
move between them is usually a resume: the workspace travels, and the
processes start again.

A Mac never matches anything but itself, since its saved state can't
leave it (below). gVisor matches more often, since its conditions are the
`runsc` release and CPU features, which a session can hold to a baseline
set at its start [C]. Nobody has moved a gVisor checkpoint between two
computers for 6529 AI.

## Security and privacy

### Encryption

A sleeping session's memory holds whatever its processes held: tokens,
keys of open TLS connections, the agent's notes, and the guest kernel's
random state.

On the host's own disk the files are not encrypted, as today's tars are
not (13.7). The host that ran the session had all of it in reach while
it ran. The service's and the sandbox helper's folders are where the
files sit: anyone who can read them, root included, reads the session's
memory.

Not built: a copy on IPFS is sealed as a checkpoint is, with each file
under its own key:

`fileKey = H("6529.AI.SleepFile.v1", checkpointKey, sha256)`

`checkpointKey` comes from the session's secret, which only the requester
holds (4.6). `sha256` is the file's hash before compression. The memory
file is sealed in segments of 64 KiB of memory, each compressed, then
sealed under a nonce that carries its number, so each opens on its own. A
segment of zeros is left out. The requester keeps the keys as it keeps
checkpoints' keys, and sends a generation's keys only to the provider it
asks to wake that generation. A provider learns no other generation's
keys. A requester that loses the session's secret, and the keys it kept,
can't open the copies, and neither can anyone else.

### What the waking provider sees

**A provider that wakes a sleeping session reads all of its memory and
its workspace.** The provider that put it to sleep keeps its files
after it wakes elsewhere, and nothing proves it deletes them.
Confidential VMs, which would hide a session from its host, are not part
of this proposal, and the specification's CVM hosts are not built. The
requester's defense is its choice of provider.

### One wake per sleep

Two copies of one session running at once would both act as the session:
two harnesses pushing to one repository, two services answering for one
address. So each sleep has a generation, counted from the session's
start, and only one wake of each generation runs:
1. The VM host records each generation and marks it woken at its wake. It
   refuses a second wake of a woken generation. Built: the backend writes
   the mark to the disk before the guest runs, and the service answers a
   second wake with `woken`. A wake that fails before the guest ran
   leaves the generation asleep. One that fails after spends it, and the
   session ends, its checkpoints kept.
2. Not built, with the rest of this list. A wake on another provider is
   a call that the session's key signs
   (4.6). It names the generation and the manifest's SHA-256, and its
   digest names the provider's peer ID. It can't be replayed to another
   provider.
3. The requester records in its data folder each generation it has woken,
   and where, and signs no second wake of the same one. A wake whose answer
   never came counts as woken until that provider answers. You can still
   choose to wake it elsewhere, knowing two copies can then run.
4. For a champion, the wait in `progress/<task>` names the generation, and
   the committee releases its keys for one champion's wake ticket alone.

A fork is the exception, made on purpose. The requester signs a wake
under a new session key, the copy runs as a new session with its own ID,
and the original generation stays asleep for its own wake.

These rules bind honest providers. A provider that has opened a
generation can run copies of it, and nothing here stops that. Its copies
leave through its own egress proxy, without the credential routes another
provider holds, and with the secrets that were in memory.

### Fresh randomness and the clock

A woken guest resumes with the random state it slept with. Running it
once is harmless, since the generator carries on from where it stopped.
A fork or a provider's copy repeats the same random numbers.
- Firecracker gives the guest a VM generation ID and changes it at each
  load. Linux 5.18 and later reseeds its generator when it changes [C].
  The pinned guest kernel is 6.18, built from Firecracker's x86_64 config,
  which turns the driver on [C]. A short window remains between the vCPUs
  starting and the reseed [C]. The tests didn't check that the guest saw
  the ID change.
- The guest agent also takes 64 random bytes from the host at each wake,
  adds them to the guest kernel's pool and forces a reseed, as
  Firecracker's notes advise for older kernels [C]. Built: it writes the
  bytes to `/dev/urandom`, which mixes them in uncredited. It asks for the
  reseed, the `RNDRESEEDCRNG` ioctl, through the image's perl or
  python3, since the ioctl needs code the workspace's rule against
  `unsafe` keeps out of the agent. An image with neither gets no forced
  reseed, and the wake's answer says so. gVisor's sandboxes read the host's random numbers, so
  they need neither step.
- Generators inside programs, such as a TLS library's, keep their state,
  and Firecracker's notes say no general fix exists [C]. AWS ships a
  patched OpenSSL for its clones [C]. A fork carries that risk, and the
  page that offers forks says so.

Firecracker's guest clock carries on from the snapshot's time [C].
Firecracker can move it forward at a load, but only on x86_64 with
kvm-clock, a host kernel of 5.16 or later and a TSC clock source [C]. So
the guest agent sets the clock from the host's at each wake. The session's
processes stay frozen in their cgroup from before the snapshot until the
agent has set the clock and reseeded, so none of them runs on the old time
or the old random state. Programs still see the wall clock jump forward,
and timers due during the sleep fire at once. Built: after a sleep of 20
seconds the guest's clock was 96 ms from the host's in the Firecracker
test, and gVisor's 7 ms, its clocks being the host's. The agent sets
the wall clock alone, so a Firecracker guest's monotonic clock carries on
from the snapshot's time [C].

### Credentials

A token in memory can expire while the session sleeps. Sessions that
reach outside APIs through credential routes hold no token, since the
egress proxy adds it to each request (13.7). The credential split's
short-lived tokens fit for the same reason: a token minted for an hour is
gone after a long sleep, and the session asks for a fresh one after it
wakes. A secret that never entered the VM is never in a snapshot.

The credential split names one limit of a person's own computer as the
signer: it must be online when a signature is needed. A job that sleeps
needs no signature while it sleeps, so it can sleep through the hours
that computer is off.

Credential routes belong to the provider that holds them. A session
woken on another provider finds only that provider's routes, and routes
that the requester's policy names are not built.

### The egress proxy

At a sleep the proxy ends the session's access and its tunnel, as at a
stop, and the manifest keeps the head of its egress records. At a wake
the proxy opens them again, and the record names that head, as a resumed
session's does today (13.7). Built on one host, where the sleeping
record keeps the head and the woken session's records go on in the same
file. On another provider the records start in a new file whose first
entry names the old head: not built.

Every connection the session held is gone. Firecracker closes vsock
connections at a snapshot [C]. The proxy closed its side at the sleep. A
program sees a reset on its next read or write and has to reconnect.

Under TLS recording the proxy's authority for the session lives in the
proxy's memory until access ends (13.7). A woken session still trusts the
old authority, so the manifest keeps its key, sealed like the files.
Authorities in Firecracker sessions are not built yet.

## How many fit

A running session needs its memory in RAM. A sleeping one needs disk:
about 2 GiB on its VM host's disk with holes in the memory file, and
about 1 GiB for a compressed copy on IPFS [E]. Both rest on the sizes
estimated above. A machine's free disk holds either kind.

| Machine | Running, by RAM at 2 GiB each | Asleep on its disk | Copies held on IPFS |
| --- | --- | --- | --- |
| Home computer: 32 GiB, 1 TB free | 12, leaving 8 GiB to the host [D] | About 460 [D] | About 930 [D] |
| Cloud instance: 64 GiB, 500 GB volume | 28 [D] | About 230 [D] | About 460 [D] |
| Large server: 1 TiB, 30 TB of NVMe | About 500 [D] | About 14,000 [D] | About 28,000 [D] |

CPU limits running sessions too: the offer's default limit is 2 cores a
session and 4 sessions at once (13.7). A host keeps room in RAM for a
wake, and answers a wake it can't fit as it answers a start: refused for
capacity, so the requester tries another.

## What each backend needs

### Firecracker on Linux

- Snapshots. Pause the VM, take a full snapshot, stop Firecracker. A
  wake starts a new Firecracker and loads the snapshot. Full snapshots
  are documented. The pinned 1.18.0 has them, and since 1.16 it can remap
  the network and vsock at a load [C]. Built, as "What runs today"
  describes. The files are named by generation. Firecracker reads a woken
  VM's memory file for the VM's whole life, so the file goes only after
  the next sleep has written its own.
- Diff snapshots write only the pages changed since the last
  snapshot. They are still a developer preview, and their page tracking
  undoes most of what huge pages give [C]. They wait until they leave the
  preview.
- UFFD for lazy memory: a process of the service's that serves
  pages. The host kernel exposes `/dev/userfaultfd` from 6.1 [C]. Not
  built.
- CPU templates for sessions that move: a custom template per CPU
  family, with its SHA-256 in `wakes`. 6529 AI sets none today.
- No network device. By default a Firecracker session reaches the proxy
  over a tap device, with its addresses on the kernel's command line. The
  addresses travel in the memory file, so a host has to give a woken
  session its old slot. The same host keeps the slot while the session
  sleeps. A session that moves needs the Mac's design: no network device,
  and the proxy reached over vsock. Built, without the sandbox helper:
  `firecracker_vsock = true`, as "What runs today" describes.
- Paths. A session's disks are reached through links in its own
  folder, so only the sessions folder has to match on another host. Not
  built: a snapshot names the image's own path and the workspace's.
- Supported hosts. Firecracker supports host kernels 5.10, 6.1 and
  6.18 [C]. Under cgroups v1 a load is slow [C]. The tests ran on a host
  kernel 7.0 under cgroups v2.
- The memory limit. The cgroup that holds the VM's process counts the
  page cache of the memory file Firecracker writes. Its limit is the
  guest's memory and 64 MiB, and at that limit the kernel killed
  Firecracker part way through a snapshot of a session of 512 MiB. So a
  sleep lifts the limit while the paused VM is written.

### gVisor

`runsc checkpoint` saves a sandbox's memory and its root overlay to an
image, and `runsc restore` starts it again in a new container [C]. The
flags include compression, leaving out committed zero pages, and a
background mode that lets the app run before all pages load [C]. The
workspace is a bind mount, so its image travels apart. Connected sockets
end at a restore [C]. A restore needs the exact `runsc` release that
wrote the image [C]. The pinned release is 20261109.0, the same for every
provider on one 6529 AI release. Built on one host, with
`--exclude-committed-zero-pages` and the default compression, and
`restore --detach`; the background mode is not used. A session under TLS
recording doesn't sleep.

gVisor runs where KVM doesn't, which is most cloud GPU instances, so it
is the only sleep those hosts get. A session on the `this-computer` image
takes the host's own `/usr` and can't move to another computer.

### Apple's Virtualization framework

Built, and tested on one Mac, as below:
- The VM runner takes a `state_file` and a `machine_id_file` in its
  config, for a session whose start carried a sleep policy. It then
  gives the VM a machine identifier, kept in that file, and no entropy
  device, and checks the configuration with
  `validateSaveRestoreSupport()` before it boots, on macOS 14 or later.
  The line `sleep` on its standard input pauses the VM, saves it to the
  state file and ends the runner. A config with `restore_file` restores
  the VM from that file and resumes it, where it would boot it. The
  runner still builds for macOS 13.3. On macOS 13 it boots such a VM as
  any other, and refuses its sleep.
- The Mac backend sends the agent's sleep op, then `sleep` to the
  runner, and records the generation; a wake starts the runner with
  `restore_file` and sends the agent's woke op. A session started
  without a sleep policy can't sleep, since its VM booted with an
  entropy device.
- The backend reads the console session from `ioreg` before a sleep
  and before a wake. It refuses either unless the service's user is at
  the screen with it unlocked, an `ioreg` that fails included, which
  leaves the session running or asleep.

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
In `0.1.0-rc.7`'s test the save failed: macOS had logged the test user in
by itself at boot and locked the screen at once, which
`autoLoginUserScreenLocked` in `/Library/Preferences/com.apple.loginwindow`
asks for. With it off, the same Mac logged the user in at an unlocked
screen, and the framework made its keys.

What the framework needs:
- macOS 14. `saveMachineStateTo` and `restoreMachineStateFrom` need
  macOS 14 or later, a paused VM to save and a stopped one to restore
  [C].
- The configuration. `validateSaveRestoreSupport()` says whether a
  configuration can be saved, and Apple publishes no list of devices
  [C]. Tart, a VM tool for Macs, drops the entropy device to make a
  VM suspendable, and says a Linux VM needs a machine identifier [C].
  Without the entropy device, the guest's randomness after a wake comes
  from the agent's reseed. The check passed with the console, the two
  disks and vsock, and no entropy device; nobody has run it with one.
- One Mac. Apple's state file is encrypted by the Mac's hardware, and
  no other Mac or user account can read it or restore from it [C]. A Mac
  session sleeps and wakes on its own Mac only, and moves by resume. A
  512 MiB session's state file held 15.5 MB in the test above.
- A signed-in user. The state is protected through the keychain. One
  developer's restore, started over SSH with the keychain locked, failed
  [C]. 6529 AI runs as the person's own LaunchAgent, so a Mac at its
  sign-in screen wakes no session until the person signs in. A locked
  screen stops a save too: on an EC2 Mac with macOS 15.8.3, a save run
  from a LaunchAgent in the GUI session of a user whose screen was locked
  failed. The framework's process couldn't create its key in the Secure
  Enclave (`errSecInteractionNotAllowed`), and the VM stopped. So the
  backend refuses a sleep and a wake unless the service's user is at the
  screen with it unlocked. A sleep
  the service starts itself, at a session's time limit, then becomes a
  suspend, which keeps the workspace. On the test Mac at a locked
  screen, a build of this code refused a session's sleep, and the
  session's process counted on.
- Speed. Developers report saves at 30 to 40 MB/s by default, and 831
  MB/s after raising the process's priority [C]. A 2 GiB guest takes 61
  seconds at 35 MB/s, or under 3 seconds at 831 MB/s [D].
- Updates. A macOS update can make a saved file unreadable, and Apple
  advises booting the VM afresh then [C]. The session then resumes from
  its checkpoint.
- Disk images are not in the state file [C], so the workspace image stays
  beside it.

### OpenVMM on Windows

OpenVMM 0.5.0, the release 6529 AI pins, saves a VM to a folder with
`save-snapshot` at its console, and restores with `--restore-snapshot`
[C]. The VM's memory must be backed by a file, on the same file system as
the folder, and a restore runs the VM in that file, so one copy restores
once [C]. That suits one wake per sleep: copy the folder first for the
IPFS copy.

Not built. What stops a session's VM from saving, from OpenVMM's source
at the pinned tag:
- vsock. OpenVMM saves only devices that declare support, and its
  virtio-vsock device in 0.5.0 doesn't [C]. A save of a VM with vsock
  fails, and a session's agent and egress both run over vsock. It needs a
  change in OpenVMM. The device already drops its connections whenever
  its queues stop, without telling the guest, and the virtio transports
  already save their queues for virtio-blk [C]. A save that keeps the
  queues and, at a restore, sends the guest the transport-reset event its
  event queue has room for, as Firecracker does, is about 80 to 150 lines
  and their tests [E].
- PCIe. OpenVMM's guide says it can't save a VM with a PCIe root complex
  [C], and 6529 AI puts a session's disks behind PCIe root ports. The
  source at the pinned tag has save and restore for the root complex and
  its ports, so the guide's text looks older than the code [C]. The one
  test of it, on empty ports, is marked unstable on the setup 6529 AI
  uses, with its cause unknown, and nobody has saved a virtio-blk disk
  behind a port [C].
- Memory. The VM's memory has to come from a file, `--memory
  size=...,file=...` in place of `-m`, which the snapshot links into its
  folder [C].

OpenVMM's guide names no hypervisor backend for snapshots. Its Windows
Hypervisor Platform backend saves and restores each virtual processor's
registers and interrupt controller through the same path as the others
[C]. Nobody has run a snapshot on it, and a virtual processor saved
while idle hits code that isn't written [C]. The guide says a restore
checks memory size, processor count, architecture and page size, and
names no check of the CPU's features [C]. So Windows sleeps stay on one
computer until a move between two has been tested.

A reading of the source puts the work at these figures [E]:
- vsock's save and a patched `openvmm.exe`: 3 to 5 days;
- a save with disks behind PCIe ports: half a day to a day to check, or
  2 days to move the disks to a bus that saves;
- snapshots on Windows Hypervisor Platform with real sessions: 2 to 4
  days.

### ai-host, ai-guest, the egress proxy, the API and the page

- ai-guest. The agent kills a command whose connection drops
  (`crates/ai-guest/src/serve.rs`). Built: it runs the session's main
  process detached and keeps its exit code for the host to ask, and it
  answers a hello, a sleep op and a woke op. A sleep op freezes the
  session's cgroup, syncs the workspace and drops the clean page cache. A
  woke op sets the clock, adds the host's randomness, reseeds and thaws.
  Not built: an optional command of the session's that runs as its user
  before each sleep and after each wake, the job of Lambda's hooks,
  reached over vsock instead of the app's port.
- ai-host. Each backend gets a sleep and a wake. Built for Firecracker
  and gVisor, with the session state `asleep`, the generations, the idle
  check's CPU time and the files. A session keeps its slot in the session
  range while it sleeps, and the sandbox helper keeps the sleeping ones.
  Not built: the links for the disks and the manifest.
- The egress proxy. It ends and reopens access at a sleep and a wake, and
  chains the records across them: built. It keeps a session's authority
  under TLS recording: not built.
- The API. Built: `POST /ai/v1/vm/sessions/{id}/sleep` and `POST
  /ai/v1/vm/sessions/{id}/wake`, the sleep policy at a start, and the
  times asleep in the session record. Not built: a start that wakes a
  session from its manifest's CID, `sleep` and `wake` ops on
  `/6529/ai/1/session`, and the provider's limits and `wakes`.
- The page. Built: a session shows Asleep, with its size on disk and a
  Wake button, and its policy at the start. Not built: the provider's
  screen's count of the sleeping sessions it holds, their disk and the
  limits.

## The steps

Each step uses the one before it. The first two are built:
1. Memory snapshots for Firecracker on one host, for this computer's own
   sessions. Built: the guest agent's detached main process and its sleep
   and woke ops, and the Firecracker backend's sleep and wake, with holes
   punched in the memory file. Also the `asleep` state, the sleep and wake
   routes, the time limit's choice of sleep, and sleeping sessions kept
   across restarts of the service and of the sandbox helper.
2. The idle policy, waking on a call, the provider's own sleeps under
   pressure, and the page's Asleep state. Built, but for waking on a port
   connection, since this computer's own sessions publish no port.
3. gVisor's checkpoint and restore on the same host, for hosts without
   KVM. Built.
4. The Mac on macOS 14, on the same Mac, while its person's screen is
   unlocked. Built ("Apple's Virtualization framework" below).
5. Firecracker sessions with no network device, the proxy reached over
   vsock as on the Mac. Built, without the sandbox helper.
6. Sealed copies on IPFS, waking on another provider that matches,
   `wakes` in the provider document, generations signed by the
   requester, and CPU templates for sessions that ask to move. Not built:
   all but the sealed copies need the network's session protocol to carry
   a sleep. The sealed copies' key comes from the session's secret (4.6),
   which only a session from the network has. For this computer's own
   sessions a copy would only be a backup, under a key of this
   computer's, for the one computer that can wake it.
7. Lazy memory over UFFD, with the prefetch list. Not built.
8. Windows, once OpenVMM saves vsock and the disks sit on a bus it saves.
   Not built.
9. Diff snapshots, once Firecracker takes them out of preview. Not built.
10. `wakes` in provider records on the chain, and champions' work
    sessions and services that sleep. Not built.

The first step came first because it is the smallest. One backend and one
host meet every condition of a wake: the same monitor, CPU, host kernel,
image and paths. It needs no IPFS, network protocol, file format, CPU
template or chain, and the later steps reuse the agent's ops and
`vm.rs`, which the Mac and Windows backends share with Firecracker.

## What not to copy from Lambda

- The 8-hour cap on a VM's life. It manages one operator's capacity.
  Here each provider sets its own limits, and a session lives as long as
  someone keeps it.
- One operator holding every snapshot and its keys. Here the copies
  are sealed under keys from the session's secret, and the requester
  chooses who holds them.
- A regional quota set by an operator. Each provider's limits apply
  to the sessions it holds, and a requester that meets a full provider
  goes to another.
- Idle as endpoint traffic alone. Agents work for long stretches with
  no traffic, so CPU and egress count too.
- Hooks on the app's own port. Lambda routes by port, so anyone with a
  token for that port reaches the hooks, and AWS advises a port of their
  own [C]. Here the guest agent runs the hooks over vsock, and no caller
  reaches them.
- Every VM a clone of one image snapshot. It starts a VM fast, and
  every clone shares one random state, which is why AWS ships a patched
  OpenSSL [C]. Sessions here boot afresh. Starting from a shared snapshot
  waits until forks have shown how programs cope.
- Tokens the operator issues to reach a VM. Here the session's key
  signs each call, and the provider never holds the secret (4.6).

## Not decided

- Who pays for holding a sleeping session, and at what price.
- Whether a provider puts sessions to sleep on its own, and which by
  default. The code puts to sleep, under memory pressure, only sessions
  whose start carried a sleep policy, and has no switch to turn that off.
- The default idle time and keep time, and the most days a provider
  keeps a session. The code has no default idle time, keeps a session 7
  days unless its policy says otherwise, and 30 at most, the same for
  every provider. A provider's own most, `max_sleeping` and
  `sleep_mb_each` are not built.
- Whether forks are offered, given the random state they share.
- Whether champions' work sessions sleep, given that a re-score then
  needs a matching host.
- Whether 6529 AI asks OpenVMM's developers for vsock save support, or
  writes it.
- Whether providers agree on CPU templates, at a cost no one has
  measured, or memory wakes stay among identical machines.
- Whether `wakes` goes into the chain's provider records.

## What was checked

The built parts ran in the tests [TESTING.md](TESTING.md) lists, on a
c7i.metal-24xl and on an EC2 Mac, with the figures under "What runs
today". The facts about Lambda MicroVMs, Firecracker, gVisor, Apple's
Virtualization framework, OpenVMM, E2B, Fly.io, Modal, Vercel and the
papers come from the sources below, read on 22 November 2026, and carry
[C]. The facts about OpenVMM 0.5.0's devices, its PCIe save and its
Windows backend come from its source at the pinned tag, read on 27
November 2026. The facts about 6529 AI come from its source and its
specification. Every [E] figure is an estimate that nobody has measured,
and [D] figures are arithmetic on [C] and [E] figures.

These couldn't be confirmed:
- how long a Lambda MicroVM takes to resume, where AWS keeps snapshots,
  who holds their keys, and whether a VM resumes on another host;
- the default of the Lambda MicroVMs quota, which one article from the
  launch gives as half the figures on AWS's quota page;
- which devices of Apple's framework save, among them the entropy device,
  the serial port and vsock;
- whether vsock connections survive a save on a Mac;
- whether OpenVMM's snapshots work on Windows Hypervisor Platform;
- what CPU templates cost in speed, and how well a session's memory
  compresses;
- what `init_on_free=1` costs a session in CPU time, and how much of the
  guest's memory it keeps resident on the host.

## Sources

AWS Lambda MicroVMs:
- What's new, the launch on 22 June 2026:
  https://aws.amazon.com/about-aws/whats-new/2026/06/aws-lambda-microvms
- The developer guide: https://docs.aws.amazon.com/lambda/latest/dg/lambda-microvms-guide.html
- Running and using MicroVMs, with the idle policy, the hooks, the
  lifespan and the quota:
  https://docs.aws.amazon.com/lambda/latest/dg/microvms-launching.html
- MicroVM image snapshots and uniqueness:
  https://docs.aws.amazon.com/lambda/latest/dg/microvms-images-snapshots.html
- Lambda quotas: https://docs.aws.amazon.com/lambda/latest/dg/gettingstarted-limits.html
- Lambda pricing: https://aws.amazon.com/lambda/pricing/
- An article on the quota at launch:
  https://ecorpit.com/aws-lambda-microvms-10-regions-400gb-quota-cost-gap-2026/

Firecracker:
- Snapshot support:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/snapshot-support.md
- Snapshot versions:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/versioning.md
- Handling page faults on snapshot resume:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/handling-page-faults-on-snapshot-resume.md
- Random for clones:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/random-for-clones.md
- CPU templates:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/cpu_templates/cpu-templates.md
- Kernel support policy:
  https://github.com/firecracker-microvm/firecracker/blob/main/docs/kernel-policy.md
- Changelog: https://github.com/firecracker-microvm/firecracker/blob/main/CHANGELOG.md

gVisor:
- Checkpoint and restore: https://gvisor.dev/docs/user_guide/checkpoint_restore/
- A restore needs the runsc release that made the image:
  https://groups.google.com/g/gvisor-users/c/hYRsWpqD4kM
- What a checkpoint keeps of the file systems:
  https://groups.google.com/g/gvisor-users/c/caNDNkTbG00

Apple's Virtualization framework:
- `saveMachineStateTo(url:completionHandler:)`:
  https://developer.apple.com/documentation/virtualization/vzvirtualmachine/savemachinestateto(url:completionhandler:)
- `restoreMachineStateFrom(url:completionHandler:)`:
  https://developer.apple.com/documentation/virtualization/vzvirtualmachine/restoremachinestatefrom(url:completionhandler:)
- `validateSaveRestoreSupport()`:
  https://developer.apple.com/documentation/virtualization/vzvirtualmachineconfiguration/validatesaverestoresupport()
- WWDC 2023, session 10007, on saving and restoring VMs:
  https://developer.apple.com/videos/play/wwdc2023/10007/
- Developer forums, a restore with nobody signed in:
  https://developer.apple.com/forums/thread/782007
- Developer forums, save and restore speed:
  https://developer.apple.com/forums/thread/828750
- Tart's suspendable VMs: https://github.com/cirruslabs/tart/blob/main/Sources/tart/Commands/Run.swift

OpenVMM:
- Snapshots: https://openvmm.dev/guide/user_guide/openvmm/snapshots.html
- The source at the pinned tag, `openvmm-v0.5.0`, its virtio-vsock device
  and its Windows Hypervisor Platform backend:
  https://github.com/microsoft/openvmm/tree/openvmm-v0.5.0

Others who run suspended microVMs:
- E2B, sandbox persistence: https://docs.e2b.dev/sandbox/persistence
- Fly.io, suspend and resume: https://docs.fly.io/reference/suspend-resume
- Modal, memory snapshots: https://modal.com/blog/mem-snapshots
- Vercel, optimizing sandbox snapshots:
  https://vercel.com/blog/optimizing-vercel-sandbox-snapshots

Papers:
- Restoring Uniqueness in MicroVM Snapshots, 2021:
  https://arxiv.org/abs/2102.12892
- Benchmarking, Analysis, and Optimization of Serverless Function
  Snapshots (REAP), ASPLOS 2021: https://arxiv.org/abs/2101.09355
- On-demand Container Loading in AWS Lambda, USENIX ATC 2023:
  https://arxiv.org/abs/2305.13162
