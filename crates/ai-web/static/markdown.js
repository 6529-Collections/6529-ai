// @ts-check
// Markdown for model replies, and the split of a reply's thinking from its
// answer. No DOM, so Node tests it.
//
// Model output is untrusted. Every piece of it is escaped before any markup
// is added, and the renderer only ever adds its own fixed tags, so nothing
// the model writes can become an element or an attribute.

/** @type {Record<string, string>} */
const HTML_ESCAPES = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };

/**
 * The text with the five characters HTML treats as markup escaped.
 * @param {unknown} text
 * @returns {string}
 */
export function escapeHtml(text) {
  return String(text).replace(/[&<>"']/g, (c) => HTML_ESCAPES[c]);
}

const FENCE = /^(\s*)(`{3,}|~{3,})[ \t]*([^\s`]*)[^`]*$/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^\s{0,3}([-*_])(?:[ \t]*\1){2,}\s*$/;
const QUOTE = /^\s{0,3}>\s?(.*)$/;
const LIST_ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const TABLE_DIVIDER = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
// Blockquotes render their contents recursively; this caps the depth so a
// reply full of ">" can't exhaust the stack.
const MAX_QUOTE_DEPTH = 6;

/**
 * HTML for Markdown `source`, built only from the renderer's own tags.
 * @param {unknown} source
 * @param {number} [depth] How many blockquotes deep this call is.
 * @returns {string}
 */
export function renderMarkdown(source, depth = 0) {
  // NUL marks placeholders in renderInline, so it can't come from the model.
  const lines = String(source).replace(/\u0000/g, "").replace(/\r\n?/g, "\n").split("\n");
  /** @type {string[]} */
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.trim() === "") {
      i++;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      i = readFence(lines, i, fence, out);
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      const level = heading[1].length;
      out.push(`<h${level}>${renderInline(heading[2])}</h${level}>`);
      i++;
      continue;
    }
    if (RULE.test(line)) {
      out.push("<hr>");
      i++;
      continue;
    }
    if (QUOTE.test(line)) {
      /** @type {string[]} */
      const inner = [];
      for (let quote = QUOTE.exec(lines[i]); quote; quote = i < lines.length ? QUOTE.exec(lines[i]) : null) {
        inner.push(quote[1]);
        i++;
      }
      const body = depth < MAX_QUOTE_DEPTH
        ? renderMarkdown(inner.join("\n"), depth + 1)
        : `<p>${renderLines(inner)}</p>`;
      out.push(`<blockquote>${body}</blockquote>`);
      continue;
    }
    if (isTableStart(lines, i)) {
      i = readTable(lines, i, out);
      continue;
    }
    if (LIST_ITEM.test(line)) {
      i = readList(lines, i, out);
      continue;
    }
    const para = [line.trim()];
    i++;
    while (i < lines.length && lines[i].trim() !== "" && !startsBlock(lines, i)) para.push(lines[i++].trim());
    out.push(`<p>${renderLines(para)}</p>`);
  }
  return out.join("");
}

/**
 * @param {string[]} lines
 * @param {number} i
 */
function startsBlock(lines, i) {
  const line = lines[i];
  return FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line)
    || LIST_ITEM.test(line) || isTableStart(lines, i);
}

/**
 * Chat replies use single line breaks on purpose, so they are kept.
 * @param {string[]} lines
 */
function renderLines(lines) {
  return renderInline(lines.join("\n")).replace(/\n/g, "<br>");
}

/**
 * @param {string[]} lines
 * @param {number} start
 * @param {RegExpExecArray} match
 * @param {string[]} out
 * @returns {number} The first line after the block.
 */
function readFence(lines, start, match, out) {
  const indent = match[1].length;
  const marker = match[2];
  const close = new RegExp(`^\\s*${marker[0] === "`" ? "`" : "~"}{${marker.length},}\\s*$`);
  const body = [];
  let i = start + 1;
  while (i < lines.length && !close.test(lines[i])) {
    // Fences inside list items are indented; drop that indent from the code.
    body.push(lines[i].replace(new RegExp(`^ {0,${indent}}`), ""));
    i++;
  }
  out.push(codeBlock(body.join("\n"), match[3].slice(0, 32)));
  // A fence the stream hasn't closed yet still shows as code.
  return Math.min(i + 1, lines.length);
}

/**
 * @param {string} code
 * @param {string} lang
 */
function codeBlock(code, lang) {
  return '<div class="code"><div class="code-head">'
    + `<span>${escapeHtml(lang)}</span><button type="button" class="copy-code">Copy</button></div>`
    + `<pre><code>${escapeHtml(code)}</code></pre></div>`;
}

/** @typedef {{ indent: number, ordered: boolean, number: number, text: string }} ListItem */

/**
 * @param {string[]} lines
 * @param {number} start
 * @param {string[]} out
 * @returns {number} The first line after the list.
 */
function readList(lines, start, out) {
  /** @type {ListItem[]} */
  const items = [];
  let i = start;
  while (i < lines.length) {
    const line = lines[i];
    const item = LIST_ITEM.exec(line);
    if (item && !RULE.test(line)) {
      items.push({
        indent: item[1].replace(/\t/g, "    ").length,
        ordered: /\d/.test(item[2]),
        number: parseInt(item[2], 10),
        text: item[3],
      });
      i++;
      continue;
    }
    if (line.trim() === "") {
      // A blank line ends the list unless the list carries on after it.
      const next = lines[i + 1];
      const carriesOn = next !== undefined && !FENCE.test(next)
        && ((LIST_ITEM.test(next) && !RULE.test(next)) || /^\s{2,}\S/.test(next));
      if (!carriesOn) break;
      i++;
      continue;
    }
    // An indented code fence ends the list so the main loop draws the code;
    // the numbering then carries on through the "start" attribute.
    if (/^\s+\S/.test(line) && !FENCE.test(line) && items.length) {
      items[items.length - 1].text += "\n" + line.trim();
      i++;
      continue;
    }
    break;
  }
  out.push(buildList(items));
  return i;
}

/** @param {ListItem[]} items */
function buildList(items) {
  let html = "";
  /** @type {{ indent: number, tag: string }[]} */
  const open = [];
  const closeLast = () => {
    const last = open.pop();
    if (last) html += `</li></${last.tag}>`;
  };
  for (const item of items) {
    const tag = item.ordered ? "ol" : "ul";
    while (open.length && item.indent < open[open.length - 1].indent) closeLast();
    const top = open[open.length - 1];
    if (!top || item.indent > top.indent) {
      const start = item.ordered && item.number !== 1 ? ` start="${item.number}"` : "";
      html += `<${tag}${start}>`;
      open.push({ indent: item.indent, tag });
    } else {
      html += "</li>";
      if (top.tag !== tag) {
        html += `</${top.tag}><${tag}>`;
        top.tag = tag;
      }
    }
    html += `<li>${renderLines(item.text.split("\n"))}`;
  }
  while (open.length) closeLast();
  return html;
}

/**
 * @param {string[]} lines
 * @param {number} i
 */
function isTableStart(lines, i) {
  const next = lines[i + 1];
  return lines[i].includes("|") && next !== undefined && next.includes("|") && next.includes("-")
    && TABLE_DIVIDER.test(next);
}

/** @param {string} line */
function splitRow(line) {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  // \u0001 stands in for an escaped pipe while the row is split.
  return row.replace(/\\\|/g, "\u0001").split("|").map((cell) => cell.trim().replace(/\u0001/g, "|"));
}

/**
 * @param {string[]} lines
 * @param {number} start
 * @param {string[]} out
 * @returns {number} The first line after the table.
 */
function readTable(lines, start, out) {
  const head = splitRow(lines[start]);
  const aligns = splitRow(lines[start + 1]).map((cell) => {
    if (cell.startsWith(":") && cell.endsWith(":")) return "center";
    return cell.endsWith(":") ? "right" : "";
  });
  /**
   * @param {string} tag
   * @param {string} text
   * @param {number} col
   */
  const cell = (tag, text, col) => {
    const align = aligns[col] ? ` class="align-${aligns[col]}"` : "";
    return `<${tag}${align}>${renderInline(text)}</${tag}>`;
  };
  let html = '<div class="table"><table><thead><tr>' + head.map((t, c) => cell("th", t, c)).join("") + "</tr></thead><tbody>";
  let i = start + 2;
  while (i < lines.length && lines[i].includes("|") && lines[i].trim() !== "") {
    const row = splitRow(lines[i++]);
    html += "<tr>" + head.map((_, c) => cell("td", row[c] || "", c)).join("") + "</tr>";
  }
  out.push(html + "</tbody></table></div>");
  return i;
}

/**
 * Only these link targets become links; anything else (javascript:, data:,
 * relative paths) stays as plain text.
 * @param {string} url
 * @returns {string | null}
 */
function safeHref(url) {
  return /^(https?:\/\/[^/\s]|mailto:[^\s])/i.test(url) ? url : null;
}

/**
 * @param {string} href Already escaped and checked by safeHref.
 * @param {string} label Already HTML.
 */
function link(href, label) {
  return `<a href="${href}" target="_blank" rel="noopener noreferrer">${label}</a>`;
}

/**
 * @param {string} text
 * @returns {string}
 */
function renderInline(text) {
  // Finished pieces of HTML wait in `saved` behind a NUL-delimited number,
  // so later steps can't reach into them.
  /** @type {string[]} */
  const saved = [];
  /** @param {string} html */
  const keep = (html) => `\u0000${saved.push(html) - 1}\u0000`;

  let s = String(text).replace(/\u0000/g, "");
  s = s.replace(/(`+)([^`]|[^`][\s\S]*?[^`])\1(?!`)/g, (_, _ticks, code) => keep(`<code>${escapeHtml(code)}</code>`));
  s = escapeHtml(s);
  // The text is escaped by now, so a URL can't hold a raw quote or angle bracket.
  s = s.replace(/\[([^\]\n]+)\]\(\s*([^\s)]+)(?:\s+&quot;[^\n]*?&quot;)?\s*\)/g, (whole, label, url) => {
    const href = safeHref(url);
    return href ? keep(link(href, emphasis(label))) : whole;
  });
  s = s.replace(/https?:\/\/[^\s<\u0000]+/gi, (found) => {
    let url = found;
    let tail = "";
    const quote = url.search(/&quot;|&#39;|&gt;/);
    if (quote !== -1) {
      tail = url.slice(quote);
      url = url.slice(0, quote);
    }
    const punct = /[.,:!?)\]]+$/.exec(url);
    if (punct) {
      tail = punct[0] + tail;
      url = url.slice(0, -punct[0].length);
    }
    return safeHref(url) ? keep(link(url, url)) + tail : found;
  });
  s = emphasis(s);
  for (let pass = 0; pass < 4 && s.includes("\u0000"); pass++) {
    s = s.replace(/\u0000(\d+)\u0000/g, (_, n) => saved[Number(n)] || "");
  }
  return s;
}

