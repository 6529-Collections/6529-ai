// @ts-check
// Provider › Network, the 6529 chain's cards: the chain as this computer
// read it last, the wallet this computer keeps for $fake6529, this
// computer's provider record with the setup that puts it there, and the
// providers and models the chain lists, each provider's models with Try,
// and the payment channels this computer opened and those that pay it.
// The wallet signs only what the service drafted and checked; the page
// sends the passphrase to the service on this computer and keeps nothing.

import { ApiError, callJson, isAbort } from "./api.js";
import { count, formatUtc, shortHash } from "./format.js";
import { btn, el } from "./page.js";
import { card, copyRow, errorRow, facts, field, howBox, mark, pressed, setrow } from "./ui.js";

/**
 * @typedef {import("./provider.js").SectionContext} SectionContext
 * @typedef {import("./api-types").NetStatus} NetStatus
 * @typedef {{ api: string, node: string | null, network: string | null, ruleVersion: number | null,
 *   runs: { providers: boolean, models: boolean, channels: boolean }, currencyIsFake6529: boolean,
 *   currencyLine: string | null, finalized: { height: number, timeMs: number } | null, problem: string | null,
 *   modelsProblem: string | null, providers: number | null, models: number | null,
 *   prices?: { inPerMText: string, outPerMText: string, inPerM: string, outPerM: string } | null }} ChainStatus
 * @typedef {{ index: number, publicKey: string, activeFrom: number, retiredAt: number, activeNow: boolean }} ChainKey
 * @typedef {{ number: number, account: string, status: string, contact: string[], keys: ChainKey[],
 *   skipped: string | null }} ChainProvider
 * @typedef {{ number: number, modelId: string, name: string | null, status: string, kind: string | null,
 *   registrant: string, differs: string | null }} ChainModel
 * @typedef {{ step: string, state: string, op: string | null, txId: string | null, height: number | null,
 *   feePaid: string | null }} SetupStep
 * @typedef {{ running: boolean, account: string | null, startedMs: number, doneMs: number, steps: SetupStep[],
 *   problem: string | null }} Setup
 * @typedef {{ pendingId: string, amount: string, amountText: string, expiresMs: number }} HeldCredit
 * @typedef {{ exists: boolean, unlocked: boolean, address: string | null, minPassphrase: number,
 *   currencyLine: string, signProblem: string | null, setup: Setup, authorized?: boolean,
 *   balance?: string | null, balanceText?: string | null, readAt?: { height: number, timeMs: number } | null,
 *   proven?: boolean | null, held?: HeldCredit[] | null, provider?: ChainProvider | null,
 *   servingKey?: string | null, keyListed?: boolean, keyActiveFrom?: number | null, keyActiveNow?: boolean,
 *   recordCurrent?: boolean | null, thisContact?: string[] | null,
 *   chainProblem?: string | null, error?: unknown }} WalletView
 * @typedef {{ runs: boolean, providers?: ChainProvider[], models?: ChainModel[], problem?: string | null,
 *   ruleVersion?: number | null }} ChainListing
 * @typedef {{ channelId: string, provider: string, state: string, problem: string | null, depositedText: string,
 *   spentText: string, authorizedText: string, paidText: string, expiresAt: number, settleAt: number,
 *   closeHeld: boolean, closeFinalText: string | null, closeTx: string | null }} PayingChannel
 * @typedef {{ channelId: string, payer: string, depositedText: string, chargedText: string, bestText: string,
 *   paidText: string, claimableText: string, expiresAt: number, settleAt: number, claimTx: string | null,
 *   ended: boolean }} ServedChannel
 * @typedef {{ paying: PayingChannel[], served: ServedChannel[] }} ChannelList
 */

/** What the person typed here and hasn't sent yet, kept across redraws. */
const draft = {
  /** @type {"create" | "import" | null} */
  open: null,
  passphrase: "",
  secret: "",
  to: "",
  amount: "",
  /** @type {{ where: string, err: unknown } | null} */
  error: null,
  /** The last transaction sent here, by the card it was sent from. @type {{ where: string, op: string, txId: string } | null} */
  sent: null,
  /** Try's answer, by model. @type {Record<string, string>} */
  tried: {},
  /** The channel being opened: provider, amount and days. */
  openTo: "",
  openAmount: "1",
  openDays: "7",
};

