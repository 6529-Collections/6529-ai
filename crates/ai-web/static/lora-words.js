// @ts-check
// The Image screen's words for LoRAs, and the choices behind them: which
// LoRAs the picker lists for a model, the strength's text, what a file
// must be before it is sent, and the request that applies one. No DOM
// here, so the tests run them in Node.

import { tr } from "./language.js";
import { formatBytes } from "./format.js";

/**
 * @typedef {import("./api-types").LorasReply} LorasReply
 * @typedef {import("./api-types").LoraView} LoraView
 * @typedef {import("./api-types").FamilyView} FamilyView
 */

/** The picker's first choice, which applies no LoRA. */
export const NO_LORA = tr("None");

/** The family choice that reads the family from the file. */
export const FROM_FILE = tr("Read it from the file");

/** The family choice for a LoRA whose family nobody knows. */
export const NOT_SURE = tr("Not sure");

/** The card's sentence under its title. */
export const CARD_WORDS = tr("A LoRA changes an image model's style or subject. Add a .safetensors file made for the model's family.");

/** The card's How?, 35 words at most. */
export const CARD_HOW = tr("A LoRA is data: the engine reads its numbers and runs nothing in it, so only .safetensors files are taken. They stay in loras/ in the data folder, and the network never gets them.");

/** Under the picker for a model on the network or another company's API. */
export const NOT_HERE = tr("LoRAs apply to the image models this computer serves.");

/**
 * A family's name, or "Family unknown".
 * @param {FamilyView[]} families
 * @param {string | null} id
 */
export function familyName(families, id) {
  if (!id) return tr("Family unknown");
  const f = families.find((x) => x.id === id);
  return f ? f.name : id;
}

/**
 * What the picker shows for `model`: whether LoRAs apply to it here, the
 * LoRAs it lists, and the line under it, if any. A model whose family is
 * known lists the LoRAs of that family and those whose family is
 * unknown; a model whose family is unknown lists them all, with a warning.
 * @param {LorasReply} reply
 * @param {string} model
 * @returns {{ here: boolean, shown: LoraView[], note: string | null }}
 */
export function pickerChoice(reply, model) {
  const m = reply.models.find((x) => x.id === model);
  if (!m) return { here: false, shown: [], note: NOT_HERE };
  if (!m.family) {
    const note = reply.loras.length
      ? tr("This model's family is unknown, so every LoRA is listed. One made for another family can spoil the image.")
      : tr("No LoRA yet. Add one under Your LoRAs.");
    return { here: true, shown: reply.loras, note };
  }
  const shown = reply.loras.filter((l) => l.family === m.family || !l.family);
  const name = familyName(reply.families, m.family);
  return { here: true, shown, note: shown.length ? null : tr`No LoRA for ${name} yet. Add one under Your LoRAs.` };
}

/**
 * A choice in the picker: the LoRA's name, and its family when the model
 * doesn't decide it.
 * @param {LoraView} l
 */
export function optionText(l) {
  return l.family ? `${l.name}, ${l.familyName || l.family}` : tr`${l.name}, family unknown`;
}

/**
 * The line under the picker once a LoRA is chosen, when it needs one.
 * @param {LoraView | null} l
 */
export function pickedNote(l) {
  if (!l || l.family) return null;
  return tr("This LoRA's family is unknown. Made for another family, it can spoil the image. Change sets it.");
}

/**
 * The strength as the slider shows it: two decimals.
 * @param {number} value
 */
export function strengthText(value) {
  if (!Number.isFinite(value)) return "1.00";
  return value.toFixed(2);
}

/**
 * The request the Image screen sends: OpenAI's, with `x6529.lora` when a
 * LoRA is picked.
 * @param {{ model: string, prompt: string, size: string }} r
 * @param {string} lora The LoRA's ID, or "" for none.
 * @param {number} strength
 */
