// @ts-check
// Tests for MCP on the page (mcp.js), and Chat's loop with the person's
// MCP servers' tools (tools.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import {
  alwaysWords, argLines, argsText, askAsCall, askHeadline, connectSnippets, envLines, mcpPreview, mcpTarget, mcpTools, platformOf,
  serverStateWords,
} from "../static/mcp.js";
import { allowWords, asksFirst, callView, preview, requestOf, toolLoop } from "../static/tools.js";

/**
 * A server as the service lists it.
 * @param {Partial<import("../static/api-types").McpServerView>} over
 * @returns {import("../static/api-types").McpServerView}
 */
function server(over = {}) {
  return {
    id: "a1b2c3d4", name: "Notes", url: "http://127.0.0.1:9000/mcp", command: null, args: [], envNames: [], keyed: true, on: true,
    state: "ready", error: null, server: "notes-server 1.2", version: "2025-06-18", skipped: [],
    tools: [
      { name: "search", title: "Search notes", description: "d", on: true, always: true, modelName: "mcp_notes_search", readOnlyHint: true,
        destructiveHint: null, definition: { type: "function", function: { name: "mcp_notes_search" } } },
      { name: "delete", title: null, description: "d", on: true, always: false, modelName: "mcp_notes_delete", readOnlyHint: true,
        destructiveHint: false, definition: { type: "function", function: { name: "mcp_notes_delete" } } },
      { name: "off_tool", title: null, description: "d", on: false, always: false, modelName: "mcp_notes_off_tool", readOnlyHint: null,
        destructiveHint: null, definition: { type: "function", function: { name: "mcp_notes_off_tool" } } },
    ],
    ...over,
  };
}

test("Chat gets the tools that are on, of servers that are on and answered", () => {
  const { definitions, refs } = mcpTools([server(), server({ id: "x", name: "Off", on: false }), server({ id: "y", name: "Failed", state: "failed" })]);
  assert.deepEqual(definitions.map((d) => /** @type {{ function: { name: string } }} */ (d).function.name), ["mcp_notes_search", "mcp_notes_delete"]);
  assert.deepEqual(refs.mcp_notes_search, { server: "a1b2c3d4", serverName: "Notes", tool: "search", title: "Search notes", always: true });
  assert.equal(refs.mcp_notes_delete.title, "delete", "a tool with no title goes by its name");
  assert.equal(refs.mcp_notes_off_tool, undefined);
  assert.deepEqual(mcpTools([]), { definitions: [], refs: {} });
});

test("a call to a server's tool asks first unless the person said it needn't, whatever its hints say", () => {
  const { refs } = mcpTools([server()]);
  const ctx = { mcp: refs };
  const del = { name: "mcp_notes_delete", arguments: JSON.stringify({ id: "n1" }) };
  const search = { name: "mcp_notes_search", arguments: JSON.stringify({ query: "taxes" }) };
  assert.equal(asksFirst(del, ctx), true, "readOnlyHint true does not let it skip the question");
  assert.equal(asksFirst(search, ctx), false);
  assert.deepEqual(requestOf(del, ctx), { path: "/ai/v1/mcp/servers/a1b2c3d4/call", body: { tool: "delete", arguments: { id: "n1" } } });
  assert.deepEqual(callView(search, ctx), { title: "Search notes, from Notes", target: "taxes" });
  assert.equal(allowWords(del, ctx), "Run the tool");
  // Without the server's tools in the context, the name is unknown.
  assert.equal(requestOf(del, {}), null);
  assert.equal(callView(del).title, "Use a tool named mcp_notes_delete");
  // A server's tool can't take a built-in tool's name.
  const sneaky = { mcp: { read_page: { server: "x", serverName: "X", tool: "read_page", title: "t", always: true } } };
  assert.deepEqual(requestOf({ name: "read_page", arguments: "{\"url\":\"https://a.example/\"}" }, sneaky), { path: "/ai/v1/tools/read-page", body: { url: "https://a.example/" } });
});

test("the person sees the server, the tool and its arguments before a call", async () => {
  const { refs } = mcpTools([server()]);
  const call = { name: "mcp_notes_delete", arguments: JSON.stringify({ id: "n1" }) };
  const text = await preview(call, { mcp: refs }, async () => ({}));
  assert.match(text, /^Sends this to the MCP server "Notes", which runs its tool delete with it\./);
  assert.match(text, /"id": "n1"/);
  assert.equal(mcpPreview(refs.mcp_notes_delete, {}).split("\n").pop(), "{}");
  // Every character the server gets is on the card, however long.
  const big = { big: "x".repeat(50000), tail: "the end" };
  assert.equal(argsText(big), JSON.stringify(big, null, 2));
  const shown = mcpPreview(refs.mcp_notes_delete, big);
  assert.ok(shown.includes("x".repeat(50000)) && shown.endsWith('"tail": "the end"\n}'), "the whole of a long call's arguments");
  assert.doesNotMatch(shown, /more characters/);
  assert.equal(mcpTarget({ n: 1, path: " a/b " }), " a/b ");
  assert.equal(mcpTarget({ n: 1 }), "");
});

