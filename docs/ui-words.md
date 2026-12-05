# Words on the page's screens

Each screen of the 6529 AI page tells the person two things: what is true
now, and what, if anything, they need to do. Everything else sits behind a
"How?" that opens two lines in place. The page looks and behaves as the
6529 validator's page does, and these rules are that page's rules, with
the validator's subject taken out.

The rules below hold for every screen. Wording 6529 gave is kept exactly
as given.

## The budgets

The validator counts the words on each of its renders with a tool of its
own, which drives its screens in a browser against a stand-in for its
node. That tool knows only the validator's screens, so this repository has
none: check the budgets by reading each screen. A word is a run of
characters with a letter or a digit, so "76.4%" and "01:16" count as one
word each.

| What | Budget |
| --- | --- |
| The answer: eyebrow, headline, lede and action slot | 40 words |
| The first screen at 1440 × 900 | 120 words |
| The first screen at 390 × 844 | 90 words |
| The whole page, every How? closed | 160 words. On Provider and Keys, each row's budget instead |
| Behind How? | 35 words for each How? |
| Headline | 8 words, ending with a period |
| Lede | 20 words, one or two sentences |
| A row's sentence | One sentence of 12 words at most |
| A button | 4 words, starting with a verb |

The top bar, the tab bar, the footer and the Provider page's list of
sections are navigation and aren't counted. Three things are counted
apart, the only ones:

- **Rows of data**, marked `data-words="data"`: a machine's facts, a
  key's dates and origins, a session's limits, and a session's egress
  records. They are read by looking down a column, not as sentences.
- **Words the API sends**: an offer's reason, an engine's detail, an
  error's message. The page shows them as the API gives them.
- **Chat**: the models' replies, and the chats' names.

## What stays on a screen

- **The headline states the state, by name.** "Inference and internet
  access are on.", "IPFS failed.", "2 keys can use this server." Name
  the things when there are five or fewer; a count such as "3 of 5" sends
  the reader down the page to find which. A page of controls names what
  it controls. The line under it gives the state.
- **The lede says what the headline leaves out, and what to do about
  it.** "VMs and hosting are off. To turn one on, use its switch below."
  A list of specifications with no verb is a table row, not a lede: the
  machine's facts go in its card.
- **The action slot says what to do.** When the person must act, one
  primary button and at most one sentence. `nothingToDo()` in `ui.js`
  says "Nothing to do." only when nothing is left undone that the screen
  is about: never under a lede that tells the reader how to change
  something. Other buttons on a calm screen are secondary (`btn-ghost`).
- **Say what to do, not how the program works.** "The service keeps the
  switches in offers.json and reads it at start." describes the program
  and leaves the reader to work out the step. "To turn one on, use its
  switch below." is the step.
- **Status rows are a title and a state.** A sentence only when the state
  needs one. "VMs · Off" needs none, since its switch is beside it;
  "IPFS · Failed" gets the API's reason. While a switch runs, its row
  says "Starting" or "Stopping".
- **Each thing is said once.** The top bar's pill shows whether the key
  works, so no screen says it again.

## What goes behind How?

- How something works: what the proxy does with a session's traffic,
  what a proof of holding shows.
- Where a figure comes from: the machine probe's suggestion for an offer,
  and its limits.
- The second sentence of a reassurance, when the first already reassures.

`howBox(text, summary)` in `ui.js` makes a How?. It keeps itself open when
the page redraws with the service's next answer, so it never closes under
the person's eyes on a section that updates every 10 seconds. A How? holds
35 words at most.

## When something needs the person

- The headline names the problem in the person's terms: "These screens
  need a sign-in link."
- One sentence says what fixes it, or that nothing is lost: "Run
  6529-ai-cli open on this computer. It opens this page signed in."
- One primary button does the fix ("Paste an app key"), where the
  person's act on the page is the fix.
- The cause goes behind a How?. A How?'s summary names what it holds,
  never as a question beyond "How?". Warnings appear where the person acts
  on them, never on calm screens.
- Every action that ends or removes something asks first, and says what
  it ends: "Apps that use it lose access at once."
- Turning off an offer that serves something asks first too, in place,
  as the validator does before Tor goes off. It says what ends, such as
  "Ends 2 sessions.", and its first button keeps the offer on.
- Serving a model that doesn't fit this computer's memory asks first, in
  place, since it can freeze the computer. It says what can happen, and
  its first button, Cancel, serves nothing.

## Patterns, by element

