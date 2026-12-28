// @ts-check
// Provider › Network: this computer on the 6529 AI network. How it takes
// part, the transport and what peers see, the models it offers and whom it
// serves while it serves, the requests it served and sent, the receipts it
// keeps, what it serves for others beside inference, the models the listed providers offer, the
// providers it uses with each one's state and round trip, and its peers.
// The page changes the transport, what it offers, whom it serves, and adds
// and removes providers; each change that shows this computer to more of
// the network asks first, in place. It reads GET /ai/v1/network every 10
// seconds while it is open, and not while a change is being made here.

import { tr } from "./language.js";
import { callJson, errorText, isAbort } from "./api.js";
import {
  RECEIPT_HOW, RESTART, VOUCHERS_LINE, accountList, addWarning, andList, connectionWords, count, formatUtc, latencyWords, listedText, networkOffers,
  newlyOffered, offerWords, providerBody, receiptListRows, receiptRows, removeWords, servingText, shortHash, sourceWords, toggleOffer,
  transportText, transportWarning, whomWords, widenWarning, widens,
} from "./format.js";
import { loadModels } from "./key.js";
import { btn, el } from "./page.js";
import { chainBusy, chainCards } from "./provider-chain.js";
import { networkCard } from "./provider-start.js";
import { card, copyRow, errorRow, facts, field, howBox, mark, pressed, setrow } from "./ui.js";

/**
 * @typedef {import("./api-types").NetworkReply} NetworkReply
 * @typedef {import("./api-types").NetworkChoiceView} NetworkChoiceView
 * @typedef {import("./api-types").NetStatus} NetStatus
 * @typedef {import("./api-types").ReceiptView} ReceiptView
 * @typedef {import("./api-types").ListedView} ListedView
 * @typedef {import("./api-types").SourcedProvider} SourcedProvider
 * @typedef {import("./api-types").ProviderBody} ProviderBody
 * @typedef {import("./api-types").NetworkSettings} NetworkSettings
 * @typedef {import("./api-types").Whom} Whom
 * @typedef {import("./provider.js").SectionContext} SectionContext
 * @typedef {"anyone" | "accounts" | "listed"} WhomWay
 * @typedef {{ kind: "add", body: ProviderBody }
 *   | { kind: "remove", key: string, title: string, source: import("./api-types").Source }
 *   | { kind: "settings", title: string, words: string, go: string, keep: string, body: NetworkSettings }} Confirm
 */

/**
 * What the person typed or picked here and hasn't saved yet. It outlives
 * the section's redraws, and while it holds anything the poll waits.
 */
const draft = {
  contact: "",
  account: "",
  /** @type {string | null} */
  transport: null,
  /** The models picked; null for every model; undefined while untouched. @type {Set<string> | null | undefined} */
  offer: undefined,
  /** @type {WhomWay | null} */
  whom: null,
  accounts: "",
  /** @type {Confirm | null} */
  confirm: null,
  /** The last change that failed, by the card it was made in. @type {{ where: string, err: unknown } | null} */
  error: null,
};

/** Forgets every change not saved, and what failed. */
function clearDraft() {
  Object.assign(draft, { contact: "", account: "", transport: null, offer: undefined, whom: null, accounts: "", confirm: null, error: null });
}

/** Whether a change is being made here, so the poll leaves the section as it is. */
function editing() {
  const active = document.activeElement;
  const typing = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement;
  return !!(draft.contact || draft.account || draft.accounts || draft.confirm || draft.transport !== null
    || draft.offer !== undefined || draft.whom !== null || (typing && active.closest("[data-network]")));
}

/**
 * Runs one change against the API, then draws the section again; a failure
 * stays in `draft.error`, under the card it was made in.
 * @param {string} where
 * @param {() => Promise<unknown>} call
 * @param {SectionContext} ctx
 */
async function change(where, call, ctx) {
  try {
    await call();
    clearDraft();
    loadModels();
  } catch (err) {
    if (isAbort(err)) return;
    // The choices go back to what is in force, and the error says why;
    // only words typed in a box stay.
    Object.assign(draft, { confirm: null, transport: null, offer: undefined, whom: null, error: { where, err } });
  }
  ctx.reload();
}

