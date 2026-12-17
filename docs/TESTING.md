# Testing 6529 AI

Every test suite and check in the repository is in the table, with what
it runs on and its command. The Rust tests need the build in
[BUILDING.md](BUILDING.md).

| Suite | Runs on | Command |
| --- | --- | --- |
| Rust unit and integration tests | Any system; some tests are Unix or Linux only | `cargo test --locked` |
| Ignored Rust tests | The machine, Kubo, or Linux as root, as each needs | `cargo test -p CRATE -- --ignored NAME` |
| The chat page's JavaScript tests | Node | `node --test "crates/ai-web/js-tests/*.test.js"` |
| The chat page's type check | Node and npm, which fetch TypeScript 6.0.3 | `npx -y -p typescript@6.0.3 tsc -p crates/ai-web/tsconfig.json` |
| Formatting and lints | Any system | `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| API docs | Any system | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked` |
| Shell scripts parse | bash | `bash -n FILE` for each script under `deploy/` |
| The AWS smoke test | An AWS instance set up by bootstrap.sh | `sudo /opt/6529-ai-repo/deploy/aws/smoke-test.sh` |
| The benchmark | A computer with 6529 AI running and a registry its config names | `6529-ai-cli bench --audio jfk.wav` |
| Sleeping sessions through the API | Linux as root, with KVM, Firecracker and a guest built by deploy/guest/build.sh; `BEFORE=` an older build to test an update | `sudo BIN=... FIRECRACKER=... KERNEL=... IMAGE=... deploy/aws/sleep-test.sh` |
| Sessions from container images through the API | Linux as root, with KVM, runsc, Firecracker, the Linux guest, e2fsprogs, jq, curl and the internet; `HELPER=1` through the sandbox helper | `sudo BIN=... RUNSC=... FIRECRACKER=... KERNEL=... IMAGE=... IMAGES=... deploy/aws/oci-test.sh` |
| GPU sessions through the API | Linux as root, with an NVIDIA GPU whose driver runsc supports, runsc, and the test images unpacked | `sudo BIN=... RUNSC=... IMAGES=... deploy/aws/gpu-test.sh` |
| PyTorch models through the API | Linux as root, with gVisor's runsc, mmdebstrap, jq and curl | `sudo BIN=... RUNSC=... deploy/aws/pytorch-test.sh` |
| The content check | Any system with Python 3.10 or later | `python -I scripts/scrub_check.py --strict` |
| The writing check and its tests | Any system with Python 3.10 or later | `python -I scripts/check_writing.py FILE...` and `python -I -m unittest discover -s scripts -p "test_*.py"` |
| The link check | Any system with Python 3.10 and Git | `python -I scripts/check_links.py` |
| The pin check | Any system with Python 3.10 or later | `python -I scripts/check_pins.py CACHE_DIR` |
| The release list's self-test | Any system with Python 3; OpenSSL 3.5 or later for the co-signature's cases | `python -I deploy/release/release.py self-test` |
| The icons match the glyph | Any system with Python 3 | `python -I deploy/release/icons/make_icons.py --check` |
| An installed package's test | The computer it is installed on, with a gateway that serves the registry | `deploy/release/test-install.sh DATA_DIR`, or `test-install.ps1` on Windows |
| The macOS app's test | A Mac with the app in `/Applications`, its person logged in at the screen | `deploy/release/test-macos-app.sh [alone\|validator]` |
| A Mac session's sleep through the app | macOS 14 or later, the app set up, its person at an unlocked screen, jq | `deploy/release/test-macos-sleep.sh` |
| Supply chain | cargo-deny 0.20.2 | `cargo deny --locked check` |

CI, in `.github/workflows/ci.yml`, runs on GitHub's hosted runners on
every push to `main` and every pull request, and reads no secret:

- On Linux, Windows and macOS: clippy and the Rust tests.
- On Linux: the format check, the API docs, the JavaScript tests and the
  type check.
- Docs and tools, on Linux: the content check with `--self-test` and
  without `--strict`, the link check, and the shell scripts' parse. Also
  the release list's self-test, the icons' check, the writing check's
  tests, and the writing check with `--strict` for the rules that are
  never right here.
- A release build from an empty cargo home, which runs `--version` on
  both programs and `6529-ai-cli probe`. It fails when `Cargo.lock`
  names a git dependency.
- `cargo deny`.

The Writing workflow, `.github/workflows/writing.yml`, runs on every
pull request: 6529 Writer's check on the lines it changes.

The nightly workflow, `.github/workflows/nightly.yml`, runs at 03:41
UTC and on a pull request that changes it. It runs
`gvisor_session_end_to_end` as root, with runsc from
`scripts/fetch_pin.py`, the three Kubo tests with the pinned Kubo, the
Tor test, run a second time when the first fails, and
`probe_this_machine`. The Firecracker, Mac and Windows
backend tests, the sleep tests, the AWS smoke test, the GPU test and the
pin check run only by hand. Run the checks yourself before a commit too. On Linux and
macOS, `python3` takes the place of `python`.

## The Rust tests

On Windows, a few tests run Unix tools such as `true`, as the guest's
commands would: put Git for Windows' `usr\bin` folder on PATH first, as
GitHub's Windows runners have it. Without it they fail with "program not
found". From the repository's root:

```bash
cargo test --locked
```

On Windows Server 2025 with Rust 1.96.0 every test passes, and the ones
marked ignored are reported as ignored. `cargo test -p ai-api` runs one
crate's tests. One unit test in `ai-service` runs `release.py config`
for each release target and parses the two configs it writes, so
`cargo test` needs Python 3 on the PATH, as `python3` or `python`.

Each crate's unit tests sit beside its code. Some of them check what a
new release of a library changes:

- Tars whose entries carry pax headers, one before a GNU long name, go
  through `ai-host`'s checkpoint check, restore and stream restore, and
  through `ai-api`'s guest unpack. Each must read exactly the entries
  the tar holds.
- Known-answer tests, with answers from Python's hashlib, pin each
  SHA-256 that `ai-host`, `ai-releases`, `ai-cli`, `ai-service`,
  `ai-egress`, `ai-net` and `ai-storage` keep or compare.
- `ai-service`'s config tests check that a config naming a registry
  index an earlier release shipped reads this release's index. One fails
  when `pins/registry/index.json` changes until its CID joins the list.

The integration tests are:

- `crates/ai-api/tests/api.rs`: the API against fake engines, a small
  HTTP server that answers like llama-server, whisper-server, sd-server
  and an OpenAI-compatible upstream. It checks routing and streaming,
  keys, the Host check, the identity check and the gateway, and that a
  client's key never reaches an engine or an upstream. Its fake
  llama-server answers `/props` and `/tts`, so a speech request is
  spoken in two pieces with the engine's key and voice, and joined with
  its pause. It checks the speech route's refusals with their words, and
  an upstream's speech under its own model name.
- `crates/ai-api/tests/metrics.rs`: `GET /metrics` against a stand-in
  for llama-server that streams a chat in three chunks 30 ms apart. The
  route answers HTTP 404 until metrics are on, and on a gateway always.
  It answers HTTP 401 without a key, HTTP 403 to a key without the
  `metrics` scope and to another origin, and the text to the owner token
  and a metrics key. A metrics key made with no model gets HTTP 403 for a
  chat. The test then sends a streamed chat, and a request for a model
  the service doesn't serve. The text counts the chat by route, model
  and status, with its time to first token, tokens a second and
  duration, and the error by its code with an empty model. Neither the
  prompt, the reply, the made-up model name nor the owner token appears
  in it. A vLLM engine's chat is counted the same way, and the text names
  the engines `vllm` and `pytorch` as it names `llama-cpp`.
- `crates/ai-api/tests/gpu_fault.rs`: an image model whose GPU runs out
  of memory. A stand-in for sd-server, run by the supervisor as the real
  one is, prints the lines sd-server printed on a tester's Mac and
  answers HTTP 500. The request gets HTTP 503 with `out_of_memory` and
  the page's words, the engine's status gives them while it restarts,
  and after the restart the next image works. When the stand-in prints
  the lines an M1 printed as it decoded an image and then answers HTTP
  200 with a picture, as sd-server did, the request gets the same HTTP
  503 and no picture. An engine's HTTP 500 with no such line passes
  through as it came.
- `crates/ai-api/tests/loras.rs`: LoRAs through the API on loopback,
  with a stand-in sd-server. A LoRA is added, listed, renamed and
  deleted, and its family is read from its tensors over metadata that
  names another. A PyTorch checkpoint, a header that isn't JSON, a file
  cut short and a model with no LoRA tensor are refused, and nothing of
  them is kept. A body over 1 GiB, one with no `Content-Length`, a name
  too long, an unknown family and a full disk reserve are refused, and
  so are app keys and the gateway. An image request carries its LoRA to
  the engine as a block with the file's absolute path and strength,
  without `x6529`. Another family's LoRA, a strength out of range, an
  unknown or deleted LoRA, the gateway and a prompt that names a file
  are refused before the engine. `network_routes.rs` also checks that a
  LoRA for a network model is refused before it leaves, and that a
  provider refuses a prompt that names a file.
- `crates/ai-api/tests/tools.rs`: the chat page's tools through the
  management API, against stand-in sites on loopback over plain HTTP and
  HTTPS. Each tool starts off, and the choice outlasts a restart. An app
  key gets HTTP 403 on the routes, and a gateway hides them. With the
  proxy's usual rules a page on loopback is refused and the refusal
  recorded. Let through, a page comes back as text, quoted and tagged
  with its source, in parts when long and cut at 2 MiB, and each
  request is recorded with its path. Types the reader doesn't read, an
  HTTP error and a page slower than 30 seconds fail with their reasons.
  A picked folder is listed, read, written and deleted in. Each of
  these is refused: a path with `..`, an absolute path, a device name, a
  link out of the folder, a write over 1 MiB, and the data folder as the
  chat's folder. Against a stand-in sandbox, code runs in one session
  per chat with its code on standard input. The session reaches only the
  hosts Settings lists, a long output keeps its two ends, and an idle
  session stops by itself. Against a stand-in search API, a search key
  is kept, used in each provider's shape and removed, and no reply or
  record holds it.
- `crates/ai-api/tests/mcp.rs`: MCP over HTTP on loopback. `/mcp` is off
  until turned on, and opens only to a live app key with the `mcp`
  scope. No key gets HTTP 401 with `WWW-Authenticate`. The owner token,
  a key without the scope, another site's Origin and a gateway are
  refused. A 2025 client initializes with no session, lists only the
  tools that are on, and reads a stand-in page quoted between markers,
  as JSON and as a stream. A 2026-07-28 client discovers the server, and
  a header that disagrees with the body, an unknown version and a batch
  each get HTTP 400 with their JSON-RPC error. In a shared folder a read
  asks nobody, and a write waits for the person. The person sees it, and
  allows it or refuses it. A call answered too late runs when it comes
  again, and a tool allowed from then on skips the question for that key
  alone. A stream carries a progress notification while the call waits.
  Code runs in the key's own session on a stand-in sandbox after the
  person's yes. `ask_model` is offered once turned on, only for the
  models a key lists, and asks a stand-in company with the caller's key.
  The client adds a stand-in 2025 server, which gives a session and
  answers calls as a stream, and a 2026-07-28 one. A wrong token, a plain
  `http://` address elsewhere and a name its tools would share are
  refused, and tools with bad names are left out. The token never comes
  back to the page or into the list. A call to a tool that is off or not
  listed is refused. The command line's bridge carries a stdio client's
  lines, 2025 and 2026-07-28, and answers a bad key with a JSON-RPC
  error.
- `crates/ai-mcp`: JSON-RPC parsing and errors, the server's checks of a
  POST for each version, and Server-Sent Events across chunks. The
  client meets stand-in servers that run as commands: this test program
  started again, as a 2025 server that refuses `server/discover` and
  pings the client mid-call, and as a 2026-07-28 one. A server that ends
  says what it wrote to standard error, and a silent call times out with
  the connection still usable.
- `crates/ai-service/tests/deb_folders.rs`, on Linux and macOS: the
  install's `folders.sh` makes `/var/lib/6529-ai-folders` for its group,
  setgid and 2770, and puts `ai6529` in the group. A default ACL gives
  the group read and write on what is made there. It adds the user who
  ran `sudo`, unless that is root, a member already or unknown, and
  nobody joins the group `ai6529`. Purge deletes the folder and the group when
  the folder is empty, keeps both and says so when it holds files, and
  leaves them to the other package when it is installed.
- `crates/ai-api/tests/upstreams.rs` also sends tools to a stand-in
  Anthropic, which answers with a thinking block and a `tool_use`, and
  checks that the next request carries that reply back whole with the
  call's `tool_result`. An OpenAI-shaped company gets tools and tool
  messages as sent, and its streamed tool calls come back unchanged.
  No real search API key or Anthropic key is available to the project's
  tests, so web search and Anthropic's tool calls are tested against
  these stand-ins only.

An end-to-end test of Tools in Chat ran on AWS. On a c7i.8xlarge under
Ubuntu 24.04, with `qwen3-4b` on the CPU, headless Chromium driven by
Playwright used the page, and a Node.js script drove the page's own
`tools.js` loop against this build's service. On an EC2 Mac and on
Windows Server 2025, a Python script drove the tools' routes with no
model. docs/install/tools.md gives the results under "How it was
tested".
- `crates/ai-api/tests/upstreams.rs`: closed models added in Settings,
  against a stand-in company on loopback that answers as OpenAI's API and
  as Anthropic's, with made-up keys. A key is kept only after one request
  for the company's model list accepts it. Its file is 0600 on Unix, and
  on Windows its ACL has no Users, Everyone or Authenticated Users entry. The choices outlast a restart. Chat streams through, and
  Anthropic's API gets its own shape and answers in OpenAI's. App keys
  reach only the models they name, a removed company's models disappear,
  and a company that fails, refuses the key or doesn't answer gives a
  clear error. A logger takes every log line from every crate at every
  level, and no line and no reply holds a key or its last 4 characters.
  The gateway never lists or serves these models, and the engines, which
  the network offers from, never hold them. The daily read runs on a
  schedule of milliseconds: it comes after the start and again a "day"
  later. It counts the models the company added, marks a chosen one it
  dropped, and changes no choice. Opening Choose models clears the count,
  and the marks outlast a restart. A refused key shows in the key's
  state, and a dropped connection changes nothing in memory or on disk.
- `crates/ai-api/tests/account.rs`: the page's sign-in and the account
  routes over HTTP on loopback. A link works once, and the session it
  gives, sent in `Authorization: Session`, stands in for the owner
  token. A cookie never signs in, and a token is taken only from the
  page's own origin. A link from another site is never tried. A change
  with the session needs the CSRF token and the page's Origin. The
  gateway has no sign-in. An authorization is drafted, signed by
  EIP-712's example signer, whose secret `keccak256("cow")` is public,
  and kept; a signature by another test key is refused. A draft made for
  one network can't be signed once the config names another. There the
  authorization shows as for another network and links nothing, until
  one is signed for it. A file from before authorizations named a
  network shows the same way. `GET /ai/v1/session` says whether the page
  shows the network, and the network's and the account's routes answer
  either way. The network's settings and providers routes, against a
  stand-in for the service's switch, answer 503 before the service gives
  the page one. An app key, even one that may use sessions, gets 403 on
  each, and so does the page's session without its CSRF token, and
  nothing reaches the switch. With the token, a provider is added and
  removed, the settings change, a bad body gets 400, an unknown key 404,
  a transport the switch refuses 409, and 65 accounts 400.
- `crates/ai-keys/tests/vectors.rs`: one account's authorization of two
  serving keys on each of two networks, from fixed test keys, with its
  hashes, proofs and signature, in
  `crates/ai-keys/tests/vectors/authorization.json`. The same keys and
  account give each network its own digest and proofs, and neither
  network's signature or proofs count on the other. The page's Node
  tests read the same file. `AI_KEYS_WRITE_VECTORS=1` writes it again.
- `crates/ai-pay/tests/vectors.rs`: the two vouchers and the channel
  close of the chain's part A test vectors, copied into
  `crates/ai-pay/tests/part-a-offchain.json` with the commit they come
  from. Each digest is rebuilt from its fields. The Ed25519 voucher
  key's signatures match byte for byte, and the secp256k1 signatures
  recover to their addresses, on that network only.
- `crates/ai-pay/tests/stream.rs`: a payer and a provider over one
  channel. A stream runs to its end on vouchers sent as tokens arrive.
  A payer that stops paying gets the credit window's 256 tokens and no
  more, and the deposit bounds every voucher. Tokens that arrive in a
  batch get one voucher that catches up. The payer refuses a receipt
  whose charge, total, output count, prices or chain is wrong, or that
  charges more input than the request can hold.
  The provider refuses a voucher signed again, by another key, for
  another network, with a wrong increase, over the deposit, or dated a
  day ahead. It also refuses one from a key removed or revoked by its
  time.
