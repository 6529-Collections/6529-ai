// @ts-check
// The signing flow for the account's authorization of serving keys: the
// service drafts the EIP-712 typed data, the browser's own wallet signs it
// (EIP-1193; wallets found by EIP-6963), and the page posts the signature
// back. Nothing goes through 6529 or any other server, and the page only
// ever calls eth_requestAccounts and eth_signTypedData_v4.
//
// The 6529 validator's grant.js, changed where 6529 AI differs: its
// domain name and purpose sentence, a networkId in the message that names
// the one network the keys serve on, keys with no shares, no reference
// block, no network to look the account up on, and this page's el() in
// place of the validator's h(). The validator's code is Apache-2.0, and
// crates/ai-web/copied.tsv names the source commit and every change.

import { tr } from "./language.js";
import { el, icon } from "./page.js";
import { howBox } from "./ui.js";

// The authorization's fixed parts (ai-keys' provisional.rs). The page
// checks the service's draft against them before any wallet sees it.
export const PURPOSE = "These keys may serve 6529 AI offers for this account and nothing else. They cannot move NFTs or funds.";
export const DOMAIN_NAME = "6529 AI";
export const DOMAIN_VERSION = "1";
// registryDomain("6529-ai"): the salt names the network family, so an
// authorization counts for 6529 AI only. The message's networkId names
// the one network within it, so it counts on that network only.
export const SALT = "0x01f526c73688025024ae60ff78aaf44cb0b2a5e53dac8176aff293f02c3f3004";
const GRANT_TYPE = [["purpose", "string"], ["account", "address"], ["networkId", "bytes32"], ["authVersion", "uint64"], ["keys", "ServingKey[]"]];
const KEY_TYPE = [["pubkey", "bytes"]];
const ADDRESS = /^0x[0-9a-fA-F]{40}$/;
/** The most keys an authorization lists: one per computer. */
export const MAX_KEYS = 64;

/** @param {unknown} x */
export const hex = (x) => String(x || "").replace(/^0x/i, "").toLowerCase();
/** @param {unknown} x */
export const short = (x, a = 4, b = 4) => { const t = hex(x); return t.length <= a + b ? "0x" + t : `0x${t.slice(0, a)}...${t.slice(-b)}`; };
/** A key's code: the last 8 hex digits of its public key. @param {unknown} pubkey */
export const keyCode = (pubkey) => hex(pubkey).slice(-8);
/** @param {unknown} a @param {unknown} b */
export const sameKey = (a, b) => String(a || "").toLowerCase() === String(b || "").toLowerCase();

/**
 * Checks a draft before it goes to the wallet. Returns a list of problems;
 * empty means it is exactly a 6529 AI authorization for `o.account` on the
 * network whose NETWORK_ID is `o.networkId`, listing the keys whose codes
 * are `o.codes` (all of them, and only them, with `o.exact`).
 * @param {unknown} typed
 * @param {{ account: string | null, networkId: string | null, codes?: string[] | null, exact?: boolean }} o
 * @returns {string[]}
 */
export function checkTypedData(typed, o) {
  const p = [];
  if (!typed || typeof typed !== "object") return [tr("it isn't EIP-712 typed data")];
  /** @type {any} */
  const t0 = typed;
  if (t0.primaryType !== "ServingGrant") p.push(tr`its primaryType is ${JSON.stringify(t0.primaryType)}, not ServingGrant`);
  const d = t0.domain || {};
  const dk = Object.keys(d).sort().join(",");
  if (dk !== "name,salt,version") p.push(tr`its domain has ${dk || tr("no fields")}; an authorization's has only name, version and salt`);
  if (d.name !== DOMAIN_NAME) p.push(tr`its domain name is ${JSON.stringify(d.name)}`);
  if (d.version !== DOMAIN_VERSION) p.push(tr`its domain version is ${JSON.stringify(d.version)}`);
  if (!/^0x[0-9a-f]{64}$/i.test(String(d.salt || ""))) p.push(tr("its domain salt isn't 32 bytes"));
  else if (String(d.salt).toLowerCase() !== SALT) p.push(tr("its domain salt isn't 6529 AI's"));
  const t = t0.types || {};
  /** @param {unknown} list @param {string[][]} want */
  const same = (list, want) => Array.isArray(list) && list.length === want.length && want.every(([n, ty], i) => list[i] && list[i].name === n && list[i].type === ty);
  if (!same(t.ServingGrant, GRANT_TYPE)) p.push(tr("its ServingGrant type isn't the authorization's"));
  if (!same(t.ServingKey, KEY_TYPE)) p.push(tr("its ServingKey type isn't the authorization's"));
  if (!same(t.EIP712Domain, [["name", "string"], ["version", "string"], ["salt", "bytes32"]])) p.push(tr("its EIP712Domain type isn't the authorization's"));
  const extra = Object.keys(t).filter((k) => !["EIP712Domain", "ServingGrant", "ServingKey"].includes(k));
  if (extra.length) p.push(tr`it defines other types: ${extra.join(", ")}`);
  const m = t0.message || {};
  if (m.purpose !== PURPOSE) p.push(tr("its purpose isn't the authorization's sentence, word for word"));
  if (!o.account || String(m.account || "").toLowerCase() !== o.account.toLowerCase()) p.push(tr`it is for ${m.account ? short(m.account) : tr("no account")}, not ${o.account ? short(o.account) : tr("the connected wallet")}`);
  if (!/^0x[0-9a-f]{64}$/i.test(String(m.networkId || ""))) p.push(tr("its networkId isn't 32 bytes"));
  else if (!o.networkId || hex(m.networkId) !== hex(o.networkId)) p.push(tr("it is for another network than this computer's"));
  if (!/^\d{1,20}$/.test(String(m.authVersion || ""))) p.push(tr("its authVersion isn't a number"));
  if (!Array.isArray(m.keys)) p.push(tr("it lists no keys array"));
  else {
    if (m.keys.length > MAX_KEYS) p.push(tr`it lists ${m.keys.length} keys, more than ${MAX_KEYS}`);
    for (const k of m.keys) if (!/^0x[0-9a-f]{64}$/i.test(String((k && k.pubkey) || ""))) p.push(tr("a key in it isn't a 32-byte public key"));
    if (o.codes) {
      const got = m.keys.map((/** @type {any} */ k) => keyCode(k && k.pubkey));
      const missing = o.codes.filter((c) => !got.includes(c));
      if (missing.length) p.push(tr`it doesn't list ${missing.join(", ")}`);
      if (o.exact && got.length !== o.codes.length) p.push(tr`it lists ${got.length} keys, not ${o.codes.length}`);
    }
  }
  return p;
}

