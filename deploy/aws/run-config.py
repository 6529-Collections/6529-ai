#!/usr/bin/env python3
"""Writes the config an instance runs: a committed config from deploy/aws/
with the values given at launch filled in, so none of them is committed.

    run-config.py CONFIG OUT

It reads these environment variables, each optional:

  PROVIDERS          the providers to use, space-separated contact
                     multiaddrs, each with /p2p/<peer ID> or without;
                     [network] providers, one entry for each
  NETWORK_NAME       the network's name; [network] name
  ANNOUNCE           the addresses others reach this computer at,
                     space-separated multiaddrs; [network] announce
  REGISTRY_INDEX     the registry index's CID; [registry] index
  REGISTRY_GATEWAYS  IPFS gateways, space-separated base URLs
  REGISTRY_PEERS     multiaddrs Kubo dials before it fetches
  REGISTRY_SERVE     registry models to serve, space-separated names; each
                     becomes a [[serve]] entry

Every value is checked against the form it must have before it goes into
the file, so a value can't add TOML of its own. OUT goes beside CONFIG,
since the config's relative paths are read from its folder. The service
checks the rest when it starts. Python 3.9 runs it, as macOS ships.
"""

import os
import re
import sys

MULTIADDR = re.compile(r"^/[A-Za-z0-9./:_-]{1,250}$")
PEER_ADDR = re.compile(r"^/[A-Za-z0-9./:_-]{1,200}/p2p/[1-9A-HJ-NP-Za-km-z]{30,80}$")
CONTACT = re.compile(r"^/[A-Za-z0-9./:_-]{1,200}(/p2p/[1-9A-HJ-NP-Za-km-z]{30,80})?$")
NETWORK_NAME = re.compile(r"^[a-z0-9.-]{1,64}$")
CID = re.compile(r"^b[a-z2-7]{20,120}$")
GATEWAY = re.compile(r"^https?://[A-Za-z0-9.:\[\]-]{1,253}/?$")
MODEL = re.compile(r"^[A-Za-z0-9._:@-]{1,128}$")


def values(name, form):
    """The space-separated values of an environment variable, each checked."""
    out = os.environ.get(name, "").split()
    for v in out:
        if not form.match(v):
            sys.exit(f"run-config.py: {name}: {v!r} is not of the form this value takes")
    return out


def toml_list(items):
    return "[" + ", ".join(f'"{i}"' for i in items) + "]"


def table_span(lines, header):
    """The index of a table's header line and of the line after its last."""
    start = next((i for i, l in enumerate(lines) if l.strip() == header), None)
    if start is None:
        return None, None
    end = next((i for i in range(start + 1, len(lines)) if lines[i].lstrip().startswith("[")), len(lines))
    return start, end


def set_keys(lines, header, keys, drop=()):
    """Sets `keys` in a table, dropping the lines that set them already,
    and those that set the keys in `drop`."""
    start, end = table_span(lines, header)
    names = set(keys) | set(drop)
    kept = [l for l in lines[start + 1:end] if l.split("=", 1)[0].strip() not in names]
    new = [f"{k} = {v}" for k, v in keys.items()]
    return lines[:start + 1] + new + kept + lines[end:]


