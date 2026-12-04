#!/usr/bin/env python3
"""Check downloaded engine sources and model files against pins/.

Standard library only (Python 3.10 or later). Run it with -I, so Python
loads nothing from the current folder or the cache:

    python -I scripts/check_pins.py CACHE_DIR            # check, change nothing
    python -I scripts/check_pins.py CACHE_DIR --record   # also update pins/

Where it looks:
    model files      CACHE_DIR/<model>/<file>
    engine sources   CACHE_DIR/<name>/<name>-<commit>.tar.gz

A model file passes when its size matches and so does every hash its row
gives: the SHA-256, and for small files Hugging Face's git blob SHA-1.

An engine archive passes when the commit ID that git writes into the
archive's first header is the pinned commit, and its SHA-256 and size match
the row. An archive whose row has no SHA-256 yet is "unpinned": that fails,
unless --record takes its SHA-256 and size into the row.

With --record, each row's status becomes:
    checked    a model file that matched hashes already in its row, at least
               one of them published by Hugging Face
    recorded   a model file whose row has just taken its SHA-256, after its
               git blob SHA-1 matched; or any engine archive that passes,
               since its SHA-256 comes from a first download
    approved   the file is missing or differs (the row goes back to this)

It only reads the files. For an archive it decompresses the first
kilobyte, to read the header. It never runs, imports or unpacks anything
from the cache.

Exit status: 0 every file passes, 1 a file is missing, unpinned or
differs, 2 a usage error or a malformed table.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import pathlib
import re
import sys
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
PINS = ROOT / "pins"
HEX = {"sha256": 64, "git_blob_sha1": 40, "archive_sha256": 64, "commit": 40}
# Folder and file names from the tables: no separators, so no path leaves the cache.
NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._-]*")


class TableError(Exception):
    pass


def read_table(path: pathlib.Path, needed: list[str]) -> tuple[list[str], list[dict[str, str]]]:
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError) as e:
        raise TableError(f"{path.name}: {e}")
    if len(lines) < 2:
        raise TableError(f"{path.name}: no rows")
    head = lines[0].split("\t")
    missing = [h for h in needed if h not in head]
    if missing:
        raise TableError(f"{path.name}: no column {', '.join(missing)}")
    rows = []
    for n, line in enumerate(lines[1:], 2):
        cells = line.split("\t")
        if len(cells) != len(head):
            raise TableError(f"{path.name}:{n}: {len(cells)} cells, the header has {len(head)}")
        row = dict(zip(head, cells))
        for col, width in HEX.items():
            v = row.get(col, "")
            if v and not re.fullmatch(f"[0-9a-f]{{{width}}}", v):
                raise TableError(f"{path.name}:{n}: {col} is not {width} lowercase hex digits")
        for col in ("bytes", "archive_bytes"):
            v = row.get(col, "")
            if v and not re.fullmatch("[0-9]+", v):
                raise TableError(f"{path.name}:{n}: {col} is not a whole number")
        for col in ("model", "file", "name"):
            v = row.get(col)
            if v is not None and not NAME.fullmatch(v):
                raise TableError(f"{path.name}:{n}: {col} {v!r} is not a plain file name")
        rows.append(row)
    return head, rows


def write_table(path: pathlib.Path, head: list[str], rows: list[dict[str, str]]) -> None:
    text = "\t".join(head) + "\n" + "".join("\t".join(r[h] for h in head) + "\n" for r in rows)
    path.write_text(text, encoding="utf-8", newline="\n")


def hashes(path: pathlib.Path) -> tuple[str, str, int]:
    """SHA-256, git blob SHA-1 and size, in one pass."""
    size = path.stat().st_size
    sha256 = hashlib.sha256()
    blob = hashlib.sha1(f"blob {size}\0".encode())
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            sha256.update(chunk)
            blob.update(chunk)
    return sha256.hexdigest(), blob.hexdigest(), size


def archive_commit(path: pathlib.Path) -> str | None:
    """The commit ID in a git archive's pax global header, or None."""
    try:
        with gzip.open(path) as f:
            head = f.read(1024)
    except (OSError, EOFError, zlib.error):
        return None
    if not head.startswith(b"pax_global_header"):
        return None
    m = re.search(rb"\d+ comment=([0-9a-f]{40})\n", head[512:])
    return m.group(1).decode() if m else None


