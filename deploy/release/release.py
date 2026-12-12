#!/usr/bin/env python3
"""The release build's helpers, which build.sh and the package scripts run.

    release.py config   --target T --out DIR     the two default configs
    release.py licenses --target T --out FILE [--source DIR --root CRATE]
                                                 the Rust crates' licenses
    release.py deps     --target T --stage DIR   checks what each program loads
    release.py info     --target T --stage DIR --kubo RELEASE
                                                 writes DIR/build-info.json
    release.py manifest --dist DIR [--allow-dirty] [--allow-mixed]
                                                 writes DIR/SHA256SUMS and
                                                 DIR/manifest.json
    release.py bundle   --kind K --out ZIP ...   the zip sign-remote.sh sends
                                                 to the signing workflow
    release.py check-signed --windows DIR | --dmg FILE
                                                 checks what a signing run
                                                 returned: 6529's certificate
                                                 and timestamp on Windows; the
                                                 Developer ID identity, the
                                                 stapled ticket and, on a Mac,
                                                 Gatekeeper for a disk image
    release.py verify   --dist DIR [--key FILE]  checks the Ed25519 SHA256SUMS.sig
                                                 of 0.1.0-rc.1 or rc.2, then each
                                                 file SHA256SUMS lists
    release.py feed     --dist DIR --notes FILE --channel C [--previous FEED]
                                                 writes FEED/releases.json.next,
                                                 6529's release list
                                                 (docs/updates.md), with the
                                                 release in DIR added; FEED is
                                                 DIR/feed unless --out names one
    release.py resign   --feed FEED              the same list, a new sequence:
                                                 every 21 days with no release
    release.py withdraw --feed FEED --version V [--unsafe REASON]
                                                 a list that supersedes FEED's,
                                                 without V or listing it unsafe
    release.py sign-feed   --feed FEED --expect-sha256 H
                                                 co-signs releases.json.next
                                                 with the post-quantum key and
                                                 signs it with the release key,
                                                 both in AWS KMS, into
                                                 releases.json and its .sig
    release.py verify-feed --feed FEED [--files DIR]
                                                 checks both release signatures
                                                 and the rules, then each file of
                                                 the release found in DIR
    release.py feed-bundle --feed FEED           writes FEED/releases.bundle.json,
                                                 the one object the site serves
    release.py publish  --feed FEED --bucket B --profile P [--first] [--dry-run]
                                                 uploads the bundle in place of
                                                 the one the bucket holds, never
                                                 from 23:00 to 01:30 UTC
    release.py served   --feed FEED              checks that 6529.io serves it
    release.py guest-check  --dir RELEASE        checks the Linux guest's folder,
                                                 as deploy/guest/source.sh made
                                                 it, against pins/guest.tsv
    release.py guest-served --gateway URL...     checks that each gateway serves
                                                 the guest pins/guest.tsv names,
                                                 by CID, with its SHA-256
    release.py self-test                         checks the Ed25519 and secp256k1
                                                 code, the list's steps on
                                                 made-up releases, and
                                                 guest-check on a made-up guest

The list's commands take --test-key (the test secret, [0x65; 32]) or
--secret-file FILE (a test key's secret, for the end to end tests' lists)
in place of the release key.

`config` reads these environment variables, each optional, and checks each
value's form before it goes into the file, as deploy/aws/run-config.py does:

  REGISTRY_INDEX     the registry index's CID; left out, the CID of
                     pins/registry/index.json
  REGISTRY_GATEWAYS  IPFS gateways, space-separated HTTPS base URLs
  REGISTRY_PEERS     multiaddrs Kubo dials first, space-separated
  NETWORK_NAME       the 6529 AI network's name; left out, the service's own
  NETWORK_PROVIDERS  providers' contact addresses, space-separated
                     multiaddrs; left out, no provider until the person
                     adds one

The configs leave the network off, and show it in the page
(`show_in_page = true`), where the person turns it on. They name no
transport, so the service's default, Tor, holds until the person
chooses another on the page.

None of these values is committed: the maintainer who builds a release
gives them.

`sign-feed` runs the AWS CLI: `aws kms sign` with the key
RELEASE_SIGNING_KEY names, a key ID or alias, through the AWS profile
RELEASE_SIGNING_PROFILE names, after `aws kms get-public-key` shows it is
the key in release-key.pub beside this file. Both must be set. Python
checks Ed25519 and secp256k1 signatures. The release list's ML-DSA-87
co-signature needs OpenSSL 3.5 or later.

Before that, `sign-feed` co-signs the list (docs/updates.md, section
3.5): `aws kms sign` with MessageType EXTERNAL_MU over the list's mu, with
the key RELEASE_SIGNING_PQ_KEY names, through the profile
RELEASE_SIGNING_PQ_PROFILE names, after `aws kms get-public-key` shows it
is the key in release-key-pq.pub beside this file. Both must be set;
RELEASE_SIGNING_PQ_REGION, if set, names the key's region. OpenSSL 3.5 or
later checks the signature before it goes in the list. With --test-key or
--secret-file, --pq-secret-file names a test ML-DSA-87 key in PEM that
co-signs instead. With --secret-file, the end to end tests' lists, it is
required and must hold the test key from the seed [0x65; 32], key id
TEST_PQ_KEY_ID: from 0.1.0-rc.12 on, a test-feed build refuses a list
without a valid co-signature by that key or 6529's. With --test-key and
no --pq-secret-file, a list has no co-signature.

Python 3.9 runs this file, as macOS ships.
"""

import argparse
import base64
import contextlib
import datetime
import hashlib
import hmac
import io
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
# 6529 AI's release-list key (secp256k1), and the Ed25519 key that signed
# the SHA256SUMS of 0.1.0-rc.1 and rc.2.
RELEASE_KEY = Path(__file__).resolve().parent / "release-key.pub"
# 6529 AI's post-quantum release-list key (ML-DSA-87), which co-signs each
# list (docs/updates.md, section 3.5).
RELEASE_PQ_KEY = Path(__file__).resolve().parent / "release-key-pq.pub"
ED25519_KEY = Path(__file__).resolve().parent / "release-key-ed25519.pub"
# What a test-feed build's programs hold (crates/ai-releases/src/lib.rs).
TEST_FEED_MARK = b"6529 AI TEST-FEED build: trusts a test release key; never ship"

TARGETS = {
    "macos-arm64": ("macos", "aarch64-apple-darwin"),
    "linux-x86_64-cpu": ("linux", "x86_64-unknown-linux-gnu"),
    "linux-x86_64-cuda": ("linux", "x86_64-unknown-linux-gnu"),
    "linux-arm64-cpu": ("linux", "aarch64-unknown-linux-gnu"),
    "linux-arm64-cuda": ("linux", "aarch64-unknown-linux-gnu"),
    "windows-x64-cpu": ("windows", "x86_64-pc-windows-msvc"),
    "windows-x64-vulkan": ("windows", "x86_64-pc-windows-msvc"),
}

MULTIADDR = re.compile(r"^/[A-Za-z0-9./:_-]{1,250}$")
PEER_ADDR = re.compile(r"^/[A-Za-z0-9./:_-]{1,200}/p2p/[1-9A-HJ-NP-Za-km-z]{30,80}$")
NETWORK_NAME = re.compile(r"^[a-z0-9.-]{1,64}$")
CID = re.compile(r"^bafkrei[a-z2-7]{52}$")
GATEWAY = re.compile(r"^https://[A-Za-z0-9.:\[\]-]{1,253}/?$")


def die(msg):
    sys.exit(f"release.py: {msg}")


def env_values(name, form):
    out = os.environ.get(name, "").split()
    for v in out:
        if not form.match(v):
            die(f"{name}: {v!r} is not of the form this value takes")
    return out


def write(path, text):
    """Writes text with LF line ends; Path.write_text takes newline only
    from Python 3.10."""
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def toml_list(items):
    return "[" + ", ".join(json.dumps(i) for i in items) + "]"


def raw_cid(data):
    """CIDv1, raw codec, SHA-256, in base32: what Kubo gives one raw block."""
    digest = b"\x01\x55\x12\x20" + hashlib.sha256(data).digest()
    return "b" + base64.b32encode(digest).decode().lower().rstrip("=")


# --- config ------------------------------------------------------------------------

# Where the macOS app carries the staged tree. The app's program copies a
# default config into the data folder and points these paths at its own
# copy, wherever the app is (deploy/release/macos/app.sh).
MACOS_APP_TREE = "/Applications/6529 AI.app/Contents/Resources/6529-ai/"


def engine_paths(target):
    """Where the config finds the engines and Kubo, as the package lays
    them out. Relative paths are read from the config's own folder."""
    os_name = TARGETS[target][0]
    if os_name == "linux":
        root = "/opt/6529-ai/"
        return root + "engines/", "", root + "kubo/ipfs", "/var/lib/6529-ai"
    if os_name == "macos":
        return MACOS_APP_TREE + "engines/", "", MACOS_APP_TREE + "kubo/ipfs", None
    sub = "engines/vulkan/" if target.endswith("vulkan") else "engines/cpu/"
    return sub, ".exe", "kubo/ipfs.exe", None


def render_config(target, beside_validator):
    engines, exe, kubo, data_dir = engine_paths(target)
    index = os.environ.get("REGISTRY_INDEX") or raw_cid((REPO / "pins/registry/index.json").read_bytes())
    if not CID.match(index):
        die(f"REGISTRY_INDEX {index!r} is not the CID of one raw block, bafkrei...")
    gateways = env_values("REGISTRY_GATEWAYS", GATEWAY)
    peers = env_values("REGISTRY_PEERS", PEER_ADDR)
    name = os.environ.get("NETWORK_NAME", "")
    if name and not NETWORK_NAME.match(name):
        die(f"NETWORK_NAME {name!r}: lowercase letters, digits, - and . only")
    providers = env_values("NETWORK_PROVIDERS", MULTIADDR)

    writer = "the app" if TARGETS[target][0] == "macos" else "the installer"
    out = [
        f"# 6529 AI's config, as {writer} wrote it. The service reads it",
        "# once, at start. The page's switches and the models you serve from",
        "# the page are kept in the data folder, never in this file.",
        "",
        'mode = "local"',
    ]
    if data_dir:
        out.append(f'data_dir = "{data_dir}"')
    out += [""]
    if TARGETS[target][0] == "macos":
        out += [
            "# The engines and Kubo inside 6529 AI.app. Each time the app opens, it",
            "# points a path that names a 6529 AI app's own copy at its own copy, so",
            "# a moved app keeps working. A path to a program of your own stays.",
        ]
    out += [
        "[engines]",
        f'llama_server = "{engines}llama-server{exe}"',
        f'whisper_server = "{engines}whisper-server{exe}"',
        f'sd_server = "{engines}sd-server{exe}"',
        "",
        "# Models come from the interim registry on IPFS, by name. The page's",
        "# Provider screen lists them under Models, and inference turns on with",
        "# the first model you serve there.",
        "[registry]",
        f'index = "{index}"',
        f"gateways = {toml_list(gateways)}",
    ]
    if peers:
        out.append(f"peers = {toml_list(peers)}")
    out += [
        "",
        "# IPFS is off until you switch it on in the page; the service then",
        "# runs this Kubo.",
        "[offers.ipfs]",
        f'kubo = "{kubo}"',
        "",
        "# The 6529 AI network: off until you turn it on in the page, under",
        "# Provider, Network. This computer then uses models that the providers",
        "# listed here or added on the page offer, and with no transport named",
        "# it connects to them through Tor. show_in_page = false leaves the",
        "# network out of the page.",
        "[network]",
        "enabled = false",
        "show_in_page = true",
    ]
    if name:
        out.append(f'name = "{name}"')
    if providers:
        out.append(f"providers = {toml_list(providers)}")
    if TARGETS[target][0] == "linux":
        out += ["", SANDBOX_CONFIG.rstrip("\n")]
    if beside_validator:
        out += [
            "",
            "# A validator runs on this computer too. The service and every engine",
            "# it starts run below normal priority, so the validator's work goes",
            "# first (the specification's section 1.7). The validator doesn't serve",
            "# its pressure signal yet, so pressure_url stays unset.",
            "[guard]",
            "low_priority = true",
        ]
    return "\n".join(out) + "\n", gateways


# VM and hosting sessions in the Linux packages: gVisor's runsc, run by
# the sandbox helper. setup.sh adds these tables to a config from an
# earlier release that has neither.
SANDBOX_CONFIG = """# VM and hosting sessions run in gVisor, through the sandbox helper:
# 6529-ai-sandbox.service, which runs as root, reads these tables too, and
# is off until you turn it on with sudo systemctl enable --now
# 6529-ai-sandbox. The service's unit names the helper's socket. Both
# offers are off until you switch one on in the page.
[offers.vm]
backend = "gvisor"
runsc = "/opt/6529-ai/sandbox/runsc"

[offers.hosting]
backend = "gvisor"
runsc = "/opt/6529-ai/sandbox/runsc"
"""


def cmd_config(a):
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    for name, beside in (("alone", False), ("validator", True)):
        text, gateways = render_config(a.target, beside)
        write(out / f"{name}.toml", text)
    if TARGETS[a.target][0] == "linux":
        write(out / "sandbox.toml", SANDBOX_CONFIG)
    if not gateways:
        print("release.py: warning: REGISTRY_GATEWAYS is empty, so the package fetches no registry model "
              "until IPFS is switched on", file=sys.stderr)
    print(f"wrote {out / 'alone.toml'} and {out / 'validator.toml'}")


# --- licenses ----------------------------------------------------------------------

LICENSE_FILE = re.compile(r"(?i)^(licen[cs]e|copying|notice|unlicense|copyright|authors)([-._].*)?$")


def cmd_licenses(a):
    triple = TARGETS[a.target][1]
    # Another workspace, such as OpenVMM's source with its vendored crates,
    # is read offline, from its own folder.
    source = Path(a.source) if a.source else REPO
    offline = ["--offline"] if a.source else []
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", *offline, "--filter-platform", triple],
        cwd=source, check=True, capture_output=True, text=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    names = a.root or ["ai-service", "ai-cli"]
    roots = [p["id"] for p in meta["packages"] if p["name"] in names and p["id"] in set(meta["workspace_members"])]
    if len(roots) != len(names):
        die(f"licenses: {source} has no workspace crate named each of {', '.join(names)}")
    programs = " and ".join("6529-ai and 6529-ai-cli" if n == "ai-service" else n for n in names if n != "ai-cli")
    members = set(meta["workspace_members"])
    seen, todo = set(), list(roots)
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            # Normal dependencies only: build scripts and tests put nothing
            # into the programs.
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    crates = sorted((packages[p] for p in seen if p not in members), key=lambda p: (p["name"], p["version"]))
    lines = [
        f"Rust crates compiled into {programs} for",
        f"{a.target} ({triple}), each with its license and the license files",
        "its package carries.",
        "",
    ]
    missing = []
    for p in crates:
        lines.append("=" * 72)
        lines.append(f"{p['name']} {p['version']}: {p.get('license') or p.get('license_file') or 'no license field'}")
        if p.get("repository"):
            lines.append(p["repository"])
        lines.append("=" * 72)
        root = Path(p["manifest_path"]).parent
        files = sorted(f for f in root.iterdir() if f.is_file() and LICENSE_FILE.match(f.name))
        if not files:
            missing.append(p["name"])
            lines.append("(The package carries no license file; its license is the SPDX expression above.)")
        for f in files:
            lines.append(f"--- {f.name}")
            lines.append(f.read_text(encoding="utf-8", errors="replace").rstrip())
        lines.append("")
    write(a.out, "\n".join(lines) + "\n")
    print(f"wrote the licenses of {len(crates)} crates to {a.out}; {len(missing)} carry no license file")


# --- deps --------------------------------------------------------------------------

LINUX_LIBS = {
    "libc.so.6", "libm.so.6", "libpthread.so.0", "libdl.so.2", "librt.so.1", "libresolv.so.2", "libgcc_s.so.1",
    "libstdc++.so.6", "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1",
}
CUDA_LIBS = {"libcudart.so.12", "libcublas.so.12", "libcublasLt.so.12", "libcuda.so.1"}
# DLLs that come with Microsoft's Visual C++ runtime, which a clean Windows
# lacks; the programs must not need them.
WINDOWS_DENY = re.compile(r"(?i)^(vcruntime|msvcp|concrt|vcomp|vccorlib|ucrtbased|msvcr)")


def programs(stage):
    for sub in ("bin", "engines", "kubo", "sandbox"):
        d = stage / sub
        if d.is_dir():
            yield from sorted(f for f in d.rglob("*") if f.is_file())


# The Mac's MLX engine: a Python runtime with its wheels, whose programs
# load each other by paths relative to themselves, which start with an at
# sign (rpath, loader_path, executable_path). It needs
# macOS 14, newer than the rest of the app; the service refuses MLX on an
# older Mac.
MLX_ENGINE = "engines/mlx"


def macho(path):
    with open(path, "rb") as f:
        return f.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe")


# The load commands that name a library a program needs. A library's own
# name, LC_ID_DYLIB, is none of them: a wheel's can be any path, such as
# the folder its build ran in.
LOAD_COMMANDS = ("LC_LOAD_DYLIB", "LC_LOAD_WEAK_DYLIB", "LC_REEXPORT_DYLIB", "LC_LOAD_UPWARD_DYLIB")


def loaded_libraries(otool_l):
    """The libraries `otool -l` output says a program loads, in order,
    once each: the name of each load command, over every architecture of a
    universal file."""
    libs, command = [], None
    for line in otool_l.splitlines():
        words = line.split()
        if len(words) == 2 and words[0] == "cmd":
            command = words[1]
        elif len(words) >= 2 and words[0] == "name" and command in LOAD_COMMANDS:
            name = line.split("name", 1)[1].rsplit(" (offset", 1)[0].strip()
            if name not in libs:
                libs.append(name)
    return libs


def relative_load_ok(lib, program, stage):
    """Whether a relative load path, one that starts with an at sign,
    names a library inside the MLX engine's own folder: by its file name,
    as anything in the folder may name another through its rpath."""
    root = stage / MLX_ENGINE
    if root not in program.parents:
        return False
    name = lib.rsplit("/", 1)[-1]
    return any(f.name == name for f in root.rglob(name))


def glibc_needed(path):
    found = re.findall(rb"GLIBC_2\.(\d+)", path.read_bytes())
    return max((int(x) for x in found), default=0)


def dumpbin():
    vswhere = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / \
        "Microsoft Visual Studio/Installer/vswhere.exe"
    root = subprocess.run([str(vswhere), "-latest", "-products", "*", "-property", "installationPath"],
                          check=True, capture_output=True, text=True).stdout.strip()
    tools = sorted((Path(root) / "VC/Tools/MSVC").iterdir())[-1]
    return str(tools / "bin/Hostx64/x64/dumpbin.exe")


def cmd_deps(a):
    os_name = TARGETS[a.target][0]
    stage = Path(a.stage)
    bad, notes = [], {}
    if os_name == "linux":
        allowed = LINUX_LIBS | (CUDA_LIBS if a.target.endswith("cuda") else set())
        glibc = 0
        for f in list(programs(stage)) + sorted((stage / "lib").glob("*.so*")):
            dyn = subprocess.run(["readelf", "-d", str(f)], capture_output=True, text=True).stdout
            needed = re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]]+)\]", dyn)
            in_stage = {p.name for p in (stage / "lib").glob("*.so*")}
            for lib in needed:
                if lib not in allowed and lib not in in_stage:
                    bad.append(f"{f.relative_to(stage)} needs {lib}")
            glibc = max(glibc, glibc_needed(f))
        notes["min_glibc"] = f"2.{glibc}"
    elif os_name == "macos":
        minos, mlx_minos = [], []
        for f in programs(stage):
            if not macho(f):
                continue
            load = subprocess.run(["otool", "-l", str(f)], capture_output=True, text=True).stdout
            for lib in loaded_libraries(load):
                if lib.startswith("/usr/lib/") or lib.startswith("/System/Library/"):
                    continue
                if lib.startswith("@") and relative_load_ok(lib, f, stage):
                    continue
                bad.append(f"{f.relative_to(stage)} loads {lib}")
            found = [tuple(int(x) for x in m.split(".")) for m in re.findall(r"minos (\d+(?:\.\d+)*)", load)]
            (mlx_minos if stage / MLX_ENGINE in f.parents else minos).extend(found)
        notes["min_macos"] = ".".join(str(x) for x in max(minos)) if minos else "unknown"
        if mlx_minos:
            notes["min_macos_mlx"] = ".".join(str(x) for x in max(mlx_minos))
    else:
        tool = dumpbin()
        for f in programs(stage):
            if f.suffix.lower() != ".exe":
                continue
            out = subprocess.run([tool, "/nologo", "/dependents", str(f)], capture_output=True, text=True).stdout
            dlls = re.findall(r"^\s+(\S+\.dll)\s*$", out, re.M | re.I)
            for dll in dlls:
                if WINDOWS_DENY.match(dll):
                    bad.append(f"{f.relative_to(stage)} needs {dll}, from the Visual C++ runtime")
                elif dll.lower() == "vulkan-1.dll" and not a.target.endswith("vulkan"):
                    bad.append(f"{f.relative_to(stage)} needs vulkan-1.dll on a target without Vulkan")
    if bad:
        die("programs load libraries the package doesn't carry:\n  " + "\n  ".join(bad))
    if notes:
        (stage / ".deps.json").write_text(json.dumps(notes), encoding="utf-8")
    print("every program loads only system libraries" + (" " + json.dumps(notes) if notes else ""))


# --- info --------------------------------------------------------------------------

def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def source_commit():
    """The commit the source came from, and whether the tree differs from it."""
    try:
        commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=REPO, check=True,
                                capture_output=True, text=True).stdout.strip()
        dirty = bool(subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=REPO,
                                    check=True, capture_output=True, text=True).stdout.strip())
        return commit, dirty
    except (OSError, subprocess.CalledProcessError):
        commit = os.environ.get("SOURCE_COMMIT", "")
        if not re.fullmatch(r"[0-9a-f]{40}", commit):
            die("the source is not a git checkout: set SOURCE_COMMIT to the 40-digit commit it came from")
        return commit, False


