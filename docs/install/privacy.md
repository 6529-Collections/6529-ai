# Privacy and safety

When you use 6529 AI on this computer alone, nothing goes on the 6529 AI
network. When you use a model from another provider, that provider reads
every prompt you send it, and over a direct connection it sees your
address. When you serve, your computer runs other people's requests. Each
section names what protects you and where that protection stops, and
[SECURITY.md](../../SECURITY.md) has every known limit.

## On this computer only

With **Only this computer** chosen on Provider, Start, as it is on a
fresh install, nothing goes on the 6529 AI network.

- The page and the API answer on `127.0.0.1` and `[::1]` only. Other
  computers can't reach them, unless the config turns on gateway mode.
- A sign-in link works once, within 24 hours, and only from this
  computer's address bar. Whoever can run `6529-ai-cli open` as you, or
  read `run/` in the data folder, can sign in.
- Chats stay in this browser's storage. The service keeps no chat.
- A model from another company, added in Settings with your own key,
  sends your prompts and images to that company's API from this
  computer. The company sees them and this computer's IP address. Once
  a day the service also asks each company for its model list, with your
  key, so the company sees this computer's address daily even when
  nobody chats. [closed-models.md](closed-models.md) says what goes where.
- Fetching a model asks an IPFS gateway, or Kubo's peers, for its files
  by CID. They see which model this computer fetches, and its address.
- **With IPFS on, Kubo joins the public IPFS network,** even with the
  6529 AI network off, and never through Tor. By default it announces
  this computer's IP address as a holder of each model it keeps, for
  anyone to look up, and sends those files to any peer that asks, with no
  bandwidth limit. [ipfs.md](ipfs.md) says how to turn announcing off,
  remove a model, or stop.

## Updates

- **The update check** asks 6529.io for 6529's signed release list once
  an hour, through Tor unless the network's transport is direct. 6529.io
  sees that some computer checked, not this computer's address.
- **With automatic updates on**, or after Update now, the service
  downloads this computer's file of the newest release the same way. The
  file's name says the system. On Windows and Linux it also downloads, once,
  this release's own package, to go back to, while this release is the
  newest.
- **The updater installs only what 6529's release key signed**, and checks
  each file's SHA-256, and on Windows and the Mac its code signature. On
  Windows and Linux it runs with the system's rights. Settings, About,
  **Install updates automatically** turns it off.

## Using models from other providers

- **On Tor, the default, providers see a Tor relay's address, never
  yours.** With `transport = "direct"` or `"both"` in `[network]`, every
  computer you connect to sees your IP address, at home your home's
  address.
- **The provider reads what you send it:** prompts, images and audio
  files, and can keep them or pass them on. Nothing stops it.
- **Nothing checks a reply.** A provider can answer from another model,
  or with anything. An agent that runs tool calls from a network model
  trusts every provider of that model.
- **Your account goes to providers that ask,** once it is linked: this
  computer shows the account and one of its serving keys. A computer
  that isn't linked shows only its peer ID, which is new at each start
  of the network.

## Serving to others

- **Your onion address is published.** On Tor, this computer's provider
  document gives its onion address and no IP address, and every peer
  reads it. With `direct` or `both`, the document also lists the
  addresses it listens on, at home your home's address.
- **You read what others send,** and so do the engines on this computer.
  Requests are free and open by default. Anyone on the network can send
  up to 2 at once and 30 a minute, and 8 at once in all. `[network]` in
  the config can set other limits, or list whom to serve.
- **The authorization is public on the network.** It goes into the
  provider document, with your wallet's address and this computer's
  serving key. The authorization itself holds no IP address or place.
- **Others' agents run here,** with the VM or hosting offer on: in gVisor
  or a Firecracker microVM on Linux, or in a Linux VM of its own on a
  Mac. On Linux the service runs as root while either offer is on, so an
  escape from gVisor or Firecracker gives that agent root on this
  computer. On a Mac the VM runs as you, so an escape from it gives the
  agent your rights.
- **Others' traffic leaves from your address,** with the internet access
  offer on. Sites they visit see your address, and complaints and blocks
  come back to it. The proxy records each connection.
- **IPFS serves what it pins to anyone who asks,** with the IPFS offer
  on, and tells them this computer holds it.

## What your wallet signs

Linking signs one message, never a transaction. Your wallet shows the
sentence "These keys may serve 6529 AI offers for this account and
nothing else. They cannot move NFTs or funds." The message names no
chain and no contract, so it can't run as a transaction, and it costs no
gas. [link-account.md](link-account.md) shows each field the wallet
shows.

Sign only a message your own computer's page drafted, from `127.0.0.1`.
6529 never sends you an authorization to sign, and never asks for a seed
phrase.

## What protects this computer

- A model's files are kept only when their size and SHA-256 match its
  manifest. Whoever publishes the registry index decides what it lists,
  and nothing signs the index.
- The engines run as separate programs that answer on loopback only,
  under the service's own user.
- Turning off an offer that serves something asks first, and says what
  ends. Turning the network off ends every connection.

## What was tested

The network's limits above are the service's defaults, read from its
code. The words on the page were read on
Windows Server 2025, on a test network over loopback. Nobody has checked
what a home router or a real wallet shows.