/**
 * The error of the last change made in `where`, if it failed.
 * @param {string} where
 */
function failed(where) {
  return draft.error && draft.error.where === where ? errorRow(draft.error.err) : null;
}

/**
 * A question asked in place before a change, with the safe choice second
 * and quiet.
 * @param {string} title
 * @param {string} words
 * @param {string} go The button that makes the change.
 * @param {string} keep The button that leaves things as they are.
 * @param {() => Promise<void>} act
 * @param {SectionContext} ctx
 * @param {boolean} [ends] The change ends something, so keeping it comes first.
 */
function ask(title, words, go, keep, act, ctx, ends = false) {
  const yes = btn(go, ends ? "btn-sm btn-ghost" : "btn-sm btn-primary", null);
  yes.addEventListener("click", () => pressed(yes, act));
  const no = btn(keep, ends ? "btn-sm btn-primary" : "btn-sm btn-quiet", () => { draft.confirm = null; draft.transport = null; ctx.reload(); });
  return el("div", { className: `card tight mt12${ends ? " bad-card" : ""}`, role: "alertdialog", "aria-label": title },
    el("b", { className: ends ? "bad" : "", textContent: title }),
    el("p", { className: "small mt4", textContent: words }),
    el("div", { className: "btns mt12" }, ...(ends ? [no, yes] : [yes, no])));
}

/**
 * Posts new settings, after asking when the change shows this computer to
 * more of the network.
 * @param {NetworkSettings} body
 * @param {{ title: string, words: string, go: string, keep: string } | null} question
 * @param {SectionContext} ctx
 */
function settle(body, question, ctx) {
  if (question) {
    draft.confirm = { kind: "settings", body, ...question };
    ctx.reload();
    return Promise.resolve();
  }
  return change(cardOf(body), () => callJson("/ai/v1/network/settings", "POST", body), ctx);
}

/**
 * The card a change of settings is made in, where its error shows.
 * @param {NetworkSettings} body
 */
function cardOf(body) {
  return body.transport ? "transport" : "settings";
}

/**
 * The addresses this computer's document gives: its onion address first,
 * then the announced ones, or else those it listens on.
 * @param {NetStatus} s
 */
function documentGives(s) {
  if (!s.announce.length) return tr("The addresses it listens on");
  return [...(s.transport.onion ? [s.transport.onion] : []), ...s.announce].join(", ");
}

/** @type {[string, string, string][]} */
const TRANSPORTS = [
  ["tor", tr("Through Tor"), tr("Peers see an onion address, never this computer's IP address.")],
  ["direct", tr("Directly"), tr("Peers see this computer's IP address. Replies start sooner.")],
  ["both", tr("Tor and direct"), tr("Its document gives both, for a provider with a public address.")],
];

/**
 * The transport's three choices, and the question before one that shows
 * this computer's IP address.
 * @param {NetworkChoiceView} c
 * @param {SectionContext} ctx
 */
function transportChoice(c, ctx) {
  const shown = draft.transport || c.transport;
  const radios = TRANSPORTS.map(([way, title, words]) => {
    const on = way === shown;
    const b = el("button", { type: "button", className: `radio${on ? " on" : ""}`, role: "radio", "aria-checked": String(on) },
      el("span", { className: "rd" }), el("div", {}, el("b", { textContent: title }), el("span", { textContent: words })));
    b.addEventListener("click", () => {
      if (way === c.transport) {
        draft.transport = null;
        draft.confirm = null;
        ctx.reload();
        return;
      }
      const warning = transportWarning(c.transport, way);
      draft.transport = way;
      const restart = c.use ? ` ${RESTART}` : "";
      const question = warning
        ? { title: way === "both" ? tr("Before you add direct addresses") : tr("Before you connect directly"), words: `${warning}${restart}`, go: way === "both" ? tr("Add direct addresses") : tr("Connect directly"), keep: tr("Keep Tor") }
        : null;
      settle({ transport: way }, question, ctx);
    });
    return b;
  });
  return el("div", { className: "radios full mt12", role: "radiogroup", "aria-label": tr("How it connects") }, ...radios);
}