def tsv(path):
    rows = (path.read_text(encoding="utf-8").splitlines())
    head = rows[0].split("\t")
    return [dict(zip(head, r.split("\t"))) for r in rows[1:] if r.strip()]


def first_line(cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True)
        text = (out.stdout or out.stderr).strip()
        return text.splitlines()[0] if text else "unknown"
    except OSError:
        return "not found"


def engines_pinned():
    names = ("llama.cpp", "whisper.cpp", "stable-diffusion.cpp", "stable-diffusion.cpp-ggml")
    return [{"name": r["name"], "tag": r["tag"], "commit": r["commit"]}
            for r in tsv(REPO / "pins/engines.tsv") if r["name"] in names]


def cmd_info(a):
    stage = Path(a.stage)
    os_name = TARGETS[a.target][0]
    commit, dirty = source_commit()
    version = re.search(r'^version = "([^"]+)"', (REPO / "Cargo.toml").read_text(), re.M).group(1)
    tools = {"rustc": first_line(["rustc", "--version"]), "cmake": first_line(["cmake", "--version"])}
    if os_name == "linux":
        tools["cc"] = first_line(["cc", "--version"])
        if a.target.endswith("cuda"):
            tools["nvcc"] = first_line(["sh", "-c", "nvcc --version | tail -n 2 | head -n 1"])
    elif os_name == "macos":
        tools["cc"] = first_line(["cc", "--version"])
        tools["macos"] = first_line(["sw_vers", "-productVersion"])
    else:
        tools["msvc"] = Path(dumpbin()).parents[3].name
        sdk = os.environ.get("VULKAN_SDK")
        if a.target.endswith("vulkan") and sdk:
            tools["vulkan_sdk"] = Path(sdk).name
    deps_file = stage / ".deps.json"
    deps = json.loads(deps_file.read_text()) if deps_file.exists() else {}
    if deps_file.exists():
        deps_file.unlink()
    cuda = None
    if a.target.endswith("cuda"):
        # NVIDIA's archives for this target's processor: sbsa is arm64's.
        platform = "linux-sbsa" if a.target.startswith("linux-arm64") else "linux-x86_64"
        cuda = {r["name"]: r["release"] for r in tsv(REPO / "pins/binaries.tsv")
                if r["name"].startswith("cuda-") and r["name"].endswith("-" + platform)}
    files = []
    for f in sorted(stage.rglob("*")):
        if f.is_file() and f.name != "build-info.json":
            files.append({"path": f.relative_to(stage).as_posix(), "sha256": sha256_file(f),
                          "bytes": f.stat().st_size})
    info = {
        "name": "6529 AI",
        "version": version,
        "target": a.target,
        "commit": commit,
        "dirty": dirty,
        "built": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "engines": engines_pinned(),
        "kubo": a.kubo,
        "gvisor": a.gvisor or None,
        "cuda": cuda,
        "tools": tools,
        "requires": deps,
        "files": files,
        # A build that trusts the end to end tests' key, by the mark its
        # programs hold; release.py manifest refuses one.
        "test_feed": any(TEST_FEED_MARK in f.read_bytes() for f in programs(stage)),
    }
    write(stage / "build-info.json", json.dumps(info, indent=2) + "\n")
    print(f"wrote {stage / 'build-info.json'}: {len(files)} files, commit {commit[:12]}"
          + (", with changes not committed" if dirty else ""))


# --- manifest ----------------------------------------------------------------------

PACKAGE = re.compile(r"\.(dmg|deb|tar\.gz|exe)$")


def build_fault(info, a):
    """Why one build record can't go into a release, or None."""
    if not isinstance(info, dict) or info.get("target") not in TARGETS:
        return "it names no target release.py knows"
    if info.get("test_feed") is not False and not a.allow_test_feed:
        return ("its programs trust the end to end tests' key (a test-feed build), or its record doesn't say: "
                "never a release; make the record again with release.py info")
    if info.get("dirty") is not False and not a.allow_dirty:
        return "it was built from a tree with changes not committed; build again from a clean checkout"
    return None


def cmd_manifest(a):
    """Every package in DIST, each with the record of the stage, or stages,
    it was made from: FILE.build-info.json, or FILE.TARGET.build-info.json
    for the Windows installer, which carries two stages' engines. Each
    record is checked on its own. Two packages of one target, the .deb and
    the .tar.gz that package-linux.sh makes from one stage, must carry the
    same record."""
    dist = Path(a.dist)
    artifacts, builds, record_of = [], {}, {}
    for f in sorted(dist.iterdir()):
        m = PACKAGE.search(f.name)
        if not m or not f.is_file():
            continue
        records = sorted(dist.glob(f.name + ".*build-info.json"))
        if not records:
            die(f"{f.name} has no build-info.json beside it: make it with a package script")
        infos = []
        for r in records:
            try:
                i = json.loads(r.read_text(encoding="utf-8"))
            except ValueError:
                die(f"{r.name} is not JSON: make it again with release.py info")
            why = build_fault(i, a)
            if why:
                die(f"{r.name}: {why}")
            seen = builds.get(i["target"])
            if seen is not None and seen != i:
                die(f"{r.name} and {record_of[i['target']]} are records of {i['target']} that differ: "
                    "make both packages from one stage")
            builds[i["target"]], record_of[i["target"]] = i, r.name
            infos.append(i)
        sha = sha256_file(f)
        # sign-remote.sh writes FILE.signed.json beside each file it signed.
        signed = False
        record = dist / (f.name + ".signed.json")
        if record.exists():
            s = json.loads(record.read_text(encoding="utf-8"))
            if s.get("sha256") != sha:
                die(f"{record.name} describes another file than {f.name}: sign it again, or delete the record")
            signed = s["signing"]
        artifacts.append({
            "file": f.name,
            "kind": m.group(1),
            "version": infos[0]["version"],
            "commit": infos[0]["commit"],
            "targets": sorted(i["target"] for i in infos),
            "sha256": sha,
            "bytes": f.stat().st_size,
            "signed": signed,
        })
    if not artifacts:
        die(f"no package in {dist}")
    commits = sorted({b["commit"] for b in builds.values()})
    versions = sorted({b["version"] for b in builds.values()})
    if (len(commits) > 1 or len(versions) > 1) and not a.allow_mixed:
        die(f"the packages come from different sources: commits {commits}, versions {versions}; "
            "build them all from one commit, or pass --allow-mixed for a test")
    engines = {json.dumps(b["engines"]) for b in builds.values()}
    if len(engines) > 1:
        die("the packages' engines come from different pins")
    first = next(iter(builds.values()))
    manifest = {
        "name": "6529 AI",
        "version": versions[0] if len(versions) == 1 else versions,
        "status": "release candidate",
        "commit": commits[0] if len(commits) == 1 else commits,
        "engines": first["engines"],
        "kubo": sorted({b["kubo"] for b in builds.values()}),
        "gvisor": sorted({b["gvisor"] for b in builds.values() if b.get("gvisor")}),
        # The CUDA libraries of each CUDA target, x86_64's and arm64's.
        "cuda": {k: v for b in builds.values() for k, v in (b["cuda"] or {}).items()} or None,
        "artifacts": artifacts,
        "test_feed": any(b.get("test_feed") for b in builds.values()),
        "builds": [{k: b[k] for k in ("target", "commit", "built", "tools", "requires")}
                   for _, b in sorted(builds.items())],
    }
    write(dist / "manifest.json", json.dumps(manifest, indent=2) + "\n")
    sums = "".join(f"{x['sha256']}  {x['file']}\n" for x in artifacts)
    sums += f"{sha256_file(dist / 'manifest.json')}  manifest.json\n"
    write(dist / "SHA256SUMS", sums)
    # From 0.1.0-rc.3 on, SHA256SUMS is published unsigned: 6529's signed
    # release list carries each file's SHA-256.
    old = dist / "SHA256SUMS.sig"
    if old.exists():
        old.unlink()
        print(f"removed {old}: SHA256SUMS is published unsigned")
    unsigned = [x["file"] for x in artifacts if not x["signed"] and x["kind"] in ("dmg", "exe")]
    print(f"wrote {dist / 'manifest.json'} and {dist / 'SHA256SUMS'}: {len(artifacts)} packages, "
          f"version {manifest['version']}, commit {manifest['commit']}"
          + (f"; not signed: {', '.join(unsigned)}" if unsigned else ""))


# --- bundle ------------------------------------------------------------------------

# The Windows program files the installer carries, by their path in the
# folder package-windows.sh lays out, and the uninstaller Inno Setup makes.
# The signing workflow (sign-remote.sh) signs these and refuses any other
# program.
WINDOWS_REQUIRED = ["bin/6529-ai.exe", "bin/6529-ai-cli.exe", "bin/6529-ai-tray.exe", "bin/openvmm.exe",
                    "kubo/ipfs.exe"] + [
    f"engines/{b}/{e}-server.exe" for b in ("cpu", "vulkan") for e in ("llama", "whisper", "sd")]
# The signing workflow signs these and refuses a bundle with any other
# program; bin/openvmm.exe and bin/6529-ai-tray.exe need it to take those
# too.
WINDOWS_PROGRAM = re.compile(
    r"^(bin/(6529-ai(-cli|-tray)?|openvmm)\.exe|kubo/ipfs\.exe|engines/(cpu|vulkan)/[a-z0-9][a-z0-9._-]*\.(exe|dll))$")
UNINSTALLER = re.compile(r"^uninst-[0-9]+\.[0-9]+\.[0-9]+-[0-9a-f]{10}\.e32$")
PROGRAM_SUFFIXES = (".exe", ".dll", ".sys", ".ocx", ".scr", ".cpl", ".msi", ".com", ".node", ".e32")


def cargo_version():
    return re.search(r'^version = "([^"]+)"', (REPO / "Cargo.toml").read_text(), re.M).group(1)


def is_disk_image(path):
    """Whether path ends with the 512-byte trailer of a UDIF disk image,
    which hdiutil writes and which starts with "koly"."""
    size = path.stat().st_size
    if size < 512:
        return False
    with open(path, "rb") as f:
        f.seek(size - 512)
        return f.read(4) == b"koly"


# A disk image's code signature: the "koly" trailer gives its offset and
# length at bytes 0x128 and 0x130. It is a superblob of indexed blobs. The
# CMS signature, with the signer's certificate, is in a blob wrapper in
# slot 0x10000; `xcrun stapler staple` puts Apple's notarization ticket,
# which starts with "s8ch", in one in slot 0x10002.
CS_SUPERBLOB, CS_BLOBWRAPPER, CS_SLOT_CMS, CS_SLOT_TICKET = 0xFADE0CC0, 0xFADE0B01, 0x10000, 0x10002


def wrapped_blobs(path):
    """({slot: the contents of its blob wrapper}, None) of the disk image
    at path's code signature, or (None, why it has none)."""
    path = Path(path)
    size = path.stat().st_size
    if size < 512:
        return None, "it is too short to be a disk image"
    with open(path, "rb") as f:
        f.seek(size - 512)
        koly = f.read(512)
        if koly[:4] != b"koly":
            return None, "it has no disk image trailer"
        off, length = struct.unpack(">QQ", koly[0x128:0x138])
        if length == 0:
            return None, "it has no code signature: sign it with sign-remote.sh macos"
        if length < 12 or length > 1 << 20 or off + length > size - 512:
            return None, "its code signature's place in the file is wrong"
        f.seek(off)
        blob = f.read(length)
    magic, total, count = struct.unpack(">III", blob[:12])
    if magic != CS_SUPERBLOB or total > length or 12 + 8 * count > total:
        return None, "its code signature isn't a superblob"
    out = {}
    for k in range(count):
        slot, at = struct.unpack(">II", blob[12 + 8 * k:20 + 8 * k])
        if at + 8 > total:
            continue
        bmagic, blen = struct.unpack(">II", blob[at:at + 8])
        if bmagic == CS_BLOBWRAPPER and 8 < blen <= total - at:
            out[slot] = blob[at + 8:at + blen]
    return out, None


def unstapled(path):
    """Why the disk image at path carries no stapled notarization ticket,
    or None when it carries one. The updater of 0.1.0-rc.8 and later checks
    the disk image with Gatekeeper alone, which accepts a stapled ticket
    with no network; one with no ticket fails on a Mac offline."""
    blobs, why = wrapped_blobs(path)
    if why:
        return why
    if len(blobs.get(CS_SLOT_TICKET, b"")) > 4 and blobs[CS_SLOT_TICKET][:4] == b"s8ch":
        return None
    return "its code signature holds no stapled notarization ticket: staple it with xcrun stapler staple"


def _ber(b, i, end, depth=0):
    """(tag, start, end, next) of the BER element at b[i], within b[:end]:
    its contents are b[start:end], and the element after it starts at
    next. codesign writes the outer parts of a CMS signature with
    indefinite lengths, which end at two zero bytes."""
    if i + 2 > end or depth > 32:
        raise ValueError("an element runs past its parent")
    tag, n, i = b[i], b[i + 1], i + 2
    if n == 0x80:
        if not tag & 0x20:
            raise ValueError("an indefinite length on a primitive element")
        j = i
        while b[j:j + 2] != b"\0\0":
            j = _ber(b, j, end, depth + 1)[3]
        return tag, i, j, j + 2
    if n & 0x80:
        k = n & 0x7F
        if not 1 <= k <= 4 or i + k > end:
            raise ValueError("a length is wrong")
        n, i = int.from_bytes(b[i:i + k], "big"), i + k
    if i + n > end:
        raise ValueError("an element runs past its parent")
    return tag, i, i + n, i + n


def _der_items(b, start, end):
    out = []
    while start < end:
        t, s, e, start = _ber(b, start, end)
        out.append((t, s, e))
    return out


def _der_name(b, s, e):
    """A distinguished name's attributes, {OID bytes: text}."""
    out = {}
    for _, rs, re_ in _der_items(b, s, e):
        for _, as_, ae in _der_items(b, rs, re_):
            (ot, os_, oe), (vt, vs, ve) = _der_items(b, as_, ae)[:2]
            if ot == 0x06:
                out[bytes(b[os_:oe])] = b[vs:ve].decode("utf-16-be" if vt == 0x1E else "utf-8", "replace")
    return out


OID_CN, OID_OU = b"\x55\x04\x03", b"\x55\x04\x0b"


def cms_signer(cms):
    """The subject {OID: text} of the certificate a CMS SignedData names as
    its signer. It is read, not verified: nothing here checks the
    signature or the certificate's chain."""
    _, s, e, _ = _ber(cms, 0, len(cms))
    _, ds, de = _der_items(cms, s, e)[1]
    _, ss, se = _der_items(cms, ds, de)[0]
    parts = _der_items(cms, ss, se)
    certs = next(((s2, e2) for t, s2, e2 in parts if t == 0xA0), None)
    if certs is None or parts[-1][0] != 0x31:
        raise ValueError("no certificates or no signer")
    _, sis, sie = _der_items(cms, parts[-1][1], parts[-1][2])[0]
    sid = _der_items(cms, sis, sie)[1]
    if sid[0] != 0x30:
        raise ValueError("the signer is named by key, not by issuer and serial")
    issuer, serial = (cms[x:y] for _, x, y in _der_items(cms, sid[1], sid[2])[:2])
    for _, cs, ce in _der_items(cms, *certs):
        _, ts, te = _der_items(cms, cs, ce)[0]
        tbs = _der_items(cms, ts, te)
        if tbs[0][0] == 0xA0:
            tbs = tbs[1:]
        if cms[tbs[0][1]:tbs[0][2]] == serial and cms[tbs[2][1]:tbs[2][2]] == issuer:
            return _der_name(cms, tbs[4][1], tbs[4][2])
    raise ValueError("no certificate is the signer's")


def disk_image_signer(path):
    """(the identity, None) that the disk image's code signature names, as
    "Developer ID Application: NAME (TEAM)", once it is 6529's; or (None,
    why not). Read from the signature, not verified: Gatekeeper on a Mac
    verifies it."""
    blobs, why = wrapped_blobs(path)
    if why:
        return None, why
    if CS_SLOT_CMS not in blobs:
        return None, "its code signature holds no CMS signature"
    try:
        subject = cms_signer(blobs[CS_SLOT_CMS])
    except (ValueError, IndexError) as e:
        return None, f"its CMS signature can't be read: {e}"
    cn, ou = subject.get(OID_CN, ""), subject.get(OID_OU, "")
    team = cn[len(APPLE_SIGNER):-1] if cn.startswith(APPLE_SIGNER) and cn.endswith(")") else ""
    if not re.fullmatch(r"[A-Z0-9]{10}", team) or ou != team:
        return None, f"its signer is {cn or 'unnamed'}, not 6529's Developer ID Application identity"
    return cn, None


def _tlv(tag, body):
    n = len(body)
    if n < 0x80:
        return bytes([tag, n]) + body
    k = (n.bit_length() + 7) // 8
    return bytes([tag, 0x80 | k]) + n.to_bytes(k, "big") + body