- `crates/ai-receipts/tests/vectors.rs`: five receipts and one hourly
  leaf from the chain's part B test vectors, copied into
  `crates/ai-receipts/tests/part-b-offchain.json` with the commit they
  come from. Each one's encoding, digest, tree leaf and Ed25519
  signature is rebuilt byte for byte from its fields and part B's test
  keys, and the leaf's root from its four receipts. The crate's unit
  tests cover the hour book: indexes that survive a stop, a line cut off
  mid-write, a lost hour, and the late receipt that takes the next hour.
  They test the hour book's paths, from the tree file or rebuilt from the
  receipts, and every path of trees of 1 to 40 leaves. They also cover the held receipts' checks:
  included, missing, two leaves for one hour, a leaf from another key,
  and no answer for 48 hours. A key at two places of its account's
  authorization signs a leaf at each for one hour without a conflict.
  Receipts past the keep go while the store runs, and from its file. A
  receipt the file can't take isn't kept. A conflict keeps its second leaf, and the
  first leaf stays the one to match, through a rewrite and a restart.
- `crates/ai-chain/tests/vectors.rs`: transactions and records of
  module 0x10 from the proposals' test vectors, copied into
  `crates/ai-chain/tests/first-cut.json` (PROVIDER_REGISTER,
  PROVIDER_UPDATE and SERVING_GRANT in both forms) and
  `crates/ai-chain/tests/part-a-models.json` (MODEL_REGISTER and
  MODEL_WITHDRAW), each with the commit it comes from. For 63
  transactions it rebuilds the header's and the body's canonical
  encoding, the type string, both EIP-712 hashes, the txId, the signed
  bytes and their size from the fields. Where a vector's signature
  recovers to its signer, signing the txId with the signer's test secret
  gives it again, byte for byte. Each transaction's unsigned bytes parse
  back into it. Every record a vector writes decodes into its fields and
  encodes back, its state key is rebuilt from its key, and each model
  entry's fields hash to its `modelId`. Every admitted model body passes
  the client's own checks.
- `crates/ai-chain/tests/api.rs`: the chain API client and the reader
  against a stand-in API over HTTP on loopback, which serves the
  vectors' final state as a validator's `/v1/state` does. The reader
  lists the three providers newest first, with every key record, and the
  five model entries, each hashing to its ID. It reads one provider by
  its account, and finds none for an account with no record. An API
  that names another network is refused. A draft whose bytes are the
  client's own encoding is taken, signed and submitted. A draft with one
  byte changed, one whose txId isn't its bytes', and one whose `maxFee`
  passes the limit are each refused before any wallet sees them.
- `crates/ai-chain`'s unit tests: the canonical encoding refuses a
  short or long `bytes`, a bad option tag, a set whose items don't rise
  and bytes left over. They also cover a record of another family, a
  serving key's times, the five contact forms and their refusals, the
  record and grant bodies the client drafts from a record, and
  `filesRoot`'s order and count.
- `crates/ai-api/src/chain.rs`'s unit tests: the providers list takes
  ACTIVE records with a key active at the block's time. It takes each
  address once, for the oldest record, and nobody from a read more than
  `max_lag` old. After a failed read it keeps the last list and says
  why.
  `crates/ai-service/src/chain.rs`'s check `[chain]`: off unless
  enabled, the API's URL HTTPS or plain HTTP to loopback, each field's
  range, and amounts with 18 decimals.
- `crates/ai-api/tests/offers.rs`: the offers' management routes against
  stand-ins: a Kubo RPC API served from a map of blocks, a sandbox backend
  that records its calls, and the real egress proxy on loopback. A
  stand-in switch records each offer turned on or off. A session with
  `record_tls` on a backend named gvisor gets the proxy's authority, and
  one on another backend is refused. A session asking for a GPU is
  refused while no offer gives one. Once the VM offer gives its own
  sessions one, the first gets it and the second gets HTTP 429. A
  session with a GPU can't sleep, and its GPU is free when it stops. A
  start on a backend other than gVisor is refused, and frees the GPU it
  was granted.
- `crates/ai-api/tests/oci_pull.rs`: container image pulls from a
  stand-in registry on loopback, which answers with a `Bearer` challenge
  and serves an index for two processors and two layers, the second with
  a whiteout. On every system, a reference with a tag is refused before
  any request. On Linux, the pull's proxy refuses the registry under its
  default rules, and a changed manifest, a changed layer and a layer cut
  short each fail the pull with nothing made. Then a pull makes the
  image, a second one fetches nothing, the list shows the digest, and a
  session named by the container image alone boots it, once pulled and
  once pulled at its start. On a Mac and Windows the pull is refused
  before any request.
- `crates/ai-api/tests/suspend.rs`: checkpoints, suspend and resume
  against stand-ins. A Kubo RPC stand-in adds, pins and returns files
  from a map of blocks. A backend keeps each workspace in a folder and
  packs and unpacks it with `ai-host`'s own tar code. A checkpoint goes
  to IPFS encrypted, with its CID, or stays local with the reason when
  IPFS is off or full. What goes to Kubo holds neither the workspace's
  text nor the tar's SHA-256, and opens with the checkpoint's key and
  no other. A suspend frees the sandbox and keeps a record. A session
  resumes from a CID on a second host with the same owner's key, and on
  its own, with the records linked. A host with another owner's key
  restores it only with `restoreFrom.key`. A wrong SHA-256, and a tar
  with `../` in a path, are refused before a sandbox is made. No
  sandbox runs in it.
- `crates/ai-api/tests/sessions_local.rs`: sessions through this
  computer's own API, against a backend that records its calls and the
  real egress proxy on loopback. A session starts with an empty list and
  reaches no host; its lists change while it runs, and a bad pattern or
  an unknown field is refused. A session started while internet access
  was off gets it when its list changes, and every session gets it again
  when the proxy starts. Credential routes are given at the start and
  changed later, an unknown one is refused, and a route removed leaves
  the session. An app key with `sessions` lists, runs and suspends only
  its own sessions, and gets HTTP 404 for any other. It is refused routes
  and the rest of the management API, and a key without the scope gets
  HTTP 403. A time limit out of range is refused, and one that
  runs out suspends the session with the reason, once. The images are
  listed with their digests.
- `crates/ai-api/tests/registry.rs`: the registry's routes against a
  stand-in IPFS gateway and a stand-in Kubo RPC API, each serving blocks
  from a map. The list filters by output, kind and whether a model is
  served. A model fetches through a gateway after another one fails, and
  through Kubo, which breaks off a stream that then resumes at its
  offset, and pins each file. A fetch that starts while Kubo's API still
  fails waits for it, and dials the peers before the first read. A
  failed dial is tried again before the file. When Kubo has no copy of
  a file's root block, the gateways serve it with no read through Kubo.
  A file of the wrong SHA-256 or size, and an index or manifest that
  doesn't hash to its CID, are refused. After a gateway fetch, the Kubo
  stand-in reads each `add` request's body. Each file goes to it first
  with `only-hash`, then as a copy, or with `nocopy` and the file's path
  in `Abspath-Encoded` when `filestore` is on. Both carry
  `max-file-links=174` for the index's profile 2, and the file is then
  pinned for the model. A file whose CID differs from the manifest's is
  hashed and never added, and the status says why. Past the storage
  limit, the gateways serve the files, and none goes into Kubo: a model
  goes in whole or not at all. A fetch dials the Kubo address in the document of a
  network provider that offers IPFS, two computers on loopback, before
  its first read. A model whose license excludes EU, GB and KR, fetched
  on a computer whose `territory` is DE, comes from the gateway with no
  read, add or pin through Kubo. A pin an earlier run took for it is
  dropped, the model view says why, and `network_license` keeps it off
  the network; with no gateway the fetch fails with the reason. With no
  territory stated it is pinned and offered, with a warning in the model
  view. In the US it is pinned and offered with no note, and a license
  that excludes the US from pinning alone keeps it out of Kubo and on
  the network. A pin of a model whose license excludes the EU goes when
  Kubo starts in RE and, after the reply, when the page sets GP. It
  stays when the page sets CA, and the note goes. Kubo collects garbage
  each time a pin goes. With a territory stated, a pin goes when its
  model's manifest can't be read or the index no longer names it. A
  model whose license names no territories keeps its pin, and its
  manifest isn't read. An add that Kubo holds while the page sets DE
  drops the pin it took. So does a fetch through Kubo whose pin Kubo
  holds then, the manifest's pin included, and its status says why.
  When the territory changes during the first file, Kubo gets no request
  for the second. A gateway supplies it, or the fetch fails without one.
  Startup checks that the repository belongs to the service. A second
  service cannot take it over. A damaged list stops startup. An older
  repository without a list starts only if Kubo reports nothing beyond
  its initial empty directory. The test checks the CID and bytes of
  that directory. Another download can start while collection waits. The
  test with a real Kubo checks both an empty repository and one with
  a pin. Collection waits for a guest download without a registry.
  At startup Kubo drops a pin missing from the list, keeps a listed pin
  and collects unpinned blocks even on a start with no pins to drop.
  The service checks collection on first start, after a supervised
  restart and after turning IPFS off and on again, without a registry.
  The IPFS offer's stop aborts the tasks kept for it. The IPFS section's
  routes follow. Models fetched while IPFS was off go into Kubo by
  reference when it starts. One taken out of IPFS stays out, and so does
  one too big for the limit, whose reason the view gives. The page's
  limit holds at once and never below the pins, announcing is kept for
  the next start, and `ipfs.json` keeps both. A model taken out loses
  its pins and its blocks, comes from the gateway on its next fetch, and
  goes back in when shared again. A model's pin can't be dropped alone,
  and a CID pinned by hand can. Garbage collection waits for a fetch
  under way. With IPFS off, the view reads the pin list on disk. With
  the reason the service gives on a Raspberry Pi 4, that the processor
  can't run the engines, every model shows it as `cannotServe`, and
  serving one answers HTTP 409; stopping and fetching still work.
- `crates/ai-egress/tests/proxy.rs`: the egress proxy against a small
  HTTP site and a TCP echo server on loopback, which stands in for a TLS
  host behind `CONNECT`. A session's records stop at their limit, with
  HTTP 507 and no record for a request, a tunnel or the far end of a
  tunnel after it. Its kept bodies stop at theirs: the body that would
  pass it is answered unkept, and the next request is refused.
- `crates/ai-egress/tests/routes.rs`: credential routes against a local
  HTTPS server on loopback. Its certificate is made at test time with
  rcgen, and the proxy trusts that certificate alone. They check that a
  route adds the secret and drops the session's own, and that no path
  leaves the base URL. A route the session wasn't given, a removed route
  and an address that isn't public are refused. They read every file
  under the records folder, and every answer the session got, for the
  secret.
- `crates/ai-egress/tests/tls_recording.rs`: TLS recording against local
  HTTPS servers whose certificates rcgen makes at test time, with a
  client that trusts only the session's certificate authority. HTTPS
  requests are recorded with their bodies, and a credential route serves
  HTTPS to its host. A client that pins the site's certificate, a site
  that wants a client certificate, and a client that offers HTTP/2 only
  are refused or tunneled as the policy says. Another host in the
  ClientHello or a `Host` header is refused. The authority goes when
  access ends, and no file the proxy wrote holds a secret, the proxy
  password or a private key. [TLS-RECORDING.md](../crates/ai-egress/TLS-RECORDING.md)
  lists every case.
- `crates/ai-egress/tests/exit.rs`: a client whose connections leave
  through another proxy. Two proxies run in one process, and the near
  one's exit calls the far one's `open_connection` over an in-memory
  pipe. A request leaves through the exit, and both proxies record it:
  the near one reads it, and the far one records a `CONNECT`. The far
  proxy's refusal reaches the client and both records, its own rules on
  addresses apply, and a client it doesn't know gets status 410.
- `crates/ai-api/tests/egress_routes.rs`: the routes' management API with
  the real proxy and a local HTTPS server. A logger in the test keeps
  every log line, and the test looks for the secret in them, in each
  answer of the API, and in the records. Credentials issued with
  `record_tls` carry the authority's certificate, a client that trusts
  only it reaches the HTTPS server through a route, and a provider that
  forbids the mode answers HTTP 403.
- `crates/ai-host/tests/linux_backends.rs`: real gVisor and Firecracker
  sessions, Linux only and ignored, as the next section says.
- `crates/ai-net/tests/network.rs`: the 6529 AI network, with computers on
  127.0.0.1 ports in one process, over TCP and QUIC. Providers serve with
  an engine that streams words, and signed authorizations from fixed test
  wallets. Two providers with no list serve a requester that lists them,
  one by its address alone and one with its peer ID, and its list shows
  each one reached with its account and models. A request goes on with
  the second listed provider when the first drops off the network
  mid-stream, with the reply so far as its prefix. The list then shows
  the first unreached. A request also goes on when the first provider
  stalls. A provider that holds another's document hands out only its
  own. A requester refuses four documents, and the list gives each
  reason. One is for another peer, and one has an authorization changed
  after the wallet signed it. One is for an account other than the
  entry's, and one is signed by a key the entry doesn't list.
  A second computer of an account learns the authorization that lists
  its key from the first one's document, and a computer that doesn't
  list the first learns nothing. A provider that requires accounts
  refuses a denied account and an account it can't see, and serves
  another. A provider on another network is dropped, and the list says
  so. A slow provider with nobody to fail over to gets the longer time
  limits and finishes. The providers list follows its sources while
  the host runs: a provider the page adds is dialed and used with no
  restart, and its round trip shows. A provider the page removes loses
  its document and gets no new request, and is used again once back on
  the list, on the connection it still has. Two requests on `/6529/ai/2/infer` each get a
  typed receipt, which the requester checks, keeps and acknowledges, the
  second chained to the first on the same tab, after an opening voucher
  for 0 each. Run as if two hours later, the provider signs the hour's
  leaf and the requester finds each receipt under it on
  `/6529/ai/1/receipt`. A requester that opens `/6529/ai/1/infer`, as
  0.1.0-rc.9.1 does, is served with the JSON receipt and records the
  request as served without a typed one. A typed receipt over another
  output reaches the requester with the reply, which it records as
  unchecked, and its next request starts a new tab. A requester the
  provider refuses, past its requests a minute, adds no tab. The seventeen
  tests take about 12 seconds on Windows Server 2025. A requester that
  connects before a provider has signed its document asks again after
  the tests' 2-second refresh, and most of the time goes to that wait.
- `crates/ai-net/tests/vectors.rs`: the network's typed receipts and
  vouchers against the chain's vectors, the files `ai-receipts` and
  `ai-pay` copy. Part B's four receipts of one channel pass through a
  payer's tab in order, as the network reads their money fields, and
  each `ack` names the receipt's digest. Out of order, with a changed
  total or another count, the tab refuses them. Part B's receipt
  without a channel has the money fields a request without a voucher
  gets, and its channel's receipts don't. Part B's hourly leaf crosses
  `/6529/ai/1/receipt` in a path answer, and each receipt's path checks
  and makes the held receipt `included`. Part A's two vouchers cross the
  stream's wire form with their digests and signatures unchanged, and
  fail once another provider's account fills in `provider`.
- `crates/ai-net/tests/routes.rs`: every route over the network, with
  computers on 127.0.0.1 ports in one process and an engine that answers
  each route. Chat and completions stream; embeddings, a 600 KB image
  and a transcript come whole, the image in several `data` frames; the
  audio of a transcription reaches the engine byte for byte. Each reply
  carries a receipt for its route. An engine's HTTP 400 comes back as it
  sent it. A model offered for another route, a transcription with no
  file, and one over 25 MiB are refused. Tool-call deltas come back as
  the engine streamed them, and the tool's result goes back to it. A
  provider that stops after a tool call ends the request, with no other
  provider tried. `qwen3-4b-gguf` from `pins/registry/index.json`, offered
  by two providers, is one model under its manifest's SHA-256, found by
  name, by `<name>@<8 hex>` and by the whole ID. A provider stopped while
  it sends a 24 MiB image gives way to the next, whose whole image comes
  back. The four tests take about 10 seconds on Windows Server 2025,
  most of it the same wait for the list's refresh.
- `crates/ai-net/tests/copied.rs`: the code `ai-net` copied from the
  validator's p2p crate keeps the SHA-256 that `crates/ai-net/copied.tsv`
  records.
- `crates/ai-net/tests/platform.rs`: the search for the earliest and
  latest `SystemTime` ends within 20 seconds, which on Windows it does
  only with the patched saturating-time under `crates/ai-net/vendor/`,
  and `Cargo.lock` takes saturating-time from there.
- Unit tests in `ai-net` cover the providers list and the transport
  without the Tor network. A contact holds 1 to 3 addresses of at most
  64 bytes, with one peer ID or none. Without a peer ID, a failed dial
  moves on to the contact's next address, and the peer that answers
  becomes the entry's; a contact that reaches this computer is never
  dialed again. A provider answers a peer that asks with its own
  document and newest offers only. On
  `tor` a computer dials only onion addresses, and direct ones only with
  `allow_direct`, for a provider that gives no onion address. `both`
  prefers direct addresses, and `direct` never dials an onion address. A
  provider's document gives its onion address alone on `tor`, first on
  `both`, and no Kubo address on `tor`. A document keeps one version 3
  onion address whose checksum holds, and is refused with two, a typo,
  or anything after the port. Each onion service a requester dials has
  an isolation group of its own, renewed after a failed dial. The onion
  service's settings and Arti's take the values the code gives them.
  A typed receipt that a provider's hour book signs passes the
  requester's checks, and fails with any one of 18 fields changed and
  signed again, or with its signature changed. The sampler fields come
  from the request. A voucher's wire form refuses an amount that isn't
  a decimal of at most 39 digits, an unknown key type and a signature
  over 65 bytes. A provider binds a tab to its first pay key, and
  refuses another key on it and an `ack` of another receipt. It keeps at
  most 4,096 tabs, and a voucher whose signature doesn't check leaves a
  full table as it was. A requester runs at most 16 tabs with one
  serving key. A provider that starts again with the same data folder
  signs the leaf of an hour signed before, and answers its receipt's
  path, with no receipt signed since. Hours past the provider's 37 days
  go from book folders no open book holds, and an open book's folder is
  left to it. With every tab held by a stream, a new tab is refused and
  none goes. Numbers in the RFC 8785 form typed receipts commit to match
  the RFC's examples and ECMAScript's switches to exponent form.
