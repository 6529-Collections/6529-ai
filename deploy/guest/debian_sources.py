#!/usr/bin/env python3
"""Downloads the Debian source packages of a guest image, for the guest's
source bundle, and lists each package's licenses.

    debian_sources.py fetch --sources SOURCES.txt --out DIR \\
        --archive URL FILE [--archive URL FILE]...
    debian_sources.py licenses --copyright DIR --out LICENSES.tsv

`fetch` reads SOURCES.txt, one "source-package version" a line as
deploy/guest/build.sh writes it, and downloads each package's .dsc and
the files it names into DIR/<package>_<version>/. Each --archive is the
URL of a snapshot.debian.org archive's InRelease file at the pinned time,
as pins/guest.tsv gives it, and that file, already checked against the
pin. The SHA-256 of
the archive's Sources.xz comes from that InRelease, and the SHA-256 of
each source file from Sources.xz, so every byte is checked back to the
pin. A version the Sources lists no longer hold comes from
snapshot.debian.org's own index of every file it has stored, by SHA-1;
DIR/sources.tsv says which way each file was checked.

`licenses` reads a folder of copyright files, one per binary package as
build.sh copies them from the image, and writes each package's license
names from the files' License: fields, for those in Debian's
machine-readable format.

Standard library only; Python 3.10 or later.
"""

import argparse
import hashlib
import json
import lzma
import re
import sys
import time
import urllib.request
from pathlib import Path

UA = "6529-ai-guest-source/1"
SNAPSHOT_MR = "https://snapshot.debian.org/mr/package"
SNAPSHOT_FILE = "https://snapshot.debian.org/file"


def die(msg):
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def get(url, attempts=6):
    """The bytes at url, trying again after a failure."""
    for n in range(1, attempts + 1):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": UA})
            with urllib.request.urlopen(req, timeout=180) as r:
                return r.read()
        except Exception as e:  # noqa: BLE001 - every failure is retried, then reported
            if n == attempts:
                die(f"{url}: {e}")
            time.sleep(min(60, 5 * 2 ** (n - 1)))
    raise AssertionError


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def inrelease_entry(text, path):
    """The SHA-256 and size InRelease gives `path`."""
    in_sha = False
    for line in text.splitlines():
        if line.startswith("SHA256:"):
            in_sha = True
            continue
        if in_sha:
            if not line.startswith(" "):
                break
            sha, size, name = line.split()
            if name == path:
                return sha, int(size)
    die(f"InRelease lists no {path}")
    raise AssertionError


def stanzas(text):
    block = []
    for line in text.splitlines():
        if not line.strip():
            if block:
                yield block
            block = []
        else:
            block.append(line)
    if block:
        yield block


def parse_sources(text):
    """{(package, version): (directory, [(sha256, size, name)])}."""
    out = {}
    for block in stanzas(text):
        fields, key = {}, None
        for line in block:
            if line[0] in " \t" and key:
                fields[key] += "\n" + line.strip()
            else:
                key, _, value = line.partition(":")
                fields[key] = value.strip()
        files = []
        for line in fields.get("Checksums-Sha256", "").splitlines():
            parts = line.split()
            if len(parts) == 3:
                files.append((parts[0], int(parts[1]), parts[2]))
        out[(fields["Package"], fields["Version"])] = (fields["Directory"], files)
    return out


def read_archive(inrelease_url, inrelease_path):
    """The source packages one archive lists, checked back to its InRelease."""
    text = Path(inrelease_path).read_text(encoding="utf-8")
    if "/dists/" not in inrelease_url or not inrelease_url.endswith("/InRelease"):
        die(f"{inrelease_url} is no archive's dists/SUITE/InRelease")
    base = inrelease_url.split("/dists/")[0]
    dists = inrelease_url.rsplit("/", 1)[0]
    sha, size = inrelease_entry(text, "main/source/Sources.xz")
    url = f"{dists}/main/source/Sources.xz"
    data = get(url)
    if len(data) != size or sha256(data) != sha:
        die(f"{url}: {len(data)} bytes, SHA-256 {sha256(data)}; InRelease says {size} and {sha}")
    print(f"{url}: matches InRelease", flush=True)
    return base, parse_sources(lzma.decompress(data).decode("utf-8"))


