// @ts-check
// Tests for the signing flow (grant.js) and the key dialog's rule
// (key.js): the page's own check of the service's draft, run on the typed
// data exactly as the service drafts it (ai-keys' vector file) and on
// every way a bad one could differ; join codes and pasted signatures; and
// the flow's rule that a late answer never reaches a newer flow. Node
// only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"
//
// Copied from the 6529 validator's tests of its grant.js (Apache-2.0) and
// changed for 6529 AI. crates/ai-web/copied.tsv names the source files and
// commit, and what changed.

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import * as G from "../static/grant.js";
import { keyProblem } from "../static/key.js";

/** @type {any} */
const V = JSON.parse(readFileSync(new URL("../../ai-keys/tests/vectors/authorization.json", import.meta.url), "utf8"));
/** The vector file's two networks: the default one, and a chain's. */
const [N0, N1] = V.networks;
const NETWORK = { name: String(N0.name), id: String(N0.network_id) };
const ACCOUNT = String(V.account);
const CODES = V.serving_keys.map((/** @type {any} */ k) => G.keyCode(k.pubkey));
/** @returns {any} */
const good = () => JSON.parse(JSON.stringify(N0.typed_data));
const opts = { account: ACCOUNT, networkId: NETWORK.id, codes: CODES, exact: true };

test("the service's own draft passes, and its fixed parts are the page's", () => {
  assert.deepEqual(G.checkTypedData(good(), opts), []);
  assert.deepEqual(G.checkTypedData(good(), { ...opts, account: ACCOUNT.toUpperCase().replace("0X", "0x") }), [], "addresses compare without case");
  assert.deepEqual(G.checkTypedData(N1.typed_data, { ...opts, networkId: N1.network_id }), [], "the other network's draft, on its own network");
  assert.equal(N0.typed_data.message.purpose, G.PURPOSE);
  assert.equal(N0.typed_data.domain.name, G.DOMAIN_NAME);
  assert.equal(N0.typed_data.domain.salt, G.SALT);
  assert.equal(V.registry_domain, G.SALT);
});

test("a draft for another network is refused, and says so", () => {
  assert.deepEqual(G.checkTypedData(N1.typed_data, opts), ["it is for another network than this computer's"]);
  assert.deepEqual(G.checkTypedData(good(), { ...opts, networkId: null }), ["it is for another network than this computer's"], "a page that doesn't know its network signs nothing");
});

/** @type {[string, (t: any) => void][]} */
const changes = [
  ["another primaryType", (t) => { t.primaryType = "Permit"; }],
  ["the validator's grant", (t) => { t.primaryType = "ValidatorGrant"; t.domain.name = "6529 Validator"; }],
  ["a chainId in the domain", (t) => { t.domain.chainId = 1; t.types.EIP712Domain.push({ name: "chainId", type: "uint256" }); }],
  ["a verifyingContract in the domain", (t) => { t.domain.verifyingContract = "0x" + "00".repeat(20); }],
  ["another domain name", (t) => { t.domain.name = "6529 AI "; }],
  ["another version", (t) => { t.domain.version = "2"; }],
  ["another network family's salt", (t) => { t.domain.salt = "0x" + "22".repeat(32); }],
  ["another purpose", (t) => { t.message.purpose = G.PURPOSE.replace("nothing else", "anything"); }],
  ["another account", (t) => { t.message.account = "0x2b900000000000000000000000000000000041d7"; }],
  ["a key not asked for", (t) => { t.message.keys[1] = { pubkey: "0x" + "c4".repeat(28) + "4c1b77e0" }; }],
  ["an extra key", (t) => { t.message.keys.push({ pubkey: "0x" + "c4".repeat(28) + "4c1b77e0" }); }],
  ["a key that isn't 32 bytes", (t) => { t.message.keys[0].pubkey = "0x" + "b8".repeat(44) + G.keyCode(t.message.keys[0].pubkey); }],
  ["a key with a share", (t) => { t.types.ServingKey.push({ name: "share", type: "uint16" }); }],
  ["an extra type", (t) => { t.types.Transfer = [{ name: "to", type: "address" }]; }],
  ["a changed authorization type", (t) => { t.types.ServingGrant[3].type = "uint256"; }],
  ["no authVersion", (t) => { delete t.message.authVersion; }],
  ["no networkId", (t) => { delete t.message.networkId; }],
  ["a networkId that isn't 32 bytes", (t) => { t.message.networkId = t.message.networkId.slice(0, 42); }],
  ["no networkId in the type", (t) => { t.types.ServingGrant.splice(2, 1); }],
  ["the type before networks were named", (t) => { t.types.ServingGrant.splice(2, 1); delete t.message.networkId; }],
];
for (const [what, change] of changes) {
  test(`refused: ${what}`, () => {
    const t = good();
    change(t);
    assert.ok(G.checkTypedData(t, opts).length > 0, what);
  });
}

