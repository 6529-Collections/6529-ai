#!/usr/bin/env python3
"""The writing check: patterns in the wording of the repository's pages.

Standard library only (Python 3.10 or later). Usage:

    python3 scripts/check_writing.py                    # every page, each hit, then the counts
    python3 scripts/check_writing.py --summary          # the counts only
    python3 scripts/check_writing.py FILE...            # these files only
    python3 scripts/check_writing.py --json FILE        # also write the hits as JSON
    python3 scripts/check_writing.py --strict RULE,...  # exit 1 if any of these rules hit

The pages are every Markdown file `git ls-files` lists, tracked or new and
not ignored; without git, every Markdown file under the repository. FROZEN
below lists the pages it skips and why.
docs/glossary.md defines terms that the banned and glossary rules look for,
so those two rules skip it. The other rules read it like any other page.

A hit is a reason to look again, not a verdict: a quoted label, a command or
a term the page defines can be fine. Without --strict the check reports and
exits 0. With --strict it exits 1 when a listed rule hits, or when an opt-out
comment has no reason or names an unknown rule. It exits 2 on a usage error.
CI runs --strict for the rules that are never right in this repository;
CONTRIBUTING.md lists them.

Word rules:

  banned      words and phrases no page uses
  flagged     words that need a reason
  hedge       may, might, could, should, generally, typically, will, aims to
  ids         design-record IDs, section signs and release-candidate tags
  process     how the work was organized: lanes, review rounds, the owner
  signpost    a sentence that announces the page or the section
  trailing    a clause hung on the end: ", ensuring ...", ", making ..."
  glossary    the glossary's "Words we do not use" (user pages only)
  contrast    "not just X", "not X but Y", "X, not Y" used for rhythm
  nested      parentheses inside parentheses
  semicolons  three or more semicolons in a sentence
  refs        a list of design references inside parentheses
  emdash      an em dash
  exclaim     an exclamation mark
  emoji       an emoji
  long        a sentence over 35 words, outside code and tables
  cell        a table cell over 40 words

Structural rules. They skip code, block quotes (lines that start with ">")
and text inside double quotes, so a page can quote a fault to describe it:

  opening            the first paragraph after the title describes the page:
                     "this page", "below", "the following", "here you"; a
                     fragment that starts with Why, How, What, Which or Who;
                     a question; or a paragraph that is mostly links to
                     other pages
  defensive-heading  a heading about alternatives, "why not", "vs",
                     "compared with", "instead of" or "unlike", before the
                     last third of the page's sections, or anywhere in a
                     README
  mind-reading       guessing what the reader thinks: "a reviewer is likely
                     to", "you might wonder", "the obvious question"
  self-reference     "this page", "this document", "this section", "this guide"
  what-why           a mirrored contrast: "X says what ...; this page gives
                     the reasons"
  opt-out            an opt-out comment without a reason, or with an unknown rule
  section-opening    a section's first sentence that points at "below",
                     "the following" or "here you"
  rebuttal           "why not", "instead of", "rather than" and "unlike" more
                     than 4 times per 1,000 words of a page
  parallel           "X does A; Y does B": the same verb on both sides of a
                     semicolon
  triplet            three links in one sentence, or three vague words in
                     "A, B and C"
  filler             phrases that sound precise and carry nothing: "rule by
                     rule", "at a glance", "in one place", "in detail"
  opening-caveat     the opening paragraph spends a third or more of its
                     sentences, and at least two, on limits: "cannot",
                     "does not", "only while", "unless", "another matter"
  slogan-opener      two paragraphs in a row open with a slogan, a sentence of
                     7 words or fewer with no code, number or colon, before
                     the sentences that explain it: "Nobody grants access."
  pointer-ending     two or more paragraphs in one section end on a sentence
                     that sends the reader to another page: "[x.md](x.md)
                     lists every limit.", "Read [x.md](x.md) before you
                     rely on it." A paragraph that is only the pointer is a
                     link line and does not count.
  disclaimer-pile    one paragraph stacks three kinds of disclaimer: audit,
                     release status ("a test release", "not on mainnet"),
                     reliance ("do not rely", "not ready") and denial ("it
                     is not the product")
  negative-close     a section or the opening ends on a paragraph made of
                     negations: more than two thirds of its claims, with
                     three or more in all ("has no", "makes no", "cannot").
                     Pointers and instructions ("Do not post ...") are not
                     claims.

To keep a line that a rule hits, say why in a comment on that line, or on its
own line just before the paragraph:

    <!-- writing: allow defensive-heading, the page compares the two designs -->

The comment covers the paragraph, heading, list item or table row it sits in
or precedes. It names one or more rules, separated by commas, then the reason.

Adapted from 6529 Provenance's tools/check_writing.py (Apache-2.0, 6529
Collections), which grew from an earlier version of this file. This copy
keeps 6529 AI's user pages, its glossary's words and REL- among the IDs.
"""

from __future__ import annotations

import argparse
import collections
import json
import math
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent

# The guides for people who install and run 6529 AI; the glossary's retired words apply there.
USER_DIRS = ("docs/install/",)
# Pages the check does not read at all.
FROZEN = {
    # Its history names releases and tags on purpose.
    "CHANGELOG.md",
    # One line that includes AGENTS.md.
    "CLAUDE.md",
}
# Third-party code kept as its authors wrote it, such as crates/ai-net/vendor/,
# and the 6529 Writer skill, copied unchanged from the release CI pins.
FROZEN_DIRS = ("vendor/", "node_modules/", ".claude/skills/")
# Pages that define the words some rules look for: those rules skip them, the others do not.
WORD_LISTS = {"docs/glossary.md": ("banned", "glossary")}
SAFE = r"safe(ly)?"

