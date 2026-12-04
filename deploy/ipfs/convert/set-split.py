#!/usr/bin/env python3
"""Copies a GGUF file with its split keys set, so llama.cpp loads it as one
shard of a split model.

llama.cpp opens a split model at its first file, finds shard K by its
name, and refuses it unless its header says `split.no` K-1, a u16.
unsloth publishes DeepSeek V4.1 Flash's engram table in mainline ggml
types as a GGUF of its own, stamped split 0 of 1. This program writes
`--split-no` and `--split-count` over those two u16 values in place, so
the header keeps its length and every offset in the file stays where it
was. Every other byte is copied unchanged. GGUF 2 and 3, little-endian.

usage:
  set-split.py --split-no N --split-count N [--sha256 HEX] [--bytes N]
               [--connections N] [--part-mib N] [--original-to PATH]
               [--record PATH] SOURCE OUT
  set-split.py self-test

SOURCE is a file, "-" for standard input, or an https URL. A URL is read
in --connections range requests at once (8 unless set), --part-mib MiB
each (64 unless set), and needs --bytes. Each request that breaks resumes
where it stopped, up to 20 times, and the parts go out in order, so
memory holds at most twice --connections parts and nothing goes to disk.
OUT is a file, or "-" for standard output. --original-to also writes the
unchanged source there, such as a FIFO that a second `ipfs add` reads.
--record writes a JSON object with both files' SHA-256 and size, and
each key's old and new value and offset.

The SHA-256 and size of the source are known only once it has all
passed through, so OUT is complete before they are compared. Exit status:

  0  OUT is complete, and the source matched --sha256 and --bytes
  1  the source differs from --sha256 or --bytes: discard OUT
  2  a usage error, or the header has no usable split keys; OUT is empty
  3  the source could not be read, or OUT's reader stopped: OUT is cut short
"""

import argparse
import hashlib
import http.client
import http.server
import json
import os
import struct
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

SPLIT_NO = "split.no"
SPLIT_COUNT = "split.count"
GGUF_U16 = 2
GGUF_STRING = 8
GGUF_ARRAY = 9
FIXED_SIZE = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
# The limits of the service's own GGUF check (crates/ai-models/src/gguf.rs).
MAX_HEADER = 256 << 20
MAX_KEY = 1024
MAX_KEYS = 1 << 16
ATTEMPTS = 20
READ = 1 << 20
LOG_EVERY = 60
USER_AGENT = "6529-ai set-split.py"


class NeedMore(Exception):
    """The buffer ends inside the header's keys."""


class Refused(Exception):
    """The source is no GGUF whose split keys this program can set."""


class SourceFailed(Exception):
    """A range request failed every attempt, or the server gave another size."""


def log(msg):
    print(time.strftime("%H:%M:%S", time.gmtime()) + "  " + msg, file=sys.stderr, flush=True)


