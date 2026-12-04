#!/usr/bin/env python3
"""Measures one served chat model through 6529-ai's own API: time to first
token and tokens a second, with 1, 8 and 32 streaming requests at once.

    bench-chat.py MODEL [CONCURRENCY ...]

It reads the URL and the owner token from $AI_6529_DATA/run/api.json
(/opt/6529-ai on the AWS setup). Each level sends four times as many
requests as it runs at once, each with a prompt of its own that starts
with its number, so a prefix cache can reuse only what the model's chat
template puts before it, and each asks for MAX_TOKENS tokens at
temperature 0. A prompt is about 500 tokens of text before the template
wraps it. Every request streams, with `stream_options.include_usage`, so
the engine's own token counts come back.

For each level it prints one JSON line: the requests, how many failed,
the time to first token (the first chunk with any text, reasoning
included) as median and 90th percentile, each request's tokens a second
after its first token, and the level's output tokens a second over its
whole run. Standard library only (Python 3.9 or later).
"""

import concurrent.futures
import http.client
import json
import os
import statistics
import sys
import time
import urllib.parse

MAX_TOKENS = 256
PER_SLOT = 4
TOPICS = [
    "how a lighthouse keeper's day changed when the lamps became automatic",
    "why bread rises, from the yeast to the oven",
    "the history of the printing press in Venice",
    "how a glacier carves a valley over ten thousand years",
    "what a harbour pilot does when a container ship comes in",
    "how bees decide where to build a new hive",
    "the engineering of a suspension bridge's cables",
    "how a violin maker chooses and seasons wood",
]


def prompt(i):
    topic = TOPICS[i % len(TOPICS)]
    filler = " ".join(f"Point {j} of request {i}: keep the account concrete and in order." for j in range(30))
    return f"Request {i}. Write a long, careful explanation of {topic}. {filler} Begin now."


def one(url, token, model, i):
    """One streamed request: (seconds to first token, seconds to the end,
    output tokens), or an error's text."""
    u = urllib.parse.urlsplit(url)
    body = json.dumps({
        "model": model,
        "messages": [{"role": "user", "content": prompt(i)}],
        "max_tokens": MAX_TOKENS,
        "temperature": 0,
        "stream": True,
        "stream_options": {"include_usage": True},
    })
    conn = http.client.HTTPConnection(u.hostname, u.port, timeout=600)
    start = time.monotonic()
    first = None
    tokens = None
    try:
        conn.request("POST", "/v1/chat/completions", body,
                     {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
        r = conn.getresponse()
        if r.status != 200:
            return f"HTTP {r.status}: {r.read()[:200]!r}"
        for raw in r:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                break
            chunk = json.loads(data)
            for choice in chunk.get("choices") or []:
                delta = choice.get("delta") or {}
                text = delta.get("content") or delta.get("reasoning_content") or delta.get("reasoning")
                if text and first is None:
                    first = time.monotonic() - start
            if chunk.get("usage"):
                tokens = chunk["usage"].get("completion_tokens")
        end = time.monotonic() - start
    except (OSError, ValueError, http.client.HTTPException) as e:
        return f"{type(e).__name__}: {e}"
    finally:
        conn.close()
    if first is None or not tokens:
        return "no text, or no usage, in the stream"
    return first, end, tokens


def pct(values, p):
    values = sorted(values)
    return values[min(len(values) - 1, int(round(p / 100 * (len(values) - 1))))]


def level(url, token, model, n, offset):
    count = n * PER_SLOT
    start = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(max_workers=n) as pool:
        results = list(pool.map(lambda i: one(url, token, model, offset + i), range(count)))
    wall = time.monotonic() - start
    ok = [r for r in results if isinstance(r, tuple)]
    errors = [r for r in results if not isinstance(r, tuple)]
    out = {"model": model, "concurrency": n, "requests": count, "failed": len(errors)}
    if ok:
        ttft = [r[0] for r in ok]
        speed = [(r[2] - 1) / (r[1] - r[0]) for r in ok if r[1] > r[0] and r[2] > 1]
        out.update({
            "ttft_median_s": round(statistics.median(ttft), 3),
            "ttft_p90_s": round(pct(ttft, 90), 3),
            "per_request_tokens_s": round(statistics.median(speed), 1) if speed else None,
            "output_tokens": sum(r[2] for r in ok),
            "wall_s": round(wall, 2),
            "total_tokens_s": round(sum(r[2] for r in ok) / wall, 1),
        })
    if errors:
        out["first_error"] = errors[0]
    return out


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    model = sys.argv[1]
    levels = [int(a) for a in sys.argv[2:]] or [1, 8, 32]
    data = os.environ.get("AI_6529_DATA", "/opt/6529-ai")
    with open(os.path.join(data, "run", "api.json"), encoding="utf-8") as f:
        api = json.load(f)
    url = api.get("url") or f"http://127.0.0.1:{api['port']}"
    # One request first, so the engine's first-request work isn't timed.
    warm = one(url, api["token"], model, 10_000)
    if not isinstance(warm, tuple):
        sys.exit(f"bench-chat.py: the warm-up request failed: {warm}")
    offset = 0
    for n in levels:
        print(json.dumps(level(url, api["token"], model, n, offset)), flush=True)
        offset += n * PER_SLOT


if __name__ == "__main__":
    main()
