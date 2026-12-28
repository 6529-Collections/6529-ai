// @ts-check
// This browser's settings: its sign-in, the app key it keeps and sends,
// the theme, and the models the server lists for it.

import { tr } from "./language.js";
import { ApiError, SIGN_IN, api, callJson, errorText } from "./api.js";
import { MODEL_KINDS, NETWORK_MARK, asObject, callsTools, modelKind, modelName, onNetwork, readsImages, retiredOf, takesNoPrompt, upstreamOf, usable } from "./models.js";
import { $, STORE_KEY, canCall, el, events, flash, forgetSession, hideFlash, icon, keepSession, readStored, setKeyState, setTheme, state, storedSession, themeChoice, writeStored } from "./page.js";

/** @typedef {import("./models.js").ModelInfo} ModelInfo */

/** App keys start with this; the owner token never does. */
export const APP_KEY_PREFIX = "6529ai_";

/**
 * Why the page won't keep `text`: it keeps app keys only. The owner token
 * stays in run/api.json, and the page signs in with a one-time link.
 * @param {string} text
 * @returns {string | null} Why it is refused, or null.
 */
export function keyProblem(text) {
  const t = text.trim();
  if (!t || t.startsWith(APP_KEY_PREFIX)) return null;
  return tr`That isn't an app key: app keys start with ${APP_KEY_PREFIX}. The page doesn't keep the owner token. ${SIGN_IN}`;
}

export function openKeyDialog() {
  const input = $("#key-input", HTMLInputElement);
  input.value = state.key;
  $("#key-error", HTMLElement).hidden = true;
  renderSession();
  showKey(false);
  renderModelGroups();
  renderThemeChoice();
  const dialog = $("#key-dialog", HTMLDialogElement);
  if (!dialog.open) dialog.showModal();
  input.focus();
}

/** @param {boolean} shown */
function showKey(shown) {
  $("#key-input", HTMLInputElement).type = shown ? "text" : "password";
  const eye = $("#key-show", HTMLButtonElement);
  eye.setAttribute("aria-pressed", String(shown));
  eye.setAttribute("aria-label", shown ? tr("Hide the key") : tr("Show the key"));
}

/** @param {SubmitEvent} event */
function saveKey(event) {
  event.preventDefault();
  const why = keyProblem($("#key-input", HTMLInputElement).value);
  const err = $("#key-error", HTMLElement);
  err.hidden = !why;
  err.replaceChildren(icon("alert", "g bad"), el("span", { textContent: why || "" }));
  if (why) return;
  state.key = $("#key-input", HTMLInputElement).value.trim();
  writeStored(STORE_KEY, state.key || null);
  hideFlash();
  $("#key-dialog", HTMLDialogElement).close();
  events.dispatchEvent(new Event("key"));
  loadModels();
}

function removeKey() {
  state.key = "";
  $("#key-input", HTMLInputElement).value = "";
  writeStored(STORE_KEY, null);
  setKeyState(calm());
  events.dispatchEvent(new Event("key"));
  flash(tr("The key was removed from this browser."));
}

/** The pill's state once the models answered. */
const calm = () => (state.key ? "ok" : state.session.authenticated ? "signedin" : "none");

/** What the page says when a sign-in link doesn't work. */
export const LINK_REFUSED = tr("That sign-in link was used already, or is more than 24 hours old. Run 6529-ai-cli open for a new one.");

/**
 * The token of a sign-in link, from the address's `#signin=...`, where
 * GET /login sends the browser: 64 hex digits, or null.
 * @param {string} hash
 * @returns {string | null}
 */
export function linkToken(hash) {
  const m = /^#signin=([0-9a-f]{64})$/.exec(hash);
  return m ? m[1] : null;
}

/**
 * Signs this browser in with a link's token, which works once. The session
 * it opens stays in this page's storage.
 * @param {string} token
 */
export async function signInWith(token) {
  try {
    /** @type {import("./api-types").SignInReply} */
    const r = await callJson("/ai/v1/session/login", "POST", { token });
    keepSession(r.session, r.csrf);
  } catch (err) {
    const refused = err instanceof ApiError && err.code === "login_refused";
    flash(refused ? LINK_REFUSED : errorText(err, tr("The sign-in link could not be used.")), { bad: true });
  }
}

/** Reads whether this browser is signed in, and its CSRF token. */
export async function readSession() {
  const id = state.session.id || storedSession();
  state.session = { authenticated: false, csrf: null, id };
  try {
    /** @type {import("./api-types").SessionReply} */
    const s = await callJson("/ai/v1/session");
    state.network = s.network;
    // A kept session the service no longer knows is forgotten.
    if (s.csrf) state.session = { authenticated: true, csrf: s.csrf, id };
    else if (id) forgetSession();
  } catch {
    // The API didn't answer: the session stays kept for the next try.
  }
}

/** The dialog's sign-in line, and Sign out when signed in. */
function renderSession() {
  $("#session-line", HTMLElement).textContent = state.session.authenticated
    ? tr("Signed in. The sign-in lasts 7 days, or until you sign out.")
    : tr`Not signed in. ${SIGN_IN}`;
  $("#session-out", HTMLButtonElement).hidden = !state.session.authenticated;
}