/**
 * @param {NetStatus | null} s
 * @param {NetworkChoiceView | null} c
 * @param {SectionContext} ctx
 */
function thisComputer(s, c, ctx) {
  const confirm = draft.confirm && draft.confirm.kind === "settings" && draft.confirm.body.transport ? draft.confirm : null;
  const choose = c ? [transportChoice(c, ctx), confirm ? askSettings(confirm, ctx) : null, failed("transport"), el("div", { className: "mt12" })] : [];
  if (!s) {
    if (!c) return null;
    return card(tr("This computer"),
      setrow(tr("Transport"), tr("Set it now; it holds when the network starts."), mark("off", TRANSPORTS.find(([w]) => w === c.transport)?.[1] || c.transport)),
      ...choose);
  }
  const serving = servingText(s.serving, !!c);
  const transport = transportText(s.transport);
  return card(tr("This computer"),
    setrow(tr("Serving"), serving.words, mark(serving.tone, serving.word),
      howBox(tr("A model it offers is served once your account's authorization lists this computer's key, and while its engine is ready. VMs and the other offers are made while they run here."), tr("When it serves"))),
    setrow(tr("Transport"), transport.words, mark(transport.tone, transport.word), howBox(transport.sees, tr("What peers see"))),
    ...choose,
    facts([
      [tr("Network"), `${s.network} (${s.tag})`],
      [tr("Peer ID"), copyRow(s.peerId, tr("the peer ID"))],
      ...(s.transport.onion ? /** @type {[string, HTMLElement][]} */ ([[tr("Onion address"), copyRow(s.transport.onion, tr("the onion address"))]]) : []),
      [tr("Listening on"), s.listening.length ? s.listening.join(", ") : tr("Nothing: it only dials out")],
      ...(s.serving.state === "off" ? [] : /** @type {[string, string][]} */ ([
        [tr("Its document gives"), documentGives(s)],
        [tr("Requests at once"), tr`${s.serving.running} of ${s.serving.maxConcurrent}`],
      ])),
    ]));
}

/**
 * The question before a change of settings.
 * @param {Extract<Confirm, { kind: "settings" }>} q
 * @param {SectionContext} ctx
 */
function askSettings(q, ctx) {
  return ask(q.title, q.words, q.go, q.keep, () => change(cardOf(q.body), () => callJson("/ai/v1/network/settings", "POST", q.body), ctx), ctx);
}

/** @param {Whom} w @returns {WhomWay} */
function whomWay(w) {
  return w.allowAccounts.length ? "listed" : w.requireAccount ? "accounts" : "anyone";
}

/** @type {[WhomWay, string][]} */
const WHOM_WAYS = [
  ["anyone", tr("Anyone")],
  ["accounts", tr("Accounts that prove themselves")],
  ["listed", tr("Only these accounts")],
];

/**
 * The models it offers and whom it serves, while it serves.
 * @param {NetworkChoiceView} c
 * @param {SectionContext} ctx
 */
