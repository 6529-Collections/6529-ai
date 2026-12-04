#!/usr/bin/env python3
"""The link check: every relative link in the repository's Markdown resolves.

Standard library only (Python 3.10 or later). Usage:

    python3 scripts/check_links.py              # every tracked Markdown file
    python3 scripts/check_links.py FILE...      # these files only
    python3 scripts/check_links.py --self-test  # the slug and link rules on samples

A link to a file must name a file or folder that git tracks. A link with
a #fragment must name a heading in the target page, by the anchor GitHub
gives it. Links to other sites (http, https, mailto) are not fetched, so
the check needs no network. Links inside code spans and fenced code are
ignored.

It prints each broken link with its file and line, and exits 1 if there is
one, 0 if there is none, or 2 on a usage error.
"""

from __future__ import annotations

import argparse
import collections
import pathlib
import re
import subprocess
import sys
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parent.parent

INLINE = re.compile(r"!?\[(?:[^\[\]]|\[[^\]]*\])*\]\(\s*<?([^)\s>]+)>?(?:\s+\"[^\"]*\")?\s*\)")
REFDEF = re.compile(r"^\s{0,3}\[[^\]]+\]:\s+<?(\S+?)>?(?:\s+\"[^\"]*\")?\s*$")
HTML_LINK = re.compile(r"<(?:a|img)\s[^>]*?(?:href|src)=\"([^\"]+)\"", re.IGNORECASE)
HEADING = re.compile(r"^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$")
HTML_ANCHOR = re.compile(r"<a\s[^>]*?(?:name|id)=\"([^\"]+)\"", re.IGNORECASE)
CODE_SPAN = re.compile(r"`+[^`]*`+")
EXTERNAL = re.compile(r"^(?:[a-z][a-z0-9+.-]*:|//)", re.IGNORECASE)


