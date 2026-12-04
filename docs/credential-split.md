# Splitting credentials across validator committees

None of this is built. It is a proposal for discussion with the
validator's developers: nothing here is decided, and the specification
doesn't describe it yet.

An agent in a session needs credentials for outside services: a cloud
account, a code host, an X account. Today the egress proxy adds a
credential to each request on a credential route, so the credential never
enters the VM, but the proxy's provider holds it. This proposal keeps each
long-term secret in shares held by a champion's committee of validators.
The committee computes only what one request or one job needs from the
secret: a signature, an OAuth header, or a token that expires within
hours. The executor, the egress proxy and the session's provider get that
output and never the secret. No part of the design rests on confidential
VMs or other trusted hardware.

It builds on these sections of [specification.md](specification.md):
- 13.1 and 13.3: champions and the typed rules of the transaction that
  creates one;
- 13.4: wakes, acts, and what a committee checks before it signs;
- 13.6: external hooks, executors and named operators, and where
  credentials live today;
- 13.7: sessions, the egress proxy and its credential routes;
- 13.16: committees, their sizes and odds, churn and the load on
  validators;
- 13.17: the freeze;
- 13.20: the numbers that champions use on chain.

Figures carry the specification's labels: **[C]** cited from a source
listed at the end, **[D]** derived by arithmetic, and **[E]** an estimate
that nobody has measured. Every number proposed for the chain is a
proposal, and [specification-numbers.tsv](specification-numbers.tsv)
lists none of them yet.

## What each class of credential needs

| Class | Examples | What the committee does | Protocol | How often |
| --- | --- | --- | --- | --- |
| Schnorr keys: Ed25519, secp256k1 | SSH and git signing keys, Binance API keys, signed mint requests | Signs with the committee's threshold | FROST, RFC 9591 | Per request |
| ECDSA keys: secp256k1, P-256 | ES256 for an OpenID Connect issuer or a certificate authority; Ethereum accounts | Signs with the committee's threshold | CGGMP21 or DKLs23 | Per job, a few a day |
| RSA keys | RS256 for Azure and GitHub Apps; PS256 for Entra certificates | Signs with the threshold, from a key one person dealt | Shoup's threshold RSA | Per request |
| HMAC request signing | X's OAuth 1.0a, AWS Signature Version 4, exchange APIs | Computes the HMAC in multi-party computation | Garbled circuits in a signing group; secret sharing for daily keys | X: per post. AWS: per day |
| Bearer tokens and plain API keys | OAuth 2.0 refresh tokens, API keys | Signs each request to mint a per-job key; the long-term key stays with a named operator | MPC-TLS later, which is research for more than two parties | Per job |

Multi-party computation (MPC) lets several parties compute a function of
inputs they hold in shares, so that none of them learns the inputs. A
threshold signature is a special case that costs little. A hash-based
message authentication code (HMAC) needs a general MPC, which costs far
more.

## Signing keys

### Schnorr keys on Ed25519 and secp256k1

FROST, Flexible Round-Optimized Schnorr Threshold signatures, is RFC 9591
(June 2024). It defines ciphersuites for Ed25519, ristretto255, Ed448,
P-256 and secp256k1, and signs in two rounds [C]. The first round, each
signer's nonce commitments, can run ahead of the message, so a signature
waits for one round once the message is known.
- **Output.** A FROST(Ed25519, SHA-512) signature verifies under RFC 8032
  with the cofactored equation [C]. Any service that takes an Ed25519
  key takes it: an SSH server, a code host's SSH signing key, Binance's
  Ed25519 API keys. Binance calls HMAC keys deprecated and recommends
  Ed25519 [C]. FROST on secp256k1 makes a Schnorr signature, such as
  Bitcoin's Taproot, and never an ECDSA one.
- **Key generation.** RFC 9591 describes a trusted dealer and leaves
  distributed key generation out of its scope [C]. The committee runs a
  Pedersen distributed key generation (DKG), as the `dkg` module of the
  Zcash Foundation's `frost-core` crate implements it [C].
- **Library.** The Zcash Foundation's FROST crates, `frost-core` 3.0.0 of
  23 April 2026 among them, are licensed MIT OR Apache-2.0. NCC Group
  audited release 0.6.0 in 2023, covering `frost-core`, `frost-ed25519`
  and `frost-secp256k1`, and a retest found every finding fixed. The audit
  doesn't cover `frost-secp256k1-tr`, the Taproot suite [C].
- **One danger.** A signer that uses one nonce pair for two messages
  gives away its share. A member marks a nonce used on disk before its
  signature share leaves, and never restores nonces from a backup. The
  validator already keeps that rule for its own votes.

### ECDSA keys on secp256k1 and P-256

A JSON Web Token (JWT) signed ES256 is an ECDSA signature on P-256, and
so is an X.509 certificate under an ECDSA certificate authority. FROST on
P-256 makes a Schnorr signature, which no ES256 verifier accepts, so
these need threshold ECDSA.
- **CGGMP21** (Canetti, Gennaro, Goldfeder, Makriyannis and Peled) signs
  in one round after a presignature computed ahead. It identifies a
  signer that cheats, refreshes shares proactively, and rests on Paillier
  encryption, strong RSA and DDH [C]. LF Decentralized Trust's Lockness
  project keeps the `cggmp21` crate, licensed MIT OR Apache-2.0, with
  features for secp256k1 and secp256r1 (P-256). Kudelski Security audited
  it in September 2023 [C].
- **DKLs23** (Doerner, Kondi, Lee and shelat) signs in three rounds, with
  multiplications built on oblivious transfer, against any number of
  colluding signers (IEEE S&P 2024) [C]. The `dkls23` crate is licensed
  MIT OR Apache-2.0 and names no audit. Silence Laboratories' `sl-dkls23`
  is under its own proprietary license agreement, and Trail of Bits
  published a review of an earlier library of theirs, whose flaws were
  fixed [C].
