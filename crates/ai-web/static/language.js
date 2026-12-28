// @ts-check
// Only the interface strings written in this app go through tr. The model,
// chat history, commands, credentials and signed text keep their own bytes.
import { languages } from "./languages.js";

const preferenceKey = "6529ai.language";
const names = Object.keys(languages);

/** @param {string} tag */
function supported(tag) {
  return Object.hasOwn(languages, tag);
}

/** @param {string} preference @param {readonly string[]} requested */
export function resolveLanguage(preference, requested) {
  if (supported(preference)) return preference;
  for (const tag of requested) {
    try {
      const locale = new Intl.Locale(tag);
      if (supported(locale.baseName)) return locale.baseName;
      if (locale.language === "zh") return locale.maximize().script === "Hant" ? "zh-Hant" : "zh-Hans";
      const match = names.find((name) => name.split("-")[0] === locale.language);
      if (match) return match;
    } catch {
      // Ignore invalid browser preferences and try the next language.
    }
  }
  return "en-US";
}

function preference() {
  try {
    const value = localStorage.getItem(preferenceKey);
    if (value && supported(value)) return value;
  } catch {
    // Storage can be disabled.
  }
  return "";
}

// These are part of the program's public instructions. Keep them byte-for-byte
// and left-to-right even inside a sentence that reads from right to left.
const literal = /6529-ai-cli(?: open)?|6529 AI|sudo systemctl (?:enable|disable|start|stop) (?:--now )?6529-ai(?:-sandbox)?|sudo apt install mmdebstrap|sudo mmdebstrap --variant=minbase --include=python3,git,curl,ca-certificates noble \/var\/lib\/6529-ai-sandbox\/images\/ubuntu|\$fake6529|\/v1\b|\/mcp\b|NODE_EXTRA_CA_CERTS|--cacert|--ssl-revoke-best-effort|claude_desktop_config\.json|authorization\.json|price_in_per_m|price_out_per_m|EIP-712|\/workspace|\/run\/6529-ai-sandbox|\/home\/you\/project|\/ip4\/203\.0\.113\.7\/tcp\/4529|http:\/\/127\.0\.0\.1:3000|POST \/ai\/v1\/vm\/sessions/g;

/** @param {string} source @param {string} target */
export function validMessage(source, target) {
  const slots = (/** @type {string} */ s) => (s.match(/\{v\d+\}/g) ?? []).sort().join(",");
  const fixed = (/** @type {string} */ s) => (s.match(literal) ?? []).sort().join("\n");
  const tokens = (/** @type {string} */ s) =>
    (s.match(/\d+|[a-z]+_[a-z_]+|[A-Z0-9]+_[A-Z0-9_]+|keys\/upstream-\{v3\}\.key/g) ?? []).sort().join("\n");
  return typeof target === "string" && !!target.trim() && !/[\u0000-\u0008\u000b-\u001f\u202a-\u202e\u2066-\u2069]/u.test(target)
    && !/[{}]/.test(target.replace(/\{v\d+\}/g, "")) && slots(source) === slots(target)
    && fixed(source) === fixed(target) && tokens(source) === tokens(target);
}

/**
 * Each language ships with the local service. A missing or unreadable
 * catalog leaves the app usable in English, including the language menu.
 * @param {string} tag
 * @param {typeof fetch} [load]
 * @returns {Promise<Map<string, string>>}
 */
export async function messagesFor(tag, load = fetch) {
  const words = new Map();
  if (!supported(tag) || tag === "en-US") return words;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 5000);
  try {
    const [english, target] = await Promise.all(["en-US", tag].map(async (name) => {
      const response = await load("/locales/" + name + ".json", { credentials: "omit", signal: controller.signal });
      if (!response.ok) throw new Error("Missing catalog");
      return response.json();
    }));
    for (const [key, text] of Object.entries(english)) {
      if (typeof text === "string" && validMessage(text, target[key])) words.set(text, target[key]);
    }
  } catch {
    words.clear();
  } finally {
    clearTimeout(timer);
  }
  return words;
}

const saved = preference();
const requested = resolveLanguage(saved, typeof window === "undefined" ? [] : navigator.languages ?? []);
const words = await messagesFor(requested);
export const language = words.size ? requested : "en-US";
const copy = languages[language];

/**
 * Substitute each argument once, even when it contains another placeholder.
 * @param {string} text @param {unknown[]} values @param {boolean} rtl
 */