function servingCard(c, ctx) {
  // Models.
  const picked = draft.offer === undefined ? (c.offer === null ? null : new Set(c.offer)) : draft.offer;
  const every = el("input", { type: "checkbox", id: "offer-every", checked: picked === null });
  every.addEventListener("change", () => { draft.offer = every.checked ? null : new Set(c.models); ctx.reload(); });
  const boxes = c.models.map((m, i) => {
    const box = el("input", { type: "checkbox", id: `offer-${i}`, checked: picked === null || picked.has(m), disabled: picked === null });
    box.addEventListener("change", () => {
      draft.offer = toggleOffer(draft.offer, c.offer, c.models, m, box.checked);
    });
    return el("label", { className: "ai-check", htmlFor: box.id }, box, el("span", { className: "mono", textContent: m }));
  });
  const saveModels = btn(tr("Save the models"), "btn-sm btn-ghost", null);
  saveModels.addEventListener("click", () => pressed(saveModels, () => {
    const after = draft.offer === undefined || draft.offer === null ? null : [...draft.offer].sort();
    const added = newlyOffered(c.offer, after, c.models);
    const question = added.length
      ? { title: tr("Offer more models?"), words: tr`Others' prompts run on ${andList(added)} here, and you read them. ${RESTART}`, go: tr("Offer them"), keep: tr("Keep it as it is") }
      : null;
    return settle({ offer: after === null ? ["*"] : after }, question, ctx);
  }));

  // Whom.
  const way = draft.whom || whomWay(c.whom);
  const radios = WHOM_WAYS.map(([w, title]) => {
    const on = w === way;
    const b = el("button", { type: "button", className: `radio${on ? " on" : ""}`, role: "radio", "aria-checked": String(on) },
      el("span", { className: "rd" }), el("div", {}, el("b", { textContent: title })));
    b.addEventListener("click", () => {
      draft.whom = w;
      if (w === "listed" && !draft.accounts) draft.accounts = c.whom.allowAccounts.join("\n");
      ctx.reload();
    });
    return b;
  });
  const accounts = el("textarea", { id: "whom-accounts", className: "input mono", rows: 3, value: draft.accounts || c.whom.allowAccounts.join("\n") });
  accounts.addEventListener("input", () => { draft.accounts = accounts.value; });
  const saveWhom = btn(tr("Save who it serves"), "btn-sm btn-ghost", null);
  saveWhom.addEventListener("click", () => pressed(saveWhom, () => {
    /** @type {Whom} */
    let after;
    try {
      after = way === "listed"
        ? { requireAccount: true, allowAccounts: accountList(draft.accounts || accounts.value) }
        : { requireAccount: way === "accounts", allowAccounts: [] };
      if (way === "listed" && !after.allowAccounts.length) throw new Error(tr("List at least one wallet address."));
    } catch (err) {
      draft.error = { where: "settings", err };
      ctx.reload();
      return Promise.resolve();
    }
    const question = widens(c.whom, after)
      ? { title: tr("Serve more requesters?"), words: `${widenWarning(c.whom, after)} ${RESTART}`, go: tr("Serve them"), keep: tr("Keep it as it is") }
      : null;
    return settle({ whom: after }, question, ctx);
  }));

  const confirm = draft.confirm && draft.confirm.kind === "settings" && !draft.confirm.body.transport ? draft.confirm : null;
  return card(tr("What it serves"),
    setrow(tr("Models"), offerWords(c.offer, c.models), null),
    c.models.length ? el("div", { className: "mt8" }, el("label", { className: "ai-check", htmlFor: every.id }, every, el("span", { textContent: tr("Every model served here") })), ...boxes) : null,
    c.models.length ? el("div", { className: "btns mt8" }, saveModels) : null,
    setrow(tr("Who it serves"), whomWords(c.whom), null),
    el("div", { className: "radios full mt12", role: "radiogroup", "aria-label": tr("Who it serves") }, ...radios),
    way === "listed" ? el("div", { className: "ai-form mt12" }, field(tr("Wallet addresses"), accounts, tr("One a line. Each must prove it is that account."))) : null,
    el("div", { className: "btns mt8" }, saveWhom),
    confirm ? askSettings(confirm, ctx) : null,
    failed("settings"),
    howBox(tr("The limits on requests at once and a minute from each requester, and the deny lists, come from the config's [network]. A deny list always wins."), tr("Where the limits come from")));
}

/** @param {NetStatus} s */
function requests(s) {
  const c = s.counts;
  return card(tr("Requests since the service started"), facts([
    [tr("Served here"), String(c.served)],
    [tr("Refused here"), String(c.refused)],
    [tr("Failed here"), String(c.failed)],
    [tr("Sent to others"), String(c.sent)],
    [tr("Moved to another provider"), String(c.failovers)],
    [tr("Served by nobody"), String(c.sendFailed)],
    [tr("Proofs of holding checked on others"), String(s.services.holdsChecked)],
  ]));
}

