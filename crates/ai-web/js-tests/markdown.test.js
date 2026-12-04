// @ts-check
// Tests for the parts of the page that have no DOM: the Markdown renderer
// and the thinking split (markdown.js), and the model grouping
// (models.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { escapeHtml, renderMarkdown, splitThinking, splitToolCalls, toolCallNote } from "../static/markdown.js";
import { modelKind, readsImages } from "../static/models.js";

const TAGS = new Set([
  "p", "br", "strong", "em", "del", "code", "pre", "div", "span", "button", "a", "ul", "ol", "li",
  "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "hr", "table", "thead", "tbody", "tr", "th", "td",
]);
const ATTRIBUTES = new Set(["href", "target", "rel", "class", "start", "type"]);

/**
 * The renderer's promise: every tag and attribute in its output is one it
 * wrote itself, every link is http, https or mailto, and no raw < or > is
 * left in the text between tags.
 * @param {string} html
 * @param {string} source
 */
function assertSafe(html, source) {
  const tag = /<\/?([a-zA-Z0-9]+)((?:\s+[a-z-]+="[^"<>]*")*)\s*>/g;
  for (const m of html.matchAll(tag)) {
    assert.ok(TAGS.has(m[1]), `tag <${m[1]}> from ${JSON.stringify(source)}`);
    for (const a of m[2].matchAll(/([a-z-]+)="([^"]*)"/g)) {
      assert.ok(ATTRIBUTES.has(a[1]), `attribute ${a[1]} from ${JSON.stringify(source)}`);
      if (a[1] === "href") assert.match(a[2], /^(https?:\/\/|mailto:)/i, `href from ${JSON.stringify(source)}`);
    }
  }
  const text = html.replace(tag, "");
  assert.ok(!/[<>]/.test(text), `raw angle bracket from ${JSON.stringify(source)}: ${html}`);
}

test("escapeHtml escapes the five special characters", () => {
  assert.equal(escapeHtml(`<a href="x" title='y'>&</a>`), "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;&lt;/a&gt;");
});

test("HTML in model text is shown, never run", () => {
  for (const source of [
    "<script>alert(1)</script>",
    "<img src=x onerror=alert(1)>",
    "**<b>bold</b>**",
    "# <h1>heading</h1>",
    "- <li>item</li>",
    "> <iframe src=x></iframe>",
    "| <a> | b |\n| - | - |\n| <svg onload=x> | c |",
    "&lt;already escaped&gt;",
  ]) {
    const html = renderMarkdown(source);
    assertSafe(html, source);
    assert.ok(!/<(script|img|iframe|svg|b)[\s/>]/.test(html), html);
  }
  assert.match(renderMarkdown("&lt;"), /&amp;lt;/);
});

test("links accept only http, https and mailto", () => {
  const ok = renderMarkdown("[docs](https://localhost/docs) and [mail](mailto:a@localhost)");
  assert.match(ok, /<a href="https:\/\/localhost\/docs" target="_blank" rel="noopener noreferrer">docs<\/a>/);
  assert.match(ok, /<a href="mailto:a@localhost"/);
  for (const source of [
    "[x](javascript:alert(1))",
    "[x](JAVASCRIPT:alert(1))",
    "[x](data:text/html,<script>alert(1)</script>)",
    "[x](vbscript:msgbox)",
    "[x](/relative/path)",
    "[x](&#106;avascript:alert(1))",
    "![x](javascript:alert(1))",
  ]) {
    const html = renderMarkdown(source);
    assertSafe(html, source);
    assert.ok(!html.includes("<a "), `${source} became a link: ${html}`);
  }
});

test("a quote in a URL can't add an attribute", () => {
  for (const source of [
    '[a](https://localhost/" onmouseover="alert(1))',
    "[a](https://localhost/' onmouseover='alert(1))",
    'https://localhost/"onmouseover="alert(1)',
    '[a](https://localhost/ "title" onclick="x")',
  ]) {
    const html = renderMarkdown(source);
    assertSafe(html, source);
    assert.ok(!/<a [^>]*on\w+=/.test(html), html);
  }
});

test("bare URLs become links without trailing punctuation", () => {
  const html = renderMarkdown("See https://localhost/a?b=1&c=2.");
  assert.match(html, /<a href="https:\/\/localhost\/a\?b=1&amp;c=2" [^>]*>https:\/\/localhost\/a\?b=1&amp;c=2<\/a>\./);
});

test("code blocks are escaped and get a copy button", () => {
  const html = renderMarkdown("```html\n<b>x</b> & **y**\n```");
  assert.match(html, /<span>html<\/span><button type="button" class="copy-code">Copy<\/button>/);
  assert.match(html, /<pre><code>&lt;b&gt;x&lt;\/b&gt; &amp; \*\*y\*\*<\/code><\/pre>/);
  assert.ok(!html.includes("<strong>"));
});

