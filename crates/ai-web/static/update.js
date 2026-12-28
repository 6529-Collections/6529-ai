// @ts-check
// Updates on the page (docs/updates.md, sections 5 and 6): the indicator
// in the tab bar, the red banner, the updater's result strip, the Update
// screen, and Settings › About with its two switches. The words come from
// the service; update-view.js decides where they go. Settings also holds
// Models from other companies, which upstreams.js draws.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import { formatUtc } from "./format.js";
import { $, btn, el, events, icon, onView, readStored, state, writeStored } from "./page.js";
import { answerBlock, card, copyRow, errorRow, facts, howBox, setrow, signInGate, switchEl } from "./ui.js";
import { bannerOf, buttonsOf, installsNow, mb, notesOf, pillOf, pollSecondsOf, resultOf, stopWordsOf, switchesOf, whatsNewOf } from "./update-view.js";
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
  /** @type {unknown} */
  settingsError: null,
  /** @type {unknown} */
  actionError: null,
  pending: "",
  read: 0,
  timer: 0,
};

function schedule(soon = false) {
  clearTimeout(held.timer);
  held.timer = window.setTimeout(refresh, soon ? 5000 : pollSecondsOf(held.view) * 1000);
}

/** Reads GET /ai/v1/update, draws everything, and asks again later. */
async function refresh() {
  clearTimeout(held.timer);
  const read = ++held.read;
  if (!state.session.authenticated) {
    held.view = null;
    held.error = null;
    held.settingsError = null;
    held.actionError = null;
    draw();
    return;
  }
  try {
    /** @type {UpdateView} */
    const view = await callJson("/ai/v1/update");
    if (read !== held.read) return;
    held.view = view;
    held.error = null;
  } catch (err) {
    if (read !== held.read) return;
    held.error = err;
  }
  draw();
  schedule();
}

/**
 * A change supersedes any earlier read. The caller draws its answer.
 * @param {string} path
 * @param {unknown} [body]
 */
async function send(path, body) {
  /** @type {UpdateView} */
  const view = await callJson(path, "POST", body);
  if (!state.session.authenticated) return;
  held.read += 1;
  held.view = view;
  held.error = null;
  schedule(path === "/ai/v1/update/now");
}

function draw() {
  const active = document.activeElement;
  const update = active?.closest("#update-root");
  const settings = active?.closest("#ai-update-about");
  drawPill();
  drawBanner();
  drawStrip();
  drawUpdate();
  drawSettings();
  if ((update || settings) && active instanceof HTMLElement && !active.isConnected) {
    const root = update || document.querySelector("#settings-root");
    const same = active.id ? document.getElementById(active.id)
      : Array.from(root?.querySelectorAll("a, summary, button") || []).find((node) =>
        node.tagName === active.tagName && node.getAttribute("href") === active.getAttribute("href")
        && node.getAttribute("aria-label") === active.getAttribute("aria-label") && node.textContent === active.textContent);
    const target = same || root?.querySelector("h1");
    if (target instanceof HTMLElement) {
      if (target.tagName === "H1") target.tabIndex = -1;
      target.focus({ preventScroll: true });
    }
  }
}

/** Retain an open disclosure across each status refresh.
 * @param {string} id
 * @param {string} text
 */
function releaseCheck(id, text) {
  const box = howBox(text, tr("What leaves this computer?"));
  box.id = id;
  box.open = !!document.getElementById(id)?.hasAttribute("open");
  return box;
}

function drawPill() {
  const pill = $("#tab-update", HTMLAnchorElement);
  const p = pillOf(held.view, readStored(CLOSED_RESULT, 0));
  pill.hidden = !p;
  if (!p) return;
  pill.className = `status ${p.tone}`;
  pill.replaceChildren(icon(p.glyph), el("span", { className: "sword", textContent: tr(p.words) }));
  pill.title = tr`Update: ${tr(p.words)}`;
  pill.setAttribute("aria-label", tr`Update: ${tr(p.words)}`);
}

function drawBanner() {
  const b = bannerOf(held.view);
  const strip = $("#update-banner", HTMLElement);
  strip.hidden = !b;
  if (!b) return;
  const line = $("#update-banner-text", HTMLElement);
  if (line.textContent !== b) line.textContent = b;
}

function drawStrip() {
  const r = resultOf(held.view, readStored(CLOSED_RESULT, 0));
  const strip = $("#update-strip", HTMLElement);
  strip.hidden = !r;
  if (!r) return;
  strip.classList.toggle("bad", r.tone === "warning");
  $("#update-strip-icon", HTMLElement).replaceChildren(icon(r.tone === "warning" ? "alert" : "checkc"));
  const line = $("#update-strip-text", HTMLElement);
  const text = r.lines.join(" ");
  if (line.textContent !== text) line.textContent = text;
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
    draw();
  } catch {
    // Closed here either way.
  }
}

