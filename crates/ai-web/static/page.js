// @ts-check
// What every screen shares: the page's state, building elements without
// HTML strings, icons, browser storage, the notice strip, copying, the
// theme and the switch between screens.

import { tr } from "./language.js";
import { ICONS } from "./assets/icons.js";
import { AI_ICONS } from "./ai-icons.js";
import { renderMarkdown } from "./markdown.js";

/** @typedef {import("./models.js").ModelInfo} ModelInfo */

export const STORE_KEY = "6529ai.key";
/**
 * The session a sign-in link opened. The browser keeps it for this page's
 * origin alone, so a page on another port of this computer can't read it.
 */
export const STORE_SESSION = "6529ai.session";
const STORE_THEME = "6529ai.theme";

/**
 * What the top bar's pill shows: no key, a key not checked yet, one that
 * worked, one the API refused, an API that didn't answer, or a browser
 * signed in by a one-time link with no app key.
 * @typedef {"none" | "checking" | "ok" | "refused" | "lost" | "signedin"} KeyState
 */

/**
 * The page's sign-in: whether it holds, its CSRF token, and the session's
 * id, which the page sends in `Authorization: Session`.
 * @typedef {{ authenticated: boolean, csrf: string | null, id: string }} SignIn
 */

/**
 * Shared state. `key` is an app key the person pasted, never the owner
 * token; `session` is the sign-in; `network` is whether the page shows the
 * 6529 AI network, as GET /ai/v1/session says.
 * @type {{ key: string, models: ModelInfo[], modelsLoaded: boolean, keyState: KeyState, session: SignIn, network: boolean }}
 */
export const state = { key: "", models: [], modelsLoaded: false, keyState: "none", session: { authenticated: false, csrf: null, id: "" }, network: true };

/**
 * Keeps the session a sign-in link opened, in this page's storage.
 * @param {string} id
 * @param {string} csrf
 */
export function keepSession(id, csrf) {
  state.session = { authenticated: true, csrf, id };
  writeStored(STORE_SESSION, id);
}

/** Forgets the page's session: signed out, or ended on the server. */
export function forgetSession() {
  state.session = { authenticated: false, csrf: null, id: "" };
  writeStored(STORE_SESSION, null);
}

/** The session this browser kept for this page, or "". */
export function storedSession() {
  const id = readStored(STORE_SESSION, "");
  return typeof id === "string" && /^[0-9a-f]{64}$/.test(id) ? id : "";
}

/** Whether this browser can call the API: signed in, or with an app key. */
export function canCall() {
  return !!state.key || state.session.authenticated;
}

/**
 * Events between modules: "models" when the model list changes, "key"
 * when the saved key changes.
 */
export const events = new EventTarget();

/**
 * The element `selector` names, checked to be of `type`.
 * @template {Element} T
 * @param {string} selector
 * @param {new () => T} type
 * @returns {T}
 */
export function $(selector, type) {
  const node = document.querySelector(selector);
  if (!(node instanceof type)) throw new Error(`${selector} is missing or is not a ${type.name}`);
  return node;
}

/**
 * @typedef {{ dataset?: Record<string, string> } & { [attr: `aria-${string}`]: string }} ExtraProps
 * @typedef {Node | string | null | undefined | false} Child
 */

/**
 * A new element with these properties and children. Strings go in as
 * text, never as HTML, and no style attribute is ever set: the page's
 * Content-Security-Policy refuses them, as the validator's page does.
 * @template {keyof HTMLElementTagNameMap} K
 * @param {K} tag
 * @param {Partial<Omit<HTMLElementTagNameMap[K], "dataset" | "style">> & ExtraProps} [props]
 * @param {...Child} children Null, undefined and false are left out.
 * @returns {HTMLElementTagNameMap[K]}
 */
export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined) continue;
    if (name === "dataset") Object.assign(node.dataset, value);
    else if (name.startsWith("aria-")) node.setAttribute(name, String(value));
    else Object.assign(node, { [name]: value });
  }
  for (const child of children) if (child !== null && child !== undefined && child !== false) node.append(child);
  return node;
}

