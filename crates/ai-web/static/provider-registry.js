// @ts-check
// Provider › Models: the models in the registry the config names, how each
// stands on this computer, whether this install can run it and whether it
// fits, what its license's territories mean here, and a fetch, a serve and
// a stop for each.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import { SERVE_ANYWAY, doesNotFit, fitBudget, licenseWords, notStartedWords, tooBig, tooBigBeside } from "./first-run.js";
import { formatBytes, registryHere, registryQuery, registryWhat, shortHash, stopServingWarning } from "./format.js";
import { btn, el, flash, icon, readStored, writeStored } from "./page.js";
import { followWhileBusy } from "./poll.js";
import { ask } from "./provider-sessions.js";
import { card, copyRow, errorRow, facts, howBox, mark, pressed } from "./ui.js";

/**
 * @typedef {import("./api-types").RegistryReply} RegistryReply
 * @typedef {import("./api-types").RegistryModelReply} RegistryModelReply
 * @typedef {import("./provider.js").SectionContext} SectionContext
 */

const STORE_OUTPUT = "6529ai.registry.output";

/** What the list shows: what this install runs, or by what each model makes. */
const OUTPUTS = [["here", tr("Runs here")], ["", tr("Every model")], ["text", tr("Text")], ["image", tr("Images")], ["embedding", tr("Embeddings")]];

/** @param {string} name */
const path = (name) => `/ai/v1/registry/${encodeURIComponent(name)}`;

/**
 * Serves `name` here. When it doesn't fit the memory this computer gives
 * models, the service refuses, and the page asks in `said` first; Serve
 * anyway sends the request again with force, which the service keeps for
 * that model at every start.
 * @param {string} name
 * @param {HTMLElement} said Where the question and any error show.
 * @param {() => void} done Runs once it is served.
 */
export async function serveAsking(name, said, done) {
  try {
    await callJson(`${path(name)}/serve`, "POST", { on: true });
    done();
  } catch (err) {
    if (!doesNotFit(err)) {
      said.replaceChildren(errorRow(err));
      return;
    }
    ask(SERVE_ANYWAY.question(name), SERVE_ANYWAY.words, SERVE_ANYWAY.keep, SERVE_ANYWAY.go, async () => {
      try {
        await callJson(`${path(name)}/serve`, "POST", { on: true, force: true });
        done();
      } catch (e) {
        said.replaceChildren(errorRow(e));
      }
    }, said);
  }
}

/**
 * @param {RegistryModelReply} m
 * @param {SectionContext} ctx
 * @param {number} budget The largest model this computer is thought to run.
 * @param {RegistryModelReply[]} all Every model in the list, for what is served beside it.
 */
