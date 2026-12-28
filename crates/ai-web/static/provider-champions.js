// @ts-check
// Provider › Champions: founder-run champions. Each one has its own
// wallet, a charter, caps, knowledge stores on IPFS and a log of every
// act. Make one, fund it, watch it work, and pause, stop, change or empty
// it. The service checks every act against the charter; the page only
// asks.

import { tr } from "./language.js";
import { callJson, isAbort } from "./api.js";
import { formatUtc } from "./format.js";
import { btn, el } from "./page.js";
import { card, copyRow, errorRow, facts, field, howBox, mark, pressed, setrow } from "./ui.js";

/**
 * @typedef {import("./provider.js").SectionContext} SectionContext
 * @typedef {{ url: string, trusted: boolean }} ChampionSource
 * @typedef {{ name: string, encrypted: boolean }} ChampionStoreDecl
 * @typedef {{ dailyCap: string, perPayment: string, payees: string[], perChannel: string, postsPerWake: number, docsPerWake: number, agree: number }} ChampionLimits
 * @typedef {{ purpose: string, sources: ChampionSource[], stores: ChampionStoreDecl[], limits: ChampionLimits }} Charter
 * @typedef {{ t: number, wake: number, kind: string, text: string, txId?: string, cid?: string, amount?: string }} LogEntry
 * @typedef {{ index: number, name: string, encrypted: boolean, version?: number, root?: string | null, size?: number, publishedMs?: number, documents?: number, raw?: number, logDays?: number, waiting?: boolean, newest?: { path: string, title: string, addedMs: number }[], problem?: string }} StoreView
 * @typedef {{ chain: boolean, balance?: string | null, held?: string | null, problem?: string | null, readAt?: { height: number, timeMs: number } | null }} ChampionWallet
 * @typedef {{ address: string, name: string, founder: string | null, state: "running" | "paused" | "stopped", unlocked: boolean, doing: string | null, charter: Charter, charterVersion: number, charterSha256: string, charterText: string, everyMinutes: number, model: string, lastWakeMs: number, nextWakeMs: number | null, wakes: number, spentToday: string, leftToday: string | null, chainCreateTx: string | null, identity: string | null, founderIdentity: string | null, stores?: StoreView[], log?: LogEntry[], wallet?: ChampionWallet, onChain?: OnChain | null, level?: ChainLevel | null }} ChampionView
 * @typedef {{ founder?: string, charterMatches?: boolean, dailyCap?: string, leftToday?: string, paused?: boolean, frozen?: boolean, frozenSinceMs?: number, clearAtMs?: number, readAt?: { height: number, timeMs: number }, problem?: string }} OnChain
 * @typedef {{ level?: number, rep?: number | string, tdh?: number | string, problem?: string }} ChainLevel
 * @typedef {{ id: string, name: string, providers: number, free: boolean }} NetModel
 * @typedef {{ champions: ChampionView[], problem: string | null, network: boolean, models: NetModel[], ipfs: boolean, sessions: boolean, chain: { on: boolean, champions: boolean, roots: boolean, updates: boolean, identities?: boolean, channels: boolean }, limits: { champions: number, minEvery: number, maxEvery: number, sources: number, stores: number }, dataFolder: boolean }} ChampionsList
 */

/** What is being typed, kept across redraws. */
const draft = {
  making: false,
  open: "",
  editing: "",
  /** @type {Record<string, string>} */
  form: {},
  /** @type {{ where: string, err: unknown } | null} */
  error: null,
  /** @type {string} */
  key: "",
};

/** Whether something is being typed in the section. */
function busy() {
  if (draft.making || draft.editing) return true;
  const a = document.activeElement;
  return !!(a && a.closest && a.closest("[data-champions]") && (a.tagName === "INPUT" || a.tagName === "TEXTAREA"));
}

/**
 * A text box bound to `draft.form[key]`.
 * @param {string} key
 * @param {string} label
 * @param {string | null} hint
 * @param {{ type?: string, area?: boolean, value?: string }} [o]
 */
function box(key, label, hint, o = {}) {
  if (draft.form[key] === undefined) draft.form[key] = o.value || "";
  const id = `champion-${key}`;
  /** @type {HTMLInputElement | HTMLTextAreaElement} */
  const input = o.area
    ? el("textarea", { id, rows: 4, value: draft.form[key], spellcheck: false })
    : el("input", { id, type: o.type || "text", value: draft.form[key], autocomplete: "off", spellcheck: false });
  input.addEventListener("input", () => { draft.form[key] = input.value; });
  return field(label, input, hint);
}

