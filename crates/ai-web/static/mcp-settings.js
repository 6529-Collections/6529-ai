// @ts-check
// Settings › MCP: 6529 AI's MCP server for other apps, with the keys that
// use it and what each may do without asking; and the person's own MCP
// servers, whose tools Chat gives its models. While an app's call waits
// for the person, a box at the top of every screen shows it, with Allow,
// Allow from now on and Refuse.

import { tr } from "./language.js";
import { callJson, errorText } from "./api.js";
import { el, events, state } from "./page.js";
import { card, copyRow, errorRow, facts, field, howBox, pressed, setrow, switchEl } from "./ui.js";
import {
  SERVER_TOOL_WORDS, alwaysWords, argLines, askAsCall, askHeadline, connectSnippets, envLines, mcpTools, platformOf, serverStateWords,
} from "./mcp.js";
import { preview } from "./tools.js";
import { tools } from "./tools-settings.js";

/**
 * @typedef {import("./api-types").McpReply} McpReply
 * @typedef {import("./api-types").McpServerView} McpServerView
 * @typedef {import("./api-types").McpServersReply} McpServersReply
 * @typedef {import("./api-types").ApprovalView} ApprovalView
 * @typedef {import("./api-types").ApprovalsReply} ApprovalsReply
 */

/** What the service last said about MCP. */
export const mcp = {
  /** @type {McpReply | null} */
  reply: null,
  /** @type {unknown} */
  error: null,
  /** @type {McpServerView[]} */
  servers: [],
  /** @type {unknown} */
  serversError: null,
  /** The calls waiting for the person. @type {ApprovalView[]} */
  asks: [],
};

/** The tools whose calls ask the person first. */
const ASKING = ["write_file", "delete_file", "run_code"];

/** The cards' place in Settings, kept across Settings' redraws. @type {HTMLElement | null} */
let box = null;
/** The cards' place, made at its first use: Node's tests load this file with no DOM. */
function rootEl() {
  if (!box) box = el("div", {});
  return box;
}

/** The cards, for Settings to place. They draw themselves. */
export function mcpBox() {
  return rootEl();
}

/** The person's servers' tools, as Chat gives them to its model. */
export function mcpChat() {
  return state.session.authenticated ? mcpTools(mcp.servers) : { definitions: [], refs: {} };
}

events.addEventListener("key", () => { refreshMcp(); });

/** Reads MCP's state and the person's servers again, and tells Chat. */
export async function refreshMcp() {
  if (!state.session.authenticated) {
    Object.assign(mcp, { reply: null, servers: [], asks: [] });
    events.dispatchEvent(new Event("mcp"));
    draw();
    drawAsks();
    return;
  }
  const [reply, servers] = await Promise.allSettled([callJson("/ai/v1/mcp"), callJson("/ai/v1/mcp/servers")]);
  if (reply.status === "fulfilled") {
    mcp.reply = /** @type {McpReply} */ (reply.value);
    mcp.asks = mcp.reply.approvals;
    mcp.error = null;
  } else {
    mcp.error = reply.reason;
  }
  if (servers.status === "fulfilled") {
    mcp.servers = /** @type {McpServersReply} */ (servers.value).servers;
    mcp.serversError = null;
  } else {
    mcp.serversError = servers.reason;
  }
  events.dispatchEvent(new Event("mcp"));
  draw();
  drawAsks();
  watchAsks();
}

// --- The person's yes or no ---------------------------------------------------

let watching = false;

/** Asks the service for waiting calls, holding each request up to 25 seconds, while MCP is on. */
async function watchAsks() {
  if (watching) return;
  watching = true;
  let version = mcp.reply ? mcp.reply.version : 0;
  try {
    while (state.session.authenticated && mcp.reply && mcp.reply.on) {
      try {
        /** @type {ApprovalsReply} */
        const r = await callJson(`/ai/v1/mcp/approvals?after=${version}&wait=25`);
        version = r.version;
        mcp.asks = r.approvals;
        drawAsks();
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 10_000));
      }
    }
  } finally {
    watching = false;
  }
}

