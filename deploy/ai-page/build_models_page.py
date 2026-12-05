"""Builds the data for 6529.io/ai/models from the 6529 AI interim registry.

Two steps, each run with `python -I`:

    python -I build_models_page.py fetch --repo PATH --ref main --cache DIR [--curated curated.json]
    python -I build_models_page.py build --repo PATH --ref main --cache DIR --curated curated.json --out DIR

`fetch` reads every registry entry's metadata from the repository with
`git show`, and saves from Hugging Face, for each model folder's source
repository at its pinned revision, the model's API record, README.md and
config.json. It follows `base_model` in each card up to three steps and
saves those cards too, at the revision Hugging Face names for them that
day. With --curated it also saves each repository and revision that
curated.json cites and the cache lacks. It downloads no weights.
Everything it saves is untrusted data: the build reads it as text and runs
nothing from it.

`build` joins the registry (index, manifests, metadata, left-out.tsv) with
curated.json, the hand-written part: names, sections, descriptions,
parameters, context lengths, benchmarks and the speeds 6529 measured. It
writes models.json, sections.json and README.md, and prints each problem
it finds, such as a benchmark score that does not appear in the cached
file it cites, or a registry folder that curated.json does not describe.
"""

import argparse
import base64
import concurrent.futures
import hashlib
import datetime
import json
import os
import re
import subprocess
import sys
import tomllib
import urllib.error
import urllib.parse
import urllib.request

HF = "https://huggingface.co"
USER_AGENT = "6529-ai-models-page/1 (metadata only)"

# The engines the service starts for a registry entry on every system
# (crates/ai-models/src/registry.rs, engine_of). MLX runs in the Mac app
# alone, so its entries count as not running today, with the reason.
SERVICE_ENGINES = ("llama.cpp", "whisper.cpp", "stable-diffusion.cpp")
ENGINE_NAMES = {"pytorch": "PyTorch", "mlx": "MLX", "vllm": "vLLM", "sglang": "SGLang"}
# registry.rs's ENGINE_ABORTS: models the pinned engine stops on as it
# starts them, with the page's words for why.
ENGINE_ABORTS = {
    "nemotron-3-nano-omni-30b": "Its engine, llama.cpp b12110, stops with an error while it sets up the model's image and audio encoder, so it can't start in this release.",
}
OUTPUT_WORDS = {"relevance-score": "relevance scores", "embedding": "embeddings", "3d-object": "3D objects",
                "robot-actions": "robot actions"}

# The page's fit estimate (crates/ai-web/static/first-run.js, fitBudget):
# a model's files may take 85% of GPU memory, or of the GPU's share of a
# Mac's unified memory; the rest holds the context. Without a GPU the
# start list stops at 5.5 GB or half the memory, whichever is less.
GPU_SHARE = 0.85
CPU_MODEL_BYTES = 5.5e9

ROUTE_WORDS = {
    "chat": "Chat",
    "chat+vision": "Chat, and questions about images",
    "embeddings": "Embeddings",
    "images": "Images from a prompt",
    "speech to text": "Speech to text",
}
SRC = re.compile(r"^https://huggingface\.co/([\w.-]+/[\w.-]+)/blob/([0-9a-f]{40})/(README\.md|config\.json)$")


# ---------------------------------------------------------------- registry


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True).stdout


def git_text(repo, ref, path):
    return git(repo, "show", f"{ref}:{path}").decode("utf-8")


def list_paths(repo, ref, folder):
    out = git(repo, "ls-tree", "-r", "--name-only", ref, folder).decode("utf-8")
    return [p for p in out.splitlines() if p]


def comments(text):
    """The metadata file's own comments, without the build's boilerplate."""
    skip = (
        "What pins/ipfs.tsv lacks",
        "joins the two into",
        "6529 made this entry's",
        "beside them in the folder",
        "[conversion] names the inputs",
        "convert-h5-to-ggml.py also reads",
        "deploy/ipfs/convert/make-mel-filters.py",
        "ggml-model.bin, which convert.py",
    )
    lines = [ln[1:].strip() for ln in text.splitlines() if ln.startswith("#")]
    return " ".join(ln for ln in lines if ln and not any(s in ln for s in skip)).strip()