| Element | Pattern | Example |
| --- | --- | --- |
| Eyebrow | A label and at most one tag | "Provider" |
| Headline | The state, by name, 8 words | "Inference and internet access are on." |
| Lede | The concrete fact, 20 words | "An app key lets one app on this computer use the models it names, for up to 90 days." |
| Action slot | `nothingToDo()`, or one primary button | "Nothing to do." |
| Status row | Title, state, and a sentence only when needed; How? after the sentence | "Internet access · Running · The recording proxy listens on 127.0.0.1:3138." |
| Error | The API's status and its message, as it sent them | "HTTP 503: the hosting offer is off; turn it on in the page's Provider screen, or with POST /ai/v1/offers/hosting" |
| Something shown once | What it is, Copy beside it, and that the page won't show it again | "This is the only time the page shows it." |

## Checking a screen

1. Open it at 1440 × 900 and at 390 × 844, in the dark theme and the
   light one, with every How? closed and then open.
2. Count the words against the budgets above.
3. Read each new sentence against the code it describes. A shorter
   sentence must stay true.

## The account on Keys

The Keys screen's side column holds the holder's 6529 account, as the
validator's Keys page does. A change to the account takes the whole
screen while it is open. It is laid out as the validator's grant page:
the answer block, the flow in the main column, and the wallet's request
in the side column. The words below are the screens' own, in `account.js`
and `grant.js`.

| Place | Words |
| --- | --- |
| Account card, title | "Your 6529 account" |
| Account card, not linked | "Not linked yet", then "Your wallet links this computer's key with one signature." |
| Account card, signed for another network | "Not linked yet", then "Authorization #3 is for another network. Sign it again for 6529-ai-test-1.", or "names no network" for one signed before authorizations named a network |
| Account card, rows of data | "Authorization", "Network": this network's name, "Another network" or "None named", "Signed", "Keys authorized", "Published": "Yes" while this computer serves on the network, else "Not yet" |
| Account card, buttons | "Link this computer"; once linked "Add a computer", "Stop a lost computer's key", "Stop every key" |
| Account card, How? | "Where it goes": "The signed authorization stays in account/ in this computer's data folder. While this computer serves on the 6529 AI network, its provider document carries it there." |
| Join code fold | "Linked on another computer?", "Show this computer's join code", "Copy the join code" |
| This computer's key | The key code, the whole key with Copy, and "Made here, kept in keys/serving.key, and never sent anywhere." |
| Other keys | "The account's other keys", each by its key code |
| This browser | "Signed in", "App key", "Change the app key" |

The change's headlines, each with its lede of 20 words at most:

| Change | Headline | Lede |
| --- | --- | --- |
| Link | "Link this computer." | "Your wallet signs one message. It lets this computer's key serve for your account." |
| Add | "Add a computer." | "Paste the other computer's join code. Your wallet then signs once, here." |
| Stop one | "Stop a lost computer's key." | "Choose the lost computer's key. Your wallet then signs an authorization without it." |
| Stop all | "Stop every key." | "Your wallet signs a new authorization that lists no keys." |
| Signed | "This computer's key is linked.", "Both computers are linked.", "The lost key is left out." or "Every key is stopped." | "It cost no gas. When this computer serves on the network, its provider document carries it." |

The wallet's sentence is the authorization's `purpose`, word for word,
and never reworded: "These keys may serve 6529 AI offers for this account
and nothing else. They cannot move NFTs or funds." The page shows it in
the validator's promise box, with "What it means" behind a How?.

## The network on Provider

Provider's Network section shows the 6529 AI network as this computer
sees it, from `GET /ai/v1/network`. It changes the transport, the
models this computer offers, whom it serves, and the providers it uses.
Its words are in `provider-network.js`, and `servingText()`,
`transportText()`, `listedText()` and the functions after
`sourceWords()` in `format.js`. The section reads the network every 10
seconds, and not while a change is being made in it, so nothing typed is
lost.

