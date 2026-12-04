# Reviewing 6529 AI

Start with [README.md](README.md): what 6529 AI runs, on which systems,
and its status. It is a release candidate with no security audit, and
[SECURITY.md](SECURITY.md) lists every limit known today.

Then read the pages in the order below, which takes about an hour and
covers the code that runs other people's agents, the code that takes
files from outside, and the claims made about both. Each row links to
the page or file that owns the fact.

## Order

| Read | Then check |
| --- | --- |
| [SECURITY.md](SECURITY.md#what-6529-ai-protects-and-how) | The threat table and its limits, then [Known limits](SECURITY.md#known-limits): running others' code, the egress proxy, the API, the network and updates |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#trust-model) | What each part trusts, and the attackers it names: a page in the owner's browser, a malicious agent, an app key, a model host, peers on the network |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#how-a-request-moves) | A chat request, a model download, a VM session and internet access through the egress proxy, step by step |
| [`crates/ai-host/src/privileged.rs`](crates/ai-host/src/privileged.rs) and [`helper.rs`](crates/ai-host/src/helper.rs) | Every command that needs root is planned here and returned, never run, and the sandbox helper refuses what it didn't plan. Compare with [Running others' code](SECURITY.md#running-others-code) |
| [`crates/ai-host/src/runner.rs`](crates/ai-host/src/runner.rs), [`gvisor.rs`](crates/ai-host/src/gvisor.rs), [`jailer.rs`](crates/ai-host/src/jailer.rs) and [`workspace.rs`](crates/ai-host/src/workspace.rs) | Other code that runs as root: runner.rs runs each planned command, gvisor.rs and jailer.rs build runsc's and the jailer's command lines, and workspace.rs packs and unpacks checkpoints. The AWS setup runs them without the helper |
| [`crates/ai-host/src/gvisor.rs`](crates/ai-host/src/gvisor.rs), [`firecracker.rs`](crates/ai-host/src/firecracker.rs), [`vz.rs`](crates/ai-host/src/vz.rs) and [`openvmm.rs`](crates/ai-host/src/openvmm.rs) | How each backend starts a session, what it mounts, and how the session's one network path leads to the egress proxy |
| [`crates/ai-host/src/jailer.rs`](crates/ai-host/src/jailer.rs) and [`template.rs`](crates/ai-host/src/template.rs) | Firecracker under its jailer, in a chroot as a user of its own, and sessions from templates, each reseeded before it runs; [GPUs in sessions](SECURITY.md#gpus-in-sessions) for nvproxy |
| [`crates/ai-api/src/mcp/approvals.rs`](crates/ai-api/src/mcp/approvals.rs) and [`crates/ai-mcp`](crates/ai-mcp) | An app's MCP call that writes, deletes or runs code waits for the person's yes, and Chat asks before a call to the person's own MCP servers; compare with [Tools in Chat](SECURITY.md#tools-in-chat) |
| [`crates/ai-egress/src/policy.rs`](crates/ai-egress/src/policy.rs) and [`records.rs`](crates/ai-egress/src/records.rs) | The proxy resolves each name itself and refuses addresses that aren't public; each record carries `prev`, the SHA-256 of the one before. The tests are in [`crates/ai-egress/tests`](crates/ai-egress/tests) |
| [`crates/ai-api/src/routes.rs`](crates/ai-api/src/routes.rs) and [`auth.rs`](crates/ai-api/src/auth.rs) | The Host check (`invalid_host`), the owner token compared in constant time, app keys stored by their SHA-256, and the Origin and CSRF checks for the page |
| [`crates/ai-models/src/fetch.rs`](crates/ai-models/src/fetch.rs) and [`gguf.rs`](crates/ai-models/src/gguf.rs) | A download is kept only when its size and SHA-256 match its pin, and a GGUF file's tensors are checked before llama-server reads it |
| [`crates/ai-service/src/fit.rs`](crates/ai-service/src/fit.rs) | What the fit check counts for each engine, and the words it holds a model back with |
| [`crates/ai-releases/src`](crates/ai-releases/src) and [docs/updates.md](docs/updates.md) | The release list's signature, its sequence floor and the checks the updater makes before it installs; [`deploy/release/release.py`](deploy/release/release.py) `self-test` checks the same signatures in Python |
| [`crates/ai-net`](crates/ai-net) and [the network's limits](SECURITY.md#the-6529-ai-network) | Providers from the config's list, routes with failover, each provider's lists and limits, and what a peer can make another computer do |
| [docs/specification.md](docs/specification.md) | Each section says whether it is built. Pick a built section and compare it with the code; where they disagree, one of them is wrong |
| [pins/](pins/README.md) and [`deny.toml`](deny.toml) | Every engine source, program and model file pinned by SHA-256 and size; crates from crates.io only, with reviewed licenses. `cargo deny --locked check` runs the second |
| [docs/TESTING.md](docs/TESTING.md) | Every suite, the ignored tests that need Linux, root, Kubo or a GPU, and [What has run](docs/ARCHITECTURE.md#what-has-run) on real machines |
| [deploy/release/README.md](deploy/release/README.md) | How the packages are built and signed, where each release candidate ran, and [what was not tested](deploy/release/README.md#what-was-not-tested) |
| [CONTRIBUTING.md](CONTRIBUTING.md) and [.github/workflows](.github/workflows) | Sign-off, review and merge rules, and what CI and the nightly workflow run |

## Run it

```bash
cargo test --workspace --locked
cargo deny --locked check
python3 -I scripts/scrub_check.py --strict
python3 -I deploy/release/release.py self-test
```

[CONTRIBUTING.md](CONTRIBUTING.md#checks) lists every check CI runs, and
[TESTING.md](docs/TESTING.md) the tests that run only by hand.

## Report what you find

A security issue goes through
[SECURITY.md](SECURITY.md#report-a-vulnerability). Anything else is an
issue or a pull request; [CONTRIBUTING.md](CONTRIBUTING.md) says how.
