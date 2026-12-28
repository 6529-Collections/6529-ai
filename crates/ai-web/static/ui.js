// @ts-check
// The validator page's components, as the Provider and Keys screens use
// them: the answer block, cards, Settings rows, marks, How?, lists of
// facts, copy rows and errors as the API gave them.

import { tr } from "./language.js";
import { ApiError, isAbort } from "./api.js";
import { errorLine } from "./format.js";
import { copyText, el, icon } from "./page.js";

/** @typedef {import("./page.js").Child} Child */

/**
 * The answer: eyebrow, headline, lede and action slot, as the validator's
 * pages put them in `.pagehead`.
 * @param {{ eyebrow: string, tag?: string | null, headline: string, lede?: string | null, action?: Child }} a
 */
export function answerBlock(a) {
  return el("div", { className: "pagehead" }, el("div", { dataset: { answer: "" } },
    el("div", { className: "eyebrow1" }, el("span", { className: "label", textContent: a.eyebrow }), a.tag ? el("span", { className: "tag", textContent: a.tag }) : null),
    el("h1", { className: "display mt12", textContent: a.headline }),
    a.lede ? el("p", { className: "lede", textContent: a.lede }) : null,
    a.action ? el("div", { className: "mt20" }, a.action) : null));
}

/**
 * A card with its title.
 * @param {string} title
 * @param {...Child} children
 */
export function card(title, ...children) {
  return el("div", { className: "card mt20" }, el("span", { className: "label", textContent: title }), ...children);
}

/**
 * A Settings row: a title, one sentence, the value or control, and a How?
 * after the sentence.
 * @param {string} title
 * @param {string | null} words
 * @param {Child | Child[]} value A state, a control, or a state and its control.
 * @param {HTMLElement | null} [how]
 */
export function setrow(title, words, value, how = null) {
  return el("div", { className: "setrow" },
    el("div", { className: how ? "hashow" : "" }, el("b", { textContent: title }), words ? el("span", { textContent: words }) : null, how),
    el("div", { className: "val" }, ...(Array.isArray(value) ? value : [value])));
}

/** @type {Record<string, [string, string]>} */
const TONES = {
  ok: ["ok", "checkc"], wait: ["you", "busy"], off: ["calm", "ring"], bad: ["bad", "alert"],
};

/**
 * A mark: a glyph and a word, coloured by its tone.
 * @param {"ok" | "wait" | "off" | "bad"} tone
 * @param {string} word
 */
export function mark(tone, word) {
  const [cls, glyph] = TONES[tone];
  return el("span", { className: `mark ${cls}` }, icon(glyph, `g ${cls}`), el("span", { textContent: word }));
}

/**
 * A switch for a Settings row, as the validator's Settings rows have: the
 * `.sw` of its toggle component, a button with role="switch". A press
 * flips it at once and calls `onchange` with the new position; a read-only
 * switch shows its position and takes no press.
 * @param {boolean} on
 * @param {(on: boolean) => void} onchange
 * @param {boolean} readonly
 * @param {string} label Names it for a screen reader: the row's title.
 */
export function switchEl(on, onchange, readonly, label) {
  const sw = el("button", { type: "button", className: on ? "sw on" : "sw", role: "switch", "aria-checked": String(on), "aria-label": label });
  if (readonly) sw.setAttribute("aria-disabled", "true");
  sw.addEventListener("click", (e) => {
    e.stopPropagation();
    if (readonly) return;
    const next = sw.getAttribute("aria-checked") !== "true";
    sw.classList.toggle("on", next);
    sw.setAttribute("aria-checked", String(next));
    onchange(next);
  });
  return sw;
}

/**
 * A How? that opens one or two lines in place.
 * @param {string} text
 * @param {string} [summary]
 */
export function howBox(text, summary = tr("How?")) {
  return el("details", { className: "how" }, el("summary", { textContent: summary }), el("p", { className: "small dim", textContent: text }));
}

/**
 * Labels and values, read down a column: rows of data, not sentences.
 * @param {[string, Child][]} rows
 * @param {boolean} [words] The validator's `kv words`, its label column
 *   160 px wide; false for a narrow card, label left and value right.
 */