- `crates/ai-net/tests/tor.rs`, ignored: a provider and two requesters
  in one process, each with its own Arti client and data folder, reach
  each other through the Tor network only. "Ignored tests" below says
  how to run it, and "Tor on this machine" what it measured.
- `crates/ai-net/tests/services.rs`: the session, hold and egress
  protocols between computers on 127.0.0.1 ports, with stand-ins for the
  provider's sessions, IPFS store and proxy:
  - a session started, run, reached on a port and stopped by a
    requester. A third computer gets `not_found` for it, and a hosting
    session is refused by a provider that makes only the VM offer;
  - a requester that starts again with a new peer key and the same data
    folder reaches its session: a command, a port, a suspend, a list and
    a resume. It proved no account, since the provider didn't ask. The
    list drops a secret the file held for a session the provider no
    longer has. A third computer gets `not_found` for every call on the
    session, and the stop drops the secret from `keys/sessions.json`;
  - a signed request sent again from another computer, the same proof
    over another call or another session, and a request with its proof
    taken out, all refused. After the requester starts under a new peer
    ID, its old signed request is refused too;
  - a provider that requires accounts refuses a requester that proves
    none. The session's ID names the account: a computer of the same
    account without the secret, and one with the secret that proves
    another account, get `not_found`. One with both reaches it;
  - a proof of holding that passes, with the DAG's nodes the first time
    and their order kept the second;
  - one that fails for a block the seed didn't choose, a late answer, a
    lost block and a root not pinned;
  - a VM host's connection through another provider's tunnel, refused
    before the tunnel opens, carried after, refused by the far proxy, and
    counted in the head that `close` returns;
  - a provider whose document doesn't name an offer refuses all three
    protocols with `offer`;
  - a provider of the IPFS offer whose document gives its Kubo's address,
    its network host with Kubo's port and peer ID, which a requester
    reads. A provider that makes only the VM offer gives none;
  - a provider listed at a loopback address, which a requester reaches
    whatever `dial_private_addrs` says, and whose Kubo's loopback address
    it gives its Kubo only with it. A computer that doesn't list the
    provider can't reach it.

  A start carries the session's checkpoint key, and a resume the same
  key and the key of the checkpoint it restores, kept from the
  suspend's answer. The ten tests take about 5 seconds on Windows Server
  2025.
- `crates/ai-api/tests/network.rs`: a chat request through the API to a
  provider on the network, whose engine is a stand-in for llama-server
  attached with its key. The network's model shows in `/v1/models`; the
  request streams back as OpenAI chunks with the reasoning, the usage and
  the `x6529` chunk, and comes back whole when it doesn't ask to stream.
  The `x6529` object holds the typed receipt, its 435-byte CE in base64,
  with `charge` and `cumulative` at `"0"`, and `GET
  /ai/v1/network/receipts` lists both requests' receipts as `held`, one
  of them fetched again by its digest. An app key that doesn't list the
  model can neither see nor use it.
  `/ai/v1/network` answers `enabled: false` when no network runs. With a
  model this computer and a provider both serve, `x6529.tier` `auto`
  and `local` take this computer's engine and `network` the provider's.
  `devices` and other values get a 400, and `network` for a model no
  provider offers a 404.
- `crates/ai-api/tests/network_offers.rs`: the VM, IPFS and internet
  access offers between computers' APIs on loopback. The sandbox is a
  stand-in whose commands echo their arguments and whose workspaces are
  folders, checkpointed with `ai-host`'s tar code. Kubo is a stand-in RPC
  API that serves blocks from a map, and both proxies are real. A
  session starts on another computer through
  `POST /ai/v1/network/sessions`, runs a command and stops, and the
  provider's API lists it with its requester. Between the two, the
  requester's service starts again with a new peer ID and the same data
  folder, and reaches the session, suspends it and resumes it with its
  workspace's file. No file under the provider's folder holds the
  session's secret or its public key, in hex or as bytes, while the
  session is suspended or after it resumes. A pin is checked on another
  computer through `POST /ai/v1/network/hold`, and fails for a root not
  pinned. A session whose policy names another provider opens a tunnel
  there when it starts. Its request, sent to the VM host's proxy with a
  password in place of the guest's address, leaves through the other
  provider's proxy, whose records show it. Once the session stops, its
  record holds the head of those records. A requester's checkpoint goes
  to IPFS encrypted with the key its session's secret gives, and the
  provider's files hold only a check of that key. Another requester
  can't restore it by SHA-256 or by CID, the requester can't restore
  the provider's own, and it restores its own on the same provider and,
  by CID, on a second one. Past its limit a checkpoint is refused, the
  record leaves it out and the kept tars stay, and a suspend leaves the
  session running. A session as user 0, or in group 0, is refused until
  the provider's rules list 0; the provider's own API starts one.
- `crates/ai-api/tests/network_routes.rs`: every `/v1` route through the
  API to a provider whose engines are stand-ins for llama-server,
  sd-server and whisper-server on one port. Chat with tools streams the
  engine's tool-call deltas, a reply that doesn't stream holds the tool
  call put together, and the tool's result reaches the engine in the
  next request. An engine's HTTP 400 passes through with its message.
  Completions stream and come whole as `text_completion`. Embeddings and
  an image come back with `x6529` at the top. A transcript comes back as
  JSON, and as plain text with `x6529` in the `X-6529` header. A model
  the network offers for another route gets HTTP 404, and `n` of 2 or
  `best_of` of 3 gets HTTP 400.

`crates/ai-service/src/offers.rs` turns the real offers on and off in its
unit tests: internet access, IPFS against the stand-in for Kubo, and
inference with an engine that already runs. With IPFS on, the stand-in
refuses a call without the secret in `keys/kubo-api.secret` and answers
one with it, and the filestore is on. It checks that `offers.json`
outlasts a restart and wins over the config, and that VMs off Linux fail
with their reason. It serves and stops serving a model of the index
under `pins/registry/`, read from a stand-in gateway, and checks that
`served.json` keeps the choice and that serving one turns inference on.
The page's `ipfs.json` wins over the config's storage limit and
announcing at each start of IPFS, and Kubo's config follows it.

The same file replays the fit check on Macs of 8, 16 and 24 GB, with the
pinned index's models and sizes and no download. On 8 GB, a served
`qwen3.5-9b` isn't started at start, with its reason, and `qwen3-4b-gguf`
is. On 16 GB, `gemma-4-e2b` and `qwen3.5-4b` each fit and the second isn't
started; stopping the first starts it. `qwen3-4b-gguf` fits beside
`gemma-4-e2b` by its files and is refused with their two 16K-token
contexts. `qwen3-0.6b` and `sdxl-base-1.0`, which made a black image
together on an M1, don't both start. The estimates refuse them before
the chat model's download. After it, a header with that model's shape
gives 12.0 GB, from what llama-server logged there. Stopping the chat
model starts the image model. On 24 GB, `qwen3-coder-30b-a3b`
is refused with `does_not_fit` and nothing changes, a serve with force
starts it and keeps it in `start-anyway.json`, and the next start starts
it. `crates/ai-service/src/fit.rs` and `inference.rs` test the rule and
the config's `[[serve]]` entries, `crates/ai-types/src/fit.rs` the
budget for each kind of computer, and `crates/ai-api/tests/registry.rs`
the route's HTTP 409, `force` and `notStarted`.
`crates/ai-engines/src/launch.rs` tests the working memory each engine's
flags give, and `crates/ai-models/src/gguf.rs` a model's shape from its
headers.

vLLM's tests run without vLLM. `launch.rs` checks its command line: the
model's folder, loopback, its name, the tensor-parallel size, 0.900 of
each GPU, `--max-model-len auto` or the config's context, and prefix
caching. Then safetensors alone, the catalog's flags and then the
config's, and an environment that turns off usage reports and the
Hugging Face hub and carries no key. It checks the tensor-parallel size:
the largest power of two of the GPUs that splits the heads, 4 of 6 GPUs,
and 4 of 8 for 20 heads. It checks the working memory. On a 48 GiB GPU
that is 90% of it less a 16 GB model's files. On a 24 GB GPU the files,
the buffers and 40,960 tokens of context don't fit its 90%, and the
working memory is then more than the GPU. With `auto`, with the
estimate, or with 8-bit keys and values it is that 90%. On Linux it checks the folder of links vLLM reads
for a model whose files carry a prefix.
`crates/ai-models/src/hf.rs` reads a model's shape from `config.json`:
a dense model, a head size left out, sliding windows, latent attention,
linear attention and a model that reads images. `catalog.rs` takes a
vLLM chat model of safetensors weights with its `config.json`, and
refuses pickle weights, no `config.json`, no weights, a llama.cpp role
and an embedding model. `registry.rs` reads
`foundation-sec-8b-reasoning-safetensors` as a vLLM chat model with
vLLM's roles, refuses it when its manifest needs its own code, and gives
it vision when it reads images. `crates/ai-service/src/inference.rs`
refuses vLLM without Linux, an NVIDIA GPU or `[engines] vllm`, and on a
processor the engines can't run on.

MLX's tests run on any system, and the command line's own on a Mac with
Apple silicon alone. `crates/ai-engines/src/launch.rs` builds MLX's
command line, through `serve.py` with the context, the requests at once
and `--prompt-cache-bytes`, and its environment, and counts twice the
shared cache and 1 GiB beside the files. Off a Mac it refuses MLX, and
it reads the macOS version from SystemVersion.plist. `catalog.rs`
refuses an MLX model without `config.json` or with weights mlx-lm
doesn't load, and `registry.rs` reads `qwen3-4b-mlx-4bit` as an MLX chat
model. `crates/ai-api/src/registry_routes.rs` refuses an MLX entry where
the service names no MLX engine, and `inference.rs` refuses MLX off a
Mac and without `[engines] mlx`. `scripts/test_mlx_serve.py` tests
`serve.py`'s checks without MLX: the key, the bodies it refuses, its
flags and the context its requests share. `release.py self-test` reads
the load commands of a universal library, as the package's deps check
does. `crates/ai-web/js-tests/first-run.test.js` keeps `qwen3-4b-gguf`
in the short list where both builds of Qwen3-4B serve.

`crates/ai-cli/src/account.rs` runs `account link-test-wallet` against
the API with a data folder: the serving key is linked to the test
account, and a second run makes authorization 2.
`crates/ai-service/src/network_switch.rs` turns the network on and off
from the page, and the choice outlasts a restart. What the page sets
wins over the config: the transport, the models offered while serving,
and whom it serves, an allowlist meaning accounts that prove
themselves. The page adds and removes providers while the network runs
and while it is off, with no restart, and the running host has the
change when the call returns. A provider from the config is left out and
put back. A contact the transport can't dial, a transport change that
would leave a provider the page added unreachable, and a provider listed
twice are refused. A provider the page added that the config lists
after a restart is left out of both when the page removes it. Sixteen
providers added, then removed, from four threads at once all land in
`network.json` and the list. Everything
outlasts a restart, and a `network.json` whose settings no longer start
leaves the network off, where the config would run it, with the
reason. `ai_net::sources` puts the sources together, each identical
entry once, keeps a failing source's last entries, leaves out and counts
an entry whose contact fails its checks, cuts a long problem, and lists
at most 256. The config tests read the `[network]` section that every
release from `0.1.0-rc.1` to `0.1.0-rc.9.1` wrote as showing the
network, with the network off, indented and between blank lines. A
section with a comment changed, a comment line removed, a comment added
or a value added stays hidden.
`crates/ai-service/src/network.rs` offers `qwen3-4b-gguf` from
`pins/registry/index.json` under its manifest's SHA-256, beside a catalog
model, and leaves out an engine that takes no requests yet. With the
territory DE it leaves out `hunyuanocr`, whose license excludes the EU,
and logs why once; with no territory, or US, it offers both.

`crates/ai-storage/src/rpc.rs` and `kubo.rs` check the secret on Kubo's
RPC API against an in-process stand-in that checks the `Authorization`
header, and against `fake_ipfs` below. Every call carries `Bearer
<secret>`. A call without it, with another secret, or with one that
can't be a header, gets HTTP 403, and the client's `Debug` output leaves
the secret out. `prepare` writes the secret into `API.Authorizations` in
place of any entry added by hand, and a second `prepare` keeps it. The
secret file is 0600, and a loosened one goes back to 0600; a file that
holds no secret is replaced. A daemon that answers a call without the
secret is stopped, and `start` fails with the reason.
`crates/ai-models/src/territory.rs` checks the country codes, `EU`
against its members and its parts with codes of their own, `US` against
its territories, `GB` against Gibraltar and the Crown Dependencies, and a
manifest's territories.

`crates/ai-models/src/gguf.rs` writes small GGUF files and checks them
against the type sizes of the pinned llama.cpp. A file laid out by those
sizes passes, with or without the last tensor's padding. These are
refused:

- a last tensor followed by more bytes than its padding, as when a fork
  writes type 43 as MXFP8, and the numbers of a 202 GB shard written so;
- a type ID the pinned llama.cpp doesn't read, or one it removed;
- tensors that overlap, start off the alignment, or leave a gap;
- header fields past their limits: a long key, string or name, an array
  or tensor count, 5 dimensions, and a header past 256 MiB from a source
  that never ends;
- a file cut at each byte before its last tensor's end.

It also checks a split model's `split.count`, `split.no`,
`split.tensors.count` and file names, and that `pins/engines.tsv` still
pins the llama.cpp commit the type table comes from.
`crates/ai-service/src/inference.rs` checks that such a file fails its
model, with the reason, before llama-server starts.
`crates/ai-cli/src/gguf.rs` runs `6529-ai-cli gguf check` on a whole
file, and on its header alone with `--size`. A size 32 bytes past the
tensor fails, and so do a size 1 byte short of it, a type ID b12110
doesn't read, a missing file and a file that isn't GGUF.

`crates/ai-host/src/helper.rs` runs the sandbox helper's protocol on
any system, over an in-memory pipe in place of its Unix socket, against
a backend that records its calls. A session goes through its whole
life: network up, create, start, a command with input and output, status, stop and
destroy. The helper refuses each of these:

- an image outside its folder, or of the wrong kind;
- limits past its own;
- an address that isn't the slot's;
- a second session with an ID or a slot, and one past the session count;
- an offer its config doesn't run;
- a range its config doesn't name, and a proxy that isn't the range's.

A network up ends what a run before left. A checkpoint's tar crosses
whole and keeps its SHA-256, and one whose bytes
don't hash to what the helper named is refused. A container image
crosses whole. The helper refuses a manifest past 4 MiB, one that doesn't
hash to its reference's digest, and a layer whose bytes changed. Its
reason reaches the service, and nothing it received is left over. Unknown requests and
fields are refused, errors keep their kind, and only root and the
socket's group are let in. On Linux, the image of this computer's
programs is a skeleton of links and a few files, readable under any
umask, made again over itself and never over another folder.
`crates/ai-host/src/gvisor.rs` checks that only that image gets the
computer's files, each read-only.

`crates/ai-host/src/oci/tests.rs` checks container images on any
system: references, with every tag refused, index and manifest reading,
the platform chosen from an index, a manifest's limits and media types,
and each entry's header against the rules. On Unix it unpacks crafted
layers, and checks that nothing lands outside the root:
- a path with `..`, and an absolute path, fail the image;
- a symlink out of the root, then a file under it in the same layer or a
  later one, fails, and so do a whiteout and an opaque folder under it;
- a folder or a file over a symlink replaces the link, and its target
  stays as it was;
- a hard link with `..`, with an absolute path, through a symlink, to
  nothing, to a folder or to the root fails;
- a device or a pipe fails before the layer writes anything;
- 80 MiB of zeros after a tar's end, under 1 MiB as gzip, stop at 64.5
  MiB, the limit of a 256 KiB workspace's checkpoint;
- a file whose header says 80 MiB stops at its header;
- 65,537 whiteouts in one gzip layer stop at the entries limit, 65,536;
- whiteouts and opaque folders delete from the layers below and keep
  what their own layer wrote, a setuid bit is dropped, and gzip and
  multi-frame zstd layers unpack.

`ai6529-init`'s path is followed inside the root through a relative and
an absolute link, a link that climbs out stops at the root, and a loop
of links fails. An image's own link where `ai6529-init` goes is
replaced, and its target kept. A failed import leaves nothing in the
images folder, a second import of the same digest keeps the first, and
an import that doesn't run as root is refused.