| Place | Words |
| --- | --- |
| Network off | Start's network card, below. Where the page can't change the network: "The network is off on this computer.", then "To turn it on, add [network] with enabled = true to the config file, then start the service again." |
| Serving row | "Serving", with "On" and "Offers qwen3-4b and VMs for 0x2222222222...2222.", "Waiting" and the service's reason, or "Off" |
| Serving row, off | "To offer models to others, choose Use them, and serve to others above." Where the page can't change the network: "To offer a model, list it under offer in [network]. To offer VMs, hosting, IPFS storage or internet access, list them under offers." |
| Serving row, How? | "When it serves": "A model it offers is served once your account's authorization lists this computer's key, and while its engine is ready. VMs and the other offers are made while they run here." |
| Transport row | "Transport", with "Tor" and "Peers see Tor, never this computer's IP address.", or "Direct" and "Peers see this computer's IP address." While the network is off: "Set it now; it holds when the network starts." |
| Transport row, other states | "Tor and direct" and "Peers see its onion address and its IP address.", "Connecting" and "Tor is connecting: 40%.", or "Not connected" and Tor's reason |
| Transport row, How? | "What peers see", in words for each transport, from `transportText()` in `format.js` |
| Transport choice | "Through Tor" and "Peers see an onion address, never this computer's IP address.", "Directly" and "Peers see this computer's IP address. Replies start sooner.", "Tor and direct" and "Its document gives both, for a provider with a public address." |
| Leaving Tor, asked first | "Before you connect directly" or "Before you add direct addresses", then "Every computer this one connects to sees its IP address, at home your home's address.", with "Its document gives that address beside its onion address." for both, and "The network starts again, so requests under way end." while it runs; "Connect directly" or "Add direct addresses", then "Keep Tor" |
| Onion address | A row of data with Copy, while this computer runs an onion service |
| What it serves | A card while this computer serves: "Models" and "Who it serves" |
| Models row | "Every model served here: qwen3-4b and gemma.", "qwen3-4b.", or "No model, only the offers beside inference."; a check box "Every model served here" and one for each model served here; "Save the models" |
| Offering more models, asked first | "Offer more models?", "Others' prompts run on qwen3-8b here, and you read them. The network starts again, so requests under way end.", "Offer them", "Keep it as it is" |
| Who it serves row | "Anyone on the network, within the limits.", "Only requesters that prove their 6529 account.", or "Only 2 accounts: 0x1111111111...1111 and 0x2222222222...2222."; "Anyone", "Accounts that prove themselves", "Only these accounts" with "Wallet addresses" and "One a line. Each must prove it is that account."; "Save who it serves" |
| Serving more requesters, asked first | "Serve more requesters?", then "Any peer can send requests, within the limits. One that proves no account is known only by its peer ID, which costs nothing to change.", "Any 6529 account that proves itself can send requests, within the limits.", or "1 more account can send requests, within the limits.", and the restart's sentence; "Serve them", "Keep it as it is" |
| What it serves, How? | "Where the limits come from": "The limits on requests at once and a minute from each requester, and the deny lists, come from the config's [network]. A deny list always wins." |
| Peers card | Each peer's address, or "through Tor, with no address" for one that reached this computer's onion service, and ", round trip 1210 ms" once libp2p's ping has measured one |
| Providers card | One row for each provider on the list, from every source, from `listedText()`: "Reached" and its models, "Connected" or "Not reached" and the service's reason, or "Here" for this computer, then "Round trip 118 ms." once libp2p's ping has measured one. While the network is off: "Off" and "Dialed once the network is on." Its title is the account once known, else the first contact address. Each row has "Remove" |
| A provider's How? | "Details": "Added on this page.", "From providers in the config's [network]." or "From the 6529 chain's provider records.", then its contact, peer, account, and when its document came |
| Removing a provider, asked first | "Stop using 0x1111111111...1111?", then "No new request goes to it; one under way finishes." and "It goes from this computer's list." for one the page added, "The config keeps it; this computer leaves it out.", or "The 6529 chain keeps it; this computer leaves it out."; "Keep it" first, then "Remove" |
| Add a provider | "Add a provider", "Contact address" with "Its onion address, or up to 3 direct addresses. Each can end in /p2p/ and its peer ID.", "Account" with "Optional: the wallet address its documents must carry.", "Add the provider" |
| Adding a provider, asked first | "Before you use it", then on Tor "Requests to it go through Tor, so it sees a Tor relay's address, never this computer's.", on direct and both "It sees this computer's IP address, at home your home's address.", then "It reads every prompt you send it, and can keep them."; "Use this provider", "Keep it as it is" |
| Removed providers | "Removed on this computer: 1", a fold with each one, where it came from, and "Use again", which asks as adding one does |
| A source that can't be read | Its source's words, as in Details, then the service's reason |
| Providers card, How? | "Where they come from": "Each comes from the config's [network], from this page, or later from the 6529 chain. Requests go to these providers only. Removing one here leaves the config as it is." |
| Cards | "This computer", "What it serves" while it serves, "Models on the network", "Requests since the service started", "Receipts", "Served for others beside inference" while it makes one of those offers, "Providers", "Peers" |
| Receipts card, counts | Rows of data from `receiptRows()`: "Kept here", then each count above 0, such as "Under their provider's leaf", "Served with no signed receipt" or "Vouchers taken" ("4, each for 0"), then "Pay key" |
| Receipts card, newest | Under "Newest", the 10 newest receipts, each "qwen3-4b from 12D3KooWPRHL...hefJ: 21 in, 26 out, under its provider's leaf"; with none, "No receipt yet."; when they don't load, "The newest receipts didn't load." and the API's reason |
| Receipts card, vouchers | Always "Vouchers are signed for 0: no money moves." |
| Receipts card, How? | "What a receipt shows": "Each provider signs a receipt for each request: the model it names, tokens in and out, and times. It doesn't prove the reply came from that model. Nothing is redeemed." |
| Served card, How? | "Where to look": "The Sessions section shows each session started over the network with the account or peer it runs for, and the Internet access section reads a tunnel's records by its client ID." |
| Empty cards | "No other provider offers a model yet.", "No provider is listed yet.", "No peer is connected."; where the page can't change the network, "The config lists no provider to use." |
| Chat's model list | A model another computer serves ends in "(on another computer)", and Models on the network says "Chat lists them with (on another computer) after the name." |
| Chat, under the message box | While such a model is picked: "Another computer on the 6529 AI network serves this model. Its provider reads every prompt you send it, and nothing checks its reply." |
| Chat, a reply | A reply another provider finished says "Continued on another provider" |
| Chat, a reply's receipt | "Signed receipt kept", with its digest and "It doesn't prove the reply came from the model it names." on hover; "No signed receipt", with the reason, such as a provider on 0.1.0-rc.9.1; or "Receipt doesn't check", with why |