- **Cost at a committee's threshold.** Each pair of signers runs a
  multiplication, so the work grows with the square of the signers: 528
  pairs at 33 signers [D]. CGGMP21's pairs exchange Paillier ciphertexts
  with range proofs, which costs CPU. DKLs23's exchange oblivious
  transfers, which cost bandwidth. Per signer and signature, that is
  roughly 0.1 to 5 seconds of CPU and 0.3 to 5 MB [E]. Nobody has
  published a run at 33 signers that I found, so the first ECDSA step
  measures both.

An Ethereum account outside the champion's vault needs secp256k1 ECDSA.
The vault itself checks the committee's BLS signature (13.3), so value on
Ethereum needs no ECDSA key.

### RSA keys

Azure's workload identity federation is tested only with RS256 [C].
Entra's certificate credentials sign PS256 [C], and GitHub Apps sign
RS256 [C]. Each is an RSA signature.
- **Signing is cheap.** In Shoup's scheme each member makes its signature
  share alone, with one modular exponentiation, and anyone can combine a
  threshold of shares [C]. That is about 5 ms of CPU and 2 KB of messages
  per member [E], in one round.
- **Generating the key is the cost.** Shoup's scheme assumes a trusted
  dealer, and checking shares needs safe primes [C]. Damgård and
  Koprowski removed both assumptions (Eurocrypt 2001) [C]. Generating an
  RSA modulus among many parties without a dealer, against any number of
  colluders, is Chen, Cohen, Doerner, Kondi, Lee, Rosefield and shelat's
  protocol (CRYPTO 2020) [C]. I found no maintained implementation of it,
  so its cost for 64 members is unknown.
- **So a person deals the key.** The dealer is a trust point: the person
  who generated or downloaded the key can keep a copy, and nothing shows
  whether they did. For a GitHub App the point is moot, since GitHub
  generates the private key and a person downloads it.
- **Re-sharing.** Shoup's shares live in a group whose order no member
  knows, so moving them to the next committee needs secret sharing over
  the integers. I found no library for it. Until one exists, an RSA
  credential's dealer rotates the key each 30-day term.
- **Library.** Cloudflare's CIRCL, in Go, implements Shoup's scheme with a
  dealer and without safe primes, so its shares can't be checked [C]. We
  found no audited implementation in Rust.

## Request signing with HMAC

### X's OAuth 1.0a

- **X's API v2 takes it for posts.** X's v2 authentication mapping lists
  OAuth 1.0a User Context and OAuth 2.0 with PKCE for creating and
  deleting posts [C]. The OpenAPI reference for `POST /2/tweets` names two
  schemes, `OAuth2UserToken` and `UserToken`, an HTTP scheme `OAuth` [C].
  The reference for `POST /2/media/upload` names the same two [C]. It
  never says in words that `UserToken` means OAuth 1.0a, so OAuth 1.0a
  for media upload is not confirmed.
- **The signature.** The client computes HMAC-SHA1 over a signature base
  string, keyed by the app's consumer secret and the account's token
  secret, joined by `&` [C]. The base string holds the method, the URL,
  the query, the OAuth parameters, and a body only when it is
  `application/x-www-form-urlencoded` (RFC 5849, section 3.4.1.3.1) [C].
- **The post's text isn't signed.** `POST /2/tweets` takes a JSON body,
  so the signature covers the endpoint, the account, a timestamp and a
  nonce, and none of the text. RFC 5849 lets a server refuse a reused
  nonce and an old timestamp [C]. X documents that it refuses an old
  timestamp, without a window in minutes [C]. A signed header authorizes
  one request to one URL, with whatever body its holder sends.
- **What the committee checks, then.** It reads the post's text in the
  act it signs (13.4). The executor sends the post and reports it
  (13.6). An executor that swaps the text can post one other text per
  header. The post is public, so a watcher that compares it with the act
  catches the swap after the fact.
- **The cost of one post.** The base string for a post is about 300 bytes
  [D: the field lengths], so the inner hash takes 5 SHA-1 blocks and the
  outer hash 1. The dealer hashes the key once, and deals the inner and
  outer states after the key's padded block, 20 bytes each, in place of
  the secrets. A post then costs 6 SHA-1 compressions in MPC, or 5 with
  the endpoint's constant first block computed once [D].

X's OAuth 2.0 access tokens last two hours, and a refresh token comes
with the `offline.access` scope [C]. A refresh sends the refresh token to
X, which puts OAuth 2.0 in the bearer class below. OAuth 1.0a keeps both
of X's secrets in shares, per post.

### AWS Signature Version 4

Signature Version 4 derives a signing key from the secret access key by
four HMAC-SHA256 steps: the date, the region, the service, and the string
`aws4_request`. The result works for one service, in one region, on one
day [C].
- **A daily key.** The committee computes the day's signing key in MPC
  and releases it to the session's egress proxy, which signs that day's
  requests itself. That costs 14 SHA-256 compressions, 11 of them one
  after another, once a day per region and service [D].
- **Its limit.** The holder of a day key can do everything the access key
  allows in that service and region, for that day. A presigned S3 URL
  signed that day with an IAM user's key stays valid up to 7 days [C]. A
  bucket policy can refuse old signatures: AWS's own example refuses a
  presigned request whose signature is over 10 minutes old [C].
- **Where it fits.** For AWS itself, the OpenID Connect and Roles Anywhere
  paths below need no long-term secret at all. Day keys suit services
  that speak Signature Version 4 and offer no federation.

### Exchange APIs

An exchange's HMAC key signs every request, so a trading champion would
need an MPC run per request, at trading rates. That doesn't fit. An
exchange that takes Ed25519 or ECDSA keys, as Binance does, fits the
signing class.

### What HMAC costs in MPC