/**
 * A check box bound to `draft.form[key]`, "1" when checked.
 * @param {string} key
 * @param {string} label
 */
function tick(key, label) {
  const input = el("input", { id: `champion-${key}`, type: "checkbox", checked: draft.form[key] === "1" });
  input.addEventListener("change", () => { draft.form[key] = input.checked ? "1" : ""; });
  return el("label", { className: "small mt8" }, input, el("span", { textContent: ` ${label}` }));
}

/**
 * Sources typed one to a line, `trusted` lines first.
 * @param {string} trusted
 * @param {string} untrusted
 * @returns {ChampionSource[]}
 */
export function sourcesOf(trusted, untrusted) {
  /** @param {string} t */
  const lines = (t) => t.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "");
  return [...lines(trusted).map((url) => ({ url, trusted: true })), ...lines(untrusted).map((url) => ({ url, trusted: false }))];
}

/**
 * The charter the form holds.
 * @param {Record<string, string>} f
 * @returns {Charter}
 */
export function charterOf(f) {
  /** @type {ChampionStoreDecl[]} */
  const stores = [{ name: (f.store0 || "notes").trim(), encrypted: f.store0enc === "1" }];
  if ((f.store1 || "").trim()) stores.push({ name: f.store1.trim(), encrypted: f.store1enc === "1" });
  return {
    purpose: f.purpose || "",
    sources: sourcesOf(f.trusted || "", f.untrusted || ""),
    stores,
    limits: {
      dailyCap: (f.dailyCap || "0.5").trim(),
      perPayment: (f.perPayment || "0.1").trim(),
      payees: (f.payees || "").split(/[\s,]+/).filter((p) => p !== ""),
      perChannel: (f.perChannel || "0.2").trim(),
      postsPerWake: Number(f.posts || "2"),
      docsPerWake: Number(f.docs || "4"),
      agree: Number(f.agree || "2"),
    },
  };
}

/**
 * The form's fields from a champion, for a change of its charter.
 * @param {ChampionView} c
 * @returns {Record<string, string>}
 */
export function formOf(c) {
  const ch = c.charter;
  const l = ch.limits;
  return {
    name: c.name,
    purpose: ch.purpose,
    trusted: ch.sources.filter((s) => s.trusted).map((s) => s.url).join("\n"),
    untrusted: ch.sources.filter((s) => !s.trusted).map((s) => s.url).join("\n"),
    store0: ch.stores[0] ? ch.stores[0].name : "notes",
    store0enc: ch.stores[0] && ch.stores[0].encrypted ? "1" : "",
    store1: ch.stores[1] ? ch.stores[1].name : "",
    store1enc: ch.stores[1] && ch.stores[1].encrypted ? "1" : "",
    dailyCap: l.dailyCap,
    perPayment: l.perPayment,
    payees: l.payees.join("\n"),
    perChannel: l.perChannel,
    posts: String(l.postsPerWake),
    docs: String(l.docsPerWake),
    agree: String(l.agree),
    every: String(c.everyMinutes),
    model: c.model,
  };
}

/**
 * The state of a champion in one word, with its tone.
 * @param {ChampionView} c
 * @returns {["ok" | "wait" | "off" | "bad", string]}
 */
export function stateWord(c) {
  if (c.state === "stopped") return ["off", tr("Stopped")];
  if (!c.unlocked) return ["bad", tr("Locked")];
  if (c.doing) return ["ok", tr("Working")];
  if (c.state === "paused") return ["wait", tr("Paused")];
  return ["ok", tr("Running")];
}

/**
 * Runs a call, keeps its error for `where`, and redraws.
 * @param {string} where
 * @param {() => Promise<unknown>} call
 * @param {SectionContext} ctx
 */
async function act(where, call, ctx) {
  try {
    await call();
    draft.error = null;
  } catch (err) {
    if (isAbort(err)) return;
    draft.error = { where, err };
  }
  ctx.reload();
}

/** @param {string} where */
function failed(where) {
  return draft.error && draft.error.where === where ? errorRow(draft.error.err) : null;
}