async function signOut() {
  try {
    await callJson("/ai/v1/session/logout", "POST");
  } catch {
    // Signed out either way: the page forgets the session.
  }
  forgetSession();
  renderSession();
  events.dispatchEvent(new Event("key"));
  flash(tr("This browser is signed out."));
  loadModels();
}

/** Reads the server's models for the saved key or the session. */
export async function loadModels() {
  setKeyState(state.key ? "checking" : calm());
  try {
    const response = await api("/v1/models");
    const body = asObject(await response.json());
    const list = Array.isArray(body.data) ? body.data : [];
    state.models = list
      .map(asObject)
      .filter((m) => typeof m.id === "string" && usable(m))
      .map((m) => ({ id: String(m.id), kind: modelKind(m), vision: readsImages(m), network: onNetwork(m), upstream: upstreamOf(m), retired: retiredOf(m), tools: callsTools(m), noPrompt: takesNoPrompt(m), context: typeof m.context_length === "number" ? m.context_length : undefined }));
    state.modelsLoaded = true;
    setKeyState(calm());
    hideFlash();
  } catch (err) {
    state.models = [];
    state.modelsLoaded = false;
    if (err instanceof ApiError && err.status === 403) setKeyState("refused");
    if (!(err instanceof ApiError && err.status === 401)) flash(errorText(err, tr("The API's list of models could not be read.")), { bad: true });
  }
  events.dispatchEvent(new Event("models"));
  renderModelGroups();
}

/** @param {string} kind */
export function modelsOf(kind) {
  return state.models.filter((m) => m.kind === kind);
}

/** @param {string} id */
export function findModel(id) {
  return state.models.find((m) => m.id === id);
}

/**
 * Fills a model picker, keeping its choice when the model is still there.
 * @param {HTMLSelectElement} select
 * @param {ModelInfo[]} models
 * @param {(m: ModelInfo) => string} [label]
 */
export function fillSelect(select, models, label = (m) => modelName(m.id)) {
  const previous = select.value;
  select.replaceChildren();
  if (!models.length) {
    const none = state.modelsLoaded ? tr("No models of this kind") : canCall() ? tr("Models not loaded") : tr("Sign in first");
    select.append(el("option", { value: "", textContent: none }));
    select.disabled = true;
    return;
  }
  select.disabled = false;
  // Two models can share a name with different files; then the full ID tells them apart.
  const names = models.map((m) => modelName(m.id));
  for (const m of models) {
    const dup = names.filter((n) => n === modelName(m.id)).length > 1;
    const text = dup ? m.id + (m.network ? ` (${NETWORK_MARK})` : "") : label(m);
    select.append(el("option", { value: m.id, textContent: text, title: m.id }));
  }
  if (models.some((m) => m.id === previous)) select.value = previous;
}

function renderModelGroups() {
  const box = $("#model-groups", HTMLElement);
  box.replaceChildren();
  if (!state.modelsLoaded) {
    box.append(el("p", { className: "cap", textContent: tr("Sign in, or save an app key, to see the models.") }));
    return;
  }
  const list = el("dl", { className: "kv words", dataset: { words: "data" } });
  for (const group of MODEL_KINDS) {
    const models = modelsOf(group.kind);
    if (!models.length) continue;
    list.append(el("dt", { textContent: group.label }), el("dd", { textContent: models.map((m) => m.id + (m.vision ? tr(", reads images") : "") + (m.network ? tr(", on the network") : "") + (m.upstream ? tr`, on ${m.upstream}'s API` : "")).join("; ") }));
  }
  box.append(state.models.length ? list : el("p", { className: "cap", textContent: tr("This server has no models yet.") }));
}

/** The validator's theme choice: three buttons, the chosen one primary. */
function renderThemeChoice() {
  const box = $("#theme-choice", HTMLElement);
  const current = themeChoice();
  box.replaceChildren(...[["light", tr("Light")], ["dark", tr("Dark")], ["device", tr("Same as this device")]].map(([value, words]) => {
    const on = current === value;
    const button = el("button", { type: "button", className: `btn btn-sm ${on ? "btn-primary" : "btn-ghost"}`, role: "radio", textContent: words, "aria-checked": String(on) });
    button.addEventListener("click", () => {
      setTheme(value === "light" || value === "dark" ? value : "device");
      renderThemeChoice();
    });
    return button;
  }));
}

export function bindKeyDialog() {
  state.key = readStored(STORE_KEY, "") || "";
  // An owner token an older page kept goes: the page keeps app keys only.
  if (keyProblem(state.key)) {
    state.key = "";
    writeStored(STORE_KEY, null);
  }
  $("#session-out", HTMLButtonElement).addEventListener("click", signOut);
  $("#key-button", HTMLButtonElement).addEventListener("click", openKeyDialog);
  $("#notice-key", HTMLButtonElement).addEventListener("click", openKeyDialog);
  $("#key-form", HTMLFormElement).addEventListener("submit", saveKey);
  $("#key-cancel", HTMLButtonElement).addEventListener("click", () => $("#key-dialog", HTMLDialogElement).close());
  $("#key-remove", HTMLButtonElement).addEventListener("click", removeKey);
  const eye = $("#key-show", HTMLButtonElement);
  eye.append(icon("eye", ""));
  eye.addEventListener("click", () => showKey($("#key-input", HTMLInputElement).type === "password"));
}