A change that shows this computer to more of the network asks first, in
place: leaving Tor, offering more models, serving more requesters,
adding a provider and putting one back. A change that ends something
asks first too, with keeping it as the first button: removing a
provider, and stopping serving on Start.

## Start on Provider

Provider's first section, Start, holds a first run: what this computer
can run, the models that fit, the network, and the account. Its words
are in `provider-start.js` and `first-run.js`, and Start has its own
answer block in place of the offers' one.

| Place | Words |
| --- | --- |
| Answer, nothing yet | "Choose how this computer gets models.", then "Run one here, or use the ones other providers serve. Nothing goes on the network until you choose." |
| Answer, a model under way | "qwen3-4b-gguf is getting ready.", then "Downloading: 1.2 GB of 2.5 GB. Chat can use it once it starts." |
| Answer, a model ready | "qwen3-4b-gguf is ready.", then "Chat with it now." and the next step, with Open chat |
| Answer, a model failed | "qwen3.5-4b didn't start.", then "Its files didn't download. Its row below says why. Try again, or choose another model." |
| Answer, a model not started | "qwen3.5-9b isn't started.", then "It needs more memory than this computer gives models. Its row below says what to do." |
| Answer, a processor the engines can't run on | "This processor can't run models.", then "Use models from other providers below, or a company's models with your own key." and Use a company's API, which opens Settings |
| Fit | "No GPU: models up to about 5.5 GB run on the CPU, slowly.", or the GPU and "models up to about 20.4 GB.", from the service's `modelBudget` |
| Model row | Its name, a mark, and "Chat, 2.5 GB, Apache-2.0, permissive license."; Fetch and serve, Open chat, or Try again and Stop serving |
| Model row, not started | "Not started", the service's reason and the next step, below; Start anyway and Stop serving. Models shows the same |
| Serving a model that doesn't fit | A question in place of the row's words, below, with Cancel and Serve anyway |
| Empty | "This install can't run models: its config names no engine program.", "No chat model in the list fits this computer." |
| Processor, in place of Fit and the list, on ARM | "This processor can't run models: 6529 AI's engines need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5. A Raspberry Pi 4 is ARMv8.0." |
| Processor, on x86-64 | "This processor can't run models: 6529 AI's engines need an x86-64 processor with AVX2 instructions, such as an Intel Core from 2013 on or an AMD Ryzen." |
| Processor, How? | "What it lacks": "This processor lacks asimddp, fphp and asimdhp. Models from other companies and IPFS need no engine, and work here." |
| Network ways | "Only this computer", "Use models from other providers", "Use them, and serve to others", each with one sentence |
| Before joining | "Before you join", the warning, which starts "Connections go through Tor" on `tor` and "Connections are direct" on `direct` and `both`, then Join the network or Serve to others, and Keep it as it is |
| Stopping serving | "Stop serving?", "Others' requests and sessions on this computer end.", Keep serving first |
| Network row | Off, Starting, Waiting, On, Serving or Failed, with one sentence, such as "No provider is listed yet; add one under Network." |
| Account card, not linked | "Serving to others needs it.", three steps, the wallet's sentence in the promise box, and Link this computer. Above them, for an authorization signed for another network, the Keys screen's sentence that says to sign it again |