/** @param {string} s */
function emphasis(s) {
  return s
    .replace(/\*\*(?=\S)([\s\S]*?\S)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|[^\w])__(?=\S)([\s\S]*?\S)__(?!\w)/g, "$1<strong>$2</strong>")
    .replace(/~~(?=\S)([\s\S]*?\S)~~/g, "<del>$1</del>")
    .replace(/(^|[^*\w])\*(?=[^\s*])([\s\S]*?[^\s*])\*(?![*\w])/g, "$1<em>$2</em>")
    .replace(/(^|[^\w])_(?=[^\s_])([\s\S]*?[^\s_])_(?!\w)/g, "$1<em>$2</em>");
}

/**
 * A reply split into the model's thinking and its answer. Some models write
 * their reasoning inside <think> tags in the reply itself. Some chat
 * templates open the tag in the prompt, so the reply only closes it.
 * @param {unknown} text
 * @returns {{ thinking: string, answer: string, finished: boolean }}
 */
export function splitThinking(text) {
  const content = String(text);
  const open = content.indexOf("<think>");
  const close = content.indexOf("</think>");
  if (open !== -1 && content.slice(0, open).trim() === "") {
    if (close === -1) return { thinking: content.slice(open + 7), answer: "", finished: false };
    return { thinking: content.slice(open + 7, close), answer: content.slice(close + 8), finished: true };
  }
  if (open === -1 && close !== -1) {
    return { thinking: content.slice(0, close), answer: content.slice(close + 8), finished: true };
  }
  return { thinking: "", answer: content, finished: true };
}

