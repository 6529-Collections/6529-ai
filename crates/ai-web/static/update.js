// @ts-check
// Updates on the page (docs/updates.md, sections 5 and 6): the indicator
// in the tab bar, the red banner, the updater's result strip, the Update
// screen, and Settings › About with its two switches. The words come from
// the service; update-view.js decides where they go. Settings also holds
// Models from other companies, which upstreams.js draws.

import { callJson, errorText } from "./api.js";
import { formatUtc } from "./format.js";
import { $, btn, el, events, icon, onView, readStored, state, writeStored } from "./page.js";
import { answerBlock, card, copyRow, errorRow, facts, howBox, pressed, setrow, signInGate, switchEl } from "./ui.js";
import { bannerOf, buttonsOf, mb, notesOf, pillOf, pollSecondsOf, resultOf, stopWordsOf, switchesOf, whatsNewOf } from "./update-view.js";
import { refreshTools, toolsBox } from "./tools-settings.js";
import { refreshUpstreams, upstreamsBox } from "./upstreams.js";
import { mcpBox, refreshMcp } from "./mcp-settings.js";

/** @typedef {import("./api-types").UpdateView} UpdateView */

const CLOSED_RESULT = "6529ai.updateResultClosed";
const CLOSED_NEWS = "6529ai.whatsNewClosed";

/** The view held, the error of the last read, and the next read. */
const held = {
  /** @type {UpdateView | null} */
  view: null,
  /** @type {unknown} */
  error: null,
  timer: 0,
};

/** Reads GET /ai/v1/update, draws everything, and asks again later. */
async function refresh() {
  clearTimeout(held.timer);
  if (!state.session.authenticated) {
    held.view = null;
    held.error = null;
    draw();
    return;
  }
  try {
    held.view = await callJson("/ai/v1/update");
    held.error = null;
  } catch (err) {
    held.error = err;
  }
  draw();
  held.timer = window.setTimeout(refresh, pollSecondsOf(held.view) * 1000);
}

/**
 * Sends a change, then draws the answer.
 * @param {string} path
 * @param {unknown} [body]
 */
async function send(path, body) {
  held.view = await callJson(path, "POST", body);
  held.error = null;
  draw();
}

function draw() {
  drawPill();
  drawBanner();
  drawStrip();
  drawUpdate();
  drawSettings();
}

function drawPill() {
  const pill = $("#tab-update", HTMLAnchorElement);
  const p = pillOf(held.view, readStored(CLOSED_RESULT, 0));
  pill.hidden = !p;
  if (!p) return;
  pill.className = `status ${p.tone}`;
  pill.replaceChildren(icon(p.glyph), el("span", { className: "sword", textContent: p.words }));
  pill.title = `Update: ${p.words}`;
  pill.setAttribute("aria-label", `Update: ${p.words}`);
}

function drawBanner() {
  const b = bannerOf(held.view);
  const strip = $("#update-banner", HTMLElement);
  strip.hidden = !b;
  if (!b) return;
  $("#update-banner-text", HTMLElement).textContent = b;
}

function drawStrip() {
  const r = resultOf(held.view, readStored(CLOSED_RESULT, 0));
  const strip = $("#update-strip", HTMLElement);
  strip.hidden = !r;
  if (!r) return;
  strip.classList.toggle("bad", r.tone === "warning");
  $("#update-strip-icon", HTMLElement).replaceChildren(icon(r.tone === "warning" ? "alert" : "checkc"));
  $("#update-strip-text", HTMLElement).textContent = r.lines.join(" ");
}

async function closeStrip() {
  const r = resultOf(held.view, readStored(CLOSED_RESULT, 0));
  if (!r) return;
  // Kept in this browser too, so a page that can only look keeps it closed.
  writeStored(CLOSED_RESULT, r.atUnix);
  drawStrip();
  drawPill();
  try {
    await send("/ai/v1/update/seen", { atUnix: r.atUnix });
  } catch {
    // Closed here either way.
  }
}

/**
 * A button that sends an update action.
 * @param {string} name
 * @param {HTMLElement} errorSlot
 */