I = re.IGNORECASE
RULES: list[tuple[str, re.Pattern[str], bool]] = [
    # (rule, pattern, user pages only)
    ("banned", re.compile(
        r"\b(delv\w*|leverag\w*|seamless\w*|robust\w*|cutting-edge|state-of-the-art|game-?chang\w*|"
        r"effortless\w*|supercharg\w*|empower\w*|streamlin\w*|revolutioni[sz]\w*|tapestry|testament to|"
        r"boasts?|vibrant|groundbreaking|world-class|best-in-class|next-generation|blazing\w* fast|"
        r"unparalleled|utili[sz]\w*|unlock(s|ing)? the|elevat(e|es|ing) (your|the)|journey|"
        r"production-ready|battle-tested|enterprise-grade|military-grade|bulletproof|unhackable|trustless)\b", I), False),
    ("banned", re.compile(
        r"(it.?s (important|worth) (to note|noting)|please note|in today.?s|whether you.?re|navigat\w+ the|"
        r"let.s dive|deep dive|in (summary|conclusion)|key takeaways?|plays? an? (crucial|key|pivotal|vital) role|"
        r"a (wide|diverse) (range|array) of|ever-evolving|under the hood|out of the box|i hope this helps|"
        r"happy coding)", I), False),
    ("flagged", re.compile(
        r"\b(comprehensive|crucial|pivotal|essential|vital|ensur(e|es|ed|ing)|facilitat\w+|enhanc\w+|"
        r"foster\w*|showcas\w+|underscor\w+|highlight(s|ing)?|additionally|furthermore|moreover|notably|"
        r"significant(ly)?|various|numerous|simply|just|easy|easily|quick(ly)?|obviously|of course|very|"
        r"really|truly|highly|extremely|basically|actually|powerful|flexible|intuitive|lightweight|"
        rf"scalable|secure(ly)?|{SAFE}|(?<!-)private(?! key)|isolated|in order to|via|serves as|acts as|"
        r"allows you to|rather than)\b|\b(e\.g\.|i\.e\.|etc\.)", I), False),
    ("hedge", re.compile(
        r"\b(may|might|could|should|generally|typically|will|aims? to|is designed to)\b", I), False),
    ("ids", re.compile(
        # A whole release version, such as 0.1.0-rc.7, names a published release a reader can look
        # up; a bare "rc.7" is shorthand. Code spans are out of the text before these rules run.
        r"\b(D[0-9]{2,3}|P[0-9]{1,3}|Q[0-9]{1,2}|(DEV|BUG|REL)-[0-9]{1,3})\b|§ ?[0-9]|(?<![0-9]-)\brc\.[0-9]+\b|"
        r"\bhooks? [0-9]+\b"), False),
    ("process", re.compile(
        r"\b(lanes?|judges?|review rounds?|adversarial review|fresh review(er)?s?|coordinator|worktrees?|"
        # "The owner" is a role here, as in the owner token; only the decision phrases count.
        r"milestones?|integration agent|subagents?)\b|\bthe owner (decided|chose|asked|wants)\b|"
        r"\bowner.?s (notes?|steer|decisions?|direction|go)\b|\bbuilt by (AI )?agents\b|"
        r"\b(we|I) (verified|tested|decided)\b|\b[0-9][0-9,]* (tests|vectors|checks) (pass|passed)\b|"
        r"\bscored? [0-9]+(\.[0-9])? (out )?of 10\b", I), False),
    ("signpost", re.compile(
        r"\bthis (section|page|document|guide|chapter) (explains|describes|covers|shows|outlines|walks)\b|"
        r"\blet.s (look|explore|see|walk|take a look|break)\b|"
        r"\bin this (section|guide|page|document),? (we|you)\b", I), False),
    ("trailing", re.compile(
        r", (ensuring|making (it|them|this)|allowing|enabling|highlighting|underscoring|showcasing|"
        r"reflecting|fostering|paving the way)\b", I), False),
    # docs/glossary.md, "Words we do not use", on the pages for people who run 6529 AI.
    ("glossary", re.compile(r"\b(miners?|mining|rewards?|nodes?|sandboxed|decentralized AI)\b(?![-./])", I), True),
    ("contrast", re.compile(
        r"\bnot (just|only|merely) |\bit.?s not [^.]{1,40}, it.?s|, not (a |an |the )?\w+[.,;]|"
        r"\bnot [^.,;:]{1,40},? but\b", I), False),
    ("nested", re.compile(r"\([^()]*\([^()]*\)[^()]*\)"), False),
    ("semicolons", re.compile(r"([^;.]*;){3,}"), False),
    ("refs", re.compile(r"\([^()]*(§|\bD[0-9]{2,3}\b|\bP[0-9]{1,3}\b)[^()]*[,;][^()]*\)"), False),
    ("emdash", re.compile("—"), False),
    ("exclaim", re.compile(r"\w!(\s|$)"), False),
    ("emoji", re.compile("[\U0001F300-\U0001FAFF☀-➿⭐⬆✅❌]"), False),
]