def check_models(cache: pathlib.Path, rows: list[dict[str, str]], record: bool) -> int:
    bad = 0
    for r in rows:
        path = cache / r["model"] / r["file"]
        name = f"{r['model']}/{r['file']}"
        if not path.is_file():
            print(f"missing   {name}")
            bad += 1
            r["status"] = "approved"
            continue
        try:
            sha256, blob, size = hashes(path)
        except OSError as e:
            print(f"MISMATCH  {name}: can't read it: {e}")
            bad += 1
            r["status"] = "approved"
            continue
        faults = []
        if not r["bytes"] or size != int(r["bytes"]):
            faults.append(f"size {size}, pinned {r['bytes'] or 'none'}")
        if r["sha256"] and sha256 != r["sha256"]:
            faults.append(f"sha256 {sha256}, pinned {r['sha256']}")
        if r["git_blob_sha1"] and blob != r["git_blob_sha1"]:
            faults.append(f"git blob {blob}, pinned {r['git_blob_sha1']}")
        if not r["sha256"] and not r["git_blob_sha1"]:
            faults.append("the row pins no hash")
        if faults:
            print(f"MISMATCH  {name}: " + "; ".join(faults))
            bad += 1
            r["status"] = "approved"
            continue
        if r["sha256"]:
            # Every hash in the row matched, and at least one came from upstream:
            # Hugging Face's SHA-256 for large files, its git blob SHA-1 for small ones.
            r["status"] = "checked"
            print(f"ok        {name}  {sha256}")
        elif record:
            r["sha256"], r["status"] = sha256, "recorded"
            print(f"recorded  {name}  {sha256} (its git blob SHA-1 matched)")
        else:
            print(f"ok        {name}  {sha256} (by git blob SHA-1; --record keeps the SHA-256)")
    return bad


def check_engines(cache: pathlib.Path, rows: list[dict[str, str]], record: bool) -> int:
    bad = 0
    for r in rows:
        path = cache / r["name"] / f"{r['name']}-{r['commit']}.tar.gz"
        name = f"{r['name']}/{path.name}"
        if not path.is_file():
            print(f"missing   {name}")
            bad += 1
            r["status"] = "approved"
            continue
        try:
            sha256, _, size = hashes(path)
        except OSError as e:
            print(f"MISMATCH  {name}: can't read it: {e}")
            bad += 1
            r["status"] = "approved"
            continue
        commit = archive_commit(path)
        if commit != r["commit"]:
            print(f"MISMATCH  {name}: the archive's header names commit {commit}, pinned {r['commit']}")
            bad += 1
            r["status"] = "approved"
            continue
        if not r["archive_sha256"]:
            if record:
                r["archive_sha256"], r["archive_bytes"], r["status"] = sha256, str(size), "recorded"
                print(f"recorded  {name}  {sha256}  {size} bytes (its header names the pinned commit)")
            else:
                print(f"unpinned  {name}  {sha256}  {size} bytes: the row has no SHA-256 (--record takes it)")
                bad += 1
            continue
        if sha256 != r["archive_sha256"] or str(size) != r["archive_bytes"]:
            print(f"MISMATCH  {name}: sha256 {sha256} size {size}, pinned {r['archive_sha256']} size {r['archive_bytes']}")
            bad += 1
            r["status"] = "approved"
            continue
        # An archive hash taken on a first download stays "recorded": only the
        # header's commit ID ties it to upstream, so it is never "checked".
        r["status"] = "recorded"
        print(f"ok        {name}  {sha256}")
    return bad


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n", 1)[0])
    ap.add_argument("cache", type=pathlib.Path)
    ap.add_argument("--record", action="store_true")
    a = ap.parse_args(argv)
    if not a.cache.is_dir():
        print(f"{a.cache} is not a folder", file=sys.stderr)
        return 2
    try:
        e_head, e_rows = read_table(PINS / "engines.tsv", ["name", "commit", "archive_sha256", "archive_bytes", "status"])
        m_head, m_rows = read_table(PINS / "models.tsv", ["model", "file", "sha256", "git_blob_sha1", "bytes", "status"])
    except TableError as e:
        print(f"malformed table: {e}", file=sys.stderr)
        return 2
    bad = check_engines(a.cache, e_rows, a.record) + check_models(a.cache, m_rows, a.record)
    if a.record:
        write_table(PINS / "engines.tsv", e_head, e_rows)
        write_table(PINS / "models.tsv", m_head, m_rows)
    print(f"{'FAIL' if bad else 'OK'}: {bad} file(s) missing, unpinned or different")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