The warning before joining is what the person needs before they act, so
it shows where they act, never behind a How?.

The service doesn't start a served model that doesn't fit this
computer's memory. Its row shows the service's reason as a sentence,
such as "It needs about 6.6 GB, and this Mac gives models about
2.7 GB.", from `notStartedWords()` in `first-run.js`. Then comes "Choose a smaller
model, or start it anyway.", or "Stop another model, or start it
anyway." for one that fits alone. Fetch and serve, Serve here and Start
anyway ask first for a model that doesn't fit, from `SERVE_ANYWAY`:
"Serve qwen3.5-9b anyway?", then 6529's words, "This model needs more
memory than this computer gives models. It may slow the computer down
or freeze it."

The processor's sentence comes from `cantRunWords()` in `first-run.js`,
from the instructions the machine probe found missing. It shows whenever
the probe finds one missing, since no engine starts then. Two answers
come before its own: a model already ready, and models from other
providers while the person uses them. That one says "Chat uses models
from other providers.", then "Pick one in Chat: its name ends in
(on another computer)."

## The page without the network

A config with `show_in_page = false` in `[network]` makes
`GET /ai/v1/session` answer `"network": false`. The page leaves
out the network's choice and row on Start, the Network and Other
providers sections, and the account cards on Start and Keys. The words
that remain speak of this computer alone:

| Place | Words |
| --- | --- |
| Start's answer, nothing yet | "Choose a model to run here.", then "Its files download once, then it runs on this computer." |
| Start's answer, a model ready | "qwen3-4b-gguf is ready.", then "Chat with it now." with Open chat |
| Start's answer, a processor the engines can't run on | "This processor can't run models.", then "Models from other companies still work here, with your own key." with Use a company's API |
| Start, nothing fits | "No chat model in the list fits this computer.", then "Pick one anyway under Models." |
| Chat, no model yet | "No model to chat with yet.", then "Run one on this computer." with Get started |

## Other providers on Provider

Provider's Other providers section lists the offers beside inference
that other providers make, this computer's sessions on them, and a form
that checks a provider's pin. Its words are in `provider-remote.js`, and
`holdText()` and `networkOffers()` in `format.js`. It doesn't poll, so
the form keeps what is typed.

| Place | Words |
| --- | --- |
| Network off | "The network is off on this computer, so it reaches no other provider." |
| Cards | "Offers beside inference", "Your sessions on other providers", "Check a provider's pin" |
| Empty cards | "No provider document that has reached this computer names VMs, hosting, IPFS storage or internet access.", "This computer holds no session on another provider." |
| A provider's sandbox, from its document's `isolation` (`isolationLine()`) | "Its sessions run in Linux VMs on Apple's Virtualization framework.", or "VM sessions run in gVisor; hosting sessions in microVMs." when the two differ, after "Offers VMs and hosting." |
| Sessions card, How? | "How to start one": "Start one through the API: POST /ai/v1/network/sessions, with the body of POST /ai/v1/vm/sessions and "provider". Each session's secret stays in keys/sessions.json in this computer's data folder, and whoever has that file reaches the session." |
| Pin check result | "Held" and "It sent the 8 blocks the seed chose, each matching its CID, in 40 ms, of 30000 ms allowed.", "Failed" and the fault, or "Not checked" and why |
| Pin check, How? | "What it proves": "A seed drawn here picks the blocks. Each must be the one chosen and match its CID, in time. A pass shows the provider produced them then. It doesn't show it keeps a copy." |

## Tools in Chat

Settings has a card for the tools models in Chat can use, and Chat shows
each call a model makes. The words are in `tools-settings.js`, `tools.js`
and `chat.js`.

