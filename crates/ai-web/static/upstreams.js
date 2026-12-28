// @ts-check
// Settings › Models from other companies: add OpenAI, Anthropic, Google or
// another OpenAI-compatible API with your own key, choose which of its
// models Chat shows, check the key again, and remove the company. The key
// goes to the service once and the page never shows it again.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import { loadModels } from "./key.js";
import { btn, el, flash, icon } from "./page.js";
import { card, errorRow, field, howBox, mark, pressed, setrow } from "./ui.js";
import { KIND_LABELS, ROUTE_DETAIL, addBody, chosenWords, filterAvailable, keyMark, newModelsWords, retiredMark, retiredWords, upstreamTerms } from "./upstream-words.js";

/**
 * @typedef {import("./api-types").UpstreamsReply} UpstreamsReply
 * @typedef {import("./api-types").UpstreamView} UpstreamView
 * @typedef {import("./api-types").UpstreamModelsReply} UpstreamModelsReply
 * @typedef {import("./api-types").AvailableModel} AvailableModel
 * @typedef {import("./api-types").UpstreamKind} UpstreamKind
 */

/** The card's place in Settings, kept across Settings' redraws. */
const root = el("div", {});

const held = {
  /** @type {UpstreamsReply | null} */
  reply: null,
  /** @type {unknown} */
  error: null,
  /** The company whose list is open for choosing, and its models. @type {{ id: string, available: AvailableModel[] } | null} */
  choosing: null,
  /** The company whose removal waits for a yes. @type {string | null} */
  removing: null,
  /** @type {UpstreamKind} */
  kind: "openai",
};

/** @param {string} id */
const path = (id) => `/ai/v1/upstreams/${encodeURIComponent(id)}`;

/** The card, for Settings to place. It draws itself. */
export function upstreamsBox() {
  return root;
}

/** Reads the added companies again and draws the card. */
export async function refreshUpstreams() {
  try {
    held.reply = await callJson("/ai/v1/upstreams");
    held.error = null;
  } catch (err) {
    held.error = err;
  }
  draw();
}

/**
 * Chat's model list changed on the service: read it again.
 * @param {string} [said]
 */
function changed(said) {
  loadModels();
  if (said) flash(said);
}

function draw() {
  const r = held.reply;
  if (!r) {
    root.replaceChildren(card(tr("Models from other companies"), held.error ? errorRow(held.error) : el("p", { className: "cap", textContent: tr("Reading the list.") })));
    return;
  }
  const rows = r.data.flatMap((v) => companyRows(v));
  root.replaceChildren(card(tr("Models from other companies"),
    el("p", { className: "small mt8", textContent: tr("Chat with OpenAI's, Anthropic's or Google's models, or another OpenAI-compatible API's, on your own API key.") }),
    ...rows,
    addForm(r),
    held.error ? errorRow(held.error) : null));
}

/**
 * One added company: its key's state, its chosen models and its actions.
 * @param {UpstreamView} v
 */
function companyRows(v) {
  const k = keyMark(v);
  const said = el("div", { "aria-live": "polite" });
  const choose = btn(tr("Choose models"), "btn-sm btn-ghost", null);
  choose.addEventListener("click", () => pressed(choose, async () => {
    said.replaceChildren();
    try {
      /** @type {UpstreamModelsReply} */
      const got = await callJson(`${path(v.id)}/available`);
      held.choosing = { id: v.id, available: got.available };
      await refreshUpstreams();
    } catch (err) {
      await refreshUpstreams();
      showError(v.id, err);
    }
  }));
  const remove = btn(tr("Remove"), "btn-sm btn-quiet", () => { held.removing = v.id; draw(); });
  const how = howBox(tr`Base URL ${v.baseUrl}. Its model IDs in the API start with ${v.id}/. The key is in keys/upstream-${v.id}.key in the data folder, and the page never shows it again.`, tr("Details"));
  const words = [chosenWords(v), retiredWords(v), k.words].filter(Boolean).join(" ");
  const fresh = newModelsWords(v);
  return [
    el("div", { dataset: { upstream: v.id } },
      setrow(v.name, words, [mark(k.tone, k.word)], how),
      fresh ? el("p", { className: "small mt4", textContent: fresh }) : null,
      el("div", { className: "btns mt8" }, choose, remove),
      said),
    held.removing === v.id ? confirmRemove(v) : null,
    held.choosing && held.choosing.id === v.id ? chooser(v, held.choosing.available) : null,
  ].filter((x) => x !== null);
}

