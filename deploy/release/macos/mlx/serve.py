"""6529 AI's MLX engine: mlx-lm's HTTP server for one model, with the
checks the service needs in front of it.

The service starts it with the Python runtime in the app's engines/mlx:

    engines/mlx/bin/python3 -I -B engines/mlx/serve.py --model DIR \\
        --served-model-name ID --host 127.0.0.1 --port P --context N \\
        --parallel N --prompt-cache-bytes B [mlx-lm's flags of PASSED_FLAGS]

mlx-lm's server, as its own program, loads whatever a request names: the
"model", "adapters" and "draft_model" fields take a local path or a
Hugging Face repository, and a chat message's image may be an http(s)
URL, which the server fetches. Any process on the computer can reach a
loopback port. Here:

- every request but GET /health needs the key the service puts in
  MLX_API_KEY, as "Authorization: Bearer KEY";
- a request may name only the served model, and no adapter or draft
  model; the server loads nothing else at any request;
- an image must come inline, as a data: URL, so the engine fetches
  nothing;
- no browser origin gets CORS headers;
- GET /health answers 503 until the model is loaded;
- the requests served at once share --context tokens. Each one counts
  its prompt and the most tokens it may write; a request waits while
  the others leave too little, and one that alone needs more than the
  whole context is refused. mlx-lm pads the requests it serves together
  to the longest, so N requests hold N times the longest one's cache,
  and that product stays within --context. A request without
  max_tokens may write until the context is full, so it takes the whole
  context and runs alone. A request waits at most WAIT_SECONDS;
- a request's body may have MAX_BODY_BYTES at most;
- --prompt-cache-bytes, which the service sets from the fit check,
  bounds the caches mlx-lm keeps of earlier prompts, before each request;
- MLX keeps at most 512 MiB of freed buffers to use again;
- a request without its own sampling gets llama-server's defaults.

The checks run in this file; mlx-lm's own code does the rest. A model's
catalog or config entry can pass the mlx-lm flags PASSED_FLAGS names,
such as --chat-template-args, and no other: mlx-lm's argument parser
takes a unique prefix of a flag as the flag, so "--trust" would be
--trust-remote-code and "--ho" --host. The service's own flags come last
on mlx-lm's command line, where its parser takes the last value given.
"""

from __future__ import annotations

import hmac
import io
import json
import logging
import os
import sys
import threading

KEY_ENV = "MLX_API_KEY"
# The freed buffers MLX keeps to use again: 512 MiB.
FREED_BUFFERS_BYTES = 512 << 20
# The paths a request may take, besides GET /health.
POST_PATHS = ("/v1/chat/completions", "/v1/completions")
# The name mlx-lm gives the model of its --model flag.
DEFAULT_MODEL = "default_model"
# The largest request body: 32 MiB, room for a prompt of the longest
# context and an inline image.
MAX_BODY_BYTES = 32 << 20
# How long a request waits for room in the context: 10 minutes.
WAIT_SECONDS = 600
# The flags the service gives this file, each at most once.
OWN_FLAGS = (
    "--model",
    "--host",
    "--port",
    "--served-model-name",
    "--context",
    "--parallel",
    "--prompt-cache-bytes",
)
# mlx-lm's flags a catalog or config entry may pass, by their whole names,
# and whether each takes a value. Each sets how a reply is written; none
# loads a file, moves the engine or changes what the fit check counts.
PASSED_FLAGS = {
    "--chat-template": True,
    "--chat-template-args": True,
    "--use-default-chat-template": False,
    "--temp": True,
    "--top-p": True,
    "--top-k": True,
    "--min-p": True,
    "--max-tokens": True,
    "--prompt-cache-size": True,
    "--log-level": True,
}


class Refused(Exception):
    """A request the engine won't serve, with the HTTP status to send."""

    def __init__(self, status: int, message: str):
        super().__init__(message)
        self.status = status


def key_matches(header: str | None, key: str) -> bool:
    """Whether an Authorization header carries `key`, compared in constant
    time."""
    if not key or not header or not header.startswith("Bearer "):
        return False
    return hmac.compare_digest(header[len("Bearer ") :].encode(), key.encode())