def split_keys(buf):
    """Reads the keys of the GGUF header at the start of buf, and returns
    {key: (offset, value)} for split.no and split.count, each a u16.
    Raises NeedMore when buf ends before the last key."""
    pos = 0

    def take(n):
        nonlocal pos
        if pos + n > len(buf):
            raise NeedMore
        pos += n
        return bytes(buf[pos - n:pos])

    def u32():
        return struct.unpack("<I", take(4))[0]

    def u64():
        return struct.unpack("<Q", take(8))[0]

    def skip(n):
        nonlocal pos
        if pos + n > len(buf):
            raise NeedMore
        pos += n

    def skip_string(what):
        n = u64()
        if n > MAX_HEADER:
            raise Refused(f"{what} claims {n} bytes, more than a header of {MAX_HEADER} bytes holds")
        skip(n)

    magic = take(4)
    if magic != b"GGUF":
        raise Refused(f"it starts with {magic!r}, not b'GGUF'; it is no GGUF file")
    version = u32()
    if version not in (2, 3):
        raise Refused(f"it is GGUF version {version}; this program reads versions 2 and 3, little-endian")
    u64()  # the tensor count
    n_keys = u64()
    if n_keys > MAX_KEYS:
        raise Refused(f"it claims {n_keys} keys, and the most this program takes is {MAX_KEYS}")
    found = {}
    for _ in range(n_keys):
        n = u64()
        if n > MAX_KEY:
            raise Refused(f"a key at byte {pos - 8} claims {n} bytes, and the most this program takes is {MAX_KEY}")
        key = take(n).decode("utf-8", "replace")
        vtype = u32()
        if key in (SPLIT_NO, SPLIT_COUNT):
            if vtype != GGUF_U16:
                raise Refused(f"{key} has GGUF type {vtype}, and llama.cpp reads it as type {GGUF_U16}, u16")
            if key in found:
                raise Refused(f"the key {key} appears twice, which llama.cpp refuses")
            found[key] = (pos, struct.unpack("<H", take(2))[0])
        elif vtype in FIXED_SIZE:
            skip(FIXED_SIZE[vtype])
        elif vtype == GGUF_STRING:
            skip_string(f"the value of {key}")
        elif vtype == GGUF_ARRAY:
            item, count = u32(), u64()
            if item in FIXED_SIZE:
                if count * FIXED_SIZE[item] > MAX_HEADER:
                    raise Refused(f"the array {key} claims {count} items, more than a header holds")
                skip(count * FIXED_SIZE[item])
            elif item == GGUF_STRING:
                for _ in range(count):
                    skip_string(f"a string in {key}")
            else:
                raise Refused(f"the array {key} has items of GGUF type {item}, which no GGUF version has")
        else:
            raise Refused(f"the key {key} has GGUF type {vtype}, which no GGUF version has")
    missing = [k for k in (SPLIT_NO, SPLIT_COUNT) if k not in found]
    if missing:
        raise Refused(f"its header has no {' or '.join(missing)}; this program sets values in place and adds no key")
    return found


def file_chunks(path):
    f = sys.stdin.buffer if path == "-" else open(path, "rb")
    try:
        while True:
            b = f.read(8 * READ)
            if not b:
                return
            yield b
    finally:
        if f is not sys.stdin.buffer:
            f.close()


def fetch_part(url, total, start, end, label):
    """Bytes start to end, inclusive, of url, resuming a broken request
    where it stopped."""
    data = bytearray()
    want = end - start + 1
    for attempt in range(1, ATTEMPTS + 1):
        at = start + len(data)
        try:
            req = urllib.request.Request(url, headers={"Range": f"bytes={at}-{end}", "User-Agent": USER_AGENT})
            with urllib.request.urlopen(req, timeout=60) as r:
                if r.status != 206:
                    raise OSError(f"HTTP {r.status} to a range request")
                got = r.headers.get("Content-Range", "")
                if not got.startswith(f"bytes {at}-{end}/"):
                    raise OSError(f"Content-Range {got!r}, and the request asked for bytes {at}-{end}")
                size = got.rsplit("/", 1)[1]
                if size != "*" and size != str(total):
                    raise SourceFailed(f"the server says the file has {size} bytes, and --bytes gives {total}")
                while len(data) < want:
                    b = r.read(min(READ, want - len(data)))
                    if not b:
                        break
                    data += b
            if len(data) == want:
                return bytes(data)
            raise OSError(f"the response ended {want - len(data)} bytes short")
        except (OSError, http.client.HTTPException) as e:
            if attempt == ATTEMPTS:
                raise SourceFailed(f"{label}: {e}; gave up after {ATTEMPTS} attempts") from e
            log(f"{label}: {e}; attempt {attempt + 1} of {ATTEMPTS} resumes at byte {start + len(data)}")
            time.sleep(min(60, 2 ** attempt))
    raise AssertionError("unreachable")