def read_registry(repo, ref):
    index = json.loads(git_text(repo, ref, "pins/registry/index.json"))
    entries = {}
    for path in list_paths(repo, ref, "pins/registry/meta"):
        if not path.endswith(".toml"):
            continue
        name = path.rsplit("/", 1)[1][:-5]
        text = git_text(repo, ref, path)
        meta = tomllib.loads(text)
        entries[name] = {"meta": meta, "comment": comments(text), "folder": meta.get("folder", name)}
    for m in index["models"]:
        e = entries[m["name"]]
        e["index"] = m
        e["manifest"] = json.loads(git_text(repo, ref, f"pins/registry/manifests/{m['name']}.json"))
    missing = [n for n, e in entries.items() if "index" not in e]
    if missing:
        raise SystemExit(f"metadata without an index entry: {missing}")
    # A left-out row may keep its metadata file under left-out/, or none.
    kept = set(list_paths(repo, ref, "pins/registry/left-out"))
    left_out = []
    for line in git_text(repo, ref, "pins/registry/left-out.tsv").splitlines()[1:]:
        if line.strip():
            model, reason = line.split("\t", 1)
            path = f"pins/registry/left-out/{model}.toml"
            meta = tomllib.loads(git_text(repo, ref, path)) if path in kept else None
            left_out.append({"model": model, "reason": reason, "meta": meta})
    commit = git(repo, "rev-parse", ref).decode().strip()
    index_bytes = git(repo, "show", f"{ref}:pins/registry/index.json")
    index["_cid"] = raw_cid(index_bytes)
    return index, entries, left_out, commit


def raw_cid(data):
    """CIDv1 of a raw IPFS block with a SHA-256 multihash, in base32: the
    CID the registry build prints for the index."""
    digest = hashlib.sha256(data).digest()
    return "b" + base64.b32encode(bytes([0x01, 0x55, 0x12, 0x20]) + digest).decode().lower().rstrip("=")


def folders_of(entries):
    folders = {}
    for name in sorted(entries):
        folders.setdefault(entries[name]["folder"], []).append(name)
    return folders


# ---------------------------------------------------------------- fetch


def http_get(url):
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read(8 << 20)
    except urllib.error.HTTPError as e:
        return e.code, b""
    except (urllib.error.URLError, TimeoutError) as e:
        return 0, str(e).encode()


def cache_dir(cache, repo, rev):
    return os.path.join(cache, "hf", repo.replace("/", "__"), rev)


def fetch_repo(cache, repo, rev):
    """Saves the API record, README.md and config.json of repo at rev.
    rev "main" asks for the current revision and saves it under its sha."""
    status, body = http_get(f"{HF}/api/models/{repo}/revision/{urllib.parse.quote(rev, safe='')}")
    if status != 200:
        return {"repo": repo, "rev": rev, "error": f"API HTTP {status}"}
    api = json.loads(body)
    sha = api.get("sha") or rev
    d = cache_dir(cache, repo, sha)
    os.makedirs(d, exist_ok=True)
    for k in ("widgetData", "spaces"):
        api.pop(k, None)
    if isinstance(api.get("gguf"), dict):
        api["gguf"].pop("chat_template", None)
    with open(os.path.join(d, "api.json"), "w", encoding="utf-8") as f:
        json.dump(api, f, indent=1, ensure_ascii=False)
    names = {s.get("rfilename") for s in api.get("siblings", [])}
    got = {"repo": repo, "rev": sha, "files": []}
    for fname in ("README.md", "config.json"):
        if fname not in names:
            continue
        status, body = http_get(f"{HF}/{repo}/raw/{sha}/{fname}")
        if status == 200:
            with open(os.path.join(d, fname), "wb") as f:
                f.write(body)
            got["files"].append(fname)
    return got


def base_models(cache, repo, rev):
    try:
        with open(os.path.join(cache_dir(cache, repo, rev), "api.json"), encoding="utf-8") as f:
            api = json.load(f)
    except OSError:
        return []
    b = (api.get("cardData") or {}).get("base_model")
    if isinstance(b, str):
        b = [b]
    return [x for x in (b or []) if isinstance(x, str) and re.fullmatch(r"[\w.-]+/[\w.-]+", x)]


