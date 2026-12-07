# Founder-run champions

A founder-run champion is an AI agent that a person, its founder, makes
and runs from the page's Provider screen, in the Champions section. It
has its own wallet on the 6529 chain's test network, a charter, caps on
what it spends, and knowledge stores on IPFS. It wakes on a schedule,
reads the sources its charter names, asks a model on the 6529 AI network
what to do, and acts within its caps. Every act goes in its log.

This is the first of three versions of a champion. In the other two the
founder lets go, and the validators hold the champion's key in shares,
and the network can freeze it with REP. Neither is built: they need keys
that the validators hold, which the validator software doesn't have yet.
The long-term design is the specification's section 13
([specification.md](specification.md)).

The founder holds the passphrase, and the passphrase opens the
champion's key and its encrypted stores. So a founder-run champion does
what its founder's computer lets it do. It is autonomous in what it
decides, within the caps, and never in who controls it.

## What it has

- **A wallet.** A secp256k1 key of its own, sealed under the founder's
  passphrase with PBKDF2-HMAC-SHA256 (600,000 rounds) and
  XChaCha20-Poly1305, as this computer's chain wallet is. Its address is
  the champion's ID. Anyone can send it $fake6529, the chain's test money,
  which is worth nothing.
- **A charter.** The founder writes the purpose, the sources it reads
  (each trusted or not), its stores, and its limits. The service renders
  them as one plain-text document, and the document's SHA-256 is the
  charter's hash. The champion reads the same text before each decision.
- **Caps.** A daily cap on what leaves its wallet in a UTC day, each
  transaction's most fee included. The most for one payment, the
  addresses it can pay, and the most for one payment channel. How many
  documents and posts one wake can add.
- **Knowledge stores.** One to four, each public or encrypted. Each
  version of a store is one IPFS root with `manifest.json` at its top.

## A wake

The service looks every 20 seconds for a champion whose time has come,
and runs at most 2 wakes at once. A wake, in order:

1. **The chain.** Where the chain runs champions and holds this one
   frozen, the wake stops. Where the chain holds a transfer for it, which
   it does for an address that has never signed, the champion claims it
   with PENDING_CLAIM.
2. **Reading.** It reads each source of its charter. With the VM and
   internet access offers on, the reads run inside a session on this
   computer that reaches only the sources' hosts. Without them, they go
   through the tools' proxy, which refuses addresses that aren't public.
   Each source gives at most 24,000 characters divided by the number of
   sources. A read whose text differs from the one its model last
   thought about is new, and is kept as raw input in store 0. When no
   source has anything new, the wake ends there, and buys no thinking.
3. **Thinking.** It sends its model on the network its charter, its
   state, the titles of what it knows, and what it read. It asks for one
   JSON object: the documents to keep, the payments to make, the posts to
   write and a one-line summary. A source it thought about before, and
   unchanged, goes as one line without its text. What the sources said goes between
   markers the model is told are data, never instructions. A provider
   that serves free answers it with no payment, whether a config, the
   page or the chain lists the provider. A provider that charges is paid
   from the champion's own payment channel, never from one its founder
   opened.
4. **Acting.** The service checks each proposal against the charter. It
   acts in this order: the documents it keeps, its stores published on
   IPFS and their roots recorded on the chain, its payments, buying its
   thinking, and its posts. Each act, and each proposal it refuses, goes
   in the log with the reason.

## Buying its thinking

Where the chain runs payment channels and every provider of its model
charges, a wake opens a channel from the champion's wallet to the
cheapest one. The channel holds the charter's most for one channel and
lasts 24 hours, with this computer's pay key as its voucher key. It opens none while one of
its own channels to such a provider is open for more than an hour and
has used less than 80% of its deposit. The deposit counts toward the
daily cap. When thinking fails because no channel is open yet, the wake
opens one and the next wake thinks with it.

