// @ts-check
// Tests for layout rules in the page's stylesheet (ai.css) that a fault
// once broke. Node has no layout engine, so these read the rules
// themselves. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const css = readFileSync(new URL("../static/ai.css", import.meta.url), "utf8");
const html = readFileSync(new URL("../static/index.html", import.meta.url), "utf8");
/** A media query and the rules in it, one level deep, as ai.css writes them. */
const MEDIA = /@media[^{]*\{(?:[^{}]*\{[^{}]*\})*[^{}]*\}/g;

/**
 * The declarations of the first rule whose selector is exactly `selector`,
 * outside any media query, as a map of property to value.
 * @param {string} selector
 */
function rule(selector) {
  const top = css.replace(MEDIA, "");
  const at = top.split("\n").find((line) => line.startsWith(`${selector} {`));
  if (!at) throw new Error(`no rule for ${selector}`);
  const body = at.slice(at.indexOf("{") + 1, at.lastIndexOf("}"));
  /** @type {Map<string, string>} */
  const props = new Map();
  for (const decl of body.split(";")) {
    const i = decl.indexOf(":");
    if (i > 0) props.set(decl.slice(0, i).trim(), decl.slice(i + 1).trim());
  }
  return props;
}

// A first message named the chat; at 1280 pixels its list item was 454
// pixels wide in a 264-pixel sidebar, and its Rename and Delete sat outside
// it, at desktop and phone width alike.
test("a long chat title never pushes its Rename and Delete out of the sidebar", () => {
  assert.equal(rule(".ai-chatlist").get("grid-template-columns"), "minmax(0, 1fr)", "the column is the sidebar's width");
  assert.equal(rule(".ai-chatitem").get("min-width"), "0", "the row may be narrower than its title");
  const open = rule(".ai-chatopen");
  assert.equal(open.get("min-width"), "0");
  assert.equal(open.get("overflow"), "hidden");
  assert.equal(open.get("text-overflow"), "ellipsis");
  const act = rule(".ai-chatact");
  assert.equal(act.get("flex"), "none", "Rename and Delete keep their size");
  assert.equal(act.get("width"), "32px");
  // The phone's sidebar has its own width, and no media query undoes these.
  const media = (css.match(MEDIA) || []).join("\n");
  assert.match(media, /\.ai-chats \{[^}]*width: min\(84vw, 300px\)/, "the phone's sidebar is where the test expects it");
  assert.doesNotMatch(media, /\.ai-chat(list|item|open|act) \{[^}]*(grid-template-columns|min-width|flex:|width:)/);
});

// The tools note used to sit inside .ai-composebox right above the Message
// field, so both looked like lines of one text box; and without min-height: 0
// on the flex chain, short windows clipped the bottom of the composer.
test("composer notes sit outside the message box and the composer stays visible on short windows", () => {
  const composerMatch = html.match(/<form id="composer"[^>]*>([\s\S]*?)<\/form>/);
  assert.ok(composerMatch, "composer form exists");
  const composer = composerMatch ? composerMatch[1] : "";
  const notesIndex = composer.indexOf('class="ai-composenotes"');
  const boxIndex = composer.indexOf('class="ai-composebox"');
  assert.ok(notesIndex >= 0 && boxIndex > notesIndex, "notes sit above the compose box");

  const beforeBox = composer.slice(notesIndex, boxIndex);
  const insideBox = composer.slice(boxIndex);
  for (const id of ["vision-note", "upstream-note", "tools-note"]) {
    assert.match(beforeBox, new RegExp(`id="${id}"`), `${id} sits above .ai-composebox`);
    assert.doesNotMatch(insideBox, new RegExp(`id="${id}"`), `${id} is not inside .ai-composebox`);
  }
  assert.match(insideBox, /id="message-input"/, "message input sits inside .ai-composebox");

  assert.equal(rule(".ai-chat").get("min-height"), "0");
  assert.equal(rule(".ai-convo").get("min-height"), "0");
  assert.equal(rule(".ai-composer").get("flex"), "none");
  assert.ok(rule(".ai-composebox").get("border"), "compose box has a visible border");
  assert.ok(rule(".ai-composebox:focus-within").get("border-color"), "compose box has a focus border");
  assert.ok(rule(".ai-composebox:focus-within").get("box-shadow"), "compose box has a focus ring");
});
