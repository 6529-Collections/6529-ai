# Use models from the network

The 6529 AI network is the computers that run 6529 AI and serve models to
each other. With it on, the chat page and the API on this computer can
use a model that another provider serves, for free. You turn it on and
off on the Provider screen, which says what each choice sends where, and
you add and remove the providers this computer uses there. A config with
`show_in_page = false` under `[network]` leaves the network out of the
page.

## Before you start

- 6529 AI running and the page signed in, as
  [getting-started.md](getting-started.md) says.
- The contact address of a provider to use: its onion address, or the
  direct addresses it gives, such as `/ip4/203.0.113.7/tcp/4529`. With
  no provider listed, requests for models from others have nowhere to
  go. `providers` in `[network]` in the config can list providers too.
- The network's name comes from `name` in `[network]`; the page shows
  it, and can't change it.

## What goes where

**Connections go through Tor** unless you choose **Directly** or **Tor
and direct** under **This computer** in the **Network** section, or
`transport` in `[network]` says `direct` or `both`. Leaving Tor asks
first. On Tor the providers this computer uses see a Tor
relay's address, never this computer's; a first reply over Tor takes a
second or more. On `direct` or `both`, every computer this one connects
to sees its IP address, at home your home's address. The provider that serves a
model you pick reads every prompt, image and audio file you send it, and
can keep or pass them on. Nothing checks its reply: a provider can answer
from another model, or with anything. [privacy.md](privacy.md) lists
what each side learns.

**A connection with a computer on `0.1.0-rc.11` or earlier uses X25519
alone,** and so does any connection over QUIC. Between two computers on
later releases, which offer a hybrid handshake, the keys mix an
ML-KEM-768 secret in beside X25519, so reading traffic recorded now
takes breaking both. The Peers card says which each connection uses.
Tor's own circuits stay classical.

Using the network sends nothing about the models you serve here. Unless
`listen` in `[network]` names addresses, this computer listens for no
one: it only dials out. Each start of the network gives it a fresh peer
ID. If your 6529 account is linked, this
computer shows the account and one of its serving keys to each provider
that asks for them.

## Turn it on

1. Open **Provider**, then **Start**, or the **Network** section.
2. Under **The 6529 AI network**, choose **Use models from other
   providers**.
3. The page says, before anything goes on the network, on Tor:
   "Connections go through Tor: the providers you use see a Tor relay's
   address, never this computer's. The provider you use reads your
   prompts." On `direct` or `both` it says instead that every computer
   this one connects to sees its IP address.
4. Press **Join the network**, or **Keep it as it is** to stay off.

The service starts the network at once, with no restart, and keeps the
choice in `network.json` in the data folder, so it holds at the next
start. The row **Now** then says how it stands:

| Mark | Words | It means |
| --- | --- | --- |
| Starting | The service starts it at once; read again in a moment. | The network is starting |
| On | No provider is listed yet; add one under Network. | It runs, and no provider is on the list |
| On | No peer is connected yet. | It runs, and hasn't reached a listed provider yet |
| On | No listed provider has answered yet. | It has peers, and holds no listed provider's document yet |
| On | Other providers are in reach. | It reached a listed provider and holds its document |
| Failed | The reason | It didn't start; [troubleshooting.md](troubleshooting.md) has the common ones |

## Add and remove providers

1. Open **Provider**, then **Network**.
2. Under **Providers**, **Add a provider**, give its **Contact
   address**: its onion address, or up to 3 direct addresses separated
   by spaces, each of which can end in `/p2p/` and the provider's peer
   ID. Under **Account**, you can give the wallet address its documents
   must carry; a document for another account is then refused.
3. Press **Add the provider**. The page says first what the provider
   sees: on Tor, a Tor relay's address; directly, this computer's IP
   address. It also says that the provider reads every prompt you send
   it. Press **Use this provider**, or **Keep it as it is**.

The provider joins the list at once, with no restart. Its row says
**Reached** and its models once its document has come, then its round
trip, such as "Round trip 55 ms.", from libp2p's ping. A contact this
computer's transport can't dial is refused with the reason, such as an
address that isn't an onion address while it connects through Tor.

To stop using a provider, press **Remove** beside it. The page asks
first, says that no new request goes to it and that one under way
finishes, and puts **Keep it** first. A provider the page added goes from the list. A
provider from the config stays in the config, and this computer leaves
it out: it is listed under **Removed on this computer**, with **Use
again**.

The service keeps the providers the page added and removed in
`network.json` in the data folder, so they hold at the next start.

## Chat with a network model

Open **Chat** and pick a model whose name ends in **(on another
computer)**, such as `qwen3-4b (on another computer)`. The line under
the message box says that another computer serves it, that its
provider reads every prompt you send it, and that nothing checks its
reply. Where two models share a name, the list gives each one's whole
ID, such as `qwen3-4b-gguf@4ac8cc77`. The part after `@` names the
model's files, so two providers of the same name and files offer one
model. A reply that another provider finished, after the first one
stopped, says **Continued on another provider**.

A request for a model this computer serves itself stays here. Only a
model it doesn't serve goes to the network.

The **Network** section shows the models on the network, the providers
and each one's state, the peers, and counts of requests sent and
served.

## Turn it off

Choose **Only this computer**. The network stops at once and requests
under way end. To leave while serving, see
[serve-and-offer.md](serve-and-offer.md).

## What was tested

On 5 December 2026, on three AWS instances in two regions, a computer
that served nothing used two providers that its page added by their
contact addresses, one in each region. The page showed each one
reached, with round trips of 0 ms and 55 ms. Chats went to each, and
when one provider's service was killed mid-reply, the reply went on
from the other. Removing a provider and adding it back took effect with
no restart. Every setting went through the routes the page uses, with a
page session. Nobody has tried it over Tor between two computers, or
behind NAT. [deploy/aws/README.md](../../deploy/aws/README.md#the-network-set-up-from-the-page)
has the numbers.

On Windows Server 2025, two services ran on one computer, on a test
network over loopback. One served a model with a stand-in engine. The
other, from a fresh data folder, joined from the page with **Use models
from other providers**. Its chat listed the provider's model with
**(network)**, and the provider's engine answered a chat sent to it.
Nobody has tried this between two computers at home, or behind NAT.
