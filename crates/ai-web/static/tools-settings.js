// @ts-check
// Settings › Tools in Chat: a switch for each tool, what each one reaches,
// and the requests the tools' proxy recorded. Chat reads the same state to
// know which tools to give the model.

import { tr } from "./language.js";
import { callJson, errorText } from "./api.js";
import { el, events, state } from "./page.js";
import { card, errorRow, field, howBox, setrow, switchEl } from "./ui.js";

/**
 * @typedef {import("./api-types").ToolsReply} ToolsReply
 * @typedef {import("./api-types").ToolView} ToolView
 * @typedef {import("./api-types").ToolKey} ToolKey
 * @typedef {import("./api-types").ToolRecordsReply} ToolRecordsReply
 */

/** What the service last said about the tools, or null before it did. */
export const tools = {
  /** @type {ToolsReply | null} */
  reply: null,
  /** @type {unknown} */
  error: null,
  /** @type {ToolRecordsReply | null} */
  records: null,
};

/** The card's place in Settings, kept across Settings' redraws. @type {HTMLElement | null} */
let box = null;

/** The card's place, made at its first use: Node's tests load this file with no DOM. */
function rootEl() {
  if (!box) box = el("div", {});
  return box;
}

/**
 * Each tool's row: its title, its sentence, and what its How? says.
 * @type {Record<ToolKey, { title: string, doing: string, words: string, how: [string, string] }>}
 */
export const TOOL_WORDS = {
  readPage: {
    title: tr("Read web pages"),
    doing: tr("reading web pages"),
    words: tr("Models can read a page's text, through a proxy that records each request."),
    how: [tr("What it reaches"), tr("Public addresses only: the tools' proxy refuses this computer's and your network's. It records each request's host, path and status in tools/egress in the data folder.")],
  },
  search: {
    title: tr("Search the web"),
    doing: tr("searching the web"),
    words: tr("Models search the web with your own search API key."),
    how: [tr("Where searches go"), tr("To Brave Search or Tavily, from this computer through the tools' proxy, with your key in a header. The key is kept in keys/search-<provider>.key in the data folder.")],
  },
  runCode: {
    title: tr("Run code"),
    doing: tr("running code"),
    words: tr("Models run code in a session here, once you allow each run."),
    how: [tr("What it reaches"), tr("Each chat gets a session of its own, a VM or gVisor sandbox, stopped after 15 minutes without a run. It reaches only the hosts listed here, through the internet access proxy.")],
  },
  folder: {
    title: tr("A folder"),
    doing: tr("working in a folder"),
    words: tr("Models list and read files in a folder you pick for a chat."),
    how: [tr("What it reaches"), tr("Only the chat's folder: a path that leads out of it, or into 6529 AI's data folder, is refused. Every write and delete asks you first, and shows the change.")],
  },
};

/** The card, for Settings to place. It draws itself. */
export function toolsBox() {
  return rootEl();
}

// A sign-in or a sign-out changes what this browser may use.
events.addEventListener("key", () => { refreshTools(); });

/** Reads the tools' state again, tells Chat, and draws the card. */
export async function refreshTools() {
  if (!state.session.authenticated) {
    tools.reply = null;
    events.dispatchEvent(new Event("tools"));
    draw();
    return;
  }
  try {
    tools.reply = await callJson("/ai/v1/tools");
    tools.error = null;
  } catch (err) {
    tools.error = err;
  }
  events.dispatchEvent(new Event("tools"));
  draw();
}

async function readRecords() {
  try {
    tools.records = await callJson("/ai/v1/tools/records");
  } catch {
    tools.records = null;
  }
  draw();
}

/**
 * The definitions to send the model, for the tools that are ready, or
 * none when this browser isn't signed in.
 * @returns {unknown[]}
 */
export function readyDefinitions() {
  return state.session.authenticated && tools.reply ? tools.reply.definitions : [];
}

/**
 * The line under the composer: what this chat's model can do. The folder
 * counts only for a chat that has one.
 * @param {{ path: string } | null | undefined} folder
 * @returns {string}
 */
export function toolsNote(folder) {
  const on = tools.reply
    ? tools.reply.tools.filter((t) => t.ready && (t.key !== "folder" || folder)).map((t) => TOOL_WORDS[t.key].doing)
    : [];
  return on.length ? tr`Tools on: ${on.join(", ")}. Chat shows each call.` : "";
}

/** Where chats' folders go on this computer, when it has such a place. */
export function folderPlace() {
  return tools.reply ? tools.reply.folderPlace : null;
}

/** The hosts a chat's session may reach, as Settings lists them. */
export function runHosts() {
  return tools.reply ? tools.reply.runHosts : [];
}

/**
 * The hosts box under Run code: a comma-separated list, saved with its
 * button.
 * @param {ToolsReply} r
 * @param {HTMLElement} slot Where an error goes.
 */
function hostsForm(r, slot) {
  const input = el("input", { id: "run-hosts", type: "text", autocomplete: "off", spellcheck: false, value: r.runHosts.join(", "), placeholder: tr("Such as pypi.org, files.pythonhosted.org") });
  const save = el("button", { type: "submit", className: "btn btn-sm btn-ghost", textContent: tr("Save the hosts") });
  const form = el("form", { className: "ai-form mt8" },
    field(tr("Hosts code can reach"), input, tr("None when empty. Internet access must be on under Provider for any to work.")),
    el("div", { className: "btns" }, save));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    slot.replaceChildren();
    const hosts = input.value.split(/[,\s]+/).map((h) => h.trim()).filter(Boolean);
    try {
      tools.reply = await callJson("/ai/v1/tools/settings", "POST", { runHosts: hosts });
    } catch (err) {
      slot.replaceChildren(errorRow(err, errorText(err, tr("The hosts weren't kept."))));
    }
    events.dispatchEvent(new Event("tools"));
    draw();
  });
  return form;
}

