// @ts-check
// Tests for Read aloud (read-aloud.js): the words of a reply as they are
// said, and the pieces the page asks the server to speak, cut where the
// server's own speech route cuts. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { PIECE_CHARS, pieces, sentences, spokenText } from "../static/read-aloud.js";
import { modelKind } from "../static/models.js";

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
  assert.equal(spokenText("snake_case stays"), "snake_case stays");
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
