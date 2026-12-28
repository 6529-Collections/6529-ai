// @ts-check
// The Keys screen's account section: the 6529 account this computer
// serves for, this computer's serving key, the account's other keys, and
// the four changes. Each change is one authorization that the account's
// wallet signs in grant.js's flow, laid out as the validator's grant page.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import { formatUtc } from "./format.js";
import { copyText, el, icon } from "./page.js";
import { answerBlock, copyRow, facts, howBox, pressed } from "./ui.js";
import * as G from "./grant.js";

/**
 * @typedef {import("./api-types").AccountReply} AccountReply
 * @typedef {import("./api-types").AuthorizationReply} AuthorizationReply
 * @typedef {import("./api-types").JoinCodeReply} JoinCodeReply
 * @typedef {G.Plan & { keep?: { account: string, keys: string[] } }} Plan
 */

/**
 * The flow's state: the plan, the flow, and a step before the wallet for
 * a join code or the key to stop.
 * @type {G.GrantState & { plan: Plan | null, pre: "join" | "choose" | null, join: string, joinErr: string | null, pick: string | null }}
 */
const S = { plan: null, pre: null, join: "", joinErr: null, pick: null };

/** Whether a change is open, so Keys draws it in place of the keys. */
export function changing() {
  return S.plan !== null;
}

/** Closes the change, signed or not. */
export function closeChange() {
  S.plan = null;
  S.pre = null;
  S.join = "";
  S.joinErr = null;
  S.pick = null;
  G.resetFlow(S);
}

/** @param {Plan} plan @param {"join" | "choose" | null} [pre] */
function open(plan, pre = null) {
  closeChange();
  S.plan = plan;
  S.pre = pre;
}

/** @param {AccountReply} a */
const others = (a) => (a.authorization ? a.authorization.keys.filter((k) => !G.sameKey(k.pubkey, a.servingKey)).map((k) => k.pubkey) : []);

/**
 * Why the authorization signed last here doesn't serve on this computer's
 * network, with what to do, or null when it does or there is none.
 * @param {AccountReply} a
 */
export function staleWords(a) {
  const g = a.authorization;
  if (!g || g.forThisNetwork) return null;
  return tr`Authorization #${g.authVersion} ${g.networkId ? tr("is for another network") : tr("names no network")}. Sign it again for ${a.network.name}.`;
}

/** @type {Record<Plan["variant"], [string, string]>} */
const TITLE = {
  link: [tr("Link this computer."), tr("Your wallet signs one message. It lets this computer's key serve for your account.")],
  add: [tr("Add a computer."), tr("It lists your keys and the other computer's.")],
  stop: [tr("Stop a lost computer's key."), tr("It lists your keys without the lost one.")],
  revoke: [tr("Stop every key."), tr("Your wallet signs a new authorization that lists no keys.")],
};

/**
 * The headline once signed.
 * @param {Plan} plan @param {number} n The keys it lists.
 */
function doneHeadline(plan, n) {
  if (plan.variant === "revoke") return tr("Every key is stopped.");
  if (plan.variant === "stop") return tr("The lost key is left out.");
  if (plan.variant === "add") return n > 2 ? tr`Your ${n} computers are linked.` : tr("Both computers are linked.");
  return tr("This computer's key is linked.");
}

/**
 * The change's page: its answer block, then the flow, or the step before
 * it.
 * @param {AccountReply} acct
 * @param {() => void} redraw
 */