# Structural phrases, matched on the text with quotes and block quotes taken out.
VERBS = r"(says|gives|covers|lists|explains|describes|shows|tells|records|answers|documents|holds)"
STRUCTURE: list[tuple[str, re.Pattern[str]]] = [
    ("mind-reading", re.compile(
        r"\b((an?|the|every|each|most) )?(reviewers?|readers?|auditors?|integrators?|users?|developers?) "
        r"(is|are) (most |more |the most )?likely to\b|"
        r"\b(most|more) likely to (question|ask|wonder|object|doubt)\b|"
        r"\byou (might|may|could) (be )?(wonder(ing)?|ask(ing)?|think(ing)?|expect(ing)?|object)\b|"
        r"\bthe (obvious|natural|first|usual) (question|objection)\b|"
        r"\b(reviewers?|readers?|auditors?|people|integrators?|you) (will|often|may|might|usually|tend to) "
        r"(ask|wonder|object|question)\b|"
        r"\bit.?s natural to (ask|wonder)\b|\byou may be thinking\b|\byou.?re probably (wondering|thinking)\b|"
        r"\b(a|the) (reviewer|reader|auditor).?s first question\b", I)),
    ("self-reference", re.compile(
        r"\b(this|the present) (page|document|section|guide|chapter|readme)\b|\bon this page\b|"
        r"\b(below|above), we\b", I)),
    ("what-why", re.compile(
        rf"\b{VERBS}\b[^;.]{{0,60}}\b(what|how)\b[^;.]*;[^;.]*\b{VERBS}\b[^;.]*\b(why|reasons?|rationale)\b|"
        rf"\b{VERBS}\b[^;.]{{0,60}}\b(why|reasons?|rationale)\b[^;.]*;[^;.]*\b{VERBS}\b[^;.]*\b(what|how)\b", I)),
    ("filler", re.compile(
        # "Under the hood" is banned outright, above.
        r"\b(rule by rule|end to end|at a glance|in one place|in (full |great |more )?detail|for the curious|"
        r"the longer (design )?record)\b", I)),
]
DEFENSIVE = re.compile(
    r"\bwhy not\b|\balternatives\b|\balternative (to|designs?|approach(es)?)\b|\bcomparisons?\b|\bcompared (with|to)\b|\bvs\.?(?=\s|$)|\bversus\b|"
    r"\binstead of\b|\bunlike\b|\bother (systems|designs|options|approaches)\b", I)
REBUTTAL = re.compile(r"\bwhy not\b|\binstead of\b|\brather than\b|\bunlike\b", I)
REBUTTAL_PER_1000 = 4
# Words that point at the rest of the page instead of saying something.
POINTERS = (r"\b(listed|shown|described|explained|given|set out|summari[sz]ed|see|sections?|tables?|steps?|"
            r"examples?|links?|pages?) below\b|"
            r"(^|[.:] )below\b|\bbelow,? (you|we)\b|\bthe following\b|\bhere,? you\b|"
            r"\bas follows\b")
PAGE = re.compile(r"\b(this|the present) (page|document|section|file|guide|chapter|readme)\b|\bon this page\b", I)
SECTION_SELF = re.compile(POINTERS, I)
WH_FRAGMENT = re.compile(r"^(why|how|what|which|who)\b", I)
VAGUE = (
    "clear|simple|small|fast|cheap|safe|secure|reliable|robust|transparent|verifiable|auditable|"
    "portable|durable|open|predictable|consistent|readable|minimal|independent|permanent|public|"
    "flexible|easy|plain|honest|explicit|boring|modular|composable|neutral|accountable|inspectable"
)
TRIPLE = re.compile(rf"\b({VAGUE}),? ({VAGUE}),? (and|or) ({VAGUE})\b", I)

LINK = re.compile(r"\[([^\]]*)\]\([^)]*\)")
MD_LINK = re.compile(r"\[([^\]]*)\]\(([^)#]*\.md)(#[^)]*)?\)|\[([^\]]*)\]\((#[^)]*)\)")
ANY_LINK = re.compile(r"(?<!!)\[[^\]]*\]\([^)]*\)")
IMAGE = re.compile(r"!\[[^\]]*\]\([^)]*\)|\[!\[[^\]]*\]\([^)]*\)\]\([^)]*\)")
COMMENT = re.compile(r"<!--.*?-->", re.S)
QUOTED = re.compile(r"\"[^\"]{0,600}\"|“[^”]{0,600}”")
ALLOW = re.compile(r"<!--\s*writing:\s*allow\b(.*?)-->", re.S | I)