def made_up_cms(cn, ou):
    """A CMS SignedData laid out as codesign writes one, with one made-up
    certificate, of subject CN and OU, named as the signer and no
    signature. For the self-test."""
    def name(pairs):
        return _tlv(0x30, b"".join(_tlv(0x31, _tlv(0x30, _tlv(0x06, o) + _tlv(0x0C, v.encode()))) for o, v in pairs))
    issuer, serial = name([(OID_CN, "A made-up CA")]), _tlv(0x02, b"\x01")
    alg = _tlv(0x30, _tlv(0x06, b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0b"))
    tbs = _tlv(0x30, _tlv(0xA0, _tlv(0x02, b"\x02")) + serial + alg + issuer + _tlv(0x30, b"")
               + name([(OID_CN, cn), (OID_OU, ou)]))
    cert = _tlv(0x30, tbs + alg + _tlv(0x03, b"\x00"))
    signer = _tlv(0x30, _tlv(0x02, b"\x01") + _tlv(0x30, issuer + serial))
    signed = _tlv(0x30, _tlv(0x02, b"\x01") + _tlv(0x31, b"") + _tlv(0x30, _tlv(0x06, b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01"))
                  + _tlv(0xA0, cert) + _tlv(0x31, signer))
    return _tlv(0x30, _tlv(0x06, b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02") + _tlv(0xA0, signed))


def made_up_disk_image(payload, ticket=True, signer=None):
    """Bytes laid out as a signed disk image: payload, a superblob with a
    made-up code directory, with signer (CN, OU) a CMS signature naming
    that certificate (or signer itself, a CMS signature's bytes), and, if
    ticket, a stapled ticket; then the trailer. For the self-test."""
    blobs = [(0, struct.pack(">II", 0xFADE0C02, 16) + b"\0" * 8)]
    if signer:
        cms = signer if isinstance(signer, bytes) else made_up_cms(*signer)
        blobs.append((CS_SLOT_CMS, struct.pack(">II", CS_BLOBWRAPPER, 8 + len(cms)) + cms))
    if ticket:
        t = b"s8ch" + b"\1\0\0\0" + b"made-up ticket"
        blobs.append((CS_SLOT_TICKET, struct.pack(">II", CS_BLOBWRAPPER, 8 + len(t)) + t))
    head = 12 + 8 * len(blobs)
    index, body, at = b"", b"", head
    for slot, b in blobs:
        index += struct.pack(">II", slot, at)
        body += b
        at += len(b)
    sig = struct.pack(">III", CS_SUPERBLOB, at, len(blobs)) + index + body
    koly = bytearray(512)
    koly[:4] = b"koly"
    koly[0x128:0x138] = struct.pack(">QQ", len(payload), len(sig))
    return payload + sig + bytes(koly)


def file_fact(path, name):
    with open(path, "rb") as f:
        if f.read(2) != b"MZ":
            die(f"{path} is not a Windows program file")
    return {"path": name, "sha256": sha256_file(path), "size": path.stat().st_size}


def cmd_bundle(a):
    """The zip that sign-remote.sh sends to the signing workflow:
    build-info.json, which lists every file with its SHA-256 and size, and
    the files under windows/ and macos/. The workflow refuses a file the
    list doesn't name."""
    version = cargo_version()
    facts = {"name": "6529 AI", "version": version, "kind": a.kind}
    files, records = [], []
    if a.kind == "programs":
        if not (a.windows_src or a.macos_dmg):
            die("bundle --kind programs takes --windows-src with --uninstaller, --macos-dmg, or both")
        if a.windows_src:
            src = Path(a.windows_src)
            records += [json.loads(r.read_text(encoding="utf-8"))
                        for r in sorted((src / "build-info").glob("windows-x64-*.json"))]
            if len(records) != 2:
                die(f"{src / 'build-info'} holds {len(records)} stage records, not the CPU and the Vulkan one: "
                    "run package-windows.sh layout")
            listed = []
            for f in sorted(src.rglob("*")):
                rel = f.relative_to(src).as_posix()
                if not f.is_file():
                    continue
                if WINDOWS_PROGRAM.match(rel):
                    listed.append((file_fact(f, rel), f))
                elif f.name.lower().endswith(PROGRAM_SUFFIXES):
                    die(f"{rel} is a program file that sign-6529-ai.yml doesn't sign; it refuses the bundle")
            names = {fact["path"] for fact, _ in listed}
            missing = [p for p in WINDOWS_REQUIRED if p not in names]
            if missing:
                die(f"{src} lacks {', '.join(missing)}: run package-windows.sh layout")
            if not a.uninstaller:
                die("bundle --windows-src needs --uninstaller, the folder package-windows.sh layout writes it to")
            found = sorted(f for f in Path(a.uninstaller).iterdir() if f.is_file())
            if len(found) != 1 or not UNINSTALLER.match(found[0].name):
                die(f"{a.uninstaller} must hold Inno Setup's uninstaller alone, uninst-VERSION-HASH.e32: "
                    "run package-windows.sh layout")
            listed.append((file_fact(found[0], "uninstaller/" + found[0].name), found[0]))
            facts["windows"] = {"files": [fact for fact, _ in listed]}
            files += [("windows/" + fact["path"], path) for fact, path in listed]
        if a.macos_dmg:
            dmg = Path(a.macos_dmg)
            if dmg.name != f"6529-ai-{version}-macos-arm64.dmg":
                die(f"{dmg.name} is not 6529-ai-{version}-macos-arm64.dmg, the disk image of this checkout's version")
            if not is_disk_image(dmg):
                die(f"{dmg} is not a disk image: it lacks the trailer hdiutil writes")
            record = dmg.with_name(dmg.name + ".build-info.json")
            if not record.exists():
                die(f"no {record.name} beside {dmg.name}: copy it from the Mac's dist folder too")
            records.append(json.loads(record.read_text(encoding="utf-8")))
            facts["macos"] = {"dmg": {"name": dmg.name, "sha256": sha256_file(dmg), "size": dmg.stat().st_size}}
            files.append(("macos/" + dmg.name, dmg))
    else:
        if not a.installer:
            die("bundle --kind installer takes --installer FILE")
        exe = Path(a.installer)
        if exe.name != f"6529-ai-{version}-windows-x64-setup.exe":
            die(f"{exe.name} is not 6529-ai-{version}-windows-x64-setup.exe")
        records += [json.loads(r.read_text(encoding="utf-8"))
                    for r in sorted(exe.parent.glob(exe.name + ".*build-info.json"))]
        if len(records) != 2:
            die(f"{exe.name} has {len(records)} build-info.json files beside it, not 2: build it with package-windows.sh")
        facts["windows"] = {"installer": {"name": exe.name, "sha256": sha256_file(exe), "size": exe.stat().st_size}}
        files.append(("windows/" + exe.name, exe))
    commits = sorted({r["commit"] for r in records})
    if len(commits) != 1:
        die(f"the files come from different commits: {commits}")
    if any(r["version"] != version for r in records):
        die(f"a build's version differs from this checkout's {version}")
    if any(r["dirty"] for r in records) and not a.allow_dirty:
        die("a build comes from a tree with changes not committed; 6529's identities sign only a clean commit's build")
    facts["commit"] = commits[0]
    out = Path(a.out)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        z.writestr("build-info.json", json.dumps(facts, indent=2) + "\n")
        for name, path in files:
            z.write(path, name)
    for name, path in files:
        print(f"  {sha256_file(path)}  {name}")
    print(f"wrote {out}: {len(files)} files to sign ({a.kind}), version {version}, commit {commits[0][:12]}")


# --- check-signed --------------------------------------------------------------------
# What sign-remote.sh checks here of the files a signing run returns,
# before it writes the record that release.py manifest reads.

# 6529's Windows code-signing certificate, by its SHA-1 thumbprint as
# Get-AuthenticodeSignature gives it. It is valid until 27 July 2027; its
# successor needs a commit that changes this line.
WINDOWS_SIGNER = "6529 Collection LLC"
WINDOWS_THUMBPRINT = "116390BEDB99C8789B5E2D6833FBF274D05EA310"
# 6529's Developer ID Application identity, its team ID in parentheses
# after this.
APPLE_SIGNER = "Developer ID Application: 6529 Collection LLC ("
SIGNED_SUFFIXES = (".exe", ".dll", ".e32")

# Every file under $env:SIGDIR, with its Authenticode signature, as JSON.
AUTHENTICODE_PS = r"""
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = (Resolve-Path -LiteralPath $env:SIGDIR).ProviderPath.TrimEnd('\')
$rows = @(Get-ChildItem -LiteralPath $root -Recurse -File -Force | Sort-Object FullName | ForEach-Object {
  $s = Get-AuthenticodeSignature -LiteralPath $_.FullName
  [ordered]@{ path = $_.FullName.Substring($root.Length + 1).Replace('\', '/'); status = [string]$s.Status
    thumbprint = [string]$s.SignerCertificate.Thumbprint; subject = [string]$s.SignerCertificate.Subject
    timestamped = $null -ne $s.TimeStamperCertificate }
})
ConvertTo-Json -InputObject $rows -Compress -Depth 3
"""


def authenticode_rows(folder):
    """Each file under folder, with its Authenticode signature as Windows
    checks it: path, status, thumbprint, subject and timestamped."""
    ps = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "WindowsPowerShell" / "v1.0" / "powershell.exe"
    run = subprocess.run([str(ps), "-NoProfile", "-NonInteractive", "-EncodedCommand",
                          base64.b64encode(AUTHENTICODE_PS.encode("utf-16-le")).decode("ascii")],
                         capture_output=True, env={**os.environ, "SIGDIR": str(Path(folder).resolve())})
    if run.returncode != 0:
        die(f"PowerShell couldn't read the signatures in {folder}: {run.stderr.decode('utf-8', 'replace').strip()}")
    try:
        rows = json.loads(run.stdout.decode("utf-8-sig"))
    except ValueError:
        die(f"PowerShell's list of the signatures in {folder} is not JSON")
    return rows if isinstance(rows, list) else [rows]


def authenticode_faults(rows, thumbprint=WINDOWS_THUMBPRINT):
    """Why the files in rows don't count as signed by 6529, or [] when
    they do. Every file but the run's SHA256SUMS must be a program file
    whose signature Windows calls Valid, timestamped, and made with the
    certificate of that thumbprint."""
    faults, programs = [], 0
    for r in rows:
        p = str(r.get("path", ""))
        if p == "SHA256SUMS":
            continue
        if not p.lower().endswith(SIGNED_SUFFIXES):
            faults.append(f"{p}: not a program file")
            continue
        programs += 1
        if r.get("status") != "Valid":
            faults.append(f"{p}: its signature is {r.get('status')}")
        elif r.get("timestamped") is not True:
            faults.append(f"{p}: its signature has no timestamp")
        elif str(r.get("thumbprint", "")).upper() != thumbprint:
            faults.append(f"{p}: signed by {r.get('subject')} with the certificate {r.get('thumbprint')}, "
                          f"not {WINDOWS_SIGNER}'s {thumbprint}")
    if not programs:
        faults.append("no program file to check")
    return faults


def gatekeeper_fault(code, said, identity):
    """Why `spctl -a -vv -t open --context context:primary-signature` on a
    disk image, which exited with code and said `said`, doesn't accept it
    as notarized and signed by identity; or None."""
    lines = [x.strip() for x in said.splitlines()]
    if code != 0:
        return f"Gatekeeper refuses it: {' '.join(x for x in lines if x)}"
    if "source=Notarized Developer ID" not in lines:
        source = next((x for x in lines if x.startswith("source=")), "source unknown")
        return f"Gatekeeper accepts it as {source.removeprefix('source=')}, not Notarized Developer ID"
    if f"origin={identity}" not in lines:
        origin = next((x for x in lines if x.startswith("origin=")), "origin unknown")
        return f"Gatekeeper names {origin.removeprefix('origin=')}, not {identity}"
    return None


def cmd_check_signed(a):
    """Checks a signing run's files before sign-remote.sh records them as
    signed. Prints, last, one line of what was checked here; exits 1 at a
    fault."""
    if a.windows:
        if os.name != "nt":
            die("Authenticode signatures are checked on Windows alone")
        rows = authenticode_rows(a.windows)
        for r in rows:
            print(f"  {r.get('path')}: {r.get('status')}, signer {r.get('subject')}")
        faults = authenticode_faults(rows)
        if faults:
            die("the run's files aren't signed by 6529: " + "; ".join(faults))
        n = sum(1 for r in rows if r.get("path") != "SHA256SUMS")
        print(f"checked here: {n} files Valid and timestamped, signed with {WINDOWS_SIGNER}'s certificate {WINDOWS_THUMBPRINT}")
        return
    dmg = Path(a.dmg)
    identity, why = disk_image_signer(dmg)
    if why:
        die(f"{dmg.name}: {why}")
    checked = [f"signed by {identity}, as its signature names (read here, not verified)"]
    if a.not_notarized:
        checked.append("not notarized (NOTARIZE=false), never a release")
    else:
        why = unstapled(dmg)
        if why:
            die(f"{dmg.name}: {why}")
        checked.append("a stapled notarization ticket")
    if a.not_notarized:
        checked.append("Gatekeeper not run: it refuses a disk image not notarized")
    elif sys.platform == "darwin":
        run = subprocess.run(["/usr/sbin/spctl", "-a", "-vv", "-t", "open", "--context", "context:primary-signature",
                              str(dmg)], capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"})
        why = gatekeeper_fault(run.returncode, run.stdout + "\n" + run.stderr, identity)
        if why:
            die(f"{dmg.name}: {why}")
        checked.append("Gatekeeper accepts it as Notarized Developer ID")
    else:
        checked.append("Gatekeeper not run here, as this is not a Mac")
    print("checked here: " + "; ".join(checked))


# --- Ed25519 (RFC 8032), checking only -----------------------------------------------
# The release key signs in AWS KMS. This checks its signatures with Python
# alone, so anyone can check a release with the Python their system has.
# It follows the reference code in section 6 of RFC 8032. It is slow, a
# few milliseconds a signature, and not constant-time: it handles public
# data only.

_P = 2**255 - 19
_L = 2**252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)


def _recover_x(y, sign):
    if y >= _P:
        return None
    x2 = (y * y - 1) * pow(_D * y * y + 1, _P - 2, _P) % _P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P != 0:
        x = x * _SQRT_M1 % _P
    if (x * x - x2) % _P != 0:
        return None
    if (x & 1) != sign:
        x = _P - x
    return x


def _add(p, q):
    # Points in extended coordinates (X, Y, Z, T): x = X/Z, y = Y/Z, xy = T/Z.
    a = (p[1] - p[0]) * (q[1] - q[0]) % _P
    b = (p[1] + p[0]) * (q[1] + q[0]) % _P
    c = 2 * p[3] * q[3] * _D % _P
    d = 2 * p[2] * q[2] % _P
    e, f, g, h = b - a, d - c, d + c, b + a
    return (e * f % _P, g * h % _P, f * g % _P, e * h % _P)


def _mul(s, p):
    q = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            q = _add(q, p)
        p = _add(p, p)
        s >>= 1
    return q


def _equal(p, q):
    return (p[0] * q[2] - q[0] * p[2]) % _P == 0 and (p[1] * q[2] - q[1] * p[2]) % _P == 0


def _decompress(b):
    y = int.from_bytes(b, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    return None if x is None else (x, y, 1, x * y % _P)


_GY = 4 * pow(5, _P - 2, _P) % _P
_GX = _recover_x(_GY, 0)
_G = (_GX, _GY, 1, _GX * _GY % _P)


def ed25519_verify(public, message, signature):
    """True when signature is public's Ed25519 signature of message."""
    if len(public) != 32 or len(signature) != 64:
        return False
    a = _decompress(public)
    r = _decompress(signature[:32])
    if a is None or r is None:
        return False
    s = int.from_bytes(signature[32:], "little")
    if s >= _L:
        return False
    h = int.from_bytes(hashlib.sha512(signature[:32] + public + message).digest(), "little") % _L
    return _equal(_mul(s, _G), _add(r, _mul(h, a)))


# --- verify: the SHA256SUMS.sig of 0.1.0-rc.1 and rc.2 ---------------------------
# Those two releases' SHA256SUMS carry the Ed25519 key's signature,
# release-key-ed25519.pub. From 0.1.0-rc.3 on, SHA256SUMS is published
# unsigned, and 6529's signed release list carries each file's SHA-256.

# The DER prefix of an Ed25519 public key (SubjectPublicKeyInfo), before
# its 32 bytes.
ED25519_SPKI = bytes.fromhex("302a300506032b6570032100")
SUMS_LINE = re.compile(r"^([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._+-]*)$")
HEX40 = re.compile(r"^[0-9a-f]{40}$")
HEX64 = re.compile(r"^[0-9a-f]{64}$")


def read_public_key(path):
    text = Path(path).read_text(encoding="ascii")
    m = re.search(r"-----BEGIN PUBLIC KEY-----([A-Za-z0-9+/=\s]+)-----END PUBLIC KEY-----", text)
    der = base64.b64decode("".join(m.group(1).split())) if m else b""
    if len(der) != 44 or not der.startswith(ED25519_SPKI):
        die(f"{path} holds no Ed25519 public key in PEM form")
    return der[len(ED25519_SPKI):]


def sums_entries(data):
    """The (sha256, name) lines of a SHA256SUMS, refusing anything else."""
    text = data.decode("utf-8")
    if not text.endswith("\n"):
        die("SHA256SUMS doesn't end with a line break")
    out = []
    for line in text[:-1].split("\n"):
        m = SUMS_LINE.match(line)
        if not m:
            die(f"SHA256SUMS has a line not of the form 'SHA-256, two spaces, file name': {line[:80]!r}")
        out.append((m.group(1), m.group(2)))
    return out


def cmd_verify(a):
    """A release of 0.1.0-rc.1 or rc.2: SHA256SUMS.sig with the Ed25519 key,
    then each file. A later release's SHA256SUMS is unsigned: check its
    files against the signed release list with verify-feed --files."""
    dist = Path(a.dist)
    sums, sig = dist / "SHA256SUMS", dist / "SHA256SUMS.sig"
    for f in (sums, sig):
        if not f.exists():
            die(f"no {f}: download SHA256SUMS and SHA256SUMS.sig from the release")
    data = sums.read_bytes()
    if not ed25519_verify(read_public_key(a.key), data, sig.read_bytes()):
        die(f"SHA256SUMS.sig is not a signature of this SHA256SUMS by the key in {Path(a.key).name}: don't use these files")
    print(f"SHA256SUMS: signed by the key in {Path(a.key).name}")
    checked, missing, bad = 0, [], []
    for sha, name in sums_entries(data):
        f = dist / name
        if not f.is_file():
            missing.append(name)
        elif sha256_file(f) != sha:
            bad.append(name)
            print(f"{name}: DIFFERS from SHA256SUMS")
        else:
            checked += 1
            print(f"{name}: matches")
    if missing:
        print(f"not in {dist}, so not checked: {', '.join(missing)}")
    if bad:
        die(f"{len(bad)} file(s) differ from the signed SHA256SUMS: {', '.join(bad)}; don't use them")
    if not checked:
        die(f"no file SHA256SUMS lists is in {dist}")


# --- keccak-256 and secp256k1 ----------------------------------------------------------
# The release list is the 6529 validator's format 1, signed with ECDSA on
# secp256k1 (docs/updates.md, section 3). These follow 6529 Desktop's
# packaging/signing/releases_feed.py: keccak-256 as Ethereum uses it, the
# key's address, verification, and RFC 6979 signing for the tests' keys
# alone. Not constant-time: a release list is signed in AWS KMS.

_KRC = [
    0x0000000000000001, 0x0000000000008082, 0x800000000000808A, 0x8000000080008000,
    0x000000000000808B, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
    0x000000000000008A, 0x0000000000000088, 0x0000000080008009, 0x000000008000000A,
    0x000000008000808B, 0x800000000000008B, 0x8000000000008089, 0x8000000000008003,
    0x8000000000008002, 0x8000000000000080, 0x000000000000800A, 0x800000008000000A,
    0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
]
_KROT = [[0, 36, 3, 41, 18], [1, 44, 10, 45, 2], [62, 6, 43, 15, 61], [28, 55, 25, 21, 56], [27, 20, 39, 8, 14]]
_M64 = (1 << 64) - 1


def _rol(x, n):
    return ((x << n) | (x >> (64 - n))) & _M64 if n else x


def _keccak_f(a):
    for rc in _KRC:
        c = [a[x][0] ^ a[x][1] ^ a[x][2] ^ a[x][3] ^ a[x][4] for x in range(5)]
        d = [c[(x - 1) % 5] ^ _rol(c[(x + 1) % 5], 1) for x in range(5)]
        a = [[a[x][y] ^ d[x] for y in range(5)] for x in range(5)]
        b = [[0] * 5 for _ in range(5)]
        for x in range(5):
            for y in range(5):
                b[y][(2 * x + 3 * y) % 5] = _rol(a[x][y], _KROT[x][y])
        a = [[b[x][y] ^ ((~b[(x + 1) % 5][y]) & b[(x + 2) % 5][y]) for y in range(5)] for x in range(5)]
        a[0][0] ^= rc
    return a


def keccak256(data):
    rate = 136
    p = bytearray(data)
    p.append(0x01)
    while len(p) % rate:
        p.append(0)
    p[-1] |= 0x80
    a = [[0] * 5 for _ in range(5)]
    for off in range(0, len(p), rate):
        block = p[off:off + rate]
        for i in range(rate // 8):
            x, y = i % 5, i // 5
            a[x][y] ^= int.from_bytes(block[8 * i:8 * i + 8], "little")
        a = _keccak_f(a)
    return b"".join(a[i % 5][i // 5].to_bytes(8, "little") for i in range(4))


def eip55(addr_hex):
    h = keccak256(addr_hex.encode()).hex()
    return "0x" + "".join(c.upper() if int(h[i], 16) >= 8 else c for i, c in enumerate(addr_hex))


def address_of(pub65):
    return eip55(keccak256(pub65[1:])[12:].hex())


_SP = 2**256 - 2**32 - 977
_SN = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
_SG = (0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798,
       0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8)


def _sadd(p1, p2):
    if p1 is None:
        return p2
    if p2 is None:
        return p1
    if p1[0] == p2[0] and (p1[1] + p2[1]) % _SP == 0:
        return None
    if p1 == p2:
        lam = 3 * p1[0] * p1[0] * pow(2 * p1[1], _SP - 2, _SP) % _SP
    else:
        lam = (p2[1] - p1[1]) * pow(p2[0] - p1[0], _SP - 2, _SP) % _SP
    x = (lam * lam - p1[0] - p2[0]) % _SP
    return (x, (lam * (p1[0] - x) - p1[1]) % _SP)


def _smul(k, pt):
    r = None
    while k:
        if k & 1:
            r = _sadd(r, pt)
        pt = _sadd(pt, pt)
        k >>= 1
    return r


def on_curve(pub65):
    if len(pub65) != 65 or pub65[0] != 4:
        return False
    x, y = int.from_bytes(pub65[1:33], "big"), int.from_bytes(pub65[33:], "big")
    return 0 < x < _SP and 0 < y < _SP and (y * y - x ** 3 - 7) % _SP == 0


def public_of(secret):
    q = _smul(int.from_bytes(secret, "big"), _SG)
    return b"\x04" + q[0].to_bytes(32, "big") + q[1].to_bytes(32, "big")


def ecdsa_verify(pub65, digest32, r, s):
    if not (1 <= r < _SN and 1 <= s < _SN) or not on_curve(pub65):
        return False
    q = (int.from_bytes(pub65[1:33], "big"), int.from_bytes(pub65[33:], "big"))
    z = int.from_bytes(digest32, "big")
    w = pow(s, _SN - 2, _SN)
    x = _sadd(_smul(z * w % _SN, _SG), _smul(r * w % _SN, q))
    return x is not None and x[0] % _SN == r


def _rfc6979_k(secret, digest32):
    """RFC 6979 section 3.2 with HMAC-SHA256."""
    h1 = (int.from_bytes(digest32, "big") % _SN).to_bytes(32, "big")
    v, k = b"\x01" * 32, b"\x00" * 32
    k = hmac.new(k, v + b"\x00" + secret + h1, hashlib.sha256).digest()
    v = hmac.new(k, v, hashlib.sha256).digest()
    k = hmac.new(k, v + b"\x01" + secret + h1, hashlib.sha256).digest()
    v = hmac.new(k, v, hashlib.sha256).digest()
    while True:
        v = hmac.new(k, v, hashlib.sha256).digest()
        t = int.from_bytes(v, "big")
        if 1 <= t < _SN:
            return t
        k = hmac.new(k, v + b"\x00", hashlib.sha256).digest()
        v = hmac.new(k, v, hashlib.sha256).digest()


def ecdsa_sign(secret, digest32):
    """(r, s) with a low s, for the tests' keys alone."""
    d = int.from_bytes(secret, "big")
    z = int.from_bytes(digest32, "big")
    k = _rfc6979_k(secret, digest32)
    r = _smul(k, _SG)[0] % _SN
    s = pow(k, _SN - 2, _SN) * (z + r * d) % _SN
    return r, (_SN - s if s > _SN // 2 else s)


def der_to_rs(der):
    """KMS's DER ECDSA signature (a SEQUENCE of two INTEGERs) as (r, s)."""
    if len(der) < 8 or der[0] != 0x30 or der[1] != len(der) - 2:
        raise ValueError("not a DER ECDSA signature")
    i, out = 2, []
    for _ in range(2):
        if der[i] != 0x02:
            raise ValueError("not a DER INTEGER")
        n = der[i + 1]
        out.append(int.from_bytes(der[i + 2:i + 2 + n], "big"))
        i += 2 + n
    if i != len(der):
        raise ValueError("trailing bytes")
    return out[0], out[1]


# --- the release list (docs/updates.md) ------------------------------------------------

DOMAIN = b"6529 AI releases v1"
MAX_LIST = 56 * 1024
MAX_SIG = 1024
DOWNLOAD_PAGE = "https://6529.io/ai"
NOTES_URL = "https://6529.io/ai/releases#{version}"
NOTES_MD = "NOTES.md"
MAX_NOTES_MD = 65536
# The 6529 validator's and 6529 Desktop's test secret: never a real key.
TEST_SECRET = bytes([0x65]) * 32
ALGORITHM = "ecdsa-secp256k1-sha256"
UTC_TIME = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
VERSION = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$")
# The validator's vote window, when no list is published (the release
# standard's R33).
QUIET_START, QUIET_END = 23 * 3600, 3600 + 30 * 60
# The site's one object, which serves both files.
BUNDLE_KEY = "feed/releases.bundle.json"
SERVED_URL = "https://6529.io/ai/releases.json"
# The end to end tests' channel. A test-feed build is listed on it alone,
# and a list signed with 6529's key holds no release on it.
E2E_CHANNEL = "endtoend"


def version_key(v):
    """Semantic Versioning's order: a pre-release below its release."""
    m = VERSION.match(v)
    if not m:
        raise ValueError(f"version {v!r}: MAJOR.MINOR.PATCH[-pre]")
    core = tuple(int(m.group(i)) for i in (1, 2, 3))
    pre = m.group(4)
    if pre is None:
        return core + ((1,),)
    parts = []
    for p in pre.split("."):
        if p.isdigit():
            if len(p) > 1 and p[0] == "0":
                raise ValueError(f"version {v!r}: a leading zero")
            parts.append((0, int(p), ""))
        else:
            parts.append((1, 0, p))
    return core + ((0, tuple(parts)),)


def canonical(feed):
    """The bytes signed: compact JSON, keys in the order of the validator's
    format 1 (docs/updates.md, section 2.6), absent fields left out, one
    final line break. A reader verifies bytes and never encodes them."""
    order = ["format", "sequence", "published", "download_page", "min_supported", "deadline", "deadline_reason",
             "unsafe_versions", "releases"]
    order_rel = ["version", "channel", "severity", "reason", "date", "commit", "software_id", "notes", "notes_url",
                 "files"]
    out = {}
    for k in order:
        if k == "releases":
            out[k] = [dict([(rk, r[rk]) for rk in order_rel if r.get(rk) is not None][:-1]
                           + [("files", [{"name": f["name"], "size": f["size"], "sha256": f["sha256"]}
                                         for f in r["files"]])])
                      for r in feed["releases"]]
        elif k == "unsafe_versions":
            if feed.get(k):
                out[k] = [{"version": u["version"], "reason": u["reason"]} for u in feed[k]]
        elif feed.get(k) is not None:
            out[k] = feed[k]
    return (json.dumps(out, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")


def digest(data):
    return hashlib.sha256(DOMAIN + b"\x00" + data).digest()


# --- the post-quantum co-signature (docs/updates.md, section 3.5) ---------------------

# The member that carries it, last in the list.
PQ_FIELD = b',"pq_signatures":['
PQ_ALGORITHM = "ml-dsa-87"
# A DER SubjectPublicKeyInfo of ML-DSA-87 is this header, then the raw key.
PQ_SPKI_HEADER = bytes.fromhex("30820a32300b060960864801650304031303820a2100")
PQ_PUBLIC_KEY_BYTES = 2592
PQ_SIGNATURE_BYTES = 4627
PQ_MAX_ENTRIES = 8
# The id of the end to end tests' ML-DSA-87 key, made from the public seed
# [0x65; 32] (ai_releases::pq::TEST_PQ_KEY): the key test-feed builds trust
# beside 6529's, and the one the co-signature's test vectors use.
TEST_PQ_KEY_ID = "0x1424d792f069405597873acf4f2970d2e8812501"
# The member's length with one entry: room write_next leaves in the list.
PQ_MEMBER_BYTES = len(PQ_FIELD) + len(json.dumps(
    {"algorithm": PQ_ALGORITHM, "key": "0x" + "0" * 40, "signature": "A" * (4 * -(-PQ_SIGNATURE_BYTES // 3))},
    separators=(",", ":"))) + 1


def pq_split(data):
    """(the list without its member, the member's array from [ to ]), cut
    as ai_releases::pq::split cuts it; the array is None when the list has
    no member. Dies when the member isn't an array at the list's end."""
    at = data.rfind(PQ_FIELD)
    if at < 0:
        if b'"pq_signatures"' in data:
            die("pq_signatures is not an array at the end of the list")
        return data, None
    end = data[:-1] if data.endswith(b"\n") else data
    if not end.endswith(b"]}"):
        die("pq_signatures is not the list's last member")
    return data[:at] + data[len(end) - 1:], data[at + len(PQ_FIELD) - 1:len(end) - 1]


def pq_entries(array):
    """The member's entries, once each has a string algorithm, key and
    signature, and there are 1 to 8 of them; or die."""
    try:
        entries = json.loads(array)
    except ValueError:
        die("pq_signatures is not JSON")
    if not isinstance(entries, list) or not 1 <= len(entries) <= PQ_MAX_ENTRIES or not all(
            isinstance(e, dict) and all(isinstance(e.get(k), str) for k in ("algorithm", "key", "signature"))
            for e in entries):
        die(f"pq_signatures is not 1 to {PQ_MAX_ENTRIES} entries of algorithm, key and signature")
    return entries


def pq_with_member(body, entry):
    """`body`, a list without the member, with the member holding `entry`
    put last, before the closing } and its line break."""
    end = body[:-1] if body.endswith(b"\n") else body
    member = PQ_FIELD + json.dumps(entry, separators=(",", ":")).encode("ascii") + b"]"
    return end[:-1] + member + b"}" + body[len(end):]


def pq_message(body):
    """What the co-signature covers: the domain, a zero byte, the list
    without the member. The same domain as the ECDSA signature's."""
    return DOMAIN + b"\x00" + body


def pq_mu(public, message):
    """FIPS 204's mu of `message` for pure ML-DSA with an empty context,
    which KMS signs with MessageType EXTERNAL_MU: a list is longer than the
    4,096 bytes KMS signs whole. The signature is the message's."""
    tr = hashlib.shake_256(public).digest(64)
    return hashlib.shake_256(tr + b"\x00\x00" + message).digest(64)


def pq_key_id(public):
    """A key's id, as an entry names it: 0x and the first 20 bytes of
    keccak-256 of the raw public key."""
    return "0x" + keccak256(public)[:20].hex()


def pq_pinned():
    """(raw public key, key id) of the post-quantum key in
    release-key-pq.pub, once the id is the key's."""
    if not RELEASE_PQ_KEY.exists():
        die(f"no {RELEASE_PQ_KEY.name}: 6529 AI's post-quantum release-list key")
    text = RELEASE_PQ_KEY.read_text(encoding="ascii")
    m = re.search(rf"^ml-dsa-87 ([0-9a-f]{{{2 * PQ_PUBLIC_KEY_BYTES}}})$", text, re.M)
    k = re.search(r"^key-id (0x[0-9a-f]{40})$", text, re.M)
    if not m or not k:
        die(f"{RELEASE_PQ_KEY} holds no 'ml-dsa-87 ...' and 'key-id 0x...' lines")
    public = bytes.fromhex(m.group(1))
    if pq_key_id(public) != k.group(1):
        die(f"{RELEASE_PQ_KEY}: the key's id isn't {k.group(1)}")
    return public, k.group(1)


def openssl():
    """The openssl command, once it is OpenSSL 3.5 or later, the first
    with ML-DSA; or die."""
    exe = shutil.which("openssl") or die("openssl is not on PATH: the co-signature needs OpenSSL 3.5 or later")
    said = subprocess.run([exe, "version"], capture_output=True, text=True).stdout.strip()
    m = re.match(r"OpenSSL (\d+)\.(\d+)", said)
    if not m or (int(m.group(1)), int(m.group(2))) < (3, 5):
        die(f"{exe} is {said or 'not OpenSSL'}: the co-signature needs OpenSSL 3.5 or later, which has ML-DSA")
    return exe


def pq_verify(public, message, signature):
    """Whether `signature` is the ML-DSA-87 signature of `message` by the
    raw public key `public`, pure, with an empty context, as OpenSSL
    checks it."""
    if len(public) != PQ_PUBLIC_KEY_BYTES or len(signature) != PQ_SIGNATURE_BYTES:
        return False
    exe = openssl()
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        (d / "key.der").write_bytes(PQ_SPKI_HEADER + public)
        (d / "message").write_bytes(message)
        (d / "signature").write_bytes(signature)
        run = subprocess.run([exe, "pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-inkey", str(d / "key.der"),
                              "-rawin", "-in", str(d / "message"), "-sigfile", str(d / "signature")],
                             capture_output=True, text=True)
    return run.returncode == 0


def pq_local(pem):
    """(raw public key, signer) of a test ML-DSA-87 key in a PEM file, as
    `openssl genpkey -algorithm ML-DSA-87` writes it, for the end to end
    tests' lists and the self-test. The signer signs mu, as KMS does."""
    exe = openssl()
    got = subprocess.run([exe, "pkey", "-in", str(pem), "-pubout", "-outform", "DER"], capture_output=True)
    der = got.stdout
    if got.returncode != 0 or not der.startswith(PQ_SPKI_HEADER) or len(der) != len(PQ_SPKI_HEADER) + PQ_PUBLIC_KEY_BYTES:
        die(f"{pem} doesn't hold an ML-DSA-87 key")
    public = der[len(PQ_SPKI_HEADER):]

    def sign(message):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "mu").write_bytes(pq_mu(public, message))
            run = subprocess.run([exe, "pkeyutl", "-sign", "-inkey", str(pem), "-rawin", "-in", str(d / "mu"),
                                  "-out", str(d / "signature"), "-pkeyopt", "mu:1"], capture_output=True, text=True)
            if run.returncode != 0:
                die(f"openssl couldn't sign with {pem}: {run.stderr.strip()}")
            return (d / "signature").read_bytes()
    return public, sign


def cosign(data, signer, public, key_id):
    """`data`, a list without the member, with its co-signature put last:
    `signer`'s ML-DSA-87 signature of pq_message(data), checked with
    OpenSSL against `public` before it goes in. Dies when it doesn't
    verify, or the list with it is over 56 KiB."""
    _, member = pq_split(data)
    if member is not None:
        die("releases.json.next already holds pq_signatures: write it again with feed, resign or withdraw")
    message = pq_message(data)
    signature = signer(message)
    # Checked before anything is written: a wrong key or a wrong mu leaves
    # no list.
    if not pq_verify(public, message, signature):
        die(f"the post-quantum signature doesn't verify with {key_id}: nothing written")
    out = pq_with_member(data, {"algorithm": PQ_ALGORITHM, "key": key_id,
                                "signature": base64.b64encode(signature).decode("ascii")})
    if pq_split(out)[0] != data:
        die("the co-signed list doesn't cut back to the list signed: nothing written")
    if len(out) > MAX_LIST:
        die("the list with its post-quantum co-signature is over 56 KiB: nothing written")
    return out


def kms_pq_sign(message):
    """The post-quantum key's ML-DSA-87 signature of `message`, made in AWS
    KMS over its mu, once KMS shows it holds the key in
    release-key-pq.pub."""
    aws = shutil.which("aws") or die("the AWS CLI, aws, is not on PATH")
    key = os.environ.get("RELEASE_SIGNING_PQ_KEY") or die(
        "RELEASE_SIGNING_PQ_KEY is not set: the post-quantum key's ID or alias in AWS KMS")
    profile = os.environ.get("RELEASE_SIGNING_PQ_PROFILE") or die(
        "RELEASE_SIGNING_PQ_PROFILE is not set: the AWS profile that can sign with the post-quantum key")
    region = os.environ.get("RELEASE_SIGNING_PQ_REGION")
    where = ["--region", region] if region else []
    public, _ = pq_pinned()
    # OpenSSL checks the signature KMS makes: refuse before any KMS call.
    openssl()
    got = subprocess.run([aws, "--profile", profile, "kms", "get-public-key", *where, "--key-id", key,
                          "--output", "json"], capture_output=True, text=True)
    if got.returncode != 0:
        die(f"aws kms get-public-key {key} through {profile} failed: {got.stderr.strip()}")
    if aws_b64(got.stdout, "PublicKey", "aws kms get-public-key") != PQ_SPKI_HEADER + public:
        die(f"the KMS key {key} is not the key in {RELEASE_PQ_KEY.name}: refusing to sign")
    # Sign with the key KMS named for that public key, not the alias again,
    # so a change of alias between the two calls can't swap the key.
    try:
        checked = json.loads(got.stdout)["KeyId"]
    except (ValueError, KeyError, TypeError):
        die("aws kms get-public-key answered without a KeyId")
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "mu"
        path.write_bytes(pq_mu(public, message))
        run = subprocess.run([aws, "--profile", profile, "kms", "sign", *where, "--key-id", checked,
                              "--message", "fileb://" + path.resolve().as_posix(), "--message-type", "EXTERNAL_MU",
                              "--signing-algorithm", "ML_DSA_SHAKE_256", "--output", "json"],
                             capture_output=True, text=True)
    if run.returncode != 0:
        die(f"aws kms sign with {key} through the profile {profile} failed: {run.stderr.strip()}")
    return aws_b64(run.stdout, "Signature", "aws kms sign")


def aws_b64(stdout, field, what):
    """The base64 field `field` of the AWS CLI's JSON answer, as bytes; or die."""
    try:
        return base64.b64decode(json.loads(stdout)[field], validate=True)
    except (ValueError, KeyError, TypeError):
        die(f"{what} answered without a base64 {field}")


def strict_b64(text):
    """The bytes of padded base64 as the apps read it (Rust's STANDARD
    engine: canonical padding, no stray bits in the last character), else
    None. Python accepts stray bits, so the bytes must encode back to the
    text."""
    if not isinstance(text, str):
        return None
    try:
        raw = base64.b64decode(text, validate=True)
    except ValueError:
        return None
    return raw if base64.b64encode(raw).decode("ascii") == text else None


def plain(s, limit, multiline=False):
    return isinstance(s, str) and len(s) <= limit and all(
        (c == "\n" and multiline) or (ord(c) >= 32 and ord(c) != 127 and not 0x80 <= ord(c) < 0xA0) for c in s)


def https(s):
    return (isinstance(s, str) and len(s) <= 512 and s.startswith("https://") and len(s) > 8 and s[8] != "/"
            and plain(s, 512) and not any(c.isspace() for c in s))


def notes_ok(text):
    """The release standard's notes check (R36): plain text of at most
    1,000 characters, line breaks allowed, not empty."""
    if not text.strip():
        return "the notes are empty"
    if not plain(text, 1000, True):
        return "the notes must be plain text of at most 1,000 characters"
    return None


def notes_md_ok(data):
    """NOTES.md's rules (ai_releases::notes::check)."""
    if len(data) > MAX_NOTES_MD:
        return f"{NOTES_MD} is larger than {MAX_NOTES_MD} bytes"
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return f"{NOTES_MD} is not UTF-8"
    for i, c in enumerate(text):
        o = ord(c)
        if ((o < 32 or o == 127 or 0x80 <= o < 0xA0) and c not in "\n\t") or c in "  ﻿" \
                or 0x202A <= o <= 0x202E or 0x2066 <= o <= 0x2069:
            return f"{NOTES_MD} holds U+{o:04X} at character {i}"
    return None


def check_list(feed):
    """Every rule the service checks (ai_releases::Feed::check), so a list
    the service would refuse is never signed. Returns the first broken."""
    def bad(m):
        return m
    if feed.get("format") != 1:
        return "format is 1"
    if not isinstance(feed.get("sequence"), int) or feed["sequence"] < 1:
        return "sequence starts at 1"
    if not UTC_TIME.match(feed.get("published", "")):
        return "published is YYYY-MM-DDTHH:MM:SSZ"
    if feed.get("download_page") is not None and not https(feed["download_page"]):
        return "download_page is not an https:// address"
    if feed.get("min_supported") is not None and not VERSION.match(feed["min_supported"]):
        return "min_supported is not a version"
    if feed.get("deadline") is not None:
        if feed.get("min_supported") is None:
            return "a deadline needs min_supported"
        if not UTC_TIME.match(feed["deadline"]):
            return "deadline is YYYY-MM-DDTHH:MM:SSZ"
    if feed.get("deadline_reason") is not None and not plain(feed["deadline_reason"], 300):
        return "deadline_reason: one line of at most 300 characters"
    releases = feed.get("releases")
    if not isinstance(releases, list) or len(releases) > 256:
        return "releases is a list of at most 256"
    seen, ids = [], []
    for r in releases:
        v = r.get("version", "")
        try:
            k = version_key(v)
        except ValueError as e:
            return str(e)
        if k in seen:
            return bad(f"{v} is listed twice")
        if seen and seen[-1] < k:
            return bad(f"{v}: releases are listed newest first")
        seen.append(k)
        if not re.fullmatch(r"[a-z]{1,16}", r.get("channel", "")):
            return f"{v}: channel is a short lowercase word"
        if r.get("severity") is not None and not re.fullmatch(r"[a-z]{1,16}", r["severity"]):
            return f"{v}: severity is a short lowercase word"
        if r.get("reason") is not None and not plain(r["reason"], 300):
            return f"{v}: reason: one line of at most 300 characters"
        if not DATE.match(r.get("date", "")):
            return f"{v}: date is YYYY-MM-DD"
        if not HEX40.match(r.get("commit", "")):
            return f"{v}: commit is 40 lowercase hex digits"
        sid = r.get("software_id", "")
        if not (sid.startswith("0x") and HEX64.match(sid[2:])):
            return f"{v}: software_id is 0x and 64 lowercase hex digits"
        if sid in ids:
            return f"{v}: its software_id is another release's"
        ids.append(sid)
        why = notes_ok(r.get("notes", ""))
        if why:
            return f"{v}: {why}"
        if r.get("notes_url") is not None and not https(r["notes_url"]):
            return f"{v}: notes_url is not an https:// address"
        files = r.get("files", [])
        if not 1 <= len(files) <= 64:
            return f"{v}: 1 to 64 files"
        names = []
        for f in files:
            n = f.get("name", "")
            if not re.fullmatch(r"[A-Za-z0-9._+-]{1,128}", n) or n.startswith("."):
                return f"{v}: file name {n!r}"
            if n in names:
                return f"{v}: {n} is listed twice"
            names.append(n)
            if not HEX64.match(f.get("sha256", "")) or not isinstance(f.get("size"), int):
                return f"{v}: {n}: a size and 64 lowercase hex digits of SHA-256"
    for u in feed.get("unsafe_versions") or []:
        if not VERSION.match(u.get("version", "")):
            return "unsafe_versions: a version"
        if not u.get("reason", "").strip() or not plain(u["reason"], 300):
            return f"unsafe_versions {u.get('version')}: a reason of one line, at most 300 characters"
    return None


def pinned(test_key=False, secret_file=None):
    """(public key, address) a list here is signed with: the release key in
    release-key.pub; the test secret with --test-key; or the secret a file
    holds, for the end to end tests' lists, with --secret-file."""
    if test_key:
        pub = public_of(TEST_SECRET)
        return pub, address_of(pub)
    if secret_file:
        pub = public_of(read_secret(secret_file))
        return pub, address_of(pub)
    if not RELEASE_KEY.exists():
        die(f"no {RELEASE_KEY.name}: 6529 AI's release-list key isn't made yet; sign with --test-key or --secret-file")
    text = RELEASE_KEY.read_text(encoding="ascii")
    m = re.search(r"^secp256k1 (04[0-9a-f]{128})$", text, re.M)
    a = re.search(r"^address (0x[0-9a-fA-F]{40})$", text, re.M)
    if not m or not a:
        die(f"{RELEASE_KEY} holds no 'secp256k1 04...' and 'address 0x...' lines")
    pub = bytes.fromhex(m.group(1))
    if not on_curve(pub) or address_of(pub) != a.group(1):
        die(f"{RELEASE_KEY}: the key isn't on secp256k1, or its address isn't {a.group(1)}")
    return pub, a.group(1)


def read_secret(path):
    text = Path(path).read_text(encoding="ascii").strip()
    if not re.fullmatch(r"[0-9a-f]{64}", text):
        die(f"{path} doesn't hold a secret of 64 hex digits")
    return bytes.fromhex(text)


def sig_file(address, r, s):
    return (json.dumps({"format": 1, "algorithm": ALGORITHM, "key": address,
                        "signature": "0x" + r.to_bytes(32, "big").hex() + s.to_bytes(32, "big").hex()},
                       separators=(",", ":")) + "\n").encode()


def verify_pair(data, sig_bytes, pub, address, *, release_key=True):
    """The list as a dict, once its signature verifies with `pub`, it keeps
    every rule and it is in canonical form; or die. The dict leaves out the
    post-quantum co-signature, so a list written from it holds none: only
    sign-feed puts one in. A list signed with the release key also needs
    6529's ML-DSA-87 signature. Test lists need only the member's form."""
    if len(data) > MAX_LIST or len(sig_bytes) > MAX_SIG:
        die("releases.json is over 56 KiB, or its signature over 1 KiB")
    try:
        sig = json.loads(sig_bytes)
    except ValueError:
        die("releases.json.sig is not JSON")
    if not isinstance(sig, dict) or sig.get("format") != 1 or sig.get("algorithm") != ALGORITHM:
        die("releases.json.sig is not format 1 of ecdsa-secp256k1-sha256")
    if str(sig.get("key", "")).lower() != address.lower():
        die(f"releases.json.sig names the key {sig.get('key')}, not {address}")
    if not re.fullmatch(r"0x[0-9a-fA-F]{128}", str(sig.get("signature", ""))):
        die("releases.json.sig: a signature is 0x and 128 hex digits")
    raw = bytes.fromhex(sig["signature"][2:])
    r, s = int.from_bytes(raw[:32], "big"), int.from_bytes(raw[32:], "big")
    if s > _SN // 2 or not ecdsa_verify(pub, digest(data), r, s):
        die("releases.json.sig is not a signature of this releases.json by the key it names")
    feed = json.loads(data)
    why = check_list(feed)
    if why:
        die(f"the list breaks a rule: {why}")
    body, member = pq_split(data)
    if member is not None:
        pq_entries(member)
        feed.pop("pq_signatures", None)
    if canonical(feed) != body:
        die("releases.json is not in canonical form")
    if release_key:
        require_cosignature(data)
    return feed


def load_list(feed_dir, a):
    pub, address = pinned(a.test_key, a.secret_file)
    d = Path(feed_dir)
    for n in ("releases.json", "releases.json.sig"):
        if not (d / n).is_file():
            die(f"no {d / n}")
    feed = verify_pair((d / "releases.json").read_bytes(), (d / "releases.json.sig").read_bytes(), pub, address,
                       release_key=not (a.test_key or a.secret_file))
    return feed, address


def import_ed25519(old_dir):
    """The releases of a list in the format 0.1.0-rc.1's and rc.2's site
    read (6529-ai-releases/1, the Ed25519 key), as format 1 entries. Its
    signature is checked with release-key-ed25519.pub. Each release's
    software ID is keccak-256 of its manifest.json, which OLD/manifests/
    VERSION/manifest.json holds and whose SHA-256 the old list names."""
    d = Path(old_dir)
    data, sig = (d / "releases.json").read_bytes(), json.loads((d / "releases.json.sig").read_text(encoding="utf-8"))
    pub = read_public_key(ED25519_KEY)
    if sig.get("public_key") != pub.hex() or sig.get("algorithm") != "ed25519-sha256":
        die("the old list's signature names another key")
    if not ed25519_verify(pub, hashlib.sha256(DOMAIN + b"\x00" + data).digest(), bytes.fromhex(sig["signature"])):
        die("the old list's signature doesn't verify with release-key-ed25519.pub")
    old = json.loads(data)
    if old.get("format") != "6529-ai-releases/1":
        die("the old list isn't of the format 6529-ai-releases/1")
    out = []
    for r in old["releases"]:
        files = [{"name": f["name"], "size": f["size"], "sha256": f["sha256"]} for f in r["files"]]
        man = next((f for f in files if f["name"] == "manifest.json"), None)
        mp = d / "manifests" / r["version"] / "manifest.json"
        if man is None or not mp.is_file() or sha256_file(mp) != man["sha256"]:
            die(f"{r['version']}: put its manifest.json, as the old list names it, in {mp}")
        notes = r["notes"].replace("\r\n", "\n").strip()
        why = notes_ok(notes)
        if why:
            die(f"{r['version']}: {why}")
        out.append({"version": r["version"], "channel": r["channel"], "date": r["date"], "commit": r["commit"],
                    "software_id": "0x" + keccak256(mp.read_bytes()).hex(), "notes": notes,
                    "notes_url": NOTES_URL.format(version=r["version"]), "files": files})
    return old["sequence"], out


def release_entry(dist, notes_path, channel, severity, reason, date):
    """The release in DIST as a list entry: every package manifest.json
    names, manifest.json, SHA256SUMS and NOTES.md, each checked against
    SHA256SUMS."""
    dist = Path(dist)
    man_path, sums_path = dist / "manifest.json", dist / "SHA256SUMS"
    if not man_path.is_file() or not sums_path.is_file():
        die(f"no manifest.json or SHA256SUMS in {dist}: run release.py manifest first")
    try:
        man = json.loads(man_path.read_text(encoding="utf-8"))
    except ValueError:
        die(f"{man_path} is not JSON: write it again with release.py manifest")
    # A test-feed build trusts the end to end tests' keys: it goes only on
    # their channel, which sign-feed never signs with 6529's key. A
    # manifest that doesn't say is taken as one.
    if man.get("test_feed") is not False and channel != E2E_CHANNEL:
        die(f"{man_path} is of a test-feed build, or doesn't say: list it on the channel {E2E_CHANNEL}, "
            "for the end to end tests alone, never on 6529's list")
    version, commit = man.get("version"), man.get("commit")
    if not isinstance(version, str) or not isinstance(commit, str) or not HEX40.match(commit):
        die("manifest.json names more than one version or commit: build the release from one commit")
    sums = dict((n, s) for s, n in sums_entries(sums_path.read_bytes()))
    names = [x["file"] for x in man["artifacts"]] + ["manifest.json"]
    for n in names:
        if sums.get(n) != sha256_file(dist / n):
            die(f"{n} differs from SHA256SUMS: write it again with release.py manifest")
        why = unstapled(dist / n) if n.endswith(".dmg") else None
        if why:
            die(f"{n}: {why}")
    names.append("SHA256SUMS")
    if (dist / NOTES_MD).is_file():
        why = notes_md_ok((dist / NOTES_MD).read_bytes())
        if why:
            die(why)
        names.append(NOTES_MD)
    notes = Path(notes_path).read_text(encoding="utf-8").replace("\r\n", "\n").strip()
    why = notes_ok(notes)
    if why:
        die(why)
    if reason is not None and not plain(reason, 300):
        die("the reason must be one line of at most 300 characters")
    files = [{"name": n, "size": (dist / n).stat().st_size, "sha256": sha256_file(dist / n)} for n in names]
    entry = {"version": version, "channel": channel, "date": date, "commit": commit,
             "software_id": "0x" + keccak256(man_path.read_bytes()).hex(), "notes": notes,
             "notes_url": NOTES_URL.format(version=version), "files": files}
    if severity:
        entry["severity"] = severity
    if reason:
        entry["reason"] = reason
    return entry


def next_sequence(previous, now):
    """The signing time in Unix seconds, or one more than the previous
    list's when that is larger (the release standard's R12)."""
    return max(now, previous + 1)


def write_next(feed_dir, feed):
    """FEED/releases.json.next, unsigned, once it keeps every rule and fits
    with room for its post-quantum co-signature."""
    data = canonical(feed)
    while len(data) + PQ_MEMBER_BYTES > MAX_LIST:
        tests = [i for i, r in enumerate(feed["releases"]) if r["channel"] == "test"]
        if not tests:
            die("the list and its co-signature are over 56 KiB even without its test releases")
        feed["releases"].pop(tests[-1])
        data = canonical(feed)
    why = check_list(feed)
    if why:
        die(f"the list would break a rule: {why}")
    Path(feed_dir).mkdir(parents=True, exist_ok=True)
    (Path(feed_dir) / "releases.json.next").write_bytes(data)
    return data


def cmd_feed(a):
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    date = a.date or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    entry = release_entry(a.dist, a.notes, a.channel, a.severity, a.reason, date)
    prev_seq, releases, extra = 0, [], {}
    if a.previous:
        prev, _ = load_list(a.previous, a)
        prev_seq, releases = prev["sequence"], prev["releases"]
        extra = {k: prev[k] for k in ("min_supported", "unsafe_versions") if prev.get(k)}
    if a.import_ed25519:
        if not (a.test_key or a.secret_file):
            die("the Ed25519 archive has no post-quantum co-signature. Only test lists can import it")
        seq, old = import_ed25519(a.import_ed25519)
        prev_seq = max(prev_seq, seq)
        releases = releases + [r for r in old if r["version"] not in {x["version"] for x in releases}]
    if any(r["version"] == entry["version"] for r in releases):
        die(f"the list already holds {entry['version']}")
    releases = sorted(releases + [entry], key=lambda r: version_key(r["version"]), reverse=True)
    feed = {"format": 1, "sequence": next_sequence(prev_seq, now),
            "published": datetime.datetime.fromtimestamp(now, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "download_page": DOWNLOAD_PAGE, **extra, "releases": releases}
    if a.min_supported:
        previous_min = extra.get("min_supported")
        try:
            if previous_min and version_key(a.min_supported) < version_key(previous_min):
                die(f"--min-supported cannot lower the minimum in --previous from {previous_min} to {a.min_supported}")
        except ValueError as e:
            die(f"invalid minimum version: {e}")
        feed["min_supported"] = a.min_supported
    if a.deadline:
        feed["deadline"], feed["deadline_reason"] = a.deadline, a.deadline_reason
    for u in a.unsafe or []:
        v, _, why = u.partition("=")
        feed.setdefault("unsafe_versions", []).append({"version": v, "reason": why})
    out = Path(a.out or Path(a.dist) / "feed")
    data = write_next(out, feed)
    print(f"wrote {out / 'releases.json.next'}: sequence {feed['sequence']}, {len(releases)} releases, "
          f"{entry['version']} on {entry['channel']} with {len(entry['files'])} files; SHA-256 "
          f"{hashlib.sha256(data).hexdigest()}; sign it with release.py sign-feed")


def cmd_withdraw(a):
    """A list that supersedes FEED's: without VERSION, or with it listed
    unsafe (--unsafe REASON), and a new sequence (the release standard's
    R37). Sign it with sign-feed."""
    feed, _ = load_list(a.feed, a)
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    if not any(r["version"] == a.version for r in feed["releases"]):
        die(f"the list doesn't hold {a.version}")
    if a.unsafe:
        feed.setdefault("unsafe_versions", []).append({"version": a.version, "reason": a.unsafe})
    else:
        feed["releases"] = [r for r in feed["releases"] if r["version"] != a.version]
    feed["sequence"] = next_sequence(feed["sequence"], now)
    feed["published"] = datetime.datetime.fromtimestamp(now, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    write_next(a.feed, feed)
    print(f"wrote {Path(a.feed) / 'releases.json.next'}: sequence {feed['sequence']}, "
          f"{a.version} {'listed unsafe' if a.unsafe else 'left out'}; sign it with release.py sign-feed")


def cmd_resign(a):
    """The same list with a new sequence and date: a list re-signed at
    least every 21 days, so no updater sees one more than 30 days old."""
    feed, _ = load_list(a.feed, a)
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    feed["sequence"] = next_sequence(feed["sequence"], now)
    feed["published"] = datetime.datetime.fromtimestamp(now, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    data = write_next(a.feed, feed)
    print(f"wrote {Path(a.feed) / 'releases.json.next'}: sequence {feed['sequence']}, the same releases; SHA-256 "
          f"{hashlib.sha256(data).hexdigest()}; sign it with release.py sign-feed")


def kms_sign_digest(d):
    """The release key's ECDSA signature of a digest, made in AWS KMS, as
    (r, s) with a low s; checked to be the pinned key's first."""
    aws = shutil.which("aws") or die("the AWS CLI, aws, is not on PATH")
    key = os.environ.get("RELEASE_SIGNING_KEY") or die(
        "RELEASE_SIGNING_KEY is not set: the release key's ID or alias in AWS KMS")
    profile = os.environ.get("RELEASE_SIGNING_PROFILE") or die(
        "RELEASE_SIGNING_PROFILE is not set: the AWS profile that can sign with the release key")
    pub, _ = pinned()
    got = subprocess.run([aws, "--profile", profile, "kms", "get-public-key", "--key-id", key, "--output", "json"],
                         capture_output=True, text=True)
    if got.returncode != 0:
        die(f"aws kms get-public-key {key} through {profile} failed: {got.stderr.strip()}")
    spki = base64.b64decode(json.loads(got.stdout)["PublicKey"])
    if spki[-65:] != pub:
        die(f"the KMS key {key} is not the key in {RELEASE_KEY.name}: refusing to sign")
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "digest"
        path.write_bytes(d)
        run = subprocess.run([aws, "--profile", profile, "kms", "sign", "--key-id", key,
                              "--message", "fileb://" + path.resolve().as_posix(), "--message-type", "DIGEST",
                              "--signing-algorithm", "ECDSA_SHA_256", "--output", "json"],
                             capture_output=True, text=True)
    if run.returncode != 0:
        die(f"aws kms sign with {key} through the profile {profile} failed: {run.stderr.strip()}")
    r, s = der_to_rs(base64.b64decode(json.loads(run.stdout)["Signature"]))
    return r, (_SN - s if s > _SN // 2 else s)


def require_recent_list(feed, now):
    """A new list must fit the updater's time limits when it goes out."""
    try:
        published = datetime.datetime.strptime(feed["published"], "%Y-%m-%dT%H:%M:%SZ")
    except (KeyError, TypeError, ValueError):
        die("the release list needs a publication date in UTC")
    if not -300 <= now - int(published.replace(tzinfo=datetime.timezone.utc).timestamp()) <= 30 * 86400:
        die("the release list is over 30 days old or more than five minutes ahead")


def require_recovery_floor(feed):
    """The updater that began the install can still be an older one.
    Its signed minimum must keep it from restoring that version. The
    minimum alone gives no warning when automatic updates are off."""
    version = "0.1.0-rc.12"
    first = version_key(version)
    minimum = version_key(feed.get("min_supported") or "0.0.0")
    if minimum < first and any(version_key(r["version"]) >= first for r in feed["releases"]):
        die("a list offering 0.1.0-rc.12 or later needs min_supported of at least 0.1.0-rc.12")
    entry = next((r for r in feed["releases"] if r["version"] == version), None)
    if minimum != first and entry is None:
        return

    def explained(text):
        return plain(text, 300) and text.strip()

    if entry and entry.get("severity") == "urgent" and explained(entry.get("reason")):
        return
    deadline = feed.get("deadline")
    if (isinstance(deadline, str) and deadline.isascii() and UTC_TIME.fullmatch(deadline)
            and explained(feed.get("deadline_reason"))):
        try:
            if datetime.datetime.strptime(deadline, "%Y-%m-%dT%H:%M:%SZ").year >= 1970:
                return
        except ValueError:
            pass
    die("mark 0.1.0-rc.12 urgent with a reason or give the list a deadline and deadline_reason")


def sign_list(feed_dir, signer, pub, address, expect=None, cosigner=None, release_key=False):
    """Signs FEED/releases.json.next into releases.json and its .sig. With
    `cosigner`, (signer, public key, key id), the list gets its
    post-quantum co-signature first, and the ECDSA signature covers the
    list with it. With `release_key`, 6529's key, a list holding a release
    on the end to end tests' channel is refused before anything signs."""
    d = Path(feed_dir)
    nxt = d / "releases.json.next"
    if not nxt.is_file():
        die(f"no {nxt}: write one with release.py feed or withdraw")
    data = nxt.read_bytes()
    if expect and hashlib.sha256(data).hexdigest() != expect:
        die("releases.json.next changed since its SHA-256 was read: nothing signed")
    try:
        listed = json.loads(data)
    except ValueError:
        die("releases.json.next is not JSON: nothing signed")
    if release_key and isinstance(listed, dict):
        e2e = [r.get("version") for r in listed.get("releases") or [] if isinstance(r, dict)
               and r.get("channel") == E2E_CHANNEL]
        if e2e:
            die(f"the list holds {', '.join(map(str, e2e))} on the channel {E2E_CHANNEL}, the end to end "
                "tests' (test-feed builds): 6529's key never signs it; nothing signed")
    why = check_list(listed)
    if why:
        die(f"the list breaks a rule: {why}")
    if release_key:
        require_recovery_floor(listed)
        require_recent_list(listed, int(datetime.datetime.now(datetime.timezone.utc).timestamp()))
    if cosigner:
        data = cosign(data, *cosigner)
    r, s = signer(digest(data))
    # Checked before anything is written: a wrong key leaves no signature.
    if not ecdsa_verify(pub, digest(data), r, s):
        die(f"the signature doesn't verify with {address}: nothing written")
    (d / "releases.json.sig").write_bytes(sig_file(address, r, s))
    if cosigner:
        nxt.write_bytes(data)
    os.replace(nxt, d / "releases.json")
    feed = verify_pair((d / "releases.json").read_bytes(), (d / "releases.json.sig").read_bytes(), pub, address,
                       release_key=release_key)
    print(f"signed {d / 'releases.json'}: sequence {feed['sequence']}, {len(feed['releases'])} releases, by {address}")


def cmd_sign_feed(a):
    pub, address = pinned(a.test_key, a.secret_file)
    cosigner = None
    if a.secret_file and not a.pq_secret_file:
        die("an end to end test list must be co-signed: from 0.1.0-rc.12 on, a test-feed build refuses a list "
            f"without a valid co-signature. Pass --pq-secret-file with the test ML-DSA-87 key, {TEST_PQ_KEY_ID}")
    if a.test_key or a.secret_file:
        # A test list is co-signed only with a test key's PEM.
        if a.pq_secret_file:
            public, pq_signer = pq_local(a.pq_secret_file)
            kid = pq_key_id(public)
            if a.secret_file and kid != TEST_PQ_KEY_ID:
                die(f"{a.pq_secret_file} holds the ML-DSA-87 key {kid}, not the test key {TEST_PQ_KEY_ID} that "
                    "test-feed builds trust: they would refuse the list")
            cosigner = (pq_signer, public, kid)
    elif a.pq_secret_file:
        die("--pq-secret-file goes with --test-key or --secret-file: the release key co-signs with the key in KMS")
    if a.test_key:
        signer = lambda d: ecdsa_sign(TEST_SECRET, d)  # noqa: E731
    elif a.secret_file:
        secret = read_secret(a.secret_file)
        signer = lambda d: ecdsa_sign(secret, d)  # noqa: E731
    else:
        if not a.expect_sha256:
            die("signing with the release key needs --expect-sha256, the SHA-256 feed printed")
        signer = kms_sign_digest
        # Checked first: a co-signature KMS made must be checked before
        # it goes in.
        openssl()
        cosigner = (kms_pq_sign, *pq_pinned())
    sign_list(a.feed, signer, pub, address, a.expect_sha256, cosigner,
              release_key=not (a.test_key or a.secret_file))


def cmd_verify_feed(a):
    feed, address = load_list(a.feed, a)
    print(f"releases.json: signed by {address}; sequence {feed['sequence']}, published {feed['published']}")
    if a.test_key or a.secret_file:
        print("  test list. This command did not check the post-quantum signature")
    else:
        print("  post-quantum co-signature verified with release-key-pq.pub")
    for r in feed["releases"]:
        print(f"  {r['version']}, {r['channel']}{', ' + r['severity'] if r.get('severity') else ''}, {r['date']}, "
              f"commit {r['commit']}: {len(r['files'])} files")
    if a.files:
        rel = next((r for r in feed["releases"] if r["version"] == (a.version or feed["releases"][0]["version"])), None)
        if rel is None:
            die(f"the list doesn't hold {a.version}")
        bad, found = [], 0
        for f in rel["files"]:
            p = Path(a.files) / f["name"]
            if not p.is_file():
                continue
            found += 1
            ok = p.stat().st_size == f["size"] and sha256_file(p) == f["sha256"]
            print(f"{f['name']}: {'matches' if ok else 'DIFFERS'}, {f['size']} bytes")
            if not ok:
                bad.append(f["name"])
        if bad:
            die(f"{len(bad)} file(s) differ from the signed list: {', '.join(bad)}")
        if not found:
            die(f"no file of {rel['version']} is in {a.files}")


def bundle_bytes(data, sig):
    return json.dumps({"version": 1, "list": base64.b64encode(data).decode("ascii"),
                       "signature": base64.b64encode(sig).decode("ascii")}, separators=(",", ":")).encode("ascii")


def parse_bundle(blob):
    """(list, signature) as the site reads them, or die."""
    try:
        obj = json.loads(blob.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        die("the bundle is not UTF-8 JSON")
    if not isinstance(obj, dict) or set(obj) != {"version", "list", "signature"} or obj["version"] != 1:
        die("the bundle does not hold exactly version 1, list and signature")
    out = []
    for part, limit in (("list", MAX_LIST), ("signature", MAX_SIG)):
        v = obj[part]
        try:
            raw = base64.b64decode(v, validate=True)
        except (ValueError, TypeError):
            die(f"the bundle's {part} is not base64")
        if not 1 <= len(raw) <= limit or base64.b64encode(raw).decode("ascii") != v:
            die(f"the bundle's {part} is not canonical base64 of 1 to {limit} bytes")
        out.append(raw)
    return out[0], out[1]


def pair_id(data, sig):
    """The site's X-Release-List-Pair."""
    return hashlib.sha256(str(len(data)).encode() + b"\n" + data + sig).hexdigest()[:32]


def cmd_feed_bundle(a):
    pub, address = pinned(a.test_key, a.secret_file)
    d = Path(a.feed)
    data, sig = (d / "releases.json").read_bytes(), (d / "releases.json.sig").read_bytes()
    verify_pair(data, sig, pub, address, release_key=not (a.test_key or a.secret_file))
    blob = bundle_bytes(data, sig)
    if parse_bundle(blob) != (data, sig):
        die("the bundle does not decode to the exact list and signature: nothing written")
    (d / "releases.bundle.json").write_bytes(blob)
    print(f"wrote {d / 'releases.bundle.json'}: {len(blob)} bytes, pair {pair_id(data, sig)}")


def quiet_window(now):
    s = now % 86400
    return s >= QUIET_START or s < QUIET_END


def served_sequence(a, pub, address):
    """Check the served pair before using its sequence. Only a first
    publication can start with both files absent."""
    url = a.served_url
    pair = []
    try:
        for path, limit in ((url, MAX_LIST), (url + ".sig", MAX_SIG)):
            req = urllib.request.Request(path, headers={"Cache-Control": "no-cache"})
            try:
                with urllib.request.urlopen(req, timeout=30) as r:
                    pair.append(r.read(limit + 1))
            except urllib.error.HTTPError as e:
                if not a.first or e.code != 404:
                    raise
                pair.append(None)
        if a.first:
            if pair != [None, None]:
                die("--first needs both files absent from the site")
            return 0
        feed = verify_pair(*pair, pub, address, release_key=not (a.test_key or a.secret_file))
        seq = feed["sequence"]
    except (Exception, SystemExit) as e:  # noqa: BLE001 - every failure stops it
        die(f"couldn't read the sequence of the list 6529.io serves at {url} ({e}): nothing published")
    if type(seq) is not int or seq <= 0:
        die(f"the list 6529.io serves at {url} has no sequence: nothing published")
    return seq


# The largest bundle publish reads back from the bucket: a list and its
# signature at their limits, in base64, fit well below it.
MAX_BUNDLE = 1 << 20


def bucket_list(a, pub, address):
    """(sequence, ETag) of the bundle the bucket holds, once its list
    verifies; (0, None) when the bucket holds none, which only --first
    accepts. Any other failure stops the publication."""
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "bucket.bundle.json"
        run = subprocess.run(["aws", "--profile", a.profile, "s3api", "get-object", "--bucket", a.bucket,
                              "--key", a.key, "--output", "json", str(out)], capture_output=True, text=True)
        if run.returncode != 0:
            if "(NoSuchKey)" in run.stderr:
                if a.first:
                    return 0, None
                die(f"the bucket holds no {a.key}: pass --first, for the first list alone")
            die(f"couldn't read {a.key} from the bucket ({run.stderr.strip()}): nothing published")
        if a.first:
            die(f"the bucket holds {a.key} already: --first is for the first list alone")
        try:
            etag = json.loads(run.stdout)["ETag"]
        except (ValueError, TypeError, KeyError):
            etag = None
        if not isinstance(etag, str) or not re.fullmatch(r'"[0-9A-Za-z_-]{1,64}"', etag):
            die(f"S3 gave {a.key} no ETag: nothing published")
        if out.stat().st_size > MAX_BUNDLE:
            die(f"{a.key} in the bucket is over {MAX_BUNDLE} bytes: nothing published")
        blob = out.read_bytes()
    try:
        data, sig = parse_bundle(blob)
        feed = verify_pair(data, sig, pub, address, release_key=not (a.test_key or a.secret_file))
    except SystemExit as e:
        die(f"the list in the bucket fails its check ({str(e.code).removeprefix('release.py: ')}): nothing published")
    return feed["sequence"], etag


def cmd_publish(a):
    """The bundle, outside the validator's vote window."""
    now = int(datetime.datetime.now(datetime.timezone.utc).timestamp())
    if quiet_window(now) and not a.dry_run:
        die("no list is published from 23:00 to 01:30 UTC, the validator's vote window: publish after 01:30 UTC")
    publish_bundle(a)


def require_cosignature(data):
    """Check the co-signature with release-key-pq.pub, or die."""
    public, kid = pq_pinned()
    body, member = pq_split(data)
    ours = [e for e in (pq_entries(member) if member is not None else [])
            if e["algorithm"] == PQ_ALGORITHM and e["key"].lower() == kid]
    # As the apps judge it: one entry by the key that fails fails the list.
    for e in ours:
        signature = strict_b64(e["signature"])
        if signature is None or not pq_verify(public, pq_message(body), signature):
            die(f"the list has a post-quantum co-signature by {kid} that doesn't verify")
    if not ours:
        die(f"the list has no post-quantum co-signature by {kid}")


def publish_bundle(a):
    """One put-object of the bundle, once it verifies and its sequence is
    above both the one the bucket holds, which verifies too, and the one
    6529.io serves. The put is conditional on the object read: S3 refuses
    it when the object changed since (If-Match on its ETag), or, with
    --first, when one is there (If-None-Match)."""
    pub, address = pinned(a.test_key, a.secret_file)
    blob = (Path(a.feed) / "releases.bundle.json").read_bytes()
    data, sig = parse_bundle(blob)
    feed = verify_pair(data, sig, pub, address, release_key=not (a.test_key or a.secret_file))
    if not (a.test_key or a.secret_file):
        require_recovery_floor(feed)
        require_recent_list(feed, int(datetime.datetime.now(datetime.timezone.utc).timestamp()))
    d = Path(a.feed)
    if (data, sig) != ((d / "releases.json").read_bytes(), (d / "releases.json.sig").read_bytes()):
        die("the bundle differs from the signed pair in its folder. Run feed-bundle again")
    held, etag = bucket_list(a, pub, address)
    served = served_sequence(a, pub, address)
    if feed["sequence"] <= max(held, served):
        die(f"the list's sequence {feed['sequence']} is not above the bucket's, {held}, and the served one, {served}")
    cmd = ["aws", "--profile", a.profile, "s3api", "put-object", "--bucket", a.bucket, "--key", a.key,
           "--body", str(Path(a.feed) / "releases.bundle.json"), "--content-type", "application/json",
           "--checksum-algorithm", "SHA256",
           "--checksum-sha256", base64.b64encode(hashlib.sha256(blob).digest()).decode()]
    cmd += ["--if-none-match", "*"] if etag is None else ["--if-match", etag]
    if a.dry_run:
        print("would run: " + " ".join(cmd[:2] + ["PROFILE"] + cmd[3:6] + ["BUCKET"] + cmd[7:]))
        return
    # Upload the bytes checked above even if another build replaces the
    # bundle while the two sequence checks run. S3 checks their SHA-256.
    with tempfile.TemporaryDirectory() as tmp:
        snapshot = Path(tmp) / "releases.bundle.json"
        snapshot.write_bytes(blob)
        cmd[cmd.index("--body") + 1] = str(snapshot)
        run = subprocess.run(cmd, capture_output=True, text=True)
    if run.returncode != 0:
        if "PreconditionFailed" in run.stderr or "ConditionalRequestConflict" in run.stderr:
            die(f"{a.key} changed in the bucket after it was read: nothing published; run publish again")
        die(f"the upload failed: {run.stderr.strip()}")
    print(f"published {a.key}: sequence {feed['sequence']}, above {max(held, served)}, pair {pair_id(data, sig)}; "
          "run release.py served next")


def cmd_served(a):
    """What 6529.io serves is the bundle's exact pair, both answers name the
    same pair, and the signature verifies. Tries for up to 12 minutes."""
    pub, address = pinned(a.test_key, a.secret_file)
    data, sig = parse_bundle((Path(a.feed) / "releases.bundle.json").read_bytes())
    want = pair_id(data, sig)
    last = ""
    for i in range(25):
        q = f"?served={int(datetime.datetime.now().timestamp())}{i}"
        try:
            with urllib.request.urlopen(a.url + q, timeout=30) as r1, urllib.request.urlopen(a.url + ".sig" + q, timeout=30) as r2:
                got, got_sig = r1.read(MAX_LIST + 1), r2.read(MAX_SIG + 1)
                p1, p2 = r1.headers.get("X-Release-List-Pair"), r2.headers.get("X-Release-List-Pair")
            if p1 == p2 == want and got == data and got_sig == sig:
                verify_pair(got, got_sig, pub, address, release_key=not (a.test_key or a.secret_file))
                print(f"served: pair {want}, byte for byte, signature verified")
                return
            last = f"pairs {p1} and {p2}, want {want}; bytes {'match' if got == data else 'differ'}"
        except Exception as e:  # noqa: BLE001 - tried again
            last = str(e)
        if i < 24:
            import time
            time.sleep(30)
    die(f"6529.io doesn't serve the bundle's list: {last}")


# --- self-test ---------------------------------------------------------------------

# Ed25519: RFC 8032's tests 1 and 2, and a signature the Ed25519 key made
# in KMS, which checks release-key-ed25519.pub.
SELF_TEST = [
    ("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", b"",
     "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
    ("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", b"\x72",
     "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"),
    (None, b"6529 AI release key test\n",
     base64.b64decode("NTM54P8tg4LEcywv7otJ3GqrsQKNnl3cD0+F/HzwWRwtPXyWnlnh7BIJ+YgzAaDGPJnMRm2sShaDaL7ZkI/4Dg==").hex()),
]


# --- The Linux guest ------------------------------------------------------------------

GUEST_TSV = REPO / "pins/guest.tsv"
GUEST_ARCHIVES = ("6529-ai-guest-x86_64.tar.zst", "6529-ai-guest-arm64.tar.zst")
DIR_CID = re.compile(r"^bafybei[a-z2-7]{52}$")


def guest_pins(path):
    """pins/guest.tsv's rows by name, each a dict by column."""
    lines = Path(path).read_text(encoding="utf-8").splitlines()
    head = lines[0].split("\t")
    if "cid" not in head:
        die(f"{path} has no cid column")
    return {r[0]: dict(zip(head, r)) for r in (line.split("\t") for line in lines[1:] if line.strip())}


def guest_rows(pins):
    """The rows a published guest needs, each checked for its form."""
    rows = {}
    for name in GUEST_ARCHIVES + ("guest-source", "guest-folder"):
        row = pins.get(name)
        if not row:
            die(f"pins/guest.tsv has no row {name}")
        if not DIR_CID.match(row.get("cid", "")):
            die(f"pins/guest.tsv's row {name}: {row.get('cid')!r} is no CIDv1 of a folder or large file")
        if not row.get("bytes", "").isdigit():
            die(f"pins/guest.tsv's row {name}: bytes is no number")
        if name in GUEST_ARCHIVES and not re.match(r"^[0-9a-f]{64}$", row.get("sha256", "")):
            die(f"pins/guest.tsv's row {name}: no SHA-256")
        rows[name] = row
    return rows


def cmd_guest_check(a):
    """The folder deploy/guest/source.sh made, against pins/guest.tsv: each
    archive's SHA-256 and size, SHA256SUMS whole and true, source/ there,
    and source/'s and the folder's sizes."""
    root = Path(a.dir)
    rows = guest_rows(guest_pins(a.pins))
    sums = root / "SHA256SUMS"
    if not sums.is_file():
        die(f"{sums} is missing: not a folder deploy/guest/source.sh made")
    listed = {}
    for line in sums.read_text(encoding="utf-8").splitlines():
        sha, _, name = line.partition("  ")
        listed[name] = sha
    on_disk = sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file() and p.name != "SHA256SUMS")
    if sorted(listed) != on_disk:
        extra = sorted(set(on_disk) - set(listed))
        gone = sorted(set(listed) - set(on_disk))
        die(f"SHA256SUMS and the folder differ: not listed {extra[:5]}, missing {gone[:5]}")
    for name, sha in listed.items():
        if sha256_file(root / name) != sha:
            die(f"{name}: its SHA-256 differs from SHA256SUMS")
    for name in GUEST_ARCHIVES:
        f = root / name
        want = rows[name]
        if f.stat().st_size != int(want["bytes"]) or listed[name] != want["sha256"]:
            die(f"{name}: {f.stat().st_size} bytes, SHA-256 {listed[name]}; pins/guest.tsv says {want['bytes']} and {want['sha256']}")
        print(f"ok  {name}: {want['bytes']} bytes, SHA-256 {want['sha256']}, CID {want['cid']}")
    if not (root / "source" / "README.txt").is_file():
        die("source/README.txt is missing")
    for name, path in (("guest-source", root / "source"), ("guest-folder", root)):
        size = sum(p.stat().st_size for p in path.rglob("*") if p.is_file())
        if size != int(rows[name]["bytes"]):
            die(f"{path}: {size} bytes; pins/guest.tsv's {name} says {rows[name]['bytes']}")
        print(f"ok  {name}: {size} bytes, CID {rows[name]['cid']} (Kubo checks the CIDs as it adds the folder)")
    print(f"every file matches SHA256SUMS, {len(listed)} files")


def cmd_guest_served(a):
    """Fetches each archive from each gateway by its CID, and the folder's
    SHA256SUMS, and checks them against pins/guest.tsv."""
    rows = guest_rows(guest_pins(a.pins))
    for gateway in a.gateway:
        if not GATEWAY.match(gateway) and not gateway.startswith("http://127.0.0.1:"):
            die(f"{gateway!r} is no HTTPS base URL")
        base = gateway.rstrip("/")
        for name in GUEST_ARCHIVES:
            url = f"{base}/ipfs/{rows[name]['cid']}"
            h, size = hashlib.sha256(), 0
            req = urllib.request.Request(url, headers={"User-Agent": "6529-ai-release"})
            with urllib.request.urlopen(req, timeout=600) as r:
                for chunk in iter(lambda: r.read(1 << 20), b""):
                    h.update(chunk)
                    size += len(chunk)
            if size != int(rows[name]["bytes"]) or h.hexdigest() != rows[name]["sha256"]:
                die(f"{url}: {size} bytes, SHA-256 {h.hexdigest()}; pins/guest.tsv says {rows[name]['bytes']} and {rows[name]['sha256']}")
            print(f"ok  {url}: {size} bytes, SHA-256 matches")
        url = f"{base}/ipfs/{rows['guest-folder']['cid']}/SHA256SUMS"
        with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "6529-ai-release"}), timeout=120) as r:
            sums = r.read().decode("utf-8")
        for name in GUEST_ARCHIVES:
            if f"{rows[name]['sha256']}  {name}" not in sums.splitlines():
                die(f"{url} doesn't list {name} with its pinned SHA-256")
        print(f"ok  {url} lists both archives")


def self_test_guest():
    """guest-check on a made-up guest folder, then with each fault. Returns
    the number of cases that failed."""
    failed = 0
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "release"
        (root / "source").mkdir(parents=True)
        for name in GUEST_ARCHIVES:
            (root / name).write_bytes(f"made-up {name}\n".encode())
        (root / "source" / "README.txt").write_text("made-up source\n", encoding="utf-8")
        (root / "LICENSES.txt").write_text("made-up licenses\n", encoding="utf-8")
        files = sorted(p for p in root.rglob("*") if p.is_file())
        write(root / "SHA256SUMS", "".join(f"{sha256_file(p)}  {p.relative_to(root).as_posix()}\n" for p in files))

        def size(d):
            return sum(p.stat().st_size for p in d.rglob("*") if p.is_file())

        cid = "bafybei" + "a" * 52
        head = "name\trelease\turl\tsha256\tbytes\tlicense\tstatus\tcid\n"
        rows = [f"{n}\t-\t-\t{sha256_file(root / n)}\t{(root / n).stat().st_size}\t-\tbuilt\t{cid}\n" for n in GUEST_ARCHIVES]
        rows.append(f"guest-source\t-\t-\t-\t{size(root / 'source')}\t-\tbuilt\t{cid}\n")
        rows.append(f"guest-folder\t-\t-\t-\t{size(root)}\t-\tbuilt\t{cid}\n")
        pins = Path(tmp) / "guest.tsv"
        write(pins, head + "".join(rows))

        def check(what, want_ok, change=None):
            nonlocal failed
            if change:
                change()
            try:
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    cmd_guest_check(argparse.Namespace(dir=str(root), pins=str(pins)))
                got = True
            except SystemExit:
                got = False
            ok = got == want_ok
            failed += not ok
            print(f"{'ok' if ok else 'FAILED'}  guest, {what}: {'accepted' if got else 'refused'}")

        check("as made", True)
        extra = root / "source" / "extra"
        check("a file SHA256SUMS doesn't list", False, lambda: extra.write_bytes(b"x"))
        extra.unlink()
        arm = root / GUEST_ARCHIVES[1]
        good = arm.read_bytes()
        check("an archive changed", False, lambda: arm.write_bytes(good[:-1] + b"!"))
        arm.write_bytes(good)
        check("as made again", True)
        write(pins, head + "".join(rows[:-1]))
        check("pins without guest-folder", False)
    return failed


def _made_up_release(dist, version, commit, ticket=True, test_feed=False):
    """A release folder as the build machines leave it, with a few bytes in
    place of each package; the disk image laid out as a signed one, stapled
    if ticket; a test-feed build's if test_feed."""
    dist.mkdir(parents=True)
    names = [f"6529-ai-{version}-macos-arm64.dmg", f"6529-ai-{version}-windows-x64-setup.exe",
             f"6529-ai_{version}_amd64.deb", f"6529-ai-{version}-linux-x86_64-cpu.tar.gz"]
    for name in names:
        data = f"made-up package {name}\n".encode()
        (dist / name).write_bytes(made_up_disk_image(data, ticket) if name.endswith(".dmg") else data)
        info = {"name": "6529 AI", "version": version, "target": "linux-x86_64-cpu", "commit": commit, "dirty": False,
                "built": "2026-11-17T00:00:00Z", "engines": [], "kubo": "v0.43.1", "cuda": None, "tools": {},
                "requires": {}, "files": [], "test_feed": test_feed}
        write(dist / f"{name}.build-info.json", json.dumps(info) + "\n")
    write(dist / NOTES_MD, f"# {version}\n\n- A made-up release.\n")
    with contextlib.redirect_stdout(io.StringIO()):
        cmd_manifest(argparse.Namespace(dist=str(dist), allow_dirty=False, allow_mixed=False,
                                        allow_test_feed=test_feed))


def self_test_list():
    """The list's steps on made-up releases with the test key, each fault
    refused. Returns the number of cases that failed."""
    failed = 0

    def case(what, ok):
        nonlocal failed
        failed += not ok
        print(f"{'ok' if ok else 'FAILED'}  list, {what}")

    def quiet(step):
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            step()

    def refused(step, reason):
        try:
            quiet(step)
        except SystemExit as e:
            return reason in str(e.code)
        return False

    def ns(**kw):
        base = dict(test_key=True, secret_file=None, severity=None, reason=None, date="2026-11-17", previous=None,
                    import_ed25519=None, min_supported=None, deadline=None, deadline_reason=None, unsafe=None,
                    expect_sha256=None, out=None, files=None, version=None, pq_secret_file=None)
        base.update(kw)
        return argparse.Namespace(**base)

    case("keccak-256 of nothing", keccak256(b"").hex() == "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470")
    case("the address of secret 1", address_of(public_of((1).to_bytes(32, "big"))).lower()
         == "0x7e5f4552091a69125d5dfcb7b8c2659029395bdf")
    d = hashlib.sha256(b"6529").digest()
    r, s = ecdsa_sign(TEST_SECRET, d)
    pub = public_of(TEST_SECRET)
    case("a test signature verifies, low s", ecdsa_verify(pub, d, r, s) and s <= _SN // 2)
    case("its high s verifies too", ecdsa_verify(pub, d, r, _SN - s))
    case("another digest: refused", not ecdsa_verify(pub, hashlib.sha256(b"6528").digest(), r, s))
    der = b"\x30\x06\x02\x01\x05\x02\x01\x07"
    case("DER to r and s", der_to_rs(der) == (5, 7))
    case("the vote window is 23:00 to 01:30 UTC",
         quiet_window(23 * 3600) and quiet_window(3600) and not quiet_window(3600 + 1800) and not quiet_window(12 * 3600))
    commit = "0123456789abcdef0123456789abcdef01234567"
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        notes = tmp / "notes.txt"
        write(notes, "A made-up release.\r\nIts second line.\r\n")
        dist = tmp / "0.1.0-rc.3"
        _made_up_release(dist, "0.1.0-rc.3", commit)
        feed = tmp / "feed"
        case("a release cannot inherit an Ed25519 archive",
             refused(lambda: cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", out=str(feed),
                                         import_ed25519=str(tmp), test_key=False)), "Only test lists"))
        try:
            quiet(lambda: cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", out=str(feed))))
            quiet(lambda: cmd_sign_feed(ns(feed=str(feed))))
            quiet(lambda: cmd_verify_feed(ns(feed=str(feed), files=str(dist))))
            quiet(lambda: cmd_feed_bundle(ns(feed=str(feed))))
        except SystemExit as e:
            case(f"a made-up release: {e.code}", False)
            return failed
        data = (feed / "releases.json").read_bytes()
        got = json.loads(data)
        rel = got["releases"][0]
        case("written, signed, checked: 7 files with NOTES.md, software ID of manifest.json",
             len(rel["files"]) == 7 and rel["notes"] == "A made-up release.\nIts second line."
             and rel["software_id"] == "0x" + keccak256((dist / "manifest.json").read_bytes()).hex()
             and any(f["name"] == NOTES_MD for f in rel["files"]) and canonical(got) == data)
        case("the bundle decodes to the exact pair",
             parse_bundle((feed / "releases.bundle.json").read_bytes()) == (data, (feed / "releases.json.sig").read_bytes()))
        case("the sequence is the signing time", got["sequence"] > 1_790_000_000)
        bad = tmp / "bad"
        shutil.copytree(feed, bad)
        (bad / "releases.json").write_bytes(data.replace(b"A made-up", b"a made-up", 1))
        case("one byte of releases.json changed: refused",
             refused(lambda: cmd_verify_feed(ns(feed=str(bad))), "not a signature"))
        case("checked with another key: refused",
             refused(lambda: cmd_verify_feed(ns(feed=str(feed), test_key=False, secret_file=str(notes))), "doesn't hold a secret"))
        write(tmp / "other.secret", "77" * 32)
        case("signed by another key than it names: refused",
             refused(lambda: cmd_verify_feed(ns(feed=str(feed), test_key=False, secret_file=str(tmp / "other.secret"))), "names the key"))
        write(tmp / "long.txt", "x" * 1001)
        case("notes over 1,000 characters: refused",
             refused(lambda: cmd_feed(ns(dist=str(dist), notes=str(tmp / "long.txt"), channel="test", out=str(tmp / "f2"))), "1,000"))
        write(tmp / "empty.txt", "  \n")
        case("empty notes: refused",
             refused(lambda: cmd_feed(ns(dist=str(dist), notes=str(tmp / "empty.txt"), channel="test", out=str(tmp / "f2"))), "empty"))
        case("a two-line reason: refused",
             refused(lambda: cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", reason="a\nb", out=str(tmp / "f2"))), "one line"))
        case("the same version again: refused",
             refused(lambda: cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", previous=str(feed), out=str(tmp / "f2"))), "already holds"))
        nostaple = tmp / "0.1.0-rc.3.2"
        _made_up_release(nostaple, "0.1.0-rc.3.2", commit, ticket=False)
        case("a disk image with no stapled ticket: refused",
             refused(lambda: cmd_feed(ns(dist=str(nostaple), notes=str(notes), channel="test", out=str(tmp / "f3"))),
                     "no stapled notarization ticket"))
        testfeed = tmp / "0.1.0-rc.3.3"
        _made_up_release(testfeed, "0.1.0-rc.3.3", commit, test_feed=True)
        case("a test-feed build on the channel test: refused",
             refused(lambda: cmd_feed(ns(dist=str(testfeed), notes=str(notes), channel="test", out=str(tmp / "f4"))),
                     "test-feed build"))
        man = json.loads((dist / "manifest.json").read_text(encoding="utf-8"))
        silent = tmp / "silent"
        shutil.copytree(dist, silent)
        write(silent / "manifest.json", json.dumps({k: v for k, v in man.items() if k != "test_feed"}) + "\n")
        case("a manifest that doesn't say whether it is a test-feed build: refused",
             refused(lambda: cmd_feed(ns(dist=str(silent), notes=str(notes), channel="test", out=str(tmp / "f5"))),
                     "test-feed build"))
        try:
            quiet(lambda: cmd_feed(ns(dist=str(testfeed), notes=str(notes), channel=E2E_CHANNEL, out=str(tmp / "f4"))))
            on_e2e = json.loads((tmp / "f4" / "releases.json.next").read_bytes())
        except SystemExit as e:
            on_e2e = e.code
        case("a test-feed build on the end to end tests' channel: listed",
             isinstance(on_e2e, dict) and on_e2e["releases"][0]["channel"] == E2E_CHANNEL)
        sums = (tmp / "f4" / "releases.json.next").read_bytes() if isinstance(on_e2e, dict) else b""
        asked = []
        case("6529's key asked to sign a list with a release on that channel: refused before it signs, "
             "nothing written",
             refused(lambda: sign_list(tmp / "f4", lambda d: asked.append(d) or (1, 1), public_of(TEST_SECRET),
                                       address_of(public_of(TEST_SECRET)), hashlib.sha256(sums).hexdigest(),
                                       release_key=True), E2E_CHANNEL)
             and not asked and not (tmp / "f4" / "releases.json").exists())
        case("the same list signed with the test key: signed",
             not refused(lambda: cmd_sign_feed(ns(feed=str(tmp / "f4"))), E2E_CHANNEL)
             and (tmp / "f4" / "releases.json").exists())
        notjson = tmp / "f6"
        notjson.mkdir()
        (notjson / "releases.json.next").write_bytes(b"{")
        case("a releases.json.next that is not JSON: refused with words",
             refused(lambda: cmd_sign_feed(ns(feed=str(notjson))), "is not JSON"))
        image = tmp / "image.dmg"
        stapled = made_up_disk_image(b"x" * 100)
        looks = []
        for data in (stapled, stapled.replace(b"s8ch", b"s9ch"), b"x" * 100 + b"koly" + b"\0" * 508, b"x" * 612):
            image.write_bytes(data)
            looks.append(unstapled(image))
        case("the ticket check: stapled; another blob in the ticket's slot; unsigned; no trailer",
             looks[0] is None and "no stapled" in looks[1] and "no code signature" in looks[2] and "no disk image trailer" in looks[3])
        second = tmp / "0.1.0-rc.3.1"
        _made_up_release(second, "0.1.0-rc.3.1", commit.replace("0", "f"))
        feed2 = tmp / "feed2"
        try:
            quiet(lambda: cmd_feed(ns(dist=str(second), notes=str(notes), channel="endtoend", severity="urgent",
                                      reason="A test.", previous=str(feed), out=str(feed2))))
            quiet(lambda: cmd_sign_feed(ns(feed=str(feed2))))
        except SystemExit as e:
            case(f"a second release: {e.code}", False)
            return failed
        two = json.loads((feed2 / "releases.json").read_bytes())
        case("a second release: a higher sequence, newest first, urgent on its channel",
             two["sequence"] > got["sequence"] and [r["version"] for r in two["releases"]] == ["0.1.0-rc.3.1", "0.1.0-rc.3"]
             and two["releases"][0]["severity"] == "urgent" and two["releases"][0]["channel"] == "endtoend")
        try:
            quiet(lambda: cmd_withdraw(ns(feed=str(feed2), version="0.1.0-rc.3.1", unsafe=None)))
            quiet(lambda: cmd_sign_feed(ns(feed=str(feed2))))
            quiet(lambda: cmd_feed_bundle(ns(feed=str(feed2))))
        except SystemExit as e:
            case(f"withdraw: {e.code}", False)
            return failed
        feed3 = tmp / "feed3"
        shutil.copytree(feed2, feed3)
        three = json.loads((feed2 / "releases.json").read_bytes())
        case("withdraw: a superseding list without the release",
             three["sequence"] > two["sequence"] and [r["version"] for r in three["releases"]] == ["0.1.0-rc.3"])
        try:
            quiet(lambda: cmd_resign(ns(feed=str(feed2))))
            quiet(lambda: cmd_sign_feed(ns(feed=str(feed2))))
            quiet(lambda: cmd_feed_bundle(ns(feed=str(feed2))))
        except SystemExit as e:
            case(f"resign: {e.code}", False)
            return failed
        four = json.loads((feed2 / "releases.json").read_bytes())
        case("resign: the same releases, a higher sequence",
             four["sequence"] > three["sequence"] and four["releases"] == three["releases"])
        case("a list breaking a rule is never signed",
             check_list({**three, "releases": three["releases"] * 2}) is not None)
        failed += self_test_publish(feed, feed3, feed2, case, refused, ns)
        failed += self_test_cosign(tmp, dist, notes, case, refused, ns)
    return failed


def self_test_cosign(tmp, dist, notes, case, refused, ns):
    """The post-quantum co-signature's steps on the made-up release in
    DIST, with test ML-DSA-87 keys OpenSSL makes, never KMS. Without
    OpenSSL 3.5 or later, only the cases that need no ML-DSA run."""
    failed = 0

    def test(what, ok):
        nonlocal failed
        failed += not ok
        case(f"co-signature, {what}", ok)

    def signed_files(d):
        return [(d / n).read_bytes() if (d / n).is_file() else None
                for n in ("releases.json", "releases.json.sig", "releases.json.next")]

    public, key_id = pq_pinned()
    test("release-key-pq.pub holds 6529's key, and its id is keccak-256 of it",
         hashlib.sha256(public).hexdigest() == "55db4cb451a69c7221bee5c1ca83cb4399c2afc89ac68b69e122fc8ae2a2c9b2"
         and key_id == "0x2b508766bdbe8baaf07b42aeb8e7cbad855ff5cc")
    entry = {"algorithm": PQ_ALGORITHM, "key": key_id, "signature": base64.b64encode(bytes(PQ_SIGNATURE_BYTES)).decode()}
    body = b'{"format":1,"sequence":7,"releases":[]}\n'
    whole = pq_with_member(body, entry)
    test("the member goes last, and cutting it gives the list back",
         whole.endswith(b"]}\n") and pq_split(whole)[0] == body and json.loads(pq_split(whole)[1]) == [entry]
         and pq_split(body) == (body, None) and len(whole) - len(body) == PQ_MEMBER_BYTES)
    test("a member that isn't last: refused",
         refused(lambda: pq_split(whole.replace(b"]}\n", b'],"x":1}\n')), "not the list's last member"))
    test("a member that isn't an array: refused",
         refused(lambda: pq_split(body.replace(b"{", b'{"pq_signatures":{},', 1)), "not an array at the end"))
    test("an empty member: refused", refused(lambda: pq_entries(b"[]"), "1 to 8 entries"))
    first = "0.1.0-rc.12"
    enforcing = {"releases": [{"version": first}]}
    silent = dict(enforcing, min_supported=first)
    reason = "The updater cannot restore 0.1.0-rc.11 after this update."
    urgent = dict(version=first, severity="urgent", reason=reason)
    deadline = "2026-12-15T00:00:00Z"
    issued = datetime.datetime(2026, 12, 12, tzinfo=datetime.timezone.utc)
    dated = {"published": issued.strftime("%Y-%m-%dT%H:%M:%SZ")}
    ts = int(issued.timestamp())
    test("the release time fits the updater's clock limits",
         require_recent_list(dated, ts - 300) is None and require_recent_list(dated, ts + 30 * 86400) is None and
         refused(lambda: require_recent_list(dated, ts - 301), "five minutes ahead") and
         refused(lambda: require_recent_list(dated, ts + 30 * 86400 + 1), "30 days old"))
    test("an enforcing release needs a signed minimum that rules out earlier versions",
         refused(lambda: require_recovery_floor(enforcing), "needs min_supported") and
         refused(lambda: require_recovery_floor(dict(enforcing, min_supported="0.1.0-rc.11")), "needs min_supported"))
    test("the signed minimum alone gives no warning",
         refused(lambda: require_recovery_floor(silent), "urgent"))
    test("an urgent reason on the first enforcing release or a deadline with a reason warns older builds",
         require_recovery_floor(dict(silent, releases=[urgent])) is None and
         require_recovery_floor(dict(silent, deadline=deadline, deadline_reason=reason)) is None)
    incomplete = [dict(silent, releases=[dict(urgent, reason="  ")]),
                  dict(silent, releases=[dict(urgent, severity="normal")]),
                  dict(silent, releases=[dict(urgent, version="0.1.0-rc.13"), *silent["releases"]]),
                  dict(silent, deadline=deadline), dict(silent, deadline_reason=reason),
                  dict(silent, deadline=deadline, deadline_reason=" "),
                  dict(silent, deadline="2026-02-30T00:00:00Z", deadline_reason=reason)]
    test("a different urgent release or an incomplete notice leaves the first update unexplained",
         all(refused(lambda: require_recovery_floor(item), "urgent") for item in incomplete))

    # Exercise sign_list with both signers standing by. Neither may see the list.
    guards = tmp / "before-signing"
    release = tmp / first
    _made_up_release(release, first, "1" * 40)
    with contextlib.redirect_stdout(io.StringIO()):
        cmd_feed(ns(dist=release, notes=notes, channel="test", out=guards, min_supported=first))
    proposed = json.loads((guards / "releases.json.next").read_bytes())
    warned = dict(proposed, deadline=deadline, deadline_reason=reason)

    def stopped_before_signing(item, why):
        write_next(guards, item)
        before = signed_files(guards)
        asked = []

        def unexpected(message):
            asked.append(message)
            die("a signer was called")

        pub = public_of(TEST_SECRET)
        return (refused(lambda: sign_list(guards, unexpected, pub, address_of(pub),
                                          cosigner=(unexpected, public, key_id), release_key=True), why)
                and not asked and signed_files(guards) == before)

    test("signing stops before either signer when the minimum or warning is missing",
         stopped_before_signing(dict(warned, min_supported="0.1.0-rc.11"), "needs min_supported") and
         stopped_before_signing(proposed, "urgent"))
    test("signing stops before either signer on a stale or future list",
         stopped_before_signing(dict(warned, published="2000-01-01T00:00:00Z"), "30 days old") and
         stopped_before_signing(dict(warned, published="2099-01-01T00:00:00Z"), "five minutes ahead"))
    test("--pq-secret-file with the release key: refused",
         refused(lambda: cmd_sign_feed(ns(feed=str(tmp), test_key=False, expect_sha256="0" * 64,
                                          pq_secret_file=str(notes))), "goes with --test-key"))
    e2e_secret = tmp / "e2e.secret"
    write(e2e_secret, "77" * 32)
    test("an end to end test list (--secret-file) without --pq-secret-file: refused",
         refused(lambda: cmd_sign_feed(ns(feed=str(tmp), test_key=False, secret_file=str(e2e_secret))),
                 "must be co-signed"))

    # A list with a member another program put in, re-signed: verify-feed
    # reads it, and resign writes a list without it.
    feed = tmp / "pq-other"
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", out=str(feed)))
            cmd_sign_feed(ns(feed=str(feed)))
            data = pq_with_member((feed / "releases.json").read_bytes(), entry)
            r, s = ecdsa_sign(TEST_SECRET, digest(data))
            (feed / "releases.json").write_bytes(data)
            (feed / "releases.json.sig").write_bytes(sig_file(address_of(public_of(TEST_SECRET)), r, s))
            got = verify_pair(data, (feed / "releases.json.sig").read_bytes(), public_of(TEST_SECRET),
                              address_of(public_of(TEST_SECRET)), release_key=False)
            cmd_verify_feed(ns(feed=str(feed)))
            cmd_resign(ns(feed=str(feed)))
    except SystemExit as e:
        test(f"a list with a member, re-signed: {e.code}", False)
        return failed
    test("a list with a member: checked, read without it, and resign leaves it out",
         "pq_signatures" not in got and b"pq_signatures" not in (feed / "releases.json.next").read_bytes())

    if not openssl_ok():
        print("skip  list, co-signature with ML-DSA keys: needs OpenSSL 3.5 or later")
        return failed
    exe = openssl()
    pem, other = tmp / "pq-test.pem", tmp / "pq-other.pem"
    for path, seed in ((pem, "65" * 32), (other, "77" * 32)):
        subprocess.run([exe, "genpkey", "-algorithm", "ML-DSA-87", "-pkeyopt", "hexseed:" + seed, "-out", str(path)],
                       check=True, capture_output=True)
    test_public, test_sign = pq_local(pem)
    _, other_sign = pq_local(other)
    test("the key from the seed [0x65; 32] is the test key test-feed builds trust",
         pq_key_id(test_public) == TEST_PQ_KEY_ID)
    message = pq_message(body)
    test("a signature over mu verifies over the whole message; another key's doesn't",
         pq_verify(test_public, message, test_sign(message)) and not pq_verify(test_public, message, other_sign(message))
         and not pq_verify(test_public, message + b" ", test_sign(message)))
    feed = tmp / "pq-feed"
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", out=str(feed)))
        unsigned = (feed / "releases.json.next").read_bytes()
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_sign_feed(ns(feed=str(feed), pq_secret_file=str(pem)))
            cmd_verify_feed(ns(feed=str(feed), files=str(dist)))
            cmd_feed_bundle(ns(feed=str(feed)))
    except SystemExit as e:
        test(f"sign-feed with a test key: {e.code}", False)
        return failed
    data = (feed / "releases.json").read_bytes()
    cut, member = pq_split(data)
    entries = pq_entries(member)
    sig = base64.b64decode(entries[0]["signature"])
    test("sign-feed: the member last, the list without it as feed wrote it, the signature over it verifies",
         cut == unsigned and len(entries) == 1 and entries[0]["key"] == pq_key_id(test_public)
         and entries[0]["algorithm"] == PQ_ALGORITHM and pq_verify(test_public, pq_message(unsigned), sig)
         and not (feed / "releases.json.next").exists())
    bad = tmp / "pq-bad"
    shutil.copytree(feed, bad)
    at = data.rindex(b'"signature":"') + len(b'"signature":"')
    (bad / "releases.json").write_bytes(data[:at] + (b"B" if data[at:at + 1] != b"B" else b"C") + data[at + 1:])
    test("one byte of the co-signature changed: the release key's signature refuses it",
         refused(lambda: cmd_verify_feed(ns(feed=str(bad))), "not a signature"))
    # Run the release checks with the two test public keys. An ECDSA
    # signature on the changed list still leaves a bad co-signature.
    r, s = ecdsa_sign(TEST_SECRET, digest((bad / "releases.json").read_bytes()))
    (bad / "releases.json.sig").write_bytes(sig_file(address_of(public_of(TEST_SECRET)), r, s))
    real_pinned, real_pq = pinned, pq_pinned
    globals()["pinned"] = lambda *_: real_pinned(True)
    globals()["pq_pinned"] = lambda: (test_public, TEST_PQ_KEY_ID)
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_verify_feed(ns(feed=str(feed), test_key=False, files=str(dist)))
            cmd_feed_bundle(ns(feed=str(feed), test_key=False))
        test("both signatures verify before the release files are checked and the bundle written",
             parse_bundle((feed / "releases.bundle.json").read_bytes()) ==
             (data, (feed / "releases.json.sig").read_bytes()))
        next_dist = tmp / "0.1.0-rc.14"
        _made_up_release(next_dist, next_dist.name, "2" * 40)
        previous, out = tmp / "previous", tmp / "proposal"
        higher = "0.1.0-rc.13"
        unsafe = {"version": "0.1.0-rc.10", "reason": "A test withdrawal."}
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(ns(dist=release, notes=notes, channel="test", out=previous, min_supported=first,
                        severity="urgent", reason=reason, deadline=deadline, deadline_reason=reason,
                        unsafe=[unsafe["version"] + "=" + unsafe["reason"]]))
            cmd_sign_feed(ns(feed=previous, pq_secret_file=str(pem)))
            next_release = tmp / higher
            _made_up_release(next_release, higher, "3" * 40)
            later = ns(dist=next_release, notes=notes, channel="test", previous=previous, out=previous, test_key=False)
            cmd_feed(later)
            unchanged = json.loads((previous / "releases.json.next").read_bytes())
            later.min_supported = higher
            cmd_feed(later)
            raised = json.loads((previous / "releases.json.next").read_bytes())
            later.deadline = "2027-01-09T00:00:00Z"
            later.deadline_reason = "The new minimum applies to another release."
            cmd_feed(later)
            cmd_sign_feed(ns(feed=previous, pq_secret_file=str(pem)))
            explicit, _ = load_list(previous, later)
        test("--previous drops the old deadline and reason even when the minimum stays the same",
             unchanged["min_supported"] == first and "deadline" not in unchanged and "deadline_reason" not in unchanged)
        test("--previous with a higher minimum also drops the old deadline and reason",
             raised["min_supported"] == higher and "deadline" not in raised and "deadline_reason" not in raised)
        test("a new deadline and its reason appear in the signed list when set explicitly",
             explicit.get("deadline") == later.deadline and explicit.get("deadline_reason") == later.deadline_reason)
        reuse = ns(dist=next_dist, notes=notes, channel="test", previous=previous, out=out,
                   min_supported=first, test_key=False)
        test("--previous with a higher signed minimum cannot be lowered",
             refused(lambda: cmd_feed(reuse), "lower") and not out.exists())
        reuse.min_supported = None
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(reuse)
        carried = json.loads((out / "releases.json.next").read_bytes())
        test("--previous keeps the higher minimum, unsafe versions and urgent warning without a deadline",
             carried["min_supported"] == higher and carried.get("unsafe_versions") == [unsafe] and
             "deadline" not in carried and "deadline_reason" not in carried and
             carried["releases"][-1]["reason"] == reason and carried["releases"][-1]["severity"] == "urgent" and
             require_recovery_floor(carried) is None)
        a = ns(feed=str(bad), test_key=False)
        test("a new ECDSA signature cannot replace a failed co-signature",
             refused(lambda: cmd_verify_feed(a), "doesn't verify")
             and refused(lambda: cmd_feed_bundle(a), "doesn't verify")
             and refused(lambda: cmd_resign(a), "doesn't verify")
             and not (bad / "releases.json.next").exists())
    except SystemExit as e:
        test(f"release checks with the test keys failed ({e.code})", False)
    finally:
        globals()["pinned"], globals()["pq_pinned"] = real_pinned, real_pq
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_resign(ns(feed=str(feed)))
    except SystemExit as e:
        test(f"resign of a co-signed list: {e.code}", False)
        return failed
    before = signed_files(feed)
    test("resign of a co-signed list: a list without the member, which a wrong co-signing key can't sign",
         b"pq_signatures" not in before[2]
         and refused(lambda: sign_list(feed, lambda d: ecdsa_sign(TEST_SECRET, d), public_of(TEST_SECRET),
                                       address_of(public_of(TEST_SECRET)), None,
                                       (other_sign, test_public, pq_key_id(test_public))), "doesn't verify")
         and signed_files(feed) == before)

    # An end to end test list: --secret-file, co-signed with the test key
    # alone.
    e2e = tmp / "pq-e2e"
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(ns(dist=str(dist), notes=str(notes), channel="test", out=str(e2e), test_key=False,
                        secret_file=str(e2e_secret)))
    except SystemExit as e:
        test(f"an end to end test list: {e.code}", False)
        return failed
    test("an end to end test list co-signed with another key: refused, nothing signed",
         refused(lambda: cmd_sign_feed(ns(feed=str(e2e), test_key=False, secret_file=str(e2e_secret),
                                          pq_secret_file=str(other))), "not the test key")
         and not (e2e / "releases.json").exists())
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_sign_feed(ns(feed=str(e2e), test_key=False, secret_file=str(e2e_secret), pq_secret_file=str(pem)))
            cmd_verify_feed(ns(feed=str(e2e), test_key=False, secret_file=str(e2e_secret)))
    except SystemExit as e:
        test(f"an end to end test list co-signed with the test key: {e.code}", False)
        return failed
    _, member = pq_split((e2e / "releases.json").read_bytes())
    test("an end to end test list co-signed with the test key: signed, its member by the test key",
         member is not None and [e["key"] for e in pq_entries(member)] == [TEST_PQ_KEY_ID])
    # sign-feed with 6529's key: a list holding a release on the end to end
    # tests' channel is refused before KMS is asked.
    chan = tmp / "pq-e2e-channel"
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            cmd_feed(ns(dist=str(dist), notes=str(notes), channel=E2E_CHANNEL, out=str(chan)))
    except SystemExit as e:
        test(f"a list on the end to end tests' channel: {e.code}", False)
        return failed
    nxt = (chan / "releases.json.next").read_bytes()
    test("sign-feed with 6529's key, a list with a release on the end to end tests' channel: refused before KMS",
         refused(lambda: cmd_sign_feed(ns(feed=str(chan), test_key=False,
                                          expect_sha256=hashlib.sha256(nxt).hexdigest())), E2E_CHANNEL)
         and not (chan / "releases.json").exists())
    return failed


def openssl_ok():
    """Whether OpenSSL 3.5 or later is on PATH, for the self-test."""
    try:
        with contextlib.redirect_stderr(io.StringIO()):
            openssl()
        return True
    except SystemExit:
        return False


class FakeBucket:
    """The bucket's one object and the list 6529.io serves, in place of the
    AWS CLI and the site, for publish's self-test. A put that names an
    ETag, or that asks for no object, is refused as S3 refuses it."""

    NO_KEY = "An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist."
    CHANGED = "An error occurred (PreconditionFailed) when calling the PutObject operation: At least one of the pre-conditions you specified did not hold"

    def __init__(self, body, served, get_error=None, between=None):
        self.body, self.etag, self.n = body, '"0a"' if body else None, 0
        self.served, self.get_error, self.between, self.puts = served, get_error, between, []

    def write(self, body):
        self.n += 1
        self.body, self.etag = body, f'"{self.n}b"'

    def run(self, cmd, **_):
        done = subprocess.CompletedProcess
        op = cmd[cmd.index("s3api") + 1]
        if op == "get-object":
            if self.get_error:
                return done(cmd, 255, "", self.get_error)
            if self.body is None:
                return done(cmd, 254, "", self.NO_KEY)
            Path(cmd[-1]).write_bytes(self.body)
            return done(cmd, 0, json.dumps({"ETag": self.etag, "ContentLength": len(self.body)}), "")
        self.puts.append(cmd)
        if self.between:
            self.between(self)
            self.between = None
        if ("--if-match" in cmd and cmd[cmd.index("--if-match") + 1] != self.etag) or \
                ("--if-none-match" in cmd and self.body is not None):
            return done(cmd, 254, "", self.CHANGED)
        self.write(Path(cmd[cmd.index("--body") + 1]).read_bytes())
        return done(cmd, 0, "{}", "")

    def urlopen(self, request, timeout=None):
        if isinstance(self.served, Exception):
            raise self.served
        if isinstance(self.served, tuple):
            return io.BytesIO(self.served[int(request.full_url.endswith(".sig"))])
        return io.BytesIO(self.served)

    def __enter__(self):
        """Stands in for the AWS CLI and the site until the with block ends."""
        self.saved = subprocess.run, urllib.request.urlopen
        subprocess.run, urllib.request.urlopen = self.run, self.urlopen
        return self

    def __exit__(self, *_):
        subprocess.run, urllib.request.urlopen = self.saved


def self_test_publish(feed1, feed3, feed4, case, refused, ns):
    """publish against a made-up bucket and site: three signed lists of
    rising sequence, each its feed folder's bundle."""
    failed = 0

    def test(what, ok):
        nonlocal failed
        failed += not ok
        case(f"publish, {what}", ok)

    def bundle(feed):
        return (feed / "releases.bundle.json").read_bytes()

    def args(feed, first=False, **kw):
        return ns(feed=str(feed), bucket="made-up", profile="made-up", key=BUNDLE_KEY, served_url=SERVED_URL,
                  dry_run=False, first=first, **kw)

    def publish(fake, feed, reason=None, **kw):
        with fake:
            if reason:
                return refused(lambda: publish_bundle(args(feed, **kw)), reason)
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    publish_bundle(args(feed, **kw))
                return True
            except SystemExit as e:
                print(f"        {e.code}")
                return False

    one, three, four = bundle(feed1), bundle(feed3), bundle(feed4)
    served1 = parse_bundle(one)
    f = FakeBucket(three, served1)
    test("a newer list in place of the bucket's, on the condition of its ETag",
         publish(f, feed4) and f.body == four and f.puts[0][-2:] == ["--if-match", '"0a"'])
    f = FakeBucket(one, urllib.error.URLError("timed out"))
    test("6529.io can't be read: refused, the bucket unchanged",
         publish(f, feed3, "couldn't read the sequence") and f.body == one and not f.puts)
    f = FakeBucket(one, b"<html>Bad gateway</html>")
    test("6529.io serves a page with no list: refused", publish(f, feed3, "couldn't read the sequence") and not f.puts)
    f = FakeBucket(one, (served1[0], parse_bundle(three)[1]))
    test("the served signature belongs to a different list",
         publish(f, feed3, "couldn't read the sequence") and not f.puts)
    f = FakeBucket(one, parse_bundle(four))
    test("the served list is ahead of the bucket", publish(f, feed3, "not above the bucket's") and not f.puts)
    local = feed3 / "releases.bundle.json"
    try:
        local.write_bytes(four)
        f = FakeBucket(one, served1)
        test("the local bundle differs from the signed pair", publish(f, feed3, "bundle differs") and not f.puts)
        local.write_bytes(three)
        f = FakeBucket(one, served1, between=lambda _: local.write_bytes(four))
        test("a change during upload leaves the checked bytes in the bucket",
             publish(f, feed3) and f.body == three and
             f.puts[0][f.puts[0].index("--checksum-sha256") + 1] == base64.b64encode(hashlib.sha256(three).digest()).decode())
    finally:
        local.write_bytes(three)
    f = FakeBucket(one, served1, get_error="Could not connect to the endpoint URL")
    test("the bucket can't be read: refused", publish(f, feed3, "couldn't read") and not f.puts)
    f = FakeBucket(four, served1)
    test("the bucket holds a newer list than 6529.io serves yet: refused, the newer list kept",
         publish(f, feed3, "not above the bucket's") and f.body == four and not f.puts)
    data, sig = parse_bundle(one)
    f = FakeBucket(bundle_bytes(data.replace(b"A made-up", b"a made-up", 1), sig), served1)
    test("the bucket's list doesn't verify: refused", publish(f, feed3, "fails its check") and not f.puts)
    f = FakeBucket(one, served1, between=lambda b: b.write(four))
    test("another publisher's list between the read and the put: refused, theirs kept",
         publish(f, feed3, "changed in the bucket after it was read") and f.body == four)
    f = FakeBucket(None, urllib.error.HTTPError(SERVED_URL, 404, "Not Found", {}, None))
    test("an empty bucket without --first: refused", publish(f, feed3, "pass --first") and not f.puts)
    test("base64 as the apps read it: canonical padding, no stray bits",
         strict_b64("AA==") == b"\x00" and strict_b64("AB==") is None and strict_b64("AA") is None
         and strict_b64(7) is None)
    # The test key stands in for the release key. A list with only its
    # ECDSA signature cannot be checked, reused or published.
    real_pinned = globals()["pinned"]
    globals()["pinned"] = lambda test_key=False, secret_file=None: real_pinned(True)
    try:
        real = FakeBucket(one, served1)
        why = "no post-quantum co-signature"
        a = ns(feed=str(feed3), test_key=False)
        test("a list with ECDSA alone cannot be used for a release",
             all(refused(lambda c=command: c(a), why) for command in
                 (cmd_verify_feed, cmd_feed_bundle, cmd_resign, cmd_withdraw)))
        previous = ns(previous=feed1, dist=feed1.parent / "0.1.0-rc.3.1", notes=feed1.parent / "notes.txt",
                      channel="test", out=feed1.parent / "cannot-reuse", test_key=False)
        test("--previous with ECDSA alone cannot supply a release list",
             refused(lambda: cmd_feed(previous), why) and not previous.out.exists())
        with real:
            test("the site cannot supply a sequence with ECDSA alone",
                 refused(lambda: served_sequence(args(feed3, test_key=False), *real_pinned(True)), why))
        test("a publish and its dry run both refuse a list without a co-signature",
             publish(real, feed3, why, test_key=False)
             and refused(lambda: publish_bundle(ns(feed=str(feed3), dry_run=True, test_key=False)), why)
             and not real.puts)
    finally:
        globals()["pinned"] = real_pinned
    test("--first into an empty bucket, on the condition that it holds none",
         publish(f, feed3, first=True) and f.body == three and f.puts[0][-2:] == ["--if-none-match", "*"])
    test("--first over a list: refused", publish(FakeBucket(one, served1), feed3, "is for the first list alone", first=True))
    test("--first needs an empty site and a working connection",
         publish(FakeBucket(None, served1), feed3, "both files absent", first=True)
         and publish(FakeBucket(None, urllib.error.URLError("timeout")), feed3, "couldn't read", first=True))
    return failed


def self_test_manifest():
    """manifest on made-up packages of one target whose records differ.
    Returns the number of cases that failed."""
    failed = 0

    def case(what, ok):
        nonlocal failed
        failed += not ok
        print(f"{'ok' if ok else 'FAILED'}  manifest, {what}")

    drop = object()

    def run(changes):
        """Whether manifest refuses a .deb and a .tar.gz of one target,
        whose records differ by changes (a key changed to `drop` is left
        out), and why."""
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            info = {"name": "6529 AI", "version": "0.1.0-rc.9", "target": "linux-x86_64-cpu", "commit": "0" * 40,
                    "dirty": False, "built": "2026-12-01T00:00:00Z", "engines": [], "kubo": "v0.43.1", "cuda": None,
                    "tools": {}, "requires": {}, "files": [], "test_feed": False}
            for name, more in (("6529-ai-0.1.0-rc.9-linux-x86_64-cpu.tar.gz", changes), ("6529-ai_0.1.0-rc.9_amd64.deb", {})):
                write(dist / name, f"made-up package {name}\n")
                record = {k: v for k, v in {**info, **more}.items() if v is not drop}
                write(dist / f"{name}.build-info.json", json.dumps(record) + "\n")
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    cmd_manifest(argparse.Namespace(dist=str(dist), allow_dirty=False, allow_mixed=False,
                                                    allow_test_feed=False))
            except SystemExit as e:
                return str(e.code)
            return None

    case("a .deb and a .tar.gz with one record: accepted", run({}) is None)
    # The .tar.gz sorts first, so its record came before the .deb's.
    case("the .tar.gz a test-feed build, the .deb not: refused", "test-feed" in (run({"test_feed": True}) or ""))
    case("a record that doesn't say whether it is a test-feed build: refused",
         "doesn't say" in (run({"test_feed": drop}) or ""))
    case("the .tar.gz from a tree with changes: refused", "not committed" in (run({"dirty": True}) or ""))
    case("a record with no dirty flag: refused", "not committed" in (run({"dirty": None}) or ""))
    case("the .tar.gz from another build of the target: refused",
         "differ" in (run({"built": "2026-12-01T01:00:00Z"}) or ""))
    return failed


def self_test_deps():
    """deps' reading of otool -l, as protobuf's universal _message.abi3.so
    printed it: its own name, a path in the folder its build ran in, is no
    library it loads. Returns the number of cases that failed."""
    slice_ = """Load command 3
          cmd LC_ID_DYLIB
      cmdsize 96
         name bazel-out/k8-opt-ST-9e73343f3d22/bin/python/lib_message_binary.so (offset 24)
Load command 4
          cmd LC_LOAD_DYLIB
      cmdsize 48
         name /usr/lib/libc++.1.dylib (offset 24)
Load command 5
          cmd LC_LOAD_WEAK_DYLIB
      cmdsize 48
         name @rpath/libmlx.dylib (offset 24)
Load command 6
          cmd LC_RPATH
      cmdsize 32
         path @loader_path/lib (offset 12)
"""
    got = loaded_libraries(slice_ + slice_.replace("9e73343f3d22", "d581c5370a66"))
    ok = got == ["/usr/lib/libc++.1.dylib", "@rpath/libmlx.dylib"]
    print(f"{'ok' if ok else 'FAILED'}  deps, a universal library's load commands without its own name: {got}")
    return int(not ok)


def self_test_signed():
    """check-signed's decisions on made-up signatures and Gatekeeper's
    answers. Returns the number of cases that failed."""
    failed = 0

    def case(what, ok):
        nonlocal failed
        failed += not ok
        print(f"{'ok' if ok else 'FAILED'}  check-signed, {what}")

    def row(path, **kw):
        return {"path": path, "status": "Valid", "thumbprint": WINDOWS_THUMBPRINT, "subject": f"CN={WINDOWS_SIGNER}",
                "timestamped": True, **kw}

    good = [row("SHA256SUMS", status="UnknownError", thumbprint="", subject="", timestamped=False),
            row("windows/bin/6529-ai.exe"), row("windows/uninstaller/uninst-6.7.1-0123456789.e32")]
    case("programs signed with 6529's certificate, timestamped: accepted", authenticode_faults(good) == [])
    case("the thumbprint in lower case: accepted",
         authenticode_faults([row("a.exe", thumbprint=WINDOWS_THUMBPRINT.lower())]) == [])
    other = [row(r["path"], thumbprint="DE01DAAE82D04F466A576E178F6B07A839238953", subject="CN=Another Publisher")
             if r["path"] != "SHA256SUMS" else r for r in good]
    case("every program signed with one other valid certificate: refused",
         len(authenticode_faults(other)) == 2 and "not 6529 Collection LLC's" in authenticode_faults(other)[0])
    case("a program without a timestamp: refused", "no timestamp" in authenticode_faults([row("a.dll", timestamped=False)])[0])
    case("a program not signed: refused", "NotSigned" in authenticode_faults([row("a.exe", status="NotSigned")])[0])
    case("a file that isn't a program: refused", "not a program file" in authenticode_faults(good + [row("windows/x.txt")])[-1])
    case("no program at all: refused", authenticode_faults(good[:1]) == ["no program file to check"])

    team = "ABCDE12345"
    ours = (f"{APPLE_SIGNER}{team})", team)
    origin = f"origin={ours[0]}"
    case("Gatekeeper accepts it, notarized, with 6529's identity: accepted",
         gatekeeper_fault(0, f"x.dmg: accepted\nsource=Notarized Developer ID\n{origin}\n", ours[0]) is None)
    case("Gatekeeper refuses it: refused",
         "refuses" in (gatekeeper_fault(3, "x.dmg: rejected\nsource=Unnotarized Developer ID\n", ours[0]) or ""))
    case("Gatekeeper accepts it as Developer ID, not notarized: refused",
         "not Notarized" in (gatekeeper_fault(0, f"x.dmg: accepted\nsource=Developer ID\n{origin}\n", ours[0]) or ""))
    case("Gatekeeper names another identity: refused",
         "not Developer ID" in (gatekeeper_fault(0, "accepted\nsource=Notarized Developer ID\n"
                                                    "origin=Developer ID Application: Someone Else (ZZZZZ99999)\n", ours[0]) or ""))
    cms = made_up_cms(*ours)
    _, s, e, _ = _ber(cms, 0, len(cms))
    # As codesign writes it: indefinite lengths outside, zeros after.
    indefinite = b"\x30\x80" + cms[s:e] + b"\0\0" + b"\0" * 32
    with tempfile.TemporaryDirectory() as tmp:
        image = Path(tmp) / "image.dmg"

        def looks(signer, ticket=True):
            image.write_bytes(made_up_disk_image(b"x" * 100, ticket, signer))
            return disk_image_signer(image)

        def checked(not_notarized=False):
            try:
                with contextlib.redirect_stdout(io.StringIO()) as out:
                    cmd_check_signed(argparse.Namespace(windows=None, dmg=str(image), not_notarized=not_notarized))
                return out.getvalue()
            except SystemExit as e:
                return f"refused: {e.code}"

        case("a disk image signed by 6529's Developer ID: read", looks(ours) == (ours[0], None))
        case("its signature with indefinite lengths, as codesign writes it: read", looks(indefinite) == (ours[0], None))
        case("signed by another Developer ID: refused",
             "not 6529's" in looks((f"Developer ID Application: Someone Else ({team})", team))[1])
        case("a team that differs from its OU: refused", "not 6529's" in looks((ours[0], "ZZZZZ99999"))[1])
        case("no CMS signature: refused", "no CMS signature" in looks(None)[1])
        if sys.platform != "darwin":
            looks(ours)
            case("check-signed --dmg here: the identity and the ticket, Gatekeeper not run",
                 checked().startswith("checked here: signed by " + ours[0]) and "Gatekeeper not run here" in checked())
        looks(ours, ticket=False)
        case("check-signed --dmg with no ticket: refused", "no stapled" in checked())
        case("check-signed --dmg --not-notarized with no ticket: accepted, said",
             "not notarized (NOTARIZE=false)" in checked(not_notarized=True))
    return failed


def cmd_self_test(a):
    failed = 0
    for i, (public, message, signature) in enumerate(SELF_TEST, 1):
        pub = read_public_key(a.key) if public is None else bytes.fromhex(public)
        sig = bytes.fromhex(signature)
        cases = [("as signed", message, sig, True)]
        if message:
            cases.append(("one bit of the message changed", bytes([message[0] ^ 1]) + message[1:], sig, False))
        cases += [
            ("one bit of R changed", message, bytes([sig[0] ^ 1]) + sig[1:], False),
            ("one bit of S changed", message, sig[:32] + bytes([sig[32] ^ 1]) + sig[33:], False),
            ("S plus the group order", message, sig[:32] + (int.from_bytes(sig[32:], "little") + _L).to_bytes(32, "little"),
             False),
        ]
        for what, m, s, want in cases:
            got = ed25519_verify(pub, m, s)
            ok = got == want
            failed += not ok
            print(f"{'ok' if ok else 'FAILED'}  Ed25519 vector {i}, {what}: {'accepted' if got else 'refused'}")
    failed += self_test_list()
    failed += self_test_manifest()
    failed += self_test_signed()
    failed += self_test_guest()
    failed += self_test_deps()
    if failed:
        die(f"{failed} self-test case(s) failed")
    print(f"every case passed; Ed25519 vector 3 checked the key in {Path(a.key).name}")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("config")
    c.add_argument("--target", choices=TARGETS, required=True)
    c.add_argument("--out", required=True)
    c = sub.add_parser("licenses")
    c.add_argument("--target", choices=TARGETS, required=True)
    c.add_argument("--source", help="another Cargo workspace to read, offline, such as OpenVMM's source")
    c.add_argument("--root", action="append", help="a program's crate in that workspace; repeat for more")
    c.add_argument("--out", required=True)
    c = sub.add_parser("deps")
    c.add_argument("--target", choices=TARGETS, required=True)
    c.add_argument("--stage", required=True)
    c = sub.add_parser("info")
    c.add_argument("--target", choices=TARGETS, required=True)
    c.add_argument("--stage", required=True)
    c.add_argument("--kubo", required=True)
    c.add_argument("--gvisor", default="", help="the gVisor release the Linux packages carry")
    c = sub.add_parser("manifest")
    c.add_argument("--dist", required=True)
    c.add_argument("--allow-dirty", action="store_true")
    c.add_argument("--allow-mixed", action="store_true")
    c.add_argument("--allow-test-feed", action="store_true",
                   help="packages of a test-feed build, for the end to end tests alone")
    c = sub.add_parser("bundle")
    c.add_argument("--kind", choices=("programs", "installer"), required=True)
    c.add_argument("--out", required=True)
    c.add_argument("--windows-src", help="the folder package-windows.sh layout writes")
    c.add_argument("--uninstaller", help="the folder holding Inno Setup's uninstaller")
    c.add_argument("--macos-dmg", help="the unsigned .dmg, its .build-info.json beside it")
    c.add_argument("--installer", help="the Windows installer, built around signed programs")
    c.add_argument("--allow-dirty", action="store_true")
    c = sub.add_parser("check-signed")
    g = c.add_mutually_exclusive_group(required=True)
    g.add_argument("--windows", help="a folder of files a Windows signing run returned, with its SHA256SUMS")
    g.add_argument("--dmg", help="a disk image a macOS signing run returned")
    c.add_argument("--not-notarized", action="store_true", help="a disk image signed with NOTARIZE=false, for tests")
    c = sub.add_parser("verify")
    c.add_argument("--dist", required=True)
    c.add_argument("--key", default=str(ED25519_KEY), help="the Ed25519 key of 0.1.0-rc.1 and rc.2, PEM")

    def keys(c):
        g = c.add_mutually_exclusive_group()
        g.add_argument("--test-key", action="store_true", help="the test secret [0x65; 32] in place of the release key")
        g.add_argument("--secret-file", help="a file holding a test key's secret, 64 hex digits, in place of the release key")

    c = sub.add_parser("feed")
    c.add_argument("--dist", required=True, help="the release folder: packages, manifest.json, SHA256SUMS, NOTES.md")
    c.add_argument("--notes", required=True, help="a file holding the summary: plain text, at most 1,000 characters")
    c.add_argument("--channel", required=True, help="the release's channel: test or stable")
    c.add_argument("--severity", choices=("normal", "urgent"))
    c.add_argument("--reason", help="why it is urgent, one line")
    c.add_argument("--previous", help="a folder holding the signed list now served, whose releases the new one keeps")
    c.add_argument("--import-ed25519", help="test lists only. A folder holding a list of the format 0.1.0-rc.2's site read, "
                   "with manifests/VERSION/manifest.json of each release")
    c.add_argument("--min-supported")
    c.add_argument("--deadline")
    c.add_argument("--deadline-reason")
    c.add_argument("--unsafe", action="append", help="VERSION=REASON, a version not to run")
    c.add_argument("--date", help="the release's date, YYYY-MM-DD; today in UTC unless given")
    c.add_argument("--out", help="the folder to write releases.json.next into; DIST/feed unless given")
    keys(c)
    c = sub.add_parser("resign")
    c.add_argument("--feed", required=True)
    keys(c)
    c = sub.add_parser("withdraw")
    c.add_argument("--feed", required=True)
    c.add_argument("--version", required=True)
    c.add_argument("--unsafe", help="list it unsafe with this reason in place of leaving it out")
    keys(c)
    c = sub.add_parser("sign-feed")
    c.add_argument("--feed", required=True, help="the folder holding releases.json.next")
    c.add_argument("--expect-sha256", help="the SHA-256 of releases.json.next that feed printed")
    c.add_argument("--pq-secret-file", help="with --test-key or --secret-file: a test ML-DSA-87 key, PEM, that "
                   "co-signs the list; required with --secret-file, where it must be the test key from the seed "
                   "[0x65; 32]")
    keys(c)
    c = sub.add_parser("verify-feed")
    c.add_argument("--feed", required=True, help="the folder holding releases.json and releases.json.sig")
    c.add_argument("--files", help="a folder of downloaded files to check against the list")
    c.add_argument("--version", help="the release whose files --files holds; the newest unless given")
    keys(c)
    c = sub.add_parser("feed-bundle")
    c.add_argument("--feed", required=True)
    keys(c)
    c = sub.add_parser("publish")
    c.add_argument("--feed", required=True, help="the folder holding releases.bundle.json")
    c.add_argument("--bucket", required=True)
    c.add_argument("--profile", required=True)
    c.add_argument("--key", default=BUNDLE_KEY)
    c.add_argument("--served-url", default=SERVED_URL)
    c.add_argument("--first", action="store_true", help="the first list, into a bucket that holds none")
    c.add_argument("--dry-run", action="store_true")
    keys(c)
    c = sub.add_parser("served")
    c.add_argument("--feed", required=True)
    c.add_argument("--url", default=SERVED_URL)
    keys(c)
    c = sub.add_parser("guest-check")
    c.add_argument("--dir", required=True, help="the folder deploy/guest/source.sh made")
    c.add_argument("--pins", default=str(GUEST_TSV))
    c = sub.add_parser("guest-served")
    c.add_argument("--gateway", action="append", required=True, help="an IPFS gateway's HTTPS base URL; repeat for more")
    c.add_argument("--pins", default=str(GUEST_TSV))
    c = sub.add_parser("self-test")
    c.add_argument("--key", default=str(ED25519_KEY), help="the Ed25519 key of 0.1.0-rc.1 and rc.2, PEM")
    a = p.parse_args()
    {"config": cmd_config, "licenses": cmd_licenses, "deps": cmd_deps, "info": cmd_info,
     "manifest": cmd_manifest, "bundle": cmd_bundle, "check-signed": cmd_check_signed, "verify": cmd_verify,
     "feed": cmd_feed, "resign": cmd_resign, "withdraw": cmd_withdraw, "sign-feed": cmd_sign_feed, "verify-feed": cmd_verify_feed,
     "feed-bundle": cmd_feed_bundle, "publish": cmd_publish, "served": cmd_served,
     "guest-check": cmd_guest_check, "guest-served": cmd_guest_served, "self-test": cmd_self_test}[a.cmd](a)


if __name__ == "__main__":
    main()