def image_urls(messages) -> list[str]:
    """The image URLs in a chat request's messages, as mlx-lm reads them."""
    urls = []
    if not isinstance(messages, list):
        return urls
    for m in messages:
        content = m.get("content") if isinstance(m, dict) else None
        if not isinstance(content, list):
            continue
        for part in content:
            if not isinstance(part, dict) or part.get("type") not in ("image_url", "input_image", "image"):
                continue
            url = part.get("image_url", part.get("image"))
            url = url.get("url") if isinstance(url, dict) else url
            urls.append(url if isinstance(url, str) else "")
    return urls


def check_body(body, served: str) -> None:
    """Refuses a request body that would make mlx-lm load or fetch
    anything beyond the served model."""
    if not isinstance(body, dict):
        raise Refused(400, "the request's body must be a JSON object")
    model = body.get("model", DEFAULT_MODEL)
    if model not in (served, DEFAULT_MODEL):
        raise Refused(404, f"this engine serves {served} alone, not {model!r}")
    if body.get("adapters") is not None:
        raise Refused(400, "this engine takes no adapters")
    if body.get("draft_model", DEFAULT_MODEL) != DEFAULT_MODEL:
        raise Refused(400, "this engine takes no draft model")
    for url in image_urls(body.get("messages")):
        if not url.startswith("data:"):
            raise Refused(400, "an image must come inline, as a data: URL; this engine fetches nothing")


def prepare(body: dict, served: str) -> dict:
    """The body mlx-lm gets for a checked request: it names the served
    model, so replies name it as llama-server's name its alias, and a
    greedy request (temperature 0) loses its seed, which changes nothing
    there. mlx-lm serves a request with a seed alone, and one without it in
    a batch with the others."""
    body = dict(body, model=served)
    if body.get("temperature") == 0:
        body.pop("seed", None)
    return body


def split_flags(argv: list[str]) -> tuple[dict[str, str], list[str]]:
    """This file's flags, and those for mlx-lm, each written as
    --flag=value so that mlx-lm's parser takes the value as it is. Refuses
    one of OWN_FLAGS given twice, any flag PASSED_FLAGS doesn't name, a
    prefix of one included, and a value with no flag before it."""
    own: dict[str, str] = {}
    rest: list[str] = []
    i = 0
    while i < len(argv):
        a = argv[i]
        if not a.startswith("--"):
            raise SystemExit(f"{a!r} follows no flag")
        name, eq, value = a.partition("=")
        takes = name in OWN_FLAGS or PASSED_FLAGS.get(name, False)
        if name not in OWN_FLAGS and name not in PASSED_FLAGS:
            raise SystemExit(f"{name} is not a flag this engine passes to mlx-lm")
        if name in own:
            raise SystemExit(f"{name} is given twice: the service sets it")
        if takes and not eq:
            i += 1
            if i >= len(argv):
                raise SystemExit(f"{name} needs a value")
            value = argv[i]
        elif not takes and eq:
            raise SystemExit(f"{name} takes no value")
        if name in OWN_FLAGS:
            own[name] = value
        else:
            rest.append(f"{name}={value}" if takes else name)
        i += 1
    return own, rest


def mlx_lm_argv(own: dict[str, str], rest: list[str], context: int, parallel: int) -> list[str]:
    """mlx-lm's command line. Its parser takes the last value of a flag
    given twice: the defaults come first, so an entry's flags can change
    them, and the service's own last, so nothing changes those.

    A request without max_tokens may write until the context is full, and
    clamp() cuts it to what the prompt leaves. A request without its own
    sampling gets llama-server's defaults (common.h of the pinned
    llama.cpp), so a chat samples alike on either engine; mlx-lm's own
    default is greedy."""
    defaults = ["--max-tokens", str(context), "--temp", "0.8", "--top-k", "40", "--top-p", "0.95", "--min-p", "0.05"]
    fixed = ["--decode-concurrency", str(parallel), "--prompt-concurrency", str(min(parallel, 8))]
    if "--prompt-cache-bytes" in own:
        fixed += ["--prompt-cache-bytes", own["--prompt-cache-bytes"]]
    place = ["--model", own["--model"], "--host", own.get("--host", "127.0.0.1"), "--port", own["--port"]]
    return ["mlx_lm.server", *defaults, *rest, *fixed, *place]