`crates/ai-guest/src/serve.rs` runs the guest agent's side of the
protocol on any system, over loopback TCP in place of vsock, against the
host's own client from `ai-host`. A command's output and exit code come
back, and a command that can't start exits 127. A host that hangs up
gets its command killed, a failed checkpoint says why, and a power-off
answers before it acts.

Some tests use stand-ins that `cargo test` builds:

- `crates/ai-storage/examples/fake_ipfs.rs` and
  `crates/ai-service/examples/service_ipfs.rs` play Kubo's `ipfs`
  program. They know `version --number`, `init`, and a `daemon` whose
  RPC API answers `id`, `version` and `shutdown`. The daemon refuses a
  call with HTTP 403 unless it carries a `bearer:` secret that
  `API.Authorizations` in its config lists. `fake_ipfs` answers every
  call when its repository holds `ignore-auth`.
- The ai-engines supervisor tests run their own test binary again, with
  `tests::fake_engine_process` selected, to play an engine. `gpu_fault.rs`
  does the same with `stand_in_sd_server`.

Some tests read the repository's own files. They load each config under
`deploy/aws/` and check it against its catalog, and that each turns the
network on with `offer = ["*"]`. A config with `[registry]` must name
the index under `pins/registry/` by its CID, and serve only models that
index lists, with an engine the service runs. They load `mac-test.toml`
with the values `run-config.py` adds at launch. They check that
`demo-catalog.toml` pins the same files as `demo-models.tsv`. They check
that the programs in `pins/binaries.tsv` are where `cpu-test.toml` and
`firecracker-test.toml` look for them. The registry configs with IPFS on,
the three GPU ones included, must offer `ipfs` on the network with the
filestore on. Each GPU config's models must fit under 90% of its
`storage_gb`, and its `[offers.ipfs]` must have the `enabled = true`
line launch.sh looks for. Every file of 1 MiB or less in `pins/ipfs.tsv`
must have the CID of its raw block. `pins/registry/` must hold what the
build makes from `pins/ipfs.tsv` and the metadata files, and nothing
else. Every model with a `(directory)` row in the table must have a
metadata file, or a row in `pins/registry/left-out.tsv` with the reason.
Each input a metadata file's `[conversion]` names must be the SHA-256 of
a file in the table. A change to those files that breaks the match
fails `cargo test`. After a change to the table or a metadata file, this
writes the index and the manifests again:

```bash
cargo run -p ai-cli -- registry build --tsv pins/ipfs.tsv --meta pins/registry/meta --out pins/registry
```

`crates/ai-host/tests/fixtures/` holds what the gVisor and Firecracker
backends are expected to produce: the shell form of their plans, the
nftables ruleset, the OCI bundle and Firecracker's config. A test fails
when the generated output differs. After a deliberate change, this
rewrites the fixtures for review in the diff:

```bash
AI_HOST_BLESS=1 cargo test --locked -p ai-host
```

`ai-api`'s guest tests (`src/guest_tests.rs`) download a made-up guest,
a kernel and an image of a few hundred kilobytes in a zstd-compressed
tar, from a stand-in IPFS gateway on loopback that honours range
requests:

- The archive downloads, each file is unpacked and checked, the archive
  goes, and the next start finds the guest on disk and downloads nothing.
- A partial download that an earlier run left resumes at its end with a
  range request, and a start keeps it while it removes an earlier build's
  download.
- A partial download of other bytes fails its SHA-256, is deleted, and
  the next try starts from the first byte.
- An archive whose SHA-256 differs is refused, and nothing is unpacked.
- With every gateway refusing connections, as offline, the reason ends
  "Check that this computer is online, then try again". With IPFS off and
  no gateway, it says to turn IPFS on or add gateways.
- A build that pins another guest downloads it and removes the old one.
- The agreement to download outlasts a restart.
- Unpacking refuses a file the pins don't name, a missing image, a file
  twice, and a wrong size or SHA-256. It also refuses a path of more than
  one name or with `..`, a link in the kernel's place, an oversized
  manifest, and a file that isn't zstd.
- pins/guest.tsv as this build carries it names a guest for each
  processor, and a table without a row, or with a bad SHA-256 or CID, is
  refused.

`ai-service`'s `a_vm_offer_waits_for_the_linux_guest_and_says_why_it_failed`,
on Windows and macOS, turns VMs on before the person agreed, and checks
the reason, then agrees and checks the reason when nowhere serves it.
`the_guest_image_is_linked_into_the_images_folder_once_per_guest` checks
the image's link and its replacement by another guest's.

### Tests for one kind of system

- Unix only: `ai-host`'s `a_daemon_holding_the_pipes_does_not_hold_the_command`
  and `setuid_and_setgid_bits_are_dropped`, and `ai-guard`'s
  `lowering_sets_nice_ten_or_keeps_a_lower_priority`.
  `an_absolute_path_or_a_path_under_a_symlink_is_refused` unpacks a
  symlink only on Unix, since making one on Windows needs a privilege.
  `ai-api`'s `api_json_round_trips_and_is_private` checks the file's mode
  0600 only on Unix, and `ai-egress`'s
  `the_store_keeps_routes_in_its_file_and_refuses_a_name_twice` checks the
  routes' file's 0600 and its folder's 0700 only on Unix. So do
  `ai-storage`'s `the_secret_is_made_once_kept_private_and_replaced_when_garbled`,
  for Kubo's secret and its folder, and
  `the_config_file_is_rewritten_in_place`, for Kubo's config.
  `ai-probe`'s `the_install_script_warns_on_the_same_processors_unix_only`
  runs `deploy/release/linux/cpu-check.sh` with `sh` on the probe's own
  `/proc/cpuinfo` texts: a Raspberry Pi 4 and an Intel Celeron N4020 get
  the warning, AWS Graviton 2 and an AMD EPYC don't.
- Unix only: `ai-host`'s `a_session_runs_checkpoints_restores_and_goes`
  and `refusals_say_why_and_leave_nothing` in `vz.rs`. They run the Mac
  backend against `examples/fake_vm_runner.rs`, a stand-in for the VM
  runner that serves the real guest agent and runs its commands on the
  computer that runs the test.
- macOS only: `ai-service`'s `a_mac_runs_vms_on_the_virtualization_framework`
  and `crates/ai-host/tests/mac_backend.rs`.
- Windows only: `ai-host`'s `windows_tests` in `openvmm.rs`. They run
  the Windows backend against `examples/fake_openvmm.rs`, a stand-in for
  `openvmm.exe`. It serves the real guest agent over AF_UNIX sockets in
  the build folder, and runs its commands on this computer.
  - A session gets a workspace the size of its disk limit. It starts,
    runs a command with the proxy's variables, and refuses a second
    start. A connection to its proxy socket reaches the sink as its own.
  - It is checkpointed while running and while stopped, with the same
    SHA-256, and restored into a second session. Destroying both leaves
    no folder.
  - A stand-in that can't make the VM fails the start with its message.
    A restore that can't boot leaves no session, and a socket path past
    107 bytes is refused.
  - `the_socket_listener_hands_over_and_stops` checks the AF_UNIX
    listener and connect.

  `ai-service`'s `windows_runs_vms_through_openvmm` turns the VM offer on
  with stand-in files. While `openvmm.exe` or the guest kernel is
  missing, it fails and names the file. Then it runs and states
  isolation 5, and the proxy takes its sessions' traffic over vsock.
  None of these needs Windows Hypervisor Platform.
  `crates/ai-host/tests/windows_backend.rs` needs it, as the next section
  says.
- Every system but Linux: `ai-host`'s `other_systems_get_a_clear_refusal`,
  once for gVisor and once for Firecracker, and on Windows once for the
  Mac backend. Every system but Windows: the same test for OpenVMM.
- Linux only: all of `crates/ai-host/tests/linux_backends.rs`, and
  `ai-guest`'s `kernel_threads_and_zombies_are_not_processes_to_stop`.

The gVisor and Firecracker backends, and `ai-guest`'s init and agent,
compile only on Linux, so a test run or `cargo clippy` on Windows or
macOS does not check them. With the target added by rustup, this checks
the two crates' Linux code from Windows:

```bash
cargo clippy -p ai-host -p ai-guest --target x86_64-unknown-linux-gnu -- -D warnings
```

Their tests, and the other crates, need a C compiler for Linux for the
`ring` crate. Without one, the check stops at `failed to find tool
"x86_64-linux-gnu-gcc"`.

### Ignored tests

`cargo test` skips these. Each one says why in its `#[ignore]` reason.

| Test | Needs | Run with |
| --- | --- | --- |
| `ai-probe`'s `probe_this_machine` | The real machine. It prints the machine profile and the offers it suggests | `cargo test --locked -p ai-probe -- --ignored --nocapture probe_this_machine` |
| `ai-storage`'s `a_real_kubo_starts_pins_proves_and_stops`, `a_real_kubo_is_supervised_and_stopped` and `a_real_kubo_adds_a_file_by_reference` | Kubo's `ipfs` on the PATH | `cargo test --locked -p ai-storage -- --ignored a_real_kubo` |
| `ai-net`'s `a_request_goes_over_onion_services_between_computers` in `tor.rs` | The Tor network, reachable from the machine. Where Tor doesn't connect in 300 s it stops and prints `SKIPPED` | `cargo test --locked -p ai-net --test tor -- --ignored --nocapture` |
| `gvisor_session_end_to_end` in `linux_backends.rs` | Linux, root, runsc, an unpacked root filesystem, iproute2, nftables, e2fsprogs 1.43 or later, and nothing else on 10.65.0.0/16 | See below |
| `firecracker_session_end_to_end` in `linux_backends.rs` | Linux, root, KVM, Firecracker, iproute2, nftables, e2fsprogs, and the kernel and image `deploy/guest/build.sh` makes | See below |
| `firecracker_session_sleeps_and_wakes` in `linux_backends.rs` | What `firecracker_session_end_to_end` needs, with an image whose `ai6529-init` is this build's | See below |
| `firecracker_session_over_vsock` in `linux_backends.rs` | What `firecracker_session_sleeps_and_wakes` needs | See below |
| `firecracker_sessions_start_from_a_template`, `firecracker_warm_pool_hands_out_paused_guests` and `firecracker_vsock_session_from_a_template` in `firecracker_snapshots.rs` | What `firecracker_session_sleeps_and_wakes` needs, and for the jailer, `AI_HOST_JAILER` and cgroup v2 | See below |
| `firecracker_template_that_cant_refresh_boots_its_sessions` in `firecracker_snapshots.rs` | What the tests above need, and `debugfs` | See below |
| `firecracker_jailer_confines_the_vmm` in `firecracker_snapshots.rs` | What the tests above need, with `AI_HOST_JAILER` | See below |
| `gvisor_session_sleeps_and_wakes` in `linux_backends.rs` | What `gvisor_session_end_to_end` needs, with a root filesystem that has coreutils' `date` and `sleep` | See below |
| `gvisor_session_with_a_gpu_runs_cuda` in `linux_backends.rs` | Linux, root, runsc, an NVIDIA GPU whose driver runsc supports, iproute2, nftables, e2fsprogs, and a CUDA program's root filesystem | See "GPU sessions" below |
| `vz_session_end_to_end` in `mac_backend.rs` | A Mac with Apple silicon, the VM runner, and the kernel and image `deploy/guest/build.sh` makes on aarch64 | See below |
| `vz_session_sleeps_and_wakes` in `mac_backend.rs` | What `vz_session_end_to_end` needs, macOS 14 or later, an image whose `ai6529-init` is this build's, and a user signed in with the screen unlocked | See below |
| `openvmm_session_end_to_end` in `windows_backend.rs` | Windows with Windows Hypervisor Platform on, `openvmm.exe`, and the kernel and image `deploy/guest/build.sh` makes on x86_64 | See below |
| `ai-guest`'s `helper_that_sleeps` and `helper_that_exits_3` | Nothing. They are commands the hang-up test and the main process test run, not tests of their own | Not run by hand |
| `ai-engines`' `fake_engine_process` | Nothing. It is the fake engine the supervisor tests start, not a test of its own | Not run by hand |
| `stand_in_sd_server` in `ai-api`'s `gpu_fault.rs` | Nothing. It is the stand-in sd-server the GPU fault test starts, not a test of its own | Not run by hand |

`a_real_kubo_adds_a_file_by_reference` adds a 20 MiB file from the data
folder through Kubo's filestore. It checks that the CID matches the
`only-hash` one, that Kubo stores less than 4 MiB for it, and that the
file reads back whole, and fails to read once a byte of it changes. It
has not run against a real Kubo yet.

`probe_this_machine` passes on Windows Server 2025. Without Kubo, the
three Kubo tests fail at once, each with:

```text
called `Result::unwrap()` on an `Err` value: NotFound("no ipfs.exe on the PATH; install Kubo or set its path")
```

The gVisor test, as root on Linux, from the top of `linux_backends.rs`:

```bash
AI_HOST_RUNSC=/usr/local/bin/runsc AI_HOST_ROOTFS=/srv/rootfs \
  cargo test -p ai-host --test linux_backends -- --ignored gvisor
```

The root filesystem needs `sh`, `cat`, `sleep`, `sync`, `tar` and `wget`.
bootstrap.sh's busybox image has them. The test starts a session and
writes and reads a file in the workspace. It fetches a page through the
egress proxy and checks that a direct connection fails within 4
seconds. Then it takes a checkpoint and restores it into a second
session.

The Firecracker test, as root on Linux with `/dev/kvm`, after
`deploy/guest/build.sh OUT`:

```bash
AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=OUT/vmlinux \
AI_HOST_FC_ROOTFS=OUT/rootfs.ext4 \
  cargo test -p ai-host --test linux_backends -- --ignored --nocapture firecracker
```

It boots a session and checks the guest's kernel, user and cgroup, the
overlay over the image, and the process limit. It copies a file in and
out, and fetches a page through the egress proxy. It checks that a
direct connection fails within 4 seconds, and that a command past its
timeout is killed in the guest. It takes a checkpoint while the session
runs and another after it stops, and the two must have the same SHA-256.
It
restarts the session, restores the checkpoint into a second session with
the file's owner kept, and checks that a main process's exit code is the
session's. Both tests passed on a c7i.metal-24xl under Ubuntu 24.04, with
Firecracker 1.18.0 and gVisor 20261109.0. The Firecracker test created
and started its first session in 0.33 seconds, and ran in 4.6 seconds
in all.

The sleep tests, in the same file, need an image whose `ai6529-init` is
this build's: `deploy/guest/build.sh` builds one. The gVisor one needs a
root filesystem with coreutils' `date`, which busybox's lacks; the
build's image, its files copied out of `rootfs.ext4`, has it.

```bash
AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=OUT/vmlinux \
AI_HOST_FC_ROOTFS=OUT/rootfs.ext4 \
  cargo test -p ai-host --test linux_backends -- --ignored --nocapture firecracker_session_sleeps
AI_HOST_RUNSC=/usr/local/bin/runsc AI_HOST_ROOTFS=/srv/debian \
  cargo test -p ai-host --test linux_backends -- --ignored --nocapture gvisor_session_sleeps
```

Each starts a session whose main process counts in memory, writing its
PID and its count to the workspace every 0.1 seconds, and puts it to
sleep at a count of 20 or more. It checks the session's state, its files
and, for Firecracker, that no VM process or tap device is left. After a
sleep of 20 seconds (10 for gVisor), a backend of its own that knew
nothing of the session, as after a restart of the service, finds it from
its files and wakes it. The test then checks four things:
- the guest's clock is within 2 seconds of the host's;
- the same process counts on from where it stopped;
- a second wake of generation 1 is refused, by either backend;
- a second sleep is generation 2, whose files replace generation 1's,
  and generation 1 stays refused.

It also checkpoints the woken session, and ends one asleep, which
deletes its folder. Both passed on 27 November 2026 on a
c7i.metal-24xl under Ubuntu 24.04 with host kernel 7.0, Firecracker
1.18.0, the guest kernel 6.18.63 and gVisor 20261109.0, for sessions of
512 MiB and one core:

| | Firecracker | gVisor |
| --- | --- | --- |
| The sleep | 3.5 s, then 5.5 s for the second | 1.2 s, then 0.07 s on a second run |
| The wake | 0.2 s | 4.1 to 4.3 s |
| What the memory takes on the disk | 40 MB of the 512 MiB memory file | A checkpoint of 389 KB |
| The disk the session holds asleep | 57 MB, its workspace included | 17 MB, its workspace included |
| The guest's clock after the wake | 96 ms from the host's | 7 ms from the host's |
| The count | 21 before, 22 at the wake, 32 a second later | 21 before, 60 at the wake, 70 a second later |

Firecracker held 526,804 KiB resident while its session ran. The memory
file's page cache counts against the cgroup. With the cgroup's limit
left at the guest's memory and 64 MiB through the snapshot, the kernel's
out-of-memory killer ended Firecracker part way through the write, so
the backend lifts the limit while it writes. gVisor's count
rose by 39 between the last look before the sleep and the first after
the wake, since the restored sandbox runs before `runsc restore`
returns.