**Gates.** A SHA-256 compression has 22,573 AND gates and an AND depth of
1,607 in the Bristol Fashion circuit [C]. The 2012 Bristol circuit for
SHA-1 has 37,300 non-XOR gates [C]. Counting SHA-1's 80 rounds of four
32-bit additions at 31 AND gates each, 40 rounds with a 32-gate choice or
majority function, and the 5 final additions gives about 11,400 [E]. A
post's 6 compressions are then about 68,000 AND gates [D on E], or
224,000 with the 2012 circuit [D].

**Two protocol families, two costs:**

| | Secret sharing, honest majority | Garbled circuits, dishonest majority |
| --- | --- | --- |
| Who runs it | 2d + 1 or more online members, where d + 1 of them can rebuild the secret | A signing group of 8 members, drawn for the term |
| Rounds per compression | One per AND layer: 1,607 for SHA-256 [C], about 2,000 for SHA-1 [E] | A handful, after preprocessing that can run ahead [E] |
| One X post, 6 compressions | About 12,000 rounds: 10 minutes at a 50 ms round trip, 1.7 hours at 0.5 s [D on E] | Seconds over direct connections; under a minute over Tor [E] |
| Bytes per member | A few per AND gate: under 1 MB a post [E] | Garbled tables of 3(n - 1) x 128 bits per AND gate for n parties [C]: 23 MB a post for 8 [D]. The member that evaluates receives most of it |
| Who can rebuild the secret | d + 1 online members colluding | All 8 members of the signing group colluding |

- **Per request, at low rates, the signing group.** Constant rounds make a
  post take seconds. The group protects the secret by 8 drawn members,
  where the whole committee protects a signing key by its threshold of 33
  or 65. A signing group is drawn from the committee for a 30-day term,
  and holds the HMAC states as 8 XOR shares, dealt by the committee.
  Wang, Ranellucci and Katz's authenticated garbling is the protocol
  family: their 128 parties on five continents evaluated AES in under 3
  minutes [C]. Yang, Wang and Zhang, and Cong and others, have since cut
  its cost [C].
- **Per day, the whole committee.** A day key's 11 sequential compressions
  are about 17,700 rounds [D]: 15 minutes at a 50 ms round trip, 2.5
  hours at 0.5 s [D on E]. Once a day that fits, with about 1.3 MB per
  member [E], and the secret keeps close to the committee's own threshold.
- **Per request, at API rates: neither.** An API called many times a
  minute costs megabytes per member per call in a signing group, and the
  rounds of secret sharing make each call take minutes.

Beck, Goel, Hegde, Jain, Jin and Kaptchuk's multiparty garbling (CCS 2023)
runs in constant rounds with an honest majority, and its cost per party
falls as parties are added [C]. It fits a whole committee best, and exists
as research code only.

## An OpenID Connect issuer

An OpenID Connect (OIDC) issuer signs JWTs that a cloud exchanges for
short-lived credentials scoped to a role. The committee holds the issuer's
key, and the egress proxy asks for a JWT once per job or per hour. No
long-term cloud secret exists anywhere.

### What each cloud accepts

| Cloud | Algorithms | Where it gets the keys | Lifetimes |
| --- | --- | --- | --- |
| AWS, `AssumeRoleWithWebIdentity` | RS256, RS384, RS512, ES256, ES384, ES512 [C] | The `jwks_uri` of the discovery document at the issuer's HTTPS URL, up to 100 RSA and 100 EC keys [C] | Role sessions of 15 minutes to 12 hours, up to the role's maximum [C] |
| Google Cloud, workload identity federation | RS256 or ES256 [C] | The issuer's public discovery URL, or a JSON Web Key Set (JWKS) uploaded with the provider, up to 8 keys [C] | It accepts a JWT whose `exp` is at most 24 hours after its `iat` [C] |
| Microsoft Entra, workload identity federation | RS256 is the only one tested [C] | The issuer URL's discovery document [C] | Not checked here |

ES256 needs threshold ECDSA, and RS256 threshold RSA with a dealer.

### Keys the cloud holds itself

Three paths need no issuer host after setup, because the cloud keeps the
public key it was given:
- **Google Cloud** takes the JWKS uploaded with the provider [C]. The
  committee's P-256 public key goes in once, from the credential's record
  on chain.
- **AWS IAM Roles Anywhere** takes a certificate authority's certificate,
  pasted in as a trust anchor, with an RSA or EC key [C]. The committee
  is the certificate authority: it signs a certificate for a key the
  egress proxy made, valid for an hour [E]. The proxy then calls
  `CreateSession` for credentials of 15 minutes to 12 hours [C].
- **Microsoft Entra** takes an uploaded certificate for an app, and the
  app signs a PS256 client assertion with its key [C]. That needs
  threshold RSA, with a dealer.

### The host that serves the keys

For AWS's OIDC path and for Entra's federation, the cloud fetches the keys
from the issuer's HTTPS URL. Whoever serves that URL can publish a key of
their own, and the cloud then accepts the tokens they sign. So can whoever
controls the domain's DNS, or gets a certificate for it. That host is a
trust point as strong as the committee for that cloud role. What limits
it:
- **Prefer the paths above,** where the cloud holds the key. Then the
  person who sets up the cloud account is the trust point, once, when
  they upload the key.
- **Narrow the role.** The role trusts one `sub`, the credential's ID, and
  one `aud`, and its permissions are what a forger gets.
- **Watch the document.** CREDENTIAL_CREATE records the issuer URL's hash
  and the JWKS's hash. Watchers (13.6) fetch the JWKS on a schedule, k of
  n, and report a document that differs. That detects a swap that shows
  to everyone. A host that serves the forged JWKS only to the cloud's
  fetcher goes unseen.
- **Spread the hosts.** One host forges for every issuer it serves, so
  issuers spread over several hosts, run by different principals, limit
  how many champions one host can forge for.
- **Freeze.** A host that serves the JWKS from chain state drops a frozen
  or removed credential's key, so the cloud refuses that credential's
  tokens once it fetches the keys again.