def slug(text: str) -> str:
    """The anchor GitHub gives a heading: lowercase, markup and punctuation
    dropped, spaces to hyphens."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text)
    text = text.lower()
    text = re.sub(r"[^\w\- ]", "", text, flags=re.UNICODE)
    return text.replace(" ", "-")


# The same fence tracker as scripts/check_writing.py's, so both checks skip
# the same code blocks.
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


def raw_lines(text: str):
    """Yield (line number, line) for each line outside fenced code."""
    fences = Fences()
    for n, line in enumerate(text.splitlines(), 1):
        if not fences.step(line):
            yield n, line


def prose_lines(text: str):
    """Yield (line number, line) outside fenced code, with code spans blanked."""
    for n, line in raw_lines(text):
        yield n, CODE_SPAN.sub("", line)


def anchors(text: str) -> set[str]:
    seen: collections.Counter[str] = collections.Counter()
    out = set()
    for _, line in raw_lines(text):
        for a in HTML_ANCHOR.findall(CODE_SPAN.sub("", line)):
            out.add(a)
        # A heading's anchor keeps the text of its code spans: "Run `probe`" is #run-probe.
        m = HEADING.match(line)
        if not m:
            continue
        base = slug(m.group(2))
        name = base if seen[base] == 0 else f"{base}-{seen[base]}"
        seen[base] += 1
        out.add(name)
    return out


def tracked(root: pathlib.Path) -> set[str]:
    try:
        out = subprocess.run(["git", "-C", str(root), "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
                             capture_output=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError) as e:
        print(f"check_links: git ls-files failed: {e}", file=sys.stderr)
        sys.exit(2)
    files = {p for p in out.decode("utf-8").split("\0") if p and (root / p).exists()}
    dirs = set()
    for f in files:
        parts = f.split("/")[:-1]
        for i in range(1, len(parts) + 1):
            dirs.add("/".join(parts[:i]))
    return files | dirs


def links(text: str):
    for n, line in prose_lines(text):
        for rx in (INLINE, HTML_LINK):
            for m in rx.finditer(line):
                yield n, m.group(1)
        m = REFDEF.match(line)
        if m:
            yield n, m.group(1)


def check(rel: str, root: pathlib.Path, known: set[str], cache: dict[str, set[str]]) -> list[str]:
    text = (root / rel).read_text(encoding="utf-8", errors="replace")
    here = pathlib.PurePosixPath(rel).parent
    bad = []
    for n, target in links(text):
        if EXTERNAL.match(target):
            continue
        path, _, frag = target.partition("#")
        path = urllib.parse.unquote(path)
        if path.startswith("/"):
            dest = path.lstrip("/")
        elif path:
            parts: list[str] = []
            for p in (here / path).parts:
                if p == "..":
                    if not parts:
                        parts.append("..")
                        break
                    parts.pop()
                elif p != ".":
                    parts.append(p)
            dest = "/".join(parts)
        else:
            dest = rel
        dest = dest.rstrip("/")
        if dest.startswith("..") or dest not in known:
            bad.append(f"{rel}:{n}: no such file: {target}")
            continue
        if frag and dest.endswith(".md"):
            if dest not in cache:
                cache[dest] = anchors((root / dest).read_text(encoding="utf-8", errors="replace"))
            if urllib.parse.unquote(frag).lower() not in cache[dest]:
                bad.append(f"{rel}:{n}: no heading #{frag} in {dest}")
    return bad


def self_test() -> int:
    cases = {
        "Where `0.1.0-rc.7` ran": "where-010-rc7-ran",
        "Running others' code": "running-others-code",
        "What 6529 AI protects, and how": "what-6529-ai-protects-and-how",
        "Sign a release": "sign-a-release",
        "The `[network]` section": "the-network-section",
    }
    ok = True
    for text, want in cases.items():
        if slug(text) != want:
            print(f"self-test: slug({text!r}) is {slug(text)!r}, not {want!r}")
            ok = False
    page = "# A\n## B\n## B\n```\n# not a heading\n```\n"
    if anchors(page) != {"a", "b", "b-1"}:
        print(f"self-test: anchors gave {sorted(anchors(page))}")
        ok = False
    if anchors("## Run `probe`\n") != {"run-probe"}:
        print(f"self-test: a heading with a code span gave {sorted(anchors('## Run `probe`'))}")
        ok = False
    listed = "- Examples:\n\n    ```text\n    [sample](missing.md)\n    ```\n\n[after](z.md)\n"
    if [t for _, t in links(listed)] != ["z.md"]:
        print(f"self-test: a fence in a list item gave {[t for _, t in links(listed)]}")
        ok = False
    trailing = "```text\n```example\n[inside](in.md)\n```\n[after](z.md)\n"
    if [t for _, t in links(trailing)] != ["z.md"]:
        print(f"self-test: a fence line with an info string closed a block: {[t for _, t in links(trailing)]}")
        ok = False
    found = [t for _, t in links("[a](x.md) `[b](y.md)` ![c](d.png#e)\n```\n[f](g.md)\n```\n[h]: i.md\n")]
    if found != ["x.md", "d.png#e", "i.md"]:
        print(f"self-test: links gave {found}")
        ok = False
    print("self-test: " + ("every case passed" if ok else "failed"))
    return 0 if ok else 1


def main(argv: list[str]) -> int:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("files", nargs="*", help="Markdown files to check (default: every tracked one)")
    ap.add_argument("--self-test", action="store_true", help="check the slug and link rules on samples")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    known = tracked(ROOT)
    if a.files:
        pages = []
        for f in a.files:
            p = pathlib.Path(f).resolve()
            if not p.is_file():
                print(f"check_links: no such file: {f}", file=sys.stderr)
                return 2
            pages.append(p.relative_to(ROOT).as_posix())
    else:
        pages = sorted(f for f in known if f.endswith(".md"))
    cache: dict[str, set[str]] = {}
    bad = []
    for rel in pages:
        bad += check(rel, ROOT, known, cache)
    for b in bad:
        print(b)
    print(f"{len(bad)} broken link(s) in {len(pages)} page(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
