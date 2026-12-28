// @ts-check
// Provider: this computer as a provider, on the management API, laid out
// as the validator's Settings page. The answer above says how the offers
// stand, or, under Start, how a first run stands; the sections under it
// are Start, this machine with a switch for each offer, the 6529 AI
// network, its sessions, its IPFS pins and its internet access. While the
// config hides the network from the page, its two sections are left out.
// Every route answers the owner token only.

import { tr } from "./language.js";
import { callJson, isAbort } from "./api.js";
import { offerMeaning, pageSections, parseTerritory, territoryWords } from "./first-run.js";
import { formatBytes, formatClock, formatDuration, formatUtc, guardText, machineFacts, offerName, offerNoun, offerOffWarning, offerPath, offerState, offersAnswer, offerSwitchBody, sentence } from "./format.js";
import { $, btn, el, events, onView, readStored, shownView, state, writeStored } from "./page.js";
import { championsSection } from "./provider-champions.js";
import { egressSection } from "./provider-egress.js";
import { guestAsk, guestAsksFirst, guestRetry, guestRow, guestSourceLink } from "./guest-words.js";
import { ipfsOnWarning } from "./ipfs-words.js";
import { ipfsSection, turnIpfsOn } from "./provider-ipfs.js";
import { networkSection } from "./provider-network.js";
import { registrySection } from "./provider-registry.js";
import { remoteSection } from "./provider-remote.js";
import { sessionsSection } from "./provider-sessions.js";
import { startSection } from "./provider-start.js";
import { answerBlock, card, errorRow, facts, howBox, mark, nothingToDo, pressed, signInGate, setrow, switchEl } from "./ui.js";

/**
 * @typedef {import("./api-types").OffersReply} OffersReply
 * @typedef {import("./api-types").StatusReply} StatusReply
 * @typedef {import("./api-types").Offer} Offer
 * @typedef {import("./api-types").OfferStatus} OfferStatus
 * @typedef {import("./api-types").EngineState} EngineState
 */

/**
 * One section of the Provider page. `load` draws it into `box`, and may
 * return an answer block that takes the place of the offers' one; `poll`,
 * when there is one, draws it again every POLL_MS while it is open, and
 * `busy`, when it says a change is being made in the section, holds the
 * poll back so nothing typed is lost.
 * @typedef {{ offers: OffersReply, reload: () => void }} SectionContext
 * @typedef {{ id: string, label: string, load: (box: HTMLElement, ctx: SectionContext) => Promise<HTMLElement | void>, poll?: boolean, busy?: () => boolean }} Section
 */

const STORE_SECTION = "6529ai.provider";
// The status route reads the machine, which takes up to about 3 seconds,
// so it is read every 10 seconds at most, and only while Machine is open.
const POLL_MS = 10000;
// While an offer starts or stops, the offers are read again this often.
const CHANGING_POLL_MS = 3000;

/** @type {Section} */
const machineSection = { id: "machine", label: tr("Machine"), load: loadMachine, poll: true };
const SECTIONS = [startSection, machineSection, registrySection, networkSection, remoteSection, championsSection, sessionsSection, ipfsSection, egressSection];

let sectionId = readStored(STORE_SECTION, "start");

/**
 * Opens the Provider screen at a section: Chat's Get started opens Start.
 * @param {string} id
 */
export function openSection(id) {
  sectionId = id;
  writeStored(STORE_SECTION, id);
  if (shownView() === "provider") draw();
  else location.hash = "#provider";
}

/** Whether this computer makes its offers to others on the network. */
let serving = false;
let pollTimer = 0;
let drawing = 0;

/**
 * The offers this page is turning on or off now, and how.
 * @type {Map<Offer, "starting" | "stopping">}
 */
const switching = new Map();
/**
 * A switch the API refused, by offer, until the next press.
 * @type {Map<Offer, unknown>}
 */
const switchErrors = new Map();
/**
 * The offer whose switch asks before it turns off, and what it ends; or
 * IPFS, which asks before it turns on, and what it exposes; or a session
 * offer that asks before the Linux guest downloads.
 * @type {{ offer: Offer, warning: string, on?: boolean, guest?: boolean } | null}
 */
let confirming = null;
/** How many models the engines serve or prepare, from the last status. */
let models = 0;

/** @param {OfferStatus["state"]} state */
function offerTone(state) {
  return state === "running" ? "ok" : state === "starting" || state === "stopping" ? "wait" : state === "failed" ? "bad" : "off";
}

