// @ts-check
// Tests for LoRAs on the Image screen: which LoRAs the picker lists for a
// model, the strength slider's text, the checks before a file is sent,
// the request that applies one, and the words around them. Node only, no
// packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import {
  CARD_HOW, CARD_WORDS, NOT_HERE, addedWords, captionText, deleteWords, familyName, fileProblem, imageRequest,
  nameFromFile, optionText, pickedNote, pickerChoice, rowWords, seedCaption, seedOf, seedRequest, strengthText, uploadPath,
} from "../static/lora-words.js";
import { takesNoPrompt } from "../static/models.js";

/**
 * @typedef {import("../static/api-types").LorasReply} LorasReply
 * @typedef {import("../static/api-types").LoraView} LoraView
 */

/**
 * @param {Partial<LoraView>} v
 * @returns {LoraView}
 */
function lora(v) {
  return { id: "a".repeat(64), name: "Watercolor", family: "sdxl", familyName: "SDXL", familyFromFile: true, bytes: 11860808, addedAt: 0, ...v };
}

const families = [{ id: "sdxl", name: "SDXL" }, { id: "flux2-klein-4b", name: "FLUX.2 klein 4B" }];

/**
 * @param {LoraView[]} loras
 * @returns {LorasReply}
 */
function reply(loras) {
  return {
    loras,
    families,
    models: [{ id: "sdxl-base-1.0", family: "sdxl" }, { id: "flux2-klein-4b", family: "flux2-klein-4b" }, { id: "mine", family: null }],
    maxBytes: 2 ** 30,
    minStrength: -2,
    maxStrength: 2,
    perRequest: 4,
  };
}

const water = lora({});
const flux = lora({ id: "b".repeat(64), name: "Klein style", family: "flux2-klein-4b", familyName: "FLUX.2 klein 4B" });
const loose = lora({ id: "c".repeat(64), name: "My LoRA", family: null, familyName: null, familyFromFile: false });

test("the picker lists the model's family, and those nobody placed", () => {
  const r = reply([water, flux, loose]);
  const sdxl = pickerChoice(r, "sdxl-base-1.0");
  assert.equal(sdxl.here, true);
  assert.deepEqual(sdxl.shown.map((l) => l.name), ["Watercolor", "My LoRA"]);
  assert.equal(sdxl.note, null);
  assert.deepEqual(pickerChoice(r, "flux2-klein-4b").shown.map((l) => l.name), ["Klein style", "My LoRA"]);
});

test("a model of unknown family lists every LoRA, with a warning", () => {
  const c = pickerChoice(reply([water, flux]), "mine");
  assert.deepEqual(c.shown.map((l) => l.name), ["Watercolor", "Klein style"]);
  assert.match(String(c.note), /family is unknown, so every LoRA is listed\. One made for another family can spoil the image\./);
});

test("no LoRA for the family says which family and where to add one", () => {
  const c = pickerChoice(reply([flux]), "sdxl-base-1.0");
  assert.deepEqual(c.shown, []);
  assert.equal(c.note, "No LoRA for SDXL yet. Add one under Your LoRAs.");
  assert.equal(pickerChoice(reply([]), "mine").note, "No LoRA yet. Add one under Your LoRAs.");
});

test("a model served elsewhere takes no LoRA", () => {
  const c = pickerChoice(reply([water]), "z-image@1a2b3c4d");
  assert.deepEqual(c, { here: false, shown: [], note: NOT_HERE });
  assert.equal(NOT_HERE, "LoRAs apply to the image models this computer serves.");
});

test("each choice names its family, and one of unknown family warns once picked", () => {
  assert.equal(optionText(water), "Watercolor, SDXL");
  assert.equal(optionText(loose), "My LoRA, family unknown");
  assert.equal(pickedNote(water), null);
  assert.equal(pickedNote(null), null);
  assert.match(String(pickedNote(loose)), /family is unknown\. Made for another family, it can spoil the image\. Change sets it\./);
  assert.equal(familyName(families, "flux2-klein-4b"), "FLUX.2 klein 4B");
  assert.equal(familyName(families, null), "Family unknown");
});

test("the slider shows two decimals, and the request carries what it shows", () => {
  assert.equal(strengthText(1), "1.00");
  assert.equal(strengthText(0.8), "0.80");
  assert.equal(strengthText(0.05 * 3), "0.15");
  assert.equal(strengthText(Number.NaN), "1.00");
  const r = { model: "sdxl-base-1.0", prompt: "a lighthouse", size: "1024x1024" };
  assert.deepEqual(imageRequest(r, "", 1), { ...r, n: 1, response_format: "b64_json" });
  const withLora = imageRequest(r, water.id, 0.1 + 0.2);
  assert.deepEqual(withLora.x6529, { lora: [{ id: water.id, strength: 0.3 }] });
  assert.equal(withLora.model, "sdxl-base-1.0", "the model's name stays OpenAI's");
});

