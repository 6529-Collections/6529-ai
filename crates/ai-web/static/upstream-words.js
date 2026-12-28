// @ts-check
// The words and checks of Settings › Models from other companies: what a
// person reads before pasting a key, the form's checks, and how each
// added company's key stands. No DOM, so Node tests it.
import { tr } from "./language.js";

/**
 * @typedef {import("./api-types").UpstreamKind} UpstreamKind
 * @typedef {import("./api-types").UpstreamView} UpstreamView
 * @typedef {import("./api-types").AvailableModel} AvailableModel
 * @typedef {import("./api-types").AddUpstreamBody} AddUpstreamBody
 */

/** @type {Record<UpstreamKind, string>} */
export const KIND_LABELS = {
  openai: "OpenAI",
  anthropic: "Anthropic",
  google: "Google",
  "openai-compatible": tr("Another OpenAI-compatible API"),
};

/**
 * Whether a base URL reaches this computer only: plain HTTP is allowed
 * there and nowhere else, as the service checks.
 * @param {string} url
 */
export function isLoopback(url) {
  return /^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?(\/|$)/i.test(url.trim());
}

/**
 * What the person reads where they add a key: where prompts go, what 6529
 * AI keeps, how the request travels, and the daily read of the company's
 * model list. The service sends each request itself, from this computer,
 * with no Tor and no relay.
 * @param {string} company The company's name, or the API's.
 * @param {string} baseUrl
 * @returns {string[]}
 */
export function upstreamTerms(company, baseUrl) {
  const local = isLoopback(baseUrl);
  return [
    tr`Prompts and replies in chats with these models go to ${company}, under ${company}'s terms and at its prices, on your own key.`,
    tr("The 6529 AI service keeps nothing of them. This browser keeps the chat, as it keeps every chat."),
    local
      ? tr`Each request goes from this computer to ${baseUrl}, a server on this computer, over plain HTTP.`
      : tr`Each request goes from this computer straight to ${company}'s API over HTTPS, not through Tor, so ${company} sees this computer's IP address.`,
    local
      ? tr("About once a day the service also asks it for its model list, with your key.")
      : tr`About once a day the service also asks ${company} for its model list, with your key, so ${company} sees this computer's address daily even when nobody chats.`,
  ];
}

/**
 * Exactly how a request travels, for a How? box: 35 words at most.
 */
export const ROUTE_DETAIL =
  tr("The service sends each request to the company itself, with the key in a header, and follows no redirect. ")
  + tr("HTTPS_PROXY or ALL_PROXY in its environment sends it through that proxy. The network never offers them.");

/**
 * The body that adds a company, or why the form isn't ready.
 * @param {UpstreamKind} kind
 * @param {{ key: string, name?: string, baseUrl?: string }} f
 * @returns {{ body: AddUpstreamBody, problem: null } | { body: null, problem: string }}
 */
export function addBody(kind, f) {
  const key = f.key.trim();
  if (!key) return { body: null, problem: tr("Paste the API key.") };
  if (/\s/.test(key)) return { body: null, problem: tr("The key is one line with no spaces. Paste it as the company gives it.") };
  if (kind !== "openai-compatible") return { body: { kind, key }, problem: null };
  const name = (f.name || "").trim();
  const baseUrl = (f.baseUrl || "").trim();
  if (!name) return { body: null, problem: tr("Name the API, such as the company's name.") };
  if (name.length > 40) return { body: null, problem: tr("The name has at most 40 characters.") };
  if (!/^https:\/\/[^/?#\s]+/i.test(baseUrl) && !isLoopback(baseUrl)) {
    return { body: null, problem: tr("The base URL must be an HTTPS address, as the company's documents give it, or an address on this computer.") };
  }
  return { body: { kind, key, name, baseUrl }, problem: null };
}

/**
 * The models of a company's list whose names hold `text`, any case.
 * @param {AvailableModel[]} list
 * @param {string} text
 */
export function filterAvailable(list, text) {
  const t = text.trim().toLowerCase();
  return t ? list.filter((m) => m.name.toLowerCase().includes(t)) : list;
}

/**
 * How an added company's key stands, as a mark and a line.
 * @param {UpstreamView} v
 * @returns {{ tone: "ok" | "wait" | "off" | "bad", word: string, words: string | null }}
 */
export function keyMark(v) {
  switch (v.key) {
    case "accepted": return { tone: "ok", word: tr("Key accepted"), words: null };
    case "refused": return { tone: "bad", word: tr("Key refused"), words: v.keyDetail };
    case "missing": return { tone: "bad", word: tr("Key missing"), words: v.keyDetail };
    case "unknown": return { tone: "wait", word: tr("Not checked"), words: v.keyDetail };
    default: return { tone: "off", word: tr("Not checked yet"), words: null };
  }
}

/**
 * What a row says about the models Chat shows from a company.
 * @param {UpstreamView} v
 */
export function chosenWords(v) {
  if (!v.models.length) return tr("Chat shows none of its models yet. Choose them.");
  const names = v.models.map((m) => m.name);
  return tr`Chat shows ${names.join(", ")}.`;
}

/**
 * The models a company lists that the person hasn't seen in Choose models,
 * as the row's notice, or null when there are none.
 * @param {UpstreamView} v
 */
export function newModelsWords(v) {
  const n = v.newModels.length;
  if (!n) return null;
  return tr`${n} new ${n === 1 ? tr("model") : tr("models")} from ${v.name}. Choose models shows ${n === 1 ? tr("it") : tr("them")}.`;
}

/**
 * The mark for a chosen model the company no longer lists.
 * @param {string} company
 */
export function retiredMark(company) {
  return tr`No longer offered by ${company}`;
}

/**
 * What a row says about chosen models the company no longer lists, or
 * null. They stay chosen until the person unticks them, since a list can
 * drop a model for a while.
 * @param {UpstreamView} v
 */
export function retiredWords(v) {
  const gone = v.models.filter((m) => m.retired).map((m) => m.name);
  if (!gone.length) return null;
  return tr`${retiredMark(v.name)}: ${gone.join(", ")}. Chat keeps ${gone.length === 1 ? tr("it") : tr("them")} until you untick ${gone.length === 1 ? tr("it") : tr("them")}.`;
}

/**
 * The line under the composer while the chat's model is a closed one.
 * @param {string} company
 * @param {boolean} [retired] The company no longer lists the model.
 */
export function chatNote(company, retired = false) {
  const note = tr`Messages to this model go to ${company}'s API, on your key. The 6529 AI service keeps nothing of them.`;
  return retired ? tr`${retiredMark(company)}: a chat with it gets ${company}'s error if ${company} no longer serves it. ${note}` : note;
}

/**
 * The line under an attached image when a closed model isn't marked as
 * reading images: the lists of OpenAI and other OpenAI-compatible APIs
 * don't say which models do.
 * @param {string} company
 */
export function visionNote(company) {
  return tr`${company}'s list doesn't mark this model as reading images. The image goes with the message, and ${company} answers or refuses it.`;
}