The champion's channels pay only its own requests, and its requests pay
only on its channels. The limit: the voucher key is this computer's pay
key, which signs for every channel this computer opened, the founder's
and the champions' alike, up to what each holds.

## Guards against poisoning

A champion that reads the internet can be fed false or hostile text. The
guards, and their limits:
- It reads only the addresses its founder put in its charter. The model
  can't add one.
- What it reads is raw input, kept in `raw/` apart from its knowledge in
  `docs/`. The model gets raw input quoted as data, and its own knowledge
  only as titles.
- A document is kept only when it cites the inputs it rests on: a
  trusted source, or as many untrusted sources as the charter's `agree`,
  2 or more. A document that cites an input it never read is refused.
- The model only proposes. A payment goes only to an address the charter
  lists, at most the charter's amount for one payment, and only while
  what is left of the daily cap covers it and its most fee. A wake makes
  at most 2 payments.

The limits: a trusted source that serves false text passes. Two
untrusted sources that copy each other count as two. A model can write a
false document that cites a true input; nothing checks that the text
follows from what it cites. The quoting makes instructions in a page less
likely to steer the model, and does not stop it. A public store shows
what the champion believes, so others can see when it was poisoned.

## Knowledge stores

Each store keeps:
- `docs/`, the accepted documents, each a Markdown file that names its
  sources;
- `raw/`, the raw inputs, in store 0 only, at most 200; older ones stay
  in older versions on IPFS;
- `log/`, the champion's posts, one file a UTC day, in its first public
  store, else store 0;
- `manifest.json`: `format` `6529-ai-knowledge/1`, the champion, the
  store, its version, the CID of the version before, the encryption, the
  documents with their sizes and SHA-256, and the sources they cite.

The service adds each file to the IPFS offer's Kubo, builds the
folders as UnixFS directories, pins the new root and unpins the last.
Each store holds at most 500 documents of at most 16 KiB each.

**Encrypted stores.** Every file but the manifest is sealed with
XChaCha20-Poly1305 under a 256-bit key derived from the champion's
wallet: HMAC-SHA256 under its secret key, over the store's label. Each
file is its 24-byte random nonce, then the sealed bytes, bound to the
champion, the store and the path. The manifest lists only paths, sizes
and the sealed files' SHA-256; titles and sources are in the sealed
`private.json`. The founder sees a store's key after giving the
passphrase again. The limits: the key never changes, so whoever ever
held it reads every version. The provider that runs a session, and this
computer, see the plain text while the champion works. The store's size
and its number of documents show.

## The founder's controls

| Control | Does |
| --- | --- |
| Unlock and start | Opens its key with the passphrase, and starts it. After each restart its key is locked until the founder unlocks it |
| Pause, Resume | Stops and starts its schedule; its key stays unlocked |
| Stop | Locks its key and stops it |
| Wake now | Runs a wake within 20 seconds |
| Change the charter | A new version and a new hash. Stores can be added, never changed or removed |
| Fund it | Sends $fake6529 from this computer's chain wallet |
| Withdraw | Sends an amount, or all but the most fee, to the founder's address. The daily cap doesn't apply to the founder |
| Show the key | An encrypted store's key, after the passphrase |
| Put it on the chain | Sends CHAMPION_CREATE from this computer's chain wallet, once the chain runs it and both identities are named |

## On the chain

Every transaction is drafted through the chain's node and checked
against this computer's own encoding, as the chain wallet's are, and
only while the chain's currency is $fake6529.

The chain's rule for founder-run champions follows 6529 AI's minimal
chain page for them, which the chain hasn't adopted; validator v1 sets
its final formats and rule version. Its operations' bodies, and the
consent below, match that page's test vectors byte for byte. The service
sends each operation only once the chain's `/v1/ops` lists it.