/**
 * What runs here that a champion needs, said once.
 * @param {ChampionsList} v
 */
function needsCard(v) {
  const rows = [
    setrow(tr("Network"), v.network ? tr("It thinks with models other providers serve.") : tr("Off: a champion can't think without it."), mark(v.network ? "ok" : "bad", v.network ? tr("On") : tr("Off"))),
    setrow("IPFS", v.ipfs ? tr("Its stores are published here.") : tr("Off: its stores wait on this computer."), mark(v.ipfs ? "ok" : "wait", v.ipfs ? tr("On") : tr("Off"))),
    setrow(tr("Sessions"), v.sessions ? tr("It reads its sources inside a session.") : tr("Off: it reads through the tools' proxy."), mark(v.sessions ? "ok" : "wait", v.sessions ? tr("On") : tr("Off"))),
    setrow(tr("6529 chain"), v.chain.on ? chainWords(v) : tr("Off: no money moves, and no root is recorded."), mark(v.chain.on ? "ok" : "wait", v.chain.on ? tr("On") : tr("Off"))),
  ];
  return card(tr("What champions use here"), ...rows);
}

/** @param {ChampionsList} v */
function chainWords(v) {
  const runs = [v.chain.champions ? tr("champion records") : "", v.chain.roots ? tr("store roots") : "", v.chain.channels ? tr("payment channels") : ""].filter((s) => s);
  return runs.length ? tr`It runs ${runs.join(", ")}.` : tr("It runs none of the champions' operations yet.");
}

/**
 * The form that makes a champion.
 * @param {ChampionsList} v
 * @param {SectionContext} ctx
 */
function makeCard(v, ctx) {
  if (!draft.making) {
    const open = btn(tr("Make a champion"), "btn-sm btn-primary", () => { draft.making = true; draft.form = {}; ctx.reload(); });
    const full = v.champions.length >= v.limits.champions;
    if (full) open.disabled = true;
    return card(tr("A new champion"),
      el("p", { className: "small", textContent: tr("A champion is an AI agent with its own wallet. It wakes on a schedule, reads the sources you name, keeps what it learns on IPFS, and acts within your caps.") }),
      el("div", { className: "btns mt12" }, open),
      full ? el("p", { className: "cap mt8", textContent: tr`This computer runs at most ${v.limits.champions} champions.` }) : null);
  }
  const models = el("datalist", { id: "champion-models" }, ...v.models.map((m) => el("option", { value: m.id, textContent: tr`${m.name}, ${m.providers} provider${m.providers === 1 ? "" : "s"}${m.free ? tr(", free") : ""}` })));
  const model = box("model", tr("Model"), v.models.length ? tr("A chat model on the network.") : tr("No chat model is on the network now; name one anyway."), { value: v.models[0] ? v.models[0].id : "" });
  const input = model.querySelector("input");
  if (input) input.setAttribute("list", "champion-models");
  const go = btn(tr("Make it"), "btn-sm btn-primary", null);
  go.addEventListener("click", () => pressed(go, () => act("make", async () => {
    const f = draft.form;
    await callJson("/ai/v1/champions", "POST", {
      name: f.name || "",
      passphrase: f.passphrase || "",
      charter: charterOf(f),
      everyMinutes: Number(f.every || "60"),
      model: f.model || "",
      founder: f.founder || null,
    });
    draft.making = false;
    draft.form = {};
  }, ctx)));
  const cancel = btn(tr("Cancel"), "btn-sm btn-quiet", () => { draft.making = false; draft.form = {}; draft.error = null; ctx.reload(); });
  return card(tr("A new champion"),
    el("div", { className: "ai-form" },
      box("name", tr("Name"), tr("One line, up to 60 characters.")),
      box("purpose", tr("Purpose"), tr("What it is for, in your words. It reads this before every decision."), { area: true }),
      box("trusted", tr("Trusted sources"), tr("HTTPS addresses, one a line. What they say can become knowledge."), { area: true }),
      box("untrusted", tr("Other sources"), tr("One a line. A fact from these alone needs two of them to agree."), { area: true }),
      box("store0", tr("First store"), tr("Its name. It also keeps what the champion read."), { value: "notes" }),
      tick("store0enc", tr("Encrypt it")),
      box("store1", tr("Second store"), tr("Optional."), { value: "" }),
      tick("store1enc", tr("Encrypt it")),
      models, model,
      box("every", tr("Wake every"), tr`Minutes, ${v.limits.minEvery} or more.`, { type: "number", value: "60" }),
      box("dailyCap", tr("Daily cap"), tr("$fake6529 it may send out in a UTC day, fees included."), { value: "0.5" }),
      box("perPayment", tr("Most for one payment"), null, { value: "0.1" }),
      box("payees", tr("Payees"), tr("Addresses it may pay, one a line. None, and it pays no one."), { area: true }),
      box("perChannel", tr("Most for one payment channel"), tr("What it may lock to buy its thinking."), { value: "0.2" }),
      box("founder", tr("Founder's address"), tr("Where withdrawals go. Empty: this computer's chain wallet.")),
      box("passphrase", tr("Passphrase"), tr("At least 8 characters. Its key and its stores' key are sealed under it; you need it after each restart."), { type: "password" })),
    el("div", { className: "btns mt12" }, go, cancel),
    failed("make"),
    howBox(tr("It starts at once. Fund its address to let it pay fees; until payment channels run on the chain, it thinks with free providers."), tr("What happens next")));
}