export function fill(text, values, rtl) {
  return text.replace(/\{v(\d+)\}/g, (_, n) => {
    const value = String(values[Number(n) - 1]);
    return rtl && value ? "\u2068" + value + "\u2069" : value;
  });
}

/** @param {string | TemplateStringsArray} source @param {...unknown} values */
export function tr(source, ...values) {
  const text = typeof source === "string" ? source :
    source.reduce((s, part, index) => s + (index ? "{v" + index + "}" : "") + part, "");
  const key = text.trim();
  const translated = words.get(key);
  const message = translated ?? key;
  const out = text.replace(key, () => copy.dir === "rtl" ? message.replace(literal, "\u2066$&\u2069") : message);
  return values.length ? fill(out, values, copy.dir === "rtl") : out;
}

/** Translate the static document once, before any account or chat data arrives. */
export function translatePage() {
  document.documentElement.lang = language;
  document.documentElement.dir = copy.dir;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeValue?.trim()) node.nodeValue = tr(node.nodeValue);
  }
  for (const node of document.querySelectorAll("[title],[aria-label],[placeholder],[alt]")) {
    for (const attr of ["title", "aria-label", "placeholder", "alt"]) {
      const text = node.getAttribute(attr);
      if (text) node.setAttribute(attr, tr(text));
    }
  }
}

/** @param {string} tag */
function flag(tag) {
  const ns = "http://www.w3.org/2000/svg";
  const image = document.createElementNS(ns, "svg");
  image.setAttribute("aria-hidden", "true");
  image.setAttribute("viewBox", "0 0 24 16");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "/language-flags.svg#" + tag);
  image.append(use);
  return image;
}

export function bindLanguage() {
  const button = document.getElementById("language");
  const dialog = document.getElementById("language-dialog");
  const list = document.getElementById("language-list");
  const heading = document.getElementById("language-title");
  const warning = document.getElementById("language-warning");
  const cancel = document.getElementById("language-cancel");
  const apply = document.getElementById("language-apply");
  const note = document.getElementById("language-note");
  if (!(button instanceof HTMLButtonElement && dialog instanceof HTMLDialogElement &&
      apply instanceof HTMLButtonElement && list && heading && warning && cancel && note)) return;
  const beta = !language.startsWith("en-");
  button.append(flag(language));
  if (beta) {
    const badge = document.createElement("span");
    badge.textContent = copy.betaBadge;
    button.append(badge);
    warning.hidden = false;
    warning.textContent = copy.title + ". " + copy.warning;
    button.setAttribute("aria-describedby", warning.id);
  }
  button.title = copy.label + " · " + copy.name + (beta ? " · " + warning.textContent : "");
  button.setAttribute("aria-label", copy.label + " · " + copy.name + (beta ? " · " + copy.betaBadge : ""));
  heading.textContent = copy.label;
  cancel.textContent = copy.cancel;
  apply.textContent = copy.reload;
  note.textContent = copy.confirm;
  let pending = saved;
  for (const tag of ["", ...names.sort((a, b) => languages[a].name.localeCompare(languages[b].name, "en"))]) {
    const row = document.createElement("label");
    const radio = document.createElement("input");
    radio.type = "radio";
    radio.name = "language";
    radio.value = tag;
    radio.checked = saved === tag;
    radio.addEventListener("change", () => {
      pending = tag;
      apply.disabled = pending === saved;
    });
    const name = document.createElement("bdi");
    name.textContent = tag ? languages[tag].name : copy.automatic;
    name.lang = tag || language;
    row.append(radio, flag(tag || resolveLanguage("", navigator.languages ?? [])), name);
    list.append(row);
  }
  button.addEventListener("click", () => {
    pending = saved;
    note.textContent = copy.confirm;
    apply.disabled = true;
    const current = list.querySelector('input[value="' + saved + '"]');
    if (current instanceof HTMLInputElement) current.checked = true;
    dialog.showModal();
    if (current instanceof HTMLInputElement) {
      current.focus();
      current.scrollIntoView({ block: "nearest" });
    }
  });
  cancel.addEventListener("click", () => dialog.close());
  apply.addEventListener("click", () => {
    try {
      if (pending) localStorage.setItem(preferenceKey, pending);
      else localStorage.removeItem(preferenceKey);
    } catch {
      note.textContent = tr("The setting wasn't kept.");
      return;
    }
    location.reload();
  });
}
