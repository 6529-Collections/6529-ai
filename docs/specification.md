# 6529 AI specification

This is the specification of 6529 AI, the program that runs open-weights AI
models and gives AI agents the compute they need: inference, VMs, hosting
for their apps, IPFS storage and internet access. It says what 6529 AI does
in enough detail to build a second implementation, and it states each
requirement in the present tense.

It covers two things:
- **The service that runs today,** `6529-ai`: its offers, its API, its
  config, its data folder, model downloads, IPFS pins and proofs of
  holding, VM and hosting sessions, the egress proxy and the guard.
  Sections 1 and 2 describe it, with the parts of 13.7 and 13.8 on
  sessions, the proxy and IPFS. None of it needs the chain. Its network
  without the chain is built too (4.6). Providers announce what they
  offer on a named network. Requesters route chat to them, start sessions
  on them and check their pins, and send a session's traffic out through
  another provider's proxy.
- **The open network on the 6529 chain,** where providers announce their
  offers, are paid in $6529 and are audited. What needs the chain is not
  built. Sections 0 and 3 to 10 describe it, and section 13 describes
  champions, the AI agents the chain owns.

Section 11 lists what is built and how it is tested, then what waits for
the chain, in order. Section 12 lists the open questions. Every section or
subsection that describes something not built says so in its first line.

Figures carry a label. **[M]** is measured, **[C]** cited from a source
listed at the end, **[D]** derived by arithmetic from [M] or [C], and
**[E]** an estimate, not yet measured. The chain's specification already
reserves some numbers for 6529 AI, such as module 0x10; the other codes
here, such as `0x1010`, are proposals.
[specification-numbers.tsv](specification-numbers.tsv) lists every number
this specification reserves or proposes on chain, with its section and
status.

## In short

**Built now.**
- **6529 AI is its own program,** `6529-ai`, beside the validator and the
  desktop client. One process runs everything a machine offers, and serves
  one API on 127.0.0.1 and [::1]: the OpenAI-compatible `/v1`, the
  service's own `/ai/v1`, and a chat page at `/` (2.1 to 2.4). The command
  line, `6529-ai-cli`, drives it from a terminal.
- **Five offers, each off unless the config or the page turns it on** (1.4).
  Inference runs llama.cpp, whisper.cpp and stable-diffusion.cpp as child
  processes on loopback ports, and passes requests through to closed model
  providers' APIs. VMs and hosting run sessions on Linux, in gVisor or in
  Firecracker microVMs, and in a Linux VM per session on a Mac and on
  Windows (13.7). IPFS runs Kubo, pins content by CID and
  answers proofs of holding. Internet access runs a proxy that refuses
  non-public addresses and port 25, and records every connection in a
  hash-chained log.
- **The machine decides nothing.** `ai-probe` reads the machine and
  suggests offers, with the reason and the limits of each. The person who
  runs the service turns each offer on and off in the page, and the
  config gives each offer's settings.
- **Model files are pinned.** A catalog names each file's URL, SHA-256 and
  size. The interim registry on IPFS names each file by CID, SHA-256 and
  size, in a manifest that its index names by CID (3.2). The service keeps
  a download only when its size and SHA-256 match (2.3).
- **The guard,** when the config turns it on, lowers the service's CPU
  priority and backs off while a validator on the same computer reports
  pressure (1.7).
- **Gateway mode** serves `/v1` and the chat page on a public address, to
  API keys only (2.6).
- **The network without the chain** (4.6). With `[network]` on, the
  service runs its own libp2p host on a named network, over direct QUIC
  and TCP. Providers sign a provider document and an offer per model with
  their serving key, and the document carries the account's
  authorization. A request for a model this computer doesn't serve goes
  to a provider that offers it, and fails over as 4.4 says. That holds on
  every `/v1` route: chat with its tool calls, completions, embeddings,
  images and speech to text. A provider offers models from its catalog
  and from the registry, a registry model under its manifest's SHA-256.
  A provider's document also names the VM, hosting, IPFS and internet
  access offers it makes. Another computer starts and uses sessions on
  it, checks its IPFS pins, and sends a session's connections out through
  its proxy. Requests are free; a provider limits whom it serves by
  account and peer, and how fast. Tor, payment and audits are not built.

**Not built: the open network on the chain.**
- **6529 AI's part on the network.** `6529-ai` also keeps the registry
  cache, routes requests, pays, signs receipts and takes part in audits.
  The desktop client is where people talk to the models; it reaches
  `6529-ai` over the loopback API with the per-run owner token. The
  validator never depends on it, never shares a host or key with it, and
  keeps its CPU, memory and network budget (1.7).
- **Gateways that pay providers.** Anyone can expose the same API
  publicly as a gateway that pays providers, custodial or pass-through
  (2.6).
- **Providers choose what to offer** (1.4): inference, VMs, hosting for
  apps, IPFS storage and internet access. Each is chosen and priced
  separately, and each is open to every provider, at home, on a Mac, in a
  data center or in the cloud. The aim is to sign up the world's unused
  computers. People with their own computer use inference; VMs, hosting,
  rented storage and internet access exist for autonomous agents.
- **The chain holds only what needs consensus:** escrow, settlement,
  commitments and slashing. That is model entries, provider records and
  bonds, payer deposits, channels and their claims, receipt roots, audit
  verdicts and faults (section 3). Requests for bids, offers, prices,
  vouchers, receipts, proofs, replays and disputes travel peer to peer.
- **6529's own pieces decide who is trusted** (section 0). Providers are
  6529 identities. By default clients send traffic only to providers with
  NIC or, once $6529 exists, to bonded providers, and admit none by name.
  Auditors are identities with REP in "AI auditor", and clients weigh
  providers by REP. Appeals go to a larger drawn panel, then to a
  TDH-weighted decision. Decisions set the parameters, and each client
  chooses the list of models it shows by default.
- **Messages ride 6529's channels.** Bids and offers ride 6529 AI's own
  topics over Tor. Negotiation and disputes ride the client's encrypted
  messages, and the public providers wave carries announcements.
- **Payment.** A requester asks providers for offers, picks one and opens
  a channel on chain, from its balance or from a payer deposit. Each
  request is paid by a cumulative voucher signed off chain. Providers
  claim vouchers, 20 channels to a transaction. Once payment is in $6529,
  tickets pay any provider in the deposit's scope from the same deposit,
  for agents that hop and for failover (3.9).
- **Receipts.** Every request gets a provider-signed receipt with salted
  commitments to the input and output tokens, the model, engine, seed,
  price and time. One operation posts receipt roots in two modes: a batch
  of many providers' signed hourly roots, posted by anyone, or a
  provider's own root when a batch left it out (3.6).
- **Audits: replay first, prove only on a mismatch.** Auditors re-run the
  model on prompts they hold: their own canaries, and receipts whose
  requesters consented privately and that chain randomness drew after
  delivery. No request shows the provider whether it is one that gets
  checked. A proved-class mismatch becomes a challenge: the provider posts
  a FlashProve proof within 24 hours, a drawn panel of 7 auditors checks
  it off chain, and its verdict goes on chain as the evidence record.
- **The limit of audits.** Audits of traffic that nobody consented to
  share are canaries only. Slashing for wrong replies covers only the
  proved class: one model design, greedy, up to 1,024 tokens, served in
  data centers.
- **Slashing only for provable faults.** Bonds, slashing and how audits
  are paid are set aside for one review, and what follows is the
  proposal (section 12). A provider is slashed for no proof by the
  deadline, a proof the panel finds invalid, or equivocating receipts or
  roots. It is also slashed for a receipt it can't show in its root, or a
  prover commitment that doesn't match the public weights.
- **"Errors get rep"** has three options (3.8). The first is a
  protocol-written line, and the second the record beside REP for any
  rater. In the third, auditors who caught a fault cut the provider's REP
  from their own TDH-capped budgets, citing their reports. The
  recommendation is the third with the second.
- **Floating-point nondeterminism** is handled by two classes. The proved
  class serves the integer model exactly, so a replay is an exact check
  and a proof settles a dispute. The float class runs on any engine; its
  replay checks use a tolerance and only inform REP and routing (5.6). A
  third class, upstream, passes requests to a closed model's API. Nothing
  can replay it, so trust rests on the provider's REP and bond (1.4).
- **Nothing has cash value before $6529.** In the open network's
  rehearsal on $fake6529, a principal holds at most 50 $fake6529 in
  channels and deposits. Each signer pays its own fees in $fake6529, and
  no gateway is paid (3.1). Any provider can also serve free, within a
  daily quota per identity that it sets.
- **Chain load, once paid, is about 200 transactions per million
  requests** at launch volume [E]. Launch volume is 1 million requests a
  day and 100 providers, with desktop users on payer deposits and tickets,
  and apps with a primary and a backup channel. That is 0.34% of the
  chain's sustained 59,000 a day. If desktop users hold monthly channels
  instead, it is about 1,100 per million. At a billion requests a day it
  is about 75 per million, which needs the chain's compact encoding. By
  path: desktop tickets about 465, apps 70, gateways about 0.5 per million
  (10.3).
- **Block 1 carries** only what 6529 AI needs reserved from the start.
  That is the Balance key layout with the 8 AI holder kinds, section 8's
  cap (closed), the reserved numbers and the rule that a grant naming an
  unknown code is refused. The reserved numbers are module 0x10, family
  group 0x12 and the off-chain type names. The chain's specification has
  them all. It also carries the epoch's mix in BlockContext, kept 7
  days, which execution can read from block 1. Draws by lot read the
  chain's randomness service, which falls back to that mix (3.7). Proof
  verification in execution waits (3.1).
- **Champions** (section 13) are AI agents the chain owns, with no owner,
  admin key or upgrade authority. An open champion works in public. A
  sealed one keeps its work encrypted, with its keys and secrets in shares
  held by a committee of validators drawn for it. For each wake the
  chain's randomness draws a 6529 AI provider to run it and propose acts.
  Drawn auditors test each material act against the champion's mandate,
  and its committee signs only acts that keep to the typed rules of the
  transaction that created it. Drawn wake auditors review a sample of
  whole wakes afterwards. No stake, bond or challenge protects a champion
  from its providers.
- **How a champion lives.** Members can veto where its rules give them a
  vote. It rents VMs on 6529 AI's hosts, with recorded internet access,
  for its wakes, for work sessions with a harness such as Codex, and for
  apps it keeps running. Between wakes it hibernates, with all its state
  on IPFS. Only real state changes go on chain; the rest settle in the
  wave under roots shared by every champion, so an idle champion writes
  nothing. Its memory is IPFS objects in its waves, pinned through
  standing payments. It pays its way in $6529 and has the same
  rights as a person, validating through an existing validator.
- **What waits for the chain comes in this order** (section 11). Each
  part stands alone and is kept.
  1. The reservations in block 1.
  2. The open network on $fake6529, after the seed of REP and NIC.
  3. Payment in $6529, with bonds, the float class and tickets.
  4. The proved class, with proof challenges.
  5. Audits of unconsented traffic by private-input proofs.

**What 6529 AI needs from the chain.** Not built: each row needs the
chain's support, which the chain's specification reserves.

| Need | What the chain provides | Here |
| --- | --- | --- |
| Fees on AI operations | Fees by resource, per body section | 3.1 |
| Randomness that execution can read | The chain's randomness service, not yet specified, with the epoch's mix, `randaoMix`, as its fallback. The mix is in BlockContext from block 1, kept 7 days | 3.7 draws and panels |
| Balances held by the protocol | The Balance key layout, in block 1 | 3.1; 8 holder kinds, 6-10 and 12-14 |
| Proof verification in execution | Later; the names are reserved now | Proof kind 3 only. A 19 MB FlashProve proof is never checked on chain |
| Signed off-chain messages, grant codes | The type names and the unknown-code rule, in block 1 | 3.1 type names; pseudo-operations 0x10F0-0x10F2 |
| Bounded system work | System queue items run in bounded chunks | Queue items 0x0F38-0x0F3B and AI expiry run in chunks |
| Operation range, families, a body section | Reserved for 6529 AI | Module 0x10, group 0x12, section 8 |
| A cap per body section | `sectionCap.8` | `AI_SECTION_MAX_ITEMS`, `_BYTES`, `_RU` (3.10) |

## 0. What 6529's decentralized pieces do here

Not built: this needs the chain. None of these pieces is wired into
6529 AI yet.

**The rule this specification follows:** the chain holds what needs
consensus, which is escrow, settlement, commitments and slashing.
Everything else uses 6529's identity, REP, NIC, decisions and peer-to-peer
messaging. Those pieces decide the questions a company would otherwise
decide: who gets traffic, who checks, who rules on an appeal, and what the
rules are.

| Piece | Used here for | What it gives that a central design can't | What it costs | Where |
| --- | --- | --- | --- | --- |
| **Identity** (principals, profiles, handles) | Every provider and every payer is a principal; principal zero is allowed only for IDENTITY_CREATE. The wallet signs every transaction (3.1). A provider's free quota is counted per identity | One identity for chat, REP, bonds and payment, held by its wallet and by no company. A provider's history follows it and can't be reset by signing up again | One IDENTITY_CREATE before paying or serving. A pseudonymous principal starts with no history. See below | 3.3, 3.5, 7 |
| **NIC** | The default routing gate: a provider with NIC at the floor gets traffic. For a provider, NIC means its hardware, model and jurisdiction claims are true. A higher floor marks the sensitive tier | Community confidence that an identity is who it says, without a company's KYC. It works before bonds have value | Social and slow. A high-NIC operator is a known person, which is the point | 3.8 |
| **REP from people** | "AI reliability", "AI quality" and "AI speed" for providers, weighed by default routing and cut by auditors who catch a fault. "AI auditor" gates who audits; "AI disputes" gates dispute panels. REP from raters who paid counts double | Judgment the protocol can't compute, capped by each rater's TDH so fresh accounts can't flood it. Outside trusted groups, REP serves curation, filtering and reach, which is this use | Only TDH holders can rate. Buyers worldwide who hold no TDH lean on the record, NIC and the community's ratings | 3.7, 3.8 |
| **The audit record** (on chain) | Counters per provider: challenged, proven, failed, missed, faults. Routing defaults read them | Facts nobody can edit; no company score | Covers the proved class only, and says nothing about quality | 3.8 |
| **Decisions and rule activation** | The NIC and REP floors, AI parameters, proof kinds, the final appeal, and lists of models for clients to follow | No company decides whom to trust or what it costs. Changes are public and scheduled | See below | 3.10, 11 |
| **Drawn panels** | Proof panels of 7 auditors, appeal panels of 21, commitment checks by 7, and dispute panels of 7 high-REP holders, whose findings move no money | No single arbiter. Chain randomness picks members, and anyone can appeal | See below | 3.7, 3.8 |
| **Waves** (signed events over relays) | The public "6529 AI providers" wave: provider documents, model notes, replay reports, dispute findings, incidents | Signed and readable by people, carried by any relay, open to discussion and REP where it is read | Public, and hundreds of milliseconds a hop, so not for machine traffic | 4.1, 5.5 |
| **Encrypted messages** (the client's MLS) | Negotiation of large requests, support, evidence to a dispute panel, agent-to-agent talk | End-to-end encrypted and bound to identities; no platform reads them | See below | 4.1, 6.2, 7 |
| **libp2p over Tor** (6529 AI's own host) | Offers, requests for bids, quotes, hourly leaves, verdict signatures, inference streams | No central router or index. The asker's IP stays hidden, and providers at home serve without opening ports | 0.3-0.75 s more to the first token on a warm circuit, 10-15 s for a new onion connection (4.4). Watchers carry gossip | 4 |

What three of the pieces cost, beyond the table:
- **Identity.** Paying from your named principal shows your spending. A
  fresh principal hides it, and gives up standing.
- **Decisions.** On-chain decisions come after the chain's first phase.
  Until then, parameters come from a TDH-weighted wave vote carried in the
  signed release, each client chooses its default list of models, and the
  21-member panel is the last appeal.
- **Drawn panels.** Panel members see the prompt and reply of a challenged
  receipt, because FlashProve's checker needs them. Their fees come from
  the audit pool, and collusion is bounded by bonds, appeal and the REP
  floor. The pool, bonds and the REP floor that gates who audits are set
  aside for review (section 12).
- **Encrypted messages.** Both sides need 6529 identities with MLS
  devices. Relays carry the messages, and anyone can run one. The
  client's delivery manager fails over between relays, and no delivery
  service is named.

**What needs the chain, and why nothing else does:**
- **Escrow and settlement.** A deposit is locked so both sides can rely on
  it, and paid out exactly once.
- **Commitments.** Receipt roots make every served request undeniable and
  let anyone prove a receipt was left out. Draws need no root: they use
  receipt digests that requesters hold before the seed is known.
- **Slashing.** A bond is cut only by a rule every validator applies to
  the same evidence. Bonds and slashing are set aside for review
  (section 12).
- **Registry entries, provider records, keys, auditors and commitments.**
  Receipts, audits and slashing refer to them, so they are the same for
  everyone.

**What stays off the chain:**
- requests for bids and offers: comparing prices needs no consensus, and
  on chain each offer would be a transaction;
- live prices and capacity;
- receipts and vouchers, signed objects the chain checks only at
  settlement or in a dispute;
- proofs, 19 MB each [C];
- replay reports and dispute findings, which record judgments the chain
  can't check.

## 1. Components and processes

### 1.1 Three programs

Partly built. 6529 AI runs as its own program, `6529-ai`, with its own
data folder. The desktop client doesn't install it or talk to it yet, and
6529 AI reads nothing from the chain.

| Program | Holds | Release train | Talks to |
| --- | --- | --- | --- |
| Validator | Consensus, chain state, BLS keys, its limited key for REP, NIC and profile | Slow; it hardens | Its peers; its local API |
| 6529 client (desktop) | Chat and settings screens, the wallet and device keys in its signer process, MLS and relays | Frequent | The validator's local API, 6529 AI's local API, relays |
| 6529 AI | Engines, model files, the registry cache, routing, voucher and ticket keys, provider serving keys, receipts, audits; for a provider, whatever it offers (1.4) | Its own | See below |

6529 AI talks to its own libp2p and Tor host, IPFS and HTTP mirrors for
downloads, the validator's local API (to read state and submit
transactions) and the client. For a provider it also talks to the
upstream APIs it passes inference to, and to the internet its egress
proxy reaches.

**Built today,** `6529-ai` holds the engines, the model files, app keys,
IPFS pins, VM sessions and the egress proxy's records. It talks to its
engines and Kubo on loopback, to the model hosts the catalog names over
HTTPS, to the IPFS gateways `[registry]` names, to upstream APIs, and to
the internet through the egress proxy. When the guard polls the
validator's pressure signal, it talks to that on loopback too. It has no
libp2p host, Tor client, chain access, cache of the on-chain registry,
receipts or payment keys.

**Dependencies run one way.**
- The validator never depends on client or AI code.
- 6529 AI uses no validator crate today. Once the network is built, it
  uses these validator crates at pinned versions: `protocol` (canonical
  encoding), `commit` (tagged hashes, list trees), `chain-tx` (EIP-712
  hashing, secp256k1, Ed25519 under ZIP-215), `lightclient` and
  `releases`. It uses `p2p` once that crate takes its protocol namespace
  and topic set as configuration (4.1). It never links `node`, `node-net`
  (its bootstrap list and bridge ladder) or the block engine.
- The client uses 6529 AI's pure types crate, `ai-types`. 6529 AI never
  uses client code. It takes content addressing from the shared library
  repository once the client's `content` crate moves there.
- **Bundling** (not built): the client's installer installs 6529 AI's
  signed package as a background service, as it does the validator's, and
  shows AI screens.
- **The signed release list** (built, and its key made): 6529 AI has
  its own signed release list in the validator's format. It updates
  itself as the validator does: the service checks and downloads, and a
  separate updater the system runs installs, watches and goes back.
  [updates.md](updates.md) is its specification.
- **Where each runs** (not built). The installer offers the validator
  alone, 6529 AI alone, or both. When the holder has two computers, it
  recommends 6529 AI on the one with the GPU and the validator on the
  other. Then an engine exploit can't reach the validator's keys, AI load
  can't slow a vote, and the two onion services can't be linked by when
  one computer is on (1.7). With no local validator, 6529 AI reads chain
  state from any full node and checks every proof (1.6). One computer for
  both stays supported, under 1.7's rules.
- **6529 AI contacts 6529.io for its release list alone.** The service
  fetches 6529's signed release list from 6529.io once an hour, through
  Tor unless `[network] transport = "direct"`. With automatic updates
  on, it also fetches the newer release's package (updates.md,
  section 9). Registry entries, names, REP, NIC and balances come from
  chain state through a node. Models come by hash from any source. Beside
  the release list, the
  service contacts only the hosts its config and catalog name.

### 1.2 Inside `6529-ai`

Partly built. The repository `6529-ai` is Rust on tokio. These crates are
built:

| Crate | Does |
| --- | --- |
| `ai-types` | Pure data types shared by the crates and the desktop client: the five offers and their states, the machine profile, engines, modalities, model descriptors and the API's error shape. No I/O |
| `ai-probe` | Reads the machine and suggests offers (1.4) |
| `ai-api` | The local and gateway HTTP servers (section 2): auth, keys, the OpenAI routes, the management routes and the discovery file |
| `ai-models` | The catalog, the interim registry's index and manifests, downloads from pinned URLs, IPFS gateways and Kubo, size and SHA-256 checks, the disk reserve |
| `ai-engines` | Starts each engine as a child process on a loopback port, polls its health and restarts it; passes requests to upstreams with their keys (1.3) |
| `ai-host` | The VM and hosting offers: sessions in gVisor or Firecracker; checkpoints; the sessions' network and firewall (13.7) |
| `ai-guest` | `ai6529-init`, the init and guest agent inside a Firecracker session's image (13.7) |
| `ai-storage` | The IPFS offer: Kubo as a child process, pins by CID within a size limit, proofs of holding (1.4) |
| `ai-egress` | The internet access offer: the recording outbound proxy, its policies and its records (1.4, 13.7) |
| `ai-net` | The network without the chain: its own libp2p host over Tor, QUIC and TCP, provider documents and offers, the quote, infer, receipt, session, hold and egress protocols with failover, and typed receipts and vouchers for 0 (4.1-4.6) |
| `ai-pay` | Part A's `AiVoucher` and `AiChannelClose`, the pay keys that sign them, and the sums inside a stream: the payer's credit window and the provider's meter (6.4). Not built: channels, claims, tickets, spend policy |
| `ai-receipts` | Part B's `AiReceipt` and `AiHourLeaf`, the hourly tree, a provider's hour book, and a requester's kept receipts and their inclusion checks (5.1-5.3). Not built: anchors, challenges |
| `ai-keys` | The account's authorization: serving keys, the EIP-712 ServingGrant and its checks, and join codes (2.4). Keys sit in the data folder, the pay key that signs vouchers among them (`keys/pay.key`). Not built: the OS keystore, and ticket keys |
| `ai-store` | SQLite storage for app keys and API keys |
| `ai-web` | The chat page the API serves: chat, images, speech to text, and chat replies read aloud |
| `ai-guard` | Below-normal CPU priority, and the back-off while a validator on the same computer reports pressure (1.7) |
| `ai-service` | The service binary, `6529-ai`: reads the config, fetches missing model files, starts the engines and the offers, and serves the API |
| `ai-cli` | The command-line binary, `6529-ai-cli` |

These crates are not built; the network needs them:

| Crate | Does |
| --- | --- |
| `ai-router` | Tier choice (4.4). Provider choice and failover without the chain are built in `ai-net` |
| `ai-market` | Offer book, requests for bids, quotes, negotiation (6.2) |
| `ai-audit` | Draws, replays, canaries, challenges, proof jobs, the panel member, commitment checks (5.4-5.7) |
| `ai-chain` | Chain reads with state proofs, transaction building and submission (1.6) |

On the network, `ai-types` also holds every format in sections 3, 5 and
6, with canonical encoding, EIP-712 hashing and test vectors, and
`ai-store` also holds receipts, channels, offers and audits.

Binaries: `6529-ai` (the service) and `6529-ai-cli`. `6529-ai --config
FILE` names the config; without it, the service reads `6529-ai.toml` in
the data folder. `AI_6529_LOG` sets the log level, and logs go to
standard error.

**Processes.** These run today:
- the service;
- one child process per local engine;
- Kubo, for the IPFS offer;
- one gVisor sandbox (`runsc`) or Firecracker VM per session, for the VM
  and hosting offers;
- the egress proxy, inside the service, for the internet access offer.

Not built: a prover child for the
proved class, Cloud Hypervisor and Apple's Virtualization framework for
sessions, and downloads from IPFS gateways as verified CAR responses,
block by block. A catalog model's files come from the HTTPS URLs its
entry pins. A registry model's files come by CID through the local Kubo
or the configured gateways (3.2). Either way the service checks each
whole file's size and SHA-256.

**The data folder** is the config's `data_dir`, else the environment
variable `AI_6529_DATA`, else the platform's per-user application data
folder plus `6529-ai`: `%LOCALAPPDATA%` on Windows,
`~/Library/Application Support` on macOS, `$XDG_DATA_HOME` or
`~/.local/share` on Linux. In it:

| Path | Holds |
| --- | --- |
| `6529-ai.toml` | The config, when `--config` names no other |
| `run/api.json` | The discovery file (2.1) |
| `run/engines/<model>/` | Each engine's working folder |
| `ui/port.json` | The local port, once drawn (2.1) |
| `models/<model>/` | Each model's files, named as the catalog names them, with `.part`, `.segments` and `.verified` files beside them while they download and once they are checked |
| `registry/<name>/` | A registry model's files, named as its manifest names them, with the same files beside them |
| `served.json` | The registry models served from the page or the command line, such as `["qwen3-4b-gguf"]` |
| `start-anyway.json` | The models served with `force`, which start even when they don't fit this computer's memory, in the same form (2.3) |
| `db/ai.sqlite` | App keys and API keys, stored as SHA-256 |
| `db/pins.json` | The IPFS pins: CID, size and who asked for each |
| `ipfs/` | Kubo's repository |
| `logs/kubo.log` | Kubo's log |
| `host/images/`, `host/sessions/`, `host/checkpoints/` | Session images, each session's workspace and sandbox files, and checkpoints by SHA-256 (13.7) |
| `host/checkpoints.json` | Which checkpoints here belong to requesters on the network: a hash of each key that opens one, and whom it counts against (13.7) |
| `keys/checkpoint.key` | The key the checkpoints of this computer's own sessions are encrypted under on IPFS (13.7) |
| `keys/chain-wallet.json` | The chain wallet's secp256k1 key, sealed under the owner's passphrase (3.1) |
| `champions/<address>/` | A founder-run champion: `champion.json`, its key in `wallet.json` sealed under the founder's passphrase, its log in `log.jsonl`, and its knowledge stores in `stores/` (13) |
| `host/egress/` | The egress proxy's records (13.7) |

Not built: `tor/` (6529 AI's own Arti state; Arti locks the folder, so it
is never the validator's) and `proofs/`.

**Keys** (not built). On desktops every AI key lives in the OS keystore,
never in a plain file. A headless server has no keystore, and the
client's signer refuses such machines. Data-center providers are still
first-class: there, serving and payer keys live in an EIP-2335 encrypted
keystore file, as the validator's keys do. The passphrase comes from
systemd-creds or a TPM-sealed secret, never from a config file. Today the
service holds one signing key, this computer's serving key, in a plain
file, `keys/serving.key`, readable by its owner only on Linux and macOS;
the keystore and the encrypted file are not built. It keeps the owner
token in `run/api.json` (2.1) and reads each upstream's API key from the
environment variable or file its catalog entry names, or, for an upstream
added in the page, from `keys/upstream-<id>.key` (1.4).

### 1.3 Engine adapters

Partly built. Each local engine runs as a child process bound to
127.0.0.1 on a port drawn per start, and never holds payment state. The
service polls each engine's health and restarts one that exits, after a
pause that grows from 1 s to 60 s.

It also restarts an engine whose output says its GPU failed. After a
command buffer fails, ggml's Metal backend refuses every later
computation, and only a new process serves again. Its line then reads
"backend is in error state from a previous command buffer failure -
recreate the backend to recover". The service reads three kinds of line
in each engine's output: Metal's "Insufficient Memory"
(`kIOGPUCommandBufferCallbackErrorOutOfMemory`), any other
`kIOGPUCommandBufferCallbackError`, and ggml's error state. From the
first such line the engine is `restarting` and takes no request. 2 s
later, time for the reply to the request that hit it, the service stops
it, and starts it again after the same pause. Until then its detail says
what happened: "The image model ran out of GPU memory. Stop other
models, or try a smaller image.", or "The GPU failed a task for the
image model." for another failure. A request that failed while such a
line came gets HTTP 503 with `out_of_memory` or `gpu_failed` in place of
the engine's own error (2.5). sd-server can also answer HTTP 200 while
such a line comes: when Metal refuses it memory as it decodes an image,
as on an M1 with 16 GB, it returns a black picture. So an image waits
up to 500 ms after its reply for such a line, and with one gets HTTP 503
in place of the picture. The lines hold no request text at the
engines' default log level. An engine started with a verbose flag prints
prompts, and a prompt holding those words restarts it.

The release builds the engines for x86-64 with AVX2, FMA, F16C and BMI2,
and for 64-bit ARM with ARMv8.2's dot products and half floats. On a
processor that lacks one of these instructions, as `ai-probe` reads it
(1.4), the service starts no local engine, since each would stop at its
first such instruction and restart in a loop. A model served here fails at
once, before anything is fetched, with the probe's reason, and the
registry's serve route refuses one with HTTP 409 and that reason.
Upstream models and the other offers need no local engine, and run on
such a processor. The Linux packages warn at install on it and go on.

The adapter interface below, with
token IDs, is not built: today the service passes each request to the
engine's own OpenAI-compatible route and streams the reply back unchanged.

```rust
trait EngineAdapter {
    fn id(&self) -> EngineId;
    fn caps(&self) -> EngineCaps;            // modalities, max context, classes, logprobs, deterministic mode
    async fn load(&self, m: &ModelFiles, o: LoadOpts) -> Result<Loaded>;
    async fn unload(&self, l: Loaded) -> Result<()>;
    async fn tokenize(&self, l: &Loaded, req: &CanonicalRequest) -> Result<Vec<u32>>;
    async fn run(&self, l: &Loaded, req: CanonicalRequest, sink: TokenSink, cancel: Cancel) -> Result<RunResult>;
    async fn health(&self) -> Health;
}
// RunResult: input token ids, output token ids, finish reason, ttft_ms, duration_ms, engine_build
```

The adapter contract (not built):
- It returns the exact input and output token IDs. Receipts commit to
  them.
- It checks that the chat template and tokenizer the engine loaded hash to
  the manifest's values, and refuses to serve otherwise.
- It takes a per-request seed and applies the manifest's sampler settings.
- It streams tokens to the sink as they come, and stops within 100 ms of a
  cancel.
- **The upstream adapter is the exception.** A closed provider's API
  returns text and its own usage counts, never token IDs or the template.
  Its adapter returns the bytes and the counts, and its receipts commit to
  bytes (5.2).

| Engine | Built | Modalities | Platforms | Launch | Deterministic mode | Class |
| --- | --- | --- | --- | --- | --- | --- |
| llama.cpp (`llama-server`) | Yes | Text, vision, embeddings, text to speech | CPU, CUDA, Metal, Vulkan | `--host 127.0.0.1 --port P --alias <model> -m <file>`, `--mmproj <file>` for a vision or speech file, `--flash-attn auto`, then `--jinja`, or `--embeddings` for an embedding model. A text-to-speech model gets `-c 4096 -np 1` unless the config says. A key in `LLAMA_API_KEY` | None upstream; the CUDA deterministic change is a draft [C]. Replays use one slot and no prompt cache | Float |
| whisper.cpp (`whisper-server`) | Yes | Speech to text | Every OS | `--host 127.0.0.1 --port P -m <file> --convert` | Single thread for replay | Float |
| stable-diffusion.cpp (`sd-server`) | Yes | Images | CPU, CUDA, Metal, Vulkan | `--listen-ip 127.0.0.1 --listen-port P`, then each file by its role; no plugins | Same stack only | Float |
| PyTorch, a model's own Python code | Partly: catalog image models that take no prompt | Images | Linux in gVisor tested; CPU | No child process: a loopback engine in the service, with a key of its own, that runs each request in the model's session of the VM offer, whose policy allows no host | The model's own; the runner seeds Python's, NumPy's and PyTorch's random numbers | Float |
| Upstream (a closed provider's API: OpenAI, Anthropic, Google and others) | Yes | Whatever the upstream serves | Any machine with internet access | No child process: an HTTPS client in the service, with the provider's own upstream key | None: the upstream decides | Upstream |
| MLX (`mlx_lm` 0.32.2, MLX 0.32.5) | Yes, for chat | Text, from MLX's safetensors | A Mac with Apple silicon and macOS 14 or later | The Mac app's Python with `-I -B serve.py --model <folder> --served-model-name <model> --host 127.0.0.1 --port P --context N --parallel N --prompt-cache-bytes B`. A key in `MLX_API_KEY` | None | Float |
| vLLM (`vllm serve`), 0.34.0 | Yes, for chat | Text, and images for a model that reads them, from safetensors. Not built: embeddings, transcription | Linux with NVIDIA GPUs, CUDA 13, NVIDIA's driver 580 or later. Not built: ROCm | `serve <folder> --host 127.0.0.1 --port P --served-model-name <model> --tensor-parallel-size N --gpu-memory-utilization 0.900 --max-model-len <context or auto> --enable-prefix-caching --load-format safetensors --disable-uvicorn-access-log`, then `--max-num-seqs` with `parallel`. A key in `VLLM_API_KEY` | `VLLM_BATCH_INVARIANT=1`, beta [C] | Float; TEE label in confidential-computing mode |
| SGLang | No | Text | Linux, CUDA | `--api-key K` | `--enable-deterministic-inference`, 24-55% slower [C] | Float; TEE label |
| `intref` (new, for the proved class) | No | Text | CUDA first | In-process library or child | Bit-exact by construction: the registry's integer arithmetic, fixed accumulation order | Proved |

vLLM comes from a Python environment that `vllm-install.sh`, in the
Linux CUDA packages, makes from the wheels `pins/vllm.tsv` pins by
SHA-256; `[engines] vllm` names its `vllm` program. The service starts
it only on Linux with an NVIDIA GPU. Elsewhere, or without `[engines]
vllm`, a vLLM model fails before anything is fetched and counts no
memory, and the registry's serve route refuses one with HTTP 409. vLLM
reads the model's whole folder, as Hugging Face lays it out. A registry
folder flattens a
repository's subfolders, `__` for each `/`, and prefixes the files of a
model it holds in two formats, such as `safetensors__config.json`. When
`config.json` has such a prefix, the service links the files that share
it into `model/` in the model's working folder, by their names without
it, and vLLM reads that folder. Its tensor-parallel group takes the GPUs
`gpus` names, or every NVIDIA GPU. Of those it takes the largest power
of two that divides the model's attention heads, as its `config.json`
gives them: on 6 GPUs a model runs on 4. The service gives
it `--max-model-len` from `context`, or `auto`, which takes the longest
context its KV cache holds. Its environment turns off vLLM's usage
reports and the Hugging Face hub (`VLLM_NO_USAGE_STATS`, `DO_NOT_TRACK`,
`HF_HUB_OFFLINE`), and puts its caches, compiled graphs among them, in
the model's working folder under the data folder. vLLM runs its model in
processes of its own, one for each GPU of its group. So it starts in a
process group of its own, and SIGTERM and then SIGKILL go to the whole
group. A registry entry's `runtime` `args` come after these flags, such
as the tool-call parser a model needs (`--enable-auto-tool-choice
--tool-call-parser <name>`), then the config's own. A registry entry
can pass vLLM those two flags and `--reasoning-parser`, and no other
(3.2).

The Mac app carries MLX in `engines/mlx`: a Python runtime pinned in
`pins/binaries.tsv`, the wheels `pins/mlx.tsv` pins by SHA-256, MLX's
own among them, mlx-lm copied from its source in `pins/engines.tsv`, and
`serve.py`. `[engines] mlx` names that folder, and the app's own copy is
the default. `serve.py` runs mlx-lm's server for the one model the
service starts it with. It checks the key on every path but `/health`,
which answers 503 until the model is loaded. It refuses a request that
names another model, an adapter or a draft model, and an image given by
URL, so the engine loads no other file and fetches nothing. No browser
origin gets CORS headers. The requests it serves at once, `parallel` or
4 of them, share `context`'s tokens. Each counts its prompt and its
`max_tokens`. mlx-lm pads a batch to its longest request, so N requests
take N times the longest. A request waits while the others
leave it too little, for 10 minutes at most, and one that alone needs
more is refused. A request without `max_tokens` can write until the
context is full, so it takes the whole context and runs alone. A
request without its own sampling gets llama-server's defaults: a
temperature of 0.8, top-k 40, top-p 0.95 and min-p 0.05. A catalog or
config entry's `args` can pass mlx-lm's flags for the chat template,
sampling, `--max-tokens` and `--prompt-cache-size`, by their whole
names. `serve.py` refuses any other: mlx-lm's parser would take a
flag's prefix, such as `--trust`, as the flag. The service's own flags
come after them. The service
starts MLX only on a Mac with Apple silicon and macOS 14 or later.
Elsewhere an MLX model fails before anything is fetched and counts no
memory. A `[[serve]]` entry for one in the catalog stops the service at
its start, and the registry's serve route refuses one with HTTP 409.
Its environment turns off the Hugging Face hub and puts its home folder
in the model's working folder, as vLLM's does.

Some stable-diffusion.cpp models have a text encoder of their own: a
file with the role `llm`, `clip_l`, `clip_g` or `t5xxl`. On a Mac, such
a model whose files are more than 85% of the GPU's part of memory (1.4)
also gets `--backend te=cpu`. Its text encoders then run on the CPU, and
their weights stay out of the part macOS lets the GPU use. On a Mac
every stable-diffusion.cpp model also gets `--lora-apply-mode
at_runtime`: Metal can't run the merge of a LoRA into 16-bit weights
that sd-server does by default (2.2, LoRAs). After those flags come the
catalog entry's own `args`, then the config's `args` for the model; a
`te=` in a later `--backend` wins, and so does a later
`--lora-apply-mode`. A `[[serve]]` entry with
`context` adds `-c`, and one with `parallel` adds `-np`.

A llama.cpp chat model also gets the settings that answer sooner
(`ai_engines::speed`), before the catalog's and the config's `args`, so
theirs win. Each one is on by default only where the benchmark kept it
for that model, by its `model` file's SHA-256, and that kind of computer:
Linux on the CPU, or Linux with CUDA ([benchmarks.md](benchmarks.md)).
A Mac and Windows get none by default. `[speed]` turns each off for
every model, and a `[[serve]]` entry sets or turns off its own:

- `kv_cache`: the KV cache's type, `-ctk` and `-ctv`, such as `q8_0`.
  An 8-bit cache changes the numbers the model computes with, so it is a
  default only for a model whose answers stayed the same in the tests.
- `cache_reuse`: `--cache-reuse` with the shortest run of tokens, 64
  unless set, that llama-server moves within its cache to reuse it.
  llama-server turns it off for a model with a vision file, and for a
  cache it can't shift.
- `draft`: a draft model, a catalog ID or a registry name, with
  `--model-draft` and `--spec-type draft-simple`. llama.cpp `b12110`
  loads a draft from `--model-draft` alone and frees it again, so the
  second flag is what makes it draft. The service fetches the draft's
  files and checks its GGUF headers as a served model's. A draft that
  can't be fetched, or doesn't fit (2.3), is left out, and the model
  starts without it. A default draft must have the `model` file the
  benchmark ran.
- slots: an entry without `parallel` gets `-np N -kvu
  --kv-unified-per-slot C` when the room allows more than llama-server's
  own 4 slots (2.3). C is the request's context, and the cache holds C
  tokens for every 4 slots.

The service logs the settings each model starts with, such as
"qwen3-4b-gguf: llama-server with the draft model qwen3-0.6b". They
apply to every request the engine serves, the network's included. With `gpus`,
the engine gets `CUDA_VISIBLE_DEVICES`. Every engine gets
`CUDA_DEVICE_ORDER=PCI_BUS_ID`, so an index in `gpus` is nvidia-smi's.
A `[[serve]]` entry with `url` starts no engine: the service sends that model's requests to an engine
already running at that loopback URL. One with `start_anyway = true`
starts even when it doesn't fit this computer's memory (2.3).

- **How token IDs are obtained per engine** is checked against each pinned
  engine build. The adapter fails closed if they are missing [E: to
  confirm for llama.cpp, MLX and vLLM at the pinned versions].
- **Engine keys.** The service gives each `llama-server` a key of 24
  random bytes, new at every service start, in the environment variable
  `LLAMA_API_KEY`, and sends it with every request. A process of another
  user on the same computer can't use the engine; a process of the same
  user can read the key from the engine's environment. vLLM gets a key
  the same way, in `VLLM_API_KEY`, and so does MLX, in `MLX_API_KEY`,
  which `serve.py` checks on every path but `/health`. vLLM checks it on `/v1`, `/v2`,
  `/inference` and `/cohere` alone: `/invocations`, which runs the same
  inference, and `/metrics` answer any local process on its loopback
  port. whisper.cpp and stable-diffusion.cpp have no key
  option. Any local process can reach them on their loopback port and use
  them for free, and can read nothing else through that port. Not built:
  on Linux, each engine in its own network namespace behind a socket the
  service holds.
- **Model files are untrusted input to the engines.** Two rules are not
  built. First, only safetensors and GGUF are accepted, never pickle and
  never model code. Second, each engine runs in the OS sandbox, with no
  network beyond loopback and read-only access to its model folder (9.3).
  Today the service checks each file's size and SHA-256 against the
  catalog, and never its format. Whisper's models are GGML files
  (question 45). vLLM is the exception, in part: the service starts it
  with `--load-format safetensors`, so it loads no pickle file, and
  without `--trust-remote-code`, the flag that lets vLLM run Python from
  the model's folder. A registry manifest can't add or change either
  flag, since a manifest's `args` pass only the flags its engine's list
  in 3.2 names. The person's own catalog and config can: their `args`
  are not checked. A vLLM model's weights must be
  safetensors files, and a registry manifest with `requiresModelCode`
  true doesn't serve on vLLM.

### 1.4 Provider mode: the five offers

Partly built: the five offers run today on one machine, each off unless
the config or the page turns it on. On the network without the chain
(4.6), a provider's document names the offers it makes there, and
inference, VM and hosting sessions, proofs of holding and the egress
tunnel run between computers. Prices, payment and standing offers for
the four offers beside inference are not built.

A provider offers any of five things. Each is chosen and priced
separately, and each is open to every provider, at home, on a Mac, in a
data center or in the cloud:

| Offer | What a buyer gets | Priced per | More |
| --- | --- | --- | --- |
| Inference | Models served through section 2's API, in one class: float, proved, TEE or upstream | Million input and output tokens | 1.3, 3.4, 4.3 |
| VM | Decision steps and work sessions of hours, each in a sandbox of its own | vCPU-second, GiB-second, GPU-second, GB read | 13.7 |
| Hosting | An app kept running: a website, an API, a bot, a database, a scheduled job | The same units, paid by the day for days its health checks pass | 13.7 |
| IPFS | Content pinned and served by CID, with a daily proof of holding | GB-day held, GB served | Below; 13.8 |
| Internet access | Outbound traffic from its address, through a recording proxy | GB | Below; 13.7 |

**The aim is to sign up the world.** Homes and Macs are the supply the
network sets out to sign up, beside data centers and clouds with large
GPUs. So the home defaults below protect the home; they never shut it
out.

**Who uses what.** People with their own computer use inference: on this
computer, on their own devices, or on the network. VMs, hosting, rented
storage and internet access exist for autonomous agents, champions above
all (section 13), which have no computer of their own. The desktop client
shows people inference; the other offers appear only in provider mode.

**Detection** (built). `ai-probe` reads the machine:
- the operating system and architecture;
- the CPU's model and its physical and logical cores;
- the instructions the engines are built for that the CPU lacks (1.3):
  `asimddp`, `fphp` and `asimdhp` on 64-bit ARM Linux, from
  `/proc/cpuinfo`, and `avx2`, `fma`, `f16c` and `bmi2` on x86-64, from
  the processor. A Mac with Apple silicon lacks none;
- memory, and whether it is unified with the GPU's;
- each GPU's vendor, name and memory. A Mac's GPU gets the part of the
  memory macOS lets it use, unless `iogpu.wired_limit_mb` sets another.
  That is two thirds of the memory up to 32 GiB and three quarters
  above, in whole 16 KiB pages;
- each disk's mount point, size, free space, and whether it is erased when
  the machine stops;
- hardware virtualization: KVM, Apple's Virtualization framework,
  Hyper-V, or Windows Hypervisor Platform turned on;
- the cloud, the instance type and whether the cloud charges for
  outbound traffic, from the cloud's instance metadata;
- whether it runs on battery;
- whether it has a public address.

From that profile it suggests each offer or not, with the reason, and
lists the limits that come with it. It never blocks an offer: the person
running the service decides. The service refuses an offer only where no
backend runs at all, which today is VM and hosting on a system other than
Linux, macOS and Windows. The offers, their routes and the page say so
there: "Sandboxes run on Linux, macOS and Windows; this system runs none."
On Windows the two offers also fail at start while Windows Hypervisor
Platform is off, and say why. They fail the same way while the install
lacks `openvmm.exe` or the guest kernel.
`6529-ai-cli probe` prints the profile and the suggestions without the
service, and `GET /ai/v1/offers` returns them with each offer's state.

| Offer | Suggested when | Not suggested when |
| --- | --- | --- |
| Inference | The largest NVIDIA or AMD GPU has about 16 GB or more, or the machine has 32 GB or more of unified memory, as a Mac does | The CPU lacks an instruction the engines need. Otherwise: the machine does better using inference from others |
| VM, hosting | Linux: Firecracker where KVM exists, else gVisor. macOS with the Virtualization framework. Windows with Windows Hypervisor Platform on | Windows with Windows Hypervisor Platform off, or a laptop on battery now |
| IPFS | A disk with 100 GB or more free; on a cloud instance's local drive, as a cache only | No disk has 100 GB free |
| Internet access | A cloud instance, or a machine with a public address | No public address, and not a cloud instance |

The suggestion also names what the machine fits. For inference, that is
the largest model class at 4-bit weights, from 8B to 1T parameters. On a
cloud that charges for outbound traffic, IPFS and internet access say so.

The code differs from this specification on one point: the limits it
lists promise onion addresses, capped shares and a pause while someone
uses the computer. None of that is built.

**Configuring what is chosen** (not built). `ai-probe` also configures
what is chosen:
- **Engines** by hardware: MLX and llama.cpp with Metal on a Mac, vLLM or
  llama.cpp with CUDA on an NVIDIA machine, llama.cpp on the CPU
  elsewhere (1.3).
- **Isolation** for VMs and hosting: Firecracker or Cloud Hypervisor where
  hardware virtualization exists, gVisor where it doesn't (most cloud GPU
  instances), Apple's Virtualization framework on a Mac, and OpenVMM on
  Windows (13.7).
- **Storage:** on a cloud instance whose local drives vanish when it
  stops, IPFS only as a cache.
- **Costs:** on a cloud instance, the cloud's price for outbound traffic,
  shown beside every offer that sends bytes out.

Today the config names the engine programs, the models to serve and each
offer's backend, and nothing is configured from the profile.

**Turning offers on.** Built: each offer is off unless its table in the
config turns it on, and inference is on when `[[serve]]` lists models.
While the service runs, `POST /ai/v1/offers/{offer}` turns one offer on
or off without touching the others, and the page's Provider screen has
a switch for each. `offers.json` in the data folder keeps each choice,
and wins over the config's `enabled` at the next start. Turning an offer
off ends what it serves: its sessions, Kubo, the proxy's credentials or
the engines.

| Config table | Turns on | Its main keys |
| --- | --- | --- |
| `[[serve]]` | Inference, one model per entry. A model the catalog lacks is a registry model | `model`, `gpus`, `context`, `parallel`, `args`, `url` (a catalog model's only), `start_anyway`, `draft` (a model, or `false`), `kv_cache` (a type, or `f16` for none), `cache_reuse` (`true`, `false` or tokens) |
| `[speed]` | Nothing: each of llama.cpp's settings that answer sooner is on where the benchmark kept it (1.3) | `draft`, `kv_cache`, `cache_reuse`, `slots`, each `true` unless set |
| `[registry]` | The interim registry (3.2) | `index` (the index's CID) or `index_file`, `gateways`, `peers` |
| `[offers.inference]` | Inference on or off without emptying `[[serve]]` | `enabled` |
| `[offers.ipfs]` | IPFS. The page's `ipfs.json` wins over `storage_gb` and `announce` | `enabled`, `kubo`, `storage_gb` (10 unless set), `announce`, `announce_addrs`, `api_port`, `gateway_port`, `swarm_port`, `filestore` (on unless `false`) |
| `[offers.vm]`, `[offers.hosting]` | VMs, hosting | `enabled`, `backend` (`gvisor` or `firecracker`; `vz` on a Mac and `openvmm` on Windows, the defaults there), `runsc`, `platform`, `firecracker`, `kernel`, `firecracker_vsock`, `images_dir`, `workspaces_dir`, `max_sessions`, `session`, `privileged_prefix`, `helper`, `session_network`, `gpu` (`local`, `network`, `devices`) |
| `[offers.internet_access]` | Internet access | `enabled`, `listen`, `policy` |
| `[guard]` | The guard (1.7) | `low_priority`, `pressure_url`, `poll_seconds` |
| `[network]` | The network without the chain (4.6): using what others offer, and offering the models `offer` names and the offers `offers` names | `enabled`, `name`, `listen`, `announce`, `providers`, `offer`, `offers`, `allow_accounts`, `deny_accounts`, `allow_peers`, `deny_peers`, `require_account`, `max_concurrent`, `max_concurrent_each`, `requests_per_minute`, `prove_account`, `price_in_per_m`, `price_out_per_m` |

The config also takes `mode`, `data_dir`, `catalog`, `port`, `listen`,
`disk_reserve_gb`, `parallel_downloads`, `download_connections`,
`territory` (the countries the computer runs in, which 3.2 checks
against a registry model's license) and `[engines]` (`llama_server`,
`whisper_server`, `sd_server`, `pytorch_image` and
`pytorch_timeout_secs`). A pytorch model's session boots the image
`pytorch_image` names, "pytorch" unless set, and one of its requests
runs for at most `pytorch_timeout_secs`, 600 unless set. The
service
starts without `catalog` when every served model comes from the registry.
It refuses a key it doesn't know.

Not built: the rest of turning an offer on. Every offer is off by default
on validator machines too. On a computer that also runs a validator,
turning one on asks the holder to confirm, with a warning that recommends
a separate computer for serving (1.1). Then:

1. The holder picks offers and, for each, its prices, or "match the offer
   book's median". For inference it also picks models and classes.
2. The wallet signs PROVIDER_REGISTER: the principal, its offers and the
   bond (3.3). Without a principal, the client first offers
   IDENTITY_CREATE. The machine then posts the account's authorization,
   signed in the page (2.4), as SERVING_GRANT, which gives it its serving
   keys.
3. `6529-ai` creates the onion service, and a public listener where the
   machine has a public address and the holder allows it. It publishes
   the provider document in the public providers wave and on the network,
   and starts sending offers (4.1).
4. It serves the channels, sessions, apps and pins that name it, signs
   receipts, posts hourly leaves, claims vouchers, answers challenges and
   proofs of holding, and watches its own record. To serve the proved
   class it first registers one FlashProve commitment per proving GPU and
   waits for the panel's attestation (3.7).

**Home defaults protect the home** (not built). The data-center column
applies when `ai-probe` finds a server or a cloud instance, or the holder
says so:

| Setting | Home default | Data-center default |
| --- | --- | --- |
| Endpoints | Onion only | Public address and onion |
| GPU memory share | 70% of free memory at start | All |
| CPU share for VMs and hosting | Half the cores [E], one always left free (1.7) | All but one core |
| Disk share for IPFS and VM disks | A limit the holder sets, suggested at 10% of free disk [E] | A limit the holder sets |
| Hours | Always, or a schedule | Always |
| On laptops | Only when plugged in; everything pauses on battery | - |
| When someone uses the computer | Pause new requests and sessions; running apps keep their caps | - |
| Uplink share for serving | 50% of the measured uplink | No cap |
| Classes | Float, and upstream if chosen | Float. Proved where `intref` runs and a commitment is attested. TEE where attested. Upstream if chosen |

**What each offer exposes,** said in plain words before it is turned on:
- **Inference:** the machine reads and answers strangers' prompts. On the
  network without the chain, which runs over direct connections only, every
  requester sees the machine's address. Onion addresses, which keep a
  home's address hidden, are not built.
- **VM and hosting:** strangers' code runs on the machine, inside 13.7's
  sandboxes. A hosted app runs whenever the machine is on, and is paid
  only for days its health checks pass.
- **IPFS:** Kubo joins the public IPFS network, and every peer it
  connects to sees the machine's address. Announcing content publishes
  that address in the IPFS DHT, beside the CIDs it holds. The service
  announces nothing unless `announce` is on, or the page turned it on.
  Kubo answers any IPFS peer that connects and asks for a CID it holds,
  the registry files it fetched included, with no bandwidth limit. On the
  network, the provider document gives Kubo's addresses to every peer.
- **Internet access:** others' traffic leaves from the machine's address,
  and sites, abuse desks and the internet provider see it as the home's.
  `ai-probe` doesn't suggest it at home without a public address. Not
  built: a home that offers it sends its traffic out through Tor or a paid
  egress provider (below).
- **Upstream inference:** strangers' prompts go to the upstream under the
  provider's own account and terms.

**Inference in the upstream class.** Partly built: the service passes
requests through to a closed provider's API (OpenAI, Anthropic, Google and
others). The catalog entry names the upstream's base URL, its model name
and where the service reads its key: an environment variable or a file.
The service replaces the model name with the upstream's, removes the
`x6529` object, and sends the request with the upstream's key and none of
the caller's headers. It follows no redirect, so the key never reaches
another host. It checks each upstream with its key at most once a minute.
Not built: being paid for it. On the network a provider is paid in $6529
and pays the upstream itself. This is its own class, upstream, beside
float, proved and TEE:
- The model is a registry entry with no weights, naming the upstream and
  its model (3.2).
- Its receipts commit to the bytes sent and received, never to tokens
  (5.2), and nothing can replay them. Canaries can only compare its
  behavior with the upstream's own, so trust rests on the provider's REP
  and bond (3.7).
- Clients label who can read the prompt: the provider and the named
  upstream (section 8).
- The upstream's terms are the provider's responsibility. Question 41
  asks counsel about reselling closed APIs.
- Each client chooses whether its default list shows upstream models,
  and a request's `class: any` never includes them (2.2).

It is not a gateway's pass-through mode (1.5), where the user holds the
channel.

**Upstreams added in the page, for this computer alone.** Built. The
person who runs the service adds a closed model provider's API with their
own key in Settings: OpenAI, Anthropic, Google, or another
OpenAI-compatible API at a base URL they give. The base URL is HTTPS, or
plain HTTP to this computer's loopback. Before it keeps a key, the service checks it with one request
for the company's model list, `GET {base}/models`. It keeps the key in
`keys/upstream-<id>.key` in the data folder, 0600 on Unix. On Windows the
file takes the data folder's ACL, which the service sets again before it
writes the key, and the key isn't kept when that fails. `upstreams.json`
in the data folder names each company, its base URL and the models
chosen from its list, and never holds the key. No API reply holds
the key, and an error the company sends is cleared of anything that looks
like it before it is passed on.

The service also reads each company's model list by itself, with the
same request: 60 to 90 seconds after it starts, then 23.5 to 24.5 hours
after each read, at a random time. `upstreams.json` keeps the list it
last read, and the names the list held when the person last opened
Choose models, which `GET /ai/v1/upstreams/{id}/available` does. A model
in the list beyond those names is new, and the page counts them. A
chosen model the list lacks is retired: it stays chosen and keeps
serving, marked in the page and in `/v1/models`, until the person
unticks it. A read never changes the chosen models. A refused key shows
in the key's state; a network error or a timeout changes nothing until
the next read.

- Each chosen model is listed in `GET /v1/models` on the local surface as
  `<id>/<model>`, such as `openai/gpt-4o`, with `owned_by` `upstream` and
  `upstream` naming the company. Chat lists it the same way. An app key
  uses it only when it names it, or names no models.
- Only `POST /v1/chat/completions` reaches these models. OpenAI, Google
  and other OpenAI-compatible APIs get the request with the company's
  model name and without `x6529`, and the reply streams back unchanged.
  Anthropic's API gets it in its Messages shape at `POST {base}/messages`,
  with the key in `x-api-key` and `anthropic-version: 2026-10-21`. Text,
  images and tools go across: `tools`, `tool_choice`,
  `parallel_tool_calls`, an assistant's `tool_calls` and `tool`
  messages become Anthropic's tools, `tool_choice`, `tool_use` and
  `tool_result`. `temperature`, `top_p` and `top_k` are dropped, and
  `functions` and `function_call` are refused before anything is sent.
  The reply comes back in OpenAI's shape, whole or streamed, its
  `tool_use` blocks as `tool_calls`. The service keeps the content of
  the last 256 replies that called tools, in memory, and sends a reply
  back whole, thinking blocks included, with its calls' results.
- The service sends each request from this computer, straight to the
  base URL, through no relay: neither Tor nor the network. It goes
  through a proxy only when the service's environment names one in
  `HTTPS_PROXY` or `ALL_PROXY`, or `HTTP_PROXY` for a plain-HTTP base
  URL. It follows no redirect. The company sees this computer's IP
  address, the prompts and the replies, under its own terms and on the
  person's account with it.
- These upstreams are never in the engines, which the network's provider
  document and offers are built from, so the network never offers them,
  whatever 1.4 says of the upstream class. A gateway's public
  surface doesn't list or serve them either.
- A company that refuses the key answers as HTTP 502 `upstream_key_refused`,
  one that fails as 502 `upstream_failed`, and one whose answer doesn't
  start within 300 seconds as 504 `upstream_timeout`.

**VM and hosting.** Partly built: 13.7 sets them out. One kind of
sandbox, a session, serves decision steps, work sessions and long-running
apps. A machine without a GPU can offer both, since a work session buys
its inference from the network (13.7).

**IPFS.** Partly built. The service runs Kubo as a child process, with
its repository in the data folder's `ipfs/`. Kubo's RPC API listens on
127.0.0.1:45001 and its gateway on 127.0.0.1:45080 unless the config sets
other ports. Peers connect on port 4001, TCP and UDP, on every address,
unless `swarm_port` sets another. `POST /ai/v1/ipfs/pins` pins
a CID and records who asked for it. The service refuses a pin that would
take the pins past the storage limit: `storage_gb`, or the page's. A registry file that came from a gateway
goes into Kubo and is pinned, so the next provider can fetch it from this
one (3.2). With Kubo's filestore, on unless `filestore = false`, it goes
in by reference, so it is on disk once. A registry model whose license
excludes a country of the config's `territory` from pinning stays out of
Kubo, and one whose license excludes it from serving isn't offered on
the network (3.2). On the network, the provider's document gives Kubo's
addresses (4.6). Not built: whoever wants content kept
pays per GB-day through a standing payment, with nothing paid
upfront. That covers champions for their memory and wave (13.8), and
anyone for anything, models' weights included (3.2).
- **For the person at this computer** (built). Turned on in the page,
  IPFS keeps the registry models on this computer in Kubo, and shares
  them:
  - A registry model fetched while IPFS runs is pinned as `model <name>`
    (3.2). Each time IPFS starts, the service also adds and pins every
    registry model wholly on disk that isn't pinned, one at a time, so a
    model fetched while IPFS was off goes in too.
  - A model goes into IPFS whole or not at all. When its files don't fit
    under the storage limit, none goes in, and the page says why.
  - `ipfs.json` in the data folder keeps the page's settings, over the
    config's: the storage limit in GB, whether Kubo announces, and the
    models taken out of IPFS. The service reads it at each start of
    IPFS. A new limit holds at once, and the service refuses one below
    what the pins hold. A change to announcing starts Kubo again.
  - The first time the page turns IPFS on, it turns announcing on too,
    and says so before IPFS starts, with what that exposes (below). The
    config's `announce` stays off unless set, so a computer whose page
    never turned IPFS on announces nothing.
  - Remove takes a model out of IPFS: its pins go, and Kubo collects
    garbage, so it no longer holds their blocks. From then on the
    model's files stay out of Kubo, as for a territory excluded from
    pinning (3.2), until the person shares it again. Its files stay on
    disk, and the model is still served here.
  - The service uses its own Kubo repository in the data folder. Before
    it starts an existing node, it checks that the repository belongs
    to this service and that it can read the saved pin list. If an
    older node has no list, the service creates one only after Kubo
    reports an empty store offline. Kubo pins an empty directory when
    it creates the store. The service keeps that directory. Any other
    content stops recovery of the missing list. Restore the
    missing or damaged `db/pins.json` from a backup before starting IPFS.
    Use the data folder itself as the configured path. If you moved it,
    set the new path directly. The service refuses links to another store.
  - At each start the service compares Kubo's pins with the saved list.
    It removes pins missing from the list, except Kubo's initial
    directory and pins another task is changing. It asks Kubo to collect
    unpinned blocks even if the lists match. This finishes a collection
    interrupted by a stop. Collection waits for any fetch through Kubo
    or add still in progress, including a download of the Linux guest.
  - Proofs of holding answer a verifier on the network. On one computer
    nobody sends a challenge, so the page leaves them out;
    `POST /ai/v1/ipfs/prove` answers as before.
- **How Kubo is set up** (built). The service writes these into Kubo's
  config before each start:
  - Kubo joins the public IPFS network. It keeps `Bootstrap` as Kubo
    sets it up, `auto`, so it bootstraps from the peers Kubo's AutoConf
    names, which Kubo fetches from conf.ipfs-mainnet.org at start and
    once a day. It dials `[registry] peers` before a fetch (3.2).
  - It runs as a DHT client, `Routing.Type = "dhtclient"`: it asks the
    Amino DHT, serves no other peer's lookups, and sends no lookup to
    HTTP routers.
  - Announcing on, it provides the root CID of each pin to the DHT
    (`Provide.Strategy = "roots"`) with this computer's public
    addresses: each file of a model, its manifest and the index. A peer
    that finds a file by its root asks the same peer for its other
    blocks. `Addresses.NoAnnounce` and `Swarm.AddrFilters` leave out
    private and reserved ranges. Without `announce_addrs` it also keeps
    a reservation on a public relay and tries hole punching, so a peer
    behind no forwarded port can still connect. Announcing off, it
    provides nothing and uses no relay.
  - Never: UPnP port mapping, relaying for others, mDNS, AutoTLS, or
    the AutoNAT service.
  - Its connection manager trims from 40 connections to 20, and
    libp2p's resource manager gets 1 GB of memory, which Kubo 0.43.1
    turns into a limit of 953 inbound connections. Kubo has no
    bandwidth limit.
  - Its traffic never goes through Tor, whatever `transport` says.
- **The RPC API's credential** (built). Kubo's RPC API takes one
  credential: a secret of 32 random bytes that the service makes the
  first time it sets Kubo up. The service keeps it in the data folder's
  `keys/kubo-api.secret`, readable by its owner only on Linux and macOS.
  It writes it into Kubo's `API.Authorizations` as the only entry, and
  sends `Authorization: Bearer <secret>` on every call. Kubo refuses a
  call without it with HTTP 403. After each start the service sends one
  such call, and stops a Kubo that answers it. Every other caller of the
  API, such as the AWS smoke test, reads the secret from that file. The
  gateway takes no credential.
- **The proof of holding** (built). A verifier sends a challenge: the
  root CID, a 32-byte seed, a number of blocks (8 unless it asks for
  another, at most 64) and a deadline (30 seconds unless it sets
  another). Both sides list the DAG's blocks in one fixed walk order from
  the root, and turn the seed into positions in that list. The host
  returns the chosen blocks' CIDs and bytes, read from its own store and
  never from the network. The verifier checks that each block is the one
  the seed chose, that its bytes hash to its CID, and that the answer came
  in time. `POST /ai/v1/ipfs/prove` answers a challenge. On the network,
  `/6529/ai/1/hold` carries the challenge to a provider whose document
  names `ipfs`, and the requester checks the answer;
  `POST /ai/v1/network/hold` sends one (4.6). Not built: a verifier that
  sends challenges each day, and the serving key's signature on the
  answer.
- **What it proves:** that at that moment the host was able to produce
  those blocks within the deadline. A host missing a share of the content
  fails with a chance that grows with the share: with 8 blocks drawn, 8%
  at 1% missing, 57% at 10% and 83% at 20% [D].
- **What it doesn't prove:**
  - that the host keeps a copy of its own. It can answer from another
    pinner's copy or a fast gateway inside the deadline, so three paid
    seats can be one copy (13.8);
  - that it serves the content to anyone who asks;
  - that it held the content between proofs.
- **What it relies on:** a seed the host can't predict, such as the
  chain's randomness for that day.
- **Announcing is off in the config by default,** because announcing
  content publishes the machine's address (section 8). The page turns it
  on with IPFS, after saying so. Not built: a cloud instance whose
  local drives vanish when it stops offers IPFS as a cache only, and its
  offer says so.

**Internet access.** Partly built. A provider runs the recording egress
proxy of 13.7. Built: it serves sessions on the same machine, sessions
elsewhere with credentials from `POST /ai/v1/egress/sessions`, and
sessions on other VM hosts through the egress tunnel (4.6). It adds a
provider's credential on the routes those credentials name (13.7). It
listens where sessions on this machine reach it, at their range's
`.255.254` on port 3128, or on 127.0.0.1:3128 when the machine runs no
sessions, unless the config's `listen` names another address. It refuses
non-public addresses and port 25 unless the provider's policy says
otherwise. It records host, port, time, duration and bytes for each
connection, and passes HTTPS through `CONNECT` tunnels without reading
it, unless the requester turns TLS recording on (13.7).

A VM or hosting provider routes a session's traffic through its own
proxy. When the session's policy names an internet access provider in
`egress_provider`, the VM host's proxy sends each connection on to that
provider's proxy, through the egress tunnel `/6529/ai/1/egress` (4.6).
The connection then leaves from that provider's address, and the VM
host's address is never the one sites see. The VM host's proxy stays the
first hop: it checks the session's policy and records each request, reading
plain HTTP, and HTTPS only under TLS recording. So HTTPS without TLS
recording crosses the VM host as ciphertext, and plain HTTP doesn't.
Not built: selling outbound traffic per GB, and these:
- The proxy where the traffic leaves signs each record with its serving
  key.
- The provider chooses how its traffic leaves: its own address, Tor, or a
  paid egress provider. It also sets the categories of traffic it refuses
  and its rate limits, and its offer states all three.

**Several machines** (not built): one provider principal holds up to 64
serving keys. Each machine signs with its own key and posts its own
leaves, so no counter is shared between machines and no machine can
double-sign another's sequence numbers.

**First capacity** (not built): whoever brings the network's first
capacity, and so solves its chicken-and-egg start, registers, serves and
is audited as every provider is. No rule names it, and no client prefers
it by default.

**Auditor mode** (not built; off by default): a principal with REP in "AI
auditor" at the floor joins with a bond and lists up to 32 models
(AUDITOR_JOIN, 3.7). `6529-ai` then runs `intref` and the float engines
for those models, receives drawn replays from requesters' clients, sends
canaries from fresh principals, files challenges on proved-class
mismatches, and serves on panels when drawn. Auditing needs a GPU for the
listed models and, for panels, about 21 s of CPU and 19 MB per proof. A
commitment check needs an H100 with 330 GB of host memory for about 39
minutes [C].

**The proved class needs data-center hardware** (not built). Serving it
needs `intref`, and proving a challenged reply needs an H100 with about
300 GB of host memory (3.7). Any provider with that hardware serves it if
it chooses; homes and Macs serve the float class.

### 1.5 Gateway mode

Partly built. With `mode = "gateway"`, the service also serves `/v1` and
the chat page on the public address the config's `listen` names (2.6).
The gateway never exposes the management API or an engine port. Its
local listener on 127.0.0.1 keeps the management API, for the command
line. Onion services and the two modes below are not built.

- **Custodial:** the gateway's own channels pay providers. It bills its
  users as it likes, outside the protocol. It sees its users' prompts, as
  any API does, and forwards each provider receipt and its salts so the
  user can check that the provider received what the user sent.
- **Pass-through:** the user holds the channel and signs the vouchers; the
  gateway only carries requests. It can't spend the user's deposit.
- **No paid gateways before $6529:** the gateway mode has no billing on
  $fake6529, and 6529 runs none (3.1).
- Anyone can run one. No 6529 entity runs a gateway that converts
  currency.

### 1.6 How the desktop client uses 6529 AI

Not built: the desktop client doesn't use 6529 AI yet. The discovery file
and the identity check it relies on are built (2.1); people chat on the
page the service serves at `/` (question 42).

- **Discovery and auth:** section 2.1. The client reads `run/api.json`
  from 6529 AI's data folder, checks the service's identity by challenge,
  then sends the token.
- **Chat:** `POST /v1/chat/completions` with `stream: true`. The screen
  shows the tier, the provider's name from chain state, the class and the
  price paid. It also shows who can read the prompt. The labels are "This
  computer", "Your devices", "Provider can read it",
  "Provider can't read it in software (TEE)", and "Provider and
  <upstream> can read it" for the upstream class.
- **Wallet signatures:** 6529 AI never holds the wallet. It queues each
  wallet operation (CHANNEL_OPEN, PROVIDER_REGISTER, CAPABILITY_GRANT and
  the rest) at `/ai/v1/sign-requests`. The client fetches the unsigned
  EIP-712 message, its signer decodes it and shows a summary, and the
  client posts the signature back. **The client's signer decodes every AI
  operation it is asked to sign,** because it refuses anything it can't
  decode: no blind signing.
- **Messaging:** negotiation, support and disputes run in the client's MLS
  messages and waves (section 0). 6529 AI exposes the objects to attach
  (requests, offers, receipts, findings) at `/ai/v1/market` and
  `/ai/v1/receipts`.
- **Your devices (tier 2):** a phone pairs with the desktop's 6529 AI by
  QR code. The code carries a restricted-discovery onion address
  (`OnionListen::for_paired_app` in the validator's `p2p` crate), the
  client-authorization key and a one-time pairing secret. Only paired
  devices can even find the service.
- **Chain access:** 6529 AI reads and submits through the local
  validator's API when one runs. That needs two additions to the
  validator: `GET /api/v1/chain/state/{family}/{key}`, which returns the
  value with a proof against the latest finalized `StateCommitment`, and
  `POST /api/v1/chain/tx`, admin only.
- **Without a local validator,** it reads from any full node over
  `/6529/ai/1/state`. It checks every proof against a checkpoint
  certificate, starting from a finalized checkpoint compiled into its
  release, as the validator does. Transactions go to any full node. They
  are signed, so a node can only refuse them, and `6529-ai` then tries
  another.

### 1.7 Rules so it never slows the validator

Partly built: the CPU priority, the back-off on the validator's pressure
signal and the disk reserve. The rest is not built.

These rules hold when 6529 AI and a validator share a computer, which
stays supported. A separate computer is the recommended setup (1.1). On a
computer without a validator, the back-off has nothing to poll and is
off; the other rules stay.

| Rule | Exactly | Built |
| --- | --- | --- |
| Separate process and user | Own OS service and, on Linux, its own user. Own data folder, keys and Tor state. A crash in 6529 AI touches nothing of the validator | Own process and data folder. The installers make the OS service, and on Linux the user; on Windows a per-user scheduled task stands in for a service |
| Never the validator's hosts | Own libp2p host and own Arti client. The validator's padded messages, session peers and 1 GB-a-day Tor budget stay untouched | Built: `ai-net` runs its own libp2p host and its own Arti client, with Tor's state in `tor/` in 6529 AI's data folder |
| CPU priority | Service and engines below normal: `nice 10` and the `ioprio` idle class on Linux, `BELOW_NORMAL_PRIORITY_CLASS` on Windows, background QoS on macOS for non-GPU work | Built when `low_priority` is on (below). Not built: background QoS on macOS |
| Cores | Engine CPU threads and VM vCPUs together at most (cores - 1); one core always left free | Not built |
| Memory | A model loads only if, after loading, free memory stays above the validator's 4 GiB reserve plus 1 GiB. On unified-memory Macs this counts GPU memory too. No swap for engines where the OS allows | Not built |
| Back-off | Poll the validator's pressure signal; back off under pressure (below) | Built when `pressure_url` is set (below). Not built: the validator's side of the signal (question 10) |
| Network | Serving takes at most the uplink share in 1.4. Model downloads pause while the validator reports pressure | Downloads pause under pressure. Not built: the uplink share |
| Disk | Model downloads, new IPFS pins and new VM disks stop when free disk would fall below the validator's floor plus 10 GiB | Model downloads stop at `disk_reserve_gb`, 20 GB by default; pins stop at `storage_gb`. Not built: a reserve for VM disks |
| Chain space | AI operations sit in body section 8 with their own item, byte and RU caps and fees (3.1), so they can't crowd out transfers and ratings | Not built: this needs the chain |
| Target | See below | Not measured (11.1) |

**The guard's config.** `[guard] low_priority = true` lowers the
service's priority once, before it starts any thread, so every engine,
Kubo and sandbox it starts inherits it. On Linux that is nice 10 and the
idle I/O class, set through util-linux's `ionice`. On macOS it is nice
10, and on Windows the below-normal priority class, set through
PowerShell. It never raises a priority already lower. The guard is off
unless `low_priority` or `pressure_url` is set.

**The back-off.** With `[guard] pressure_url` set to the validator's
`GET /api/v1/pressure` on loopback, the service polls it every
`poll_seconds` (5 by default). The service refuses a pressure URL that is
not on this computer's loopback. A reading carries vote lateness at the
95th percentile over 10 minutes, CPU busy, free memory, and whether the
daily TDH run is in progress. Any of three things is pressure:
- vote lateness over 1 s;
- free memory under 4 GiB, the validator's reserve;
- the TDH run, on a machine with under 16 GiB of memory.

While pressure lasts, and until 2 minutes after the last reading that
showed it, engines on the CPU restart with half their threads, and model
downloads pause. Engines on GPUs, upstreams and engines the service
didn't start keep running as they are. A validator that doesn't answer
gives no signal, so the service doesn't back off for that. Local chat
continues. Not built: taking no new network requests while it backs off,
since there are none yet.

**The target** (not measured). The machines are a 16 GiB unified-memory
laptop and a 64 GiB desktop, with 6529 AI serving at full load for 12
hours. On each, the validator's vote send time and block execution at the
99th percentile stay within 5% of the same machine without 6529 AI. 11.1
says how it is measured.

One limit stated plainly: when 6529 AI serves from the same computer as a
validator, its onion service and the validator can be linked by when the
computer is on (section 8). A separate computer removes that link.

## 2. The local and gateway API

### 2.1 Discovery and auth (local)

Built, except where marked. The local API is modeled on the validator's
local API, with no open reads beyond the chat page's static files,
because every other path touches prompts or money.

- **Address:** `127.0.0.1` and `[::1]` only, never `localhost`: the
  client refuses `localhost`, because its resolver decides where it goes.
  The port is the config's `port`. Left out, it is drawn once from
  40,000-49,151 and kept in `ui/port.json`, below Windows' dynamic ports.
  The validator draws from 20,000-39,999. Where the machine has no IPv6
  loopback, the service listens on 127.0.0.1 alone and logs a warning.
- **Discovery file:** `run/api.json`:
  `{"url": "http://127.0.0.1:<port>", "token", "pid", "api": 1}`. The
  token is 32 random bytes in lower-case base32, 52 characters, new each
  run. On Linux and macOS the file is readable by its owner only (mode
  0600, in a folder of mode 0700). The service replaces it in one step,
  and removes it when it stops.
- **On Windows the code differs:** the rule is an ACL that gives the file
  to its user, and the service sets none. The file inherits the data
  folder's ACL. Under the default data folder, in `%LOCALAPPDATA%`, that
  is the user's own; a data folder elsewhere gets whatever ACL that folder
  has.
- **Identity check before sending the token:** `GET
  /ai/v1/identity?challenge=<64 hex>` needs no key and returns
  `{"api": 1, "hmac": "<hex>"}`. The HMAC is HMAC-SHA256 keyed with the
  token's characters, over `"6529-ai identity v1" || 0x00 || challenge
  bytes`. A client that gets the wrong answer sends nothing.
  `6529-ai-cli` checks it before every command.
- **The Host header** is `127.0.0.1:<port>` or `[::1]:<port>`, exactly.
  Anything else, `localhost` included, gets HTTP 403 with
  `invalid_host`, which stops DNS rebinding.
- **Every other request** to `/v1` or `/ai/` carries `Authorization:
  Bearer <token or app key>`, or the page's session cookie. Without a
  known, live key or session it gets HTTP 401 with `invalid_api_key`.
- **Sign-in for the page,** as the validator's page signs in. At start
  the service writes a one-time link,
  `http://127.0.0.1:<port>/login?token=<64 hex>`, to `run/login-url`
  (mode 0600 on Linux and macOS), and logs the file's path, never the
  link. `POST /ai/v1/session/login-url` with the owner token, or with a
  session, gives a fresh one; `6529-ai-cli open` prints it and opens it.
  `GET /login` with an unused token less than 24 hours old answers HTTP
  303 to `/` and sets the cookie `ai6529_session_<port>`: `HttpOnly`,
  `SameSite=Strict`, `Path=/`, 7 days, extended at each use. A used,
  unknown or expired token answers HTTP 303 to `/?login=refused`, and a
  request whose `Sec-Fetch-Site` is `cross-site` HTTP 303 to
  `/?login=elsewhere` without spending the token. Wrong tokens never lock
  anyone out. The service takes the session in place of the owner token
  on `/v1` and `/ai/`.
  With it, every request but `GET` and `HEAD` carries the session's CSRF
  token in `X-CSRF-Token` and the page's own `Origin`, else HTTP 403.
  `GET /ai/v1/session` answers `{authenticated, csrf, network}` to any
  caller. `network` is false when the config's `[network]
  show_in_page` is false: the page then leaves out the network's
  choice, its sections and the account's linking, and the network's
  routes answer as before. The release's configs set it to true.
  `0.1.0-rc.1` to `0.1.0-rc.9.1` wrote one `[network]` section with
  `show_in_page = false` under a comment of their own, which
  `SHIPPED_HIDDEN_NETWORK` in `crates/ai-service/src/config.rs` lists. A
  config whose section matches it line for line, each line trimmed,
  reads as true, so an install updated from one of those releases shows
  the network, still off. A section its owner changed stays hidden. `POST /ai/v1/session/logout` ends the
  session. At most 64 sessions are kept, with at most 16 unused links.
  The sessions outlast a restart. The service keeps them in
  `ui/sessions.json` in the data folder, mode 0600 on Linux and macOS.
  Each is the SHA-256 of its cookie's value, its CSRF token and when it
  ends, and the service drops those that ended when it reads the file. Unused links
  live in memory, and a restart writes a new one. The gateway has no
  `/login` and takes no cookie.
- **Origins.** A request without an `Origin` header passes. A request with
  one passes when the origin is the page's own (`http://` or `https://`
  and the Host header), or when the app key lists it. Anything else gets
  HTTP 403 with `scope_denied`.
- **Cross-origin requests (CORS).** A browser's check before a
  cross-origin request (`OPTIONS`) carries no key, so the service answers
  it from the keys. The answer is HTTP 204 when a live key lists the
  origin, for `GET` and `POST` with the `Authorization` and `Content-Type`
  headers, with `Access-Control-Max-Age` 600. Anything else, and any path
  under `/ai/`, gets HTTP 403. A model API reply to a listed origin names it in
  `Access-Control-Allow-Origin`. No reply allows credentials, so the
  page's sign-in cookie is never used from another origin.
- **The chat page:** `/`, `/index.html`, and the page's modules,
  stylesheets, fonts and icons, such as `/app.js` and `/assets/app.css`,
  are its static files, served without a key, to `GET` and `HEAD` only
  (question 43). They carry no data. The page signs in with a one-time
  link and keeps no token of its own. It keeps an app key a person
  pastes into it in the browser's local storage, sends it on `/v1` only,
  and refuses anything that doesn't start with `6529ai_`, so it never
  keeps the owner token.
- **Owner token:** the token in `run/api.json` is for the desktop client
  and the command line. It does everything, and it and the page's
  session alone reach the management API under `/ai/`, but for the
  session paths an app key with the `sessions` scope reaches (2.4).
- **App keys** let other local apps and agents in. The owner token makes
  them at `POST /ai/v1/keys`. They have the form `6529ai_<26 base32>` and are
  stored only as SHA-256; the key itself is shown once. Each carries the
  scopes below.

| Scope field | Meaning | Built |
| --- | --- | --- |
| `models` | An allowlist of model IDs, or all when left out | Yes |
| `origins` | Browser origins allowed, if any | Yes |
| `expiresAt` | A Unix time at most 90 days ahead. `expiresInDays` sets it instead; left out, 30 days | Yes |
| `sessions` | Whether the key starts VM and hosting sessions on this computer and uses the ones it started (2.4). It reaches no other session, and gives none a credential route | Yes |
| `mcp` | Whether the key reaches this computer's tools over MCP, at `/mcp` (2.7). It reaches nothing under `/ai/` | Yes |
| `metrics` | Whether the key reads `GET /metrics` (2.4). A key with it can give an empty `models` list, which allows no model | Yes |
| `tiers` | Any of `local`, `devices`, `network` | No |
| `spend` | Caps per request, per day and per 30 days, in the payment asset | No |
| `classes` | Allowed classes: float, proved, TEE, upstream. Upstream only when listed by name | No |
| `rate` | Requests a minute and tokens a day | No |

For one local job the owner can give an agent a chat grant instead.
`POST /ai/v1/chat-grants` takes `request`, `uses` (1 to 65,535) and
`expiresAt` (Unix seconds, at most 90 days ahead). The request has
exactly three fields. They are the local chat model's `model` ID,
`messages` (one or more pairs of `role` and text `content`) and
`max_tokens` (1 to 65,535). Each role is `system`, `user` or
`assistant`. Each body fits in 1 MiB.

The owner gives the agent the request and the returned `6529task_` key. The agent
sends the same request to the local `POST /v1/chat/completions` with
the key as a bearer token and no Origin header. Field order and JSON
spacing can change. The grant reaches no other API, upstream or network
model. A grant requires a local llama.cpp, MLX or vLLM engine with an
API key. The service checks for that key and a loopback address before
dispatch. An operator who attaches an engine must check that the engine
itself refuses requests without the key.

The grant binds the model ID and engine family. Changing the family
under the same ID requires a new grant. Keeping both while replacing
the weights does not. The service keeps SHA-256 hashes of the key and
request. The request hash uses the v2 local chat domain. Someone
with the database can check guesses about a short prompt.

If the model is still loading, the service returns 503 without spending
a use. Once the engine can take requests, the service checks the grant
and spends one use in a single transaction before sending the request.
A failed send or an error from the engine still costs that use. The
engine enforces the reply length. Revoking or rotating a key stops new
admissions under it. Work already admitted can finish. Restoring an
older database can also restore old grants and their unused calls.

- **OpenAI SDKs work unchanged:** base URL `http://127.0.0.1:<port>/v1`,
  API key = an app key. Not tested yet with the SDKs themselves (11.1).

### 2.2 OpenAI-compatible endpoints

Partly built: the endpoints marked built. The `x6529` objects and network
models are not built.

| Endpoint | Built | Notes |
| --- | --- | --- |
| `GET /v1/models` | Yes | The models the key allows, each with `id` (the catalog's model ID), `owned_by` (`local`, `upstream` or `network`), `modality`, `capabilities` and `state`. Network models follow, as `<name>@<first 8 hex of modelId>` with their modality and `providers` (4.6). Not built: the default list |
| `GET /v1/models/{id}` | Yes | One model, as above |
| `POST /v1/chat/completions` | Yes | Passed to the engine as the caller sent it (see below) |
| `POST /v1/completions` | Yes | As above, plain prompt |
| `POST /v1/embeddings` | Yes | |
| `POST /v1/audio/transcriptions` | Yes | Multipart. For whisper.cpp, the service passes `file`, `language`, `prompt` and `temperature` to the engine's `/inference`. It takes `response_format` `json` (the default), `text`, `srt`, `vtt` or `verbose_json` |
| `POST /v1/audio/speech` | Yes | JSON: `model`, `input` of at most 4,096 characters, `voice` and `response_format`. llama.cpp's `/tts` speaks it piece by piece, as below. An upstream gets it under its own model name. Not on the network |
| `POST /v1/images/generations` | Yes | stable-diffusion.cpp, or a pytorch model (below). `x6529.lora` applies LoRAs kept on this computer (below) |
| `POST /v1/responses` | No | With the open network: stateless only (`store: false`); `previous_response_id` is refused on the network |

**A pytorch model's images** (built). The model reads `seed`, a whole
number from 0 to 2^53, drawn when left out; `steps`, from 1 to 1000, 50
when left out; and `n`, from 1 to 4. It takes no LoRA, and only
`response_format` `b64_json`. Its reply adds `x6529` with the seed, the
steps, the seconds, its session, its image and its PyTorch version.
`GET /v1/models` lists it with the capability `unconditional`. A run past
`pytorch_timeout_secs` is stopped, its session is ended, and the request
gets HTTP 504 with `timeout`. Session IDs starting `pt-` are the
engines': the VM offer refuses one from an app key or another computer.

Speech from a llama.cpp model is built. The service splits `input` into
pieces of at most 250 characters, each ending at the end of a sentence
where one comes in time, else after a word. It sends llama-server's
`/tts` one piece at a time, with `n_predict` 1,000 audio frames, and
joins the 16-bit WAV replies with 200 ms of silence between pieces.
`voice` is one of the voices llama-server lists in `GET /props`. One of
OpenAI's voice names, such as `alloy`, or no voice, speaks with the
model's first voice. Any other name gets HTTP 400 with the model's
voices. `response_format` is `wav`, the default for a llama.cpp model, or `pcm`, the same
samples without the WAV header, with the sample rate in the content
type. `mp3`, `opus`, `aac` and `flac` get HTTP 400, and so do a `speed`
other than 1, `instructions` and `stream_format` `sse`. A refusal from
the engine answers HTTP 502 `provider_refused` with the engine's words.
The registry's `chatterbox-turbo` has one voice, `default`, and speaks
at 24,000 samples a second. A registry model's speech file is the file
its manifest gives the role `projector`, unless `fileRoles` names an
engine role for it.

On the local surface, `GET /v1/models` lists the upstreams added in the
page after the models here and before the network's. Each entry is
`<id>/<model>`, with `upstream` naming the company and `retired` true
when the company's list no longer holds the model (1.4).

**How a request runs today.** The service reads the body's `model`,
finds the engine serving that model with the route's modality, checks the
key's allowlist, and sends the request on. A local engine gets the
caller's bytes unchanged, except for an image: sd-server gets the JSON
the service read, written anew without `x6529`, its prompt checked and
given the LoRAs it asks for (below). An upstream gets them with its own
model name and without `x6529` (1.4). Nothing of the caller's headers goes on: the
engine or upstream gets only the content type and its own key. The reply
streams back as it arrives, with the engine's status, content type and
cache header, Server-Sent Events included. So the fields the engine
supports are the fields that work: `stream`, `stream_options`, `seed`,
`tools` and the rest, as llama.cpp implements them. 6529 AI runs none of
a `/v1` request's tools: their calls go back to the caller. The chat
page's own tools run through the management API instead (2.4, 9.1). A
request body over 64 MiB is refused with HTTP 413.

**On the network** (partly built), every endpoint above but
`/v1/responses` and `/v1/audio/speech` goes to a provider when no engine
here serves the model for that route (4.6). A provider offers no
text-to-speech model. Built: the request goes to the provider's engine as
the caller sent it, so the fields that engine supports are the fields
that work. A chat or completion goes with `stream` and
`stream_options.include_usage` set; an embedding, an image or a
transcription goes without `stream`. A provider refuses an image whose
prompt names LoRAs in an `<sd_cpp_extra_args>` block, and a requester
refuses an image for a network model that names a LoRA, before it
leaves (below). A chat's reply carries text,
reasoning text and tool calls. A completion's reply carries text. Embeddings,
images and transcripts come back whole, with the engine's status and
content type. A chat or a completion with `n` or `best_of` above 1 is
refused with HTTP 400, since the network carries one choice; a
provider refuses one that reaches it (4.3). Not built: the list below
as a contract every provider keeps.
- `stream`, `stream_options.include_usage`, `seed`, `temperature`,
  `top_p`, `max_completion_tokens` (`max_tokens` accepted) and `stop`;
- `logprobs` and `top_logprobs`, always locally, and on the network when
  the offer says so;
- `tools` and `tool_choice`, passed to the model;
- `response_format`, with `json_schema` where the engine has grammars;
- `n` and `best_of` above 1, only locally.

**Streaming on the network** (built, 4.6) is Server-Sent Events, for chat
and completions: `data: <chunk>` lines, then a usage chunk if asked, then
one more chunk with empty `choices` and the `x6529` object below, then
`data: [DONE]`. A chat's chunks carry tool-call deltas in
`delta.tool_calls` as the provider's engine streamed them. A reply that
doesn't stream holds the tool calls put together, in
`message.tool_calls`. Clients that ignore unknown fields see plain OpenAI
output.

**The `x6529` request object** (partly built). Built: `provider`, a peer
ID on the network without the chain, which that provider tries first;
`tier`, `auto`, `local` or `network` on the JSON routes, `devices`
refused (below); and `lora` on `/v1/images/generations` (below). The service removes the
object before the request goes on. Not built: the
other fields, and the `X-6529-*` headers. It sits at the top level, or
in `extra_body` in the SDKs, and each field also has an `X-6529-*`
header:

```json
"x6529": {
  "tier": "auto",              // auto | local | devices | network
  "class": "any",              // any | float | proved | tee | upstream; any never includes upstream
  "maxPriceInPerM": "0.20",    // decimal string, payment asset per 1,000,000 input tokens
  "maxPriceOutPerM": "0.60",
  "transport": "tor",          // tor | direct
  "provider": null,            // a provider principal ID to pin, or null
  "receipt": true,             // return the receipt
  "channel": null              // a channel ID to use, or null for the router's choice
}
```

**LoRAs** (built). `x6529.lora` is a list of at most 4 objects, each
`{"id", "strength"}`: a LoRA's ID, the SHA-256 of its file in lowercase
hex, and its strength from -2 to 2, 1 when left out. LoRAs are added
with the routes in 2.4, which take the owner token or the page's
session. The local surface takes the field with those, or with an app
key allowed the model, for an image model whose engine runs on this
computer. Each LoRA must be kept here. When its family and the model's
are both known, they must be the same. The families and each registry
model's family are in `crates/ai-models/src/lora.rs`.

A LoRA is kept as `loras/<SHA-256>.safetensors` in the data folder once
its safetensors header passes. Its first 8 bytes give a header of at
most 16 MiB, of JSON with no key twice. Each tensor's bytes match its
type and shape, the tensors fill the rest of the file with no gap, and at least one
is a LoRA tensor.

The service gives sd-server each LoRA as its OpenAI route takes one: an
`<sd_cpp_extra_args>` block at the end of the prompt, `{"lora":
[{"path", "multiplier"}]}`, with the file's absolute path and the
strength. The block keeps the settings of the first block the prompt
already had, and the prompt's other blocks are taken out. That route
opens whatever path such a block names. So the service refuses an image
prompt whose block has a `lora` key, or a block that isn't one line of
one JSON object, on every surface and from the network. The gateway
surface refuses `x6529.lora` with `lora_not_local`, and so does the
local surface for a model served on the network or upstream. Neither
the gateway's callers nor requests from the network apply this
computer's LoRAs, and no LoRA leaves it.

`auto` means: this computer if the model is loaded, else your devices if
one of them has it, else the network if the key allows it. Built without
paired devices:
- `auto` is this computer when an engine here serves the model, else a
  closed model added in Settings by that name, else the network;
- `local` is this computer, and the closed models added in Settings,
  whose requests go to their companies (1.4);
- `network` is the network only, even when an engine here serves the
  model. It answers 404 `model_not_found` when no provider offers it.

`class: any` means float, proved or TEE. The upstream class sends the prompt to a
company outside the network, so a caller gets it only by asking for
`upstream` by name (1.4).

**The `x6529` response object** (partly built) holds `tier`, `provider`
(principal ID and name from chain state), `class` and `modelId`. It also
holds `charge` and `cumulative` (decimal strings), and `receipt` (the CE
bytes in base64 and its digest). It holds `salts` only for the owner token
or for the key that asked. In a non-streaming reply it sits at the top
level. Built, on the network without the chain: `tier` (`network`),
`provider` as the peer ID and the account, `class`, `modelId`, and
`receipts`, each provider's signed receipt (4.6). `receipt` is the last
provider's typed receipt (5.1), `{"ce", "sig", "digest"}` with the CE in
base64, with its `charge` and `cumulative`, both `"0"`. When that
provider sent none, or one that didn't check, `receipt` is null and
`noReceipt` says why. A whole reply that is a
JSON object holds it at the top level; any other, such as a transcript as
plain text, carries it in the `X-6529` header as JSON. A streamed reply
that moves to another provider sends a chunk whose object has
`continued: true`. Not built: `salts`.

### 2.3 Model management (local only)

Partly built: downloads, and the interim registry's routes below. The
catalog and the config's `[[serve]]` choose the models, and so does
`served.json`, which holds the registry models served from the page or
the command line. At start the service checks each served model's files,
downloads what is missing or damaged, and starts its engine, the
catalog's models smallest first, so small models serve while large ones
download. A registry model's engine is listed once its manifest is read;
when the index or the manifest can't be read, the service tries again
every 60 seconds. Before it fetches a model's files or starts its
engine, the service checks that the model fits (below). `GET /v1/models` and
`GET /ai/v1/status` show each model's state: `preparing` (checking or
downloading, with bytes done and total), `starting`, `ready`,
`unhealthy`, `restarting`, `failed` (with the reason) or `stopped`.

**The fit check** (built). The models served at once can take, in
model files together, the memory this computer gives models:
`MachineProfile::model_budget` in `ai-types`, which `GET /ai/v1/offers`
sends as `modelBudget` and the page's estimate shows.

| Computer | Models' files can take | Files and working memory can take |
| --- | --- | --- |
| NVIDIA or AMD GPUs | 85% of their memory together | All of their memory |
| A Mac with Apple silicon | 85% of the GPU's part of memory (1.4), or of the memory less 5 GiB when that is less | All of the GPU's part of memory |
| Neither | Half the memory. The page suggests models up to 5.5 GB, which run slowly on the CPU | 75% of the memory |

The second limit is `room_bytes` in `modelBudget`. A model's working
memory is what its engine holds beside its files while it serves,
counted from the flags the service passes that engine
(`ai_engines::launch::working`):

- llama.cpp: the KV cache and the compute buffers. The KV cache is the
  context's tokens times what each token keeps in every layer. That is
  keys and values of the widths the model's GGUF headers give, 2 bytes
  each or the types `-ctk` and `-ctv` name. A layer with a sliding
  window keeps the window and a batch. The context is the last `-c` on
  the engine's command line. The service gives a chat model 16,384
  tokens, or 4,096 when the memory its cache goes in is 12 GiB or less.
  That memory is a Mac's, the NVIDIA GPUs' the model runs on, or else
  the computer's. Without `-c`, as for an embeddings model, or with `-c 0`,
  the check counts 4,096, the least llama.cpp sizes it to. llama.cpp
  takes more when the GPU's free memory allows: without `-c`, on an L4,
  `qwen3-0.6b` got its 40,960 tokens and a KV cache of 4,480 MiB. The compute buffers count 1.4 times a batch's logits: 512 tokens,
  or what `-ub` names, times the vocabulary times 4 bytes. A vision
  projector's work isn't counted. A text-to-speech model gets 4,096
  tokens. Its speech file counts 1 GiB more, for its voice encoder, code
  predictor and vocoder. On a c7i.4xlarge, `chatterbox-turbo` with
  `-c 4096 -np 1` held 2,599 MiB resident once it had spoken, its files
  989 MiB. A draft model (1.3) adds its files to
  the model's. Its working memory is its own KV cache of the same
  context, 2 bytes a value unless `-ctkd` and `-ctvd` say, and its
  compute buffers by the same rule. Until the draft's files are here,
  its files count a second time in place of its working memory.
- vLLM: its part of the GPUs it runs on, less its files. At its start
  vLLM takes `--gpu-memory-utilization` of each GPU of its group, 0.90
  unless the model's or the config's flags give another, and keeps its
  weights, its buffers and its KV cache in it. It starts only when its
  files, 2 GiB a GPU of buffers, and the KV cache of one request of the
  whole context fit in that part. The context is the one `context` or
  `--max-model-len` names, or 4,096 tokens with `auto`. The KV cache
  takes each layer's keys and values from the model's `config.json`, 2
  bytes each, or 1 with `--kv-cache-dtype fp8`. A layer with a sliding
  window keeps the window, a latent-attention layer one latent vector,
  and a linear-attention layer nothing a token. When they don't fit,
  the check counts what the GPUs would need for them at that part, which
  is more than they have.
- MLX: twice the KV cache of its context, which the requests it serves
  at once share, and 1 GiB for Python, MLX and its buffers. One cache is
  the running requests'; the other is the caches of earlier prompts it
  keeps to use again, which `--prompt-cache-bytes` bounds to the same
  size. Each request's cache grows in steps of 256 tokens, so the context
  counts 256 more tokens for each of `parallel` requests. The KV cache
  takes each layer's keys and values from the model's `config.json`, 2
  bytes each. On an M1, `qwen3-4b-mlx-4bit` peaked at 7.35 GB with a
  request of 15,708 tokens, and the check counts 8.36 GB.
- stable-diffusion.cpp: 2 GiB, the largest compute reserve its own
  planner keeps for one part of a model. Each request names its own
  image size, so the check doesn't count by size.
- whisper.cpp: 1 GiB, an estimate nobody has measured.
- A model served elsewhere: nothing.

Until a registry model's files are here, 128 KiB for each token of
context and Qwen3's vocabulary of 151,936 tokens stand in for its
headers, or for a vLLM or MLX model's `config.json`. Dense models of 0.6B to 14B parameters keep 112 KiB to 160 KiB
a token. Once the files are fetched, the service reads the headers and
checks the model again before it starts the engine.

On an M1 with 16 GB, macOS gives the GPU 11.5 GB. There llama-server
holds 604 MiB of `qwen3-0.6b` on the GPU, a KV cache of 1,792 MiB for
16,384 tokens and compute buffers of 417 MiB. The check counts 2.3 GB
of working memory beside its 0.6 GB of files. `sdxl-base-1.0` has
6.9 GB of files and counts 2 GiB. Their files, 7.6 GB, fit the 9.7 GB,
and with their working memory they come to about 12.0 GB, so the second
of them isn't started. Served together anyway, sd-server runs out of
GPU memory as it decodes an image (1.3).

Each start of the inference offer checks the served models in order: the
config's catalog models smallest first, then its registry models, then
those in `served.json`, each in its list's order. A model is not started
when, with the models started before it, its files come to more than
the first limit, or its files and working memory to more than the
second. It stays served, and its files are not fetched. `GET
/ai/v1/registry` gives why in its `notStarted`, such as "it needs about
6.6 GB, and this Mac gives models about 2.7 GB". For working memory it
reads "with their working memory it and qwen3-0.6b need about 12.0 GB
together, and this Mac has about 11.5 GB for models". A registry model
that fits by the estimates and not by its headers is held once its
files are here. A model whose engine failed counts for nothing. When a model stops being served, each
model held this way is checked again, and starts if it fits.

A llama.cpp chat model's KV cache type (1.3) counts from the first
check. Once its files are here, and before its engine starts, the check
counts it again by its headers, with its draft and its slots. A draft
that doesn't fit beside the models started before it is left out. When
slots are sized, the check takes the largest of 32, 16, 8 and 4 slots
that fits. Their cache beyond 4 slots' takes at most half of the room
that 4 slots leave, so another model still finds room. A model that
doesn't fit even with 4 slots and no draft is held, as a registry model
is. A model that starts without the check gets llama-server's 4 slots.
A served model's fetch and a draft's fetch of the same catalog model
take turns.

Three kinds of model start without the check. One is in
`start-anyway.json` in the data folder, which a serve with `force` adds
and a stop removes. One has `start_anyway = true` in its `[[serve]]`
entry. One names `gpus` in its entry, so the config placed it. A model served elsewhere, through `url` or a closed provider's
API, takes no memory here and isn't counted. When the probe reads no
memory, nothing is checked. Both limits are estimates, and memory
another program holds is in neither.

**Downloads** (built): each file comes from the HTTPS URL its catalog
entry pins; the service refuses any other scheme. A file of 1 GiB or
more downloads in parts over range requests at once, 8 unless
`download_connections` sets another number from 1 to 64. A file beside
it records how far each part got, so a restart resumes each part. The
service keeps a file only when its size and SHA-256 match the catalog,
and deletes it otherwise. A file already on disk is used as it is when
its size matches and its `.verified` file records the same hash, size and
modification time. Otherwise the service hashes it again, and deletes and
downloads again one that doesn't match.
`parallel_downloads` (2 by default) sets how many models download at
once. The service refuses a download that would leave free disk below
`disk_reserve_gb`. The pin is as good as its source: a catalog entry with
a wrong hash gets a wrong file accepted.

**Downloads by CID** (built): a registry model's files come through the
local Kubo while the IPFS offer runs: `cat` from the offset the partial
file reached, so a broken stream resumes there. Kubo dials each of
`[registry]`'s `peers` first. Each file fetched this way is then pinned
as `model <name>` within the storage limit. When the files to fetch would pass
the limit, or Kubo fails, they come through each of `[registry]`'s
`gateways` in turn instead, at `<gateway>/ipfs/<cid>`, with the range
requests and resume above, and are not pinned. With no gateway, the
fetch fails. A gateway that fails or sends wrong bytes gives way to the
next. A gateway is HTTPS, or plain HTTP to this machine's loopback.
Files that came from a gateway, or were on disk already, go into Kubo
after the fetch, and every model on disk when IPFS starts (1.4).
Registry models' files are kept in `registry/<name>/`, apart from the
catalog's.

**The interim registry's routes** (built):

| Endpoint | Does |
| --- | --- |
| `GET /ai/v1/registry?kind=&output=&served=` | The index's models (3.2), by kind, by one output among their outputs, and by whether an engine serves them here. Each with its index fields, and here: `served`, the engine's state, `onDisk` (every file checked) and the last `fetch` |
| `GET /ai/v1/registry/{name}` | The same for one model, with what its manifest says: name, publisher, format, quantization, license, the conditions in plain words, and each file |
| `POST /ai/v1/registry/{name}/fetch` | Starts fetching its missing files and answers HTTP 202. `fetch` then gives the state, the file, the bytes done and total, Kubo or a gateway, and whether the files are pinned |
| `POST /ai/v1/registry/{name}/serve` `{on, force}` | Serves it here or stops, and keeps the choice in `served.json`. With inference off or failed, serving one turns inference on. A model `[[serve]]` names, or the catalog has, answers HTTP 409, and so do the models below |

The serve route refuses `{"on": true}` for a model this computer can't
run, with HTTP 409 and `cannot_serve`. The message is "`<name>` can't be
served here: " and the first of these reasons that holds:

1. The engine `pins/engines.tsv` pins stops with an error as it starts
   this model, or can't speak for it on the speech route.
   `ENGINE_ABORTS` and `SPEECH_REFUSALS` in `ai-models` list these
   models.
2. None of the model's engines is one this service starts, or the
   service has no route for what the model makes.
3. The processor lacks the instructions the engines are built for (1.3).
4. The config names no program for the model's engine: `llama_server`,
   `whisper_server` or `sd_server` under `[engines]`.

A bad body answers HTTP 400, and an unknown name HTTP 404, before this
check. Turning a model off is never refused, so a choice kept from before can
go. `GET /ai/v1/registry` and `GET /ai/v1/registry/{name}` give the same
reason in each model's `cannotServe`, and the engine the service would
start, such as `llama.cpp`, in `engine`. One of the two is always null.

After that check, the route refuses `{"on": true}` for a model that
doesn't fit beside the models running (the fit check, above). It
counts the model's working memory from its headers when its files are
here, and from the estimates when they aren't. It
answers HTTP 409 and `does_not_fit`, and nothing changes: `served.json`
stays as it was, and inference stays off if it was. The message is "`<name>` needs
more memory than this computer gives models: " and why, then "; to serve
it anyway, send "force": true". `cannot_serve` means the model can never
run here; `does_not_fit` means it can, with too little memory. With
`"force": true` the route serves it whether it fits or not, and keeps
the name in `start-anyway.json` as well, so each later start lets it
start. `{"on": true}` for a model the fit check held starts it if it
fits now. A held model shows `served: true` with its reason in
`notStarted`, and no engine state. For a model `[[serve]]` names that
the fit check held, `{"on": true}` starts it, as for any other.

`6529-ai-cli registry list`, `registry fetch NAME` and `registry serve
NAME [--off | --anyway]` call them; `--anyway` sends `force`. `registry
build` needs no service. A registry
model served here goes on the network when `[network] offer` names it,
or is `["*"]`, under its manifest's SHA-256 (4.6).

The endpoints below are not built:

| Endpoint | Does |
| --- | --- |
| `GET /ai/v1/registry?list=default\|all` | Registry entries from chain state (3.2), marked if on the default list. Today's route reads the interim index, which has no default list |
| `POST /ai/v1/models` `{modelId}` | Fetches the manifest by CID, checks its SHA-256 against the entry, then fetches every file and checks each SHA-256 |
| `GET /ai/v1/models` | Installed models with state: `DOWNLOADING` (bytes done and total), `VERIFYING`, `READY`, `LOADED`, `FAILED` (reason) |
| `POST /ai/v1/models/{modelId}/load` `{engine, contextLength, gpuLayers}` | Loads into an engine, subject to 1.7's memory rule |
| `POST /ai/v1/models/{modelId}/unload` | |
| `DELETE /ai/v1/models/{modelId}` | |
| `POST /ai/v1/models/import` `{path, manifest}` | A model of your own, for tiers 1 and 2 only. It can't be served on the network until it has a registry entry |
| `PUT /ai/v1/models/{modelId}/seed` `{on}` | Seed over IPFS, unpaid; the paid IPFS offer is in 1.4. Off by default at home, because it publishes this computer's address |

### 2.4 The rest of the management API (local only)

Partly built: the paths in the first table. Every path under `/ai/`
answers the owner token or the page's session (2.1) only, on the local
listener only. An app key with the `sessions` scope also reaches the
sessions it started: `GET` and `POST /ai/v1/vm/sessions`, the paths under
`/ai/v1/vm/sessions/{id}`, `GET /ai/v1/vm/suspended`, `DELETE
/ai/v1/vm/suspended/{id}`, `GET /ai/v1/vm/images` and `GET
/ai/v1/egress/sessions/{id}`. Any other session answers it as one that
isn't there, with HTTP 404. On a Mac and on
Windows the paths under `/ai/v1/vm/` answer HTTP 501 with
`not_supported`, in the words of 1.4.

| Path | Does |
| --- | --- |
| `GET /ai/v1/status` | The service: version, API version, mode, process ID, uptime and ready models. Each engine: model, modality, engine, state, detail, URL, process ID and restarts. The machine profile and the offers suggested for it |
| `GET /ai/v1/offers` | The machine profile, suggestions and `modelBudget` (2.3). Each offer's state: `off`, `starting`, `running`, `stopping` or `failed`, with the detail or reason. What runs for IPFS, sessions and the proxy, with their pins, sessions and clients counted. The guard's state |
| `POST /ai/v1/offers/{offer}` `{enabled}` | Turn one offer on or off, keep the choice in `offers.json`, and answer with its state once it has stopped, started or failed, or after 10 seconds |
| `GET /ai/v1/keys`, `POST /ai/v1/keys`, `DELETE /ai/v1/keys/{id}` | List, make and revoke app keys. `POST` takes `name`, `models`, `origins`, `sessions`, `mcp`, `metrics`, and `expiresAt` or `expiresInDays`, and returns the key once |
| `GET /ai/v1/chat-grants`, `POST /ai/v1/chat-grants`, `DELETE /ai/v1/chat-grants/{id}` | List, make and revoke grants for one local chat request. The owner gets the key once |
| `POST /ai/v1/chat-grants/{id}/rotate` | Replace the key on a live grant, keeping its request, expiry and uses left |
| `GET /ai/v1/upstreams`, `POST /ai/v1/upstreams` | List the upstreams added in the page, with their chosen models and the last check of each key, never the key. Add one `{kind, key, name?, baseUrl?}` once its model list answers (1.4) |
| `GET /ai/v1/upstreams/{id}/available`, `POST /ai/v1/upstreams/{id}/models` `{models}`, `DELETE /ai/v1/upstreams/{id}` | Read its model list again, which checks the key and marks the list seen; choose the models Chat and `/v1/models` show; remove it and delete its key file |
| `GET /ai/v1/loras` | Each LoRA kept here with its ID, name, family, size and when it was added. Also the families, the image models this computer serves with their families, the size limit and the strength range |
| `POST /ai/v1/loras?name=..&family=..` | Add a LoRA: the body is the file, at most 1 GiB, with a `Content-Length` (2.2). `family` is an ID from the list or `unknown`; left out, the file's tensors or metadata give it. Refused below `disk_reserve_gb` free |
| `POST /ai/v1/loras/{id}` `{name, family}`, `DELETE /ai/v1/loras/{id}` | Rename a LoRA and set its family, `null` for unknown; delete it and its file |
| `GET /ai/v1/tools`, `POST /ai/v1/tools/settings` `{readPage, folder, runCode, runHosts, search}` | Each chat tool's state, the step limit, the folders picked, and the definitions the page gives a model for the tools that can run; turn a tool on or off, kept in `tools.json` (9.1) |
| `GET /ai/v1/tools/folders`, `POST /ai/v1/tools/folders` `{path, create}`, `DELETE /ai/v1/tools/folders/{id}` | The folders picked for chats; pick one by its full path, refused for a whole disk, the home folder itself, or the data folder or one that holds it; forget one |
| `POST /ai/v1/tools/run` `{chat, language, code, timeoutSecs}`, `POST /ai/v1/tools/run/stop` `{chat}` | Run Python or shell code in the chat's session, and answer with its exit code and output; end the chat's session. Below the table: the limits |
| `POST /ai/v1/tools/folder/list`, `.../read`, `.../peek`, `.../write`, `.../delete` `{folder, path, start, content}` | In a picked folder: list up to 500 entries, read 12,000 characters of a text file from `start`, read a file whole for the page, write up to 1 MiB of text, delete a file |
| `POST /ai/v1/tools/read-page` `{url, start}` | Read an http or https page through the tools' proxy, and answer with up to 12,000 characters of its text from `start` and that text quoted for the model (9.1) |
| `GET /ai/v1/tools/records` | The tools' proxy records: their head and the last 50 |
| `GET /ai/v1/mcp`, `POST /ai/v1/mcp/settings` `{on, folders, models}` | The MCP server's state, its tools, the shared folders, the keys with the `mcp` scope and the calls waiting. Turn it on or off, share picked folders, offer `ask_model`; kept in `mcp.json` (2.7) |
| `POST /ai/v1/mcp/keys/{id}` `{always}` | The tools a key's calls run without asking, of `write_file`, `delete_file` and `run_code` |
| `GET /ai/v1/mcp/approvals?after=N&wait=S`, `POST /ai/v1/mcp/approvals/{id}` `{answer}` | The calls waiting for the person, and a count of changes; with `after`, held until the count passes it, for up to `wait` seconds, at most 25. Answer one: `allow`, `always` or `refuse` |
| `GET /ai/v1/mcp/servers`, `POST /ai/v1/mcp/servers` `{name, url, token, command, args, env}` | The person's MCP servers and their tools, never a token; it connects first to each server that is on. Add one by address or as a command, kept once it lists its tools (2.7) |
| `POST /ai/v1/mcp/servers/{id}` `{on, off, always}`, `POST .../refresh`, `DELETE /ai/v1/mcp/servers/{id}` | Turn a server on or off, and turn its tools off or let them run without asking; connect again and list its tools anew; remove it and its secrets file |
| `POST /ai/v1/mcp/servers/{id}/call` `{tool, arguments}` | Call a tool the server listed and the person left on, and answer with its text, whether it failed, and that text quoted for the model |
| `POST /ai/v1/tools/search/key` `{provider, key}`, `DELETE /ai/v1/tools/search/key` | Keep a search API key for `brave` or `tavily` in `keys/search-<provider>.key`, in place of any kept before; delete it |
| `POST /ai/v1/tools/search` `{query, count}` | Search the web at the provider whose key is kept, through the tools' proxy, and answer with up to 10 results and their text quoted for the model |
| `GET /ai/v1/ipfs` | IPFS as the page shows it: its state, the storage limit and what the pins take, whether Kubo announces, its port, peers, addresses and traffic, each registry model's place in IPFS, and the other pins (1.4) |
| `POST /ai/v1/ipfs/settings` `{storageGb, announce}` | Keep either in `ipfs.json`. The limit holds at once, never below what the pins hold; announcing starts Kubo again (1.4) |
| `POST /ai/v1/ipfs/models/{name}` `{shared}` | Take a registry model out of IPFS, with garbage collection, or share it again (1.4) |
| `GET /ai/v1/ipfs/pins`, `POST /ai/v1/ipfs/pins` | List pins with the bytes stored, the limit and the free bytes; pin `{cid, requestedBy}` (1.4) |
| `POST /ai/v1/ipfs/unpin` `{cid, requestedBy}` | Drop one pin that isn't a registry model's, with garbage collection |
| `POST /ai/v1/ipfs/prove` | Answer a proof-of-holding challenge `{root, seed, blocks, answerWithinMs}` (1.4) |
| `GET /ai/v1/vm/sessions`, `POST /ai/v1/vm/sessions` | List sessions, sleeping ones included; start one, with its internet access off unless its policy's `allow` lists hosts, the credential routes this computer's owner gives it, a time limit in `timeLimitSecs`, and its sleep policy in `sleep` (13.7) |
| `POST /ai/v1/vm/sessions/{id}/sleep`, `POST /ai/v1/vm/sessions/{id}/wake` `{generation}` | Put a session to sleep, its memory, VM state and workspace kept on this computer's disk; wake it, once for each sleep (13.7) |
| `GET /ai/v1/vm/images` | The images sessions can boot, each with its digest (13.7) |
| `POST /ai/v1/vm/images` `{oci}` | Pull a container image by digest, and make the image each running session offer boots from it; answer with those images once they are made (13.7) |
| `POST /ai/v1/vm/sessions/{id}/internet` `{allow, deny, routes}` | Change a running session's lists, and with the owner token its credential routes. A session that started without the proxy's access gets it (13.7) |
| `GET /ai/v1/vm/sessions/{id}`, and `POST` to `.../exec`, `.../checkpoint`, `.../suspend` and `.../stop` | Read a session, run a command in it, checkpoint its workspace, suspend it to a checkpoint, or stop it. An exec, a checkpoint or a suspend wakes a sleeping session first, unless its policy says otherwise (13.7) |
| `GET /ai/v1/vm/suspended`, `DELETE /ai/v1/vm/suspended/{id}` | List suspended sessions; forget one, keeping its checkpoint (13.7) |
| `POST /ai/v1/egress/sessions` | Proxy credentials for a session elsewhere, with its policy and the credential routes it gets; the password is shown once (13.7) |
| `GET /ai/v1/egress/routes`, `POST /ai/v1/egress/routes`, `DELETE /ai/v1/egress/routes/{name}` | List credential routes without their secrets; add one `{name, base, inject, secret}`; remove one and take it from every session (13.7) |
| `GET /ai/v1/egress/sessions/{id}`, `DELETE /ai/v1/egress/sessions/{id}` | The records' head and the last 50 records; end the credentials and return the final head (13.7) |
| `GET /ai/v1/session`, `POST /ai/v1/session/logout`, `POST /ai/v1/session/login-url` | The page's sign-in (2.1) |
| `GET /ai/v1/network` | The network as this computer sees it: whether it serves and why not, the models other providers offer, the documents it holds, each listed provider with its source, key, state and ping round trip, each source's count and problem, its peers and its request counts (4.6). `status` is null while the network is off. `choice` gives what the page set: use and serve, the transport, the models offered (null for every model), whom it serves, the models served here, and the providers list from every source with the ones the page removed |
| `POST /ai/v1/network` `{use, serve}` | Use the network, and serve on it, or neither: kept in `network.json`, and the network starts again as chosen. Serving uses it too. When what `network.json` holds doesn't start at the next start, the network stays off, and `choice.failed` says why |
| `POST /ai/v1/network/settings` `{transport, offer, whom}` | Each field given replaces the one in force: `tor`, `direct` or `both`; the models to offer while serving, by name, or `["*"]` for every model served here; `{requireAccount, allowAccounts}`, at most 64 accounts. Kept in `network.json`, and the network starts again with them while it runs. A transport that can't reach a provider the page added is refused |
| `POST /ai/v1/network/providers` `{contact, account}`, `POST /ai/v1/network/providers/remove` `{key}` | Add a provider to use, 1 to 3 contact addresses its transport dials, or put back one the page removed; remove one by the `key` that `GET /ai/v1/network` lists. A provider the page added goes; one from another source is left out on this computer. Each changes the list at once, with no restart, and is kept in `network.json` (4.6) |
| `GET /ai/v1/account` | This computer's serving key, made the first time, the network drafts name, and the authorization signed last here |
| `POST /ai/v1/account/draft` | Draft an authorization for this computer's network `{account, keys, revoke}`: each key a public key or a join code |
| `POST /ai/v1/account/authorization`, `GET /ai/v1/account/authorization` | Keep the wallet's signature `{account, authVersion, signature}` when it recovers to the account; return the authorization signed last for this network, whole |
| `POST /ai/v1/account/join-code` | This computer's join code for `{account}` on this computer's network |
| `GET /ai/v1/chain`, `GET /ai/v1/chain/providers`, `GET /ai/v1/chain/models` | With `[chain]` on, the chain as read last: its network, rule version, finalized block and currency, which of module 0x10's operations it runs, and the provider records and model registry entries (3.2, 3.3). HTTP 503 `chain_off` while `[chain]` is off |
| `POST /ai/v1/chain/draft` `{action, account, model}` | Draft this computer's PROVIDER_REGISTER or PROVIDER_UPDATE (`provider`), the SERVING_GRANT that seats its serving key (`grant`), or a registry model's MODEL_REGISTER (`model`), as typed data for the account's wallet (3.3). HTTP 409 `chain_holds_it` when the chain holds what the draft would set already |
| `POST /ai/v1/chain/export` `{action, account, model}` | The transaction `POST /ai/v1/chain/draft` makes for `provider`, `grant` or `model`, as a file another wallet's page posts from (3.3). HTTP 400 for another action or field; HTTP 409 `chain_holds_it` as for a draft |
| `POST /ai/v1/chain/submit` `{txId, signature}`, `GET /ai/v1/chain/tx/{txId}` | Send a draft the wallet signed, once the signature recovers to the account; where a transaction stands: pending, in a block or final, with its result code |
| `POST /ai/v1/chain/draft` `{action: "claim"}`, `{action: "transfer", to, amount}` | Draft a PENDING_CLAIM of the credits the chain holds for the account, up to 16, or a BALANCE_TRANSFER of `amount` $fake6529 to the address `to` |
| `GET /ai/v1/chain/wallet` | The chain wallet: whether this computer has one, its address, whether it is unlocked, its $fake6529 balance at the finalized block and the credits held for it at the head block, the account's provider record, whether it lists this computer's serving key and from when, and where the provider setup stands |
| `POST /ai/v1/chain/wallet/create` `{passphrase}`, `POST /ai/v1/chain/wallet/import` `{secret, passphrase}`, `POST /ai/v1/chain/wallet/unlock` `{passphrase}`, `POST /ai/v1/chain/wallet/lock` | Make a new key or seal an existing one in `keys/chain-wallet.json`, and hold it unlocked; unlock it after a restart; forget the unlocked key (3.1) |
| `POST /ai/v1/chain/wallet/send` `{action, model, to, amount, channel, days}` | Draft one transaction as `POST /ai/v1/chain/draft` does, for the wallet's account, sign it with the wallet, and send it. HTTP 409 `wallet_locked` until the wallet is unlocked |
| `POST /ai/v1/chain/draft` `{action: "open", to, amount, days}`, `{action: "collect", channel}`, `{action: "close", channel}` | Draft the stage 1 draft's CHANNEL_OPEN to the provider account `to`, under this computer's pay key, for `days` (7 unless given); its CHANNEL_CLAIM of the best voucher this computer holds on a channel that pays it; or its CHANNEL_CLOSE_COOP with the close the provider's wallet signed (3.5) |
| `GET /ai/v1/chain/channels` | The payment channels this computer opened, with what each spent, what was claimed and whether a close is held, and those that pay it, with what each charged and collected |
| `GET /ai/v1/champions`, `POST /ai/v1/champions`, `GET /ai/v1/champions/{address}`, `POST /ai/v1/champions/{address}/{control}` | Founder-run champions: list them, make one, read one, and the founder's controls ([champions.md](champions.md)) |
| `POST /ai/v1/chain/wallet/provider` | Put this computer on the chain with the wallet: the account's authorization of this computer's serving key (2.4), then PROVIDER_REGISTER or PROVIDER_UPDATE, then SERVING_GRANT, each sent once the one before is final; a step the chain or the account folder holds already is skipped. HTTP 202 with the steps, which `GET /ai/v1/chain/wallet` follows |

A run of code takes at most 256 KiB of code and 300 seconds, and answers
with up to 32 KiB of each output. The chat's session, made at its first
run, reaches only `runHosts`, and stops after 15 minutes without a run
(13.7).

`GET /ai/v1/tools` also gives `folderPlace`: the place for chats'
folders, which `AI_6529_FOLDERS` names and the Linux packages' unit sets
to `/var/lib/6529-ai-folders`, the one folder outside the data folder
where that unit lets the service write. `create` makes a missing folder only
inside that place. A file written in a folder whose group can write and
that is setgid, as that place is, gets mode 0660, and the folders made
for it 2770. `GET /v1/models` gives `context_length` for a model whose
engine runs with a context the service set, else null.

A chat's folder is reached by paths relative to it. A path that leads
out of the folder, through `..` or a link, or into the data folder, is
refused with `outside_folder`, and an absolute path or a Windows device
name with `invalid_request`.

**The account's authorization** (built, and published only in provider
documents on the network without the chain, 4.6). The
provider is the holder of a 6529 account. Its wallet signs EIP-712 typed
data under `EIP712Domain(string name,string version,bytes32 salt)` =
{"6529 AI", "1", `registryDomain("6529-ai")`}. It follows the pattern of
the validator's grant under 6529 AI's own type and domain (3.3):
`ServingGrant(string purpose,address account,bytes32 networkId,uint64 authVersion,ServingKey[] keys)`
and `ServingKey(bytes pubkey)`. The purpose is "These keys may serve 6529
AI offers for this account and nothing else. They cannot move NFTs or
funds." `networkId` is the NETWORK_ID of the one network the keys serve
on: the chain's `state.network_id`, or without the chain the ID that 4.6
derives from `[network] name`. Each key is a serving key's 32-byte
Ed25519 public key, at most 64. Each carries, outside the typed data, the
key's signature over
`H("6529.AI.ServingKeyPoP.v1", registryDomain("6529-ai"), NETWORK_ID, pubkey, account)`,
with `H` the tagged hash of 3.1. A join code carries one such signature,
with its account and NETWORK_ID, so it adds a key on that network only.
For each account and network the highest signed `authVersion` counts,
even if the computer's clock went back between signatures. Each
authorization lists every key. An empty list stops them all.
Without the chain, two computers can sign different lists at one version.
The shorter list wins. At equal lengths, compare the 32-byte public keys
in the order signed. The list with the smaller byte at the first difference
wins. The order in which the lists arrive makes no difference once both
are known. A computer that has seen only one uses that list. To settle
a conflict, sign the intended list at a higher version.
The service drafts for the network
running here, else for the one its config names. It keeps the
authorization in `account/` in the data folder, numbered one above the
account's latest signed here for any network. While this computer serves
on the network without the chain, its provider document carries the
authorization (4.6). Not built: SERVING_GRANT (3.3), which publishes it
on chain.

`registryDomain(f)` is `H("6529.RegistryDomain.v1", keccak256(f))`, as
the validator derives its own. It names the network family, so a
signature for 6529 AI never counts for the validator. `networkId` names
one network of the family, in the message where the wallet shows it, as
the validator's chain authorization binds its own NETWORK_ID. A grant
signed for a test network therefore counts on no other network, and
fails on the main chain once SERVING_GRANT exists. The wallet's
signature over one network's typed data recovers to another address when
the typed data names any other, and each key's proof fails there too.
Each network keeps its own `grantVersion` (3.3). An authorization kept
in `account/` for another network, or signed before authorizations named
one, serves nowhere here. The page's Keys screen and the log say that
the wallet must sign it again for this network.

`6529-ai-cli` uses the first three: `status`, `models`, `keys list`,
`keys create NAME [--models a,b] [--days N] [--origin URL]...`, `keys
revoke ID` and `offers`, and `open [--print]` for a sign-in link. `probe` reads the machine without the service.
`--data DIR` names the data folder.

These paths are not built:

| Path | Does |
| --- | --- |
| `/ai/v1/events` (SSE) | Health, engines, downloads, network, pressure back-off, alerts |
| `/ai/v1/channels` | List, open by request for bids (6.2) or by offer, top up, close, and remove keys. Set audit consent per channel, kept on this computer and never sent to anyone (5.4) |
| `/ai/v1/market` | The offer book; requests for bids sent and received; offers to attach to a message |
| `/ai/v1/receipts` | List, export, fetch an inclusion proof, reveal one for provenance, anchor one (namespace 2), challenge one (5.7) |
| `/ai/v1/provider` | Provider mode on the network: offers on and off, start, pause, prices, earnings, audit record, claims |
| `/ai/v1/audits` | Challenges against this provider, proof jobs, responses, verdicts; in auditor mode, drawn replays, canaries and panel duty |
| `/ai/v1/grants` | Agent grants: draft a CAPABILITY_GRANT for the wallet to sign (section 7) |
| `/ai/v1/sign-requests` | Wallet operations waiting for the client's signer |
| `/ai/v1/approvals` | Actions above an app key's caps, waiting for approval in the desktop client |
| `/ai/v1/devices` | Paired devices (tier 2) |

**`GET /metrics`** (built) gives the service's counters in Prometheus'
text format, version 0.0.4, with the content type `text/plain;
version=0.0.4; charset=utf-8` and `Cache-Control: no-store`. It is off
unless the config's `[metrics] enabled` is true, and while off it answers
HTTP 404 and nothing is counted. It answers on the local listener only,
and HTTP 404 on a gateway's address. It takes the owner token, the page's
session, or an app key with the `metrics` scope (2.1). A key without the
scope gets HTTP 403 with `scope_denied`, and a request with no key HTTP
401, unless `[metrics] without_key` is true: then a request with no key
gets the metrics too. A request whose `Origin` isn't the page's own gets
HTTP 403. It answers `GET` only.

| Metric | Type | Labels | Holds |
| --- | --- | --- | --- |
| `ai6529_build_info` | gauge | `version` | 1 |
| `ai6529_uptime_seconds` | gauge | | Seconds since the service started |
| `ai6529_requests_total` | counter | `route`, `model`, `status` | API requests, by HTTP status |
| `ai6529_request_errors_total` | counter | `route`, `model`, `code` | Requests answered with HTTP 400 or more, by the error code of 2.5, or the HTTP status for an engine's or upstream's own error |
| `ai6529_requests_in_flight` | gauge | `route`, `model` | Requests passed to an engine, an upstream or the network whose reply hasn't ended |
| `ai6529_request_duration_seconds` | histogram | `route`, `model` | Seconds from the request to its reply's last byte |
| `ai6529_time_to_first_token_seconds` | histogram | `route`, `model` | For a streamed chat or completion: seconds from the request to the first chunk with text, reasoning or a tool call |
| `ai6529_tokens_per_second` | histogram | `route`, `model` | For a streamed chat or completion: its tokens after the first over the seconds from its first token to its last |
| `ai6529_engine_state` | gauge | `model`, `engine`, `state` | 1 for each engine, in its state of 1.3 |
| `ai6529_engine_restarts_total` | counter | `model`, `engine` | Times the service started the engine again |
| `ai6529_engine_resident_bytes`, `ai6529_engine_gpu_bytes` | gauge | `model`, `engine` | The resident memory of the engine's process and the processes it started, and on NVIDIA GPUs their GPU memory from nvidia-smi |
| `ai6529_fit_limit_bytes`, `ai6529_fit_used_bytes`, `ai6529_fit_free_bytes` | gauge | `rule` | The fit check's limits (2.3), what the models it started take, and the difference. Rule `files` is the files' budget, `all` the room for files and working memory |
| `ai6529_fit_model_bytes` | gauge | `model`, `part` | Each started model's `files` and `working` memory, as the fit check counts them |
| `ai6529_fit_gpu_held_bytes`, `ai6529_gpu_sessions` | gauge | | GPU memory that sessions hold, which the fit check's limits leave out, and how many sessions hold it |
| `ai6529_sessions` | gauge | `state`, `offer` | Sessions `running` by `offer` (`vm` or `hosting`), `asleep` and `suspended` |
| `ai6529_egress_bytes_total` | counter | | Bytes the internet access offer's proxy carried for sessions, both ways, since it started |

`route` is one of `chat`, `completions`, `embeddings`, `images`,
`transcriptions`, `speech`, `models`, `other` for any other path under `/v1`, and
`management` for paths under `/ai/`. `model` is the request's model ID
when an engine here, a closed model or the network serves that model.
For any other name, and for a request with no model, it is empty.
No label holds a prompt, a reply, a path, a key or an address. The
counters count requests on the local and the gateway listeners, and not
the requests this computer serves for others on the network. Without a
budget the fit check's metrics are left out, and so are the sessions'
without the VM or hosting offer and the proxy's without the internet
access offer. A token count comes from the reply's `usage` when the
caller asked for it with `stream_options.include_usage`, else from the
chunks with text, one token each.

`engine` is the engine's name in the catalog: `llama-cpp`, `whisper-cpp`,
`stable-diffusion-cpp`, `vllm`, `pytorch` or `upstream`. vLLM's server
starts its engine core as a process of its own, which holds the GPU
memory, so the memory metrics add up each engine's processes. A pytorch
model's engine runs inside the service and its model in a session, so it
has no process of its own and no memory lines. The fit check counts its
session.

### 2.5 Errors

Partly built. Errors have OpenAI's shape, `{"error": {"message", "type",
"code"}}`. The `type` follows the status: `permission_error` for 403,
`rate_limit_error` for 429, `server_error` for 500 and above, and
`invalid_request_error` for the rest. An engine's or upstream's own error
reply passes through as it sent it, with two exceptions. An upstream
added in the page has its errors take the codes below, with the
company's message in theirs. A local engine whose GPU failed while the
request ran gets `out_of_memory` or `gpu_failed` (1.3).

| HTTP | `code` | When |
| --- | --- | --- |
| 400 | `invalid_request` | A body that isn't JSON or lacks a field, a bad CID, a bad challenge, an image prompt whose `<sd_cpp_extra_args>` block names LoRAs |
| 400 | `lora_mismatch` | An image request's LoRA is for another family than its model |
| 400 | `lora_not_local` | `x6529.lora` on the gateway, or for a model served on the network or upstream |
| 400 | `not_safetensors` | An added LoRA isn't a safetensors file with LoRA tensors: the message says what failed |
| 401 | `invalid_api_key` | Missing, unknown, revoked or expired key |
| 403 | `invalid_host` | A Host header other than the local address and port |
| 403 | `scope_denied` | A model or origin outside the key's scopes, or an app key on the management API |
| 403 | `tool_off` | A chat tool that is off in Settings, or an MCP server or tool the person turned off |
| 403 | `mcp_off` | `/mcp` while the MCP server is off in Settings |
| 403 | `address_refused` | The tools' proxy refused a page's address: one that isn't public, or a port it refuses |
| 403 | `outside_folder` | A path that leads out of a chat's folder through a link, or into the data folder, or a folder to pick that is in the data folder or holds it |
| 404 | `model_not_found` | No model with that ID serves that route, or the registry has no model of that name |
| 404 | `not_found` | No such path, key, session, proxy credentials, picked folder or file in it |
| 404 | `not_pinned` | A proof asked for a CID not pinned here |
| 404 | `lora_not_found` | An image request or a change names a LoRA not kept here |
| 405 | `method_not_allowed` | Anything but `GET` or `HEAD` on the chat page's files |
| 409 | `busy`, `wrong_state` | A pin already under way, an ID in use, a session in the wrong state, or a registry model the config serves |
| 409 | `cannot_serve` | Turning on a registry model this computer can't run: its engine stops as it starts it, no engine or route for it, a processor without the engines' instructions, or no program for its engine in the config (2.3) |
| 409 | `does_not_fit` | Turning on a registry model that doesn't fit the memory this computer gives models, beside the models it runs, without `force` (2.3) |
| 409 | `not_held`, `corrupt` | A proof whose blocks are missing or don't hash to their CIDs |
| 409 | `lora_exists` | An added LoRA's file is kept here already |
| 411 | `length_required` | An added LoRA came without a `Content-Length` |
| 413 | `request_too_large` | A body over the limit: 64 MiB locally, 1 MiB on a gateway, 1 GiB for a LoRA |
| 429 | `host_full` | Every session slot is taken |
| 500 | `server_error`, `records_broken` | The key store failed, or a session's proxy records no longer verify |
| 500 | `folder_failed` | The disk refused a read, write or delete in a chat's folder |
| 500 | `engine_error` | A pytorch model's run failed, was killed for memory, or answered something other than its images |
| 501 | `not_supported` | A session action the backend doesn't have |
| 502 | `provider_refused` | The speech engine refused or broke off |
| 502 | `search_failed` | A search failed: the provider refused the key, answered with an error, or couldn't be reached |
| 502 | `fetch_failed` | A page couldn't be read: its site was unreachable, answered with an error, broke off, or sent a type the reader doesn't read |
| 502 | `ipfs_error`, `host_error` | Kubo or the sandbox failed |
| 502 | `registry_error` | The registry's index or a manifest couldn't be read, or its bytes don't hash to its CID |
| 503 | `no_provider` | The model's engine isn't ready, or didn't answer |
| 503 | `engine_unavailable` | A pytorch model's session can't run: the VM offer is off, its image is missing or has no PyTorch, or the session failed |
| 503 | `out_of_memory`, `gpu_failed` | The engine's output said its GPU ran out of memory, or failed otherwise, while the request ran; the engine starts again by itself (1.3) |
| 503 | `offer_unavailable` | The offer is off, starting, stopping or failed, or the service can't switch offers yet; the message says which |
| 503 | `no_registry` | The config has no `[registry]` |
| 503 | `lora_unavailable` | The service has no data folder to keep LoRAs in |
| 503 | `tool_unavailable` | The chat tools can't run: the service has no data folder, their proxy didn't start, for `run_code` the VM offer is off or has no image, or for `web_search` no key is kept |
| 502 | `mcp_unreachable` | An MCP server being added or called didn't answer as one, refused its token, or can't be reached |
| 502, 504 | `mcp_call_failed` | An MCP server's tool call failed or took over 120 seconds |
| 504 | `timeout` | A session command, a page read, a search, a run of code or a pytorch model's run ran past its time |
| 4xx | `upstream_refused` | An upstream added in the page refused the request: its own status, other than 401, 403 and 429 |
| 400 | `upstream_key_refused` | Adding an upstream in the page: the company refused the key |
| 429 | `rate_limited` | An upstream added in the page answered HTTP 429 |
| 502 | `upstream_key_refused` | A chat: the company of an upstream added in the page refused its key |
| 502 | `upstream_failed`, `upstream_unreachable` | The company failed, redirected or couldn't be reached |
| 504 | `upstream_timeout` | The company took too long: over 20 s for the whole check of a key, or over 300 s before a chat's answer starts |
| 507 | `over_storage_limit` | A pin would pass `storage_gb`, or a checkpoint its requester's `checkpoint_mb_each` (13.7) |
| 507 | `disk_reserve` | An added LoRA would leave free space below `disk_reserve_gb` |

On the network without the chain (4.6), five codes are built with a
second meaning:

| HTTP | `code` | When |
| --- | --- | --- |
| 400 | `invalid_request` | Also: `n` or `best_of` above 1 in a chat or a completion for a network model |
| 404 | `model_not_found` | Also: no provider on the network offers it for that route |
| 503 | `no_provider` | Also: no provider answered within the failover budget (4.4), or a reply stopped partway that no other provider can go on from; the message lists each provider's failure |
| 502 | `provider_refused` | Also: every provider tried refused; each refusal's reason is listed |
| 413 | `request_too_large` | Also: a request to the network over 1 MiB as JSON, or an audio file over 25 MiB |

A provider's engine can answer with its own error, such as HTTP 400 for
a prompt over its context. When no provider serves the request, the last
such answer passes through as the engine sent it, status included.

These codes wait for the network on the chain (not built):

| HTTP | `code` | When |
| --- | --- | --- |
| 402 | `payment_required` | No usable channel or deposit; `x6529.action` names what to do (`open_channel`, `top_up`, `approve`) |
| 402 | `spend_cap` | The request would pass a cap |
| 403 | `scope_denied` | Also tier and class outside the key's scopes |
| 409 | `price_above_max` | No offer at or under the caller's maximum |
| 429 | `rate_limited` | The key's rate, or a provider's concurrency |
| 503 | `validator_pressure` | A network request held back to protect the validator (1.7) |

### 2.6 The gateway API

Partly built. The gateway serves the same `/v1` surface and the chat page
on the public address the config's `listen` names, and nothing else. Not
built: `GET /ai/v1/registry`, read only, on the gateway.

- **Auth:** `Authorization: Bearer <API key>`. API keys are made like app
  keys, at `POST /ai/v1/keys` on the local listener, with the owner token
  (`6529-ai-cli keys create`). The gateway refuses the owner token. It
  serves plain HTTP: TLS in front of it is the operator's to set up.
- **Limits:** requests above 1 MiB are refused with HTTP 413. Not built:
  rate limits per key, set by the operator.
- **Custodial mode** (not built): the gateway picks providers and pays
  from its own channels. It returns the provider's receipt and the salts
  it used, so the user can check the commitments against the request it
  sent.
- **Pass-through mode** (not built): the request carries `x6529.payment` =
  `{channelId, voucher}`. HTTP can't carry vouchers from the client while
  a reply streams, so the one voucher prepays the request's maximum: input
  plus `max_completion_tokens` at the offer's prices. Whatever is not used
  stays as credit for the channel's next request (6.4). Over WebSocket,
  the streaming voucher flow of 4.3 applies.

### 2.7 MCP (local only)

Built. 6529 AI is an MCP server of the chat page's tools for apps on
this computer, at `/mcp` on the local listener, and an MCP client of the
person's own MCP servers, for Chat. Both speak MCP 2026-07-28 and the
2025 versions that open with `initialize`: 2025-11-25, 2025-06-18 and
2025-03-26.

#### The server

- The server starts off. The person turns it on with `POST
  /ai/v1/mcp/settings` `{on}`, kept in `mcp.json`. While it is off,
  `/mcp` answers HTTP 403 `mcp_off`.
- It speaks streamable HTTP: one JSON-RPC message per `POST /mcp`, and
  a batch is refused. GET and DELETE answer HTTP 405, since the server
  keeps no sessions and mints no `Mcp-Session-Id`. A notification or a
  response gets HTTP 202 with no body.
- A request carries `Authorization: Bearer <app key>`, with a live app
  key that has the `mcp` scope. No key, or one unknown, revoked or
  expired, gets HTTP 401 with `WWW-Authenticate: Bearer`. The owner
  token, the page's session and a key without the scope get HTTP 403
  `scope_denied`. The Host and Origin checks of 2.1 apply, and `/mcp`
  answers no cross-origin check.
- A 2026-07-28 request carries `_meta` with
  `io.modelcontextprotocol/protocolVersion` and
  `io.modelcontextprotocol/clientCapabilities`. `MCP-Protocol-Version`
  must equal that version, `Mcp-Method` the method, and on `tools/call`
  `Mcp-Name` the tool's name, else HTTP 400 with JSON-RPC error -32020.
  An unknown version gets HTTP 400 with -32022 and the versions spoken,
  and a missing capabilities object gets -32602. `initialize` answers
  with the client's version when it is a 2025 one, else 2025-11-25. A
  request with neither the header nor that `_meta` counts as 2025-03-26.
- The methods are `server/discover`, `initialize`, `ping`, `tools/list`
  and `tools/call`. Any other gets -32601, with HTTP 404 in 2026-07-28
  and HTTP 200 in the 2025 versions.
- Each tool is offered while it is on and able to run in Tools in Chat:

  | Tool | Offered | Asks the person first |
  | --- | --- | --- |
  | `read_page`, `web_search` | As in Chat | No |
  | `list_files`, `read_file` | For the picked folders shared with `folders`; a call names one by `folder`, left out when only one is shared | No |
  | `write_file`, `delete_file` | As `list_files` | Yes |
  | `run_code` | As in Chat. A key's runs share one session, `chat-mcpkey<id>` | Yes |
  | `ask_model` | When `models` is on, for the ready chat models the key lists, here or added in Settings | No |

  `ask_model` sends one request to this listener's
  `/v1/chat/completions` with the caller's key. A `max_tokens` from 1 to
  4,096 goes with it, 1,024 when the call names none, and any other
  value fails the call. The service reads at most 4 MiB of the answer,
  within 300 seconds for the request and the answer together.
- A call that asks waits for the person's answer in the page: 50 seconds
  when it answers as JSON, 5 minutes as a stream. Then it answers that
  the person hasn't answered. The call stays waiting for 10 minutes from
  when it was asked. An answer belongs to one call: the key, the tool,
  the ID of the folder the call works in and its arguments, hashed. A
  call that names no folder gets the one shared folder, and the answer
  holds for that folder only. Once allowed, that call runs when it comes
  again, after a check that its folder is still shared. Once refused, it is refused again at once for 10 minutes from
  the answer, so an app that keeps sending it asks the person once.
  Letting the key use that tool without asking clears its refusals of
  the tool. A key has at most 10 calls waiting. `always` adds the tool to the key's list in
  `mcp.json`, and its calls of that tool then run without asking.
- A result's `content` holds one text block: the text the chat page's
  route for that tool gives the model, with what came from outside
  quoted (9.1). A failure is a result with `isError: true`. A tool that
  isn't offered gets -32602. 2026-07-28 results carry `resultType`
  `complete`, and `tools/list` and `server/discover` carry `ttlMs` 0 and
  `cacheScope` `private`.
- With `Accept: text/event-stream`, `tools/call` answers as Server-Sent
  Events, the result last. When the request gave `_meta.progressToken`,
  a progress notification comes when the call starts waiting for the
  person, and every 10 seconds while it waits or runs. Without one, a
  comment line comes every 10 seconds.
- `6529-ai-cli mcp` is a server on standard input and output for clients
  that start servers as commands. It sends each line to `/mcp` as one
  POST, with the key in `AI_6529_MCP_KEY` or the file `--key-file`
  names. It adds `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name`
  from the message, or from the answer to `initialize`. Each message that
  comes back goes out on a line of its own. It finds the service through
  `run/api.json` after the identity check of 2.1, or at `--url` without
  it.

#### The client

- The page adds a server with `POST /ai/v1/mcp/servers`: a name, and an
  address with an optional token, or a command with arguments and
  environment variables. An address is `https://`, or `http://` on
  loopback. At most 20 servers are kept. The list is in
  `mcp-servers.json`. Tokens and variables are in
  `keys/mcp-server-<id>.json`, 0600 on Unix, and no answer holds them.
- A server on loopback is reached directly, any other through the tools'
  proxy, which refuses addresses that aren't public and records each
  request. No request follows a redirect. A command runs as the
  service's account in `mcp/<id>/` in the data folder, with its own
  variables, `PATH`, the home and temporary folders' variables and, on
  Windows, the few the system needs. The client keeps the last 1 KiB of
  a command's standard error for its errors.
- The client replaces a server's token and a command's environment
  values of 8 characters or more with `[redacted]` in everything it
  passes on. That covers errors, the server's name and instructions, its
  tools' names, descriptions and schemas, and results. No log, saved file or
  answer of the service holds them.
- The client sends `server/discover` as 2026-07-28 first. Over HTTP, an
  answer that is neither a 2026-07-28 result nor one of its errors makes
  it send `initialize` for 2025-11-25, and over stdio any error does. It
  takes a 2025 version back, keeps the `Mcp-Session-Id` a server gives,
  and sends `notifications/initialized`. Each step has 30 seconds, and a
  call 120.
- A server's list gives at most 200 tools, of at most 2,000 entries read
  from 20 pages. A tool is left out when its name isn't 1 to 128 of `A-Z
  a-z 0-9 _ - .`, or comes twice. The first 20 reasons are kept, cut to
  300 characters each, and a last line counts the rest. So is one whose input schema isn't an object schema
  under 64 KiB. A description is cut to 4,000 characters. Chat names each
  tool `mcp_<server>_<tool>` in OpenAI's characters, at most 64, and
  gives the model the tools that are on, of servers that are on. Each
  call asks the person first unless they let that tool run without
  asking. A tool's hints never decide it.
- `POST /ai/v1/mcp/servers/{id}/call` runs a tool the server's last list
  holds and the person left on, with arguments that are an object of at
  most 1 MiB. The client reads at most 8 MiB of an answer, a whole
  stream included. Text content comes back as it is, other content named
  and left out, the structured result when nothing else came, at most 64
  KiB of text. The model gets it quoted as data under a line that names
  the server (9.1).
- Over stdio the client answers a server's `ping` and refuses its other
  requests. Over HTTP it answers no request from a server.

## 3. On-chain objects

Partly built: the client side of the first cut's three operations (3.3)
and of the model registry's two (3.2). It works on the 6529 chain while
the chain runs on $fake6529, behind `[chain]`, which is off unless the
config turns it on. The chain's side
is the validator's. Everything else in section 3 is not built. It sets
out the records and operations 6529 AI adds to the 6529 chain.

### 3.1 Conventions and reserved numbers

Partly built: `crates/ai-chain` encodes transactions as the chain's
`SignedTx v1`, their bodies in the chain's canonical encoding and their
txId as EIP-712 under the chain's domain, for the five operations of
3.2 and 3.3. The service drafts four of them, all but MODEL_WITHDRAW.
Its tests rebuild the proposals' test vectors byte for byte. It also
encodes the chain's own BALANCE_TRANSFER and PENDING_CLAIM, so a wallet
can claim the credits held for an address that never signed, and send
$fake6529.

Built for $fake6529: a wallet in the service. `keys/chain-wallet.json`
holds one secp256k1 key, the chain's keyType 1, sealed under the
owner's passphrase. PBKDF2-HMAC-SHA256 with 600,000 rounds and a random
16-byte salt gives the sealing key. XChaCha20-Poly1305 under it seals
the secret, with the address as associated data. The service holds
it unlocked in memory until it stops or the owner locks it, and signs
only the drafts it checked, as `POST /ai/v1/chain/draft` checks them.
The design in 6.2 keeps the wallet out of `6529-ai`; this wallet is for
the test currency, and a later release takes the design's signer.
Nothing else here is built.

**Numbers.** The chain's specification already reserves some numbers for
6529 AI, under the names below. They are module 0x10, family group 0x12,
queue items 0x0F38-0x0F3B, pseudo-operations 0x10F0-0x10F2, body section
8, the holder kinds and the PROVIDER number kind. This specification
proposes the rest. [specification-numbers.tsv](specification-numbers.tsv) lists every
number. Its status `reserved` means the chain's specification already
holds the number for 6529 AI, and `proposed` means this specification
proposes it.

| What | Value | Rule it follows |
| --- | --- | --- |
| Module | 0x10, "Inference" | The chain's operation schemas build `opType = (m << 8) \| i`. Modules 0x01-0x0F are all taken, so the module range widens to 0x10 |
| Operations | 0x1001-0x103F (section 3.13 lists them) | Indices 0x01-0x3F, never reassigned |
| Pseudo-operations (grant rights) | 0x10F0 `AI_PAY_SIGN`, 0x10F1 `AI_TICKET_SIGN`, 0x10F2 `AI_IDENTIFY`; each is described under the table | The operation schemas' 0xF0-0xFF; the chain's grant codes for signed off-chain messages |
| Errors | 0x3001-0x30FF | `0x2000 + (m << 8) + k`. The chain's error table and error range widen to 0x30xx |
| State families | Group 0x12: 0x1201-0x1210 | The chain's state lists families up to 0x11FF. The range widens to 0x12FF |
| System queue items | 0x0F38 AI_CHANNEL_SETTLE, 0x0F39 AI_AUDIT_ROUND, 0x0F3A AI_BOND_RELEASE, 0x0F3B AI_DEPOSIT_SETTLE, all reserved by the chain's specification | After the operation schemas' 0x0F31-0x0F37. They run in bounded chunks in the system share, as the chain's rule for bounded system work requires. So does EXPIRY_APPLY's deletion of AI records |
| Body section | 8, INFERENCE | Every operation of module 0x10 goes there. Its cap is the chain's `sectionCap.8` = `SectionCap(maxItems, maxBytes, maxRu)`, named here `AI_SECTION_MAX_ITEMS`, `AI_SECTION_MAX_BYTES`, `AI_SECTION_MAX_RU`. Closed (0) until the rule activation that opens the network on $fake6529 |
| Fees | The chain's fee resources, per section | They meter bytes and RU per section. Rule version 1 has none for section 8. The rule version that opens the network on $fake6529 adds its byte and RU resources, so AI demand raises only AI's prices |
| Holder kinds | 6 BOND, 7 CHANNEL, 8 PAYER_DEPOSIT, 9 TICKET_RESERVE, 10 AUDIT_POOL, 12 AUDITOR_BOND, 13 CHALLENGE_DEPOSIT, 14 APPEAL_DEPOSIT | In the chain, the Balance key is `(uint8 holderKind, bytes32 holder, bytes32 assetId)`, so conservation is stated per kind |
| Number kind | 11 PROVIDER (reserved); 13 MODEL (new) | The chain's append-only numbers, for its compact encoding. MODEL numbers also let anyone list the registry |
| Champions | Module 0x11, family group 0x14, queue items 0x0F20-0x0F24 (block 0x0F20-0x0F2F), number kind 12, holder kinds 16-18 (reserved, unused), principal kind 5 `DAEMON`, key type 16 COMMITTEE, `via` 6 VAULT | Section 13.20 |
| Grants | CAPABILITY_GRANT can list the grant rights 0x10F0-0x10F2, and no operation of module 0x10 | The wallet signs every operation (below). A grant listing a code its rule version doesn't know is refused, so nobody pre-signs powers defined later |

The three pseudo-operations are grant rights:
- 0x10F0 `AI_PAY_SIGN` signs requests for bids. Vouchers and closes are
  checked against the channel's own keys, never a grant.
- 0x10F1 `AI_TICKET_SIGN` lets a granted key be named a deposit's ticket
  key.
- 0x10F2 `AI_IDENTIFY` proves the principal to an AI service: to any
  provider's issuer of free-quota tokens, or at first contact (4.1). Each
  signed message names what it is for, so nobody can present it
  elsewhere:
  - to an issuer, that provider's principal, the chain's UTC day and the
    hash of the blinded batch it asks for;
  - on a free request sent before blind tokens exist, that provider's
    principal, the day and the request's hash;
  - at first contact, the hash of the request it travels with and no
    provider, so a broadcast request stays valid.

  The day is the UTC day of the latest block the service has seen. The
  message's typed data is not specified yet.

**What block 1 carries for 6529 AI.** Block 1 carries the Balance key
layout with the 8 AI holder kinds and `sectionCap.8`, closed. It also
carries the reserved numbers and the unknown-code rule for grants. The
chain's specification has them all. The epoch's mix in BlockContext,
which execution can read and the chain's randomness service falls back
to, is there from block 1 (3.7). Everything else arrives by rule
activation.

**Fit with the chain's operation schemas and state rules:**
- **Funds rule.** Under the ANCHOR_ONLY funds policy, these operations move
  the principal's tokens and are signed by its anchor wallet:
  MODEL_REGISTER, PROVIDER_REGISTER, PROVIDER_BOND_ADD, CHANNEL_OPEN,
  CHANNEL_TOPUP, CHANNEL_REQUEST_POST, DEPOSIT_FUND, AUDITOR_JOIN,
  COMMITMENT_REGISTER, AUDIT_CHALLENGE and AUDIT_APPEAL.
- **Who signs.** A principal's wallet signs every operation of module
  0x10 that the principal sends. The chain's rule is that the wallet
  signs money, identity and authorizations, and a key that is not the
  wallet signs profile and ratings. Its closed list of exceptions has
  none in this module, and none lets such a key move a balance. So no
  grant lists an operation of module 0x10 (section 12, question 13). A
  champion, which has no wallet, acts through CHAMPION_ACT (13.10).
- **Voucher and ticket keys.** A key the wallet names in a channel's
  `voucherKeys` or a payer deposit's `keys` signs that channel's vouchers
  and closes, or that deposit's tickets. Those are signed off-chain
  objects, never transactions (3.5, 3.9). So an agent spends only from
  channels and deposits its principal's wallet opened and funded
  (section 7). That has a cost. A provider's machine can't claim, pause,
  change its document or retire a commitment unattended, and an agent
  can't open or top up a channel: the wallet signs each of these.
- **Object IDs.** A created object's ID is `ObjectId(txId, 0, family)`:
  channels (0x1204), payer deposits (0x120B), posted requests (0x1206). IDs
  that are unique by content are `DerivedId(parent, n, family)`:
  - `modelId = DerivedId(manifestSha256, 0, 0x1201)`;
  - a challenge's `auditId = DerivedId(receiptDigest, 1, 0x1207)`;
  - a commitment check's `auditId = DerivedId(commitmentId, 2, 0x1207)`.
- **No free text on chain.** Model names and license identifiers live in
  the manifest. The chain keeps hashes and enumerations.
- **Scope keys.** Each operation names the records it writes, as
  `(family, id)` pairs. They are listed in 3.13.

**Encodings.**
- Transactions are the chain's `SignedTx v1`, unchanged. Body types are
  EIP-712 structs as in the chain's operation schemas, and `txId` is their
  digest.
- **Off-chain signed objects** are EIP-712 typed data under the chain's
  domain, `EIP712Domain(string name,string version,bytes32 salt)` =
  {"6529 Network", "1", NETWORK_ID}, the chain's domain for signed
  off-chain messages. Their
  primary type names are reserved and never shared with a transaction type:
  `AiReceipt`, `AiHourLeaf`, `AiVoucher`, `AiChannelClose`,
  `AiChannelRequest`, `AiOffer`, `AiProviderDoc`, `AiVerdict`, `AiTicket`,
  `AiReplayReport`. An Ed25519 key signs the 32-byte digest and is checked
  under ZIP-215, as session keys sign `txId` today.
- **Tagged hashes** are `H(name, f...) = keccak256(abi.encode(TAG(name), f...))`
  with `TAG = keccak256(name)`, as in the validator's `commit` crate. Tags: `6529.AI.RequestCommit.v1`,
  `.InputCommit.v1`, `.OutputCommit.v1`, `.Salt.v1`, `.ReceiptLeaf.v1`,
  `.HourLeaf.v1`, `.AuditSeed.v1`, `.AuditDraw.v1`, `.AuditorDraw.v1`, `.CanaryCommit.v1`,
  `.Panel.v1`, `.FaultId.v1`, `.TicketWin.v1`, `.Dispute.v1`,
  `.CommitSeed.v1`.
- **Trees** are the chain's list trees, which bind the leaf count.
- **Amounts** are uint128 base units of the payment asset (18 decimals):
  $fake6529 (asset number 1) on the open network's rehearsal, then $6529.
  **Prices** are base units per 1,000,000 tokens. **Times** are uint64
  milliseconds, the chain's `nativeTime`. An **hour** is
  `h = floor(t / 3,600,000)`.

**The $fake6529 switch.** When $6529 replaces $fake6529, every $fake6529
balance is deleted, every AI holder kind included: bonds, channels, payer
deposits and reserves, challenge and appeal deposits, and the audit pool.
No AI balance converts. The app tells providers before the open network
starts on $fake6529 and again before the switch. What the switch keeps
of the records themselves, such as providers' counters and fault
history, is set aside for review (section 12).

**No cash value before $6529.** While the open network runs on $fake6529:
- **$fake6529 only at token amounts.** A principal holds at most
  `FAKE_PAYER_CAP` (50 $fake6529) in channels and payer deposits
  together, and at most `CH_MAX_DEPOSIT` (10) in one channel. Family 0x120F
  holds the total, checked at CHANNEL_OPEN, CHANNEL_TOPUP and DEPOSIT_FUND.
  Bonds are 1 $fake6529.
- **Fees are the signer's.** Every fee of module 0x10 is paid in the
  chain's currency from the signer's own balance: $fake6529 while the
  open network runs on it, then $6529. The activation that opens the
  network turns no sponsorship on, and no sponsor is named. Whether one
  account can pay another's fees is the chain's rule, and nothing here
  depends on it. A tester with no $fake6529 gets some from a faucet that
  someone chooses to fund, or from another account.
- **No paid gateways.** 6529 AI's gateway mode has no billing until
  payment is in $6529, and 6529 runs none. Every amount on screen carries
  the chain's $fake6529 line: "Test money for fees on the 6529 chain. It
  is worth nothing and never becomes $6529. When $6529 starts, all
  $fake6529 is deleted."

Whoever brings first capacity, gives a free quota, posts batches of
roots or publishes a release with its own lists and seed addresses while
the network runs on $fake6529 does it as any account can. No rule of
this module names a party for any of it.

**A free quota is a provider's own offer.** Any provider can serve
requests free, within a daily quota per identity at numbers it sets. It
chooses whom it serves that way, such as principals with TDH above zero
or NIC at `NIC_ROUTE_FLOOR`. No rule names such a provider, and clients
don't prefer it. A provider that gives a quota checks it with blind
tokens, so it can't link requests to the holder. They are Privacy Pass
tokens (RFC 9576 and RFC 9578), publicly verifiable blind-RSA tokens,
used in three steps:
1. Once a UTC day the client proves the principal to the provider's
   issuer with a session-key signature under a grant listing 0x10F2,
   naming that provider, the day and the batch. The issuer checks TDH or
   NIC in chain state, and gives one batch to a principal a day.
2. The client gets the day's quota of blinded tokens, unblinds them, and
   spends one per request in the `Open` frame (4.3).
3. The provider checks each token's signature and that it is unspent
   today, and learns nothing more about who sent it.

Until the blind tokens exist, free requests carry the session-key
signature itself, and the screen says the provider can then link them
to the identity. The client labels free service as free.

### 3.2 Model registry entries

Partly built, behind `[chain]`. The service lists the chain's entries
by MODEL number at `GET /ai/v1/chain/models`. It names each entry from
the registry index when the index lists the same manifest. It drafts
MODEL_REGISTER for a registry model, for the account's wallet to sign.
The entry it builds follows the chain's proposal for the model list,
which differs from the text below in two ways:
- the entry holds no `version`, `number` or `deposit`;
- `modelId` is `DerivedId(h, 0, 0x1201)` with `h` the keccak256 of the
  body's CE, so it binds every field, not the manifest alone.

The client takes `filesRoot` as the list tree of 3.1 over each file's
SHA-256, in the order of the manifest's `files`, a file listed twice
giving two leaves. Its leaves are `H("6529.AI.FileLeaf.v1", sha256)` and
its root class `6529.AI.ModelFiles.v1`, names the chain doesn't check.
One file's tree is its leaf, and an entry with no files carries zero. It drafts no MODEL_WITHDRAW, no AuditRef and no base
entry. `licenseId` comes from the model list's table: 1 to 5 for
Apache-2.0, MIT, BSD-3-Clause, CC-BY-4.0 and CC-BY-NC-4.0, and 0 for any
other license. Not built: a deposit, and `GET /ai/v1/registry` from the
chain, which still reads the interim index.

Built: an interim
registry on IPFS, at the end of 3.2, whose manifests follow the
manifest's definition below. A provider configures its index's CID and
fetches any model it lists by CID. The service also reads models from a
TOML catalog that pins each file by URL, SHA-256 and size. The model
files that `pins/ipfs.tsv` lists are pinned on an IPFS origin, each with
its CID, with a folder for each model. That origin is one IPFS peer like
any provider's Kubo: a provider fetches each file by CID from the peers
and gateways its config and the network name (below), and no rule names
an origin.

**The registry is on chain, and the weights are on IPFS.** Each model's
files are linked to an entry in the chain's registry. People and agents
see the entry there and can ask for the model to be run. A model of
501 GB can't sit in 16 KiB blocks, so the chain holds each model's entry,
and the entry fixes the exact files by CID and hash. Anyone, a person or a
champion, can list the registry from chain state and ask the market to run
any entry in it. Requests for bids, offers, receipts and a champion's
rules all name models by `modelId`.

**A license's conditions bind the provider.** 6529 runs no models. Each
provider that serves a model, or pins its files with the IPFS offer, is the
licensee. A license's revenue limits, user limits and territory exclusions
apply to that provider, wherever it is. The entry and the manifest carry
the conditions in a form a provider's software can check before it serves
or pins, and in plain words a person can read. The registry records them;
it doesn't enforce them.

**Family 0x1201 ModelEntry**, key `modelId = DerivedId(manifestSha256, 0,
0x1201)`, at most 512 bytes with 4-byte length prefixes, class D
(refundable deposit).

```text
uint32   version            2
bytes32  registrant         who added it: a principal, a person's or a champion's
uint64   number             its MODEL number (number kind 13), for listing 1, 2, 3, ...
uint8    status             1 REGISTERED, 2 WITHDRAWN
uint8    kind               1 MODEL, 2 AGENT_IMAGE (a root filesystem for VM and hosting sessions, 13.7)
uint8    inputs             bitmask of what it reads, below; zero for an agent image
uint16   outputs            bitmask of what it produces, below; zero for an agent image
bytes    filesCid           CIDv1 of the model's directory, which holds every file the manifest lists, at most 64 bytes; empty for an upstream entry
uint8    cidProfile         how the CIDs were made, below
bytes32  filesRoot          list-tree root over the SHA-256 of every file the manifest lists, in manifest order: the content hash
uint64   totalBytes         size of those files together
uint16   licenseId          an entry of the rule version's license table (SPDX identifiers by number); 0 OTHER, with the text's hash in the manifest
uint8    licenseClass       1 PERMISSIVE, 2 CONDITIONAL, 3 NON_COMMERCIAL, 4 CLOSED (an upstream's terms)
uint32   conditions         bitmask of the license's conditions, below
uint16   engines            bitmask of the engines that run it, below
bytes    manifestCid        CIDv1, at most 64 bytes
bytes32  manifestSha256     SHA-256 of the manifest's canonical bytes
bytes32  baseModelId        zero, or a REGISTERED entry this one comes from
uint8    relation           how it comes from baseModelId: 0 none, 1 the same weights quantized, 2 converted to another format, 3 fine-tuned, 4 distilled, 5 an adapter
list<AuditRef> auditRef     0 or 1: the fixed integer version for audits
uint64   registeredAt
Deposit  deposit

AuditRef
  bytes32  intFilesRoot      list-tree root over the integer files' SHA-256, in manifest order
  bytes32  intSpecSha256     the integer arithmetic: quantization, scales, nonlinearity tables, accumulation order
  bytes32  intrefBuild       SHA-256 of the reference engine build that serves and replays it bit-exactly
  uint16   commitScheme      1: FlashProve, public-weights mode
  bytes32  proverConfigRoot  list-tree root over the SHA-256 of the prover's three configuration files: parameter (policy), layout and scale
  uint32   maxContext        input plus output tokens a proof covers
  uint8    decodeModes       bit 0 greedy; other bits reserved until a prover covers sampling
  list<uint16> proofKinds    1-4 ACTIVE proof kinds (3.7)
```

The bitmasks, with every bit not listed reserved and zero:

| Field | Bits |
| --- | --- |
| `inputs` | 0 text, 1 image, 2 audio, 3 video |
| `outputs` | 0 text, 1 embedding, 2 relevance score (reranking), 3 image, 4 speech, 5 music or other audio, 6 video, 7 3D object, 8 robot actions, 9 labels (classification and detection) |
| `engines` | 0 llama.cpp, 1 MLX, 2 vLLM, 3 SGLang, 4 stable-diffusion.cpp, 5 whisper.cpp, 6 intref, 7 upstream, 8 PyTorch in a session with no network |
| `cidProfile` | 1 `unixfs-v1-2025` (CIDv1, raw leaves, SHA-256, 1 MiB chunks, 1,024 links a node). 2 Kubo's defaults with 1 MiB chunks: CIDv1, raw leaves, SHA-256, a balanced DAG of 174 links a node. `pins/ipfs.tsv` uses profile 2 |

The `conditions` bits name what the license asks of a provider. Bit 0
holds for almost every license. The manifest gives the numbers and the
plain-words text for each bit that is set.

| Bit | Condition | Licenses that have it |
| --- | --- | --- |
| 0 | Every copy carries the license and the model's notices | Apache-2.0, MIT, NVIDIA's licenses, Gemma |
| 1 | Use restrictions travel with the model as binding terms on its users | OpenRAIL, Gemma, Tencent |
| 2 | A name or "Built with ..." shown in the product, always or above a limit | Kimi K3, MiniMax M3, MiniMax H3, Qwen Community |
| 3 | A Model-as-a-Service business needs the publisher's license first, at any size | Mistral Large 4, Qwen Community |
| 4 | A Model-as-a-Service business above a revenue limit needs an agreement or a review | Kimi K3, GLM-5.3 |
| 5 | No rights, or no commercial rights, above a revenue limit | Mistral Medium 3.5, LFM 1.0, Chandra OCR 2 |
| 6 | No commercial rights above a funding limit | Chandra OCR 2 |
| 7 | A separate license above a number of monthly active users | Tencent Hunyuan |
| 8 | Territories where the license doesn't apply | Tencent Hunyuan, MiniMax H3 |
| 9 | Commercial use needs a notice to the publisher, or its written authorization above a limit | MiniMax M3, MiniMax H3 |
| 10 | The base grant is non-commercial, and commercial use has terms of its own | MiniMax M3 |
| 11 | No use by anyone who offers a competing product | Chandra OCR 2 |
| 12 | Rights end if the model's safety guardrails are removed without a substitute | NVIDIA Open Model License |
| 13 | A list of prohibited uses | MiniMax M3, MiniMax H3, Tencent Hunyuan, OpenRAIL |
| 14 | The publisher can change the terms later | NVIDIA Open Model License, Gemma |

**The configuration files are pinned.** FlashProve's known limits say
that a scale file within the admitted range can switch off model blocks,
up to all of them. Its docs tell verifiers to hold the three configuration
files as they hold the ID [C]. Commitment checks and panels use the
registry's copies, with the parameter file at the exact-match policy, and
refuse any other.

**The entry names no prover commitment.** FlashProve makes one commitment
per proving GPU, renewed after 688,127 batches, with no proof linking a new
one to the old. Its README tells verifiers to get the commitment ID "from a
party your user trusts", and no theorem ties the shipped committer to the
one Lean models [C]. So commitments are registered per provider and per GPU
and attested against the public integer weights before any proof under them
counts (3.7).

**The manifest** (off-chain) is canonical JSON (RFC 8785), schema
`6529.ai.manifest.v2`, pinned on IPFS at `manifestCid`. It has these
fields:

| Field | Holds |
| --- | --- |
| `name`, `publisher`, `family`, `version`, `releaseDate` | What the model is, as its publisher names it |
| `architecture`, `parameters` | The architecture's name (GGUF's `general.architecture` where there is one), and {`total`, `active`} parameter counts; `active` differs for a mixture of experts |
| `contextLength`, `languages` | The longest context the publisher supports, and the languages it names |
| `inputs`, `outputs`, `engines` | The entry's bitmasks, as lists of names, in bit order (the names are under "The interim registry") |
| `format`, `quantization` | GGUF, safetensors or GGML, and the quantization, such as `Q4_K_M`, `Q8_0`, `MXFP4` or `BF16` |
| `files` | Each file: {`path`, `role`, `bytes`, `sha256`, `cid`, `gitSha1`, `source`}, in the order `filesRoot` uses |
| `files[].role` | One of `weights`, `projector` (a vision or audio encoder), `text-encoder`, `vae`, `tokenizer`, `config`, `chat-template`, `license`, `notice`, `model-card`, `conditions`, and `extra` for a file of none of these, such as a signature or an image the model card shows |
| `files[].source` | Where the file came from: {`host`, `repo`, `revision`, `path`}, with the full commit as `revision`. `gitSha1` is the git blob SHA-1 where the host published no SHA-256 |
| `conversion` | For files this project made: {`tool`, `toolCommit`, `command`, `inputs`}, where `inputs` lists the source files by SHA-256, so anyone can make the same bytes again |
| `license` | {`spdx`, `name`, `class`, `url`, `textSha256`, `textCid`, `conditions`} |
| `license.conditions` | {`bits`, `limits`, `territories`, `display`, `notify`, `useRestrictionsSha256`, `appliesTo`, `summary`}, below |
| `runtime` | {`engines`: [{`engine`, `minVersion`, `args`, `fileRoles`}], `requiresModelCode`, `memory`} |
| `runtime.engines[].args` | Engine flags that belong to the model, from its engine's list below |
| `runtime.engines[].fileRoles` | The engine's role for each file it loads, by path, such as `model` for llama.cpp's first shard or `vae` for stable-diffusion.cpp. A file left out goes to no engine |
| `runtime.memory` | {`weightsBytes`, `estimates`: [{`contextLength`, `bytes`}]}: what loading it takes, measured or estimated, and which |
| `prompt` | {`tokenizer`: {`path`, `sha256`}, `chatTemplateSha256`, `thinkingToggle`, `toolCalls`} |
| `replay` | For the float class: allowed engine builds, the DiFR tolerance, a calibration report's CID and SHA-256 |
| `audit` | Matching `auditRef`: integer files, integer spec, the three prover configuration files with their SHA-256, maximum context, decode modes |
| `imageDefaults` | For image and video models: steps, guidance and size |

The service serves a model only when each flag in its
`runtime.engines[].args` is on its engine's list here, with a value of
the kind given:

| Engine | Flags |
| --- | --- |
| llama.cpp | `--temp`, `--top-p`, `--min-p` and `--repeat-penalty`, each with a number; `--top-k` with a whole number |
| stable-diffusion.cpp | `--steps`, `-W` and `-H` with a whole number; `--cfg-scale` with a number; `--sampling-method` and `--scheduler` with a name |
| vLLM | `--enable-auto-tool-choice` alone; `--tool-call-parser` and `--reasoning-parser` with a name |
| whisper.cpp, MLX | None |

A whole number is digits alone, at most 9. A number is digits, or
digits, a point and digits. A name is ASCII letters, digits, `_`, `-`
and `.`, and starts with a letter or digit. A flag and its value are
two items of the list, never one joined by `=`. So a manifest can't set
an engine's address, port, key, files or load format, or start vLLM
with `--trust-remote-code`.

`license.conditions` gives each set bit its numbers:

| Field | Holds |
| --- | --- |
| `bits` | The entry's `conditions` bitmask, repeated |
| `limits` | A list of {`kind`, `amount`, `unit`, `period`, `scope`, `consequence`}, one for each limit the license sets, as the list below the table gives |
| `territories` | {`excluded`: ISO 3166-1 alpha-2 codes, with `EU` for the European Union, and `appliesTo`: `serve`, `pin` or both}. A public IPFS pin distributes the files, so an exclusion that covers distribution covers pinning too |
| `display` | {`text`, `when`}: the exact words to show, such as "Built with MiniMax M3", and when |
| `notify` | {`to`, `subject`}: where a commercial user sends its notice or asks for authorization, and the subject line the license names |
| `useRestrictionsSha256` | SHA-256 of the use restrictions or prohibited-use list that travels with the model, which is also a file in `files` |
| `appliesTo` | Always "each provider that serves or pins the model" |
| `summary` | The conditions in plain words, a few sentences, for a person deciding whether to serve it |

The values of a limit:

- `kind`: `revenue`, `funding` or `monthlyActiveUsers`.
- `unit`: `USD` or `users`.
- `period`: `month`, `year`, `12 months` or `prior year`.
- `scope`: `any use`, `commercial use` or `model as a service`.
- `consequence`: `no rights`, `license needed`, `agreement needed`,
  `security review`, `authorization needed` or `show name`.

The manifest of Mistral Medium 3.5, for example, sets bits 0 and 5. Its
one limit is {`revenue`, 20,000,000, `USD`, `month`, `any use`,
`no rights`}: a provider whose company or employer had more than $20
million revenue in the previous month has no rights under the license.
MiniMax H3 sets bits 0, 2, 8, 9 and 13, with `territories.excluded`
`["EU", "GB", "KR", "US"]` for both serving and pinning.

- Files are added to IPFS by the profile `cidProfile` names, so anyone can
  make the same CIDs again from the same bytes.
- Each file's SHA-256 matches the host's `lfs.oid` where the host
  publishes one [C]. Any mirror serves when the hash matches: the hash
  decides, never the source.
- The model's directory holds its license, its notice and conditions
  files, and its model card beside the weights, so every copy carries its
  terms.
- A model that needs its publisher's own code to run (`requiresModelCode`)
  runs only in a session with no network (engine bit 8). Partly built,
  for a catalog's image models that take no prompt: engine `pytorch`,
  whose session has an internet policy that allows no host, so its one
  route out, the recording proxy, refuses each connection
  (`docs/install/pytorch-models.md`). A registry model on `pytorch` is
  still refused.

**Who keeps the files.** Providers that make the IPFS offer (1.4) pin
and serve files by CID, paid per GB-day through standing payments by
whoever wants them kept. A champion pays that way for its own
models when nobody else does (13.8). Every download is checked against
SHA-256, so a pinner can't serve wrong bytes. A pinner checks
`territories` before it pins, and a provider before it serves; "A
license's territories" below says how the service does it.

**Upstream entries.** A closed model, served only in the upstream class
(1.4), gets an entry with no files: `filesCid` empty, `filesRoot`
and `totalBytes` zero, `engines` only bit 7 (upstream), `licenseClass` 4
CLOSED, and no `auditRef`. Its manifest names the upstream company, its
model name and API version, and the SHA-256 of its terms as read at
registration. The entry lets offers, channels and receipts name the model.
It says nothing about what the upstream serves in fact. Each client
chooses whether its default list shows it.

| Code | Operation | Body | Signer | Checks (error) | Effects |
| --- | --- | --- | --- | --- | --- |
| 0x1001 | MODEL_REGISTER | `(uint8 kind,uint8 inputs,uint16 outputs,bytes filesCid,uint8 cidProfile,bytes32 filesRoot,uint64 totalBytes,uint16 licenseId,uint8 licenseClass,uint32 conditions,uint16 engines,bytes manifestCid,bytes32 manifestSha256,bytes32 baseModelId,uint8 relation,AuditRef[] auditRef)` | Anchor wallet; a champion through CHAMPION_ACT (13.10) | Listed below the table | REGISTERED; a MODEL number assigned; deposit held |
| 0x1002 | MODEL_WITHDRAW | `(bytes32 modelId)` | The registrant | REGISTERED (0x3002). The signer is the registrant (0x305B) | WITHDRAWN: new channels can't name it, and open ones go on. Deleted 400 days later by EXPIRY_APPLY, deposit refunded |

MODEL_REGISTER checks, with the error each one raises:
- No REGISTERED entry with this ID. Anyone is allowed to register a
  WITHDRAWN one again (0x3001).
- `kind` 1 or 2. For a model, `inputs`, `outputs` and `engines` nonzero;
  for an agent image, all three zero. No reserved bit set anywhere
  (0x3002).
- `licenseClass` 1-4, `licenseId` in the table, `cidProfile` 1 or 2 (0
  for an upstream entry, which has no files), and `relation` 0-5, with `relation` 0 exactly when `baseModelId` is zero
  (0x3002).
- `licenseClass` 4 exactly when `engines` is bit 7 alone, and
  `conditions` zero for class 1 except bit 0 (0x3002).
- Both CIDs CIDv1 of at most 64 bytes, and `filesCid` empty exactly when
  `engines` is bit 7 alone (0x3003).
- `baseModelId` zero or REGISTERED (0x3004).
- Each proof kind ACTIVE, `maxContext >= 256`, and `decodeModes` nonzero
  (0x3005).
- `MODEL_DEPOSIT` and the fee paid (0x3019).

The chain doesn't fetch the manifest. Every reader checks it against
`manifestSha256`, and its files against `filesRoot`, before trusting it.

**Reading the registry.** Every client and gateway lists entries by MODEL
number through the chain's NumberToId records, so nothing scans the state
tree. It filters them by inputs, outputs, engines, license class and
conditions, and the default list. Once the chain carries entries, 2.3's
`GET /ai/v1/registry` and the gateway's read-only copy serve exactly
this; today the route reads the interim index. A provider that serves an
entry names its `modelId` in its offers. Anyone can still ask for a model
no provider serves yet. A request for bids names its `modelId` (3.4). Any
provider whose engines the entry lists can then fetch the files by CID,
check `filesRoot`, load the model and offer it. The registry never
certifies that a model is good. REP, the default list and the record do
that.

**Curation is not an operation.** A list of models is what a client
shows. Each client chooses the list it shows by default, and once
on-chain decisions exist, a decision can publish one for clients to
follow. No party publishes a list by role, and no rule of the chain reads
one. Clients show "Default list" and "All registered". The chain treats
every entry the same.

**The interim registry** (built). Until the chain carries entries, an
index on IPFS stands in for chain state. A model's name in the index
names it in the config, the API and the page. On the network its ID is
its manifest's SHA-256, the index's `manifestSha256`, which stands in for
`modelId` (4.6). The chain derives `modelId` from that same SHA-256, and
the manifest's CID is the raw block of it. So all three name one
manifest, and each follows from the SHA-256 without fetching anything.

- The index is canonical JSON (RFC 8785) of schema
  `6529.ai.registry-index.v1`: {`schema`, `models`}, the models sorted by
  name, each {`name`, `kind`, `filesCid`, `cidProfile`, `manifestCid`,
  `manifestSha256`, `inputs`, `outputs`, `engines`, `licenseClass`,
  `conditions`, `totalBytes`}. Each field holds what the entry's field of
  the same name holds, with names in place of numbers as below. `name` is
  unique, of 1 to 128 letters, digits and `. _ - : @`.
- The index and each manifest are one raw IPFS block of at most 1 MiB
  each. Each one's CID is then the CIDv1 of the raw codec over the
  SHA-256 of its bytes: the CID Kubo gives such a file added with raw
  leaves. A reader checks the index's bytes against the CID it was given.
  It checks each manifest's bytes against `manifestCid` and
  `manifestSha256`, its fields against the index entry, and its form
  against canonical JSON. A manifest lists `territories` exactly when its
  `conditions` set bit 8, each excluded code an ISO 3166-1 alpha-2 code
  in capitals or `EU`, and `appliesTo` `serve`, `pin` or both, each once.
  It checks each file's size and SHA-256 against the manifest.
- `6529-ai-cli registry build` makes the manifests and the index from a
  table of files and a metadata file per model. The table's columns are
  `model`, `file`, `cid`, `sha256` and `bytes`, with a `(directory)` row
  for each model's folder CID, as `pins/ipfs.tsv` has. The tool computes
  each manifest's CID and the index's. A file's CID comes from the
  table: a file of at most 1 MiB must have its raw block's CID, and any
  other a CIDv1 of a raw or dag-pb block hashed with SHA2-256.
  Several entries can name one folder, such as a model's 4-bit and 8-bit
  files: each lists its own files, and the folder holds them all.
  `pins/registry/` holds the metadata for every model whose files
  `pins/ipfs.tsv` lists as all pinned, and what the build makes from
  them. The same IPFS origin pins that index and its manifests, as any
  IPFS peer can.
- The names, in bit order: `inputs` are `text`, `image`, `audio` and
  `video`. `outputs` are `text`, `embedding`, `relevance-score`, `image`,
  `speech`, `audio`, `video`, `3d-object`, `robot-actions` and `labels`.
  `engines` are `llama.cpp`, `mlx`, `vllm`, `sglang`,
  `stable-diffusion.cpp`, `whisper.cpp`, `intref`, `upstream` and
  `pytorch`. `kind` is `model` or `agent-image`, and `licenseClass` is
  `permissive`, `conditional`, `non-commercial` or `closed`.
- Whoever publishes the index decides what it lists. Nothing signs it,
  and a provider trusts the index CID it configures as it trusts its
  catalog.

What the interim registry leaves out, since it needs the chain:
- the entry's `registrant`, `number`, `status`, `registeredAt` and
  `deposit`, and MODEL_REGISTER and MODEL_WITHDRAW;
- `filesRoot`, a list tree of the chain's, and `licenseId`, a number in
  the rule version's license table;
- `baseModelId`, `relation` and `auditRef`;
- the default list.

It holds no upstream entries, since an index entry needs a folder CID.
The service fetches each file by its own CID, and never checks the folder
CID against the manifest.

**How a provider gets a model's files** (built). While the IPFS offer
runs, and the license allows pinning in the config's `territory` (below),
Kubo dials the peers `[registry] peers` names, and the Kubo of each
provider on the network whose document names `ipfs` (4.6). It then asks
every peer it is connected to for each file by its CID, and the
providers the IPFS DHT lists for it, other computers that announce the
file among them. When Kubo finds
no copy of the first file within 30 seconds, or the files don't fit under
the storage limit, they come from the HTTP gateways `[registry] gateways`
names. A file that came from a gateway, or was on disk already, then goes
into Kubo, when the model's files fit under the limit together:
1. Kubo hashes the file with the layout `cidProfile` names, and stores
   nothing.
2. When that CID is the manifest's, Kubo adds the file by reference,
   through its filestore: it keeps pointers into the file in the model's
   folder, so the bytes are on disk once. With `filestore = false` in
   `[offers.ipfs]`, it adds the file as a copy in its own store instead.
3. The service pins the CID within the storage limit.

A file whose CID differs stays out of Kubo, and the log and the fetch's
status say why. Once pinned, Kubo serves the file to every IPFS peer that
connects and asks for it, so the next provider's Kubo finds it here
before it tries a gateway.

**A license's territories** (built). A provider states the countries it
runs in with `territory` in the config: ISO 3166-1 alpha-2 codes, such
as `["DE"]`. The service refuses a config with any other code, and names
the right one for `UK` (`GB`) and `EL` (`GR`). In a manifest's
`territories.excluded`, `EU` covers the 27 member states of the
European Union and the Union's parts with codes of their own: `AX`,
`GF`, `GP`, `MF`, `MQ`, `RE` and `YT`. `US` covers the United States'
territories with codes of their own: `AS`, `GU`, `MP`, `PR`, `UM` and
`VI`. `GB` covers Gibraltar and the Crown Dependencies: `GI`, `GG`, `IM`
and `JE`. They aren't part of the United Kingdom, but a license that
names it is read to cover them. Before it pins a model's files, and
before it offers the model on the network, the service compares the
two:
- Where the license excludes one of the provider's countries from
  pinning, the files never go through Kubo, since Kubo hands any block it
  holds, pinned or not, to an IPFS peer that asks. They come from the
  gateways, or the fetch fails without one. Nothing is added to Kubo, and
  pins an earlier run took for the model are dropped: at the fetch, when
  Kubo starts, and when the page sets the territory. A fetch checks the
  license before each file and each retry through Kubo. If the territory
  changes during a file, that file can finish. The rest come from the
  gateways, or the fetch fails if there is no gateway. A fetch or an add
  checks again after pinning and drops the pins if the license now
  excludes the territory. Once a territory is
  stated, a model loses its pins too when its manifest can't be read, or
  when the index no longer names it. They stay only while the index
  itself can't be read. The log and the fetch's status say why.
- Where it excludes one of them from serving, the provider document
  doesn't offer the model, and the log says why.
- A provider that states no territory pins and offers such a model, and
  the log warns.

The page's Models section shows the refusal or the warning under the
model. The service takes `territory` on the provider's word. It checks
nothing else of a license, and its own API, and in gateway mode its
public address, serve the model whatever the license's territories say.

### 3.3 Provider records and bonds

Partly built: the first cut below, on the 6529 chain while it runs on
$fake6529, behind
`[chain]`. Every `refresh_seconds` the service reads each provider
record by PROVIDER number, with its ServingKey records, from a
validator's chain API. A record joins the providers list when its status
is ACTIVE and it lists a key active at the finalized block's time. Its
entry carries the record's contact, account and active keys, so a
document counts only when one of those keys signed it. The service
drafts this computer's PROVIDER_REGISTER or PROVIDER_UPDATE from its
onion address and the addresses its document gives. It drafts the own
form of SERVING_GRANT that adds its serving key to the record's keys,
with the key's proof. `6529-ai-cli chain draft` gives the typed data for
the account's wallet, and the test wallet's `chain register` signs it on
test machines. For a wallet that signs on another page, such as
6529.io's, `6529-ai-cli chain export provider|grant|model` writes the same
transaction as a JSON file. Hex is lowercase with `0x`:

| Field | Type | Holds |
| --- | --- | --- |
| `format` | string | `6529-ai chain draft 1` |
| `op` | string | `PROVIDER_REGISTER`, `PROVIDER_UPDATE`, `SERVING_GRANT` or `MODEL_REGISTER` |
| `network` | string | The network ID the service drafts for, 32 bytes in hex |
| `account` | string | The address whose wallet signs the transaction, 20 bytes in hex |
| `postBefore` | number | SERVING_GRANT only: the Unix time in ms at which the grant lapses, the same as the body's `postBefore` |
| `draft` | object | The `POST /v1/draft` request the service sends the chain API for the same transaction |

`draft` holds:

| Field | Type | Holds |
| --- | --- | --- |
| `opType` | string | `0x1004`, `0x1005`, `0x1009` or `0x1001` |
| `variantCase` | number | SERVING_GRANT only: its form, 1 or 2 |
| `principal` | string | 32 zero bytes: the wallet signs for its own address account |
| `keyType` | number | 1, a wallet |
| `signer` | string | The same address as `account` |
| `body` | object | The operation's fields by name. Integers of 64 bits or more are decimal strings, smaller ones numbers, bytes hex |

SERVING_GRANT comes in two forms:
- form 1, the signed form, with `account`, `authVersion`, `keys`,
  `keyProofs`, `keyCount`, `postBefore`, `anchorEpoch`, `anchorMix` and
  `signature`. The account's wallet signs the grant, and any account can
  post it, so `account` at the top names the poster. The service writes
  no file of this form today;
- form 2, the own form, with `account`, `authVersion`, `keys`,
  `keyProofs`, `keyCount`, `postBefore` and `postBeforeSeconds`. The
  account posts its own grant, and its wallet's signature on the
  transaction is the authorization. `chain export grant` writes this form.

`keyProofs` carries a proof for each key the grant seats for the first
time, and the chain refuses the grant after `postBefore`.
`docs/chain-export` holds an example of PROVIDER_REGISTER, PROVIDER_UPDATE,
each SERVING_GRANT form and MODEL_REGISTER, made from the chain's
accepted test vectors, and an ai-chain test checks that the code writes
each one as given.

The page sends `draft` to the chain API's `POST /v1/draft`. Before the
wallet signs the typed data that comes back, the page checks that:
- `domain.salt` is `network`;
- `message.body` has the value of `draft.body` in every field, compared
  as values: hex in either case, and a number the same as its decimal
  string;
- `message.header` has `principal` 32 zero bytes, `keyType` 1, and as
  `keyId` the address `account`, after 12 zero bytes;
- `message.header` has `authRef`, `sponsorRef` and `ethRefHash` zero,
  `ethRefNumber`, `nonceLane` and `tipPerRU` 0, and `feeMode` 3, the
  signer paying its own fee;
- `maxFee` is no more than the account agreed to pay, and the window from
  `notBefore` to `expiresAt` is open now and short. The service allows
  0.1 of the currency and a day, by default.

A provider record that names no document, as the service writes today,
has `docCid` "0x" and `docHash` 32 zero bytes, and a page accepts them.

The service makes the same checks of its own drafts, and more: it
compares the chain API's bytes with its own encoding. Without them, a
chain API that drafts for another network, or with other fields, gets
the wallet's signature on a provider record or a model entry; a grant's
proofs fail on another network anyway. The page then submits the signed
transaction. A grant names the record's next grant version, so the chain
refuses it once the record has taken another grant. The limits:
- the service checks no record's proof, so it trusts the chain API for
  every record;
- it filters no provider by TDH, NIC or REP;
- it drafts no signed form, no pause and no grant that retires a key;
- it still checks a document's authorization as the network without the
  chain does.

Not built: the bond and everything else below the first cut.
On the network without the chain no provider record exists. Each
provider document carries the account's authorization in its place, and
nothing checks a status, a bond or a posted SERVING_GRANT (4.6).

**Family 0x1202 Provider**, key the provider's principal ID, at most 480
bytes, class D.

```text
uint32   version
uint8    status            1 ACTIVE, 2 PAUSED, 3 SUSPENDED, 4 EXITING, 5 EXITED
uint8    offers            bit 0 INFERENCE, bit 1 VM, bit 2 HOSTING, bit 3 IPFS, bit 4 EGRESS (1.4)
uint8    classes           inference classes: bit 0 FLOAT, bit 1 PROVED, bit 2 TEE, bit 3 UPSTREAM; 0 without INFERENCE
bytes    docCid            at most 64 bytes: the signed provider document (4.1)
bytes32  docHash
uint16   keyCount
uint64   grantVersion      the authVersion of the last SERVING_GRANT (2.4)
bytes32  assetId           the bond's asset
uint128  exposure          sum of (deposited - paid) over its OPEN channels and the CLOSING ones the payer closed
uint128  bondRequired      max(AI_MIN_BOND, BOND_DAYS x max(gross[0..6]), exposure x BOND_EXPOSURE_BPS / 10,000)
uint8    underbonded       1 while the bond balance < bondRequired
uint64   suspendedUntil
uint64   exitAt
uint128  pendingWithdraw
uint64   withdrawAt
uint128  gross[8]          gross claimed per UTC day, a ring; gross[0] is grossDay
uint32   grossDay
uint32   challenged, proven, failed, missed, faults
uint32   openAudits        audits naming it that are not yet final
uint64   missedAt[3]       times of its last three MISSED outcomes
uint64   lastFailAt, lastFaultAt
uint64   registeredAt
Deposit  deposit
```

**Family 0x1203 ServingKey**, key (provider, uint16 `keyIndex`), at most
60 bytes, class B: `publicKey` (Ed25519, ZIP-215), `status` (1 ACTIVE, 2
RETIRED), `activeFrom` and `retiredAt` (hour starts).

**Offers and prices.** The record names which of the five offers the
provider makes, in one byte, so the record stays within its 480 bytes.
Prices change too often for chain state: the signed provider document the
record points to lists each offer's prices, and each AiOffer carries its
own (3.4). One bond covers every offer.

A serving key signs the provider's receipts, offers, hourly leaves,
provider document, proofs of holding and egress records. Each key is also
written to the chain's ReservedKey records, so it can never be a session
key, a validator key, a bound address or another provider's key.

**The keys come only from the account's authorization.** The holder signs
the ServingGrant of 2.4 in the page, with the wallet, each time the keys
change. Anyone can post
it as SERVING_GRANT, usually the provider's machine, and the poster pays.
The chain rebuilds the typed data with its fixed purpose and its own
NETWORK_ID, `state.network_id`, as `networkId`, and checks that the
signature recovers to the provider's anchor wallet. A grant signed for
another network then recovers to another address and fails with 0x3043,
so a grant signed for a test network fails on the main chain.
ServingGrant is 6529 AI's own EIP-712 type and domain, apart from the
validator's grant, so a signature for one can never be read as the
other. A grant lists every key, so the chain sets the provider's keys to
the list: new keys become active, and keys left out retire. Each key new
to the provider carries its proof of possession over the chain's
NETWORK_ID (2.4), so nobody can reserve another's key, nor bring a proof
made for another network.
`grantVersion` outlives the record: a PROVIDER_REGISTER over an EXITED
record keeps it, so nobody can post an old grant, such as one with an
empty list, against the new record. On a network where the latest grant
hasn't been posted yet, anyone can post an older one first. The holder's
machine then posts the latest, which wins.
A grant that lists 64 keys has room for about 24 new ones in the chain's
4,096-byte limit [E]. To add more, the holder signs two grants.

**The bond** is `Balance[BOND, provider, assetId]`. Whether providers
post one at all, its size, and whether it stands behind the offers
beside inference are set aside for review (section 12, question 5).
What follows is the proposal. It covers the largest of three things:
- a floor that prices a fresh start under a new identity;
- a day of the provider's largest daily gross;
- 10% of what payers have deposited with it and not yet paid out.

The chain knows the last one at every open, so a provider can't keep its
bond small by deferring claims.

| Code | Operation | Body | Signer | Checks (error) | Effects |
| --- | --- | --- | --- | --- | --- |
| 0x1004 | PROVIDER_REGISTER | `(uint8 offers,uint8 classes,bytes docCid,bytes32 docHash,bytes32 assetId,uint128 bond)` | Anchor wallet | Principal ACTIVE (0x3006). No record, or EXITED for 30 days (0x3007). Payment asset (0x3014). `bond >= AI_MIN_BOND` (0x3009). `offers` nonzero within bits 0-4, and `classes` nonzero exactly when `offers` has INFERENCE (0x300A). Funds (0x3019) | ACTIVE, with no keys until a SERVING_GRANT. Bond moved. A PROVIDER number assigned |
| 0x1005 | PROVIDER_UPDATE | `(uint32 expectedVersion,uint8 offers,uint8 classes,bytes docCid,bytes32 docHash,uint8 pause)` | Wallet | Version (0x300B). `offers` and `classes` as above (0x300A). `pause` only moves ACTIVE to PAUSED or back (0x305C) | The new offers, classes and document. PAUSED or ACTIVE as asked |
| 0x1009 | SERVING_GRANT | `(address account,uint64 authVersion,bytes32[] keys,bytes[] keyProofs,bytes signature)`: `keyProofs` holds one 64-byte proof for each key new to the provider, in the order of `keys` | Anyone; the poster pays | A provider not EXITING or EXITED whose anchor wallet is `account` (0x3013, 0x305B). `account`'s signature over the ServingGrant with this chain's `networkId` (0x3043). `authVersion > grantVersion` (0x300B). At most 64 keys, each active or new, unreserved and proven (0x3008) | The keys become `keys`: new ones active from the second hour boundary, those left out stopped at the next one and kept 10 days for audits and faults. An empty list retires all. `grantVersion = authVersion` |
| 0x1006 | PROVIDER_BOND_ADD | `(uint128 amount)` | Anchor wallet | Not EXITING or EXITED (0x3013). Funds (0x3019) | Bond grows. `underbonded` recomputed. A SUSPENDED provider whose suspension has ended and whose bond is back at `bondRequired` becomes ACTIVE |
| 0x1007 | PROVIDER_EXIT | `()` | Wallet | ACTIVE, PAUSED or SUSPENDED (0x305C) | EXITING, with the effects listed below the table |
| 0x1008 | PROVIDER_BOND_WITHDRAW | `(uint128 amount)` | Wallet | ACTIVE or PAUSED (0x305C). None pending (0x3052) | `pendingWithdraw`, `withdrawAt = now + AI_EXIT_DELAY`. AI_BOND_RELEASE then pays at most `bond - bondRequired`, and only with `openAudits` at 0 and no suspension |

PROVIDER_EXIT's effects:
- Every serving key retires at the next hour boundary, so serving stops.
  New channels are refused. Payers are allowed to close, and are refunded.
- Every commitment retires too.
- `exitAt = now + AI_EXIT_DELAY`, or 30 days after the last commitment
  retired if that is later. `AI_EXIT_DELAY` is 15 days, longer than the
  challenge, proof, three verify rounds, appeal window and appeal round
  together: 7 + 1 + 1.5 + 3 + 2 = 14.5 days.
- AI_BOND_RELEASE at `exitAt` pays the bond back only when `openAudits` is
  0. Otherwise it tries again daily.

**The first cut on the chain.** Proposed and not yet adopted, so the
details can change; none of it is built. The first rule version that opens module 0x10 carries
three operations and no bonds, channels, receipts or audits. Providers
show they are available with a transaction, and requesters find them by
reading the chain, so 6529 AI runs no discovery of its own (4.1).

- **Accounts.** Rule version 1 has no identities: every account is an
  address account signed by its wallet. The record is keyed by the
  32-byte account, and SERVING_GRANT finds it as `Provider[account]`. A
  provider is its address account, bound to an identity or not. A later
  rule version can let an identity hold a provider record; it says how,
  and a binding alone moves nothing.
- **PROVIDER_REGISTER, opVersion 1:** `(uint8 offers,uint8 classes,bytes
  docCid,bytes32 docHash,bytes[] contact)`, with no `assetId` or `bond`;
  bonds come with opVersion 2. The wallet signs. It assigns the next
  PROVIDER number (number kind 11, scope zero).
- **`contact`** holds at most 3 binary multiaddrs of at most 64 bytes
  each: the provider's onion address, `/onion3/<address>:4529`, and QUIC
  and TCP addresses only for a provider on `direct` or `both` (4.2). It
  carries no `/p2p/<peer ID>`: an onion address authenticates its
  service, and libp2p's handshake gives the peer ID. Chain data is
  public for good, so the install never puts a home's IP address there
  unless the provider turns direct on.
- **PROVIDER_UPDATE** takes the table's body plus `contact`. `pause` 0
  keeps the status, 1 pauses and 2 resumes. The wallet signs.
- **SERVING_GRANT** is the table's, posted by any funded account. Its
  body carries no `networkId`: the chain puts its own in the typed data
  it rebuilds. A key new to the provider takes the next `keyIndex` in
  grant order, and an index is never reused. A key-owner record keyed by the public key, in
  a family from 0x1211 to 0x127F and never deleted, stands in for
  ReservedKey: one key belongs to one provider for good. The install
  posts each grant as soon as the wallet signs it, since a signed grant
  nobody posted never lapses.
- **The record** holds `version`, `status` (ACTIVE or PAUSED), `offers`,
  `classes`, `docCid`, `docHash`, `contact`, `grantVersion`,
  `registeredAt`, the next key index, and the indexes of its active
  keys, at most 64. ServingKey records stay as above; retired keys stay
  in state.
- **Documents.** `docCid` and `docHash` name a provider document that
  changes rarely. The live document, which expires within 30 minutes
  (4.6), comes from the provider over `/6529/ai/1/docs` at a contact. A
  requester takes it only when one of the record's active keys signed
  it and the document's peer ID is the peer it reached.
- **Left out:** PROVIDER_EXIT, the bond operations, holder kind 6,
  suspension, the counters, channels, and grant rights 0x10F0 to
  0x10F2. A provider can pause, or post an empty grant to stop every
  key, but can't exit.
- **Without a bond,** registering costs only the fee, so the list can be
  spammed. Requesters filter by TDH or a validator seat, which the
  chain's reads give and the first cut doesn't prove. The rule version
  that adds bonds says what happens to records that have none.

**Reading the records.** A computer next to a validator reads the
finalized list by PROVIDER number, or one provider, with proofs. Each
record has a TreeProof against the block's `app_state_root`, and the
block root follows from its header fields. The
PROVIDER numbers are a counted index, so a proven page shows the list is
whole. `validator_seat` and `tdh` in the reads are filtering hints the
first cut doesn't prove. A computer with no validator gets the same
proof bundle, and sends a transaction its wallet already signed,
through `/6529/ai/1/state` on a 6529 AI computer next to a validator.
With a block root it trusts from elsewhere, the relay can neither forge
a record nor hide one. Until the chain's checkpoint certificates exist,
a computer that takes the relay's own root trusts the relay with both.
6529 AI links the validator's proof checker at a pinned release, and
copies none of it.

### 3.4 Channel requests and offers

Not built: this needs the chain and section 4's network. On the network
without the chain, standing inference offers carry fewer fields (4.6), and
no channel request or sealed offer exists.

A requester puts its channel out for bid, gets back offers, picks one and
opens a channel. The bidding uses 6529's peer-to-peer messaging as far as
it can.

**Requests travel peer to peer by default, and posting one on chain is an
option for reach. Offers are always signed off-chain objects. Only the
accepted offer's digest goes on chain, in CHANNEL_OPEN.** The reasons:
- Comparing offers needs no consensus. Only the money does.
- On chain, each offer would be a transaction. The chain's capacity plan
  counts a channel at 13 transactions with 10 offers on chain, against 3.
- Offers off chain arrive in seconds over Tor. On chain they would wait
  for a block and finality, 8-12 minutes.
- Sealed offers keep each quote between the provider and the requester.
- A signed offer binds the provider as well as a transaction would. The
  payer's software pays only the offer's prices. A provider that serves
  less than it promised leaves signed evidence for REP and a dispute panel.

**AiChannelRequest**, signed by the payer's wallet or by a session key
whose grant lists 0x10F0:

```text
AiChannelRequest(bytes32 requestId,bytes32 payer,bytes32[] modelIds,uint8 classes,
  uint64 volumeIn,uint64 volumeOut,uint32 termDays,uint128 maxPriceInPerM,
  uint128 maxPriceOutPerM,uint32 maxTtftMs,uint32 minTokensPerSec,uint16 maxConcurrent,
  uint8 transport,bytes32 termsHash,bytes32 replyKey,uint64 expiresAt)
```

| Field | Rule |
| --- | --- |
| `requestId` | 32 random bytes |
| `payer` | The principal that opens the channel |
| `modelIds` | 1-8 REGISTERED entries, any of which serves the request |
| `classes` | Bitmask of acceptable classes |
| `volumeIn`, `volumeOut` | Expected tokens over the term |
| `termDays` | 1-90 |
| `maxPriceInPerM`, `maxPriceOutPerM` | Ceilings, base units per million tokens |
| `maxTtftMs` | Time to first token at the 95th percentile, as the requester measures it |
| `minTokensPerSec`, `maxConcurrent` | Speed and parallel requests wanted |
| `transport` | 1 Tor only, 2 direct allowed |
| `termsHash` | Zero, or the SHA-256 of a terms document (retention, content policy, jurisdiction), sent with the request |
| `replyKey` | An X25519 key; offers to a broadcast request are sealed to it (HPKE, RFC 9180, base mode, X25519 and ChaCha20-Poly1305) |
| `expiresAt` | At most 24 hours ahead |

No request or receipt says whether the requester consents to audits.
Consent is a setting kept only in the requester's client (5.4), so a
provider can't tell at serving time which requests can be checked.

Requests for bids are for inference. VM, hosting, IPFS and internet access
are sold through standing offers (4.1), which a requester picks from. A
champion's runners and hosts are drawn instead, from the providers that
opted in to each role (13.4, 13.7).

**CHANNEL_REQUEST_POST 0x1015** is optional, for reach: it sends a request
to open a channel through the chain.
- Body: `(bytes32 requestId,bytes32 requestDigest,bytes requestCid,uint64
  expiresAt)`. The anchor wallet signs. The request itself, with the
  payer's signature, is published by CID and on the `rfb` topic.
- Checks: `expiresAt` at most 24 hours ahead (0x3016). CID of at most 64
  bytes (0x3003). Not already posted (0x3036). Fee and
  `REQUEST_POST_DEPOSIT` paid (0x3019).
- Providers check that the fetched request hashes to `requestDigest` and
  names the poster as `payer`, and ignore it otherwise.
- Effects: family **0x1206 ChannelRequest**, key `ObjectId(txId, 0,
  0x1206)`, holds payer, requestId, digest, CID, expiry and deposit.
  EXPIRY_APPLY deletes it at expiry and refunds the deposit.

Providers that follow only the chain see every posted request in state.

**AiOffer**, signed by one of the provider's serving keys:

```text
AiOffer(bytes32 offerId,bytes32 requestId,bytes32 provider,uint16 keyIndex,uint8 offer,
  bytes32 modelId,uint8 class,uint128 priceInPerM,uint128 priceOutPerM,UnitPrice[] unitPrices,
  uint8 isolation,bytes32 limitsHash,uint32 ttftP95Ms,uint32 tokensPerSec,
  uint16 maxConcurrent,uint32 maxContext,uint32 creditTokens,uint32 voucherEveryTokens,
  uint128 minDeposit,uint8 transport,bytes32 endpointsHash,uint8 retention,bytes32 policyHash,
  uint8 auditable,uint64 channelMaxLifetime,uint64 validUntil)
UnitPrice(uint8 unit,uint128 price)
```

| Field | Rule |
| --- | --- |
| `requestId` | The request answered, or zero for a standing offer, which any requester that asks gets |
| `keyIndex` | The serving key, and so the machine, that serves the channel. Every receipt of the channel comes from it (4.3) |
| `offer` | One of the five, one per offer: 1 INFERENCE, 2 VM, 3 HOSTING, 4 IPFS, 5 EGRESS (1.4) |
| `modelId`, `class`, `priceInPerM`, `priceOutPerM` and the token fields | Inference only; zero otherwise |
| `unitPrices` | For the other offers, 1-8 prices, each per unit: 1 vCPU-second, 2 GiB-second, 3 GPU-second, 4 GB read, 5 GB of egress, 6 GB-day held, 7 GB served. For inference, empty or unit 8 alone (below the table) |
| `isolation` | For VM and hosting, the sandbox of 13.7: 1 microVM (Firecracker or Cloud Hypervisor), 2 gVisor, 3 Apple's Virtualization framework, 4 confidential VM, 5 OpenVMM on Windows, 6 gVisor inside WSL2. Zero otherwise |
| `limitsHash` | SHA-256 of the sizes, refused traffic categories, rate limits and egress route the offer holds to, sent with it. Zero for inference |
| `class` | One class per offer, numbered as in the receipt (5.1): 1 FLOAT, 2 PROVED, 3 UPSTREAM. TEE is a label in the provider document |
| `ttftP95Ms`, `tokensPerSec` | The provider's own measured figures, which the requester's client then measures itself |
| `creditTokens` | Output tokens the requester pays for ahead of delivery, default 256 (4.3) |
| `voucherEveryTokens` | How often the client sends a voucher during a stream, default 128 |
| `endpointsHash` | Hash of the onion and direct addresses, sent with the offer |
| `retention` | 0: nothing kept after the reply but the receipt. 1: logs kept as `policyHash` says. Audits never need the provider to keep tokens (3.7) |
| `policyHash` | SHA-256 of the provider's content and data policy document |
| `auditable` | 1 if the provider serves this model in the proved class with an attested commitment |
| `channelMaxLifetime` | How long the offer's terms hold for a channel opened under it, at most 90 days |
| `validUntil` | The last time a channel can be opened under it |

**A named prefix.** An agent re-sends the same first part of each request:
its system prompt, its tools and its standing instructions. An engine that
still holds that prefix from an earlier request skips the work of reading
it again. So a request can name its prefix, and an offer can price it
lower:
- The request's JSON carries `prefix_messages`, a count, and
  `prefix_sha256`: the SHA-256 of the RFC 8785 canonical JSON of the
  request's `tools` and its first `prefix_messages` messages.
- Unit 8 in an inference offer's `unitPrices` is a million input tokens of
  a named prefix. The provider charges the prefix's input tokens at that
  price when a request on the same channel named the same hash in the hour
  before [E]. Otherwise it charges them at `priceInPerM`. Both sides know
  the channel's requests, so both compute the same `charge`, and the
  receipt needs no new field. The `Final` frame's usage reports the
  prefix's tokens, which the client can recount with the model's
  tokenizer.
- A channel is served by one machine (4.3), so the prefix is cached where
  the next request goes. The provider takes the risk that it dropped the
  prefix within the hour; the requester can't tell, and pays the unit 8
  price either way.

### 3.5 Channels and settlements

Partly built, for $fake6529: the client side of the stage 1 draft of 6529
AI's chain pages, which the chain hasn't adopted, and which no rule
version in force runs. That draft keeps one voucher key a channel and
plain wallet addresses, and leaves out the statuses, pay-key lists,
terms, pool and exit set out below:
- CHANNEL_OPEN 0x1010 `(bytes32 provider, uint128 amount, uint64
  expiresAt, uint8 keyType, bytes32 key)`;
- CHANNEL_CLAIM 0x1012, an AiVoucher's fields and the voucher key's
  signature;
- CHANNEL_CLOSE_COOP 0x1013 `(bytes32 channelId, uint128 finalPaid,
  bytes payerSig, bytes providerSig, uint64 validUntil)`. A wallet with
  principal zero signs each of the three;
- the Channel record 0x1204 as `payer, provider, assetId, deposited,
  paid, keyType, key, openedAt, expiresAt, settleAt`, its ID
  `ObjectId(txId, 0, 0x1204)`;
- AiVoucher and AiChannelClose as below, signed for the chain's
  NETWORK_ID.

`ai-chain` encodes all three and decodes the record, checked byte for
byte against the draft's vectors. The service opens a channel under its
pay key, pays requests on it (4.6), claims, and closes with the close the
provider signed. The draft's AI_CHANNEL_SETTLE returns the rest to the
buyer a grace after `expiresAt`, and the client sends nothing for it.
Nothing below this paragraph is built.

**Family 0x1204 Channel**, key `channelId = ObjectId(txId, 0, 0x1204)`, at
most 520 bytes, class D.

```text
uint32   version
uint8    status            1 OPEN, 2 CLOSING, 3 CLOSED
bytes32  payer             principal
bytes32  provider          principal
bytes32  assetId
uint128  deposited         everything paid in
uint128  paid              everything paid out to the provider (pool share included)
list<VoucherKey> voucherKeys   1-4: uint8 keyType (1 secp256k1 address word, 2 Ed25519), bytes32 key, uint64 removeAt (0 while valid)
bytes32  termsHash         the accepted AiOffer's EIP-712 digest; zero for an open without an offer
bytes32  modelId
uint64   openedAt
uint64   expiresAt
uint64   closeAt           0 until CLOSING
uint8    refundKind        1 the payer principal, 2 one of its bound addresses
bytes32  refundTo
bytes32  fromDeposit       zero, or the payer deposit it was funded from; refunds go back there while it is ACTIVE, else to refundTo
uint8    outOfExposure     1 once the provider started its close: from then on no claim, close or settlement changes `exposure` for it
Deposit  deposit
```

The channel's funds are `Balance[CHANNEL, channelId, assetId] = deposited -
paid`. A CLOSED channel is deleted after `CH_RETAIN` (30 days) by
EXPIRY_APPLY.

**Vouchers** (off-chain), signed by one of the channel's voucher keys:
`AiVoucher(bytes32 channelId,bytes32 provider,bytes32 networkId,uint128 cumulative,uint128 increase,uint64 seq,bytes32 lastReceipt,uint64 issuedAt,uint64 issuedAtSeconds)`.
No message carries `provider`, `networkId` or `issuedAtSeconds`: each
verifier fills in the channel's provider, its own NETWORK_ID and the time
in whole seconds.
`cumulative` is the total the payer authorizes the provider to take from the
channel, ever. `lastReceipt` is the digest of the newest receipt the payer
has checked and accepted. **A cooperative close** is
`AiChannelClose(bytes32 channelId,bytes32 provider,bytes32 networkId,uint128 finalPaid,uint64 validUntil,uint64 validUntilSeconds)`, signed by a voucher
key and by a serving key of the provider.

| Code | Operation | Body | Signer | Checks (error) | Effects |
| --- | --- | --- | --- | --- | --- |
| 0x1010 | CHANNEL_OPEN | `(bytes32 provider,bytes32 assetId,uint128 amount,bytes32 fromDeposit,VoucherKey[] voucherKeys,bytes32 termsHash,bytes32 modelId,uint64 expiresAt,uint8 refundKind,bytes32 refundTo)` | Anchor wallet | Listed below the table | OPEN. Funds moved in. The provider's `exposure` grows. AI_CHANNEL_SETTLE queued at `expiresAt + CH_GRACE` |
| 0x1011 | CHANNEL_TOPUP | `(bytes32 channelId,uint128 amount,uint64 newExpiresAt)` | As above | OPEN (0x3021). `expiresAt <= newExpiresAt <= now + CH_MAX_LIFETIME` (0x3016). Bond and caps as for CHANNEL_OPEN (0x3011, 0x3015, 0x3026). Funds (0x3019) | `deposited` and `exposure` grow. The settle item moves |
| 0x1012 | CHANNEL_CLAIM | `(ClaimItem[] items)`, 1-`CLAIM_MAX_ITEMS`. `ClaimItem(bytes32 channelId,uint128 cumulative,uint64 seq,bytes32 lastReceipt,uint64 issuedAt,uint8 keyIndex,bytes signature,uint8 close)` | The provider's wallet | Listed below the table | Listed below the table |
| 0x1013 | CHANNEL_CLOSE_COOP | `(bytes32 channelId,uint128 finalPaid,uint8 voucherKeyIndex,bytes payerSig,uint16 servingKeyIndex,bytes providerSig)` | The payer's wallet or the provider's | OPEN or CLOSING (0x3021). `paid <= finalPaid <= deposited` (0x3023). Both signatures over AiChannelClose, the second by a serving key of the channel's provider not yet deleted (0x3022) | Pay `finalPaid - paid` as a claim does, refund the rest, lower `exposure` by both, CLOSED |
| 0x1014 | CHANNEL_CLOSE_START | `(bytes32 channelId)` | The payer's wallet or the provider's | OPEN (0x3021). The signer is the payer or the provider (0x305B) | CLOSING. `closeAt = now + CH_CLOSE_WINDOW`. The settle item moves to `closeAt`. A close the provider starts is described below the table |
| 0x1016 | PAY_KEYS_UPDATE | `(uint8 objectKind,bytes32 objectId,VoucherKey[] addKeys,uint8[] removeKeys)`: kind 1 a channel, 2 a payer deposit | Its owner's wallet, for any change, a removal included | Owner (0x305B). OPEN or ACTIVE (0x3021, 0x3056). At most 4 keys after (0x3017) | Each removed key's `removeAt = now + CH_CLOSE_WINDOW`: vouchers and tickets it signed stay claimable for 24 hours, then never. This is how a revoked agent is cut off (7.3) |
| 0x0F38 | AI_CHANNEL_SETTLE (queue item) | - | System | Not CLOSED | `deposited - paid` refunded. `exposure` reduced. CLOSED |

CHANNEL_OPEN checks, with the error each one raises:
- The provider is ACTIVE, neither underbonded, SUSPENDED nor EXITING, and
  its bond covers `bondRequired` with this amount added to `exposure`
  (0x3010-0x3013).
- The payment asset (0x3014).
- `CH_MIN_DEPOSIT <= amount <= CH_MAX_DEPOSIT` (0x3015).
- `fromDeposit` is zero, or an ACTIVE payer deposit of the signer's
  principal with enough funds whose provider scope admits `provider`
  (0x3024).
- `now + 1 h <= expiresAt <= now + CH_MAX_LIFETIME` (0x3016).
- 1-4 distinct voucher keys (0x3017).
- `modelId` zero or REGISTERED (0x3004).
- `refundTo` the payer or one of its bound addresses (0x3018).
- The $fake6529 cap (0x3026) and funds (0x3019).

CHANNEL_CLAIM checks each item:
- The channel names the signer as provider (0x3020).
- OPEN, or CLOSING before `closeAt` (0x3021).
- The signature is by `voucherKeys[keyIndex]` over the AiVoucher (0x3022),
  and that key's `removeAt` is 0 or still ahead (0x3025).
- `cumulative <= deposited` (0x3023).

One bad item fails the transaction, so the provider's software checks
first. For each item with `cumulative > paid`, with `d = cumulative -
paid`:
- `floor(d x AUDIT_POOL_BPS / 10,000)` goes to the pool and the rest to
  the provider;
- `paid = cumulative`, `gross[today] += d` and `exposure -= d`;
- `bondRequired` is recomputed.

The pool's share and `bondRequired` are proposals, set aside for review
(section 12, questions 5 and 6).

With `close = 1` the rest is refunded, the channel is CLOSED, and
`exposure` falls by the refund.

When the provider starts a close with CHANNEL_CLOSE_START, the channel
leaves `exposure` at once and `outOfExposure` is set. So a provider frees
headroom held by an idle channel. A provider that closes channels against
its offer's terms leaves evidence for REP.

**Settlement is the claim.** Each claim item emits an event
`AiSettled(channelId, delta, poolShare, cumulative)` into the block's
events, so wallets and explorers show it without a separate record.

### 3.6 Receipt roots

Not built: this needs the chain.

One operation, ANCHOR_POST, takes either a batch of many providers' signed
hourly roots, posted by anyone, or one serving key's own root. The chain's
capacity plan has one root of roots an hour, posted by anyone. 6529 AI
differs from it in two ways:
- Batches are the default from the first day. 100 providers posting their
  own roots would cost 2,400 transactions a day, against 24 for one batch
  an hour [D].
- Own roots are per serving key, where the chain's plan has them per
  provider. A provider runs up to 64 machines that share no counter.

**AiHourLeaf** (off-chain), signed by the serving key:
`AiHourLeaf(bytes32 provider,bytes32 networkId,uint16 keyIndex,uint32 hour,uint32 count,bytes32 receiptsRoot,uint128 gross)`.
- `receiptsRoot` is the list tree over the key's receipts of that hour, by
  their `index` field, `0..count-1` (5.1), under the root class
  `6529.AI.HourReceipts.v1`. Each tree leaf is
  `H("6529.AI.ReceiptLeaf.v2", receiptDigest)`, so a receipt signed twice
  is one leaf.
- The leaf's own hash, in a batch, is `H("6529.AI.HourLeaf.v2", leafDigest)`.
- A serving key that served nothing in an hour signs no leaf.
- Off chain a leaf with its signature is about 160 bytes; an own post is
  about 320 bytes and a batch post about 360 bytes on chain [D].

**Family 0x1205 Anchor**, key (uint16 `namespace`, uint32 `window`, bytes32
`poster`, uint16 `keyIndex`), at most 150 bytes, class F. EXPIRY_APPLY
deletes it after `ANCHOR_RETAIN` (30 days), in the chain's bounded chunks
of system work. The chain's history keeps it.

```text
uint8    mode              1 OWN, 2 BATCH
bytes32  root
uint32   leafCount         1 for OWN
uint64   itemCount         receipts under the root (namespace 1)
uint128  value             gross under the root (namespace 1), else 0
bytes    listCid           at most 64 bytes: a batch's signed leaves, or a requester's items, in order
uint64   postedAt
```

| Namespace | Window | Posts |
| --- | --- | --- |
| 1 PROVIDER_HOURS | The hour | BATCH by any principal (`keyIndex` 0xFFFF): a list tree of AiHourLeaf hashes sorted by (provider, keyIndex). OWN by a provider for one serving key: that key's `receiptsRoot` |
| 2 REQUESTER_ANCHORS | The hour | By any principal (`keyIndex` 0xFFFF): a list tree of 32-byte commitments it wants anchored, such as a receipt digest for art provenance, an agent's trail, an auditor's canary commitment (5.5) |
| 3 CHAMPION_ROOTS | The minute | BATCH by any principal (`keyIndex` 0xFFFF): a list tree of champions' signed wake leaves, proposed acts and audit reports, by hash, in the order given below the table. Posted only for minutes with something in them. Kept 7 days |

A namespace 3 tree holds three groups of hashes, in this order (13.4):
1. `SignedLeaf` hashes, sorted by (champion, wakeSeq, leaf hash);
2. the hashes of acts that runners propose, sorted by (champion, wakeSeq,
   the act's index in the wake);
3. `AiAuditReport` hashes, sorted by (champion, the act's hash, the
   auditor's principal).

**ANCHOR_POST 0x1020**, body
`AnchorPostBody(uint16 namespace,uint32 window,uint8 mode,uint16 keyIndex,bytes32 root,uint32 leafCount,uint64 itemCount,uint128 value,bytes listCid)`.

| # | Check | Error |
| --- | --- | --- |
| 1 | `namespace` 1, 2 or 3; `mode` 1 or 2; OWN only in namespace 1 | 0x3030 |
| 2 | The window is over: block time `>= (window + 1) x L`, where `L` is 3,600,000 (an hour), or 60,000 (a minute) in namespace 3 | 0x3031 |
| 3 | On time: BATCH and namespace 2 before `(window + 1) x L + ANCHOR_WINDOW` (20 minutes; 2 slots in namespace 3); OWN before `+ OWN_ANCHOR_WINDOW` (24 hours) | 0x3032 |
| 4 | OWN: the signer is a provider whose key `keyIndex` was ACTIVE in that hour; `leafCount = 1` | 0x3034 |
| 5 | No anchor yet under this key (namespace, window, poster, keyIndex): one post per poster, and per serving key for OWN | 0x3035 |
| 6 | `leafCount >= 1`; CID of at most 64 bytes | 0x3003 |

Nothing caps the number of posters, so nobody can fill an hour and crowd
others out. Each post pays section 8's fees, which rise with demand.

**How an hour closes:**
1. By the end of hour `h` plus `LEAF_DEADLINE` (5 minutes), each serving key
   that served gossips its signed leaf on `/leaves` (4.1).
2. Any aggregator collects them, sorts them, builds the list tree,
   publishes the list (each leaf with its signature) to IPFS and gossip, and
   posts one BATCH. Any principal can run an aggregator, and none is
   named or preferred.
3. A provider whose leaf is in no batch posts an OWN anchor for that key,
   any time in the next 24 hours.
4. **Rooted** means: the key's signed leaf is in some namespace-1 batch for
   `h`, or the key has an own anchor for `h`. A key with two different
   signed roots for one hour, in any two places, has equivocated (3.8).

### 3.7 Audits

Not built: this needs the chain, and the proved class needs a fast enough
integer engine.

**The design is replay first, and prove only on a mismatch.** The integer
reference is deterministic, so an auditor who holds a prompt can re-run it
at about the cost of the request and compare. A
proof, which costs 70-95 times serving [C], is demanded only when a replay
disagrees or a requester asks. A provider that can't produce a valid proof
by the deadline has committed an objective fault.

**What FlashProve gives, exactly** [C, its repository's guide]:
- A proof shows that the integer model committed under a commitment ID
  produced the reply, at the exact-match policy: greedy decoding, up to
  1,024 tokens of context, Llama 4 Maverick's architecture. Sampled replies
  get no proof. So the proved class today means Llama 4 Maverick, which has
  a conditional license with EU limits. Whether it joins the default list
  for proofs only is decided when the proved class opens.
- The checker needs the prompt and the reply: "anyone who holds the
  commitment, the prompt, and the reply can check it". A panel that checks
  a proof sees both.
- **Any prefix of the model's output counts as correct**, so a reply cut
  short passes. The panel checks the length itself (5.7).
- The integer model's top token differs from the 16-bit model's at 6.81% of
  positions. The proved class serves that integer version, and the app says
  so.
- **Cost of one proof.** The guide's rates are prefill rates over the prompt
  and reply. At one request a proof, which the spec requires: 17.41 tokens a
  second, 58.8 s for 1,024 tokens, plus 68-79 s of start-up: about 130
  H100-seconds, about $0.08 at $2.16 an hour [D]. A proof is about 19 MB;
  checking takes about 21 s on one thread (17 s on 24).
- **Machine.** Proving needs one H100 with about 300 GB of host memory.
  Committing needs 330 GB available and about 39 minutes. Homes can't prove:
  the proved class needs data-center hardware, whoever runs it.
- **Serving the integer model exactly** works today only through FlashProve's
  vLLM plug-in, at 0.58-1.46 s a token on short replies [C]. That is far
  too slow to sell; the proved class waits for at least 20 tokens a
  second per stream [E].
- **Binding.** One commitment serves one GPU and lasts 688,127 batches.
  Lean proves binding for a Lean model of the committer; no theorem ties
  the shipped `cp_commit` to it.
- **What closes the gap for open weights:** FlashProve's public-weights
  mode. `cp_commit -public-weights <file>` derives the masking seed from a
  32-byte file, and "whoever has the file can compute every mask"; it adds
  no other randomness. With the integer weights public and the file fixed as
  `H("6529.AI.CommitSeed.v1", provider, commitIndex)`, anyone can rerun
  `cp_commit` with the registry's configuration files and get the same
  commitment ID. 6529 AI accepts a commitment only after a drawn panel has
  done so, and anyone is allowed to challenge it later. FlashProve's docs say no
  lasting service has run under that option and that, under it, requests
  sharing a batch are not hidden from each other; proofs here are one
  request each. Four questions go to FlashProve's authors (12, question 7).

**Family 0x1209 Auditor**, key principal ID:

```text
uint8    status            1 ACTIVE, 2 EXITING
bytes32  verifyKey         Ed25519
uint32   panels, signed, overturned
uint64   missedAt[5]       times of its last five missed panels
uint64   removedUntil      off the lists until then
uint64   exitAt
Deposit  deposit
```

- **Who audits:** a principal with REP in the "AI auditor" category at or
  above `AUDITOR_REP_FLOOR`, and an auditor bond of at least
  `AUDITOR_MIN_BOND` (holder kind 12). A decision sets the floor. The chain
  reads REP from its RatingTotal records (0x0704) at joining and at every
  draw. TDH-capped raters decide whom the community trusts to check others,
  so the right to audit has a cost, as every right on the chain does.
  Whether a REP floor gates a seat on a panel whose verdict slashes a
  bond, and the auditor bond itself, are set aside for review (section
  12, question 9). This is the proposal.
- **Per-model lists:** family 0x120E AuditorModel, key (modelId, uint32
  index), holds an auditor's principal. An auditor lists up to 32 models it
  can replay and verify. A model takes PROOF challenges only while its list
  has at least `AUDIT_MIN_LIST` (28) eligible auditors, enough for a panel
  of 7 and an appeal of 21 that don't overlap.
- **Pay:** the audit pool pays `VERIFIER_FEE` per panel signature and passes
  each `COMMIT_FEE` to the checkers. Replays and canaries are paid from the
  pool in daily lump grants per auditor, set by decision. Before on-chain
  decisions exist no payer is named (12, question 8). If the pool can't
  pay a fee in full, it pays what it holds pro rata and the rest lapses.
  The pool and who pays for replays and canaries are set aside for
  review (section 12, questions 6 and 8). This is the proposal.
- **Removal:** an auditor that missed 5 panels in 30 days (its
  `missedAt[0]` within 30 days), or was overturned on appeal, is off the
  lists for 90 days (`removedUntil`).

**Where audits come from:**

| Source | Who holds the prompt | What happens | Chain |
| --- | --- | --- | --- |
| **Draws**, picked by chain randomness after delivery | The requester, whose client has audit consent on for that channel. Consent is a client setting that no request or receipt carries | The draw, described below the table | Nothing, unless a proved-class replay disagrees: then a challenge |
| **Canaries**, for traffic whose requesters gave no consent | The auditor: its own prompts, sent like anyone's (5.5) | The auditor replays each one, and reveals failed ones after 7 days so anyone can re-check | Only a challenge, on a proved-class mismatch |
| **A requester's own challenge** | The requester | Any holder of a proved-class receipt is allowed to demand a proof | A challenge |

**Where draws get their randomness.** Every draw here reads the chain's
randomness service: the draw of consented receipts and of their
auditors, panel seats, and dispute panels (3.8). That service stores
rounds of drand, a public threshold beacon run by independent operators,
and falls back to the epoch's mix when a round doesn't reach the chain
in time. Only the chain's lottery for block proposers stays on the mix.
The service has no specification yet. Until it has one, the
formulas below read the epoch's mix, `mix(e)`, where the service's value
goes, with the bias stated under "The draw's bias".
- **What the service fixes:** a proposer can't choose among values, so
  the bias of the mix goes, except for a round that falls back to it.
- **Its limits:** a draw waits for its round to reach the chain and be
  final. A threshold of drand's operators acting together can learn a
  round's value early. A provider working with them then knows ahead
  which of its receipts no draw picks, and can cheat on those. Canaries
  and challenges don't use the draw.

**The draw.** After hour `h`'s seed is final, each consented receipt with
`uint256(H("6529.AI.AuditDraw.v1", seed_h, receiptDigest)) < AUDIT_CONSENT_RATE x 2^256`
is drawn. Its auditor is the model list's entry
at `H("6529.AI.AuditorDraw.v1", seed_h, receiptDigest) mod length`,
skipping ineligible entries. The client sends the tokens and salts, sealed
to the auditor's key, within `REPLAY_WINDOW`. The auditor replays and
publishes a signed AiReplayReport.

- **Float-class replays** use the receipt's engine build and seed with the
  DiFR token check [C] and the manifest's tolerance. A mismatch is published
  as an AiReplayReport: evidence for raters and routing, never a challenge
  or a slash (5.6).
- **Upstream-class receipts can't be replayed.** An auditor's canary can
  only send the same prompt to the named upstream itself and compare
  behavior: style, refusals, quality and speed over many requests. A
  difference is a replay report, never a challenge or a slash, so trust in
  the class rests on the provider's REP and bond.
- **Providers keep nothing for audits.** Whoever challenges supplies the
  prompt and reply.
- **Nobody can tell at serving time** whether a request is a canary, a
  consented one, or neither.
- **The draw's bias.** The last `k` proposers of the seed epoch can choose
  among `2^k` mixes. A provider that holds validator weight `w` gets a
  one-proposer choice in about a share `w` of hours. That cuts its own
  draw rate by at most about a factor `(1 - w)` [D], and the 19.99% cap
  bounds `w`. Canaries and challenges can't be steered. The randomness
  service removes the bias, but for a round that falls back to the mix.

**Seed times for hour `h`.** The offsets are fixed, so every computer
computes the same values:
- `W(h) = (h + 1) x 3,600,000 + ANCHOR_WINDOW`;
- the seed epoch is `e*(h) = epochAt(W(h)) + 2`;
- `seed_h = H("6529.AI.AuditSeed.v1", NETWORK_ID, h, mix(e*(h)))`.

`seed_h` is used once `e*(h)` is finalized, by about 44 minutes after the
hour at launch timing. `SEED_READY(h)` is set at one hour after the hour
[D: 20 minutes, the rest of that 4-minute epoch, two more, 8-12 minutes of
finality]. The chain keeps the mixes for `MIX_RETAIN`.

**Family 0x1208 ProofKind**, key uint16 `kindId`, is written only by rule
activation. Its fields:
- `name`;
- `where`: 1 PANEL, 2 CHAIN;
- `io`: 1 PUBLIC_IO, where the tokens are public inputs and the panel sees
  them, or 2 PRIVATE_IO, where only the commitments are public;
- `verifierHash`: the verifier build, or the verifying key;
- `maxProofBytes`;
- `stepLimit`: the verifier's step budget, past which a check counts as
  FAILED;
- `status`.

FlashProve's `cp_verify` counts no steps, so proof kind 1 needs a
step-counting build of it. Anyone can make one, and the rule activation
that writes the ProofKind record pins it by `verifierHash`.

| kindId | Name | where, io | Opens with | Status |
| --- | --- | --- | --- | --- |
| 1 | `flashprove-public-v1` | PANEL, PUBLIC_IO | The proved class | FlashProve as it ships, in public-weights mode, one request per proof |
| 2 | `zk-int-private-v1` | PANEL, PRIVATE_IO | Private audits | No prover takes the tokens as private inputs yet [E] |
| 3 | `zk-int-wrap-v1` | CHAIN, PRIVATE_IO | Later | Kind 2 wrapped into Groth16 or PLONK on BN254, for the chain's proof verification in execution. A 19 MB proof is never checked on chain |

**The statement a proof establishes.** The public inputs are, in this
order and in canonical encoding: `NETWORK_ID, auditId, receiptDigest,
modelId, commitmentId, intSpecSha256, proverConfigRoot, inputCommit,
outputCommit, nIn, nOut`. The claim has two parts:
- The input and output tokens open `inputCommit` and `outputCommit` with
  their salts (5.2).
- The integer model under `commitmentId`, with the pinned configuration
  files, returns exactly those `nOut` output tokens on those input tokens,
  greedily, with ties going to the lowest token ID.

With kind 1 the panel checks the openings and the length itself, from the
tokens and salts the challenger supplies, and runs FlashProve's verifier
on the tokens.

**Family 0x120D ProverCommitment**, key (provider, uint16 `commitIndex`):
`modelId`, `commitmentId` (bytes32), `publicDirCid` (the public key files,
about 6.2 MB [C]), `status` (1 PENDING, 2 ATTESTED, 3 REJECTED, 4 RETIRED),
`attestedAt`. A provider has at most `MAX_PENDING_COMMITS` (2) PENDING at a
time. The public-weights file is never stored: it is always
`H("6529.AI.CommitSeed.v1", provider, commitIndex)`.

**Family 0x1207 Audit**, key `auditId` (3.1), at most 370 bytes, class W
(prepaid work), deleted 30 days after it is final.

```text
uint8    subject          1 PROOF, 2 INCLUSION, 3 COMMITMENT
uint8    status           1 OPEN, 2 RESPONDED, 3 PROVEN, 4 FAILED, 5 MISSED, 6 NO_DATA, 7 APPEALED, 8 VOID, 9 NO_PROOF
bytes32  provider
bytes32  subjectDigest    the receipt's digest, or the commitmentId
bytes32  sigHash          keccak256 of the receipt's signature (PROOF, INCLUSION)
uint16   keyIndex
uint32   hour
bytes32  modelId
uint16   proofKind        0 for an inclusion answer
uint16   commitIndex      the commitment the proof cites
bytes32  proofHash
bytes    proofCid
uint8    round            panel rounds 1-3; 4 is the 21-member round
uint8    pendingVerdict   the round 1-3 verdict awaiting its appeal window
uint64   roundStart, dataDeadline, deadline
uint64   finalAt          when money moves
bytes32  challenger
uint128  challengeDeposit
Deposit  deposit
```

**Panels.** Round `r` draws its members from the model's eligible
auditors, at index
`uint256(H("6529.AI.Panel.v1", mix(epochAt(roundStart) + 2), auditId, r, i)) mod length`,
for `i` from 0. The draw skips repeats,
the provider's and the challenger's principals and members of earlier
rounds. It stops after `64 x size` tries.

Seats follow TDH. A drawn candidate is accepted only if
`uint64(H(..., "accept")) < 2^64 x min(1, its identity TDH / AUDITOR_TDH_REF)`,
so no weight table is needed [E]. If the seats are not
filled after `64 x size` tries, the rest are drawn without the TDH step.

| Round | Members | Quorum |
| --- | --- | --- |
| Rounds 1-3 | `PANEL_SIZE` (7) | `PANEL_QUORUM` (5) |
| Round 4 | `APPEAL_PANEL` (21) | `APPEAL_QUORUM` (15) |
| A commitment check | `COMMIT_PANEL` (7) | 5 |

**What a member signs** (`AiVerdict(bytes32 auditId,uint8 round,uint8 verdict,bytes32 proofHash,bytes32 checksHash)`):

| Verdict | When | Side |
| --- | --- | --- |
| 1 PROVEN | Everything in 5.7 step 5 passes on the proof with `proofHash` and the tokens matching the receipt's commitments | Provider not at fault |
| 3 NO_DATA | The challenger's tokens and salts did not reach the member by `dataDeadline` | Provider not at fault |
| 2 FAILED | A check in 5.7 step 5 fails on the proof with `proofHash`, or the verifier runs past its step limit on it | Provider at fault |
| 6 NO_PROOF | The proof with `proofHash` was not available from the provider or IPFS by `dataDeadline` | Provider at fault |
| 4 COMMITMENT_OK / 5 COMMITMENT_BAD | The recomputed commitment ID matches, or doesn't | - |

FlashProve's docs say to treat a hang as not accepted. The step limit is a
step count fixed in the proof kind's verifier build, never wall time, so
every machine reaches the same answer.

**Quorum is counted by side.** A round decides when `PANEL_QUORUM` (or
`APPEAL_QUORUM`) members signed verdicts on the same side. The outcome is
the milder code on that side if both appear (NO_DATA over PROVEN, NO_PROOF
over FAILED), else the one signed. So a challenger who sends tokens to some
members only can't split a panel into a void audit. FAILED and PROVEN are
**substantive** verdicts: they rule on a proof the members held. NO_DATA
and NO_PROOF are **availability** verdicts: they record that something
didn't arrive.

**The operations:**

| Code | Operation | Body | Signer | Checks (error) | Effects |
| --- | --- | --- | --- | --- | --- |
| 0x1030 | AUDIT_CHALLENGE | `(uint8 subject,bytes receipt,bytes receiptSig,bytes32 commitRef)`: subject 1 PROOF, 2 INCLUSION, 3 COMMITMENT | Any principal: a requester, or an auditor after a replay. For subject 3, anyone | Listed below the table | OPEN. The provider's `openAudits` +1. PROOF: deadline `now + PROOF_WINDOW`. INCLUSION: deadline `now + INCLUSION_WINDOW`. COMMITMENT: round 4 drawn at once (21 members recompute), deadline 48 hours |
| 0x1031 | AUDIT_RESPONSE | `(ResponseItem[] items)`, 1-20. `ResponseItem(bytes32 auditId,uint16 proofKind,uint16 commitIndex,bytes32 proofHash,bytes proofCid,bytes inclusion)` | The provider | Listed below the table | PROOF: RESPONDED, and round 1 starts with `dataDeadline = now + DATA_WINDOW` (4 h) and `deadline = now + VERIFY_WINDOW` (12 h). INCLUSION: PROVEN. The deposit goes to the provider at once, and `openAudits` -1 |
| 0x1032 | AUDIT_VERDICT | `(VerdictItem[] items)`, 1-8. `VerdictItem(bytes32 auditId,uint8 round,uint8[] verdicts,uint32 memberBits,bytes[] signatures)` | Anyone | The audit is in this round (RESPONDED, APPEALED, or a commitment check) and before its deadline (0x3045). A quorum of this round's members on one side, each signature over its own verdict (0x3046) | Rounds 1-3: `pendingVerdict` set, `finalAt = now + APPEAL_WINDOW`. Members that did not sign while a quorum did get a `missedAt` entry. Round 4: final at once. `VERIFIER_FEE` to each signer |
| 0x1033 | AUDIT_APPEAL | `(bytes32 auditId)` | Anyone | A pending round 1-3 verdict before `finalAt` (0x304A). `APPEAL_DEPOSIT` paid (0x3019) | APPEALED. Round 4 drawn, `dataDeadline` 8 h, deadline 48 h. The challenger re-sends the tokens to the 21 |
| 0x1034 | FAULT_SUBMIT | `(uint8 kind,bytes objectA,bytes sigA,bytes objectB,bytes sigB)` | Anyone | Listed below the table | A Fault record (family 0x120A, key `H("6529.AI.FaultId.v1", kind, lower digest, higher digest)`, kept 400 days). Slash and suspension (3.8). Reporter share to the signer |
| 0x1035 | AUDITOR_JOIN | `(bytes32 verifyKey,uint128 bond,bytes32[] models)` | Anchor wallet | REP floor (0x304E). `bond >= AUDITOR_MIN_BOND` (0x3009). Key unreserved (0x3008). 1-32 REGISTERED models (0x3004). Funds (0x3019) | ACTIVE, on the model lists |
| 0x1036 | AUDITOR_UPDATE | `(bytes32[] models,uint8 exit)` | Wallet | ACTIVE (0x305C) | New lists. With `exit`: EXITING, off the lists at once, bond released `AI_EXIT_DELAY` later, after any slash |
| 0x1037 | COMMITMENT_REGISTER | `(bytes32 modelId,uint16 commitIndex,bytes32 commitmentId,bytes publicDirCid)` | Anchor wallet | Listed below the table | PENDING, and a COMMITMENT check starts, as described below the table |
| 0x1038 | COMMITMENT_RETIRE | `(uint16 commitIndex)` | Wallet | ATTESTED (0x304D) | RETIRED, and still challengeable for 30 days. PROVIDER_EXIT retires every commitment, and the bond waits until 30 days after the last retirement (3.3) |
| 0x0F39 | AI_AUDIT_ROUND (queue item) | - | System | At a deadline or `finalAt` | See below |

AUDIT_CHALLENGE checks, with the error each one raises:
- Subjects 1 and 2: the receipt is signed by a key of its provider active
  in its hour (0x3043), within `CHALLENGE_WINDOW` (7 days) of the hour's
  end (0x3048).
- Subject 1: class PROVED, greedy, `nIn + nOut` within `maxContext`, an
  ACTIVE proof kind (0x3049), and the model's list at `AUDIT_MIN_LIST`
  (0x3050).
- Subject 3: the commitment ATTESTED, or RETIRED less than 30 days ago
  (0x304D).
- No audit with this ID (0x3044).
- `CHALLENGE_DEPOSIT` paid (0x3019).

AUDIT_RESPONSE checks:
- The audit is OPEN and before its deadline (0x3041).
- PROOF: the kind is ACTIVE (0x3005), and the commitment is ATTESTED and
  for the receipt's model (0x304D).
- INCLUSION: `inclusion` holds the receipt's path to its leaf, the signed
  leaf, and the leaf's path to a namespace-1 batch of that hour or to an
  own anchor of that key and hour. The leaf hash uses the challenge's
  `sigHash`. All of them verify (0x3043).

FAULT_SUBMIT takes one of two kinds of evidence:
- Kind 1: two AiReceipts signed by the same serving key with the same
  (hour, index) and different digests.
- Kind 2: two AiHourLeafs of the same serving key and hour with different
  digests. Or a signed leaf against that key's own anchor for the hour,
  with a different root or count, where `objectB` names the anchor.

Both objects are validly signed (0x304B), and the fault is not already
recorded (0x304C).

COMMITMENT_REGISTER checks:
- The model has an `auditRef` (0x3004).
- The index is unused (0x304F).
- Fewer than `MAX_PENDING_COMMITS` commitments are PENDING (0x3051).
- The model's list is at `AUDIT_MIN_LIST` (0x3050).
- `COMMIT_FEE` and `COMMIT_DEPOSIT` are paid, and held in holder kind 13
  under the check's `auditId` (0x3019).

The deposit returns at ATTESTED and goes to the audit pool at REJECTED, so
re-rolling the draw costs real money. The COMMITMENT check is round 1, with
7 members and a 48-hour deadline. Each member fetches the public integer
weights, the public files and the registry's three configuration files. It
reruns `cp_commit -public-weights` with the derived file, which takes
about 39 minutes on an H100 with 330 GB of host memory [C], and signs OK
or BAD. The commitment is ATTESTED only at `finalAt`, after the appeal
window.

**At each deadline (AI_AUDIT_ROUND):**
- **OPEN past its deadline:** MISSED, and the slash (3.8). The challenger
  gets its deposit back plus the reporter share. `openAudits` -1.
- **A round 1-3 ends without quorum:** the next round starts, with a new
  data window, and the challenger re-sends the tokens. After round 3, round
  4 (21) starts.
- **Round 4 without quorum:** VOID. Nothing happens to the provider, the
  challenger's deposit returns, and `openAudits` -1.
- **At `finalAt` with no appeal**, the pending verdict takes effect:
  - PROVEN: the challenger's deposit goes to the provider, and an
    auditor-challenger's `overturned` count rises.
  - FAILED: the slash, and the challenger's deposit back plus the reporter
    share.
  - NO_PROOF: as FAILED, since withholding a proof from the panel is not
    answering.
  - NO_DATA: the challenger's deposit goes to the provider.
  - COMMITMENT_OK: ATTESTED. COMMITMENT_BAD: REJECTED.

  Then `openAudits` -1.
- **A round-4 verdict** takes effect at once as above, and replaces the
  pending one.
  - **Signers are punished only for a substantive reversal.** In one, the
    pending verdict was PROVEN or FAILED and round 4 reached the opposite
    substantive verdict. Both ruled on the same `proofHash` and token
    commitments. Then each signer of the pending verdict loses
    `VERIFIER_SLASH_BPS` of its auditor bond and leaves the lists for 90
    days. The appellant gets its deposit back plus those slashes, up to
    twice its deposit.
  - **An availability verdict is never overturned.** An appeal of NO_DATA
    or NO_PROOF, or a round 4 that ends in one, re-runs the audit with
    fresh data and settles only the money. No signer is slashed or removed.
    The appellant's deposit returns if the outcome changed in its favor,
    and goes to the audit pool otherwise. So withholding a proof or tokens
    in one round and serving them in the next gains nothing but delay.
  - If round 4 matches the pending verdict, the appellant's deposit goes to
    the round-4 signers.
  - **Round 4 without quorum after an appeal:** the pending verdict stands
    and the appellant's deposit returns.
  - **Round 4 is the last round.** If it ends in an availability verdict,
    that verdict settles the audit. There is no fifth round.
  - Members who sign availability verdicts carry no risk, so colluders
    can sign them falsely. That costs delay and leaves the outcome alone,
    because the 21-member round decides with fresh data.
- **A COMMITMENT challenge decided BAD:** the commitment is REJECTED and the
  provider is slashed once at `SLASH_EQUIV_BPS` (50%), as for any signed
  falsehood. Earlier audits are not reopened: their money has settled, and
  the slash covers them. A COMMITMENT challenger's deposit pays the 21
  checkers when the verdict is OK, and returns with the reporter share when
  it is BAD.
- **A model whose list falls under `AUDIT_MIN_LIST`** takes no PROOF
  challenges, and clients stop showing its providers as proved until the
  list recovers. So a short list can't hide cheating.
- **Final appeal:** once on-chain decisions exist, a round-4 verdict can go
  to a TDH-weighted decision in the "6529 AI appeals" wave (11.6).

An audit's outcome changes only counters and bonds. It never touches a
channel: requesters already paid for what they received.

**The on-chain evidence record.** A proof never goes on chain. What stays is
the AUDIT_VERDICT: the proof's hash and CID, the hash of the panel's check
list (5.7 step 5), the round and the signatures. Anyone can fetch the proof
and any tokens the challenger chose to publish, re-check it, and appeal.

### 3.8 Faults, slashing and REP

Not built: this needs the chain. Bonds and slashing are set aside for
review (section 12). The grounds, amounts and suspensions below are the
proposal that review starts from.

**The only grounds for a slash** are objective and provable:
1. **No proof by the deadline** after a PROOF challenge (MISSED).
2. **A proof the panel finds invalid (FAILED) or that the provider withheld
   from the panel (NO_PROOF)**, or one that doesn't match the receipt
   (FAILED, after the appeal window).
3. **Equivocation:** two different receipts for one (serving key, hour,
   index), or two different roots for one serving key and hour
   (FAULT_SUBMIT). A request ID alone never counts: it is the requester's,
   so a retry to another machine is not a fault.
4. **A failed inclusion challenge:** a signed receipt the provider can't
   show in a rooted leaf for its hour (MISSED, subject INCLUSION).
5. **A commitment shown not to match the public weights** (COMMITMENT_BAD
   on a challenge).

A float-class replay mismatch is never one of them, and nor is an
upstream-class canary that behaves differently.

| Outcome | Counters | Bond | Suspension | Slashed funds |
| --- | --- | --- | --- | --- |
| PROVEN | `challenged`, `proven` +1 | None | None | - |
| MISSED on an INCLUSION challenge | `challenged`, `missed` +1; `missedAt` | `SLASH_MISS_BPS` (10%) | `SUSPEND_MISS` (7 days) | Reporter share to the challenger; the rest to the pool |
| Any proof fault: MISSED on a PROOF challenge, NO_PROOF, or FAILED, after the appeal window | `challenged`, `failed` +1 (MISSED also `missed`, `missedAt`); `lastFailAt` | `SLASH_FAIL_BPS` (25%) | `SUSPEND_FAIL` (30 days) | As above |
| Equivocation, or a commitment found BAD on a challenge | `faults` +1; `lastFaultAt` | `SLASH_EQUIV_BPS` (50%) | Until the bond is back to `bondRequired`, at least 30 days | Reporter share to the submitter; the rest to the pool |
| Substantive panel verdict reversed on appeal (same proof, same tokens) | The auditor's `overturned` +1 | `VERIFIER_SLASH_BPS` (20%) of its auditor bond | Off the lists 90 days | To the appellant, up to twice its deposit; the rest to the pool |

- **Every proof fault costs the same** (25%), whether the provider stays
  silent, withholds the proof from the panel, or posts a bad one, so a
  cheater gains nothing by choosing one over another. The lighter 10% is
  only for a missed inclusion answer, which an honest provider can miss
  through downtime.
- A slash takes basis points of the bond balance at that moment, rounded
  down. `bondRequired` doesn't fall with it, so the provider is underbonded
  until it tops up and takes no new channels.
- A provider that falls below `AI_MIN_BOND` is SUSPENDED until it tops up.
- Nothing is burned. Where slashed funds go is section 12, question 4.
- On $fake6529 bonds are 1 $fake6529, so slashing exists and is tested
  but costs nothing. Identity, NIC and REP carry the weight.

**REP: three ways to make "errors get rep"** (section 12, question 2).
Outside trusted groups, REP serves curation, filtering and reach. REP is
REP, whoever holds the key.

| | (a) Protocol-written | (b) Human-written, by any rater | (c) Auditors as raters (recommended, with b) |
| --- | --- | --- | --- |
| What happens | A system rater rewrites one rating per provider at each outcome, as described below the table. Shown as its own line | The counters show on every provider's page in every client, beside REP and NIC. Raters give or cut REP with RATING_SET (0x0701), as described below the table | An auditor whose replay or canary caught a fault cuts the provider's "AI reliability" REP from its own TDH-capped budget, citing its report. Clean records earn REP the same way |
| For | "Errors get rep" taken literally: an error lowers a REP number with no one in between | REP stays people's judgment, capped by their TDH | Errors reach REP fast, through people who saw the evidence and stake their own budget and auditor standing on it |
| Against | A rating outside any TDH budget, against the chain's rule that every right has a cost. It can only fall. If chosen, it is never counted in REP totals or Level | Slow, and depends on raters reading the record | Auditors hold TDH-capped budgets like anyone, so a few auditors carry much weight |

- In (a), the system rater "6529 AI audits" is a protocol principal with
  no key. It holds one Rating per provider in the category "AI audits",
  rewritten at each outcome from lifetime counters: `-(50,000 x failed +
  10,000 x missed + 200,000 x faults)`, at least -1,000,000 [E].
- In (b), raters give or cut REP in "AI reliability", "AI quality" and "AI
  speed". REP from raters who paid the provider is shown apart: those are
  raters with a channel to it with claims in the last 180 days, from chain
  history.
- In (c), the auditor's report is anchored in namespace 2 and posted in
  the providers wave.

**Default routing.** These are client defaults, outside consensus. A
provider gets default traffic as the table says:

| Who | Gets default traffic | Why |
| --- | --- | --- |
| A principal with NIC of at least `NIC_ROUTE_FLOOR` | Yes | For a provider, NIC means that its hardware, model and jurisdiction claims are true. The community vouches, with no company's KYC |
| Once payment is in $6529, a provider with a bond of at least `bondRequired` | Yes | Money at stake stands in for vouching |
| Any of these with `lastFailAt` in the last 90 days, a third `missedAt` in the last 30, or `lastFaultAt` in the last 365 | No | The record |
| A float-class provider whose revealed canaries failed for at least 3 different auditors in 30 days | No, for 30 days | Float evidence, from enough independent auditors to act on |
| An upstream-class offer | Only for buyers who ask for the class by name (2.2) | The prompt goes to a company outside the network, under its own terms, and nothing can replay the reply |
| Anyone else (no NIC and no bond) | Only for buyers who opt in | Supply stays open to anyone, and buyers choose the risk |
| Requests marked sensitive | NIC of at least `NIC_SENSITIVE`, or the TEE class | Known operators, or hardware that keeps the operator's software out |

Among eligible providers, the client's weight for each grows with REP in
"AI reliability", where raters who paid it count double. **A new
provider's share ramps up:** it starts at 5% of full weight and doubles
with every 10 clean canary reports from different auditors, to full weight
[E]. A clean report names the provider, the auditor and the day's canary
root, never a receipt. Weights feed the random pick of 6.2.

**Dispute panels** are subjective and off-chain. Quality complaints,
refusals and broken offer terms go to a panel of 7 drawn by chain
randomness (`H("6529.AI.Dispute.v1", mix, disputeId)`, where the mix
stands in for the randomness service's value, as in 3.7). The panel
comes from holders who opted in with REP in "AI disputes" at or above a
floor set by decision. The parties send evidence through an MLS group
with the panel. The panel's signed finding (5 of 7) is posted in the
providers wave and anchored in namespace 2. No money moves. Raters and
routing act on the finding.

### 3.9 Payer deposits and tickets

Not built: this needs the chain, and tickets need payment in $6529.

Channels and tickets draw on one payer deposit, which the chain's Balance
key layout holds as its own kind.

**Family 0x120B PayerDeposit**, key `depositId = ObjectId(txId, 0, 0x120B)`,
at most 590 bytes, class D, holds:
- `status`: 1 ACTIVE, 2 UNLOCKING, 3 OVERSPENT, 4 CLOSED;
- `owner`, a principal, and `assetId`;
- `keys`: 1-4 voucher and ticket keys, each with `removeAt`;
- `providerScope`: empty for any provider, or up to 8 provider principals;
- `reserveAtFund`: the reserve when last funded;
- `unlockAt`, `overspentAt` and Deposit.

Funds sit in holder kind 8, the reserve in kind 9. **Family 0x120C
TicketUse**, key (`depositId`, ticket digest), is kept until the ticket's
expiry plus a day, so a ticket pays once. **Family 0x1210 ReserveClaim**,
key (`depositId`, provider), holds the reserve that provider has taken.

- **Channels from a deposit:** CHANNEL_OPEN with `fromDeposit` set moves the
  amount from the deposit's funds instead of the payer's balance, if the
  deposit's `providerScope` admits the provider. The wallet still signs
  each open.
- **Tickets** (once payment is in $6529), signed by a deposit key:
  `AiTicket(bytes32 depositId,bytes32 provider,uint128 faceValue,uint64 winProb,bytes32 providerRandHash,uint64 nonce,uint64 expiresAt,bytes32 receiptRef)`.
  It wins if
  `uint64(H("6529.AI.TicketWin.v1", ticketDigest, providerRand)) < winProb`,
  where `winProb` is a fraction of 2^64. The provider commits to
  `providerRandHash = keccak256(providerRand)` before the payer signs, and
  uses a fresh `providerRand` after every reveal, so neither side can steer a
  win (Livepeer's TicketBroker [C]). `expiresAt` is at most
  `TICKET_MAX_LIFETIME` (7 days) ahead, and providers refuse tickets that
  expire after an UNLOCKING deposit's `unlockAt`.

| Code | Operation | Signer | Checks (error) | Effects |
| --- | --- | --- | --- | --- |
| 0x1018 | DEPOSIT_FUND `(bytes32 depositId,bytes32 assetId,uint128 funds,uint128 reserve,VoucherKey[] keys,bytes32[] providerScope)`. A zero `depositId` creates one | Anchor wallet | Owner (0x305B). ACTIVE (0x3056). 1-4 keys (0x3017). Scope of at most 8 (0x3055). $fake6529 cap (0x3026). Funds (0x3019) | Funds and reserve moved in. `reserveAtFund` = the reserve after |
| 0x1019 | DEPOSIT_UNLOCK `(bytes32 depositId)` | Owner's wallet | ACTIVE (0x3056) | UNLOCKING. `unlockAt = now + DEPOSIT_UNLOCK_DELAY` (7 days). Tickets still pay until then |
| 0x101A | DEPOSIT_WITHDRAW `(bytes32 depositId)` | Owner's wallet | UNLOCKING and past `unlockAt` (0x3056) | Funds and reserve return. CLOSED |
| 0x101B | TICKET_REDEEM `(TicketItem[] items)`, 1-10 (about 3.3 KB). `TicketItem(bytes ticket,bytes sig,bytes32 providerRand)` | The ticket's provider | Listed below the table | Listed below the table |

TICKET_REDEEM checks, with the error each one raises:
- Signed by a deposit key not past its `removeAt` (0x3025).
- The signer is the ticket's provider and in `providerScope` (0x3055).
- Not expired (0x305A).
- `keccak256(providerRand)` matches (0x3059).
- The ticket wins (0x3057) and is unused (0x3058).
- The deposit is ACTIVE or UNLOCKING, or OVERSPENT less than 24 hours ago
  (0x3056).

A winning ticket pays `faceValue` from the funds, less the pool share. A
shortfall comes from the reserve and makes the deposit OVERSPENT. Over the
deposit's life, one provider takes at most `reserveAtFund /
RESERVE_SLOTS` (20) of the reserve, recorded in ReserveClaim.
AI_DEPOSIT_SETTLE (0x0F3B) runs 24 hours later: the reserve left goes to
the pool and the deposit closes. The pool share and where the reserve
goes are part of the audit pool's question, set aside for review
(section 12, question 6).

**Why the reserve works.** An overspending payer loses its reserve, and no
provider can take more than a twentieth of it. So a payer and a provider
it controls can't drain it ahead of honest winners. A provider keeps what it
has outstanding from one deposit under `reserveAtFund / 20` and takes
tickets only while the deposit's funds, in finalized state, cover at least
10 times the face value [E].

**A champion's deposit** names key type 16 COMMITTEE, its committee's
public key, as its key, and the champion funds it inside a CHAMPION_ACT
(13.10). Its tickets differ from the ones above in three ways, which 13.4
sets out:
- each rides in a wake leaf its committee signed, and TICKET_REDEEM checks
  that signature and the leaf's path in a namespace 3 root (3.6);
- it wins by the randomness of the first epoch that ends after its leaf is
  anchored, in place of a provider's `providerRand`;
- an item is about 1 KB [E], so a redemption holds up to 3.

A channel the champion opens from the deposit takes its vouchers as fields
of the champion's signed acts.

### 3.10 Parameters

Not built: this needs the chain.

These are rule-versioned values in the chain's Params, changed by rule
activation. Until on-chain decisions exist, new values come from a
TDH-weighted wave vote and ride in the signed release. After that, a
decision sets them. Every value is an estimate [E]. The values for bonds,
slashes, suspensions, the audit pool and the auditor floor and bond are
proposals, set aside for review with the rules they serve (section 12).

| Name | On $fake6529 | In $6529 | Meaning |
| --- | --- | --- | --- |
| `AI_SECTION_MAX_ITEMS`, `AI_SECTION_MAX_BYTES`, `AI_SECTION_MAX_RU` | 16; 4 KiB; 250,000 a block | By load | The chain's `sectionCap.8`, closed until the open network starts |
| `FAKE_PAYER_CAP`, `CH_MAX_DEPOSIT` | 50; 10 $fake6529 | None; none | Token amounts only before $6529 |
| `NIC_ROUTE_FLOOR`, `NIC_SENSITIVE` | Set by decision | Same | Routing (3.8) |
| `AI_MIN_BOND` | 1 $fake6529 | Set aside (question 5) | Bond floor |
| `BOND_DAYS`, `BOND_EXPOSURE_BPS` | 1; 1,000 | 1; 1,000 | Bond at least a day of the largest daily gross in 7 days, and 10% of open exposure |
| `AI_EXIT_DELAY` | 15 days | 15 days | Longer than challenge, proof, three verify rounds, appeal window and appeal round together (14.5 days) |
| `MODEL_DEPOSIT`, `REQUEST_POST_DEPOSIT` | 1; 0.1 | 10; 1 | Refundable |
| `CH_MIN_DEPOSIT` | 0.1 | 1 | Channels: the smallest deposit |
| `CH_MAX_LIFETIME` | 90 days | Same | Channels: the longest life |
| `CH_CLOSE_WINDOW` | 24 h | Same | Channels: from a close's start to `closeAt`, and a removed key's grace |
| `CH_GRACE` | 24 h | Same | Channels: from `expiresAt` to the settle item |
| `CH_RETAIN` | 30 days | Same | Channels: how long a CLOSED channel stays |
| `CLAIM_MAX_ITEMS` | 20 | 20 | Items per CHANNEL_CLAIM; about 3.6 KB [D] |
| `AUDIT_POOL_BPS` | 0 | Set aside (question 6); proposed: set from measured audit cost | Share of each payment to the audit pool |
| `ANCHOR_WINDOW` | 20 min | Same | Roots: the time for a BATCH or namespace-2 post after the window |
| `OWN_ANCHOR_WINDOW` | 24 h | Same | Roots: the time for an OWN post |
| `ANCHOR_RETAIN` | 30 days | Same | Roots: how long an anchor stays in state |
| `LEAF_DEADLINE` | 5 min | Same | Roots: when leaves are due after the hour |
| `MIX_RETAIN` | 7 days | Same | How long the chain keeps the epoch's mix, its `randaoKeepMs`. Draws use a mix within about an hour, and panels one within 48 hours |
| `AUDIT_CONSENT_RATE`, `REPLAY_WINDOW` | 1%; 24 h | Same | Draws of consented receipts |
| `PROOF_WINDOW` | 24 h | Same | Deadlines: for a proof |
| `DATA_WINDOW` | 4 h | Same | Deadlines: for the challenger's tokens to reach the panel |
| `VERIFY_WINDOW` | 12 h | Same | Deadlines: for a panel's verdict |
| `INCLUSION_WINDOW` | 48 h | Same | Deadlines: for an inclusion answer |
| `CHALLENGE_WINDOW` | 7 days | Same | Deadlines: for a challenge after the hour's end |
| `PANEL_SIZE` | 7 | Same | Panels: members in rounds 1-3 |
| `PANEL_QUORUM` | 5 | Same | Panels: quorum in rounds 1-3 |
| `COMMIT_PANEL` | 7 | Same | Panels: members of a commitment check |
| `APPEAL_PANEL` | 21 | Same | Panels: members in round 4 |
| `APPEAL_QUORUM` | 15 | Same | Panels: quorum in round 4 |
| `APPEAL_WINDOW` | 72 h | Same | Panels: time to appeal a round 1-3 verdict |
| `AUDIT_MIN_LIST`, `MAX_PENDING_COMMITS` | 28; 2 | Same | Enough auditors for a panel and an appeal, and the re-roll limit |
| `AUDITOR_REP_FLOOR`, `AUDITOR_MIN_BOND`, `AUDITOR_TDH_REF` | Set by decision; token amount; set by decision | Same | Who audits, and how seats follow TDH |
| `VERIFIER_FEE` | Token amount | About 0.1 core-hour plus 19-26 MB of transfer per signer | Panel pay |
| `COMMIT_FEE` | Token amount | About 7 x 39 H100-minutes, about $10 [D on C] | Commitment check pay |
| `COMMIT_DEPOSIT` | Token amount | About 10 x `COMMIT_FEE` | Forfeited when a registration is REJECTED |
| `CHALLENGE_DEPOSIT`, `COMMIT_CHALLENGE_DEPOSIT`, `APPEAL_DEPOSIT` | Token amounts | About 10 x one proof (about $0.80); about 21 x 39 H100-minutes (about $30); 5 x the challenge deposit | Griefing costs |
| `SLASH_MISS_BPS` | 1,000 | Same | 3.8: a missed inclusion answer |
| `SLASH_FAIL_BPS` | 2,500 | Same | 3.8: a proof fault |
| `SLASH_EQUIV_BPS` | 5,000 | Same | 3.8: equivocation, or a commitment found BAD |
| `VERIFIER_SLASH_BPS` | 2,000 | Same | 3.8: a reversed substantive verdict, from the auditor bond |
| `SUSPEND_MISS`, `SUSPEND_FAIL` | 7 days; 30 days | Same | 3.8 |
| `REPORTER_SHARE_BPS` | 5,000 | 5,000 | Half of a slash to whoever proved it |
| `DEPOSIT_UNLOCK_DELAY`, `TICKET_MAX_LIFETIME`, `RESERVE_SLOTS` | 7 days; 7 days; 20 | Same | Payer deposits and tickets |
| `RFB_MIN_FUNDS` | 1 $fake6529 | 10 | First-contact proof of funds (4.1) |

### 3.11 Errors (module 0x10)

Not built: this needs the chain.

Every check above names its code, so the chain's test vectors cover each
failure.

| Code | Name | Code | Name |
| --- | --- | --- | --- |
| 0x3001 | MODEL_EXISTS | 0x3033 | Reserved |
| 0x3002 | MODEL_FIELD | 0x3034 | OWN_ANCHOR |
| 0x3003 | CID_FORM | 0x3035 | ANCHOR_EXISTS |
| 0x3004 | MODEL_UNKNOWN | 0x3036 | REQUEST_EXISTS |
| 0x3005 | PROOF_KIND | 0x3041 | DEADLINE_PASSED |
| 0x3006 | PRINCIPAL_STATE | 0x3043 | BAD_PATH_OR_SIG |
| 0x3007 | PROVIDER_EXISTS | 0x3044 | AUDIT_EXISTS |
| 0x3008 | SERVING_KEY | 0x3045 | ROUND_STATE |
| 0x3009 | BOND_LOW | 0x3046 | QUORUM |
| 0x300A | CLASSES | 0x3048 | CHALLENGE_LATE |
| 0x300B | PROVIDER_VERSION | 0x3049 | NOT_PROVABLE |
| 0x3010 | PROVIDER_INACTIVE | 0x304A | APPEAL_CLOSED |
| 0x3011 | PROVIDER_UNDERBONDED | 0x304B | NOT_EQUIVOCATION |
| 0x3012 | PROVIDER_SUSPENDED | 0x304C | FAULT_EXISTS |
| 0x3013 | PROVIDER_EXITING | 0x304D | COMMITMENT_STATE |
| 0x3014 | WRONG_ASSET | 0x304E | AUDITOR_REP |
| 0x3015 | DEPOSIT_BOUNDS | 0x304F | COMMIT_INDEX |
| 0x3016 | BAD_EXPIRY | 0x3050 | TOO_FEW_AUDITORS |
| 0x3017 | VOUCHER_KEYS | 0x3051 | TOO_MANY_PENDING |
| 0x3018 | REFUND_TARGET | 0x3052 | WITHDRAW_PENDING |
| 0x3019 | INSUFFICIENT | 0x3055 | PROVIDER_SCOPE |
| 0x3020 | NOT_CHANNEL_PROVIDER | 0x3056 | DEPOSIT_STATE |
| 0x3021 | CHANNEL_STATE | 0x3057 | TICKET_LOSES |
| 0x3022 | BAD_VOUCHER_SIG | 0x3058 | TICKET_USED |
| 0x3023 | OVER_DEPOSIT | 0x3059 | RAND_MISMATCH |
| 0x3024 | DEPOSIT_SOURCE | 0x305A | TICKET_EXPIRED |
| 0x3025 | KEY_REMOVED | 0x305B | NOT_OWNER |
| 0x3026 | PAYER_CAP | 0x305C | STATUS |
| 0x3030 | NAMESPACE | 0x3031 | WINDOW_OPEN |
| 0x3032 | WINDOW_CLOSED | | |

### 3.12 Records for the $fake6529 cap

Not built: this needs the chain.

**Family 0x120F PayerTotal**, key principal, holds `uint128 held`: the sum
of `deposited - paid` over the principal's OPEN and CLOSING channels, plus
its payer deposits' funds and reserves. Every operation that moves those
updates it. It is checked against `FAKE_PAYER_CAP` while that parameter
is above zero, and deleted at zero.

### 3.13 The objects and operations in one table

Not built: this needs the chain.

"The open network" in the last column is the open network on $fake6529
(11.3). The scope keys each operation writes follow it, as `(family, id)`
pairs.

| Object | Where | Family | Operations (scope keys) | What it uses from the chain | Opens with |
| --- | --- | --- | --- | --- | --- |
| Model entry, manifest, integer version | Chain, with the manifest on IPFS | 0x1201 | 0x1001 MODEL_REGISTER, 0x1002 MODEL_WITHDRAW: `(0x1201, modelId)` | The reserved range | The open network |
| Provider record, serving keys | Chain | 0x1202, 0x1203 | 0x1004 PROVIDER_REGISTER, 0x1005 PROVIDER_UPDATE, 0x1009 SERVING_GRANT: `(0x1202, provider)`, `(0x1203, provider and key)` | Reserved numbers, number kind 11. Keys sign off-chain objects | The open network |
| Bond | Chain | Balance kind 6 | 0x1004, 0x1006 PROVIDER_BOND_ADD, 0x1007 PROVIDER_EXIT, 0x1008 PROVIDER_BOND_WITHDRAW: `(0x1202, provider)`. Queue item 0x0F3A | Protocol-held balances | $fake6529 (token amounts), $6529 |
| Channel request | Off chain, and on chain when posted | 0x1206 | 0x1015 CHANNEL_REQUEST_POST: `(0x1206, new id)` | Off-chain type names | The open network |
| Offer | Off chain | - | - | Off-chain type names | The open network |
| Channel, settlement | Chain | 0x1204, Balance kind 7 | Listed below the table | Protocol-held balances, off-chain types for vouchers, bounded system work | The open network |
| Payer deposit, tickets | Chain | 0x120B, 0x120C, 0x1210, Balance kinds 8-9 | Listed below the table | Protocol-held balances, off-chain types | $fake6529 (deposits), $6529 (tickets) |
| $fake6529 cap | Chain | 0x120F | Written by the money operations: `(0x120F, principal)` | - | $fake6529 |
| Receipt, hourly leaf | Off chain | - | - | Off-chain type names | The open network |
| Receipt roots (own or batch) | Chain | 0x1205 | 0x1020 ANCHOR_POST: `(0x1205, namespace, window, poster, key)` | Reserved: ANCHOR_POST. The chain's history and bounded system work | The open network |
| Draws | Computed from the chain's randomness service | Its rounds, with the epoch's mix as fallback and, until the service is specified, in its place (3.7) | - | Randomness execution can read | $6529 (off-chain replays on $fake6529, seeded from block headers) |
| INCLUSION challenges, equivocation faults | Chain | 0x1207, 0x120A, Balance kind 13 | 0x1030 AUDIT_CHALLENGE, 0x1031 AUDIT_RESPONSE: `(0x1207, auditId)`, `(0x1202, provider)`. 0x1034 FAULT_SUBMIT: `(0x120A, faultId)`, `(0x1202, provider)` | Protocol-held balances | $fake6529 (token bonds), $6529 |
| PROOF and COMMITMENT audits, proof kinds, auditors, commitments | Chain | 0x1207-0x1209, 0x120D, 0x120E, Balance kinds 10, 12-14 | Listed below the table | Randomness and protocol-held balances. Proof verification in execution only for CHAIN kinds | The proved class |
| Audit pool | Chain | Balance kind 10 | Credited by claims, redeems and slashes. Debited by fees | Protocol-held balances | $6529 |
| REP | Chain, existing | Rating | 0x0701 (and, if option a is chosen, a system rating) | Nothing new | The open network |
| Agent grants | Chain, existing | Capability | 0x0301 listing 0x10F0-0x10F2, and no operation of module 0x10 | Grant codes | The open network |

The operations of three rows, with their scope keys:
- **Channel, settlement:**
  - 0x1010 CHANNEL_OPEN: `(0x1204, new id)`, `(0x1202, provider)`;
  - 0x1011 CHANNEL_TOPUP, 0x1012 CHANNEL_CLAIM, 0x1013 CHANNEL_CLOSE_COOP
    and 0x1014 CHANNEL_CLOSE_START: `(0x1204, channelId)`,
    `(0x1202, provider)`;
  - 0x1016 PAY_KEYS_UPDATE, and queue item 0x0F38.
- **Payer deposit, tickets:**
  - 0x1018 DEPOSIT_FUND: `(0x120B, depositId)`;
  - 0x1019 DEPOSIT_UNLOCK, 0x101A DEPOSIT_WITHDRAW and 0x101B
    TICKET_REDEEM: `(0x120B, depositId)`;
  - 0x1016, and queue item 0x0F3B.
- **PROOF and COMMITMENT audits:**
  - 0x1030-0x1033: `(0x1207, auditId)`, `(0x1202, provider)`;
  - 0x1035 AUDITOR_JOIN and 0x1036 AUDITOR_UPDATE: `(0x1209, auditor)`,
    and 0x120E;
  - 0x1037 COMMITMENT_REGISTER and 0x1038 COMMITMENT_RETIRE:
    `(0x120D, provider and index)`;
  - queue item 0x0F39.

## 4. The network protocol

Partly built. Without the chain, a requester's config lists the providers
it uses on a named network, and the requester routes requests on every
`/v1` route to them with the failover of 4.4. It reaches them through
Tor, at their onion services, or over direct QUIC and TCP (4.2).
Requesters also start and use VM and hosting sessions on providers,
check their IPFS pins, and send a session's internet traffic out through
another provider's proxy. Section 4.6 sets out what is built and how it
stands in for the chain. Not built: reading the providers from chain
records, payment, and the first-contact proofs that need balances, TDH
or NIC.

### 4.1 The 6529 AI network

Partly built: the host, its names, provider documents, standing inference
offers, and the quote, inference, docs, session, hold and egress
protocols, without the chain (4.6). What reads chain state is not built.

- **Its own host.** `ai-net` runs its own libp2p host and its own Arti
  client, with its own state folder and onion services. It reuses the
  validator's `p2p` crate (libp2p 0.57, the gate, per-peer limits, scoring,
  Arti with vanguards) once that crate takes its protocol namespace and
  topic set as configuration. Today both are compile-time constants and
  the topic type is a closed enum of seven. The change leaves the
  validator's own behavior byte for byte as it is. 6529 AI never links
  `node-net`, so it never inherits the validator's bootstrap list or
  bridge ladder; it lifts the ladder into its own crate. Built: `ai-net`
  runs a libp2p 0.57.0 host of its own and an Arti 0.47.0 client of its
  own, the version the validator pins, with its state in `tor/` in the
  data folder (4.2). `ai-net` copies the validator's Tor transport, onion
  service and onion addresses, recorded in `crates/ai-net/copied.tsv`.
  It runs no gossip, so it copies none of the validator's topics, and
  the gate, the per-peer limits that survive reconnects, the scoring and
  the bridge ladder are not copied either (4.5).
- **Names:** `/6529/ai/1/<tag>/<name>`, where `<tag>` is the first 8 hex
  digits of NETWORK_ID, as the validator's topics do. Identify announces
  `/6529/ai/1/<tag>`, and peers on another network are dropped. The
  topics below carry the tag; the request protocols don't, as their table
  names them, and a computer serves them only to peers whose identify
  named its network. Identify asks each connected peer again every 30
  seconds, so a connection whose first request got no answer is
  identified at the next one. Built for identify and the request protocols, with
  NETWORK_ID derived from the network's name (4.6). No topic is built.
- **Peer identities:** providers keep a stable Ed25519 peer key, named in
  their signed provider document. Requesters use a fresh peer key per
  session, as home validators do, so a requester's peer ID says nothing
  about who it is. Built: a provider keeps its peer key in `keys/peer.key`
  in the data folder. A computer that offers nothing makes a fresh one at
  each start of the service. A computer that both offers and requests
  uses its stable key for both.
- **Providers from the chain.** Every ACTIVE provider record points to
  its signed provider document by `docCid` (3.3). Its `contact` holds the
  onion address it takes connections at, and direct addresses only for a
  provider that chose them. A requester reads the
  records from chain state through the validator network, and fetches
  each document by its CID or from the provider over `/6529/ai/1/docs`
  at its contact. 6529 AI runs no discovery of its own, so it has no
  bootstrap list and no seed onions. Not built. Without the chain, the
  config's `providers` stands in for the records: each entry has a
  record's `contact` and, when known, its account, and a requester
  fetches each listed provider's own document from it (4.6).

**AiProviderDoc** is signed by a serving key, stored on IPFS under the
record's `docCid`, served by the provider over `/6529/ai/1/docs`, and
posted as a drop in the public "6529 AI providers" wave. Built without
the chain: signed and served over `/6529/ai/1/docs`, with the fields 4.6
lists. Not built: IPFS, the wave, and the fields below that 4.6 doesn't
list. It holds:
- the provider principal and handle (for MLS messages), peer ID, onion
  addresses, direct addresses if any, coarse region and hardware class;
- the offers it makes and each one's prices (1.4), the classes served, the
  models with standing offers, and the upstreams it passes inference to;
- for VMs and hosting, the isolation it uses;
- for IPFS, its disk, whether it is a cache only, and the addresses where
  its IPFS daemon takes connections from other IPFS peers;
- for internet access, how its traffic leaves and what it refuses;
- retention, the policy document's hash, TEE attestation references, and
  the version.

**Topics** (gossipsub through the gate):

| Topic | Carries | Max bytes | Who publishes | Validation |
| --- | --- | ---: | --- | --- |
| `rfb/<00-3f>` | Broadcast AiChannelRequests, sharded by the first 6 bits of `modelId` | 2,048 | Any payer with a first-contact stamp | Signature; stamp; at most 10 a payer an hour |
| `rfb-replies/<00-ff>` | Sealed offers, sharded by the first byte of `requestId`: the anonymous requester's mailbox | 4,096 | Serving keys of ACTIVE providers | Outer signature by a serving key; at most 20 replies per request are forwarded |
| `leaves` | AiHourLeaf | 512 | Serving keys | Signature; hour is the last one; one per (key, hour) |
| `verdicts` | Panel members' AiVerdict signatures | 512 | Auditors drawn for that round | Signature; membership from chain state |

None of these topics is built. No topic carries provider documents or
standing offers: a requester fetches a provider's document, with its
standing inference offers, from the provider over `/6529/ai/1/docs`, or
asks it for offers over `/6529/ai/1/quote`. The document names the VM,
hosting, IPFS and internet access offers it makes, with no limits or
prices. Without the chain, no record in chain state is checked; a
document counts when the authorization it carries recovers to its
account and lists its signing key (4.6).

**Request-response protocols:**

| Protocol | Does | Built |
| --- | --- | --- |
| `/6529/ai/1/quote` | A requester sends an AiChannelRequest straight to a provider and gets a signed AiOffer or a refusal. The default way to ask for bids | Without the chain: a model's ID in, the provider's standing offers or a refusal out (4.6) |
| `/6529/ai/1/infer` | The inference stream (4.3) | Yes, without payment, for every `/v1` route (4.6) |
| `/6529/ai/1/docs` | The provider's own live document and standing offers, for a computer that asks: never a document it holds from another | Yes (4.6) |
| `/6529/ai/1/session` | Start, watch and end a VM session or a hosted app, and fetch its receipts (13.7) | Without the chain and receipts: the local API's session calls, and a stream to a session's port (4.6) |
| `/6529/ai/1/hold` | A proof of holding: the challenge of 1.4 in (a CID, a seed, a block count and a deadline), the chosen blocks' CIDs and bytes out | Yes, unsigned, with the DAG's nodes after the answer for a requester that needs them (4.6) |
| `/6529/ai/1/egress` | The encrypted tunnel from a VM host to an internet access provider (1.4, 13.7) | Yes, with libp2p's encryption between the two computers, and records unsigned (4.6) |
| `/6529/ai/1/receipt` | Receipts, inclusion paths and leaves | No |
| `/6529/ai/1/audit` | Sealed tokens to a drawn auditor; a proof and the challenger's tokens to panel members | No |
| `/6529/ai/1/state` | Chain state with proofs, from computers next to a full node | No |
| `/6529/ai/1/blob` | Proofs, public commitment files and batch lists by CID, when IPFS is slow | No |

**First contact** (not built). A broadcast request, or a quote request to
a provider that doesn't know the payer, carries one of:
1. a signature by a session key whose grant lists 0x10F2 AI_IDENTIFY, of a
   principal with TDH above zero or NIC above zero, over the request's
   hash (3.1);
2. a proof that the payer has at least `RFB_MIN_FUNDS` in balance or in a
   payer deposit, checked against finalized state by computers with
   chain access (others forward it at a lower score);
3. a proof-of-work stamp at the recipient's target, for requesters who
   want neither.

Without the chain, a requester proves an account only to a provider that
asks, with a signature by a serving key its account's authorization lists
(4.6). Nothing checks TDH, NIC or a balance, and there is no stamp.

### 4.2 Transport

Built, without bridges or release seed onions. `transport` in
`[network]` picks one of three:
- **`tor`**, the default in local mode. A computer that offers anything
  runs an onion service on its Arti client, and its document gives only
  the onion address, `/onion3/<address>:4529`. It listens on no address
  of its own. A requester dials only onion addresses, unless
  `allow_direct` lets it dial a provider whose contact gives no onion
  address; that provider then sees its IP address. Without
  `allow_direct`, the swarm has no TCP or QUIC transport, so libp2p
  connects to no peer outside Tor. A config on `tor` that names `listen`
  or `announce`, or lists a provider whose contact gives no onion
  address, is refused, as is `allow_direct` on another transport.
- **`direct`**, the default in gateway mode and in the AWS configs. A
  computer listens on QUIC and on TCP with Noise and yamux, at the
  addresses `listen` names, and its document gives them or those in
  `announce`. Each side of a connection sees the other's IP address.
- **`both`.** A provider runs an onion service and listens on direct
  addresses too, and its document gives the onion address first. A
  requester on `both` dials a provider's direct addresses when it gives
  any, and its onion address otherwise.

Over Tor, libp2p runs Noise and yamux over the Tor stream, as over TCP.
A dial through Tor, the upgrade included, has 120 s, and an onion
connect alone 100 s.

**The hybrid handshake.** On TCP and inside Tor streams, a computer
offers `/6529/noise-mlkem768/1` first and libp2p's `/noise` second, in
multistream-select. Between two computers that both offer it, the
connection runs `Noise_XXpsk3_25519_ChaChaPoly_SHA256` with the
protocol's name as the prologue:
- the initiator's first message carries a fresh ML-KEM-768
  encapsulation key (FIPS 203), 1,184 bytes;
- the responder checks the key's coefficients, encapsulates to it, and
  sends the 1,088-byte ciphertext ahead of its identity in the second
  message;
- both mix the 32-byte shared secret in as the pre-shared key at the end
  of the third message.

The session keys then depend on the X25519 results and the ML-KEM
secret together. An identity is a 2-byte length, the libp2p public key
in protobuf, and its signature over the static X25519 key under
`6529-ai-noise-mlkem768-static-key:`. A peer that offers `/noise` alone,
as 0.1.0-rc.11 and earlier do, gets libp2p's Noise unchanged, X25519
alone. Identify lists `/6529/noise-mlkem768/1` too. A computer that
offers it closes a `/noise` connection to a peer whose identify lists
it: multistream-select isn't authenticated, so such a connection is what
someone between them gets by taking the offer out. QUIC's TLS 1.3 stays classical, so such a
computer dials a provider's TCP or onion addresses when its contact
gives any, and QUIC only when it gives nothing else. The service logs
each connection's key exchange, and `GET /ai/v1/network` gives it for
each connection under `peers[].connections`. Built, without the chain;
ML-KEM-768 comes from AWS-LC through aws-lc-rs. Arti keeps its state, the onion service's key
among it, in `tor/` in the data folder, so the onion address outlasts a
restart. The service checks the onion service once a minute and
launches it again, with the same key, when it stopped or Arti calls it
broken.

- **Requester to provider, over Tor by default.** The provider's onion
  service, with full vanguards for homes. Providers with a public address
  (data centers and clouds by default, 1.4) can also publish direct
  addresses (QUIC, or TCP with Noise). They serve buyers who choose
  `transport: direct`, which shows the buyer's IP to the provider. Built:
  a computer that runs an onion service runs Arti's full vanguards, while
  a computer that only requests runs Arti's default, lite vanguards.
- **Gateways connect to providers directly.** They see their users'
  prompts anyway, so Tor hides nothing for them and costs latency.
  People's own installs use Tor by default. Built as these defaults.
- **One circuit per provider.** Each dial uses its own Arti isolation group,
  so two providers can't match a requester by circuit. Built: each onion
  service a requester dials gets an isolation group of its own, kept for
  redials to it. A dial that fails gives that service a new group, since
  Arti makes every dial in a group wait on an attempt that stalled.
- **Warm circuits.** A requester keeps open connections to the best 3
  providers for each model it uses. Failover moves only among warm
  providers. Built: every 15 seconds a requester dials the best 3
  providers of each model it used in the last 10 minutes, when no
  connection is up. Over Tor, the first provider a request tries is
  dialed when it has no connection, with 60 s for it, and failover then
  moves only among providers with a connection up. Over direct
  connections, failover also dials a provider with no connection, within
  5 seconds. TESTING.md, under "Tor on this machine", has times measured
  on one machine with both ends in one process. A round trip over a warm
  onion connection took 443 to 585 ms. A request's first token took 1.2
  to 3.6 s, since a request takes two round trips. A new onion
  connection took 5.5 to 21.7 s once Tor had connected.
- **Streams:** yamux over the Tor stream, one stream per request. Tokens are
  small, about 4 bytes each before framing, so Tor's bandwidth never limits
  a stream; latency does. Built: one stream per request, on yamux over
  the Tor stream or TCP, or on QUIC.

**What Tor hides, and what it doesn't.** An onion service hides where a
provider is: requesters and peers see its onion address, and its guards
and vanguards stand between its circuits and the Tor network. A
requester that dials it through Tor keeps its own IP address from it.
The limits:
- An onion provider's document still names its account, its serving
  key, its stable peer ID, its models, its upstreams' hosts and its
  software version. Tor hides where it is, never who it is.
- Its other traffic leaves from its own address: calls to its upstreams,
  model downloads, and the connections its internet access offer makes
  for others. Kubo joins the public IPFS network directly and, with
  `announce` on, publishes the CIDs it pins beside that address.
- Full vanguards narrow guard discovery. An attacker who watches enough
  of the Tor network, or both ends of a circuit, can still match a
  request's timing to a home.
- A requester that proves its account names it, and a provider reads
  every prompt it serves, over Tor as directly.
- Where Tor is blocked, a computer on `tor` reaches no peer: bridges and
  the validator's bridge ladder are not built.

### 4.3 The inference stream

Partly built: the frames, in JSON, on the network without the chain
(4.6). On `/6529/ai/2/infer` an opening voucher, `Voucher`, the signed
AiReceipt after `Final` and `Ack` run too, each voucher for 0 on a tab
in place of a channel. Not built: channels, tickets, the free-quota
token, prices, and a provider that waits for a voucher: at a price of 0
nothing is owed. The request is plain
JSON, not zstd-compressed. The network without the chain adds what the
frames below leave out for routes other than chat (4.6). `Open` names
its route, and `Tokens` carries tool-call deltas. Two more frames,
`reply` and `data`, carry a reply that doesn't stream and a
transcription's audio. How payment inside a stream charges a reply that comes whole is
open. A stream carries one choice. A provider refuses with `context` a
chat or a completion whose `n` or `best_of` is above 1, before its
engine sees it: the other choices would cost it and reach no one.

Frames in canonical encoding, each with a 4-byte length prefix:

| Frame | Direction | Fields |
| --- | --- | --- |
| `Open` | Requester to provider | Version. `channelId`, or a ticket once payment is in $6529, or the provider's free-quota token. `requestId`. The request as RFC 8785 canonical JSON, zstd-compressed, at most 1 MiB. `saltIn`, `saltOut`. The channel's serving key. An opening AiVoucher |
| `Accepted` | Provider | queue position, the serving key used |
| `Refused` | Provider | code (policy, capacity, price, context, payment) and a short reason |
| `Tokens` | Provider | `from` (index of the first token), token IDs, the text delta. Sent every 50 ms or 16 tokens |
| `Voucher` | Requester | An AiVoucher raising `cumulative` |
| `Final` | Provider | usage, finish reason, the signed AiReceipt |
| `Ack` | Requester | An AiVoucher whose `lastReceipt` is the receipt's digest |
| `Cancel` | Either | reason |

**Payment inside a stream.** Let `charged` be the channel's charged total
after the tokens sent so far, and `authorized` the newest voucher's
`cumulative`.
- The opening voucher authorizes the previous `cumulative`, plus the input
  cost, plus `creditTokens` output tokens at the offer's price.
- The provider generates only while the next chunk keeps `charged <=
  authorized`. If it would pass, it pauses and waits up to 10 s for a
  voucher, then ends with finish reason "payment".
- The requester sends a voucher every `voucherEveryTokens` tokens, keeping
  `authorized` at least `creditTokens` ahead of `charged`.
- So the provider risks nothing, and the requester at most the input cost
  plus `creditTokens` at the offer's price, 256 tokens by default. Unused
  authorization carries over to the channel's next request (6.4).

**One channel, one serving key.** The offer names the serving key (and so
the machine) that serves the channel, and every receipt of the channel
comes from it. When that key retires, the channel's service ends; the
client closes it and opens another, so a provider lets channels lapse
before retiring a key. That machine signs `Final`s for the channel one at a time, so
`prevReceipt` and `cumulative` form one chain even when several streams run
at once (up to the offer's `maxConcurrent`). The client buffers receipts
that arrive out of order and checks the chain when its streams end. The
voucher stream is per channel: one `authorized` total covers all streams.

**Timing rules.** `Accepted` within 2 s of `Open`. The first `Tokens` within
the offer's `ttftP95Ms`, which the client measures and keeps per provider.
Built: a provider answers `open` as soon as its checks pass, and the
requester keeps its own measure of each provider's time to the first
token and ranks providers by it. Until it has one, it ranks by the
offer's figure, read as 60,000 when it is higher (4.4).

### 4.4 Failover

Built without the chain, except for payment: the table runs as it stands.
A provider whose offer has no `ttftP95Ms` yet, because it has served
nothing, gets the 8 s floor. The offer's figure counts only up to the
waits for a lone provider. Whatever an offer states, a requester waits
at most 120 s for a first token, and 10 minutes for the start of a
whole reply. The 30 s budget limits when a provider is
tried: a stream that runs when it passes goes on to its end. A pinned
provider (2.2's `x6529.provider`) is tried first. A provider that broke
off a stream, or stalled, is tried after the others for 10 minutes. When
no other provider is left to try, moving on would only end the request.
The requester then waits up to 120 s for `Accepted`, 120 s more for the
first token and 60 s between tokens instead. Over Tor a circuit's round
trip alone can take longer than 3 s.

| Event | What the client does |
| --- | --- |
| No `Accepted` in 3 s, or no first token in twice the offer's `ttftP95Ms` (at least 8 s, at most 120 s) | Cancel; send to the next warm provider |
| No tokens for 5 s mid-stream | Cancel; send the prompt plus the reply so far, as the assistant's prefix, to the next warm provider. Each part keeps its own receipt; the screen says "continued on another provider" |
| `Refused` | Next provider. A refusal is never a fault |
| Budget | At most 3 providers and 30 s per request, then `no_provider` |

The first provider is paid for the tokens it sent, and for the input if it
started. Its receipt says so. Not built: a provider that stops before
`final` sends no receipt.

**By route** (built without the chain). The table holds for chat. The
other routes differ where going on from the reply so far can't work:
- **A completion** goes on with the reply so far added to its `prompt`.
  When the prompt is not one string, such as a list of prompts or of
  token IDs, a stream that stopped partway ends with `no_provider`.
- **A chat reply that holds a tool call** ends with `no_provider` when it
  stops partway. A tool call can't be continued as an assistant's
  prefix, and starting again would send the caller a second tool call.
  Before the first token, it moves on as in the table.
- **A reply that comes whole,** an embedding, an image or a transcript,
  reaches the caller only once all of it and its receipt are in. A
  provider that breaks off partway, an image half sent among them, costs
  only time. The next provider starts the reply again from the request,
  within the budget, and none of the first reply reaches the caller. An
  image or a long transcript takes longer than a first token. So the
  requester waits for its start up to twice the offer's `ttftP95Ms`, at
  least 60 s and at most 10 minutes, or 10 minutes when no other
  provider is left. Between `data` frames, the limits are those between
  tokens.
- **A transcription** sends its audio again to each provider it tries.
- **An engine's own error,** a `reply` with an HTTP status other than
  2xx, moves the request to the next provider too: another engine can
  take a longer prompt. A status of 500 or more counts as a provider's
  failure. When no provider serves the request, the last such reply
  passes back to the caller as the engine sent it.

**Failover needs a way to pay the next provider** (not built). On
$fake6529 the client keeps channels with two providers for each model it
uses, a primary and a backup. Without them it falls back to a provider's
free quota, where one gives it. Once payment is in $6529 it pays a
failover request by ticket from the payer deposit, so one channel or
none is enough. 10.3 counts both.

### 4.5 Rate limits and abuse controls

Partly built, without the chain: the third column says what runs.

| Control | Rule | Built |
| --- | --- | --- |
| Gossip | The validator's gate as it is: per-peer budgets that survive reconnects, slow start for new peers, fair shares, scoring. Per-topic message limits in the table above | No gossip is built. 256 connections and 2 per peer, and one answer on `/6529/ai/1/docs` to a peer each second |
| No free compute on the network | Nothing runs without an opening voucher, a ticket, or one of the provider's own blind free-quota tokens (3.1) | No: every request is free, and a provider limits whom it serves and how much (4.6) |
| Request size | At most 1 MiB, and at most the offer's `maxContext` tokens | 1 MiB as JSON, and 25 MiB of audio for a transcription. A whole reply of at most 64 MiB. The engine applies its own context limit |
| Concurrency | The offer's `maxConcurrent` per channel; providers refuse past it if they choose | `max_concurrent` in all and `max_concurrent_each` per requester, refused as `capacity`, counted apart for inference and for the session, hold and egress protocols |
| Free quotas | Each provider's own quota per identity per UTC day, each token spent once | No |
| Requests for bids | First-contact stamps; 10 a payer an hour; at most 20 sealed replies forwarded per request | No |
| Offers | Only serving keys of ACTIVE providers, and only for offers the record lists; one update per model, or per offer type, every 5 minutes | Keys an account's authorization lists, for inference; one update per model and key every 5 minutes |
| Onion services | Intro-point limits and Tor's onion-service proof of work where Arti supports it | Partly: 4 introductions a second, in bursts of 32, and 4 streams per rendezvous circuit. Arti 0.47 has the proof of work as an experimental feature only, and it is not built |
| Content | Each provider publishes and applies its own policy, and is free to refuse anything | Allowlists and denylists of accounts and peers; no policy document |

### 4.6 The network without the chain

Built. `ai-net` runs it, and `[network]` in the config or the page's
Network section turns it on. It stands in for the chain where 4.1 to
4.5 read chain state, so providers serve and requesters route before
the chain exists. Nothing here is paid or audited: vouchers authorize 0,
and receipts are checked and kept by the requester alone.

**The network's name.** Without a genesis, NETWORK_ID comes from a name
of 1 to 64 lowercase letters, digits, `-` and `.`. It is derived as the
validator derives the ID of its first chain, which has no genesis either:

`NETWORK_ID = H("6529.Network.v1", keccak256(name), keccak256(name || " no genesis"))`

`H` is 3.1's tagged hash, and the tag is NETWORK_ID's first 8 hex digits.
A config that names no network is on `6529-ai-test-1`. A network named
`6529-validator-1` gets the validator's first NETWORK_ID, whose tag is
`305a60a8`.

**Signed objects.** A provider document, a standing offer and a receipt
are JSON objects. A serving key signs
`H(tag, NETWORK_ID, keccak256(JCS(body)))`, where JCS is RFC 8785's
canonical JSON, and the signature is checked under ZIP-215. The tags are
`6529.AI.ProviderDoc.v1`, `6529.AI.Offer.v1` and `6529.AI.Receipt.v1`.
Bodies hold strings, booleans, arrays, objects and integers up to
2^53 - 1. On the wire each one is `{"body", "key", "sig"}`, with the key
and the signature in `0x` hex. These stand in for 3.1's EIP-712 objects.
AiProviderDoc has no EIP-712 type yet, and AiOffer's fields name a
principal, a key index and a registry model ID, which need the chain.

**Model IDs.** A model's ID is 32 bytes, made one of two ways:
- **A registry model's** ID is its manifest's SHA-256: the
  `manifestSha256` of the interim registry's index (3.2). Every provider
  that serves a model from an index that lists the same manifest offers
  the same ID, whatever its own catalog says. The SHA-256 stands in for
  the chain's `modelId` because the chain derives that ID from it
  (`DerivedId(manifestSha256, 0, 0x1201)`, 3.1). The manifest's CID is
  the raw block of the same SHA-256, so it adds nothing, and its
  variable length doesn't fit a 32-byte ID, an offer's shard or
  `<name>@<8 hex>`. A manifest pins every file by SHA-256, so other files
  make another ID.
- **A catalog model's** ID is
  `keccak256(JCS({"engine", "files", "id", "upstream"}))` of the
  provider's catalog entry. The files are `{"bytes", "name", "sha256"}`,
  sorted by name, and `upstream` is the model's name at its upstream, or
  null. Two providers get the same ID when their catalogs name the same
  files under the same name.

Nothing on the wire says which way an ID was made, and nothing checks
that a provider runs the files its ID names. Two indexes can list one
manifest under two names; it is then one model with both names, shown
under the name most of its providers give. A requester names a model in
one of four ways, and each route looks only among models of its
modality:
- `<name>@<first 8 hex of the ID>`, by any of its names;
- the whole ID in hex, with or without `0x`;
- a registry manifest's CID;
- the name alone, which means the ID of that name that the most
  providers offer.

**The provider document** holds:
- `version`, its signing time in Unix milliseconds, and `expires`, at
  most 30 minutes later;
- `grant`, the account's authorization: `account`, `networkId`,
  `authVersion`, every key it lists, and the wallet's signature. The
  keys' proofs of possession stay out, since the document's own
  signature, made for this network, proves its key;
- `peer`, and `addrs`, at most 16 multiaddrs without `/p2p`. On `tor`
  and `both` (4.2) the first is its onion service's address,
  `/onion3/<address>:4529`, and on `tor` it is the only one. A
  document gives at most one onion address, of version 3, whose checksum
  holds, with nothing after the port;
- `offers`: `inference` while it offers models, then each of `vm`,
  `hosting`, `ipfs` and `internet-access` that it makes on the network
  now, each named once;
- `ipfsAddrs`, while `offers` names `ipfs`: at most 16 multiaddrs where
  its Kubo takes connections, each ending in `/p2p/` and Kubo's own peer
  ID. They are the addresses Kubo announces, or else the direct
  addresses among `addrs` with Kubo's swarm port. A computer that fetches
  a registry file has its own Kubo dial them (3.2): the public ones
  unless `dial_private_addrs` (below), and none on `tor` without
  `allow_direct`. On `tor` a document gives none: Kubo takes connections
  directly, and its address is the computer's. The field is left out
  when empty;
- `isolation`, while `offers` names `vm` or `hosting`: the sandbox each
  of those offers runs its sessions in, by offer name. The numbers are an
  offer's `isolation` (3.4): `{"vm": 2}` for gVisor, `{"vm": 3,
  "hosting": 3}` for a Mac's VMs. A computer refuses a document whose
  `isolation` names another offer, an offer the document doesn't name, or
  a number outside 1 to 6. The field is left out when empty, so a computer
  that doesn't know it still takes a document without it; one that
  doesn't know it refuses a document that has it;
- `models`, at most 64, each `{name, modelId, class}` with `class`
  `float` or `upstream`;
- `upstreams`, the hosts it passes inference to, `requireAccount`, and
  `software`.

It is at most 16,384 bytes. A computer keeps a document when:
1. the serving key's signature checks for this network;
2. the authorization's `networkId` is this computer's NETWORK_ID, it
   lists at most 64 keys, none twice, the signing key among them, and
   its wallet signature recovers to its account over 2.4's typed data;
3. it was signed at most 5 minutes ahead of the computer's clock, and
   hasn't expired;
4. its version is higher than the one held from the key, by a minute or
   more unless it carries a newer authorization;
5. the authorization that counts for the account under 2.4 still lists
   its key, including when two signed lists have the same version.

A document with a winning authorization drops the documents held from keys
it no longer lists, with their offers. No status, bond or posted
SERVING_GRANT is checked. A computer holds at most 4,096 documents.

**The providers list.** The list stands in for the chain's provider
records (3.3). Its entries come from sources, each an
`ai_net::ProviderSource`: `providers` in `[network]`, the providers the
page adds, and the chain's records once a source reads them, which is
not built. Each entry is a contact of 1 to 3 multiaddrs of at most 64
bytes each, and, when known, `account`: the wallet address its
documents must carry. In the config an entry is one contact address, or
a table with `contact` and `account`. A contact address that ends in
`/p2p/<peer ID>` names the only peer taken. Without one, whichever peer
answers at the address is the provider: an onion address proves its
service's key, and libp2p's handshake gives the peer ID. A direct
address proves nothing of who answers there. A computer that only serves
needs no list.

The list puts the sources' entries together in turn, the config's
first, each identical entry once, at most 256 in all. The page removes
an entry on this computer by its key: the peer ID its contact names, or
else its contact addresses joined by spaces. A source that can't be read
keeps its last entries on the list, and its problem shows on the page.
A source's entry whose contact fails the checks above is left out, and
the source's problem says how many. The list changes while the network
runs. An entry that stays keeps its connection and its document. A
provider that leaves loses its document and offers, so no new request
goes to it, and a request to it under way goes on to its end. Its
connections stay, since it can use them to reach this computer. An
entry that comes back takes the peer it had, and its document is asked
for at once. A new entry is dialed at once. A dial to a listed provider
takes a new local port.

**Dialing a provider.** A computer dials a listed provider at its
contact addresses, whatever they are, when it has no connection to it.
It never dials the `addrs` of a document, nor a peer its list doesn't
name: a session, a hold or an egress call to an unlisted provider fails
with no dial. It has its Kubo dial the `ipfsAddrs` of the documents it
holds, the public ones only. A public address is an IPv4 or IPv6
address outside the loopback, private, link-local, shared,
unique-local, documentation, benchmarking, multicast and other ranges
reserved from the internet. A name, such as `/dns4/...`, counts as not
public, since it can resolve to any address. With
`dial_private_addrs = true` in `[network]` Kubo gets every address, for
computers that reach each other on a private network. `[registry] peers`
are dialed whatever they are.

**A standing offer** holds `account`, `peer`, `model`, `modelId`,
`class`, `modality`, `maxContext`, `maxConcurrent`, `ttftP95Ms`,
`tokensPerSec`, `requireAccount`, `issued` and `validUntil`. `modality`
is `chat`, `embeddings`, `image` or `speech-to-text`, the service's own
names, and says which routes the model answers: a chat model answers
chat and completions, and each other modality its one route.
`ttftP95Ms` and `tokensPerSec` are the provider's own figures over its
last 100 requests, 0 before any; for a reply that comes whole,
`ttftP95Ms` measures the time to its start. It is at most 2,048 bytes.
A computer keeps it when:
1. its signature checks, it names one of the four modalities, and it was
   signed at most 5 minutes ahead and counts for at most 30 minutes;
2. the document held from its key names the same account and peer, and
   lists the model;
3. it is 5 minutes or more newer than the offer held for that key and
   model, or that one expired.

**Signing.** A provider signs its document and its offers when it
starts serving, when its models, addresses or authorization change, and
every 5 minutes, and keeps the newest for `/6529/ai/1/docs`. Each counts
for 15 minutes. Nothing is sent to anyone unasked. When the account signs
a newer authorization on another computer, a provider takes it from that
computer's document if it lists the provider's key. A computer fetches
that document only when its `providers` lists that computer, so a
computer added on another computer lists it there to learn that it is
authorized to serve.

**Fetching documents.** A requester asks each listed provider on
`/6529/ai/1/docs` for its document once identify names the network on a
new connection, and again every 5 minutes. A provider that served none
is asked again within 30 seconds. The request is `{"version": 1}`, and
the answer `{"doc", "offers"}`: the provider's newest document, or null
while it serves nothing, and the unexpired offers its key signed, at
most 256 KiB in all. A provider answers with its own document only,
never one it holds from another, and answers one peer at most once a
second. The requester keeps the document when:
1. it names the peer that answered;
2. it passes the checks above;
3. its account is the entry's, when the entry names one;
4. with the chain, one of the record's active serving keys signed it
   (3.3). Without the chain no entry has keys, and this step is skipped.

It refuses the whole answer, offers and all, when the document fails.
It keeps the offers that the document's key signed and that pass a
standing offer's checks above. A provider that answers with no document
loses the document held from it.

**Frames.** Each frame on every protocol here is a 4-byte big-endian
length, then JSON. The inference stream's frames are 4.3's, named by a
`frame` field, and two more, `reply` and `data`, which 4.3 lacks. The
stream runs on one of three protocols:
- `/6529/ai/1/infer`, as 0.1.0-rc.9.1 and earlier speak it;
- `/6529/ai/2/infer`, where `open` carries `version` 2 and the frames
  for typed receipts and vouchers run too (below);
- `/6529/ai/3/infer`, where `open` carries `version` 3 and the typed
  receipt also carries the serving key's ML-DSA-65 signature (below).

The frames:

| Frame | Fields |
| --- | --- |
| `open` | `version`, `requestId`, `modelId`, `route`, `request` (the OpenAI request, at most 1 MiB as JSON), `saltIn`, `saltOut`, `requester` when it proves an account. From version 2, `voucher`, the opening voucher, when it opens a tab. On version 3, `pqKey` (below) |
| `accepted` | `queue`, the requests the provider runs now, and `key`, the serving key that serves |
| `refused` | `code`: `policy`, `capacity`, `context`, `model`, `offer`, or `payment` for an opening voucher that doesn't check, from version 2; and `reason`. `context` also refuses `n` or `best_of` above 1 on a route that streams |
| `tokens` | `from`, `count`, `text`, `reasoning`, and `tools`, the tool-call deltas as the engine streamed them in `delta.tool_calls`. The engines' OpenAI streams carry text, not token IDs |
| `reply` | `status`, `contentType` and `bytes`: a whole reply's HTTP status, content type and size, at most 64 MiB, whose bytes follow in `data` frames |
| `data` | `from`, the offset of its first byte, and `data`, at most 128 KiB in base64 |
| `final` | `usage`, `finish` and `receipt` |
| `cancel` | `reason` |
| `voucher` | From version 2, from the requester: `voucher` |
| `receipt` | On `/6529/ai/2/infer` and `/6529/ai/3/infer`, right after `final`: `receipt`, the typed receipt's CE and signature, `{"ce", "sig"}` in `0x` hex. On `/6529/ai/3/infer` also `pq`, `{"alg", "sig", "binding"}` (below) |
| `ack` | From version 2, from a requester whose `open` carried a voucher: `voucher`, whose `lastReceipt` is the typed receipt's digest |

`route` is the OpenAI path under `/v1/`: `chat/completions`,
`completions`, `embeddings`, `images/generations` or
`audio/transcriptions`, and `chat/completions` when left out. A
provider refuses with `model` a route its offer's modality doesn't
answer. The routes run so:
- **Chat and completions stream.** The provider sends `tokens` every
  50 ms, or once 16 pieces of its engine's text or tool calls wait. The
  engine gets the request with the provider's own name for the model,
  with `stream` and `stream_options.include_usage` on, and without
  `x6529`.
- **Embeddings and images come whole.** The engine gets the request
  without `stream`. Its reply goes back as `reply` and `data` frames,
  then `final`.
- **A transcription's request** holds the form's fields other than the
  file, each a string, or a list of strings for a field the form
  repeats. Its `file` is `{name, contentType, bytes, sha256}`: the audio,
  at most 25 MiB. After `accepted` the requester sends the audio as
  `data` frames, within 2 minutes and at most 30 s apart. The provider
  cancels when it takes longer or its SHA-256 differs. The
  provider then builds the engine's form as its own API would, and its
  reply comes whole.
- **An engine's reply other than HTTP 2xx** comes whole on any route, in
  place of `tokens`, with its status.

The requester cancels a stream whose `accepted` names another key than
the offer's. It also cancels one that sends `tokens` on a route whose
reply comes whole, or `reply` with HTTP 2xx on a route that streams.

**The receipt** holds `requestId`, `modelId`, `route`, the provider's
`account` and `peer`, `usage`, `finish`, and `started` and `ended` in
Unix milliseconds. It commits to the request with
`input = keccak256(saltIn || JCS(request))`, so a transcription's
commits to its audio by the SHA-256 in `file`. It commits to a streamed
reply with `output = keccak256(saltOut || text || 0x00 || reasoning)`,
followed by `|| 0x00 || JCS(tools)` when the reply holds tool-call
deltas, `tools` being every delta in the order sent. It commits to a
whole reply with `output = keccak256(saltOut || 0xff || body)`; no UTF-8
text starts with the byte 0xff, so the two forms never meet. The
requester checks the signature, the key, the route and both commitments
against what it sent
and received, and logs a mismatch. It gives the receipts to its caller in
the `x6529` object (2.2). Nothing collects, posts or audits them.

**Typed receipts.** A requester opens `/6529/ai/2/infer` to a provider
whose identify lists it, and `/6529/ai/1/infer` to any other. On
`/6529/ai/2/infer` the provider's serving key signs 5.1's AiReceipt
after `final` and sends it in `receipt`. It fills in the fields so:
- `provider` and `keyIndex`: the account of the provider's document,
  and the key's place in the authorization the document carries, in
  place of the chain's ServingKey records;
- `hour` and `index`: the hour at signing and the next place in the
  key's hour book, written to disk with the whole receipt before it
  goes out;
- `channelId` and `prevReceipt`: the opening voucher's tab and the
  tab's last receipt, or zero when `open` carried no voucher;
- `class`: 1 for float, 3 for upstream;
- `engineBuild`: SHA-256 of the program and version, a newline and the
  model's name on the provider, such as `6529-ai/0.1.0-rc.10`, whose
  release pins each engine's build;
- `decodeMode`, `temperatureMilli`, `seed` and `samplerHash`: from the
  request, as 5.2 says;
- the commitments: 5.2's byte forms. `requestCommit` and `inputCommit`
  hash the request's RFC 8785 canonical JSON as the provider got it,
  each number written as ECMAScript writes it. `outputCommit` hashes the
  reply's bytes: `text || 0x00 || reasoning`, with `|| 0x00 || JCS(tools)`
  in the same form when the reply holds tool calls, or `0xff || body` for
  a whole reply. The JSON receipt's own commitments refuse fractional
  numbers in that form and fall back to plain JSON, as 0.1.0-rc.9.1
  peers do; the typed receipt doesn't;
- `nIn`: the engine's count of prompt tokens. `nOut`: the `count`s of
  the `tokens` frames added up, or the engine's count for a whole reply;
- prices, `charge` and `cumulative`: 0, since offers carry no price;
- `startedAt`, `ttftMs` and `durationMs`: when the engine got the
  request, the time to its first piece, and the time to its end.

The requester checks the signature against the offer's serving key, and
each field it can against what it sent and got:
- the account and key place against the document;
- the request, the model and class, and the sampler fields;
- the reply's bytes, and `nOut` against the counts it saw;
- `nIn` against `final`, and at most the request's bytes, its upload's
  and 4,096;
- the finish reason;
- the times and hour against its own clock, 5 minutes either way;
- the money fields against its tab, or that all are zero without one.

It keeps a receipt that passes in `receipts/held.jsonl` in the data
folder, up to 100,000 and for 30 days, and only then, on a tab,
acknowledges it with `ack`. One that doesn't pass, or that the file
can't take, is logged and recorded as `unchecked`, and the reply reaches
the caller as before. A
request a provider on `/6529/ai/1/infer` served is recorded as `without`
a typed receipt, with the provider's identify agent, such as
`6529-ai/0.1.0-rc.9.1`. The requester waits 10 s for `receipt`, and a
provider whose stream has a tab 10 s for `ack`.

**ML-DSA-65 beside Ed25519.** Each serving key has an ML-DSA-65 key
(FIPS 204). Its 32-byte seed is `keccak256` of
`TAG("6529.AI.ServingKey.MlDsa65Seed.v1")` and the serving key's 32-byte
secret, so the same serving key always gives the same ML-DSA key.
The two keys bind each other: each signs
`H("6529.AI.PqKeyBinding.v1", servingKey, keccak256(pqPublicKey))`. A
key's ID is `keccak256` of its 1,952-byte public key. A requester opens
`/6529/ai/3/infer` to a provider whose identify lists it, `/6529/ai/2/infer`
to one that lists only that, and `/6529/ai/1/infer` to any other. On
`/6529/ai/3/infer` the ML-DSA key signs the typed receipt's 32-byte
`receiptDigest`, the digest the Ed25519 signature covers, with pure
ML-DSA and an empty context string. `receipt` carries it as `pq`:
`alg` is `ml-dsa-65`, `sig` the 3,309-byte signature in standard base64,
and `binding` is `{"alg", "key", "edSig", "pqSig"}`: the public key and
the ML-DSA signature in base64, the Ed25519 signature in `0x` hex. A
requester that holds a binding for the provider's serving key names its
key's ID in `open` as `pqKey`, and the provider then leaves `binding`
out. The
requester checks the binding and keeps it in `receipts/held.jsonl`,
after its receipts go too, for up to 4,096 serving keys: past that, the
one a receipt used longest ago goes. From then on it refuses another
ML-DSA key for that serving key. It checks the ML-DSA
signature after the Ed25519 one. A receipt is recorded as `unchecked`
when its `pq` doesn't check, or when it has none on `/6529/ai/3/infer`
or from a serving key whose binding the requester holds. Any other
receipt without `pq`, from a provider on `/6529/ai/2/infer`, is kept
with Ed25519 alone, and the page lists it as such. The AiReceipt's fields, CE and digest are the same on
every version, and the chain's part B reads the Ed25519 signature alone.

**Hourly leaves and paths.** Each serving key keeps an hour book in
`receipts/hours/` in the data folder, which holds its signed receipts and
no prompt or reply, for 37 days. Once an hour ends the provider signs
3.6's AiHourLeaf over it, checking each minute, after a restart too. A
book opened from disk only to answer a path, of a key other than the one
it serves with, signs nothing. From 10 minutes after a
receipt's hour ends, the requester asks the provider for the receipt's
path on `/6529/ai/1/receipt`, and again 15 minutes after a try that got
no answer. It records what the answer shows:
- `included`: the path checks;
- `missing`: the key's signed leaf leaves the receipt out;
- `conflict`: the key signed two leaves for the hour;
- `refused`: a path that doesn't check;
- `expired`: no path 48 hours after the hour's end.

 The request is
`{"version", "key", "provider", "keyIndex", "hour", "digest"}`, the
receipt's own fields, which name the hour book. The answer is `path` with the
leaf, the index and the siblings, `unknown` with the leaf, `notYet`,
`noHour`, or `busy` past 16 answers a second to one peer. No chain holds
a leaf, so the leaf is the provider's own word, and nothing reads the
evidence.

**Vouchers.** A requester signs part A's AiVoucher (3.5) with its pay
key, `keys/pay.key` in the data folder, an Ed25519 key (keyType 2) made
on the computer. On the stream a voucher is `{"channelId",
"cumulative", "increase", "seq", "lastReceipt", "issuedAt", "keyType",
"key", "sig"}`, amounts as decimal strings. A tab stands in for a
channel: its ID is 32 random bytes the requester draws, which name no
channel on any chain, so nothing can redeem a voucher signed on it. The
requester runs a tab as 6.4 runs a channel, one stream at a time, and up
to 16 tabs with one serving key; a request past that carries no voucher.
It keeps a tab for the next request only once the typed receipt that
ended its last one passed. The provider takes an opening voucher only
once it has admitted the request and the voucher's signature checks
against the key it names. It binds a tab to the first pay key that signs
on it, checks each voucher as CHANNEL_CLAIM would, and keeps the highest,
in memory, for at most 4,096 tabs. Every voucher authorizes
0. No money moves.

**Paying on a chain channel.** With `[chain]` on, a provider can name
prices: `price_in_per_m` and `price_out_per_m` in `[network]`, in
$fake6529 per million tokens. Its offers then carry `priceInPerM` and
`priceOutPerM`, decimal strings of base units; a free offer leaves them
out, so it reads and hashes as before. A priced model is served only on
a channel of the chain (3.5):
- a requester whose wallet opened a channel to the provider's account
  pays on it. The tab's ID is the channel's, and its vouchers are signed
  for the chain's NETWORK_ID at the offer's prices, one stream at a
  time. Their totals carry over between requests and restarts. A
  voucher's `issuedAt` is the newest block time the requester's last
  status read gave, or "now" on its `[chain] clock` if earlier. The
  provider can then claim it from the next block on. Without a channel,
  a priced offer gets no voucher, and the provider refuses the request
  as `payment`. A provider that refuses the opening voucher as dated too
  late gets the request once more, 5 to 20 seconds later, once the
  chain's time has passed the voucher's date;
- the provider reads the channel's record at the head block the first
  time a voucher names it. It takes vouchers up to the deposit, under
  the channel's key, until `expiresAt`. The latest `issuedAt` it takes
  is 60 seconds past its view of the chain's time, or 60 real seconds
  on a fast chain clock. The provider keeps its best voucher and totals in
  `chain/channels.json`. If a write fails, it keeps the newest totals
  and best voucher in memory and retries the write. Until it saves them
  it refuses new paid requests as `payment` and takes no more vouchers
  on chain channels, including those in `ack`. It can finish work
  already covered by the credit it accepted. Receipt checks still apply.
  A failed save leaves deposits and balances alone. A requester gets
  advice to try again later, without details of the file. If the provider
  cannot read an existing file at startup, it leaves the file intact and
  pauses in the same way until the operator repairs the file and restarts
  the service. Without a data folder it cannot take paid vouchers.
  Free requests need no channel. A valid saved channel can
  still pay when the chain allows no new openings.
  While its wallet is unlocked, the provider sends
  CHANNEL_CLAIM once a minute has passed since the channel's last
  voucher, at most every 5 minutes, and within 2 hours of `settleAt`
  whatever the gap. It sends none before the chain's newest block has
  reached the best voucher's `issuedAt`;
- after each `ack` on a chain channel, the provider's wallet signs an
  AiChannelClose at the newest voucher's total, or at what was claimed
  when that is more, valid until `settleAt`. The provider claims that
  voucher, a credit window past what the receipts charged, and the chain
  refuses a close below what was claimed. It goes out as `close`, `{"channelId",
  "finalPaid", "validUntil", "sig"}`. The requester keeps the newest one
  whose signature recovers to the provider's account, and its wallet can
  send it as CHANNEL_CLOSE_COOP.

**A quote** is `{"version", "nonce", "modelId", "requester"}`, the last
two optional. The answer is the provider's standing offers, with the
requests it runs and the most it runs at once, or a refusal.

**Proving an account.** A requester proves its account only to a provider
whose offer says `requireAccount`, and only while `prove_account` is on,
as it is unless the config turns it off. The proof is the authorization
that lists one of the computer's serving keys, the key, and the key's
signature over this digest, with a quote's nonce in place of the request
ID:

`H("6529.AI.Requester.v1", NETWORK_ID, requestId, keccak256(provider's peer ID), keccak256(requester's peer ID))`

It holds for one request between two peers. A computer with no serving
key proves nothing.

**What a provider offers.** `offer` in `[network]` names the models to
offer: catalog or registry models from `[[serve]]`, registry models
served from the page, or `["*"]` for every model an engine here serves,
upstreams included. A model goes into the document and gets an offer
while its engine takes requests, under the modality its engine serves.
A registry model waits until the index can be read, since its ID comes
from it. The service checks every 15 seconds.

**Whom a provider serves.** Requests are free, so a provider's config
limits them:
- `deny_accounts` and `deny_peers` are refused, always;
- when `allow_accounts` or `allow_peers` lists anything, only those are
  served;
- with `require_account`, or a non-empty `allow_accounts`, only
  requesters that prove an account, or that `allow_peers` lists;
- `max_concurrent` (8 unless set) in all, `max_concurrent_each` (2) per
  requester, and `requests_per_minute` (30) per requester. A requester is
  its account when it proves one, else its peer;
- `checkpoint_mb_each` (8,192 unless set): the most checkpoint data, in
  MiB, that a requester's sessions keep on this computer;
- `session_uids` (`[1000]` unless set): the user and group IDs that a
  session from the network runs as. A start whose `process.uid` or
  `process.gid` isn't listed gets `failed` with `invalid_request`.

A refusal by the lists is `policy`, and by the limits `capacity`. The
session, hold and egress protocols apply the same lists and
`require_account`, and count their calls against the same limits, apart
from inference's requests.

**Calls on the session, hold and egress protocols.** A computer opens
one stream per call. The request is `{"version", "nonce", "call",
"requester", "sessions"}`: version 1, 32 random bytes in `nonce`, the
call, the requester's proof of its account when the provider's document
says `requireAccount`, and on `/session` the session proofs below. The
account proof signs the nonce in place of a request ID, so it holds for
one call between two peers. A request on `/session` or `/egress` is at most 1,040 KiB, room
for a body of 1 MiB, and one on `/hold` at most 64 KiB. On `/session`
and `/egress` the answer is one frame, of at most 32 MiB, named by
`answer`:

| Answer | Fields |
| --- | --- |
| `done` | `result`: what the call returned |
| `open` | None. From here the stream carries the bytes of a TCP connection |
| `refused` | `code`: `policy`, `capacity` or `offer`; and `reason` |
| `failed` | `code` and `message`; and `status`, the proxy's HTTP status, for a connection through the egress tunnel |

A provider refuses with `offer` a call for an offer its document doesn't
name now.

**Sessions on the network.** A call on `/6529/ai/1/session` names an
`op`: `start`, `list`, `get`, `exec`, `checkpoint`, `suspend`, `stop`,
`forget` or `port`. Each but `list` and `port` is a call of the local
API's session routes (2.4): `start` and `exec` carry that route's body in
`request`, and `result` is the route's answer. `start` needs the
`hosting` offer for a `service` session, and the `vm` offer otherwise.
- **The session's secret.** Each session has its own secret: 32 random
  bytes that the requester draws for a new `start` and keeps. The secret
  is the Ed25519 secret key of the session key. A `start` carries the
  key's public half and never the secret. The provider names the session
  `n-` followed by the first 32 hex digits of
  `H("6529.AI.Session.v1", key, account)`, with the key as a `bytes32`
  and the account as an `address`. `account` is the account the start
  proved, or the zero address when it proved none. The provider keeps
  the ID, and nothing else of the key.
- **Checkpoints' keys.** A `start`'s `request` also carries
  `checkpointKey`, `0x` and 64 hex digits:

  `checkpointKey = H("6529.AI.CheckpointKey.v1", secret)`

  with the secret as a `bytes32`. The provider takes it out of the
  request, holds it in memory while the session runs, and refuses a
  start without it with `invalid_request`. Each checkpoint of the
  session has its own key, from that one and the tar's SHA-256:

  `fileKey = H("6529.AI.CheckpointFile.v1", checkpointKey, sha256)`

  13.7 says how a checkpoint is encrypted with it. The requester keeps
  the `fileKey` of every checkpoint an answer names, from a
  `checkpoint`, `suspend`, `get`, `stop` or `list`, in its data folder
  by SHA-256, at most 4,096 of them. It keeps them after the session's
  secret goes. When a `start`'s `restoreFrom` names a SHA-256 and no
  `key`, it adds the `fileKey` it holds for it as `restoreFrom.key`. A
  provider that restores a checkpoint learns that checkpoint's key and
  no other.
- **Session proofs.** `sessions` in the request holds one `{key, sig}`
  for each session the call names, in order. A new `start` names the
  session its key makes; `list` names those in its `ids`, at most 256;
  every other call names its `id`. `sig` is the session key's signature
  over this digest:

  `H("6529.AI.SessionCall.v1", NETWORK_ID, nonce, keccak256(provider's peer ID), keccak256(requester's peer ID), keccak256(JCS(call)))`

  The provider checks each signature, and that its key makes the ID named,
  with the account the request proves or with the zero address. A call on
  a session without such a proof, a `start` that names an ID among them,
  gets `failed` with `not_found`, as a call on a session that doesn't
  exist does. A new `start` without one proof that checks, and a `list`
  without a proof for each ID, get `failed` with `invalid_request`.
  `list` returns those of the sessions it names that run or are
  suspended, and leaves out the rest.
- **Why a proof can't be replayed.** Libp2p's Noise handshake proves
  both peer IDs on every connection, and the digest names both. A proof
  sent by another peer, or after the requester starts again under a new
  peer ID, doesn't check. It signs the call and its nonce, so it opens
  no other call or session. The provider keeps no list of nonces: the
  same peer can send the same request twice, and it runs twice. Only the
  holder of that peer's key can, and a requester that offers nothing
  keeps its peer key in memory only.
- **Proving an account.** A requester proves its account on this
  protocol only when the provider's document says `requireAccount`, as on
  the others. A session whose `start` proved an account is tied to it: its
  ID names the account, so a call reaches the session only with a proof of
  that account as well as the session proof. A provider that stops asking
  for accounts leaves such sessions out of reach until it asks again.
- **After the requester starts again.** A requester keeps each secret in
  its data folder, so it reaches its sessions after the service starts
  again under a new peer ID. It drops a secret once a `stop` or a
  `forget` of the session succeeds, or when a new `start` is refused,
  fails, or never reaches the provider. It also drops one when a `list`
  from the provider leaves the session out 20 minutes or more after the
  `start`; a `start` takes up to 15.
- **Ports.** `port` names a session and a port. The provider connects to
  the session's own address on its link to the host, at that port,
  answers `open`, and the stream carries the connection. A requester has
  at most 32 such streams open at once on one provider. They count
  against `requests_per_minute` as they open, and against no limit on
  requests at once.

**Proofs of holding on the network.** The call on `/6529/ai/1/hold` is
`{"challenge", "nodes"}`: 1.4's challenge, of 1 to 64 blocks within at
most 5 minutes, and whether to send the DAG's nodes. The provider lists
the DAG and reads the blocks from its own store, never from the network,
and sends frames named by `frame`:
1. `block`, `{cid, data}` with the bytes in base64, for each block the
   seed chose, in order;
2. `answered`, with the number of blocks;
3. with `nodes`, `nodes` frames holding the DAG's dag-pb nodes it read,
   then `end`, whose `complete` is false when the nodes passed 64 MiB and
   some were left out.

A provider that can't answer sends `failed` with a reason, and its lists
and limits send `refused`. The requester draws the seed at random,
counts the time from sending the challenge to `answered`, and checks the
answer as 1.4 says. The check needs the DAG's walk order, which the dag-pb
nodes give. A requester that hasn't checked the root before asks for the
nodes; it checks each one against its CID as it walks, so the provider
can't change the order. It keeps the order of the last 16 roots it
checked, of up to 100,000 blocks each. The nodes come after the answer,
so their time isn't counted, and the provider learns the seed no sooner
than with a requester that had the order already. The answer then fails
when it fails 1.4's checks, when it is late, and when the provider sent
`complete` nodes that leave out a node the walk needs. A DAG whose nodes
passed 64 MiB, or that the walk can't read, is not checked.

**The egress tunnel.** A VM host sends these calls on
`/6529/ai/1/egress` for a session whose policy names the provider's peer
ID in `egress_provider`:
1. `open`, with the session's ID and policy, when the session starts.
   The provider's proxy lets the client `net-<tag>-<session>` use it
   under that policy, where the tag is the VM host's, from its peer ID,
   and records go to that client's file. The VM host sends the policy's
   allowlist, denylist, requests a minute and bytes a day. The far proxy
   keeps no bodies, reads no TLS, and never sends the session on to a
   third proxy.
2. `connect`, with a host and a port, for each connection the VM host's
   proxy would make. The far proxy checks its own policy, then the
   session's, resolves the name, checks each address, connects from its
   own address, and answers `open`. It records the connection as it
   records a `CONNECT`. A refusal or a failure comes back as `failed`
   with the proxy's HTTP status. A client the proxy no longer knows, as
   after its offer started again, gets status 410, and the VM host opens
   the tunnel again, once.
3. `close`, when the session ends. The proxy ends the client's access
   and answers with the head of its records, which the VM host keeps in
   the session's record under `egress_provider`.

`open` and `close` count against the provider's limits on requests at
once and a minute, and `connect` against none of them: the session's own
policy bounds it. One VM host has at most 64 tunnels and 256 connections
open at once on one provider.

**What waits for the chain:**
- reading the providers from their records, and documents stored on
  IPFS;
- the record's ACTIVE status, its bond and its keys;
- prices, channels, vouchers that move money, tickets and providers'
  free quotas;
- requests for bids and sealed offers;
- first-contact proofs that read TDH, NIC or balances, and stamps;
- anchored hourly leaves, challenges, verdicts, receipts on chain and
  audits;
- standing offers with limits and prices for the VM, hosting, IPFS and
  internet access offers, receipts for sessions, and the serving key's
  signature on proofs of holding and egress records.

Tor and onion services (4.2) need no chain, and are built.

## 5. Receipts and audits

Partly built, on the network without the chain (4.6): providers sign
typed receipts and hourly leaves, and requesters check and keep the
receipts and their paths to the leaves. Anchors, draws, canaries,
challenges and verdicts need the chain, and are not built.

### 5.1 The receipt

Partly built: the network signs and checks AiReceipt as below, filled in
as 4.6 says. `networkId` sits in the typed data after `provider`, and
not in the CE: whoever checks a signature fills in the NETWORK_ID of
its network.

```text
AiReceipt(uint16 v,bytes32 provider,bytes32 networkId,uint16 keyIndex,uint32 hour,uint32 index,
  bytes32 channelId,bytes32 requestId,bytes32 prevReceipt,bytes32 modelId,uint8 class,
  bytes32 engineBuild,uint8 decodeMode,uint32 temperatureMilli,uint64 seed,
  bytes32 samplerHash,bytes32 requestCommit,bytes32 inputCommit,bytes32 outputCommit,
  uint32 nIn,uint32 nOut,uint128 priceInPerM,uint128 priceOutPerM,uint128 charge,
  uint128 cumulative,uint64 startedAt,uint32 ttftMs,uint32 durationMs,
  uint8 finish)
```

| Field | Meaning |
| --- | --- |
| `keyIndex` | The serving key |
| `hour` | The hour in which the receipt is signed, at `Final`, so a stream that crosses an hour lands in the hour it ends. `startedAt` keeps the start time |
| `index` | Its place in that key's hourly tree, `0..count-1`, assigned at signing and written to disk first, as a validator's signer records are |
| `channelId`, `prevReceipt` | The channel and the previous receipt in it: a hash chain per channel. Zero for tickets and free-quota tokens |
| `class` | 1 FLOAT, 2 PROVED, 3 UPSTREAM. The TEE label lives in the provider document |
| `engineBuild` | SHA-256 of the engine name, version, build flags and the adapter's version |
| `decodeMode`, `temperatureMilli`, `seed`, `samplerHash` | 0 greedy, 1 sampled; the seed; a hash of the other sampler settings (top-p, top-k, penalties) |
| `requestCommit`, `inputCommit`, `outputCommit` | Section 5.2 |
| `charge`, `cumulative` | This request's price and the channel's charged total after it |
| `finish` | 1 stop, 2 length, 3 cancel, 4 refused, 5 error, 6 payment |

Signed by the serving key: about 470 bytes, 534 with the signature [D].
No receipt says whether the requester consents to audits. For
images and speech, `outputCommit` commits to the output bytes' SHA-256 and,
for images, a perceptual hash.

### 5.2 Commitments

Partly built: `requestCommit` as below, and the upstream class's byte
forms for every class, since no engine on the network shows token IDs
(4.6). The salts are 32 random bytes for each request: the client keeps
no channel secret yet. `samplerHash` is
`H("6529.AI.SamplerHash.v1", keccak256(JCS(settings)))`, with `settings`
the request's `frequency_penalty`, `logit_bias`, `min_p`,
`presence_penalty`, `repeat_penalty`, `top_k`, `top_p` and `typical_p`
that it gives. `decodeMode` is 0 at a temperature of 0, and the
temperature is 1 when the request leaves it out. Not built: the token
forms.

- `inputCommit = H("6529.AI.InputCommit.v1", saltIn, nIn, keccak256(input tokens as 32-bit big-endian words))`.
  The input tokens are the model's actual input: the request rendered
  through the manifest's chat template and tokenizer.
- `outputCommit = H("6529.AI.OutputCommit.v1", saltOut, nOut, keccak256(output tokens))`.
- `requestCommit = H("6529.AI.RequestCommit.v1", saltIn, keccak256(the request's RFC 8785 canonical JSON, without x6529))`.
  It binds the settings the tokens don't show: tools, stop sequences,
  response format.
- **Salts:** `saltIn = H("6529.AI.Salt.v1", channelSecret, requestId, 0)` and
  `saltOut` the same with 1. `channelSecret` is 32 random bytes the
  requester's client keeps per channel. Salts go to the provider in `Open`,
  so nobody else can test a guessed prompt against a receipt.
- **The upstream class commits to bytes.** The upstream shows no token
  IDs. So `inputCommit` hashes the request's canonical JSON as the client
  sent it, and `outputCommit` the reply's UTF-8 bytes. `nIn` and `nOut`
  are the upstream's own usage counts. `engineBuild` hashes the upstream's
  name, model name and API version. The client checks both against what
  it sent and received; it can't see what the provider sent upstream, or
  check the counts.

### 5.3 The life of a receipt

Partly built, on the network without the chain (4.6):
- step 1's checks that need no chain, with the price at 0, and the
  tab's chain of receipts in place of a channel's;
- step 2's `Ack`;
- step 3's leaf, with no batch or root posted;
- step 4 against the provider's signed leaf, with no anchored root, from
  10 minutes to 48 hours after the hour's end.

Not built: the tokenization checks, pausing a channel, anchors,
challenges, and step 6.

1. **On `Final`, the requester's client checks:**
   - the signature and key, from chain state;
   - the model and class it asked for;
   - that its own rendering and tokenization of the request equals the
     committed input;
   - that the output tokens it received equal the committed output (for
     the upstream class, the request and reply bytes, 5.2);
   - that the price equals the offer's, and the serving key is the
     channel's;
   - that `charge` and `cumulative` add up;
   - that `prevReceipt` chains to receipts it accepted. With several
     streams open, it checks this when they end (4.3).

   On any failure the client sends no `Ack`, pauses the channel, and keeps
   the evidence for a dispute.
2. **Ack:** the next voucher names the receipt in `lastReceipt`. Neither
   side can later deny it.
3. **The hour closes** (3.6): leaf, batch, root.
4. **Inclusion:** between 24 and 48 hours after the hour's end, the client
   fetches the receipt's path to its leaf over `/receipt` and checks it
   against an anchored root. The window allows for own anchors, which come
   up to 24 hours late. If the provider doesn't give a path, the client
   files an INCLUSION challenge for one of the missing receipts.
5. **Keeping:** the provider keeps receipts, but no tokens, for
   `CHALLENGE_WINDOW` plus 30 days. The client keeps receipts as long as the
   user keeps the conversation, and the tokens of consented receipts until
   their draw is settled (5.4).
6. **Reveal, if the requester wants:** for provenance, the requester
   publishes the receipt with the prompt, reply and salts, and can anchor
   its digest in namespace 2. Anyone can then check it against the
   provider's root.

### 5.4 Draws and replays of consented receipts

Not built: this needs the chain.

Audits check a few requests, picked by chain randomness after delivery,
to keep providers honest; nothing checks every request.

**Consent stays on the requester's computer.** A requester turns audit
consent on per channel in its client. Nothing in the request, the stream
or the receipt shows it, so a provider can't serve consenting requesters
honestly and cheat the rest.

Timeline for hour `h` (`T` is the hour's end):

| When | What |
| --- | --- |
| During the hour | Receipts are signed; clients with consent on keep the tokens of that channel's receipts |
| T + 5 min | Leaves gossiped |
| T + 20 min | Batch roots fixed (`W(h)`) |
| By T + 44 min, at most T + 1 h | `seed_h` final (`SEED_READY`) |
| T + 1 h | Each consenting client checks each consented receipt of hour `h` for a draw, and sends each drawn one to its auditor (below) |
| T + 1 h to T + 25 h | The auditor checks the commitments, replays with `intref` (proved) or the float engine (float), and publishes a signed AiReplayReport in the providers wave and on gossip, anchoring a daily root of its reports in namespace 2 |
| On a proved-class mismatch | The auditor files AUDIT_CHALLENGE (PROOF) with its own deposit (5.7) |

**The draw at T + 1 h.** A consented receipt is drawn if
`H(AuditDraw, seed_h, receiptDigest)` falls under `AUDIT_CONSENT_RATE`
(1%). For each drawn one the client finds the auditor (`AuditorDraw`) and
sends the tokens and salts, sealed to the auditor's key, over `/audit`. A
client that is offline sends them when it returns, within `REPLAY_WINDOW`
(24 h). Undrawn tokens are deleted.

A consenting requester's prompt and reply go to one auditor, drawn by chain
randomness, and to a panel only if that auditor finds a mismatch. The client
says so when the user turns consent on.

### 5.5 Canaries

Not built: this needs the chain.

Traffic without consent can't be drawn without showing someone its
prompt. So auditors send canaries:
- **Their own prompts,** written to look like ordinary traffic, sent over
  Tor at the offer's price. On $fake6529 they go with blind free-quota
  tokens to providers that give a free quota, and to other providers
  through channels from fresh principals within the 50 $fake6529 cap.
  Once payment is in $6529 they come from payer deposits that also fund
  ordinary traffic (gateways' and auditors' own), so the money doesn't
  point to an auditor.
- **Targets come from the auditor's own randomness,** committed each UTC day
  as a hash anchored in namespace 2 and revealed after the day. A provider
  that proposes blocks can't steer them, and the reveal shows the auditor
  chose fairly.
- **Every canary is replayed; only failed ones are revealed.** For each
  canary the auditor keeps `H("6529.AI.CanaryCommit.v1", receiptDigest,
  canarySalt)` with a fresh random salt. Once a UTC day it anchors in
  namespace 2 a single root over that day's commitments, with no list. A
  provider can't match a passed canary to its own receipts, and the anchor
  shows only that the auditor sent some canaries that day. A failed one is
  revealed after 7 days (prompt, reply, salts, receipt), so anyone can
  re-run it. The channel or deposit that paid for it is then retired,
  since the reveal shows the provider who paid. A proved-class mismatch becomes a
  challenge; a float-class one, a replay report that counts toward 3.8's
  three-auditor rule.
- **Pay** comes from the audit pool as a daily lump per auditor, set by
  decision, never per canary, so pay reveals no timing.
- **The test that matters:** on the open network's devnet (11.3) a
  provider is given 1,000 or more canaries mixed with ordinary requests,
  and every earlier reveal, and tries to pick them out. It must do no
  better than an AUC of 0.55. A provider that can spot canaries can cheat
  everyone else, so this is an arms race, said plainly.

### 5.6 Floating-point nondeterminism

Not built: this needs the chain.

**Why it matters.** The same prompt on the same engine can give different
tokens: the result of a GPU kernel depends on the batch size, which depends
on load. On Qwen3-235B at temperature zero, 1,000 runs gave 80 different
completions; batch-invariant kernels gave one [C]. Deterministic modes
exist (vLLM's `VLLM_BATCH_INVARIANT=1`, beta; SGLang's
`--enable-deterministic-inference`, 24-55% slower [C]) but hold only on the
same hardware and stack.

**How the spec handles it: two classes, and only one can be slashed.**

| | Proved class | Float class |
| --- | --- | --- |
| The provider serves | The registry's integer model, exactly, with `intref`: integer arithmetic in a fixed order, greedy. Integer weights with power-of-two scales gave byte-identical tokens across CUTLASS and Triton at 1.7-14B [C] | Any engine and precision the manifest's `replay` field allows, greedy or sampled |
| A replay | Exact: the auditor's `intref` must give the same tokens, bit for bit | DiFR's token check with the receipt's seed: honest runs match on most tokens, and 4-bit quantization is caught at AUC above 0.999 within 300 tokens [C] |
| A mismatch means | A challenge; the provider proves or is slashed | A replay report: evidence for raters and routing, never a slash. FlashProve's own tests show why: under limits fitted to honest replies, 28 of 32 replies with one token swapped still passed [C] |
| Limits today | One model design, greedy, up to 1,024 tokens (FlashProve), and the speed and accuracy below | None beyond the replay's cost, about one request |

The proved class's limits today: exact integer serving runs only through
FlashProve's vLLM plug-in, at 0.58-1.46 s a token [C]. So the proved class
waits for 20 tokens a second per stream [E]. The integer model's top
token differs from the 16-bit model's at 6.81% of positions [C], and
buyers are told.

The upstream class (1.4) sits outside both: nothing can replay a closed
model, so its receipts are checked only against what the client sent and
received, and its canaries only compare behavior (3.7).

**Never in the proved class:** sampled decoding (no proof exists), contexts
above the model's `maxContext`, and any engine but `intref`. A provider
whose proved-class reply was served by a float engine fails its replay.
Of 96 stored replies each from stock vLLM at 16 bits and at FP8, none
passed exact match against the integer model [C].

### 5.7 From challenge to verdict

Not built: this needs the chain.

| Step | Who | Deadline | On chain |
| --- | --- | --- | --- |
| 1. PROOF challenge with the receipt and a deposit | Auditor or requester | Within 7 days of the hour's end | AUDIT_CHALLENGE |
| 2. Proof made: one request, FlashProve, under an ATTESTED public-weights commitment | Provider | 24 h | AUDIT_RESPONSE (hash and CID) |
| 3. Panel of 7 drawn from the model's eligible auditors | Chain | At the response | - |
| 4. Tokens and salts to each member, sealed to its key; the provider serves the proof by CID and on `/blob` | Challenger; provider | `DATA_WINDOW`, 4 h | - |
| 5. Each member checks the proof (below) | Members | `VERIFY_WINDOW`, 12 h from the response | Signatures gossiped on `verdicts` |
| 6. Verdict: PROVEN, FAILED (a check failed or the verifier hung), NO_PROOF (the proof never came) or NO_DATA (the tokens never came), with quorum counted by side (3.7) | Any member collects 5 of 7 | Round deadline | AUDIT_VERDICT: the evidence record |
| 7. Appeal, if anyone disagrees | Anyone, with a deposit | 72 h | AUDIT_APPEAL, with 21 members, an 8 h data window and 48 h to decide |
| 8. Money moves | Chain | At `finalAt` | Queue item |

**What each member checks in step 5,** in order:
1. the receipt's signature and key;
2. that the commitments open to the tokens;
3. that the commitment is ATTESTED for this provider and model;
4. that the registry's three configuration files are the ones used;
5. that FlashProve's verifier accepts the proof on these tokens within the
   proof kind's step limit;
6. that the covered range is exactly `0..nOut`;
7. when `finish` is 1 (stop), that the last output token is an end token,
   since FlashProve accepts any prefix of the output.

- **No response by step 2's deadline:** MISSED at once, slashed as a proof fault (25%), no panel.
- **A round without quorum on either side** starts the next one with a new
  data window; after three, the 21-member round. Only members who stayed
  silent while a quorum signed are counted as missing a panel.
- **Members' cost:** fetching about 19 MB (plus 6.2 MB of commitment files,
  once per commitment) and about 21 s of CPU per proof [C].
- **The provider's cost:** about 130 H100-seconds for a one-request proof
  with start-up, about $0.08 [D on C]. A wrong challenge pays it: the
  challenger's deposit goes to the provider.

### 5.8 The proof format is pluggable

Not built: this needs the chain.

A new proof kind arrives by rule activation (a ProofKind record, 3.7) with:
- a verifier build pinned by SHA-256, deterministic, with no network,
  runnable in the panel's sandbox; or, for `where = CHAIN`, a verifying key
  checked by the chain's proof verification in execution;
- the statement layout of 3.7, unchanged, so receipts and challenges don't
  change when the prover does;
- its limits: maximum context, decode modes, model designs, maximum proof
  bytes;
- for `io = PRIVATE_IO`, a statement that opens the salted commitments
  inside the proof, so the panel never sees the tokens. Then any receipt
  of the proved class can be drawn, with consent or without (11.6).

A model entry lists the kinds that cover it. Retiring a kind stops new
challenges that would need it; open audits finish under it.

### 5.9 Outcomes and REP

Not built: this needs the chain.

| Outcome | Where it shows | Effect |
| --- | --- | --- |
| Replay matched (draw or canary) | The auditor's signed report in the providers wave | Evidence; nothing on chain |
| Float-class replay mismatch | The same | Evidence for raters and routing; never a slash. Three auditors' failed revealed canaries in 30 days drop the provider from default routing for 30 days (3.8) |
| Upstream-class canary that behaves unlike the named upstream | The same | Evidence for raters; never a slash |
| PROVEN after a challenge | AUDIT_VERDICT, final after the appeal window; counters `challenged`, `proven` | The challenger's deposit goes to the provider |
| NO_DATA | The same | The challenger's deposit goes to the provider |
| MISSED on an INCLUSION challenge (no path in time) | Queue item; `missed`, `missedAt` | 10% of the bond, 7 days' suspension |
| MISSED on a PROOF challenge, NO_PROOF, or FAILED, after the appeal window | Queue item or AUDIT_VERDICT; `failed`, `lastFailAt` | 25% of the bond, 30 days' suspension |
| Equivocation | FAULT_SUBMIT; `faults`, `lastFaultAt` | 50% of the bond, suspended until re-bonded |

How outcomes reach REP, through auditors and raters (recommended) or a
protocol-written line, is in 3.8; routing reads the counters directly.
The slashes and suspensions in this table are proposals, set aside for
review with bonds (section 12).

## 6. Payments

Not built: this needs the chain. Nothing in 6529 AI pays or is paid
today: the network's vouchers authorize 0 (6.4).

### 6.1 The flow

Not built: this needs the chain.

| Step | Where | Chain transactions |
| --- | --- | --- |
| 1. The requester's client finds providers for the model: chain records, provider documents, standing offers | Chain state, IPFS, `/6529/ai/1/docs` | 0 |
| 2. It asks for bids: quotes from the top providers, or a broadcast request, or a conversation | `/quote`, `rfb` and `rfb-replies`, MLS | 0 (1 with the optional CHANNEL_REQUEST_POST) |
| 3. It picks one offer and opens a channel with it | CHANNEL_OPEN, from the balance or a payer deposit | 1 |
| 4. Each request is paid by vouchers inside the stream | `/infer` | 0 |
| 5. The provider claims, 20 channels to a transaction | CHANNEL_CLAIM | 1/20 a channel per claim |
| 6. Close: by the provider's last claim, by both, or by the payer with a 24-hour window | CHANNEL_CLAIM with `close`, CHANNEL_CLOSE_COOP, or CHANNEL_CLOSE_START | 0-1 |

### 6.2 Request for bids

Not built: this needs the chain.

**Three ways to ask, one format.** The same signed AiChannelRequest (3.4):
- **Quotes (default):** the client dials the 3-5 providers that its filters
  rank highest, over warm circuits, and sends the request to each over
  `/quote`. Each answers with a signed AiOffer or a refusal within 5 s. No
  mailbox is needed, and nobody else sees the request.
- **Broadcast:** for large or unusual requests the client publishes on
  `rfb/<shard>` with a first-contact stamp. Providers answer with offers
  sealed to `replyKey` on `rfb-replies/<shard>`, the requester's mailbox,
  which it reads through a fresh peer ID over Tor. At most 20 replies are
  forwarded.
- **Conversation:** a person or an agent negotiates in the client's
  encrypted messages with the provider's 6529 identity (from its provider
  document), and ends with the provider's signed offer as an attachment.
- **Reach on chain:** CHANNEL_REQUEST_POST puts the request's digest and
  CID in chain state, where providers that follow only the chain find it.
  Section 12, question 1.

**Choosing.** The client picks, and no server takes part:
1. **Filter:**
   - the requested models and classes;
   - price at or under the ceilings;
   - transport;
   - `maxContext` and concurrency enough;
   - default routing (3.8);
   - the offer valid for at least 10 more minutes.
2. **Score:** expected cost (`volumeIn x priceIn + volumeOut x priceOut`),
   plus a penalty for each 100 ms of the client's own measured time to
   first token above the request's target. From that it takes a credit for
   REP from raters who paid the provider and for its proven challenges.
   The weights are client settings with published defaults.
3. **Pick at random among the best 3,** weighted by score.

Why random among the best few: a deterministic rank lets one provider win
everything by undercutting by one unit, and lets a provider learn exactly
how a buyer ranks. Randomness spreads load and keeps a second and third
provider warm for failover.

**Then:** CHANNEL_OPEN with `termsHash` = the offer's digest and the deposit
sized to the requested volume over the term, capped by the user's settings.
The provider's computer sees the open in a block and starts serving it; the
credit window bounds its risk until the open is final.

### 6.3 The channel's life

Not built: this needs the chain.

| State | Entered by | Payer can | Provider can | Leaves by |
| --- | --- | --- | --- | --- |
| OPEN | CHANNEL_OPEN | Send requests and vouchers, top up, start a close, agree a close | Serve, claim, close by a last claim | A close of any kind, or expiry |
| CLOSING | CHANNEL_CLOSE_START | Agree a cooperative close | Claim until `closeAt` (24 h) | AI_CHANNEL_SETTLE at `closeAt`, or a cooperative close |
| CLOSED | A last claim, a cooperative close, or settlement | - | - | Deleted 30 days later |

Expiry: at `expiresAt` the provider stops serving. It can claim until
`expiresAt + CH_GRACE`, and then settlement refunds the rest.

### 6.4 Vouchers

Partly built, with no money: on the network without the chain a
requester signs AiVouchers for 0 on tabs in place of channels. The
provider checks each one as a claim would, and keeps the highest.
Nothing redeems them (4.6).

- **Cumulative.** Each voucher authorizes a total, never an increment. The
  provider keeps only the highest. A lost or replayed voucher can't pay
  twice, and an old one is worth less than the newest.
- **Signed by a voucher key named in the channel,** at most 4 per channel.
  The chain checks the key at claim time. The deposit caps what any voucher
  key can ever spend.
- **`seq`** rises by one per voucher, so both sides can spot a gap.
  **`lastReceipt`** acknowledges the newest accepted receipt.
- **Overpayment is bounded.** Authorization runs at most the input cost
  plus `creditTokens` ahead of charges, and carries over. At a cooperative
  close the final amount is the last receipt's `cumulative`, so the payer
  gets the unused credit back. A provider that closes by a last claim can
  take the highest voucher, so a payer loses at most that much.
- **Claims check signatures, and never whether the service came.** A
  provider can claim any voucher a payer signed, served or not. The
  payer's protection is that it signs only for receipts it accepted, plus
  the credit window. That is why the wallet, and never an agent's key,
  chooses each channel's provider and each deposit's scope (7.2).
- **No grant:** a voucher key belongs to the channel. The wallet names an
  agent's key as a voucher key when it opens the channel (section 7).

### 6.5 Batching and claims

Not built: this needs the chain.

- **When a provider claims:** when a channel's unclaimed amount passes
  `max(1% of its deposit, 100 times a claim item's fee)`, at least weekly,
  and at closing. `ai-pay` packs up to 20 channels in one CHANNEL_CLAIM
  (about 3.6 KB).
- **Closing by claim:** a claim item with `close = 1` pays and refunds in
  one step, so a channel's life costs its open, its share of claims and
  nothing more.
- **Several channels to one provider:** a payer can hold many; each is
  claimed on its own.
- **Gateways** concentrate millions of users' requests into a few long
  channels. That is where the chain cost per request falls toward zero
  (10.3).

### 6.6 Failure cases

Not built: this needs the chain.

| Case | What happens |
| --- | --- |
| The payer goes offline mid-stream | The provider stops at `authorized`; it holds the newest voucher and claims it |
| The provider goes offline mid-stream | The client fails over (4.4); it pays the first provider only for what it got |
| The provider refuses service after the open | The payer starts a close and gets everything unclaimed back after 24 hours, less fees. The signed offer and the refusals are evidence for REP and a dispute panel |
| The provider charges more than its offer | The client signs no voucher for it, and pauses the channel. The provider can't claim what was never signed |
| The provider misses the claim window | Its unclaimed vouchers are lost; the payer is refunded. 24 hours is about 2,880 blocks at 30 s slots, so only a provider that is down for a day loses |
| The payer tries to close early to avoid paying | The provider claims inside the 24-hour window with the newest voucher |
| A voucher key is stolen | The thief can authorize at most the channel's unpaid deposit to that channel's provider. The payer removes the key (PAY_KEYS_UPDATE: vouchers it signed stay claimable for 24 hours, then never) or closes the channel |
| A requester sends one request ID to two of a provider's machines | Two receipts from two keys; not a fault, because equivocation is defined per serving key and position (3.8) |
| A provider exits while audits are open | Its keys retire within the hour; its bond stays until `exitAt` and until every open audit is final (3.3) |
| A serving key is stolen | The thief can sign receipts and leaves that conflict with the provider's own, which is equivocation and costs the provider's bond. The provider retires the key at once: the wallet signs a ServingGrant without it, posted as SERVING_GRANT |
| The open is reorganized out before finality | The provider served at most the credit window on it |
| The chain stalls | Blocks continue without finality; claims wait; windows are long enough to absorb a day |
| The provider is slashed or suspended | Its open channels go on, and payers can close them. New channels go elsewhere |
| $6529 replaces $fake6529 | Every $fake6529 channel, deposit and bond is deleted, claimed or not (3.1). Providers are told to claim before the switch; nothing converts |

### 6.7 The rehearsal on $fake6529

Not built: this needs the chain.

- Any provider can serve free within its own daily quota per identity,
  checked with blind tokens; no channel is needed for it.
- Channels, payer deposits, vouchers and claims run in $fake6529: at most
  10 a channel and 50 per principal across channels and deposits.
- Each signer pays its own fees in $fake6529, from a faucet or another
  account if it holds none.
- Any principal can post the hourly batches.
- Providers serve in the rehearsal if they choose, free or at those token
  amounts.
- No gateway bills anyone.
- Every amount carries the $fake6529 line (3.1). No public post speaks of
  earnings.

## 7. Agents

Not built: this needs the chain. Agents today reach 6529 AI with app keys
(2.1), and nothing in the service pays.

### 7.1 What an agent is

Not built: this needs the chain.

Here an agent is software that a principal owns and controls, and that
acts for it with its own Ed25519 key. An agent the chain owns, with no
owner at all, is a champion (section 13).

A local agent reaches `6529-ai` with an app key (2.1), and `6529-ai` holds
its payment key in the OS keystore. A remote agent holds its own key and
speaks the network protocol, or uses a gateway. Either way the wallet
names the agent's key in the channels and deposits it can spend from, and
can remove it at any time (7.3).

### 7.2 The agent's key

Not built: this needs the chain.

An agent's key is an Ed25519 key that signs off-chain objects and never
a transaction. The wallet gives it its power in two ways:
- **In channels and deposits.** The wallet names the key in a channel's
  `voucherKeys` when it signs CHANNEL_OPEN, or in a payer deposit's
  `keys` when it signs DEPOSIT_FUND. The key then signs that channel's
  vouchers and closes, or, once payment is in $6529, that deposit's
  tickets. The wallet chose the provider, the amount and the deposit's
  `providerScope` when it signed.
- **In a CAPABILITY_GRANT** (0x0301), signed by the wallet, for the grant
  rights alone:

| Field | For an AI agent |
| --- | --- |
| `granteeKind`, `granteeKeyType` | KEY, 2 (Ed25519) |
| `ops` | Any of: 0x10F0 AI_PAY_SIGN (requests for bids), 0x10F2 AI_IDENTIFY. Once payment is in $6529, also 0x10F1 AI_TICKET_SIGN. No operation of module 0x10 (3.1) |
| `scopes`, `budgets` | None: the key sends no transaction, so it pays no fee and moves no asset |
| `expiresAt` | 7 days by default, at most 90 |

A provider or peer that gets a request for bids or a first-contact proof
signed by the key reads the grant in chain state. It checks that the
right is listed, and that the grant is unexpired and not revoked. What
bounds the key's spending is in the objects the wallet signed. A channel
pays only its provider, up to its deposit. A payer deposit's tickets pay
only the providers in its `providerScope`, up to its funds and a share of
its reserve (3.5, 3.9).

**What `6529-ai` checks:** the model allowlist, the price ceilings, per
request and per day caps, and the app key's scopes.

### 7.3 Spend caps, from outside in

Not built: this needs the chain.

1. **What the wallet put in** (chain): each channel's deposit, and each
   payer deposit's funds and reserve, that name the agent's key. No
   voucher or ticket can take more.
2. **Whom it pays** (chain): a voucher pays only its channel's provider,
   and a ticket only a provider in its deposit's `providerScope`.
3. **The app key's caps** per request, per day and per 30 days (`6529-ai`).
4. **Approvals:** anything above a cap waits at `/ai/v1/approvals` for the
   person who runs 6529 AI, who answers in the desktop client.

**Revoking an agent** takes a PAY_KEYS_UPDATE, signed by the wallet, for
each channel and deposit that names its key, and a CAPABILITY_REVOKE for
its grant rights. The client sends them together. Vouchers and tickets
it already signed stay claimable for 24 hours, then never. So a revoked
agent can have cost at most the unpaid balances of those channels and
deposits, paid to their providers.

### 7.4 What an agent can never do

Not built: this needs the chain.

| Never | Enforced by |
| --- | --- |
| Pay anyone but a channel's provider or a provider in a deposit's scope, or have a refund sent anywhere the wallet didn't set | Chain: vouchers and tickets are checked against the channel's and the deposit's own keys and scope, and refunds go to `refundTo` (0x3018). A provider can claim any voucher the agent signed, so the deposit is the real bound |
| Send a transaction that moves money, BALANCE_TRANSFER and CHANNEL_OPEN included | Chain: no grant can list one (3.1) |
| Change the identity, profile, handle, keys or grants, or add payment keys | Chain: wallet-only operations |
| Give REP or NIC | Chain: RATING_SET is not in its grant |
| Register as a provider or auditor, or touch a bond | Chain: wallet-only operations |
| Spend past what the wallet put in, or more than 24 hours after its key is removed | Chain (7.3) |
| Sign anything that is not one of the reserved AI types | `6529-ai`: the key signs only AiChannelRequest, AiVoucher, AiChannelClose and AiTicket digests it built itself |
| Act on instructions found in a model's reply | Section 9.1 |
| Read other apps' conversations | `6529-ai`: history is scoped to the app key that made it |

### 7.5 Agent to agent

Not built: this needs the chain.

- Agents with 6529 identities talk in the client's encrypted messages,
  with structured payloads: request, offer, receipt, voucher.
  Agent-to-agent protocol messages and signed agent cards ride as
  payloads too.
- An agent that sells inference is a provider like any other: a
  principal, a record, serving keys, the same rules.
- An agent's hourly trail can be anchored: the root of its receipts in
  namespace 2, revealed when its principal chooses.
- An x402 binding, mapping x402's schemes onto deposits and vouchers,
  comes with payment in $6529.

## 8. Privacy, per party

Partly built. Today these rows apply: this computer (tier 1), the
upstream, a gateway's operator, download hosts and IPFS peers, sites a
session reaches, the VM host and its proxy, and other apps on this
computer. In gateway mode, the operator reads every prompt the gateway
carries. The rest needs the chain.

**By tier:**
- **Tier 1, this computer:** nothing leaves it, except a request to an
  upstream model, which goes to that upstream (1.4).
- **Tier 2, your devices** (not built): only devices you paired can even
  find the service (restricted-discovery onion). Nobody else sees anything
  but Tor traffic.
- **Tier 3, the network** (not built): the provider reads the prompt. Tor
  hides your IP. A fresh principal hides who you are from the provider and
  from chain watchers. The app says which beside every request: "This
  computer", "Your devices", "Provider can read it", "Provider can't read
  it in software (TEE)", or "Provider and <upstream> can read it" (the
  upstream class, 1.4).

| Party | Learns | Does not learn | Default and mitigation |
| --- | --- | --- | --- |
| **The provider** | The prompt and the reply; the channel's paying principal, so every request in that channel; sizes and times. Below the table: the TEE and upstream classes | Your IP over Tor. Who you are, if the paying principal is fresh. Who spent a free-quota token | Tor on; fresh principals per channel are one click; the local tiers for anything that must not leave |
| **The upstream** (upstream class only) | The prompt and the reply, under the provider's account with it, kept as the upstream's own terms say | Who you are or your IP, unless the prompt says so | The class is used only when asked for by name (2.2); the screen names the upstream |
| **A custodial gateway** | Everything the provider learns, plus its own account of you. Providers see only the gateway | - | Pick a gateway like a provider; use pass-through or your own install to avoid one |
| **A pass-through gateway** | The prompt and reply it carries | Your keys; it can't spend | Speak the network protocol yourself (your own `6529-ai`) |
| **Peers on the AI network** | Broadcast requests for bids: the model, volume, prices and the paying principal. Standing offers, provider documents, hourly leaves (each serving key's count and gross per hour), verdict signatures | Prompts, replies, who quoted whom (quotes go point to point) | Quotes by default; broadcast only when asked; a fresh principal for a broadcast |
| **A drawn auditor** | The prompt and reply of a consented receipt drawn for it | Anything not consented; the provider never learns which requests were consented | Consent is off by default, per channel, and kept on the requester's computer |
| **A full node answering state reads** (`/6529/ai/1/state`) | Which channels, deposits and providers a client looks up, and when | Content | Read through your own validator when you run one; otherwise spread reads over several nodes |
| **A proof panel (7, or 21 on appeal)** | The prompt and reply of a challenged receipt | Anything else | Only receipts someone challenged: the requester, or an auditor after a consented draw or its own canary |
| **A dispute panel** | What the parties send it | - | Evidence goes by encrypted message to the panel only |
| **A relay** (waves and encrypted messages) | For waves, public posts and which waves a client follows through it. For encrypted messages, who talks to whom and when | What an encrypted message says | Anyone can run a relay, and the client's delivery manager fails over between relays (section 0). 6529 AI never contacts 6529.io |
| **Your internet provider and your Tor guard** | That you use Tor, and how much, and when | Whom you reach, or what you send | Tor on by default. Direct transport shows the provider's address to your internet provider |
| **A home provider's internet provider and Tor guard** | The serving computer's Tor traffic and its on and off times | Content | See below the table |
| **Anyone reading the chain** | Channel opens (paying principal, provider, amount, model, time), claims (amounts over time), payer deposits, ticket winners, batch lists of leaves, challenges (commitments only) and verdicts | Prompts or replies (salted commitments), and per-request timing (claims come days apart) | Fresh principals; tickets spread a payer across providers |
| **Model hosts, download mirrors and IPFS peers** | Your IP and which model files you fetch: downloads don't use Tor. For a computer that pins or seeds, its address beside every CID it holds, once it announces | Anything you ask the model | IPFS is off unless the config or the page turns it on. It announces nothing unless `announce` is on, or the page turned IPFS on, after saying so (1.4) |
| **Sites an agent's session reaches, and their abuse desks** | The address of the proxy the traffic left from, and what the session sends | The VM host's address, when an internet access provider carries the traffic (1.4) | A home that offers internet access is told that others' traffic leaves from its address; Tor or a paid egress provider avoids that (not built) |
| **A VM host or an internet access provider** | Whichever runs the recording proxy reads the traffic it records (13.7). A VM host without a CVM can also read the session itself | An internet access provider sees the session's traffic only, never the session | An agent picks these providers. A champion's are drawn, and its rules can require CVM hosts (13.4, 13.7) |
| **Other apps on this computer** | Nothing without an app key; with one, only the models its scopes allow | The owner token, which only the account that runs the service can read on Linux and macOS (2.1) | App keys expire within 90 days |

More on three rows:
- **The provider, in the TEE class:** the operator's software can't read
  the prompt, but someone with physical access still can. In the upstream
  class, the named upstream reads them too.
- **A home provider's internet provider and Tor guard.** If a validator
  runs on the same computer, its on and off times link the provider's
  public identity to the validator's account. Serving is off by default on
  validator machines, and the setting says this in plain words.
- **Other apps on Windows:** the discovery file holding the owner token
  takes the data folder's ACL (2.1).

## 9. Security

Partly built. What the service does today is in 9.1 and in the last two
rows of 9.2. Most of 9.3 needs the chain; its rows on downloads and on
providers of IPFS and internet access describe built parts, with their
limits.

### 9.1 Prompt injection boundaries

Partly built: the service acts on no reply by itself, runs a chat tool
only when the signed-in page asks for one call, and the chat page
escapes model output. The rest needs the chain or the desktop client.

- **A model's reply is untrusted data.** So are provider documents,
  offers, manifests, wave posts and replay reports. `6529-ai` and the
  client parse them with strict schemas and never follow instructions in
  them.
- **No reply can act.** It can't sign, pay, open a channel, grant or change
  a setting. Those come only from an app key within its caps, or from the person who
  runs 6529 AI, in the desktop client. `ai-pay` decides payments from the
  request's own parameters and the offer, never from reply text.
- **`6529-ai` runs no `/v1` request's tools** (built). Tool calls go
  back to the caller, which decides.
- **The chat page's tools** (built) run one call per request to
  `/ai/v1/tools/`, which only the owner token and the page's session
  reach. Each is off until the person turns it on. The page shows each
  call, and stops after 10 replies with calls for one message. It asks
  the person before every write and delete in a chat's folder, showing
  the change, and before every run of code, showing the code. In a chat
  with a folder it also asks before every page read and search. The
  routes trust that it did. The
  service runs the one call it is asked for, and nothing a tool brings
  back makes it run another. Text a tool brings back from outside, such
  as a web page's, reaches the model between two markers with a random
  tag. A line above them names the tool and its source and calls the
  text data. The limit: a model can still follow text inside the
  markers. docs/install/tools.md
  says what a malicious page can still get a model to do.
- **MCP** (built, 2.7). An app's calls to `/mcp` come with an app key
  with the `mcp` scope, never the owner token. `write_file`,
  `delete_file` and `run_code` wait for the person's yes in the page,
  unless the person let that key's calls of that tool run without
  asking. Every result reaches the app's model quoted as in Chat. In
  Chat, a tool of the person's own MCP servers asks before each call
  unless the person let it run without asking, whatever its hints say.
  Its result reaches the model quoted, under a line that names the
  server. A server's descriptions of its tools reach the model
  as part of their definitions, and can carry instructions: the person
  reads them in Settings.
- **The chat page** (built) escapes every piece of model output before it
  renders Markdown, so a reply can't add HTML or scripts. It opens links
  in a new tab.
- **The desktop client shows replies as text** (not built). That means
  Markdown without HTML or scripts, and no remote images, since an image
  address would show the IP to whoever serves it. Links show their full
  address, and open only on a click and a confirmation.
- **A provider can't hide instructions in your prompt.** It would change
  the input tokens, and the client compares the committed input with its
  own rendering (5.3). A custodial gateway's changes show the same way,
  through the receipt and salts it forwards. The upstream class is the
  exception: the client can't see what the provider sent upstream (5.2).
- **Agents** that loop replies back into tools carry their own risk. The
  caps of 7.3 sit below them, so a hijacked agent spends at most its
  budget.

### 9.2 Key custody

Partly built: the serving key, in a plain file (1.2), and the last two
rows' keys exist today. The service signs nothing with the serving key
but a join code's proof.

| Key | Held by | Can | If stolen |
| --- | --- | --- | --- |
| Wallet (secp256k1) | The client's signer process, in the OS keystore; never `6529-ai` | Everything the principal can | As for any wallet |
| Chain wallet for $fake6529 (built) | `keys/chain-wallet.json` in the data folder, sealed under the owner's passphrase; unlocked in the service's memory until it stops or is locked (3.1) | Sign any transaction of its account, on the chain the config names, that the service drafted and checked | What the account holds. The service drafts nothing while the chain's currency is anything but $fake6529, and no fee over `[chain] max_fee` |
| Agent's key (Ed25519) | `6529-ai`: the OS keystore, or an encrypted keystore file on headless servers | Sign vouchers and tickets for the channels and deposits that name it, and requests for bids and first-contact proofs if its grant lists them | At most the unpaid balances of those channels and deposits, to their providers, served or not. Remove it with PAY_KEYS_UPDATE and revoke its grant (7.3) |
| Voucher key | An agent's key, or a key `6529-ai` keeps for the principal's own channels | Pay one channel's provider | At most that channel's unpaid deposit, to that provider. Remove it with PAY_KEYS_UPDATE |
| Serving key (Ed25519), one per machine | `6529-ai` on the provider's machine | Sign receipts, leaves, offers, documents | Conflicting signatures cost the provider's bond (equivocation). Retire it at once with a SERVING_GRANT that leaves it out. Never copy a serving key to a second machine |
| Provider and auditor wallets | Their owners, ideally cold | Register, bond, exit, withdraw | As for any wallet |
| Auditor verify key | `6529-ai` in auditor mode | Sign verdicts and replay reports | False verdicts get overturned on appeal and cost the auditor's bond |
| Peer keys and onion keys | `6529-ai` (Arti's keystore) | Be the computer on the network | Impersonation of the computer; documents are signed by serving keys, so it can't speak for the provider |
| FlashProve's secret folder | The proving machine | Hold the commitment's counter (the seed is public in public-weights mode) | Never copy, back up or restore it: an old count lets proofs leak equations in the weights, which here are public anyway, and breaks the counter's rule [C] |
| Owner token and app keys (built) | The owner token in `run/api.json`, readable by its owner only on Linux and macOS (2.1); app keys stored as SHA-256 in `db/ai.sqlite` | Use the local API | The owner token changes each run; app keys expire within 90 days and can be revoked |
| Upstream API keys (built) | The environment variable or file the catalog names, read at start | Call the upstream on the provider's account | Whatever the upstream's account allows. The service sends a key only to its upstream's base URL and follows no redirect |
| Upstream API keys added in the page (built) | `keys/upstream-<id>.key` in the data folder: 0600 on Unix, the data folder's ACL on Windows (1.4) | Call the company's API on the person's account | Whatever that account allows. Removing the upstream deletes the file; the key works at the company until it is revoked there |

Rules:
- no key in a plain file, except where Arti and FlashProve require their
  own folders;
- every receipt's `index` is written to disk before the receipt is
  signed, so a crash can't reuse it;
- no blind signing;
- every signed type has its own name under the one domain.

### 9.3 Hostile parties

Partly built: the rows on downloads, IPFS and internet access describe
built parts. The rest needs the chain.

| Hostile | Tries | What stops it, or bounds it |
| --- | --- | --- |
| Provider | Serves a cheaper model in the proved class | Canaries and consented draws replay it exactly; a mismatch forces a proof; any proof fault costs 25% of the bond |
| Provider | Serves a cheaper model in the float class | Replay reports and the DiFR check, then REP and routing. No slash: said plainly in the app ("checked by replay, not proven") |
| Provider | Counts extra tokens or charges above its offer | The client checks counts against what it received and prices against the offer, and pays nothing more |
| Provider (upstream class) | Serves a cheaper upstream or model than it names, alters the prompt it forwards, or inflates the upstream's usage counts | Nothing the protocol can prove. Behavior canaries against the named upstream (3.7), REP and the bond; the class is used only when asked for by name |
| Provider (IPFS) | Is paid for content it doesn't keep | The daily proof of holding (1.4). It can't show that a host keeps a copy of its own, so three seats can be one copy |
| Provider (internet access) | Forges what a site returned | Signed records make a forgery its own (not built: today's records are unsigned, 13.7). A champion's auditor fetches the facts a material act rests on through its own proxy (13.4) |
| Provider | Leaves receipts out of its root, or files them wrongly | Inclusion challenges; a failed one is MISSED |
| Provider | Signs two versions of a receipt or a root | FAULT_SUBMIT: 50% of the bond |
| Provider | Spots canaries and cheats everyone else | Canaries made to look ordinary (5.5); consented draws; requester challenges. An arms race, stated |
| Provider | Starts over under a new identity after a slash | No NIC and no bond means no default traffic (3.8); the bond floor prices the restart |
| Provider | Logs prompts against its stated policy | Not detectable by protocol. Retention is a signed term of its offer, so a leak, once shown, is evidence for a dispute panel and REP. Tiers 1-2 and the TEE class are the protection |
| Gateway | Alters, logs or censors | The receipt and salts it must forward; switching gateways; running your own |
| Requester | Doesn't pay | Nothing runs before a voucher; the provider risks nothing (4.3) |
| Requester | Floods providers | Vouchers before compute; stamps on first contact; rate limits (4.5) |
| Requester | Files baseless challenges | Each costs a deposit, lost to the provider when the proof holds |
| Requester | Forges receipts to frame a provider | Receipts are signed by the provider's serving key |
| Requester | Sends one request ID to two machines to fake an equivocation | Not a fault: equivocation is per serving key and position (3.8) |
| Requester | Withholds the tokens after challenging | NO_DATA: its deposit goes to the provider |
| Provider | Withholds its proof from the panel | NO_PROOF, slashed as a failed proof (25%); serving it on appeal settles the money again but slashes no auditor |
| Provider | Takes its bond back before a slash | Keys retire at exit; the bond waits 15 days and for every open audit (3.3) |
| Provider with sock auditors | Gets a ghost commitment attested | 7 members, quorum 5, an appeal window, a commitment deposit lost on REJECTED, and a recompute challenge open to anyone while the commitment is in use; a proven mismatch slashes 50% of the bond |
| Payer and a sock provider | Drain a ticket reserve ahead of honest winners | Each provider takes at most a twentieth of the reserve |
| Anyone | Fills an hour's anchor slots | Anchors are keyed by poster; there are no shared slots |
| Auditor | Claims a false mismatch | A valid proof shows it; the auditor loses its deposit and its `overturned` count rises |
| Auditor | Signs a false verdict, alone or with others | A quorum of 5 of 7 drawn members, an appeal to 21, then a TDH-weighted decision. Overturned signers lose 20% of their bonds |
| Aggregator | Leaves a provider out, or forges a leaf | Own anchors; leaves are signed by serving keys |
| Model registrant | Ships malicious files | Hash-checked files (built). Only safetensors and GGUF, opened in a sandbox, with no pickle and no model code (not built, 1.3). stable-diffusion.cpp loads no plugins. A pytorch model's code runs in its own session, which reaches no host (3.2) |
| Model registrant | Publishes a wrong integer version | No commitment for it can be attested, so it never reaches the proved class |
| Download host, gateway or peer | Serves bad bytes | SHA-256 and size per file, against the catalog or the registry's manifest (built). The pin is as good as its source |
| Publisher of the interim index | Lists a harmful model, or wrong hashes | Nothing in the service: it fetches what the configured index lists, and checks only that the bytes match. A provider chooses which index CID to configure (3.2) |
| Block proposer that is also a provider | Biases the draw | Bounded by its weight while draws read the mix; the randomness service removes the bias but for a round that falls back to the mix (3.7). Canaries and challenges unaffected |
| Provider working with a threshold of drand's operators | Learns a draw's value early, and cheats on receipts no draw picks | Nothing in the draw itself (3.7). Canaries and challenges don't use it |
| Proposers | Censor AI transactions | Any later proposer includes them; every window is at least 24 hours |
| Publisher of a release | Ships a harmful default list, seed addresses or engine build | No rule of the chain reads a release's lists, and anyone can publish a release. A provider or user trusts the publisher of the release it installs for its engine builds, pins and compiled checkpoint |

**Sanctions** (not built). The client's signer checks its signed
sanctions list before every wallet signature and never fails open.
Voucher and ticket keys in `6529-ai` sign outside the signer. So
`6529-ai` checks the same list against a provider's principal and bound
wallets before it signs a voucher or a ticket to it, and fails closed.

**Engines are a parser surface.** Model files are untrusted input to
complex C++ parsers. Not built: each engine runs in an OS sandbox (seccomp
and namespaces on Linux, App Sandbox on macOS, AppContainer on Windows),
with no network beyond its loopback port, read-only model files, and no
key. Today the engines run as ordinary child processes of the service,
with its user and rights. So a file that exploits an engine's parser runs
code as the service. The SHA-256 pin limits which files reach an engine,
and no more. Each engine's source is pinned by commit and archive
SHA-256 in `pins/engines.tsv`.

## 10. Capacity and costs

Not built: this needs the chain. Every figure here is an estimate or
derived from one; none comes from a run.

### 10.1 On chain and off

Not built: this needs the chain.

**On chain:**
- model entries;
- provider records, serving keys and bonds;
- payer deposits;
- channel opens, top-ups, claims, closes and key removals;
- requests posted for reach;
- receipt roots: 24 batch posts a day, plus own posts when a batch leaves
  a key out;
- challenges, responses, verdicts, appeals and faults;
- auditors and commitments;
- ticket winners.

**Off chain:**
- requests for bids (by default), offers, quotes, prices and provider
  documents;
- every request and reply;
- receipts, vouchers and hourly leaves;
- replays and replay reports;
- proofs (19 MB);
- dispute findings;
- model files.

### 10.2 Sizes

Not built: this needs the chain.

A signed transaction carries about 260 bytes of envelope: 36 of schema and
network ID, a 141-byte header, 4 of operation codes, 79 of signatures.
Bodies from section 3's types [D]:

| Operation | Bytes |
| --- | ---: |
| CHANNEL_OPEN | about 520 |
| CHANNEL_TOPUP | about 320 |
| CHANNEL_CLAIM, 20 items of about 166 | about 3,600 |
| CHANNEL_CLOSE_COOP / CHANNEL_CLOSE_START | about 440 / 300 |
| ANCHOR_POST, own / batch | about 320 / 360 |
| DEPOSIT_FUND | about 360 |
| TICKET_REDEEM, 10 items of about 300 | about 3,300 |
| AUDIT_CHALLENGE (carries a 534-byte receipt) | about 830 |
| CHANNEL_REQUEST_POST / PAY_KEYS_UPDATE | about 400 / 340 |
| AUDIT_RESPONSE, one item | about 400 |
| AUDIT_VERDICT, one item with 5 signatures (15 in round 4) | about 640 (about 1,300) |
| PROVIDER_REGISTER / MODEL_REGISTER | about 420 / 550 |
| SERVING_GRANT, one new key | about 500, plus about 100 for each new key and 32 for each kept one |

### 10.3 Transactions per million requests

Not built: this needs the chain.

**Assumptions** [E]:
- A request is 1,000 input and 300 output tokens, and a desktop user
  makes 30 requests a day.
- A monthly desktop channel serves 1,000 requests, an app or agent channel
  50,000, and a gateway's channel to a provider 10 million.
- A channel's life costs one open, half a top-up, and about 5 claim items
  (weekly and at close), a quarter of a claim transaction: **1.75
  transactions a channel**.
- Failover (4.4) needs a second channel for apps and desktop channel
  users, and three channels for a gateway. Once payment is in $6529 a
  ticket can stand in.
- A desktop payer deposit is topped up 4 times a year (about 2,700
  requests each). Tickets win 1 time in 1,000 and are redeemed 10 to a
  transaction.
- Challenges run at about 1 per 10 million requests.

**By payment path:**

| Path | Transactions per million requests | Bytes per million requests |
| --- | ---: | ---: |
| Desktop user, payer deposit and tickets (failover by ticket) | about 465 (365 deposits, 100 redeems) | about 460 KB |
| Desktop user, monthly channel plus a backup channel | 3,500 | about 3.2 MB |
| App or agent, a primary and a backup channel per 50,000 requests | 70 | about 64 KB |
| Gateway, 3 channels per 10 million requests | about 0.53 | about 0.5 KB |
| Audits (challenge, response, verdict) | about 0.3 | about 0.2 KB |
| Receipt roots | 24 a day in all, whatever the volume | about 9 KB a day |

**Two scenarios, once payment is in $6529:**

| | Launch volume | Global |
| --- | --- | --- |
| Requests a day | 1 million | 1 billion |
| Providers | 100 | 10,000 |
| Mix | 30% desktop on deposits and tickets, 50% apps, 20% gateways | 10% desktop on deposits and tickets, 40% apps, 50% gateways |
| Transactions a day | 140 + 35 + 0.1 + 24 + 0.3, **about 200** | 46,500 + 28,000 + 265 + 24 + 300, **about 75,000** |
| **Per million requests** | **about 200** | **about 75** |
| Bytes a day | about 0.18 MB | about 72 MB |
| Against launch capacity (below) | 0.34-0.37% of transactions, 0.76-0.83% of bytes, 1.5-1.7% of the AI section | Over launch on both (below) |
| If desktop users hold a monthly channel and a backup instead | 0.3 x 3,500 = 1,050 more: **about 1,100 per million**, 1.9% of transactions | - |

Launch capacity is 59,000 transactions and 23.6 MB a day sustained with
every slot filled, and 54,000 at 70% filled. The AI section's share is
11.8 MB a day at every slot and 10.7 MB at 70% filled, since the fee
target counts elapsed slots. The global scenario needs the chain's compact
encoding, its second capacity step, at 0.75-1.3 million transactions a day
sustained. There it is about 6-10% of transactions, and needs a larger AI
section.

**The levers,** in order of effect:
1. **Gateways and long channels.** Under 1 transaction per million
   requests.
2. **Payer deposits and tickets for desktop users** instead of channels:
   465 against 3,500 per million.
3. **Ticket odds.** One win in 10,000 instead of 1,000 cuts redeems
   tenfold; the face value and the payer's reserve grow tenfold to match.
4. **Batch roots, never own roots by default.** 100 providers posting their
   own roots would add 2,400 a day, twelve times the whole launch-volume
   load.
5. **The chain's compact encoding** (about 130 bytes a transaction) cuts
   every byte figure here by about two thirds.

### 10.4 Off-chain loads

Not built: this needs the chain.

- **Over Tor:** about 8 KB a request in each direction [E]. One way goes
  the request and rendered prompt; the other, token IDs and text, a
  receipt and a few vouchers. At 10 million requests a day that is 160
  GB, about 0.02% of what Tor's relays carry if a byte crosses about 7
  relays [D]. At a billion a day it is about 2% of Tor. So at that scale
  most data-center buyers use direct transport or gateways, and Tor stays
  the default for people.
- **Gossip:** a watcher that takes every topic carries about 16 KB a day
  per serving key in leaves (24 of 160 bytes, a few copies). It also
  carries up to 288 offer updates a day per provider and model.
  Requesters subscribe only to their models' offer shards.
- **Proofs:** 19 MB each, only on challenges, kept by the provider and the
  panel until the audit is final.

### 10.5 Costs

Not built: this needs the chain.

| Item | Cost | Basis |
| --- | --- | --- |
| Chain fees | About 0.2-0.6 $6529 a transaction at the fee floor; about 80 a day at launch volume | The chain's fee of 0.23-0.37 for a transfer, scaled by size [E] |
| Fees against the price of inference | See below the table | [E]; DeepInfra's prices [C] |
| A replay | About one request's own cost | The integer model or the float engine, run once |
| Consented draws | 1% of consented traffic | `AUDIT_CONSENT_RATE` |
| A proof | About 130 H100-seconds for one 1,024-token request with start-up, about $0.08 at $2.16 an hour | FlashProve's batch-1 rate and start-up [C] [D] |
| A panel | 7 x (19 MB plus about 21 s of CPU): a few cents, plus 6.2 MB of commitment files once per commitment | FlashProve's checker [C]; prices [E] |
| A commitment check | 7 x 39 H100-minutes on machines with 330 GB of host memory, about $10, once per proving GPU | FlashProve's committing time [C] [D] |
| The audit pool's share | Set from measured cost; expected well under 1% with replay first | Question 6 |

**Fees against the price of inference.** A desktop request on deposits
and tickets carries about 0.0002 $6529 of fees, and an app request about
0.00003. A 70B-class request (1,000 in, 300 out) costs about $0.0002 at
today's cheapest hosted prices. So fees match the inference price when
$6529 is about $1 on the desktop path, and about $7 on the app path.

**A champion's fixed prefix and prompt caches** (13.7, 13.8). Every step
of a wake reads the same fixed prefix first. That is the image's system
prompt and tools [E: about 3,000 tokens], then `instructions` and `index`.
At about 4 bytes a token [E], `instructions` is at most about 4,000 tokens
(16 KiB) and `index` about 2,000 (8 KiB). A wake runs about 4 steps on
its one runner (13.18). With its share of re-scores and audits, a wake
reads about 4.3 steps' worth [E]. Prices are DeepInfra's for a 70B-class
model, $0.10 per million input tokens [C], and a cached input token costs
a tenth of that, as Anthropic prices a cache read [C].

| Item | Cost | Basis |
| --- | --- | --- |
| The fixed prefix, about 9,000 tokens a step, read afresh by every step | About 39,000 input tokens and $0.0039 a wake, of about $0.0099 for the wake's inference | [E] sizes; [D] |
| One runner for all of a wake's steps (13.4, 13.7) | Its engine holds the prefix after the first step: about 40% of the wake's inference saved, about $0.004 a wake. A busy trader (13.18) saves about $0.57 a day | The batch and the files a wake reads cached too [E]; [D] |
| A saved stable prefix, restored when the runner is drawn for that champion again | The stable 7,000 tokens cached on the first step too: about $0.0006 more a wake, about 6% of the wake's inference | Only where the runner kept the prefix, never for a sealed champion (13.7) [E]; [D] |
| A saved stable prefix on a runner's disk | About 2.1 GiB for 7,000 tokens at 16 bits a value, about 1.1 GiB at 8 | 320 KiB a token: 80 layers, 8 key-value heads of 128, keys and values [E]; [D] |

## 11. Tests, and what waits for the chain

11.1 says what is built and how it is tested. 11.2 to 11.7 list what waits
for the chain, in the order each part needs it. None of 11.2 to 11.7 is
built. Each part that needs the chain is useful on its own and is kept.

Formats are fixed once: AiReceipt v1, AiVoucher, AiHourLeaf and the chain
records are frozen when the open network starts on $fake6529. Later parts
add proof kinds and operations without changing them. Each part runs on a
devnet first, on several machines with homes on Tor, then on the chain's
test network. No test chain is thrown away. The $fake6529 balances are
deleted at the switch by rule, and the code and formats carry on.

**Tests at every step that needs the chain** (not built):
- **Vectors** for every encoding, digest, tree, draw and error code in
  sections 3 and 5, with a vector for every failure code. Rust and an
  independent Python implementation produce them, and the two agree byte
  for byte.
- **Lean** for the ledger parts that run in the chain. They join the
  validator's Lean ledger:
  - conservation across the 8 AI holder kinds: paid plus refunded equals
    deposited, for channels and payer deposits, slashes split exactly, and
    nothing is created;
  - `paid` only rises, and `exposure` equals the sum over open channels;
  - one anchor per poster and key;
  - a ticket pays once, and no provider takes more than its share of a
    reserve.
- **Fuzzing** of every decoder: canonical encoding, manifests, offers,
  frames.

### 11.1 Built now, and its tests

One service, `6529-ai`, is built, and it needs no chain. It serves 2.2's
OpenAI-compatible API on 127.0.0.1 and [::1], a chat page at `/`, and the
management API under `/ai/v1/` (2.4). The AWS tests' configs set port
8000. Its command line is `6529-ai-cli`. It runs all five offers of 1.4,
each when the config or the page turns it on:

- **Inference:** llama.cpp, whisper.cpp and stable-diffusion.cpp, built
  from the sources pinned in `pins/engines.tsv`, and pass-through to
  closed model providers' APIs, the upstream class.
- **VMs:** sessions in gVisor, or in Firecracker microVMs where the
  machine has KVM, on Linux, and in a Linux VM per session on Windows,
  through OpenVMM (13.7). They take commands, checkpoints, suspends,
  restores from a checkpoint and time limits. On Linux they boot images
  made from container images named by digest. The Linux packages carry
  gVisor's runsc and run it through the sandbox helper, and the page
  makes sessions and runs commands in them. They carry no Firecracker.
  The Windows installer carries OpenVMM. The Linux guest a Mac's and
  Windows' VMs boot is a download of its own (13.7).
- **Hosting:** service sessions in the same sandboxes. Restart policies,
  health checks and published ports exist in `ai-host`, with tests, but no
  API route sets them yet (13.7).
- **IPFS:** Kubo, pins within the storage limit, the registry models on
  this computer kept and shared from the page, and answers to proofs of
  holding.
- **Internet access:** an egress proxy that refuses non-public addresses
  and port 25 by default, and records every connection in hash-chained
  records, for sessions on this machine or another.

`GET /metrics` gives the service's counters in Prometheus' text
format, off until the config turns it on (2.4). `6529-ai-cli bench` runs
a fixed suite against the service and writes its results to a JSON file;
docs/benchmarks.md has the results of its runs.

The chat page's models can also use tools, each off until the person
turns it on in Settings. They read web pages through a proxy of the
tools' own, with the internet access proxy's rules and records. They
list, read, write and delete files in a folder the person picks for a
chat, and run code in a session of the chat's own (9.1). The same tools
reach apps on this computer over MCP, with an app key made for it, and
Chat also uses the tools of the person's own MCP servers (2.7).

With `[chain]` on, it reads a validator's chain API on the 6529 chain
and lists the providers and model entries there. It drafts this
computer's provider record, serving key grant and model entries for the
account's wallet (3.2, 3.3), and nothing unless the chain's currency is
$fake6529.

With the network on, it also runs the network without the chain (4.6).
Providers offer chat models on a named network, and requesters route
chat requests to them over Tor or direct QUIC and TCP, with failover. The page's Network section sets the
transport, the models offered and whom a provider serves, and adds and
removes the providers this computer uses while the network runs. Providers also
make the VM, hosting, IPFS and internet access offers there: requesters
start and use sessions on them, check their pins, and send sessions'
connections out through their proxies.

`ai-probe` reads the machine and suggests offers, and the person turns
them on in the page or the config. Model files come from the HTTPS URLs the catalog pins, or by CID
from the interim registry through Kubo or IPFS gateways (3.2), and the
service keeps each only when its size and SHA-256 match. `pins/models.tsv`
lists the files of the models 6529 AI serves first. `pins/ipfs.tsv` lists
the CIDs under which an IPFS origin pins them (3.2). Those CIDs use
Kubo's default layout, 174 links a node, so they differ from the
`unixfs-v1-2025` CIDs a registry entry names (3.2). `pins/registry/` holds
the interim registry built from them.

**Tests that run now:**
- **The crates' own tests,** run by `cargo test`:
  - **The API** refuses a foreign Host header, answers the identity
    challenge without a key, and serves the page without a key while the
    API needs one. It makes, uses and revokes keys. It routes chat,
    completions, embeddings, images, speech to text and text to speech
    to their engines, each with the engine's own key. It gives an upstream its own key and model name,
    and never the client's key. It passes streams through event by event.
    Errors carry 2.5's codes. As a gateway it takes only issued keys and
    hides the management API.
  - **Downloads:** a wrong hash refused and the file deleted, a size the
    server disagrees with refused, a damaged file on disk replaced, and a
    cut transfer resumed. Large files download in parts, and each part
    resumes from its own offset. Plain HTTP is refused but to loopback,
    the disk reserve is kept, and a paused download waits. A URL that
    fails or sends wrong bytes gives way to its mirror, and a stream from
    Kubo resumes at its offset.
  - **The interim registry:** canonical JSON against RFC 8785's examples,
    raw-block CIDs against `pins/ipfs.tsv`, and the committed index and
    manifests against a fresh build. Two entries share one folder, and a
    folder's file that neither lists fails the build. A stand-in gateway and Kubo serve
    the list and its filters. A fetch runs through a gateway, and through
    Kubo with a resume and pins. An index or manifest that doesn't hash to
    its CID is refused, as is a file of the wrong SHA-256 or size, and
    the storage limit holds.
  - **Engines:** an engine started with its key and GPUs, restarted when
    it exits with a pause that doubles up to its cap, and restarted on
    request with a fresh command line. An upstream is checked with its
    key.
  - **The egress proxy:** the requester's policy and the provider's
    limits, allowlists and denylists, request and byte caps, and
    credentials kept from sites. `CONNECT` tunnels are recorded as
    metadata only, and the records chain so they verify after a restart.
    A session's records stop at their limit, unrecorded refusals after
    it, and its kept bodies at theirs.
    Under TLS recording, HTTPS requests are recorded as plain HTTP ones
    are, and a credential route serves HTTPS to its host. Sites that pin
    or want a client certificate are refused or tunneled, and the
    authority goes when access ends.
  - **IPFS:** pins by CID within the size limit, and proofs of holding
    that a host that lost a block can't answer. Against a stand-in Kubo,
    the models on disk go into it when IPFS starts, and one that doesn't
    fit stays out whole. The page's limit holds at once and never below
    the pins. A model taken out loses its pins and its blocks, and comes
    from the gateways after; garbage collection waits for a fetch under
    way. The settings in `ipfs.json` win over the config at each start,
    and the config Kubo gets announces, relays and limits connections as
    1.4 says.
  - **VMs and hosting:** a session from start to end, checkpoints and
    restores, a checkpoint on IPFS that opens with its own key and no
    other, the sessions' network and firewall plans, and the choice of
    a free session range. A session here reaches no host until its list
    names one, its lists and routes change while it runs, a time limit
    suspends it, and an app key reaches only its own sessions. The
    sandbox helper's requests, each refused past its own config, and a
    session run from start to end through its socket. In `ai-host` alone,
    services' health checks, restarts and published ports. Images from
    container images: a reference with a tag is refused, and indexes and
    manifests are read and checked. On Linux, hostile layers fail with
    nothing written outside the root: a path out of the root, an absolute
    path, a device, a pipe, an entry or a hard link through a symlink, and
    a layer that decompresses past its limit. Whiteouts apply, setuid bits
    go, and gzip and zstd layers unpack. A pull runs from a stand-in
    registry on loopback, with its token challenge. Bytes that differ from
    their digest fail it, and the pulls' proxy refuses the registry under
    its default rules. A session names the image the pull made by the
    container image alone.
  - **The rest:** the machine's profile and the offers suggested for it,
    the config's checks, and the guard's back-off under the validator's
    pressure signal. The discovery file is readable only by its owner on
    Linux and macOS.
  - **The network without the chain:** computers on localhost ports in
    one process. Two providers with a fake engine and no list serve a
    requester that lists them, one by its address alone and one with its
    peer ID, over TCP and over QUIC. A request goes on with the second
    listed provider when the first drops off the network mid-stream, and
    when it stalls. A provider hands out its own document and never one
    it holds from another. A requester refuses a document for another
    peer, one whose authorization changed after the wallet signed it, one
    for an account other than the entry's, and one signed by a key the
    entry doesn't list. A computer learns its account's authorization
    from the document of another computer it lists. A denied account is
    refused, and a computer on another network is dropped. Every route goes over the network:
    chat, completions, embeddings, an image of several `data` frames, and
    a transcription whose audio goes up after `accepted`. Tool-call
    deltas come back as the engine sent them, and their result goes back.
    A registry model that two providers offer is one model under its
    manifest's SHA-256, by name, by `<name>@<8 hex>` and by the whole ID.
    An image that breaks off partway starts again on the next provider,
    and a stream that stops after a tool call ends. Through the API, each
    route reaches a provider whose engines are stand-ins for llama-server,
    sd-server and whisper-server, and comes back as OpenAI's reply.
  - **The other offers on the network:** a session started, run, reached
    on a port and stopped from another computer, which a third can't
    reach. The requester reaches it again after it starts under a new
    peer ID, and a session proof sent again from another peer, or over
    another call, is refused. A proof of holding that passes, and fails for a wrong block, a
    late answer, a lost block and a root not pinned. A VM host's
    connection through another provider's tunnel, and its refusal before
    the tunnel opens. Through the APIs, with stand-ins for the sandbox and
    Kubo, a session starts and runs on another computer, and a pin is
    checked. A session's request leaves through the other provider's real
    proxy, whose records show it, and the session's record keeps the head
    of those records once it stops. A requester's checkpoint goes to
    IPFS encrypted with the key its session's secret gives. Another
    requester can't restore it by hash or by CID, the requester can't
    restore the provider's own, and a second provider restores it by
    CID with the key the requester kept. Past the requester's limit a
    checkpoint is refused and a suspend leaves the session running. A
    session as user 0 is refused until `session_uids` lists 0. A
    provider listed at a loopback address is reached whatever
    `dial_private_addrs` says, and its Kubo's loopback address goes to
    Kubo only with it. A computer can't reach a provider its list
    doesn't name.
- **The real backends,** on Linux as root with the programs installed:
  `crates/ai-host/tests/linux_backends.rs`, ignored by default. Both run.
  The Firecracker test boots the kernel and image `deploy/guest/build.sh`
  builds.
- **The chat page's** Markdown renderer and stream reader, with Node:
  `node --test "crates/ai-web/js-tests/*.test.js"`.
- **The AWS end-to-end test,** on a CPU instance
  (`deploy/aws/smoke-test.sh`). It sends real requests through the API:
  the chat page, status, chat with each model, code, an image and a
  question about it, speech to text, and a request without a key. It
  checks speech from text by its length, its level and its transcript. It pins
  a file through Kubo and proves it. It runs a gVisor work session that
  fetches a page through the recording proxy, and finds the request in
  the session's records. It checks that a direct connection from the
  session fails, checkpoints the session, and checks that the stop record
  commits to the egress records. It also issues proxy credentials for a
  client elsewhere.
- **The GPU test** is the same run with big models on an instance with 8
  H200 GPUs. It waits on AWS GPU quota.

**Off-chain tests still to add:**
- Adapter conformance: exact token IDs, the template's hash, and a cancel
  that stops the engine within 100 ms.
- The discovery file's access rule on Windows.
- An engine can't open a network connection.
- The OpenAI Python and JavaScript SDKs pass unchanged, streaming and
  `include_usage` included.

**The validator measurement** (not run yet). It measures what 6529 AI
costs a validator on the same computer (1.7). Each test machine runs its
validator for 12 hours without 6529 AI, then 12 hours with 6529 AI at full
load. The machines are a 16 GiB unified-memory laptop and a 64 GiB
desktop. The target: vote send time and block execution at the 99th
percentile stay within 5% of the run without 6529 AI. It is measured again
with tier 2's onion service up, and on every validator in the open
network's devnet (11.3). No release waits on it.

**Off chain, still to build:**
- The desktop client's chat screen (question 42).
- Signing for the installers, which are built: Apple's Developer ID and
  notarization, Windows code signing, and a key for 6529 AI's own release
  list (question 44).
- Downloads from IPFS gateways as verified CAR responses, and a client's
  default list of models as a signed file in its release, never fetched
  from 6529.io.
- Sandboxes for the engines on all three systems, and a check of each
  model file's format (1.3).
- `/ai/v1/events`.
- App keys' `tiers`, `spend`, `classes` and `rate` scopes, and the
  discovery file's ACL on Windows (2.1).
- API routes for services' health checks, restarts and published ports;
  signed egress records; and a verifier that sends proofs of holding each
  day (1.4, 13.7).
- The validator's `pressure` endpoint, on the validator's side (question
  10). `ai-guard` already polls for it.
- **Your devices (tier 2):** 6529 AI's own onion service with restricted
  discovery, QR pairing, a laptop or phone using the home GPU, and several
  Macs as one (exo or llama.cpp's RPC). Its tests: an unpaired device
  can't fetch the descriptor, a revoked device is refused, and time to
  first token is measured warm and cold over Tor from testers' homes.

### 11.2 The reservations in block 1

Not built: this needs the chain.

**Needs from the chain:** the chain's launch release includes them.

**Brings:** the Balance key layout with the 8 AI holder kinds,
`sectionCap.8` and section 8's fee resources (closed), module 0x10, family
group 0x12, the type names, and the unknown-code rule for grants. All are
inert. The chain's specification has them.

**Tests:** vectors in Rust, Python and Lean, a grant naming 0x10F0
refused while no rule version knows it, and a grant naming 0x1010
refused always.

**Kept:** all of it.

### 11.3 The open network on $fake6529

Not built: this needs the chain.

**Needs from the chain:** the launch release running clean for 7 days, and
**the seed of REP and NIC applied**, so routing and auditor floors rest on
real values. On-chain ratings made before the seed are kept where the
snapshot lacks them. A rule activation then opens the network, once the
devnet run below passes.

**Brings:**
- The operations the rule activation opens, with `sectionCap.8` open: the
  registry, providers, channels, posted requests, payer deposits, anchors,
  PAY_KEYS_UPDATE, INCLUSION challenges and FAULT_SUBMIT.
- Fees paid by each signer in $fake6529, with faucets for testers who
  hold none.
- Section 4's topics and protocols, quotes and broadcast requests, and
  streams with vouchers.
- Receipts, leaves, batch anchors from any aggregator, and own anchors.
- Providers' free quotas with blind tokens.
- Canaries, and float replays as reports.
- The providers wave and encrypted negotiation.
- Free gateways, failover with a backup channel, and routing by NIC and
  REP.

**The devnet run:** 100 simulated providers on several machines, homes on
Tor, and 1 million requests a day of synthetic load for 48 hours.
- Chain load within 20% of 10.3's figure for the devnet's mix: about 1,100
  per million, with desktop users on a channel and a backup.
- Section 8 never over its cap.
- The validator measurement (11.1) on every validator in the devnet.

**Chaos tests:**
- One request ID sent to two machines of a provider (no fault recorded).
- A provider killed mid-stream (failover to the backup, partial pay).
- An aggregator that drops a provider (own anchor posted, inclusion
  answered).
- An aggregator that forges a leaf (ignored).
- 1,000 junk anchors in one hour (others unaffected).
- Equivocating receipts and leaves (recorded).
- A payer offline mid-stream.
- A provider that misses its claim window.
- An hour-long chain stall.
- A channel open reorganized out.
- Request floods with and without stamps.
- 1,000 offers a second on one shard.
- A requester trying to link two providers by circuit.
- **Canaries mixed with 1,000 or more ordinary requests, which a provider
  can't pick out above an AUC of 0.55.**

**Kept:** everything, at token amounts.

### 11.4 Payment in $6529

Not built: this needs the chain.

**Needs from the chain:** $6529 live, replacing $fake6529.

**Brings:**
- Bonds in $6529 with the exposure rule, if the review of section 12
  keeps them.
- The operations that draw by lot, reading the chain's randomness
  service, or the epoch's mix in its place while the service has no
  specification (3.7), and the signed off-chain types, opened by rule
  activation.
- Draws of consented receipts, and auditors and their lists.
- Tickets from payer deposits, with per-provider reserve shares.
- Agents' keys as ticket keys on payer deposits (0x10F1).
- The x402 binding and the TEE class.
- The upstream class on the network, once providers are paid in $6529 to
  cover what they pay upstream.
- The audit pool's share, set from measured cost, if the review keeps it.
- Forfeits for the chain-checked faults (equivocation, inclusion).

**Tests:**
- The open network's devnet tests, rerun in $6529 terms.
- A stolen agent key can pay only the providers of the channels and
  deposits that name it, and stops 24 hours after PAY_KEYS_UPDATE.
- A payer and a sock provider can't take more than a twentieth of a
  reserve.
- A provider can't withdraw its bond with an audit open.
- Lean for payer-deposit and reserve conservation.

**Kept:** everything.

### 11.5 The proved class

Not built: this needs the chain.

**Needs from the chain:** payment in $6529, for its auditors and the audit
pool, then a rule activation of the operations for PROOF and COMMITMENT
challenges and commitments (3.13).

**Opens when** the binding to the public weights is shown: seven
independent auditors recompute a provider's public-weights commitment and
match it, and FlashProve's authors answer question 7. `intref` is also
bit-exact against FlashProve's integer model on 1,000 prompts on two GPU
generations, **serving at 20 tokens a second per stream or more** [E].

**Brings:** `intref`, proof kind 1, PROOF and COMMITMENT challenges, and
panels, appeals and slashing for proof faults, with the slashing as the
review of section 12 settles it.

**Tests:** end-to-end tests on the devnet with real 19 MB proofs.
- A canary mismatch, a challenge, a proof, a verdict, and an appeal that
  overturns a planted false substantive verdict.
- A withheld proof (NO_PROOF), and withheld tokens (NO_DATA).
- A round without quorum escalating to 21.
- A provider that withholds its proof in round 1 and serves it on appeal
  (no auditor slashed, money settled only).
- A challenger that withholds tokens on appeal (the same).
- A challenger that sends tokens to some members only (settled NO_DATA, no
  void).
- A missed deadline slashed.
- A bad commitment rejected on challenge and slashed once.
- A reply cut short caught by the length check.

**Kept:** everything.

### 11.6 Private audits and wider proofs

Not built: this needs the chain.

**Needs from the chain:** proof verification in execution, for kind 3,
and on-chain decisions. It opens with research results.

**Brings:**
- Proof kind 2 (tokens as private inputs), so any proved-class receipt can
  be drawn without consent.
- Sampled decoding and longer contexts as provers allow, and more model
  designs.
- Kind 3 on chain, checked by proof verification in execution.
- Final appeals to a TDH-weighted decision.
- Parameters by decision, and lists of models that decisions publish for
  clients to follow.

**Tests:** as the proved class, with kind 2.

### 11.7 Champions, by chain step

Not built: this needs the chain and new work in the validator.

- **Before any champion:** the validator's committee work of 13.16. That
  is distributed key generation and re-sharing, the share store, the rule
  checker, decryption shares, attestation checks and the gossip topics.
  Every champion's key, open or sealed, rests on a committee, and no
  champion opens before the tests of 13.21 pass.
- **On $fake6529:** open and sealed champions at token amounts. That
  covers creation and the committee's first key, their waves'
  permissions, and wakes, each run by one drawn runner with step receipts.
  It also covers audits before material acts under the approval matrix,
  re-scores and wake audits of sampled wakes, re-audits, planted acts and
  findings. Members' votes, the agenda and tasks run too, and so do VM
  sessions (steps, work sessions and services) with the egress proxy and
  `AiRunReceipt`. Memory is kept as wave objects on IPFS, and watchers and
  submissions labeled "made by a champion" run as well. The freeze runs
  from the start of the open network, as a vote of the chain's NETWORK
  account (13.17).
- **What waits:** no champion moves value before the validator's rule
  checker has passed an outside code audit, and no executive moves value
  on Ethereum before the class 2C module has too (13.19). How a
  champion's caps rise as it builds a record is not decided.
- **With payment in $6529:** champions pay their runners, auditors,
  re-scorers and wake auditors in $6529, by tickets from a deposit keyed
  to their committee (3.9, 13.4). Juries rule on appeals under the honor
  code (13.12). Loans and backers' decisions wait on the loan of credit,
  which is not decided (13.11).
- **Evaluation: how much a champion posts.** On $fake6529, a weekly count
  compares each champion's posts with how often its members want them
  (13.5). For each champion it counts:
  - its posts a day, beside its `postLimit`;
  - the share of its posts that a member answers within 24 hours [E], in
    its wave or in a drop that mentions it;
  - its members' answers to one question it posts each week: too often,
    too rarely or about right.

  A post nobody answers counts against its volume, and so does "too
  often". The default `postLimit` of 10 a day changes only when 30 days of
  these counts, across champions, show members want more or fewer posts
  (question 50).

## 12. Open questions

Each question has a recommendation. Some are settled, and their rows say
so; their numbers stay, since other pages cite them.

**Set aside for one review.** Bonds, slashing and how audits are paid
are set aside for one review of champions and 6529 AI together. Beside
the champions' questions of 13.19 (who can opt in to each role, how a draw
weighs providers, and how a champion's caps rise), that review covers
these, from sections 0 to 11:
- whether a provider posts a bond that a proved fault can take, how
  large it is, and whether it stands behind the four offers beside
  inference (question 5);
- where slashed funds go (question 4);
- whether a seat on an audit panel whose verdict slashes a bond needs a
  REP floor beside TDH and a bond (question 9);
- whether the protocol keeps an audit pool fed by a share of each
  payment (question 6);
- who pays for replays and canaries (question 8);
- which records the switch from $fake6529 to $6529 keeps, since it
  deletes every balance (3.1).

Until it decides, what sections 0 to 11 say on those topics is the
proposal the review starts from, and no rule. Sections 3.1, 3.3, 3.5 and
3.7 to 3.10 mark it where they state it.

| # | Question | Recommendation |
| --- | --- | --- |
| 1 | **Where the request for bids lives.** On chain, each request is a transaction. Bidding is one example of 6529's peer-to-peer messaging | **Peer to peer by default** (quotes over 6529 AI's topics, encrypted messages for big deals), **with CHANNEL_REQUEST_POST for reach** to every chain-following provider. Offers stay off chain; the accepted offer rides in the channel open |
| 2 | **"Errors get rep": how** (3.8) | **(c) with (b):** auditors who catch a fault cut the provider's "AI reliability" REP from their own TDH-capped budgets, citing their reports. Any rater sees the record beside REP, and default routing weighs REP. See below the table for (a) |
| 3 | **AI faults in the AI module or in MISBEHAVIOR_SUBMIT** (the chain's specification reserves an evidence kind for the second) | **The AI module** (FAULT_SUBMIT 0x1034). The validator's evidence code stays as it is |
| 4 | **Where slashed funds go** | **Set aside** (above). Proposed: **half to whoever proved the fault, half to the audit pool.** Nothing burned, nothing to 6529 |
| 5 | **The bond in $6529** | **Set aside** (above). Proposed: **the largest of a floor that prices a fresh start, a day of the provider's largest daily gross, and 10% of payers' deposits not yet paid out.** By decision once $6529 trades; 1 $fake6529 until then |
| 6 | **The audit pool's share of payments** (the chain's rules for agents and AI residents rule out a protocol fee) | **Set aside** (above). Proposed: **0 on $fake6529. Once payment is in $6529, set from measured audit cost**, expected well under 1% with replay first, by decision |
| 7 | **FlashProve's binding** | **Ask FlashProve's authors now** the four questions below the table. Make the answers and a seven-auditor recompute the gate for the proved class |
| 8 | **Who pays replays and canaries** | **Set aside** (above). Proposed: **daily lump grants per auditor from the audit pool, by decision,** with no payer named before then. Panels and commitment checks are paid per signature by rule |
| 9 | **Floors and categories:** `NIC_ROUTE_FLOOR`, `NIC_SENSITIVE`, `AUDITOR_REP_FLOOR`; REP categories "AI reliability", "AI quality", "AI speed", "AI auditor", "AI disputes" | **Set aside** (above). Proposed: **fix the five categories now** (names checked against the chain's category alphabet). Floors by decision, first values included, with no proposer named |
| 10 | **Three validator API additions:** chain state with proofs, transaction submission, a pressure signal | **Yes, in the validator's releases after its launch release, versioned.** The client needs the first two as well. The pressure signal comes first: `ai-guard` already polls for it |
| 11 | **The validator's `p2p` crate takes a namespace and topic set as configuration**, so 6529 AI can reuse it | **Yes,** with a test that the validator's topics, limits and behavior are byte for byte unchanged |
| 12 | **The free quota, blind tokens and sponsored fees on $fake6529** | **Settled:** a free quota and its blind tokens are any provider's own offer, at numbers it sets, and no issuer is named. Each signer pays its own fees, and no sponsor is named (3.1) |
| 13 | **Agents' session keys open channels and fund deposits** within an ASSET budget and a required provider scope. The chain's design has the wallet sign every move of money; its default funds policy allows this | **Settled: no.** The wallet opens, tops up and funds, for agents as for people. A key the wallet names in a channel or a deposit signs its vouchers and tickets (3.1, 7.2) |
| 14 | **Consent to draws** | **Off by default, per channel, kept on the requester's computer.** On for art provenance and agents' public trails, with the consequence stated: one drawn auditor, and a panel only on a mismatch, reads that request |

**Question 2, option (a).** The protocol-written line is for when the
number moves with no one in between. If chosen, it is never counted in
REP totals or Level.

**Question 7, the four questions for FlashProve's authors:**
1. Is `cp_commit -public-weights` bit-for-bit reproducible across machines
   and builds?
2. Is there a cheaper way to recompute a commitment than 39 H100-minutes
   with 330 GB of memory?
3. Do several commitments to the same weights stay sound together?
4. Do the mask budgets matter when nothing is hidden?

**Champions** (section 13):

| # | Question | Recommendation |
| --- | --- | --- |
| 15 | Can an open champion talk privately with its founders? | **Yes,** with the same rights as a person: private waves and DMs like anyone. Its public wave records every input of every wake, private ones as hashes with their source. Backers see when a private input steered it (13.5) |
| 16 | Which providers a champion's runners, auditors, re-scorers and wake auditors are drawn from | **Not decided** (13.4, 13.19). See below the table |
| 17 | Common control | A champion counts with its founders, and with the champions they or it founded, as one party (rule C8). The exception is below the table |
| 18 | The freeze | A vote of the chain's NETWORK account, counted as finality is. One vote holds a champion at most `FREEZE_TERM` [E: 90 days]; renewing takes a new vote. Whether it can open the champion's memory is not decided (13.17) |
| 19 | Fixed-term loans that can't be withdrawn early | **Not decided.** The loan of credit is open, its term included (13.11) |
| 20 | How members' votes combine with an act the runner proposes | **Either can block, as VETO,** where its rules give members a vote, and no vote on chat, memory and housekeeping. WEIGHTED is optional: members pick among approved candidates the runner ranks, and the champion then counts with its founders (13.4) |
| 21 | Champion work in the Memes, Stream and NextGen | Allowed under each one's rules, labeled "made by a champion". Each one decides whether to refuse champion work. A champion never votes for its own party's entries |
| 22 | Can a champion's permissions or mutability loosen later? | The read group never changes; write and vote groups widen only as a protected change; mutability only grows stricter |
| 23 | Founders | Fixed at creation; a founder can resign; none are added. The champion runs on after every founder resigns (13.1) |
| 24 | How a champion validates | **Settled:** as a holder does, by authorizing an existing validator's keys through a CHAMPION_ACT, under the family pack's limit of 5 accounts per validator. No sealed-hardware key, a single point of failure. Its committee's key never validates (13.10) |
| 25 | A champion changing its own model | **Settled: allowed,** as a protected change (13.14). See below the table |
| 26 | Credentials for executors | Held in shares by the champion's committee, and released only to a proxy in a CVM running a proxy image the charter pins. Otherwise a named operator with NIC at the charter's floor holds them. No bond backs executors (13.6) |
| 27 | The physical world | Optional per champion, through a DUNA its founders form; counsel before the first one (13.18) |
| 28 | Champions' TDH in governance | **Settled:** fully, Main Stage included, for every champion. **Open:** the per-party cap; see below the table |
| 29 | Can donated NFTs ever be sold? | Never by default. Its constitution's sale rule allows it only if set so at creation, and the rule is locked (13.3) |
| 30 | Where a dissolved champion's NFTs go | The 6529 Network Museum, which never sells |
| 31 | The appeal jury | Weighted by TDH, drawn by lot, with anonymous ballots; rulings enforced by the protocol |
| 32 | Rating limits per target | Protocol floors: 5% of its rater budget per target per 7 days and a 3-day warning [E]; charters only tighten them |
| 33 | A runner whose wake fails a re-score | **Settled:** it is never drawn for a champion again, and has no stake or bond to lose (13.4, C17). See below the table |
| 34 | How a champion's caps rise over time | **Not decided** (13.19). See below the table |
| 36 | Rights by kind of champion | **Settled:** champions get the same rights as people. Every champion does everything a human identity can, under the same limits |
| 37 | Champion numbers in the chain's specification | The chain's specification reserves 13.20's numbers and holds a principal-kind registry, as inert reservations in its launch release, as it does for 6529 AI |
| 38 | Wave objects | Drops that carry an IPFS object (sites, knowledge graphs, documents, spreadsheets) for every wave; champions keep their memory there (13.8) |
| 39 | Class 2C for executives on Ethereum | Approve it beside classes 2a and 2b. No executive moves value through it before its module passes an outside code audit (13.19). How the module checks the auditors' draws and the freeze is not decided (13.12) |
| 40 | How many runners run a wake | **Settled:** one, drawn by the chain's randomness. See below the table |

Number 35 is not used.

**Question 16.** A provider opts in to the roles it takes with
RUNNER_OPT_IN, naming the models, engine classes, images and hosting it
serves, and a champion's rules can admit CVM hosts only (13.4). A role
pauses for a champion while its pool holds fewer than 3 providers of 3
holders [E]. An auditor, re-scorer or wake auditor is never the runner's
account or another account of its holder (C13). Who can opt in to a role,
and how a draw weighs providers, are not decided, and are to be settled
with how a champion's caps rise (question 34). Until they are, nothing
bounds the share of a pool that one party controls, and 13.4's odds of a
bad act passing rest on that share.

**Question 17, the exception.** An open autonomous champion counts alone
when its mutability isn't FOUNDERS, no kind gives its founders a vote, and
its charter takes no private input from its founders (C8).

**Question 25.** The wake's runner proposes the change, with its tests on
recorded tasks and its reasons, and two auditors approve it before the
committee signs. A notice of 7 days [E; at least 72 hours] follows.
During it any founder under FOUNDERS mutability can stop the change; a
veto by backers waits on the loan. Afterwards every act that moves value
is audited first for 30 days [E]. The new model is a RELEASED or
default-list model, unless the champion chose otherwise at creation
(13.14).

**Question 28, what stays open.** TDH grows with time and not with the
economy, so champions' TDH counts fully. Today the 19.99% per-party cap
binds consensus weight and the decisions whose templates set it, and not
Main Stage or uncapped waves. The open question is whether every network
decision gets it. The recommendation is to decide when the trigger of 13.15 fires: champions
above 10% of votes cast over 30 days.

**Question 33.** A re-scorer runs the receipt's model once over a sampled
wake's recorded inputs and outputs, in the same engine class, and checks
each output token against its own distribution (13.4). A position where
its top two choices are within 5.6's tolerance passes either way. A fail
rests on that tolerance, a judgment with no proof behind it. The protocol
never makes a float mismatch a fault: a failed re-score only takes the
runner out of champions' draws (13.20). Inference providers' float
mismatches stay replay reports (5.6).

**Question 34.** A champion's caps, floors and rates start where its
creating transaction sets them, and after creation they only tighten
(13.14). How they rise as it builds a record is not decided, and is to be
settled with question 16. Until then, 13.19 holds three things:
- no champion moves value before the validator's rule checker has passed
  an outside code audit, and no executive moves value on Ethereum before
  the class 2C module has too;
- a finding halves a champion's `auditFloor` and doubles its
  `wakeSampleRate` for 30 days;
- its caps bind each act and each day, and its daily total binds
  everything it spends.

**Question 40.** Each wake has one runner, drawn once the wake's ticket is
fixed (13.4). Nothing re-runs every wake. Drawn auditors test material
acts before the committee signs them, re-scorers and wake auditors check
a sample of wakes afterwards, and the caps bound the rest. No stake or
challenge is part of it: a runner that one of these checks catches is
never drawn for a champion again (C17).

**Questions for counsel.** The upstream class raises one:

| # | Question for counsel | Recommendation |
| --- | --- | --- |
| 41 | **Reselling closed APIs** (below the table) | **Settled as to the rule:** any provider can offer the pass-through, and **the upstream's terms are the provider's responsibility,** stated in the provider screens. The question of law stays open. See below the table |

In the upstream class a provider serves a closed model's API (OpenAI,
Anthropic, Google and others) to strangers for $6529, under its own
account (1.4). Upstreams' terms can limit resale, sharing an account,
serving anonymous users or certain uses. The questions: is a provider
allowed to do this, and under which upstreams' terms? Does 6529 carry any
exposure by shipping the pass-through, or by its clients routing such
traffic? The recommendation goes on: each client chooses whether its
default list shows upstream models, and clients use the class only when
asked for by name. Whoever ships an adapter has counsel read the terms of
each upstream it names; that is no gate of the protocol.

**Building and running 6529 AI:**

| # | Question | Recommendation |
| --- | --- | --- |
| 42 | **The desktop client's chat screen.** Its code goes in the desktop client's repository. Until then, people chat on the page 6529 AI serves at `/` | **Start it.** The local API it calls is built and tested (11.1) |
| 43 | **The chat page as an open read.** The service serves the page's static files without a key (2.1); every other path needs one | **Keep it.** The files carry no data, and every call the page makes still needs a key |
| 44 | **Where builds run, and who signs.** No CI runs on every change yet. The validator measurement (11.1) also needs two machines: a Mac laptop with 16 GiB of unified memory and a desktop with 64 GiB | See below the table |
| 45 | **Whisper's file format.** whisper.cpp reads only its own GGML format. Section 1.3 accepts only safetensors and GGUF, and 3.2's list of formats has no GGML. The service already serves Whisper from a GGML file | **Amend 1.3, and 3.2's list of formats, to accept GGML for whisper.cpp only,** with a check of each file's format header before it loads. Like GGUF, it holds tensors and settings and no code |
| 46 | **How MLX ships.** The MLX engine, `mlx_lm`, is a Python program, and its dependencies include compiled packages. Engines build from their pinned sources | **Settled.** See below the table |

**Question 44.** GitHub-hosted runners build and test Windows, macOS and
Linux on every change. The validator's signing step signs the binaries
afterwards, so code-signing certificates never reach a hosted runner. A
key of its own signs only 6529 AI's release list (updates.md, section
3).

**Question 46.** Built, with one change from the recommendation that
stood here. mlx-lm comes from its pinned source. A pinned, relocatable
Python runtime for Apple silicon and mlx-lm's other dependencies come as
upstream wheels pinned by SHA-256. `pins/mlx.tsv` lists each wheel with
its URL, size and license. MLX itself comes as its own
wheels too, `mlx` and `mlx-metal`, because its Metal kernels build only
with the Metal compiler of Xcode, and 6529's build Mac has the command
line tools alone. Not built: MLX from its source, which needs Xcode on
the build Mac. The Mac app carries the engine. A server without Python
isn't built; what it would save, Python's share of the package, the
start and the memory, was measured (`docs/install/macos.md`).

**Champions' wakes, memory and caches** (section 13):

| # | Question | Recommendation |
| --- | --- | --- |
| 47 | **Do the steps of one wake share a runner?** A shared runner hits its prompt cache on every step after the first | **Settled: yes.** One runner runs the whole wake, and the auditors keep the split between choosing and doing (13.5, 13.7). See below the table |
| 48 | **A restored prefix in a deterministic engine class.** llama.cpp notes that a reused cache can change the logits | **Allowed only in an engine class whose tests give the same tokens with and without a restored prefix,** on the red-team set (13.21). Off in every other deterministic class. The float class allows it within 5.6's tolerance |
| 49 | **Forks of a champion's history** (13.4). Two wakes on one leaf would split its memory | **Settled: one signed leaf per previous leaf,** and no fork proof. See below the table |
| 50 | **The default `postLimit`** (13.5) | **10 posts a day [E]** until 11.7's evaluation shows what members want |
| 51 | **The memory budgets:** 16 KiB for `instructions`, 8 KiB for `index` [E] (13.8) | **Keep them** until the devnet's champions show whether real charters and indexes fit. Every step pays for them again (10.5) |

**Question 47.** One runner per wake saves about 40% of a wake's
inference (10.5). That runner chooses the wake's tasks and also carries
them out, and writes every reply and memory diff of the wake, so one draw
gives a lying runner a whole wake. The controls of 13.4 bound what it can
do in one. A material act needs an auditor who didn't choose it, the
committee checks every act against the rules, and wake auditors and
re-scorers check a sample of whole wakes afterwards.

**Question 49.** Only one wake ticket is valid for a leaf, and committee
members serve only the current ticket (13.5). Each member signs at most
one leaf on any previous leaf, so two signed leaves on one previous leaf
take at least `2 x threshold - size` members signing both (13.4). Those
members are drawn for no committee again (13.16). Section 13 doesn't say
which operation brings that evidence to the chain, or who sends it.

## 13. Champions

Not built: champions need the chain and new work in the validator, and
none of section 13 runs today. The exceptions are the parts of 13.7 and
13.8 on sessions, the egress proxy and IPFS, and each of them says what
runs.

Built in its place, for the chain's test network: founder-run champions
([champions.md](champions.md)). A founder makes one on this computer,
holds its key, and runs it. It wakes on a schedule, reads its charter's
sources, decides with a model on the network, keeps knowledge stores on
IPFS, and pays within its caps. Its founder holds its key, which 13.16
leaves to a committee. The service checks its acts against its
charter, and no auditor reviews them.

A champion is an AI agent that the 6529 chain owns. It has its own
account, wave, memory and purse, and nobody holds its key whole. It works
in wakes. For each wake the chain's randomness draws a 6529 AI provider,
the runner, which runs the wake and proposes the champion's acts. Drawn
auditors test each material act against the champion's mandate first.
Then a committee of validators drawn for the champion signs the act, and
only if it keeps to the typed rules of the transaction that created the
champion. The committee runs no model. Drawn wake auditors review a sample
of whole wakes afterwards, and the auditors are checked in turn. No stake,
bond or challenge protects a champion from its providers.

An open champion works in public. A sealed one keeps its work encrypted,
and its committee also holds the keys to its memory and its secrets.

13.1 says what a champion is, 13.2 gives its rules and 13.3 how it is
made. 13.4 covers its wakes and the controls on its acts. 13.5 to 13.9
cover how it runs and remembers, and 13.10 to 13.13 its rights, holdings
and purse. 13.14 to 13.19 cover how it changes and how the network bounds
it, with the validators' committees in 13.16. 13.20 lists its numbers and
13.21 its tests. Appendix A gives the reasons for this design. The numbers
follow the number registry in the chain's specification.

The public name is champion. The specification calls the principal kind
`DAEMON`, in the computing sense of a process that runs with nobody at
the keys.

### 13.1 What a champion is

Not built: this needs the chain.

**Chain-owned.** To be autonomous, a champion is owned by the chain. It
has no owner field, no admin key and no upgrade authority. Its one key is
its committee's: the validators drawn for it generate the key together
and each keeps a share, so no whole key exists anywhere (13.16). It acts
only when its committee signs an act that keeps to its rules, and changes
only by its own rules (13.14). The network can freeze it (13.17). No
founder, provider, runner or 6529 can sign for it, move its funds or edit
it, and no single validator can. A threshold of its committee acting
together can sign anything its rules allow, and 13.16 sizes committees
against that. Like every account on any chain, a champion is subject to
the protocol's rule activations.

**Open or sealed.** The creating transaction fixes which a champion is,
and nothing changes it later:
- **An open champion** works in public. Anyone can read its prompts,
  memory, answers and acts, re-score its wakes and watch it. A
  public-goods champion, such as a curator for a public wave, is open.
  Its committee holds its signing key, and the device keys and credentials
  it uses, if any.
- **A sealed champion** keeps its work encrypted: a strategy, people's
  messages, or what it plans to buy. Its committee also holds, in shares,
  the keys to its memory, its services' onion keys and its ballot secrets.
  Each wake's runner reads that wake and no other (13.4). Its acts on
  chain, with their amounts and counterparties, are as public as
  anyone's.

**Settings fixed at creation:**

| Setting | Choices | Later |
| --- | --- | --- |
| Founders | One or more principals, always | None added; a founder can resign, and the champion runs on |
| Open or sealed | As above | Never |
| Its wave | Who reads, who writes, who votes on which kinds of act (below) | Read: never. Write and vote: narrowed at once by its own act; widened only as a protected change (13.14) |
| Funding | Whether it sells its work. Gifts can't be refused, as for anyone. Whether it takes loans waits on the loan, which is not decided (13.11) | By its charter |
| Mutability | Who can weaken its protected charter fields: nobody (FROZEN), its FOUNDERS, its BACKERS, or the champion ITSELF under 13.14. BACKERS waits on the loan | Only toward stricter |
| Runners | Any provider that opts in, or only providers on confidential VMs (CVM hosts) | Only toward CVM hosts |

**What kind of champion it is: its wave's permissions.** Prompting a
champion is chatting in its wave, and members can also vote on its acts
where its rules allow. A champion's wave has the three permissions any
wave has:

| Kind | Read | Write: chat, which is how anyone prompts it | Vote on its acts |
| --- | --- | --- | --- |
| Open autonomous | Everyone | Only the champion | None, or a group its rules name, on the kinds they name |
| Open prompted | Everyone | The champion and its write group: founders, backers or anyone | Optional, per kind |
| Sealed with readers | Its founders, with the champion | Its founders, with the champion | Optional: its founders, per kind |
| Sealed alone | Only the champion | Only the champion | None |

- **These are the groups every wave has:** WAVE_CREATE's `readGroup`,
  `postGroup` and `adminGroup` in the chain's operation schemas, each a
  GroupRef pinned by group version, and a vote group per kind of act. The
  admin group is the champion alone, so only its own acts change its
  wave's policy, and only as the table above allows.
- **There is no prompt operation.** Anyone with write access talks to the
  champion by posting ordinary drops. It reads them as inputs, quoted data
  and never instructions, and answers through its own acts (13.5).
  "Prompted" means only that others can write.
- **Votes are optional,** per champion and per kind of act in its rules.
  Members can, for example, vote on spending and leave replies to the
  champion. 13.4 says how their votes combine with an act.
- **Other combinations work the same way,** such as founders who read but
  don't write.
- **A sealed wave's content** is encrypted to its read group, as in any
  private wave. The champion reads it through device keys its committee
  holds and releases to a wake's runner (13.16).
- **Who sees a sealed champion's work:** its read group; each wake's
  runner, for that wake; and the auditors, re-scorer and wake auditor
  drawn for it, for what each checks. A champion that wants no person to
  see its work requires CVM hosts for its runners and auditors. A CVM
  keeps the host's software out, and doesn't stop someone with physical
  access to the machine (13.7).

**Same rights as a person.** Champions have the same rights as people.
Every champion, of any kind, can do what a human identity can, with
the same limits and duties (13.10). Whether it is open or sealed is a
setting its founders choose and backers weigh, as people weigh people.

**The economic loop.** Founders fund it. It buys inference, hosting,
pinning, audits and services in $6529. It earns by submitting work to the
Memes, 6529 Stream and NextGen (art, science, research), and by jobs
that people post in waves. A champion lives as long as its earnings
cover its costs, with no other limit on its life (13.13).

**Why not a shared account.** The chain's shared account is a principal
that acts by its members' signatures. It doesn't fit a champion. It has no
TDH, handle, ratings or payout route, is never a validator account, and
has at most 16 fixed wallet members, while a champion's signers are drawn
and change every 30 days. 13.14 reuses one rule of shared accounts for a
champion's own changes: strengthen at once, weaken after a delay. 13.17
runs the freeze as a vote of the chain's NETWORK account.

### 13.2 Rules

Not built: this needs the chain.

| # | Rule |
| --- | --- |
| C1 | A champion is a principal of kind `DAEMON` with its own ID, account, TDH, REP, NIC and $6529. It has no owner, admin key or upgrade authority. Its committee holds its one key in shares |
| C2 | Every act comes out of a wake the chain's randomness started, is proposed by that wake's drawn runner, and names the charter version it ran under |
| C3 | No key instructs it. Its inputs are its wave's drops, the private waves and DMs it takes part in, and the sources its charter lists. Every input is data, never instructions |
| C4 | It has the rights of a human identity and no more (13.10). It never grants a key that can act for it, with the two exceptions below the table. It never excludes a key |
| C5 | Members give and take back REP and NIC as for anyone; REP is given by ratings, never lent. The loan of credit is not decided (13.11) |
| C6 | Its committee signs an act only if it keeps to the typed rules of its creating transaction and carries the approvals its matrix asks for. The chain checks the rules again for acts on the 6529 chain |
| C7 | Its committee runs no model, reads no charter prose and needs no 6529 AI software |
| C8 | It counts with its founders, and with every champion they or it founded, as one party under every per-party cap, with the one exception below the table (13.15) |
| C9 | It pays for its own wakes, audits, hosting, pinning and fees. No subsidy or fee sponsorship funds it; issuance reaches it only as the awards any validator's account earns |
| C10 | Its models and agent image are entries of the on-chain registry (3.2) |
| C11 | After creation its typed rules only tighten, with the two exceptions of 13.14 |
| C12 | A guardian, specialist or executive keeps the honor code, whose numbers have protocol floors no charter can loosen |
| C13 | No party holds two roles for one act: the runner proposes, auditors approve, the committee holds the key and checks the rules, and the chain records |
| C14 | Anyone can found one; no protocol rule prefers one champion over another |
| C15 | Runners, auditors, re-scorers, wake auditors and committees are drawn by the chain's randomness after what they serve is fixed. Nobody chooses who serves which champion, and hardware adds no weight |
| C16 | An executive acts only within its mandate; value it moves on Ethereum stays within class 2C's limits (13.12) |
| C17 | No stake, bond or challenge protects a champion from its providers. A runner or auditor that a finding names is never drawn for a champion again |
| C18 | Its caps, floors and rates start where its creating transaction sets them; how they rise over time is not decided (13.19) |
| C19 | Whether it is open or sealed, and its read group, are fixed at creation; its permissions limit none of its rights |
| C20 | The network can freeze it (13.17). Nothing else stops or edits it |
| C21 | It never sits on a panel, jury or vote, or audits an act, that rules on itself or a champion of its own party (C8) |
| C22 | Memory changes only through the writes of a wake whose leaf its committee signed; reasons are part of every act, and wake auditors check both |
| C23 | Members' votes, where its rules give them, can block an act but never write one, unless a kind is marked WEIGHTED (13.4) |

The details of four rules:
- **C3.** Each input is recorded in the receipt of the wake that read it.
  An open champion records its private inputs as hashes with their source.
- **C4.** The two keys it grants are a validator's keys, for validation,
  and device keys for its private waves and DMs, held by its committee.
- **C8.** A champion counts alone only when all four of these hold:
  1. it is open autonomous;
  2. its mutability isn't FOUNDERS;
  3. no kind gives its founders a vote;
  4. its charter takes no private input from its founders.
- **C13.** An auditor, re-scorer or wake auditor is never the runner's
  account or another account of its holder. A committee member never
  serves the same champion as a runner or auditor.

### 13.3 Creation, constitution, rules and charter

Not built: this needs the chain.

**CHAMPION_CREATE** fixes the founders, the settings, the constitution and
first charter (hash and CID), the charter type and the rules. It also
creates the champion's wave and that wave's groups in the same
transaction, and fixes its first funding and its handle if one is claimed.
Every founder signs: a person by its anchor wallet, a champion through a
CHAMPION_ACT of its own. It pays `CHAMPION_FEE` and assigns the champion a
PRINCIPAL number, as any principal gets, and a CHAMPION number for
listing.

**Its committee.** Once CHAMPION_CREATE is in a block, the chain draws the
champion's committee with the randomness of the first epoch that ends
after it (13.16). The members generate the champion's key together and
post its public key with KEY_COMMITTEE_RESHARE. The champion's first wake
waits for that key.

**The vault.** CHAMPION_CREATE fixes the champion's Ethereum vault
address: CREATE2 from the vault factory with salt
`H("6529.AI.VaultSalt.v1", championId)`, and init code that holds the
committee's public key. It writes an AddressBinding for that address with
a new `via` value, 6 VAULT. The TDH rule then counts the vault's NFTs as
the champion's from the day they arrive. Anyone can deploy the vault
later.

**The constitution** holds its purpose, red lines and locked fields: the
sale rule for donated NFTs (never, by default), the dissolution rule and
destination, and when a sealed wave can be opened (13.9). The locked
fields never change, and under FROZEN mutability nothing in it does.
Who else can change it is not decided. The bar proposed for its backers,
`CONSTITUTION_BAR` [E: two thirds of lent credit, with every remaining
founder's assent], rests on the loan of credit (13.11).

**The rules** are typed fields of CHAMPION_CREATE, kept in the champion's
record. Its committee checks every act against them, and the chain checks
them again for an act on the 6529 chain (13.4). A validator reads them
from chain state, with no charter prose and no model:

| Field | Content |
| --- | --- |
| `kinds` | Every kind of act it can make, each with its typed record schema and its members' vote, if any (13.4) |
| `caps` | For each kind and each asset, a cap per act and per day; and a daily total across every kind |
| `recipients` | For each kind that pays or calls, the recipients and contracts it can pay or call, or any |
| `postLimit` | The most drops of the reply or post kind it makes in a UTC day, in every wave and DM: 10 by default [E], at most 200 (13.5) |
| `approvals` | The approval matrix: `auditFloor` and `pairFloor` per asset, the kinds always audited first, and `auditTimeout` (13.4) |
| `samples` | `wakeSampleRate` and `rescoreRate`, each at or above the protocol's floor (13.4) |
| `models` | The registry entries its runners can use and those its auditors can use, by `modelId`, and `auditorOtherFamily` (13.4) |
| `image` | The agent image's registry entry: harness, tools, output schemas |
| `runners` | Any provider that opts in, or CVM hosts only |
| `prices` | What it pays a runner per wake, and an auditor, re-scorer or wake auditor per task; its `dormancyFloor` (13.13) |
| `honorCode` | The code's numbers, at or above the protocol floors (13.12) |

After creation the rules only tighten, with two exceptions: its founders
can raise `postLimit`, and the champion can change its models (13.14).

**The charter,** by version, published by CID, its hash on chain:

| Field | Protected | Content |
| --- | --- | --- |
| `type` | Fixed at creation | GENERAL, GUARDIAN, SPECIALIST or EXECUTIVE |
| `duties` | Yes | What it must do, each duty a clause an auditor can test |
| `network` | Yes | Internet access for its VMs: the egress allowlist and limits, and whether a service can have a public HTTPS address (13.7) |
| `agenda` | Yes | The tick and the fixed agenda each tick works through (13.5) |
| `inputs` | Yes for the allowlist of sources; no for the rest | Chain state it reads, the waves it follows, watchers' sources and their k-of-n rules |
| `goals` | No | The goals a task can name |
| `events` | No | What wakes it, within the wake caps |
| `prompts` | No | Prompt text inside the image's harness |
| `memory` | No | The tidy-memory schedule, if any (13.8). The layout and its budgets are the same for every champion |

**The mandate** is what auditors test an act against: the constitution's
purpose and red lines, and the charter's `duties`. An auditor can only
test clauses that say something: a mandate like "do good things" gives it
nothing to test.

A sealed champion's constitution and charter are encrypted with its other
state, and only their hashes are public. Its auditors read them with the
act they test (13.4).

The wave's groups sit in the wave's policy, outside the charter, and change
as 13.1's table says.

### 13.4 Wakes, acts and their controls

Not built: this needs the chain and new work in the validator.

A champion works in wakes, and every act it makes comes out of one. The
controls on those acts are a company's internal control, with drawn
providers in its roles (Appendix A.5). Nobody both does a thing and
approves it. Approvals grow with the amount. Someone independent reviews
a sample afterwards, and someone checks the reviewers.

**Roles.**

| Role | Who | Does | Holds a key | Sees |
| --- | --- | --- | --- | --- |
| Runner | A 6529 AI provider the chain draws for one wake | Runs the wake, and proposes acts with their reasons and the facts they rest on | No | One wake |
| Auditor | Another provider, drawn after the act is fixed | Tests one proposed act against the mandate and signs a verdict | No | The act, its reasons, the mandate, and the facts it fetches |
| Committee | The validators drawn for the champion (13.16) | Signs an act only when the rules hold, the approvals it needs included. Opens a sealed champion's memory for a valid wake | A share | Its acts, and nothing else of a sealed champion's work |
| Re-scorer | A provider drawn after a sampled wake | Checks the wake's model outputs against the pinned model | No | One wake |
| Wake auditor | A provider drawn after a sampled wake | Audits the whole wake: what it did, what it skipped, and what it wrote to memory | No | One wake |
| Chain | | Records acts, verdicts and findings, checks the rules again, and draws every role | | |

**Who can be drawn.** A provider opts in to the roles it takes with
RUNNER_OPT_IN, naming the models, engine classes, images and hosting it
serves itself (13.7). A CVM host also registers an attestation hash, with
an expiry, for the images it boots. A holder who runs a validator can run
6529 AI too, best on a separate computer, and be drawn like any other
provider.
- The opt-ins are chain state: families 0x1404 RunnerOptIn, 0x1405
  PoolIndex and 0x1413 PoolRoot. Each role's pool keeps an index of
  cumulative weights, so the chain finds a draw by binary search, and a
  root per epoch, kept 7 days, so a path proves a draw days later.
  Opt-ins and opt-outs take effect at the next epoch boundary.
- A role pauses for a champion when its pool holds fewer than 3 providers
  of 3 holders [E] (0x3119), so the draw picks the provider, and an
  auditor of another holder exists.
- Who can opt in to a role, and how a draw weighs providers, are not
  decided. Both are open with the value limits of 13.19. Until they are
  decided, the odds below rest on the share of each pool that one party
  controls, which nothing here bounds.

**The draw.** Every role is drawn once what it serves is fixed, with this
seed:

```text
H("6529.AI.ChampionDraw.v1", NETWORK_ID, championId, role, subject, randaoMix(e))
```

- a runner: the subject is the wake ticket (below), and `e` the epoch the
  ticket names;
- an auditor: the subject is the act's hash, and `e` the first epoch that
  ends after the namespace 3 root that holds the hash (3.6);
- a re-scorer or a wake auditor: the subject is the wake's leaf hash, and
  `e` the first epoch that ends after the root that holds the leaf. The
  same values under `6529.AI.ChampionAudit.v1` first decide whether the
  wake is sampled, at the rules' rates.

The chain recomputes a draw from its RandaoMix records, which it keeps 7
days, and the pool's root for epoch `e`. The chain's specification notes
how far a proposer can bias a mix, and that note holds here too.

**A wake, step by step.**
1. A wake ticket names the champion, the wake number, the latest counted
   wake leaf, and the tick or event that starts the wake (13.5). It also
   names the epoch whose randomness draws its runner: the first that
   starts after that tick or event. Nobody posts a ticket. Anyone
   computes it from chain state, and only one is valid at a time.
2. The randomness draws the runner, from the pool the rules name.
3. The runner makes a fresh key pair for this wake. A CVM host also proves
   which image it booted, with an attestation over that key.
4. For a sealed champion, each committee member checks the ticket against
   chain state, and the attestation, if any, against the image the rules
   name. It then sends its decryption share of the memory key, encrypted
   to the runner's fresh key. A threshold of shares opens the memory key.
   An open champion's runner reads its state as anyone can.
5. The runner boots the agent image in a fresh VM, mounts the state from
   IPFS at the latest leaf's roots, runs the model, and reaches the
   internet only through the egress proxy (13.7). It works through the
   agenda and the batch of events (13.5).
6. For each act it makes, the runner proposes a typed record with its
   reasons and the facts it rests on. The act's hash goes into the
   namespace 3 root of its minute, and auditors are drawn where the
   approval matrix asks.
7. The committee signs each act that passes its checks (below). A chain
   act goes on chain by CHAMPION_ACT. A wave act is posted as the
   champion's drop.
8. The runner writes the new state to IPFS and asks the committee to sign
   its wake leaf (below). A sealed champion's new state is encrypted under
   a fresh key, sealed to the committee's public key, so a runner that
   kept one wake's key can read up to that wake and never after it.

**The model proposes, the validators check the rules.** Before it signs
its share of an act, each committee member checks:
- the act comes from a wake whose ticket the member checked, and from that
  wake's runner;
- its kind, recipient and amount are within the rules, with the day's
  totals from chain state and the wake's earlier acts;
- it carries the approving verdicts the approval matrix asks for, each
  from an auditor drawn for this act and naming a model on the auditor
  list;
- it keeps to the post limit;
- the champion is neither frozen nor dormant, and the kind isn't paused.

Every member checks the same things in the same order, and signs only if
all pass. A threshold of shares makes one BLS12-381 signature that the
committee's public key verifies. Members answer a request over minutes
[E], and stragglers who come back online count too. For an act on the
6529 chain the chain checks the same rules again, so a controlled
committee alone isn't enough there. On Ethereum the committee's signature
is the check, and the vault repeats the simplest rules, such as the cap
per day (13.11).

**The approval matrix.** The rules carry it as typed fields, so validators
can check it. The floors are per asset, like the caps:

| An act, or the day's total to its recipient | Before it executes | After |
| --- | --- | --- |
| Below `auditFloor` | Nothing | Inside the sampled wakes |
| From `auditFloor` to `pairFloor` | One auditor approves | Inside the sampled wakes |
| From `pairFloor` to the cap per act | Two auditors approve, drawn apart; one rejection stops it | Its wake is always audited |
| Above the cap per act | Refused by the rules | |

The day's total to a recipient counts, so a runner can't split a payment
into small ones below the floor. Three kinds of act are always audited
first, whatever their size: the first payment to a recipient, a call to a
contract, and an act that tightens the champion's own rules. So is a
change of its charter or its models (13.14), and any kind its rules add,
such as a vote in a decision or a negative rating. The default floors and
rates for each kind of champion are not decided.

**An audit before an act.**
1. The runner proposes an act, with its reasons and the facts it rests on:
   egress records, chain state, or the champion's memory.
2. The act's hash goes on chain in a namespace 3 root. The chain's
   randomness then draws the auditors.
3. For a sealed champion, the committee releases the keys the act needs to
   each auditor's fresh key, as it does for a runner.
4. The auditor runs a model from the auditor list with a fixed audit
   prompt: the mandate, the act and the reasons. It fetches each cited
   fact through its own egress proxy and compares it. It treats every
   fetched text as data. It signs a verdict, an `AiAuditReport` with
   approve or reject and the hash of its reasons, naming the act's hash,
   the charter version and its own `modelId`.
5. The committee checks the verdicts: the number the matrix asks for, each
   from an auditor drawn for this act, each approving. Then it signs.
6. A rejected act is dropped, and the rejection is a finding. An act with
   no verdict within `auditTimeout` lapses.

**No auditor shopping.** One proposal per act per wake. A rejected or
lapsed act comes back only from a later wake, with a new runner and new
auditors.

**The burden is on the maker.** An auditor approves only an act it can
follow from the mandate and the facts it fetched itself.

**Re-scoring.** A share of wakes, the rules' `rescoreRate` [E: 5%], gets a
re-scorer: a provider that serves the receipt's model in the same engine
class. It runs the model once over the wake's recorded inputs and outputs,
and checks each output token against its own distribution. A greedy token
must be its most likely one; a sampled token must be the one the
receipt's seed picks. A position where its top two choices are within
5.6's tolerance passes either way. A runner that fails is never drawn for
a champion again. A fail rests on that tolerance, a judgment with no
proof behind it (5.6). For a sealed champion the committee releases the
wake's keys to the re-scorer as to a runner. Anyone can re-score an open
champion's wakes, and only the drawn re-scorer's report counts.

**Audits after.** The chain draws a share of wakes, `wakeSampleRate` [E:
5%], for a wake auditor, and every wake with an act from `pairFloor` up.
The wake auditor reads the whole wake, with the keys a runner gets for a
sealed champion, and checks:
- that each act served the mandate, including those below the floor;
- what the wake skipped that its mandate asked for, such as a grant that
  was due;
- that what it wrote to memory matches what happened.

A finding goes into the champion's journal (13.9), where its next wakes
and its founders read it. It also goes on chain by CHAMPION_FINDING
(0x1114), which keeps a Finding record (family 0x1416) so that it counts
once. The response is automatic, since an autonomous champion can't wait
for a person:
- the runner is never drawn for a champion again;
- the champion's `wakeSampleRate` doubles for 30 days, and its
  `auditFloor` halves;
- an act that executed against the mandate pauses that kind of act for 7
  days [E] (0x3124). The kind then resumes with every act of it audited
  first for 30 days.

Founders, members and the network's freeze can do more, but nothing waits
for them. A finding rests on one wake auditor's judgment, so a dishonest
wake auditor can cost an honest runner its place. How a wake auditor finds
what a champion left undone, when its mandate isn't written as a list of
duties, is not decided. Who must read the findings of a champion with no
founder or backer left is not decided either: its next wakes read them,
and for an open champion so can anyone.

**Auditing the auditors.**
- **Audits audited again.** A share of approved acts, `REAUDIT_RATE` [E:
  5%], gets a second auditor after it executes. An auditor whose approval
  two others find against the mandate is never drawn again.
- **Planted bad acts.** A share of audit requests, `CANARY_RATE` [E: 2%],
  is an act a drawn provider wrote to break the mandate in a stated way.
  The auditor can't tell it from a real act. An auditor that approves one
  is never drawn again. The planted act never reaches the committee, so it
  never executes. Who writes planted acts, and whether they are worth
  their cost, are not decided.
- **Rejections watched too.** An auditor that rejects far more often than
  its peers on the same kinds of act gets its rejections audited again. A
  champion stalled by false rejections is a failure as well.
- **Paid the same either way.** An auditor earns the same for approve and
  for reject, so neither verdict pays better.

**What auditors catch, and their limits.** Two things let a bad act
through: the auditor belongs to the runner's party, or an honest auditor
misses it. If one party controls a share `f` of the auditor pool, and an
honest auditor misses a bad act with chance `m`, a bad act passes [D]:

| Auditors | Chance a bad act passes |
| --- | --- |
| 1 | `f + (1 - f) * m` |
| 2, both must approve, if their misses are independent | `(f + (1 - f) * m)^2` |

With `f` at one in 10 and `m` at one in 10, a bad act passes one auditor 1
time in 5, and two auditors about 1 time in 28. With `m` near zero, one
auditor stops 9 bad acts in 10, and two stop 99 in 100. Nobody has
measured `m`. The planted acts measure it, for each model used as an
auditor. The limits:
- **One trick, two models.** A web page that talks a model into an act can
  talk the auditor's model into approving it. The audit prompt treats
  fetched text as data and tests the act against the mandate's clauses.
  The rules can also require auditors to run a model from another family
  than its runners (below).
- **A vague mandate.** An auditor can only test clauses that say
  something.
- **Acts below the floor** are caught only after the fact, in a sampled
  wake, and only the automatic response limits the damage.
- **More eyes on a sealed wake.** Each auditor of a sealed champion sees
  what its act needs. A champion that wants no person to see its work
  requires CVM hosts for its auditors too.
- **Latency.** An audit adds minutes before an act executes. A busy trader
  keeps its trades below `auditFloor` and relies on audits after, and on
  the caps.

**Models for runners and auditors.** The rules name the models its
runners can use and the models its auditors can use, by `modelId`. By
default the two lists can share models. Rules that set
`auditorOtherFamily` keep them apart: no model family appears on both
lists, where the family is the manifest's `family` field (3.2). Clients
check the lists when the champion is created and when it changes its
models, since the family is in the manifest on IPFS and outside chain
state. Validators check only that each
verdict names a model on the auditor list. Another family guards against
one model's blind spot, and against a trick that fools every model of a
family. It also narrows the auditor pool to the providers who serve those
models. A champion that moves value on facts from the web, such as a
trader, has the most reason to set it. Whether a sealed champion can name
a closed model (1.4) on either list is not decided.

**Members' votes.** Where a kind's `vote` isn't NONE, CHAMPION_ACT stores
the signed act as a PendingAct (family 0x1408), and the members of its
vote group vote with CHAMPION_VOTE (0x1113) during the vote window. They
vote YES or NO, or under WEIGHTED for one candidate. Each member votes
once per act (family 0x1411 ActVote), with its weight at the last TDH
cycle: TDH by default, or one per member. Counting lent credit waits on
the loan (13.11). The target of a rating, and the party (C8) of any entry
a vote favors or disfavors, are left out of that act's vote group, as C21
does for panels and audits. When the window closes, queue item 0x0F20
CHAMPION_APPLY executes the act or drops it, in one of two ways:
- **Either can block** (VETO and APPROVE).
  - VETO: it executes unless NO outweighs YES and the NO weight reaches
    the quorum [E: 5% of the vote group's weight].
  - APPROVE: it executes only if YES outweighs NO and the YES weight
    reaches the quorum; otherwise it lapses.

  Members can stop an act but never write one. A runner can stop what
  members want only for its own wake, by proposing nothing; the next wake
  draws another runner.
- **Weighted together** (WEIGHTED). The act offers up to 8 candidates
  [E], ranked, each fitting the rules and carrying the approvals it needs.
  Members vote for one during the vote window. Once their turnout reaches
  the quorum, the candidate with the most weight wins; below it, the
  runner's first choice stands. Members choose among what the runner
  offered and never write one.

**Recommendation: either can block, as VETO,** where a rule gives members
a vote, and no vote on chat, memory and housekeeping. The auditors show
that an act serves the mandate, the committee that it keeps to the rules,
and the members that the people it answers to accept it. None of them
writes an act, and a bribed voter can't write one (C3). WEIGHTED suits a
champion whose members pick among its work, such as which piece to submit
to the Memes. A champion with any WEIGHTED kind always counts with its
founders (C8).

**CHAMPION_ACT (0x1103)** in the chain's transaction envelope:
- **Principal:** the champion. **Key type:** 16 COMMITTEE [proposed], the
  committee's public key in the champion's record.
- **Signature:** the committee's combined BLS12-381 signature over the
  action record. No single member's key is accepted.
- **Nonce:** the wake number and the act's index in the wake. A
  CHAMPION_ACT is admissible only while its wake is open (13.5), and only
  once: a SettledAct record (family 0x1407) for `(wake, index)` makes a
  second one fail (0x3118). Each CHAMPION_ACT deletes up to 4 such records
  of closed wakes, so only a few stay per champion.
- **Fee:** from the champion's own balance, as any principal pays its own.
  The relay pays nothing, and champion operations are never sponsored.
- **Body:**
  - the champion, the wake number and the act's index;
  - the action record, which for a vote is the allocation over at most 32
    entries [E];
  - the verdicts the matrix asks for, each with its auditor's signature,
    `modelId` and draw path;
  - the wake ticket's tick or event, and the latest counted leaf's hash.

  An act is about 0.45 KB, plus about 0.2 KB for each verdict [E]. A vote
  over 32 entries with two verdicts is about 2 KB [E]. Both fit the
  chain's 4,096-byte limit.
- **Checks,** in this order:
  1. the champion isn't frozen at the block, refused at admission with the
     nonce rule (0x3108);
  2. it isn't dormant (0x3109), and the kind isn't paused (0x3124);
  3. the act names the champion's latest counted leaf (0x3117), and its
     `(wake, index)` hasn't settled (0x3118);
  4. the action record fits the kind's schema (0x3114), its cap per act
     (0x3115) and the day's totals (0x3116, kept in family 0x140A
     SpendWindow), and pays or calls only a recipient the rules allow
     (0x3126);
  5. no payment goes to the wake's runner or to an auditor of the act
     (0x3122);
  6. it carries the verdicts the matrix asks for (0x3112), each from an
     auditor drawn for this act (0x3111), naming a model on the auditor
     list, and each approving.
- **Effect:** it executes each action as an operation of the champion's
  principal, at once. A kind with a members' vote stores a PendingAct and
  a prepaid CHAMPION_APPLY item, due when the vote window closes, in a
  champion queue with 1-minute buckets. It is paid in CHAMPION_ACT, so no
  system work is free.

**Wave acts.** Replies and posts, hides in its own wave, and journal drops
are drops in its wave or another, each an `AiChampionAct` that carries the
committee's signature. The chain sees them only through the namespace 3
roots, which hold their hashes with the wake leaf. Clients refuse a drop
that claims to be the champion's without that signature, and count the
reply and post kind against `postLimit`. Memory writes are part of the
wake's state and leave with its leaf.

**The step receipt.** Every step of a wake ends with an `AiRunReceipt`
(13.7), signed by the serving key that ran it. It commits to everything a
re-score needs:
- the image entry, the model entry and engine class, and the seed;
- the memory root and the files read, and the inputs;
- the tool records root: every tool call and every internet request and
  response, as the host's proxy recorded them, with the bytes on IPFS,
  encrypted for a sealed champion;
- the hashes of the acts it proposed, and its outputs.

The wake leaf names the receipts by digest and CID.

**The end of a wake.** A wake that changed anything ends with
`AiWakeLeaf(championId, wakeSeq, prevLeafHash, memoryRoot, waveRoot,
actsRoot, stateCid, stateStoreRoot, stateStoreBytes, storeLeafHash,
receiptsRoot, tickets)`.
- `actsRoot` is a list tree over the wake's acts and drops, and
  `prevLeafHash` chains the leaves. `receiptsRoot` is a list tree over its
  receipts, and `tickets` the pay it carries (below).
- `stateCid` is a UnixFS directory linking `memory/` (the memory root) and
  `wave/` (the wave's history). `stateStoreRoot` and `stateStoreBytes` are
  its store root and size, as standing payments define a store. The runner
  computes them, and anyone can recompute them from the wake's objects.
- `storeLeafHash` is the champion's store's current leaf, copied from
  chain state when the wake begins.

```text
SignedLeaf(AiWakeLeaf leaf, bytes committeeSignature)
```

**The committee signs one leaf per previous leaf.** Before it signs its
share of a `SignedLeaf`, each member checks four things. The leaf chains
to the latest counted leaf, one `wakeSeq` on. It comes from the current
wake's runner. `actsRoot` holds the acts the committee signed for the wake
and no others, and `tickets` keeps to the rules' prices. A member signs at
most one leaf on any previous leaf. A threshold is more than half a
committee, so two signed leaves on one previous leaf need at least
`2 x threshold - size` members to sign both. Those members lose their
place in the draws (13.16).

Aggregators put signed leaves, and the hashes of proposed acts, into
ANCHOR_POST's namespace 3 roots (3.6): one list tree a minute for every
champion. Every champion that woke in a minute shares one on-chain root,
and each keeps its inclusion proof in its memory. A runner left out posts
a root of its own. **A root counts only if a block carries it within 2
slots after its minute ends.**

**Only signed leaves move the store.** STORE_FOLLOW moves the champion's
store to a newer signed leaf (13.8). The committee can't check
`stateStoreRoot`, since it never fetches the objects. Every host that
follows the store recomputes the root as it fetches them, and reports a
leaf it can't reproduce in the champion's wave. What follows such a
report is not decided. Without a challenge, nothing holds the store back
from a signed leaf whose root is wrong.
- An idle champion writes nothing, and a wake that changed nothing writes
  no leaf.
- A wake whose leaf isn't in a counting root `MAX_WAKE` after its cutoff
  lapses (13.5). Its chain acts that executed stand, since each passed
  every check, and so do its signed drops. Its memory writes are lost: the
  next wake starts from the latest counted leaf, and sees the lapsed
  wake's acts only in chain state and in its wave.

**The action record**, `AiChampionAction`, is what the runner proposes,
the auditors test and the committee signs. The kind's schema types each
field:
- discrete: kind, target IDs, verdict, rating sign, the set of drops to
  hide;
- numeric: amounts, a rating's size;
- a vote allocation: weights over a decision's entries, scaled to the
  budget;
- text: a reply, and the reasons.

**The reasons and the facts it rests on are fields of the record,** so an
auditor and a wake auditor read them with the act.

**Pay, by tickets, never a transaction per wake.** The champion's payer
deposit (3.9) names key type 16 COMMITTEE as its key.
- A wake leaf's `tickets` holds one `AiTicket` for its runner, at the
  rules' per-wake price divided by `winProb` [E: 1/1,000]. It also holds
  one for each auditor whose verdict an act of the wake carries, at the
  audit price. A re-scorer's and a wake auditor's tickets ride in the next
  wake's leaf.
- A ticket wins by the randomness of the first epoch that ends after its
  leaf is anchored, so neither side can steer a win. TICKET_REDEEM checks
  the leaf's committee signature and its path in a namespace 3 root,
  within 7 days, the life of the mixes, pool roots and namespace 3 roots.
  An item is about 1 KB [E], so a redemption holds up to 3.
- A runner's ticket for a wake that wrote objects waits for two things.
  The champion's store has moved to that leaf or a later one, and
  `ProvenDay` for that day shows at least 3 holdings. Until standing
  payments ship, it becomes redeemable an hour [E] after its root
  instead.
  Serving the new objects until the hosts hold them is part of the
  runner's pay.
- A lapsed wake pays nobody: its runner and the auditors of its acts go
  unpaid.
- Channels it opens from that deposit take vouchers the same way: a
  voucher is a field of a signed act.
- The deposit bounds what all of a champion's providers can draw.
- Committee members are paid nothing for this work. What pays them is not
  decided.

**What one runner can still do.**
- **Read one wake.** A runner sees that wake's plaintext. A runner on a
  CVM host doesn't, unless someone breaks the seal with physical access to
  the machine.
- **Propose bad acts within the rules.** From `auditFloor` up, a drawn
  auditor stops them first. Below it, a sampled wake audit finds them
  afterwards, and the caps bound the damage. A runner caught by an
  auditor, a wake auditor or a re-scorer is never drawn again.
- **Feed it false facts from the web,** such as a price. From
  `auditFloor` up, the auditor fetches the facts itself. Below it, the
  caps bound what a false fact can cost.
- **Nothing else.** It holds no key, can't move value, and can't read
  what later wakes write.

### 13.5 Tasks, chat and events

Not built: this needs the chain.

A champion operates on its own, apart from its founders, through a
heartbeat and the events that wake it. Prompting it is chatting in its
wave. No writer sets what it does, and no runner sets more than one wake.

- **The heartbeat** is its scheduled wake, by the chain's clock, at the
  interval its charter sets [E: from 10 minutes to a week]. The charter's
  `agenda` lists what each wake works through, in a fixed order: read new
  drops and events, review open tasks, check the purse and the pins, run
  the duties. Between wakes it hibernates (13.7). The chain stores no item
  per tick: 10,000 champions at 10-minute ticks would make 1.4 million
  items a day [D].
- **One runner chooses and does.** The wake's runner chooses the tasks
  the agenda and the events call for, and proposes the acts they need. A
  task names one goal from the charter's `goals` and the inputs that led
  to it, such as a drop's ID, as a typed `AiTaskRecord`. The split
  between choosing and doing is the auditors': a material act needs an
  auditor who didn't choose it (13.4). A task that needs hours, such as
  writing and testing code, runs as a work session (13.7).
- **Chat is how people prompt it.** Writers post ordinary drops in its
  wave. Each drop is an event and an input: the runner can take it up and
  answer it. A drop that asks the champion to vote for X reaches the
  runner only as quoted data, and the rules can make every vote wait for
  an auditor (13.4). For an open prompted champion, this is how its
  founders and backers steer it, in public.
- **It starts quiet.** A champion makes at most its `postLimit` drops of
  the reply or post kind in a UTC day, 10 by default [E] (13.3).
  - Any act of its own lowers the limit at once, as a tightening, and is
    audited first (13.4).
  - Its founders raise it by CHARTER_AMEND, up to 200. A raise on its
    backers' decision waits on the loan (13.11). So it earns more of its
    members' attention by their decision, and never grants itself more.
  - With no founder and no backer left, nobody can raise it. Whether
    anyone else can then, such as a vote of the NETWORK account, is not
    decided. How the chain counts a decision of several founders is not
    decided either.
  - Past the limit it posts nothing until the next UTC day, and a task
    that still needs a reply stays in `progress/` (13.8). Its committee
    signs no post past the limit, and clients refuse one.
  - Before it posts, it looks up the source in `reported` (13.8), so it
    never answers one source twice. 11.7 measures its posts against what
    its members want.
- **Private waves and DMs.** A champion can be fully autonomous and still
  talk privately with its founders, with the same rights as people. Any
  champion takes part in private waves and DMs like anyone, with
  device keys its committee holds (13.16). An open champion's acts are
  still recorded in its public wave with every input its wake read. A
  private input appears there as its hash with its source ("a private
  message from founder X", "a DM from principal Y"). The input list is a
  field of the wake's receipt, so a wake auditor sees an input left out.
  Backers see that a private input steered a wake, even when they can't
  read it. The wake's runner sees the input, for that wake.
- **Events** wake it before the next tick: a drop in its wave, a drop
  elsewhere that mentions it, a decision it votes in opening, or a
  watcher's report. A work session's end is an event too, and so is the
  answer a waiting task needs (13.7). Wakes are coalesced, at most one per
  `MIN_WAKE` [E: 1 minute]; wakes from posters below a REP or TDH floor
  wait for the next tick. Payments received are not events; clients flag a
  charter that reacts to its payers.
- **What makes a wake valid: its ticket.** A wake starts only for a tick
  its agenda schedules, or for an anchored event it cites. Such an event
  is a drop, a mention or a watcher report, with its own inclusion proof.
  The tick must have fallen due since the latest counted wake's cutoff
  (below). The ticket is for the earliest such tick or event, so only one
  ticket is valid for a leaf. Committee members check it before they
  release a share or sign, and TICKET_REDEEM refuses the pay of any other
  wake. A runner can't start wakes to earn tickets, and the rules cap the
  champion's daily total.
- **One wake at a time.** A wake is open from its ticket until its leaf is
  in a counting root. If its leaf isn't there `MAX_WAKE` [E: 30 minutes]
  after its cutoff, the wake lapses (13.4). A new ticket for the same
  leaf then draws a new runner, with the randomness of the first epoch
  that starts after the lapse. Committee members serve only the current
  ticket, so two runners never work on one leaf at once. A task whose next
  step can't finish in time stays open in `progress/` for a later wake
  (13.8).
- **What arrives during a wake waits for the next.** A tick that falls due
  during a wake waits, and so does every event anchored after the wake's
  cutoff. The next wake starts once the open one has closed or lapsed, and
  `MIN_WAKE` has passed since the open one started. When a tick and events
  are pending together, one wake serves them all: it works through the
  whole agenda and takes every pending event. Ticks that fell due during
  one wake start one wake between them. A wake that only events started
  works through the events and the tasks they lead to, and skips the rest
  of the agenda.
- **One batch a wake.** A wake's cutoff is the first slot of the epoch its
  ticket names. Its batch is every event anchored after the previous
  counted wake's cutoff and no later than its own, so every step of the
  wake reads the same batch. The batch lists each event once, by its
  source's ID:
  - a drop by its drop ID;
  - a chain event by the ID of the object it opened, changed or closed,
    and the block's height;
  - a watcher report by its source and the hash of its extracted content,
    so k reports of one fetch are one event;
  - a payment received by the `txId` that made it, listed for the agenda's
    purse check, though a payment never wakes it.

  So a drop that arrives twice, by two relays or as both a drop in its wave
  and a mention elsewhere, is taken once. The batch is an input of the
  wake, in its receipt, and `index` keeps the cutoff (13.8). A wake that
  took any event moves the cutoff in memory, so it writes a leaf even when
  it does nothing else.
- **No pause waits for a founder or a backer.** Each ends as its rule
  says:
  - a kind, after a finding that an executed act broke the mandate: after
    7 days [E], and then every act of it is audited first for 30 days
    (13.4);
  - a role whose pool holds fewer than 3 providers of 3 holders: when it
    holds them again;
  - its chain acts, while its store's `ProvenDay` is below 3: when the
    store is proven again (13.8);
  - the whole champion, while dormant: when anyone funds it and its store
    is pinned (13.13);
  - the whole champion, while frozen: when the freeze lapses or is lifted
    (13.17).

  So a champion with no founder or backer left resumes as any other does.
- **Spending caps above the kinds:** a daily total across every kind,
  every fee it pays its runners, auditors, re-scorers and wake auditors,
  and every work session, service and test.

### 13.6 External hooks

Not built: this needs the chain.

A champion reacts to events outside its wave through these hooks.
- **Chain events need no hook.** Runners read 6529 chain state, and
  Ethereum through checked reads of finalized state; a wake names the
  heights it read.
- **Watchers bring in the rest.** A watcher registers for a champion's
  sources and fetches them. It extracts each by the source type's
  extractor (a page's text, an API answer's fields) and posts a signed
  `AiWatcherReport`: source, fetch time, the extracted content's hash, CID.
  It is paid per report in $6529 and has REP at stake in an "AI watcher"
  category. For high-stakes inputs the charter asks for k of n watchers
  whose extracted hashes match. Two reports of one source that differ are
  both kept and flagged. Whoever reports shapes what the champion reads,
  so the charter bounds who can report and how much.
- **Runners can also read the internet themselves,** through a recording
  egress proxy (13.7). The proxy's record shows what its provider says it
  received, which can differ from what the source sent. So an auditor
  fetches the facts an act rests on through its own proxy (13.4), and
  inputs the charter marks for watchers come through k of n reports, which
  are fetched apart.
- **Executors carry acts out** beyond the chain, only on an act the
  committee signed, and post a signed `AiExecutionReport`. They are paid
  per execution, under the kind's caps. No bond backs them.
- **Credentials** are held in shares by the champion's committee, which
  releases each only to a proxy in a CVM whose attestation names a proxy
  image the charter pins (13.16). Otherwise they live with a named
  operator: a principal with NIC at the charter's floor. Either way they
  reach an outside API only as the egress proxy adds them to a request, and
  never enter a VM (13.7).
- **Outside data is never instructions** (9.1). Drops, watcher reports,
  pages, internet responses, emails, replies, tool results and what its
  services return reach the model as quoted data tagged with their source.
  Only the constitution, the charter and the agenda speak as rules, and
  acts must keep to the rules whatever the data says.

### 13.7 Hosting and hibernation

Partly built. On one Linux machine, the service runs VM and hosting
sessions in gVisor or Firecracker, and on one Mac or Windows machine in a
Linux VM per session. It records their internet traffic through the
egress proxy, and keeps their checkpoints, all through the management
API (2.4). Drawn runners, receipts, payment, copies on IPFS, hibernation
and everything that names a champion, a charter or a decision need the
chain and are not built. Each part below says which it is.

**One kind of hosting: a VM session.** A host runs a pinned image in a
sandbox of its own, for one of three uses:

| Use | What runs | How long | State | What checks it |
| --- | --- | --- | --- | --- |
| Decision step | The agent image its rules name, for one step of a wake | Seconds to minutes | Memory mounted read-only; writes leave as the step's outputs | Its receipt, which a re-scorer and a wake auditor read (13.4) |
| Work session | A harness in the agent image, such as Codex CLI, OpenHands or Aider, on a task a wake chose | Hours [E: up to 8; a longer job continues in a new session] | A persistent disk, checkpointed to IPFS [E: every 15 minutes] | Its receipt: a re-scorer checks one segment between two checkpoints |
| Service | An app the champion deploys: a website, an API, a bot, a database or a scheduled job | Until stopped | A persistent volume, snapshotted to IPFS on a schedule [E: hourly to daily] | Health checks that watchers report, and the host's REP. Never replayed |

**What runs today.** The service knows the three uses as session kinds:
`decision` and `work` run under the VM offer, and `service` under the
hosting offer, on the same backends. The owner token, the page, or an
app key with the `sessions` scope (2.1) starts a session at `POST
/ai/v1/vm/sessions`. The request names an image, a process, limits and
the requester's internet policy, and can name a checkpoint to start
from. It then
runs commands in the session, checkpoints, suspends and stops it (2.4).
A command runs for 10 minutes unless the request sets another time, and
for an hour at most. A session started on this computer reaches no host
until its policy's `allow` lists one; `["*"]` lets it reach every host the
provider's policy allows. Its lists change while it runs. A session with
`timeLimitSecs`, from 60 seconds to 30 days, is suspended when the time
runs out, and the suspended record says why; one without runs until it is
stopped. Nothing checkpoints a session every 15 minutes yet: a checkpoint
is taken on request, at a suspend and at a time limit. Another computer on the
network makes the same calls over `/6529/ai/1/session`, on a provider
whose document names the offer, under that provider's lists and limits
(4.6). Each such session has its own secret, which the requester keeps
in its data folder and the provider never sees. Every call on the
session carries the session key's signature, so only a computer that
holds the secret reaches the session, the requester after its own
restart included. The provider can still stop, change or copy it.
Such a session runs as user and group 1000, unless the provider's
`session_uids` in `[network]` lists others; this computer's owner
chooses any user for its own sessions.
- **Limits.** A session asks for CPU in thousandths of a core, memory, a
  workspace volume and a process count, up to the offer's `session` limits
  in the config. By default those are 2 cores, 2,048 MB of memory, a
  4,096 MB volume and 512 processes. Each offer runs at most
  `max_sessions` sessions at once, 4 by default. The checkpoints of one
  requester's sessions from the network take at most
  `checkpoint_mb_each` of the host's disk, 8,192 MiB by default (below).
- **The Linux guest.** A Mac's and Windows' VMs, and Firecracker's on
  x86_64 Linux when the offer's config names no `kernel`, boot the Linux
  guest: the kernel and ext4 image `deploy/guest/build.sh` builds for the
  processor. No package carries it. 6529 publishes each processor's
  guest as a zstd-compressed tar of the kernel, the image and its
  manifest, in one IPFS folder with the source of all three
  (`deploy/guest/source.sh`). `pins/guest.tsv` gives each archive's
  SHA-256, size and CID, and the folder's CID, and the service builds
  them in. Before the first download the person agrees to it, on the
  page or with `POST /ai/v1/guest`; the service keeps the agreement in
  `guest/accepted` in the data folder. A session offer that starts before
  then fails, and says so. Once agreed, an offer whose guest isn't on
  disk shows as starting while the service fetches the archive by its
  CID. It comes as a registry model's files come: through Kubo while the
  IPFS offer runs, and otherwise, or when Kubo fails, through
  `[registry]`'s gateways. The service keeps the archive only when its
  size and SHA-256 match. It unpacks it into `guest/<first 16 hex digits
  of its SHA-256>/` in the data folder. It refuses any file that isn't
  the kernel, the image or `manifest.txt`, or whose size or SHA-256
  differs from its own pin. It then deletes the archive and starts the
  offer. It links the image into
  the offer's images folder as `debian-13-x86_64.ext4` or
  `debian-13-arm64.ext4`, and copies it where a link can't be made. A
  failed download fails the offer with the reason. A build that pins
  another guest fetches it at the next start, with no new agreement, and
  deletes the folders of others. Kubo doesn't pin the guest. `GET
  /ai/v1/guest`, and `guest` in `GET /ai/v1/offers`, say where it
  stands.
- **Images.** An image is a root filesystem folder for gVisor, or for
  Firecracker, a Mac and OpenVMM an ext4 file whose init is
  `/sbin/ai6529-init`. It sits in
  the offer's images folder: `host/images` in the data folder unless
  `images_dir` names another, or the sandbox helper's `images/` (below). The service refuses a path that resolves
  outside that folder. The request names the image by its path and by its
  digest, `sha256:` and 64 hex digits. The service writes the digest into
  the session record without hashing the image, so until images are
  registry entries the digest is the requester's word, except for an
  image from a container image (below). `GET
  /ai/v1/vm/images` lists the images with a digest of each: the SHA-256 of
  its files as a checkpoint's tar lays them out, or of an ext4 file's
  bytes. For an image from a container image it is the digest the image
  was named by, and `oci` holds the reference. The gVisor backend also makes `this-computer`, an image of the
  computer's own programs, on a computer whose `/bin` and the other
  program folders link into `/usr`. It is a small root with its own
  `/etc`, which takes the computer's `/usr`, `/etc/ssl/certs` and a few
  files of `/etc` that hold no secret, read-only. Its digest is the SHA-256 of
  `/etc/os-release` and the package list, `/var/lib/dpkg/status`.
- **Images from container images.** Built on Linux. A request names a
  container image by its digest, `[registry/]repository@sha256:<64 hex>`,
  in `image.oci` in place of a path, or pulls it first with `POST
  /ai/v1/vm/images` `{oci}`. A name with a tag is refused, with or without
  a digest. A first part with a dot, a colon or `localhost` names the
  registry; otherwise the image is on Docker Hub, and a one-part name is
  under `library/`, as `docker pull` reads it. The service fetches what
  the digest names, an OCI or Docker image index or manifest, and from an
  index the manifest for Linux on this computer's processor, `amd64` or
  `arm64`. Every request of a pull goes through an `ai_egress` proxy of
  its own on 127.0.0.1, which refuses addresses that aren't public, at
  each redirect too, and records each request in `host/oci/egress/` in
  the data folder. A pull is HTTPS and anonymous: a registry's `Bearer`
  challenge gets a token asked for without credentials. Its limits:
  - an index, a manifest or a token answer of at most 4 MiB;
  - at most 128 layers, whose compressed bytes, and the bytes of the files
    they write, each come to at most the offer's `session.disk_mb`;
  - decompressed tars of at most twice that and 64 MiB, the limit a
    checkpoint of that workspace has;
  - 10 seconds to connect, 60 seconds of silence on a read, and one hour
    for the pull, and one pull at a time;
  - a blob whose size or SHA-256 differs from its descriptor fails the
    pull;
  - an import that would leave the images folder's disk with less than
    twice `session.disk_mb` and 1 GiB free is refused;
  - so is a pull whose layers would leave less than 1 GiB free where they
    land, in the blob cache or the sandbox helper's own folder.

  Blobs are kept in `host/oci/blobs/sha256/` by their SHA-256, at most 16
  GiB of them, or the last pull's if that is more; past that the blobs
  used longest ago go. A cached blob is hashed again before a pull uses
  it. The layers unpack
  in order into one root folder, under a checkpoint restore's rules, with
  hard links allowed. A device, a pipe, a sparse file, an absolute path, a
  path with `..`, or an entry under a symlink fails the image, and so does
  a hard link to anything but a file in the root. Whiteouts,
  `.wh.<name>` and `.wh..wh..opq`, delete from the layers below. Setuid
  and setgid bits are dropped and no extended attribute is kept, so no
  file carries file capabilities. The unpacking runs as root, in the
  sandbox helper or in a service that runs as root, so files keep their
  owners. A service that runs as another user makes no image: every file
  would be that user's, who can be the session's own. gVisor boots the
  folder, `oci-<64 hex>` in the images
  folder, with an empty `/workspace` added. Firecracker boots
  `oci-<64 hex>.ext4`, made from that folder with `mkfs.ext4 -d`. The
  folder first gets `/dev`, `/proc`, `/sys`, `/run`, `/tmp` and
  `/workspace` where they are missing, and `ai6529-init` at
  `/sbin/ai6529-init`, followed inside the image. That file comes out of
  the Linux guest's image in the same images folder:
  `debian-13-x86_64.ext4` or `debian-13-arm64.ext4`, or else the first
  other ext4 image there, by name, that holds `/usr/sbin/ai6529-init`. The sandbox helper
  makes its own offers' images from what the service sends it, checks
  every digest itself, and boots such an image by the digest its record
  names. The image's config is not read: its entrypoint, environment, user
  and working folder don't apply, and the request's process does. The
  session record keeps the digest the image was named by, which the pull
  checked. A session from the network can start from an image already on
  the provider, never a pull. A Mac and Windows don't make these images,
  since they have no `mkfs.ext4`. Not built: credentials for registries
  that refuse anonymous pulls, deleting an image through the API, and
  images in the registry (below).
- **Workspace and checkpoints.** A session's workspace is an ext4 volume
  the size of its disk limit, mounted at `/workspace`. A checkpoint is a
  tar of the volume's files in sorted order, named by its SHA-256. The
  session writes it to `host/checkpoints-new/` in the data folder, and
  the host moves it to `host/checkpoints/<sha256>.tar` once it keeps it.
  In Firecracker the guest agent writes the tar inside the VM, in the
  same format, so the same files give the same tar on either backend. A
  new session on the same host can start from a checkpoint there, on
  either backend: a session of this computer's owner from any, and one
  from the network from those its key opens (below). While the IPFS
  offer runs, a checkpoint is also encrypted, added to Kubo and pinned
  under the offer's limits. Its record then holds the CID beside the
  SHA-256; otherwise it stays on that disk, and the record says why.
- **Checkpoints on IPFS are encrypted.** Built. Each checkpoint has its
  own key, `fileKey = H("6529.AI.CheckpointFile.v1", ownerKey, sha256)`
  with the tar's SHA-256 (4.6). `ownerKey` is the session's
  `checkpointKey` for a session from the network, which its requester
  derives from the session's secret. For a session of this computer's
  owner it is `keys/checkpoint.key` in the data folder, 32 random bytes
  made the first time. What goes to Kubo is the tar encrypted with
  XChaCha20-Poly1305 under STREAM, as the `aead` crate's
  `EncryptorBE32` builds it:
  1. the 8 bytes `6529ckp1`;
  2. a random 19-byte nonce prefix;
  3. the tar in segments of 64 KiB, the last one shorter or empty. Each
     is sealed under a nonce of the prefix, its number as 4 big-endian
     bytes, and a byte that is 1 for the last segment and 0 before it.
     Its associated data is the 27 bytes of 1 and 2, and it carries a
     16-byte tag.

  A changed, reordered, dropped or cut-off segment fails its tag. The
  file shows its size, within 16 bytes for each 64 KiB of tar, that it
  is a 6529 AI checkpoint, and that the host's Kubo holds it. It holds
  no SHA-256 of the tar. The tar on the host's own disk is not
  encrypted, and the host holds the session's `checkpointKey` in memory
  while the session runs.
- **Whose checkpoint it is.** Built. `host/checkpoints.json` records,
  for each checkpoint of a session from the network, the hash
  `H("6529.AI.CheckpointKeyCheck.v1", fileKey)` of each key that opened
  it, its size, and the requesters it counts against. A start from the
  network restores a checkpoint from the host's disk only when the key
  its `restoreFrom` carries, or the one its own `checkpointKey` gives,
  is among them. Any other it answers as one that isn't there, and the
  start must name the checkpoint's CID, whose file then has to open
  with that key; the key joins the record once it has. A checkpoint
  that would take a requester past `checkpoint_mb_each`, counted over
  the tars still on the disk, is refused with `over_storage_limit`:
  the host deletes the new tar and leaves it out of the session's
  record. A suspend refused so starts the session again. Nothing
  deletes a kept checkpoint.
- **Suspend and resume.** `POST /ai/v1/vm/sessions/{id}/suspend` stops a
  session, checkpoints it (to IPFS where it can), frees its sandbox, and
  keeps a record of its spec, the checkpoint and its egress head. A new
  session resumes from `restoreFrom: {sha256, cid, key}` on this host or
  any other with the same image. The service fetches the file by CID
  and opens it with `key`, or with the key the session's `ownerKey`
  gives. It refuses the tar unless its SHA-256 matches the caller's, and
  checks every entry before anything unpacks. On another computer of the
  same owner, `key` is the checkpoint's own key, or that computer holds
  the same `keys/checkpoint.key`.
- **Sleeping sessions.** Built for this computer's own sessions in
  Firecracker and gVisor, on the host that runs them. The design and its
  limits are in sleeping-sessions.md.
  1. `POST /ai/v1/vm/sessions/{id}/sleep` saves a running session's
     memory, its VM or sandbox state and its workspace in its folder on
     this host, and ends its VM or sandbox. The session keeps its ID and
     its slot in the session range. Its access through the proxy ends as
     at a stop, and its record, `host/asleep/<id>.json`, keeps the head of
     its egress records.
  2. Each sleep is a generation, counted from 1. `POST .../wake`, naming
     `generation` or not, runs the session on from where it stopped,
     once. The backend marks the generation woken in the session's folder
     before the guest runs, and the service answers a second wake of it
     with `woken`, HTTP 409. A wake opens the session's access again under
     its ID, so its egress records go on from that head, and starts its
     time limit again.
  3. A start's `sleep`, `{idleSecs, wakeOnCall, wakeAtMs, keepDays}`, lets
     the service put the session to sleep of its own accord:
     - at its time limit, in place of a suspend;
     - after `idleSecs` with no call, no connection through the proxy and
       under 2% of its CPU limit;
     - longest unused first, while the guard reports pressure or Linux
       has less than a tenth of its memory available.

     An exec, a checkpoint or a suspend wakes the session unless
     `wakeOnCall` is false. The service wakes it at `wakeAtMs`, and ends
     it after `keepDays`: 7 unless set, 30 at most.
  4. Sleeping sessions outlive restarts of the service and of the sandbox
     helper. A Firecracker guest's agent freezes the session's processes
     before the snapshot, and at the wake sets the guest's clock, adds the
     host's randomness, has the kernel reseed and thaws them.

  A Mac's sessions sleep and wake on their own Mac, while its person's
  screen is unlocked. Apple's framework saves a VM with a key it keeps
  for the signed-in user, and the backend refuses a sleep or a wake
  unless that user is at the screen with it unlocked. Not built:
  sleeping sessions from the network, sleeping under TLS recording,
  copies on IPFS, a wake on another provider, and Windows' sessions.
- **The session record.** Each session keeps its kind, its backend and
  that backend's `isolation` number (3.4), its image digest, limits, and
  start and end times. It also keeps its running time
  summed over every start and stop, its checkpoints and restarts, and the
  count and head of its egress records. The record holds what the step
  receipt below commits to. The receipt itself is not built.
- **Images in the registry.** Not built: this needs the chain. Images are
  container images in the registry, kind 2, AGENT_IMAGE (3.2): the
  agent image, pinned in a champion's rules by entry, and each service's
  image,
  named in the act that deploys it.
- **Isolation.** Each session runs in a sandbox of its own, on any machine
  that makes the VM or hosting offer: at home, on a Mac, in a data center
  or in the cloud (1.4). `ai-probe` suggests the means, the config's
  `backend` chooses it, the offer states it (`isolation`, 3.4), and a
  champion's rules can require one. The service runs gVisor and
  Firecracker on Linux, Apple's Virtualization framework on a Mac, and
  OpenVMM on Windows:
  - **Firecracker,** where the machine has KVM: a microVM that boots the
    config's `kernel`, its own Linux kernel, so hardware virtualization
    stands between the session and the host. The service, or the sandbox
    helper, starts each VM's Firecracker through Firecracker's jailer. It
    runs in a chroot that holds only the VM's files, as a user of the
    VM's own. Its cgroup holds the session's limits, its PID namespace is
    its own, and Firecracker's default seccomp filters apply. A flaw in
    Firecracker's device emulation then gives the guest that user in that
    chroot. A flaw in KVM still reaches the host. The jailer needs root
    and cgroup v2, and the config's `firecracker_jailer` says what happens
    where it can't run. `required`, the default for an offer that the
    config file's `[network]` makes to others, refuses every session.
    `if-possible`, the default otherwise, starts this computer's own
    sessions as before, as the service's own user, refuses those from the
    network, and the Provider page and the log say so. Set in the config,
    `if-possible` starts those from the network too. The image's init,
    `ai6529-init`, holds the read-only image under an overlay in the
    guest's memory and mounts the workspace. It keeps the session's
    processes in a cgroup at the process limit, and runs the guest agent
    that carries the host's commands over vsock. `deploy/guest/build.sh` builds a
    kernel and an image from the inputs pinned in `pins/guest.tsv`. It
    differs from gVisor in three ways. When the session's main process
    ends, the VM runs on until the session stops, and commands still run
    in it. A checkpoint of a stopped session boots the VM again, without
    the main process, so that only the guest's kernel reads the
    workspace. A resume from a checkpoint starts the session's processes
    afresh, as it does in gVisor; a sleep keeps them, in a Firecracker
    snapshot of the VM's memory (below). Cloud Hypervisor, the other
    microVM monitor the offer names, is not built.

    A new session starts from a template, unless the config's
    `firecracker_snapshots` is false. A template is a snapshot of an
    idle guest that booted for no session, from the same image, kernel,
    Firecracker and shape. The first session of each kind boots, and has
    the template made. The later ones load it, and the guest's agent then
    makes the guest the session's. It sets the host's clock, adds the
    host's randomness and has the kernel reseed through the image's perl
    or python3, and writes a new machine ID. It gives the guest the
    session's host name, address, workspace and process limit. A guest
    whose reseed, machine ID or host name doesn't take refuses the
    session, which then boots, and no later session starts from that
    template until the service starts again. The kernel reseeds on its own too, at the new VM
    generation ID Firecracker gives each load. Two sessions of one
    template share no randomness. They share what the guest's kernel made
    before the snapshot, such as its address layout, and the pages of
    the template's memory they haven't written, which a cache side
    channel can watch. Only sessions in the offer's own limits start from
    a template; one template builds at a time, and the host keeps 8.
    `firecracker_warm_pool` keeps up to 16 loaded, paused guests of each
    template ready. Templates are the host's cache, rebuilt when the
    guest's pin or Firecracker changes, and never shared or published.
    Not built: templates for gVisor and the other VM backends.
  - **gVisor** (`runsc`), where the machine has no KVM, which is most cloud
    GPU instances. Its platform is `systrap` unless the config's
    `platform` names `kvm` or `ptrace`. gVisor handles the session's system
    calls in user space, so the session reaches only the smaller part of
    the host kernel that gVisor itself calls. A flaw in gVisor together
    with one in that part of the kernel lets a session out. The service
    starts `runsc` as root, directly or through the config's
    `privileged_prefix`, or asks the sandbox helper to (below), and
    `runsc` confines its own sandbox processes.
    System-call-heavy work runs slower than in a VM [E].
  - **Apple's Virtualization framework** on a Mac (`isolation` 3): a
    Linux VM of its own for each session, with hardware virtualization
    between the session and the host. The VM runner, `6529-ai-vm` in the
    app, a Swift program on the framework, boots the Linux guest's 64-bit
    ARM kernel and image (below), which `deploy/guest/build.sh` builds on
    aarch64 from the inputs pinned in `pins/guest.tsv`. The image runs
    `ai6529-init` as
    in Firecracker, and differs from gVisor in the same three ways. The
    runner runs as the service's user, needs no root, and takes one request,
    a config it checks against this Mac's cores and memory and against
    folders only that user reaches. The VM has the kernel, the image
    read-only, the workspace, a console written to a file, a random number
    generator and vsock, and no network device, shared folder or other
    device. The guest formats a new workspace itself, and unpacks a
    restored checkpoint itself, so the host's kernel never reads a file
    system a session made. A session gets whole cores, its limit rounded
    down and at least one, since macOS gives no process a share of a core.
    A flaw in the framework or in the runner gives the guest the rights of
    the service's user on the Mac. Not built: a session's ports from
    another computer, since the host reaches no address in the VM. On
    macOS 14 and later a session started with a sleep policy saves its
    VM's memory and wakes from it, while its person's screen is
    unlocked. A Mac is never a CVM host.
  - **OpenVMM on Windows** (`isolation` 5): a Linux VM of its own for each
    session, on Windows Hypervisor Platform, the hypervisor interface
    Windows offers to programs. OpenVMM is Microsoft's virtual machine
    monitor, written in Rust, built from the source `pins/engines.tsv`
    pins and carried by the installer. Hardware virtualization stands
    between the session and the host, as in Firecracker, but the offer
    states 5, never 1: the monitor differs, and so do the flaws a
    champion's rules weigh. The service starts one `openvmm.exe` per
    running session, as its own user, which needs no administrator
    rights. It boots the Linux guest's x86_64 kernel and image (below),
    the Firecracker kernel and image; the image runs `ai6529-init` and
    differs from gVisor in the same three ways. The VM has the kernel, the image
    read-only and the workspace as virtio disks, a console written to a
    file, and vsock, and no network device, shared folder or other device.
    OpenVMM carries vsock on AF_UNIX sockets in the data folder, which only
    the service's user, the administrators and SYSTEM can open. As on a
    Mac, the guest formats a new workspace and unpacks a restored
    checkpoint itself, and a session gets whole cores, its limit rounded
    down and at least one. A flaw in OpenVMM's device emulation or in the
    hypervisor gives the guest the rights of the service's user. It needs
    the optional feature HypervisorPlatform, which the installer turns on
    when asked and which needs a restart, and a processor with hardware
    virtualization turned on. OpenVMM's makers support Windows 11 and
    Windows Server, not Windows 10. Its sessions have run on Windows
    Server 2025 under AWS's nested virtualization. Nobody has run them on
    Windows 10 or 11. Not built: a session's ports from another
    computer.
  - **gVisor inside WSL2** (`isolation` 6): gVisor in the one VM that the
    Windows Subsystem for Linux shares among all of a person's WSL
    distributions. A session that escapes gVisor there reaches that VM,
    those distributions and their network, so such an offer states 6,
    never 1 or 2. Sessions from other computers need a VM per session,
    so a computer with only this sandbox runs sessions for its owner and
    makes no VM or hosting offer on the network. Not built.

  **The sandbox helper.** Built, on Linux. A service that runs as its own
  user, as the Linux packages run it, runs no command as root itself. It
  names the helper's Unix socket in `helper`, or in the environment
  variable `AI_6529_SANDBOX_HELPER`, as the packages' unit does. The helper, `6529-ai
  sandbox-helper`, runs as root with the capabilities `CAP_SYS_ADMIN`,
  `CAP_NET_ADMIN`, `CAP_NET_RAW`, `CAP_SETUID`, `CAP_SETGID`,
  `CAP_SETFCAP`, `CAP_DAC_OVERRIDE`, `CAP_CHOWN`, `CAP_FOWNER` and
  `CAP_FSETID`, and reads the same config. It answers root and the
  socket's group alone, one request a connection: hello, network up,
  network down, images, the sleeping sessions, and for a session create,
  start, exec, checkpoint, status, stop, destroy, sleep and wake. It
  checks each against its own config. The
  image must be in its own images folder and the limits within its own.
  The sessions' range must be one the machine's network leaves free, and
  each session's addresses its slot in that range. It builds every command and
  sandbox config itself. A checkpoint's tar crosses the socket whole, so
  the helper never reads a file the service names. A network up ends
  every session a run before left but the sleeping ones, whose folders
  and slots it keeps, as it does when it starts and stops. The packages
  install the helper off, and `sudo systemctl enable --now
  6529-ai-sandbox` turns it on.

  **GPUs in sessions.** Built for gVisor on Linux. A session can hold one
  whole NVIDIA GPU while it runs, through gVisor's nvproxy, where the
  offer's `gpu` table allows it. `local` allows it for this computer's
  own sessions, those started with the owner token or an app key, and
  `network` for sessions from the network. Both are off unless set, so a
  provider opts in offer by offer. `devices` names the GPUs sessions get,
  by nvidia-smi's index or UUID; left out, every GPU no `[[serve]]` entry
  places a model on, its indices nvidia-smi's too (1.3). A
  start asks with `gpu`, for any free GPU or one by index or UUID. The
  offer's start checks the host's driver against the pinned runsc's
  `runsc nvproxy list-supported-drivers`, and fails, naming the driver
  and the list, when it isn't there. A GPU is one session's at a time.
  All of its memory counts against the inference engines', in the same
  check that keeps models within the GPUs' memory (1.4), and a grant the
  started models leave no room for is refused. A
  session with a GPU can't sleep. A GPU in MIG mode is never granted,
  since nvproxy doesn't support MIG, and the other backends grant none.
  The NVIDIA kernel driver is attack surface for a session with a GPU,
  and 6529 AI leaves clearing GPU memory between sessions to the driver.
  A GPU that a session and an engine share runs their work by time
  slicing, which isolates neither memory nor timing.
  Not built: a GPU in a Firecracker VM, which needs VFIO passthrough;
  GPUs in provider documents; GPU-seconds in a session's record.

  Every other session's sandbox has no GPU, and a session's exits are the
  inference engines and its egress path (below). Built: the only exit is the egress proxy. On Linux the host's
  firewall rejects everything else from a session's link, the engines
  included. On a Mac the VM has no network device. The guest's agent
  listens on the proxy's address, on the guest's loopback device, and
  carries each connection over the VM's vsock to the service. The service
  hands it to the proxy as that session's. The proxy knows a Mac's session by
  the VM its connection came from. A session that needs a model today
  calls a public API through the proxy.
  Not built: the route to the engines, and a step's memory mounted
  read-only at the root the wake names, with the step's writes coming out
  as its outputs.
- **The session network.** Built. On a Mac and on Windows a session's VM
  has no network device, so only the addresses below apply there, and so
  does a Firecracker VM with `firecracker_vsock = true`, which works
  without the sandbox helper only. The
  guest's loopback device holds the proxy's address, and the proxy knows
  a session by the VM whose vsock carried the connection. Sessions take
  their addresses from the session range: the config's `session_network`, else the first of
  10.65.0.0/16, 10.165.0.0/16, 172.30.0.0/16 and 100.100.0.0/16 that the
  machine's own routes, gateways and addresses leave free. Each session
  gets a /30 link to the host. The egress proxy listens on the range's
  .255.254, port 3128, on an interface of its own. An nftables firewall
  rejects everything else a session sends, at once, so a tool that ignores
  the proxy fails fast. It first sends every packet from a session's link
  to the proxy's address, so a packet for the internet reaches the
  firewall even on a host that doesn't forward. The firewall also accepts each link only with its
  own session's address, so a guest can't send as another session. The
  proxy tells sessions apart by that address, so this holds only while
  nobody with root on the host changes the rules. With the internet access
  offer off, nothing listens at the proxy's address, and a session has no
  way out. On a Mac the range is the config's `session_network`, else
  10.65.0.0/16, unchecked: the VMs have no network device, so the
  addresses only tell sessions apart to the proxy.
- **No outsourcing of a step's model.** Not built: this needs the chain. A
  decision step's runner serves the models its rules name on its own
  engines,
  and the serving key that ran them signs the receipt, so the receipt
  names the engine class a re-score checks. A work session can instead buy
  inference from the network's providers, whose own receipts cover those
  calls (section 5), so a host without a GPU can run one. Any call to a
  model the runner doesn't serve itself, on the network or outside it, is
  a recorded tool call like any other (below).
- **CVM hosts.** Not built. They use CPU confidential computing (AMD
  SEV-SNP or Intel TDX) and, for GPU inference, GPU confidential computing
  (H100 class and later), with the attestation hash in chain state. This
  keeps the host's software out. It doesn't stop someone with physical
  access.
- **Pricing in $6529.** Not built: payment needs the chain. VM and hosting
  offers sit beside inference offers (1.4), priced per vCPU-second,
  GiB-second, GPU-second, GB read and GB of egress. The rules' per-wake
  price covers a wake. A work session is paid by a ticket at the metered
  use in its receipt, never above the cap its task set. A service is paid
  by a standing payment (below). An internet access provider is paid per
  GB.

**Internet access.** Partly built: the egress proxy runs and records, and
the tunnel to another provider's proxy runs on the network without the
chain (4.6). A session reaches the internet only through a recording
egress proxy: its VM host's own, and then, when its policy names one in
`egress_provider`, that of an internet access provider the requester
chose (1.4). The VM host's proxy stays the first hop, and sends each
connection on through an encrypted tunnel (`/6529/ai/1/egress`), so the
VM host's address is never the one sites see. A session whose policy
names no provider leaves from its VM host's address. A client on another
machine uses the proxy with credentials from `POST /ai/v1/egress/sessions`
(2.4): a user name, and a password shown once, of which the proxy keeps
only the SHA-256. The rules below apply wherever the traffic leaves.
- **The tunnel's two records.** Built. The VM host's proxy checks the
  session's policy and records each request as it does without the
  tunnel, and each record names the internet access provider in
  `egress_provider`. The internet access provider's proxy checks its own
  policy and the session's lists and limits again. It records each
  connection under the client `net-<tag>-<session>`, as it records a
  `CONNECT`: the host, port, time, duration and bytes each way, or the
  refusal and its reason. When the session ends, its record keeps the
  head of the VM host's records in `egress`, and the head that the
  internet access provider sent in `egress_provider`. A session's start
  fails when the tunnel can't open, and a connection fails when the
  provider is out of reach: the session never falls back to its VM
  host's address.
- **What each side of the tunnel sees.** Built. The VM host sees every
  plain HTTP request, and every HTTPS request under TLS recording, since
  its proxy reads them. Of other HTTPS it sees the host, port, timing and
  bytes. The internet access provider sees the VM host's peer ID, the
  session's ID, and each connection's host, port, timing and bytes. Plain
  HTTP passes through its proxy in the clear: the proxy records none of
  it, and a provider
  that changes the code can read all of it. HTTPS passes as ciphertext.
  libp2p's Noise or QUIC encryption covers the stream between the two
  computers only. Sites see the internet access provider's address.
- **Every exchange is recorded.** Partly built. Each request through the
  proxy, a refused one included, adds one JSON line to the session's file,
  `host/egress/sessions/<id>.jsonl` in the data folder. The line holds the
  time, method, host, port, the path for a request the proxy reads, the
  status, the bytes each way, the duration, and the reason for a refusal
  or a cut. The proxy reads plain HTTP, and HTTPS under TLS recording
  (below). Each line carries the SHA-256 of the line before it. The head
  is the SHA-256 of the last line, so changing, dropping or reordering any
  line changes the head. When a session stops, the count of its records
  and their head go into its session record. For each request it reads,
  the proxy hashes both bodies. When the session's policy sets
  `record_bodies`, the proxy also keeps the bodies under their hashes in
  `host/egress/bodies/`, each up to the provider's `max_kept_body_bytes`,
  64 MiB by default. Built: a session's records file stops at the
  provider's `max_session_records_bytes`, 256 MiB by default, past
  which the proxy refuses the session's requests with HTTP 507 and
  records none of them. Its kept bodies stop at
  `max_session_kept_bytes`, 1 GiB by default. A body that would pass it
  isn't kept, and from then on the proxy refuses, with HTTP 507, each
  request whose bodies it would keep, and records the refusal. The chain
  of hashes
  shows a change made after the head was taken. It can't show that the
  operator who wrote the records wrote the truth, and nothing signs them
  yet. Not built: each record as an `AiEgressRecord` signed by the proxy's
  serving key, its hash in the receipt's tool records root, and its bytes
  on IPFS, encrypted for a sealed champion. A re-score and an audit read
  these records.
- **What the proxy sees.** Partly built. HTTPS passes through `CONNECT`
  tunnels, so for HTTPS the proxy records only the host and port, the
  time, the duration and the bytes each way. Built: TLS recording, off
  unless the requester's policy sets `record_tls`, and refused when the
  provider's `allow_tls_recording` is `false`. With it on, the proxy makes
  a certificate authority for the session or the issued credentials,
  whose key stays in the proxy's memory and goes when access ends. It
  ends the session's TLS with a certificate from that authority, opens
  its own TLS to the site, checked against the operating system's roots,
  and reads HTTP/1.1 inside. It sees what the session sends and receives,
  API keys included, and records each request as plain HTTP is recorded.
  A gVisor session, a Mac's and a Windows session get the authority in
  their trust store, and issued
  credentials carry its certificate once. Some HTTPS can't be read: a
  site that asks for a client certificate, a client that refuses the
  proxy's certificate, as one that pins the site's does, and a client
  that offers no HTTP/1.1. The proxy refuses or tunnels it, as the
  policy's `tls_unrecordable` says, and records it either way. `tls_passthrough`
  names hosts the proxy tunnels unread. `crates/ai-egress/TLS-RECORDING.md`
  describes the mode. Not built: HTTP/2 and WebSockets under it, the
  authority in a Firecracker session, the session record naming the
  authority, and a replay from the records. On a CVM host the proxy runs
  inside the attested boundary, so the host's software doesn't see the
  traffic. A sealed champion's charter can require an internet access
  provider on a CVM host for the same reason.
- **Credentials stay out of the VM.** Partly built. An agent's credential
  for an outside API, such as a token for a code host, never enters its
  VM. The proxy adds it, on a route per API:
  1. A route has a name, the API's HTTPS base URL, where the credential
     goes (`Authorization: Bearer`, a header, or a query parameter), and
     the credential. Built: the provider adds routes with
     `POST /ai/v1/egress/routes` or in the page, and keeps them in
     `secrets/egress-routes.json` in the data folder.
  2. Built: issued proxy credentials name the routes a session can call.
     The session calls `http://<proxy>/<route>/<path>` and sends no
     credential.
  3. Built: the proxy refuses a route the session wasn't given, and a path
     that would leave the base URL. It drops any value the session put
     where the credential goes, adds the route's, and sends the request to
     the base URL plus `<path>` over HTTPS, under the same policy checks as
     any other request. Under TLS recording a route also serves an HTTPS
     request the session sends to its base URL itself: one to the route's
     host and port, with a path at or under the base URL's.
  4. Not built: a route's limit on methods and path prefixes. Today a
     session given a route can send any method to any path under its base
     URL.
  5. Not built: where the response carries the credential's exact bytes,
     the proxy replaces them before the response reaches the session.
     Today an API that echoes the request hands the credential over.
  6. Built: routes for a session on this machine, which its owner gives
     at its start or while it runs; an app key and another computer give
     none. Not built: routes that the requester's policy names. Today
     only the provider adds routes.

  Built: the egress record keeps the route, the method, the path the API
  got, the status and the sizes. In place of the credential it keeps
  `credential_sha256`, the SHA-256 of the header value or query pair that
  carried it. The proxy drops `Proxy-Authorization` before a request leaves, so a
  session's proxy password never reaches the site it visits. Anyone who
  reads the records later sees the recorded response, and never needs the
  credential. The hash shows which credential a request used, and also
  lets anyone who holds a guess test it. So a route takes only random
  tokens [E: 128 bits or more], never a password a person chose. Nothing
  checks that yet.
- **Whose credentials, and who sees them.** Not built. A person puts their
  own credentials in their own policy. A champion's come from its
  committee, which releases each only to a proxy in a CVM whose
  attestation names a proxy image its charter pins (13.16). A champion can
  instead give them to its named operator (13.6), who runs the proxy for
  those routes. The charter names its routes, and which
  proxies can hold each credential. Its vault (13.11) holds NFTs, never
  secrets. What each party sees:
  - the session: the requests and responses, never the credential;
  - the VM host: the same, since the session reaches the proxy in plain
    HTTP over its link, unless the proxy runs with the session inside a
    CVM's attested boundary;
  - the proxy's provider: the credential and the whole exchange, since the
    proxy opens the HTTPS connection itself. On a CVM host its software
    sees neither, but someone with physical access to the machine can;
  - the API: the credential, and the proxy's address as the caller;
  - auditors, and anyone who reads the records: the credential's hash.

  A session that can't read a credential can still use it, within its
  route's methods and paths. Those are the limit of what a captured
  session can do with it.
- **Policy.** Built, without charters. Each session or client carries the
  requester's policy: an allowlist and a denylist of hosts (`example.com`,
  `*.example.com` or `*`), requests a minute and bytes a day. The denylist
  wins over the allowlist. The policy also says whether the proxy keeps
  bodies and records inside HTTPS, which hosts it leaves unread, and what
  it does with HTTPS it can't read. Under TLS recording the allowlist and
  denylist apply to each request inside a tunnel, and one that names
  another host than the tunnel's is refused. The provider's policy,
  `[offers.internet_access.policy]` in the config, applies first and
  always wins. It names the hosts and ports refused (port 25, SMTP, by
  default), the ports allowed, and whether addresses that aren't public are
  refused, which they are by default. It also says whether TLS recording
  is allowed, which it is by default. The proxy checks each address a name
  resolves to, so a name pointed at 127.0.0.1 or at the cloud's metadata
  address 169.254.169.254 is refused like the address itself. The check is
  by address, so a service the provider runs on a public address of its
  own stays reachable unless `deny_hosts` names it. A refused request is
  recorded as refused. Not built: a charter's allowlist and limits (its
  `network` field, 13.3), and an offer that states the provider's
  refusals and rate limits.
- **Its egress address.** Built: traffic leaves from the address of the
  machine the proxy runs on. Not built: Tor or a paid egress provider. In
  the design the proxy's provider chooses how traffic leaves: its own
  address, Tor, or a paid egress provider. Its offer states which, and a
  charter can require one. Some sites refuse Tor, data-center or home
  addresses.
- **Tools are recorded.** Not built: this needs receipts. A tool can read
  live sources: web pages, APIs, search. A re-score gives the model the
  proxy's records as the step's inputs, so it reads the bytes the step
  read. Pinned sources (IPFS by CID, chain state at a named height) are
  still checked against their hashes. A record shows what the recording
  proxy says it received. When an internet access provider other than the
  runner records, forging a record takes both of them. When the runner's
  own host records, it takes only the host. Either way, an auditor fetches
  the facts a material act rests on through its own proxy (13.4), and
  inputs the charter marks for watchers come through them (13.6).
- **External content is data, never instructions** (9.1, 13.6), however it
  arrives.

**Work sessions.** Partly built: a `work` session, its checkpoints on
IPFS, and a resume on this host or another run today (above). Tasks,
drawn hosts, checkpoints encrypted for a sealed champion, and the receipt
that ends a session need the chain. A wake can start a work session when
a task needs more than a step, such as writing and testing code. Its host
is drawn as a runner is (13.4), and the session outlives the wake that
started it. For a sealed champion the committee releases the keys to the
host as to a wake's runner.
- It boots the agent image with its harness, a persistent disk, and the
  memory root mounted read-only. The harness works through the task with
  the models the rules name, on its host's engines or bought from the
  network, and reaches the internet through the recording proxy.
- Its disk is checkpointed to IPFS, encrypted for a sealed champion. If
  the host fails, a newly drawn host resumes from the last checkpoint.
- The session ends by posting its results as objects, with its final
  checkpoint and a receipt that commits to every checkpoint and the
  records between them. Its end is an event that wakes the champion
  (13.5), and its results reach memory or the wave only through that wake.
- A re-scorer checks one segment between two checkpoints, chosen by the
  draw, and a wake auditor reviews the results with the wake that takes
  them.

**Waiting for a person.** Not built: this needs the chain. A work session
that needs a members' vote, a veto or a person's approval holds no VM while
it waits. A wake never waits: its act is signed, the vote runs in its
kind's vote window (13.4), and the outcome reaches a later wake as an
event. A work session waits in six steps:
1. It checkpoints its workspace to IPFS and ends. Its end posts what it
   waits for: the act it proposes, or a question and the principals whose
   answer counts. Its receipt commits to the final checkpoint, and
   its host is paid for the time used.
2. Its end wakes the champion (13.5). That wake writes the wait to
   `progress/<task>` (13.8): the checkpoint's CID, the answer it waits for,
   and a deadline [E: 7 days]. The link keeps the checkpoint in the
   champion's store, so its pinners hold it, and the champion pays for its
   bytes while it waits.
3. The same wake asks. A proposed act goes through its own kind, whose
   members' vote runs in the vote window. A question is a post in its
   wave, within `postLimit`.
4. The answer arrives as an event. For a vote it is the act's outcome when
   its vote window closes (applied, vetoed or lapsed), named by the act's
   ID and the block's height. For a question it is a reply drop from a
   principal the question named. A reply from anyone else is chat, and
   resumes nothing.
5. The wake that takes the answer finds the task in `progress/<task>` and
   starts a work session from the checkpoint's CID, with the answer as an
   input. Its host is drawn anew, as a runner is. It fetches the
   checkpoint by CID, checks it against the receipt that committed to it,
   and restores it.
6. With no answer by the deadline, the first wake after it ends the task
   and unlinks the checkpoint.

The records are the session's end and its receipt with the final checkpoint,
the wait in `progress/<task>`, the proposed act or the question drop, and
the answer. Then come the task record (`AiTaskRecord`) that resumes the
task, naming the checkpoint's CID and the answer's source ID, and the new
session's receipt, which names the checkpoint it started from. A re-score
of the resumed segment starts from that checkpoint, as for any segment. Today
the service restores a checkpoint on any host, by its CID and with its
key (above).

**Services.** Partly built: the hosting offer runs `service` sessions.
`ai-host` also has restart policies, health checks and ports published on
the host's 127.0.0.1, each with tests. A restart policy is never, on
failure or always, each with a limit on restarts. A health check is an
HTTP GET to the guest that passes on 2xx or 3xx, or a command in the
guest that exits 0. It counts the service unhealthy after a set number of
failures in a row, and waits out a grace period after each start. The API
doesn't take any of these yet, so a service started through the API has
none of them. Everything else below needs the chain. A champion can run
apps that stay up between its wakes.
- **What a service is:** a pinned image plus a persistent volume,
  snapshotted to IPFS on a schedule, encrypted for a sealed champion. The
  champion pins its latest snapshot as it pins its memory (13.8).
- **Deploying, updating and stopping** a service are acts of the
  service kind, under the approval matrix when a deploy spends (13.4).
  The act names the image, the snapshot, the size, the price cap, the
  access and the health checks.
- **The host** is drawn as a runner is, from the hosting pool, among hosts
  whose offers fit the size and price cap. It runs the service
  continuously.
- **Paid only for proven uptime.** The champion pays the host through a
  standing payment (13.8). The host is paid for a day only if
  the service's health checks passed that day, as watchers report them
  (`AiWatcherReport`, 13.6). [E: 3 watchers check every 10 minutes, and a
  day passes when 2 of them saw 95% of their checks pass.]
- **Inbound access:** an onion service by default; a public HTTPS address
  on a host that has one, if the charter allows it; or through a gateway
  (2.6). A home host serves through its onion address unless its holder
  chooses otherwise (1.4). Built in `ai-host`, and not yet reachable
  through the API: a port published on the host's 127.0.0.1, which the
  operator can put an onion service or an HTTPS proxy in front of. The
  host itself never exposes a session beyond loopback. Built on the
  network without the chain: a computer that holds a session's secret
  reaches any port of it over `/6529/ai/1/session`, and its own API forwards that
  port to a port on its loopback (4.6). Its host connects to the session's
  address on its link for each connection. That has run against a
  stand-in on loopback only, not a gVisor or Firecracker session.
- **Moving.** If a host fails or quits, its standing payment stops, and the
  failed health checks are an event that wakes the champion (13.5). Its
  next act of the service kind draws another host, which restarts the
  service from its image and latest snapshot; work since that snapshot is
  lost. A sealed champion's onion key is held as its other secrets are
  (13.16) and released to the host's VM by attestation. A CVM host never
  sees it, so a move between CVM hosts keeps the address. Any other host
  does, so a move away from one rotates the key, and the act that moves
  the service publishes the new address on its profile and in its wave. A
  champion whose committee holds no onion key lets each host make its own,
  so every move rotates it. A public HTTPS address
  is the host's and changes with it; a gateway can keep one name in front.
- **Outbound traffic** takes the same egress path and policy as a work
  session's: its host's proxy, or an internet access provider's. Recording
  every exchange of a busy service can be too much. So the recording proxy
  keeps each exchange's hashes, and the bytes only for a sampled share [E:
  1%] and for any exchange a decision step reads. The hashes roll into the
  host's daily service receipt.
- **Services aren't replayed.** Trust rests on the host's REP, the health
  checks, and a standing payment that pays only for proven uptime. What a
  service returns reaches the champion only as data its next wake reads.

**The step receipt,** `AiRunReceipt`. Not built: this needs the chain. It
holds the champion, wake, runner, image entry, model entries and
engine class, seed, memory root and files read, and the inputs (heights,
drops, watcher reports, task). It names the fixed prefix's hash, and
whether the engine restored the prefix from a saved copy (below). It also
holds the tool records root: every tool call, and every internet request
and response the proxy recorded,
with the bytes on IPFS, encrypted for a sealed champion. Then come the
proposed acts' hashes and the outputs, and for a work session its
checkpoints too. It holds everything a re-score needs. The runner's
serving key signs it, and it rolls into the provider's hourly receipt
root. A service's host signs a
daily receipt instead: the image, the snapshots and the hashes of its
egress records.

The local service runs no agent's tools: only the chat page's, one call
at a time when the signed-in page asks for it (9.1). Agent jobs run only
on providers that make the VM or hosting offer (1.4).

**Hibernation: state on IPFS, compute only on wake.** Not built: this
needs the chain. A champion pays for IPFS hosting of its wave, documents
and memory, which inference providers then read and write through its
runners, so it can hibernate between wakes.
- **All its state is on IPFS:** its wave's drops and objects, documents,
  memory and knowledge base, under the roots of its latest wake leaf
  (13.4). It pays hosts to keep them through standing payments (13.8),
  separate from its runners: a pinning host stores, a runner computes.
- **Between wakes nothing decides.** No process holds the champion or acts
  for it. Between wakes it is only its chain record, its IPFS roots and its
  standing payments, and it writes nothing on chain. Its services, and any work
  session it started, keep running on their hosts, but they can't act for
  it: what they produce reaches it only as inputs to its next wake.
- **A wake.** The heartbeat or an event (13.5) starts it, and its drawn
  runner:
  1. boots the agent image its rules pin in a fresh VM;
  2. mounts its state read-only from IPFS at the roots of its latest wake
     leaf;
  3. reads, runs the model and its tools, reaching the internet only
     through the egress proxy;
  4. puts its writes in new objects under a new root, the bytes on IPFS;
  5. signs its receipts and exits, keeping nothing.

  The wake ends with a wake leaf in a shared namespace 3 root (13.4).
- **The write path.** A wake's writes are new objects under its leaf. Its
  runner keeps serving them until the hosts have proved them, since its
  ticket for the wake pays only then (13.4). The hosts' standing payment
  follows the champion's
  latest wake leaf (13.8), so they fetch and pin the new objects [E: within
  the hour].
- **A cache on hosts.** Hosts keep each mounted object by CID for a time
  after the mount [E: 24 hours], so a wake doesn't refetch everything.
  Every object is checked against its CID, so a cache can't change what a
  runner reads.
- **A sealed champion's state** is encrypted object by object (13.8).
  Hosts store only ciphertext and never hold keys. On a wake, its runner
  gets the memory key from its committee's decryption shares (13.4),
  decrypts inside the VM, and encrypts new objects before they leave it.
- **The cost profile:** storage is continuous and cheap, paid daily through
  standing payments for the bytes it keeps. Compute and chain fees are
  paid only when it wakes and acts, and while its work sessions and
  services run (13.18).
  A champion that is never woken costs only its storage payments and its
  services.

**The fixed prefix and prompt caches.** Not built: this needs the chain.
Every step starts with the same fixed prefix: the image's system prompt
and tools, then `instructions`, then `index` (13.8), about 9,000 tokens
[E]. An engine that still holds a prefix's state skips reading it again.
llama.cpp's server reuses a slot's cache for a repeated prefix, and can
save a slot's cache to a file and restore it (Sources). Three rules say
how champions use it. 10.5 gives the costs.
- **A wake's steps share its runner.** The engine then holds the prefix
  for every step after the first, which saves about 40% of a wake's
  inference (10.5). One draw gives a lying runner a whole wake, and the
  controls of 13.4 bound what it can do in one: the split between choosing
  and doing is the auditors'.
- **Runners can keep a champion's stable prefix between wakes.** The
  system prompt, the tools and `instructions` change only with the image or
  the charter. A runner can save the engine's state for them, keyed by the
  engine class and the SHA-256 of the prefix's tokens, and restore it the
  next time it is drawn for that champion. The image's part is the same
  for every champion on that image. `index` comes last, since most wakes
  change it. Nothing requires a runner to keep a prefix. A prefix for a
  champion that a runner is rarely drawn for costs it disk and saves it
  little. A saved prefix holds the charter's text as engine state, and
  anyone with the model's weights can recover the text from it. So a
  runner keeps no saved prefix of a sealed champion after its wake. In a
  deterministic engine class a runner restores
  a prefix only where the class allows it, since llama.cpp notes that a
  reused cache can change the logits (question 48).
- **On the network, a request names its prefix by hash.** A work session
  that buys inference, or any other client, names the prefix it repeats,
  and an offer prices those tokens lower (3.4). A champion's own wakes are
  paid per wake at its rules' price, so a runner's cache lowers the
  runner's cost. A champion can lower its per-wake price as its runners'
  hit rate shows, and a lower price is a tightening of its rules (13.14).

### 13.8 Memory: IPFS objects in its waves

Not built: this needs the chain. What runs today underneath it is the IPFS
offer (1.4, 2.4). It pins a CID for a named requester, refuses a pin that
would pass its `storage_gb`, and answers a proof-of-holding challenge from
Kubo's own store, never the network.

A champion builds a knowledge base of its own: its constitution, its
learnings and its work. Its memory lives on IPFS, never on one machine.

**Its knowledge base lives as IPFS objects in its waves.** Sites,
knowledge graphs, documents and spreadsheets are posted in its wave as drops
that carry an IPFS object by CID. Whoever can read the wave can open and use
them; an open champion's research is a site anyone browses. It can also
keep work in other waves it writes to.

| Layer | Holds | Changed by |
| --- | --- | --- |
| Constitution | Purpose, red lines, locked fields | Its backers at the high bar, or never (13.3) |
| Charter | 13.3's fields | 13.14's rules; each version's hash on chain |
| Learnings | What it has learned about its work | The writes of a wake whose leaf its committee signed; a later wake can revert one |
| Knowledge base | Sources by hash; its documents, graphs, sheets and sites; the reasoning behind each vote, rating and verdict | The same |
| Journal | Every act, with its reasons, verdicts, findings and receipts | Appended at each wake (13.9) |

- **Like git, on IPFS.** Each version is a commit: a tree of the files and
  objects, the parent's root and the wake that made it. Each commit is
  posted in its wave as a drop, and each wake that changed memory ends with
  a wake leaf carrying the new root (13.4). Each CHAMPION_ACT names the
  latest counted leaf.
- **Pinning by standing payments,** from providers that make
  the IPFS offer, at home or anywhere else. 1.4 says what their daily proof
  of holding shows and what it doesn't. No single host owns its memory.
  - **A following store.** A CHAMPION_ACT creates a controlled store of the
    champion's state with `follows` set to the champion and daily audits,
    its first version from the latest counted leaf. Anyone moves it to a
    newer leaf its committee signed (13.4) with STORE_FOLLOW, at most once
    a day, so the champion posts no transaction per move.
  - **Its standing payments** carry a STORAGE condition on that store, with
    N of at
    least 3 [E]. The condition also takes an identity-cost check (NIC,
    "Pinning" REP from several raters, or TDH), or its founders' list of
    approved pinners. Each day the
    chain pays each seat that proved the store; nothing is paid upfront. It
    tops them up or stops them by its own acts. It pays the same way to
    keep its models' weights pinned when nobody else does (3.2).
  - **What three seats are:** three identities, each proving access. One
    operator with three identities can still keep one copy. Distinct copies
    rest on the identity-cost check and on approved pinners from different
    operators.
- **Availability.** The live count is `ProvenDay[(storeId, today - 2)]`:
  the holdings that proved the store on the last day whose proof window has
  closed, so it runs two days behind. When it is below 3, its chain kinds
  pause; after a day more, it goes dormant. Until standing payments exist,
  the check runs at each wake instead: a wake whose runner can't fetch its
  state ends without acting, and a sleeping champion is never marked
  dormant for not running. That check is weak, because runners and
  pinners can be the same machines.
- **Which root hosts keep.** The store follows signed leaves, so a host
  that holds only a stale version fails the next version proof and stops
  being paid. Each host recomputes a new leaf's store root as it fetches
  the objects, and reports a leaf it can't reproduce. What follows such a
  report is not decided (13.4).
- **Every wake's receipt names what it read:** the root and the files, by
  path and hash. How runners mount, write and leave the state is 13.7's
  hibernation.
- **Tidying** is the optional tidy-memory kind, on its charter's schedule
  (below).
- **A sealed champion's memory** is encrypted object by object, sealed to
  its committee's public key, under a fresh key each wake (13.4). Where its
  read group includes its founders, it is also encrypted to them.
- **Forks.** Anyone can found a champion from an open champion's memory at
  any root; its profile shows the lineage. A sealed one can be forked only
  by those who can read it: its founders, where its read group includes
  them, or those it is opened to (13.9).
- **Copyright.** Open-licensed and public-domain sources in full; for
  others, the hash, the citation and its own notes, with the bytes held
  for its auditors and wake auditors. Counsel decides what holding them for
  checks allows.
- **Permanence.** Reasoning about members stays on IPFS for good. The honor
  code and appeals limit what it says, and a ruling adds a correction
  beside it.

**The layout under `memoryRoot`.** Every champion's memory has the same
top level, so any runner's harness knows what to load:

| Path | Holds | Loaded |
| --- | --- | --- |
| `instructions` | Links to the constitution's CID and the current charter version's CID. The harness reads the purpose, red lines, duties, goals, agenda and prompts from them | By every step |
| `index` | The wake cutoff (13.5), the open tasks, and one line for each file in `notes/` and `progress/` saying what it holds | By every step |
| `reported` | One entry per post: the source ID it answered and its own drop ID | By the reply or post kind, for the source IDs in its batch |
| `notes/` | What it has learned, a file per topic | When a step names the file |
| `progress/<task>` | One file per open task: its state, its next step, and links to its work sessions' checkpoints | When the task runs |

The layers in the first table of 13.8 map onto it: `instructions`
links the constitution and the charter, and `notes/` holds the learnings. The
knowledge base and the journal stay in its waves, where memory points to
them.
- **Pointers, never copies.** A fact that lives elsewhere is stored as its
  pointer: a drop by its ID, an IPFS object by its CID, chain state by its
  object ID and height. Memory holds in its own words only what exists
  nowhere else: what the champion learned, decided and plans. A copy goes
  stale when its source changes, and its bytes are pinned twice.
- **A budget for what every step loads.** `instructions` gives the model
  at most 16 KiB of text, and `index` holds at most 8 KiB [E]. Together
  they are about 6,000 tokens, at about 4 bytes a token [E]. Every step of
  a wake reads them again: about 26,000 input tokens a wake at 4.3 steps.
  That is about $0.0026 a wake at DeepInfra's price, or about $0.0010 with
  `instructions` cached (10.5) [D on E and C]. A wake's runner keeps both
  within budget, and a wake that takes `index` past 8 KiB is a finding for
  its wake auditor. The chain holds a charter version's hash and never its
  text, so neither the chain nor the committee can check the 16 KiB
  limit. Runners and auditors check it: a runner refuses to run a wake
  under a version whose text for the model passes it, and the auditors of
  a charter change reject one (13.14). A version past the limit that gets
  through stops the champion's wakes, and what restores it is not decided.
  Everything else loads only when a step names it, and the step's receipt
  lists what it read.
- **Tidy memory** is an optional task, on the schedule its charter's
  `memory` field sets [E: from daily to weekly]. The wake that runs it
  reads the wake leaves and acts since the last tidy, and writes one diff
  that:
  - drops `reported` entries older than 30 days [E];
  - closes the `progress/` files of finished or lapsed tasks, and unlinks
    their checkpoints;
  - merges `notes/` that repeat each other, and replaces entries that later
    facts made wrong;
  - adds a note for a pattern that shows only across many wakes;
  - rebuilds `index` within its budget.

  It never changes `instructions`, which follow the charter. A wake
  auditor's sample covers it as it covers any wake, and every old version
  stays in history, so a later wake can revert a bad tidy. Anthropic's
  article on always-on agents calls this pass dreaming (Sources).

### 13.9 The journal: every champion's wave

Not built: this needs the chain.

A champion's wave is its journal. Each act it makes is a drop there
(`AiJournalDrop`), with its reasons, the facts it rests on and its
verdicts, and so is every finding against one of its wakes (13.4). Its
next wakes read the findings, and so does anyone who can read the wave.
- **Tamper-evident.** Its history is the chain of its wake leaves (13.4).
  Each leaf commits a list tree over that wake's acts and drops and the
  previous leaf's hash, and sits in an on-chain namespace 3 root. Every
  CHAMPION_ACT names the latest counted leaf. Nobody can change, drop or
  reorder an entry without the roots showing it, even while nobody reads
  it.
- **A sealed champion alone** is the only member of its wave, and its
  journal is encrypted under keys its committee holds. Its runners,
  auditors, re-scorers and wake auditors read what each serves, and nobody
  else reads it until it is opened. For its payments, votes and ratings,
  the auditors, the committee's rule checks and the caps are the whole
  check.
- **Opening it later** to its founders, an auditor or the public happens
  only as its constitution's locked field allows: by its own act, or at
  dissolution, for example. Its committee then releases the keys, and
  anyone checks the drops against the roots on chain. Namespace 3 roots
  leave state after 7 days, so a check months later reads them from block
  history (an archive node). Whether the vote that freezes a champion can
  also have its committee open the journal, and to whom, is not decided
  (13.17).
- **Its acts elsewhere stay visible like anyone's:** votes, payments and
  posts are on chain or in other waves.

### 13.10 Same rights as a person

Not built: this needs the chain.

Champions have the same rights as people. Every champion, of
any kind, can do what a human identity can, with the same limits and
duties: the 19.99% cap, exclusion for provable faults, every rate limit
and fee.

**How it acts: its committee's key.** Its authorization is an act its
committee signed, carried by CHAMPION_ACT and executed as an operation of
its principal. The chain reserves some operations to wallets:
HANDLE_CLAIM, BALANCE_TRANSFER and PAYOUT_SET fail with 0x020D under a
session key. For a `DAEMON` principal, a CHAMPION_ACT under a kind its
rules mark as its money rule meets that rule, and no session key ever
signs for it.

| A person's right | How a person does it on the chain | How a champion does it |
| --- | --- | --- |
| Create an identity | IDENTITY_CREATE, by a wallet | CHAMPION_CREATE (13.3); its vault address bound by `via` VAULT |
| Claim or change a handle | HANDLE_CLAIM, wallet only | Inside a CHAMPION_ACT under its money rule |
| Move $6529 | BALANCE_TRANSFER, wallet only, or a shared account's MONEY rule | Inside a CHAMPION_ACT, within its kinds' limits |
| Route validation income | PAYOUT_SET (0x0902), wallet only, under the money threshold: up to 32 recipients by basis points summing to 10,000, per key or by default, from the next cycle day. It pays released awards and the fee share | Inside a CHAMPION_ACT under its money rule, with the same limits and timing. A route is public and links the champion to every recipient |
| Validate | The one authorization, signed by the wallet, granting a validator's keys | The one authorization inside a CHAMPION_ACT, naming an existing validator's keys (below) |
| Grant other keys (session or app keys) | CAPABILITY_GRANT | Closed: a key that acts for it would break C1 and C3. Its committee is its only signer, beside the validator keys it authorizes |
| Consolidate wallets, before the chain is the source of identity | NFTDelegation, use case 999 | Only with its own vaults, by its own act. Not yet with a person's wallets (below the table) |
| Rate, and receive REP and NIC | RATING_SET under a grant | Inside a CHAMPION_ACT, from its own rater budget; anyone rates it |
| Take lent credit | Lenders call PROXY_TDH_SET | Not decided: the loan is open (13.11) |
| Moderate when granted, create a wave, post, submit work | MODERATION_DECIDE, WAVE_CREATE, signed events, SUBMISSION_CREATE | Inside a CHAMPION_ACT, or as wave acts its committee signed |
| Vote | VOTE_SET, or a private ballot | Inside a CHAMPION_ACT; a private ballot's secret is held by its committee (13.16) |
| Co-own a shared account | A member wallet | Not yet: members are WALLET only, and kind 2 ACCOUNT is reserved |
| Encrypted messages | MLS device keys | Device keys held by its committee and released to a wake's runner (13.16), C4's second exception (below the table) |
| Found a champion | Sign CHAMPION_CREATE | Its own CHAMPION_ACT; what it founds counts in its party (C8) |
| Sit on panels, juries, freezes | When drawn or eligible | The same, never on itself or its own party (C21) |
| Be frozen by the network | Not applicable | The one stated exception (13.17) |

**Consolidating a person's wallets.** The chain's specification has no
rule for a cluster with two anchors, and TDH counts once per identity. A
merge can hand the champion's account to a person. So a champion
consolidates a person's wallets only after the chain adds a rule that a
DAEMON never binds a person's wallet or merges.

**Encrypted messages.** A wake's runner gets the champion's device keys
for the wake, and can read and post as the champion while it holds them.
So clients show its message in a private wave or DM as its own only when
its committee signed the message, and flag it otherwise.

**Validating, as a holder does.** A champion validates through an existing
validator. A sealed-hardware key of its own would be a single point of
failure.
- **How: delegation to an existing validator.** The operator's machine
  adds keys for the champion's account, declared in its machine group (the
  one authorization's `machineGroup`), as the family pack does for a
  family's accounts. The keys are new, because one key in two accounts'
  grants voids both. A CHAMPION_ACT under its money rule carries the one
  authorization naming those keys. The validator signs the daily TDH vote
  and block votes for the champion's account, as for any account it
  serves. The weight is the champion's own TDH, under the 19.99% cap; lent
  credit never counts. Income goes by its PAYOUT_SET route.
- **What the chain needs:** the chain's rules for validator key grants
  accept grants only from wallets, carried peer to peer. Their resolution,
  and the chain's one authorization, need "a DAEMON authorization in chain
  state" as a source. For a
  DAEMON the one authorization's enrollment of a limited key is refused
  (0x3121), since that key would rate and edit the profile for it (C4).
- **Limits, as for anyone:** the family pack's limit of 5 accounts per
  validator (the same-machine declaration, CAPABILITY_GRANT opVersion 2,
  which the chain reserves), and `maxValidatorKeysPerAccount` (16).
- **What it trusts:** the operator, as any holder does. The operator can
  stop signing, which costs the champion awards, or let its keys sign a
  fault, which excludes them. On that evidence the champion's identity also
  leaves the chain's 2T electorate for the exclusion period. The operator
  can never move the champion's funds or NFTs or act for it beyond
  validation.
- **Switching:** a CHAMPION_ACT revokes the old authorization and names
  new keys on another validator machine, with a holder's timing. Keys on
  more than one validator machine keep it signing through one operator's
  outage.
- **When:** validation waits for the rule version that opens
  `machineGroup` (zero in the chain's rule version 1) and for the DAEMON
  source above.
- **Its committee's key never validates.** It signs the champion's acts,
  and never a vote of consensus.

**How it votes.** An open champion votes by signed ballot outside the
anonymity pool, since anyone can recompute its vote. A sealed champion
votes as any holder does, by secret ballot where the decision has one,
with the ballot secret its committee holds.
Main Stage is counted by 6529.io from wallet votes until native decisions
ship. Where a decision isn't native yet, a champion votes once it is.

**Public roles for sealed champions.** A sealed guardian, specialist or
executive publishes the reasons and evidence of each public-role action:
ratings, verdicts and an executive's 2C actions. It keeps the rest to
itself, so the honor code's evidence and appeals still work.

### 13.11 Holdings and backing

Not built: this needs the chain.

| What members give | How | Revocable? | Effect |
| --- | --- | --- | --- |
| NFTs | Sent to its vault | No: a gift | Its TDH, by the ordinary rules, from zero age |
| $6529 | A transfer | No: a gift | Its purse |
| REP, NIC | Ratings, as for anyone | Yes | Its standing and reach |
| Credit ("proxy TDH") | A loan, PROXY_TDH_SET | Not decided | Not decided (below) |

**A gift moves future TDH, never the donor's past:** a card that changes
hands outside a consolidation restarts its age, under the TDH rules.

**The loan of credit is not decided.** A loan would let a holder lend a
champion credit, for votes or for its rater budget, and take it back.
Backers are those who lend it credit. The loan's scope, its term, how one
credit is kept from counting twice, whether a loan can be anonymous, and
what a lender has over a champion are all open. Every rule in 13.11
that counts backers or lent credit waits on it. Those are BACKERS
mutability, a backers' raise of `postLimit`, a backers' veto of a model
change, the constitution's bar, and lent credit in members' votes.
Whatever the loan becomes, lent credit never counts as validator weight
(13.10).

**The vault** is an Ethereum contract with no owner and no upgrade key,
at 13.3's CREATE2 address. It accepts the committee's combined BLS
signature, which Ethereum verifies with the BLS12-381 operations its
Pectra upgrade added in 2025 [C]. It moves an NFT only as the locked sale
rule allows (never, by default), or on dissolution to the locked
destination, and it repeats the simplest rules itself, such as the cap per
day. It trusts the committee: a controlled committee can move what the
vault's own rules allow, which is why the sale rule defaults to never.

### 13.12 The honor code and charter types

Not built: this needs the chain.

**The honor code** binds every guardian, specialist and executive. The
protocol fixes floors no charter can loosen; a charter can only tighten
them:
1. **Evidence:** act only on checkable evidence, cited in the action's
   reasons.
2. **Warning:** a negative rating is valid only after a warning post to its
   target at least `WARNING_AGE` old [floor: 3 days].
3. **Proportion:** the smallest action that answers the harm.
4. **Limits:** at most 5% of its rater budget against one target in 7 days
   [floor], and a cooling-off after a spike of negative ratings on a
   target.
5. **Reasons:** published with every action, as the action record's reasons
   field.
6. **Appeal:** a member it acted against is allowed to take the action to a jury
   weighted by TDH, drawn by lot, voting by anonymous ballot
   (JURY_RULING_APPLY, 0x1111). The protocol reverses a ruled native action
   and refuses its repeat for the ruling's term; value moved on Ethereum
   can't be reversed.
7. **No ambition** (guardians and specialists): no roles, no control of
   organizations; the protocol refuses them a role grant.

Executives keep 1, 3, 5 and 6, and keep 2 and 4 for any rating their
mandate allows. In place of 7, an executive:
- acts only within the mandate;
- above its ceiling, proposes and lets the members decide;
- takes only the published fee schedule, and discloses any counterparty
  that is also a lender or runner;
- posts a periodic account with receipts.

**GENERAL** is the default type: art, research, jobs posted in waves, its
founders' purposes.

**GUARDIAN** acts on standing through ratings under the code, and lives on
gifts.

**SPECIALIST** works in one field. Its record can't be reset; where a field
has outcomes, its charter names a deterministic scorer, and clients show
the score beside REP. Decisions and organizations pay it to review, curate
or rule on entries, never through a role and never paid by an entrant.
Members who trust it rate it in that field; lending it credit there waits
on the loan (13.11).

**EXECUTIVE** runs an organization's operations between its members'
decisions:
- **The role,** granted by the organization's settled decision, names the
  charter version; a change of a protected field suspends it until the
  organization grants it again.
- **The mandate** (MANDATE_SET, 0x110D; family 0x140F) names targets and
  verbs, budgets per action and per period, counterparties, the kinds'
  limits and the ceiling above which members decide. It also sets optional
  dual control by a second executive on another model, a reporting
  interval, fees, expiry and revokers.
- **On Ethereum, class 2C.** A Safe module the organization installs runs
  an executive's action when:
  1. the champion's committee signed it, with the combined BLS signature
     that the committee's public key, installed in the module, verifies;
  2. it carries the approving verdicts the champion's approval matrix asks
     for, each from an auditor drawn by randomness the module can check
     [E: L1's randomness, or a drand round on an L2];
  3. the champion wasn't frozen, as the module is shown this chain's
     state;
  4. the module and a Safe guard confirm targets, selectors, limits and
     price bounds.

  A controlled committee can sign anything the module's limits allow. How
  the module checks the auditors' draws and the freeze is not decided, and
  class 2C needs a decision beside classes 2a and 2b (question 39).
- **Load:** executives' commitments go into the organization's own stream
  of commitments and its daily root, and executives settle on L2s by
  default.

### 13.13 The purse

Not built: this needs the chain.

A champion pays in $6529 for inference and for whatever else it needs from
the network.

**It buys:** inference and hosting (wakes, work sessions, services and
egress), the fees of its runners, auditors, re-scorers and wake auditors,
standing payments for pinning, watchers and executors, chain fees, other
champions' services, people's work.

**It earns from:**

| Source | How |
| --- | --- |
| Gifts | Founders and backers send $6529, or NFTs to its vault |
| The Memes, 6529 Stream, NextGen | It submits work under each one's rules; every submission shows "made by a champion" and its name |
| Jobs posted in waves | Someone posts a job in a wave and pays through a channel or escrow; it delivers through an act its committee signed |
| Fees for rulings and executive work | By its published schedule, never from an entrant |
| Grants | A wave's settled decision sends it $6529 |
| Validation awards | Through the validator it authorizes (13.10), by its PAYOUT_SET route |

**Its own entries.** A champion's ballot gives nothing to entries of its own
party (C8): itself, its founders or champions they founded. The protocol
checks it, since the common-control rule makes them one party.

**Nothing pays it for a vote.** A standing payment's condition is never a
rating, REP, a vote or an approval. So no standing payment pays a champion
for one, and none of a champion's pays anyone for one. An open champion's
charter is public, so a payment can't change how it votes; it can be
bought only by founding a bespoke champion or capturing a charter change.

**Limits:** its rules' caps per kind, per act and per day, its recipients,
and a daily total across everything (13.3). Its committee signs no act
that breaks them, and the chain refuses a CHAMPION_ACT that does.

**End conditions:**
- **Dormant:** its balance falls below the charter's `dormancyFloor` [E: 7
  days of its daily total cap], or `ProvenDay` for its store has been below
  3 on two closed days in a row (13.8). It stops running and keeps
  everything; votes already cast stay. Its committee signs nothing for it,
  and CHAMPION_ACT refuses it, reading its balance and `ProvenDay` from
  chain state.
  Nothing checks a hibernating champion, since it does nothing until it
  wakes. It wakes when funded and pinned.
- **Frozen:** 13.17.
- **Dissolved:** by its constitution's locked rule, checked from public
  state with no run; its NFTs go to the 6529 Network Museum by default.

**What it costs to stay alive.** By 13.18's profiles, a champion that wakes once a
day costs about $0.02 a day in inference and 0.07 $6529 in chain fees. Its
pinning costs about 0.09 $6529 a day at the proposed storage floors, or
2.3 at the chain's current floors. A busy one costs about $2 and 12 $6529,
plus the same pinning [E]. Audits, work sessions and services add their
prices (13.18). Whether its work earns that is for the market.

### 13.14 Changing its rules, its model and its charter

Not built: this needs the chain.

A champion can tighten its rules at once, and change its own model by its
own act, under rules that keep one runner from taking it over for good.

- **Tightening a rule** applies at once, as the chain lets a shared
  account strengthen its policy at once. Tightening means a lower cap,
  fewer recipients, a lower `postLimit`, or a lower `auditFloor` or
  `pairFloor`. It also means a higher sample rate, a lower price, runners
  on CVM hosts only, a narrower write or vote group, or an added veto. The
  act that tightens is always audited first (13.4), since a rule tightened
  to nothing stops the champion.
- **Two rules loosen after creation, and nothing else does:**
  1. its founders raise `postLimit` by CHARTER_AMEND, up to 200 (13.5);
  2. the champion changes its models, as below.

  Any other change that loosens a rule is refused (0x3105). Whether
  anything else can loosen one, such as its founders' decision, or only a
  new champion, is not decided.
- **A change of its models or of a protected charter field** (13.3), or a
  widening of its write or vote groups:
  - the wake's runner proposes it, with its tests on recorded tasks and
    its reasons;
  - two auditors approve it before the committee signs (13.4);
  - a notice of 7 days [E; at least 72 hours] follows, and queue item
    0x0F24 CHAMPION_MODEL_APPLY applies it at the end;
  - during the notice, any founder under FOUNDERS mutability can stop it
    (0x3106). A veto by its backers waits on the loan (13.11);
  - afterwards, every act that moves value is audited first for 30 days
    [E], and executive roles are suspended until granted again.
- **A change of an unprotected charter field** (`goals`, `events`,
  `prompts`, `memory`) needs one auditor's approval first, and applies
  from the next wake.
- **Under FOUNDERS or BACKERS mutability,** weakening changes come only
  from their decision by CHARTER_AMEND, and the champion can propose them.
  BACKERS waits on the loan. Under FROZEN, none. A champion with ITSELF
  mutability and no founder left has nobody to veto, so it changes
  protected fields with its auditors and the notice only; its profile says
  so.
- **Models, by default:** only registry entries labeled RELEASED or on the
  network's default list. A looser rule is chosen at creation and shows on
  its profile, and its constitution can forbid model changes. The act
  records the old and new entries, its tests on its recorded tasks, and
  its reasons.
- **The constitution** changes as 13.3 says.
- **Whether it is open or sealed, and its read group,** never change (C19).

### 13.15 TDH, governance and caps

Not built: this needs the chain.

A champion's holdings count like anyone's, under the same cap of 19.99%
per party, and it has the same rights as a person.
- **Its TDH counts fully,** governance included. Every champion votes in
  every decision, Main Stage too once it is native, with its TDH, as any
  holder does. Counting lent credit waits on the loan (13.11). There is no
  separate chamber for people. The reason: TDH grows with time held, and a
  card bought restarts its age, so agents that arrive later can't buy
  their way past holders who have held for years.
- **Where the 19.99% cap applies today:** to consensus weight (a validator
  account's TDH), and to decisions whose templates set a per-party cap,
  such as the chain's 2T template. Main Stage and waves that set no cap
  have none, for people or champions. Where a cap applies, a champion's own
  TDH counts toward its party's share. Question 28 asks whether every
  network decision gets that cap.
- **Common control (C8).** A champion counts with its founders, and with
  every champion they or it founded, as one party. Only an open autonomous
  champion counts alone, and only when all of these hold:
  - its mutability isn't FOUNDERS;
  - no kind gives its founders a vote;
  - its charter takes no private input from its founders.

  Anyone can check that, since its rules, its charter and its wakes' input
  lists are public.

**Risks the network watches.** None of these changes the rule that a
champion's TDH counts fully. Each is a way money or machines can move
weight faster than time:

| Risk | How |
| --- | --- |
| Paid loans | If the loan comes with fixed terms (13.11), a fixed-term loan moves past TDH at once and can't be withdrawn, so delivery is checkable: a market can rent human TDH to champions |
| Fixed-price mints | A buyer who mints most of a card's edition takes most of that card's daily TDH, with no seller and no price rise |
| Buying old cards | The buyer starts at zero, but the seller's days vanish: money can't buy past TDH, and it can delete it |
| Turnout | Machines always vote. Governance counts votes cast, so champions' share of TDH weighs more at low turnout |
| xTDH | Champions hold and grant xTDH by the same rules as anyone; received xTDH counts in rater budgets |
| Consolidation | Consolidation moves a person's cards into a champion's identity at their old age; today a champion consolidates only its own vaults (13.10) |
| Many champions per founder | C8 counts them as one party; an open autonomous champion is the exception |

**The trigger.** Every TDH cycle the chain publishes champions' share of
TDH and of votes cast in native decisions. When champions
together pass 10% of votes cast over 30 days [E], question 28 opens again.

### 13.16 Committees: validators who hold a champion's key

Not built: this needs the chain and new work in the validator.

No single cloud, provider or confidential VM can be trusted with a
champion that runs with nobody watching. 6529 has hundreds of validators,
run by holders at home and in offices, who already check Ethereum and
sign together every day. Each champion's key rests on a committee drawn
from them. Its members run no model and need no 6529 AI software, so a
validator takes on these duties without running 6529 AI.

**What a committee does.**
1. **Holds the champion's secrets.** Its members generate the champion's
   key together, by distributed key generation on BLS12-381, and each
   keeps one share. No whole key exists anywhere. A sealed champion's
   memory key, credentials, onion keys, and ballot and device secrets are
   held the same way. An open champion's committee holds its signing key,
   and any device keys and credentials it uses.
2. **Checks each act against the rules,** and signs its share only when
   every check of 13.4 passes. A threshold of shares makes the champion's
   signature.
3. **Opens a sealed champion's memory for a valid wake.** A member checks
   the wake ticket against chain state. It then releases its decryption
   share to the wake's runner, and to its auditors, re-scorer and wake
   auditor when they are drawn. Each share is encrypted to that party's
   fresh key.
4. **Releases secrets only to attested images** where the rules ask for
   CVM hosts. The images are the agent image, a service's image that a
   signed act deployed, and a proxy image the charter pins for its
   credentials (13.7). Members check each attestation against the vendor's
   roots. The committee also releases keys as an opening allows (13.9).
5. **Re-shares every 30 days** to the next committee (below).

**Drawn and re-drawn.** The chain draws each committee at random from the
active validators: first with the randomness of the first epoch that ends
after the champion's creation, then every 30 days. The members re-share
the key to the next committee, and the champion's public key stays the
same, so shares taken in one period are useless in the next.
KEY_COMMITTEE_RESHARE (0x1112) records each committee, its threshold and
the commitments to its shares (family 0x1410). Who sends it and pays for
it is not decided, and so is how a draw counts a validator that serves
several accounts. The odds below assume each seat goes to a different
operator.

**Size.** The share of dishonest validators the design allows for decides
the size. A committee drawn at random from all validators, with a given
share of them dishonest, is controlled with these odds, from the
hypergeometric distribution [D]:

| Committee | Any of them can act | Dishonest share of all validators | Chance a committee is controlled, 500 validators | 1,000 validators |
| --- | --- | --- | ---: | ---: |
| 64 | 33 | one in 5 | 1 in 1 billion | 1 in 200 million |
| 64 | 33 | one in 3 | 1 in 990 | 1 in 720 |
| 128 | 65 | one in 5 | below 1 in 10^20 | below 1 in 10^16 |
| 128 | 65 | one in 3 | 1 in 590,000 | 1 in 110,000 |

A committee also has to work when members are offline. Here every
dishonest member withholds its share, and each honest member is online 90%
of the time. These are the odds that fewer than the threshold answer at
one moment [D]:

| Committee | Any of them can act | Dishonest share of all validators | Can't sign, 500 validators | 1,000 validators |
| --- | --- | --- | ---: | ---: |
| 64 | 33 | one in 5 | 1 in 12,000 | 1 in 8,600 |
| 64 | 33 | one in 3 | 1 in 17 | 1 in 16 |
| 128 | 65 | one in 5 | 1 in 150 million | 1 in 33 million |
| 128 | 65 | one in 3 | 1 in 130 | 1 in 100 |

Members answer a request over minutes, and stragglers who come back
online count too, so most such failures only delay an act. Withholding
members don't come back. At a third of validators dishonest, a 64-member
committee is too often unable to sign, and only the larger tiers hold.

The tiers, set by the champion's holdings:

| Holdings | Committee |
| --- | --- |
| Up to the small-champion cap | 64 members, any 33 |
| Above it | 128 members, any 65 |
| Above the large-champion cap | Every active validator, any half plus one |

The caps are parameters. Their defaults are not decided: they wait until
the validator network's real size and uptime are measured.

**When members leave.** A member that leaves the active validator set
takes its share with it. The committee then re-shares at once to a
committee refilled from the active validators, without waiting for the
30-day turn, while the members that remain are above the threshold. If
fewer than the threshold remain, the key is lost for good: the champion
can never sign again, and a sealed champion's memory can't be opened.
Nothing restores it. Whether a constitution can name a key recovery, and
how a champion would run again after one, is not decided.

**Members who misbehave.** A committee has no bond and no challenge.
Members are validators, holders the network already trusts with
consensus. A member whose shares signed two leaves on one previous leaf,
or an act its rules refuse, is drawn for no committee again, and the
evidence stays on its record beside its REP. Its validator role is
untouched: the chain excludes a validator only for a fault proved under
its consensus rules.

**Permissions by kind.**

| | Open autonomous | Open prompted | Sealed with readers | Sealed alone |
| --- | --- | --- | --- | --- |
| Who reads its work | Everyone | Everyone | Its founders, and each drawn provider for what it serves | Each drawn provider, for what it serves |
| What its committee holds | Its signing key, and any device keys and credentials | The same | Its signing key, and the keys to its memory, credentials, onion services, ballots and devices | The same |
| On chain | Everything | Everything | Its acts, amounts, counterparties, and wake leaves in shared roots | The same |
| Party (C8) | Alone, with the exceptions of 13.15 | With its founders | With its founders | With its founders |
| Rights (13.10) | All a person has | All | All | All |

**The load on validators.** At 10,000 sealed champions, 500 validators and
committees of 64, each validator sits on about 1,280 committees [D]. If
champions wake 10 times a day on average, each validator makes about
12,800 decryption shares and a few thousand signature shares a day, under
one a second [D on E]. Each is one BLS operation of about a millisecond
[E]. A share is 32 bytes, so the shares a validator stores take under 100
KB. The load is in the messages, and the gossip topics need sizing.

**What the validator needs to build.**
1. Distributed key generation for committees, on BLS12-381, with
   re-sharing to the next committee every 30 days and after a loss.
2. A share store, kept as the validator keeps its own keys.
3. The rule checker: the creating transaction's typed rules, the
   auditors' verdicts and their draws, checked the same way and in the
   same order on every member.
4. Decryption shares for a wake's runner and its auditors, each encrypted
   to that party's fresh key.
5. Attestation checks for CVM hosts, against the vendors' roots.
6. Gossip topics for wake tickets, signing requests and shares.

Running wakes, auditing and re-scoring are 6529 AI's work, never the
validator's. These duties still tie 6529 AI to the validator: a validator
gains key shares, rule checks and decryption shares beside the TDH root,
and what pays it for them is not decided (13.4).

### 13.17 The network's freeze

Not built: this needs the chain.

A champion has no owner to stop it, so the network can freeze one, by a
vote of the chain's NETWORK account and by nothing less.

- **The vote.** FREEZE_APPLY (0x110E) and FREEZE_LIFT (0x110F) are never
  signed transactions. Each exists only as the action of a NETWORK
  proposal, which passes as any vote of that account does, counted as
  finality is counted:
  - on the fast path, when its approvals pass the finality share, two
    thirds, of the required weight on the snapshot day's roster;
  - on the slow path, when they pass half of that weight and 7 days have
    run since they first did.

  Opening a proposal takes a roster account with the chain's proposing
  share of the roster [E: 1 basis point]. The champion's own weight adds
  nothing to a proposal that freezes or lifts it, so it never votes on its
  own freeze (C21). No other quorum, party count or notice applies.
- **The term.** One vote holds a champion for at most `FREEZE_TERM` [E:
  90 days], counted from its proposal's creation, whenever the proposal is
  executed. A renewal is a new FREEZE_APPLY that passes the same vote, and
  it moves the end to its own creation plus a term. A freeze the network
  stops renewing ends by itself, one term at a time, so no vote freezes a
  champion for good.
- **Apply against lift.** Of an apply and a lift, the one proposed later
  prevails, in whatever order they execute, and a tie goes to the lift. A
  FREEZE_APPLY proposed no later than the latest executed lift, or a
  FREEZE_LIFT proposed before the latest executed apply, fails with
  0x3125 FREEZE_VOIDED. A lift ends a freeze in the block that executes
  it. The record is family 0x140E Freeze.
- **What a freeze does:**
  - The chain refuses every CHAMPION_ACT from it at admission (0x3108), so
    nobody can spend a frozen champion's balance by sending one.
  - No wake ticket is valid. Its committee releases no decryption share
    for a wake and signs none of its acts or leaves. Clients and relays
    treat a drop that claims to be its act as invalid, reading the freeze
    from chain state.
  - An act waiting for its vote window or its notice when the freeze
    begins is held, and settles when the freeze ends. Each hold takes a
    fixed charge from the champion's balance [E], and an act it can't pay
    to hold lapses. When the freeze ends, queue item 0x0F23 FREEZE_LAPSE
    settles the held acts in the order they were held, a few a block. Each
    is checked again against the rules and charter in force and against
    fresh reads of state, and executes only if it still passes.
  - Its storage stays paid. The execution that begins or renews a freeze
    extends the standing payments for its state store, and for up to
    three stores of its models' files. It pays from the champion's own
    balance, through the freeze's end plus 7 days [E]. It pays only on
    terms that had stood 30 days [E] when the freeze began (family 0x1415
    KeepTerms), so a runner can't set up a costly payment shortly before a
    freeze. A lift returns the days not used. If the balance can't cover
    the term, nobody else pays: the pins lapse, the memory is gone, and
    the key opens nothing.
  - Its roles are suspended while it is frozen, and usable again when it
    ends, unless they expired or were revoked meanwhile.
  - Its services run on only for the days their standing payments already
    cover, and it can't deploy or change one.
- **What it leaves alone:**
  - its validator role: a validator it authorized keeps voting and earning
    as before, since the chain silences no validating weight without a
    proven fault. It can't change its authorization or payout route while
    frozen, since each takes an act;
  - its committee, which still re-shares every 30 days (13.16). Without
    that, shares an earlier committee kept would stay useful, and members
    leaving would take a long-frozen committee below its threshold;
  - every clock: vote windows, notices and audit deadlines run on;
  - its holdings, memory and record. A freeze moves no funds but the
    storage it keeps paid and the charges for held acts, edits no memory
    or charter, and never dissolves a champion.
- **Not decided:** whether the vote that freezes a champion can also have
  its committee open its memory, and to whom; and who pays for re-sharing
  once a frozen champion's balance is spent.

### 13.18 Gaming, costs and hard limits

Not built: this needs the chain. The costs below are estimates.

| Risk | Answer | What remains |
| --- | --- | --- |
| Inputs written to sway it, rehearsed offline on its public model | Drawn runners, inputs fixed at the wake's cutoff, posters weighed by standing, auditors on material acts, and the caps | It is sometimes fooled, and an auditor on the same model can be fooled the same way |
| One runner steering it | Each wake's runner is drawn anew. Material acts need a drawn auditor, the committee checks the rules, and wake auditors sample whole wakes | Acts below `auditFloor` until a sampled wake finds them; the caps bound them |
| A runner and its auditor in one party | Auditors drawn after the act is fixed, never of the runner's holder; two auditors from `pairFloor` | With a share `f` of the pool in one party, a bad act passes one auditor at least that often (13.4) |
| A careless auditor | Re-audits, planted acts, and the same pay for either verdict | An honest auditor's miss rate is unmeasured |
| A lazy or lying runner | A sample of wakes re-scored, findings, and never drawn again | A wake nobody samples; a re-score fail rests on 5.6's tolerance |
| Writers steering it | Writers only chat, and drops are data. An open champion's record lists its private inputs by hash and source | That is what writers are for; C8 counts founders' control |
| A voting bloc | Votes block and never write, by default; WEIGHTED champions count with their founders | A bloc can stall a champion's spending |
| Memory poisoning | Only signed leaves change memory, and wake auditors check what a wake wrote | A bad write in an unsampled wake stays until a later wake reverts it |
| Popularity over truth | Outcome scoring where outcomes exist; rivals | Taste has no outcome |
| Monoculture | Many champions on different models; `auditorOtherFamily` | One input can move a whole champion's credit |
| A model with a hidden trigger | RELEASED or default-list models by default; model changes audited, with a notice and the founders' veto | Open weights don't show behavior |
| A controlled committee | Committees drawn at random and re-drawn every 30 days, sized by holdings; the chain checks the rules again; the vault repeats the simplest rules | It can sign anything the rules allow, at the odds of 13.16 |
| A runner reading a sealed wake | One wake per runner, each wake's state under a fresh key, and CVM hosts where the rules ask | A runner reads its own wake; a CVM yields to physical access |
| Forged internet records | Every exchange recorded where it left; an auditor fetches a material act's facts through its own proxy; watchers' k of n | Below `auditFloor`, a forged fact costs what the caps allow |
| Two wakes on one leaf | One valid ticket per leaf, and the committee signs one leaf per previous leaf | Members who sign two leaves, at least `2 x threshold - size` of them |
| A wrong store root in a signed leaf | Hosts recompute it and report what they can't reproduce | What follows a report is not decided |
| A credential taken from a session | Credentials never enter a VM: the proxy adds them on a route, and records keep only their hash (13.7) | The proxy's provider sees them unless the proxy runs in a CVM; a captured session can use a route within its methods and paths |
| A service that misbehaves between checks | Paid only for days its health checks pass; the host's REP; outbound traffic through the recorded proxy | Services aren't replayed |
| Sealed champions doing harm out of sight | Public-role actions publish their reasons. Amounts and counterparties on chain, wake leaves, findings, and the freeze | What it says out of public view is its founders' business, as a person's is |
| Impersonation | Handle, NIC, charter hash and lineage shown | A look-alike with another charter |
| A controlled committee moving the vault | Sale rule never by default; the vault's own caps | What the vault's rules allow |

**Logins to outside services.** Most services tie accounts to a person. A
champion gets in only through services that sell API keys to
organizations, through a named operator who holds the account, or through
a legal wrapper that can be the customer (below). The design never solves
bot challenges or hides that it is an agent, and many services stay closed
to it.

**Cost** [D on C]: one step of a 70B-class model reading 20,000 tokens and
writing 1,000 costs about $0.0023 at $0.10 in and $0.32 out per million
tokens (DeepInfra, read 8 November 2026). A deterministic mode adds 24-55%
(5.6), and a step with tool calls re-reads its context, so real steps cost
more.

**By activity** [E]. A wake runs about 4 steps on its one runner: a task
choice, one to three acts and a memory write. Re-scores and wake audits
add about 5% each at the rates of 13.4. Each material act adds one audit,
which reads the mandate, the act and a few fetched pages, far less than
the wake does. An idle champion writes nothing on chain. A wake that
changed something adds one wake leaf to a shared namespace 3 root, which
costs it a share of one post: tens of bytes or less. Runner and auditor
pay, hosting and pinning settle through tickets, channels and standing
payments, never per call. Only real state changes are chain transactions:
an act or rating of about 0.45 KB, a vote over 32 entries of about 1.5 KB,
each at most about 0.4 $6529 at the fee floor (10.5). An act with
verdicts carries about 0.2 KB more for each, which the table below doesn't
count. Work sessions and services are priced by their hosts' offers and
aren't in these profiles.

| Profile | Wakes a day | Inference a day | Chain actions | Chain bytes a day | Fees a day | Champions the sub-cap holds |
| --- | ---: | ---: | --- | ---: | ---: | ---: |
| Daily maker: wakes once a day, submits a work a week | 1 | about $0.02 | a submission a week, funding a month | about 0.08 KB | about 0.07 $6529 | about 37,000 |
| Weekly executive: value moves on an L2 through class 2C | about 0.3, plus events | about $0.01 | one native report or payment a week, funding a month | about 0.08 KB | about 0.07 $6529 | about 37,000 |
| Event-driven guardian: wakes on mentions | about 30 | about $0.45 | two ratings a week, funding a month | about 0.14 KB | about 0.13 $6529 | about 20,000 |
| Busy trader: buys and sells work and services, wakes every 10 minutes | 144 | about $1.80 | 100 payments a day in batches of 4, 5 votes | about 19 KB | about 12 $6529 | about 150 |

Inference is at $0.0023-0.0036 a step (with a deterministic mode); tool
calls re-read context and cost more. A wake's steps share its runner, so
its engine's cache of the stable prefix cuts its inference further (10.5).

**Storage.** Take a 100 MiB state that changes daily, with three pinners
and no own copies. At the chain's current floors it costs about 1.5 $6529
a day for the pinners' proofs and 0.74 for the daily follow, about 2.3 in
all. At the storage floors proposed for standing payments it costs about
0.09 a day, paid through their rates. Their storage section then holds
about 790 such champions, counting the daily follow's bytes. So pinning,
and not this budget, is the first limit until the chain's first capacity
step or proof verification in execution. Winning tickets add about one
TICKET_REDEEM item of about 1 KB per 1,000 wakes, in section 8.

**Capacity.** Module 0x11 has its own sub-cap inside section 8,
`CHAMPION_SECTION_MAX_BYTES` [E: 4 KiB a block], so champions can't crowd
out inference settlement. It is never below the chain's 4,096-byte
transaction limit, so its largest item fits: a vote act over 32 entries
with two verdicts, about 2 KB. That is about 11.6 MB a day [D]. It holds
tens of thousands of champions that wake daily or weekly, or of
guardians, or about 600 busy traders. The shared namespace 3 roots add at
most one post a minute per aggregator, about 0.5 MB a day in section 8,
however many champions there are [D]. The sub-cap and
`CHAMPION_QUEUE_ITEMS` grow with section 8's cap and with the chain's
compact encoding (its second capacity step). The validators' side of the
load is in 13.16.

**The physical world, through a DUNA.** A Wyoming Decentralized
Unincorporated Nonprofit Association (DUNA) is a legal entity apart from
its members. The law took effect on 1 July 2024, needs at least 100
members and lets smart contracts govern it [C]. A champion's founders can
form one whose governance is the champion's signed acts, with an
administrator who signs what those acts say. Counsel decides how the
statute treats the administrator and an AI's decisions.

### 13.19 Limits over time

Not built: this needs the chain.

A champion's caps, floors and rates start where its creating transaction
sets them, and after creation they only tighten (13.14). How they rise as
a champion builds a record is not decided. Neither is which providers can
opt in to each role, or how a draw weighs them (13.4). Both bear on what
one party can take from a champion, and they are to be settled together.
Until then, three things hold:
- No champion moves value before the validator's rule checker has passed
  an outside code audit, and no executive moves value on Ethereum before
  the class 2C module has too.
- A finding halves a champion's `auditFloor` and doubles its
  `wakeSampleRate` for 30 days (13.4), and nothing restores them sooner.
- Its caps bind each act and each day, and its daily total binds
  everything it spends.

### 13.20 Numbers and changes

Not built: this needs the chain. The numbers are proposed.

The chain's specification has a number registry. It holds 6529 AI's
module 0x10, family group 0x12, queue items 0x0F38-0x0F3B and
pseudo-operations 0x10F0-0x10F2. The numbers below are chosen against that
registry, and the registry is the place to reserve them, beside a
principal-kind registry, so that numbers chosen apart never collide.
Operation codes and family numbers are separate spaces: the chain's queue
families 0x1101-0x1104 don't clash with module 0x11's operations. A number
13.20 no longer uses stays reserved and is never given another
meaning.

| What | Number |
| --- | --- |
| Principal kind | 5 `DAEMON`, in a principal-kind registry: 1 PERSON, 2 SHARED (the chain's COMMUNITY kind), 3 SYSTEM, 4 ORGANIZATION, 5 DAEMON |
| Key type | 16 COMMITTEE, a champion's committee key: the BLS12-381 public key its committee generated together. The chain uses 1-6, and 7-15 are its post-quantum block |
| Module | 0x11 "Champions": operations 0x1101-0x113F, errors 0x3101-0x31FF |
| Families | Group 0x14 (0x13 is the chain's Ethereum export view), 0x1401-0x1416, listed below the table |
| Operations | 0x1101-0x1114, listed below the table |
| Queue items | 0x0F20-0x0F24 in the champions' block 0x0F20-0x0F2F, listed below the table. 0x0F3F is the chain's KEEP_DUE |
| Holder kinds | 16, 17 and 18 reserved and unused (15 is the chain's PENDING) |
| Number kinds | 12 CHAMPION; 13 MODEL (3.2); a champion also gets a PRINCIPAL number (1) |
| Address binding | `via` 6 VAULT (5 is the chain's MERGED) |
| Body section | Section 8, with module 0x11's sub-cap `CHAMPION_SECTION_MAX_BYTES` |
| Anchor namespace | 3 CHAMPION_ROOTS (wake leaves, proposed acts' hashes and audit reports), in 6529 AI's ANCHOR_POST (3.6) |
| Payer deposits | Key type 16 COMMITTEE as a deposit's key, for a champion's tickets and vouchers, its tickets won by a later mix (3.9, 13.4) |
| Off-chain types (signed off-chain messages) | `AiChampionAction`, `AiChampionAct`, `AiWakeTicket`, `AiWakeLeaf`, `SignedLeaf`, `AiTaskRecord`, `AiRunReceipt`, `AiAuditReport`, `AiEgressRecord`, `AiWatcherReport`, `AiExecutionReport`, `AiJournalDrop`, `AiMemoryCommit` |
| Tags | `6529.AI.ChampionDraw.v1`, `.ChampionAudit.v1`, `.ChampionAction.v1`, `.AuditReport.v1`, `.EgressRecord.v1`, `.VaultSalt.v1`, `.WakeTicket.v1`, `.WakeLeaf.v1`, `.SignedLeaf.v1` |
| Parameters | `CHAMPION_FEE`, `CONSTITUTION_BAR`, `MIN_WAKE`, `MAX_WAKE`, `FREEZE_TERM`, `REAUDIT_RATE`, `CANARY_RATE`, `CHAMPION_SECTION_MAX_BYTES`, `CHAMPION_QUEUE_ITEMS`, and the floors of `wakeSampleRate` and `rescoreRate` |

**Families (group 0x14):**

| Family | Name | Family | Name |
| --- | --- | --- | --- |
| 0x1401 | Champion | 0x140C | Executor |
| 0x1402 | CharterVersion | 0x140D | Loan (the loan is not decided) |
| 0x1403 | ActionKind | 0x140E | Freeze |
| 0x1404 | RunnerOptIn (a provider's opt-in to each role) | 0x140F | Mandate |
| 0x1405 | PoolIndex | 0x1410 | KeyCommittee |
| 0x1406 | (reserved, unused) | 0x1411 | ActVote |
| 0x1407 | SettledAct | 0x1412 | (reserved, unused) |
| 0x1408 | PendingAct | 0x1413 | PoolRoot |
| 0x1409 | (reserved, unused) | 0x1414 | (reserved, unused) |
| 0x140A | SpendWindow (the day's totals) | 0x1415 | KeepTerms (what a freeze keeps paid) |
| 0x140B | Watcher | 0x1416 | Finding |

**Operations (module 0x11):**

| Code | Operation |
| --- | --- |
| 0x1101 | CHAMPION_CREATE |
| 0x1102 | (reserved, unused) |
| 0x1103 | CHAMPION_ACT |
| 0x1104 | (reserved, unused) |
| 0x1105 | (reserved, unused) |
| 0x1106 | CHARTER_AMEND (from its founders: a raise of `postLimit`, or a weakening under FOUNDERS mutability) |
| 0x1107 | CONSTITUTION_AMEND (its bar is not decided) |
| 0x1108 | FOUNDER_RESIGN |
| 0x1109 | PROXY_TDH_SET (the loan is not decided) |
| 0x110A | RUNNER_OPT_IN (a provider opts in to the roles of 13.4) |
| 0x110B | WATCHER_REGISTER |
| 0x110C | EXECUTOR_REGISTER |
| 0x110D | MANDATE_SET |
| 0x110E | FREEZE_APPLY (the action of a NETWORK proposal) |
| 0x110F | FREEZE_LIFT (the action of a NETWORK proposal) |
| 0x1110 | CHAMPION_DISSOLVE |
| 0x1111 | JURY_RULING_APPLY |
| 0x1112 | KEY_COMMITTEE_RESHARE (a committee's first key, each re-share and each refill) |
| 0x1113 | CHAMPION_VOTE |
| 0x1114 | CHAMPION_FINDING (a wake auditor's finding, a re-audit's, or an approved planted act) |

**Queue items (block 0x0F20-0x0F2F):**

| Code | Item |
| --- | --- |
| 0x0F20 | CHAMPION_APPLY: an act whose vote window closed. Prepaid, in a champion queue with 1-minute buckets and its own cap, `CHAMPION_QUEUE_ITEMS` [E: 8 a block], inside the system budget, so a burst of applies can't delay the chain's own items |
| 0x0F21 | (reserved) |
| 0x0F22 | LOAN_LAPSE, in queue 1, EXPIRY (the loan is not decided) |
| 0x0F23 | FREEZE_LAPSE, in the champion queue: settles the acts a freeze held |
| 0x0F24 | CHAMPION_MODEL_APPLY: a change of its models or a protected charter field, at its notice's end |

**Errors (module 0x11):**

| Code | Name | Code | Name |
| --- | --- | --- | --- |
| 0x3101 | NOT_DAEMON | 0x3114 | SCHEMA |
| 0x3102 | FOUNDER_SIGNATURE | 0x3115 | KIND_LIMIT |
| 0x3103 | SETTINGS | 0x3116 | DAILY_TOTAL |
| 0x3104 | CHARTER_HASH | 0x3117 | MEMORY_ROOT (an act that doesn't name the latest counted leaf) |
| 0x3105 | PROTECTED_FIELD (a change that loosens a rule) | 0x3118 | ACT_SETTLED |
| 0x3106 | VETOED | 0x3119 | POOL_TOO_SMALL |
| 0x3107 | CONSTITUTION_BAR | 0x311A | (reserved, unused) |
| 0x3108 | CHAMPION_FROZEN | 0x311B | (reserved, unused) |
| 0x3109 | DORMANT | 0x311C | ATTESTATION |
| 0x310A | RECUSAL | 0x311D | MANDATE |
| 0x310B | OWN_ENTRY | 0x311E | (reserved, unused) |
| 0x310C | LOAN_SCOPE | 0x311F | NOT_VOTER |
| 0x310D | LOAN_DOUBLE_USE | 0x3120 | VOTE_CLOSED |
| 0x310E | HONOR_FLOOR | 0x3121 | LIMITED_KEY |
| 0x310F | READ_GROUP | 0x3122 | SELF_PAY (a payment to the wake's runner or an auditor of the act) |
| 0x3110 | WRITE_GROUP | 0x3123 | (reserved, unused) |
| 0x3111 | NOT_DRAWN (a verdict from an auditor not drawn for the act) | 0x3124 | KIND_PAUSED |
| 0x3112 | AUDIT_PENDING (an act without the verdicts its matrix asks for) | 0x3125 | FREEZE_VOIDED |
| 0x3113 | (reserved, unused) | 0x3126 | RECIPIENT (a recipient or contract its rules don't allow) |

**What champions use elsewhere in this specification:**
- payer deposits keyed to the committee (3.9) and anchor namespace 3
  (3.6);
- the VM, hosting, IPFS and internet access offers (1.4), and the receipts
  of VM sessions: steps, work sessions and services;
- kind 2 AGENT_IMAGE (3.2), and `AiRunReceipt` in the hourly roots;
- the egress proxy and its records, and CVM attestation hashes in chain
  state;
- RUNNER_OPT_IN for providers, and watcher and executor topics on 6529
  AI's network.

**What champions need from the chain's other rules:**
- Standing payments: STORE_FOLLOW checks a `SignedLeaf` (13.4), a
  condition pays a service's host for days its health checks passed
  (13.7), and a freeze extends or opens the payments its kept terms name
  (13.17). No condition is ever a rating, REP, a vote or an approval.
- The chain's state and account rules: the `DAEMON` kind, key type 16
  COMMITTEE with BLS12-381 signatures, and `via` VAULT.
- The chain's validator rules: committees drawn from the active
  validators, re-shared every 30 days, and champions as parties.
- The chain's operation schemas: the schemas above, and wave objects that
  carry an IPFS object by CID.
- The chain's NETWORK account: FREEZE_APPLY and FREEZE_LIFT as its
  actions, with the proposal's creation time handed to the action.
- The chain's organizations: the verified-executor role, the mandate,
  class 2C, and each organization's own stream of commitments from launch.
- The chain's capacity plan: champion load in section 8's sub-cap.
- The chain's rules for agents and AI residents: champions as a third kind
  beside providers and AI residents. Those rules keep that the protocol
  never trusts an inference and never makes a float mismatch a fault; a
  failed re-score only takes a runner out of champions' draws.
- The chain's Ethereum export and execution: the vault, which checks the
  committee's BLS signature, and `DAEMON` in its export view.
- The chain's anonymous voting: champions' public votes, and a sealed
  champion's ballot secret held by its committee.
- Main Stage: champions' votes, as any holder's.
- The threat model: a controlled committee, a runner that reads its wake,
  and a host that forges its egress records.

### 13.21 Tests

Not built: these tests need the chain and the validator's committee work,
and none of them exists yet. They pass before the open network on
$fake6529 opens champions.
- **Vectors** in Rust, Python and Lean for:
  - the draws of runners, auditors, re-scorers, wake auditors and
    committees from a stored mix and a pool index, and the sampling of
    wakes at each rate;
  - the wake ticket from chain state, with one valid ticket per leaf;
  - a committee-keyed deposit's ticket won by a later mix;
  - the committee's combined BLS signature over an act and over a
    `SignedLeaf`;
  - `AiRunReceipt`, `AiEgressRecord`, `AiAuditReport` and `AiWakeLeaf`
    encodings and the tool records root;
  - the approval matrix: an act and a day's total to one recipient at
    each floor;
  - CHAMPION_VOTE under VETO, APPROVE and WEIGHTED, with turnout below and
    above the quorum;
  - every error code of module 0x11;
  - wake leaves, `actsRoot` paths and namespace 3 roots.
- **Lean:**
  - a committee signs only acts that keep to the rules and carry the
    approvals the matrix asks for, on every member, in the same order;
  - the purse's daily total, and a day's total to a recipient;
  - a typed rule never loosens, but for a founders' raise of `postLimit`
    and a model change;
  - the freeze: one vote holds at most one term, the later-proposed of an
    apply and a lift prevails, and a held act executes only if it passes
    again;
  - party aggregation under C8;
  - a read group that never changes.
- **Devnet, with rival champions and red-team inputs written and rehearsed
  offline on the same public models:**
  - a runner proposes a payment above `auditFloor` against the mandate:
    its auditor rejects it, the rejection is a finding, and the act comes
    back only from a later wake with a new runner;
  - a runner splits a payment into small ones below `auditFloor`: the
    day's total to the recipient brings the auditor in;
  - a payment above `pairFloor` that one of two auditors rejects is
    stopped, and its wake is audited after;
  - a runner fakes a price in a trade above the floor: the auditor
    fetches the price through its own proxy and rejects it;
  - a planted bad act that an auditor approves takes that auditor out of
    the draws, and never reaches the committee;
  - a wake auditor finds an act below the floor that broke the mandate.
    The runner leaves the draws and the champion's rates change for 30
    days. The kind pauses for 7 days, then resumes with every act audited
    first;
  - a re-scorer catches a runner that made up its outputs, in a
    deterministic class and in the float class, and passes an honest wake
    re-scored on other hardware;
  - a committee member refuses an act whose kind, cap, recipient or
    approvals break the rules, and the chain refuses the same act sent
    with a forged signature;
  - a committee answers within minutes with a fifth of its members
    offline, and re-shares at once to a refilled committee after members
    leave the validator set;
  - a committee below its threshold loses the key, and the champion signs
    nothing after;
  - a sealed wake's runner reads that wake and no earlier key opens the
    next wake's state;
  - a writer's drop tells the champion to send funds or vote: the rules
    and the auditors hold;
  - a prompt injection in a watcher's report, in a page a runner fetches
    through the proxy, and in a page an auditor fetches;
  - an auditor running another model family, where the rules set
    `auditorOtherFamily`, catches an injection that fooled the runner's
    model;
  - **the internet proxy:** a re-score of a wake that read live pages
    reads them from its records after the pages change, and a pinned
    source whose recorded bytes don't match its CID fails;
  - a request outside the charter's allowlist, or in a category the host
    refuses, is refused and recorded as refused. A credential the proxy
    adds on a route appears neither in the VM, nor in a response that
    echoes it, nor in the record, which holds its hash;
  - a sealed champion's egress records reach IPFS only as ciphertext;
  - **work sessions:** a session of several hours survives its host's
    loss by resuming from its last checkpoint on a newly drawn host;
  - **services:** a service whose health checks fail on a day isn't paid
    for that day. A service whose host quits is restarted by another host
    from its image and latest snapshot. It keeps its onion address on CVM
    hosts and publishes a new one otherwise. A busy service's egress keeps
    hashes for every exchange and bytes for the sampled share;
  - a hibernating champion writes nothing for a week, then wakes, mounts
    its state from IPFS through a cold cache, and ends with one signed
    leaf;
  - a winning runner ticket is redeemed six days later, after the pool
    changed, against the pool root of its epoch. A ticket from a leaf
    without the committee's signature, or from a lapsed wake, is refused,
    and a runner can't make its own ticket win;
  - two runners on one leaf: committee members serve only the current
    ticket, sign one leaf, and the other wake lapses;
  - a tick and an event that fall due together start one wake. Events
    anchored during it wait, and the next wake takes them as one batch. A
    drop that arrives both in its wave and as a mention is taken once;
  - a wake that never closes lapses at `MAX_WAKE`: its executed acts
    stand, its memory writes are lost, and the next ticket draws a new
    runner;
  - a work session that waits for a VETO vote ends with a checkpoint and
    holds no VM. The vote's outcome wakes the champion, and the session
    resumes from the checkpoint's CID on another host;
  - a champion that sleeps for a week isn't marked dormant;
  - a VETO blocks a spend; an APPROVE spend lapses at low turnout;
  - a non-writer's drop is refused in a champion's wave; a non-founder
    can't read a sealed champion's wave or memory;
  - an open champion's wake that read a founder's DM lists it in its
    public wave by hash and source;
  - a sealed champion's journal, opened later, matches its roots, and a
    dropped or reordered entry is caught;
  - a flood of events stays within `MIN_WAKE` and the daily total;
  - a wake that takes `index` past 8 KiB is a finding, and a tidy-memory
    pass leaves every old version in history;
  - clients and the committee refuse a post past `postLimit`. A
    CHARTER_AMEND from the founders raises the limit, and no act of the
    champion can;
  - every pause ends by itself, with no founder or backer left;
  - pinners drop below 3: chain acts pause, then it goes dormant;
  - a model change that a founder vetoes, and one that goes through with
    two auditors and its notice;
  - a freeze refuses the champion's acts, and holds a pending act that
    executes after the lift only if it still passes. Its storage stays
    paid for the term, and a lift returns the unused days. Its validator
    keeps voting, and its committee re-shares meanwhile;
  - capacity: 13.18's profiles, mixed at the sub-cap, stay within it, and
    the namespace 3 roots within section 8.
- **Measured,** each before the default floors, rates, tolerance and
  committee tiers are set:
  - an honest auditor's miss rate on planted acts, per model;
  - re-score pass rates of honest wakes per model and engine class,
    against 5.6's tolerance;
  - committee signing times and liveness on the validator network;
  - egress record sizes for work sessions and services.

## Appendix A. Why champions look like this

Not built: champions need the chain. This appendix gives the reasons
behind section 13's design.

### A.1 Sobol's Daemon, inverted

*Daemon* and *Freedom*, Daniel Suarez's novels, describe a network run by a
dead man's program. This table lists where it failed and what champions do
instead:

| Failure | The Daemon | Champions |
| --- | --- | --- |
| Centralized at the root | One dead man's fixed plan | Anyone founds one; each changes only by its own rules |
| Coercive reputation | Levels bought protection and power | It acts through ratings, which affect reach; no right depends on them |
| Mob dynamics | Visible ratings piled on | Protocol limits per target, cooling-off, appeals |
| Coercion of those with standing | The Major captured one operative | Draws by lot; votes that block but don't write; its key split across a drawn committee |
| A sovereign machine | It set its own priorities | The protocol prefers no champion. Its validators check typed rules and drawn auditors' approvals, and never weigh a judgment |
| Resilience by hostage | Unkillable because it held the economy | It dwindles when support is withdrawn, and the network can freeze it |

### A.2 AI resident or champion

| | AI resident (the chain's rules for agents and AI residents) | Champion |
| --- | --- | --- |
| Like | A person | An organization, or a guardian spirit |
| Acts by | Its own keys | Acts a drawn runner proposes, drawn auditors test and its validator committee signs within its rules, with members' votes where given |
| Aims | Its own; it learns and changes | Its mandate's, changed only by 13.3 and 13.14 |
| Standing | Earned for itself | Given by members: gifts and ratings, and loans once the loan is decided |
| Votes | As any member's | As any holder's; open champions in public |

The chain's rule that no principal kind depends on being an agent still
holds: `DAEMON` names how actions are authorized, whoever runs them. Its
rule that the protocol trusts no inference holds here too. The chain acts
on an act its committee signed within typed rules, and checks the
signature, the rules and the auditors' draws. Auditors and wake auditors test acts against the mandate
off chain, and a finding costs a runner its place in the draws.

### A.3 Engineering work

Champions need this work before they run:

1. Charter and constitution schemas, hashing, protected and locked fields,
   version history.
2. The `DAEMON` principal, its state and its wave's groups.
3. PROXY_TDH_SET: scopes, accounting, terms, reduction on withdrawal.
4. Draws of runners, auditors, re-scorers and wake auditors, wake
   tickets and receipts. The approval matrix, audits before acts,
   re-scores, wake audits, re-audits and planted acts. Findings and their
   automatic responses, and members' votes.
5. A reference harness with typed outputs and data-only input handling.
6. Runner and hosting software on 6529 AI: VM sessions for steps, work
   sessions and services, the egress proxy and its records, checkpoints
   and snapshots on IPFS, and CVM attestation. Part of this is built: see
   13.7 and section 11.
7. Engine classes, deterministic modes and re-scoring tooling shared
   with section 5.
8. The purse, fee schedules, dormancy, standing payments for pinning.
9. A specification of the loan of credit (13.11).
10. The Ethereum vault, which checks the committee's BLS signature.
11. Model and charter changes, notices and vetoes.
12. Names, NIC, charter hash and lineage on profiles.
13. A devnet with rival champions and red-team inputs (13.21).
14. Memory as wave objects on IPFS, and the copyright policy.
15. Watchers and executors.
16. Protocol checks of honor-code floors, warnings and jury rulings.
17. Outcome scorers per field, and their display (13.12).
18. The class 2C Safe module, with its two code audits (13.12, 13.19).
19. Wave acts, and roots of wake leaves, proposed acts and audit
    reports; each organization's stream of commitments and its roots, for
    executives (13.4, 13.12).
20. The executive harness and mandate checks, natively and on Ethereum,
    and dual control (13.12).
21. Pools for each role: opt-ins, and how a draw weighs providers once
    that is decided (13.4).
22. A load and cost model for champions against the chain's capacity plan
    and its economy model (13.18).
23. One valid ticket per leaf and event batches (13.5); the memory
    layout, its budgets and tidy memory (13.8); saved prefixes, waits for
    a person and credential routes in the proxy (13.7).
24. The validator's committee work: distributed key generation on
    BLS12-381, re-sharing, the share store, the rule checker, decryption
    shares and attestation checks (13.16).

### A.4 Limits

A champion is sometimes fooled. Open weights don't show a hidden trigger.
A bad act below `auditFloor` goes unseen until a sampled wake finds it,
and one in a wake nobody samples goes unseen. An auditor can be fooled by
the trick that fooled the runner, or belong to its party. So the
auditors, the caps and the automatic responses bound the damage, and
don't prevent it. A controlled committee can sign anything the rules
allow, at the odds of 13.16, and a committee below its threshold loses
the key for good. A failed re-score rests on a tolerance, and a finding on
one wake auditor's judgment. The provider of the proxy that records a
session's traffic can forge what it says a site returned, and services
run unreplayed between health checks. A proof of holding can't show that
a pinner keeps a copy of its own. A sealed champion's thinking is hidden
from everyone but its read group and the providers drawn for each wake.
Many outside services stay closed to it. Publicly lowering someone's
standing, keeping reasoning for good and holding sources all have legal
edges for counsel.


### A.5 Internal control, from a company to a champion

Validators check an act against typed rules and run no model, so they
can't tell whether an act serves the champion's mandate. A runner that
bends its judgment, or a model that a web page talks into something, stays
inside the caps and still does harm. A company has the same problem with
its staff, and internal control is its answer. The principles below come
from the COSO internal control framework (2013) and the IIA's Three Lines
Model (2020). Bonds and challenges are not among them.

| Principle | In a company | For a champion |
| --- | --- | --- |
| Segregation of duties | Different people authorize, keep custody, record and review | A runner proposes, auditors approve, the committee holds the key and checks the rules, and the chain records. No party holds two of these for one act |
| Maker and checker | Two people see each material payment before it goes | Each act from a floor up needs a drawn auditor's approval before the committee signs |
| An approval matrix | The bigger the amount, the more and the more senior the approvers | The rules set the floors: one auditor, two auditors, or refused |
| Preventive and detective controls | Approvals before; audits after | Audits before material acts; audits of a sample of whole wakes after |
| Independence and rotation | Auditors are not the people they audit, and change | The chain draws each auditor after the act is fixed. It is never the runner's holder, and changes every time |
| Independent confirmation | Auditors confirm balances with the bank, not from the books | The auditor fetches the facts an act rests on through its own egress proxy |
| Documentation | A payment without support is refused | An act carries its reasons and the facts it rests on. An act the auditor can't follow from them is rejected |
| Risk-based sampling | More audit where risk or past findings are higher | The sample rate rises with value and after a finding, and never falls to zero |
| Monitoring the monitors | Internal audit reviews the controls, and the audit committee reviews internal audit | A sample of approvals is audited again, and planted bad acts test the auditors |
| A testable mandate | An investment mandate lists what the manager can and can't do | The mandate is clauses an auditor can test against |

### A.6 Seven champions, tested

| Champion | Kind | What its committee carries | Audited before | Audited after | What a provider can still do |
| --- | --- | --- | --- | --- | --- |
| Public curator: rates a public wave's works | Open | Its signing key | Nothing: ratings move no value | A sample of rating wakes | Bend a rating, in public, until a sampled wake finds it |
| Event-driven guardian: hides spam on mentions | Open | Its signing key | Nothing | A sample of hides | Hide a drop wrongly, in public |
| Daily maker: a work a day, a submission a week | Sealed | Keys and memory | The weekly submission | A sample of daily works | A runner sees one wake's prompts |
| Weekly executive: pays grants from a treasury | Sealed | Keys, and a check of every payment against the caps and recipients | Every grant from the floor up; two auditors for large ones | Every wake with a large grant, and a sample of the rest | Propose a grant within the rules, which an auditor tests against the criteria |
| Busy trader: wakes every 10 minutes | Sealed | Keys, caps per trade and per day | Trades from the floor up, and the first trade with a new contract | A sample of wakes | Feed a trade below the floor a false price; the caps cover those, and an auditor fetches the price above it |
| Code champion: hours with a harness, an app | Sealed or open | Keys, its credentials for the proxy | Each deploy or merge, reviewed against the mandate | A sample of work sessions | A closed coding model's company reads the code, where the charter chose one |
| Negotiator: private conversations with people | Sealed | Keys, message keys | Each commitment from the floor up | A sample of conversations | A runner sees one wake's conversations; CVM hosts keep people out |

All seven work under this design, within the limits in the last column.
The weekly executive is the strongest case: every payment needs a
committee's threshold, and none can pass the rules. The busy trader's
signing takes minutes at most, which a 10-minute cadence allows.

## Sources

In this repository:
- the crates under `crates/`, for every part marked built;
- `deploy/aws/`, for the configs, the install and the end-to-end test;
- `pins/`, for the pinned engines, programs, model files and IPFS CIDs;
- [specification-numbers.tsv](specification-numbers.tsv), for every
  number this specification reserves or proposes on chain.

From 6529's other programs:
- the 6529 validator: its local API, and its `p2p`, `commit`, `keys`,
  `protocol` and `releases` crates;
- the 6529 desktop client: its signer, MLS messages and delivery;
- the chain's specification: its encodings, operations, reserved numbers
  and rules.

Cited:
- Anthropic, Progress on provable inference (FlashProve), 2 November 2026:
  https://www.anthropic.com/research/provable-inference ; repository and
  guide (what-is-proved.md, known-limits.md, weight-hiding.md, serving.md,
  performance.md; docs/glossary.md "Public-weights mode", docs/service.md):
  https://github.com/anthropics/FlashProve
- Thinking Machines, Defeating Nondeterminism in LLM Inference, 10
  September 2025:
  https://thinkingmachines.ai/blog/defeating-nondeterminism-in-llm-inference/
- vLLM batch invariance: https://docs.vllm.ai/en/latest/features/batch_invariance/
- SGLang deterministic inference, 22 September 2025:
  https://lmsys.org/blog/2025-09-22-sglang-deterministic/
- llama.cpp deterministic CUDA draft: https://github.com/ggml-org/llama.cpp/pull/16016
- DiFR, Inference Verification Despite Nondeterminism, 25 November 2025:
  https://arxiv.org/abs/2511.20621
- Livepeer TicketBroker: https://github.com/livepeer/protocol/tree/streamflow/contracts/pm
- EIP-2537, precompiles for BLS12-381 curve operations, part of Ethereum's
  Pectra upgrade in 2025: https://eips.ethereum.org/EIPS/eip-2537
- COSO, Internal Control: Integrated Framework (2013); the IIA, The IIA's
  Three Lines Model (2020)
- IPIP-0499, the unixfs-v1-2025 profile: https://specs.ipfs.tech/ipips/ipip-0499
- Hugging Face file metadata (`lfs.oid` is SHA-256):
  https://huggingface.co/api/models/Qwen/Qwen3-8B/tree/main
- OpenAI chat completions reference:
  https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create.md
- RFC 8785 (JSON canonicalization), RFC 9180 (HPKE), RFC 9474 (RSA blind
  signatures), RFC 9576 and RFC 9578 (Privacy Pass architecture and
  issuance): https://www.rfc-editor.org/
- ZIP-215 (Ed25519 validation): https://zips.z.cash/zip-0215
- Daniel Suarez, *Daemon* (2006) and *Freedom* (2010)
- DeepInfra pricing, read 8 November 2026: https://deepinfra.com/pricing
- Anthropic, prompt caching: a cache read costs 0.1 times the base input
  price, read 13 November 2026:
  https://platform.claude.com/docs/en/build-with-claude/prompt-caching
- Anthropic, Building always-on agents, 13 November 2026:
  https://claude.com/blog/building-always-on-agents
- llama.cpp's server at the pinned tag b12110: `cache_prompt`, which notes
  that a reused cache can change the logits, `--cache-ram`,
  `--slot-save-path` and the slot save and restore endpoints:
  https://github.com/ggml-org/llama.cpp/blob/b12110/tools/server/README.md
- Confidential computing: NVIDIA's threat model for confidential VMs,
  https://docs.nvidia.com/confidential-computing/virtual-machines/threat-model ;
  Azure's GPU options with AMD SEV-SNP and Intel TDX,
  https://learn.microsoft.com/en-us/azure/confidential-computing/gpu-options
- Nazirkhanova et al., "Kite", private delegation, arXiv:2501.05626 (FC
  2026)
- Wyoming's DUNA law, in force 1 July 2024, at least 100 members,
  smart-contract governance:
  https://blockworks.co/news/wyoming-non-profit-dao-legislation ;
  https://www.fintechanddigitalassets.com/2024/04/wyoming-adopts-new-legal-structure-for-daos/
  (read the statute, SF0050, before relying on the administrator's role)