function actionButton(name, errorSlot) {
  const kind = name === "Check now" ? "btn-ghost" : "btn-primary";
  const path = name === "Check now" || (name === "Try again" && !(held.view && held.view.sequence !== null && held.view.newer))
    ? "/ai/v1/update/check"
    : "/ai/v1/update/now";
  /** @type {HTMLButtonElement} */
  const b = btn(name, kind, () => pressed(b, async () => {
    errorSlot.replaceChildren();
    try {
      await send(path);
    } catch (err) {
      errorSlot.replaceChildren(errorRow(err));
    }
  }), name === "Check now" ? "history" : "down");
  return b;
}

/**
 * Notes as text, never as HTML (the standard's R57).
 * @param {string} title
 * @param {string} notes
 * @param {string} url
 */
function notesCard(title, notes, url) {
  return card(title,
    el("pre", { className: "ai-notes mt8", textContent: notes }),
    el("p", { className: "small mt8" }, el("a", { href: url, target: "_blank", rel: "noopener noreferrer", textContent: "The release notes on 6529.io" })));
}

function drawUpdate() {
  const root = $("#update-root", HTMLElement);
  const gate = signInGate(held.error, "Update");
  if (!state.session.authenticated || gate) {
    root.replaceChildren(gate || answerBlock({ eyebrow: "Update", headline: "These screens need a sign-in link.", lede: "Run 6529-ai-cli open on this computer. It opens this page signed in." }));
    return;
  }
  const v = held.view;
  if (!v) {
    root.replaceChildren(el("div", {}, answerBlock({ eyebrow: "Update", headline: "Reading the release check." }), held.error ? errorRow(held.error) : null));
    return;
  }
  const errorSlot = el("div", {});
  const buttons = el("div", { className: "btns mt20" }, ...buttonsOf(v).map((name) => actionButton(name, errorSlot)));
  const lines = el("div", { className: "mt12" }, ...v.details.map((d) => el("p", { className: "small", textContent: d })));
  const auto = v.auto;
  if (auto && auto.refused && !v.details.includes(auto.refused)) lines.append(el("p", { className: "small", textContent: auto.refused }));
  if (auto && auto.blocked && !v.details.includes(auto.blocked)) lines.append(el("p", { className: "small", textContent: auto.blocked }));
  const progress = auto && auto.progress && auto.progress.size > 0
    ? el("progress", { className: "ai-progress mt12", max: auto.progress.size, value: auto.progress.done, "aria-label": `${mb(auto.progress.done)} of ${mb(auto.progress.size)}` })
    : null;
  const r = resultOf(v, 0);
  const news = whatsNewOf(v, readStored(CLOSED_NEWS, ""));
  const notes = notesOf(v);
  /** @type {[string, import("./page.js").Child][]} */
  const rows = [["This release", v.current], ["Channel", v.channel]];
  if (v.latest && v.newer) rows.push(["Newest release", v.latest]);
  if (v.date && v.newer) rows.push(["Released", v.date]);
  if (v.checkedUnix) rows.push(["Last checked", formatUtc(v.checkedUnix * 1000)]);
  if (v.sequence !== null) rows.push(["Release list", `sequence ${v.sequence}, signed ${v.published || ""}`]);
  if (v.testFeed) rows.push(["This build", "trusts a test release key: never for use outside a test"]);
  const file = v.file && v.newer
    ? card("This computer's file",
      facts([["Name", v.file.name], ["Size", `${v.file.size} bytes (${mb(v.file.size)})`]]),
      el("span", { className: "label mt12" }, "SHA-256"),
      copyRow(v.file.sha256, "the SHA-256"),
      el("p", { className: "small mt8" }, el("a", { href: v.downloadPage, target: "_blank", rel: "noopener noreferrer", textContent: "Download it by hand from 6529.io" })))
    : null;
  root.replaceChildren(el("div", {},
    answerBlock({ eyebrow: "Update", tag: v.urgent ? "Urgent update" : null, headline: v.headline }),
    lines,
    progress,
    buttons,
    errorSlot,
    r ? card(r.tone === "warning" ? "The last update" : "Updated", el("p", { className: "small", textContent: r.lines.join(" ") })) : null,
    news ? newsCard(news) : null,
    notes ? notesCard(notes.title, notes.notes, notes.url) : null,
    file,
    card("The release check", facts(rows), howBox(v.leaves, "What leaves this computer?")),
  ));
}

