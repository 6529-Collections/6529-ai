// @ts-check
// Keys: the app keys, and API keys in gateway mode, that can use this
// server; a form to make one, shown once; and revoking one. Laid out as
// the validator's Keys page: the keys in the main column, and a side
// column with the holder's 6529 account (account.js) and this browser's
// sign-in. A change to the account takes the screen while it is open.
// The account exists for serving on the network, so it stays out while
// the config hides the network from the page.

import { tr } from "./language.js";
import { accountCards, changePage, changing } from "./account.js";
import { callJson } from "./api.js";
import { MAX_KEY_DAYS, formatUtc, keyBody, keyState } from "./format.js";
import { openKeyDialog } from "./key.js";
import { $, el, events, flash, icon, onView, shownView, state } from "./page.js";
import { answerBlock, card, copyRow, errorRow, facts, field, signInGate, pressed } from "./ui.js";

/**
 * @typedef {import("./api-types").AppKey} AppKey
 * @typedef {import("./api-types").List<AppKey>} KeyList
 * @typedef {import("./api-types").CreatedKeyReply} CreatedKeyReply
 */

/** The key made last, until Done: the API shows it this once. @type {CreatedKeyReply | null} */
let fresh = null;
let drawing = 0;

/** @type {Record<ReturnType<typeof keyState>, [string, string]>} */
const STATE_CHIP = { live: ["rolechip signer", tr("Live")], expired: ["rolechip", tr("Expired")], revoked: ["rolechip excluded", tr("Revoked")] };

/** @param {AppKey} key */
function keyItem(key) {
  const now = Date.now() / 1000;
  const st = keyState(key, now);
  const [chip, word] = STATE_CHIP[st];
  const said = el("div", { className: "kwt" });
  const act = el("div", { className: "kact" });
  if (st !== "revoked") {
    const revoke = el("button", { type: "button", className: "btn btn-sm btn-danger kstop" }, icon("stop", ""), el("span", { textContent: tr("Revoke") }));
    revoke.addEventListener("click", () => {
      if (!confirm(tr`Revoke the key "${key.name}"? Apps that use it lose access at once, and a revoked key can't be used again.`)) return;
      pressed(revoke, async () => {
        try {
          /** @type {AppKey} */
          const done = await callJson(`/ai/v1/keys/${key.id}`, "DELETE");
          if (fresh && fresh.id === done.id) fresh = null;
          flash(tr`The key "${done.name}" is revoked.`);
          draw();
        } catch (err) {
          said.replaceChildren(errorRow(err));
        }
      });
    });
    act.append(revoke);
  }
  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("key", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { textContent: key.name }), el("span", { className: chip, textContent: word })),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: tr`Key ${key.id}, ${key.models === null ? tr("every model") : key.models.join(", ") || tr("no model")}` }))),
    act,
    el("div", { className: "kdays" }, facts([
      [tr("Web origins"), key.origins.length ? key.origins.join(", ") : tr("None")],
      [tr("Sessions"), key.sessions ? tr("Starts VM and hosting sessions here, and reaches only those it started") : tr("No")],
      ["MCP", key.mcp ? tr("Uses this computer's tools at /mcp; writes, deletes and code wait for your yes") : tr("No")],
      [tr("Made"), formatUtc(key.createdAt * 1000)],
      [st === "expired" ? tr("Expired") : tr("Expires"), formatUtc(key.expiresAt * 1000)],
      ...(key.revokedAt !== null ? [/** @type {[string, string]} */ ([tr("Revoked"), formatUtc(key.revokedAt * 1000)])] : []),
    ])),
    said);
}

