// @ts-check
// MCP on the page, without the DOM, so Node tests it: the person's own MCP
// servers' tools as Chat gives them to the model, how a call to one is
// shown and sent, the words for the person's yes or no to an MCP client's
// call, and the config other apps need to reach 6529 AI's MCP server.
// mcp-settings.js draws it.
import { tr } from "./language.js";

/**
 * @typedef {import("./api-types").McpServerView} McpServerView
 * @typedef {import("./api-types").ApprovalView} ApprovalView
 *
 * One of the person's servers' tools, by the name the model calls it.
 * `always` says the person lets it run without asking.
 * @typedef {{ server: string, serverName: string, tool: string, title: string, always: boolean }} McpRef
 */

/**
 * The tools Chat may give its model from the person's servers: each tool
 * that is on, of each server that is on and answered. A tool's own hints
 * never decide whether the page asks first; `always` does, which only the
 * person sets.
 * @param {McpServerView[]} servers
 * @returns {{ definitions: unknown[], refs: Record<string, McpRef> }}
 */
export function mcpTools(servers) {
  /** @type {unknown[]} */
  const definitions = [];
  /** @type {Record<string, McpRef>} */
  const refs = {};
  for (const s of servers) {
    if (!s.on || s.state !== "ready") continue;
    for (const t of s.tools) {
      if (!t.on || refs[t.modelName]) continue;
      definitions.push(t.definition);
      refs[t.modelName] = { server: s.id, serverName: s.name, tool: t.name, title: t.title || t.name, always: t.always };
    }
  }
  return { definitions, refs };
}

/**
 * A call's arguments as the person reads them: indented JSON, all of it.
 * The person approves what the server gets, so nothing is left out; the
 * card scrolls when it is long.
 * @param {Record<string, unknown>} args
 */
export function argsText(args) {
  return JSON.stringify(args, null, 2) || "{}";
}

/**
 * What the person reads before a call to one of their servers' tools.
 * @param {McpRef} ref
 * @param {Record<string, unknown>} args
 */
export function mcpPreview(ref, args) {
  return [tr`Sends this to the MCP server "${ref.serverName}", which runs its tool ${ref.tool} with it. The server decides what the tool does.`, "", argsText(args)].join("\n");
}

/**
 * What a call to one of the person's servers' tools acts on, in a line:
 * the first string argument, or none.
 * @param {Record<string, unknown>} args
 */
export function mcpTarget(args) {
  const first = Object.values(args).find((v) => typeof v === "string" && v.trim());
  return typeof first === "string" ? first.slice(0, 200) : "";
}

/** The tools of 6529 AI's server, as the person's page names them. */
export const SERVER_TOOL_WORDS = {
  read_page: tr("Read a web page"),
  web_search: tr("Search the web"),
  list_files: tr("List files"),
  read_file: tr("Read a file"),
  write_file: tr("Write a file"),
  delete_file: tr("Delete a file"),
  run_code: tr("Run code"),
  ask_model: tr("Ask a model"),
};

/**
 * The headline of an MCP client's call waiting for the person.
 * @param {ApprovalView} a
 */
export function askHeadline(a) {
  /** @type {Record<string, string>} */
  const verbs = { write_file: tr("wants to write a file"), delete_file: tr("wants to delete a file"), run_code: tr("wants to run code") };
  return tr`The app with the key "${a.keyName}" ${verbs[a.tool] || tr`wants to use ${a.tool}`}.`;
}

/**
 * A waiting call, as tools.js's preview reads a call: so the person sees
 * the same change, file or code that Chat would show.
 * @param {ApprovalView} a
 * @returns {{ call: { name: string, arguments: string }, ctx: { folder: { id: string, path: string } | null, runHosts: string[] } }}
 */
export function askAsCall(a) {
  return {
    call: { name: a.tool, arguments: JSON.stringify(a.arguments || {}) },
    ctx: { folder: a.folder ? { id: a.folder.id, path: a.folder.path } : null, runHosts: a.runHosts || [] },
  };
}

/**
 * The button that lets an MCP client's tool run from now on, for its key.
 * @param {ApprovalView} a
 */
export function alwaysWords(a) {
  /** @type {Record<string, string>} */
  const what = { write_file: "writes", delete_file: "deletes", run_code: "runs" };
  return tr`Allow its ${what[a.tool] || "calls"} from now on`;
}

/**
 * Environment variables for a command, one NAME=value a line. Blank lines
 * are skipped; a line without = is an error.
 * @param {string} text
 * @returns {{ name: string, value: string }[]}
 */
export function envLines(text) {
  return text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean).map((l) => {
    const at = l.indexOf("=");
    if (at < 1) throw new Error(tr`"${l.slice(0, 40)}" isn't NAME=value`);
    return { name: l.slice(0, at).trim(), value: l.slice(at + 1) };
  });
}

/**
 * A command's arguments, one a line, so an argument can hold spaces.
 * @param {string} text
 */
export function argLines(text) {
  return text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
}

/**
 * The platform the browser says it runs on.
 * @param {string} userAgent
 * @returns {"windows" | "mac" | "linux"}
 */
export function platformOf(userAgent) {
  if (/Windows/i.test(userAgent)) return "windows";
  if (/Mac OS X|Macintosh/i.test(userAgent)) return "mac";
  return "linux";
}

/** Where an install puts 6529-ai-cli, by platform; on Linux it is on the PATH. */
const CLI = {
  windows: "C:\\Program Files\\6529 AI\\bin\\6529-ai-cli.exe",
  mac: "/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-cli",
  linux: "6529-ai-cli",
};

/**
 * How other apps reach 6529 AI's MCP server: the address, a config for
 * Claude Desktop through 6529-ai-cli, and a line for Claude Code. On
 * Linux the data folder is the service's account's alone, so the bridge
 * gets the address with --url.
 * @param {string} origin This page's origin, its scheme, loopback address and port.
 * @param {string} path The endpoint's path, /mcp.
 * @param {"windows" | "mac" | "linux"} platform
 */
export function connectSnippets(origin, path, platform) {
  const url = `${origin}${path}`;
  const args = platform === "linux" ? ["mcp", "--url", url] : ["mcp"];
  const desktop = JSON.stringify({
    mcpServers: {
      "6529-ai": { command: CLI[platform], args, env: { AI_6529_MCP_KEY: "6529ai_your_app_key" } },
    },
  }, null, 2);
  const code = `claude mcp add --transport http 6529-ai ${url} --header "Authorization: Bearer 6529ai_your_app_key"`;
  return { url, desktop, code };
}

/**
 * What a server's state says in Settings.
 * @param {McpServerView} s
 */
export function serverStateWords(s) {
  if (s.state === "off") return tr("Off: Chat doesn't give its tools to models.");
  if (s.state === "failed") return tr`It didn't answer: ${s.error || tr("no reason given")}.`;
  if (s.state === "waiting") return tr("Not reached yet.");
  const n = s.tools.filter((t) => t.on).length;
  return tr`${n} ${n === 1 ? "tool" : "tools"} on, of ${s.tools.length}.${s.server ? tr` It says it is ${s.server}, and speaks MCP ${s.version}.` : ""}`;
}