/**
 * An error under a company's row.
 * @param {string} id
 * @param {unknown} err
 */
function showError(id, err) {
  const row = root.querySelector(`[data-upstream="${CSS.escape(id)}"] [aria-live]`);
  if (row) row.replaceChildren(errorRow(err));
}

/**
 * Asks before a company goes, the safe choice first.
 * @param {UpstreamView} v
 */
function confirmRemove(v) {
  const keep = btn(tr`Keep ${v.name}`, "btn-sm btn-primary", () => { held.removing = null; draw(); });
  const go = btn(tr("Remove"), "btn-sm btn-ghost", null);
  go.addEventListener("click", () => pressed(go, async () => {
    try {
      await callJson(path(v.id), "DELETE");
      held.removing = null;
      if (held.choosing && held.choosing.id === v.id) held.choosing = null;
      changed(tr`${v.name} is removed, with its key.`);
    } catch (err) {
      held.error = err;
    }
    await refreshUpstreams();
  }));
  const box = el("div", { className: "card tight bad-card mt12", role: "alertdialog", "aria-label": tr`Remove ${v.name}?` },
    el("b", { className: "bad", textContent: tr`Remove ${v.name}?` }),
    el("p", { className: "small mt4", textContent: tr`Its models leave Chat at once, and the service deletes its key from this computer. The key still works at ${v.name} until you revoke it there.` }),
    el("div", { className: "btns mt12" }, keep, go));
  queueMicrotask(() => keep.focus({ preventScroll: true }));
  return box;
}

/**
 * The company's list as checkboxes, with a filter when it is long.
 * @param {UpstreamView} v
 * @param {AvailableModel[]} available
 */