def url_chunks(url, total, connections, part):
    """The bytes of url in order, fetched in parts of `part` bytes by
    `connections` threads. At most 2 x connections parts wait in memory."""
    parts = (total + part - 1) // part
    window = 2 * connections
    cond = threading.Condition()
    ready = {}
    state = {"next": 0, "emitted": 0, "error": None}

    def worker():
        while True:
            with cond:
                while state["error"] is None and state["next"] < parts and state["next"] >= state["emitted"] + window:
                    cond.wait()
                if state["error"] is not None or state["next"] >= parts:
                    return
                k = state["next"]
                state["next"] += 1
            start = k * part
            end = min(total, start + part) - 1
            try:
                data = fetch_part(url, total, start, end, f"part {k + 1} of {parts}, bytes {start}-{end}")
            except Exception as e:  # noqa: BLE001 - any failure stops the whole copy
                with cond:
                    if state["error"] is None:
                        state["error"] = e
                    cond.notify_all()
                return
            with cond:
                ready[k] = data
                cond.notify_all()

    threads = [threading.Thread(target=worker, daemon=True) for _ in range(min(connections, parts))]
    for t in threads:
        t.start()
    try:
        for k in range(parts):
            with cond:
                while k not in ready and state["error"] is None:
                    cond.wait()
                if k not in ready:
                    raise state["error"]
                data = ready.pop(k)
                state["emitted"] = k + 1
                cond.notify_all()
            yield data
    finally:
        with cond:
            if state["error"] is None:
                state["error"] = SourceFailed("stopped")
            cond.notify_all()


def open_out(path):
    return sys.stdout.buffer if path == "-" else open(path, "wb")


def run(args):
    """Copies and patches; returns the exit status."""
    url = urllib.parse.urlsplit(args.source)
    if url.scheme in ("http", "https"):
        if url.scheme == "http" and url.hostname != "127.0.0.1":
            log(f"{args.source}: only https URLs are read, and plain http only from 127.0.0.1")
            return 2
        if args.bytes is None:
            log("a URL needs --bytes")
            return 2
        chunks = url_chunks(args.source, args.bytes, args.connections, args.part_mib << 20)
    else:
        chunks = file_chunks(args.source)

    total = args.bytes
    src_hash, out_hash = hashlib.sha256(), hashlib.sha256()
    done = 0
    head = bytearray()
    out = original = None
    started = last_log = time.monotonic()

    def emit(src, dst):
        nonlocal done, last_log
        src_hash.update(src)
        out_hash.update(dst)
        out.write(dst)
        if original:
            original.write(src)
        done += len(src)
        now = time.monotonic()
        if now - last_log >= LOG_EVERY:
            last_log = now
            rate = done / max(now - started, 1e-9)
            if total:
                log(f"{done / 1e9:.1f} GB of {total / 1e9:.1f} GB, {rate / 1e6:.0f} MB/s, "
                    f"about {(total - done) / rate / 60:.0f} minutes left")
            else:
                log(f"{done / 1e9:.1f} GB, {rate / 1e6:.0f} MB/s")

    try:
        found = None
        for chunk in chunks:
            head += chunk
            try:
                found = split_keys(head)
                break
            except NeedMore:
                if len(head) > MAX_HEADER:
                    raise Refused(f"its keys run past {MAX_HEADER} bytes, the most this program reads") from None
        if found is None:
            # The source ended inside its header: this raises NeedMore.
            split_keys(head)
        patched = bytearray(head)
        changes = {}
        for key, new in ((SPLIT_NO, args.split_no), (SPLIT_COUNT, args.split_count)):
            off, old = found[key]
            patched[off:off + 2] = struct.pack("<H", new)
            changes[key] = {"offset": off, "old": old, "new": new}
        log(
            f"{SPLIT_NO} {changes[SPLIT_NO]['old']} -> {args.split_no} at byte {changes[SPLIT_NO]['offset']}, "
            f"{SPLIT_COUNT} {changes[SPLIT_COUNT]['old']} -> {args.split_count} at byte {changes[SPLIT_COUNT]['offset']}"
        )
        out = open_out(args.out)
        original = open(args.original_to, "wb") if args.original_to else None
        emit(bytes(head), bytes(patched))
        for chunk in chunks:
            emit(chunk, chunk)
        out.flush()
        if original:
            original.flush()
    except NeedMore:
        log(f"{args.source}: it ends after {len(head)} bytes, inside its header")
        return 2
    except Refused as e:
        log(f"{args.source}: {e}")
        return 2
    except SourceFailed as e:
        log(f"{args.source}: cannot read it: {e}")
        return 3
    except BrokenPipeError:
        log("the program reading OUT or --original-to stopped")
        return 3
    finally:
        if hasattr(chunks, "close"):
            chunks.close()
        for f in (out, original):
            if f is not None and f is not sys.stdout.buffer:
                try:
                    f.close()
                except BrokenPipeError:
                    pass

    record = {
        "source": args.source,
        "source_sha256": src_hash.hexdigest(),
        "source_bytes": done,
        "sha256": out_hash.hexdigest(),
        "bytes": done,
        "keys": changes,
    }
    if args.record:
        with open(args.record, "w", encoding="utf-8") as f:
            json.dump(record, f, indent=1, sort_keys=True)
            f.write("\n")
    elapsed = time.monotonic() - started
    log(f"wrote {done} bytes in {elapsed / 60:.1f} minutes; source SHA-256 {record['source_sha256']}, "
        f"output SHA-256 {record['sha256']}")
    bad = []
    if args.sha256 and record["source_sha256"] != args.sha256.lower():
        bad.append(f"its SHA-256 is {record['source_sha256']}, and --sha256 gives {args.sha256}")
    if args.bytes is not None and done != args.bytes:
        bad.append(f"it has {done} bytes, and --bytes gives {args.bytes}")
    if bad:
        log(f"{args.source} differs from its pin: {'; '.join(bad)}. Discard the output.")
        return 1
    return 0