[deploy/aws/sleep-test.sh](../deploy/aws/sleep-test.sh) tests the same
through the API, as the page and apps call it. It runs a 6529-ai of its
own, with the VM offer on Firecracker and internet access on, in a folder
under `/tmp` that it deletes at the end, and prints one line per check:
- a session whose main process counts in memory sleeps, and no VM runs
  once the service stops, with the sandbox helper too under `HELPER=1`;
- once they start again the session still sleeps, and it wakes, with
  the same process counting on and the guest's clock within 2 seconds of
  the host's;
- a second wake of generation 1 is refused with `woken`;
- a session with a time limit of 60 seconds and a sleep policy sleeps at
  the limit, and one with an idle time of 60 seconds sleeps when idle;
- an exec on a sleeping session wakes it;
- every session ends, one of them asleep.

```bash
sudo BIN=target/release/6529-ai FIRECRACKER=/usr/local/bin/firecracker \
  KERNEL=OUT/vmlinux IMAGE=OUT/rootfs.ext4 deploy/aws/sleep-test.sh
sudo HELPER=1 BIN=target/release/6529-ai FIRECRACKER=/usr/local/bin/firecracker \
  KERNEL=OUT/vmlinux IMAGE=OUT/rootfs.ext4 deploy/aws/sleep-test.sh
```

### Sessions from container images

[deploy/aws/oci-test.sh](../deploy/aws/oci-test.sh) runs a 6529-ai of its
own with the VM offer on gVisor and the hosting offer on Firecracker, and
pulls each image in `IMAGES`, references with digests, from its
registry. It prints one line per check:
- a reference with a tag is refused;
- each pull makes a root folder and an ext4 file, and a second pull
  answers from what is there;
- a session on each backend, named by the container image alone, starts
  with its record naming the digest, and runs the image's own
  `/etc/os-release` as user 1000;
- it writes its workspace, and finds no setuid or setgid file.

```bash
sudo BIN=target/release/6529-ai RUNSC=/usr/local/bin/runsc FIRECRACKER=/usr/local/bin/firecracker \
  KERNEL=OUT/vmlinux IMAGE=OUT/rootfs.ext4 IMAGES="docker.io/library/alpine@sha256:..." \
  deploy/aws/oci-test.sh
```

On 5 December 2026, on a `c7i.metal-24xl` with Ubuntu 24.04, gVisor
20261109.0, Firecracker 1.18.0 and the Linux guest that pins/guest.tsv
names, it passed all 26 checks without the sandbox helper and with it.
The images were Docker Hub's Alpine 3.21 and Debian 12's slim image, by
the digests their tags named that day. A pull and both images took 3.0
to 6.9 seconds, a gVisor session started in 4.4 to 4.5 seconds, and a
Firecracker one in 0.8 to 1.0 seconds. On 6 December 2026, the
`6529-ai` and runsc of `0.1.0-rc.10`'s x86_64 CPU `.tar.gz` passed all
26 checks again, without the helper and with it, with the same two
images by digest. That ran on a `c8i.2xlarge` with nested
virtualization and Ubuntu 24.04. On 7 December 2026, the same two
programs of `0.1.0-rc.11`'s x86_64 CPU `.tar.gz` passed all 26 checks,
without the helper and with it, on a `c8i.2xlarge` with nested
virtualization.

### GPU sessions

Two tests run gVisor sessions with a GPU on real hardware. Both need
Linux, root, the pinned runsc with its `gvisor-bin` folder beside it, and
a driver that `runsc nvproxy list-supported-drivers` lists.

`gvisor_session_with_a_gpu_runs_cuda`, in `linux_backends.rs`, drives the
backend directly:

```bash
AI_HOST_RUNSC=/usr/local/bin/runsc AI_HOST_GPU_ROOTFS=/srv/cuda-sample \
AI_HOST_GPU_CUDA=/cuda-samples/vectorAdd \
  cargo test -p ai-host --test linux_backends -- --ignored gvisor_session_with_a_gpu
```

It reads the driver and the GPUs as an offer's start does, and starts a
session holding the first GPU not in MIG mode. In it, `nvidia-smi -L`
must list that GPU alone, and `AI_HOST_GPU_CUDA` must exit 0. A second
session asking for the same GPU is refused. A session without a GPU must
find none of `/dev/nvidiactl`, `/dev/nvidia-uvm`, `/dev/nvidia0`,
`/dev/nvidia1`, `/usr/local/nvidia/lib64` and `/usr/local/nvidia/bin`,
and `AI_HOST_GPU_CUDA` must fail in it. Once the first session ends, a
new one gets the GPU.

[deploy/aws/gpu-test.sh](../deploy/aws/gpu-test.sh) tests the same
through the API, with a 6529-ai of its own and the VM offer's GPU grants
on, in a folder under `/tmp` that it deletes at the end. It needs the
images as folders in `IMAGES`: `cuda-sample`, and for the memory check
`ubuntu` with `/usr/local/bin/gpuleak`, built from
[deploy/aws/gpuleak.cu](../deploy/aws/gpuleak.cu) with `nvcc -O2 -cudart
static`. Beyond the checks above, it checks that a session with a GPU
can't sleep, and that each GPU is free once its session stops. It
prints what a session reads back on a GPU after another session filled
it, and the image's digest before and after. Last, it runs the service
with a runsc that lists two other drivers, and the VM offer must fail
with the driver's version and that list in its reason.

```bash
sudo BIN=target/release/6529-ai RUNSC=/usr/local/bin/runsc IMAGES=/srv deploy/aws/gpu-test.sh
sudo HELPER=1 BIN=target/release/6529-ai RUNSC=/usr/local/bin/runsc IMAGES=/srv deploy/aws/gpu-test.sh
```

On 29 November 2026 both ran on a g4dn.xlarge, one Tesla T4 of 15,360
MiB, under Ubuntu 24.04.5 with Linux 7.0.0-1018-aws, from AWS's Deep
Learning Base OSS NVIDIA Driver GPU AMI for Ubuntu 24.04. The service
was a release build of this tree, built on a c7i.8xlarge. On 4 December
2026 both passed again on a g6.xlarge, one NVIDIA L4, with the programs
of a CUDA `.deb` of `0.1.0-rc.9`'s code and the versions below.

| What | Version |
| --- | --- |
| runsc | release-20261109.0, as `pins/binaries.tsv` pins it |
| NVIDIA driver | 580.178.04, open kernel modules, from NVIDIA's installer, whose SHA-256 matched the one gVisor 20261109.0's `pkg/sentry/devices/nvproxy/version.go` gives it |
| CUDA sample | `nvcr.io/nvidia/k8s/cuda-sample:vectoradd-cuda12.5.0@sha256:7c7540bdf1f942d4fb6db97069fd6c289471b54ac29e3c7fcdf914cf77af7d41`, CUDA 12.5.0 |
| PyTorch | `pytorch/pytorch:2.6.0-cuda12.4-cudnn9-runtime@sha256:77f17f843507062875ce8be2a6f76aa6aa3df7f9ef1e31d9d7432f4b0f563dee`, CUDA 12.4 |
| `gpuleak` | Built with CUDA 13.5's `nvcc` on the instance, into `ubuntu:24.04@sha256:562111b88caa79c71391c0c4d3c2114a7d5c35915c20561fd893cb1e07929e6b` |

The image came with driver 620.70.06, which runsc 20261109.0 doesn't
list. With it, the VM offer with `local = true` failed at its start,
and its reason named 620.70.06 and the 34 versions runsc lists. The
image installs its driver's kernel modules through DKMS. They had to be
removed with `dkms remove`, since they load in place of the installer's.

With 580.178.04:

- `gvisor_session_with_a_gpu_runs_cuda` passed in 13.95 seconds with the
  CUDA sample's `vectorAdd`. It passed in 28.20 seconds with PyTorch,
  where `AI_HOST_GPU_CUDA` ran a Python file that multiplies two 8192 by
  8192 matrices on the GPU ten times and exits 1 when `torch.cuda` finds
  no device.
- `gpu-test.sh` passed all 10 checks without the sandbox helper, and all
  10 with it. A session holding the GPU started in 6.0 seconds both
  times, from the request to the answer. Without a GPU, `vectorAdd`
  failed with "CUDA driver version is insufficient for CUDA runtime
  version".
- A session filled 4 GiB of the GPU with the byte 0xA5 and ended without
  freeing it. The next session on the GPU allocated 4 GiB and read it
  back before writing: all 4,294,967,296 bytes were 0, none 0xA5. The
  same test on the host, without gVisor, read 1 GiB of zeros.
- On a copy of the `ubuntu` image with no mount points left in it, the
  digest changed after a session without a GPU, which left an empty
  `/workspace`. It changed again after a session with one, which left
  `/usr/local/nvidia` and empty `/dev/nvidiactl`, `/dev/nvidia-uvm` and
  `/dev/nvidia0`.

Not tested on hardware:

- a computer with two GPUs, so whether a session reaches a GPU it wasn't
  granted;
- MIG, which gVisor's nvproxy refuses;
- a session from the network asking for a GPU;
- the fit check refusing a grant because a model runs, or a model
  because a session holds the GPU;
- the sandbox helper with a gpu table that differs from the service's;
- arm64;
- the Provider page's GPU rows in a browser.

Unit tests cover the fit check (`crates/ai-service/src/fit.rs`), the
grants and whose sessions get one (`crates/ai-api/src/gpus.rs`), the bundle (`crates/ai-host/src/gvisor.rs`),
the probe's parsing (`crates/ai-host/src/gpu.rs`), the helper's check
(`crates/ai-host/src/helper.rs`) and the config
(`crates/ai-service/src/offer_config.rs` and `config.rs`).

Both passed all 11 checks on 27 November 2026, on the c7i.metal-24xl
above, for sessions of 512 MiB and one core. They ran a release build of
this tree and a guest that deploy/guest/build.sh built from it:

| | Without the helper | With the helper |
| --- | --- | --- |
| The sleep, through the API | 5.5 s | 5.5 s |
| The wake, through the API | 0.24 s | 0.25 s |
| An exec that wakes the session first | 0.26 s | 0.26 s |
| The guest's clock after the wake | 141 ms behind the host's | 138 ms behind the host's |
| Memory kept, of 512 MiB | 40.5 MB | 40.3 MB |
| The disk the session holds asleep | 57.7 MB | 57.4 MB |

`firecracker_session_over_vsock`, in the same file, starts a session
with no network device, whose guest reaches the proxy over vsock. The
host has no tap device for it, and the guest has `lo` alone. A request
through the proxy arrives and one around it doesn't. After a sleep and a
wake in a backend of its own, the proxy is reached again:

```bash
AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=OUT/vmlinux AI_HOST_FC_ROOTFS=OUT/rootfs.ext4   cargo test -p ai-host --test linux_backends -- --ignored --nocapture firecracker_session_over_vsock
```

It passed on 27 November 2026 on the same c7i.metal-24xl, in 8.6
seconds. Its wake took 1.4 seconds, against 0.2 seconds for a session
with a tap device in the same run; nobody has looked into why.

Templates, the warm pool and Firecracker's jailer have tests of their own
in `firecracker_snapshots.rs`. They need what the sleep tests need, and
for the jailer, Firecracker's `jailer` from the same release, run as
root on a host with cgroup v2. Run them one at a time, since they time
starts:

```bash
AI_HOST_FIRECRACKER=/usr/local/bin/firecracker AI_HOST_KERNEL=OUT/vmlinux \
AI_HOST_FC_ROOTFS=OUT/rootfs.ext4 \
  cargo test -p ai-host --test firecracker_snapshots -- --ignored --nocapture --test-threads 1
AI_HOST_JAILER=/usr/local/bin/jailer AI_HOST_FIRECRACKER=/usr/local/bin/firecracker \
AI_HOST_KERNEL=OUT/vmlinux AI_HOST_FC_ROOTFS=OUT/rootfs.ext4 \
  cargo test -p ai-host --test firecracker_snapshots -- --ignored --nocapture --test-threads 1
```

With `AI_HOST_JAILER` set, every VM in these tests, and in the Firecracker
tests of `linux_backends.rs`, runs under the jailer.
`AI_HOST_FC_VSOCK=1` runs the warm pool's test with no network device.

- `firecracker_sessions_start_from_a_template` times five sessions that
  boot, from the request to a shell that runs `true`: the create, the
  start and the command. It builds the template, then times six sessions
  that start from it. In two of them it reads 32 bytes of
  `/dev/urandom`, 32 bytes from `getrandom`, the boot ID, the machine
  ID, the host name and the clock, and fails if any of the first four
  match. One restored session runs a command as the session's user in
  its cgroup at its process limit. It writes its workspace, fetches a
  page through the proxy and fails to connect around it. Then it sleeps,
  wakes, stops, and has a checkpoint taken. Each session ends with no
  Firecracker process, cgroup, mount, tap device or VM folder left.
- `firecracker_warm_pool_hands_out_paused_guests` fills a pool of 2 and
  prints what each paused guest holds, its `Rss` and `Pss` from
  `smaps_rollup`. It times two sessions that take one, checks that the
  two share no randomness and that each writes its own workspace, and
  waits for the pool to fill again. One sleeps and wakes, and everything
  ends with nothing left.
- `firecracker_vsock_session_from_a_template` starts a session with no
  network device from a template. The guest has `lo` alone, reaches the
  proxy over vsock, sleeps, wakes and reaches it again.
- `firecracker_template_that_cant_refresh_boots_its_sessions` removes
  perl and python3 from a copy of the image with `debugfs`, builds its
  template and a warm pool of one. The first session's guest from the
  pool refuses its adoption, since it can't reseed; that session boots,
  and so does the next, with a boot ID of its own. The template then
  counts as failed, its warm pool is empty, and nothing is left once the
  sessions end.
- `firecracker_jailer_confines_the_vmm` boots a session under the jailer
  and checks Firecracker's user and group, that it is PID 1 of a PID
  namespace of its own, and that every thread has a seccomp filter. It
  checks what its chroot holds, that a file of the host's can't be read
  through its root, and its cgroup's memory, CPU and swap limits. The
  guest sees only `vda` and `vdb`, and no file in it holds the host
  file's random contents. A process in the 512 MiB guest asks for 2 GiB:
  the guest's kernel stops it, the cgroup's `memory.peak` stays under its
  limit, and the VM still runs commands. Ending the session leaves no
  process, mount, cgroup, tap device or chroot.

They last ran on 29 November 2026 on a c7i.metal-24xl spot instance under
Ubuntu 24.04, with host kernel 7.0, Firecracker 1.18.0, and a guest that
`deploy/guest/build.sh` built from this tree. Its kernel matches
`pins/guest.tsv`; its image doesn't, since its `ai6529-init` is newer.
Sessions had 512 MiB, one core and a 256 MiB workspace, and the tests
were debug builds. The times are from the request to a shell that ran
`true`:

| | Without the jailer | Under the jailer |
| --- | --- | --- |
| Booting, 5 sessions | Median 780 ms, 660 to 786 | Median 600 ms, 588 to 608 |
| Of that, the backend's boot | 573 to 585 ms | 573 to 593 ms |
| From the template, 6 sessions | Median 78 ms, 71 to 318 | Median 90 ms, 83 to 97 |
| Of that, the backend's restore | 44 to 51 ms, of which the load took 12 to 18 | 62 to 71 ms, of which the load took 20 to 26 |
| Building the template | 4.2 s | 4.2 s |
| The template on the disk | 38 MB, for 512 MiB of memory | 38 MB |

Before the backend read a new template's files into the page cache, the
first session from it took 206 to 278 ms in the backend, and the ones
after it 42 to 69 ms. Two guests restored from one template differed in
all four of `/dev/urandom`, `getrandom`, the boot ID and the machine ID.
Each guest's kernel logged `random: crng reseeded due to virtual machine
fork` before its adoption. A restored session's sleep took 3.6 to 4.7 s
and its wake 0.26 to 0.27 s; one wake, in an earlier run, took 1.2 s.

Under the jailer, Firecracker ran as user and group 6,529,180, the
session's slot, as PID 1 of its own PID namespace, with seccomp in
filter mode on every thread. Its chroot held `dev`, `run`, its own copy
of Firecracker, its PID file, its two sockets, the kernel, the image and
the workspace, and its mount namespace had the chroot alone. In the
guest, a 2 GiB allocation was killed, with exit code 137, and the VM's
cgroup peaked at 540,471,296 bytes against its limit of 603,979,776.

The warm pool's test kept two paused guests. Each held 3.5 to 3.7 MB
resident. Its proportional share was 2.0 to 2.2 MB without the jailer,
where the pool's Firecrackers share their program's pages, and 3.5 to
3.7 MB under it, where each runs a copy of its own. The template's memory is
the host's page cache, which every session of the template shares. A
session that takes a guest from the pool moves its process into the
session's cgroup, and with a tap device renames the pool's tap device to
the session's and gives it its address. That hand-over took 63 to 74 ms
with a tap device and 14 to 23 ms with none:

| From the request to a shell | With a tap device | With no network device |
| --- | --- | --- |
| From the warm pool, without the jailer | 163 and 246 ms | 69 and 72 ms |
| From the warm pool, under the jailer | 120 and 124 ms | 65 and 73 ms |

So on this machine a guest from the pool with a tap device started later
than a restore from the template, and one with no network device about
as fast. Sessions from the pool slept and woke, and those
with no network device reached the proxy over vsock.

`sleep-test.sh` passed all 14 checks four ways, with this build's
service and a guest built from this tree. It ran on its own and through
the sandbox helper. It ran again both ways with `BEFORE=` a build of the
release before this change, which put session `a` to sleep.
The service ran each VM under the jailer, and started sessions from
templates. Through the API, from the request to a command's answer:

| | Without the helper | With the helper |
| --- | --- | --- |
| A session that boots, `a` | 654 ms | 641 ms |
| Sessions from the template, `b` and `c` | 115 and 89 ms | 109 and 93 ms |
| The wake of `a` | 221 ms | 206 ms |
| The wake of an `a` the release before put to sleep | 267 ms | 262 ms |

In one of two runs through the helper, the template's build, which took
9.4 s there, hadn't finished when the test stopped the helper. So `b`
and `c` booted, in 649 and 616 ms, while the new helper built it again.
After an `a` the release before started, `b` and `c` boot as well, since
`b` starts the first build.

The VM runner checks its config on its own, with no VM. On a Mac:

```bash
deploy/release/macos/vm/build.sh target/vm
target/vm/6529-ai-vm self-test
```

It prints one line per case and ends with `all 29 passed`. The cases
refuse a network device, a shared folder, too many cores or too much
memory, paths that climb out, a socket path over 103 bytes and folders
others can write to. For a VM that sleeps, they refuse a state file or a
restore file outside the session's folder, a missing machine identifier
file, and a restore from a file that isn't there.

The Mac backend's test, after `deploy/guest/build.sh OUT` on aarch64
Linux, with OUT's `Image` and `rootfs.ext4` copied to the Mac:

```bash
AI_HOST_VM_RUNNER=$PWD/target/vm/6529-ai-vm AI_HOST_KERNEL=OUT/Image \
AI_HOST_VZ_ROOTFS=OUT/rootfs.ext4 \
  cargo test -p ai-host --test mac_backend -- --ignored --nocapture