export function facts(rows, words = true) {
  const list = el("dl", { className: words ? "kv words mt8" : "kv mt8", dataset: { words: "data" } });
  for (const [label, value] of rows) list.append(el("dt", { textContent: label }), el("dd", {}, value));
  return list;
}

/**
 * "Nothing to do.", with what happens next when that helps.
 * @param {string} [next]
 */
export function nothingToDo(next) {
  return el("p", { className: "nothing" }, icon("checkc", "g"), el("span", { textContent: next ? tr`Nothing to do. ${next}` : tr("Nothing to do.") }));
}

/**
 * An error line: the API's status and message, or the page's words.
 * @param {unknown} err
 * @param {string} [otherwise]
 */
export function errorRow(err, otherwise = tr("That didn't work.")) {
  let text = otherwise;
  if (err instanceof ApiError) text = errorLine(err.status, err.message);
  else if (isAbort(err)) text = tr("Stopped.");
  else if (err instanceof Error && err.message) text = err.message;
  return el("p", { className: "fielderr", role: "alert" }, icon("alert", "g bad"), el("span", { textContent: text }));
}

/**
 * A value to copy, in monospace, with Copy beside it.
 * @param {string} value
 * @param {string} what Names the value for a screen reader.
 */
export function copyRow(value, what) {
  const copy = el("button", { type: "button", className: "btn btn-sm btn-ghost", "aria-label": tr`Copy ${what}` }, icon("copy", ""), el("span", { textContent: tr("Copy") }));
  copy.addEventListener("click", () => copyText(value, copy));
  return el("div", { className: "copyrow" }, el("span", { className: "mono", textContent: value }), copy);
}

/**
 * A labelled field: the label, the control, and one line under it.
 * @param {string} label
 * @param {HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement} control
 * @param {string | null} [hint]
 */
export function field(label, control, hint = null) {
  if (!control.id) throw new Error(`the field "${label}" needs an id`);
  const box = control instanceof HTMLInputElement && control.type !== "checkbox"
    ? el("div", { className: "input" }, control)
    : control;
  return el("div", { className: "ai-field" },
    el("label", { className: "label", htmlFor: control.id, textContent: label }),
    box,
    hint ? el("p", { className: "cap", textContent: hint }) : null);
}

/**
 * Runs `action` with `button` pressed in: disabled, and busy to a screen
 * reader, until it ends.
 * @param {HTMLButtonElement} button
 * @param {() => Promise<void>} action
 */
export async function pressed(button, action) {
  button.disabled = true;
  button.setAttribute("aria-busy", "true");
  try {
    await action();
  } finally {
    button.disabled = false;
    button.removeAttribute("aria-busy");
  }
}

/**
 * A calm card for a section whose offer is off: the API's 503 that says
 * so becomes the state and the step. Null for any other error.
 * @param {string} title
 * @param {unknown} err
 * @param {string} off The state, such as "IPFS is off."
 * @param {string} step What turns it on, or why it can't be.
 */
export function offCard(title, err, off, step) {
  if (!(err instanceof ApiError) || err.status !== 503 || err.code !== "offer_unavailable" || !/ is off;/.test(err.message)) return null;
  return card(title, el("p", { className: "small", textContent: off }), el("p", { className: "cap mt8", textContent: step }));
}

/**
 * What a screen of the management API shows when this browser isn't
 * signed in: HTTP 401. Null for any other error.
 * @param {unknown} err
 * @param {string} eyebrow
 */
export function signInGate(err, eyebrow) {
  if (!(err instanceof ApiError) || err.status !== 401) return null;
  return el("div", {},
    answerBlock({
      eyebrow,
      headline: tr("These screens need a sign-in link."),
      lede: tr("Run 6529-ai-cli open on this computer. It opens this page signed in."),
    }),
    errorRow(err),
    howBox(tr("At each start the service also writes a link to run/login-url in its data folder. A link works once, within 24 hours. App keys can chat, but can't manage the provider.")));
}