test("the caption names the LoRA and its strength", () => {
  const c = { prompt: "a lighthouse", size: "1024x1024", model: "sdxl-base-1.0", seconds: 9 };
  assert.equal(captionText({ ...c, lora: null, strength: 1 }), "a lighthouse (1024 x 1024, sdxl-base-1.0, 9 s)");
  assert.equal(captionText({ ...c, lora: "Watercolor", strength: 0.8 }), "a lighthouse (1024 x 1024, sdxl-base-1.0, Watercolor at 0.80, 9 s)");
});

test("a model that draws from a seed alone gets its seed and steps, and no prompt", () => {
  assert.equal(takesNoPrompt({ id: "tiny", capabilities: ["unconditional"] }), true);
  assert.equal(takesNoPrompt({ id: "sdxl-base-1.0", capabilities: [] }), false);
  assert.equal(takesNoPrompt({ id: "x" }), false);
  assert.deepEqual(seedRequest({ model: "tiny", seed: 7, steps: 50 }),
    { model: "tiny", seed: 7, steps: 50, n: 1, response_format: "b64_json" });
  assert.equal(seedOf(" 42 "), 42);
  assert.equal(seedOf("", () => 0.5), 2 ** 31, "an empty box draws one");
  assert.ok(Number(seedOf("")) < 2 ** 32);
  assert.equal(seedOf("-1"), null);
  assert.equal(seedOf("1.5"), null);
  assert.equal(seedOf("seven"), null);
  assert.equal(seedCaption({ seed: 7, steps: 50, model: "tiny", seconds: 12 }), "Seed 7, 50 steps (tiny, 12 s)");
});

test("only a .safetensors file within the limit is sent", () => {
  const max = 2 ** 30;
  assert.equal(fileProblem({ name: "water.safetensors", size: 11860808 }, max), null);
  assert.equal(fileProblem({ name: "WATER.SAFETENSORS", size: 1 }, max), null);
  for (const name of ["model.ckpt", "lora.pt", "lora.bin", "lora.safetensors.zip", "lora"]) {
    assert.match(String(fileProblem({ name, size: 10 }, max)), /Pick a \.safetensors file\. Other formats, such as \.ckpt and \.pt, can run code as they load, so 6529 AI refuses them\./, name);
  }
  assert.equal(fileProblem({ name: "a.safetensors", size: 0 }, max), "That file is empty.");
  assert.equal(fileProblem({ name: "a.safetensors", size: 1_200_000_000 }, max), "That file has 1.2 GB. A LoRA can have at most 1.1 GB.");
});

test("the name comes from the file, and the address carries name and family", () => {
  assert.equal(nameFromFile("watercolor_v1_sdxl.safetensors"), "watercolor_v1_sdxl");
  assert.equal(nameFromFile(`${"x".repeat(90)}.safetensors`).length, 80);
  assert.equal(uploadPath("Water color", ""), "/ai/v1/loras?name=Water+color");
  assert.equal(uploadPath(" ", "sdxl"), "/ai/v1/loras?family=sdxl");
  assert.equal(uploadPath("été", "unknown"), "/ai/v1/loras?name=%C3%A9t%C3%A9&family=unknown");
  assert.equal(uploadPath("", ""), "/ai/v1/loras");
});

test("the words after an add, in a row, and before a delete", () => {
  assert.equal(addedWords(water), "Watercolor is added, for SDXL, as its file says.");
  assert.equal(addedWords({ ...water, familyFromFile: false }), "Watercolor is added, for SDXL.");
  assert.equal(addedWords(loose), "My LoRA is added. Its file doesn't say which family it is for; set it with Change.");
  assert.equal(rowWords(water), "SDXL, 11.9 MB");
  assert.equal(rowWords(loose), "Family unknown, 11.9 MB");
  assert.equal(deleteWords(water), "Delete Watercolor? Its file goes from this computer. Images made with it stay.");
});

test("the card's words stay within their budgets", () => {
  /** @param {string} s */
  const words = (s) => s.split(/\s+/).filter((w) => /[A-Za-z0-9]/.test(w)).length;
  assert.ok(words(CARD_WORDS) <= 20, CARD_WORDS);
  assert.ok(words(CARD_HOW) <= 35, `${words(CARD_HOW)} words behind How?`);
  assert.match(CARD_HOW, /runs nothing in it/);
  assert.match(CARD_HOW, /network never gets them/);
});