/**
 * A pasted signature in the form the service takes: 0x and 130 lowercase
 * hex, v as 27 or 28 (a wallet that gives 0 or 1 means the same), or null.
 * @param {unknown} text
 */
export function pastedSignature(text) {
  const t = String(text || "").replace(/\s+/g, "").replace(/^0x/i, "").toLowerCase();
  if (!/^[0-9a-f]{130}$/.test(t)) return null;
  const v = t.slice(128);
  return `0x${t.slice(0, 128)}${v === "00" ? "1b" : v === "01" ? "1c" : v}`;
}

/**
 * A wallet address in what was pasted ("ethereum:0x...@1", a line with the
 * address in it), lower case, or null.
 * @param {unknown} text
 */
export function pastedAddress(text) {
  const m = String(text || "").match(/0x[0-9a-fA-F]{40}(?![0-9a-fA-F])/);
  return m ? m[0].toLowerCase() : null;
}

/**
 * Another computer's join code, pasted: one line of JSON with its public
 * key, its proof that it holds the key, and the account and network it is
 * for. The service checks the proof itself when it drafts.
 * @param {unknown} text
 * @param {string | null} account
 * @param {string[]} [listed] The public keys already listed.
 * @param {{ name: string, id: string } | null} [network] This computer's network.
 * @returns {{ err: string } | { pubkey: string, code: string }}
 */
export function parseKeyCode(text, account, listed, network) {
  const t = String(text || "").trim();
  if (!t) return { err: tr("Paste the other computer's join code.") };
  if (/^[0-9a-f]{8}$/i.test(t)) return { err: tr("That's the key's 8-character code. Paste the whole join code, the long line the other computer shows.") };
  const a = t.indexOf("{"), b = t.lastIndexOf("}");
  /** @type {any} */
  let v = null;
  try { v = a >= 0 && b > a ? JSON.parse(t.slice(a, b + 1)) : null; } catch { v = null; }
  if (!v || typeof v !== "object") return { err: tr("That isn't a join code. Copy the whole line the other computer shows.") };
  const pubkey = String(v.pubkey || ""), pop = String(v.pop || ""), acct = String(v.account || ""), networkId = String(v.networkId || "");
  if (!/^0x[0-9a-f]{64}$/i.test(pubkey)) return { err: tr("The join code has no valid public key.") };
  if (!/^0x[0-9a-f]{128}$/i.test(pop)) return { err: tr("The join code has no valid proof that its computer holds the key.") };
  if (account && !sameKey(acct, account)) return { err: tr`This join code is for ${ADDRESS.test(acct) ? short(acct) : tr("another wallet")}. On the other computer, make it for ${short(account)}.` };
  if (!/^0x[0-9a-f]{64}$/i.test(networkId)) return { err: tr("The join code names no network. Make it again on the other computer.") };
  if (network && !sameKey(networkId, network.id)) return { err: tr`This join code is for another network. Make it again once the other computer is on ${network.name}.` };
  if ((listed || []).some((p) => sameKey(p, pubkey))) return { err: tr`Key ${keyCode(pubkey)} is already listed.` };
  return { pubkey, code: JSON.stringify({ pubkey, pop, account: acct, networkId }) };
}

// ---------------------------------------------------------------- the key code, as the validator draws it

/** @param {unknown} x */
const nibs = (x) => hex(x).split("").map((c) => parseInt(c, 16));
const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * Four solid segments with gaps, equal lightness. Each is drawn from two of
 * the key code's own 8 characters, in order, so the bars and the
 * characters beside them say the same thing.
 * @param {unknown} x
 */