export function changePage(acct, redraw) {
  const plan = S.plan;
  if (!plan) return el("div");
  const back = () => { closeChange(); redraw(); };
  /** @type {G.Actions} */
  const A = {
    rerender: redraw,
    call: (path, method, body) => callJson(path, method, body),
    granted: () => redraw(),
  };
  const cancel = el("button", { type: "button", className: "btn btn-quiet", textContent: tr("Cancel") });
  cancel.addEventListener("click", back);
  const [title, sub] = TITLE[plan.variant];
  const flow = G.flow(S);
  const drafted = flow.draft && flow.draft.typed && flow.draft.typed.message ? Number(flow.draft.typed.message.authVersion) : null;
  const next = drafted != null && Number.isFinite(drafted) ? drafted : plan.version != null ? plan.version + 1 : null;
  const account = flow.account || plan.account;
  const eyebrow = next ? tr`Authorization #${next}${account ? tr` · for ${G.short(account)}` : ""}` : tr("Keys");

  if (S.pre === "join") return joinStep(acct, plan, eyebrow, redraw, cancel);
  if (S.pre === "choose") return chooseStep(acct, plan, eyebrow, redraw, cancel);

  const b = G.grantBody(S, A, { cancel: back, back });
  const n = flow.draft && flow.draft.typed && Array.isArray(flow.draft.typed.message.keys) ? flow.draft.typed.message.keys.length : 0;
  const done = flow.phase === "done";
  const headline = done ? doneHeadline(plan, n) : b.h1 || title;
  const lede = done ? tr("It cost no gas. When this computer serves on the network, its provider document carries it.") : b.lede || (next != null && next > 1 && plan.variant !== "revoke" ? tr`${plan.variant === "add" ? "" : `${sub} `}It replaces #${next - 1} and costs no gas.` : tr`${sub} It costs no gas.`);
  return el("div", {},
    answerBlock({ eyebrow, headline, lede }),
    el("div", { className: "split" },
      el("div", {}, ...b.main, done ? null : el("div", { className: "btns mt20" }, cancel)),
      el("aside", { className: "ai-side" }, ...b.side)));
}

/**
 * Add a computer: its join code first, then the wallet.
 * @param {AccountReply} acct @param {Plan} plan @param {string} eyebrow @param {() => void} redraw @param {HTMLElement} cancel
 */
