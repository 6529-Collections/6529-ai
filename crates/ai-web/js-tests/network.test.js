// @ts-check
// Tests for the network's words on the page: the Network section's
// serving row (format.js), and how the chat's model list marks models on
// the network (models.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import {
  RECEIPT_HOW, RESTART, VOUCHERS_LINE, accountList, addWarning, count, holdBody, holdText, latencyWords, listedText, networkOffers,
  connectionWords, newlyOffered, offerWords, providerBody, receiptListRows, receiptRows, receiptStatusWords, receiptWords, removeWords, servingText,
  sourceWords, toggleOffer, transportText, transportWarning, whomWords, widenWarning, widens,
} from "../static/format.js";
import { NETWORK_NOTE, modelLabel, onNetwork } from "../static/models.js";

/**
 * @typedef {import("../static/api-types").ServingView} ServingView
 * @typedef {import("../static/api-types").HoldReport} HoldReport
 * @typedef {import("../static/api-types").TransportView} TransportView
 * @typedef {import("../static/api-types").TorView} TorView
 * @typedef {import("../static/api-types").ListedView} ListedView
 * @typedef {import("../static/api-types").ReceiptsView} ReceiptsView
 * @typedef {import("../static/api-types").ReceiptView} ReceiptView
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
  return { key: ONION, source: "config", contact: [ONION], peerId: null, account: null, state: "unreached", problem: null, fetched: null, rttMs: null, models: [], offers: [], ...l };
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
  assert.equal(servingText(serving({})).words, "To offer models to others, choose Use them, and serve to others above.");
  assert.match(servingText(serving({}), false).words, /^To offer a model, list it under offer in \[network\]/, "where the config decides");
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
  assert.equal(modelLabel({ id: "qwen@1a2b3c4d", kind: "chat", vision: false, network: true, upstream: "" }), "qwen (on another computer)");
  assert.equal(modelLabel({ id: "qwen3.8-27b", kind: "chat", vision: true, network: true, upstream: "" }), "qwen3.8-27b (reads images, on another computer)");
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

test("a provider on the list says where it came from and its round trip", () => {
  assert.equal(sourceWords("config"), "From providers in the config's [network].");
  assert.equal(sourceWords("page"), "Added on this page.");
  assert.equal(sourceWords("chain"), "From the 6529 chain's provider records.");
  assert.equal(latencyWords(118), "Round trip 118 ms.");
  assert.equal(latencyWords(null), "");
  assert.equal(latencyWords(undefined), "");
});

test("the add form gives the provider's contact and account, or says what to fix", () => {
  assert.deepEqual(providerBody(` ${ONION} `, ""), { contact: [ONION] });
  assert.deepEqual(
    providerBody("/ip4/203.0.113.7/tcp/4529, /ip4/203.0.113.7/udp/4529/quic-v1", "0x00000000000000000000000000000000000000AA"),
    { contact: ["/ip4/203.0.113.7/tcp/4529", "/ip4/203.0.113.7/udp/4529/quic-v1"], account: "0x00000000000000000000000000000000000000AA" },
  );
  assert.throws(() => providerBody("  ", ""), /contact address/);
  assert.throws(() => providerBody("/a /b /c /d", ""), /at most 3/);
  assert.throws(() => providerBody("203.0.113.7:4529", ""), /isn't a multiaddr/);
  assert.throws(() => providerBody(ONION, "0x12"), /wallet address/);
  const a = "0x00000000000000000000000000000000000000Aa";
  assert.deepEqual(accountList(`${a}
${a.toLowerCase()}, `), [a.toLowerCase()], "each once, in lowercase");
  assert.throws(() => accountList("0xnope"), /isn't a wallet address/);
  const many = Array.from({ length: 65 }, (_, i) => `0x${i.toString(16).padStart(40, "0")}`).join(" ");
  assert.throws(() => accountList(many), /at most 64/);
});

test("what it offers and whom it serves are said in a sentence", () => {
  assert.equal(offerWords(null, ["qwen3-4b", "gemma"]), "Every model served here: qwen3-4b and gemma.");
  assert.equal(offerWords(null, []), "Every model served here, once one runs.");
  assert.equal(offerWords([], ["qwen3-4b"]), "No model, only the offers beside inference.");
  assert.equal(offerWords(["qwen3-4b"], ["qwen3-4b", "gemma"]), "qwen3-4b.");
  assert.equal(whomWords({ requireAccount: false, allowAccounts: [] }), "Anyone on the network, within the limits.");
  assert.equal(whomWords({ requireAccount: true, allowAccounts: [] }), "Only requesters that prove their 6529 account.");
  const one = "0x1111111111111111111111111111111111111111";
  assert.equal(whomWords({ requireAccount: true, allowAccounts: [one] }), "Only 1 account: 0x1111111111...1111.");
});

test("a change that shows this computer to more of the network is said before it happens", () => {
  // The transport: only leaving Tor shows the IP address.
  assert.equal(transportWarning("tor", "tor"), null);
  assert.equal(transportWarning("direct", "tor"), null);
  assert.equal(transportWarning("both", "direct"), null);
  assert.equal(transportWarning("direct", "both"), null);
  assert.match(transportWarning("tor", "direct") || "", /sees its IP address/);
  assert.match(transportWarning("tor", "both") || "", /beside its onion address/);
  // A provider added: what it sees and reads.
  assert.match(addWarning("tor", false, [ONION]), /^Requests to it go through Tor.*reads every prompt/);
  assert.match(addWarning("tor", true, ["/ip4/203.0.113.7/tcp/4529"]), /dials it directly and it sees this computer's IP address/);
  assert.match(addWarning("direct", false, ["/ip4/203.0.113.7/tcp/4529"]), /^It sees this computer's IP address/);
  // Whom it serves: anyone > accounts that prove themselves > a list.
  const anyone = { requireAccount: false, allowAccounts: [] };
  const proving = { requireAccount: true, allowAccounts: [] };
  const a = "0x1111111111111111111111111111111111111111";
  const b = "0x2222222222222222222222222222222222222222";
  const listed = { requireAccount: true, allowAccounts: [a] };
  assert.ok(widens(proving, anyone) && widens(listed, proving) && widens(listed, anyone));
  assert.ok(!widens(anyone, proving) && !widens(proving, listed) && !widens(anyone, anyone));
  assert.ok(widens(listed, { requireAccount: true, allowAccounts: [a, b] }), "another account");
  assert.ok(!widens({ requireAccount: true, allowAccounts: [a, b] }, listed), "one account fewer");
  assert.match(widenWarning(proving, anyone), /^Any peer can send requests.*peer ID/);
  assert.match(widenWarning(listed, proving), /^Any 6529 account that proves itself/);
  assert.equal(widenWarning(listed, { requireAccount: true, allowAccounts: [a, b] }), "1 more account can send requests, within the limits.");
  // The models it offers: the ones a change adds.
  assert.deepEqual(newlyOffered(["a"], null, ["a", "b"]), ["b"]);
  assert.deepEqual(newlyOffered(null, ["a"], ["a", "b"]), []);
  assert.deepEqual(newlyOffered([], ["a", "b"], ["a", "b"]), ["a", "b"]);
  assert.match(RESTART, /requests under way end/);
});

test("unchecking two models in a row keeps both changes", () => {
  const models = ["a", "b", "c"];
  let picks = toggleOffer(undefined, null, models, "a", false);
  picks = toggleOffer(picks, null, models, "b", false);
  assert.deepEqual([...picks], ["c"]);
  picks = toggleOffer(picks, null, models, "a", true);
  assert.deepEqual([...picks].sort(), ["a", "c"]);
  // From what is offered now, while nothing was touched.
  assert.deepEqual([...toggleOffer(undefined, ["b"], models, "c", true)].sort(), ["b", "c"]);
  assert.deepEqual(newlyOffered(["b"], [...toggleOffer(undefined, ["b"], models, "c", true)], models), ["c"]);
});

test("the question before a removal says where the provider stays", () => {
  assert.match(removeWords("page"), /finishes\. It goes from this computer's list\.$/);
  assert.match(removeWords("config"), /The config keeps it/);
  assert.match(removeWords("chain"), /The 6529 chain keeps it/);
});

test("Chat marks a model another computer serves, and says what its provider reads", () => {
  assert.equal(modelLabel({ id: "qwen@1a2b3c4d", kind: "chat", vision: true, network: true, upstream: "" }), "qwen (reads images, on another computer)");
  assert.match(NETWORK_NOTE, /reads every prompt you send it/);
});

/**
 * @param {Partial<ReceiptsView>} r
 * @returns {ReceiptsView}
 */
