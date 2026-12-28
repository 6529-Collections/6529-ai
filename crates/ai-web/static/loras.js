// @ts-check
// LoRAs on the Image screen: the picker and the strength slider in the
// form, and the card Your LoRAs, which adds, renames and deletes them.
// They need the page signed in: the list is the owner's.

import { tr } from "./language.js";
import { api, callJson } from "./api.js";
import { formatBytes } from "./format.js";
import { findModel } from "./key.js";
import { $, btn, el, events, flash, icon, state } from "./page.js";
import { errorRow, field, howBox, pressed, setrow } from "./ui.js";
import {
  CARD_HOW, CARD_WORDS, FROM_FILE, NOT_SURE, NO_LORA, addedWords, deleteWords, fileProblem,
  nameFromFile, optionText, pickedNote, pickerChoice, rowWords, strengthText, uploadPath,
} from "./lora-words.js";

/**
 * @typedef {import("./api-types").LorasReply} LorasReply
 * @typedef {import("./api-types").LoraView} LoraView
 */

const held = {
  /** @type {LorasReply | null} */
  reply: null,
  /** @type {unknown} */
  error: null,
  /** The LoRA whose rename is open. @type {string | null} */
  changing: null,
  /** The LoRA whose delete waits for a yes. @type {string | null} */
  deleting: null,
};

/** @param {string} id */
const path = (id) => `/ai/v1/loras/${encodeURIComponent(id)}`;

/**
 * Whether the person is busy in the card: a file picked, or the focus in
 * it. A redraw would lose what they typed.
 */
function cardBusy() {
  const root = $("#image-loras", HTMLElement);
  const file = root.querySelector("#lora-file");
  return (file instanceof HTMLInputElement && !!file.files && file.files.length > 0) || root.contains(document.activeElement);
}

/**
 * Reads the LoRAs again, and draws the picker and the card. After a
 * change elsewhere on the page, `quiet` leaves a card the person is busy
 * in as it is.
 */
export async function refreshLoras(quiet = false) {
  if (!state.session.authenticated) {
    held.reply = null;
    held.error = null;
  } else {
    try {
      held.reply = await callJson("/ai/v1/loras");
      held.error = null;
    } catch (err) {
      held.reply = null;
      held.error = err;
    }
  }
  drawPicker();
  if (!(quiet && cardBusy())) drawCard();
}

/**
 * The LoRA the form applies, with its name and strength, or null.
 * @returns {{ id: string, name: string, strength: number } | null}
 */
export function chosenLora() {
  const field = $("#image-lora-field", HTMLElement);
  const id = $("#image-lora", HTMLSelectElement).value;
  if (field.hidden || !id || !held.reply) return null;
  const l = held.reply.loras.find((x) => x.id === id);
  return l ? { id, name: l.name, strength: Number($("#image-strength", HTMLInputElement).value) } : null;
}

/** The picker and the slider, for the model the form has chosen. */
function drawPicker() {
  const fieldBox = $("#image-lora-field", HTMLElement);
  const select = $("#image-lora", HTMLSelectElement);
  const note = $("#image-lora-note", HTMLElement);
  const r = held.reply;
  const model = findModel($("#image-model", HTMLSelectElement).value);
  // A model that draws from a seed alone takes no LoRA.
  if (!r || (model && model.noPrompt)) {
    fieldBox.hidden = true;
    drawStrength();
    return;
  }
  const choice = pickerChoice(r, $("#image-model", HTMLSelectElement).value);
  fieldBox.hidden = false;
  const previous = select.value;
  select.replaceChildren(el("option", { value: "", textContent: NO_LORA }),
    ...choice.shown.map((l) => el("option", { value: l.id, textContent: optionText(l), title: l.id })));
  select.disabled = !choice.here || !choice.shown.length;
  if (choice.shown.some((l) => l.id === previous)) select.value = previous;
  const picked = choice.shown.find((l) => l.id === select.value) || null;
  const words = pickedNote(picked) || choice.note;
  note.textContent = words || "";
  note.hidden = !words;
  drawStrength();
}

/** The slider shows while a LoRA is chosen, with its value beside it. */
function drawStrength() {
  const box = $("#image-strength-field", HTMLElement);
  const slider = $("#image-strength", HTMLInputElement);
  box.hidden = !chosenLora();
  $("#image-strength-value", HTMLElement).textContent = strengthText(Number(slider.value));
}

/** The card Your LoRAs, under the form, while signed in. */
function drawCard() {
  const root = $("#image-loras", HTMLElement);
  const r = held.reply;
  if (!r && !held.error) {
    root.hidden = true;
    root.replaceChildren();
    return;
  }
  root.hidden = false;
  if (!r) {
    root.replaceChildren(el("span", { className: "label", textContent: tr("Your LoRAs") }), errorRow(held.error));
    return;
  }
  const rows = r.loras.flatMap((l) => loraRows(l, r));
  root.replaceChildren(
    el("span", { className: "label", textContent: tr("Your LoRAs") }),
    el("p", { className: "small mt8", textContent: CARD_WORDS }),
    howBox(CARD_HOW, tr("What a LoRA can do")),
    ...(rows.length ? rows : [el("p", { className: "cap mt8", textContent: tr("No LoRA yet.") })]),
    addForm(r));
}

/**
 * One LoRA: its name, family and size, and its actions.
 * @param {LoraView} l
 * @param {LorasReply} r
 */