test("refused: not typed data at all, or more than 64 keys", () => {
  assert.ok(G.checkTypedData(null, opts).length > 0);
  assert.ok(G.checkTypedData("{}", opts).length > 0);
  const t = good();
  t.message.keys = Array.from({ length: 65 }, (_, i) => ({ pubkey: "0x" + i.toString(16).padStart(64, "0") }));
  assert.ok(G.checkTypedData(t, { account: ACCOUNT, networkId: NETWORK.id }).some((p) => /more than 64/.test(p)));
});

test("join codes: the other computer's line, for this account and network only", () => {
  const r = G.parseKeyCode(`  ${N0.join_code}\n`, ACCOUNT, [], NETWORK);
  assert.ok("pubkey" in r, JSON.stringify(r));
  if ("pubkey" in r) {
    assert.equal(r.pubkey, V.serving_keys[1].pubkey);
    assert.deepEqual(JSON.parse(r.code), JSON.parse(N0.join_code), "passed on whole, its network included");
  }
  const other = G.parseKeyCode(N0.join_code, "0x" + "ab".repeat(20), [], NETWORK);
  assert.ok("err" in other && /This join code is for 0xcd2a/.test(other.err), JSON.stringify(other));
  const elsewhere = G.parseKeyCode(N1.join_code, ACCOUNT, [], NETWORK);
  assert.ok("err" in elsewhere && elsewhere.err === `This join code is for another network. Make it again once the other computer is on ${NETWORK.name}.`, JSON.stringify(elsewhere));
  const old = JSON.parse(N0.join_code);
  delete old.networkId;
  const unnamed = G.parseKeyCode(JSON.stringify(old), ACCOUNT, [], NETWORK);
  assert.ok("err" in unnamed && /names no network/.test(unnamed.err), "a code from before codes named a network");
  const listed = G.parseKeyCode(N0.join_code, ACCOUNT, [V.serving_keys[1].pubkey.toUpperCase().replace("0X", "0x")], NETWORK);
  assert.ok("err" in listed && /already listed/.test(listed.err));
  assert.ok("err" in G.parseKeyCode(G.keyCode(V.serving_keys[1].pubkey), ACCOUNT, [], NETWORK), "an 8-character code");
  assert.ok("err" in G.parseKeyCode("{\"pubkey\": \"0x12\"}", ACCOUNT, [], NETWORK));
  assert.ok("err" in G.parseKeyCode("", ACCOUNT, [], NETWORK));
});

test("pasted signatures and addresses", () => {
  const sig = N0.wallet_signature;
  assert.equal(G.pastedSignature(` ${sig.toUpperCase().replace("0X", "0x")} `), sig);
  assert.equal(G.pastedSignature(sig.slice(0, -2) + "00"), sig.slice(0, -2) + "1b", "v 0 is 27");
  assert.equal(G.pastedSignature(sig.slice(0, -2) + "01"), sig.slice(0, -2) + "1c", "v 1 is 28");
  assert.equal(G.pastedSignature("0x1234"), null);
  assert.equal(G.pastedAddress(`ethereum:${ACCOUNT.toUpperCase().replace("0X", "0x")}@1`), ACCOUNT);
  assert.equal(G.pastedAddress("no address"), null);
});