/** What each waiting call shows, once read, by its ID. @type {Map<string, string>} */
const previews = new Map();

/**
 * @param {ApprovalView} a
 * @param {"allow" | "always" | "refuse"} answer
 * @param {HTMLElement} slot
 */
async function answer(a, answer, slot) {
  slot.replaceChildren();
  try {
    /** @type {ApprovalsReply} */
    const r = await callJson(`/ai/v1/mcp/approvals/${encodeURIComponent(a.id)}`, "POST", { answer });
    mcp.asks = r.approvals;
  } catch (err) {
    slot.replaceChildren(errorRow(err, errorText(err, tr("The answer didn't reach 6529 AI."))));
    return;
  }
  previews.delete(a.id);
  drawAsks();
  if (answer === "always") refreshMcp();
}

/** @param {ApprovalView} a */
function askCard(a) {
  const shown = previews.get(a.id);
  const detail = el("pre", { className: "ai-toolraw ai-toolask", textContent: shown === undefined ? tr("Reading what it would do...") : shown });
  if (shown === undefined) {
    const { call, ctx } = askAsCall(a);
    preview(call, ctx, (path, body) => callJson(path, "POST", body)).then((text) => {
      previews.set(a.id, text);
      detail.textContent = text;
    });
  }
  const slot = el("div", { "aria-live": "polite" });
  const allow = el("button", { type: "button", className: "btn btn-sm btn-primary", textContent: tr("Allow it") });
  const always = el("button", { type: "button", className: "btn btn-sm btn-ghost", textContent: alwaysWords(a) });
  const refuse = el("button", { type: "button", className: "btn btn-sm btn-ghost", textContent: tr("Refuse") });
  allow.addEventListener("click", () => pressed(allow, () => answer(a, "allow", slot)));
  always.addEventListener("click", () => {
    if (!confirm(tr`Let the app with the key "${a.keyName}" use ${a.tool} without asking you, until you change it under MCP in Settings?`)) return;
    pressed(always, () => answer(a, "always", slot));
  });
  refuse.addEventListener("click", () => pressed(refuse, () => answer(a, "refuse", slot)));
  return el("div", { className: "card mt8 ai-ask" },
    el("b", { textContent: askHeadline(a) }),
    el("p", { className: "cap", textContent: tr`Asked over MCP at ${new Date(a.askedAt).toLocaleTimeString()}. It waits up to 10 minutes.` }),
    detail,
    el("div", { className: "btns mt8" }, allow, always, refuse),
    slot);
}

/** The waiting calls the box shows now, by ID, so an unchanged list keeps its buttons. */
let shownAsks = "";

function drawAsks() {
  const root = document.getElementById("mcp-asks");
  if (!(root instanceof HTMLElement)) return;
  const list = state.session.authenticated ? mcp.asks : [];
  const ids = list.map((a) => a.id).join(" ");
  if (ids === shownAsks && root.childElementCount) return;
  shownAsks = ids;
  for (const id of [...previews.keys()]) if (!list.some((a) => a.id === id)) previews.delete(id);
  root.hidden = !list.length;
  root.replaceChildren(list.length ? el("div", { className: "wrap ai-asks" }, ...list.map(askCard)) : "");
}

// --- Settings ----------------------------------------------------------------

/** An error to show above the cards after the redraw that follows a change. @type {HTMLElement | null} */
let held = null;

/**
 * Keeps an error for the next redraw.
 * @param {unknown} err
 * @param {string} otherwise
 */
function hold(err, otherwise) {
  held = errorRow(err, errorText(err, otherwise));
}

/**
 * Sends a change, then reads MCP's state again and draws it, with the
 * error when the change failed.
 * @param {string} path
 * @param {unknown} body
 * @param {string} otherwise
 */
async function change(path, body, otherwise) {
  try {
    await callJson(path, "POST", body);
  } catch (err) {
    hold(err, otherwise);
  }
  await refreshMcp();
}