export function imageRequest(r, lora, strength) {
  /** @type {Record<string, unknown>} */
  const body = { model: r.model, prompt: r.prompt, size: r.size, n: 1, response_format: "b64_json" };
  if (lora) body.x6529 = { lora: [{ id: lora, strength: Number(strengthText(strength)) }] };
  return body;
}

/**
 * The request for a model that draws from a seed alone: its seed and
 * steps, and no prompt or size, which it doesn't read.
 * @param {{ model: string, seed: number, steps: number }} r
 */
export function seedRequest(r) {
  return { model: r.model, seed: r.seed, steps: r.steps, n: 1, response_format: "b64_json" };
}

/**
 * A seed for a request that names none: a whole number below 2^32.
 * @param {string} text what the seed box holds
 * @param {() => number} random Math.random, or a test's
 * @returns {number | null} null for text that is no seed
 */
export function seedOf(text, random = Math.random) {
  const t = text.trim();
  if (!t) return Math.floor(random() * 2 ** 32);
  return /^\d{1,15}$/.test(t) ? Number(t) : null;
}

/**
 * The caption of an image drawn from a seed: its seed, steps, model and
 * time, so the same image can be made again.
 * @param {{ seed: number, steps: number, model: string, seconds: number }} c
 */
export function seedCaption(c) {
  return tr`Seed ${c.seed}, ${c.steps} steps (${c.model}, ${c.seconds} s)`;
}

/**
 * The image's caption: the prompt, then its size, model, LoRA and time.
 * @param {{ prompt: string, size: string, model: string, seconds: number, lora: string | null, strength: number }} c
 */
export function captionText(c) {
  const lora = c.lora ? tr`, ${c.lora} at ${strengthText(c.strength)}` : "";
  return `${c.prompt} (${c.size.replace("x", " x ")}, ${c.model}${lora}, ${c.seconds} s)`;
}

/**
 * Why a file can't be sent as a LoRA, or null when it can.
 * @param {{ name: string, size: number }} file
 * @param {number} maxBytes
 */
export function fileProblem(file, maxBytes) {
  if (!/\.safetensors$/i.test(file.name)) {
    return tr("Pick a .safetensors file. Other formats, such as .ckpt and .pt, can run code as they load, so 6529 AI refuses them.");
  }
  if (file.size === 0) return tr("That file is empty.");
  if (file.size > maxBytes) return tr`That file has ${formatBytes(file.size)}. A LoRA can have at most ${formatBytes(maxBytes)}.`;
  return null;
}

/**
 * The name a file suggests: its name without .safetensors, at most 80
 * characters.
 * @param {string} fileName
 */
export function nameFromFile(fileName) {
  return fileName.replace(/\.safetensors$/i, "").trim().slice(0, 80);
}

/**
 * The address that adds a LoRA, with its name and family. An empty
 * family has the service read it from the file.
 * @param {string} name
 * @param {string} family A family's ID, "unknown", or "".
 */
export function uploadPath(name, family) {
  const q = new URLSearchParams();
  if (name.trim()) q.set("name", name.trim());
  if (family) q.set("family", family);
  const s = q.toString();
  return s ? `/ai/v1/loras?${s}` : "/ai/v1/loras";
}

/**
 * What the page says once a LoRA is added.
 * @param {LoraView} l
 */
export function addedWords(l) {
  if (!l.family) return tr`${l.name} is added. Its file doesn't say which family it is for; set it with Change.`;
  return l.familyFromFile ? tr`${l.name} is added, for ${l.familyName}, as its file says.` : tr`${l.name} is added, for ${l.familyName}.`;
}

/**
 * A LoRA's row in Your LoRAs: its family and size.
 * @param {LoraView} l
 */
export function rowWords(l) {
  return `${l.family ? l.familyName : tr("Family unknown")}, ${formatBytes(l.bytes)}`;
}

/**
 * The question before a LoRA is deleted.
 * @param {LoraView} l
 */
export function deleteWords(l) {
  return tr`Delete ${l.name}? Its file goes from this computer. Images made with it stay.`;
}