def self_test():
    """Writes the run config of every config in this folder with sample
    values, and reads each back with Python's TOML reader (3.11 or later)."""
    import tempfile
    import tomllib

    here = os.path.dirname(os.path.abspath(__file__))
    peer = "12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy"
    sample = {
        "PROVIDERS": f"/ip4/198.51.100.7/tcp/4529/p2p/{peer} /ip4/198.51.100.8/udp/4529/quic-v1",
        "ANNOUNCE": "/ip4/203.0.113.9/tcp/4529 /ip4/203.0.113.9/udp/4529/quic-v1",
        "NETWORK_NAME": "6529-ai-self-test",
        "REGISTRY_INDEX": "bafkreidj344xboja6w2dkcolnxq3e73x4oijelfg4rsfunv5kbb7k6iqnq",
        "REGISTRY_GATEWAYS": "https://ipfs.io/",
        "REGISTRY_SERVE": "qwen3-4b-gguf whisper-ggml",
    }
    os.environ.update(sample)
    checked = 0
    for name in sorted(os.listdir(here)):
        if not name.endswith(".toml") or name.endswith(".run.toml") or "catalog" in name:
            continue
        with open(os.path.join(here, name), "rb") as f:
            if not tomllib.load(f).get("network", {}).get("enabled"):
                continue
        with tempfile.TemporaryDirectory() as tmp:
            out = os.path.join(tmp, "out.toml")
            sys.argv = ["run-config.py", os.path.join(here, name), out]
            main()
            with open(out, "rb") as f:
                c = tomllib.load(f)
        n = c["network"]
        assert n["providers"] == sample["PROVIDERS"].split(), name
        assert n["announce"] == sample["ANNOUNCE"].split() and n["name"] == "6529-ai-self-test", name
        assert c["registry"]["index"] == sample["REGISTRY_INDEX"] and c["registry"]["gateways"] == ["https://ipfs.io"]
        served = [s["model"] for s in c["serve"]]
        assert served[-2:] == ["qwen3-4b-gguf", "whisper-ggml"], (name, served)
        checked += 1
    for bad in ["198.51.100.7:4529", '/ip4/1"]\nx = [', ""]:
        os.environ["PROVIDERS"] = bad + " "
        try:
            values("PROVIDERS", CONTACT)
            assert bad == "", f"accepted {bad!r}"
        except SystemExit:
            assert bad != ""
    print(f"run-config.py: {checked} configs written and read back")


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    src, out = sys.argv[1], sys.argv[2]
    lines = open(src, encoding="utf-8").read().splitlines()
    network = {}
    providers = values("PROVIDERS", CONTACT)
    if providers:
        network["providers"] = toml_list(providers)
    announce = values("ANNOUNCE", MULTIADDR)
    if announce:
        network["announce"] = toml_list(announce)
    name = values("NETWORK_NAME", NETWORK_NAME)
    if name:
        network["name"] = f'"{name[0]}"'
    if network:
        if table_span(lines, "[network]")[0] is None:
            sys.exit(f"run-config.py: {src} has no [network] table for {', '.join(network)}")
        lines = set_keys(lines, "[network]", network)

    registry = {}
    index = values("REGISTRY_INDEX", CID)
    if index:
        registry["index"] = f'"{index[0]}"'
    gateways = values("REGISTRY_GATEWAYS", GATEWAY)
    if gateways:
        registry["gateways"] = toml_list(g.rstrip("/") for g in gateways)
    peers = values("REGISTRY_PEERS", PEER_ADDR)
    if peers:
        registry["peers"] = toml_list(peers)
    if registry:
        if table_span(lines, "[registry]")[0] is None:
            lines += ["", "# From the launch-time variables.", "[registry]"]
        # The index's CID takes the place of a file that holds it.
        lines = set_keys(lines, "[registry]", registry, drop=["index_file"] if "index" in registry else [])

    serve = values("REGISTRY_SERVE", MODEL)
    if serve and table_span(lines, "[registry]")[0] is None:
        sys.exit("run-config.py: REGISTRY_SERVE needs REGISTRY_INDEX, or a [registry] in the config")
    for model in serve:
        if any(re.match(rf'^\s*model\s*=\s*"{re.escape(model)}"\s*$', l) for l in lines):
            continue
        lines += ["", "[[serve]]", f'model = "{model}"']

    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    told = [k for k in ("providers", "announce", "name") if k in network] + list(registry) + (["serve"] if serve else [])
    print(f"run-config.py: wrote {out}" + (f", with {', '.join(told)} from the launch" if told else ""))


if __name__ == "__main__":
    main()
