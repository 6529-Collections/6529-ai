# Share your models over IPFS

With IPFS on, 6529 AI keeps the models you download in IPFS and shares
them. Another computer that fetches the same model can get its files
from yours, and your next downloads come from IPFS peers before the
HTTPS gateways. It works on one computer alone: the 6529 AI network
can stay off.

IPFS runs through Kubo, the standard IPFS program, which every package
of 6529 AI carries. 6529 AI starts Kubo when IPFS is on and stops it when
IPFS is off.

## Before you start

- 6529 AI installed and running, with the page signed in:
  [getting-started.md](getting-started.md).
- The registry in the config, as every package's default config has it.
  IPFS shares registry models only.
- Room on the disk for the models. Kubo itself takes little: it keeps
  references into a model's files, unless the model came through Kubo
  (below).

## What turning it on does

- **The models you download go into IPFS,** up to the storage limit, 10
  GB unless you set another. A model fetched while IPFS is on goes in
  when it is on disk. Each time IPFS starts, the models you downloaded
  before go in too, one at a time: Kubo reads each file from disk first,
  so a large model takes as long as reading it.
- **A model goes in whole or not at all.** One that doesn't fit under
  the limit stays out, and the IPFS section says so under it.
- **Your next downloads come from IPFS peers first,** such as other
  computers that share the same model. The HTTPS gateways serve a model
  only when no peer sends its first block within 30 seconds.
- **Other computers find your copies.** Kubo announces this computer in
  the public IPFS DHT as a holder of each file it keeps, so a computer
  fetching the same model asks yours.

## What it exposes

The page says this before IPFS turns on.

- **Kubo joins the public IPFS network.** Every peer it connects to sees
  this computer's IP address, and which files it asks for, so peers can
  tell which models you download.
- **Announcing publishes your IP address** beside each file Kubo keeps.
  Anyone can look up which computers hold a model, and find yours. An
  announcement lasts up to 48 hours, so your address stays listed that
  long after you turn IPFS off or remove a model. To keep the files in
  IPFS without announcing them, turn **Announce this computer** off in
  the IPFS section.
- **Kubo takes connections on port 4001,** TCP and UDP, on every
  address of this computer. It opens no port on your router. Behind a
  home router it keeps a reservation on a public IPFS relay, so a peer can
  reach it there and then try a direct connection through the router.
- **There is no bandwidth limit.** Kubo sends each file it keeps to any
  peer that asks, as fast as your connection carries it. The IPFS
  section shows how much it sent since Kubo started. To stop it, turn
  IPFS off.
- **Kubo's traffic never goes through Tor,** even when the 6529 AI
  network does.

[privacy.md](privacy.md) and [SECURITY.md](../../SECURITY.md) list every
limit.

## Your firewall

| System | What happens when Kubo takes connections |
| --- | --- |
| Windows | The installer adds a rule to Windows Defender Firewall, "6529 AI: Kubo, for IPFS", that lets connections in to `C:\Program Files\6529 AI\kubo\ipfs.exe`, on every network profile. Windows doesn't ask. Uninstalling removes the rule |
| macOS | The firewall is off unless you turned it on. On, with its default to allow signed software, macOS lets the signed Kubo take connections. Without that default, it asks whether to let "ipfs" accept incoming connections |
| Linux | Kubo runs as the service's user, `ai6529`. A firewall such as `ufw`, when you turned one on, refuses peers until you allow port 4001: `sudo ufw allow 4001` |

Peers that can't connect to Kubo don't stop your downloads: Kubo
connects out to them.

## Turn it on

1. Open **Provider**, then **IPFS**.
2. Read what turning it on does and exposes.
3. Set the storage limit, in GB, if 10 GB doesn't suit you. Leave
   **Announce this computer as a holder** checked to share the models.
4. Press **Turn IPFS on**.

The switch under **Provider**, **Machine**, **Offers** turns it on too,
after a question that says the same in short. The page keeps your
choices in `ipfs.json` in the data folder.

The section then says how many peers Kubo is connected to, and the
addresses it gives them. **Models in IPFS** lists each model in IPFS,
with its files, its size and when it went in.

## Change the storage limit

Type the new limit in GB beside **Storage limit**, and press **Save**. It
holds at once. The service refuses a limit below what the pins take:
remove a model first.

The limit counts each model's size once. On disk a model takes its size
once when it came from a gateway, or was on disk before, since Kubo then
keeps references into its files. A model that came through Kubo, from a
peer, takes its size twice: in the model's folder and in Kubo's store, in
the data folder's `ipfs/`.

## Stop sharing

- **One model:** press **Remove** beside it under **Models in IPFS**.
  Its pins go, and Kubo drops its blocks, so this computer no longer
  hands them out. Its files stay on this computer and you can still chat
  with it. It stays out of IPFS, and later downloads of it come from the
  gateways, until you press **Share again**.
- **Everything:** press **Turn IPFS off**, or use the switch under
  **Machine**. Kubo stops, and this computer shares nothing. The pins
  stay for the next time.
- **Everything, for good:** with IPFS off, delete the `ipfs` folder and
  `db/pins.json` in the data folder. The next start of IPFS makes a new
  Kubo repository, with a new peer ID, and puts the models on disk in it
  again unless you removed them first.

## What was tested

On 22 November 2026, on AWS in one region, with packages built from this
code and not signed:

- **Two Linux computers,** Ubuntu 22.04 on m7i.xlarge instances, each
  with the `.deb`. Kubo ran as `ai6529` under the service's systemd
  limits. The first fetched two models through Kubo with IPFS on, and
  shared them. Its AWS security group let nothing in, so Kubo took a
  relay reservation and announced the relay's address.
- The second had no gateway in its config, and its own firewall kept it
  from 6529's IPFS origin, so the first computer was its only source.
  It found the first in the DHT, and hole punching opened a direct
  connection through the first one's security group. `qwen3-0.6b`, 639
  MB, came through Kubo in 8 seconds. Its first try failed: right after
  Kubo started, reading the model's manifest through the DHT took over
  60 seconds, the most the service waits with no gateway. The next try
  read it at once.
- On the second computer the service refused a limit below what the pins
  took, and refused a 25 MB model when 10 MB was left. With room, the
  same model came from the first computer in 4 seconds. **Remove**
  unpinned its 4 files, and Kubo dropped 29 blocks.
- With IPFS off on the first computer, nothing listened on port 4001,
  no Kubo ran, and the second computer couldn't connect to it or fetch
  from it.
- A model fetched with IPFS off, 386 MB, went into Kubo within 5 seconds
  of IPFS turning on, by reference: Kubo's repository grew by 115 KB.
- Kubo had 412 connections 40 seconds after it started, and 21 to 31
  from two minutes on.
- **A fresh Windows Server 2025** computer, m7i.xlarge, installed the
  `.exe` silently as a local administrator. IPFS turned on, Kubo ran as
  that user, and a 25 MB model came through Kubo in 4 seconds. Another
  computer's TCP connection to port 4001 went through with the
  installer's firewall rule on, and timed out with it switched off.
  Uninstalling removed the rule. Windows Server shows no firewall
  question, so whether Windows 11 asks without the rule was not tested.

The release testing of `0.1.0-rc.4` turned IPFS on as the page does, on
the installed and signed packages. On an EC2 Mac with an M1 and macOS
15.8.3, Kubo ran as the person who opened the app, and `qwen3-0.6b`, 639
MB, went into Kubo by reference and was shared, with 100 peers
connected. On a fresh Windows Server 2025 and on Ubuntu 24.04 with the
amd64 `.deb` the same model went in and was shared too. Nobody has
tested IPFS behind a home router.