```

It boots a session and checks the guest's kernel on 64-bit ARM, its user,
cgroup, cores, and that its only network device is the loopback. It
checks the workspace the guest formatted, the overlay over the image and
the process limit, and copies a file in and out. It fetches a page
through the proxy over the VM's vsock, gets HTTP 403 for a host the
session's list leaves out, and checks that a direct connection fails
within 4 seconds. It checks that a command past its timeout is killed in
the guest. It takes a checkpoint while the session runs and another after
it stops, with the same SHA-256, and restarts the session. It restores
the checkpoint into a second session under TLS recording, whose guest
must trust the proxy's authority, and checks that a main process's exit
code is the session's. It passed on an EC2 Mac with an Apple M1 and macOS
15.8.3, with the kernel and image of `Image-arm64` and
`rootfs-arm64.ext4` in pins/guest.tsv. Its first session was created
and started in 0.99 seconds, and the test ran in 7.9 seconds in all.

The same file's `vz_session_sleeps_and_wakes` runs the Linux sleep
tests' steps on a Mac, and checks that a session started without a
sleep policy can't sleep there. It needs a user signed in at the Mac's
screen, with the screen unlocked, since Apple's framework makes the
saved state's key in the Secure Enclave for that user; run it from that
user's session. On 27 November 2026, on the EC2 Mac above, it ran from a
LaunchAgent in the GUI session of a user whose screen was locked. The
VM booted ready to sleep, the framework's check that it can save passed,
and the save failed with "Internal Virtualization error. The virtual
machine stopped unexpectedly." The system log showed the key's creation
refused with `errSecInteractionNotAllowed`. A session slept and woke
at an unlocked screen through the app on 5 December 2026
(`deploy/release/test-macos-sleep.sh`, below). In the same run
`vz_session_end_to_end` passed, its first session created and started
in 0.65 seconds, with the pinned arm64 image whose `ai6529-init` was
this build's.

On 29 November 2026 the release test of `0.1.0-rc.7` tried a sleep
through the API on the same Mac. It tried from the unsigned app and from
the signed, notarized disk image, whose VM runner carries the
virtualization entitlement. Its user's screen was locked again, and each
save failed the same way, with `errKCInteractionNotAllowed` (-25308) in
the system log.

The Windows backend's test, on Windows with Windows Hypervisor Platform
on, as any user, after `deploy/guest/build.sh OUT` on x86_64 Linux, with
OUT's `vmlinux` and `rootfs.ext4` and an `openvmm.exe` from
`deploy/release/build.sh windows-x64-cpu` copied to `C:\guest`:

```text
set AI_HOST_OPENVMM=C:\guest\openvmm.exe
set AI_HOST_KERNEL=C:\guest\vmlinux
set AI_HOST_OPENVMM_ROOTFS=C:\guest\rootfs.ext4
cargo test -p ai-host --test windows_backend -- --ignored --nocapture
```

It runs the Mac test's steps against OpenVMM, with the real egress proxy
in the test's process, on the guest's kernel for x86_64. It passed on
Windows Server 2025 on a c8i.xlarge with AWS's nested virtualization,
with OpenVMM 0.5.0, as SYSTEM and as a user who isn't an administrator,
whose sockets were in its own `AppData\Local`. It created and started its
first session in 2.2 to 2.4 seconds, and ran in 17 to 21 seconds in all.

## The chat page's JavaScript tests

`crates/ai-web/js-tests/` tests the page's modules that need no browser.
They cover the Markdown renderer, the split of a model's thinking from
its answer, and the grouping of models. They cover how the page reads a
chat stream and builds the messages it sends. They also cover the words
the Provider and Keys screens use for sizes, times and states, and the
request bodies those screens send. `grant.test.js` checks the signing
flow. The page checks a draft itself, and the test runs that check on the
typed data the service drafts and on each way a bad one differs, a draft
for another network among them. It also covers join codes, which count
on one network, pasted signatures, and the rule that a late answer from
a wallet or the service never reaches a newer flow.
`read-aloud.test.js` covers the words Read aloud says, without a
reply's code blocks, link addresses and markdown marks, and the pieces
it asks the server for, cut where the server's speech route cuts.
`network.test.js` covers the Network section's serving row, a
provider's other offers, and the words for another provider's proof of
holding. It covers how the chat's model list marks a model another
computer serves, and the note under the message box. It covers the add
form's checks, each provider's source and round trip, and the words for
what a provider offers and whom it serves. It checks when a change asks
first: leaving Tor, adding a provider, offering more models, and
serving more requesters, each in the words it says. `first-run.test.js`
covers Start, and the page both ways round `[network] show_in_page`:
with it false, Start's and Chat's words name no network, provider or
account, and the Provider screen leaves out the Network and Other
providers sections. It also checks what Start says on a processor the
engines can't run on, and the estimate on Macs of 24, 32 and 36 GB. `upstreams.test.js` covers Settings, Models from
other companies: the words before a key, the form's checks, how a key's
state shows, and how Chat names a closed model with its company.
`tools.test.js` runs Tools in Chat's loop against a scripted model: a
call and its result going back, the step limit, a failed call, an
unknown tool and Stop, and the words for each state. `mcp.test.js`
checks which of the person's MCP servers' tools Chat gives a model. Each
asks first unless the person said it needn't, whatever its hints say,
and a server's tool can't take a built-in tool's name. It
also checks a waiting MCP call's words and preview, the add form's
parsing, and the config snippets for each platform. It also checks the
cap on each reply, a quarter of the model's context and 8,192 tokens at
most, and that a reply cut at the cap runs no call and says it was cut.
`loras.test.js` covers LoRAs on the Image screen. It checks which LoRAs
the picker lists for a model of known and of unknown family, and the
strength's text. It also checks the request and caption with a LoRA,
the checks before a file is sent, and the words after an add and before
a delete.
`guest.test.js` covers the Linux guest's words: when turning sessions on
asks first, the question with the guest's size, license and source, its
row's words in each state, and when a failed offer offers Try again.
They use Node's own test runner and no packages:

```bash
node --test "crates/ai-web/js-tests/*.test.js"
```

They pass with Node 24.16.0 on Windows, from Git Bash and from
PowerShell. Older Node releases were not tried. The run prints one line
per test, then the totals; `fail 0` means every test passed.

The modules carry JSDoc types, and TypeScript checks them without
writing anything. npm fetches TypeScript 6.0.3 into its own cache; no
part of it goes into the repository or the binary:

```bash
npx -y -p typescript@6.0.3 tsc -p crates/ai-web/tsconfig.json
```

It prints nothing and exits 0 when the types hold. The management API's
answers are typed by `static/api-types.d.ts`, which a test in `ai-api`
generates from the Rust types with the `ts-rs` crate. The test fails when
the file differs from the types, and says how to write it again:
`AI_WRITE_PAGE_TYPES=1 cargo test -p ai-api page_types`.

Rust tests in `ai-web` check the page's files. Every file under
`static/` is served, and so is every module the page imports. The
Content-Security-Policy stays strict. Each file copied from the 6529
validator keeps the SHA-256 that `copied.tsv` records, and a changed copy
says what changed. `ai-keys` checks its own `copied.tsv` the same way,
for every Rust file copied from the validator, and fails for a file of
its `src/` that has no row. `ai-net` checks its `copied.tsv` too.

## MCP with the official SDKs

[deploy/mcp/e2e.mjs](../deploy/mcp/e2e.mjs) drives a running 6529 AI's
`/mcp` with the official MCP TypeScript SDKs: the 1.x SDK, which speaks
the 2025 versions, and the 2.x client, which agrees on 2026-07-28. Each
connects over HTTP, and through `6529-ai-cli mcp` as a command. It reads
a page, lists the shared folder, and writes a file after answering yes
as the page would: through the management API, with the owner token
from `run/api.json`. It checks that a refused delete doesn't run and a
made-up key gets HTTP 401. The SDKs install in a folder of their own:

```bash
npm install --prefix DIR --ignore-scripts @modelcontextprotocol/sdk@1.32.2 @modelcontextprotocol/client@2.4.0
```

With the service running, **Read web pages** and **A folder** on, a
folder that holds `notes.txt` shared with MCP apps, the MCP server on,
and a key made with MCP allowed:

```bash
AI_6529_MCP_KEY=6529ai_... node deploy/mcp/e2e.mjs DIR/node_modules DATA_DIR 6529-ai-cli
```

On Windows Server 2025 on 29 November 2026 the script passed against
this build. On 30 November it passed 25 of 25 against `0.1.0-rc.8`'s
amd64 `.deb`, signed disk image and signed installer, and on 4 December
against `0.1.0-rc.9`'s. Claude Code, run
here through an SSM port forward to the `.deb`'s port, called
`list_files`, `read_file` and `read_page` with `claude -p` and an MCP
config naming `http://127.0.0.1:PORT/mcp` and the key. The forward's
local port must be the service's own: the service refused a request
whose address named another port.

## The network by hand

On one machine, services on 127.0.0.1 make a network: providers and a
requester, each with its own config and data folder, the same
`[network] name`, `transport = "direct"`, and the requester's
`providers` listing the providers. `6529-ai-cli --data DIR network` on a
provider prints the entry other computers list it with. A provider
serves once an authorization that lists
its serving key is signed. Sign it on the Keys screen, or with
`6529-ai-cli --data DIR account link-test-wallet FILE`, where FILE holds
a test account's secret of 64 hex digits. A provider's engines can be real
ones, or any program that answers their routes, attached with `url` in
`[[serve]]`. With `offer = ["*"]` every model the provider serves goes
on the network. Then:

1. `GET /v1/models` on the requester lists each model as
   `<name>@<8 hex>`, with `owned_by: network`, its modality and its
   providers.
2. A chat request to the requester streams the provider's reply, and the
   last chunk's `x6529` names the provider and holds its receipt.
3. With `x6529.provider` naming the first provider's peer ID, stopping
   that provider mid-stream moves the reply to the second, and the stream
   carries a chunk with `continued: true`.
4. The Provider screen's Network section, on each service, shows the
   peers, the listed providers with each one's state, the models and the
   counts.
5. The AWS smoke test's network section runs on any machine with bash,
   curl and Python 3.9 or later. Run against the requester's data
   folder, it sends every route to the provider:

   ```bash
   sudo DATA=DIR WAIT_NETWORK=1 deploy/aws/smoke-test.sh
   ```

   Its local checks then fail where the folder has no `bin/6529-ai-cli`
   or engine.

This has run on Windows Server 2025, as
[ARCHITECTURE.md](ARCHITECTURE.md) says under "What has run", with
`DATA` and no `sudo`. Between machines it ran on seven AWS instances in
two regions, which [deploy/aws/README.md](../deploy/aws/README.md) sets
up. There a requester also started a Firecracker session on another
instance with `POST /ai/v1/network/sessions`, and forwarded a port to
it. It checked another instance's pin with `POST /ai/v1/network/hold`.
It sent a gVisor session's traffic out through a third instance with
`egress_provider` in the session's policy. Its "The network run" section
has the results. No script runs those three: they were run by hand
with curl.

### Tor on this machine

`tests/tor.rs` ran against the live Tor network on one Windows Server
2025 machine on 15 November 2026, each computer with a fresh data
folder, so every Tor client started with no directory. Over four runs,
it printed these times:

| What | Times |
| --- | --- |
| Tor's bootstrap, first start | 8.6 to 27.8 s, over 9 clients |
| The onion service running or reachable, from the provider's start | 213, 324, 342 and 365 s |
| A new onion connection, once the requester's Tor had connected | 5.5, 7.6, 8.1, 10.0 and 21.7 s |
| A direct connection on loopback | 24 and 25 ms |
| First token over a warm onion connection, 5 requests in each of 2 runs | 2,112 to 3,580 ms, median 2,952; then 1,189 to 1,488 ms, median 1,263 |
| First token over a direct connection on loopback, the same way | Medians of 44 and 45 ms |
| libp2p's ping over the onion connection, 4 samples in the second run | 443 to 585 ms, against 1 ms on loopback |

The onion service takes minutes because Arti's uploads of its descriptor
to the directories timed out at first: "6 descriptor upload(s) failed:
Timeout exceeded" in one run. A request needs at least two round trips
before its first token, one to agree on the protocol of the new stream
and one for `open` and `accepted`. Two services on Tor gave times of the
same kind, as BUILDING.md says under "Over Tor". Nothing here measured a
provider and a requester on two machines, or on a home connection.

## Formatting and lints

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

[rustfmt.toml](../rustfmt.toml) sets the format. Both pass on Windows,
where clippy skips the Linux-only code.

## The AWS smoke test

[deploy/aws/smoke-test.sh](../deploy/aws/smoke-test.sh) sends real
requests through the service's API. It runs on an instance that
[bootstrap.sh](../deploy/aws/bootstrap.sh) or
[bootstrap-mac.sh](../deploy/aws/bootstrap-mac.sh) set up. It reads the
URL and the owner token from `/opt/6529-ai/run/api.json`, so it runs as
root. It picks models from the API's own list by modality, so one script
covers the GPU demo, the CPU test and the Mac test.

It checks, in order:

1. The chat page at `/`, and HTTP 401 for a request without a key.
2. `/ai/v1/status`, and the list of models.
3. A chat answer from each chat model this computer serves, and code
   from the coding model.
   A reply with no text fails, so a model that spends all its tokens on
   hidden reasoning fails.
4. An image, which must come back as a PNG, and a question about it to a
   model that reads images.
5. Speech to text on `samples/jfk.wav` from the whisper.cpp source
   archive that bootstrap.sh keeps.
6. With a text-to-speech model served: two sentences of 16 words spoken. The
   WAV must hold at least 3 seconds with an RMS level above -45 dBFS.
   With a speech-to-text model served too, its transcript of the WAV
   must hold at least 80% of the words.
7. `/ai/v1/offers`, that no offer beside inference failed, and
   `6529-ai-cli offers`.
8. With the IPFS offer on: HTTP 403 for a call to Kubo's RPC API
   without the secret. Then a small file added through that API with the
   secret from `/opt/6529-ai/keys/kubo-api.secret`, which goes to curl on
   its standard input, pinned through the service, listed, and proved.
   The proof's block must hash to the CID and equal the file.
9. With the VM offer on and the busybox image in place: a gVisor session
   that fetches `http://example.com/` through the egress proxy, and the
   request in its egress records. A direct connection from the session
   to the site's address must fail. Then a checkpoint, and a stop whose
   record holds at least one egress record.
10. With the internet access offer on: proxy credentials, a fetch of
   `http://example.com/` with them, the records, and the end of that
   access.
11. With `[network]` on: the network's name, this computer's peer ID,
    its peers, and whether it serves; a computer still waiting for an
    authorization fails. It waits up to `WAIT_NETWORK` minutes, 5 unless
    set, for a model only another computer serves. None counts as a
    failure once the computer has a peer, or with `EXPECT_NETWORK=1`.
    Then it sends requests to such models: a chat answer from each chat
    model, a streamed reply, and a completion. A tool call with
    `tool_choice: "required"`, then an answer that uses the tool's
    result. Two embeddings, an image that must be a PNG, and speech to
    text. Each reply's `x6529` must name another computer's peer and
    hold a receipt.

It prints one line per check, `ok` or `FAIL` and what it saw, then
`N passed, M failed`. It exits 0 only when nothing failed. The image it
makes stays at `/opt/6529-ai/run/smoke.png`.

