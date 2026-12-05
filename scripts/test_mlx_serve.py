"""Tests of deploy/release/macos/mlx/serve.py's checks, which run without
MLX: the key, the request bodies it refuses, the flags it takes and the
context its requests share."""

import importlib.util
import pathlib
import threading
import time
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("mlx_serve", ROOT / "deploy/release/macos/mlx/serve.py")
serve = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(serve)

SERVED = "qwen3-4b-mlx-4bit"


def chat(**more):
    body = {"messages": [{"role": "user", "content": "hi"}]}
    body.update(more)
    return body


class Key(unittest.TestCase):
    def test_the_bearer_key_alone_passes(self):
        key = "k" * 48
        self.assertTrue(serve.key_matches(f"Bearer {key}", key))
        for header in (None, "", key, f"Bearer {key}x", f"bearer {key}", "Bearer ", f"Basic {key}"):
            self.assertFalse(serve.key_matches(header, key), header)
        self.assertFalse(serve.key_matches("Bearer ", ""), "an empty key passes nothing")


class Bodies(unittest.TestCase):
    def refused(self, body, status):
        with self.assertRaises(serve.Refused) as e:
            serve.check_body(body, SERVED)
        self.assertEqual(e.exception.status, status, str(e.exception))

    def test_the_served_model_or_none_named_passes(self):
        serve.check_body(chat(), SERVED)
        serve.check_body(chat(model=SERVED), SERVED)
        serve.check_body(chat(model="default_model", draft_model="default_model", adapters=None), SERVED)
        image = {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
        serve.check_body({"messages": [{"role": "user", "content": [image]}]}, SERVED)

    def test_another_model_a_path_or_a_repository_is_refused(self):
        for model in ("/etc", "../m", "Qwen/Qwen3-8B", "", 3, None):
            self.refused(chat(model=model), 404)

    def test_adapters_and_draft_models_are_refused(self):
        self.refused(chat(adapters="/tmp/a"), 400)
        self.refused(chat(draft_model="/tmp/d"), 400)
        self.refused(chat(draft_model=None), 400)

    def test_an_image_by_url_is_refused_so_the_engine_fetches_nothing(self):
        for url in ("http://192.0.2.1/x.png", "https://example.com/x.png", "file:///etc/passwd", ""):
            for part in ({"type": "image_url", "image_url": {"url": url}}, {"type": "image_url", "image_url": url},
                         {"type": "input_image", "image": url}, {"type": "image", "image": url}):
                self.refused({"messages": [{"role": "user", "content": [part]}]}, 400)

    def test_the_body_names_the_served_model_and_a_greedy_one_loses_its_seed(self):
        self.assertEqual(serve.prepare(chat(), SERVED)["model"], SERVED)
        self.assertEqual(serve.prepare(chat(model="default_model"), SERVED)["model"], SERVED)
        self.assertNotIn("seed", serve.prepare(chat(temperature=0, seed=6529), SERVED))
        self.assertEqual(serve.prepare(chat(temperature=0.7, seed=6529), SERVED)["seed"], 6529)
        self.assertEqual(serve.prepare(chat(seed=1), SERVED)["seed"], 1, "the default samples")

    def test_a_body_that_is_not_an_object_is_refused(self):
        for body in ([], "x", 1, None):
            self.refused(body, 400)


class Flags(unittest.TestCase):
    def test_the_services_flags_are_its_own_and_mlx_lms_go_as_flag_and_value(self):
        own, rest = serve.split_flags(["--model", "/m", "--port=9", "--served-model-name", SERVED,
                                       "--context", "4096", "--prompt-cache-bytes", "100", "--temp", "0.6",
                                       "--chat-template-args", "{}", "--use-default-chat-template"])
        self.assertEqual(own, {"--model": "/m", "--port": "9", "--served-model-name": SERVED, "--context": "4096",
                               "--prompt-cache-bytes": "100"})
        self.assertEqual(rest, ["--temp=0.6", "--chat-template-args={}", "--use-default-chat-template"])
        # A value that looks like a flag stays a value.
        self.assertEqual(serve.split_flags(["--chat-template", "--trust-remote-code"])[1],
                         ["--chat-template=--trust-remote-code"])

    def test_a_flag_that_loads_other_files_or_moves_the_engine_is_refused_by_any_prefix(self):
        for argv in (["--model", "/m", "--model", "/etc"], ["--port", "1", "--port=2"],
                     ["--adapter-path", "/a"], ["--adapter", "/a"], ["--draft-model=/d"], ["--draft", "/d"],
                     ["--trust-remote-code"], ["--trust"], ["--trust-remote"], ["--allowed-origins", "*"],
                     ["--allowed", "*"], ["--pipeline"], ["--pipe"], ["--ho", "0.0.0.0"], ["--hos=::"],
                     ["--mod", "/other"], ["--po", "80"], ["--decode-concurrency", "64"], ["--prefill-step-size", "1"],
                     ["--kv-bits", "4"], ["--max", "9"], ["-h"], ["stray"], ["--context"],
                     ["--use-default-chat-template=1"], ["--temp"]):
            with self.assertRaises(SystemExit, msg=str(argv)):
                serve.split_flags(argv)

    def test_the_services_flags_come_last_so_the_parser_keeps_them(self):
        own = {"--model": "/m", "--port": "9", "--prompt-cache-bytes": "100"}
        argv = serve.mlx_lm_argv(own, ["--temp=0.6", "--max-tokens=512"], 4096, 4)
        self.assertEqual(argv[-6:], ["--model", "/m", "--host", "127.0.0.1", "--port", "9"])
        self.assertLess(argv.index("--temp"), argv.index("--temp=0.6"), "an entry's sampling wins")
        self.assertLess(argv.index("--max-tokens"), argv.index("--max-tokens=512"))
        self.assertGreater(argv.index("--prompt-cache-bytes"), argv.index("--temp=0.6"))
        self.assertGreater(argv.index("--decode-concurrency"), argv.index("--max-tokens=512"))


class Context(unittest.TestCase):
    def test_requests_share_the_context_as_many_times_the_largest(self):
        b = serve.Budget(16384, 4)
        a = b.take(4000)
        self.assertTrue(b.fits(4000), "two of 4000: 8000")
        c = b.take(4000)
        self.assertTrue(b.fits(4000), "three of 4000: 12000")
        self.assertTrue(b.fits(5000), "three of 5000: 15000")
        self.assertFalse(b.fits(6000), "three of 6000: 18000")
        b.give_back(a)
        b.give_back(c)
        self.assertTrue(b.fits(16384), "alone, the whole context")

    def test_no_more_than_parallel_requests_at_once(self):
        b = serve.Budget(16384, 2)
        b.take(10)
        b.take(10)
        self.assertFalse(b.fits(10))

    def test_a_request_waits_for_room_and_one_too_big_is_refused(self):
        b = serve.Budget(1000, 4)
        with self.assertRaises(serve.Refused) as e:
            b.take(1001)
        self.assertEqual(e.exception.status, 400)
        first = b.take(800)
        with self.assertRaises(serve.Refused) as e:
            b.take(300, timeout=0.05)
        self.assertEqual(serve.Budget(1000, 4).take.__defaults__, (serve.WAIT_SECONDS,), "no request waits forever")
        self.assertEqual(e.exception.status, 503)
        got = []
        t = threading.Thread(target=lambda: got.append(b.take(300)))
        t.start()
        time.sleep(0.05)
        self.assertEqual(got, [], "it waits while 2 x 800 > 1000")
        b.give_back(first)
        t.join(timeout=2)
        self.assertEqual(len(got), 1)

    def test_a_request_writes_what_its_prompt_leaves_of_the_context(self):
        self.assertEqual(serve.clamp(100, 50, 1000), 50)
        self.assertEqual(serve.clamp(900, 512, 1000), 100)
        with self.assertRaises(ValueError):
            serve.clamp(1000, 1, 1000)

    def test_a_prompt_is_estimated_from_its_text_and_messages(self):
        class Words:
            def encode(self, text):
                return text.split()

        body = chat()
        body["messages"].append({"role": "assistant", "content": [{"type": "text", "text": "one two three"}]})
        self.assertEqual(serve.prompt_estimate(Words(), body), 4 + 8 * 2 + 16)
        self.assertEqual(serve.prompt_estimate(Words(), {"prompt": "a b"}), 2)
        self.assertEqual(serve.prompt_estimate(None, {"prompt": "abcd"}), 2)


if __name__ == "__main__":
    unittest.main()