def parse(argv):
    p = argparse.ArgumentParser(prog="set-split.py", description="Sets a GGUF file's split.no and split.count.")
    p.add_argument("--split-no", type=int, required=True)
    p.add_argument("--split-count", type=int, required=True)
    p.add_argument("--sha256")
    p.add_argument("--bytes", type=int)
    p.add_argument("--connections", type=int, default=8)
    p.add_argument("--part-mib", type=int, default=64)
    p.add_argument("--original-to")
    p.add_argument("--record")
    p.add_argument("source")
    p.add_argument("out")
    a = p.parse_args(argv)
    if not (0 <= a.split_no < a.split_count <= 0xFFFF):
        p.error("--split-no must be from 0 to --split-count - 1, and --split-count at most 65535")
    if not (1 <= a.connections <= 64) or not (1 <= a.part_mib <= 1024):
        p.error("--connections must be from 1 to 64, and --part-mib from 1 to 1024")
    if a.sha256 is not None and (len(a.sha256) != 64 or any(c not in "0123456789abcdefABCDEF" for c in a.sha256)):
        p.error("--sha256 must be 64 hex digits")
    return a


def main(argv):
    if argv == ["self-test"]:
        return self_test()
    return run(parse(argv))


# The self-test: a small GGUF through each path, and a server that breaks
# a range request halfway.


def gguf(split_no_type=GGUF_U16, data_bytes=4096):
    def s(x):
        b = x.encode()
        return struct.pack("<Q", len(b)) + b

    no = struct.pack("<IH", GGUF_U16, 0) if split_no_type == GGUF_U16 else struct.pack("<II", split_no_type, 0)
    kv = [
        s("general.architecture") + struct.pack("<I", GGUF_STRING) + s("test"),
        s("tokenizer.ggml.tokens") + struct.pack("<IIQ", GGUF_ARRAY, GGUF_STRING, 2) + s("a") + s("bc"),
        s("tokenizer.ggml.scores") + struct.pack("<IIQ", GGUF_ARRAY, 6, 2) + struct.pack("<ff", 0.5, 1.5),
        s(SPLIT_NO) + no,
        s(SPLIT_COUNT) + struct.pack("<IH", GGUF_U16, 1),
        s("split.tensors.count") + struct.pack("<Ii", 5, 3),
    ]
    head = b"GGUF" + struct.pack("<IQQ", 3, 1, len(kv)) + b"".join(kv)
    head += s("t") + struct.pack("<IQIQ", 1, data_bytes, 24, 0)
    head += b"\0" * (-len(head) % 32)
    return head + bytes((i * 7) % 251 for i in range(data_bytes))


