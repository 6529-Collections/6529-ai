// @ts-check
// Provider › Start: a first run on one screen. What this computer can run,
// a short list of registry models that fit with one button to fetch and
// serve each, the three ways to take part in the 6529 AI network and what
// each sends where, and the 6529 account that serving needs. While the
// config hides the network from the page, Start shows the models alone.
// On a processor the engines can't run on, it says so and lists none.

import { tr } from "./language.js";
import { beginLink, staleWords } from "./account.js";
import { callJson, isAbort } from "./api.js";
import { formatBytes, registryHere, sentence } from "./format.js";
import { NETWORK_WAYS, WAY_WORDS, accountWaits, cantRunWords, fitBudget, lacksWords, licenseWords, networkBody, networkRow, notStartedWords, startAnswer, startModels, tooBig, tooBigBeside, wayOf, wayWarning } from "./first-run.js";
import { PURPOSE, short } from "./grant.js";
import { loadModels } from "./key.js";
import { btn, el, icon, state } from "./page.js";
import { followWhileBusy } from "./poll.js";
import { serveAsking } from "./provider-registry.js";
import { answerBlock, card, errorRow, facts, howBox, mark, pressed, setrow } from "./ui.js";

/**
 * @typedef {import("./api-types").RegistryReply} RegistryReply
 * @typedef {import("./api-types").RegistryModelReply} RegistryModelReply
 * @typedef {import("./api-types").RegistryDetailReply} RegistryDetailReply
 * @typedef {import("./api-types").NetworkReply} NetworkReply
 * @typedef {import("./api-types").AccountReply} AccountReply
 * @typedef {import("./provider.js").SectionContext} SectionContext
 * @typedef {import("./first-run.js").NetworkWay} NetworkWay
 */

/** @param {string} name */
const path = (name) => `/ai/v1/registry/${encodeURIComponent(name)}`;

/** Each listed model's license as its manifest names it, read once. @type {Map<string, string>} */
const licenses = new Map();
/** The way picked on the radios that waits for its confirmation. @type {NetworkWay | null} */
let picked = null;
/** Models seen ready, so Chat's list is read again once for each. @type {Set<string>} */
const readyBefore = new Set();
/** While a model fetches or starts, Start is read again this often. */
const BUSY_POLL_MS = 3000;

/**
 * Reads what Start shows. A part that fails is an Error, shown in its card.
 * Without the network in the page, the network and the account are null.
 * @param {boolean} network Whether the page shows the network.
 * @returns {Promise<{ registry: RegistryReply | Error, network: NetworkReply | Error | null, account: AccountReply | Error | null }>}
 */
async function readAll(network) {
  /** @param {PromiseSettledResult<any>} r */
  const part = (r) => (r.status === "fulfilled" ? r.value : r.reason instanceof Error ? r.reason : new Error(String(r.reason)));
  const [registry, net, account] = await Promise.allSettled([
    callJson("/ai/v1/registry"),
    network ? callJson("/ai/v1/network") : null,
    network ? callJson("/ai/v1/account") : null,
  ]);
  return { registry: part(registry), network: part(net), account: part(account) };
}

/**
 * Reads the license of each model in the short list that isn't known yet.
 * @param {RegistryModelReply[]} shown
 */
async function readLicenses(shown) {
  await Promise.all(shown.filter((m) => !licenses.has(m.name)).map(async (m) => {
    try {
      /** @type {RegistryDetailReply} */
      const d = await callJson(path(m.name));
      if (d.license) licenses.set(m.name, d.license);
    } catch {
      // The row says the license's class instead.
    }
  }));
}

/**
 * One model of the short list: its state, what it is, and one button.
 * @param {RegistryModelReply} m
 * @param {boolean} first The suggested one, whose button is primary.
 * @param {number} budget
 * @param {SectionContext} ctx
 * @param {RegistryModelReply[]} all Every model in the list, for what is served beside it.
 */