/**
 * The founder's buttons for a champion.
 * @param {ChampionView} c
 * @param {SectionContext} ctx
 */
function controls(c, ctx) {
  const base = `/ai/v1/champions/${c.address}`;
  /** @param {string} label @param {string} what @param {string} cls */
  const button = (label, what, cls) => {
    const b = btn(label, cls, null);
    b.addEventListener("click", () => pressed(b, () => act(c.address, () => callJson(`${base}/${what}`, "POST", {}), ctx)));
    return b;
  };
  if (!c.unlocked) {
    const pass = box(`pass-${c.address}`, tr("Passphrase"), null, { type: "password" });
    const go = btn(tr("Unlock and start"), "btn-sm btn-primary", null);
    go.addEventListener("click", () => pressed(go, () => act(c.address, async () => {
      await callJson(`${base}/unlock`, "POST", { passphrase: draft.form[`pass-${c.address}`] || "" });
      draft.form[`pass-${c.address}`] = "";
    }, ctx)));
    return [el("div", { className: "ai-form mt12" }, pass), el("div", { className: "btns mt12" }, go)];
  }
  const row = [button(tr("Wake now"), "wake", "btn-sm btn-primary")];
  row.push(c.state === "paused" ? button(tr("Resume"), "resume", "btn-sm btn-quiet") : button(tr("Pause"), "pause", "btn-sm btn-quiet"));
  row.push(button(tr("Stop"), "stop", "btn-sm btn-ghost"));
  return [el("div", { className: "btns mt12" }, ...row)];
}

/**
 * One line of the log.
 * @param {LogEntry} e
 */
function logLine(e) {
  const tone = e.kind === "problem" ? "bad" : e.kind === "refuse" ? "wait" : "ok";
  return el("li", { className: "small" },
    el("span", { className: "cap", textContent: `${formatUtc(e.t)} ` }),
    mark(tone, e.kind),
    el("span", { textContent: ` ${e.text}` }),
    e.txId ? el("span", { className: "mono cap", textContent: tr` tx ${e.txId.slice(0, 18)}` }) : null,
    e.cid ? el("span", { className: "mono cap", textContent: ` ${e.cid}` }) : null);
}

/**
 * A store's rows.
 * @param {StoreView} s
 */
function storeRows(s) {
  if (s.problem) return [setrow(tr`Store ${s.index}, ${s.name}`, s.problem, mark("bad", tr("Unread")))];
  const words = tr`${s.documents} documents, ${s.raw} raw inputs, ${s.encrypted ? tr("encrypted") : tr("public")}${s.waiting ? tr(", changes wait to be published") : ""}.`;
  /** @type {HTMLElement[]} */
  const rows = [setrow(tr`Store ${s.index}, ${s.name}`, words, s.version ? mark("ok", tr`Version ${s.version}`) : mark("wait", tr("Not published")))];
  if (s.root) rows.push(copyRow(s.root, tr`store ${s.index}'s root`));
  const newest = (s.newest || []).map((d) => el("li", { className: "small", textContent: `${d.title} (${d.path})` }));
  if (newest.length) rows.push(el("ul", { className: "ai-points mt8" }, ...newest));
  return rows;
}