test("a code block still streaming shows as code", () => {
  assert.match(renderMarkdown("Here:\n```js\nlet a = 1;"), /<pre><code>let a = 1;<\/code><\/pre>/);
});

test("the language name of a code block is escaped", () => {
  const html = renderMarkdown('```"><img/src=x>\nx\n```');
  assertSafe(html, "fence");
});

test("inline code keeps its text literally", () => {
  assert.equal(renderMarkdown("use `<div>` and `**not bold**`"), "<p>use <code>&lt;div&gt;</code> and <code>**not bold**</code></p>");
  assert.equal(renderMarkdown("``a ` b``"), "<p><code>a ` b</code></p>");
});

test("bold, italics and strikethrough", () => {
  assert.equal(renderMarkdown("**b** *i* _u_ ~~s~~"), "<p><strong>b</strong> <em>i</em> <em>u</em> <del>s</del></p>");
  assert.equal(renderMarkdown("snake_case_name and 2*3*4"), "<p>snake_case_name and 2*3*4</p>");
});

test("lists, nested and numbered", () => {
  assert.equal(renderMarkdown("- a\n- b\n  - c\n- d"), "<ul><li>a</li><li>b<ul><li>c</li></ul></li><li>d</li></ul>");
  assert.equal(renderMarkdown("3. three\n4. four"), '<ol start="3"><li>three</li><li>four</li></ol>');
  assert.equal(renderMarkdown("- a\n\n- b"), "<ul><li>a</li><li>b</li></ul>");
});

test("a code block inside a numbered list", () => {
  const html = renderMarkdown("1. Install:\n   ```sh\n   make\n   ```\n2. Run it");
  assert.match(html, /^<ol><li>Install:<\/li><\/ol><div class="code">/);
  assert.match(html, /<code>make<\/code>/);
  assert.match(html, /<ol start="2"><li>Run it<\/li><\/ol>$/);
});

test("headings, rules, quotes and line breaks", () => {
  assert.equal(renderMarkdown("## Title"), "<h2>Title</h2>");
  assert.equal(renderMarkdown("a\nb\n\nc"), "<p>a<br>b</p><p>c</p>");
  assert.equal(renderMarkdown("---"), "<hr>");
  assert.equal(renderMarkdown("> quoted\n> more"), "<blockquote><p>quoted<br>more</p></blockquote>");
});

test("deeply nested quotes don't recurse without end", () => {
  assertSafe(renderMarkdown(">".repeat(5000) + " x"), "quotes");
});

test("tables", () => {
  const html = renderMarkdown("| a | b |\n|:-:|--:|\n| 1 | **2** |");
  assert.equal(
    html,
    '<div class="table"><table><thead><tr><th class="align-center">a</th><th class="align-right">b</th></tr></thead>'
      + '<tbody><tr><td class="align-center">1</td><td class="align-right"><strong>2</strong></td></tr></tbody></table></div>',
  );
});

test("NUL in model text can't reach the placeholders", () => {
  const html = renderMarkdown("`x` \u00000\u0000 \u00001\u0000");
  assert.equal(html, "<p><code>x</code> 0 1</p>");
});

test("random Markdown and HTML soup always renders safely", () => {
  const pieces = [
    "<", ">", "&", '"', "'", "`", "```", "~~~", "*", "**", "_", "__", "~~", "[", "]", "(", ")", "![", "](",
    "https://localhost/a", "javascript:alert(1)", "data:x", "mailto:x", "#", "## ", "- ", "1. ", "> ", "|",
    "|-|", "---", "\n", "\n\n", " ", "   ", "a", "b", "<script>", "<img src=x onerror=y>", "\u0000", "\u00001\u0000",
    "<think>", "</think>", "onerror=", "=", ":", "\\|", "&quot;", "&#39;",
  ];
  // A fixed seed, so a failure can be reproduced.
  let seed = 6529;
  const random = () => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed / 2147483648;
  };
  for (let round = 0; round < 3000; round++) {
    let source = "";
    const length = Math.floor(random() * 40);
    for (let i = 0; i < length; i++) source += pieces[Math.floor(random() * pieces.length)];
    assertSafe(renderMarkdown(source), source);
  }
});