function startItem(m, first, budget, ctx, all) {
  const said = el("div", { className: "kwt" });
  const ready = m.served && m.engineState === "ready";
  const fetchFailed = !!m.fetch && m.fetch.state === "failed";
  // A served model whose download failed says so, with the reason.
  const here = fetchFailed ? { tone: /** @type {const} */ ("bad"), word: tr("Download failed"), words: m.fetch && m.fetch.detail ? sentence(m.fetch.detail) : null } : registryHere(m);
  const held = m.served && !!m.notStarted;
  const busy = !ready && m.served && !fetchFailed && !held;
  /** @type {HTMLButtonElement | null} */
  let action = null;
  /** @type {HTMLButtonElement | null} */
  let stop = null;
  if (ready) {
    action = btn(tr("Open chat"), "btn-sm btn-primary", () => { location.hash = "#chat"; }, "chat");
  } else if (held) {
    action = btn(tr("Start anyway"), "btn-sm btn-ghost", null, "arrow");
    const b = action;
    b.addEventListener("click", () => pressed(b, () => serveAsking(m.name, said, ctx.reload)));
  } else if (fetchFailed) {
    action = btn(tr("Try again"), "btn-sm btn-ghost", null, "down");
    const b = action;
    b.addEventListener("click", () => pressed(b, async () => {
      try {
        // A served model's failed engine stays until it is served anew;
        // a model fetched alone just fetches again.
        if (m.served) {
          await callJson(`${path(m.name)}/serve`, "POST", { on: false });
          await serveAsking(m.name, said, ctx.reload);
        } else {
          await callJson(`${path(m.name)}/fetch`, "POST");
          ctx.reload();
        }
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    }));
  } else if (!busy) {
    action = btn(tr("Fetch and serve"), first ? "btn-sm btn-primary" : "btn-sm btn-ghost", null, "down");
    const b = action;
    b.addEventListener("click", () => pressed(b, () => serveAsking(m.name, said, ctx.reload)));
  }
  if (m.served && (fetchFailed || held)) {
    stop = btn(tr("Stop serving"), "btn-sm btn-quiet", null);
    const s = stop;
    s.addEventListener("click", () => pressed(s, async () => {
      try {
        await callJson(`${path(m.name)}/serve`, "POST", { on: false });
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    }));
  }
  const reads = m.inputs.includes("image") ? tr("Chat, reads images") : tr("Chat");
  const what = `${reads}, ${formatBytes(m.totalBytes)}, ${licenseWords(m, licenses.get(m.name) || null)}.`;
  const big = tooBig(m, budget);
  const beside = tooBigBeside(m, all, budget);
  const heldWords = notStartedWords(m, budget);
  if (here.words) said.append(el("p", { className: here.tone === "bad" ? "small bad" : "cap", textContent: here.words }));
  if (heldWords) said.append(el("p", { className: "small bad", textContent: heldWords }));
  if (big) said.append(el("p", { className: "small", textContent: big }));
  if (beside) said.append(el("p", { className: "small bad", textContent: beside }));
  if (m.territory) said.append(el("p", { className: m.territory.refused ? "small bad" : "small", textContent: m.territory.detail }));
  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("chip", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: m.name }), mark(here.tone, here.word)),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: what }))),
    el("div", { className: "kact" }, action, stop),
    said);
}

/**
 * The card of models to run here, or why there are none.
 * @param {RegistryReply | Error} registry
 * @param {RegistryModelReply[]} shown
 * @param {ReturnType<typeof fitBudget>} fit
 * @param {SectionContext} ctx
 * @param {{ words: string, lacks: string | null } | null} cantRun Why this processor runs no model.
 */
function modelsCard(registry, shown, fit, ctx, cantRun) {
  const title = tr("Run a model here");
  if (cantRun) {
    return card(title,
      el("p", { className: "small", textContent: cantRun.words }),
      cantRun.lacks ? howBox(cantRun.lacks, tr("What it lacks")) : null);
  }
  const fitRow = el("p", { className: "small", textContent: fit.words });
  const fitHow = howBox(tr`An estimate from what the service read about this computer. A model's files must fit in GPU memory with room for its context. Without a GPU, the list stops at ${formatBytes(fit.suggest)}.`, tr("Where the figure comes from"));
  if (registry instanceof Error) {
    return card(title, fitRow, errorRow(registry),
      el("p", { className: "cap mt8", textContent: tr("The list of models needs [registry] in the config, with its index's CID and an IPFS gateway.") }));
  }
  const all = registry.data;
  if (!all.some((m) => m.engine)) {
    return card(title, fitRow,
      el("p", { className: "small mt12", textContent: tr("This install can't run models: its config names no engine program.") }),
      state.network ? el("p", { className: "cap mt8", textContent: tr("Use models from other providers below.") }) : null);
  }
  if (!shown.length) {
    return card(title, fitRow, fitHow,
      el("p", { className: "small mt12", textContent: tr("No chat model in the list fits this computer.") }),
      el("p", { className: "cap mt8", textContent: state.network ? tr("Use models from other providers below, or pick one anyway under Models.") : tr("Pick one anyway under Models.") }));
  }
  const firstFree = shown.find((m) => !m.served);
  const anyServed = shown.some((m) => m.served);
  return card(title, fitRow, fitHow,
    el("div", { className: "keylist mt12" }, ...shown.map((m) => startItem(m, !anyServed && m === firstFree, fit.bytes, ctx, all))),
    howBox(tr("General chat models that fit, biggest first. It leaves out models made for one task, such as reading documents, and models whose refusals were removed. Models lists them all."), tr("Which models are here")));
}

