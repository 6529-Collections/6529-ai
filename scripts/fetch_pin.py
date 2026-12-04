#!/usr/bin/env python3
"""Downloads one program pinned in pins/binaries.tsv and checks it.

Standard library only (Python 3.10 or later). Usage:

    python3 -I scripts/fetch_pin.py NAME OUT_DIR

NAME is the row's name, such as kubo or gvisor; the first row with that
name wins. The script tries the row's mirror_url first, then its url, and
keeps the file only when its size and SHA-256 match the row. It writes
OUT_DIR/<the file's name> and prints that path. The nightly workflow uses
it to fetch Kubo and gVisor for the tests that need them.

Exit status: 0 the file matches, 1 no download matched, 2 a usage error.
"""

from __future__ import annotations

import csv
import hashlib
import pathlib
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
PINS = ROOT / "pins" / "binaries.tsv"


def row(name: str) -> dict[str, str] | None:
    with PINS.open(encoding="utf-8", newline="") as f:
        for r in csv.DictReader((line for line in f if not line.startswith("#")), delimiter="\t"):
            if r.get("name") == name:
                return r
    return None


def fetch(url: str, dest: pathlib.Path) -> None:
    req = urllib.request.Request(url, headers={"User-Agent": "6529-ai-fetch-pin"})
    with urllib.request.urlopen(req, timeout=60) as resp, dest.open("wb") as out:
        while chunk := resp.read(1 << 20):
            out.write(chunk)


def matches(path: pathlib.Path, sha256: str, size: int) -> bool:
    if not path.is_file() or path.stat().st_size != size:
        return False
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest() == sha256


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: python3 -I scripts/fetch_pin.py NAME OUT_DIR", file=sys.stderr)
        return 2
    name, out_dir = argv
    r = row(name)
    if r is None:
        print(f"fetch_pin: no row named {name} in pins/binaries.tsv", file=sys.stderr)
        return 2
    sha256, size = r["sha256"].lower(), int(r["bytes"])
    out = pathlib.Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    dest = out / r["url"].rsplit("/", 1)[-1]
    part = dest.with_name(dest.name + ".part")
    for url in (r.get("mirror_url", "-"), r["url"]):
        if not url or url == "-":
            continue
        try:
            fetch(url, part)
        except OSError as e:
            print(f"fetch_pin: {name}: no download from {url}: {e}", file=sys.stderr)
            continue
        if matches(part, sha256, size):
            part.replace(dest)
            print(dest)
            return 0
        print(f"fetch_pin: {name}: the file from {url} differs from its pin in size or SHA-256", file=sys.stderr)
    part.unlink(missing_ok=True)
    print(f"fetch_pin: {name}: no download matched pins/binaries.tsv; nothing kept", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