export function stripes(x, w = 64, ht = 26) {
  const n = nibs(keyCode(x)), gap = w * 0.06, sw = (w - 3 * gap) / 4;
  const seg = [0, 1, 2, 3].map((i) => (n[i * 2] || 0) * 16 + (n[i * 2 + 1] || 0));
  const svg = document.createElementNS(SVG_NS, "svg");
  for (const [k, v] of Object.entries({ class: "stripes", viewBox: `0 0 ${w} ${ht}`, preserveAspectRatio: "none", "aria-hidden": "true" })) svg.setAttribute(k, v);
  seg.forEach((v, i) => {
    const r = document.createElementNS(SVG_NS, "rect");
    for (const [k, val] of Object.entries({ x: (i * (sw + gap)).toFixed(2), y: "0", width: sw.toFixed(2), height: String(ht), rx: (ht * 0.18).toFixed(1), fill: `oklch(66% 0.08 ${((v / 256) * 360).toFixed(1)})` })) r.setAttribute(k, val);
    svg.append(r);
  });
  return svg;
}

/** The key code as set everywhere, at one size: stripes, then the 8 characters. @param {unknown} pubkey */
export function keycode(pubkey) {
  return el("span", { className: "keycode" }, stripes(pubkey), el("span", { textContent: keyCode(pubkey) }));
}

// ---------------------------------------------------------------- wallets (EIP-6963)

/**
 * @typedef {{ request: (args: { method: string, params?: unknown[] }) => Promise<unknown> }} Provider
 * @typedef {{ info: { uuid: string, name: string, icon: string | null }, provider: Provider }} Wallet
 */

/** @type {Map<string, Wallet>} */
const wallets = new Map();
let listening = false;
let notify = () => {};
/**
 * Listens once and asks once; a wallet that announces later still shows.
 * A redraw follows only a wallet not seen before (announcements can come
 * back synchronously, inside the request).
 * @param {() => void} onChange
 */
export function discover(onChange) {
  notify = onChange;
  if (listening) return;
  listening = true;
  window.addEventListener("eip6963:announceProvider", (ev) => {
    /** @type {any} */
    const d = ev instanceof CustomEvent ? ev.detail : null;
    if (!d || !d.info || !d.provider || typeof d.provider.request !== "function" || !d.info.uuid) return;
    if (wallets.has(d.info.uuid)) return;
    wallets.set(d.info.uuid, d);
    window.setTimeout(() => notify(), 0);
  });
  window.dispatchEvent(new Event("eip6963:requestProvider"));
}
/** @returns {Wallet[]} */
export function foundWallets() {
  const list = [...wallets.values()];
  /** @type {any} */
  const w = window;
  if (!list.length && w.ethereum && typeof w.ethereum.request === "function") {
    list.push({ info: { uuid: "window.ethereum", name: "Browser wallet", icon: null }, provider: w.ethereum });
  }
  return list;
}
/** A wallet's icon: a data: image URI only, drawn as <img>, never as markup. @param {Wallet} w */
const walletIcon = (w) => (w.info.icon && /^data:image\/(png|svg\+xml|webp|jpeg|gif);/i.test(w.info.icon) ? el("img", { src: w.info.icon, alt: "" }) : el("span", { className: "wl other", textContent: (w.info.name || "?").slice(0, 1).toUpperCase() }));
/** @param {Flow} G */
export const walletName = (G) => (G.wallet ? G.wallet.info.name : tr("your wallet"));

// ---------------------------------------------------------------- the flow

/**
 * What the holder is doing: link this computer, add a computer by its
 * join code, stop one key, or stop every key. `account` is the wallet that
 * must sign, when the keys kept come from its authorization. `network` is
 * this computer's, which the draft must name. `keep`: keys a link keeps
 * when the wallet that connects is the one whose authorization lists them.
 * @typedef {{ variant: "link" | "add" | "stop" | "revoke", account: string | null, keys: string[], version: number | null,
 *   network: import("./api-types").GrantNetworkReply | null, keep?: { account: string, keys: string[] } }} Plan
 * @typedef {{ typed: any, text: string, digest: string, problems: string[] }} Draft
 * @typedef {{ phase: string, wallet?: Wallet, account?: string, draft?: Draft | null, msg?: string | null,
 *   reply?: import("./api-types").AuthorizationReply, req?: number, draftReq?: number, signed?: boolean,
 *   noAnswer?: boolean, afterSign?: boolean, x?: { sig: string, err: string | null } }} Flow
 * @typedef {{ gf?: Flow, plan: Plan | null }} GrantState
 * @typedef {{ rerender: () => void, call: (path: string, method: string, body?: unknown) => Promise<any>,
 *   granted: (reply: import("./api-types").AuthorizationReply) => void }} Actions
 */

/** @param {GrantState} S @returns {Flow} */
export function flow(S) {
  if (!S.gf) S.gf = { phase: "connect" };
  return S.gf;
}
/** @param {GrantState} S */
export function resetFlow(S) {
  S.gf = { phase: "connect" };
}
/**
 * Each async step holds the flow it started in, and a wallet signature
 * also the request it answers. Its answer applies only while both are
 * current: after Cancel, Use another wallet or leaving the page, a late
 * answer is dropped and logged, never applied to the new flow and never
 * submitted. Pure, for the tests.
 * @param {Flow | undefined} current
 * @param {Flow} G
 * @param {number | null} req
 * @param {string} what
 * @param {"req" | "draftReq"} [kind]
 */