/**
 * Money: the balance, funding from this computer's wallet, withdrawals.
 * @param {ChampionView} c
 * @param {SectionContext} ctx
 */
function moneyRows(c, ctx) {
  const w = c.wallet;
  if (!w || !w.chain) return [el("p", { className: "cap", textContent: tr("The chain is off here, so no money moves.") })];
  const base = `/ai/v1/champions/${c.address}`;
  /** @type {(HTMLElement | null)[]} */
  const rows = [
    setrow(tr("Balance"), w.readAt ? tr`At finalized block ${w.readAt.height}.` : null, el("b", { textContent: tr`${w.balance || "?"} $fake6529` })),
    setrow(tr("Spent today"), tr`Fees included; ${c.leftToday || "?"} left of the cap.`, el("b", { textContent: tr`${c.spentToday} $fake6529` })),
  ];
  if (w.held && w.held !== "0") {
    const claim = btn(tr("Claim"), "btn-sm btn-quiet", null);
    claim.addEventListener("click", () => pressed(claim, () => act(`money-${c.address}`, () => callJson(`${base}/claim`, "POST", {}), ctx)));
    rows.push(setrow(tr("Held for it"), tr("The chain holds a first transfer until the champion claims it."), [el("b", { textContent: tr`${w.held} $fake6529` }), claim]));
  }
  if (w.problem) rows.push(el("p", { className: "small bad mt8", textContent: w.problem }));
  const fund = btn(tr("Fund it"), "btn-sm btn-quiet", null);
  fund.addEventListener("click", () => pressed(fund, () => act(`money-${c.address}`, () => callJson(`${base}/fund`, "POST", { amount: draft.form[`fund-${c.address}`] || "" }), ctx)));
  const out = btn(tr("Withdraw"), "btn-sm btn-quiet", null);
  out.addEventListener("click", () => pressed(out, () => act(`money-${c.address}`, () => callJson(`${base}/withdraw`, "POST", { amount: draft.form[`out-${c.address}`] || "" }), ctx)));
  rows.push(el("div", { className: "ai-form mt12" },
    box(`fund-${c.address}`, tr("Fund from this computer's wallet"), tr("$fake6529, such as 1."), { value: "" }),
    box(`out-${c.address}`, tr("Withdraw to the founder"), tr`$fake6529, or all. To ${c.founder || tr("no address yet")}.`, { value: "" })));
  rows.push(el("div", { className: "btns mt12" }, fund, out), failed(`money-${c.address}`));
  return rows;
}

/**
 * The charter, and the form that changes it.
 * @param {ChampionView} c
 * @param {SectionContext} ctx
 */
function charterRows(c, ctx) {
  /** @type {(HTMLElement | null)[]} */
  const rows = [
    setrow(tr("Charter"), tr`Version ${c.charterVersion}.`, copyRow(c.charterSha256, tr("the charter's SHA-256"))),
    el("pre", { className: "small mono mt8", textContent: c.charterText }),
  ];
  if (draft.editing !== c.address) {
    rows.push(el("div", { className: "btns mt12" }, btn(tr("Change it"), "btn-sm btn-quiet", () => { draft.editing = c.address; draft.form = formOf(c); ctx.reload(); })));
    return rows;
  }
  const save = btn(tr("Save the charter"), "btn-sm btn-primary", null);
  save.addEventListener("click", () => pressed(save, () => act(`charter-${c.address}`, async () => {
    const f = draft.form;
    await callJson(`/ai/v1/champions/${c.address}/charter`, "POST", { name: f.name, charter: charterOf(f) });
    await callJson(`/ai/v1/champions/${c.address}/settings`, "POST", { everyMinutes: Number(f.every || "60"), model: f.model || "" });
    draft.editing = "";
    draft.form = {};
  }, ctx)));
  const cancel = btn(tr("Cancel"), "btn-sm btn-quiet", () => { draft.editing = ""; draft.form = {}; draft.error = null; ctx.reload(); });
  rows.push(el("div", { className: "ai-form mt12" },
    box("name", tr("Name"), null),
    box("purpose", tr("Purpose"), null, { area: true }),
    box("trusted", tr("Trusted sources"), tr("One a line."), { area: true }),
    box("untrusted", tr("Other sources"), tr("One a line."), { area: true }),
    box("store0", tr("First store"), tr("Stores keep their name and kind.")),
    box("store1", tr("Second store"), tr("Optional; can be added.")),
    tick("store1enc", tr("Encrypt the second store")),
    box("model", tr("Model"), null),
    box("every", tr("Wake every"), tr("Minutes."), { type: "number" }),
    box("dailyCap", tr("Daily cap"), null),
    box("perPayment", tr("Most for one payment"), null),
    box("payees", tr("Payees"), tr("One a line."), { area: true }),
    box("perChannel", tr("Most for one payment channel"), null)));
  rows.push(el("div", { className: "btns mt12" }, save, cancel), failed(`charter-${c.address}`));
  return rows;
}