/** Whether a wallet change is being typed, so the poll leaves the cards be. */
export function chainBusy() {
  const active = document.activeElement;
  const typing = (active instanceof HTMLInputElement) && !!active.closest("[data-chain]");
  return !!(draft.open || draft.passphrase || draft.secret || draft.to || draft.amount || draft.openTo || typing);
}

/**
 * Runs one call, then draws the section again; a failure stays under the
 * card it came from.
 * @param {string} where
 * @param {() => Promise<unknown>} call
 * @param {SectionContext} ctx
 */
async function act(where, call, ctx) {
  try {
    const got = /** @type {{ op?: string, txId?: string }} */ (await call());
    Object.assign(draft, { open: null, passphrase: "", secret: "", error: null });
    if (got && got.op && got.txId) draft.sent = { where, op: got.op, txId: got.txId };
  } catch (err) {
    if (isAbort(err)) return;
    draft.passphrase = "";
    draft.error = { where, err };
  }
  ctx.reload();
}

/** @param {string} where */
function failed(where) {
  return draft.error && draft.error.where === where ? errorRow(draft.error.err) : null;
}

/** @param {string} where */
function sentLine(where) {
  const s = draft.sent && draft.sent.where === where ? draft.sent : null;
  return s ? el("p", { className: "small mt8" }, el("span", { textContent: `Sent ${s.op}, transaction ` }), copyRow(s.txId, "the transaction ID")) : null;
}

/**
 * An amount of the chain's currency.
 * @param {string | null | undefined} text
 */
export function fake(text) {
  return `${text || "0"} $fake6529`;
}

/**
 * What the chain runs of 6529 AI's operations, in words.
 * @param {ChainStatus} c
 */
export function runsWords(c) {
  const yes = (/** @type {boolean} */ b) => (b ? "yes" : "not yet");
  return `Provider records: ${yes(c.runs.providers)}. Model registry: ${yes(c.runs.models)}. Payment channels: ${yes(c.runs.channels)}.`;
}

/** @param {ChainStatus} c */
function statusCard(c) {
  const rows = /** @type {[string, string][]} */ ([]);
  if (c.network) rows.push(["Network", shortHash(c.network)]);
  if (c.ruleVersion !== null) rows.push(["Rule version", String(c.ruleVersion)]);
  if (c.finalized) rows.push(["Finalized block", `${c.finalized.height}, ${formatUtc(c.finalized.timeMs)}`]);
  if (c.providers !== null) rows.push(["Providers", String(c.providers)]);
  if (c.models !== null) rows.push(["Model entries", String(c.models)]);
  return card("6529 chain",
    c.network ? facts(rows) : el("p", { className: "cap", textContent: "Not read yet." }),
    c.network ? el("p", { className: "small mt8", textContent: runsWords(c) }) : null,
    c.problem ? el("p", { className: "small bad mt8", textContent: `The last read failed: ${c.problem}` }) : null,
    c.currencyLine ? howBox(c.currencyLine, "What $fake6529 is") : null,
    howBox(`This computer reads the chain through ${c.api}, and takes its word for every record.`, "Where it reads"));
}

/**
 * The passphrase box, and the secret's box for an import.
 * @param {WalletView} w
 * @param {boolean} secret
 */
function passFields(w, secret) {
  const pass = el("input", { id: "chain-passphrase", type: "password", value: draft.passphrase, autocomplete: "off" });
  pass.addEventListener("input", () => { draft.passphrase = pass.value; });
  const out = [field("Passphrase", pass, w.exists ? null : `At least ${w.minPassphrase} characters. The key is sealed under it in the data folder; without it the wallet can't be opened again.`)];
  if (secret) {
    const s = el("input", { id: "chain-secret", type: "password", className: "mono", value: draft.secret, autocomplete: "off", spellcheck: false });
    s.addEventListener("input", () => { draft.secret = s.value; });
    out.unshift(field("Secret key", s, "64 hex digits. Only a test key: anything this computer holds, its owner and its malware can spend."));
  }
  return out;
}

