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
