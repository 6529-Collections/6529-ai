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

One eligible maintainer can merge a pull request, including their own.
A request to merge covers the maintainer's PR permission. A review request
alone does not authorize a merge. Keep all release and deployment limits.

If GitHub says `BLOCKED`, check the reason. Stop for conflicts, unresolved
feedback, a stale branch, pending or failed required checks, or a change
in policy. When the live rules require zero approvals and the maintainer
has permission to update `main` through a PR, do not ask for a second reviewer.

Review the diff and feedback. Run `seize-merge NUMBER` to check the actor,
rules and head. For an authorized merge, run
`seize-merge NUMBER --merge REVIEWED_HEAD_SHA` with the full commit ID you
reviewed. Report an actual rejection with its reason. Never push directly
to `main`, invent an approval or change protections to land a PR.

If the command is missing, review the [shared helper][merge-helper] and
verify the file's SHA-256 before running it. Use Python 3.10 or later,
Git and an authenticated GitHub CLI. From this repository, run
`python /path/to/merge_6529.py NUMBER` with the same options.

Expected SHA-256 of the linked file is
`f039dfd9f2ffc31f172c61463f3c8a06275301f2010cdf3c16176b52529a86e8`.

[merge-helper]: https://github.com/6529-Collections/6529seize-frontend/blob/9c5898787e625fa22c343b9a619dbab7499a515f/ops/scripts/maintainer-merge/merge_6529.py