/**
 * The wallet: make or import one, unlock it, its balance and held
 * credits, and a transfer.
 * @param {WalletView} w
 * @param {SectionContext} ctx
 */
function walletCard(w, ctx) {
  if (w.error) return card("Chain wallet", errorRow(w.error, "The wallet can't be read."));
  if (!w.exists) {
    const make = btn("Make a new wallet", "btn-sm btn-primary", () => { draft.open = "create"; ctx.reload(); });
    const imp = btn("Import a key", "btn-sm btn-quiet", () => { draft.open = "import"; ctx.reload(); });
    const form = draft.open ? el("div", { className: "ai-form mt12" }, ...passFields(w, draft.open === "import")) : null;
    const go = draft.open ? btn(draft.open === "import" ? "Import and seal it" : "Make it", "btn-sm btn-primary", null) : null;
    if (go) {
      go.addEventListener("click", () => pressed(go, () => act("wallet", () => callJson(`/ai/v1/chain/wallet/${draft.open}`, "POST",
        draft.open === "import" ? { secret: draft.secret, passphrase: draft.passphrase } : { passphrase: draft.passphrase }), ctx)));
    }
    return card("Chain wallet",
      el("p", { className: "small", textContent: "This computer has no wallet for the 6529 chain. A wallet here signs the transactions that put it on the chain, and pays their fees in $fake6529." }),
      form,
      el("div", { className: "btns mt12" }, ...(draft.open ? [go, btn("Cancel", "btn-sm btn-quiet", () => { Object.assign(draft, { open: null, passphrase: "", secret: "" }); ctx.reload(); })] : [make, imp])),
      failed("wallet"),
      howBox("The key is a secp256k1 key, as Ethereum wallets use. The service seals it in keys/chain-wallet.json under your passphrase, with PBKDF2 and XChaCha20-Poly1305, and holds it open in memory until it stops or you lock it. Whoever can read the service's memory while it is open, or guess the passphrase, can spend what it holds.", "How the key is kept"));
  }
  const address = /** @type {string} */ (w.address);
  const rows = [setrow("Address", null, copyRow(address, "the wallet's address"))];
  rows.push(setrow("Balance", w.readAt ? `At finalized block ${w.readAt.height}.` : null, el("b", { textContent: fake(w.balanceText) })));
  const held = w.held || [];
  if (held.length) {
    const total = held.reduce((n, c) => n + BigInt(c.amount), 0n);
    const claim = btn("Claim them", "btn-sm btn-primary", null);
    claim.disabled = !w.unlocked;
    claim.addEventListener("click", () => pressed(claim, () => act("wallet", () => callJson("/ai/v1/chain/wallet/send", "POST", { action: "claim" }), ctx)));
    rows.push(setrow("Held for you", `${count(held.length, "credit", "credits")} the chain holds until this address claims them, ${fake(amountOf(total))} in all; the claim's fee comes out of them.`, claim));
  } else if (w.proven === false) {
    rows.push(setrow("First credit", "This address hasn't signed on the chain yet, so a transfer to it is held until it claims it here. A held credit is at least 1 $fake6529.", mark("off", "None held")));
  }
  if (!w.unlocked) {
    // The transfer's boxes are hidden while locked: what was typed in them
    // goes, and holds no poll back.
    Object.assign(draft, { to: "", amount: "" });
    const go = btn("Unlock", "btn-sm btn-primary", null);
    go.addEventListener("click", () => pressed(go, () => act("wallet", () => callJson("/ai/v1/chain/wallet/unlock", "POST", { passphrase: draft.passphrase }), ctx)));
    return card("Chain wallet", ...rows, el("div", { className: "ai-form mt12" }, ...passFields(w, false)), el("div", { className: "btns mt12" }, go), failed("wallet"),
      w.chainProblem ? el("p", { className: "small bad mt8", textContent: w.chainProblem }) : null);
  }
  const lockBtn = btn("Lock", "btn-sm btn-quiet", null);
  lockBtn.addEventListener("click", () => pressed(lockBtn, () => act("wallet", () => callJson("/ai/v1/chain/wallet/lock", "POST", {}), ctx)));
  return card("Chain wallet",
    ...rows,
    el("div", { className: "btns mt12" }, mark("ok", "Unlocked"), lockBtn),
    sentLine("wallet"),
    failed("wallet"),
    w.chainProblem ? el("p", { className: "small bad mt8", textContent: w.chainProblem }) : null,
    transferFold(ctx),
    howBox(w.currencyLine, "What $fake6529 is"));
}

