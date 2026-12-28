// @ts-check
// The 6529 AI page: chat, images and speech for anyone with a key, and the
// Provider, Keys, Settings and Update screens for the owner token. Plain JavaScript modules
// with no libraries and no build step, built into the service's binary.
// The look is the 6529 validator's page: its stylesheet, fonts and icons
// in assets/, unchanged, and ai.css for what only this page has.

import { bindLanguage, tr, translatePage } from "./language.js";
import { startChat } from "./chat.js";
import { startImage } from "./image.js";
import { LINK_REFUSED, bindKeyDialog, linkToken, loadModels, readSession, signInWith } from "./key.js";
import { startKeys } from "./keys.js";
import { refreshMcp, startMcp } from "./mcp-settings.js";
import { $, STORE_SESSION, applyTheme, events, flash, hideFlash, icon, setKeyState, showView, state } from "./page.js";
import { startProvider } from "./provider.js";
import { startSpeech } from "./speech.js";
import { refreshTools } from "./tools-settings.js";
import { startUpdate } from "./update.js";

/** The ≡ menu, where the top bar has no room for the tabs (1180 px and under). */
function bindMenu() {
  const button = $("#menu-button", HTMLButtonElement);
  const panel = $("#topmenu", HTMLElement);
  /** @param {boolean} open */
  const set = (open) => {
    panel.classList.toggle("open", open);
    button.setAttribute("aria-expanded", String(open));
  };
  button.append(icon("menu", ""));
  button.addEventListener("click", () => set(!panel.classList.contains("open")));
  panel.addEventListener("click", (e) => { if (e.target instanceof Element && e.target.closest("a")) set(false); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") set(false); });
  document.addEventListener("pointerdown", (e) => {
    if (!(e.target instanceof Element && e.target.closest(".topbar"))) set(false);
  });
}

/**
 * What a sign-in link's redirect says, from its ?login=: a link used
 * already or expired, or one another site sent. The address bar loses
 * the word, so a reload doesn't say it again.
 */
function loginNotice() {
  const word = new URLSearchParams(location.search).get("login");
  if (!word) return;
  history.replaceState(null, "", location.pathname + location.hash);
  if (word === "refused") flash(LINK_REFUSED, { bad: true });
  else if (word === "elsewhere") flash(tr("A sign-in link opened from another site is never used. Open it from the address bar."), { bad: true });
}

/**
 * Signs in with the token a sign-in link's redirect put after `#signin=`.
 * The address bar loses it first, so it stays out of the history.
 */
async function signInFromLink() {
  const token = linkToken(location.hash);
  if (!token) return;
  history.replaceState(null, "", location.pathname + location.search);
  await signInWith(token);
}

async function start() {
  translatePage();
  bindLanguage();
  applyTheme();
  window.matchMedia("(prefers-color-scheme: light)").addEventListener("change", applyTheme);
  for (const link of document.querySelectorAll("a[data-icon]")) {
    if (link instanceof HTMLElement && link.dataset.icon) link.prepend(icon(link.dataset.icon, ""));
  }
  $("#notice-close", HTMLButtonElement).append(icon("close", ""));
  $("#notice-close", HTMLButtonElement).addEventListener("click", hideFlash);
  bindMenu();
  bindKeyDialog();
  startChat();
  startImage();
  startSpeech();
  startProvider();
  startKeys();
  startMcp();
  setKeyState(state.key ? "checking" : "none");
  loginNotice();
  // Fills the model pickers with "Models not loaded" until the list comes.
  events.dispatchEvent(new Event("models"));
  await signInFromLink();
  await readSession();
  refreshTools();
  refreshMcp();
  startUpdate();
  window.addEventListener("hashchange", () => showView(location.hash.slice(1)));
  window.addEventListener("storage", followOtherTabs);
  showView(location.hash.slice(1));
  loadModels();
}

/**
 * A sign-in or sign-out in another tab of this page reaches this one, so
 * an open tab needs no reload.
 * @param {StorageEvent} event
 */
async function followOtherTabs(event) {
  if (event.key !== STORE_SESSION) return;
  state.session = { authenticated: false, csrf: null, id: "" };
  await readSession();
  refreshTools();
  refreshMcp();
  events.dispatchEvent(new Event("key"));
  loadModels();
}

start();