export function acceptReply(current, G, req, what, kind = "req") {
  if (current !== G) return { apply: false, log: `${what}: its flow was cancelled` };
  if (req != null && G[kind] !== req) return { apply: false, log: `${what}: a newer request replaced it` };
  return { apply: true, log: null };
}
/**
 * @param {GrantState} S @param {Flow} G @param {number | null} req @param {string} what
 * @param {"req" | "draftReq"} [kind]
 */
function live(S, G, req, what, kind) {
  const r = acceptReply(S.gf, G, req, what, kind);
  if (!r.apply && typeof console !== "undefined") console.warn(`grant flow: ${r.log}; dropped`);
  return r.apply;
}
// The wallet's requests ("req") and the drafts ("draftReq") are counted
// apart: a second draft in one flow makes the first one's answer stale.
/** @param {Flow} G @param {"req" | "draftReq"} [kind] */
const nextReq = (G, kind = "req") => (G[kind] = (G[kind] || 0) + 1);

/**
 * Connects a wallet, then drafts: the account is the wallet's.
 * @param {GrantState} S @param {Actions} A @param {Wallet} w
 */
export async function connect(S, A, w) {
  const G = flow(S);
  const req = nextReq(G);
  Object.assign(G, { wallet: w, phase: "checking", msg: null });
  A.rerender();
  try {
    const accounts = await w.provider.request({ method: "eth_requestAccounts" });
    if (!live(S, G, req, tr("the wallet's account"))) return;
    const a = Array.isArray(accounts) && accounts[0] ? String(accounts[0]) : "";
    if (!ADDRESS.test(a)) throw Object.assign(new Error(tr("The wallet gave no account.")), { code: -1 });
    G.account = a.toLowerCase();
    await proceed(S, A, G);
  } catch (e) {
    if (live(S, G, null, tr("an error"))) mapError(S, A, e, G);
  }
}

/** @param {GrantState} S @param {Actions} A @param {Flow} G */
async function proceed(S, A, G) {
  const plan = S.plan;
  if (!plan) return;
  // A change to the account's keys keeps them only from the wallet whose
  // authorization lists them: their proofs are made for that wallet.
  if (plan.account && !sameKey(plan.account, G.account)) {
    G.phase = "wrongacct";
    return A.rerender();
  }
  await draft(S, A, G);
}

/** @param {GrantState} S @param {Actions} A @param {Flow} [G] */
export async function draft(S, A, G = flow(S)) {
  const plan = S.plan;
  if (!plan || !G.account) return;
  const dreq = nextReq(G, "draftReq");
  try {
    const kept = plan.keep && sameKey(plan.keep.account, G.account) ? plan.keep.keys : [];
    const keys = [...plan.keys, ...kept.filter((k) => !plan.keys.some((p) => sameKey(p, k)))];
    const r = await A.call("/ai/v1/account/draft", "POST", plan.variant === "revoke" ? { account: G.account, revoke: true } : { account: G.account, keys });
    // A draft for a flow that is gone, or one a newer draft replaced,
    // never reaches the review: its keys and version are another's.
    if (!live(S, G, dreq, tr("the draft"), "draftReq")) return;
    let typed = null;
    try { typed = JSON.parse(r.typedData); } catch { /* checked below */ }
    const codes = plan.variant === "revoke" ? [] : keys.map((k) => keyCode(k.trim().startsWith("{") ? JSON.parse(k).pubkey : k));
    const problems = checkTypedData(typed, { account: G.account, networkId: plan.network ? plan.network.id : null, codes, exact: true });
    G.draft = { typed, text: String(r.typedData), digest: String(r.digest), problems };
    G.phase = problems.length ? "refused" : "review";
  } catch (e) {
    if (!live(S, G, dreq, tr("the draft's error"), "draftReq")) return;
    G.phase = "error";
    G.msg = e instanceof Error ? e.message : String(e);
  }
  A.rerender();
}

/** @param {GrantState} S @param {Actions} A */
export async function sign(S, A) {
  const G = flow(S);
  if (!G.draft || G.draft.problems.length || G.phase === "signing" || !G.wallet) return;
  const req = nextReq(G);
  G.phase = "signing";
  A.rerender();
  try {
    const signature = await G.wallet.provider.request({ method: "eth_signTypedData_v4", params: [G.account, G.draft.text] });
    // Never submitted for a flow that was cancelled or a request another
    // replaced.
    if (!live(S, G, req, tr("the wallet's signature")) || G.phase !== "signing") return;
    await submitSigned(S, A, String(signature), G);
  } catch (e) {
    if (!live(S, G, req, tr("the wallet's answer"))) return;
    if (G.signed || G.phase === "signing") mapError(S, A, e, G);
    else if (typeof console !== "undefined") console.warn("grant flow: the wallet's answer came after the step moved on; dropped");
  }
}

/**
 * The wallet's signature to the service, which checks it against its own
 * draft and keeps it; then the receipt.
 * @param {GrantState} S @param {Actions} A @param {string} signature @param {Flow} [G]
 */