/**
 * Base units as an amount of the currency.
 * @param {bigint} base
 */
export function amountOf(base) {
  const unit = 10n ** 18n;
  const frac = (base % unit).toString().padStart(18, "0").replace(/0+$/, "");
  return frac ? `${base / unit}.${frac}` : `${base / unit}`;
}

/** @param {SectionContext} ctx */
function transferFold(ctx) {
  const to = el("input", { id: "chain-to", className: "mono", value: draft.to, placeholder: "0x...", autocomplete: "off", spellcheck: false });
  to.addEventListener("input", () => { draft.to = to.value; });
  const amount = el("input", { id: "chain-amount", value: draft.amount, placeholder: "1.0", autocomplete: "off" });
  amount.addEventListener("input", () => { draft.amount = amount.value; });
  const go = btn("Send", "btn-sm btn-ghost", null);
  go.addEventListener("click", () => pressed(go, () => act("transfer", () => callJson("/ai/v1/chain/wallet/send", "POST", { action: "transfer", to: draft.to.trim(), amount: draft.amount.trim() }), ctx)
    .then(() => { if (!draft.error) Object.assign(draft, { to: "", amount: "" }); })));
  return el("details", { className: "how mt12", open: !!(draft.to || draft.amount || (draft.error && draft.error.where === "transfer")) },
    el("summary", { textContent: "Send $fake6529" }),
    el("div", { className: "ai-form mt8" }, field("To", to, "An address. One that never signed on the chain gets it only once it claims it, and only 1 or more."), field("Amount", amount)),
    el("div", { className: "btns mt12" }, go),
    sentLine("transfer"),
    failed("transfer"));
}

/** @type {Record<string, string>} */
const STEP_NAMES = {
  authorization: "The account's authorization of this computer's key",
  provider: "The provider record",
  grant: "The serving key's grant",
};

/** @type {Record<string, ["ok" | "wait" | "off" | "bad", string]>} */
const STEP_STATES = {
  waiting: ["off", "Waiting"], signing: ["wait", "Signing"], sent: ["wait", "Sent"], in_block: ["wait", "In a block"],
  final: ["ok", "Final"], holds: ["ok", "Already there"], signed: ["ok", "Signed"], failed: ["bad", "Failed"],
};

/**
 * One step of the setup.
 * @param {SetupStep} s
 */
function stepRow(s) {
  const [tone, word] = STEP_STATES[s.state] || [/** @type {"off"} */ ("off"), s.state];
  const words = [s.op, s.height !== null ? `block ${s.height}` : null].filter(Boolean).join(", ");
  return setrow(STEP_NAMES[s.step] || s.step, words || null, mark(tone, word), s.txId ? howBox(s.txId, "Transaction") : null);
}

/**
 * This computer's provider record on the chain, and the setup that puts
 * it there.
 * @param {ChainStatus} c
 * @param {WalletView} w
 * @param {NetStatus | null} s
 * @param {SectionContext} ctx
 */
