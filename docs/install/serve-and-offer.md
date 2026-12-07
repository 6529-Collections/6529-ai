# Serve models and offer compute

A provider of 6529 AI lets others on the 6529 AI network use the models
it serves, and can offer more: VMs and hosting for agents, IPFS storage
and internet access. Each offer uses your computer in its own way, and
you limit each one. Requests are free: payment for an offer is not
built.

A config with `show_in_page = false` under `[network]` leaves the
network out of the page.

## Before you start

- A model served on this computer, as
  [getting-started.md](getting-started.md) says.
- The network's name in `[network]` in the config, as
  [use-the-network.md](use-the-network.md) says. A computer that only
  serves needs no providers list: others list it.
- Your 6529 account's wallet in a browser on this computer, to link it.
  [link-account.md](link-account.md) has the details.
- For others to reach you: TCP and UDP port 4529 open in your firewall.
  Behind a home router, forward both ports to this computer, and name
  the address others reach in `announce` in `[network]`. A computer that
  offers the hybrid handshake dials TCP when your contact gives a TCP
  address, and never falls back to QUIC, so TCP must be open.

## What serving means

**Others' prompts run on your computer, and they see its address.** Any
peer that asks reads this computer's provider document, which lists the
addresses it listens on, at home your home's address. This computer reads every
request it serves. Anyone on the network can send requests: up to 8 at
once in all, and 2 at once and 30 a minute from each requester. Under **What it serves**, on
the page, you can serve only accounts that prove themselves, or a list
of accounts; the config's `[network]` sets the limits and the deny
lists. A requester that proves no account is named only by its peer ID,
which costs nothing to change. [privacy.md](privacy.md) has every limit.

## Serve on the network

1. Open **Provider**, then **Start**.
2. Under **The 6529 AI network**, choose **Use them, and serve to
   others**.
3. The page says, before anything changes, on Tor: "Connections go
   through Tor. Serving gives every peer this computer's onion address,
   never its IP address, and lets them connect to it through Tor. You
   read the prompts you serve." On `direct` or `both` it says that every
   computer this one connects to sees its IP address, and that serving
   lists that address for every peer.
4. Press **Serve to others**.

The network starts again as a provider. On Tor it publishes an onion
service and listens on no port; the first time, the onion address can
take several minutes to reach Tor's directory. On `direct` or `both`,
unless `listen` in `[network]` names addresses, it listens on TCP and
UDP port 4529 on every IPv4 address.
It offers every model served here, unless you pick some under **What it
serves**, or `offer` in `[network]` names some. It makes each offer
beside inference while that offer runs here, unless `offers` names
some.

Until your account is linked, the row **Now** says **Waiting**, and
that this computer serves nobody. Link it with
**Link this computer** in the **Your 6529 account** card;
[link-account.md](link-account.md) walks through it. Within 15 seconds of
the signature, the row says **Serving**, and the **Network** section's
**Serving** row names the models offered and the account.

To stop, choose **Use models from other providers** or **Only this
computer**. The page asks first, "Others' requests and sessions on this
computer end.", and **Keep serving** comes first.

## What each offer does for others

Each offer has a switch under **Provider**, **Machine**, **Offers**. A
switch starts or stops its offer at once. While this computer serves on
the network, each row says what the offer does for others:

| Offer | Its row says | What it takes from this computer |
| --- | --- | --- |
| Inference | Others' requests run on the models you serve. | GPU or CPU time, whenever a request comes |
| VMs | Others' agents run work sessions on this computer. | CPU, memory and disk within each session's limits. Linux and macOS |
| Hosting | Others' agents host their apps on this computer. | The same, around the clock. Linux and macOS |
| IPFS | Kubo keeps files here, and others check that it does. | Disk up to the offer's storage limit, and upload |
| Internet access | Others' sessions reach the internet from your address. | Your connection; sites see your address |

Each row's **Suggestion** opens what the service read about this
machine for that offer, and the limits it found. For internet access at
home it says: "others' traffic leaves from this machine's address, at
home your home's address: sites they visit see it, and complaints and
blocks come back to it".
VMs and hosting run on Linux, and from `0.1.0-rc.5` on also on macOS
and Windows. On Linux they need the sandbox helper, which
[linux.md](linux.md#run-sessions) turns on. On a Mac they need nothing
beyond the app, as [macos.md](macos.md#sessions) says. On Windows they
need Windows Hypervisor Platform, which
[windows.md](windows.md#sessions) turns on. IPFS needs
Kubo, the IPFS program, on this computer.

Turning off an offer that serves something asks first, and says what
ends, such as "Ends 2 sessions."

## The guard

The **Guard** row says whether 6529 AI backs off for a 6529 validator on
the same computer. While the validator reports pressure, the guard
pauses model downloads and halves the threads of engines on the CPU.
`[guard]` in the config turns it on; without it, the row says "Nothing
watches for a validator on this computer."

## Where this computer runs

Some models' licenses exclude countries, from serving, from keeping
copies, or both. **Where this computer runs**, under **Offers**, takes
the countries this computer runs in as two-letter codes, such as `DE` or
`US`. Press **Save**. Where a model's license excludes one of them, the
service keeps the model's files out of IPFS and doesn't offer the model
on the network. It takes your word for where you are, and keeps the
countries in `territory.json` in the data folder, over `territory` in the
config.

With no country stated, the row says "None stated, so licenses that
exclude countries only warn." Such a model is then pinned and offered,
with a warning on its row under **Models**. The check covers IPFS and the
network only: this computer's own chat still uses the model.

## What was tested

On 5 December 2026, on AWS instances in two regions, two providers set
up through the routes the page uses served `qwen3-4b`. Serving only
accounts that prove themselves refused a requester with no account and
served one that proved its test account. Offering no model, then every
model, reached the requester's model list within 16 seconds of each
change. [deploy/aws/README.md](../../deploy/aws/README.md#the-network-set-up-from-the-page)
has the numbers.

On Windows Server 2025, on a test network over loopback, a fresh
service chose **Use them, and serve to others** on Start and showed
**Waiting**. A stand-in browser wallet then linked its key, with a
signature from EIP-712's public example key. Within 15 seconds its log
said it offered the model for that test account. The offers' rows, the guard row
and the territory row were read on the page. The territory route was
checked by tests against a stand-in gateway. Nobody has served from a
home connection, or with port 4529 forwarded through a router.