/** @param {McpReply} r @param {HTMLElement} slot */
function serverCard(r, slot) {
  const rows = [
    setrow(tr("Offer tools to other apps"), r.on
      ? tr("On: apps with a key made with MCP allowed can use the tools below.")
      : tr("Off: /mcp answers no app."),
    switchEl(r.on, (on) => { change("/ai/v1/mcp/settings", { on }, tr("The setting wasn't kept.")); }, false, tr("Offer tools to other apps")),
    howBox(tr("An app on this computer, such as Claude Desktop, calls 6529 AI's tools over the Model Context Protocol with an app key made with MCP allowed. A write, a delete or a run of code waits for your yes here, unless you let that key do it from now on."), tr("How?"))),
  ];
  if (!r.on) return card(tr("MCP server"), ...rows, slot);
  const s = connectSnippets(location.origin, r.path, platformOf(navigator.userAgent));
  const toolRows = r.tools.map((t) => el("div", { className: "setrow" },
    el("div", {}, el("b", { textContent: SERVER_TOOL_WORDS[/** @type {keyof typeof SERVER_TOOL_WORDS} */ (t.name)] || t.title }),
      el("span", { textContent: t.ready ? (t.asks ? tr("Offered. Each call waits for your yes.") : tr("Offered.")) : tr`Not offered: ${t.why || "off"}.` })),
    el("div", { className: "val mono", textContent: t.name })));
  const picked = tools.reply ? tools.reply.folders : [];
  const folders = picked.length
    ? picked.map((f) => {
      const tick = el("input", { type: "checkbox", id: `mcp-folder-${f.id}`, checked: r.folders.includes(f.id) });
      tick.addEventListener("change", () => {
        const next = picked.filter((p) => p.id === f.id ? tick.checked : r.folders.includes(p.id)).map((p) => p.id);
        change("/ai/v1/mcp/settings", { folders: next }, tr("The folders weren't kept."));
      });
      return el("label", { className: "ai-check", htmlFor: tick.id }, tick, el("span", { className: "mono", textContent: f.path }));
    })
    : [el("p", { className: "cap", textContent: tr("No folder is picked yet. Pick one for a chat, then share it here.") })];
  const keys = r.keys.length
    ? r.keys.map((k) => el("div", { className: "setrow" },
      el("div", {}, el("b", { textContent: k.name }), el("span", { textContent: k.live ? tr`Key ${k.id}. Runs without asking:` : tr`Key ${k.id}, expired.` }),
        el("div", { className: "mt8" }, ...ASKING.map((t) => {
          const tick = el("input", { type: "checkbox", id: `mcp-always-${k.id}-${t}`, checked: k.always.includes(t) });
          tick.addEventListener("change", () => {
            const next = ASKING.filter((x) => x === t ? tick.checked : k.always.includes(x));
            change(`/ai/v1/mcp/keys/${k.id}`, { always: next }, tr("The change wasn't kept."));
          });
          return el("label", { className: "ai-check", htmlFor: tick.id }, tick, el("span", { textContent: SERVER_TOOL_WORDS[/** @type {keyof typeof SERVER_TOOL_WORDS} */ (t)] }));
        }))),
      el("div", { className: "val" })))
    : [el("p", { className: "cap" }, tr("No key may use MCP yet. Make one in "), el("a", { href: "#keys", textContent: tr("Keys") }), tr(" with MCP allowed."))];
  return card(tr("MCP server"), ...rows,
    facts([[tr("Address"), copyRow(s.url, tr("the MCP address"))]]),
    el("details", { className: "how mt12" }, el("summary", { textContent: tr("Connect Claude Desktop or Claude Code") }),
      el("p", { className: "small", textContent: tr("Claude Desktop starts 6529-ai-cli, which passes its messages to this address with your key. Put this in claude_desktop_config.json, with your key, and start Claude Desktop again:") }),
      el("pre", { className: "ai-toolraw", textContent: s.desktop }),
      el("p", { className: "small mt8", textContent: tr("Claude Code reaches the address itself:") }),
      copyRow(s.code, tr("the Claude Code command"))),
    el("p", { className: "small mt12", textContent: tr("Tools follow the switches in Tools in Chat.") }),
    ...toolRows,
    setrow(tr("Let apps ask models"), r.models ? tr("On: ask_model reaches the chat models each key may use.") : tr("Off."),
      switchEl(r.models, (on) => { change("/ai/v1/mcp/settings", { models: on }, tr("The setting wasn't kept.")); }, false, tr("Let apps ask models"))),
    el("p", { className: "small mt12", textContent: tr("Folders apps can use:") }),
    ...folders,
    el("p", { className: "small mt12", textContent: tr("Keys with MCP:") }),
    ...keys,
    howBox(tr("What a page or file says reaches the app's model quoted as data, and a model can still follow it. Writes, deletes and code wait for you, and the Requests the tools made list under Tools in Chat records each page read."), tr("What an app's model can be talked into")),
    slot);
}