function thisProviderCard(c, w, s, ctx) {
  const p = w.provider || null;
  const rows = [];
  if (p) {
    rows.push(setrow(`Provider ${p.number}`, `Contact ${p.contact.join(", ")}.`, mark(p.status === "active" ? "ok" : "off", p.status === "active" ? "Active" : "Paused")));
    if (w.recordCurrent === false) {
      rows.push(setrow("The record is out of date", `This computer's contact is now ${(w.thisContact || []).join(", ") || "unknown"}, or it offers something else: requesters still dial the record's.`, mark("wait", "Update")));
    }
  } else if (w.exists) {
    rows.push(setrow("Provider record", "The wallet's account has none yet.", mark("off", "None")));
  }
  if (c.prices && (c.prices.inPerM !== "0" || c.prices.outPerM !== "0")) {
    rows.push(setrow("Its prices", "What requesters pay for this computer's models, from [network] in the config. They pay only through a channel.", el("b", { textContent: priceWords(c.prices.inPerM, c.prices.outPerM) })));
  } else if (c.prices) {
    rows.push(setrow("Its prices", "Its models are free. price_in_per_m and price_out_per_m under [network] in the config set prices in $fake6529.", mark("off", "Free")));
  }
  if (w.exists) {
    const key = w.keyListed
      ? (w.keyActiveNow ? mark("ok", "Active") : mark("wait", `From ${formatUtc(/** @type {number} */ (w.keyActiveFrom))}`))
      : mark("off", "Not listed");
    rows.push(setrow("This computer's serving key", w.keyListed ? (w.keyActiveNow ? "Requesters that read the chain use it." : "Requesters use it once it is active, from the second hour boundary after its grant.") : "The provider record doesn't list it yet.", key));
    rows.push(setrow("Authorization", "The account's signature that names this computer's key, which its provider document carries.", w.authorized ? mark("ok", "Signed") : mark("off", "Not yet")));
  }
  const setup = w.setup;
  const steps = setup.steps.length ? el("div", { className: "mt12" }, ...setup.steps.map(stepRow)) : null;
  const ready = !!(w.exists && w.provider && w.keyListed && w.authorized && w.provider.status === "active" && w.recordCurrent !== false);
  let action = null;
  if (!c.runs.providers) {
    action = el("p", { className: "cap mt8", textContent: "The chain's rule version doesn't run provider records yet." });
  } else if (!w.exists) {
    action = el("p", { className: "cap mt8", textContent: "Make or import a wallet first." });
  } else if (!w.unlocked) {
    action = el("p", { className: "cap mt8", textContent: "Unlock the wallet to put this computer on the chain." });
  } else if (!s || s.serving.state === "off") {
    action = el("p", { className: "cap mt8", textContent: "Offer a model on the network first, under What this computer offers." });
  } else if (setup.running) {
    action = el("p", { className: "cap mt8", textContent: "Each transaction is sent once the one before it is final, about 15 minutes each." });
  } else if (!ready) {
    const go = btn(p ? "Bring the record up to date" : "Put this computer on the chain", "btn-sm btn-primary", null);
    go.addEventListener("click", () => pressed(go, () => act("provider", () => callJson("/ai/v1/chain/wallet/provider", "POST", {}), ctx)));
    action = el("div", { className: "btns mt12" }, go);
  }
  return card("This computer on the chain",
    ...rows,
    steps,
    setup.problem ? el("p", { className: "small bad mt8", textContent: `The setup stopped: ${setup.problem}` }) : null,
    action,
    failed("provider"),
    howBox("The wallet signs three things: the account's authorization of this computer's serving key, which stays off the chain; the provider record with this computer's contact addresses; and the grant that lists its serving key. Each fee is paid in $fake6529, under the most fee the config allows.", "What it signs"),
    modelsRegister(c, s, ctx));
}

/**
 * This computer's models, each with Register while the chain runs the
 * model registry.
 * @param {ChainStatus} c
 * @param {NetStatus | null} s
 * @param {SectionContext} ctx
 */
function modelsRegister(c, s, ctx) {
  const names = s ? s.serving.models : [];
  if (!names.length) return null;
  if (!c.runs.models) {
    return el("p", { className: "cap mt12", textContent: `Registering its models waits for a rule version with the model registry; the chain runs ${c.ruleVersion ?? "none"}.` });
  }
  return el("div", { className: "mt12" }, el("b", { textContent: "Its models in the registry" }),
    ...names.map((id) => {
      const name = id.split("@")[0];
      const go = btn("Register", "btn-sm btn-ghost", null);
      go.addEventListener("click", () => pressed(go, () => act("provider", () => callJson("/ai/v1/chain/wallet/send", "POST", { action: "model", model: name }), ctx)));
      return setrow(name, null, go);
    }),
    sentLine("provider"));
}

/** The modalities Try sends a request for. */
const TRIED = ["chat", "embeddings"];

/**
 * Sends a short request to `id` and keeps what came back.
 * @param {string} id
 * @param {string} modality
 * @param {SectionContext} ctx
 */