export async function submitSigned(S, A, signature, G = flow(S)) {
  if (!G.draft) return;
  const version = Number(G.draft.typed.message.authVersion);
  // From here on a failure is after the wallet signed: the words say so.
  G.signed = true;
  G.noAnswer = false;
  let reply;
  try {
    reply = await A.call("/ai/v1/account/authorization", "POST", { account: G.account, authVersion: version, signature });
  } catch (e) {
    G.noAnswer = !(e && typeof e === "object" && "status" in e && e.status);
    throw e;
  }
  G.reply = reply;
  G.phase = "done";
  if (!live(S, G, null, tr("the receipt"))) return;
  A.granted(reply);
}

/**
 * Wallet errors.
 * @param {GrantState} S @param {Actions} A @param {unknown} e @param {Flow} [G]
 */
function mapError(S, A, e, G = flow(S)) {
  /** @type {any} */
  const x = e;
  const code = x && x.code;
  const msg = (x && x.message) || String(e);
  // After the wallet signed, the error is the service's, never the
  // wallet's, and something was signed.
  G.afterSign = !!G.signed;
  if (G.afterSign) { G.phase = "error"; G.msg = G.noAnswer ? tr("Keys shows whether it took the authorization.") : msg; }
  else if (code === 4001) G.phase = "rejected";
  else if (code === 4100 || code === 4200 || code === -32601 || /salt|chainid|chain id|domain/i.test(msg)) G.phase = "unsupported";
  else if (x && x.status) { G.phase = "error"; G.msg = msg; }
  else { G.phase = "error"; G.msg = tr`${walletName(G)} returned an error: ${msg}. Nothing was signed.`; }
  A.rerender();
}

// ---------------------------------------------------------------- what the page draws

/** @param {Plan | null} plan */
const nPlanned = (plan) => (!plan ? 1 : plan.variant === "revoke" ? 0 : plan.keys.length);

/**
 * The How? under the purpose sentence: what "these keys" are.
 * @param {Plan | null} plan
 * @param {string} name
 */
export const purposeHow = (plan, name) => {
  const n = nPlanned(plan);
  const these = !n ? tr`"These keys" are the keys listed under it in ${name}. Here there are none, so no key may serve for your account.`
    : n > 1 ? tr`"These keys" are the keys listed under it in ${name}, here your computers' serving keys.` : tr`"These keys" are the keys listed under it in ${name}, here only this computer's.`;
  return howBox(`${these}${n ? tr(" Signing allows nothing beyond the sentence.") : ""}`, tr("What it means"));
};
/** The purpose sentence as the wallet shows it. @param {Plan | null} plan @param {string} name */
export const promise = (plan, name) => el("div", { className: "promise" }, el("span", { className: "label mb8", textContent: tr("Your wallet will show this sentence") }), el("q", { textContent: PURPOSE }), purposeHow(plan, name));
/** Who can see the authorization, behind a How?. */
const publicHow = () => howBox(tr("The authorization lists this wallet and its serving keys, never where you are, and it can't move anything. While this computer serves on the network, its provider document gives it to every peer."), tr("Who sees it"));

/**
 * The drawn wallet request: an inert, dashed, labelled preview, built from
 * the typed data the service returned (never from local state).
 * @param {Flow} G @param {Plan | null} plan
 */
