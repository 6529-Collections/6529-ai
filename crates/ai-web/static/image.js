// @ts-check
// Image: a picture from a description, drawn by the server's image model,
// with a LoRA of the owner's when one is picked (loras.js). A model that
// draws from a seed alone, such as a pytorch model, gets a seed and steps
// in place of the description and size.

import { tr } from "./language.js";
import { ApiError, api, errorText, isAbort } from "./api.js";
import { sendImageToChat } from "./chat.js";
import { fillSelect, findModel, modelsOf } from "./key.js";
import { captionText, imageRequest, seedCaption, seedOf, seedRequest } from "./lora-words.js";
import { chosenLora, startLoras } from "./loras.js";
import { asObject, modelName } from "./models.js";
import { $, canCall, el, events, icon } from "./page.js";

/** @type {AbortController | null} */
let imageController = null;

/** @param {string} b64 */
function base64Type(b64) {
  if (b64.startsWith("/9j/")) return "image/jpeg";
  if (b64.startsWith("UklGR")) return "image/webp";
  return "image/png";
}

/**
 * @param {string} b64
 * @param {string} type
 */
function base64ToBlob(b64, type) {
  const bytes = atob(b64);
  const out = new Uint8Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) out[i] = bytes.charCodeAt(i);
  return new Blob([out], { type });
}

/** @param {string} text */
function say(text, bad = false) {
  const status = $("#image-status", HTMLElement);
  status.replaceChildren();
  if (bad) status.append(icon("alert", "g bad"));
  status.append(el("span", { textContent: text }));
  status.classList.toggle("bad", bad);
}

/** Whether the chosen model draws from a seed alone. */
function seedOnly() {
  const m = findModel($("#image-model", HTMLSelectElement).value);
  return Boolean(m && m.noPrompt);
}

/** The fields the chosen model reads: a description and size, or a seed and steps. */
function drawFields() {
  const seed = seedOnly();
  $("#image-prompt-field", HTMLElement).hidden = seed;
  $("#image-size-field", HTMLElement).hidden = seed;
  $("#image-seed-field", HTMLElement).hidden = !seed;
  $("#image-steps-field", HTMLElement).hidden = !seed;
}

/**
 * The request, its caption's words and the image's alt text, or null when
 * a field needs the person first.
 * @param {string} model
 */
function requestFor(model) {
  if (seedOnly()) {
    const seedBox = $("#image-seed", HTMLInputElement);
    const seed = seedOf(seedBox.value);
    const steps = Number($("#image-steps", HTMLInputElement).value) || 50;
    if (seed === null) {
      say(tr("A seed is a whole number, or empty for a random one."), true);
      seedBox.focus();
      return null;
    }
    const caption = (/** @type {number} */ seconds) => seedCaption({ seed, steps, model: modelName(model), seconds });
    return { body: seedRequest({ model, seed, steps }), caption, alt: tr`Seed ${seed}` };
  }
  const promptBox = $("#image-prompt", HTMLTextAreaElement);
  const prompt = promptBox.value.trim();
  if (!prompt) {
    promptBox.focus();
    return null;
  }
  const size = $("#image-size", HTMLSelectElement).value;
  const lora = chosenLora();
  const body = imageRequest({ model, prompt, size }, lora ? lora.id : "", lora ? lora.strength : 1);
  const caption = (/** @type {number} */ seconds) =>
    captionText({ prompt, size, model: modelName(model), seconds, lora: lora ? lora.name : null, strength: lora ? lora.strength : 1 });
  return { body, caption, alt: prompt };
}

/** @param {SubmitEvent} event */
async function makeImage(event) {
  event.preventDefault();
  if (imageController) return;
  const model = $("#image-model", HTMLSelectElement).value;
  say("");
  if (!model) {
    say(canCall() ? tr("This server has no image model.") : tr("Sign in first: run 6529-ai-cli open on this computer."));
    return;
  }
  const request = requestFor(model);
  if (!request) return;
  imageController = new AbortController();
  $("#image-go", HTMLButtonElement).disabled = true;
  $("#image-cancel", HTMLButtonElement).hidden = false;
  const started = Date.now();
  const tick = () => say(tr`Making the image, ${Math.round((Date.now() - started) / 1000)} s`);
  tick();
  const timer = setInterval(tick, 1000);
  try {
    const response = await api("/v1/images/generations", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(request.body),
      signal: imageController.signal,
    });
    const body = asObject(await response.json());
    const first = asObject(Array.isArray(body.data) ? body.data[0] : null);
    const b64 = first.b64_json;
    if (typeof b64 !== "string" || !/^[A-Za-z0-9+/=\s]+$/.test(b64)) throw new ApiError(0, tr("The API sent no image back."));
    const seconds = Math.round((Date.now() - started) / 1000);
    addImageResult(b64.replace(/\s/g, ""), request.alt, request.caption(seconds));
    say("");
  } catch (err) {
    say(errorText(err, tr("The API's answer could not be read as an image.")), !isAbort(err));
  } finally {
    clearInterval(timer);
    imageController = null;
    $("#image-go", HTMLButtonElement).disabled = false;
    $("#image-cancel", HTMLButtonElement).hidden = true;
  }
}

/**
 * @param {string} b64
 * @param {string} prompt
 * @param {string} caption
 */
function addImageResult(b64, prompt, caption) {
  const type = base64Type(b64);
  const src = `data:${type};base64,${b64}`;
  const file = URL.createObjectURL(base64ToBlob(b64, type));
  const ext = type.split("/")[1].replace("jpeg", "jpg");
  const download = el("a", { className: "btn btn-sm btn-ghost", href: file, download: `6529-ai-${Date.now()}.${ext}` }, icon("down", ""), el("span", { textContent: tr("Download") }));
  const toChat = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("chat", ""), el("span", { textContent: tr("Send to chat") }));
  toChat.addEventListener("click", () => sendImageToChat(src));
  const card = el("figure", { className: "card ai-imagecard" }, el("img", { src, alt: prompt }), el("p", { className: "cap", textContent: caption }), el("div", { className: "btns" }, download, toChat));
  $("#image-results", HTMLElement).prepend(card);
}

export function startImage() {
  $("#image-form", HTMLFormElement).addEventListener("submit", makeImage);
  $("#image-cancel", HTMLButtonElement).addEventListener("click", () => { if (imageController) imageController.abort(); });
  $("#image-prompt", HTMLTextAreaElement).addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) $("#image-form", HTMLFormElement).requestSubmit();
  });
  events.addEventListener("models", () => {
    fillSelect($("#image-model", HTMLSelectElement), modelsOf("image"));
    drawFields();
  });
  $("#image-model", HTMLSelectElement).addEventListener("change", drawFields);
  startLoras();
}
