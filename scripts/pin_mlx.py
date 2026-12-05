#!/usr/bin/env python3
"""Write pins/mlx.tsv: the wheels the Mac package's MLX engine is made of,
for CPython 3.12 on macOS 14 or later with Apple silicon.

    python -I scripts/pin_mlx.py > pins/mlx.tsv

It takes the versions of mlx and mlx-lm from their tags in
pins/engines.tsv, and runs pip's resolver for them as for such a Mac,
with binary wheels only, and
reads only the packages' metadata: pip's dry run fetches each candidate's
metadata file, never a whole wheel. It works on any system, because it
gives pip the environment markers of the target. Then it takes each
wheel's size and license from PyPI's JSON API.

mlx-lm's own wheel is left out: build.sh installs mlx-lm from the source
archive pins/engines.tsv pins. Every other row is one wheel: its project
name, version, URL, SHA-256 and size, and its license as the package's
metadata gives it: the SPDX expression when there is one, else the
License field, else the license classifiers. The script stops at a
license with GPL in it, so such a wheel can't get into the table
unnoticed. deploy/release/build.sh installs the rows by URL with pip's
--require-hashes, so nothing else is fetched.

Needs pip 23.3 or later, for --report and for metadata-only resolution.
"""

from __future__ import annotations

import json
import os
import pathlib
import re
import sys
import tempfile
import urllib.request

ENGINES = pathlib.Path(__file__).resolve().parent.parent / "pins" / "engines.tsv"
PYTHON = "3.12"
# MLX runs on macOS 14 or later: its build refuses an older target.
MACOS = (14, 0)
HEADER = ("name", "version", "url", "sha256", "bytes", "license")
# mlx-lm comes from its pinned source, not from a wheel.
FROM_SOURCE = {"mlx-lm"}
# A license this matches needs the main session's yes before it ships.
COPYLEFT = re.compile(r"\b(A?GPL|LGPL)", re.I)


def markers() -> dict[str, str]:
    return {
        "implementation_name": "cpython",
        "implementation_version": PYTHON + ".16",
        "os_name": "posix",
        "platform_machine": "arm64",
        "platform_release": "",
        "platform_system": "Darwin",
        "platform_version": "",
        "python_full_version": PYTHON + ".16",
        "platform_python_implementation": "CPython",
        "python_version": PYTHON,
        "sys_platform": "darwin",
    }


def resolve(specs: list[str]) -> list[dict]:
    """pip's report of what it would install for `specs` on such a Mac."""
    from pip._internal.cli.main import main as pip_main
    from pip._vendor.packaging import markers as pkg_markers

    target = markers()
    pkg_markers.default_environment = lambda: dict(target)
    with tempfile.TemporaryDirectory() as tmp:
        report = os.path.join(tmp, "report.json")
        args = ["install", "--dry-run", "--ignore-installed", "--quiet", "--report", report]
        args += ["--only-binary=:all:", "--python-version", PYTHON, "--implementation", "cp"]
        args += ["--abi", "cp" + PYTHON.replace(".", ""), "--abi", "abi3", "--abi", "none"]
        # A wheel for an older macOS runs on a newer one; none newer than
        # MACOS is taken.
        for minor in range(MACOS[0], 10, -1):
            args += ["--platform", f"macosx_{minor}_0_arm64"]
        args += ["--platform", "macosx_11_0_universal2", "--platform", "macosx_10_9_universal2"]
        args += ["--target", os.path.join(tmp, "t"), *specs]
        code = pip_main(args)
        if code != 0:
            sys.exit(f"pip could not resolve {' '.join(specs)} (exit {code})")
        with open(report, encoding="utf-8") as f:
            return json.load(f)["install"]


def pypi_file(name: str, version: str, url: str) -> dict:
    with urllib.request.urlopen(f"https://pypi.org/pypi/{name}/{version}/json", timeout=60) as r:
        release = json.load(r)
    for f in release["urls"]:
        if f["url"] == url:
            return f
    sys.exit(f"PyPI lists no file {url} for {name} {version}")


def license_of(meta: dict) -> str:
    if meta.get("license_expression"):
        return meta["license_expression"]
    text = (meta.get("license") or "").strip()
    if text and "\n" not in text and len(text) <= 80:
        return text
    classifiers = [c.split(" :: ")[-1] for c in meta.get("classifier", []) if c.startswith("License ::")]
    return "; ".join(classifiers) or "(none given)"


def versions() -> dict[str, str]:
    """The versions of mlx and mlx-lm, from their tags in engines.tsv."""
    lines = ENGINES.read_text(encoding="utf-8").splitlines()
    head = lines[0].split("	")
    found = {}
    for line in lines[1:]:
        row = dict(zip(head, line.split("	")))
        if row.get("name") in ("mlx", "mlx-lm"):
            found[row["name"]] = row["tag"].removeprefix("v")
    if set(found) != {"mlx", "mlx-lm"}:
        sys.exit(f"{ENGINES} needs a row for mlx and one for mlx-lm")
    return found


def main() -> None:
    if len(sys.argv) != 1:
        sys.exit("usage: python -I scripts/pin_mlx.py > pins/mlx.tsv")
    v = versions()
    rows = []
    for item in resolve([f"mlx-lm=={v['mlx-lm']}", f"mlx=={v['mlx']}"]):
        meta = item["metadata"]
        name = meta["name"].lower().replace("_", "-")
        if name in FROM_SOURCE:
            continue
        url = item["download_info"]["url"]
        sha = item["download_info"]["archive_info"]["hashes"]["sha256"]
        f = pypi_file(meta["name"], meta["version"], url)
        if f["digests"]["sha256"] != sha:
            sys.exit(f"{url}: pip and PyPI's JSON disagree on its SHA-256")
        lic = license_of(meta)
        if COPYLEFT.search(lic):
            sys.exit(f"{name} {meta['version']} is under {lic}: ask before it ships")
        rows.append((name, meta["version"], url, sha, str(f["size"]), lic))
    rows.sort()
    out = sys.stdout
    # The table has LF line ends on every system, as git keeps it.
    out.reconfigure(newline="\n")
    out.write("\t".join(HEADER) + "\n")
    for r in rows:
        if any("\t" in c or "\n" in c for c in r):
            sys.exit(f"a field of {r[0]} holds a tab or a line break")
        out.write("\t".join(r) + "\n")


if __name__ == "__main__":
    main()