class Budget:
    """The context the requests served at once share. A request reserves
    its tokens; it waits while the others' reservations leave it too
    little, as (requests + 1) times the largest reservation."""

    def __init__(self, context: int, parallel: int):
        self.context = context
        self.parallel = max(1, parallel)
        self.held: dict[int, int] = {}
        self.cond = threading.Condition()
        self.next_id = 0

    def fits(self, tokens: int) -> bool:
        largest = max([tokens, *self.held.values()])
        return len(self.held) < self.parallel and (len(self.held) + 1) * largest <= self.context

    def take(self, tokens: int, timeout: float | None = WAIT_SECONDS) -> int:
        """Reserves `tokens`, waiting until they fit; returns the ticket."""
        if tokens > self.context:
            raise Refused(400, f"the request needs {tokens} tokens, and the context is {self.context}")
        with self.cond:
            if not self.cond.wait_for(lambda: self.fits(tokens), timeout=timeout):
                raise Refused(503, "the engine is busy; try again")
            self.next_id += 1
            self.held[self.next_id] = tokens
            return self.next_id

    def give_back(self, ticket: int) -> None:
        with self.cond:
            self.held.pop(ticket, None)
            self.cond.notify_all()


def prompt_estimate(tokenizer, body) -> int:
    """About how many tokens a request's prompt takes: its text's tokens
    and a few for each message's template. The engine's own count, after
    the chat template, decides whether it fits (see clamp)."""
    texts = []
    messages = body.get("messages")
    if isinstance(messages, list):
        for m in messages:
            content = m.get("content") if isinstance(m, dict) else None
            if isinstance(content, str):
                texts.append(content)
            elif isinstance(content, list):
                texts += [p.get("text", "") for p in content if isinstance(p, dict) and isinstance(p.get("text"), str)]
        if body.get("tools"):
            texts.append(json.dumps(body["tools"]))
        overhead = 8 * len(messages) + 16
    else:
        prompt = body.get("prompt")
        texts.append(prompt if isinstance(prompt, str) else "")
        overhead = 0
    text = "\n".join(texts)
    if tokenizer is None:
        return len(text.encode()) // 2 + overhead
    return len(tokenizer.encode(text)) + overhead


def clamp(prompt_tokens: int, max_tokens: int, context: int) -> int:
    """The tokens a request may write: what it asked for, cut to what the
    context leaves after its prompt. Refuses a prompt that fills it."""
    if prompt_tokens >= context:
        raise ValueError(f"the prompt takes {prompt_tokens} tokens, and the context is {context}")
    return min(max_tokens, context - prompt_tokens)


