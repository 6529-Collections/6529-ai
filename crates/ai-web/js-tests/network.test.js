// @ts-check
// Tests for the network's words on the page: the Network section's
// serving row (format.js), and how the chat's model list marks models on
// the network (models.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { count, holdBody, holdText, listedText, networkOffers, servingText, transportText } from "../static/format.js";
import { modelLabel, onNetwork } from "../static/models.js";

/**
 * @typedef {import("../static/api-types").ServingView} ServingView
 * @typedef {import("../static/api-types").HoldReport} HoldReport
 * @typedef {import("../static/api-types").TransportView} TransportView
 * @typedef {import("../static/api-types").TorView} TorView
 * @typedef {import("../static/api-types").ListedView} ListedView
 */

/**
 * @param {Partial<TransportView>} t
 * @returns {TransportView}
 */
function transport(t) {
  return { mode: "tor", allowDirect: false, showsIp: false, onion: null, onionState: null, onionProblem: null, tor: null, ...t };
}

/**
 * @param {Partial<TorView>} t
 * @returns {TorView}
 */
function tor(t) {
  return { ready: true, percent: 100, progress: "100%: connected", blocked: null, connectedMs: 21000, ...t };
}

const ONION = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";

/**
 * @param {Partial<ListedView>} l
 * @returns {ListedView}
 */
function listed(l) {
  return { contact: [ONION], peerId: null, account: null, state: "unreached", problem: null, fetched: null, models: [], offers: [], ...l };
}

test("a listed provider's row says whether it was reached, and what it offers or why not", () => {
  const reached = listedText(listed({ state: "reached", models: ["qwen3-4b", "e5"], offers: ["inference", "vm"] }));
  assert.deepEqual(reached, { tone: "ok", word: "Reached", words: "qwen3-4b and e5, and VMs." });
  assert.equal(listedText(listed({ state: "reached", offers: ["ipfs"] })).words, "Offers IPFS storage.");
  assert.equal(listedText(listed({ state: "reached" })).words, "Offers nothing now.");
  const refused = listedText(listed({ state: "connected", problem: "its document is for account 0x11, and the list names 0x42" }));
  assert.deepEqual(refused, { tone: "wait", word: "Connected", words: "Its document is for account 0x11, and the list names 0x42." });
  assert.equal(listedText(listed({ state: "connected" })).words, "Its document hasn't come yet.");
  const down = listedText(listed({ problem: "dialing it failed: refused" }));
  assert.deepEqual(down, { tone: "off", word: "Not reached", words: "Dialing it failed: refused." });
  assert.equal(listedText(listed({})).words, "No connection is up yet.");
  assert.equal(listedText(listed({ state: "this" })).word, "Here");
  for (const l of [listed({ state: "this" }), listed({}), listed({ state: "connected" })]) {
    const words = listedText(l).words;
    assert.ok(words.split(/\s+/).length <= 12, `a row's sentence is 12 words at most: ${words}`);
  }
});