const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * An icon from the validator's icons.js, or from ai-icons.js for the ones
 * it lacks. `cls` "g" is an object before a label; "" gives "gi", the
 * class the validator's buttons use.
 * @param {string} name
 * @param {string} [cls]
 * @returns {SVGSVGElement}
 */
export function icon(name, cls = "g") {
  // icons.js is the validator's file as it is, so its shape is checked
  // here as it is drawn: [tag, attributes, children?].
  /** @param {unknown} parts @param {Element} into */
  const draw = (parts, into) => {
    if (!Array.isArray(parts)) return;
    for (const part of parts) {
      if (!Array.isArray(part) || typeof part[0] !== "string") continue;
      const node = document.createElementNS(SVG_NS, part[0]);
      const attrs = part[1];
      if (attrs && typeof attrs === "object") for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
      draw(part[2], node);
      into.append(node);
    }
  };
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", cls || "gi");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  /** @type {Record<string, unknown>} */
  const validator = ICONS;
  draw(validator[name] || AI_ICONS[name], svg);
  return svg;
}

/**
 * A button in the validator's one button system: `kind` is btn-primary,
 * btn-ghost, btn-danger or btn-quiet, with btn-sm for the small size.
 * @param {string} label
 * @param {string} kind
 * @param {((event: MouseEvent) => void) | null} onclick
 * @param {string} [iconName]
 * @returns {HTMLButtonElement}
 */
export function btn(label, kind, onclick, iconName) {
  const button = el("button", { type: "button", className: `btn ${kind}` }, iconName ? icon(iconName, "") : null, el("span", { textContent: label }));
  if (onclick) button.addEventListener("click", onclick);
  return button;
}

/**
 * The only place model text becomes HTML, through the escaping renderer.
 * @param {Element} node
 * @param {string} text
 */
export function setMarkdown(node, text) {
  node.innerHTML = renderMarkdown(text);
}

export function newId() {
  return Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
}

/**
 * @template T
 * @param {string} name
 * @param {T} fallback
 * @returns {T}
 */
export function readStored(name, fallback) {
  try {
    const raw = localStorage.getItem(name);
    return raw === null ? fallback : JSON.parse(raw);
  } catch {
    return fallback;
  }
}

/**
 * @param {string} name
 * @param {unknown} value Null removes the entry.
 * @returns {boolean} Whether it was saved.
 */