class Fences:
    """Tracks fenced code blocks the way CommonMark opens and closes them, inside list items too.

    An opening fence is 3 or more backticks or tildes, indented at most 3 spaces past its
    container; a backtick fence's info string has no backtick. Only a line of the same character,
    at least as long as the opening fence, indented at most 3 spaces past the same container and
    followed by nothing but spaces, closes the block.

    The container is the content of the innermost open list item, found from list-item lines
    (`-`, `*`, `+` or a number followed by `.` or `)`): its indentation is the marker's
    indentation plus the marker and the spaces after it. A non-blank line indented less than the
    container ends that item. Block quotes are not tracked. A fence that sits more than 3 spaces
    past every known container is measured from its own indentation.
    """

    OPEN = re.compile(r"^( *)(`{3,}|~{3,})(.*)$")
    CLOSE = re.compile(r"^( *)(`{3,}|~{3,}) *$")
    ITEM = re.compile(r"^( *)([-*+]|[0-9]{1,9}[.)])( +)\S")

    def __init__(self) -> None:
        # (character, length, container indentation) of the open fence.
        self.fence: tuple[str, int, int] | None = None
        # Content indentation of each open list item, innermost last.
        self.items: list[int] = []

    def _container(self, indent: int) -> int:
        """The innermost open container whose content starts at or before `indent`."""
        for start in reversed(self.items):
            if start <= indent:
                return start
        return 0

    def step(self, line: str) -> bool:
        """Feeds one line. True when the line is a fence or inside a code block."""
        # Tabs advance to the next multiple of 4 columns, as in CommonMark.
        line = line.expandtabs(4)
        indent = len(line) - len(line.lstrip(" "))
        if self.fence is not None:
            char, length, container = self.fence
            if container and line.strip() and indent < container:
                # A non-blank line less indented than the list item ends the item, and an
                # unclosed fence inside it with it; the line itself is read outside the fence.
                self.fence = None
            else:
                m = self.CLOSE.match(line)
                if m and m.group(2)[0] == char and len(m.group(2)) >= length and container <= len(m.group(1)) <= container + 3:
                    self.fence = None
                return True
        if not line.strip():
            return False
        while self.items and indent < self.items[-1] and not self.ITEM.match(line):
            self.items.pop()
        item = self.ITEM.match(line)
        if item:
            while self.items and self.items[-1] > len(item.group(1)):
                self.items.pop()
            content = len(item.group(1)) + len(item.group(2)) + len(item.group(3))
            self.items.append(content)
            # The item's first block can itself be a fence: "- ```text".
            return self._open(line[content:], content)
        container = self._container(indent)
        if indent - container > 3:
            container = indent
        return self._open(line[container:], container)

    def _open(self, text: str, container: int) -> bool:
        """Opens a fence if `text`, the line after its container's indentation, starts one."""
        m = self.OPEN.match(text)
        if m and len(m.group(1)) <= 3 and not (m.group(2)[0] == "`" and "`" in m.group(3)):
            self.fence = (m.group(2)[0], len(m.group(2)), container)
            return True
        return False

CODE_SPAN = re.compile(r"`[^`]*`")

STRUCTURAL = ("opening", "opening-fragment", "defensive-heading", "mind-reading", "self-reference", "what-why", "opt-out",
              "section-opening", "rebuttal", "parallel", "triplet", "filler", "opening-caveat",
              "slogan-opener", "pointer-ending", "disclaimer-pile", "negative-close")
KNOWN = {r for r, _, _ in RULES} | {"long", "cell"} | set(STRUCTURAL)
SENTENCE = re.compile(r"(?<=[.!?])\s+")
LIST_ITEM = re.compile(r"^([-*]|[0-9]+\.) ")


def pages(root: pathlib.Path) -> list[pathlib.Path]:
    """Every Markdown page git lists, tracked or new and not ignored, less the frozen ones."""
    try:
        listed = subprocess.run(
            ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.md"],
            cwd=root, capture_output=True, check=True,
        ).stdout.decode("utf-8", errors="surrogateescape").split("\0")
        found = sorted({root / rel for rel in listed if rel})
    except (OSError, subprocess.CalledProcessError):
        found = sorted(root.rglob("*.md"))
    out = []
    for p in found:
        rel = p.relative_to(root).as_posix()
        if p.is_file() and not frozen(rel):
            out.append(p)
    return out


def frozen(rel: str) -> bool:
    """True for a frozen page, or a page under a frozen directory at any depth."""
    return rel in FROZEN or any(f"/{d}" in f"/{rel}" for d in FROZEN_DIRS)


def is_user(rel: str) -> bool:
    return rel.startswith(USER_DIRS)


def prose(line: str) -> str:
    """The line as a reader reads it: comments, link targets and code spans out."""
    return CODE_SPAN.sub("``", LINK.sub(r"\1", COMMENT.sub("", line)))


def unquoted(text: str) -> str:
    """The text with what sits inside double quotes blanked, so a quoted fault is not a fault.
    Lengths stay the same, so each character keeps its line."""
    return QUOTED.sub(lambda m: m.group(0)[0] + " " * (len(m.group(0)) - 2) + m.group(0)[-1], text)


def items(lines: list[str]):
    """Yield (kind, [(line number, raw text)]) in page order. Kinds: "heading", "prose" (a
    paragraph or a list item, its lines together), "quote" (block-quote lines), "table" (one row)
    and "comment" (an HTML comment on lines of its own). Code blocks are skipped."""
    fences = Fences()
    block: list[tuple[int, str]] = []
    kind = "prose"
    in_comment: list[tuple[int, str]] | None = None
    for n, raw in enumerate(lines, 1):
        stripped = raw.strip()
        if in_comment is not None:
            in_comment.append((n, stripped))
            if "-->" in stripped:
                yield "comment", in_comment
                in_comment = None
            continue
        if fences.step(raw):
            if block:
                yield kind, block
                block = []
            continue
        is_quote = stripped.startswith(">")
        starts_item = LIST_ITEM.match(stripped) is not None
        own_comment = stripped.startswith("<!--") and (stripped.endswith("-->") or "-->" not in stripped)
        if (not stripped or stripped.startswith("#") or stripped.startswith("|") or starts_item or own_comment
                or (block and is_quote != (kind == "quote"))):
            if block:
                yield kind, block
                block = []
        if own_comment:
            if "-->" in stripped:
                yield "comment", [(n, stripped)]
            else:
                in_comment = [(n, stripped)]
        elif stripped.startswith("|"):
            yield "table", [(n, stripped)]
        elif stripped.startswith("#"):
            yield "heading", [(n, stripped)]
        elif stripped:
            kind = "quote" if is_quote else "prose"
            block.append((n, stripped))
    if block:
        yield kind, block
    if in_comment:
        yield "comment", in_comment