/**
 * The typed receipts this computer keeps, the newest of them, and what it
 * signed and took as a provider.
 * @param {NetStatus} s
 * @param {ReceiptView[] | null} list The newest receipts, or null when they didn't load.
 * @param {string} why Why they didn't load, as the API said, when it said.
 */
function receipts(s, list, why) {
  return card(tr("Receipts"),
    facts(receiptRows(s.receipts)),
    list && list.length
      ? el("div", { className: "mt12" }, el("b", { textContent: tr("Newest") }), facts(receiptListRows(list)))
      : el("p", { className: "cap mt8", textContent: list ? tr("No receipt yet.") : tr`The newest receipts didn't load.${why ? ` ${why}` : ""}` }),
    el("p", { className: "cap mt8", textContent: VOUCHERS_LINE }),
    howBox(RECEIPT_HOW, tr("What a receipt shows")));
}

/**
 * The sessions and egress tunnels this computer serves for others, and
 * its counts on those protocols. Null while it makes none of those offers.
 * @param {NetStatus} s
 */
function served(s) {
  const v = s.services;
  if (!v.offers.length && !v.sessions.length && !v.tunnels.length) return null;
  /** @type {[string, string][]} */
  const rows = [[tr("Offers"), v.offers.length ? networkOffers(v.offers) : tr("None beside inference now")]];
  for (const x of v.sessions) rows.push([x.id, tr`A session for ${x.requester}, since ${formatUtc(x.started)}${x.suspended ? tr(", suspended now") : ""}`]);
  for (const t of v.tunnels) {
    rows.push([t.client, tr`The egress tunnel of session ${t.session} on ${shortHash(t.peerId)}, for ${t.requester}: ${t.openNow} open, ${t.connections} since ${formatUtc(t.opened)}`]);
  }
  rows.push(
    [tr("Session calls answered"), String(v.sessionCalls)],
    [tr("Proofs of holding"), tr`${v.holdsAnswered} answered, ${v.holdsFailed} not`],
    [tr("Connections for others' tunnels"), String(v.egressConnections)],
    [tr("Refused on these protocols"), String(v.refused)],
  );
  return card(tr("Served for others beside inference"), facts(rows),
    howBox(tr("The Sessions section shows each session started over the network with the account or peer it runs for, and the Internet access section reads a tunnel's records by its client ID."), tr("Where to look")));
}

/** @param {NetStatus} s */
function models(s) {
  if (!s.models.length) {
    return card(tr("Models on the network"), el("p", { className: "cap", textContent: tr("No other provider offers a model yet.") }));
  }
  return card(tr("Models on the network"),
    facts(s.models.map((m) => [m.id, tr`${count(m.providers, "provider", "providers")}, ${m.class} class`])),
    el("p", { className: "cap mt8", textContent: tr("Chat lists them with (on another computer) after the name.") }));
}

/**
 * A provider's title: its account once known, else its first contact
 * address.
 * @param {{ account: string | null, contact: string[] }} p
 */
function titleOf(p) {
  return p.account ? shortHash(p.account) : p.contact[0] || tr("A provider");
}

/**
 * One provider on the list, with its state while the network runs, and
 * its Remove.
 * @param {SourcedProvider} p
 * @param {ListedView | undefined} l Its state, while the network runs.
 * @param {boolean} on Whether the network runs.
 * @param {SectionContext} ctx
 */
