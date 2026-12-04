// @ts-check
// Tests for closed models added in Settings: what the person reads before
// pasting a key, the form's checks, how a key's state shows, and how Chat
// names these models (models.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { modelLabel, retiredOf, upstreamOf } from "../static/models.js";
import { addBody, chatNote, chosenWords, filterAvailable, isLoopback, keyMark, newModelsWords, retiredWords, upstreamTerms, visionNote } from "../static/upstream-words.js";

/**
 * @typedef {import("../static/api-types").UpstreamView} UpstreamView
 */

/**
 * @param {Partial<UpstreamView>} v
 * @returns {UpstreamView}
 */
function view(v) {
  return { id: "openai", kind: "openai", name: "OpenAI", baseUrl: "https://api.openai.com/v1", models: [], newModels: [], listedAt: null, key: "accepted", keyDetail: null, checkedAt: null, addedAt: 0, ...v };
}

test("the words before a key say where prompts go, what is kept, and how they travel", () => {
  const t = upstreamTerms("OpenAI", "https://api.openai.com/v1");
  assert.equal(t.length, 4);
  assert.match(t[0], /go to OpenAI, under OpenAI's terms and at its prices, on your own key/);
  assert.match(t[1], /keeps nothing of them/);
  assert.match(t[2], /straight to OpenAI's API over HTTPS, not through Tor, so OpenAI sees this computer's IP address/);
  assert.match(t[3], /once a day the service also asks OpenAI for its model list, with your key, so OpenAI sees this computer's address daily even when nobody chats/);
  // A server on this computer gets plain HTTP, and the words say so.
  const local = upstreamTerms("LM Studio", "http://127.0.0.1:1234/v1");
  assert.match(local[2], /a server on this computer, over plain HTTP/);
  assert.doesNotMatch(local[2], /Tor/);
});

test("the form refuses what the service would refuse, before it sends", () => {
  assert.equal(addBody("openai", { key: "  " }).problem, "Paste the API key.");
  assert.match(String(addBody("openai", { key: "sk-a b" }).problem), /one line with no spaces/);
  assert.deepEqual(addBody("anthropic", { key: " sk-ant-x\n" }).body, { kind: "anthropic", key: "sk-ant-x" });
  assert.match(String(addBody("openai-compatible", { key: "k", name: "", baseUrl: "https://a.example/v1" }).problem), /Name the API/);
  assert.match(String(addBody("openai-compatible", { key: "k", name: "Groq", baseUrl: "http://a.example/v1" }).problem), /must be an HTTPS address/);
  assert.deepEqual(addBody("openai-compatible", { key: "k", name: " Groq ", baseUrl: "https://api.groq.example/v1" }).body,
    { kind: "openai-compatible", key: "k", name: "Groq", baseUrl: "https://api.groq.example/v1" });
  assert.ok(addBody("openai-compatible", { key: "k", name: "Local", baseUrl: "http://localhost:11434/v1" }).body);
  assert.ok(isLoopback("http://[::1]:8000/v1") && isLoopback("http://127.0.0.1") && !isLoopback("http://127.0.0.10/v1"));
});

test("a key's state shows as a mark, with the company's words when it was refused", () => {
  assert.deepEqual(keyMark(view({})), { tone: "ok", word: "Key accepted", words: null });
  assert.deepEqual(keyMark(view({ key: "refused", keyDetail: "OpenAI refused the key (HTTP 401)" })),
    { tone: "bad", word: "Key refused", words: "OpenAI refused the key (HTTP 401)" });
  assert.equal(keyMark(view({ key: "unchecked" })).tone, "off");
  assert.equal(keyMark(view({ key: "missing", keyDetail: "x" })).word, "Key missing");
  assert.equal(chosenWords(view({})), "Chat shows none of its models yet. Choose them.");
  assert.equal(chosenWords(view({ models: [{ id: "openai/gpt-4o", name: "gpt-4o", vision: false, retired: false }] })), "Chat shows gpt-4o.");
});

test("a long list filters by part of a name", () => {
  const list = [{ name: "gpt-4o", vision: false, chosen: false, retired: false, newModel: false }, { name: "o3-mini", vision: false, chosen: true, retired: false, newModel: true }];
  assert.deepEqual(filterAvailable(list, " GPT ").map((m) => m.name), ["gpt-4o"]);
  assert.equal(filterAvailable(list, "").length, 2);
});

test("Chat names a closed model with its company, and says where its messages go", () => {
  assert.equal(upstreamOf({ id: "openai/gpt-4o", owned_by: "upstream", upstream: "OpenAI" }), "OpenAI");
  assert.equal(upstreamOf({ id: "gpt", owned_by: "upstream" }), "", "a config's upstream names no company");
  assert.equal(upstreamOf({ id: "qwen", owned_by: "local", upstream: "OpenAI" }), "");
  assert.equal(modelLabel({ id: "openai/gpt-4o", kind: "chat", vision: false, network: false, upstream: "OpenAI" }), "gpt-4o (OpenAI)");
  assert.equal(modelLabel({ id: "anthropic/claude-x", kind: "chat", vision: true, network: false, upstream: "Anthropic" }), "claude-x (Anthropic, reads images)");
  assert.equal(modelLabel({ id: "router/meta/llama-3", kind: "chat", vision: false, network: false, upstream: "Router" }), "meta/llama-3 (Router)");
  assert.match(chatNote("Google"), /go to Google's API, on your key/);
  assert.match(visionNote("OpenAI"), /OpenAI answers or refuses it/);
});

test("the daily read's news: new models in the company's list, and chosen ones it dropped", () => {
  assert.equal(newModelsWords(view({})), null);
  assert.equal(newModelsWords(view({ newModels: ["gpt-6"] })), "1 new model from OpenAI. Choose models shows it.");
  assert.equal(newModelsWords(view({ newModels: ["a", "b", "c"] })), "3 new models from OpenAI. Choose models shows them.");
  const gone = view({ models: [{ id: "openai/gpt-4", name: "gpt-4", vision: false, retired: true }, { id: "openai/gpt-4o", name: "gpt-4o", vision: false, retired: false }] });
  assert.equal(retiredWords(gone), "No longer offered by OpenAI: gpt-4. Chat keeps it until you untick it.");
  assert.equal(retiredWords(view({})), null);
  // Chat marks such a model the same way, and says why a chat may fail.
  assert.ok(retiredOf({ id: "openai/gpt-4", owned_by: "upstream", upstream: "OpenAI", retired: true }));
  assert.ok(!retiredOf({ id: "qwen", owned_by: "local", retired: true }));
  assert.equal(modelLabel({ id: "openai/gpt-4", kind: "chat", vision: false, network: false, upstream: "OpenAI", retired: true }), "gpt-4 (no longer offered by OpenAI)");
  assert.match(chatNote("OpenAI", true), /^No longer offered by OpenAI: a chat with it gets OpenAI's error if OpenAI no longer serves it\. Messages to this model go to OpenAI's API/);
  assert.doesNotMatch(chatNote("OpenAI"), /No longer/);
});
