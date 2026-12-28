// @ts-check
// What each model does. No DOM, so Node tests it.
//
// The API's model list may say what a model does, in one of HINT_FIELDS on
// the model or on its x6529 object. When it doesn't, the model's name
// decides. Change the grouping here.
import { tr } from "./language.js";

/**
 * A model as the page keeps it. `upstream` names the company whose API a
 * closed model added in Settings runs on, and is empty for every other.
 * `retired` marks a closed model the company no longer lists.
 * `tools` marks a model known to call tools well.
 * `context` is the context its engine runs with, when the API says.
 * @typedef {{ id: string, kind: string, vision: boolean, network: boolean, upstream: string, retired?: boolean, tools?: boolean, context?: number, noPrompt?: boolean }} ModelInfo
 */

export const MODEL_KINDS = [
  { kind: "image", label: tr("Images"), hints: ["image", "images", "image-generation", "text-to-image"], names: ["z-image"] },
  { kind: "speech", label: tr("Speech to text"), hints: ["speech-to-text", "speech", "audio", "transcription", "asr"], names: ["whisper"] },
  { kind: "voice", label: tr("Text to speech"), hints: ["text-to-speech", "tts"], names: ["chatterbox"] },
  { kind: "embeddings", label: tr("Embeddings"), hints: ["embeddings", "embedding"], names: [] },
  // Anything that matches nothing above is a chat model.
  { kind: "chat", label: tr("Chat"), hints: ["chat", "text", "completion", "llm", "vlm"], names: [] },
];
const HINT_FIELDS = ["modality", "kind", "type", "task"];
// Chat models that read images, for model lists that don't say so.
const VISION_HINTS = ["vision", "multimodal", "image-input", "vlm"];
const VISION_NAMES = ["qwen3.8", "vision", "-vl"];

/**
 * The value as a plain object, or an empty one: the model list comes from
 * the API, or from whatever OpenAI-compatible server stands in for it.
 * @param {unknown} value
 * @returns {Record<string, unknown>}
 */
export function asObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? /** @type {Record<string, unknown>} */ (value) : {};
}

/** @param {Record<string, unknown>} model */
function hintValues(model) {
  /** @type {string[]} */
  const values = [];
  for (const source of [model, asObject(model.x6529)]) {
    for (const field of HINT_FIELDS) {
      const value = source[field];
      if (typeof value === "string") values.push(value.toLowerCase());
    }
  }
  return values;
}

/**
 * Which of MODEL_KINDS a model from the list belongs to.
 * @param {Record<string, unknown>} model
 * @returns {string}
 */
export function modelKind(model) {
  const hints = hintValues(model);
  for (const k of MODEL_KINDS) if (k.hints.some((h) => hints.includes(h))) return k.kind;
  const id = String(model.id || "").toLowerCase();
  for (const k of MODEL_KINDS) if (k.names.some((n) => id.includes(n))) return k.kind;
  return "chat";
}

/** @param {unknown} value */
function capabilityNames(value) {
  if (Array.isArray(value)) return value.map((c) => String(c).toLowerCase());
  const map = asObject(value);
  return Object.keys(map).filter((k) => map[k]).map((k) => k.toLowerCase());
}

/**
 * Whether a chat model reads images.
 * @param {Record<string, unknown>} model
 */
export function readsImages(model) {
  const caps = capabilityNames(model.capabilities)
    .concat(capabilityNames(asObject(model.x6529).capabilities), hintValues(model));
  if (model.vision === true || caps.some((c) => VISION_HINTS.includes(c))) return true;
  const id = String(model.id || "").toLowerCase();
  return VISION_NAMES.some((n) => id.includes(n));
}

/**
 * Whether an image model draws from a seed alone, with no description:
 * the API lists "unconditional" among its capabilities, as it does for a
 * pytorch model.
 * @param {Record<string, unknown>} model
 */
export function takesNoPrompt(model) {
  return capabilityNames(model.capabilities).includes("unconditional");
}

/**
 * Whether the model is known to call tools well: the API lists "tools"
 * among its capabilities.
 * @param {Record<string, unknown>} model
 */
export function callsTools(model) {
  return capabilityNames(model.capabilities).concat(capabilityNames(asObject(model.x6529).capabilities)).includes("tools");
}