/**
 * How models write a call to a tool into their reply: the opening marker,
 * and the closing one, or null when the call runs to the end. The chat
 * page sends no tools, so llama-server leaves such a call in the reply's
 * text instead of parsing it into `tool_calls`.
 * @type {Array<[string, string | null]>}
 */
const TOOL_MARKS = [
  ["<tool_call>", "</tool_call>"],
  ["<function_call>", "</function_call>"],
  ["<|tool_calls_section_begin|>", "<|tool_calls_section_end|>"],
  ["<|tool_call_begin|>", "<|tool_call_end|>"],
  ["<｜tool▁calls▁begin｜>", "<｜tool▁calls▁end｜>"],
  ["[TOOL_CALLS]", null],
  ["<|python_tag|>", null],
];

/**
 * One call's tool name and arguments, from its text: a JSON object with
 * `name` and `arguments` or `parameters`, or `<function=NAME>` with
 * `<parameter=KEY>VALUE</parameter>` lines. Empty when neither reads.
 * @param {string} body
 * @returns {{ name: string, args: Record<string, unknown> }}
 */
function readCall(body) {
  const text = body.trim();
  try {
    const parsed = JSON.parse(text);
    const call = Array.isArray(parsed) ? parsed[0] : parsed;
    if (call && typeof call === "object") {
      const name = typeof call.name === "string" ? call.name : "";
      const raw = call.arguments ?? call.parameters ?? {};
      const args = typeof raw === "string" ? JSON.parse(raw) : raw;
      return { name, args: args && typeof args === "object" ? args : {} };
    }
  } catch {
    // Not JSON: try the XML form below.
  }
  const fn = /<function=([^>\s]+)>/.exec(text);
  /** @type {Record<string, unknown>} */
  const args = {};
  for (const m of text.matchAll(/<parameter=([^>\s]+)>([\s\S]*?)<\/parameter>/g)) args[m[1]] = m[2].trim();
  return { name: fn ? fn[1] : "", args };
}