function loraRows(l, r) {
  const change = btn(tr("Change"), "btn-sm btn-ghost", () => { held.changing = l.id; held.deleting = null; drawCard(); });
  const remove = btn(tr("Delete"), "btn-sm btn-quiet", () => { held.deleting = l.id; held.changing = null; drawCard(); });
  return [
    el("div", { dataset: { lora: l.id } },
      setrow(l.name, rowWords(l), el("div", { className: "btns" }, change, remove))),
    held.changing === l.id ? changeForm(l, r) : null,
    held.deleting === l.id ? confirmDelete(l) : null,
  ].filter((x) => x !== null);
}

/**
 * A family picker: each family, and Not sure; with `fromFile`, Read it
 * from the file first.
 * @param {string} id
 * @param {LorasReply} r
 * @param {string | null} current
 * @param {boolean} fromFile
 */
function familySelect(id, r, current, fromFile) {
  return el("select", { id, className: "input ai-select" },
    fromFile ? el("option", { value: "", textContent: FROM_FILE }) : null,
    ...r.families.map((f) => el("option", { value: f.id, textContent: f.name, selected: f.id === current })),
    el("option", { value: "unknown", textContent: NOT_SURE, selected: !fromFile && !current }));
}

/**
 * Renames a LoRA or changes its family.
 * @param {LoraView} l
 * @param {LorasReply} r
 */
function changeForm(l, r) {
  const name = el("input", { id: "lora-rename", type: "text", autocomplete: "off", spellcheck: false, value: l.name, maxLength: 80 });
  const family = familySelect("lora-refamily", r, l.family, false);
  const said = el("div", { "aria-live": "polite" });
  const save = el("button", { type: "submit", className: "btn btn-sm btn-primary" }, el("span", { textContent: tr("Save") }));
  const cancel = btn(tr("Cancel"), "btn-sm btn-ghost", () => { held.changing = null; drawCard(); });
  const form = el("form", { className: "card tight ai-form mt12", "aria-label": tr`Change ${l.name}` },
    field(tr("Name"), name, null),
    field(tr("Family"), family, tr("The base model it was trained on. The picker lists it for that family's models.")),
    el("div", { className: "btns" }, save, cancel),
    said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(save, async () => {
      try {
        await callJson(path(l.id), "POST", { name: name.value, family: family.value === "unknown" ? null : family.value });
        held.changing = null;
        await refreshLoras();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  queueMicrotask(() => name.focus({ preventScroll: true }));
  return form;
}

/**
 * Asks before a LoRA goes, the safe choice first.
 * @param {LoraView} l
 */
function confirmDelete(l) {
  const keep = btn(tr("Keep it"), "btn-sm btn-primary", () => { held.deleting = null; drawCard(); });
  const go = btn(tr("Delete"), "btn-sm btn-ghost", null);
  const said = el("div", { "aria-live": "polite" });
  go.addEventListener("click", () => pressed(go, async () => {
    try {
      await callJson(path(l.id), "DELETE");
      held.deleting = null;
      flash(tr`${l.name} is deleted.`);
      await refreshLoras();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  queueMicrotask(() => keep.focus({ preventScroll: true }));
  return el("div", { className: "card tight bad-card mt12", role: "alertdialog", "aria-label": tr`Delete ${l.name}?` },
    el("p", { className: "small", textContent: deleteWords(l) }),
    el("div", { className: "btns mt12" }, keep, go),
    said);
}

/**
 * The form that adds a LoRA: the file, its name and its family.
 * @param {LorasReply} r
 */
function addForm(r) {
  const file = el("input", { id: "lora-file", type: "file", accept: ".safetensors" });
  const name = el("input", { id: "lora-name", type: "text", autocomplete: "off", spellcheck: false, maxLength: 80, placeholder: tr("Such as Watercolor") });
  const family = familySelect("lora-family", r, null, true);
  const said = el("div", { "aria-live": "polite" });
  file.addEventListener("change", () => {
    said.replaceChildren();
    const f = file.files && file.files[0];
    if (!f) return;
    if (!name.value.trim()) name.value = nameFromFile(f.name);
    const problem = fileProblem(f, r.maxBytes);
    if (problem) said.replaceChildren(errorRow(null, problem));
  });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Add the LoRA") }));
  const form = el("form", { className: "ai-form mt20" },
    el("b", { textContent: tr("Add a LoRA") }),
    field(tr("File"), file, tr`A .safetensors file of at most ${formatBytes(r.maxBytes)}.`),
    field(tr("Name"), name, tr("How the picker names it.")),
    field(tr("Family"), family, tr("Most files say which base model they were made for.")),
    el("div", { className: "btns" }, go),
    said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const f = file.files && file.files[0];
    if (!f) {
      said.replaceChildren(errorRow(null, tr("Pick the LoRA's file.")));
      return;
    }
    const problem = fileProblem(f, r.maxBytes);
    if (problem) {
      said.replaceChildren(errorRow(null, problem));
      return;
    }
    pressed(go, async () => {
      said.replaceChildren(el("p", { className: "cap", textContent: tr("Sending the file and checking it...") }));
      try {
        const response = await api(uploadPath(name.value, family.value), {
          method: "POST",
          headers: { "Content-Type": "application/octet-stream" },
          body: f,
        });
        /** @type {LoraView} */
        const added = await response.json();
        flash(addedWords(added));
        await refreshLoras();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return form;
}

export function startLoras() {
  $("#image-model", HTMLSelectElement).addEventListener("change", drawPicker);
  $("#image-lora", HTMLSelectElement).addEventListener("change", drawPicker);
  $("#image-strength", HTMLInputElement).addEventListener("input", drawStrength);
  events.addEventListener("models", () => { refreshLoras(true); });
  events.addEventListener("key", () => { refreshLoras(true); });
}