## Bearer tokens and plain API keys

MPC can't add a bearer token to an HTTPS request without running the TLS
session itself in MPC: the token sits inside the encrypted request.
- **MPC-TLS for two parties exists.** TLSNotary runs a TLS session as a
  computation between a prover and a verifier. For a 1 KB request and a 2
  KB response it uploads about 30 MB before the handshake, runs about 40
  rounds, and took 3.6 to 14.5 seconds over the network profiles it
  measured [C]. The prover knows the plaintext. Keeping a token from every
  party needs the token as a shared input among more than two parties, and
  I found no implementation of that.
- **Mint per-job keys instead.** Some services let one key make others
  with limits. OpenRouter's management key creates API keys with a credit
  limit, and can't call models itself [C]. A Cloudflare token with the
  right to write tokens creates tokens with `not_before`, `expires_on` and
  a client address condition [C].
- **The path that works now.** The long-term key stays with a named
  operator (13.6), whose proxy mints a key only on a mint request the
  committee signed with a FROST key. The operator's proxy checks the
  signature against the credential's public key in chain state, and
  refuses a request past its expiry or its limits. The minted key goes to
  the session's egress proxy as a credential route's secret (13.7). The
  session's provider sees a key bounded by its limit and its expiry. The
  operator sees the long-term key, as today.
- **Later.** MPC-TLS among a signing group makes the mint call, and the
  operator drops out.

## How it fits the chain

### Records on chain

A credential is an object of the champion's record, created and changed
only by the champion's own acts (13.4). Its use never writes a
transaction. Module 0x11 has operations up to 0x1114, families up to
0x1416 and errors up to 0x3126 (13.20), so these numbers follow.

| Code | Operation | Signed by | Effect |
| --- | --- | --- | --- |
| 0x1115 | CREDENTIAL_CREATE | The champion, in a CHAMPION_ACT under its rules | A Credential record: its class, its typed policy, the dealer for a dealt secret, and the issuer's hashes for an issuer. Status PENDING |
| 0x1116 | CREDENTIAL_KEY_POST | The committee, key type 16 COMMITTEE | The DKG's public key, or for a dealt secret the root of the hashes of its shares, with the committee's term. Status ACTIVE |
| 0x1117 | CREDENTIAL_POLICY_SET | The champion, in a CHAMPION_ACT | A stricter policy. A looser one fails, as the champion's rules only tighten (13.3) |
| 0x1118 | CREDENTIAL_ROTATE | The champion, in a CHAMPION_ACT | A new credential that takes over from the old one after an overlap |
| 0x1119 | CREDENTIAL_REMOVE | The champion, in a CHAMPION_ACT, or its dissolution | Status REMOVED. Members delete their shares |
| 0x1112 | KEY_COMMITTEE_RESHARE, as 13.16 has it | The committee | Also a root over the commitments to every credential's new shares, so one re-share stays one transaction |

- **Families:** 0x1417 Credential, with `credentialId =
  DerivedId(championId, n, 0x1417)`, and 0x1418 CredentialIssuer, the
  issuer URL's hash and the JWKS's hash that watchers compare.
- **Errors:**
  - 0x3127 CREDENTIAL_CLASS, a class the rule version doesn't know;
  - 0x3128 CREDENTIAL_STATE, an operation the credential's status refuses;
  - 0x3129 CREDENTIAL_LOOSER, a policy change that loosens;
  - 0x312A CREDENTIAL_COUNT, past `CREDENTIAL_MAX` [E: 8 a champion];
  - 0x312B CREDENTIAL_KEY, a key post whose committee or class doesn't
    match.
- **Signed off-chain types:** `AiCredentialRequest`, `AiCredentialUse`
  and `AiCredentialShare`, under tags `6529.AI.CredentialRequest.v1`,
  `.CredentialUse.v1` and `.CredentialId.v1`. Each use's
  `AiCredentialUse` goes into the namespace 3 roots beside the wake
  leaves (13.4), so anyone can count uses afterwards without a
  transaction per use.
- **Who sends CREDENTIAL_KEY_POST and pays for it** is the open question
  13.16 leaves for KEY_COMMITTEE_RESHARE.

**The policy** is typed, so a member checks it without prose or a model:
- `class`: ED25519, SECP256K1_SCHNORR, SECP256K1_ECDSA, P256_ECDSA,
  RSA2048, HMAC_SHA1, HMAC_SHA256 or MINT;
- `templates`: what it signs, each with its fixed fields. A JWT names its
  `iss`, `sub`, the allowed `aud` values and the longest lifetime. A
  certificate names its subject, key usage and longest validity. An OAuth
  1.0a request names its method, its URLs and its `oauth_token`. A day key
  names its regions and services. A mint request names its endpoint, its
  largest limit and its longest expiry. A raw message names a prefix that
  ties it to one use;
- `requesters`: the kinds of act that can use it, whether an executor
  can, and whether a session can when the act that started it names the
  credential;
- `caps`: uses a day, a session and an act;
- `dealer`: for a dealt secret, the named operator who dealt it.

### What runs off chain

The chain carries only the records above. Signing, DKG, re-sharing and MPC
run between committee members, so AI load never reaches consensus:
- **The validator's host.** Committee traffic runs on the validator's
  libp2p host, on protocols of its own, the way the chain's topics already
  run there. The validator's `p2p` crate gives the chain's gossip and
  requests their own streams, send queues and limits, under one send
  budget that keeps the wait of a daily vote bounded. Credential traffic
  takes the same shape, with a budget of its own in the lowest class,
  below every block, vote, attestation and forward.
- **Requests in.** A 6529 AI computer reads chain state through a
  validator (4.1). That validator also takes its `AiCredentialRequest`,
  checks its form and the requester's rate, and passes it to the
  champion's committee. The 6529 AI computer never joins the validator's
  gossip.