def cited(curated):
    """Every (repo, revision) curated.json cites."""
    out = set()

    def walk(x):
        if isinstance(x, dict):
            if isinstance(x.get("repo"), str) and isinstance(x.get("revision"), str):
                out.add((x["repo"], x["revision"]))
            for v in x.values():
                walk(v)
        elif isinstance(x, list):
            for v in x:
                walk(v)
        elif isinstance(x, str):
            m = SRC.match(x)
            if m:
                out.add((m.group(1), m.group(2)))

    walk(curated.get("models", {}))
    return out


def cmd_fetch(args):
    _, entries, left_out, commit = read_registry(args.repo, args.ref)
    pinned = set()
    for e in entries.values():
        s = e["meta"]["source"]
        pinned.add((s["repo"], s["revision"]))
    for lo in left_out:
        if lo["meta"]:
            s = lo["meta"]["source"]
            pinned.add((s["repo"], s["revision"]))
    log = []
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        log += list(pool.map(lambda k: fetch_repo(args.cache, *k), sorted(pinned)))
        seen = {r for r, _ in pinned}
        frontier = sorted(pinned)
        for _ in range(3):
            nxt = []
            for r, v in frontier:
                for b in base_models(args.cache, r, v):
                    if b not in seen:
                        seen.add(b)
                        nxt.append(b)
            got = list(pool.map(lambda b: fetch_repo(args.cache, b, "main"), nxt))
            log += got
            frontier = [(g["repo"], g["rev"]) for g in got if "error" not in g]
        if args.curated:
            with open(args.curated, encoding="utf-8") as f:
                want = cited(json.load(f))
            todo = sorted((r, v) for r, v in want if not os.path.isdir(cache_dir(args.cache, r, v)))
            log += list(pool.map(lambda k: fetch_repo(args.cache, *k), todo))
    with open(os.path.join(args.cache, "fetch-log.json"), "w", encoding="utf-8") as f:
        json.dump({"commit": commit, "fetched": datetime.date.today().isoformat(), "repos": log}, f, indent=1)
    errors = [g for g in log if "error" in g]
    print(f"{len(log)} repositories, {len(errors)} errors")
    for g in errors:
        print(f"  {g['repo']}@{g['rev']}: {g['error']}")


# ---------------------------------------------------------------- build


def route_of(inputs, outputs):
    """The API route the service serves a model on, or None
    (registry.rs, modality_of)."""
    if "embedding" in outputs:
        return "embeddings"
    if "image" in outputs:
        return "images"
    if "text" in outputs and "audio" in inputs and "text" not in inputs:
        return "speech to text"
    if "text" in outputs and "text" in inputs:
        return "chat"
    return None


def and_list(words):
    words = list(words)
    return words[0] if len(words) == 1 else ", ".join(words[:-1]) + " and " + words[-1]


def serving(ix):
    """(engine, route, why not), as IndexEntry::serving decides it."""
    if ix["name"] in ENGINE_ABORTS:
        return None, None, ENGINE_ABORTS[ix["name"]]
    engine = next((e for e in ix["engines"] if e in SERVICE_ENGINES), None)
    if engine is None:
        names = and_list(ENGINE_NAMES.get(e, e) for e in ix["engines"])
        if ix["engines"] == ["mlx"]:
            return None, None, ("Its engine, MLX, runs in the Mac app alone, on Apple silicon with macOS 14 or "
                                "later; the Windows and Linux apps refuse it.")
        return None, None, f"Its engine, {names}, is not in the app."
    route = route_of(ix["inputs"], ix["outputs"])
    if route is None:
        outs = [OUTPUT_WORDS.get(o, o) for o in ix["outputs"]]
        return engine, None, f"The app has no route for {and_list(outs) if outs else 'what it makes'}."
    return engine, route, None


def reads_images_in_app(entry):
    """The service gives a chat model the vision capability when a file
    has the engine role "vision" and the model reads images (registry.rs,
    to_catalog_entry)."""
    if "image" not in entry["index"]["inputs"]:
        return False
    for r in entry["manifest"]["runtime"]["engines"]:
        if r["engine"] in SERVICE_ENGINES and "vision" in r.get("fileRoles", {}).values():
            return True
    return False


def gb(n):
    return round(n / 1e9, 2)