/**
 * An encrypted store's key, shown once the passphrase is given again.
 * @param {ChampionView} c
 * @param {SectionContext} ctx
 */
function keyRows(c, ctx) {
  const sealed = (c.stores || []).filter((s) => s.encrypted);
  if (!sealed.length) return [];
  const show = btn(tr("Show the key"), "btn-sm btn-quiet", null);
  show.addEventListener("click", () => pressed(show, () => act(`key-${c.address}`, async () => {
    /** @type {{ key: string }} */
    const r = await callJson(`/ai/v1/champions/${c.address}/store-key`, "POST", { store: sealed[0].index, passphrase: draft.form[`keypass-${c.address}`] || "" });
    draft.key = r.key;
    draft.form[`keypass-${c.address}`] = "";
  }, ctx)));
  return [
    el("div", { className: "ai-form mt12" }, box(`keypass-${c.address}`, tr`Store ${sealed[0].index}'s key`, tr("Give the passphrase again to see it. Anyone with it reads every version."), { type: "password" })),
    el("div", { className: "btns mt12" }, show),
    draft.key ? copyRow(draft.key, tr("the store's key")) : null,
    failed(`key-${c.address}`),
  ];
}

/**
 * The champion on the chain: its identity and its founder's, the chain's
 * record of it, and the button that puts it there.
 * @param {ChampionView} c
 * @param {ChampionsList} v
 * @param {SectionContext} ctx
 */
function chainRows(c, v, ctx) {
  if (!v.chain.on) return [];
  /** @type {(HTMLElement | null)[]} */
  const rows = [];
  const o = c.onChain;
  if (o && !o.problem) {
    /** @type {["ok" | "wait" | "bad", string]} */
    const [tone, word] = o.frozen ? ["bad", tr("Frozen")] : o.paused ? ["wait", tr("Paused")] : ["ok", tr("On the chain")];
    rows.push(setrow(tr("On the chain"), o.frozen ? tr("Its level went below zero; it does nothing until the freeze ends.") : tr`Cap ${o.dailyCap} $fake6529 a day, ${o.leftToday} left.`, mark(tone, word)));
    if (o.charterMatches === false) rows.push(el("p", { className: "small bad mt8", textContent: tr("The chain holds another charter hash than this charter's.") }));
  } else if (o && o.problem && c.chainCreateTx) {
    rows.push(el("p", { className: "small mt8", textContent: tr`The chain: ${o.problem}.` }));
  }
  const lv = c.level;
  if (lv && !lv.problem && lv.level !== undefined) {
    rows.push(setrow(tr("Level"), tr`REP ${lv.rep}, TDH ${lv.tdh}, as the chain computes them.`, el("b", { textContent: String(lv.level) })));
  }
  if (c.chainCreateTx) return rows;
  if (!c.identity && v.chain.identities && c.unlocked) {
    const make = btn(tr("Make its identity"), "btn-sm btn-quiet", null);
    make.addEventListener("click", () => pressed(make, () => act(`chain-${c.address}`, () => callJson(`/ai/v1/champions/${c.address}/identity`, "POST", {}), ctx)));
    rows.push(setrow(tr("Its identity"), tr("Its wallet creates a 6529 identity of its own; the fee comes from its balance."), make), failed(`chain-${c.address}`));
  }
  if (!c.identity || !c.founderIdentity) {
    const save = btn(tr("Save the identities"), "btn-sm btn-quiet", null);
    save.addEventListener("click", () => pressed(save, () => act(`chain-${c.address}`, () => callJson(`/ai/v1/champions/${c.address}/settings`, "POST", {
      identity: draft.form[`identity-${c.address}`] || null,
      founderIdentity: draft.form[`founder-identity-${c.address}`] || null,
    }), ctx)));
    rows.push(el("div", { className: "ai-form mt12" },
      box(`identity-${c.address}`, tr("Its identity"), tr("The 6529 identity whose one wallet is this champion's address."), { value: c.identity || "" }),
      box(`founder-identity-${c.address}`, tr("Your identity"), tr("The founder's identity, which this computer's chain wallet is bound to."), { value: c.founderIdentity || "" })));
    rows.push(el("div", { className: "btns mt12" }, save), failed(`chain-${c.address}`));
    return rows;
  }
  if (v.chain.champions) {
    const put = btn(tr("Put it on the chain"), "btn-sm btn-quiet", null);
    put.addEventListener("click", () => pressed(put, () => act(`chain-${c.address}`, () => callJson(`/ai/v1/champions/${c.address}/chain`, "POST", {}), ctx)));
    rows.push(el("div", { className: "btns mt12" }, put), failed(`chain-${c.address}`));
  } else {
    rows.push(el("p", { className: "cap mt8", textContent: tr("The chain runs no champion records yet; this one goes on it once it does.") }));
  }
  return rows;
}