/**
 * What's new, once after an update, with Close.
 * @param {{ title: string, notes: string, full: boolean, url: string }} news
 */
function newsCard(news) {
  const c = notesCard(news.title, news.notes, news.url);
  const close = btn("Close", "btn-sm btn-ghost", () => {
    const v = held.view;
    if (v && v.whatsNew) writeStored(CLOSED_NEWS, v.whatsNew.version);
    if (v && v.whatsNew) callJson("/ai/v1/update/seen", "POST", { atUnix: v.result ? v.result.atUnix : 0 }).catch(() => {});
    drawUpdate();
  });
  c.append(el("div", { className: "btns mt8" }, close));
  return c;
}

function drawSettings() {
  const root = $("#settings-root", HTMLElement);
  const gate = signInGate(held.error, "Settings");
  if (!state.session.authenticated || gate) {
    root.replaceChildren(gate || answerBlock({ eyebrow: "Settings", headline: "These screens need a sign-in link.", lede: "Run 6529-ai-cli open on this computer. It opens this page signed in." }));
    return;
  }
  const v = held.view;
  if (!v) {
    root.replaceChildren(el("div", {}, answerBlock({ eyebrow: "Settings", headline: "Reading the settings." }), held.error ? errorRow(held.error) : null), toolsBox(), mcpBox(), upstreamsBox());
    return;
  }
  const errorSlot = el("div", {});
  /**
   * @param {"check" | "auto"} key
   * @param {boolean} on
   */
  const set = async (key, on) => {
    errorSlot.replaceChildren();
    try {
      await send("/ai/v1/update/settings", { [key]: on });
    } catch (err) {
      errorSlot.replaceChildren(errorRow(err, errorText(err, "The setting wasn't kept.")));
      draw();
    }
  };
  const sw = switchesOf(v);
  const update = btn("Update", "btn-sm btn-ghost", () => { location.hash = "#update"; }, "down");
  const about = card("About",
    facts([["Release", `6529 AI ${v.current}`], ["Channel", v.channel]]),
    el("p", { className: "small mt8" }, el("a", { href: `${v.downloadPage}/releases#${v.current}`, target: "_blank", rel: "noopener noreferrer", textContent: `Release notes of ${v.current}` })),
    el("div", { className: "btns mt8" }, update),
    sw
      ? el("div", { className: "mt12" },
        setrow("Check for new releases", v.check ? `6529 AI asks 6529.io once an hour for 6529's signed release list, ${v.transport === "tor" ? "through Tor" : "directly"}.` : "6529 AI doesn't ask for new releases.",
          switchEl(sw.check, (on) => { set("check", on); }, false, "Check for new releases")),
        setrow("Install updates automatically", sw.autoWords,
          switchEl(sw.auto, (on) => { set("auto", on); }, sw.autoLocked, "Install updates automatically")),
        ...sw.notes.map((n) => el("p", { className: "cap mt8", textContent: n })))
      : el("p", { className: "small mt12", textContent: "This install updates by hand: download each release from 6529.io/ai." }),
    el("div", { className: "mt12" }, setrow("Stop 6529 AI", stopWordsOf(v.install, navigator.userAgent), [])),
    errorSlot,
    howBox(v.leaves, "What leaves this computer?"));
  root.replaceChildren(answerBlock({ eyebrow: "Settings", headline: "Settings" }), about, toolsBox(), mcpBox(), upstreamsBox());
}

/** Starts the update screens, and the reads behind them. */
export function startUpdate() {
  $("#update-strip-close", HTMLButtonElement).append(icon("close", ""));
  $("#update-strip-close", HTMLButtonElement).addEventListener("click", () => { closeStrip(); });
  onView("update", { show: () => { refresh(); } });
  onView("settings", { show: () => { refresh(); if (state.session.authenticated) { refreshTools(); refreshMcp(); refreshUpstreams(); } } });
  events.addEventListener("key", () => { refresh(); });
  refresh();
}
