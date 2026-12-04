// @ts-check
// Tests for how the page reads a chat stream (stream.js) and builds the
// messages it sends (chat.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { apiMessages } from "../static/chat.js";
import { readEvents } from "../static/stream.js";

/**
 * A response whose body arrives in exactly these pieces.
 * @param {string[]} pieces
 */
function streamOf(pieces, type = "text/event-stream") {
  const encoder = new TextEncoder();
  const body = new ReadableStream({
    start(controller) {
      for (const piece of pieces) controller.enqueue(encoder.encode(piece));
      controller.close();
    },
  });
  return new Response(body, { headers: { "content-type": type } });
}

/**
 * Every event the stream gives, as JSON text, so the tests compare plain
 * values.
 * @param {Response} response
 * @returns {Promise<unknown[]>}
 */
async function eventsOf(response) {
  /** @type {unknown[]} */
  const events = [];
  await readEvents(response, (event) => events.push(JSON.parse(JSON.stringify(event))));
  return events;
}

test("events split across pieces are put back together", async () => {
  const events = await eventsOf(streamOf([
    'data: {"choices":[{"delta":{"content":"Hel',
    'lo"}}]}\n\ndata: {"choices":[{"delta":{"content":" there"}}]}\n',
    "\n",
  ]));
  assert.deepEqual(events, [{ choices: [{ delta: { content: "Hello" } }] }, { choices: [{ delta: { content: " there" } }] }]);
});

test("CRLF line ends, comments and other fields are handled", async () => {
  const events = await eventsOf(streamOf([
    ": keep-alive\r\n\r\nevent: message\r\nid: 1\r\ndata: {\"a\":1}\r\n\r\n",
  ]));
  assert.deepEqual(events, [{ a: 1 }]);
});

test("an event may span several data lines", async () => {
  const events = await eventsOf(streamOf(['data: {"a":\ndata: 2}\n\n']));
  assert.deepEqual(events, [{ a: 2 }]);
});

test("[DONE] ends the stream", async () => {
  const events = await eventsOf(streamOf(['data: {"a":1}\n\ndata: [DONE]\n\ndata: {"a":2}\n\n']));
  assert.deepEqual(events, [{ a: 1 }]);
});

test("a last event without a blank line still counts", async () => {
  const events = await eventsOf(streamOf(['data: {"a":1}\n\ndata: {"a":2}']));
  assert.deepEqual(events, [{ a: 1 }, { a: 2 }]);
});

test("a broken event is skipped, not fatal", async () => {
  const events = await eventsOf(streamOf(['data: {"a":\n\ndata: {"a":3}\n\n']));
  assert.deepEqual(events, [{ a: 3 }]);
});

test("a multi-byte character split between pieces survives", async () => {
  const bytes = new TextEncoder().encode('data: {"t":"café"}\n\n');
  const cut = bytes.indexOf(0xc3) + 1;
  const body = new ReadableStream({
    start(controller) {
      controller.enqueue(bytes.slice(0, cut));
      controller.enqueue(bytes.slice(cut));
      controller.close();
    },
  });
  const events = await eventsOf(new Response(body, { headers: { "content-type": "text/event-stream" } }));
  assert.deepEqual(events, [{ t: "café" }]);
});

test("a reply that isn't streamed is read in one piece", async () => {
  const events = await eventsOf(streamOf(['{"choices":[{"message":{"content":"hi"}}]}'], "application/json"));
  assert.deepEqual(events, [{ choices: [{ message: { content: "hi" } }] }]);
});

test("an event that isn't a JSON object is skipped", async () => {
  const events = await eventsOf(streamOf(['data: null\n\ndata: 7\n\ndata: ["x"]\n\ndata: {"a":1}\n\n']));
  assert.deepEqual(events, [{ a: 1 }]);
});

test("the request carries the system prompt, images and answers only", () => {
  /** @type {import("../static/chat.js").Message} */
  const reply = { id: "r2", role: "assistant", content: "" };
  /** @type {{ system: string, messages: import("../static/chat.js").Message[] }} */
  const chat = {
    system: "  Be brief.  ",
    messages: [
      { id: "u1", role: "user", content: "What is this?", images: ["data:image/png;base64,AAAA"] },
      { id: "r1", role: "assistant", content: "<think>look closely</think>A cat.", reasoning: "more thoughts" },
      { id: "u2", role: "user", content: "Sure?" },
      { id: "r0", role: "assistant", content: "", error: "The API refused this key." },
      { id: "u3", role: "user", content: "Again" },
      reply,
      { id: "u4", role: "user", content: "after the reply" },
    ],
  };
  assert.deepEqual(apiMessages(chat, reply), [
    { role: "system", content: "Be brief." },
    {
      role: "user",
      content: [
        { type: "text", text: "What is this?" },
        { type: "image_url", image_url: { url: "data:image/png;base64,AAAA" } },
      ],
    },
    { role: "assistant", content: "A cat." },
    { role: "user", content: "Sure?" },
    { role: "user", content: "Again" },
  ]);
});

test("an image sent without words has no empty text part", () => {
  /** @type {import("../static/chat.js").Message} */
  const reply = { id: "r", role: "assistant", content: "" };
  /** @type {{ system: string, messages: import("../static/chat.js").Message[] }} */
  const chat = { system: "", messages: [{ id: "u", role: "user", content: "", images: ["data:image/jpeg;base64,BBBB"] }, reply] };
  assert.deepEqual(apiMessages(chat, reply), [
    { role: "user", content: [{ type: "image_url", image_url: { url: "data:image/jpeg;base64,BBBB" } }] },
  ]);
});

test("a tool turn goes back with its calls and their results, and the tools' words lead the system prompt", () => {
  /** @type {import("../static/chat.js").Message} */
  const reply = { id: "r2", role: "assistant", content: "", tools: true };
  /** @type {{ system: string, messages: import("../static/chat.js").Message[] }} */
  const chat = {
    system: "Be brief.",
    messages: [
      { id: "u1", role: "user", content: "What does example.com say?" },
      {
        id: "r1", role: "assistant", content: "<think>read it</think>Reading.", tools: true,
        toolCalls: [{ id: "c1", name: "read_page", arguments: "{\"url\":\"https://example.com/\"}" }],
        runs: [{ id: "c1", name: "read_page", state: "done", result: "Example Domain", forModel: "Result of read_page, from https://example.com/." }],
      },
      reply,
    ],
  };
  const sent = apiMessages(chat, reply, true);
  assert.match(String(sent[0].content), /^You can call tools\..*\n\nBe brief\.$/s);
  assert.deepEqual(sent.slice(1), [
    { role: "user", content: "What does example.com say?" },
    { role: "assistant", content: "Reading.", tool_calls: [{ id: "c1", type: "function", function: { name: "read_page", arguments: "{\"url\":\"https://example.com/\"}" } }] },
    { role: "tool", tool_call_id: "c1", content: "Result of read_page, from https://example.com/." },
  ]);
  // Without tools the system prompt is the chat's own.
  assert.deepEqual(apiMessages(chat, reply)[0], { role: "system", content: "Be brief." });
});
