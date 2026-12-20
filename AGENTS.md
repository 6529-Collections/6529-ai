# Notes for agents

Read this before you change anything in this repository, whether you are a
person or an AI coding agent.

## Maturity

6529 AI's releases are release candidates, with no security audit. Never
write that it is audited, or that a part the specification marks as not
built runs today. CHANGELOG.md and deploy/release/README.md say what each
release candidate ran on.

## Writing

Every page, comment, error message, commit message and pull request
follows 6529 Writer's guide, in the voice that
[.6529-writer.json](.6529-writer.json) gives the file. Before writing or
editing any text, run `6529-writer guide --voice <voice>` and follow it.
Run `6529-writer check --diff origin/main` before you hand over. To
install the release that CI pins:

```bash
pip install "git+https://github.com/6529-Collections/6529-writer@v0.10.0"
```

Claude Code reads the same steps in
[.claude/skills/6529-writer/SKILL.md](.claude/skills/6529-writer/SKILL.md).

## Content

Never commit secrets, people's names or handles, 6529's host names, cloud
account or resource IDs, IP addresses outside the documentation ranges,
paths from your own machine, or model weights.
[CONTRIBUTING.md](CONTRIBUTING.md) lists the rules, and `python3
scripts/scrub_check.py` checks them.

## Code

[CONTRIBUTING.md](CONTRIBUTING.md) has the rules for code and the checks a
pull request must pass. Where the code and
[docs/specification.md](docs/specification.md) disagree, don't quietly
change either: say which one is wrong in the pull request.

## Merging into main

One maintainer can merge a pull request, including their own. An authorized
merge or production release includes use of the maintainer's PR permission.
Do not wait for a second approval or ask again because GitHub says `BLOCKED`.

Review the diff and feedback, resolve conversations and check CI. Run
`seize-merge NUMBER` from this repository to check the actor, rules and head.
For an authorized merge, run `seize-merge NUMBER --merge REVIEWED_HEAD_SHA`
with the full commit ID you reviewed. If the command is missing, use Python
3.10 or later to run `ops/scripts/maintainer-merge/merge_6529.py` from a
trusted checkout of `6529-Collections/6529seize-frontend` with the same
arguments from the target repository.

Report an actual rejection with its reason. Keep all required checks intact.
Never push directly to `main`, invent a review or change rules to land a PR.
A review request alone does not authorize a merge or deployment.
