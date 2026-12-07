// @ts-check
// Tests for the Champions section's form (provider-champions.js): the
// sources and charter it sends, the form it fills from a champion, and the
// word it shows for a champion's state.
import test from "node:test";
import assert from "node:assert/strict";
import { charterOf, formOf, sourcesOf, stateWord } from "../static/provider-champions.js";

test("sources are typed one a line, trusted ones first", () => {
  assert.deepEqual(sourcesOf(" https://a.example/ \n\n", "https://b.example/\r\nhttps://c.example/"), [
    { url: "https://a.example/", trusted: true },
    { url: "https://b.example/", trusted: false },
    { url: "https://c.example/", trusted: false },
  ]);
  assert.deepEqual(sourcesOf("", ""), []);
});

test("the form becomes a charter and a champion's charter becomes the form again", () => {
  const f = {
    name: "Scribe", purpose: "Keep notes.", trusted: "https://a.example/", untrusted: "",
    store0: "notes", store0enc: "", store1: "private", store1enc: "1",
    dailyCap: "1", perPayment: "0.1", payees: "0x00000000000000000000000000000000000000aa, 0x00000000000000000000000000000000000000bb",
    perChannel: "0.2", posts: "2", docs: "4", agree: "3", every: "30", model: "qwen3-8b@01234567",
  };
  const c = charterOf(f);
  assert.deepEqual(c.stores, [{ name: "notes", encrypted: false }, { name: "private", encrypted: true }]);
  assert.equal(c.limits.payees.length, 2);
  assert.equal(c.limits.agree, 3);
  const back = formOf({
    address: "0x1", name: "Scribe", founder: null, state: "running", unlocked: true, doing: null, charter: c,
    charterVersion: 1, charterSha256: "", charterText: "", everyMinutes: 30, model: "qwen3-8b@01234567",
    lastWakeMs: 0, nextWakeMs: null, wakes: 0, spentToday: "0", leftToday: "1", chainCreateTx: null,
    identity: null, founderIdentity: null,
  });
  assert.equal(back.store1enc, "1");
  assert.equal(back.every, "30");
  assert.deepEqual(charterOf(back), c);
  // With no second store named, the charter has one.
  assert.equal(charterOf({ ...f, store1: " " }).stores.length, 1);
});

test("a champion's state is one word", () => {
  /** @param {object} o */
  const c = (o) => /** @type {any} */ ({ state: "running", unlocked: true, doing: null, ...o });
  assert.deepEqual(stateWord(c({})), ["ok", "Running"]);
  assert.deepEqual(stateWord(c({ unlocked: false })), ["bad", "Locked"]);
  assert.deepEqual(stateWord(c({ state: "paused" })), ["wait", "Paused"]);
  assert.deepEqual(stateWord(c({ doing: "thinking" })), ["ok", "Working"]);
  assert.deepEqual(stateWord(c({ state: "stopped", unlocked: false })), ["off", "Stopped"]);
});