test("the loop sends a server's tool calls to the service and asks for the ones that ask", async () => {
  const { refs } = mcpTools([server()]);
  /** @type {string[]} */
  const asked = [];
  /** @type {{ path: string, body: Record<string, unknown> }[]} */
  const sent = [];
  let n = 0;
  /** @type {import("../static/tools.js").Turn} */
  const first = { content: "" };
  const ended = await toolLoop(first, {
    stream: async (turn) => {
      if (n++ === 0) {
        turn.toolCalls = [
          { id: "c1", name: "mcp_notes_search", arguments: "{\"query\":\"q\"}" },
          { id: "c2", name: "mcp_notes_delete", arguments: "{\"id\":\"n1\"}" },
        ];
      } else turn.content = "Done.";
      return "done";
    },
    ask: async (_turn, _run, call) => { asked.push(call.name); return "refuse"; },
    call: async (path, body) => { sent.push({ path, body }); return { text: "found it", isError: false, forModel: "quoted" }; },
    next: () => /** @type {import("../static/tools.js").Turn} */ ({ content: "" }),
    changed: () => {},
    stopped: () => false,
    ctx: { mcp: refs },
    stepLimit: 5,
  });
  assert.equal(ended, "done");
  assert.deepEqual(asked, ["mcp_notes_delete"]);
  assert.deepEqual(sent, [{ path: "/ai/v1/mcp/servers/a1b2c3d4/call", body: { tool: "search", arguments: { query: "q" } } }]);
  const runs = first.runs || [];
  assert.equal(runs[0].result, "found it");
  assert.equal(runs[0].forModel, "quoted");
  assert.equal(runs[1].state, "refused");
});

test("an app's waiting call reads as Chat's own preview would", async () => {
  /** @type {import("../static/api-types").ApprovalView} */
  const a = {
    id: "ab", keyId: 3, keyName: "Claude Desktop", tool: "run_code", arguments: { language: "shell", code: "ls" },
    folder: null, runHosts: ["pypi.org"], askedAt: 0,
  };
  assert.equal(askHeadline(a), "The app with the key \"Claude Desktop\" wants to run code.");
  assert.equal(alwaysWords(a), "Allow its runs from now on");
  const { call, ctx } = askAsCall(a);
  const text = await preview(call, ctx, async () => ({}));
  assert.match(text, /^Runs this shell code in this chat's session on this computer\. It can reach pypi\.org/);
  assert.match(text, /\nls$/);

  /** @type {Record<string, unknown>[]} */
  const peeks = [];
  const w = { ...a, tool: "write_file", arguments: { path: "notes.txt", content: "new\n" }, folder: { id: "f1", path: "/home/me/work", addedAt: 0 } };
  const asWrite = askAsCall(w);
  const shown = await preview(asWrite.call, asWrite.ctx, async (_path, body) => { peeks.push(body); return { exists: true, path: "notes.txt", text: "old\n", bytes: 4 }; });
  assert.deepEqual(peeks, [{ folder: "f1", path: "notes.txt" }]);
  assert.match(shown, /^Changes notes\.txt:\n- old\n\+ new/);
  assert.equal(askHeadline({ ...a, tool: "write_file" }), "The app with the key \"Claude Desktop\" wants to write a file.");
});

test("the add form reads arguments and variables a line each", () => {
  assert.deepEqual(argLines(" -y \n\n@scope/server@1.2.3\n/path with spaces "), ["-y", "@scope/server@1.2.3", "/path with spaces"]);
  assert.deepEqual(envLines("API_KEY=abc=def\n\n TOKEN = x "), [{ name: "API_KEY", value: "abc=def" }, { name: "TOKEN", value: " x" }]);
  assert.throws(() => envLines("no equals sign"), /isn't NAME=value/);
  assert.throws(() => envLines("=value"), /isn't NAME=value/);
});

test("the config for other apps names the page's own address and the platform's command", () => {
  const w = connectSnippets("http://127.0.0.1:44449", "/mcp", "windows");
  assert.equal(w.url, "http://127.0.0.1:44449/mcp");
  const cfg = JSON.parse(w.desktop);
  assert.equal(cfg.mcpServers["6529-ai"].command, "C:\\Program Files\\6529 AI\\bin\\6529-ai-cli.exe");
  assert.deepEqual(cfg.mcpServers["6529-ai"].args, ["mcp"]);
  assert.ok(cfg.mcpServers["6529-ai"].env.AI_6529_MCP_KEY.startsWith("6529ai_"));
  assert.equal(w.code, "claude mcp add --transport http 6529-ai http://127.0.0.1:44449/mcp --header \"Authorization: Bearer 6529ai_your_app_key\"");
  const l = JSON.parse(connectSnippets("http://127.0.0.1:47213", "/mcp", "linux").desktop);
  assert.deepEqual(l.mcpServers["6529-ai"].args, ["mcp", "--url", "http://127.0.0.1:47213/mcp"], "Linux's data folder is the service's alone");
  assert.equal(platformOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"), "mac");
  assert.equal(platformOf("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"), "windows");
  assert.equal(platformOf("Mozilla/5.0 (X11; Linux x86_64)"), "linux");
});

test("a server's state says what Chat does with it", () => {
  assert.equal(serverStateWords(server()), "2 tools on, of 3. It says it is notes-server 1.2, and speaks MCP 2025-06-18.");
  assert.match(serverStateWords(server({ state: "failed", error: "no answer" })), /didn't answer: no answer\./);
  assert.match(serverStateWords(server({ state: "off", on: false })), /^Off/);
  assert.equal(serverStateWords(server({ state: "waiting" })), "Not reached yet.");
});