async function tryModel(id, modality, ctx) {
  const t0 = Date.now();
  try {
    if (modality === "embeddings") {
      const r = /** @type {{ data: { embedding: number[] }[] }} */ (await callJson("/v1/embeddings", "POST", { model: id, input: "6529" }));
      draft.tried[id] = `An embedding of ${r.data[0].embedding.length} numbers, in ${Date.now() - t0} ms.`;
    } else {
      const r = /** @type {{ choices: { message: { content: string } }[] }} */ (await callJson("/v1/chat/completions", "POST",
        { model: id, messages: [{ role: "user", content: "Say hello in five words." }], max_tokens: 32 }));
      draft.tried[id] = `"${(r.choices[0].message.content || "").trim()}", in ${Date.now() - t0} ms.`;
    }
  } catch (err) {
    if (isAbort(err)) return;
    draft.tried[id] = `It failed: ${err instanceof Error ? err.message : String(err)}`;
  }
  ctx.reload();
}

/**
 * The providers the chain lists, each with whether this computer reached
 * it and the models its document offers, each with Try.
 * @param {ChainListing} l
 * @param {NetStatus | null} s
 * @param {SectionContext} ctx
 */
function providersCard(l, s, ctx) {
  if (!l.runs) {
    return card("Providers on the chain", el("p", { className: "cap", textContent: l.problem ? `The chain wasn't read: ${l.problem}` : "The chain's rule version doesn't run provider records yet." }));
  }
  const list = l.providers || [];
  if (!list.length) return card("Providers on the chain", el("p", { className: "cap", textContent: "No provider is on the chain yet." }));
  return card("Providers on the chain", ...list.map((p) => {
    const listed = s ? s.listed.find((x) => x.source === "chain" && x.account && x.account.toLowerCase() === p.account.toLowerCase()) : undefined;
    const active = p.keys.filter((k) => k.activeNow).length;
    const state = p.skipped ? mark("off", p.skipped === "paused" ? "Paused" : "No key yet")
      : listed && listed.state === "this" ? mark("ok", "This computer")
        : listed && listed.models.length ? mark("ok", "Reached") : mark("wait", s ? "Not reached yet" : "Network off");
    // A document names its models; the network's view of each has its ID,
    // which a request names, and what it does.
    const models = listed && listed.state !== "this" ? listed.models.map((name) => {
      const m = s ? s.models.find((x) => x.name === name) : undefined;
      if (!m) return setrow(name, "Not among the network's models yet.", mark("wait", "Waiting"));
      if (!TRIED.includes(m.modality)) return setrow(name, `${m.modality}: Try sends chat and embeddings only.`, mark("off", "No Try"));
      const go = btn("Try", "btn-sm btn-ghost", null);
      go.addEventListener("click", () => pressed(go, () => tryModel(m.id, m.modality, ctx)));
      return setrow(name, draft.tried[m.id] || `${m.modality}, ${priceWords(m.priceInPerM, m.priceOutPerM)}`, go);
    }) : [];
    return el("div", {},
      setrow(`Provider ${p.number}`, `${shortHash(p.account)}, ${count(active, "key", "keys")} active.`, state,
        howBox(`Account ${p.account}. Contact ${p.contact.join(", ")}.`, "Details")),
      ...models);
  }),
  howBox("Requests go to a provider the chain lists once its record is active and one of its keys is, and its document is signed by such a key for the record's account.", "Which ones it uses"));
}

/**
 * A price per million tokens in base units, as the page says it.
 * @param {string | null | undefined} inPerM
 * @param {string | null | undefined} outPerM
 */
export function priceWords(inPerM, outPerM) {
  if (!inPerM && !outPerM) return "Free";
  const at = (/** @type {string | null | undefined} */ v) => fake(amountOf(BigInt(v || "0")));
  return `${at(outPerM)} per million tokens out, ${at(inPerM)} in`;
}

/** @type {Record<string, ["ok" | "wait" | "off" | "bad", string]>} */
const CHANNEL_STATES = {
  opening: ["wait", "Opening"], open: ["ok", "Open"], closing: ["wait", "Closing"], closed: ["off", "Closed"], failed: ["bad", "Failed"],
};