test("the transport row says which transport runs, and what peers see", () => {
  const direct = transportText(transport({ mode: "direct", showsIp: true }));
  assert.deepEqual([direct.tone, direct.word, direct.words], ["off", "Direct", "Peers see this computer's IP address."]);
  assert.match(direct.sees, /transport = "tor"/);
  const home = transportText(transport({ onion: ONION, onionState: "running", tor: tor({}) }));
  assert.deepEqual([home.tone, home.word, home.words], ["ok", "Tor", "Peers see Tor, never this computer's IP address."]);
  assert.match(home.sees, /never this computer's IP address/);
  const connecting = transportText(transport({ tor: tor({ ready: false, percent: 40, connectedMs: null }) }));
  assert.deepEqual([connecting.tone, connecting.words], ["wait", "Tor is connecting: 40%."]);
  const blocked = transportText(transport({ tor: tor({ connectedMs: null, blocked: "we can't reach any relay" }) }));
  assert.deepEqual([blocked.tone, blocked.words], ["bad", "Tor can't connect: we can't reach any relay."]);
  const publishing = transportText(transport({ onion: ONION, onionState: "bootstrapping", tor: tor({}) }));
  assert.deepEqual([publishing.tone, publishing.words], ["wait", "Tor is publishing its onion address."]);
  const allowed = transportText(transport({ allowDirect: true, showsIp: true, tor: tor({}) }));
  assert.equal(allowed.words, "Peers see Tor, except providers with no onion address.");
  assert.match(allowed.sees, /sees this computer's IP address/);
  const both = transportText(transport({ mode: "both", showsIp: true, onion: ONION, onionState: "running", tor: tor({}) }));
  assert.deepEqual([both.word, both.words], ["Tor and direct", "Peers see its onion address and its IP address."]);
  for (const t of [direct, home, allowed, both]) {
    assert.ok(t.sees.split(/\s+/).length <= 35, `a How? holds 35 words at most: ${t.sees}`);
  }
});

/**
 * @param {Partial<ServingView>} s
 * @returns {ServingView}
 */
function serving(s) {
  return { state: "off", detail: null, account: null, models: [], running: 0, maxConcurrent: 8, requireAccount: false, offers: [], ...s };
}

test("the serving row says what this computer offers, or why it waits", () => {
  const on = servingText(serving({ state: "on", models: ["qwen3-4b", "gemma"], account: "0x2222222222222222222222222222222222222222" }));
  assert.deepEqual(on, { tone: "ok", word: "On", words: "Offers qwen3-4b and gemma for 0x2222222222...2222." });
  const waiting = servingText(serving({ state: "waiting", detail: "no signed authorization lists this computer's serving key" }));
  assert.equal(waiting.tone, "wait");
  assert.equal(waiting.words, "No signed authorization lists this computer's serving key.");
  assert.equal(servingText(serving({})).words, "To offer a model, list it under offer in [network]. To offer VMs, hosting, IPFS storage or internet access, list them under offers.");
  const sessions = servingText(serving({ state: "on", offers: ["vm", "ipfs"], account: "0x2222222222222222222222222222222222222222" }));
  assert.equal(sessions.words, "Offers VMs and IPFS storage for 0x2222222222...2222.");
  const both = servingText(serving({ state: "on", models: ["qwen3-4b"], offers: ["internet-access"] }));
  assert.equal(both.words, "Offers qwen3-4b and internet access.");
  assert.equal(count(1, "provider", "providers"), "1 provider");
  assert.equal(count(3, "provider", "providers"), "3 providers");
});

test("network models are marked in the chat's list", () => {
  assert.ok(onNetwork({ id: "qwen@1a2b3c4d", owned_by: "network" }));
  assert.ok(onNetwork({ id: "qwen@1a2b3c4d", x6529: { tier: "network" } }));
  assert.ok(!onNetwork({ id: "qwen", owned_by: "local" }));
  assert.equal(modelLabel({ id: "qwen@1a2b3c4d", kind: "chat", vision: false, network: true, upstream: "" }), "qwen (network)");
  assert.equal(modelLabel({ id: "qwen3.8-27b", kind: "chat", vision: true, network: true, upstream: "" }), "qwen3.8-27b (reads images, network)");
  assert.equal(modelLabel({ id: "llama", kind: "chat", vision: false, network: false, upstream: "" }), "llama");
});

test("a provider's other offers read as a list", () => {
  assert.equal(networkOffers(["inference", "vm", "hosting", "ipfs"]), "VMs, hosting and IPFS storage");
  assert.equal(networkOffers(["inference"]), "");
});

/**
 * @param {Partial<HoldReport>} r
 * @returns {HoldReport}
 */
function report(r) {
  return { provider: "12D3KooW", root: "bafy", seed: "00", asked: 8, answered: 8, tookMs: 40, allowedMs: 30000, verdict: "held", dagBlocks: 63, ...r };
}

test("a proof of holding says what it found", () => {
  assert.deepEqual(holdText(report({})), { tone: "ok", word: "Held", words: "It sent the 8 blocks the seed chose, each matching its CID, in 40 ms, of 30000 ms allowed." });
  const wrong = holdText(report({ verdict: "failed", detail: "block 0 is bafyb, the seed chose bafya" }));
  assert.deepEqual(wrong, { tone: "bad", word: "Failed", words: "Block 0 is bafyb, the seed chose bafya." });
  assert.equal(holdText(report({ verdict: "unchecked", detail: "this computer can't list the DAG" })).tone, "wait");
  assert.deepEqual(holdBody(" 12D3KooW ", " bafy "), { provider: "12D3KooW", cid: "bafy" });
  assert.throws(() => holdBody("", "bafy"), /Choose a provider/);
  assert.throws(() => holdBody("p", "baf y"), /no spaces/);
});