- **One member collects.** The member whose place in the committee the
  request's hash picks runs the rounds with the others, combines the
  shares, and returns the output to the requester through the same
  validator. It learns nothing the requester doesn't. If it fails within
  2 minutes [E], the next place takes over.
- **Members talk directly** only for ECDSA's pairwise multiplications and
  for MPC, on streams between members of one committee, with membership
  read from chain state.

### How a request reaches the committee

1. **From a wake.** The runner proposes an act whose record names a
   credential, a template and the request's fields, such as a post's
   text and its OAuth parameters. Auditors approve it where the approval
   matrix asks (13.4). The committee signs the act and, in the same
   session, computes the credential's output. It encrypts the output to
   the executor the act names (13.6), which sends the request through its
   egress proxy and posts its `AiExecutionReport`.
2. **From an executor,** later, with an act the committee already signed:
   a retry after a failure, for one. Members check the act's signature
   and its settled record, and give each act its template's count of uses
   and no more.
3. **From a session's egress proxy.** A work session or a service started
   by a signed act has a task record (13.7) that names its credential
   routes and their caps. When the session calls such a route, the proxy
   asks for one output: a JWT, an OAuth header, a certificate or a minted
   key. A route that mints short-lived credentials asks once an hour or
   once a job [E], and signs the session's requests with them itself.

### What a member checks before it adds its share

Every member checks the same things, in the same order, and adds its share
only if all pass:
1. The credential is ACTIVE, its champion is neither frozen nor dormant,
   and the request names the committee's current term.
2. The request comes with its authority: a signed act that names this
   credential and this use, an executor registered for that act, or a
   session whose task record names the credential's route.