def blocks(lines: list[str]):
    """Yield (kind, [(line number, text)]) for the word rules: "prose" for a paragraph, a list
    item or block-quote lines, "table" for a table row. Code blocks, headings and comments are
    skipped."""
    for kind, block in items(lines):
        if kind in ("prose", "quote"):
            yield "prose", block
        elif kind == "table":
            yield "table", block


def joined(block: list[tuple[int, str]], fn=prose) -> tuple[str, list[int]]:
    """One text per block, with the line each character came from, so a phrase that wraps onto
    the next line is still found."""
    text, where = "", []
    for n, line in block:
        part = fn(line) + " "
        text += part
        where += [n] * len(part)
    return text, where


def sentences(text: str):
    """Yield (offset, sentence) for each sentence of `text`."""
    pos = 0
    for s in SENTENCE.split(text):
        start = max(text.find(s, pos), 0)
        pos = start
        if s.strip():
            yield start, s


def opt_outs(lines: list[str], rel: str) -> tuple[dict[int, set[str]], list[dict]]:
    """The rules each line opts out of, and a hit for each opt-out comment that is malformed.

    A comment covers the block it sits in. A comment on lines of its own covers the next block."""
    allowed: dict[int, set[str]] = collections.defaultdict(set)
    hits: list[dict] = []
    pending: set[str] = set()
    for kind, block in items(lines):
        rules: set[str] = set()
        text = "\n".join(line for _, line in block)
        for m in ALLOW.finditer(text):
            # The line the comment starts on, so the hit points at the comment itself.
            line = block[text.count("\n", 0, m.start())][0]
            parts = [p.strip() for p in m.group(1).strip().lstrip(":").split(",")]
            named = []
            while parts and parts[0] in KNOWN:
                named.append(parts.pop(0))
            reason = ", ".join(p for p in parts if p)
            if not named:
                hits.append({"file": rel, "line": line, "rule": "opt-out",
                             "text": f"names no known rule: {m.group(1).strip()[:60]}"})
            elif not reason:
                hits.append({"file": rel, "line": line, "rule": "opt-out",
                             "text": f"no reason given for {', '.join(named)}"})
            else:
                rules.update(named)
        if kind == "comment":
            pending |= rules
            continue
        for n, _ in block:
            allowed[n] |= rules | pending
        pending = set()
    return allowed, hits


def heading_text(raw: str) -> tuple[int, str]:
    level = len(raw) - len(raw.lstrip("#"))
    return level, prose(raw.lstrip("#").strip())


def structure(lines: list[str], rel: str) -> list[dict]:
    """The structural rules: the opening, defensive headings, rebuttal density and the phrase
    rules, read with quotes, block quotes and code out."""
    hits: list[dict] = []

    def hit(line: int, rule: str, text: str) -> None:
        hits.append({"file": rel, "line": line, "rule": rule, "text": text.strip()[:90]})

    seq = [(k, b) for k, b in items(lines) if k != "comment"]
    headings = [(i, *heading_text(b[0][1]), b[0][0]) for i, (k, b) in enumerate(seq) if k == "heading"]
    h2 = [i for i, level, _, _ in headings if level == 2]
    readme = rel.rsplit("/", 1)[-1].lower() == "readme.md"

    # Defensive headings: an alternative or a rival before the last third of the sections.
    allowed_from = math.ceil(2 * len(h2) / 3)
    for i, level, text, n in headings:
        if not DEFENSIVE.search(text):
            continue
        section = sum(1 for j in h2 if j <= i) - 1
        if readme or section < allowed_from:
            where = "in a README" if readme else f"section {section + 1} of {len(h2)}"
            hit(n, "defensive-heading", f"{text} ({where})")

    # The opening: the first paragraph after the title, before any other heading.
    title = ""
    start = 0
    if headings and headings[0][1] == 1:
        title, start = headings[0][2], headings[0][0] + 1
    rest = seq[start:]
    for i, (k, block) in enumerate(rest):
        if k == "heading" or k == "table":
            break
        if k != "prose":
            continue
        if LIST_ITEM.match(block[0][1]):
            # A list that opens the page is read as one block: a list of links is navigation.
            for k2, more in rest[i + 1:]:
                if k2 != "prose" or not LIST_ITEM.match(more[0][1]):
                    break
                block = block + more
        raw = " ".join(IMAGE.sub("", line) for _, line in block)
        text, where = joined(block, lambda line: prose(IMAGE.sub("", line)))
        text = unquoted(text)
        if not text.strip(" `"):
            continue
        opening(text, where, raw, title, hit)
        caveat(text, where, hit)
        break

    # Each section's first sentence.
    for i in h2:
        for k, block in seq[i + 1:]:
            if k == "heading" or k == "table":
                break
            if k != "prose":
                continue
            text, where = joined(block)
            text = unquoted(text)
            first = next(sentences(text), None)
            if first:
                m = SECTION_SELF.search(first[1])
                if m:
                    hit(where[first[0] + m.start()], "section-opening", first[1])
            break

    # The phrase rules, rebuttal density, parallel clauses and triplets.
    words, rebuttals = 0, []
    for k, block in seq:
        if k == "quote":
            continue
        if k == "heading":
            level, text = heading_text(block[0][1])
            # As in the body: a heading may quote a fault to name it.
            text = unquoted(text)
            for rule, pattern in STRUCTURE:
                for m in pattern.finditer(text):
                    hit(block[0][0], rule, m.group(0))
            continue
        text, where = joined(block)
        text = unquoted(text)
        for rule, pattern in STRUCTURE:
            for m in pattern.finditer(text):
                hit(where[m.start()], rule, m.group(0))
        if k == "table":
            continue
        words += len(text.split())
        rebuttals += [where[m.start()] for m in REBUTTAL.finditer(text)]
        for m in TRIPLE.finditer(text):
            hit(where[m.start()], "triplet", m.group(0))
        for off, s in sentences(text):
            if parallel(s):
                hit(where[off], "parallel", s)
        raw, raw_where = joined(block, lambda line: CODE_SPAN.sub("``", COMMENT.sub("", line)))
        for off, s in sentences(raw):
            links = ANY_LINK.findall(s)
            if len(links) >= 3:
                hit(raw_where[off], "triplet", f"{len(links)} links in one sentence: " + LINK.sub(r"\1", s))
    rhythm(seq, hit)
    if len(rebuttals) >= 3 and len(rebuttals) * 1000 > REBUTTAL_PER_1000 * max(words, 1):
        hit(rebuttals[0], "rebuttal", f"{len(rebuttals)} of 'why not', 'instead of', 'rather than', 'unlike' "
            f"in {words} words (lines {', '.join(map(str, rebuttals))})")
    return hits