test("thinking in <think> tags is split from the answer", () => {
  assert.deepEqual(splitThinking("<think>plan</think>\nAnswer"), { thinking: "plan", answer: "\nAnswer", finished: true });
  assert.deepEqual(splitThinking("<think>still going"), { thinking: "still going", answer: "", finished: false });
  assert.deepEqual(splitThinking("plan</think>Answer"), { thinking: "plan", answer: "Answer", finished: true });
  assert.deepEqual(splitThinking("Use a <think> tag"), { thinking: "", answer: "Use a <think> tag", finished: true });
});

// A tester asked "what is the weather in melbourne today", and the reply
// was a call to a web search in Hermes' form, which the page showed raw.
// The page sends no tools, so llama-server leaves the call in the text.
const WEATHER_CALL = "I'll look that up.\n\n<tool_call>\n{\"name\": \"web_search\", \"arguments\": {\"query\": \"weather in Melbourne today\"}}\n</tool_call>";

test("a tool call in a reply becomes a note, and its text stays apart", () => {
  const split = splitToolCalls(WEATHER_CALL);
  assert.equal(split.text, "I'll look that up.");
  assert.equal(split.raw, WEATHER_CALL.slice(WEATHER_CALL.indexOf("<tool_call>")));
  assert.deepEqual(split.calls, [{ name: "web_search", args: { query: "weather in Melbourne today" } }]);
  assert.equal(toolCallNote(split.calls),
    "The model tried to search the web. This chat gave the model no tools, so nothing ran. Tools in Chat are in Settings.");
  assert.equal(toolCallNote(split.calls, true),
    "The model tried to search the web, but wrote the call into its reply, where the page can't run it. Try again, or pick another model.");

  // Qwen's XML form, two calls, and a call still streaming.
  const xml = "<tool_call>\n<function=fetch_page>\n<parameter=url>\nhttps://example.com/\n</parameter>\n</function>\n</tool_call>"
    + "<tool_call>\n<function=get_time>\n<parameter=zone>Australia/Melbourne</parameter>\n</function>\n</tool_call>";
  const two = splitToolCalls(xml);
  assert.equal(two.text, "");
  assert.deepEqual(two.calls.map((c) => c.name), ["fetch_page", "get_time"]);
  assert.deepEqual(two.calls[0].args, { url: "https://example.com/" });
  assert.match(toolCallNote(two.calls), /^The model tried to open a web page\./);
  assert.match(toolCallNote([{ name: "get_time", args: {} }]), /^The model tried to use a tool, get_time\./);
  const streaming = splitToolCalls("<tool_call>\n{\"name\": \"web_sea");
  assert.equal(streaming.text, "");
  assert.deepEqual(streaming.calls, []);
  assert.match(toolCallNote(streaming.calls), /^The model tried to use a tool\./);

  // Other models' markers.
  assert.deepEqual(splitToolCalls("[TOOL_CALLS][{\"name\": \"search\", \"arguments\": {\"q\": \"x\"}}]").calls,
    [{ name: "search", args: { q: "x" } }]);
  assert.equal(splitToolCalls("Sure.<|python_tag|>{\"name\": \"brave_search\", \"parameters\": {\"query\": \"x\"}}").text, "Sure.");

  // A reply with no call, such as one recorded from qwen3.5-9b, which
  // says it can't look the weather up, stays as it was.
  const plain = "I don't have access to real-time data, so I cannot tell you the current weather conditions in Melbourne.";
  assert.deepEqual(splitToolCalls(plain), { text: plain, raw: "", calls: [] });
  assert.deepEqual(splitToolCalls("Write `tool_call` in code."), { text: "Write `tool_call` in code.", raw: "", calls: [] });
});

test("models are grouped by a hint, then by name", () => {
  assert.equal(modelKind({ id: "z-image-turbo@1a2b3c4d" }), "image");
  assert.equal(modelKind({ id: "whisper-large-v3-turbo" }), "speech");
  assert.equal(modelKind({ id: "deepseek-v4.1-flash" }), "chat");
  assert.equal(modelKind({ id: "qwen3-coder-next" }), "chat");
  assert.equal(modelKind({ id: "anything", modality: "speech-to-text" }), "speech");
  assert.equal(modelKind({ id: "anything", x6529: { modality: "image" } }), "image");
  assert.equal(modelKind({ id: "z-image-chat", modality: "chat" }), "chat");
  assert.equal(modelKind({ id: "e5", type: "embeddings" }), "embeddings");
});

test("models that read images", () => {
  assert.ok(readsImages({ id: "qwen3.8-27b" }));
  assert.ok(readsImages({ id: "x", capabilities: ["completion", "multimodal"] }));
  assert.ok(readsImages({ id: "x", capabilities: { vision: true } }));
  assert.ok(!readsImages({ id: "deepseek-v4.1-flash" }));
  assert.ok(!readsImages({ id: "x", capabilities: { vision: false } }));
});