/**
 * One champion's card; the open one shows its money, stores, charter and
 * log.
 * @param {ChampionView} c
 * @param {ChampionsList} v
 * @param {SectionContext} ctx
 */
function championCard(c, v, ctx) {
  const [tone, word] = stateWord(c);
  const when = c.nextWakeMs ? tr`Next wake ${formatUtc(c.nextWakeMs)}.` : c.lastWakeMs ? tr`Last woke ${formatUtc(c.lastWakeMs)}.` : tr("It hasn't woken yet.");
  /** @type {(HTMLElement | null)[]} */
  const rows = [
    setrow(tr("State"), c.doing ? tr`Now ${c.doing}.` : when, mark(tone, word)),
    facts([[tr("Address"), copyRow(c.address, tr("the champion's address"))], [tr("Model"), c.model], [tr("Wakes"), tr`${c.wakes}, every ${c.everyMinutes} minutes`]]),
    ...controls(c, ctx),
    failed(c.address),
  ];
  const open = draft.open === c.address;
  rows.push(el("div", { className: "btns mt12" }, btn(open ? tr("Close") : tr("Open"), "btn-sm btn-ghost", () => { draft.open = open ? "" : c.address; draft.key = ""; ctx.reload(); })));
  if (open) {
    rows.push(...moneyRows(c, ctx));
    for (const s of c.stores || []) rows.push(...storeRows(s));
    rows.push(...keyRows(c, ctx));
    rows.push(...charterRows(c, ctx));
    rows.push(...chainRows(c, v, ctx));
    const log = (c.log || []).slice(-40).reverse();
    rows.push(el("p", { className: "label mt12", textContent: tr("Log, newest first") }));
    rows.push(log.length ? el("ul", { className: "ai-points" }, ...log.map(logLine)) : el("p", { className: "cap", textContent: tr("Nothing yet.") }));
  }
  return card(c.name, ...rows);
}

/** @type {import("./provider.js").Section} */
export const championsSection = {
  id: "champions",
  label: tr("Champions"),
  poll: true,
  busy,
  async load(into, ctx) {
    /** @type {ChampionsList} */
    const v = await callJson("/ai/v1/champions");
    if (!v.dataFolder) {
      into.replaceChildren(card(tr("Champions"), el("p", { className: "small", textContent: tr("This service runs without a data folder, so it keeps no champion.") })));
      return;
    }
    // The open champion is read whole: its balance, stores and log.
    const champions = await Promise.all(v.champions.map((c) => (draft.open === c.address
      ? callJson(`/ai/v1/champions/${c.address}`).catch(() => c)
      : Promise.resolve(c))));
    const list = el("div", { dataset: { champions: "" } },
      needsCard(v),
      v.problem ? card(tr("Champions that didn't load"), el("p", { className: "small bad", textContent: v.problem })) : null,
      ...champions.map((c) => championCard(c, v, ctx)),
      makeCard(v, ctx));
    into.replaceChildren(list);
  },
};