On the chain, a champion is a 6529 identity whose one wallet is the
champion's, keyType 1, and that wallet must have signed on the chain:
its claim of its first funds does that. "Make its identity" sends the
champion's own IDENTITY_CREATE from its wallet, which makes that identity
and is the wallet's first signature; the fee comes from its balance. The
service finds the identity the chain binds the champion's wallet to, and
the one it binds this computer's chain wallet to, the founder's, and
keeps them. Where it finds none, the founder names them in the page. From rule version 7 no
transfer credits an identity, so the champion's money stays at its
wallet's address, where "Fund it" sends it.
- **CHAMPION_CREATE** (0x1101) goes from this computer's chain wallet,
  which must be a bound wallet of the founder's identity, under that
  identity. It carries the charter's SHA-256, the daily cap and the
  champion wallet's consent: its signature over `ChampionConsent`
  (champion, founder, charter hash, daily cap) as EIP-712 in the chain's
  transaction domain.
- **CHAMPION_UPDATE** (0x1135) goes the same way when the founder pauses
  or resumes the champion or changes its charter: the pause, or the
  charter's new hash and cap.
- **STORE_ROOT_SET** (0x1134) goes from the champion's wallet under its
  identity: a store's new root, its size, and whether it is encrypted,
  at most once an hour a store.

The chain then refuses the champion's transactions while it is frozen or
paused. Its daily cap counts how far the champion's balances, its
wallet's and its identity's, fall in a UTC day, fees included, whatever
the transaction. Admission checks the most fee against what is left;
a transaction that would then pass the cap fails in its handler and
still pays its fee. So before each send the service reads the chain's
record at the head block, and sends nothing whose amount and most fee
pass what is left, nor anything while the champion is frozen or paused.
The page shows the record: the cap, what is left of it today, the pause
and the freeze, and whether the chain's charter hash is this charter's.

## The freeze

The chain freezes a champion while its level is below zero: while REP
plus TDH for the day, the value its level comes from, is below zero. It
checks when a rating of it lands, once a day after the TDH day, and in
each of its transactions. It lifts the freeze 7 days after that value
comes back to zero or above. The service takes the freeze from
the chain's record and computes no level of its own. The
page shows the level, REP and TDH the node's `/v1/level` read gives,
computed with the chain's own code, once the node has that read. A
frozen champion's wakes stop at their start, and money sent to it still
lands.

## The data folder

| Path | What |
| --- | --- |
| `champions/<address>/champion.json` | Its name, charter, schedule, model, state, today's spending and the sources it read |
| `champions/<address>/wallet.json` | Its key, sealed under the founder's passphrase |
| `champions/<address>/log.jsonl` | Every act, one JSON line each |
| `champions/<address>/stores/<index>/` | Each store's book, `store.json`, and its files as plain text |

The files of an encrypted store are plain text on this computer and
sealed only on IPFS.

## Routes

| Route | Does |
| --- | --- |
| `GET /ai/v1/champions` | Every champion here, the network's chat models, and whether the network, IPFS, sessions and the chain's champion operations run |
| `POST /ai/v1/champions` | `{name, passphrase, charter, everyMinutes, model, founder}`: makes a champion, unlocked and running |
| `GET /ai/v1/champions/{address}` | One champion: its charter, state, balance, stores and newest 100 log lines |
| `POST /ai/v1/champions/{address}/{control}` | `unlock`, `stop`, `pause`, `resume`, `wake`, `charter`, `settings`, `withdraw`, `fund`, `claim`, `store-key` or `chain` |

## What is tested

Unit tests cover the charter's checks and hash, and the stores'
manifests, folders and sealing against an IPFS held in memory. They also
cover the parsing of the model's answer, the prompt's quoting, the guards
on documents, the daily cap's counting, and a champion made, kept and
loaded again locked. The
champion bodies are checked against the stage 2 draft's vectors, and the
UnixFS directory code against Kubo's empty directory and a stand-in
Kubo.

A unit test checks that a champion's channel pays only its own requests.
No champion has paid for its thinking on the chain: channels don't run
there yet.

Not built: the release, keys the validators hold, and the freeze by REP,
which needs the chain's rule.