export function preview(G, plan) {
  const t = G.draft && G.draft.typed;
  const m = (t && t.message) || {};
  /** @type {any[] | null} */
  const keys = Array.isArray(m.keys) ? m.keys : plan && plan.variant !== "revoke" && plan.keys.length ? plan.keys.filter((k) => !k.trim().startsWith("{")).map((pubkey) => ({ pubkey })) : null;
  const name = walletName(G);
  const W = G.wallet ? G.wallet.info.name : tr("Your wallet");
  const n = m.authVersion ? Number(m.authVersion) : null;
  /** @param {string} words @param {string} [field] */
  const lab = (words, field) => el("span", {}, words, field ? el("code", { className: "fld", textContent: field }) : null);
  /** @param {string} x */
  const placeholder = (x) => el("div", { className: "ph", textContent: x });
  /** @param {any} p @param {number} i @param {any[]} all */
  const k = (p, i, all) => el("div", { className: "wf" }, lab(all.length === 1 ? tr`Key ending ${keyCode(p.pubkey)}` : tr`Key ${i + 1}, ending ${keyCode(p.pubkey)}`),
    el("div", { className: "mono" }, `0x${hex(p.pubkey).slice(0, 6)}...${hex(p.pubkey).slice(-12, -8)}`, el("span", { className: "hl", textContent: keyCode(p.pubkey) })));
  const none = el("div", { className: "wf" }, lab(tr("Keys")), el("div", {}, tr("None"), el("em", { textContent: tr`${W} starts every authorization with "These keys may serve...". Here no key follows, so none may.` })));
  const salt = t && t.domain && t.domain.salt ? String(t.domain.salt) : SALT;
  const nid = m.networkId ? String(m.networkId) : plan && plan.network ? plan.network.id : "";
  const netName = plan && plan.network ? plan.network.name : "";
  return el("details", { className: "why prevwrap" }, el("summary", { textContent: tr`What ${name} will show` }), el("div", { className: "wwin preview mt8", "aria-label": tr`Preview of the request ${name} will show` },
    el("div", { className: "wbar" }, G.wallet ? walletIcon(G.wallet) : el("span", { className: "wl none" }, icon("wallet", "")), tr`${W} · Signature request`, el("span", { className: "tag push", textContent: tr("Preview") })),
    el("div", { className: "wbody" },
      el("div", { className: "wf" }, lab(tr("Request from")), el("div", {}, location.host, el("em", { textContent: tr("this computer") }))),
      el("div", { className: "wf" }, lab(tr("What it allows")), el("div", { textContent: PURPOSE })),
      ...(keys ? (keys.length ? keys.map(k) : [none]) : [el("div", { className: "wf" }, lab(tr("Key")), placeholder(tr("This computer's key, once you connect")))]),
      el("details", { className: "why wfold" }, el("summary", { textContent: tr`Everything ${name} shows` }),
        el("p", { className: "cap mt8", textContent: tr`${W} also shows a technical name in grey beside each line. You don't need to check them.` }),
        el("div", { className: "wf" }, lab(tr("Message")), el("div", { textContent: tr`${DOMAIN_NAME} · version ${DOMAIN_VERSION}` })),
        el("div", { className: "wf" }, lab(tr("Program"), "salt"), el("div", { className: "mono" }, `${salt.slice(0, 10)}...${salt.slice(-8)}`, el("em", { textContent: tr("6529 AI only") }))),
        el("div", { className: "wf" }, lab(tr("Network"), "networkId"), nid ? el("div", { className: "mono" }, `${nid.slice(0, 10)}...${nid.slice(-8)}`, el("em", { textContent: netName ? tr`${netName} only` : tr("this network only") })) : placeholder(tr("this computer's network"))),
        el("div", { className: "wf" }, lab(tr("Account"), "account"), G.account || (plan && plan.account) ? el("div", { className: "mono", textContent: G.account || (plan && plan.account) || "" }) : placeholder(tr("the wallet you connect"))),
        el("div", { className: "wf" }, lab(n ? tr`Authorization #${n}` : "Authorization", "authVersion"), n ? el("div", { textContent: n > 1 ? tr`Replaces #${n - 1}.` : tr("Your first authorization.") }) : placeholder(tr("set when you connect"))))),
    el("p", { className: "wnote", textContent: tr`You press Sign in ${name} itself.` })));
}

/**
 * The two things to check in the wallet, before the button that opens it.
 * @param {Flow} G @param {string[]} pubkeys @param {Plan | null} plan
 */
export function checkCard(G, pubkeys, plan) {
  const name = walletName(G);
  if (plan && plan.variant === "revoke") {
    return el("div", { className: "card tight bad-card mb16" }, el("b", { textContent: tr("From when it is published, no key serves for your account.") }),
      howBox(tr("Stopping doesn't touch your NFTs, funds or wallets, or anything on Ethereum."), tr("What stays")));
  }
  const host = location.hostname || String(location.host || "").replace(/:\d+$/, "");
  return el("div", { className: "card tight you mb16 check1" },
    el("b", { textContent: tr`Two things to check in ${name}` }),
    el("div", { className: "spread wrapgap mt8" }, el("p", { className: "small dim", textContent: `1. ${pubkeys.length > 1 ? tr("In this order, the keys end in") : tr("The key ends in")}` }),
      el("div", { className: "stack" }, ...pubkeys.map((p) => keycode(p)))),
    el("p", { className: "cap mt8" }, tr("2. At the top, "), name, tr(" shows who asked. It should start with "), el("b", { textContent: host }), tr(", this computer. If not, press Reject.")));
}

/**
 * What was signed: authorization #n, its network and keys, and that it is
 * kept here.
 * @param {Flow} G @param {Plan | null} plan
 */
export function receiptCard(G, plan) {
  const t = G.draft && G.draft.typed;
  const m = (t && t.message) || {};
  /** @type {any[]} */
  const keys = Array.isArray(m.keys) ? m.keys : [];
  return el("div", { className: "card receiptcard" }, el("div", { className: "spread" }, el("span", { className: "label m0", textContent: tr("Signed") }), el("span", { className: "mark ok" }, icon("check"), tr("Kept on this computer"))),
    el("dl", { className: "kv mt12", dataset: { words: "data" } },
      el("dt", { textContent: tr("Authorization") }), el("dd", { textContent: `#${m.authVersion != null ? Number(m.authVersion) : ""}` }),
      el("dt", { textContent: tr("Network") }), el("dd", { textContent: plan && plan.network ? plan.network.name : short(m.networkId, 6, 4) }),
      el("dt", { textContent: tr("Account") }), el("dd", { className: "mono", textContent: short(G.account) }),
      el("dt", { textContent: keys.length === 1 ? tr("Key") : tr("Keys") }), el("dd", { textContent: keys.length ? keys.map((k) => keyCode(k.pubkey)).join(", ") : tr("none") }),
      el("dt", { textContent: tr("Published") }), el("dd", { textContent: tr("Not yet") })));
}

/**
 * The signing tool's way: the message saved as a file, and the signature
 * pasted back. For a hardware wallet that a browser wallet can't reach, or
 * Foundry's `cast wallet sign --data --from-file`.
 * @param {GrantState} S @param {Actions} A @param {Flow} G
 */