function providerRow(p, l, on, ctx) {
  const title = l && l.state === "this" ? tr("This computer") : titleOf(l || p);
  const row = l ? listedText(l) : { tone: /** @type {const} */ ("off"), word: on ? tr("Not reached") : tr("Off"), words: on ? tr("Not dialed yet.") : tr("Dialed once the network is on.") };
  const latency = l ? latencyWords(l.rttMs) : "";
  const details = [
    sourceWords(p.source),
    tr`Contact ${p.contact.join(", ")}.`,
    l && l.peerId ? tr`Peer ${l.peerId}.` : "",
    l && l.account ? tr`Account ${l.account}.` : p.account ? tr`Account ${p.account}.` : "",
    l && l.fetched ? tr`Its document came ${formatUtc(l.fetched)}.` : "",
  ].filter(Boolean).join(" ");
  const remove = btn(tr("Remove"), "btn-sm btn-quiet", () => {
    draft.confirm = { kind: "remove", key: p.key, title, source: p.source };
    ctx.reload();
  });
  const q = draft.confirm && draft.confirm.kind === "remove" && draft.confirm.key === p.key ? draft.confirm : null;
  const confirm = q
    ? ask(tr`Stop using ${q.title}?`, removeWords(q.source), tr("Remove"), tr("Keep it"),
      () => change("providers", () => callJson("/ai/v1/network/providers/remove", "POST", { key: q.key }), ctx), ctx, true)
    : null;
  return el("div", {},
    setrow(title, [row.words, latency].filter(Boolean).join(" "), [mark(row.tone, row.word), remove], howBox(details, tr("Details"))),
    confirm);
}

/**
 * The form that adds a provider, and the question before it is used.
 * @param {NetworkChoiceView} c
 * @param {SectionContext} ctx
 */
function addForm(c, ctx) {
  const contact = el("input", { id: "provider-contact", className: "mono", value: draft.contact, placeholder: "/onion3/...:4529", autocomplete: "off", spellcheck: false });
  contact.addEventListener("input", () => { draft.contact = contact.value; });
  const account = el("input", { id: "provider-account", className: "mono", value: draft.account, placeholder: "0x...", autocomplete: "off", spellcheck: false });
  account.addEventListener("input", () => { draft.account = account.value; });
  const add = btn(tr("Add the provider"), "btn-sm btn-ghost", () => {
    try {
      draft.confirm = { kind: "add", body: providerBody(contact.value, account.value) };
      draft.error = null;
    } catch (err) {
      draft.error = { where: "providers", err };
    }
    ctx.reload();
  });
  const q = draft.confirm && draft.confirm.kind === "add" ? draft.confirm : null;
  return el("div", { className: "mt16" },
    el("b", { textContent: tr("Add a provider") }),
    el("div", { className: "ai-form mt8" },
      field(tr("Contact address"), contact, tr("Its onion address, or up to 3 direct addresses. Each can end in /p2p/ and its peer ID.")),
      field(tr("Account"), account, tr("Optional: the wallet address its documents must carry."))),
    el("div", { className: "btns mt12" }, add),
    q ? ask(tr("Before you use it"), addWarning(c.transport, c.allowDirect, q.body.contact), tr("Use this provider"), tr("Keep it as it is"),
      () => change("providers", () => callJson("/ai/v1/network/providers", "POST", q.body), ctx), ctx) : null);
}

/**
 * The providers the page removed from the config or the chain, each with
 * Use again.
 * @param {NetworkChoiceView} c
 * @param {SectionContext} ctx
 */
function removedFold(c, ctx) {
  if (!c.removed.length) return null;
  const rows = c.removed.map((p) => setrow(titleOf(p), sourceWords(p.source),
    btn(tr("Use again"), "btn-sm btn-quiet", () => {
      draft.confirm = { kind: "add", body: p.account ? { contact: p.contact, account: p.account } : { contact: p.contact } };
      ctx.reload();
    })));
  return el("details", { className: "how mt12" }, el("summary", { textContent: tr`Removed on this computer: ${c.removed.length}` }), ...rows);
}

/**
 * Every provider on the list from every source, with each one's state and
 * round trip while the network runs; the page adds and removes them.
 * @param {NetStatus | null} s
 * @param {NetworkChoiceView | null} c
 * @param {SectionContext} ctx
 */