function joinStep(acct, plan, eyebrow, redraw, cancel) {
  const ta = el("textarea", { id: "joincode-add", className: "input codein", rows: 3, spellcheck: false, placeholder: tr("Paste the join code from the other computer"), value: S.join });
  ta.addEventListener("input", () => { S.join = ta.value; });
  const add = el("button", { type: "button", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Add this key") }));
  add.addEventListener("click", () => {
    const listed = [acct.servingKey, ...others(acct)];
    const r = G.parseKeyCode(S.join, plan.account, listed, acct.network);
    if ("err" in r) { S.joinErr = r.err; return redraw(); }
    if (plan.keys.length >= G.MAX_KEYS) { S.joinErr = tr`An authorization lists at most ${G.MAX_KEYS} keys. Stop one first.`; return redraw(); }
    plan.keys = [...plan.keys, r.code];
    S.pre = null;
    S.joinErr = null;
    redraw();
  });
  return el("div", {},
    answerBlock({ eyebrow, headline: tr("Add a computer."), lede: tr("Paste the other computer's join code. Your wallet then signs once, here.") }),
    el("div", { className: "card mw560" },
      el("label", { className: "label", htmlFor: "joincode-add", textContent: tr("Join code") }), ta,
      S.joinErr ? el("p", { className: "small bad mt8", role: "alert", textContent: S.joinErr }) : null,
      el("div", { className: "btns mt12" }, add, cancel),
      howBox(tr("On the other computer, open Keys, then Linked on another computer?, and paste this account's address. It shows the join code. Both computers must be on the same network."), tr("Where the code comes from"))));
}

/**
 * Stop a lost computer's key: which one, then the wallet.
 * @param {AccountReply} acct @param {Plan} plan @param {string} eyebrow @param {() => void} redraw @param {HTMLElement} cancel
 */
function chooseStep(acct, plan, eyebrow, redraw, cancel) {
  const keys = others(acct);
  const radios = keys.map((pk) => {
    const on = G.sameKey(S.pick, pk);
    const b = el("button", { type: "button", className: `radio${on ? " on" : ""}`, role: "radio", "aria-checked": String(on) },
      el("span", { className: "rd" }), el("div", {}, el("b", {}, G.keycode(pk)), el("span", { textContent: tr("Another computer") })));
    b.addEventListener("click", () => { S.pick = pk; redraw(); });
    return b;
  });
  const go = el("button", { type: "button", className: "btn btn-danger", disabled: !S.pick }, icon("stop", ""), el("span", { textContent: tr("Stop this key") }));
  go.addEventListener("click", () => {
    if (!S.pick) return;
    const pick = S.pick;
    plan.keys = [acct.servingKey, ...others(acct)].filter((k) => !G.sameKey(k, pick));
    S.pre = null;
    redraw();
  });
  return el("div", {},
    answerBlock({ eyebrow, headline: tr("Stop a lost computer's key."), lede: tr("Choose the lost computer's key. Your wallet then signs an authorization without it.") }),
    el("div", { className: "card mw560" },
      el("div", { className: "radios full", role: "radiogroup", "aria-label": tr("The key to stop") }, ...radios),
      el("div", { className: "btns mt16" }, go, cancel),
      howBox(tr("The lost key can't move your NFTs or funds. Until a network publishes the new authorization, nothing else reads it."), tr("What the lost key can do"))));
}

/**
 * This computer's join code for an account, to add it from the computer
 * that holds the account's authorization.
 * @param {() => void} redraw
 */
function fromOther(redraw) {
  const X = fromOther.state;
  const inp = el("input", { type: "text", id: "other-account", className: "input", spellcheck: false, placeholder: tr("0x... the account's wallet address"), value: X.account });
  inp.addEventListener("input", () => { X.account = inp.value.trim(); });
  const show = el("button", { type: "button", className: "btn btn-sm btn-ghost", textContent: tr("Show this computer's join code") });
  show.addEventListener("click", () => pressed(show, async () => {
    X.err = null;
    X.code = null;
    const a = G.pastedAddress(X.account);
    if (!a) { X.err = tr("A wallet address is 0x followed by 40 characters."); return redraw(); }
    try {
      /** @type {JoinCodeReply} */
      const r = await callJson("/ai/v1/account/join-code", "POST", { account: a });
      X.code = r.code;
    } catch (e) { X.err = e instanceof Error ? e.message : String(e); }
    redraw();
  }));
  const copy = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("copy", ""), el("span", { textContent: tr("Copy the join code") }));
  copy.addEventListener("click", () => { if (X.code) copyText(X.code, copy); });
  return el("details", { className: "ways mt16" }, el("summary", { textContent: tr("Linked on another computer?") }),
    el("div", { className: "mt8" },
      el("p", { className: "small", textContent: tr("Paste the account's address to see this computer's join code. On the other computer, choose Add a computer and paste it.") }),
      el("div", { className: "input mt8" }, inp),
      el("div", { className: "btns mt8" }, show),
      X.err ? el("p", { className: "small bad mt8", role: "alert", textContent: X.err }) : null,
      X.code ? el("div", { className: "mt8" }, el("pre", { className: "codebox", textContent: X.code }), el("p", { className: "cap mt8", textContent: tr("It holds this key's public half, a proof that this computer holds it, the address and this network. None of it can sign anything.") }), el("div", { className: "btns mt8" }, copy)) : null));
}
/** @type {{ account: string, code: string | null, err: string | null }} */
fromOther.state = { account: "", code: null, err: null };

/**
 * The plan that links this computer's key, keeping the keys of an
 * authorization for this network that lists others. The keys of one for
 * another network carry proofs made there, so each joins again by a join
 * code made on this network.
 * @param {AccountReply} a
 * @returns {Plan}
 */
function linkPlan(a) {
  const g = a.authorization;
  /** @type {Plan} */
  const link = { variant: "link", account: null, keys: [a.servingKey], version: null, network: a.network };
  if (g && g.forThisNetwork && g.keys.length) link.keep = { account: g.account, keys: g.keys.map((k) => k.pubkey).filter((k) => !G.sameKey(k, a.servingKey)) };
  return link;
}

/**
 * Opens the change that links this computer, for Keys to draw: Start's
 * Link this computer.
 * @param {AccountReply} a
 */
export function beginLink(a) {
  open(linkPlan(a));
}

/**
 * The side column's cards: the account, this computer's key, and the
 * account's other keys.
 * @param {AccountReply} a
 * @param {() => void} redraw
 */
export function accountCards(a, redraw) {
  const g = a.authorization;
  const rest = others(a);
  /** @param {string} label @param {string} cls @param {string} iconName @param {() => void} on */
  const action = (label, cls, iconName, on) => {
    const b = el("button", { type: "button", className: `btn btn-sm ${cls}` }, icon(iconName, ""), el("span", { textContent: label }));
    b.addEventListener("click", () => { on(); redraw(); });
    return b;
  };
  const version = g ? g.authVersion : null;
  const kept = g ? g.keys.map((k) => k.pubkey) : [];
  const link = linkPlan(a);
  const network = a.network;
  const buttons = a.linked && g
    ? [action(tr("Add a computer"), "btn-ghost", "plus", () => open({ variant: "add", account: g.account, keys: kept, version, network }, "join")),
      rest.length ? action(tr("Stop a lost computer's key"), "btn-ghost", "stop", () => open({ variant: "stop", account: g.account, keys: kept, version, network }, "choose")) : null,
      action(tr("Stop every key"), "btn-danger", "stop", () => open({ variant: "revoke", account: g.account, keys: [], version, network }))]
    : [action(tr("Link this computer"), "btn-primary", "key", () => open(link))];
  const stale = staleWords(a);
  const account = el("div", { className: "card" }, el("span", { className: "label", textContent: tr("Your 6529 account") }),
    el("div", { className: "num num-m mono", textContent: a.linked && g ? G.short(g.account) : tr("Not linked yet") }),
    a.linked ? null : el("p", { className: "cap mt4", textContent: stale || (g ? tr`Authorization #${g.authVersion} lists no key of this computer.` : tr("Your wallet links this computer's key with one signature.")) }),
    a.linked ? null : el("p", { className: "cap mt4", textContent: tr("Serving on the 6529 AI network needs it.") }),
    g ? el("hr", { className: "rule" }) : null,
    g ? facts([
      ["Authorization", `#${g.authVersion}`],
      [tr("Network"), g.forThisNetwork ? network.name : g.networkId ? tr("Another network") : tr("None named")],
      [tr("Signed"), formatUtc(g.signedAt * 1000)],
      [tr("Keys authorized"), String(g.keys.length)],
      [tr("Published"), g.published ? tr("Yes") : tr("Not yet")],
    ], false) : null,
    el("div", { className: "btns mt16" }, ...buttons),
    howBox(tr("The signed authorization stays in account/ in this computer's data folder. While this computer serves on the 6529 AI network, its provider document carries it there."), tr("Where it goes")),
    a.linked ? null : fromOther(redraw));
  const mine = el("div", { className: "card" }, el("span", { className: "label", textContent: tr("This computer's key") }),
    el("div", { className: "mt8" }, G.keycode(a.servingKey)),
    copyRow(a.servingKey, tr("this computer's serving key")),
    el("p", { className: "cap mt8", textContent: tr("Its private half stays in keys/serving.key on this computer, and is never sent anywhere.") }));
  const theirs = a.linked && rest.length
    ? el("div", { className: "card" }, el("span", { className: "label", textContent: tr("The account's other keys") }),
      el("div", { className: "stack mt8" }, ...rest.map((pk) => G.keycode(pk))))
    : null;
  return [account, mine, theirs];
}