function signingTool(S, A, G) {
  const X = G.x || (G.x = { sig: "", err: null });
  const d = G.draft;
  if (!d) return null;
  const save = () => {
    const url = URL.createObjectURL(new Blob([d.text], { type: "application/json" }));
    const a = el("a", { href: url, download: "authorization.json" });
    document.body.append(a);
    a.click();
    a.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 10000);
  };
  const sigIn = el("input", { type: "text", spellcheck: false, id: "offsig", className: "input", placeholder: tr("0x... the signature (130 characters after 0x)"), value: X.sig, "aria-label": tr("The signature") });
  sigIn.addEventListener("input", () => { X.sig = sigIn.value.trim(); });
  const send = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("check", ""), el("span", { textContent: tr("Send the signature") }));
  send.addEventListener("click", async () => {
    const sig = pastedSignature(X.sig);
    if (!sig) { X.err = tr("A signature is 0x and 130 characters."); return A.rerender(); }
    X.err = null;
    try { await submitSigned(S, A, sig, G); } catch (e) {
      if (!live(S, G, null, tr("the service's answer"))) return;
      G.signed = false;
      X.err = e instanceof Error ? e.message : String(e);
      A.rerender();
    }
  });
  const saveBtn = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("down", ""), el("span", { textContent: tr("Save the message") }));
  saveBtn.addEventListener("click", save);
  return el("details", { className: "ways mt16" }, el("summary", { textContent: tr("A hardware wallet or a signing tool") }),
    el("div", { className: "mt8" },
      el("p", { className: "cap" }, tr("Most hardware wallets show the words. If yours shows only a long code, check that it starts "), el("span", { className: "mono", textContent: d.digest.slice(0, 10) }), tr(" and ends "), el("span", { className: "mono", textContent: d.digest.slice(-8) }), "."),
      el("p", { className: "small mt12", textContent: tr("With a signing tool: 1. Save the message, authorization.json. 2. Sign it with your tool and your wallet. 3. Paste the signature here.") }),
      el("div", { className: "btns mt8" }, saveBtn),
      el("div", { className: "input mt12" }, sigIn),
      X.err ? el("p", { className: "small bad mt8", role: "alert", textContent: X.err }) : null,
      el("div", { className: "btns mt8" }, send)));
}

/**
 * The flow's body for the phase it is in: {main, side, h1, lede}.
 * @param {GrantState} S @param {Actions} A
 * @param {{ cancel: () => void, back: () => void }} o
 */