test("the page keeps app keys only, never the owner token", () => {
  assert.equal(keyProblem(""), null);
  assert.equal(keyProblem("6529ai_abc"), null);
  const owner = "A".repeat(52);
  assert.match(String(keyProblem(owner)), /isn't an app key/);
  assert.match(String(keyProblem(`  ${owner} `)), /6529-ai-cli open/);
});

test("acceptReply: an answer applies only to the flow and the request it answers", () => {
  /** @type {G.Flow} */
  const g = { phase: "review", req: 2, draftReq: 3 };
  assert.deepEqual(G.acceptReply(g, g, 2, "x"), { apply: true, log: null });
  assert.equal(G.acceptReply({ phase: "connect" }, g, 2, "x").apply, false, "a cancelled flow");
  assert.equal(G.acceptReply(g, g, 1, "x").apply, false, "an older request");
  assert.equal(G.acceptReply(g, g, null, "x").apply, true, "no request to match");
  assert.equal(G.acceptReply(g, g, 2, "x", "draftReq").apply, false, "a draft another draft replaced");
  assert.equal(G.acceptReply(g, g, 3, "x", "draftReq").apply, true);
});

// ---------------------------------------------------------------- the flow, with a wallet and a service the test drives

const settle = async () => { for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0)); };
const quiet = console.warn;

/** A wallet whose signature comes back when the test says. */
function wallet() {
  /** @type {{ ok: (v: unknown) => void, no: (e: unknown) => void }[]} */
  const pending = [];
  /** @type {G.Wallet} */
  const w = {
    info: { uuid: "mm", name: "MetaMask", icon: null },
    provider: { request: ({ method }) => (method === "eth_signTypedData_v4" ? new Promise((ok, no) => pending.push({ ok, no })) : Promise.resolve([ACCOUNT])) },
  };
  return { w, pending };
}

/**
 * The service as the flow calls it: drafts the vector's typed data (the
 * first network's, unless `drafts` names another), and keeps a signature
 * unless `refuse` says otherwise.
 * @param {{ refuse?: () => unknown, hold?: Promise<void>, drafts?: any }} [o]
 */
function service(o = {}) {
  /** @type {[string, unknown][]} */
  const sent = [];
  const n = o.drafts || N0;
  /** @type {G.Actions} */
  const A = {
    rerender: () => {},
    granted: () => {},
    call: async (path, _method, body) => {
      sent.push([path, body]);
      if (path === "/ai/v1/account/draft") {
        if (o.hold) await o.hold;
        return { account: ACCOUNT, network: { name: n.name, id: n.network_id }, authVersion: 1, typedData: JSON.stringify(n.typed_data), digest: n.grant_hash, keys: [] };
      }
      if (o.refuse) throw o.refuse();
      return { account: ACCOUNT, authVersion: 1, keys: [], grantHash: N0.grant_hash, signedAt: 1, published: false };
    },
  };
  return { A, sent, submits: () => sent.filter(([p]) => p === "/ai/v1/account/authorization") };
}

/** @returns {G.GrantState} */
const linking = () => ({ plan: { variant: "link", account: null, keys: V.serving_keys.map((/** @type {any} */ k) => k.pubkey), version: null, network: NETWORK } });

test("the flow: connect, draft, check, sign, and the signature goes to the service", async () => {
  const { w, pending } = wallet();
  const { A, sent, submits } = service();
  const S = linking();
  await G.connect(S, A, w);
  assert.equal(G.flow(S).phase, "review", JSON.stringify(G.flow(S).draft));
  assert.deepEqual(sent[0], ["/ai/v1/account/draft", { account: ACCOUNT, keys: S.plan && S.plan.keys }]);
  G.sign(S, A);
  await settle();
  assert.equal(G.flow(S).phase, "signing");
  G.sign(S, A);
  await settle();
  assert.equal(pending.length, 1, "a second press while the wallet is open opens no second request");
  pending[0].ok(N0.wallet_signature);
  await settle();
  assert.equal(G.flow(S).phase, "done");
  assert.deepEqual(submits()[0][1], { account: ACCOUNT, authVersion: 1, signature: N0.wallet_signature });
});

test("a draft the page's check refuses never reaches the wallet", async () => {
  const { w, pending } = wallet();
  const { A } = service();
  const S = linking();
  if (S.plan) S.plan.keys = [V.serving_keys[0].pubkey];
  await G.connect(S, A, w);
  assert.equal(G.flow(S).phase, "refused", "the service drafted a key not asked for");
  G.sign(S, A);
  await settle();
  assert.equal(pending.length, 0);
});