/** @param {McpServerView} s */
function serverItem(s) {
  const where = s.url || [s.command, ...s.args].join(" ");
  const refresh = el("button", { type: "button", className: "btn btn-sm btn-ghost", textContent: tr("Connect again") });
  refresh.addEventListener("click", () => pressed(refresh, async () => {
    try {
      await callJson(`/ai/v1/mcp/servers/${encodeURIComponent(s.id)}/refresh`, "POST", {});
    } catch (err) {
      hold(err, tr("The server wasn't reached."));
    }
    await refreshMcp();
  }));
  const remove = el("button", { type: "button", className: "btn btn-sm btn-quiet", textContent: tr("Remove") });
  remove.addEventListener("click", () => {
    if (!confirm(tr`Remove the MCP server "${s.name}"? Its token, if one is kept, is deleted.`)) return;
    pressed(remove, async () => {
      try {
        await callJson(`/ai/v1/mcp/servers/${encodeURIComponent(s.id)}`, "DELETE");
      } catch (err) {
        hold(err, tr("The server wasn't removed."));
      }
      await refreshMcp();
    });
  });
  const toolRows = s.tools.map((t) => {
    const ask = el("input", { type: "checkbox", id: `mcp-ask-${s.id}-${t.modelName}`, checked: !t.always });
    ask.addEventListener("change", () => {
      const always = s.tools.filter((x) => x.name === t.name ? !ask.checked : x.always).map((x) => x.name);
      change(`/ai/v1/mcp/servers/${encodeURIComponent(s.id)}`, { always }, tr("The change wasn't kept."));
    });
    const sw = switchEl(t.on, (on) => {
      const off = s.tools.filter((x) => x.name === t.name ? !on : !x.on).map((x) => x.name);
      change(`/ai/v1/mcp/servers/${encodeURIComponent(s.id)}`, { off }, tr("The change wasn't kept."));
    }, false, t.title || t.name);
    return el("div", { className: "setrow" },
      el("div", {}, el("b", { textContent: t.title || t.name }), el("span", { className: "mono", textContent: ` ${t.name}` }),
        el("p", { className: "cap", textContent: t.description || tr("No description.") }),
        el("label", { className: "ai-check", htmlFor: ask.id }, ask, el("span", { textContent: tr("Ask me before each call") }))),
      el("div", { className: "val" }, sw));
  });
  return el("div", { className: "mt12" },
    setrow(s.name, `${where}. ${serverStateWords(s)}`,
      switchEl(s.on, (on) => { change(`/ai/v1/mcp/servers/${encodeURIComponent(s.id)}`, { on }, tr("The change wasn't kept.")); }, false, s.name)),
    s.on ? el("details", { className: "how" }, el("summary", { textContent: tr("Its tools") }), ...toolRows,
      ...(s.skipped.length ? [el("p", { className: "cap mt8", textContent: tr`Left out: ${s.skipped.join("; ")}.` })] : [])) : "",
    el("div", { className: "btns mt8" }, refresh, remove));
}

