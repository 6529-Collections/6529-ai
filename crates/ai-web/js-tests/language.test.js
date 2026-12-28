// @ts-check
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { languages } from "../static/languages.js";
import { fill, messagesFor, resolveLanguage, tr, validMessage } from "../static/language.js";

/** @param {string} file */
const read = (file) => readFileSync(new URL("../static/" + file, import.meta.url), "utf8");

test("an explicit language takes precedence over the browser", () => {
  for (const tag of Object.keys(languages)) {
    assert.equal(resolveLanguage(tag, ["ja"]), tag);
    assert.equal(resolveLanguage("", [tag]), tag);
  }
  assert.equal(resolveLanguage("__proto__", ["bad value", "pt-PT"]), "pt-BR");
  assert.equal(resolveLanguage("../fr-FR", ["fr-CA"]), "fr-FR");
  assert.equal(resolveLanguage("", ["en-GB-u-ca-iso8601"]), "en-GB");
  assert.equal(resolveLanguage("", ["zh-TW"]), "zh-Hant");
  assert.equal(resolveLanguage("", ["zh-CN"]), "zh-Hans");
  assert.equal(resolveLanguage("", []), "en-US");
  assert.equal(resolveLanguage("", ["und"]), "en-US");
});

test("a translation can move values, never add, drop or repeat them", () => {
  const source = "Call {v1} at {v2}";
  assert.ok(validMessage(source, "{v2} {v1}"));
  assert.ok(validMessage("Run 6529-ai-cli open", "Lancez 6529-ai-cli open"));
  assert.equal(validMessage("Run 6529-ai-cli open", "Lancez 6529-ai-cli"), false);
  assert.equal(validMessage("{v1} $fake6529", "{v1} ETH"), false);
  assert.equal(validMessage("Wait 60 seconds", "Attendez 600 secondes"), false);
  assert.equal(validMessage("Set HTTPS_PROXY", "Réglez HTTP_PROXY"), false);
  assert.equal(validMessage("Use keys/upstream-{v3}.key", "Utilisez keys/other-{v3}.key"), false);
  for (const text of ["", " ", "{v1}", "{v2} {v2}", "{v2} {v1} {v3}", "{v1} {v2} {other}", "{v1}\u202e{v2}"]) {
    assert.equal(validMessage(source, text), false);
  }
  assert.equal(fill("{v2} {v1}", ["{v2}", "a$&b"], false), "a$&b {v2}");
  assert.equal(fill("{v1}", ["0x1234"], true), "\u20680x1234\u2069");
  assert.equal(fill("{v1}", [""], true), "");
  assert.equal(tr`Send ${"$& {v2}"} to ${"test"}`, "Send $& {v2} to test");
  assert.equal(tr("  unknown source "), "  unknown source ");
});

test("only local catalogs are loaded, without credentials, and invalid entries fall back", async () => {
  /** @type {string[]} */
  const paths = [];
  /** @type {typeof fetch} */
  const load = async (url, options) => {
    assert.equal(options?.credentials, "omit");
    paths.push(String(url));
    return Response.json(url === "/locales/en-US.json"
      ? { valid: "Send", invalid: "From {v1}", missing: "Cancel" }
      : { valid: "Envoyer", invalid: "De" });
  };
  assert.equal((await messagesFor("../../asset", load)).size, 0);
  assert.equal((await messagesFor("en-US", load)).size, 0);
  assert.deepEqual(paths, []);
  assert.deepEqual([...(await messagesFor("fr-FR", load))], [["Send", "Envoyer"]]);
  assert.deepEqual(paths, ["/locales/en-US.json", "/locales/fr-FR.json"]);
  assert.equal((await messagesFor("fr-FR", async () => new Response("", { status: 404 }))).size, 0);
  assert.equal((await messagesFor("fr-FR", async () => new Response("not JSON"))).size, 0);
});

test("each picker language has a flag, labels, direction and a complete local catalog", () => {
  const flags = read("language-flags.svg");
  const english = JSON.parse(read("locales/en-US.json"));
  const keys = Object.keys(english).sort();
  assert.equal(new Set(Object.values(english)).size, keys.length);
  for (const [tag, copy] of Object.entries(languages)) {
    assert.ok(flags.includes(`<symbol id="${tag}"`), tag);
    assert.equal(copy.dir, ["ar", "he-IL", "fa-IR", "ur-PK"].includes(tag) ? "rtl" : "ltr", tag);
    for (const label of Object.values(copy)) assert.ok(label.trim(), tag);
    const dict = JSON.parse(read("locales/" + tag + ".json"));
    assert.deepEqual(Object.keys(dict).sort(), keys, tag);
    for (const key of keys) assert.ok(validMessage(english[key], dict[key]), tag + " " + key);
  }
});
