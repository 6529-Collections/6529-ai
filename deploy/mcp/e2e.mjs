// MCP end to end: the official MCP TypeScript SDKs against a running
// 6529 AI's /mcp. @modelcontextprotocol/sdk speaks the 2025 versions;
// @modelcontextprotocol/client negotiates 2026-07-28 through
// server/discover. Each connects over streamable HTTP, and through
// `6529-ai-cli mcp` started as a command, the way Claude Desktop starts a
// server. This script answers each call that waits for the person through
// the management API, with the owner token from run/api.json, as the
// page's buttons do. docs/TESTING.md, "MCP with the official SDKs",
// sets it up.
//
//   AI_6529_MCP_KEY=6529ai_... node deploy/mcp/e2e.mjs NODE_MODULES DATA_DIR CLI
//
// NODE_MODULES holds the two SDKs, DATA_DIR is the service's data folder,
// and CLI is 6529-ai-cli. It needs Read web pages and A folder on, the MCP
// server on, a shared folder that holds notes.txt, and a key with the mcp
// scope. It writes and tries to delete one file per run in that folder.
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const [modules, data, cli] = process.argv.slice(2);
const key = process.env.AI_6529_MCP_KEY || "";
if (!modules || !data || !cli || !key) {
  console.error("usage: AI_6529_MCP_KEY=6529ai_... node e2e.mjs NODE_MODULES DATA_DIR CLI");
  process.exit(2);
}
const api = JSON.parse(readFileSync(`${data}/run/api.json`, "utf8"));
const base = api.url;
const require = createRequire(`${modules}/`);
const v1 = {
  Client: require("@modelcontextprotocol/sdk/client/index.js").Client,
  Http: require("@modelcontextprotocol/sdk/client/streamableHttp.js").StreamableHTTPClientTransport,
  Stdio: require("@modelcontextprotocol/sdk/client/stdio.js").StdioClientTransport,
};
const v2 = require("@modelcontextprotocol/client");
const v2stdio = require("@modelcontextprotocol/client/stdio");

const results = [];
function log(name, ok, detail) {
  results.push(ok);
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
}

async function manage(method, path, body) {
  const r = await fetch(`${base}${path}`, {
    method,
    headers: { authorization: `Bearer ${api.token}`, "content-type": "application/json" },
    body: body ? JSON.stringify(body) : undefined,
  });
  return r.json();
}

/** Answers the next call that waits for the person, once one shows. */
async function answerNext(answer) {
  for (let i = 0; i < 300; i++) {
    const v = await manage("GET", "/ai/v1/mcp/approvals");
    if (v.approvals.length) {
      const a = v.approvals[0];
      await manage("POST", `/ai/v1/mcp/approvals/${a.id}`, { answer });
      return a;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("no call waited for the person");
}

const text = (r) => (r.content || []).filter((c) => c.type === "text").map((c) => c.text).join("\n");

async function exercise(label, client) {
  const tools = (await client.listTools()).tools.map((t) => t.name).sort();
  log(`${label}: tools/list`, tools.includes("read_page") && tools.includes("write_file"), tools.join(", "));
  const page = await client.callTool({ name: "read_page", arguments: { url: "https://example.com/" } });
  const t = text(page);
  log(`${label}: read_page quotes the page as data`, !page.isError && /<<<data [0-9a-f]{8}>>>/.test(t), t.slice(0, 70));
  const listed = await client.callTool({ name: "list_files", arguments: {} });
  log(`${label}: list_files asks nobody`, !listed.isError && text(listed).includes("notes.txt"));
  const name = `${label.replace(/\W+/g, "-")}.txt`;
  const pending = client.callTool({ name: "write_file", arguments: { path: name, content: `written by ${label}\n` } }, undefined, { timeout: 120_000 });
  const asked = await answerNext("allow");
  const written = await pending;
  log(`${label}: write_file waits for the person's yes`, asked.tool === "write_file" && !written.isError, text(written));
  const refused = client.callTool({ name: "delete_file", arguments: { path: name } }, undefined, { timeout: 120_000 });
  await answerNext("refuse");
  const r = await refused;
  log(`${label}: a refused delete doesn't run`, r.isError && /refused/.test(text(r)));
}

const url = new URL(`${base}/mcp`);
const headers = { Authorization: `Bearer ${key}` };
const stdio = { command: cli, args: ["--data", data, "mcp"], env: { ...process.env, AI_6529_MCP_KEY: key }, stderr: "pipe" };

let c = new v1.Client({ name: "e2e-v1-http", version: "1" });
await c.connect(new v1.Http(url, { requestInit: { headers } }));
log("v1 HTTP: initialize", true, `${c.getServerVersion().name} ${c.getServerVersion().version}`);
await exercise("v1 HTTP", c);
await c.close();

c = new v1.Client({ name: "e2e-v1-stdio", version: "1" });
await c.connect(new v1.Stdio(stdio));
log("v1 stdio through 6529-ai-cli mcp: initialize", true);
await exercise("v1 stdio", c);
await c.close();

c = new v2.Client({ name: "e2e-v2-http", version: "2" }, { versionNegotiation: { mode: "auto" } });
await c.connect(new v2.StreamableHTTPClientTransport(url, { requestInit: { headers } }));
log("v2 HTTP: negotiates 2026-07-28", c.getNegotiatedProtocolVersion() === "2026-07-28", c.getNegotiatedProtocolVersion());
await exercise("v2 HTTP", c);
await c.close();

c = new v2.Client({ name: "e2e-v2-stdio", version: "2" }, { versionNegotiation: { mode: "auto" } });
await c.connect(new v2stdio.StdioClientTransport(stdio));
log("v2 stdio: negotiates 2026-07-28", c.getNegotiatedProtocolVersion() === "2026-07-28", c.getNegotiatedProtocolVersion());
await exercise("v2 stdio", c);
await c.close();

c = new v1.Client({ name: "e2e-bad-key", version: "1" });
try {
  await c.connect(new v1.Http(url, { requestInit: { headers: { Authorization: "Bearer 6529ai_notarealkey" } } }));
  log("a made-up key is refused", false, "it connected");
} catch (e) {
  log("a made-up key is refused", e.code === 401, `HTTP ${e.code}`);
}

const passed = results.filter(Boolean).length;
console.log(`\n${passed} of ${results.length} passed`);
process.exit(passed === results.length ? 0 : 1);