function providers(s, c, ctx) {
  const from = howBox(tr("Each comes from the config's [network], from this page, or later from the 6529 chain. Requests go to these providers only. Removing one here leaves the config as it is."), tr("Where they come from"));
  const problems = (s ? s.sources : []).filter((v) => v.problem)
    .map((v) => el("p", { className: "small bad", textContent: `${sourceWords(v.source)} ${v.problem}` }));
  if (!c) {
    const listed = s ? s.listed : [];
    if (!listed.length) return card(tr("Providers"), el("p", { className: "cap", textContent: tr("The config lists no provider to use.") }), from);
    return card(tr("Providers"), ...listed.map((l) => {
      const row = listedText(l);
      return setrow(titleOf(l), [row.words, latencyWords(l.rttMs)].filter(Boolean).join(" "), mark(row.tone, row.word));
    }), from);
  }
  const rows = c.list.map((p) => providerRow(p, s ? s.listed.find((l) => l.key === p.key) : undefined, !!s, ctx));
  return card(tr("Providers"),
    ...(rows.length ? rows : [el("p", { className: "cap", textContent: tr("No provider is listed yet.") })]),
    ...problems,
    failed("providers"),
    addForm(c, ctx),
    removedFold(c, ctx),
    from);
}

/** The Peers card's How?. */
const PEERS_HOW =
  tr("A post-quantum connection mixes an ML-KEM-768 secret into its keys beside X25519: reading recorded traffic later takes breaking both. QUIC and Tor's own circuits stay classical.");

/** @param {NetStatus} s */
function peers(s) {
  const n = s.counts.downgraded;
  const downgraded = n > 0
    ? el("p", { className: "cap mt8", textContent: tr`Closed since the service started: ${n} ${n === 1 ? tr("connection") : tr("connections")} on X25519 alone with a peer that offers ML-KEM-768.` })
    : null;
  if (!s.peers.length) {
    return card(tr("Peers"), el("p", { className: "cap", textContent: tr("No peer is connected.") }), downgraded);
  }
  // A peer that reached this computer's onion service has no address.
  const none = s.transport.onion ? tr("through Tor, with no address") : tr("address unknown");
  return card(tr("Peers"), facts(s.peers.map((p) => {
    const sec = connectionWords(p.connections);
    return [
      shortHash(p.peerId),
      `${p.address || none}${p.network === "other" ? tr(", on another network") : ""}${p.agent ? `, ${p.agent}` : ""}${p.rttMs === null ? "" : tr`, round trip ${p.rttMs} ms`}${sec ? `; ${sec}` : ""}`,
    ];
  })), downgraded, howBox(PEERS_HOW, tr("What post-quantum means here")));
}

/** @type {import("./provider.js").Section} */
export const networkSection = {
  id: "network",
  label: tr("Network"),
  poll: true,
  busy: () => editing() || chainBusy(),
  async load(box, ctx) {
    // The newest receipts load beside the network's state; the card says
    // why when they don't.
    const newest = callJson("/ai/v1/network/receipts?limit=10").then(
      (/** @type {{ data: ReceiptView[] }} */ got) => ({ list: got.data, why: "", aborted: false }),
      (/** @type {unknown} */ err) => ({ list: null, why: errorText(err, ""), aborted: isAbort(err) }));
    /** @type {NetworkReply} */
    const reply = await callJson("/ai/v1/network");
    const s = reply.enabled ? reply.status : null;
    const c = reply.choice;
    if (!c && !s) {
      box.replaceChildren(card(tr("Network"),
        el("p", { className: "small", textContent: tr("The network is off on this computer.") }),
        el("p", { className: "cap mt8", textContent: tr("To turn it on, add [network] with enabled = true to the config file, then start the service again.") }),
        howBox(tr("With the network on, chat, images and speech can use models other providers serve, and this computer can offer the models listed under offer."), tr("What it does"))));
      return;
    }
    const got = s ? await newest : { list: null, why: "", aborted: false };
    if (got.aborted) return;
    const chain = await chainCards(s, ctx);
    box.dataset.network = "";
    box.replaceChildren(
      ...(c ? [networkCard(reply, ctx)] : []),
      ...[thisComputer(s, c, ctx), c && c.serve ? servingCard(c, ctx) : null].filter((x) => x !== null),
      ...(s ? [models(s), requests(s), receipts(s, got.list, got.why), ...[served(s)].filter((x) => x !== null)] : []),
      providers(s, c, ctx),
      ...chain,
      ...(s ? [peers(s)] : []),
    );
  },
};