/** @param {OffersReply} offers */
const changing = (offers) => offers.offers.some((o) => o.state === "starting" || o.state === "stopping");

/** @param {EngineState} state */
function engineTone(state) {
  if (state === "ready") return "ok";
  if (state === "failed" || state === "unhealthy") return "bad";
  if (state === "stopped") return "off";
  return "wait";
}

/** @param {string} word */
const cap = (word) => word.charAt(0).toUpperCase() + word.slice(1);

/**
 * The answer: which offers are on, which are off, and what to do. Offers
 * are named, never counted: there are five, and a count makes the reader
 * look further down for which.
 * @param {OffersReply} offers
 */
function providerAnswer(offers) {
  const a = offersAnswer(offers.offers);
  return answerBlock({
    eyebrow: tr("Provider"),
    headline: a.headline,
    lede: a.lede,
    action: a.done ? nothingToDo() : a.step ? el("p", { className: "small", textContent: a.step }) : null,
  });
}

/**
 * Turns `offer` on or off through the API, with its row saying so while
 * it runs, then reads the page again.
 * @param {Offer} offer
 * @param {boolean} on
 */
async function runSwitch(offer, on) {
  confirming = null;
  switchErrors.delete(offer);
  switching.set(offer, on ? "starting" : "stopping");
  redrawOffers();
  try {
    /** @type {OfferStatus} */
    const status = await callJson(offerPath(offer), "POST", offerSwitchBody(on));
    if (lastOffers) lastOffers.offers = lastOffers.offers.map((o) => (o.offer === status.offer ? status : o));
  } catch (err) {
    if (!isAbort(err)) switchErrors.set(offer, err);
  } finally {
    switching.delete(offer);
  }
  redrawOffers();
  draw();
}

/**
 * Asks before an offer that serves something turns off, as the
 * validator's Tor switch does: what ends, and the safe choice first. IPFS
 * asks before it turns on too: what it exposes.
 * @param {Offer} offer
 * @param {string} warning
 * @param {boolean} [on] It asks before turning on.
 */
function confirmOff(offer, warning, on = false) {
  const noun = offerNoun(offer);
  const keep = btn(tr`Keep ${noun} ${on ? "off" : "on"}`, "btn-sm btn-primary", () => { confirming = null; redrawOffers(); });
  const go = on
    ? btn(tr`Turn ${noun} on`, "btn-sm btn-ghost", () => { runIpfsOn(); })
    : btn(tr`Turn ${noun} off`, "btn-sm btn-ghost", () => { runSwitch(offer, false); });
  const ask = tr`Turn ${noun} ${on ? "on" : "off"}?`;
  return el("div", { className: "card tight bad-card mt12", role: "alertdialog", "aria-label": ask },
    el("b", { className: "bad", textContent: ask }),
    el("p", { className: "small mt4", textContent: warning }),
    el("div", { className: "btns mt12" }, keep, go));
}

/**
 * What the screen asks before the Linux guest downloads for `offer`: what
 * downloads and how big it is, its license and where its source is, with
 * the download first and keeping the offer off second.
 * @param {Offer} offer
 * @param {import("./api-types").GuestView} guest
 */
function guestCard(offer, guest) {
  const w = guestAsk(offer, guest);
  const link = guestSourceLink(guest);
  const go = btn(w.go, "btn-sm btn-primary", () => { downloadGuestThenOn(offer); }, "down");
  const keep = btn(w.keep, "btn-sm btn-ghost", () => { confirming = null; redrawOffers(); });
  return el("div", { className: "card tight mt12", role: "alertdialog", "aria-label": w.question },
    el("b", { textContent: w.question }),
    el("p", { className: "small mt4", textContent: w.words }),
    el("p", { className: "small mt4" }, w.license, " ", el("a", { href: link.href, target: "_blank", rel: "noopener noreferrer", className: "mono ai-wrap", textContent: link.text })),
    howBox(w.how, tr("How it's checked")),
    el("div", { className: "btns mt12" }, go, keep));
}

/**
 * Agrees to the Linux guest's download, which starts it, then turns
 * `offer` on: it shows the download's progress while it waits.
 * @param {Offer} offer
 */
