# Use models from the network

The 6529 AI network is the computers that run 6529 AI and serve models to
each other. With it on, the chat page and the API on this computer can
use a model that another provider serves, for free. You turn it on and
off on the Provider screen, which says what each choice sends where.

In `0.1.0-rc.9.1`, a fix of the ninth release candidate, the page leaves the
network out: its configs set `show_in_page = false` under `[network]`,
and everything runs on your own computer. These steps need a config
that sets it to `true`.

## Before you start

- 6529 AI running and the page signed in, as
  [getting-started.md](getting-started.md) says.
- The network's name and the providers to use. Both come from
  `[network]` in the config, as `name` and `providers`; the page shows
  them, and can't change either. With no provider listed, requests for
  models from others have nowhere to go.

## What goes where

**Connections go through Tor** unless `transport` in `[network]` says
`direct` or `both`. On Tor the providers this computer uses see a Tor
relay's address, never this computer's; a first reply over Tor takes a
second or more. On `direct` or `both`, every computer this one connects
to sees its IP address, at home your home's address. The provider that serves a
model you pick reads every prompt, image and audio file you send it, and
can keep or pass them on. Nothing checks its reply: a provider can answer
from another model, or with anything. [privacy.md](privacy.md) lists
what each side learns.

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
| On | No peer is connected yet. | It runs, and hasn't reached a listed provider yet |
| On | No listed provider has answered yet. | It has peers, and holds no listed provider's document yet |
| On | Other providers are in reach. | It reached a listed provider and holds its document |
| Failed | The reason | It didn't start; [troubleshooting.md](troubleshooting.md) has the common ones |

## Chat with a network model

Open **Chat** and pick a model whose name ends in **(network)**, such as
`qwen3-4b-gguf@4ac8cc77 (network)`. The part after `@` names the model's
files, so two providers of the same name and files offer one model. A
reply that another provider finished, after the first one stopped, says
**Continued on another provider**.

A request for a model this computer serves itself stays here. Only a
model it doesn't serve goes to the network.

The **Network** section shows the models on the network, the providers
whose documents reached this computer, the peers, and counts of requests
sent and served.

## Turn it off

Choose **Only this computer**. The network stops at once and requests
under way end. To leave while serving, see
[serve-and-offer.md](serve-and-offer.md).

## What was tested

On Windows Server 2025, two services ran on one computer, on a test
network over loopback. One served a model with a stand-in engine. The
other, from a fresh data folder, joined from the page with **Use models
from other providers**. Its chat listed the provider's model with
**(network)**, and the provider's engine answered a chat sent to it.
Nobody has tried this between two computers at home, or behind NAT.