/**
 * Turns the network to `way`, and draws Start again.
 * @param {NetworkWay} way
 * @param {HTMLElement} said
 * @param {SectionContext} ctx
 */
async function applyWay(way, said, ctx) {
  try {
    await callJson("/ai/v1/network", "POST", networkBody(way));
    picked = null;
    loadModels();
    ctx.reload();
  } catch (err) {
    if (!isAbort(err)) said.replaceChildren(errorRow(err));
  }
}

/**
 * The network's card: how it stands, the three ways, and a confirmation
 * before anything new goes on the network. Shared with the Network
 * section, which shows it while the network is off.
 * @param {NetworkReply} reply
 * @param {SectionContext} ctx
 */
export function networkCard(reply, ctx) {
  const title = tr("The 6529 AI network");
  const c = reply.choice;
  if (!c) {
    return card(title,
      el("p", { className: "small", textContent: reply.enabled ? tr("On, as the config's [network] says.") : tr("The network is off on this computer.") }),
      el("p", { className: "cap mt8", textContent: tr("This service can't change it from the page. [network] in the config turns it on.") }));
  }
  const now = wayOf(c);
  const shown = picked || now;
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const s = reply.status;
  const seen = s ? { peers: s.peers.length, providers: s.listed.filter((l) => l.state === "reached").length, waiting: s.serving.state === "waiting" ? s.serving.detail || "" : null } : null;
  const radios = NETWORK_WAYS.map((way) => {
    const on = way === shown;
    const [t, words] = WAY_WORDS[way];
    const b = el("button", { type: "button", className: `radio${on ? " on" : ""}`, role: "radio", "aria-checked": String(on) },
      el("span", { className: "rd" }), el("div", {}, el("b", { textContent: t }), el("span", { textContent: words })));
    b.addEventListener("click", () => {
      if (way === now) {
        picked = null;
        ctx.reload();
      } else if (wayWarning(now, way, c.transport) || now === "serve") {
        picked = way;
        ctx.reload();
      } else {
        applyWay(way, said, ctx);
      }
    });
    return b;
  });
  /** @type {HTMLElement | null} */
  let confirmBox = null;
  if (picked && picked !== now) {
    const way = picked;
    const warning = wayWarning(now, way, c.transport);
    const keepIt = () => { picked = null; ctx.reload(); };
    if (warning) {
      const go = btn(way === "serve" && now === "use" ? tr("Serve to others") : tr("Join the network"), "btn-sm btn-primary", null);
      go.addEventListener("click", () => pressed(go, () => applyWay(way, said, ctx)));
      confirmBox = el("div", { className: "card tight mt12", role: "alertdialog", "aria-label": tr("Before you join") },
        el("b", { textContent: tr("Before you join") }),
        el("p", { className: "small mt4", textContent: warning }),
        el("div", { className: "btns mt12" }, go, btn(tr("Keep it as it is"), "btn-sm btn-quiet", keepIt)));
    } else {
      // Serving stops: the safe choice comes first.
      const stop = btn(tr("Stop serving"), "btn-sm btn-ghost", null);
      stop.addEventListener("click", () => pressed(stop, () => applyWay(way, said, ctx)));
      confirmBox = el("div", { className: "card tight bad-card mt12", role: "alertdialog", "aria-label": tr("Stop serving?") },
        el("b", { className: "bad", textContent: tr("Stop serving?") }),
        el("p", { className: "small mt4", textContent: tr("Others' requests and sessions on this computer end.") }),
        el("div", { className: "btns mt12" }, btn(tr("Keep serving"), "btn-sm btn-primary", keepIt), stop));
    }
  }
  const row = networkRow(c, seen);
  return card(title,
    setrow(tr("Now"), row.words, mark(row.tone, row.word),
      howBox(tr`The network is ${c.name}${c.list.length ? tr`, using ${c.list.length === 1 ? tr("one provider") : tr`${c.list.length} providers`} the Network section lists` : ""}. ${c.fromPage ? tr("This page chose how it takes part.") : tr("The config chose how it takes part, until you pick here.")}`, tr("Which network"))),
    el("div", { className: "radios full mt12", role: "radiogroup", "aria-label": tr("How this computer takes part") }, ...radios),
    confirmBox,
    said,
    howBox(tr("A provider reads every request it serves, prompts and images included, and can keep them. Nothing checks its reply. Requests are free, and payment is not built."), tr("What a provider sees")));
}