def memory_gb(total_bytes):
    """The GPU or unified memory the page's fit estimate asks for, rounded
    up to 0.1 GB."""
    tenths = -(-total_bytes * 10 // int(GPU_SHARE * 1e9))
    return tenths / 10


def billions_text(b):
    if b is None:
        return None
    if b >= 1000:
        t = f"{b / 1000:.2f}".rstrip("0").rstrip(".")
        return f"{t}T"
    if b >= 1:
        t = f"{b:.1f}".rstrip("0").rstrip(".")
        return f"{t}B"
    m = b * 1000
    t = f"{m:.0f}" if m >= 10 else f"{m:.1f}".rstrip("0").rstrip(".")
    return f"{t}M"


def params_out(p):
    if not p:
        return None
    total, active = p.get("totalBillions"), p.get("activeBillions")
    text = billions_text(total)
    if active is not None:
        text = f"{text} total, {billions_text(active)} active"
    return {"totalBillions": total, "activeBillions": active, "text": text, "source": p.get("source")}


def context_out(c):
    if not c:
        return None
    t = c["tokens"]
    out = {"tokens": t, "text": f"{t:,} tokens", "source": c.get("source")}
    if c.get("note"):
        out["note"] = c["note"]
    return out


def license_of(lic, meta_license):
    c = lic["conditions"]
    out = {
        "name": lic.get("name") or lic.get("spdx"),
        "spdx": lic.get("spdx"),
        "class": lic["class"],
        "summary": c["summary"],
        "url": meta_license.get("url"),
    }
    if c.get("limits"):
        out["limits"] = c["limits"]
    if c.get("territories"):
        out["territoriesExcluded"] = c["territories"]["excluded"]
        out["territoriesApplyTo"] = c["territories"]["appliesTo"]
    if c.get("display"):
        out["display"] = c["display"]
    return out


def read_cached(cache, repo, rev, fname):
    try:
        with open(os.path.join(cache_dir(cache, repo, rev), fname), encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def score_found(text, score):
    s = re.sub(r"[^\d.]", "", str(score))
    return bool(s) and re.search(r"(?<![\d.])" + re.escape(s) + r"(?![\d])", text) is not None


def hf_url(repo, rev=None):
    return f"{HF}/{repo}/tree/{rev}" if rev else f"{HF}/{repo}"


def today_note(folder, rec, curated_note):
    if curated_note:
        return curated_note
    v = [x for x in rec["variants"] if x["runsToday"]]
    if not v:
        return None
    if v[0]["route"] == "chat" and "audio" in rec["inputs"]:
        if rec["section"] == "speech-to-text":
            return ("The app serves it on its chat route. The chat page has no audio input, and the Speech "
                    "screen lists whisper.cpp models, so the page can't transcribe with it today.")
        return "The chat page has no audio input, so the page can't use this model's audio input today."
    return None


def cmd_build(args):
    index, entries, left_out, commit = read_registry(args.repo, args.ref)
    with open(args.curated, encoding="utf-8") as f:
        curated = json.load(f)
    sections = [dict(s) for s in curated["sections"]]
    section_ids = [s["id"] for s in sections]
    cur_models = curated["models"]
    measured = curated.get("measured", {})
    problems = []
    models = []
    folders = folders_of(entries)
    for f in cur_models:
        if f not in folders:
            problems.append(f"{f}: in curated.json but not a registry folder")
    for folder, names in sorted(folders.items()):
        c = cur_models.get(folder)
        if c is None:
            problems.append(f"{folder}: not in curated.json; listed with registry facts only")
            c = {}
        first = entries[names[0]]
        meta = first["meta"]
        src = meta["source"]
        variants = []
        for n in names:
            e = entries[n]
            ix = e["index"]
            engine, route, why = serving(ix)
            can = None
            if route == "chat" and reads_images_in_app(e):
                can = ROUTE_WORDS["chat+vision"]
            elif route:
                can = ROUTE_WORDS[route]
            v = {
                "entry": n,
                "part": (c.get("parts") or {}).get(n),
                "format": e["meta"]["format"],
                "quantization": e["meta"].get("quantization"),
                "engine": ix["engines"][0],
                "sizeGB": gb(ix["totalBytes"]),
                "bytes": ix["totalBytes"],
                "memoryGB": memory_gb(ix["totalBytes"]),
                "withinCpuLimit": ix["totalBytes"] <= CPU_MODEL_BYTES,
                "runsToday": route is not None,
                "route": route,
                "todayCan": can,
                "whyNot": why,
                "inputs": ix["inputs"],
                "outputs": ix["outputs"],
                "licenseClass": ix["licenseClass"],
                "manifestCid": ix["manifestCid"],
                "filesCid": ix["filesCid"],
            }
            if not v["part"]:
                del v["part"]
            variants.append(v)
        variants.sort(key=lambda v: (not v["runsToday"], v["bytes"]))
        runnable = [v for v in variants if v["runsToday"]]
        cm = " ".join(sorted({entries[n]["comment"] for n in names if entries[n]["comment"]}))
        refusal = None
        if cm.startswith("A refusal-removed model") or "A refusal-removed model" in cm:
            rr = c.get("refusalsRemoved") or {}
            refusal = {
                "madeFrom": rr.get("madeFrom"),
                "note": rr.get("note") or "Its refusals were removed, so it answers requests the original declines.",
            }
            if not rr.get("madeFrom"):
                problems.append(f"{folder}: refusal-removed, but curated.json names no model it was made from")
        elif c.get("refusalsRemoved"):
            problems.append(f"{folder}: curated.json marks it refusal-removed, but its metadata comment doesn't")
        section = c.get("section")
        if section not in section_ids:
            problems.append(f"{folder}: section {section!r} is not one of the sections")
        benches = []
        for b in c.get("benchmarks") or []:
            m = SRC.match(b.get("source") or "")
            if not m:
                problems.append(f"{folder}: {b.get('name')}: source is not a pinned Hugging Face file")
            else:
                text = read_cached(args.cache, m.group(1), m.group(2), m.group(3))
                if text is None:
                    problems.append(f"{folder}: {b['name']}: {m.group(1)}@{m.group(2)} is not cached")
                elif not score_found(text, b["score"]):
                    problems.append(f"{folder}: {b['name']} {b['score']} not found in {m.group(1)}@{m.group(2)}")
            out = {k: b.get(k) for k in ("name", "score", "unit", "lowerIsBetter", "source", "note")}
            out["lowerIsBetter"] = bool(out["lowerIsBetter"])
            benches.append(out)
        if len(benches) > 5:
            problems.append(f"{folder}: {len(benches)} benchmarks, more than five")
        orig = c.get("original")
        if orig:
            orig = {"repo": orig["repo"], "revision": orig.get("revision"), "relation": orig.get("relation"),
                    "url": hf_url(orig["repo"], orig.get("revision"))}
        rec = {
            "id": folder,
            "name": c.get("name") or meta["name"],
            "publisher": c.get("publisher") or meta.get("publisher") or src["repo"].split("/")[0],
            "publisherOrg": c.get("publisherOrg"),
            "packagedBy": c.get("packagedBy"),
            "section": section,
            "summary": c.get("summary"),
            "parameters": params_out(c.get("parameters")),
            "contextLength": context_out(c.get("contextLength")),
            "inputs": sorted({i for n in names for i in entries[n]["index"]["inputs"]},
                             key=["text", "image", "audio", "video"].index),
            "outputs": sorted({o for n in names for o in entries[n]["index"]["outputs"]}),
            "license": license_of(first["manifest"]["license"], meta["license"]),
            "source": {"repo": src["repo"], "revision": src["revision"], "url": hf_url(src["repo"], src["revision"])},
            "original": orig,
            "refusalsRemoved": refusal,
            "runsToday": bool(runnable),
            "today": None,
            "variants": variants,
            "benchmarks": benches,
            "measured": measured.get(folder, []),
        }
        cans = []
        for v in runnable:
            if v["todayCan"] not in cans:
                cans.append(v["todayCan"])
        rec["today"] = {
            "runs": bool(runnable),
            "can": cans,
            "smallestRunnable": runnable[0]["entry"] if runnable else None,
            "memoryGB": runnable[0]["memoryGB"] if runnable else None,
            "whyNot": None if runnable else variants[0]["whyNot"],
            "note": today_note(folder, rec, c.get("runsTodayNote")),
            "ranIn6529Tests": bool(rec["measured"]),
        }
        models.append(rec)
    order = {s: i for i, s in enumerate(section_ids)}
    models.sort(key=lambda m: (order.get(m["section"], 99), not m["runsToday"], m["variants"][0]["bytes"], m["name"].lower()))
    for s in sections:
        ms = [m for m in models if m["section"] == s["id"]]
        s["models"] = len(ms)
        s["modelsRunnableToday"] = sum(1 for m in ms if m["runsToday"])
        if "{memRange}" in s["line"]:
            mems = [m["today"]["memoryGB"] for m in ms if m["today"]["memoryGB"] is not None]
            if mems:
                lo, hi = min(mems), max(mems)
                s["line"] = s["line"].replace("{memRange}", f"{lo:g} to {hi:,.0f} GB" if hi >= 100 else f"{lo:g} to {hi:g} GB")
        if not ms:
            problems.append(f"section {s['id']} holds no model")
    # Folders that left-out.tsv keeps out of the index. They are registry
    # bookkeeping, not models for the page: each row's reason says why.
    kept_out = [{"id": x["model"], "reason": x["reason"]} for x in left_out]
    if curated.get("indexCid") and curated["indexCid"] != index["_cid"]:
        problems.append(f"curated.json names index {curated['indexCid']}, and the repository's index is {index['_cid']}")
    n_run = sum(1 for e in entries.values() if serving(e["index"])[1])
    out = {
        "schema": "6529.io.ai-models.v1",
        "registry": {
            "repository": "6529-ai",
            "ref": args.ref,
            "commit": commit,
            "indexCid": index["_cid"],
            "keptOut": kept_out,
            "entries": len(entries),
            "models": len(models),
            "entriesRunnableToday": n_run,
            "modelsRunnableToday": sum(1 for m in models if m["runsToday"]),
            "modelsWithBenchmarks": sum(1 for m in models if m["benchmarks"]),
            "refusalRemovedModels": sum(1 for m in models if m["refusalsRemoved"]),
        },
        "runsToday": curated["runsToday"],
        "memoryEstimate": curated["memoryEstimate"],
        "models": models,
    }
    os.makedirs(args.out, exist_ok=True)
    write_json(os.path.join(args.out, "models.json"), out)
    write_json(os.path.join(args.out, "sections.json"), {"schema": "6529.io.ai-model-sections.v1", "sections": sections})
    with open(os.path.join(args.out, "README.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write(readme(out, sections, curated, entries, args))
    r = out["registry"]
    print(f"{r['models']} models from {r['entries']} entries; {r['entriesRunnableToday']} entries and "
          f"{r['modelsRunnableToday']} models run today; {r['modelsWithBenchmarks']} models with benchmarks")
    for s in sections:
        print(f"  {s['id']}: {s['models']} models, {s['modelsRunnableToday']} run today")
    for p in problems:
        print("PROBLEM", p)


def write_json(path, data):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(data, f, indent=1, ensure_ascii=False)
        f.write("\n")


# ---------------------------------------------------------------- README


def readme(out, sections, curated, entries, args):
    r = out["registry"]
    models = out["models"]
    by_engine = {}
    for e in entries.values():
        k = e["index"]["engines"][0]
        by_engine.setdefault(k, [0, 0])
        by_engine[k][0] += 1
        if serving(e["index"])[1]:
            by_engine[k][1] += 1
    no_route = {}
    for e in entries.values():
        eng, route, why = serving(e["index"])
        if eng and not route:
            for o in e["index"]["outputs"]:
                no_route[o] = no_route.get(o, 0) + 1
    sources = {}
    for m in models:
        for b in m["benchmarks"]:
            sources.setdefault(b["source"], []).append(m["id"])
    no_bench = [m["id"] for m in models if not m["benchmarks"]]
    no_params = [m["id"] for m in models if not m["parameters"]]
    measured = [m for m in models if m["measured"]]
    L = []
    w = L.append
    w("# Data for 6529.io/ai/models\n")
    w("This folder holds the data for a page that lists every model in the 6529 AI interim registry. "
      "For each model it gives what the model is, its license and files, and what the app can do with "
      "it today. It also gives how much memory each file needs and the benchmark scores the publisher "
      "reports. A page builder reads `models.json` and `sections.json`. Nothing here is a web page.\n")
    w("## Files\n")
    w("| File | Holds |")
    w("| --- | --- |")
    w("| `models.json` | One record per model folder, with its registry entries as `variants`, and the registry's own facts under `registry` |")
    w("| `sections.json` | The sections in page order, each with a title, one line and its model counts |")
    w("| `curated.json` | The hand-written input: names, sections, descriptions, parameters, context lengths, benchmarks, notes and the speeds 6529 measured |")
    w("| `build_models_page.py` | The script that fetches the model cards and builds the other files |")
    w("| `README.md` | This page, written by the script |\n")
    w("## Counts\n")
    w(f"The registry at commit `{r['commit'][:12]}` of the 6529-ai repository, index CID "
      f"`{r['indexCid']}`, has {r['entries']} entries in {r['models']} model folders. The app runs "
      f"{r['entriesRunnableToday']} of the entries, which belong to {r['modelsRunnableToday']} models. "
      f"{r['modelsWithBenchmarks']} models have at least one benchmark score from a publisher, and "
      f"{r['refusalRemovedModels']} had their refusals removed by whoever published them.\n")
    w("| Engine | Entries | Run today |")
    w("| --- | --- | --- |")
    for k, (n, run) in sorted(by_engine.items(), key=lambda kv: -kv[1][0]):
        w(f"| {k} | {n} | {run} |")
    w("")
    if no_route:
        w("Entries whose engine the app has but whose output no route serves: "
          + ", ".join(f"{o} {n}" for o, n in sorted(no_route.items(), key=lambda kv: -kv[1])) + ".\n")
    w("| Section | Models | Run today |")
    w("| --- | --- | --- |")
    for s in sections:
        w(f"| {s['title']} | {s['models']} | {s['modelsRunnableToday']} |")
    w("")
    w("## What runs today\n")
    w(curated["runsToday"]["text"] + " The rule is `IndexEntry::serving` in "
      "`crates/ai-models/src/registry.rs`, and the script applies the same rule to the index. "
      "`docs/models.md` says the same in words.\n")
    w("Each variant has `runsToday`, `route` and `todayCan`, or `whyNot` when the app can't run it. "
      "Each model has `today`: whether any variant runs, what the app does with it, the smallest "
      "variant that runs and its memory estimate. `today.note` adds what the engine and route don't "
      "say, such as a speech model that the app serves only on its chat route, whose page has no "
      "audio input.\n")
    w("Few of these models have run in 6529's own tests. `measured` lists the runs that "
      "`deploy/aws/README.md` records, with the machine and the speed where one was measured:\n")
    for m in measured:
        for x in m["measured"]:
            what = f"{x['tokensPerSecond']:g} tokens a second" if x.get("tokensPerSecond") else x.get("result") or "ran, no speed recorded"
            w(f"- `{m['id']}`: {what}, {x['machine']}, {x['date']}.")
    w("")
    w("The other models that run today are listed because their engine and route fit, and nobody at "
      "6529 has run them.\n")
    w("## Memory\n")
    w(curated["memoryEstimate"]["text"] + " The script uses the same rule: `memoryGB` is the entry's "
      "size divided by 0.85, rounded up to 0.1 GB, and `withinCpuLimit` says whether the entry is at "
      "most 5.5 GB.\n")
    w("## How the data was made\n")
    w("1. `fetch` read each entry's metadata from the repository with `git show`, and saved from "
      "Hugging Face, for each folder's source repository at its pinned revision, the API record, "
      "`README.md` and `config.json`. It followed `base_model` up to three steps, at the revision "
      "current on the day. It downloaded no weights.")
    w("2. The model cards were read for each folder's name, publisher, description, parameters, "
      "context length and benchmarks, and written to `curated.json`. Model cards are untrusted data: "
      "only facts were taken from them.")
    w("3. `build` joined `curated.json` with the registry's index, manifests and metadata, checked "
      "that each benchmark score appears in the cached file it cites, and wrote `models.json`, "
      "`sections.json` and this page.\n")
    w("To make the data again for a new registry, run both steps. `build` prints `PROBLEM` for each "
      "folder that `curated.json` doesn't describe, and lists it with the registry's facts alone.\n")
    w("```bash")
    w("python -I build_models_page.py fetch --repo PATH/6529-ai --ref main --cache CACHE --curated curated.json")
    w("python -I build_models_page.py build --repo PATH/6529-ai --ref main --cache CACHE --curated curated.json --out .")
    w("```\n")
    w("## Rules the data follows\n")
    w("- A benchmark is a number the model's publisher prints in its card at the cited revision, or "
      "that the original model's publisher prints for the original. Each one names its source file, "
      "and a note says when the number is the original's: a quantization or a refusal-removed "
      "version can score differently. No score is estimated, averaged, converted or rounded, so a few "
      "keep all the digits the card's metadata gives. A model keeps at most five.")
    w("- Parameters and context lengths are the publisher's own figures, from its card or its "
      "`config.json`, each with its source. A model whose card states none has `null`.")
    w("- The chat sections go by total parameters: under 10 billion, 10 to 40, 40 to 150, and over "
      "150. A general assistant that also reads images stays in chat. Every model is in one section.")
    w("- A refusal-removed model is the one whose registry metadata comment says so. Its record names "
      "the model it was made from. DeepHat and Foundation-Sec are pinned beside them, and are not "
      "refusal-removed.")
    w("- `publisher` is the organization that made the model, as its repository or card names it. For "
      "a fine-tune or a refusal-removed model, it is whoever owns that model's repository. `packagedBy` "
      "is a repository that only converts or repackages another publisher's model.\n")
    if r.get("keptOut"):
        w("## Kept out of the registry\n")
        w("`pins/registry/left-out.tsv` keeps these folders out of the index. Their files are on 6529's "
          "IPFS origin, and `models.json` lists them under `registry.keptOut` with the reason, as "
          "bookkeeping and not as models for the page:\n")
        for x in r["keptOut"]:
            w(f"- `{x['id']}`: {x['reason']}")
        w("")
    gaps = curated.get("gaps") or []
    w("## Gaps\n")
    for g in gaps:
        w(f"- `{g['id']}`: {g['text']}")
    if gaps:
        w("")
    w(f"No benchmark score ({len(no_bench)} models): " + ", ".join(f"`{x}`" for x in no_bench) + ".\n")
    w(f"No parameter count from the publisher ({len(no_params)} models): " + ", ".join(f"`{x}`" for x in no_params) + ".\n")
    w("## For the page builder\n")
    for t in curated.get("pageNotes") or []:
        w("- " + t.replace("{measuredModels}", str(len(measured))))
    w("")
    w("## Benchmark sources\n")
    w("Every benchmark in `models.json` comes from one of these files, each at the revision in its URL:\n")
    for url, ids in sorted(sources.items()):
        w(f"- {url} ({', '.join(sorted(set(ids)))})")
    w("")
    w("## Other sources\n")
    w("- The registry: `pins/registry/index.json`, `pins/registry/manifests/`, `pins/registry/meta/` "
      "and `pins/registry/left-out.tsv` in the 6529-ai repository.")
    w("- `pins/README.md` and `docs/models.md`, for what the registry holds and what the app serves.")
    w("- `deploy/aws/README.md`, for the runs and speeds 6529 measured.")
    w("- `crates/ai-models/src/registry.rs`, `crates/ai-api/src/registry_routes.rs`, "
      "`crates/ai-web/static/first-run.js`, `crates/ai-web/static/chat.js` and "
      "`crates/ai-probe/src/suggest.rs`, for the serving rule, the fit estimate and the chat page's inputs.")
    w("- Hugging Face model cards and `config.json` files, at the revisions in each record's `source`, "
      "`original` and benchmark URLs.")
    return "\n".join(L) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("fetch", "build"):
        p = sub.add_parser(name)
        p.add_argument("--repo", required=True, help="the 6529-ai repository")
        p.add_argument("--ref", default="main")
        p.add_argument("--cache", required=True, help="folder for the Hugging Face files")
        p.add_argument("--curated", required=(name == "build"))
        if name == "build":
            p.add_argument("--out", required=True)
    args = ap.parse_args()
    {"fetch": cmd_fetch, "build": cmd_build}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