STOP = {"the", "a", "an", "of", "and", "or", "for", "to", "in", "on", "with", "its", "it", "is", "this"}


def opening(text: str, where: list[int], raw: str, title: str, hit) -> None:
    """Hits for a page's first paragraph: a description of the page, a fragment, a question,
    a title said again, or a list of links."""
    first = next(sentences(text), (0, text))
    sentence = first[1].strip().lstrip("*_ ").strip()
    # The page described anywhere in the paragraph, or pointed at in its first sentence. A later
    # "The steps below assume ..." states a prerequisite.
    m = PAGE.search(text) or SECTION_SELF.search(first[1])
    if m:
        hit(where[m.start()], "opening", f"describes the page: {m.group(0)} ... {sentence}")
    elif WH_FRAGMENT.match(sentence):
        hit(where[first[0]], "opening", f"a fragment, not a fact: {sentence}")
    elif sentence.rstrip().endswith("?"):
        hit(where[first[0]], "opening", f"a question, not a fact: {sentence}")
    else:
        said = [w for w in re.findall(r"[a-z0-9-]+", sentence.lower()) if w not in STOP]
        named = set(re.findall(r"[a-z0-9-]+", title.lower())) - STOP
        if said and len(said) <= 6 and sum(w in named for w in said) >= 0.6 * len(said):
            hit(where[first[0]], "opening", f"says the title again: {sentence}")
        elif not has_verb(sentence):
            hit(where[first[0]], "opening-fragment", f"no verb found: {sentence}")
    links = [m for m in MD_LINK.finditer(raw)]
    words = len(prose(raw).split())
    link_words = sum(len((m.group(1) or m.group(4) or "").split()) for m in links)
    if len(links) >= 2 and words and link_words / words >= 0.4:
        hit(where[0], "opening", f"mostly links to other pages ({len(links)} links): {sentence}")


AUX = set("is are was were be been has have had does do did can cannot must will would may might shall should "
          "could isn't aren't doesn't don't won't hasn't haven't wasn't".split())
DET = set("the a an this that these those its their our your his her each every one two three no some any all "
          "both either neither another other first second same such much many more most own".split())
FUNCTION = DET | set("of for and or in on with to from by at that which who whom whose under per as into onto "
                     "over about after before between than then when where while if but nor so".split())
IMPERATIVE = set("thank use run read see deploy publish install follow check call set add build start open "
                 "write pin sign send create make verify keep give take find choose copy clone report contact "
                 "email look put note skip try ask tell let".split())
PRONOUN = set("you we they it i he she".split())
# Past-tense verbs that do not end in -ed: "NFTs made digital art permanent." Most are nouns
# too ("a clean cut", "the set"), so one counts only between a subject and an object.
IRREGULAR = set("made kept held put set gave took ran wrote built found got left lost became began brought bought "
                "chose came did drew fell felt grew had heard knew led meant met paid said sent sold spent stood "
                "told thought understood went won broke caught cut rose shut sat saw spoke taught threw wore".split())
# A word, or a code span standing for a name.
WORD = r"[A-Za-z][A-Za-z'-]*|``"
# Where the main clause ends: a relative clause, a prepositional phrase, a colon or a semicolon.
CLAUSE_END = re.compile(r"\b(what|that|which|who|whom|whose|how|why|where|when|with|for|from|to)\b|[:;(]", I)


def subject_before(head: list[str], i: int) -> bool:
    """A subject ends at head[i - 1]: a pronoun, a plural, or a noun after a determiner or at the
    start of the sentence."""
    prev = head[i - 1]
    if prev in PRONOUN or (len(prev) > 3 and prev.endswith("s") and not prev.endswith("ss")):
        return True
    return prev not in FUNCTION and (i == 1 or head[i - 2] in DET)


def object_after(head: list[str], i: int) -> bool:
    """An object starts at head[i + 1]: any word but a preposition or conjunction."""
    return i + 1 < len(head) and head[i + 1] not in FUNCTION - DET