class RangeHandler(http.server.BaseHTTPRequestHandler):
    body = b""
    broken = set()

    def log_message(self, *a):
        pass

    def do_GET(self):
        start, end = (int(x) for x in self.headers["Range"].split("=")[1].split("-"))
        chunk = self.body[start:end + 1]
        self.send_response(206)
        self.send_header("Content-Range", f"bytes {start}-{end}/{len(self.body)}")
        self.send_header("Content-Length", str(len(chunk)))
        self.end_headers()
        if start not in self.broken and start % (1 << 20) == 0 and start // (1 << 20) == 2:
            # The first request for the third part stops halfway.
            self.broken.add(start)
            self.wfile.write(chunk[:len(chunk) // 2])
            self.wfile.flush()
            self.close_connection = True
            return
        self.wfile.write(chunk)


def self_test():
    global ATTEMPTS, LOG_EVERY
    ok = True

    def check(cond, what):
        nonlocal ok
        print(("ok    " if cond else "FAIL  ") + what)
        ok = ok and cond

    src = gguf()
    keys = split_keys(src)
    with tempfile.TemporaryDirectory() as d:
        inp, out, orig, rec = (os.path.join(d, n) for n in ("in.gguf", "out.gguf", "orig.gguf", "rec.json"))
        with open(inp, "wb") as f:
            f.write(src)
        sha = hashlib.sha256(src).hexdigest()
        base = ["--split-no", "7", "--split-count", "9"]
        status = main(base + ["--sha256", sha, "--bytes", str(len(src)), "--original-to", orig, "--record", rec,
                              inp, out])
        got = open(out, "rb").read()
        diff = [i for i in range(len(src)) if src[i] != got[i]]
        check(status == 0 and len(got) == len(src), "a file passes, and keeps its length")
        want = {keys[SPLIT_NO][0], keys[SPLIT_COUNT][0]}
        check(set(diff) <= want, "only the bytes of the two values change")
        check({k: v[1] for k, v in split_keys(got).items()} == {SPLIT_NO: 7, SPLIT_COUNT: 9}, "the header says 7 of 9")
        check(open(orig, "rb").read() == src, "--original-to gets the source unchanged")
        r = json.load(open(rec))
        check(r["source_sha256"] == sha and r["sha256"] == hashlib.sha256(got).hexdigest(), "the record's hashes")
        status = main(base + ["--sha256", "0" * 64, inp, out])
        check(status == 1 and open(out, "rb").read() == got, "a wrong --sha256 exits 1 with the output complete")
        check(main(base + ["--bytes", str(len(src) + 1), inp, out]) == 1, "a wrong --bytes exits 1")
        with open(inp, "wb") as f:
            f.write(gguf(split_no_type=4))
        os.remove(out)
        check(main(base + [inp, out]) == 2 and not os.path.exists(out), "split.no as a u32 is refused before OUT opens")
        with open(inp, "wb") as f:
            f.write(src[:40])
        check(main(base + [inp, out]) == 2, "a file cut short in its header is refused")

        big = gguf(data_bytes=5 * (1 << 20) + 123)
        RangeHandler.body = big
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), RangeHandler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_address[1]}/m.gguf"
        LOG_EVERY = 0
        sha = hashlib.sha256(big).hexdigest()
        status = main(base + ["--sha256", sha, "--bytes", str(len(big)), "--connections", "3", "--part-mib", "1",
                              "--original-to", orig, url, out])
        got = open(out, "rb").read()
        check(status == 0 and open(orig, "rb").read() == big, "a URL in 6 parts, one broken halfway, comes whole")
        diff = [i for i in range(len(big)) if big[i] != got[i]] if len(got) == len(big) else None
        check(diff is not None and set(diff) <= want, "the URL's copy differs only in the two values")
        ATTEMPTS = 2
        status = main(base + ["--bytes", str(len(big) + 1), "--connections", "2", "--part-mib", "1", url, out])
        check(status == 3, "a server that gives another size stops the copy, exit 3")
        server.shutdown()
    check(main(base + ["http://example.com/m.gguf", "-"]) == 2, "plain http is refused")
    print("self-test passed" if ok else "self-test FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:
        sys.exit(3)