/** @param {HTMLElement} slot */
function addForm(slot) {
  const name = el("input", { id: "mcp-add-name", type: "text", autocomplete: "off", maxLength: 40, placeholder: tr("Such as Files") });
  const kind = el("select", { id: "mcp-add-kind", className: "input ai-select" },
    el("option", { value: "url", textContent: tr("An address") }), el("option", { value: "command", textContent: tr("A command on this computer") }));
  const url = el("input", { id: "mcp-add-url", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("The address its documentation gives") });
  const token = el("input", { id: "mcp-add-token", type: "password", autocomplete: "off", spellcheck: false, placeholder: tr("None") });
  const command = el("input", { id: "mcp-add-command", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("Such as npx") });
  const args = el("textarea", { id: "mcp-add-args", className: "input", rows: 3, spellcheck: false, placeholder: tr("One a line") });
  const env = el("textarea", { id: "mcp-add-env", className: "input", rows: 2, spellcheck: false, placeholder: tr("NAME=value, one a line") });
  const byUrl = el("div", {}, field(tr("Address"), url, tr("It starts with https, or with http for a server on this computer.")), field(tr("Token"), token, tr("Sent as Authorization: Bearer to that address only. Kept on this computer, readable by 6529 AI's account alone.")));
  const byCommand = el("div", { hidden: true }, field(tr("Command"), command, tr("It runs on this computer as 6529 AI's account, with the arguments and variables below.")), field(tr("Arguments"), args, null), field(tr("Environment variables"), env, tr("Kept like a token; the page shows their names only.")));
  kind.addEventListener("change", () => { byUrl.hidden = kind.value !== "url"; byCommand.hidden = kind.value === "url"; });
  const go = el("button", { type: "submit", className: "btn btn-sm btn-primary", textContent: tr("Add the server") });
  const form = el("form", { className: "ai-form mt12" }, field(tr("Name"), name, tr("Its tools reach the model as mcp_name_tool.")), field(tr("Where it is"), kind, null), byUrl, byCommand, el("div", { className: "btns" }, go));
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    slot.replaceChildren();
    /** @type {Record<string, unknown>} */
    let body;
    try {
      body = kind.value === "url"
        ? { name: name.value, url: url.value, ...(token.value.trim() ? { token: token.value } : {}) }
        : { name: name.value, command: command.value, args: argLines(args.value), env: envLines(env.value) };
    } catch (err) {
      slot.replaceChildren(errorRow(err));
      return;
    }
    if (kind.value === "command" && !confirm(tr`Run "${command.value}" on this computer as 6529 AI's account, now and whenever Chat uses its tools?`)) return;
    pressed(go, async () => {
      try {
        await callJson("/ai/v1/mcp/servers", "POST", body);
        form.reset();
      } catch (err) {
        slot.replaceChildren(errorRow(err, errorText(err, tr("The server wasn't added."))));
        return;
      }
      await refreshMcp();
    });
  });
  return form;
}

function clientCard() {
  const slot = el("div", { "aria-live": "polite" });
  return card(tr("MCP servers in Chat"),
    el("p", { className: "small mt8", textContent: tr("Chat gives models the tools of your own MCP servers, and asks you before each call unless you say it needn't.") }),
    mcp.serversError ? errorRow(mcp.serversError) : "",
    ...mcp.servers.map((s) => serverItem(s)),
    el("details", { className: "how mt12", open: !mcp.servers.length }, el("summary", { textContent: tr("Add a server") }), addForm(slot)),
    howBox(tr("A server's descriptions of its tools reach the model, and so does what its tools give back, quoted as data. A server can describe a tool falsely: read them under Its tools, and keep Ask me before each call on for any tool that changes things."), tr("What a server can do")),
    slot);
}

function draw() {
  const root = rootEl();
  if (!state.session.authenticated) {
    root.replaceChildren();
    return;
  }
  const slot = el("div", { "aria-live": "polite" });
  const server = mcp.reply ? serverCard(mcp.reply, slot) : card(tr("MCP server"), mcp.error ? errorRow(mcp.error) : el("p", { className: "cap", textContent: tr("Reading MCP's settings.") }));
  const error = el("div", { "aria-live": "polite" }, held);
  held = null;
  root.replaceChildren(error, server, clientCard());
}

/** Starts the box for waiting calls; Settings places the cards. */
export function startMcp() {
  const root = document.getElementById("mcp-asks");
  if (root) root.hidden = true;
  events.addEventListener("tools", () => { if (mcp.reply) draw(); });
}