/**
 * A model's size in billions of parameters, from its name, such as 4 for
 * "qwen3-4b" or 0.36 for "smollm2-360m"; null when the name gives none.
 * The size of a mixture of experts is its whole: 35 for "qwen3.6-35b-a3b".
 * @param {string} id
 * @returns {number | null}
 */
export function sizeOf(id) {
  const name = modelName(id).slice(modelName(id).indexOf("/") + 1).toLowerCase();
  const m = /(?:^|[-_.])e?(\d+(?:\.\d+)?)([bm])(?=$|[-_.])/.exec(name);
  if (!m) return null;
  const n = parseFloat(m[1]);
  return m[2] === "m" ? n / 1000 : n;
}

/** The most tokens one step of a reply with tools may write. */
export const STEP_TOKENS = 8192;

/**
 * The most tokens one reply may write when the chat gives tools: a
 * quarter of the model's context, at most 8,192, so a model that thinks
 * without end stops and the person can let it go on. None for a closed
 * model, whose company sets its own limit and whose newer models refuse
 * `max_tokens`.
 * @param {ModelInfo | undefined} m
 * @returns {number | null}
 */
export function stepCap(m) {
  if (m && m.upstream) return null;
  if (m && m.context && m.context > 0) return Math.max(256, Math.min(STEP_TOKENS, Math.floor(m.context / 4)));
  return STEP_TOKENS;
}

/**
 * The warning under the message box when the chat gives a small model
 * tools: below 8 billion parameters, models often call them wrongly.
 * @param {ModelInfo | undefined} m
 */
export function toolsWarning(m) {
  if (!m || m.upstream) return "";
  const size = sizeOf(m.id);
  if (size === null || size >= 8) return "";
  return tr("This model is small for tools: it can call them wrongly, or not at all. A larger model does better.");
}

/**
 * A model's name without the file part some IDs carry after "@".
 * @param {unknown} id
 */
export function modelName(id) {
  return String(id || "").split("@")[0];
}

/**
 * Whether other providers serve the model, on the 6529 AI network: the
 * API lists it with owned_by "network".
 * @param {Record<string, unknown>} model
 */
export function onNetwork(model) {
  return model.owned_by === "network" || asObject(model.x6529).tier === "network";
}

/**
 * The company whose API serves a closed model added in Settings: the API
 * lists it with owned_by "upstream" and the company in `upstream`. Empty
 * for any other model.
 * @param {Record<string, unknown>} model
 */
export function upstreamOf(model) {
  return model.owned_by === "upstream" && typeof model.upstream === "string" ? model.upstream : "";
}

/**
 * Whether a closed model's company no longer lists it: the API says so in
 * `retired`.
 * @param {Record<string, unknown>} model
 */
export function retiredOf(model) {
  return !!upstreamOf(model) && model.retired === true;
}

/**
 * A chat model's name in the list, with what sets it apart. A closed
 * model shows its name at the company and the company's name, such as
 * "gpt-4o (OpenAI)", so the person sees where the chat goes.
 * @param {ModelInfo} m
 */
export function modelLabel(m) {
  if (m.upstream) {
    const name = m.id.slice(m.id.indexOf("/") + 1);
    if (m.retired) return tr`${name} (no longer offered by ${m.upstream})`;
    return `${name} (${[m.upstream, m.vision ? tr("reads images") : ""].filter(Boolean).join(", ")})`;
  }
  const notes = [m.vision ? tr("reads images") : "", m.tools ? tr("uses tools") : "", m.network ? NETWORK_MARK : ""].filter(Boolean);
  return modelName(m.id) + (notes.length ? ` (${notes.join(", ")})` : "");
}

/** What marks a model another computer serves, in the model lists. */
export const NETWORK_MARK = tr("on another computer");

/**
 * The line under Chat's message box while a model another computer serves
 * is picked: what that provider can do with the chat. The README's privacy
 * note says the same.
 */
export const NETWORK_NOTE = tr("Another computer on the 6529 AI network serves this model. Its provider reads every prompt you send it, and nothing checks its reply.");

/**
 * Whether a model from the list takes requests now. The service lists its
 * models in every state, so a model whose engine fails or still gets
 * ready stays out of the pickers; a list with no state at all, from
 * another server, counts as ready.
 * @param {Record<string, unknown>} model
 */
export function usable(model) {
  return model.state === undefined || model.state === null || model.state === "ready";
}
