#!/usr/bin/env python3
"""Write pins/vllm.tsv: the wheels that make up one vLLM release for
CPython 3.12 on Linux, for x86_64 and aarch64.

    python -I scripts/pin_vllm.py 0.34.0 > pins/vllm.tsv

It runs pip's resolver as for a Linux computer of each processor, with
binary wheels only, and reads only the packages' metadata: pip's dry run
fetches each candidate's metadata file, never a whole wheel. It works on
any system, because it gives pip the environment markers of the target:
pip otherwise reads markers such as `sys_platform == "win32"` for the
computer it runs on. Then it takes each wheel's size and license from
PyPI's JSON API.

Each row is one wheel: its project name, version, processor, URL, SHA-256
and size, and its license as the package's metadata gives it: the SPDX
expression when there is one, else the License field, else the license
classifiers. A last field, `note`, is empty but for a version of four
numbers, which it marks for the content check. deploy/release/linux/vllm-install.sh installs a processor's
rows by URL with pip's --require-hashes, so nothing else is fetched.

Needs pip 23.3 or later, for --report and for metadata-only resolution.
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
import urllib.request

PYTHON = "3.12"
ARCHES = ("x86_64", "aarch64")
# The manylinux versions a wheel may need: the CUDA packages need glibc
# 2.34 or later, so nothing newer is taken.
GLIBC_MINORS = tuple(range(17, 35))
HEADER = ("name", "version", "arch", "url", "sha256", "bytes", "license", "note")


def markers(arch: str) -> dict[str, str]:
    return {
        "implementation_name": "cpython",
        "implementation_version": PYTHON + ".3",
        "os_name": "posix",
        "platform_machine": arch,
        "platform_release": "",
        "platform_system": "Linux",
        "platform_version": "",
        "python_full_version": PYTHON + ".3",
        "platform_python_implementation": "CPython",
        "python_version": PYTHON,
        "sys_platform": "linux",
    }


def resolve(spec: str, arch: str) -> list[dict]:
    """pip's report of what it would install for `spec` on Linux `arch`."""
    from pip._internal.cli.main import main as pip_main
    from pip._vendor.packaging import markers as pkg_markers

    target = markers(arch)
    pkg_markers.default_environment = lambda: dict(target)
    with tempfile.TemporaryDirectory() as tmp:
        report = os.path.join(tmp, "report.json")
        args = ["install", "--dry-run", "--ignore-installed", "--quiet", "--report", report]
        args += ["--only-binary=:all:", "--python-version", PYTHON, "--implementation", "cp"]
        args += ["--abi", "cp" + PYTHON.replace(".", ""), "--abi", "abi3", "--abi", "none"]
        for minor in GLIBC_MINORS:
            args += ["--platform", f"manylinux_2_{minor}_{arch}"]
        args += ["--platform", f"manylinux2014_{arch}", "--target", os.path.join(tmp, "t"), spec]
        code = pip_main(args)
        if code != 0:
            sys.exit(f"pip could not resolve {spec} for {arch} (exit {code})")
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


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit("usage: python -I scripts/pin_vllm.py VERSION > pins/vllm.tsv")
    spec = f"vllm=={sys.argv[1]}"
    rows = []
    for arch in ARCHES:
        for item in resolve(spec, arch):
            meta = item["metadata"]
            url = item["download_info"]["url"]
            sha = item["download_info"]["archive_info"]["hashes"]["sha256"]
            f = pypi_file(meta["name"], meta["version"], url)
            if f["digests"]["sha256"] != sha:
                sys.exit(f"{url}: pip and PyPI's JSON disagree on its SHA-256")
            rows.append((meta["name"].lower(), meta["version"], arch, url, sha, str(f["size"]), license_of(meta)))
    rows.sort(key=lambda r: (r[2], r[0]))
    out = sys.stdout
    # The table has LF line ends on every system, as git keeps it.
    out.reconfigure(newline="\n")
    out.write("\t".join(HEADER) + "\n")
    for r in rows:
        if any("\t" in c or "\n" in c for c in r):
            sys.exit(f"a field of {r[0]} holds a tab or a line break")
        out.write("\t".join(r + (note(r[1]),)) + "\n")


def note(version: str) -> str:
    """The marker that tells the content check (scrub_check.py) a version
    of four numbers, such as the version of one of NVIDIA's wheels, is not
    an IP address."""
    parts = version.split(".")
    if len(parts) == 4 and all(p.isdigit() for p in parts):
        return f"scrub-check: allow(ipv4): {version} is a version, not an address"
    return ""


if __name__ == "__main__":
    main()