export function writeStored(name, value) {
  try {
    if (value === null) localStorage.removeItem(name);
    else localStorage.setItem(name, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

// --- The notice strip --------------------------------------------------------

let flashTimer = 0;

/**
 * One line under the top bar, the validator's flash strip. A notice that
 * isn't bad goes after 5 seconds; a bad one stays until closed.
 * @param {string} text
 * @param {{ bad?: boolean, offerKey?: boolean }} [options] offerKey adds a
 *   button that opens the key dialog.
 */
export function flash(text, options = {}) {
  const strip = $("#notice", HTMLElement);
  strip.classList.toggle("bad", !!options.bad);
  $("#notice-icon", HTMLElement).replaceChildren(icon(options.bad ? "alert" : "info"));
  $("#notice-text", HTMLElement).textContent = text;
  $("#notice-key", HTMLButtonElement).hidden = !options.offerKey;
  strip.hidden = false;
  clearTimeout(flashTimer);
  if (!options.bad) flashTimer = window.setTimeout(hideFlash, 5000);
}

export function hideFlash() {
  $("#notice", HTMLElement).hidden = true;
}

// --- The key's pill ----------------------------------------------------------

/** The validator's pill: its tone, its glyph and its words. @type {Record<KeyState, [string, string, string]>} */
const PILL = {
  none: ["calm", "ring", tr("No key")],
  checking: ["busy", "busy", tr("Checking the key")],
  ok: ["ok", "checkc", tr("Key works")],
  refused: ["need", "alert", tr("Key refused")],
  lost: ["need", "alert", tr("Not answering")],
  signedin: ["ok", "checkc", tr("Signed in")],
};

/** @param {KeyState} keyState */
export function setKeyState(keyState) {
  state.keyState = keyState;
  const [tone, glyph, words] = PILL[keyState];
  const pill = $("#key-button", HTMLButtonElement);
  pill.className = `status ${tone}`;
  pill.replaceChildren(icon(glyph), el("span", { className: "sword", textContent: words }));
  const label = keyState === "signedin" ? words : tr`API key: ${words}`;
  pill.title = label;
  pill.setAttribute("aria-label", label);
}

// --- Copying -----------------------------------------------------------------

/**
 * Copies `text`, and says on `button` whether it worked.
 * @param {string} text
 * @param {HTMLElement} [button] Its last child's text changes for 1.5 s.
 */
export async function copyText(text, button) {
  let ok = false;
  try {
    await navigator.clipboard.writeText(text);
    ok = true;
  } catch {
    // The clipboard API needs a secure address; fall back to a selection.
    const area = el("textarea", { value: text, className: "vh" });
    document.body.append(area);
    area.select();
    try {
      ok = document.execCommand("copy");
    } catch {
      ok = false;
    }
    area.remove();
  }
  const label = button && (button.lastElementChild || button);
  if (label) {
    const before = label.textContent;
    label.textContent = ok ? tr("Copied") : tr("Select and copy");
    setTimeout(() => { label.textContent = before; }, 1500);
  }
}

/**
 * Grows a text box with its text, up to `most` lines, through its rows:
 * the page sets no style attributes.
 * @param {HTMLTextAreaElement} box
 * @param {number} [most]
 */
export function autosize(box, most = 8) {
  box.rows = 1;
  const style = getComputedStyle(box);
  const line = parseFloat(style.lineHeight) || 24;
  const pad = (parseFloat(style.paddingTop) || 0) + (parseFloat(style.paddingBottom) || 0);
  box.rows = Math.max(1, Math.min(most, Math.round((box.scrollHeight - pad) / line)));
}

// --- Theme -------------------------------------------------------------------

/** @typedef {"light" | "dark" | "device"} Theme */

/** @returns {Theme} */
export function themeChoice() {
  /** @type {unknown} */
  const stored = readStored(STORE_THEME, null);
  return stored === "light" || stored === "dark" ? stored : "device";
}

/** Dark first, as on the validator's page; light by the choice or the device. */
export function applyTheme() {
  const choice = themeChoice();
  const light = choice === "device" ? window.matchMedia("(prefers-color-scheme: light)").matches : choice === "light";
  document.documentElement.setAttribute("data-theme", light ? "light" : "dark");
}

/** @param {Theme} choice */
export function setTheme(choice) {
  writeStored(STORE_THEME, choice === "device" ? null : choice);
  applyTheme();
}

// --- Screens -----------------------------------------------------------------

export const VIEWS = ["chat", "image", "speech", "provider", "keys", "settings", "update"];

/** @type {Map<string, { show?: () => void, hide?: () => void }>} */
const viewHooks = new Map();
let currentView = "";

/**
 * What a screen does when it opens and when it closes.
 * @param {string} name
 * @param {{ show?: () => void, hide?: () => void }} hooks
 */
export function onView(name, hooks) {
  viewHooks.set(name, hooks);
}

/** @param {string} name */
export function showView(name) {
  const view = VIEWS.includes(name) ? name : "chat";
  for (const v of VIEWS) $(`#view-${v}`, HTMLElement).hidden = v !== view;
  for (const link of document.querySelectorAll("a[data-view]")) {
    if (!(link instanceof HTMLAnchorElement)) continue;
    // The Update screen opens from Settings and the indicator; Settings'
    // tab stays lit there.
    const on = link.dataset.view === (view === "update" ? "settings" : view);
    link.classList.toggle("on", on);
    if (on) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  document.body.classList.toggle("chatting", view === "chat");
  if (location.hash.slice(1) !== view) history.replaceState(null, "", `#${view}`);
  if (view === currentView) return;
  const before = viewHooks.get(currentView);
  currentView = view;
  window.scrollTo(0, 0);
  if (before && before.hide) before.hide();
  const now = viewHooks.get(view);
  if (now && now.show) now.show();
}

export function shownView() {
  return currentView;
}