3. The request fits one of the policy's templates, field by field. Fixed
   fields match. Times sit within the template's bounds by the member's
   own clock [E: issued within 2 minutes of now, X's timestamp within 5].
   The nonce, the JWT's `jti` and the request's ID have never been seen.
4. The day's uses of the credential, of the session and of the act stay
   within the caps, counted from every `AiCredentialUse` the member has
   seen.
5. The act carries the verdicts its approval matrix asks for (13.4).

A member counts only the uses it has seen. Any two thresholds of a
committee share members, so the uses of a day stay below n/t times the
cap: under twice the cap at 33 of 64 or 65 of 128 [D]. A member signs at
most one output for a request ID, and keeps the IDs it saw until the
request expires.

### Committees, churn and refresh

Credentials ride the champion's own committee (13.16): drawn from the
active validators, re-drawn every 30 days, and refilled when a member
leaves.
- **Every credential is re-shared with the champion's key.** The public
  key stays the same, and shares from an earlier term are useless beside
  the new ones. A secret that a colluding threshold already rebuilt stays
  known: re-sharing never undoes a leak, and only rotation at the outside
  service does.
- **Scalar keys** on Ed25519, secp256k1 and P-256 re-share with the same
  verifiable secret sharing the BLS key uses, in another group. CGGMP21
  also needs new Paillier keys for each new member, and DKLs23 new
  pairwise oblivious-transfer setups.
- **Dealt secrets** are Shamir shares over GF(2^16), which holds up to
  65,535 members. Shamir sharing over GF(2^16) is linear over GF(2), so a
  threshold of members turns their shares into XOR shares of the secret
  by themselves, which is the form a boolean MPC takes. The dealer signs a
  hash of each share, and each member checks its own. A dealer that deals
  wrong shares harms only its own credential, and the first use shows it.
- **RSA keys** can't re-share yet (above), so their dealer rotates them
  each term.
- **Signing groups** are drawn from the committee for the term, and dealt
  their XOR shares by a threshold of the committee. A member that leaves
  or stalls is replaced by a new deal. A group is re-drawn at most 3 times
  in a term [E], and a member that stalled a run is not drawn again that
  term. Each re-draw is another chance for an all-dishonest group, so a
  withholding member can't force re-draws without end.

### The freeze

A frozen champion's committee computes nothing with its credentials:
check 1 refuses every request (13.17). Re-sharing goes on, as it does for
the champion's key. Tokens issued before the freeze work until they
expire, up to 12 hours for AWS role sessions. An issuer host that reads
chain state drops a frozen credential's key, so a cloud refuses even those
tokens once it fetches the keys again. A freeze can't revoke anything at
the outside service, since the committee holds no admin rights there.

### Fees

Not decided. Committee members are paid nothing for a champion's work
today (13.4), and credentials add work under the same open question.

## A person's own jobs

Sessions serve any long-running job, a person's paid job included, and
most of them belong to people. A person's own 6529 AI can be the signer,
with no validator taking part:
- The person's computer holds the key, in the data folder's `keys` or the
  OS keystore (9.2). The requester already keeps a stream open to its
  session on the provider (4.6), and the provider's egress proxy sends its
  signing requests down that stream. The person's computer checks each one
  against the person's own policy and signs in milliseconds: a JWT, an
  OAuth 1.0a header, a day key, a mint request.
- The provider sees signatures and short-lived tokens, as it would with a
  committee.
- **The limit is liveness.** The person's computer must be online when a
  signature is needed. A long job takes what it can ahead, such as a
  12-hour AWS role session, and waits while the computer sleeps.
- Two of the person's own computers can hold a 2-of-2 FROST split, so a
  stolen laptop alone signs nothing. That covers the Schnorr class only.

**When a committee serves a person's job:** when the job must outlive the
person's computer being online, and its credential can't be minted ahead.
Even then, only the cheap classes, FROST and RSA. A person's committee is
drawn like a champion's and adds the same load per credential (below),
so it needs payment, which is not decided, and a cap of one committee per
principal [E]. This proposal leaves it out of the first steps.

## Load on validators

The validator's daily work comes first. It computes each day's TDH from
about 00:15 UTC and signs at once, and its signing window closes at 19:00
UTC. On the chain, a slot lasts 30 seconds, and each validator key votes
in one slot's committee in every epoch of 8 slots. Credential work never
delays either:
- It runs on its own protocols and budget, in the lowest send class
  (above).
- No re-share, ECDSA presignature or garbling preprocessing runs from
  23:55 to 01:05 UTC [E]. Requests wait.
- It backs off while the node's vote lateness passes 1 s, the measure the
  validator's pressure signal already carries (1.7).
- It has a daily byte budget the operator sets [E: 50 MB at home by
  default] and one CPU core below normal priority.
- Each request carries a deadline, of minutes to hours. Members answer in
  deadline order and never past it.
- The credential path shares no lock, file or key with the vote signer.

**Per operation** [E, all of it unmeasured]:

| Operation | Bytes per member | CPU per member | Rounds |
| --- | ---: | ---: | --- |
| FROST signature, Ed25519 or secp256k1 | about 4 KB | about 1 ms | 2, the first ahead |
| Threshold RSA signature, 2,048-bit | about 2 KB | about 5 ms | 1 |
| Threshold ECDSA, 33 signers | 0.3 to 5 MB | 0.1 to 5 s | 1 to 3, most ahead |
| X post in a signing group of 8 | about 6 MB, the evaluator about 25 MB | about 1 s | a handful |
| AWS day key, secret sharing, about 40 members | about 1.3 MB | a few seconds | about 17,700 |
| Re-share of one credential, 64 members | about 100 KB | under 1 s | 2 to 3 |
| Shares kept, per credential | under 5 KB | | |

**Per validator.** A threshold signature takes t members, so a validator
carries t / V of every champion's signatures, with V active validators. At
500 validators and a threshold of 33, that is about one in 15 [D]:

| Per champion, each day | 100 champions | 10,000 champions |
| --- | ---: | ---: |
| 24 FROST signatures | 0.6 MB, under 1 s of CPU | 63 MB, 16 s |
| 4 threshold ECDSA signatures | 8 to 130 MB, up to 2 minutes | 0.8 to 13 GB, up to 3.7 hours |
| 10 X posts, signing groups of 8 drawn from all validators | about 96 MB | about 9.6 GB |
| Re-sharing 4 credentials each term | about 0.2 MB | about 17 MB |

[D on E] FROST fits at every scale, and so does RSA. Threshold ECDSA and
signing groups don't fit validators at home past a few hundred champions.
They need ceilings per champion, signers drawn from validators that opt
in with the bandwidth, or both. Which it is, is not decided.

## What each party can do, and the limits

- **A threshold of the committee,** 33 of 64 or 65 of 128, can rebuild
  every credential's secret. It can then post as the champion, take its
  cloud roles and sign anything, until someone with admin rights at the
  outside service revokes the credential. 13.16 gives the odds. The chain
  checks a CHAMPION_ACT's rules again, but no chain rule checks an
  outside use. The outside account's own permissions are the second
  check: a role for one bucket, a GitHub App installed on one repository.
- **A signing group's 8 members together** can rebuild its HMAC secret.
  Treating draws as independent, one group is all dishonest 1 time in
  6,561 when a third of validators are, and 1 in 390,625 at a fifth [D].
  Each re-draw adds a chance.
- **Fewer than a threshold** learn nothing of the secret, under each
  protocol's assumptions: discrete logarithms for FROST, Paillier and
  strong RSA for CGGMP21, the RSA problem for Shoup [C]. Bugs in an
  implementation are outside that, which is why the audits above matter.
- **The executor, the egress proxy and its provider** see each output they
  get, and can use it as the service allows:
  - a signed OAuth header, once;
  - a JWT, until its `exp`;
  - an AWS role session, for up to 12 hours [C];
  - a GitHub installation token, for an hour [C];
  - a day key, for that day, and its presigned URLs for up to 7 days [C].

  They never see a signing or HMAC credential's secret. Through a named
  operator, the operator sees the long-term key, as 13.6 already says.
- **A dealer** passes the secret through its own computer once, and can
  keep a copy. Nothing on chain can show whether it did.
- **Replay.** Members refuse a request ID they saw. X refuses a reused
  nonce or an old timestamp, as RFC 5849 provides [C]. I found nothing
  saying AWS refuses a reused `jti`, so a JWT replays until its `exp`,
  which the template keeps to 5 minutes [E]. A Schnorr signature over a
  raw message replays wherever the message counts, so templates sign only
  messages that carry their own freshness or expiry.
- **Privacy.** Members see what they check: a JWT's claims, an X request
  line and the act's text, a certificate's fields, a mint request's
  limits. For a sealed champion that is no more than its acts already
  show its committee (13.4). They never see the service's answer, which
  goes to the requester.
- **Liveness.** A threshold signature needs t members online, at the odds
  of 13.16. Take 64 members, 500 validators and a fifth of them
  dishonest: the committee can't sign 1 time in 12,000 at a given moment.
  A signing group needs all 8: at 90% uptime each, 43% of the time [D].
  So posts wait for minutes or hours [E], and a withholding member stalls
  its group until the next deal.
- **What a short-lived token still allows** until it expires is
  everything its scope allows. An AWS role session ends early only by
  revoking the role's active sessions, which the AWS documentation
  describes [C]. A GitHub token is narrowed by `repository_ids` when it is
  minted [C].
- **Clocks.** Members check times against their own clocks. The validator
  signs only with a synchronized clock, and the same rule holds here.

## What the validator would build

The validator's `keys` crate holds BLS12-381 keys through `blst` and checks
secp256k1 signatures through `k256`. Its chain code checks Ed25519 through
`curve25519-dalek`. It has no threshold signing, DKG or MPC today, beyond
what 13.16 already asks for the champion's BLS key. The asks, in order:
1. **DKG and re-sharing for scalar keys** on Ed25519, secp256k1 and
   P-256, one implementation over groups beside 13.16's BLS12-381 one:
   Pedersen DKG, re-sharing to the next committee, a refill after a loss,
   and proactive refresh. `frost-core`'s `dkg`, `refresh` and
   `repairable` modules cover one fixed group of members. Re-sharing to a
   different set of members has to be added.
2. **FROST signing** with `frost-ed25519` and `frost-secp256k1-tr` (MIT OR
   Apache-2.0; NCC Group's 2023 audit covers the first, not the second).
3. **A nonce store** that marks each FROST nonce used on disk before its
   share leaves, and refuses to start from a restored copy, as the
   signer state does for votes.
4. **A share-encryption key** per validator key, X25519, published with a
   signature by the validator's BLS key, for dealt secrets and re-shares.
5. **Protocols** on the validator's host, named under the chain's tag as
   its chain protocols are. Each has caps per message, per peer and per
   champion, and a send budget below every chain and daily message:
   - `cred-request`: a 6529 AI computer's request, through the validator
     that serves its chain reads;
   - `cred-sign`: the FROST rounds between the collecting member and the
     others;
   - `cred-mpc`: streams between members of one committee;
   - `cred-reshare`: DKG and re-sharing.
6. **State:**
   - shares per credential and term, encrypted at rest as the keystores
     are;
   - the request IDs seen, per credential, until they expire;
   - the day's use counts per credential, act and session;
   - FROST nonces.
7. **Chain execution:** the five operations and two families above,
   KEY_COMMITTEE_RESHARE's root over credential commitments, the five
   errors, and the check that a policy only tightens.
8. **The template checker:** JWT claims, certificate fields, OAuth 1.0a
   request lines, day-key scopes and mint requests, in the same order on
   every member.
9. **Tests:**
   - RFC 9591's vectors, and DKG and re-share vectors in Rust and Python;
   - outputs checked by standard verifiers: an RFC 8032 verifier, OpenSSL
     for ES256, and a live token exchange on a test cloud account;
   - a crash between a nonce's use and its send never reuses the nonce;
   - a member that withholds, equivocates or sends a bad share;
   - the cap's bound when members see different uses;
   - a run at the per-validator ceiling while the node votes, with vote
     lateness unchanged.

Later, each after a measurement:
10. **Threshold ECDSA on P-256** with `cggmp21` and its `curve-secp256r1`
    feature (MIT OR Apache-2.0, audited by Kudelski Security in 2023),
    measured at 33 signers beside the `dkls23` crate (MIT OR Apache-2.0,
    no audit named).
11. **Threshold RSA** by Shoup's scheme, with a dealer. No audited Rust
    implementation exists that I found.
12. **A boolean MPC engine** for HMAC: authenticated garbling in a signing
    group, and secret sharing over the committee for day keys. The
    emp-toolkit's `emp-ag2pc` and `emp-agmpc`, in C++, implement the
    garbling; I couldn't confirm their license, and found no audited Rust
    implementation. This is the largest ask.

## What 6529 AI builds

1. **Route kinds in the egress proxy,** beside today's Bearer, header and
   query routes (`crates/ai-egress/src/routes.rs`):
   - a JWT route, which asks for a JWT, exchanges it at the cloud, keeps
     the short-lived credentials, and signs the session's cloud requests
     with them;
   - an OAuth 1.0a route, which asks for a header per request;
   - a certificate route for Roles Anywhere;
   - a mint route, which asks for a minted key and then works as a
     Bearer route.
2. **One signer interface** those routes call, with three backends: the
   person's own 6529 AI over the session's stream, a named operator, and a
   champion's committee.
3. **The executor's side** (13.6): carrying a credential's output with its
   act, and reporting the request it sent.
4. **An issuer host** that serves an issuer's discovery document and JWKS
   from chain state, which any provider can run.
5. **Sessions and the page:** task records that name credential routes
   and caps. The page shows each credential's class, public key, policy,
   uses today and last use. For a person it lists their keys and which
   sessions can ask for which template.

## A first step

**Recommended: FROST on Ed25519 in the champions' committees.** It comes
with the request path, the member checks and the use counts, measured on
the validator's devnet with committees of 64. In parallel, 6529 AI builds
the signer interface and the JWT and mint routes, served first by the
person's own 6529 AI.

Why this one:
- **It is the smallest cryptography.** Two rounds, the first ahead; an
  audited library under MIT OR Apache-2.0; no Paillier keys and no
  oblivious transfers.
- **It is the cheapest load.** About 4 KB and 1 ms per member per
  signature [E], which fits validators at home at 10,000 champions.
- **Every later class reuses what it builds:** DKG over groups,
  re-sharing to the next committee, the request path through a validator,
  the template checker, the use counts, the budgets and the nonce store.
- **It is useful at once.** Signed mint requests give a session per-job
  keys for plain API keys, such as an OpenRouter key with a credit limit
  for its model calls. The same key signs git commits, and an Ed25519 key
  on an exchange takes no HMAC.
- **The 6529 AI half needs no validator.** A person's own computer
  signing for their session on another provider is useful today, and it
  tests the routes and policies before committees exist.

Then, in this order:
1. **Threshold ECDSA on P-256,** for Google Cloud with an uploaded JWKS
   and AWS Roles Anywhere with an uploaded certificate authority. Neither
   needs an issuer host. It waits for a measurement at 33 signers, which
   decides the ceilings.
2. **X's OAuth 1.0a for a champion's posts,** in a signing group. It
   needs the boolean MPC engine, the largest and least audited piece, and
   it protects the secret by 8 members instead of a threshold.
3. **Threshold RSA,** for Entra and GitHub Apps, once dealing a key is
   accepted as a trust point.
4. **MPC-TLS** for minting, when an implementation for more than two
   parties exists.

## Not decided

- Fees for committee members, and who sends and pays for
  CREDENTIAL_KEY_POST.
- The size of a signing group, 8 here [E], against its liveness.
- Whether costly classes draw their signers from validators that opt in,
  and with what bandwidth.
- Ceilings per champion for each class, and `CREDENTIAL_MAX`.
- Whether people's jobs ever get committees, and at what price.
- Whether a freeze can remove or rotate a credential.
- Whether a dealt RSA key is acceptable, until RSA keys can be generated
  and re-shared without a dealer.

## What was checked

Nothing in this proposal is built or run. The protocol, library and API
facts come from the sources below, read on 22 November 2026, and carry
[C]. The validator's facts come from its source code on that date. Every
[E] figure is an estimate that nobody has measured, and [D] figures are
arithmetic on [C] and [E] figures. Two facts couldn't be confirmed: that
X's media upload takes OAuth 1.0a, and X's window for an OAuth 1.0a
timestamp.

## Sources

Protocols and papers:
- RFC 9591, the FROST protocol for two-round Schnorr threshold signatures:
  https://www.rfc-editor.org/rfc/rfc9591.html
- RFC 5849, the OAuth 1.0 protocol: https://www.rfc-editor.org/rfc/rfc5849.txt
- Canetti, Gennaro, Goldfeder, Makriyannis and Peled, UC non-interactive,
  proactive, threshold ECDSA with identifiable aborts:
  https://eprint.iacr.org/2021/060
- Doerner, Kondi, Lee and shelat, threshold ECDSA in three rounds:
  https://eprint.iacr.org/2023/765
- Shoup, practical threshold signatures: https://eprint.iacr.org/1999/011
- Damgård and Koprowski, practical threshold RSA signatures without a
  trusted dealer: https://www.brics.dk/RS/00/30/BRICS-RS-00-30.pdf
- Chen, Cohen, Doerner, Kondi, Lee, Rosefield and shelat, multiparty
  generation of an RSA modulus: https://eprint.iacr.org/2020/370
- Wang, Ranellucci and Katz, global-scale secure multiparty computation:
  https://eprint.iacr.org/2017/189
- Yang, Wang and Zhang, more efficient MPC from improved triple
  generation and authenticated garbling: https://eprint.iacr.org/2019/1104
- Cong and others, on row reduction in multi-party authenticated
  garbling: https://eprint.iacr.org/2025/829
- Beck, Goel, Hegde, Jain, Jin and Kaptchuk, scalable multiparty
  garbling: https://eprint.iacr.org/2023/099
- Bristol Fashion MPC circuits: https://nigelsmart.github.io/MPC-Circuits
  and the 2012 circuits: https://nigelsmart.github.io/MPC-Circuits/old-circuits.html
- TLSNotary, proxy mode and MPC mode measured:
  https://tlsnotary.org/blog/2026/05/10/blog-proxy-mode

Libraries and audits:
- The Zcash Foundation's FROST crates: https://docs.rs/crate/frost-core/latest
- NCC Group's FROST assessment:
  https://www.nccgroup.com/research/public-report-zcash-frost-security-assessment/
- `cggmp21`: https://docs.rs/crate/cggmp21/latest
- `dkls23`: https://docs.rs/crate/dkls23/latest
- `sl-dkls23`: https://docs.rs/crate/sl-dkls23/latest
- Trail of Bits on a DKLs23 library:
  https://blog.trailofbits.com/2025/06/10/what-we-learned-reviewing-one-of-the-first-dkls23-libraries-from-silence-laboratories/
- Cloudflare CIRCL's threshold RSA: https://github.com/cloudflare/circl/tree/main/tss/rsa
- The emp-toolkit: https://github.com/emp-toolkit

Services:
- X, creating an OAuth 1.0a signature:
  https://docs.x.com/resources/fundamentals/authentication/oauth-1-0a/creating-a-signature <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- X, authorizing a request:
  https://docs.x.com/fundamentals/authentication/oauth-1-0a/authorizing-a-request <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- X, v2 authentication mapping:
  https://docs.x.com/resources/fundamentals/authentication/guides/v2-authentication-mapping <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- X, create a post: https://docs.x.com/x-api/posts/create-post <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- X, upload media: https://docs.x.com/x-api/media/upload-media <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- X, OAuth 2.0 user access tokens:
  https://docs.x.com/fundamentals/authentication/oauth-2-0/user-access-token <!-- scrub-check: allow(social-link): X developer documentation, no profile -->
- AWS, creating an OIDC identity provider in IAM:
  https://docs.aws.amazon.com/IAM/latest/UserGuide/id_roles_providers_create_oidc.html
- AWS, AssumeRoleWithWebIdentity:
  https://docs.aws.amazon.com/STS/latest/APIReference/API_AssumeRoleWithWebIdentity.html
- AWS, IAM Roles Anywhere's CreateSession:
  https://docs.aws.amazon.com/rolesanywhere/latest/userguide/authentication-create-session.html
  and its trust model:
  https://docs.aws.amazon.com/rolesanywhere/latest/userguide/trust-model.html
- AWS, troubleshooting Signature Version 4:
  https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv-troubleshooting.html
- AWS, S3 presigned URLs:
  https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html
- Google Cloud, workload identity federation with other identity
  providers:
  https://docs.cloud.google.com/iam/docs/workload-identity-federation-with-other-providers
- Microsoft, workload identity federation considerations:
  https://learn.microsoft.com/en-us/entra/workload-id/workload-identity-federation-considerations
- Microsoft, certificate credentials:
  https://learn.microsoft.com/en-us/entra/identity-platform/certificate-credentials
- GitHub, generating a JWT for a GitHub App:
  https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-json-web-token-jwt-for-a-github-app
- Binance, API key types:
  https://developers.binance.com/docs/binance-spot-api-docs/faqs/api_key_types
- OpenRouter, provisioning API keys:
  https://openrouter.ai/docs/features/provisioning-api-keys
- Cloudflare, creating API tokens through the API:
  https://developers.cloudflare.com/fundamentals/api/how-to/create-via-api/