async function downloadGuestThenOn(offer) {
  confirming = null;
  switchErrors.delete(offer);
  switching.set(offer, "starting");
  redrawOffers();
  try {
    await callJson("/ai/v1/guest", "POST");
  } catch (err) {
    switching.delete(offer);
    if (!isAbort(err)) switchErrors.set(offer, err);
    redrawOffers();
    return;
  }
  await runSwitch(offer, true);
}

/**
 * The Linux guest's row: where it stands, and its source and licenses
 * behind a How?. Null where sessions boot none.
 * @param {OffersReply} offers
 */
function guestRowEl(offers) {
  const guest = offers.guest;
  if (!guest) return null;
  const r = guestRow(guest);
  const link = guestSourceLink(guest);
  const how = el("details", { className: "how" },
    el("summary", { textContent: tr("Source and licenses") }),
    el("p", { className: "small dim" }, tr("Linux and most of the programs in it are under the GPL. 6529 publishes their source beside the guest: "),
      el("a", { href: link.href, target: "_blank", rel: "noopener noreferrer", className: "mono ai-wrap", textContent: link.text })));
  return setrow(tr("Linux guest"), r.words, mark(r.tone, r.word), how);
}

/**
 * Reads IPFS's settings, then asks before it turns on, with what it
 * exposes.
 */
async function askIpfsOn() {
  switchErrors.delete("ipfs");
  try {
    /** @type {import("./api-types").IpfsView} */
    const v = await callJson("/ai/v1/ipfs");
    confirming = { offer: "ipfs", on: true, warning: ipfsOnWarning({ announce: v.fromPage ? v.announce : true, storageGb: v.storageGb, port: v.port }) };
  } catch (err) {
    if (!isAbort(err)) switchErrors.set("ipfs", err);
  }
  redrawOffers();
  const keep = document.querySelector("[data-offers] [role=alertdialog] .btn-primary");
  if (keep instanceof HTMLButtonElement) keep.focus({ preventScroll: true });
}

/** Turns IPFS on as its section does, with its row saying so. */
async function runIpfsOn() {
  confirming = null;
  switchErrors.delete("ipfs");
  switching.set("ipfs", "starting");
  redrawOffers();
  try {
    await turnIpfsOn();
  } catch (err) {
    if (!isAbort(err)) switchErrors.set("ipfs", err);
  } finally {
    switching.delete("ipfs");
  }
  lastOffers = null;
  draw();
}

/**
 * The offers, one Settings row each with its switch, and the probe's
 * suggestion behind its How?.
 * @param {OffersReply} offers
 */
function offerCard(offers) {
  const rows = offers.offers.flatMap((status) => {
    const offer = status.offer;
    const busy = switching.get(offer);
    const { state, words } = offerState(status);
    const shown = busy || state;
    const refused = switchErrors.get(offer);
    const parts = [offerMeaning(offer, serving)];
    if (!busy && words) parts.push(sentence(words));
    if (!busy && offer === "ipfs" && offers.ipfs) parts.push(tr`Storage limit ${formatBytes(offers.ipfs.limitBytes)}, ${formatBytes(offers.ipfs.freeBytes)} free.`);
    const s = offers.suggestions.find((x) => x.offer === offer);
    const how = s ? howBox(`${s.suggested ? tr("Suggested for this machine") : tr("Not suggested for this machine")}: ${s.reason}.${s.limits.length ? tr` Limits: ${s.limits.join("; ")}.` : ""}`, tr("Suggestion")) : null;
    const on = busy ? busy === "starting" : state !== "off" && state !== "stopping";
    const sw = switchEl(on, (next) => {
      if (next && offer === "ipfs") {
        askIpfsOn();
        return;
      }
      if (next && guestAsksFirst(offer, offers.guest)) {
        confirming = { offer, warning: "", guest: true };
        redrawOffers();
        const download = document.querySelector("[data-offers] [role=alertdialog] .btn-primary");
        if (download instanceof HTMLButtonElement) download.focus({ preventScroll: true });
        return;
      }
      const warning = next ? null : offerOffWarning(offer, offers, models);
      if (warning) {
        confirming = { offer, warning };
        redrawOffers();
        // Keep is the safe choice, so Enter keeps the offer on.
        const keep = document.querySelector("[data-offers] [role=alertdialog] .btn-primary");
        if (keep instanceof HTMLButtonElement) keep.focus({ preventScroll: true });
      } else {
        runSwitch(offer, next);
      }
    }, !!busy || state === "stopping", offerName(offer));
    const retry = !busy && guestRetry(status, offers.guest) ? btn(tr("Try again"), "btn-sm btn-ghost", () => { runSwitch(offer, true); }) : null;
    const row = setrow(offerName(offer), parts.length ? parts.join(" ") : null, [mark(offerTone(shown), cap(tr(shown))), ...(retry ? [retry] : []), sw], how);
    const asking = confirming && confirming.offer === offer && !busy ? confirming : null;
    return [
      row,
      refused ? errorRow(refused) : null,
      asking && asking.guest && offers.guest ? guestCard(offer, offers.guest) : asking ? confirmOff(offer, asking.warning, asking.on) : null,
    ].filter((x) => x !== null);
  });
  const offersCard = card(tr("Offers"), ...rows, guestRowEl(offers), guardRow(offers), territoryRow(offers));
  offersCard.dataset.offers = "";
  return offersCard;
}