Nothing in `deploy/aws/` starts the smoke test on its own. bootstrap.sh's
last log line names it, and you run it on the instance, which
launch.sh unpacks into `/opt/6529-ai-repo`. These commands run on Linux
and macOS. From a shell on the instance, which `aws ssm start-session
--target INSTANCE_ID` opens:

```bash
sudo /opt/6529-ai-repo/deploy/aws/smoke-test.sh
sudo WAIT_READY=60 /opt/6529-ai-repo/deploy/aws/smoke-test.sh
```

`WAIT_READY=MINUTES` first waits, up to that long, until every engine is
ready or failed, for a model the service is still downloading or loading.
`DATA` names another data folder than `/opt/6529-ai`.

The smoke test has passed on an AWS CPU instance with `cpu-test.toml`,
and on a c7i.metal-24xl with `firecracker-test.toml`. With Firecracker
it boots the guest image, and checkpoints, suspends and resumes the
session. On 14 November 2026 it passed on seven instances of one
network, its network section included. They were Intel and Graviton
CPU instances with `registry-cpu.toml`, the c7i.metal-24xl, an L40S, 8
H100s, 8 A100s in another region, and an EC2 Mac with an Apple M2 on
macOS 15.8.2. The VM section needs Linux, so the Mac ran the rest. It
does not cover gateway mode, hosting sessions, an upstream,
`announce = true` or the guard.

[deploy/aws/run-config.py](../deploy/aws/run-config.py), which writes
the launch's values into an instance's config, checks itself against
every config in its folder, with Python 3.11 or later:

```bash
python3 -I deploy/aws/run-config.py --self-test
```

It ends with `run-config.py: 14 configs written and read back`.

## vLLM on AWS

[deploy/aws/vllm-test.sh](../deploy/aws/vllm-test.sh) runs on an
instance bootstrap.sh set up with one of the two `registry-vllm-*.toml`
configs. For each model it is given it writes one `[[serve]]` entry into
the config the service runs, restarts the service, and waits until the
engine is ready. Then it runs smoke-test.sh, asks the vLLM engine's own
port for `/v1/models`, `/metrics` and `/invocations` without its key,
and runs [bench-chat.py](../deploy/aws/bench-chat.py) at 1, 8 and 32
streaming requests at once through the service's API. The one-GPU run:

```bash
sudo /opt/6529-ai-repo/deploy/aws/vllm-test.sh foundation-sec-8b-reasoning-q8_0:32:131072 \
  foundation-sec-8b-reasoning-safetensors:64 foundation-sec-8b-reasoning-safetensors:64::--quantization,fp8
```

Each model is `NAME:PARALLEL:CONTEXT:ARGS`, the last three optional;
ARGS are flags with commas between them, such as
`--quantization,fp8`. The benchmark's lines go to
`/opt/6529-ai/bench.jsonl`. [docs/models.md](models.md) has the
results.

## The benchmark

[benchmarks.md](benchmarks.md) gives the suite, its results and how to
run it. Its Rust tests sit in `crates/ai-cli/src/bench/`. They cover
the options, the summaries and their quantiles, the file's format and
the check `bench table` runs on it, and the tables. They also read a
stream, and make the minute of audio from a shorter or longer WAV file.

On 29 November 2026 the suite ran against `0.1.0-rc.7` on a c8i.xlarge
and a c7g.xlarge, 8 GB each, a g6.xlarge with an NVIDIA L4, and an EC2
mac2.metal. The Linux machines ran [deploy/aws/bench.sh](../deploy/aws/bench.sh);
the Mac ran the same steps over SSM. The two 8 GB machines ran it three
times. In the first run the bench lost the service when the kernel
killed llama-server and systemd started the service again with a new
owner token, so every later part failed. The bench now connects again
and records the restart as the model's result. The second runs got
HTTP 503 "qwen3-0.6b did not answer" on one of the 43 chat requests on
each machine, within 0.5 s; the service's log said "error sending
request". The third runs had no such error, and their files are the
published ones.

`GET /metrics` then ran on the c8i.xlarge with a real llama-server.
This repository's `6529-ai` took the place of the package's, with
`[metrics] enabled = true` in its config, and a short run of the bench
served qwen3-0.6b at 1 and 8 streams. A request with no key
got HTTP 401, an app key without the scope HTTP 403, and a key made
with `keys create prometheus --metrics` the text. The text counted the
12 chat requests by route, model and status, with 12 times to first
token and 12 rates, and 1 request in flight while the run went on. It
held neither key, nor the prompt, a path or an address. During the run
it showed llama-server's resident memory at 5,407,313,920 bytes. The fit
check counted 1,544,851,179 bytes for the model: its files, and the
working memory of a smaller context than the 40,960 tokens llama-server
took. A chat with the metrics key got HTTP 404 there,
since no model was served at that moment; `crates/ai-api/tests/metrics.rs`
checks its HTTP 403 with a served model. Nobody has read `GET /metrics`
on a Mac or on Windows.

## LoRAs on a GPU and on a Mac

[install/loras.md](install/loras.md), "How it was tested", gives the
LoRA test's runs and results: SDXL base with two public SDXL LoRAs, on
an AWS g6.4xlarge with an NVIDIA L4 and on an EC2 Mac with an M1. Each
run built sd-server from the pinned source as `deploy/aws/bootstrap.sh`
does, and 6529 AI from this repository, then called the routes with
curl and compared the images with Python. The scripts that drove them
are not in this repository.

The signed disk image of `0.1.0-rc.6` ran the same routes on that Mac
at 512 by 512. Before them it ran the fit check: a model bigger than the
Mac gives models was refused, then held back at start.
[deploy/release/README.md](../deploy/release/README.md), under "Where
`0.1.0-rc.6` ran", gives what each showed.

## PyTorch models

`crates/ai-api/tests/pytorch.rs` serves pytorch models through the
image route, against a backend that runs each session's commands on this
computer, with models in plain Python, so it needs Python 3 and no
PyTorch. It skips where no Python 3 runs; `AI_TEST_PYTHON` names one. It
checks the reply, the seed's effect, and a module the code imports from
beside it. It also checks the session's limits and policy, the
refusals, the engine's key, a session made again after a stop, and that
the same files give the same checkpoint. A model that never returns gets
HTTP 504 at a limit of 2 seconds, with its session ended and made again
by the next request. An app key can't start a `pt-` session, and the
engine replaces a `pt-` session it didn't make.

[deploy/aws/pytorch-test.sh](../deploy/aws/pytorch-test.sh) runs a
6529-ai of its own with the VM offer on gVisor, and prints one line per
check:
- it makes the image with mmdebstrap, Debian 13 with `python3-torch`,
  and makes the models' weights with random values in it;
- a model of 3 small layers lists `unconditional` and makes a 64 by 64
  PNG. The same seed gives the same PNG and another seed another, it
  makes 2 images at once, and `n` = 5 is refused;
- its session's policy allows no host, and from inside it a name, a
  documentation address and the metadata service are each refused;
- a model whose code raises answers HTTP 500 with the traceback's end;
- a session ended through the API is made again by the next request;
- a model whose code never returns answers HTTP 504 at `TIMEOUT`
  seconds, 60 unless set, and so does one that also ignores SIGTERM. Each
  time its session is ended, no process of it is left on the host, and
  the next request makes the session again;
- with `BIG=1`, a UNet of 94.5 million parameters at 64 by 64 by 4
  latents, with a decoder of 21.1 million to 512 by 512, makes images at
  50 DDIM steps, timed;
- the service ends the model's session when it stops.

```bash
sudo BIN=target/release/6529-ai RUNSC=/opt/6529-ai/bin/gvisor/runsc BIG=1 deploy/aws/pytorch-test.sh
sudo HELPER=1 BIN=target/release/6529-ai RUNSC=/opt/6529-ai/bin/gvisor/runsc BIG=1 deploy/aws/pytorch-test.sh
```

On 29 November 2026 it ran on an AWS c7i.8xlarge: 32 vCPUs of an Intel
Xeon Platinum 8488C, 64 GiB and Ubuntu 24.04. It ran a release build of
this tree, runsc from `pins/binaries.tsv` and PyTorch 2.6.0 from Debian.
The image took 1.2 GB. Sessions had 8 cores. With the sandbox helper:

| Session memory | Checks | The 3-layer model, first request, session made | The same again | The 94.5M model, first request, session made | One 512 by 512 image | Two at once |
| --- | --- | --- | --- | --- | --- | --- |
| 8,192 MiB | 16 of 16 | 9.6 s | 2.7 s | 36.1 s | 13.1 s | 19.0 s |
| 4,096 MiB | 16 of 16 | | | 35.7 s | 14.0 s | 18.9 s |
| 2,048 MiB | 15 of 16 | | | 32.6 s | 14.2 s | killed for memory |

At 2,048 MiB, two images at once passed the session's memory, and the
request got HTTP 500 saying so. The same tests without the helper, at an
earlier commit of this branch with a UNet of 128.6 million parameters,
passed 16 of 16, at 15.4 s for one image.

Later the same day, a release build with the session's own `timeout`
passed 20 of 20 checks with and without the helper, with `TIMEOUT=30`
and the small models. The run that never returned answered HTTP 504
after 38 s, its session made first, and the one that ignored SIGTERM
after 35 s, 5 s past the limit.

Not tested: a Mac, Windows, Firecracker, a GPU, a model served to others
on the network, and the page's Seed and Steps fields in a browser, which
only the JavaScript tests cover.

## The content check

[scripts/scrub_check.py](../scripts/scrub_check.py) looks for anything
that must not be published: secrets, infrastructure names and addresses,
open decisions, and identities. It reads the working tree's tracked
files and new files that git does not ignore:

```bash
python -I scripts/scrub_check.py --strict
```

It prints how many files it read, then each finding, masked. A clean run
ends with `OK: 0 finding(s) to fix`. `--strict` also fails on findings
marked pending, and is the check before publication. `--history` reads
every commit reachable from a local ref. `--self-test` runs the rules
against built-in samples. `--denylist FILE`, or the file
`SCRUB_DENYLIST` names, adds terms of your own, such as names, that
never go in the repository. A line that is fine to publish carries a
`scrub-check: allow(<rule>)` marker with the reason. It exits 0 when it
finds nothing, 1 for findings, and 2 for a usage or git error.

## The writing check

[scripts/check_writing.py](../scripts/check_writing.py) reads Markdown
pages for patterns in their wording: banned and flagged words, hedges,
long sentences, long table cells and more. Run it on the pages you
changed:

```bash
python -I scripts/check_writing.py docs/TESTING.md
```

It prints each hit with its file and line, then the counts. Without file
names it reads every page. A hit is a reason to look again: a package
name or a quoted label can be fine. It exits 0 whatever it finds, and 2
for a missing file or a wrong flag.

6529 Writer reads the same pages with the voices and rules in
[.6529-writer.json](../.6529-writer.json). The Writing workflow,
`.github/workflows/writing.yml`, runs it on the lines each pull request
changes. With no file names, `6529-writer check` reads every page the
config selects. It exits 1 while a strict hit stands:

```bash
6529-writer check --diff origin/main
```

## The pin check

[scripts/check_pins.py](../scripts/check_pins.py) checks a cache folder
of downloads against `pins/engines.tsv` and `pins/models.tsv`, reading
the files and never running anything from them. Run it with `-I`, so
Python loads nothing from the current folder:

```bash
python -I scripts/check_pins.py CACHE_DIR
```

It prints one line per file: `ok`, `missing`, `MISMATCH` or `unpinned`.
It exits 0 when every file passes and 1 when one is missing, unpinned or
differs. `--record` writes new SHA-256 values and each row's status back
to the tables. [pins/README.md](../pins/README.md) describes the tables
and the cache's layout. On an empty folder every line is `missing` and
the last line is:

```text
FAIL: 19 file(s) missing, unpinned or different
```

The other pinned files are checked elsewhere. bootstrap.sh checks the
archives in `pins/binaries.tsv` before it unpacks them. The service
checks each catalog file when it downloads it. A unit test ties
`demo-catalog.toml` to `deploy/aws/demo-models.tsv`. The tests above
check the CIDs of `pins/ipfs.tsv`'s files of 1 MiB or less. Nothing
checks its larger files against their SHA-256 or CID: the service checks
each one against its manifest when it fetches it.

## The release list's self-test

`release.py` writes, signs and checks 6529's release list
([updates.md](updates.md)) with Python alone: keccak-256, ECDSA on
secp256k1, and RFC 6979 signing for the test keys. It also checks the
Ed25519 `SHA256SUMS.sig` of 0.1.0-rc.1 and 0.1.0-rc.2:

```bash
python -I deploy/release/release.py self-test
```

The Ed25519 code must accept RFC 8032's tests 1 and 2 and a signature
the Ed25519 key made in AWS KMS, with `release-key-ed25519.pub`. It must
refuse each of them with one bit changed in R, in S, or in the message,
and with the group order added to S. Then, with the test secret `[0x65; 32]`:
keccak-256 of nothing, the address of secret 1, a signature in its low
and high form, DER, and the validator's vote window. A made-up release
then goes through `feed`, `sign-feed`, `verify-feed`, `feed-bundle`,
`withdraw` and `resign` in a temporary folder. These must be refused: one
byte of the list changed, another key, notes over 1,000 characters or
empty, a reason of two lines, a version listed twice, a list breaking a
rule.

The post-quantum co-signature ([updates.md](updates.md), section 3.5)
comes next. Without OpenSSL, the self-test checks that
`release-key-pq.pub` holds 6529's key and its id, and that the member
goes last and cuts back to the list. It also checks that a misplaced or
empty member is refused, that `resign` drops a member, and that
`sign-feed --secret-file` refuses an end-to-end test list without
`--pq-secret-file`. With OpenSSL 3.5 or later on the PATH, it makes two
test ML-DSA-87 keys and co-signs the made-up release's list. The
signature over the list's `mu` must verify over the whole message, and
the member must cut back to the list `feed` wrote. The key from the seed
`[0x65; 32]` must have the id test-feed builds trust. These must be
refused: one byte of the co-signature changed, a co-signature by another
key, and an end-to-end test list co-signed by another key. Without
OpenSSL 3.5, it prints that it skipped them.

It prints one line a case and exits 0 when every case passes:

```text
ok  list, resign: the same releases, a higher sequence
ok  list, a list breaking a rule is never signed
every case passed; Ed25519 vector 3 checked the key in release-key-ed25519.pub
```

## Automatic updates

The unit tests (updates.md, section 12) run with the Rust and
JavaScript tests above. The end-to-end test installs a release on a
computer of each system and lets it update itself from test lists, as
the cases below say.

### The test's releases and lists

- **The releases.** The test builds three releases with the Cargo feature
  `test-feed` (`CARGO_FEATURES="ai-service/test-feed ai-cli/test-feed"` for
  build.sh). The feature trusts a test key whose secret stays outside the
  repository. The three are `0.1.0-rc.3`, the release under test;
  `0.1.0-rc.3.1`, a good update; and `0.1.0-rc.3.2`, built also with
  `ai-service/test-exit-at-start`, whose service exits as it starts. The Windows installers and the Mac
  disk images are signed through 6529's signing workflow
  (`sign-remote.sh windows-installer` and `macos`), as an update must be.
  `release.py manifest` refuses a test-feed build's packages; the test
  passes `--allow-test-feed`.
- **The lists** are signed with the test key (`release.py sign-feed
  --secret-file`), and served from a private location that only the test
  computers' `[update] url` names. The test releases are listed on the
  channel `endtoend`, which only a computer whose config says `[update]
  channel = "endtoend"` follows.
- **The co-signature.** From `0.1.0-rc.12` on, a test-feed build refuses
  a list without a valid post-quantum co-signature
  ([updates.md](updates.md), section 3.5). It trusts 6529's key and the
  test key, ML-DSA-87 from the public seed `[0x65; 32]`, key id
  `0x1424d792f069405597873acf4f2970d2e8812501`. So every test list is
  co-signed with that key: `sign-feed --secret-file` refuses to sign
  without `--pq-secret-file`, or with another key. OpenSSL 3.5 or later
  makes the key's PEM; its seed is public, so the PEM is no secret:

  ```bash
  openssl genpkey -algorithm ML-DSA-87 -pkeyopt hexseed:$(python3 -c "print('65' * 32)") -out pq-test.pem
  python3 -I deploy/release/release.py sign-feed --feed FEED --secret-file SECRET --pq-secret-file pq-test.pem
  ```

The rules, so a test list can never hide or replace a public release:

1. A test list is never uploaded to the public list's place in the
   releases bucket.
2. Each test list holds every release the public list holds, copied
   unchanged, plus the test's entries. A test list that leaves a public
   release out is never signed. A leaked list with a higher sequence
   raises a real install's floor, and would hide that release from it
   until the next public list.
3. A test list's sequence is its signing time, so the next public list
   supersedes it. The public list is signed again after the last test
   list, so its sequence is the highest.
4. The test's own versions, such as `0.1.0-rc.3.1` and `0.1.0-rc.3.2`, are
   never published on `test` or `stable`, and no build for release is
   ever made with them.
5. A list signed and co-signed with the test keys verifies in a
   test-feed build alone; no release trusts either key.

### The cases