export function grantBody(S, A, o) {
  const G = flow(S);
  const plan = S.plan;
  const name = walletName(G);
  const list = foundWallets();
  discover(() => { if (G.phase === "connect") A.rerender(); });
  /** @type {string[]} */
  const pubkeys = G.draft && G.draft.typed && Array.isArray(G.draft.typed.message.keys) ? G.draft.typed.message.keys.map((/** @type {any} */ k) => String(k.pubkey)) : [];
  const codes = pubkeys.map(keyCode);
  /** @param {string} label @param {() => void} on @param {string} [cls] @param {string} [iconName] */
  const btnOf = (label, on, cls = "btn-primary", iconName) => {
    const b = el("button", { type: "button", className: `btn ${cls}` }, iconName ? icon(iconName, "") : null, el("span", { textContent: label }));
    b.addEventListener("click", on);
    return b;
  };
  const again = () => { resetFlow(S); A.rerender(); };
  /** @type {import("./page.js").Child[]} */
  let main = [];
  /** @type {import("./page.js").Child[]} */
  let side = [];
  /** @type {string | null} */
  let h1 = null;
  /** @type {string | null} */
  let lede = null;
  switch (G.phase) {
    case "connect": case "checking": {
      const wl = list.length
        ? el("div", { className: "wallets" }, ...list.map((w) => {
          const b = el("button", { type: "button", className: "wallet", disabled: G.phase === "checking" }, walletIcon(w), el("span", {}, w.info.name, G.phase === "checking" && G.wallet === w ? el("small", { textContent: tr("asking...") }) : null));
          b.addEventListener("click", () => connect(S, A, w));
          return b;
        }))
        : el("p", { className: "small", textContent: tr("No wallet found in this browser. Open this page in the browser that has your wallet: 6529-ai-cli open prints a sign-in link for it.") });
      main = [promise(plan, name),
        el("div", { className: "card tight mt24 mb16", dataset: { answer: "" } }, el("span", { className: "label", textContent: tr("Your wallet") }), wl),
        el("p", { className: "cap", textContent: plan && plan.account ? tr`Connect ${short(plan.account)}, the wallet that signed authorization #${plan.version || ""}.` : tr("Use the wallet whose 6529 account this computer serves.") }),
        publicHow(),
        el("details", { className: "ways mt16" }, el("summary", { textContent: tr("Your phone") }), el("p", { className: "small mt8", textContent: tr`Not built. Signing on a phone needs a page at ${"6529.io/ai/authorize"}, which doesn't exist yet. Use a browser wallet, or a hardware wallet through it.` }))];
      side = [preview(G, plan)];
      break;
    }
    case "review": case "signing": {
      const waiting = G.phase === "signing";
      main = [waiting ? null : promise(plan, name), el("div", { className: "mt20 reviewact" },
        waiting ? el("div", { className: "card tight row mb16 waitcard", role: "status", dataset: { answer: "" } }, icon("busy", "g you"), el("div", { className: "grow" }, el("b", { textContent: tr`Waiting for ${name}...` }), el("p", { className: "small dim" }, ...(codes.length ? [tr("Check the keys end in "), el("b", { className: "mono", textContent: codes.join(", ") }), tr(", then press Sign there. Nothing is sent until you do.")] : [tr("Press Sign there. Nothing is sent until you do.")]))),
          btnOf(tr("Cancel"), again, "btn-sm btn-ghost"))
          : checkCard(G, pubkeys, plan),
        waiting ? null : el("div", { className: "btns", dataset: { answer: "" } }, btnOf(tr`Open ${name} to sign`, () => sign(S, A), "btn-primary", "wallet"), btnOf(tr("Use another wallet"), again, "btn-quiet alt")),
        waiting ? null : el("div", { className: "mt8" }, publicHow()),
        waiting ? null : signingTool(S, A, G))];
      side = [preview(G, plan)];
      break;
    }
    case "refused": {
      main = [el("div", { className: "card tight bad-card mb16" }, el("div", { className: "row" }, icon("alert", "g bad"), el("b", { textContent: tr("This request doesn't look like a 6529 AI authorization, so it wasn't sent to your wallet.") })),
        el("ul", { className: "list tight mt8" }, ...(G.draft ? G.draft.problems : []).map((p) => el("li", {}, icon("stop", "g bad"), el("span", { textContent: tr`It ${p.replace(/^it /, "")}.` })))),
        el("p", { className: "small mt8", textContent: tr("Nothing was signed. Restart 6529 AI and try again.") })),
      el("div", { className: "btns" }, btnOf(tr("Start again"), again))];
      side = [preview(G, plan)];
      break;
    }
    case "wrongacct": {
      h1 = tr("Connect the account's wallet.");
      lede = tr`The keys this authorization keeps are listed for ${plan && plan.account ? short(plan.account) : tr("another wallet")}, and only that wallet can keep them.`;
      main = [el("div", { className: "card tight bad-card mb16" }, el("div", { className: "row" }, icon("info", "g bad"), el("b", { textContent: tr`${short(G.account)} isn't ${plan && plan.account ? short(plan.account) : tr("the account's wallet")}.` })),
        el("p", { className: "small mt8", textContent: tr`In ${name}, switch to the account's wallet, then connect again.` })),
      el("div", { className: "btns", dataset: { answer: "" } }, btnOf(tr("Connect again"), again))];
      break;
    }
    case "rejected": {
      main = [el("div", { className: "card tight dashed mb16" }, el("div", { className: "row" }, icon("info", "g dim"), el("b", { textContent: tr`You cancelled in ${name}. Nothing was signed.` })),
        el("p", { className: "small dim mt8", textContent: tr("Your current authorization stays as it is. Sign whenever you're ready.") })),
      el("div", { className: "btns mb24" }, btnOf(tr("Try again"), () => sign(S, A), "btn-primary", "wallet"), btnOf(tr("Later"), o.cancel, "btn-ghost")),
      promise(plan, name)];
      side = [preview(G, plan)];
      break;
    }
    case "unsupported": {
      main = [el("div", { className: "card tight mb16" }, el("div", { className: "row" }, icon("info", "g dim"), el("b", { textContent: tr("This wallet can't sign this kind of message.") })),
        el("p", { className: "small dim mt8", textContent: tr("Use MetaMask or Rabby, or a hardware wallet through them.") })),
      el("div", { className: "btns mt16" }, btnOf(tr("Use another wallet"), again, "btn-ghost"))];
      side = [preview(G, plan)];
      break;
    }
    case "error": {
      main = [el("div", { className: "card tight bad-card mb16" }, el("b", { textContent: !G.afterSign ? tr("That didn't work. Nothing was signed.") : G.noAnswer ? tr("Your wallet signed, but 6529 AI didn't answer.") : tr("Your wallet signed, but 6529 AI didn't take it.") }), el("p", { className: "small mt8", textContent: G.msg || "" })),
        el("div", { className: "btns" }, btnOf(tr("Try again"), again))];
      side = [preview(G, plan)];
      break;
    }
    case "done": {
      const n = G.draft && G.draft.typed && Array.isArray(G.draft.typed.message.keys) ? G.draft.typed.message.keys.length : 0;
      main = [el("div", { className: "card tight mb16" }, el("dl", { className: "kv words" },
        el("dt", { textContent: tr("Kept") }), el("dd", { textContent: tr("On this computer, in account/ in the data folder. While it serves on the network, its provider document carries it.") }),
        el("dt", { textContent: tr("Contains") }), el("dd", { textContent: n === 0 ? tr("Your wallet address and an empty key list.") : tr`Your wallet address and ${n === 1 ? tr("the key's public half") : tr("the keys' public halves")}. It doesn't contain your internet address or where you are.` }))),
      el("div", { className: "btns", dataset: { answer: "" } }, btnOf(tr("Back to Keys"), o.back, "btn-primary"))];
      side = [receiptCard(G, plan)];
      break;
    }
    default:
      main = [];
  }
  return { main, side, h1, lede };
}