function modelItem(m, ctx, budget, all) {
  const said = el("div", { className: "kwt" });
  const runs = !m.cannotServe;
  const here = runs || m.served ? registryHere(m) : { tone: /** @type {const} */ ("off"), word: tr("Can't run here"), words: null };
  const fetching = m.fetch && m.fetch.state === "fetching";
  const actions = [];
  if (runs && !fetching && !m.onDisk && !m.served) {
    const fetch = btn(tr("Fetch"), "btn-sm btn-ghost", null, "down");
    fetch.addEventListener("click", () => pressed(fetch, async () => {
      try {
        await callJson(`${path(m.name)}/fetch`, "POST");
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    }));
    actions.push(fetch);
  }
  if (runs && !m.served) {
    const serve = btn(tr("Serve here"), "btn-sm btn-ghost", null, "arrow");
    serve.addEventListener("click", () => pressed(serve, () => serveAsking(m.name, said, () => {
      flash(tr`${m.name} is served here once its files are checked.`);
      ctx.reload();
    })));
    actions.push(serve);
  }
  if (runs && m.served && m.notStarted) {
    const start = btn(tr("Start anyway"), "btn-sm btn-ghost", null, "arrow");
    start.addEventListener("click", () => pressed(start, () => serveAsking(m.name, said, ctx.reload)));
    actions.push(start);
  }
  if (m.served) {
    const stop = el("button", { type: "button", className: "btn btn-sm btn-danger kstop" }, icon("stop", ""), el("span", { textContent: tr("Stop serving") }));
    stop.addEventListener("click", () => ask(tr`Stop serving ${m.name}?`, stopServingWarning(m.name), tr("Keep serving"), tr("Stop serving"), () => {
      pressed(stop, async () => {
        try {
          await callJson(`${path(m.name)}/serve`, "POST", { on: false });
          ctx.reload();
        } catch (err) {
          said.replaceChildren(errorRow(err));
        }
      });
    }, said));
    actions.push(stop);
  }
  if (here.words) said.append(el("p", { className: here.tone === "bad" ? "small bad" : "cap", textContent: here.words }));
  const held = notStartedWords(m, budget);
  if (held) said.append(el("p", { className: "small bad", textContent: held }));
  if (m.cannotServe) said.append(el("p", { className: "cap", textContent: `${m.cannotServe.charAt(0).toUpperCase()}${m.cannotServe.slice(1)}.` }));
  const big = runs && !m.served ? tooBig(m, budget) : null;
  if (big) said.append(el("p", { className: "small", textContent: big }));
  const beside = runs ? tooBigBeside(m, all, budget) : null;
  if (beside) said.append(el("p", { className: "small bad", textContent: beside }));
  // What the license's territories mean here: a refusal, or a warning when
  // the config states no territory.
  if (m.territory) said.append(el("p", { className: m.territory.refused ? "small bad" : "small", textContent: m.territory.detail }));

  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon(m.outputs.includes("image") ? "sparkle" : "chip", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: m.name }), mark(here.tone, here.word)),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: `${registryWhat(m).slice(0, -1)}, ${licenseWords(m)}.` }))),
    el("div", { className: "kact" }, ...actions),
    el("details", { className: "how kdays" }, el("summary", { textContent: tr("Its CIDs and license") }), facts([
      [tr("License"), `${m.licenseClass}${m.conditions > 1 ? tr(", with conditions") : ""}`],
      [tr("Size"), formatBytes(m.totalBytes)],
      [tr("Folder"), copyRow(m.filesCid, tr("the folder's CID"))],
      [tr("Manifest"), el("span", { className: "mono", textContent: shortHash(m.manifestCid) })],
    ])),
    said);
}

/** How often the list is read again while a fetch runs or an engine starts. */
const FETCH_POLL_MS = 3000;

/** @type {import("./provider.js").Section} */
export const registrySection = {
  id: "models",
  label: tr("Models"),
  async load(box, ctx) {
    const output = readStored(STORE_OUTPUT, "here");
    /** @type {RegistryReply} */
    let list;
    try {
      list = await callJson(registryQuery({ output: output && output !== "here" ? output : undefined }));
    } catch (err) {
      box.replaceChildren(card(tr("Models"), errorRow(err),
        el("p", { className: "cap mt8", textContent: tr("The registry needs [registry] in the config, with its index's CID and an IPFS gateway.") })));
      return;
    }
    const choose = el("select", { id: "registry-output", className: "input ai-select", "aria-label": tr("What the models make") },
      ...OUTPUTS.map(([value, label]) => el("option", { value, textContent: label, selected: value === output })));
    choose.addEventListener("change", () => {
      writeStored(STORE_OUTPUT, choose.value);
      ctx.reload();
    });
    const budget = fitBudget(ctx.offers.machine, ctx.offers.modelBudget).bytes;
    const shown = output === "here" ? list.data.filter((m) => !m.cannotServe || m.served) : list.data;
    const items = shown.map((m) => modelItem(m, ctx, budget, list.data));
    const none = output === "here" ? tr("This install runs no model in the registry. Every model lists what it needs.") : tr("No model in the registry makes that.");
    box.replaceChildren(card(
      tr("Models in the registry"),
      el("div", { className: "btns ai-filter mt8" }, choose),
      items.length ? el("div", { className: "keylist mt12" }, ...items) : el("p", { className: "cap mt12", textContent: none }),
      el("p", { className: "cap mt12" }, el("span", { textContent: tr("Registry index ") }), el("span", { className: "mono", textContent: shortHash(list.index) })),
      howBox(tr("The service checks the index against its CID, each manifest against the index, and each file's size and SHA-256 against its manifest. Whoever publishes the index decides what it lists."), tr("What is checked")),
    ));
    const busy = (/** @type {RegistryModelReply} */ m) => (m.fetch && m.fetch.state === "fetching")
      || (m.served && !m.notStarted && m.engineState !== "ready" && m.engineState !== "failed");
    if (list.data.some(busy)) followWhileBusy(box, ctx.reload, FETCH_POLL_MS);
  },
};