def has_verb(sentence: str) -> bool:
    """A rough test for a finite verb in the main clause, for the opening sentence only. It
    misses fragments that carry a verb in a relative clause, so its hits are flags."""
    words = [w.lower() for w in re.findall(WORD, sentence)]
    if not words or words[0] in IMPERATIVE:
        return True
    end = CLAUSE_END.search(sentence, 1)
    head = [w.lower() for w in re.findall(WORD, sentence if end is None else sentence[:end.start()])]
    for i, w in enumerate(head):
        prev = head[i - 1] if i else ""
        plural = len(prev) > 3 and prev.endswith("s") and not prev.endswith("ss")
        if w in AUX or (prev in PRONOUN and w not in FUNCTION):
            return True
        if i and w in IRREGULAR and subject_before(head, i) and object_after(head, i):
            return True
        if (i and len(w) > 3 and ((w.endswith("s") and not w.endswith("ss")) or w.endswith("ed"))
                and prev not in FUNCTION and not plural):
            return True
        if i >= 2 and plural and w not in FUNCTION and not w.endswith("ly"):
            return True
    # The main verb can follow a relative clause: "Every mutant that compiles has a row."
    return any(w in AUX for w in words)


VERB_LIKE = re.compile(r"^[a-z]+s$")
NOT_VERB = {"its", "this", "is", "was", "has", "his", "us", "as", "yes", "less", "unless", "always", "does"}


def parallel(sentence: str) -> bool:
    """True for "X does A; Y does B": one semicolon, and the same verb-like word among the
    first five words on each side. Deliberately loose: a plural noun on both sides matches too,
    so its hits are flags for a person to read."""
    sentence = re.sub(r"\([^()]*\)", "", sentence)
    if sentence.count(";") != 1:
        return False
    left, right = (re.findall(r"[a-z]+", side.lower())[:6] for side in sentence.split(";"))
    shared = {w for w in left[1:] if VERB_LIKE.match(w) and w not in NOT_VERB and not w.endswith("ss")}
    return bool(shared & set(right[1:]))


# Words that limit or deny a claim, read in the opening paragraph.
LIMIT = re.compile(
    r"\b(another matter|only (while|if|when|until|as long as|for as long as)|cannot|can['’]?t|does not|"
    r"do not|doesn['’]?t|don['’]?t|is not|are not|isn['’]?t|aren['’]?t|unless|except|no longer|"
    r"never)\b", I)
# Negations, read in the last paragraph of a section.
NEGATION = re.compile(
    r"\b(has no|have no|holds? no|makes? no|calls? no|takes? no|needs? no|cannot|can['’]?t|does not|"
    r"do not|doesn['’]?t|don['’]?t|is not|are not|isn['’]?t|aren['’]?t|never|no longer|nothing|"
    r"nobody)\b", I)
# A sentence whose job is to send the reader to another page, read with its links in.
POINT_TO = re.compile(
    r"^\W*(read|see|start with|go to|follow)\b.*?\]\(|"
    r"\]\([^)]*\)\s*(lists?|gives?|explains?|has|have|describes?|covers?|shows?|records?|defines?|sets? out|"
    r"holds?|names?|documents?|tells?|says|ends)\b|"
    r"\b(is|are) (in|on|at) \[[^\]]*\]\([^)]*\)\W*$", I)
# Four kinds of disclaimer. A paragraph with three kinds piles them up. The threshold is three on
# purpose: an honest status line names two (audit and deployment), and a third is the pile.
DISCLAIMERS = {
    "audit": re.compile(
        r"\bpre-audit\b|\bunaudited\b|\bnot (been |yet )?audited\b|\bno (external )?audit\b|"
        r"\bhas not had an? (external )?audit\b", I),
    "deployment": re.compile(
        r"\bnot (deployed|published|live|released) (on|to)\b|\bnot on (ethereum )?(mainnet|npm)\b|"
        r"\b(sepolia|test) only\b|\bonly on sepolia\b|\btest (registr(y|ies)|network|deployments?)\b|\btestnet\b|"
        r"\btest releases?\b|\bno release (yet|is out)\b|\bnot (yet )?released\b", I),
    "reliance": re.compile(
        r"\b(do not|don['’]?t|never) rely\b|\bbefore you rely\b|\bnot ready\b|\bat your own risk\b|"
        r"\bnot for (production|real)\b", I),
    "denial": re.compile(r"\bit is not the\b|\bis not (the|a|an) [^.]{0,30}\b(record|product|release|version)\b", I),
}
SLOGAN_WORDS = 7
INSTRUCTION = re.compile(rf"(do not|don['’]?t|never|{'|'.join(sorted(IMPERATIVE))})\b", I)


def caveat(text: str, where: list[int], hit) -> None:
    """opening-caveat: the opening paragraph spends itself on limits."""
    said = list(sentences(text))
    limits = [(off, s) for off, s in said if LIMIT.search(s)]
    if len(limits) >= 2 and 3 * len(limits) >= len(said):
        hit(where[limits[0][0]], "opening-caveat",
            f"{len(limits)} of {len(said)} sentences limit the claim: {limits[0][1]}")


def slogan(sentence: str) -> bool:
    """A short statement with no code, number or colon: "Nobody grants access."."""
    s = sentence.strip().strip("*_ ")
    if not s.endswith(".") or "``" in s or ":" in s or re.search(r"[0-9]", s):
        return False
    said = re.findall(WORD, s)
    return 0 < len(said) <= SLOGAN_WORDS and said[0].lower() not in IMPERATIVE