/**
 * A button that sends an update action.
 * @param {string} name
 * @param {UpdateView} view
 */
function actionButton(name, view) {
  const kind = name === "Check now" ? "btn-ghost" : "btn-primary";
  const path = installsNow(name, view) ? "/ai/v1/update/now" : "/ai/v1/update/check";
  const b = btn(tr(name), kind, async () => {
    if (held.pending) return;
    held.pending = name;
    held.actionError = null;
    draw();
    try {
      await send(path);
    } catch (err) {
      held.actionError = err;
    } finally {
      held.pending = "";
      draw();
    }
  }, name === "Check now" ? "history" : "down");
  b.id = `ai-update-${name.replaceAll(" ", "-")}`;
  if (installsNow(name, view)) b.setAttribute("aria-describedby", "ai-update-interruption");
  if (held.pending) b.setAttribute("aria-disabled", "true");
  if (held.pending === name) b.setAttribute("aria-busy", "true");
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
    el("p", { className: "small mt8" }, el("a", { href: url, target: "_blank", rel: "noopener noreferrer", textContent: tr`The release notes on ${"6529.io"}` })));
}

function drawUpdate() {
  const root = $("#update-root", HTMLElement);
  const gate = signInGate(held.error, tr("Update"));
  if (!state.session.authenticated || gate) {
    root.replaceChildren(gate || answerBlock({ eyebrow: tr("Update"), headline: tr("These screens need a sign-in link."), lede: tr("Run 6529-ai-cli open on this computer. It opens this page signed in.") }));
    return;
  }
  const v = held.view;
  if (!v) {
    root.replaceChildren(el("div", {}, answerBlock({ eyebrow: tr("Update"), headline: tr("Reading the release check.") }), held.error ? errorRow(held.error) : null));
    return;
  }
  const names = buttonsOf(v);
  const buttons = el("div", { className: "btns mt20" }, ...names.map((name) => actionButton(name, v)));
  const immediate = names.find((name) => installsNow(name, v));
  const lines = el("div", { className: "mt12" }, ...v.details.map((d) => el("p", { className: "small", textContent: d })));
  const auto = v.auto;
  if (auto && auto.refused && !v.details.includes(auto.refused)) lines.append(el("p", { className: "small", textContent: auto.refused }));
  if (auto && auto.blocked && !v.details.includes(auto.blocked)) lines.append(el("p", { className: "small", textContent: auto.blocked }));
  const progress = auto && auto.progress && auto.progress.size > 0
    ? el("progress", { className: "ai-progress mt12", max: auto.progress.size, value: auto.progress.done, "aria-label": tr("Update download"), "aria-valuetext": tr`${mb(auto.progress.done)} of ${mb(auto.progress.size)}` })
    : null;
  const r = resultOf(v, 0);
  const news = whatsNewOf(v, readStored(CLOSED_NEWS, ""));
  const notes = notesOf(v);
  /** @type {[string, import("./page.js").Child][]} */
  const rows = [[tr("This release"), v.current], [tr("Channel"), v.channel]];
  if (v.latest && v.newer) rows.push([tr("Newest release"), v.latest]);
  if (v.date && v.newer) rows.push([tr("Released"), v.date]);
  if (v.checkedUnix) rows.push([tr("Last checked"), formatUtc(v.checkedUnix * 1000)]);
  if (v.sequence !== null) rows.push([tr("Release list"), tr`sequence ${v.sequence}, signed ${v.published || ""}`]);
  if (v.testFeed) rows.push([tr("This build"), tr("trusts a test release key: never for use outside a test")]);
  const file = v.file && v.newer
    ? card(tr("This computer's file"),
      facts([[tr("Name"), v.file.name], [tr("Size"), tr`${v.file.size} bytes (${mb(v.file.size)})`]]),
      el("span", { className: "label mt12" }, "SHA-256"),
      copyRow(v.file.sha256, tr("the SHA-256")),
      el("p", { className: "small mt8" }, el("a", { href: v.downloadPage, target: "_blank", rel: "noopener noreferrer", textContent: tr`Download it by hand from ${"6529.io"}` })))
    : v.newer ? el("p", { className: "small mt12" }, el("a", { href: v.downloadPage, target: "_blank", rel: "noopener noreferrer", textContent: tr("Open the download page") })) : null;
  root.replaceChildren(el("div", {},
    answerBlock({ eyebrow: tr("Update"), tag: v.urgent ? tr("Urgent update") : null, headline: v.headline }),
    held.error ? errorRow(null, tr("Couldn't refresh the update status. This page shows the last reply.")) : null,
    lines,
    progress,
    immediate ? el("p", { id: "ai-update-interruption", className: "small mt12", textContent: tr`${immediate} can restart 6529 AI and interrupt active requests.` }) : null,
    buttons,
    held.actionError ? errorRow(held.actionError) : null,
    r ? card(r.tone === "warning" ? tr("The last update") : tr("Updated"), el("p", { className: "small", textContent: r.lines.join(" ") })) : null,
    news ? newsCard(news) : null,
    notes ? notesCard(notes.title, notes.notes, notes.url) : null,
    file,
    card(tr("The release check"), facts(rows), releaseCheck("ai-update-check-info", v.leaves)),
  ));
}

