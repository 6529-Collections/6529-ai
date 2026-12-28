// @ts-check
// What the page shows of updates, from GET /ai/v1/update (docs/updates.md,
// sections 5 and 6): the tab bar's indicator, the red banner, the result
// strip, the Update screen's buttons and the two switches. The service
// writes the sentences, in the 6529 release standard's words (U1 to U15);
// this file only decides what goes where. No DOM here, so Node tests it.
import { tr } from "./language.js";

/** @typedef {import("./api-types").UpdateView} UpdateView */

/** The indicator's tone, as the validator's pill: by the short label. @type {Record<string, string>} */
const PILL_TONES = {
  "Up to date": "ok",
  "Update available": "calm",
  "Urgent update": "need",
  "Updating": "busy",
  "Update failed": "need",
  "Needs you": "need",
};

/** The indicator's glyph. @type {Record<string, string>} */
const PILL_GLYPHS = {
  "Up to date": "checkc",
  "Update available": "down",
  "Urgent update": "alert",
  "Updating": "busy",
  "Update failed": "alert",
  "Needs you": "alert",
};

/**
 * The tab bar's indicator: the short label and its tone, or null for none.
 * A failed or rolled-back result shows "Update failed" while its strip
 * shows.
 * @param {UpdateView | null} v
 * @param {number} closedAt The result's time this browser closed, if any.
 * @returns {{ words: string, tone: string, glyph: string } | null}
 */
export function pillOf(v, closedAt = 0) {
  if (!v) return null;
  let words = v.label;
  const r = resultOf(v, closedAt);
  if (r && r.tone === "warning" && (!words || words === "Up to date" || words === "Update available")) words = "Update failed";
  if (!words) return null;
  return { words, tone: PILL_TONES[words] || "calm", glyph: PILL_GLYPHS[words] || "info" };
}

/**
 * The red banner every screen shows while a red state lasts (the
 * standard's R54), or null.
 * @param {UpdateView | null} v
 */
export function bannerOf(v) {
  return v && v.banner ? v.banner : null;
}

/**
 * The updater's last result, as a strip: its line, "Models are
 * starting." while they reload, and its tone. Null once closed here or by
 * the service, or with none.
 * @param {UpdateView | null} v
 * @param {number} closedAt
 * @returns {{ lines: string[], tone: "quiet" | "warning", atUnix: number } | null}
 */
export function resultOf(v, closedAt = 0) {
  const r = v && v.result;
  if (!r || r.atUnix <= closedAt) return null;
  const lines = [r.line];
  if (r.modelsStarting) lines.push(tr("Models are starting."));
  return { lines, tone: r.outcome === "UPDATED" ? "quiet" : "warning", atUnix: r.atUnix };
}

/**
 * The Update screen's buttons, in the standard's names and order (R56).
 * Check now is always last: the state's own action leads.
 * @param {UpdateView | null} v
 * @returns {string[]}
 */
export function buttonsOf(v) {
  if (!v) return [];
  const order = ["Install now", "Update now", "Try again", "Check now"];
  const seen = new Set(v.buttons);
  return order.filter((b) => seen.has(b));
}

/**
 * A retry can check the list or start an installation.
 * @param {string} name
 * @param {UpdateView | null} v
 */
export function installsNow(name, v) {
  return name === "Install now" || name === "Update now" || (name === "Try again" && !!v && v.sequence !== null && v.newer);
}

/**
 * The two switches of Settings › About (R43), or null where this install
 * updates by hand and shows no switch (R50).
 * @param {UpdateView | null} v
 * @returns {{ check: boolean, auto: boolean, autoLocked: boolean, autoWords: string, notes: string[] } | null}
 */
export function switchesOf(v) {
  if (!v) return null;
  const notes = [];
  if (!v.install) return null;
  if (!v.check) notes.push(tr("Updates can't install by themselves while Check for new releases is off."));
  if (v.auto && v.auto.blocked) notes.push(v.auto.blocked);
  return {
    check: v.check,
    auto: v.autoOn && v.check,
    // "Install updates automatically" needs the first switch.
    autoLocked: !v.check,
    autoWords: v.autoOn && v.check
      ? tr("When 6529 releases an update, 6529 AI installs it by itself while it is idle, answering no request and loading no model. If the new release doesn't start, you may need to reinstall 6529 AI by hand.")
      : tr`Download each update from ${"6529.io/ai"} and install it yourself.`,
    notes,
  };
}

/**
 * How to stop 6529 AI on this computer, for Settings › About: the icon
 * on a Mac and on Windows, systemctl on Linux. An install that updates by
 * hand has no install kind, so the browser's own system decides: the page
 * opens on the computer 6529 AI runs on.
 * @param {string | null} install The install's kind: "mac", "windows" or "deb".
 * @param {string} [userAgent] The browser's navigator.userAgent.
 * @returns {string}
 */
export function stopWordsOf(install, userAgent = "") {
  if (install === "mac") {
    return tr("Choose Stop 6529 AI in its icon in the menu bar, and Start 6529 AI there to start it again. It also starts when you open 6529 AI or log in.");
  }
  if (install === "windows") {
    return tr("Choose Stop 6529 AI in its icon in the taskbar's notification area, and Start 6529 AI there to start it again. It also starts when the computer starts.");
  }
  if (install === "deb" || (!install && /Linux|X11/.test(userAgent) && !/Android/.test(userAgent))) {
    return tr("In a terminal, sudo systemctl stop 6529-ai stops it, and sudo systemctl start 6529-ai starts it again. It also starts when the computer starts, unless you run sudo systemctl disable 6529-ai.");
  }
  return tr("Stop the 6529-ai program the way you started it.");
}

/**
 * What's new, once after an update: its version, its notes and whether
 * they are the full Markdown notes, and the link to them.
 * @param {UpdateView | null} v
 * @param {string} closedFor The release whose What's new this browser closed.
 */
export function whatsNewOf(v, closedFor = "") {
  const w = v && v.whatsNew;
  if (!w || w.version === closedFor) return null;
  return { title: tr`What's new in ${w.version}`, notes: w.notes, full: w.full, url: w.url };
}

/**
 * The newest release's notes for the Update screen: the full notes when
 * checked, else the summary, and the link.
 * @param {UpdateView | null} v
 */
export function notesOf(v) {
  if (!v || !v.latest || !v.newer) return null;
  return { title: tr`Release notes of ${v.latest}`, notes: v.notesFull || v.notes || "", full: !!v.notesFull, url: v.notesUrl || `${v.downloadPage}/releases#${v.latest}` };
}

/**
 * How often to ask again, in seconds: often while something moves.
 * @param {UpdateView | null} v
 */
export function pollSecondsOf(v) {
  const s = v && v.auto ? v.auto.state : "";
  return s === "DOWNLOADING" || s === "INSTALLING" ? 5 : 60;
}

/**
 * A size in MB, as the update lines write them.
 * @param {number} bytes
 */
export function mb(bytes) {
  return tr`${Math.ceil(bytes / 1e6)} MB`;
}