/**
 * The payment channels: one to open, those this computer opened with what
 * each spent and its close, and those that pay this computer with what
 * each can collect.
 * @param {ChainStatus} c
 * @param {WalletView} w
 * @param {ChainListing} providers
 * @param {ChannelList | null} list
 * @param {SectionContext} ctx
 */
function channelsCard(c, w, providers, list, ctx) {
  if (!c.runs.channels) {
    return card("Payment channels", el("p", { className: "cap", textContent: `Paying a provider through a channel waits for a rule version that runs them; the chain runs ${c.ruleVersion ?? "none"}.` }),
      howBox("A channel locks an amount of $fake6529 for one provider until an end date. Each request then pays with vouchers signed by this computer's pay key, and the provider claims the newest. A close returns the rest at once; without one, the chain returns it after the end date and a day's grace.", "How it works"));
  }
  const rows = [];
  for (const p of (list ? list.paying : [])) {
    const [tone, word] = CHANNEL_STATES[p.state] || ["off", p.state];
    let action = null;
    if (p.state === "open" && p.closeHeld && w.unlocked) {
      const go = btn("Close", "btn-sm btn-ghost", null);
      go.addEventListener("click", () => pressed(go, () => act("channels", () => callJson("/ai/v1/chain/wallet/send", "POST", { action: "close", channel: p.channelId }), ctx)));
      action = go;
    }
    const words = `To ${shortHash(p.provider)}: ${fake(p.spentText)} spent of ${fake(p.depositedText)}, ${fake(p.paidText)} claimed. Ends ${formatUtc(p.expiresAt)}.`;
    const how = [`Channel ${p.channelId}.`,
      p.closeHeld ? `Close sends the provider ${fake(p.closeFinalText)} and the rest back to this wallet.` : "No close from the provider yet: it signs one after each paid request.",
      p.settleAt ? `Without a close, the rest comes back after ${formatUtc(p.settleAt)}.` : "",
      p.problem ? `Problem: ${p.problem}.` : ""].filter(Boolean).join(" ");
    rows.push(setrow("Paying", words, [mark(tone, word), ...(action ? [action] : [])], howBox(how, "Details")));
  }
  for (const r of (list ? list.served : [])) {
    let action = null;
    if (!r.ended && w.unlocked && r.claimableText !== "0") {
      const go = btn("Collect now", "btn-sm btn-ghost", null);
      go.addEventListener("click", () => pressed(go, () => act("channels", () => callJson("/ai/v1/chain/wallet/send", "POST", { action: "collect", channel: r.channelId }), ctx)));
      action = go;
    }
    const words = `From ${shortHash(r.payer)}: ${fake(r.chargedText)} charged, ${fake(r.paidText)} collected of ${fake(r.depositedText)}.`;
    rows.push(setrow("Paid to this computer", words, [r.ended ? mark("off", "Ended") : mark("ok", `${fake(r.claimableText)} to collect`), ...(action ? [action] : [])],
      howBox(`Channel ${r.channelId}. This computer collects by itself once the requests pause, every few minutes at most. Ends ${formatUtc(r.expiresAt)}.${r.claimTx ? ` Last claim ${r.claimTx}.` : ""}`, "Details")));
  }
  const others = (providers.providers || []).filter((p) => !w.address || p.account.toLowerCase() !== w.address.toLowerCase());
  let form = null;
  if (w.exists && w.unlocked && others.length) {
    const pick = el("select", { id: "chain-open-to" }, el("option", { value: "", textContent: "Choose a provider" }),
      ...others.map((p) => el("option", { value: p.account, textContent: `Provider ${p.number}, ${shortHash(p.account)}`, selected: draft.openTo === p.account })));
    pick.addEventListener("change", () => { draft.openTo = pick.value; });
    const amount = el("input", { id: "chain-open-amount", value: draft.openAmount, autocomplete: "off" });
    amount.addEventListener("input", () => { draft.openAmount = amount.value; });
    const days = el("input", { id: "chain-open-days", value: draft.openDays, autocomplete: "off", inputMode: "numeric" });
    days.addEventListener("input", () => { draft.openDays = days.value; });
    const go = btn("Open the channel", "btn-sm btn-primary", null);
    go.addEventListener("click", () => pressed(go, () => act("channels", () => callJson("/ai/v1/chain/wallet/send", "POST",
      { action: "open", to: draft.openTo, amount: draft.openAmount.trim(), days: Number(draft.openDays) || 7 }), ctx)
      .then(() => { if (!draft.error) draft.openTo = ""; })));
    form = el("div", { className: "mt16" }, el("b", { textContent: "Open a channel" }),
      el("div", { className: "ai-form mt8" },
        field("Provider", pick, "Requests to it then pay from the channel, at the prices its offers name."),
        field("Amount", amount, "$fake6529 locked for this provider, 0.1 to 10."),
        field("Days", days, "Until the end date, 1 to 90. The rest comes back a day after it, or at once with a close.")),
      el("div", { className: "btns mt12" }, go));
  } else if (!w.unlocked) {
    form = el("p", { className: "cap mt8", textContent: "Unlock the wallet to open a channel." });
  }
  return card("Payment channels",
    ...(rows.length ? rows : [el("p", { className: "cap", textContent: "No channel yet." })]),
    sentLine("channels"),
    failed("channels"),
    form,
    howBox("Each request to a provider you hold a channel with pays from it: this computer signs vouchers with its pay key, a little ahead of what the reply costs, and the provider claims the newest. After each paid request the provider's wallet signs a close at what it charged, and Close sends it. Without a close, the chain returns the rest a day after the end date.", "How it works"));
}