def fetch(a):
    archives = [read_archive(base, inrel) for base, inrel in a.archive]
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    rows = []
    wanted = []
    for line in Path(a.sources).read_text(encoding="utf-8").splitlines():
        if line.strip():
            pkg, ver = line.split()
            wanted.append((pkg, ver))
    for pkg, ver in sorted(set(wanted)):
        folder = out / f"{pkg}_{ver.split(':')[-1]}"
        folder.mkdir(exist_ok=True)
        found = next(((base, src[(pkg, ver)]) for base, src in archives if (pkg, ver) in src), None)
        if found:
            base, (directory, files) = found
            for sha, size, name in files:
                dest = folder / name
                if not (dest.is_file() and dest.stat().st_size == size and sha256(dest.read_bytes()) == sha):
                    data = get(f"{base}/{directory}/{name}")
                    if len(data) != size or sha256(data) != sha:
                        die(f"{pkg} {ver}: {name} has {len(data)} bytes, SHA-256 {sha256(data)}; Sources says {size}, {sha}")
                    dest.write_bytes(data)
                rows.append((pkg, ver, name, sha, size, f"Sources.xz of {base}"))
            print(f"{pkg} {ver}: {len(files)} files, checked against Sources.xz", flush=True)
            continue
        # Not in the snapshot's Sources: snapshot.debian.org's index of
        # every file it stored gives each file's SHA-1.
        info = json.loads(get(f"{SNAPSHOT_MR}/{pkg}/{ver}/srcfiles?fileinfo=1"))
        for item in info.get("result", []):
            sha1 = item["hash"]
            meta = info["fileinfo"][sha1][0]
            name = meta["name"]
            dest = folder / name
            data = dest.read_bytes() if dest.is_file() else get(f"{SNAPSHOT_FILE}/{sha1}")
            if hashlib.sha1(data).hexdigest() != sha1:
                die(f"{pkg} {ver}: {name} has SHA-1 {hashlib.sha1(data).hexdigest()}; snapshot.debian.org says {sha1}")
            dest.write_bytes(data)
            rows.append((pkg, ver, name, sha256(data), len(data), f"SHA-1 {sha1} from snapshot.debian.org's index"))
        print(f"{pkg} {ver}: {len(info.get('result', []))} files, checked by SHA-1 against snapshot.debian.org's index", flush=True)
    with open(out / "sources.tsv", "w", encoding="utf-8", newline="\n") as f:
        f.write("package\tversion\tfile\tsha256\tbytes\tchecked against\n")
        for r in rows:
            f.write("\t".join(str(x) for x in r) + "\n")
    print(f"{len(set(wanted))} source packages, {len(rows)} files in {out}")


def licenses(a):
    rows = []
    for f in sorted(Path(a.copyright).iterdir()):
        text = f.read_text(encoding="utf-8", errors="replace")
        names = []
        if text.startswith("Format:"):
            for m in re.finditer(r"^License:[ \t]*(.+)$", text, re.M):
                for name in re.split(r"\s+(?:or|and)\s+|\s*[|,]\s*", m.group(1).strip()):
                    name = name.strip("() ")
                    if name and name not in names:
                        names.append(name)
        rows.append((f.name, ", ".join(names) if names else "see its copyright file"))
    with open(a.out, "w", encoding="utf-8", newline="\n") as out:
        out.write("package\tlicenses\n")
        for r in rows:
            out.write("\t".join(r) + "\n")
    print(f"{len(rows)} packages' licenses in {a.out}")


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch")
    f.add_argument("--sources", required=True)
    f.add_argument("--out", required=True)
    f.add_argument("--archive", nargs=2, action="append", required=True, metavar=("URL", "FILE"))
    f.set_defaults(run=fetch)
    lic = sub.add_parser("licenses")
    lic.add_argument("--copyright", required=True)
    lic.add_argument("--out", required=True)
    lic.set_defaults(run=licenses)
    a = p.parse_args()
    a.run(a)


if __name__ == "__main__":
    main()