def rhythm(seq, hit) -> None:
    """The paragraph rules: slogan-opener, pointer-ending, disclaimer-pile and negative-close.
    A paragraph here is prose that is not a list item; disclaimer-pile reads list items too."""
    runs: list[list[tuple[int, str]]] = [[]]
    # Pointer endings by section: one is a link line, two in one section is the tell.
    pointers: list[list[tuple[int, str]]] = [[]]
    for i, (k, block) in enumerate(seq):
        if k == "heading":
            pointers.append([])
        if k != "prose":
            runs.append([])
            continue
        text, where = joined(block)
        text = unquoted(text)
        kinds = [name for name, pattern in DISCLAIMERS.items() if pattern.search(text)]
        if len(kinds) >= 3:
            hit(where[0], "disclaimer-pile", f"{', '.join(kinds)}: {text.strip()[:60]}")
        if LIST_ITEM.match(block[0][1]):
            runs.append([])
            continue
        said = list(sentences(text))
        if len(said) >= 2 and slogan(said[0][1]):
            runs[-1].append((where[said[0][0]], said[0][1]))
        else:
            runs.append([])
        raw, raw_where = joined(block, lambda line: CODE_SPAN.sub("``", COMMENT.sub("", line)))
        raw = unquoted(raw)
        told = list(sentences(raw))
        if len(told) >= 2 and POINT_TO.search(told[-1][1].strip()):
            pointers[-1].append((raw_where[told[-1][0]], LINK.sub(r"\1", told[-1][1])))
        last = i + 1 == len(seq) or seq[i + 1][0] == "heading"
        if last:
            # Pointers and instructions ("Do not post details") are not claims.
            rest = [LINK.sub(r"\1", s) for _, s in told
                    if not POINT_TO.search(s.strip()) and not INSTRUCTION.match(s.strip(" *_"))]
            negative = [s for s in rest if NEGATION.search(s)]
            count = sum(len(NEGATION.findall(s)) for s in rest)
            if rest and 3 * len(negative) > 2 * len(rest) and count >= 3:
                hit(where[0], "negative-close", f"{count} negations: {negative[0].strip()}")
    for run in runs:
        if len(run) >= 2:
            for line, s in run:
                hit(line, "slogan-opener", s)
    for section in pointers:
        if len(section) >= 2:
            for line, s in section:
                hit(line, "pointer-ending", s)


def check(path: pathlib.Path, rel: str) -> list[dict]:
    hits: list[dict] = []
    user = is_user(rel)
    lines = path.read_text(encoding="utf-8", errors="replace").split("\n")
    skip = WORD_LISTS.get(rel, ())
    for kind, block in blocks(lines):
        text, where = joined(block)
        for rule, pattern, user_only in RULES:
            if (user_only and not user) or rule in skip:
                continue
            for m in pattern.finditer(text):
                hits.append({"file": rel, "line": where[m.start()], "rule": rule, "text": m.group(0).strip()[:90]})
        if kind == "table":
            if "cell" in skip:
                continue
            for cell in block[0][1].strip("|").split("|"):
                words = len(prose(cell).split())
                if words > 40:
                    hits.append({"file": rel, "line": block[0][0], "rule": "cell", "text": f"{words} words: {cell.strip()[:80]}"})
            continue
        if "long" in skip:
            continue
        for start, s in sentences(text):
            words = s.split()
            if len(words) > 35:
                hits.append({"file": rel, "line": where[start], "rule": "long", "text": f"{len(words)} words: {s.strip()[:90]}"})
    hits += structure(lines, rel)
    allowed, bad = opt_outs(lines, rel)
    hits = [h for h in hits if h["rule"] not in allowed.get(h["line"], ())] + bad
    hits.sort(key=lambda h: h["line"])
    return hits


def main(argv: list[str]) -> int:
    # A hit can quote any character; a Windows console or pipe may not take it.
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("files", nargs="*", help="files to check (default: every page)")
    ap.add_argument("--summary", action="store_true", help="print the counts only")
    ap.add_argument("--json", metavar="FILE", help="also write the hits as JSON")
    ap.add_argument("--strict", metavar="RULES", default="", help="comma-separated rules that fail the run")
    a = ap.parse_args(argv)
    strict = {r for r in a.strict.split(",") if r}
    unknown = strict - KNOWN
    if unknown:
        print(f"check_writing: unknown rule in --strict: {', '.join(sorted(unknown))}", file=sys.stderr)
        return 2
    if a.files:
        targets = []
        for f in a.files:
            p = pathlib.Path(f).resolve()
            if not p.is_file():
                print(f"check_writing: no such file: {f}", file=sys.stderr)
                return 2
            targets.append(p)
    else:
        targets = pages(ROOT)
    hits: list[dict] = []
    for p in targets:
        try:
            rel = p.relative_to(ROOT).as_posix()
        except ValueError:
            rel = p.as_posix()
        hits += check(p, rel)
    if not a.summary:
        for h in hits:
            print(f"{h['file']}:{h['line']}: {h['rule']}: {h['text']}")
    by_rule = collections.Counter(h["rule"] for h in hits)
    by_file = collections.Counter(h["file"] for h in hits)
    print(f"\n{len(hits)} hits in {len(by_file)} of {len(targets)} files")
    for rule, n in sorted(by_rule.items(), key=lambda x: (-x[1], x[0])):
        print(f"  {rule:<17} {n}")
    if a.summary and by_file:
        print("Most hits:")
        for f, n in by_file.most_common(10):
            print(f"  {n:>5}  {f}")
    if a.json:
        pathlib.Path(a.json).write_text(json.dumps(hits, indent=1) + "\n", encoding="utf-8")
    if strict:
        # A malformed opt-out fails every strict run.
        strict.add("opt-out")
    failing = [h for h in hits if h["rule"] in strict]
    if failing:
        print(f"\n{len(failing)} hits in strict rules ({', '.join(sorted(strict))})")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
