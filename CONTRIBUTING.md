# Contributing

6529 AI runs other people's AI agents on a provider's machine, and sends
their traffic out to the internet. A mistake here can give a stranger a
shell on someone's computer. So every claim in a change is tested, the
failure paths included, and nothing secret or identifying is committed.

Security problems go to [SECURITY.md](SECURITY.md), never to a public
issue or pull request.

## Contributing inference

Before you start, check the [help wanted
issues](https://github.com/6529-Collections/6529-ai/labels/help%20wanted). If you
contribute from outside the team, claim an available issue with that label before
preparing a pull request. Start with [`docs/TESTING.md`](docs/TESTING.md).

### Check how the chat page handles an interrupted reply

Use the chat page’s JavaScript tests and a fictional conversation. Start with one
complete reply. Keep the text fixed and change where the stream ends. Compare what the
page displays before and after the interruption.

Record the event order, the last text on screen and the next action available to the
reader. If you find a mismatch, reduce it to a local test with one complete reply as a
control. This project needs no live provider, model download or paid run.

You can give an AI agent this starting prompt.

> Check whether a reader can tell an interrupted response from a complete answer.
> Identify the relevant source and one counterexample to try. Give me a plan, the
> expected result and what remains unverified. Use only public material. Do not post,
> push or take any live action.

Check each suggestion yourself. Share one reproducible example with the revision you
checked and what you ruled out. Combine duplicate findings before submitting a report.
Use [SECURITY.md](SECURITY.md) for sensitive reports.

## Reporting a bug

Report bugs and proposed changes as
[issues](https://github.com/6529-Collections/6529-ai/issues/new/choose).

- Search the open and closed issues first. If the bug is already there,
  add a thumbs-up, or a comment with details the issue lacks.
- Report one bug per issue.
- Report only bugs you have seen happen yourself. A report written with
  an AI tool is welcome when you have reproduced the bug and checked
  every step and detail in it. Do not file unverified findings from an
  AI or automated audit of the code, alone or in bulk.
- Do not post keys, tokens, seed phrases, private messages or other
  people's personal data.
- Without a GitHub account, post in the
  [6529 Tech Feedback wave](https://6529.io/waves/e933d8d6-0c78-4e8f-aa12-f67d8c11b4dc) <!-- scrub-check: allow(link-6529): the public 6529 Tech Feedback wave, the route for people without GitHub -->
  on 6529.io. The wave is public, so a security problem never goes
  there; use the private routes in [SECURITY.md](SECURITY.md).

## Before you start

For now, maintainers accept pull requests from outside the team only for
issues labeled
[`help wanted`](https://github.com/6529-Collections/6529-ai/labels/help%20wanted),
bug fixes included. Comment on the issue to claim it before you start,
and check that nobody else has claimed it.

1. Read the part of [docs/specification.md](docs/specification.md) you
   are changing. Each of its sections says whether that part is built.
2. Read [docs/BUILDING.md](docs/BUILDING.md), which sets up a machine,
   and [docs/TESTING.md](docs/TESTING.md), which lists every test.
3. Open an issue before a change to what a provider offers, accepts,
   records or sends. Such a change needs the specification to change
   first, so the issue names the section, the change and the reason.

On a claimed issue, a bug fix that brings the code back in line with
the specification needs only the fix, and a test that fails without it.
Where the code and the specification disagree, say in the pull request
which one you think is wrong.

## A pull request

- One topic, branched from `main`.
- The description says what changed and why, what you tested and how,
  what you couldn't test, and the security impact.
- Every check below passes.
- Every commit is signed off (Sign your work, below).
- A commit's first line names the area, then what changed, in at most 72
  characters: `ai-host: give VM sessions a range free of the host's
  network`. The body says why.

## Checks

A pull request must pass what CI runs (`.github/workflows/ci.yml`):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
node --test crates/ai-web/js-tests/*.test.js
npx -y -p typescript@6.0.3 tsc -p crates/ai-web/tsconfig.json
python3 -I scripts/scrub_check.py --self-test
python3 -I scripts/scrub_check.py
python3 -I -m unittest discover -s scripts -p "test_*.py"
python3 -I scripts/check_links.py
python3 -I scripts/check_writing.py --strict banned,emdash,exclaim,emoji,ids,process,glossary,opening,defensive-heading,mind-reading,self-reference,what-why,opening-caveat,slogan-opener,pointer-ending,disclaimer-pile,negative-close,signpost,trailing,nested,refs
for f in deploy/*/*.sh; do bash -n "$f" && echo "ok $f"; done
python3 -I deploy/release/release.py self-test
python3 -I deploy/release/icons/make_icons.py --check
cargo deny --locked check
```

On Windows, use `python` in place of `python3`. `cargo deny` is
cargo-deny 0.20.2: `cargo install cargo-deny --version =0.20.2
--locked`. The nightly workflow (`.github/workflows/nightly.yml`) runs
the slower tests that need Linux and root; TESTING.md says which.

The Writing workflow (`.github/workflows/writing.yml`) runs 6529 Writer
on the lines a pull request changes, in the voices that
`.6529-writer.json` sets. Run the same check before you push:

```bash
pip install "git+https://github.com/6529-Collections/6529-writer@v0.10.0"
6529-writer check --diff origin/main
```

## Sign your work

This repository uses the
[Developer Certificate of Origin](https://developercertificate.org/)
(DCO). Signing off a commit states that you wrote it, or otherwise have
the right to submit it under the repository's license. Add the sign-off
with `-s`:

```bash
git commit -s -m "docs: fix a broken link in BUILDING.md"
```

Git adds a `Signed-off-by:` line with the `user.name` and `user.email`
you configured. Check them first with `git config --get user.name` and
`git config --get user.email`. Never sign off for another person. Each
commit needs the sign-off of its author. A patch you apply for someone
else keeps their sign-off, and yours goes below it.

GitHub's [DCO app](https://github.com/apps/dco) checks every pull
request and reports the `DCO` check. It fails a pull request with a
commit that lacks a sign-off from its author. The sign-off goes in the
trailers at the end of the message, where `git commit -s` puts it.

To add your missing sign-off to commits you wrote on your branch, run
`git rebase --signoff main` and force-push your branch. The rebase signs
every commit it touches with your name, so a commit someone else wrote
needs their own sign-off first.

## How a change is merged

- `main` takes changes only through pull requests. Two rule sets block
  direct pushes, force-pushes and deleting it.
- The first, `main: required checks, no bypass`, requires the CI checks
  and the DCO app's check to pass on a branch that is up to date with
  `main`. It has no bypass, so nobody can merge before every check
  passes, maintainers and administrators included. This rule set requires
  resolved conversations and a squash merge. It asks for zero approvals.
- The second rule set, `main: maintainer merges through pull requests`,
  limits updates to the `6529-maintainers` team. One member can merge
  their own pull request. A maintainer
  reviews contributions from others before merging them.
- Resolve all review conversations before merging. GitHub records the
  maintainer's permission to update the branch as a bypass. The checks
  and conversation rules still apply to every merge.
- For a question about a change, open an issue or comment on the pull
  request; the maintainers read both.
- Only maintainers create release tags (`v*`), by the rule set `release
  tags: only maintainers create`. The rule set `release tags: never
  moved or deleted`, which has no bypass, blocks moving or deleting
  them. A release's packages name their commit in `build-info.json`, and
  6529's signed release list names each file's SHA-256
  ([docs/updates.md](docs/updates.md)).
- Repository administrators can edit or delete any of these four rule
  sets.

## Rules for code

- No unsafe code. The workspace sets `unsafe_code = "forbid"`. Where
  an operating system API would need it, use a safe wrapper crate or a
  system tool.
- Engines stay separate programs. The service starts llama.cpp,
  whisper.cpp and stable-diffusion.cpp as child processes and talks to
  them over loopback. It links none of their code.
- Everything that needs root is in `ai-host`'s `privileged` module.
  Its functions return the commands they would run and run nothing, so
  an operator can read every command before granting it.
- Dependencies are pinned with `=` in each `Cargo.toml`, and
  `Cargo.lock` is committed. A new dependency must pass `cargo deny
  --locked check` (`deny.toml`: crates.io only, reviewed licenses, no
  open advisory). Say in the pull request why it's needed.
- Downloads are pinned by hash. Engine sources, release archives and
  model files are recorded under `pins/` or in a catalog with their
  SHA-256 and size, and nothing is used until both match. Model weights
  never go into git.
- A change to code comes with tests for it, the failure paths included.
  A test that needs Linux, root or a network says so in its name or its
  `#[ignore]` reason.

## What never goes into the repository

The content check (`scripts/scrub_check.py`) runs in CI and refuses:

- secrets of any kind: private keys, API keys, tokens, passwords,
  provider URLs with keys in them;
- people: community members' handles, display names, real names, ENS
  names, links to their profiles or posts;
- 6529's infrastructure: host names other than the public website, cloud
  account and resource IDs, bucket names, and regions tied to a
  deployment;
- IP addresses, except addresses in the documentation ranges
  (`192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`, `2001:db8::/32`),
  loopback addresses and addresses in the private ranges.

Also keep out paths from your own machine, and notes about how the work
was organized: who did what, how often it was reviewed, scores.

If the check refuses something that is fine, add a `scrub-check:
allow(<rule>)` marker on that line, with the reason, and say why in the
pull request.

## Conduct

Everyone who takes part follows the [code of conduct](CODE_OF_CONDUCT.md).

## License

By contributing, you agree that your contribution is licensed under the
Apache License 2.0 ([LICENSE](LICENSE)), including its patent grant, the
license of this repository.