test("a draft for another network than the page's never reaches the wallet", async () => {
  const { w, pending } = wallet();
  const { A } = service({ drafts: N1 });
  const S = linking();
  await G.connect(S, A, w);
  const g = G.flow(S);
  assert.equal(g.phase, "refused");
  assert.deepEqual(g.draft && g.draft.problems, ["it is for another network than this computer's"]);
  G.sign(S, A);
  await settle();
  assert.equal(pending.length, 0);
});

test("a signature that comes back after Cancel is never submitted", async () => {
  console.warn = () => {};
  try {
    const { w, pending } = wallet();
    const { A, submits } = service();
    const S = linking();
    await G.connect(S, A, w);
    G.sign(S, A);
    await settle();
    G.resetFlow(S); // Cancel
    const fresh = S.gf;
    pending[0].ok(N0.wallet_signature);
    await settle();
    assert.equal(submits().length, 0, "nothing submitted");
    assert.equal(S.gf, fresh);
    assert.equal(G.flow(S).phase, "connect", "the new flow stays where it is");
  } finally { console.warn = quiet; }
});

test("a draft that comes back after Cancel never reaches the new flow", async () => {
  console.warn = () => {};
  try {
    /** @type {() => void} */
    let release = () => {};
    const hold = new Promise((/** @type {(v: void) => void} */ r) => { release = r; });
    const { w } = wallet();
    const { A } = service({ hold });
    const S = linking();
    const going = G.connect(S, A, w);
    await settle();
    G.resetFlow(S);
    const fresh = S.gf;
    release();
    await going;
    assert.equal(S.gf, fresh);
    assert.equal(G.flow(S).phase, "connect");
    assert.equal(G.flow(S).draft, undefined);
  } finally { console.warn = quiet; }
});

test("a refusal after the wallet signed says the wallet signed, never 'Nothing was signed.'", async () => {
  const { w, pending } = wallet();
  const { A, submits } = service({ refuse: () => Object.assign(new Error("the signature is by 0x1111, not by 0xcd2a"), { status: 400 }) });
  const S = linking();
  await G.connect(S, A, w);
  G.sign(S, A);
  await settle();
  pending[0].ok(N0.wallet_signature);
  await settle();
  assert.equal(submits().length, 1);
  const g = G.flow(S);
  assert.equal(g.phase, "error");
  assert.equal(g.afterSign, true);
  assert.equal(g.noAnswer, false);
  assert.match(String(g.msg), /not by 0xcd2a/);
});

test("a wallet that refuses before signing: nothing was signed", async () => {
  const { w, pending } = wallet();
  const { A, submits } = service();
  const S = linking();
  await G.connect(S, A, w);
  G.sign(S, A);
  await settle();
  pending[0].no(Object.assign(new Error("User rejected the request."), { code: 4001 }));
  await settle();
  assert.equal(G.flow(S).phase, "rejected");
  assert.equal(submits().length, 0);
});

test("a change to the account's keys needs the account's own wallet", async () => {
  const { w } = wallet();
  const { A, sent } = service();
  /** @type {G.GrantState} */
  const S = { plan: { variant: "stop", account: "0x" + "ab".repeat(20), keys: [V.serving_keys[0].pubkey], version: 3, network: NETWORK } };
  await G.connect(S, A, w);
  assert.equal(G.flow(S).phase, "wrongacct");
  assert.equal(sent.length, 0, "nothing drafted");
});

test("a link keeps the account's other keys when its own wallet signs", async () => {
  const { w } = wallet();
  const { A, sent } = service();
  /** @type {G.GrantState} */
  const S = { plan: { variant: "link", account: null, keys: [V.serving_keys[0].pubkey], version: null, network: NETWORK, keep: { account: ACCOUNT, keys: [V.serving_keys[1].pubkey] } } };
  await G.connect(S, A, w);
  assert.deepEqual(sent[0][1], { account: ACCOUNT, keys: [V.serving_keys[0].pubkey, V.serving_keys[1].pubkey] });
  assert.equal(G.flow(S).phase, "review");
});