/** The search providers, as Settings names them. */
const PROVIDERS = [["brave", tr("Brave Search")], ["tavily", "Tavily"]];

/**
 * The search key's box under Search the web: the provider and its key, or
 * the key kept and Remove the key.
 * @param {ToolsReply} r
 * @param {HTMLElement} slot Where an error goes.
 */
function searchForm(r, slot) {
  if (r.search.keyed && r.search.provider) {
    const name = (PROVIDERS.find(([id]) => id === r.search.provider) || ["", r.search.provider])[1];
    const remove = el("button", { type: "button", className: "btn btn-sm btn-quiet", textContent: tr("Remove the key") });
    remove.addEventListener("click", async () => {
      slot.replaceChildren();
      try {
        tools.reply = await callJson("/ai/v1/tools/search/key", "DELETE");
      } catch (err) {
        slot.replaceChildren(errorRow(err, errorText(err, tr("The key wasn't removed."))));
      }
      events.dispatchEvent(new Event("tools"));
      draw();
    });
    return el("div", { className: "mt8" },
      el("p", { className: "small", textContent: tr`A key for ${name} is kept. The page never shows it again.` }),
      el("div", { className: "btns mt8" }, remove));
  }
  const provider = el("select", { id: "search-provider", className: "input ai-select" },
    ...PROVIDERS.map(([id, name]) => el("option", { value: id, textContent: name })));
  const key = el("input", { id: "search-key", type: "password", autocomplete: "off", spellcheck: false, placeholder: tr("Paste the API key") });
  const save = el("button", { type: "submit", className: "btn btn-sm btn-ghost", textContent: tr("Save the key") });
  const form = el("form", { className: "ai-form mt8" },
    field(tr("Search provider"), provider, null),
    field(tr("API key"), key, tr("Made in your account at the provider. Each search counts against it.")),
    el("div", { className: "btns" }, save));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    slot.replaceChildren();
    try {
      tools.reply = await callJson("/ai/v1/tools/search/key", "POST", { provider: provider.value, key: key.value });
      key.value = "";
    } catch (err) {
      slot.replaceChildren(errorRow(err, errorText(err, tr("The key wasn't kept."))));
    }
    events.dispatchEvent(new Event("tools"));
    draw();
  });
  return form;
}

/** Whether chats can pick a folder: the folder tool is on and ready. */
export function folderReady() {
  return !!(state.session.authenticated && tools.reply && tools.reply.tools.some((t) => t.key === "folder" && t.ready));
}

/** The most turns with calls the loop runs for one message. */
export function stepLimit() {
  return tools.reply ? tools.reply.stepLimit : 10;
}

/**
 * Turns one tool on or off.
 * @param {ToolKey} key
 * @param {boolean} on
 * @param {HTMLElement} slot Where an error goes.
 */
async function set(key, on, slot) {
  slot.replaceChildren();
  try {
    tools.reply = await callJson("/ai/v1/tools/settings", "POST", { [key]: on });
    tools.error = null;
  } catch (err) {
    slot.replaceChildren(errorRow(err, errorText(err, tr("The setting wasn't kept."))));
  }
  events.dispatchEvent(new Event("tools"));
  draw();
}

/**
 * The requests the proxy recorded, newest first, as rows of data.
 * @param {ToolRecordsReply} r
 */
function recordRows(r) {
  if (!r.records.length) return el("p", { className: "cap mt8", textContent: tr("No request yet.") });
  const list = el("dl", { className: "kv words mt8", dataset: { words: "data" } });
  for (const rec of [...r.records].reverse()) {
    const when = new Date(rec.time_ms).toISOString().replace("T", " ").slice(0, 19);
    const what = rec.refused ? tr`refused: ${rec.refused}` : tr`HTTP ${rec.status}`;
    list.append(el("dt", { textContent: when }), el("dd", { className: "mono", textContent: `${rec.method} ${rec.host}${rec.path || ""}, ${what}` }));
  }
  return list;
}

function draw() {
  const root = rootEl();
  const r = tools.reply;
  if (!r) {
    root.replaceChildren(card(tr("Tools in Chat"), tools.error ? errorRow(tools.error) : el("p", { className: "cap", textContent: tr("Reading the tools.") })));
    return;
  }
  const slot = el("div", { "aria-live": "polite" });
  const rows = r.tools.flatMap((t) => {
    const w = TOOL_WORDS[t.key];
    const words = t.on && !t.ready && t.why ? tr`${w.words} It can't run: ${t.why}.` : w.words;
    const row = setrow(w.title, words, switchEl(t.on, (on) => { set(t.key, on, slot); }, false, w.title), howBox(w.how[1], w.how[0]));
    if (t.key === "runCode" && t.on) return [row, hostsForm(r, slot)];
    if (t.key === "search" && t.on) return [row, searchForm(r, slot)];
    return [row];
  });
  const shown = el("details", { className: "how mt12" }, el("summary", { textContent: tr("Requests the tools made") }));
  shown.addEventListener("toggle", () => { if (shown.open && !tools.records) readRecords(); });
  if (tools.records) {
    shown.open = true;
    shown.append(recordRows(tools.records));
  }
  root.replaceChildren(card(tr("Tools in Chat"),
    el("p", { className: "small mt8", textContent: tr("Let models in Chat use these tools. Chat shows every call they make.") }),
    ...rows,
    shown,
    howBox(tr("A page can hold words written to steer a model, such as a request to read another address with your words in it. Chat shows each call, and Stop ends them."), tr("What a page can do")),
    slot));
}