/**
 * The model registry's entries.
 * @param {ChainListing} l
 */
function modelsCard(l) {
  if (!l.runs) {
    return card("Models on the chain", el("p", { className: "cap", textContent: `The chain's rule version ${l.ruleVersion ?? ""} doesn't run the model registry yet.`.replace("  ", " ") }));
  }
  const list = l.models || [];
  if (!list.length) return card("Models on the chain", el("p", { className: "cap", textContent: "The registry has no entry yet." }));
  return card("Models on the chain", facts(list.map((m) => [
    String(m.number),
    `${m.name || shortHash(m.modelId)}, ${m.status}, by ${shortHash(m.registrant)}${m.differs ? `. ${m.differs}` : ""}`,
  ])));
}

/**
 * The chain's cards, or one that says the chain is off.
 * @param {NetStatus | null} s
 * @param {SectionContext} ctx
 * @returns {Promise<HTMLElement[]>}
 */
export async function chainCards(s, ctx) {
  /** @type {ChainStatus} */
  let c;
  try {
    c = await callJson("/ai/v1/chain");
  } catch (err) {
    if (isAbort(err)) throw err;
    if (err instanceof ApiError && err.code === "chain_off") {
      return [card("6529 chain", el("p", { className: "small", textContent: "The 6529 chain is off on this computer." }),
        el("p", { className: "cap mt8", textContent: "To turn it on, add [chain] with enabled = true, the chain API's api and its network_id to the config file, then start the service again." }))];
    }
    return [card("6529 chain", errorRow(err))];
  }
  const [w, providers, models, list] = await Promise.all([
    // A wallet that can't be read is said in its own card; the rest shows.
    callJson("/ai/v1/chain/wallet").catch((/** @type {unknown} */ err) => {
      if (isAbort(err)) throw err;
      return /** @type {WalletView} */ ({ exists: false, unlocked: false, address: null, minPassphrase: 8, currencyLine: "", signProblem: null, setup: { running: false, account: null, startedMs: 0, doneMs: 0, steps: [], problem: null }, error: err });
    }),
    callJson("/ai/v1/chain/providers").catch((/** @type {unknown} */ err) => ({ runs: false, problem: err instanceof Error ? err.message : String(err) })),
    callJson("/ai/v1/chain/models").catch((/** @type {unknown} */ err) => ({ runs: false, problem: err instanceof Error ? err.message : String(err) })),
    callJson("/ai/v1/chain/channels").catch(() => null),
  ]);
  const box = el("div", { dataset: { chain: "" } },
    statusCard(c), walletCard(w, ctx), thisProviderCard(c, w, s, ctx), providersCard(providers, s, ctx),
    channelsCard(c, w, providers, list, ctx), modelsCard(models));
  return [box];
}