/**
 * What's new, once after an update, with Close.
 * @param {{ title: string, notes: string, full: boolean, url: string }} news
 */
function newsCard(news) {
  const c = notesCard(news.title, news.notes, news.url);
  const close = btn(tr("Close"), "btn-sm btn-ghost", () => {
    const v = held.view;
    if (v && v.whatsNew) writeStored(CLOSED_NEWS, v.whatsNew.version);
    if (v && v.whatsNew) callJson("/ai/v1/update/seen", "POST", { atUnix: v.result ? v.result.atUnix : 0 }).catch(() => {});
    draw();
  });
  c.append(el("div", { className: "btns mt8" }, close));
  return c;
}

function drawSettings() {
  const root = $("#settings-root", HTMLElement);
  const gate = signInGate(held.error, tr("Settings"));
  if (!state.session.authenticated || gate) {
    root.replaceChildren(gate || answerBlock({ eyebrow: tr("Settings"), headline: tr("These screens need a sign-in link."), lede: tr("Run 6529-ai-cli open on this computer. It opens this page signed in.") }));
    return;
  }
  const v = held.view;
  if (!v) {
    root.replaceChildren(el("div", {}, answerBlock({ eyebrow: tr("Settings"), headline: tr("Reading the settings.") }), held.error ? errorRow(held.error) : null), toolsBox(), mcpBox(), upstreamsBox());
    return;
  }
  /**
   * @param {"check" | "auto"} key
   * @param {boolean} on
   */
  const set = async (key, on) => {
    if (held.pending) return;
    held.pending = key;
    held.settingsError = null;
    draw();
    try {
      await send("/ai/v1/update/settings", { [key]: on });
    } catch (err) {
      held.settingsError = err;
    } finally {
      held.pending = "";
      draw();
    }
  };
  const sw = switchesOf(v);
  const update = btn(tr("Update"), "btn-sm btn-ghost", () => { location.hash = "#update"; }, "down");
  update.id = "ai-update-open";
  /**
   * @param {"check" | "auto"} key
   * @param {boolean} on
   * @param {boolean} locked
   * @param {string} label
   */
  const toggle = (key, on, locked, label) => {
    const control = switchEl(on, (value) => { set(key, value); }, locked || !!held.pending, label);
    control.id = `ai-update-${key}`;
    if (held.pending === key) control.setAttribute("aria-busy", "true");
    return control;
  };
  const about = card(tr("About"),
    facts([[tr("Release"), tr`6529 AI ${v.current}`], [tr("Channel"), v.channel]]),
    held.error ? errorRow(null, tr("Couldn't refresh the update settings. This page shows the last reply.")) : null,
    el("p", { className: "small mt8" }, el("a", { href: `${v.downloadPage}/releases#${v.current}`, target: "_blank", rel: "noopener noreferrer", textContent: tr`Release notes of ${v.current}` })),
    el("div", { className: "btns mt8" }, update),
    sw
      ? el("div", { className: "mt12" },
        setrow(tr("Check for new releases"), v.check ? tr`6529 AI asks ${"6529.io"} once an hour for 6529's signed release list, ${v.transport === "tor" ? tr("through Tor") : tr("directly")}.` : tr("6529 AI doesn't ask for new releases."),
          toggle("check", sw.check, false, tr("Check for new releases"))),
        setrow(tr("Install updates automatically"), sw.autoWords,
          toggle("auto", sw.auto, sw.autoLocked, tr("Install updates automatically"))),
        ...sw.notes.map((n) => el("p", { className: "cap mt8", textContent: n })))
      : el("p", { className: "small mt12", textContent: tr`This install updates by hand: download each release from ${"6529.io/ai"}.` }),
    el("div", { className: "mt12" }, setrow(tr("Stop 6529 AI"), stopWordsOf(v.install, navigator.userAgent), [])),
    held.settingsError ? errorRow(held.settingsError, tr("The setting wasn't kept.")) : null,
    releaseCheck("ai-settings-check-info", v.leaves));
  about.id = "ai-update-about";
  const previous = root.querySelector("#ai-update-about");
  if (previous) previous.replaceWith(about);
  else root.replaceChildren(answerBlock({ eyebrow: tr("Settings"), headline: tr("Settings") }), about, toolsBox(), mcpBox(), upstreamsBox());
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
