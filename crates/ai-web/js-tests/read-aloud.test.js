// @ts-check
// Tests for Read aloud (read-aloud.js): the words of a reply as they are
// said, and the pieces the page asks the server to speak, cut where the
// server's own speech route cuts. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { PIECE_CHARS, isReading, pieces, readAloud, sentences, spokenText, stopReading } from "../static/read-aloud.js";
import { modelKind } from "../static/models.js";
import { state } from "../static/page.js";

test("a reply is read without its code, links' targets and markdown's marks", () => {
  const reply = [
    "# Steps",
    "",
    "1. Open **the file** in `vim`.",
    "- See [the guide](https://example.com/guide) and ![a diagram](d.png).",
    "> A quoted line.",
    "",
    "```python",
    "print('not read')",
    "```",
    "",
    "| Name | Size |",
    "| --- | ---: |",
    "| a | 2 GB |",
    "---",
    "Read more at https://example.com/more today.",
  ].join("\n");
  assert.equal(spokenText(reply), [
    "Steps",
    "Open the file in vim.",
    "See the guide and a diagram.",
    "A quoted line.",
    "Name, Size",
    "a, 2 GB",
    "Read more at today.",
  ].join("\n"));
  assert.equal(spokenText("```\nonly code"), "", "a code block left open runs to the end");
  assert.equal(spokenText("a\n~~~python\nprint(1)\n~~~\nb"), "a\nb", "tildes fence code as backticks do");
  assert.equal(spokenText("a\n````\ncode ``` still\n````\nb"), "a\nb", "a fence closes with as many marks");
  assert.equal(spokenText("_important_, snake_case and __bold__"), "important, snake_case and bold");
  assert.equal(spokenText("Use _private here.\nA trailing_ word, and a _b c_ pair."), "Use _private here.\nA trailing_ word, and a b c pair.");
  assert.equal(spokenText("Use x < 5 and y > 2."), "Use x < 5 and y > 2.", "a comparison is no tag");
  assert.equal(spokenText("<b>bold</b> <br/> text"), "bold text");
});

test("sentences end where the server's speech route ends them", () => {
  const text = "One two. Three four!  Five six?\n\nSeven \"eight.\" Nine";
  assert.deepEqual(sentences(text), ["One two.", "Three four!", "Five six?", "Seven \"eight.\"", "Nine"]);
  assert.deepEqual(sentences("Version 1.5 works. Next"), ["Version 1.5 works.", "Next"]);
});

test("pieces hold whole sentences up to the limit, as the server cuts them", () => {
  const text = "One two. Three four!  Five six?\n\nSeven \"eight.\" Nine";
  assert.deepEqual(pieces(text, 25), ["One two. Three four!", "Five six? Seven \"eight.\"", "Nine"]);
  assert.deepEqual(pieces(text, 1000), ["One two. Three four! Five six? Seven \"eight.\" Nine"]);
  assert.deepEqual(pieces("aaa bbb ccc ddd", 8), ["aaa bbb", "ccc ddd"]);
  assert.deepEqual(pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
  assert.deepEqual(pieces("ééééé", 2), ["éé", "éé", "é"]);
  assert.deepEqual(pieces(" \n \n", 10), []);
  for (const p of pieces("word ".repeat(2000))) {
    assert.ok(p.length > 0 && [...p].length <= PIECE_CHARS, p);
  }
});

test("a text-to-speech model is its own kind", () => {
  assert.equal(modelKind({ id: "chatterbox-turbo", modality: "text-to-speech" }), "voice");
  assert.equal(modelKind({ id: "chatterbox-turbo" }), "voice");
  assert.equal(modelKind({ id: "anything", modality: "speech-to-text" }), "speech");
});

/**
 * Stand-ins for the browser: fetch answers each speech request, Audio
 * plays at once or until paused, and object URLs are counted.
 * @param {boolean} endsByItself Whether each piece's audio ends on its own.
 */
function browser(endsByItself) {
  const made = new Set();
  const revoked = new Set();
  /** @type {string[]} */
  const asked = [];
  /** @type {string[]} */
  const played = [];
  let n = 0;
  URL.createObjectURL = () => {
    const u = `blob:piece-${n++}`;
    made.add(u);
    return u;
  };
  URL.revokeObjectURL = (u) => { revoked.add(u); };
  globalThis.fetch = /** @type {typeof fetch} */ (async (_path, opts) => {
    asked.push(JSON.parse(String(opts && opts.body)).input);
    return new Response(new Uint8Array([1, 2]), { status: 200, headers: { "content-type": "audio/wav" } });
  });
  /** @type {any} */ (globalThis).Audio = class extends EventTarget {
    /** @param {string} src */
    constructor(src) { super(); this.src = src; }
    play() {
      played.push(this.src);
      if (endsByItself) setTimeout(() => this.dispatchEvent(new Event("ended")), 0);
      return Promise.resolve();
    }
    pause() { this.dispatchEvent(new Event("pause")); }
  };
  return { made, revoked, asked, played };
}

const THREE = ["One " + "a ".repeat(100) + "end.", "Two " + "b ".repeat(100) + "end.", "Three " + "c ".repeat(100) + "end."].join(" ");

test("reading plays each piece in turn, and lets every piece's audio go", async () => {
  state.models = [{ id: "chatterbox-turbo", kind: "voice", vision: false, network: false, upstream: "" }];
  const b = browser(true);
  /** @type {boolean[]} */
  const seen = [];
  await readAloud("reply-1", THREE, () => seen.push(isReading("reply-1")));
  assert.deepEqual(b.asked, pieces(THREE));
  assert.equal(b.played.length, 3);
  assert.deepEqual(seen, [true, false], "the button says so as it starts and as it ends");
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual([...b.made].filter((u) => !b.revoked.has(u)), []);
});

test("Stop ends the reading, and the piece already fetched is let go too", async () => {
  state.models = [{ id: "chatterbox-turbo", kind: "voice", vision: false, network: false, upstream: "" }];
  const b = browser(false);
  const done = readAloud("reply-2", THREE, () => {});
  while (!b.played.length) await new Promise((r) => setTimeout(r, 0));
  assert.ok(isReading("reply-2"));
  stopReading();
  await done;
  assert.ok(!isReading("reply-2"));
  assert.equal(b.played.length, 1, "nothing plays after Stop");
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(b.made.size >= 2, "the next piece was asked for while the first played");
  assert.deepEqual([...b.made].filter((u) => !b.revoked.has(u)), []);
});

test("no text-to-speech model here, or nothing to say: nothing is asked", async () => {
  const b = browser(true);
  state.models = [{ id: "chatterbox-turbo", kind: "voice", vision: false, network: true, upstream: "" }];
  await readAloud("reply-3", THREE, () => {});
  state.models = [{ id: "chatterbox-turbo", kind: "voice", vision: false, network: false, upstream: "" }];
  await readAloud("reply-4", "```\nonly code\n```", () => {});
  assert.deepEqual(b.asked, []);
});