def main(argv: list[str]) -> None:
    own, rest = split_flags(argv)
    served = own.get("--served-model-name") or ""
    if not served or not own.get("--model") or not own.get("--port"):
        raise SystemExit("--model, --port and --served-model-name are required")
    try:
        context = int(own.get("--context", "4096"))
        parallel = int(own.get("--parallel", "1"))
    except ValueError:
        raise SystemExit("--context and --parallel take whole numbers") from None
    if context < 256 or parallel < 1:
        raise SystemExit("--context must be 256 or more, and --parallel 1 or more")
    key = os.environ.get(KEY_ENV, "")
    if len(key) < 16:
        raise SystemExit(f"{KEY_ENV} must hold the service's key")

    # Nothing from Hugging Face's hub, and no reports.
    for k, v in (("HF_HUB_OFFLINE", "1"), ("TRANSFORMERS_OFFLINE", "1"), ("HF_HUB_DISABLE_TELEMETRY", "1"),
                 ("DO_NOT_TRACK", "1"), ("TOKENIZERS_PARALLELISM", "false")):
        os.environ[k] = v

    import mlx.core as mx
    from mlx_lm import server as up

    # MLX keeps freed buffers to use again, up to its memory limit unless
    # told otherwise; past this it returns them to macOS.
    mx.set_cache_limit(FREED_BUFFERS_BYTES)
    budget = Budget(context, parallel)

    class Provider(up.ModelProvider):
        """Loads the --model files once, under the served name, and
        nothing else."""

        def __init__(self, cli_args):
            super().__init__(cli_args)
            self._model_map[served] = cli_args.model
            self._adapter_map[served] = None

        def load(self, model_path, adapter_path=None, draft_model_path=None):
            if model_path not in (served, DEFAULT_MODEL) or adapter_path is not None or \
                    draft_model_path != DEFAULT_MODEL:
                raise ValueError(f"this engine serves {served} alone")
            return super().load(DEFAULT_MODEL, None, DEFAULT_MODEL)

    class Generator(up.ResponseGenerator):
        def _tokenize(self, tokenizer, request, args):
            out = super()._tokenize(tokenizer, request, args)
            args.max_tokens = clamp(len(out[0]), args.max_tokens, context)
            return out

        def _serve_single(self, request, stream):
            # mlx-lm trims its kept caches to --prompt-cache-bytes when a
            # request joins a batch; a request served alone gets the same.
            bound = self.model_provider.cli_args.prompt_cache_bytes
            if bound is not None:
                self.prompt_cache.trim_to(n_bytes=bound)
            return super()._serve_single(request, stream)

    class Handler(up.APIHandler):
        def _set_cors_headers(self):
            pass

        def _json(self, status: int, obj) -> None:
            data = json.dumps(obj).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def _refuse(self, status: int, message: str) -> None:
            self._json(status, {"error": message})

        def _authorized(self) -> bool:
            if key_matches(self.headers.get("Authorization"), key):
                return True
            self._refuse(401, "a key is required")
            return False

        def do_OPTIONS(self):
            self._refuse(405, "no CORS here")

        def do_GET(self):
            if self.path == "/health":
                ready = self.response_generator.is_healthy and self.response_generator.model_provider.model is not None
                return self._json(200 if ready else 503, {"status": "ok" if ready else "loading"})
            if not self._authorized():
                return
            if self.path == "/v1/models":
                return self._json(200, {"object": "list", "data": [{"id": served, "object": "model"}]})
            self._refuse(404, "not found")

        def do_POST(self):
            if not self._authorized():
                return
            if self.path not in POST_PATHS:
                return self._refuse(404, "not found")
            try:
                length = int(self.headers.get("Content-Length") or "-1")
            except ValueError:
                length = -1
            if length < 0:
                return self._refuse(411, "Content-Length is required")
            if length > MAX_BODY_BYTES:
                self.close_connection = True
                return self._refuse(413, f"the body has {length} bytes, more than {MAX_BODY_BYTES}")
            raw = self.rfile.read(length)
            try:
                body = json.loads(raw.decode())
                check_body(body, served)
            except Refused as e:
                return self._refuse(e.status, str(e))
            except (ValueError, UnicodeDecodeError, RecursionError) as e:
                return self._refuse(400, f"the body is not JSON this engine reads: {type(e).__name__}")
            body = prepare(body, served)
            self._raw_body = body
            raw = json.dumps(body).encode()
            self.headers.replace_header("Content-Length", str(len(raw)))
            # mlx-lm's handler reads the body again from here.
            self.rfile = io.BytesIO(raw)
            super().do_POST()

        def handle_completion(self, request, stop_words):
            tokenizer = self.response_generator.model_provider.tokenizer
            body = getattr(self, "_raw_body", {})
            prompt = prompt_estimate(tokenizer, body)
            if prompt >= context:
                return self._refuse(400, f"the prompt takes about {prompt} tokens, and the context is {context}")
            try:
                ticket = budget.take(min(prompt + self.max_tokens, context))
            except Refused as e:
                return self._refuse(e.status, str(e))
            try:
                return super().handle_completion(request, stop_words)
            finally:
                budget.give_back(ticket)

    def run(host, port, model_provider, server_class=up.ThreadingHTTPServer, handler_class=None):
        prompt_cache = up.LRUPromptCache(model_provider.cli_args.prompt_cache_size)
        generator = Generator(model_provider, prompt_cache)
        up._run_http_server(host, port, generator, server_class=server_class, handler_class=Handler)

    # mlx-lm's main() parses the flags and calls these by their names.
    up.ModelProvider = Provider
    up.run = run
    sys.argv = mlx_lm_argv(own, rest, context, parallel)
    logging.getLogger().handlers.clear()
    up.main()


if __name__ == "__main__":
    main(sys.argv[1:])