On Windows Server 2025, Ubuntu 24.04 with the amd64 `.deb`, and a Mac
with the app in Applications, each with `0.1.0-rc.3` installed and the
test's `[update]` in its config:

1. **Refusals.** A list whose signature is another list's, then a list
   with a lower sequence than one held: the service keeps the list it
   holds, and the Update screen says why in U3's quiet words. A list whose
   SHA-256 for this computer's file is wrong, then Update now: the file
   is downloaded twice, fails, and nothing installs. A file signed by
   someone else, or unsigned (on Windows and the Mac): the updater
   refuses it, with the result "V couldn't be installed: its ...
   signature ...".
2. **The switch.** With "Install updates automatically" off, a list
   offering `0.1.0-rc.3.1` with its right SHA-256 downloads and installs
   nothing. Turned on, it goes on: the list names another file than the
   one that failed, so the download comes again.
3. **The update.** `0.1.0-rc.3.1` is offered as urgent, so its wait is
   at most 30 minutes. It downloads, installs at the updater's next run
   and passes the watch. The page's strip says "Updated to
   0.1.0-rc.3.1." Its service then downloads its own package, for going
   back, while it is the newest release listed. It does so within 5
   minutes in a test-feed build, 6 hours in a release.
4. **Update now and going back.** `0.1.0-rc.3.2` is offered as urgent,
   since `0.1.0-rc.3.1` is on its 24-hour probation and a release that
   isn't urgent waits for it to end. Update now installs it at once. Its
   service doesn't start, so the updater goes back to `0.1.0-rc.3.1`,
   with the result "0.1.0-rc.3.2 didn't run properly, so 6529 AI went
   back to 0.1.0-rc.3.1." The service doesn't download `0.1.0-rc.3.2`
   again.
5. **Removal.** `apt purge` on Linux, the uninstaller on Windows, and
   the app's uninstall on the Mac leave no updater task, unit, agent or
   folder behind.
6. **No way back** (Windows and Linux). `0.1.0-rc.3` is installed by hand
   while the list already offers `0.1.0-rc.3.2` as urgent, and not
   `0.1.0-rc.3.1`. So `0.1.0-rc.3` is never the newest, and its service
   never downloads its own package. Update now installs `0.1.0-rc.3.2`
   anyway, and when it doesn't run, the result is "0.1.0-rc.3.2 didn't
   run properly, and going back to 0.1.0-rc.3 failed: no package of
   0.1.0-rc.3 is kept on this computer, and 6529 AI hasn't downloaded
   it." ("installer" on Windows).

[deploy/release/README.md](../deploy/release/README.md), under "Where
0.1.0-rc.3 ran", records each run: the logs, `status.json` and
`result.json`.

### The update from the published release

Each release candidate is also checked against the one before it as
6529.io serves it. On Windows Server 2025, Ubuntu 24.04 with the amd64
`.deb`, and the Mac, the published release is installed from 6529.io,
serves `qwen3-0.6b`, chats, makes an app key and signs a browser in.
Its `[update] url` names a copy of the new release list, signed with the
release key and not yet published, at an address only that config
names, with the new release's files beside it. Update now installs the
new release. The test passes when the result is "Updated to VERSION.",
the config, `served.json`, `update.json` and the sign-ins are byte for
byte as before, the app key still chats and the browser is still signed
in. For `0.1.0-rc.9`, whose page keeps its sign-in in the browser's
storage, the test checks instead that the old sign-in no longer works
and a new one does. For `0.1.0-rc.9.1` the test also sets the config's
registry index to `0.1.0-rc.7`'s before the update, and checks that the
new release reads its own. It makes a checkpoint on the old release,
restores it on the new one, and checks that a checkpoint of it has the
same SHA-256. A checkpoint with pax headers is refused by the old release
and restored by the new one. For `0.1.0-rc.10` it also checks where the
network shows. With the `[network]` section that `0.1.0-rc.9.1` wrote,
`GET /ai/v1/session` says `network` false before the update and true
after, and the page shows the network screens with the network off. A
fourth computer on `0.1.0-rc.9.1`, whose `[network]` section was changed
for the network test, takes the same update, and its page shows no
Network section and no network card. On Linux and the Mac, `0.1.0-rc.9.1`'s checkpoint
and its checkpoint with pax headers restore on the new release. For
`0.1.0-rc.11` the copy of the list carries the post-quantum
co-signature ([updates.md](updates.md), section 3.5), which
`0.1.0-rc.10` doesn't check, and the old release updates from it.
deploy/release/README.md, under each "Where VERSION ran", gives the
times.

## The Linux guest's download, end to end

This test installs a build of the Mac app and of the Windows installer
on a computer with no 6529 AI, and drives the service's API as the
Provider screen does. The guest comes from a test location: a second
Kubo on the computer's loopback, holding the folder
`deploy/guest/source.sh` made, with its gateway on port 8090 and its
peers' port 4011. That Kubo made the folder's CID that pins/guest.tsv
names. The config's `[registry]` is changed between the steps:

1. With no agreement yet, turning VMs on fails with "sessions need the
   Linux guest, a 74.6 MB download that 6529 publishes apart from the
   app, ...".
2. `POST /ai/v1/guest` agrees, with the only gateway a closed port and
   IPFS off. VMs show "downloading the Linux guest through the gateways:
   0 bytes of 74.6 MB", then fail after 61 seconds with "the Linux guest
   didn't download: download failed: ... Check that this computer is
   online, then try again".
3. With the gateway on port 8090, turning VMs on again downloads the
   archive over 8 range requests, checks it, unpacks it and starts the
   offer. The images folder holds `debian-13-arm64.ext4`, a hard link to
   the guest's image, whose digest is the image's pin. A session runs
   `uname`, `id`, `python3` and `git` in it.
4. With the guest's folder renamed to `0000000000000000`, as an earlier
   build's would be, no gateway, and the second Kubo as the registry's
   peer, turning IPFS and then VMs on fetches the guest through Kubo. The
   old folder is removed, and a session runs again.
5. On the Mac, the app's `uninstall.sh --data` removes the data folder
   and the guest in it. On Windows, the silent uninstaller removes the
   programs.

On an EC2 Mac with an M1, macOS 15.8.3, the app built from this
repository on 23 November 2026, installed for a user logged in at the
screen, passed every step, twice. The app carries no `guest/`, and
serves the page's `guest-words.js`. In step 3 the download from loopback
took about a second, and the checks and the unpacking 1.6 to 1.7
seconds. In step 4 the fetch through Kubo took 5.8 seconds. The session
reported Linux 6.18.63 on aarch64, Debian 13.7, user 1000, Python 3.13.5
and git 2.47.3.

On a fresh Windows Server 2025 on AWS, a `c8i.xlarge` with nested
virtualization and Windows Hypervisor Platform on, the installer built
the same day, run silently as a local administrator, passed every step.
The install carries no `guest\`. Step 2 failed after 82 seconds with the
same reason. In step 3 the download took under a second, and the checks
and the unpacking 3.9 seconds. `fsutil hardlink list` showed the image
in the images folder and in the guest's folder as one file, whose digest
is the `rootfs.ext4` pin. In step 4 the fetch through Kubo took 10
seconds. The sessions started in 2.8 to 3.9 seconds and reported Linux
6.18.63 on x86_64, with the same Debian, user, Python and git as the
Mac's. The second Kubo there runs from a copy of `ipfs.exe` outside the
install, since `6529-ai-cli stop` ends every program the install runs.

`deploy/guest/publish.sh` ran on a fresh Ubuntu 24.04 `m7i.large` with
Kubo 0.43.1, as 6529's origin would run it. It pinned the folder in 10
seconds once every CID matched the pins, and refused a pin of
`source/` changed by two characters, pinning nothing.
`release.py guest-check` passed on the folder, and `release.py
guest-served` fetched both archives and `SHA256SUMS` through that Kubo's
gateway, each matching.

## The macOS app's test

`deploy/release/test-macos-app.sh` checks `6529 AI.app` on a Mac, run by
the person who uses it, logged in at the screen: launchd's `gui/UID`
domain, where the app loads its LaunchAgent, exists only in that
session. The app must be in `/Applications`, and that person must have
no config and no LaunchAgent of 6529 AI yet. It answers the app's first
question with its argument, `alone` unless given, in place of the
dialog. Then it checks:

1. the LaunchAgent `io.6529.ai` runs the service from the app, the
   config in the data folder names the app's engines and Kubo, and the
   data folder is the person's only;
2. the LaunchAgent `io.6529.ai.menu` runs the app's program with `menu`,
   the menu bar icon, whose log shows its menu, and `6529-ai-cli stop`
   and `start`, which the menu runs, boot the service out and load it
   again;
3. `test-install.sh`: the page, the command line, a registry model
   fetched and answering a chat request, and the sign-in link;
4. a restart with `launchctl kickstart -k`;
5. a second open, which changes nothing and leaves the service running;
6. the app moved to `~/Applications` and opened there, and moved back;
7. a copy on a disk image, which sets nothing up;
8. `uninstall.sh --data`, which leaves no agent, data folder, log or
   process behind, the menu bar icon's included.

It prints one line a check and exits 1 at the first that fails. On an
EC2 Mac with macOS 15.8.2 it passed with `alone` and with `validator`,
in 40 and 49 seconds, `qwen3-0.6b`'s download included, and again with
`alone` on the app that 6529 signed and Apple notarized.

On 6 December 2026, on an EC2 Mac with macOS 15.8.3, the whole script,
steps 2 and 8 included, passed in 327 seconds on `0.1.0-rc.10`'s signed
app, with one change. Step 7 waited 30 seconds for the copy on the
disk image to say it runs from there. With that release's larger app,
the copy's alert came about 2 minutes after the open, and the script
waited until the alert was closed by hand. The run that passed used a
copy of the script that waits up to 300 seconds, as step 7 does since
#36.

The dialog, Gatekeeper's prompts and the drag to Applications need a
person at the screen, or something that clicks as one. On that Mac, a
VNC client on the Mac itself, driven by a script, did it. It downloaded
the signed disk image with Safari, opened it and dragged the app onto
Applications. It opened the app from Spotlight, chose **Open** in
Gatekeeper's question and **Alone** in the app's dialog, chatted in the
page, logged out and logged in. That script is not in the repository.

## A Mac session's sleep through the app

`deploy/release/test-macos-sleep.sh` sleeps and wakes a session through
`6529 AI.app`'s API, run by the app's person from their GUI session at an
unlocked screen: Apple's framework saves a VM with a key it keeps for
that user. It turns the VM offer on, agrees to the Linux guest's
download if needed, and prints one line per check:
- the screen is unlocked;
- a session with a sleep policy, whose process counts in memory, sleeps;
- after `launchctl kickstart -k` restarts the service, it still sleeps;
- it wakes, the same process counts on, and the guest's clock is within
  2 seconds of the Mac's;
- a second wake of the same generation gets `woken`;
- it sleeps and wakes again, as generation 2;
- a session without a sleep policy gets `not_supported` for a sleep.

```bash
deploy/release/test-macos-sleep.sh
```

On 5 December 2026, on an EC2 Mac with macOS 15.8.3 and `0.1.0-rc.9.1`'s
signed app, it passed all 12 checks; deploy/release/README.md has the
figures. The Mac backend's refusal at a locked screen reads `ioreg`'s
console session, which `crates/ai-host/src/vz.rs` tests against what
that Mac printed, locked and unlocked. On the same day, on the same Mac
at a locked screen, a build of this branch with the app's VM runner
refused a session's sleep with HTTP 400, and the session's process
counted on.

On 6 December 2026, on the same Mac, `0.1.0-rc.10`'s signed app passed
every check at an unlocked screen. It slept in 494 ms and woke in about
10 seconds, refused the second wake, slept again as generation 2, and
refused the sleep without a policy. After a reboot left its user at a
locked screen, with `autoLoginUserScreenLocked` set to 1, the same app
refused a session's sleep with HTTP 400, and the session ran on.

## The menu bar and tray icons

The icons' logic has unit tests with stand-ins for the system's tools:

- `crates/ai-cli/src/service.rs`: `stop`, `start` and `service` against
  a stand-in that answers each `launchctl`, `schtasks`, `tasklist` or
  `systemctl` command line in turn and records it. It covers a running,
  booted-out or missing LaunchAgent and a task's last result in any
  language. It covers a service still running after its task ended, a
  stale `api.json`, a refusal and the wait of up to a minute. It also
  covers Linux's refusal and the words for each state.
- `crates/ai-tray/src/menu.rs`: the menu's words and which items work,
  for each state, while Stop or Start runs, and after a failure.
- `crates/ai-tray/src/icon.rs`: the pictures `make_icons.py` draws, the
  size picked for a screen's scale, and the stopped pictures.
- `crates/ai-tray/src/single.rs`: one icon per person, and a copy that
  starts while another ends.
- `crates/ai-mac-app/src/main.rs`: `menu` shows the icon and anything
  else runs the app's script.
- `crates/ai-web/js-tests/update.test.js`: the Settings line for each
  kind of install.

`deploy/release/test-install.ps1` checks the tray icon's task and the
icon in the session it runs in, then `6529-ai-cli stop` and `start`.

On Windows Server 2025 on AWS, a test installer set 6529 AI up. A script
in the session of the account that installed it clicked each item of
the tray icon's menu with the mouse. It found each item from the
menu's window and the icon's log, and checked the service's state and
processes after each click. It ran
for that account as an administrator, through its token without the
administrators' rights, and as a standard account. On an EC2 Mac, a
script in a logged-in account's session ran the menu's commands, checked
the icon's log after each, and checked the icon after a crash and after
a restart. A VNC client on that Mac, driven by a script, then clicked
Stop 6529 AI, Start 6529 AI, Open page and Quit menu for a standard
account logged in at the screen. It checked the icon's log and
launchd's state of the service after each. None of these scripts is in
the repository.

On Windows the service lowers its own token when Task Scheduler starts
it with an administrator's full token (`crates/ai-service/src/lower.rs`;
`cargo test -p ai-service lower` checks the plan on Windows). On Windows
Server 2025 on AWS, a test script read each 6529 AI process's token as
SYSTEM: its account, integrity level and whether the Administrators
group was enabled. It did so after an administrator installed
`0.1.0-rc.4`, and after the updater's install of a test installer over
it, as SYSTEM. It did so again after a restart, and after that
administrator installed the test installer, with
`deploy/release/test-install.ps1` passed, a model, IPFS and a session
running. A standard account
then opened the test installer; a script running as SYSTEM on that
account's desktop typed an administrator's name and password at
Windows' prompt. The script then checked the tasks, each process's token
and that no console window showed, and clicked the tray icon's Stop and
Start. Those scripts aren't in the repository either.

On 6 December 2026 a script clicked the tray icon of `0.1.0-rc.10`'s
signed installer on a fresh Windows Server 2025 on AWS. It read the
menu, and Stop 6529 AI and Start 6529 AI, clicked with the mouse,
stopped and started 6529 AI; Open page opened the page.

## A release's checks beyond the install tests

`0.1.0-rc.10`'s installed packages went through more checks than
`test-install.sh`, `test-install.ps1` and `test-macos-app.sh` make, on
AWS computers and the EC2 Mac. Scripts outside the repository ran them:

- `POST /v1/audio/speech` with `chatterbox-turbo` speaks two texts, of
  14 and 66 words. The check measures each WAV's length and loudness,
  and Whisper writes the audio back as words to compare with the text.
  Windows had no `ffmpeg.exe`, so a Linux computer wrote its WAVs back.
- The page runs in headless browsers that Playwright drives: Chromium on
  Linux and on the Mac, and Edge on Windows. It signs in and shows the network
  screens with the network off, and Read aloud plays a reply's audio.
- The network runs between three computers on one AWS network, with
  the direct transport. Two run the new release, set up through the
  page's routes, and one runs `0.1.0-rc.9.1`, set up through its config.
  Each links its serving key to a throwaway account. Requests go each
  way, whole and streamed. The check reads the receipt of each reply
  from a computer on the new release, and records that the reply from
  the one on `0.1.0-rc.9.1` came with none. It also reads the provider's
  counts of receipts, acks and vouchers, and the receipts in each page.
- With `[chain]` off, as installed, the chain's three routes answer HTTP
  503 `chain_off`, and a watch of the service's connections and DNS
  queries sees nothing go to the chain API. With it on, the service
  reads the chain API's network, rule version and provider records. The
  config is then put back byte for byte, and the routes answer
  `chain_off` again.
- On the Mac, `qwen3-4b-mlx-4bit` answers a chat on MLX, through the
  app's own Python, and the fit check holds it back with a context of
  65,536 tokens.
- After a reboot leaves the Mac's user at a locked screen, a session's
  sleep gets HTTP 400 and the session runs on.

For `0.1.0-rc.11`, with `[chain]` on, the check also makes a wallet
with no $fake6529 and sends `open` for a channel to a provider on the
chain. While the chain's rule version runs no channel operation, the
service answers HTTP 409 `chain_refused`, keeps no channel and leaves
the wallet as it was. The page's Payment channels card names the rule
version. In the network test, one provider then sets prices, and a
request to it that comes with no channel goes to the next provider.

deploy/release/README.md, under "Where 0.1.0-rc.10 ran" and "Where
0.1.0-rc.11 ran", has the results.