| Place | Words |
| --- | --- |
| Settings card | "Tools in Chat", then "Let models in Chat use these tools. Chat shows every call they make." |
| Read web pages row | "Read web pages", "Models can read a page's text, through a proxy that records each request.", and a switch |
| Read web pages, How? | "What it reaches": "Public addresses only: the tools' proxy refuses this computer's and your network's. It records each request's host, path and status in tools/egress in the data folder." |
| A folder row | "A folder", "Models list and read files in a folder you pick for a chat.", and a switch |
| A folder, How? | "What it reaches": "Only the chat's folder: a path that leads out of it, or into 6529 AI's data folder, is refused. Every write and delete asks you first, and shows the change." |
| Search row | "Search the web", "Models search the web with your own search API key.", and a switch |
| Search, How? | "Where searches go": "To Brave Search or Tavily, from this computer through the tools' proxy, with your key in a header. The key is kept in keys/search-<provider>.key in the data folder." |
| Search, no key | "Search provider", "Brave Search" or "Tavily", "API key", "Made in your account at the provider. Each search counts against it.", "Save the key"; the row adds "It can't run: no search API key is kept yet; add one below." |
| Search, a key kept | "A key for Brave Search is kept. The page never shows it again.", "Remove the key" |
| Run code row | "Run code", "Models run code in a session here, once you allow each run.", and a switch |
| Run code, How? | "What it reaches": "Each chat gets a session of its own, a VM or gVisor sandbox, stopped after 15 minutes without a run. It reaches only the hosts listed here, through the internet access proxy." |
| Run code, hosts | "Hosts code can reach", "None when empty. Internet access must be on under Provider for any to work.", "Save the hosts" |
| A tool that can't run | Its sentence, then "It can't run:" and the service's reason, such as "the VM offer is off; turn on VMs in the page's Provider screen" |
| Records fold | "Requests the tools made", then rows of data: the time, and the method, host, path and status, or "refused:" and the proxy's reason; "No request yet." when empty |
| Card, How? | "What a page can do": "A page can hold words written to steer a model, such as a request to read another address with your words in it. Chat shows each call, and Stop ends them." |
| Chat bar | "Tools", lit while this chat gives its model tools; its title says "Tools are on in this chat." or "Tools are off in this chat." |
| Under the message box | "Tools on: reading web pages, working in a folder. Chat shows each call." The folder counts only in a chat that has one |
| Under it, for a small model | "This model is small for tools: it can call them wrongly, or not at all. A larger model does better." |
| The model list | "uses tools" beside a model known to call tools well, as "reads images" is |
| Chat bar, Folder | "Folder", lit while the chat has one, opening "Folder for this chat" |
| Folder box | "This chat's models work in /home/you/project. Each write and delete asks you first.", or "No folder yet. Give a folder's full path. Models list and read its files, and ask before changing one."; "Use this folder", "Stop using it" |
| A call that asks first | "Waiting for you", what it would do, then a button that names the step, "Read the page", "Search", "Write the file", "Delete the file" or "Run the code", and "Refuse" |
| Folder box, the place | "6529 AI can write only in /var/lib/6529-ai-folders here. Make a folder there, or give another folder's path. A folder under /home needs the unit's change in docs/install/tools.md.", and "Make a folder there" |
| A reply cut at its cap | "This reply stopped at 4096 tokens, the most one step can write. Go on lets the model carry on.", and "Go on" |
| What a write would do | "Makes notes.txt:" or "Changes notes.txt:", then every changed line in a box that scrolls, `- ` for one that goes, `+ ` for one that comes, two lines of context |
| What a write over a file of more than 1 MiB would do | "Replaces notes.txt, 2097152 bytes, too long to compare, with this text:", then every new line |
| What a delete would do | "Deletes notes.txt, 1204 bytes. It doesn't go to the recycle bin or trash." |
| What a run would do | "Runs this Python code in this chat's session on this computer. It can reach no host on the internet.", or "It can reach pypi.org, through the internet access proxy.", then the code |
| A run's result | "Exit code 0.", then "Output:" and "Errors:" with what each held |
| What a search would send | "Sends this search to the search provider, with your key:" and the search |
| A search's result | Each result's number and title, its address and its text |
| What a page read would send | "Sends this address to its site, from this computer:" and the address |
| A call's card | Its title, such as "Read a page", what it acts on, and its state |
| Card titles | "Read a page", "Search the web", "List files", "Read a file", "Write a file", "Delete a file", "Run code" |
| Card states | "Writing the call", "Waiting for you", "Running", "Done", "Failed", "Refused", "Stopped" |
| A call's result | "What it got", or "Why it failed", opening the text |
| The step limit | "The model called tools 10 times for this message, the most the page allows. To let it go on, say so." |
| A call written into the text | "The model tried to search the web, but wrote the call into its reply, where the page can't run it. Try again, or pick another model." |
| The same, without tools | "The model tried to search the web. This chat gave the model no tools, so nothing ran. Tools in Chat are in Settings." |

The tools' words to the model are in `TOOLS_PROMPT` in `tools.js`, and
each result's quoting in `crates/ai-api/src/tools/quote.rs`.

## Read aloud

While this computer serves a text-to-speech model, each finished reply
in Chat has a button beside Copy that reads its answer aloud. The words
are in `chat.js`, and the reading in `read-aloud.js`. A reply's code
blocks and link addresses aren't read.