function receiptCounts(r) {
  return {
    payKey: `0x${"ab".repeat(32)}`, held: 0, included: 0, missing: 0, conflict: 0, refused: 0, expired: 0, without: 0, unchecked: 0,
    postQuantum: 0, pathsAsked: 0, signed: 0, pqSigned: 0, vouchersTaken: 0, vouchersRefused: 0, acks: 0, pathsAnswered: 0, tabs: 0, ...r,
  };
}

test("the Receipts card counts what it keeps, and leaves out counts of 0", () => {
  assert.deepEqual(receiptRows(receiptCounts({})), [["Kept here", "0"], ["Pay key", "0xababababab...abab"]]);
  const rows = receiptRows(receiptCounts({
    held: 2, included: 5, missing: 1, postQuantum: 6, without: 3, signed: 4, pqSigned: 3, acks: 4, vouchersTaken: 4, vouchersRefused: 1,
  }));
  assert.deepEqual(rows, [
    ["Kept here", "8"],
    ["Signed with ML-DSA-65 too", "6 of 8"],
    ["Under their provider's leaf", "5"],
    ["Waiting for their hour's leaf", "2"],
    ["Left out of a leaf, the provider says", "1"],
    ["Served with no signed receipt", "3"],
    ["Signed for others", "4, 4 acknowledged, 3 with ML-DSA-65 too"],
    ["Vouchers taken", "4, each for 0; 1 refused"],
    ["Pay key", "0xababababab...abab"],
  ]);
  assert.match(VOUCHERS_LINE, /no money moves/);
  assert.match(RECEIPT_HOW, /doesn't prove the reply came from that model/);
  assert.ok(RECEIPT_HOW.split(/\s+/).length <= 35, "a How? holds 35 words at most");
});

test("the Peers card says what secures each connection", () => {
  /** @type {import("../static/api-types").ConnectionView} */
  const hybrid = { inbound: false, since: 1, security: "hybrid", postQuantum: true, keyExchange: "X25519 and ML-KEM-768 (Noise)" };
  const noise = { ...hybrid, security: /** @type {const} */ ("classical"), postQuantum: false, keyExchange: "X25519 (Noise)" };
  const quic = { ...noise, security: /** @type {const} */ ("quic"), keyExchange: "TLS 1.3 (QUIC)" };
  assert.equal(connectionWords([]), "");
  assert.equal(connectionWords([hybrid]), "post-quantum, X25519 and ML-KEM-768 (Noise)");
  assert.equal(connectionWords([noise]), "classical, X25519 (Noise)");
  assert.equal(
    connectionWords([hybrid, quic, { ...noise, security: null, keyExchange: null }]),
    "3 connections: post-quantum, X25519 and ML-KEM-768 (Noise); classical, TLS 1.3 (QUIC); key exchange unknown",
  );
});

test("each receipt in the list says what checking it found", () => {
  /** @type {ReceiptView} */
  const v = {
    at: Date.UTC(2026, 11, 5, 16, 13), peer: "12D3KooWPRHLfT1dZQHmjWjVUK3SV2gfyfx2wEgLKfg6GHRrhefJ", account: "0x11", modelId: "0xaa",
    model: "qwen3-4b", route: "chat/completions", tokensIn: 21, tokensOut: 26, ttftMs: 31, durationMs: 786, finish: "stop",
    digest: "0xdd", status: "included", note: "", postQuantum: true,
  };
  assert.deepEqual(receiptListRows([v, { ...v, status: "held", postQuantum: false }, { ...v, model: null, status: "without", tokensOut: 0, postQuantum: false }]), [
    ["2026-12-05 16:13 UTC", "qwen3-4b from 12D3KooWPRHL...hefJ: 21 in, 26 out, under its provider's leaf, ML-DSA-65 and Ed25519"],
    ["2026-12-05 16:13 UTC", "qwen3-4b from 12D3KooWPRHL...hefJ: 21 in, 26 out, waiting for its hour's leaf, Ed25519 only"],
    ["2026-12-05 16:13 UTC", "0xaa from 12D3KooWPRHL...hefJ: 21 in, 0 out, no signed receipt"],
  ]);
  for (const s of ["held", "included", "missing", "conflict", "refused", "expired", "without", "unchecked"]) {
    assert.notEqual(receiptStatusWords(s), s, s);
  }
  assert.equal(receiptStatusWords("new"), "new", "a status the page doesn't know shows as it came");
});

test("Chat says what came of a network reply's signed receipt", () => {
  const kept = receiptWords({ tier: "network", receipts: [], receipt: { ce: "AAEC", sig: "0x01", digest: `0x${"12".repeat(32)}` }, charge: "0" });
  assert.deepEqual(kept, { text: "Signed receipt kept", title: "Receipt 0x1212121212...1212. It doesn't prove the reply came from the model it names." });
  const old = "6529-ai/0.1.0-rc.9.1 speaks /6529/ai/1/infer only, and signs no typed receipt";
  assert.deepEqual(receiptWords({ tier: "network", receipt: null, noReceipt: old }), { text: "No signed receipt", title: old });
  assert.deepEqual(receiptWords({ tier: "network", receipt: null, unverified: "its receipt doesn't check" }), {
    text: "Receipt doesn't check", title: "its receipt doesn't check",
  });
  assert.equal(receiptWords({ tier: "network", unverified: "its receipt doesn't check", receipt: { digest: "0x12" } })?.text,
    "Receipt doesn't check", "a stream's receipt that doesn't check wins over a typed one kept");
  assert.equal(receiptWords({ tier: "network", continued: true }), null, "the chunk that says another provider went on");
  assert.equal(receiptWords(undefined), null, "a reply from this computer");
  assert.equal(receiptWords({ tier: "local" }), null);
});