function makeForm() {
  const name = el("input", { id: "newkey-name", type: "text", autocomplete: "off", maxLength: 120, placeholder: tr("The app that uses it") });
  const models = el("input", { id: "newkey-models", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("Every model") });
  const days = el("input", { id: "newkey-days", type: "number", min: "1", max: String(MAX_KEY_DAYS), step: "1", value: "30", inputMode: "numeric" });
  const origins = el("input", { id: "newkey-origins", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("None") });
  const sessions = el("input", { id: "newkey-sessions", type: "checkbox" });
  const mcp = el("input", { id: "newkey-mcp", type: "checkbox" });
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Make the key") }));
  const ids = state.models.map((m) => m.id);
  const form = el("form", { className: "ai-form" },
    field(tr("Name"), name, null),
    field(tr("Models"), models, tr`Model IDs, separated by commas. Empty for every model, including ones added later.${ids.length ? tr` This server has ${ids.join(", ")}.` : ""}`),
    field(tr("Days"), days, tr`1 to ${MAX_KEY_DAYS}.`),
    field(tr("Web origins"), origins, tr("A web page can use the key only from an origin listed here, such as http://127.0.0.1:3000. Programs that aren't web pages aren't limited by it.")),
    el("label", { className: "ai-check", htmlFor: "newkey-sessions" }, sessions,
      el("span", { textContent: tr("Sessions: the key may start VM and hosting sessions on this computer, run commands in them, and change the hosts they reach. It reaches only the sessions it started, and gives none a credential route.") })),
    el("label", { className: "ai-check", htmlFor: "newkey-mcp" }, mcp,
      el("span", { textContent: tr("MCP: the key may use this computer's tools at /mcp, the ones on under MCP in Settings. Each write, delete and run of code waits for your yes.") })),
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      let body;
      try {
        body = keyBody({ name: name.value, models: models.value, days: days.value, origins: origins.value, sessions: sessions.checked, mcp: mcp.checked });
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      try {
        fresh = await callJson("/ai/v1/keys", "POST", body);
        await draw();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return card(tr("Make a key"), form);
}

/** @param {CreatedKeyReply} made */
function freshCard(made) {
  const done = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("check", ""), el("span", { textContent: tr("Done") }));
  done.addEventListener("click", () => { fresh = null; draw(); });
  return el("div", { className: "card you" },
    el("span", { className: "label", textContent: tr`Your new key, "${made.name}"` }),
    copyRow(made.key, tr("the new key")),
    el("p", { className: "small mt12", textContent: tr("This is the only time the page shows it. The service keeps only its SHA-256.") }),
    el("p", { className: "cap", textContent: tr`It expires ${formatUtc(made.expiresAt * 1000)}.` }),
    el("div", { className: "btns mt16" }, done));
}

/** The side column's card: how this browser calls the API. */
function browserCard() {
  const change = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("key", ""), el("span", { textContent: tr("Change the app key") }));
  change.addEventListener("click", openKeyDialog);
  return el("div", { className: "card" },
    el("span", { className: "label", textContent: tr("This browser") }),
    facts([[tr("Signed in"), state.session.authenticated ? tr("Yes") : tr("No")], [tr("App key"), state.key ? tr("Saved") : tr("None")]], false),
    el("p", { className: "cap mt8", textContent: tr("An app key stays in this browser until you remove it.") }),
    el("div", { className: "btns mt16" }, change));
}

/**
 * The account's cards, or why they didn't load.
 * @returns {Promise<{ acct: import("./api-types").AccountReply | null, cards: import("./page.js").Child[] }>}
 */
async function readAccount() {
  if (!state.network) return { acct: null, cards: [] };
  try {
    /** @type {import("./api-types").AccountReply} */
    const acct = await callJson("/ai/v1/account");
    return { acct, cards: accountCards(acct, draw) };
  } catch (err) {
    return { acct: null, cards: [el("div", { className: "card" }, el("span", { className: "label", textContent: tr("Your 6529 account") }), errorRow(err))] };
  }
}

async function draw() {
  const root = $("#keys-root", HTMLElement);
  const mine = ++drawing;
  if (!root.firstChild) root.append(el("p", { className: "loading", textContent: tr("Reading the keys...") }));
  /** @type {KeyList} */
  let list;
  let account;
  try {
    [list, account] = await Promise.all([callJson("/ai/v1/keys"), readAccount()]);
  } catch (err) {
    if (mine !== drawing) return;
    const gate = signInGate(err, tr("Keys"));
    root.replaceChildren(gate || el("div", {}, answerBlock({ eyebrow: tr("Keys"), headline: tr("The keys didn't load.") }), errorRow(err)),
      el("div", { className: "mt20 ai-side" }, browserCard()));
    return;
  }
  if (mine !== drawing) return;
  // A change to the account, from its wallet, takes the screen.
  if (changing() && account.acct) {
    root.replaceChildren(changePage(account.acct, draw));
    return;
  }
  const now = Date.now() / 1000;
  const live = list.data.filter((k) => keyState(k, now) === "live").length;
  const items = [...list.data].reverse().map(keyItem);
  root.replaceChildren(
    answerBlock({
      eyebrow: tr("Keys"),
      headline: !list.data.length ? tr("No app keys yet.") : !live ? tr("No key can use this server.") : tr`${live} ${live === 1 ? tr("key") : tr("keys")} can use this server.`,
      lede: tr`An app key lets one app on this computer use the models it names, for up to ${MAX_KEY_DAYS} days.`,
    }),
    el("div", { className: "split keyssplit" },
      el("div", {},
        fresh ? freshCard(fresh) : null,
        card(tr("App keys"),
          items.length ? el("div", { className: "keylist" }, ...items) : el("p", { className: "cap", textContent: tr("None yet.") }),
          el("p", { className: "cap mt12", textContent: tr("App keys, and API keys in gateway mode, are one list. The owner token isn't in it.") })),
        makeForm()),
      el("aside", { className: "ai-side" }, ...account.cards, browserCard())));
}

export function startKeys() {
  onView("keys", { show: () => { draw(); }, hide: () => { drawing++; } });
  events.addEventListener("key", () => { if (shownView() === "keys") draw(); });
  events.addEventListener("models", () => { if (shownView() === "keys" && !changing() && !document.querySelector("#keys-root form :focus")) draw(); });
}