/**
 * A reply split into its text and the tool calls the model wrote after
 * it. `raw` is the calls' text as the model sent it, or "" for none; a
 * call that is still streaming has no closing marker yet.
 * @param {unknown} text
 * @returns {{ text: string, raw: string, calls: Array<{ name: string, args: Record<string, unknown> }> }}
 */
export function splitToolCalls(text) {
  const content = String(text);
  let at = -1;
  for (const [open] of TOOL_MARKS) {
    const i = content.indexOf(open);
    if (i !== -1 && (at === -1 || i < at)) at = i;
  }
  if (at === -1) return { text: content, raw: "", calls: [] };
  const raw = content.slice(at);
  const calls = [];
  for (const [open, close] of TOOL_MARKS) {
    let from = raw.indexOf(open);
    while (from !== -1) {
      const start = from + open.length;
      const end = close ? raw.indexOf(close, start) : -1;
      const call = readCall(raw.slice(start, end === -1 ? raw.length : end));
      if (call.name || Object.keys(call.args).length) calls.push(call);
      from = end === -1 ? -1 : raw.indexOf(open, end + (close || "").length);
    }
  }
  return { text: content.slice(0, at).trimEnd(), raw, calls };
}

/**
 * What the page says in place of tool calls it can't run: calls written
 * into a reply's text, when the chat gave the model no tools, or when it
 * did and the server left the call in the text unparsed.
 * @param {Array<{ name: string, args: Record<string, unknown> }>} calls
 * @param {boolean} [offered] Whether the chat gave the model tools.
 */
export function toolCallNote(calls, offered = false) {
  const names = [...new Set(calls.map((c) => c.name).filter(Boolean))];
  const keys = calls.flatMap((c) => Object.keys(c.args));
  const said = names.join(" ").toLowerCase();
  let tried = "The model tried to use a tool";
  if (/search/.test(said) || keys.includes("query") || keys.includes("q")) tried = "The model tried to search the web";
  else if (/fetch|browse|open|url|visit/.test(said) || keys.includes("url")) tried = "The model tried to open a web page";
  else if (names.length) tried = `The model tried to use a tool, ${names.join(", ")}`;
  if (offered) return `${tried}, but wrote the call into its reply, where the page can't run it. Try again, or pick another model.`;
  return `${tried}. This chat gave the model no tools, so nothing ran. Tools in Chat are in Settings.`;
}