/**
 * The account's card: why serving needs it, the steps, and the sentence
 * the wallet shows.
 * @param {AccountReply | Error} account
 * @param {boolean} serving
 */
function accountCard(account, serving) {
  const title = tr("Your 6529 account");
  if (account instanceof Error) return card(title, errorRow(account));
  const g = account.authorization;
  if (account.linked && g) {
    const open = btn(tr("Open Keys"), "btn-sm btn-ghost", () => { location.hash = "#keys"; }, "key");
    return card(title,
      facts([[tr("Linked to"), short(g.account)], ["Authorization", `#${g.authVersion}, ${g.keys.length === 1 ? tr("this computer's key") : tr`${g.keys.length} keys`}`], [tr("Network"), account.network.name]], false),
      el("div", { className: "btns mt16" }, open));
  }
  const link = btn(tr("Link this computer"), serving ? "btn-sm btn-primary" : "btn-sm btn-ghost", () => {
    beginLink(account);
    location.hash = "#keys";
  }, "key");
  const stale = staleWords(account);
  return card(title,
    stale ? el("p", { className: "small", textContent: stale }) : null,
    el("p", { className: "small", textContent: serving ? tr("Serving to others needs it. Until it is linked, this computer serves nobody.") : tr("Serving to others needs it. Using models from others doesn't.") }),
    el("ol", { className: "ai-steps mt12" },
      el("li", { textContent: tr("Press Link this computer, then pick your wallet.") }),
      el("li", { textContent: tr("Check the key code the page shows.") }),
      el("li", { textContent: tr("Sign one message. It costs no gas.") })),
    el("div", { className: "promise mt16" }, el("span", { className: "label mb8", textContent: tr("Your wallet shows this sentence") }), el("q", { textContent: PURPOSE })),
    howBox(tr("The message names this computer's key, your wallet's address and this 6529 AI network, and no chain, so it can never run as a transaction. A newer signature replaces it."), tr("What it can't do")),
    el("div", { className: "btns mt16" }, link));
}

/** @type {import("./provider.js").Section} */
export const startSection = {
  id: "start",
  label: tr("Start"),
  async load(box, ctx) {
    const machine = ctx.offers.machine;
    const fit = fitBudget(machine, ctx.offers.modelBudget);
    const words = cantRunWords(machine);
    const cantRun = words ? { words, lacks: lacksWords(machine) } : null;
    const inPage = state.network;
    const { registry, network, account } = await readAll(inPage);
    const shown = registry instanceof Error || cantRun ? [] : startModels(registry.data, fit.suggest);
    await readLicenses(shown);
    const net = network instanceof Error ? null : network;
    const choice = net && net.choice;
    const netModels = net && net.status ? net.status.models.length : 0;
    const waiting = !!(net && net.status && net.status.serving.state === "waiting" && accountWaits(net.status.serving.detail));
    const a = startAnswer(shown, choice ? { use: choice.use, serve: choice.serve, models: netModels, waiting, on: !!(net && net.status && net.status.serving.state === "on") } : null, inPage, !cantRun);
    for (const m of shown) {
      if (m.served && m.engineState === "ready" && !readyBefore.has(m.name)) {
        readyBefore.add(m.name);
        loadModels();
      }
    }
    const action = a.chat ? btn(tr("Open chat"), "btn-primary", () => { location.hash = "#chat"; }, "chat")
      : a.companies ? btn(tr("Use a company's API"), "btn-primary", () => { location.hash = "#settings"; }, "key") : null;
    const cards = [modelsCard(registry, shown, fit, ctx, cantRun)];
    if (inPage) cards.push(net ? networkCard(net, ctx) : card(tr("The 6529 AI network"), errorRow(network)));
    if (inPage && account) cards.push(accountCard(account, !!(choice && choice.serve)));
    box.replaceChildren(...cards);
    const busy = shown.some((m) => (m.served && !m.notStarted && m.engineState !== "ready" && !(m.fetch && m.fetch.state === "failed")) || (m.fetch && m.fetch.state === "fetching"));
    if (busy) followWhileBusy(box, ctx.reload, BUSY_POLL_MS);
    return answerBlock({ eyebrow: tr("Provider"), tag: tr("Start"), headline: a.headline, lede: a.lede, action });
  },
};