| Place | Words |
| --- | --- |
| A reply's button | "Read aloud", with the speaker icon |
| The same, while that reply is read | "Stop reading" |
| Models on this server, in the key dialog | "Text to speech", then the model's name |
| An error | The API's message in the strip, as it sent it, such as "the speech engine refused: failed to process TTS prompt" |

## LoRAs on Image

Signed in, the Image screen has a LoRA picker and a strength slider in
its form, and the card Your LoRAs under it. The words are in
`lora-words.js`, and `loras.js` places them.

| Place | Words |
| --- | --- |
| Picker | "LoRA", with "None" first, then each LoRA as "Watercolor, SDXL", or "My LoRA, family unknown" |
| Under the picker, model of unknown family | "This model's family is unknown, so every LoRA is listed. One made for another family can spoil the image." |
| Under the picker, none for the family | "No LoRA for SDXL yet. Add one under Your LoRAs.", or "No LoRA yet. Add one under Your LoRAs." |
| Under the picker, a model from elsewhere | "LoRAs apply to the image models this computer serves." The picker is off |
| Under the picker, a LoRA of unknown family | "This LoRA's family is unknown. Made for another family, it can spoil the image. Change sets it." |
| Slider | "Strength" and its value, such as "0.80", from 0 to 2 in steps of 0.05; shown while a LoRA is picked |
| An image's caption | "a lighthouse (1024 x 1024, sdxl-base-1.0, Watercolor at 0.80, 9 s)" |
| Card | "Your LoRAs", then "A LoRA changes an image model's style or subject. Add a .safetensors file made for the model's family." |
| Card, How? | "What a LoRA can do": "A LoRA is data: the engine reads its numbers and runs nothing in it, so only .safetensors files are taken. They stay in loras/ in the data folder, and the network never gets them." |
| A LoRA's row | Its name, "SDXL, 11.9 MB" or "Family unknown, 11.9 MB", "Change" and "Delete"; "No LoRA yet." when none |
| Change | "Name", "Family" with "The base model it was trained on. The picker lists it for that family's models.", "Save" and "Cancel"; the families, then "Not sure" |
| Delete, asked first | "Delete Watercolor? Its file goes from this computer. Images made with it stay.", "Keep it" first, then "Delete"; after it, "Watercolor is deleted." |
| Add form | "Add a LoRA"; "File" with "A .safetensors file of at most 1.1 GB."; "Name" with "How the picker names it." |
| Add form, family | "Family", with "Read it from the file" first and "Most files say which base model they were made for."; then "Add the LoRA" |
| While it sends | "Sending the file and checking it..." |
| Once added | "Watercolor is added, for SDXL, as its file says.", "Watercolor is added, for SDXL.", or "My LoRA is added. Its file doesn't say which family it is for; set it with Change." |
| A file refused before it is sent | "Pick a .safetensors file. Other formats, such as .ckpt and .pt, can run code as they load, so 6529 AI refuses them.", "That file is empty.", or "That file has 1.2 GB. A LoRA can have at most 1.1 GB." |
| A file the service refused | The API's message, such as "the file was refused: it holds no LoRA tensors, such as lora_down, lora_A, LoKr or LoHa weights: it may be a whole model, a VAE or an upscaler" |

## The menu bar and tray icons

The menu bar icon on a Mac and the tray icon on Windows have one menu,
from `crates/ai-tray/src/menu.rs`. The service's state and the lines
under it come from `6529-ai-cli service --json`, in
`crates/ai-cli/src/service.rs`.

| Place | Words |
| --- | --- |
| The state | "6529 AI is running", "6529 AI is starting", "6529 AI is stopped", "6529 AI isn't set up for you on this Mac" (or "on this computer") or "6529 AI's state couldn't be read" |
| Before the first answer | "Reading 6529 AI's state" |
| Under a running state | "Serving qwen3-4b" for the models ready, "Starting gemma-3-12b" for the models starting, or "Serving no model on this computer" |
| Many names | Three, then the rest counted: "a, b, c and 2 more" |
| Under an unread state | What the system's tool said, such as "schtasks /Query /TN "\6529 AI\Service": ERROR: Access is denied." |
| Update news | "Update: " and the Update screen's headline, for any state but "Up to date" |
| Items | "Open page", "Stop 6529 AI", "Start 6529 AI" |
| While Stop or Start runs | "Stopping 6529 AI", "Starting 6529 AI" |
| Quit | "Quit menu (6529 AI keeps running)" while the service runs or starts, "Quit menu" otherwise |
| A failure | "Couldn't stop 6529 AI: " or "Couldn't start 6529 AI: " or "Couldn't open the page: ", and what 6529-ai-cli said, cut at 120 characters |
| The icon's tooltip | The state |