function chooser(v, available) {
  const list = el("div", { className: "ai-picklist mt8" });
  /** The names ticked, kept while the filter hides some. */
  const ticked = new Set(available.filter((m) => m.chosen).map((m) => m.name));
  const drawList = (/** @type {string} */ text) => {
    const shown = filterAvailable(available, text);
    list.replaceChildren(...(shown.length ? shown.map((m, i) => {
      const id = `upstream-pick-${i}`;
      const box = el("input", { id, type: "checkbox", value: m.name, checked: ticked.has(m.name) });
      box.addEventListener("change", () => { if (box.checked) ticked.add(m.name); else ticked.delete(m.name); });
      return el("label", { className: "ai-check", htmlFor: id }, box,
        el("span", { className: "mono", textContent: m.name }),
        m.newModel ? mark("wait", tr("New")) : null,
        m.retired ? mark("bad", retiredMark(v.name)) : null,
        m.vision ? el("span", { className: "cap", textContent: tr("reads images") }) : null);
    }) : [el("p", { className: "cap", textContent: available.length ? tr("No model's name holds that.") : tr`${v.name}'s list is empty.` })]));
  };
  const filter = el("input", { id: "upstream-filter", type: "search", autocomplete: "off", spellcheck: false, placeholder: tr("Part of a name") });
  filter.addEventListener("input", () => drawList(filter.value));
  drawList("");
  const said = el("div", { "aria-live": "polite" });
  const save = btn(tr("Show these in Chat"), "btn-sm btn-primary", null);
  save.addEventListener("click", () => pressed(save, async () => {
    said.replaceChildren();
    try {
      /** @type {UpstreamView} */
      const after = await callJson(`${path(v.id)}/models`, "POST", { models: [...ticked] });
      held.choosing = null;
      changed(after.models.length ? tr`Chat shows ${after.models.length} of ${v.name}'s models.` : tr`Chat shows none of ${v.name}'s models.`);
      await refreshUpstreams();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  const cancel = btn(tr("Cancel"), "btn-sm btn-ghost", () => { held.choosing = null; draw(); });
  return el("div", { className: "card tight mt12", role: "group", "aria-label": tr`${v.name}'s models` },
    el("b", { textContent: tr`${v.name}'s models` }),
    el("p", { className: "cap mt4", textContent: tr`${available.filter((m) => !m.retired).length} in ${v.name}'s list. Tick the ones Chat shows.` }),
    available.length > 10 ? field(tr("Filter"), filter, null) : null,
    list,
    el("div", { className: "btns mt12" }, save, cancel),
    said);
}

/**
 * The form that adds a company: which one, its key, and for another API
 * its name and base URL. What the key means is said above the button.
 * @param {UpstreamsReply} r
 */
function addForm(r) {
  const kinds = r.kinds.filter((k) => !k.added);
  if (!kinds.some((k) => k.kind === held.kind)) held.kind = kinds.length ? kinds[0].kind : "openai-compatible";
  const kind = el("select", { id: "upstream-kind", className: "input ai-select" },
    ...kinds.map((k) => el("option", { value: k.kind, textContent: KIND_LABELS[k.kind], selected: k.kind === held.kind })));
  const name = el("input", { id: "upstream-name", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("Such as Groq") });
  const base = el("input", { id: "upstream-base", type: "url", autocomplete: "off", spellcheck: false, placeholder: tr("The address the company gives, often ending in /v1") });
  const key = el("input", { id: "upstream-key", type: "password", autocomplete: "off", spellcheck: false, placeholder: tr("Paste the API key") });
  const other = el("div", { className: "ai-form" }, field(tr("Name"), name, tr("How Chat names it.")), field(tr("Base URL"), base, tr("The address before /chat/completions.")));
  const terms = el("div", { className: "mt8" });
  const said = el("div", { "aria-live": "polite" });
  const drawTerms = () => {
    const k = r.kinds.find((x) => x.kind === held.kind);
    const company = held.kind === "openai-compatible" ? (name.value.trim() || tr("that company")) : KIND_LABELS[held.kind];
    const url = held.kind === "openai-compatible" ? base.value.trim() : (k && k.baseUrl) || "";
    terms.replaceChildren(...upstreamTerms(company, url).map((t) => el("p", { className: "small", textContent: t })));
  };
  const sync = () => {
    held.kind = /** @type {UpstreamKind} */ (kind.value);
    other.hidden = held.kind !== "openai-compatible";
    drawTerms();
  };
  kind.addEventListener("change", sync);
  name.addEventListener("input", drawTerms);
  base.addEventListener("input", drawTerms);
  sync();
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("key", ""), el("span", { textContent: tr("Check and save the key") }));
  const form = el("form", { className: "ai-form mt20" },
    el("b", { textContent: tr("Add a company's API") }),
    field(tr("Company"), kind, null),
    other,
    field(tr("API key"), key, tr("Checked with one request for the company's model list, then kept. The page never shows it again.")),
    terms,
    howBox(ROUTE_DETAIL, tr("Where requests go")),
    el("div", { className: "btns" }, go),
    said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const b = addBody(held.kind, { key: key.value, name: name.value, baseUrl: base.value });
    if (!b.body) {
      said.replaceChildren(errorRow(null, b.problem));
      return;
    }
    const body = b.body;
    pressed(go, async () => {
      said.replaceChildren(el("p", { className: "cap", textContent: tr("Checking the key...") }));
      try {
        /** @type {UpstreamModelsReply} */
        const added = await callJson("/ai/v1/upstreams", "POST", body);
        key.value = "";
        held.choosing = { id: added.upstream.id, available: added.available };
        flash(tr`${added.upstream.name} took the key. Choose which of its models Chat shows.`);
        await refreshUpstreams();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return form;
}