/**
 * The guard's row: whether it backs the offers off now.
 * @param {OffersReply} offers
 */
function guardRow(offers) {
  const g = offers.guard;
  const tone = !g ? "off" : g.backingOff ? "wait" : "ok";
  const word = !g ? tr("Off") : g.backingOff ? tr("Backing off") : tr("On");
  return setrow(tr("Guard"), g ? sentence(guardText(g)) : tr("Nothing watches for a validator on this computer."), mark(tone, word),
    howBox(tr("While a 6529 validator on this computer reports pressure, the guard pauses model downloads and halves the threads of engines on the CPU. [guard] in the config turns it on."), tr("What it does")));
}

/**
 * The territory's row, with a box to change it. Null without a registry,
 * whose licenses are what it is checked against.
 * @param {OffersReply} offers
 */
function territoryRow(offers) {
  if (!offers.territory) return null;
  const codes = offers.territory;
  const input = el("input", { id: "territory-input", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("such as DE"), value: codes.join(", ") });
  const said = el("div", { "aria-live": "polite" });
  const save = btn(tr("Save"), "btn-sm btn-ghost", null);
  save.addEventListener("click", () => pressed(save, async () => {
    try {
      await callJson("/ai/v1/territory", "POST", { territory: parseTerritory(input.value) });
      lastOffers = null;
      draw();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  return el("div", {},
    setrow(tr("Where this computer runs"), territoryWords(codes), [el("label", { className: "vh", htmlFor: "territory-input", textContent: tr("Countries, as two-letter codes") }), el("div", { className: "input ai-territory" }, input), save],
      howBox(tr("Some models' licenses exclude countries. Where yours is excluded, the service keeps the model out of IPFS and off the network. It takes your word for where you are."), tr("Why it matters"))),
    said);
}

/**
 * Draws the offers' card again in place from what the page knows, without
 * asking the API, keeping each How? open that was open.
 */
function redrawOffers() {
  const old = document.querySelector("[data-offers]");
  if (!old || !lastOffers) return;
  const next = offerCard(lastOffers);
  const open = new Set([...old.querySelectorAll("details[open] > summary")].map(howKey));
  old.replaceWith(next);
  reopen(next, open);
}

/**
 * @param {StatusReply} status
 */
function engineRows(status) {
  if (!status.engines.length) return card(tr("Engines"), el("p", { className: "cap", textContent: tr("This service serves no models.") }));
  return card(tr("Engines"), ...status.engines.map((e) => setrow(
    e.model,
    `${e.engine}, ${e.modality}${e.detail ? `: ${e.detail}` : ""}`,
    mark(engineTone(e.state), cap(tr(e.state))),
    howBox(tr`Since ${formatUtc(e.since * 1000)}. ${e.restarts} ${e.restarts === 1 ? tr("restart") : tr("restarts")}.${e.pid ? tr` Process ${e.pid}.` : ""}${e.url ? tr` At ${e.url}.` : ""}`, tr("Details")),
  )));
}

/**
 * @param {HTMLElement} box
 * @param {SectionContext} ctx
 */
async function loadMachine(box, ctx) {
  /** @type {[StatusReply, import("./api-types").NetworkReply | null]} */
  const [status, net] = await Promise.all([callJson("/ai/v1/status"), callJson("/ai/v1/network").catch(() => null)]);
  serving = !!(net && net.choice ? net.choice.serve : net && net.enabled);
  models = status.engines.length;
  box.replaceChildren(
    offerCard(ctx.offers),
    engineRows(status),
    card(tr("This computer"), facts(machineFacts(status.machine))),
    card(tr("The service"), facts([
      [tr("Version"), status.version],
      [tr("Mode"), status.mode === "gateway" ? tr("Gateway, also on a public address") : tr("Local, on 127.0.0.1 and [::1]")],
      [tr("Running for"), formatDuration(status.uptimeSeconds * 1000)],
      [tr("Process ID"), String(status.pid)],
    ])),
    el("p", { className: "cap mt20", textContent: tr`Read at ${formatClock(Date.now())}, and every 10 seconds while this section is open.` }),
  );
}

/** @type {OffersReply | null} */
let lastOffers = null;

/**
 * Draws the page: the answer from the offers, then the open section.
 * Keeps each How? open that was open.
 * @param {boolean} [again] A redraw of the open section only, for the poll.
 */
async function draw(again = false) {
  const root = $("#provider-root", HTMLElement);
  const mine = ++drawing;
  // A poll reads the offers again only while one starts or stops.
  if (!again || !lastOffers || changing(lastOffers)) {
    if (!root.firstChild) root.append(el("p", { className: "loading", textContent: tr("Reading this provider's state...") }));
    try {
      lastOffers = await callJson("/ai/v1/offers");
    } catch (err) {
      if (mine !== drawing || isAbort(err)) return;
      root.replaceChildren(signInGate(err, tr("Provider")) || el("div", {}, answerBlock({ eyebrow: tr("Provider"), headline: tr("The provider's state didn't load.") }), errorRow(err)));
      return;
    }
  }
  const offers = lastOffers;
  if (mine !== drawing || !offers) return;
  // The network's own sections stay out while the page hides the network.
  const sections = pageSections(SECTIONS, state.network);
  const section = sections.find((s) => s.id === sectionId) || sections[0];
  const body = el("div", { className: "setmain" });
  const nav = el("nav", { className: "setnav", "aria-label": tr("Provider sections") }, ...sections.map((s) => {
    const link = el("a", { href: "#provider", className: s === section ? "on" : "", textContent: s.label });
    if (s === section) link.setAttribute("aria-current", "page");
    link.addEventListener("click", (e) => {
      e.preventDefault();
      sectionId = s.id;
      writeStored(STORE_SECTION, s.id);
      draw();
    });
    return link;
  }));
  const ctx = { offers, reload: () => { draw(); } };
  /** @type {HTMLElement | void} */
  let answer = undefined;
  try {
    answer = await section.load(body, ctx);
  } catch (err) {
    if (isAbort(err)) return;
    body.replaceChildren(signInGate(err, section.label) || card(section.label, errorRow(err)));
  }
  body.append(el("div", { className: "btns mt20" }, btn(tr("Read again"), "btn-sm btn-ghost", () => draw())));
  if (mine !== drawing) return;
  const open = new Set([...root.querySelectorAll("details[open] > summary")].map(howKey));
  root.replaceChildren(answer || providerAnswer(offers), el("div", { className: "set" }, nav, body));
  reopen(root, open);
  schedulePoll(section, changing(offers));
}

/**
 * Opens each How? under `root` whose place is in `open`.
 * @param {Element} root
 * @param {Set<string>} open
 */
function reopen(root, open) {
  for (const summary of root.querySelectorAll("details > summary")) {
    if (open.has(howKey(summary)) && summary.parentElement instanceof HTMLDetailsElement) summary.parentElement.open = true;
  }
}

/**
 * A How?'s place on the page: its row's title and its summary.
 * @param {Element} summary
 */
function howKey(summary) {
  const row = summary.closest(".setrow");
  const title = row ? row.querySelector("b") : null;
  return `${title ? title.textContent : ""}|${summary.textContent}`;
}

/**
 * @param {Section} section
 * @param {boolean} soon An offer starts or stops, so read again sooner.
 */
function schedulePoll(section, soon = false) {
  clearTimeout(pollTimer);
  if (!section.poll) return;
  pollTimer = window.setTimeout(() => {
    const held = section.busy ? section.busy() : false;
    if (shownView() === "provider" && sectionId === section.id && !document.hidden && !held) draw(true);
    else schedulePoll(section, soon);
  }, soon ? CHANGING_POLL_MS : POLL_MS);
}

export function startProvider() {
  onView("provider", {
    show: () => { lastOffers = null; draw(); },
    hide: () => { clearTimeout(pollTimer); drawing++; confirming = null; },
  });
  events.addEventListener("key", () => { if (shownView() === "provider") draw(); });
}