Settings, About, has a row **Stop 6529 AI**, from `stopWordsOf()` in
`update-view.js`, by the install's kind:

| Install | Words |
| --- | --- |
| The Mac app | "Choose Stop 6529 AI in its icon in the menu bar, and Start 6529 AI there to start it again. It also starts when you open 6529 AI or log in." |
| The Windows installer | "Choose Stop 6529 AI in its icon in the taskbar's notification area, and Start 6529 AI there to start it again. It also starts when the computer starts." |
| The `.deb`, and a browser on Linux | "In a terminal, sudo systemctl stop 6529-ai stops it, and sudo systemctl start 6529-ai starts it again. It also starts when the computer starts, unless you run sudo systemctl disable 6529-ai." |
| Any other | "Stop the 6529-ai program the way you started it." |

## Sessions on Windows

Provider's Sessions and Internet access sections work on Windows as on
Linux. The words that differ are the offer's state, from
`crates/ai-service/src/offers.rs`, the sandbox a session runs in, from
`isolationText()` in `format.js`, and the installer's task.

| Place | Words |
| --- | --- |
| VMs or hosting, running | "up to 4 sessions in Linux VMs through OpenVMM on Windows Hypervisor Platform, with no network device; their traffic goes over each VM's vsock to the proxy, as 10.65.255.254:3128" |
| VMs or hosting, failed while the feature is off | "Sessions need Windows Hypervisor Platform, which is off. Run the 6529 AI installer again and choose Turn on Windows Hypervisor Platform, or turn it on in Windows Features; Windows restarts to finish." |
| VMs or hosting, failed with a file missing | "OpenVMM, openvmm.exe, is not at" or "the guest kernel is not at", and the path |
| A session's sandbox | "a Linux VM through OpenVMM", and in its facts "A Linux VM with its own kernel, through OpenVMM on Windows Hypervisor Platform, with no network device: its only way out is the proxy, over the VM's vsock" |
| Internet access, running | "the recording proxy listens on 127.0.0.1:3128, and takes sessions' traffic for 10.65.255.254:3128 over each VM's vsock" |
| Installer, Select Additional Tasks | "Turn on Windows Hypervisor Platform, so 6529 AI can run sessions, each in a Linux VM of its own. Windows restarts to finish." |
| Installer, when the feature can't be turned on | "Windows Hypervisor Platform couldn't be turned on, so sessions can't run on this computer. It needs a processor with hardware virtualization, turned on in the firmware settings. Everything else in 6529 AI works." |
| Sessions section, on a system with no backend | "Sandboxes run on Linux, macOS and Windows; this system runs none." |

## Sleeping sessions on Provider

Provider's Sessions section shows a sleeping session in the list of
sessions, with an `asleep` tag in place of the running one's state, and
the form that makes a session takes its sleep policy. The words come from
`provider-sessions.js` and from `asleepRows()`, `sleptText()` and
`wokeText()` in `format.js`. A session's facts are rows of data.

| Place | Words |
| --- | --- |
| A running session's button, where its sandbox sleeps | "Put to sleep", then "Saving its memory and workspace to this computer's disk..." while it works |
| After a sleep | "Session s-1 sleeps, in 900 MB of this computer's disk. Wake it to go on where it stopped." |
| A sleeping session's buttons | "Wake", then "Loading its memory and starting its VM again..." while it works; "Stop" |
| After a wake | "Session s-1 woke in 1 second, and its processes go on where they stopped." |
| Stopping a sleeping session | "Stop s-1?", "The service ends it and deletes its memory and workspace. Its checkpoints stay on this computer.", Keep it asleep first; then "Session s-1 ended while asleep." |
| A sleeping session's facts | "Asleep since", "Why", "On disk", "Memory kept", "Sleep" ("Generation 2, which wakes once"), "Running time", "Image", "Limits", "Address" ("kept for its wake"), "Checkpoints" |
| A sleeping session, How? | "What a wake does": "A wake loads its memory and runs it on from where it stopped. Its open connections are gone, and programs see the clock jump forward." |
| Time limit fact, with a sleep policy | "60 minutes; the service puts it to sleep at 2026-11-22 12:00 UTC" |
| Make a session | "Put it to sleep at the limit instead", a check box; "Sleep when idle for, in minutes", "With no command, no connection out and next to no CPU for this long. Empty for never." |
| Make a session, How? | "What sleep keeps": "A sleeping session keeps its memory and workspace on this computer's disk, and uses no CPU or memory. A call or Wake runs it on. Sessions in Firecracker and gVisor sleep; others are suspended." |
