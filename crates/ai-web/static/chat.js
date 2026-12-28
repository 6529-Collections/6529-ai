// @ts-check
// Chat: the conversations kept in this browser, the streamed replies,
// images attached to a message, and the tools a model calls (tools.js).

import { tr } from "./language.js";
import { ApiError, api, callJson, errorText, isAbort } from "./api.js";
import { noChatModelWords } from "./first-run.js";
import { receiptWords } from "./format.js";
import { fillSelect, findModel, modelsOf, openKeyDialog } from "./key.js";
import { splitThinking, splitToolCalls, toolCallNote } from "./markdown.js";
import { openSection } from "./provider.js";
import { NETWORK_NOTE, asObject, modelLabel, modelName, stepCap, toolsWarning } from "./models.js";
import { $, autosize, canCall, copyText, el, events, flash, icon, newId, readStored, setMarkdown, showView, state, writeStored } from "./page.js";
import { isReading, readAloud, readingModel, stopReading } from "./read-aloud.js";
import { readEvents } from "./stream.js";
import { allowWords, callView, cutNote, definitionsFor, placeFolder, placeWords, runWords, stoppedText, systemText, toolLoop, turnMessages } from "./tools.js";
import { folderPlace, folderReady, readyDefinitions, runHosts, stepLimit, toolsNote } from "./tools-settings.js";
import { mcpChat } from "./mcp-settings.js";
import { mark } from "./ui.js";
import { chatNote, visionNote } from "./upstream-words.js";

const STORE_CHATS = "6529ai.chats";
const STORE_CURRENT = "6529ai.current";
const STORE_MODEL = "6529ai.model";
// Large photos are scaled down before sending: vision models see a few
// megapixels at most, and saved chats have to fit in browser storage.
const IMAGE_MAX_SIDE = 2048;
const IMAGE_MAX_BYTES = 4 * 1024 * 1024;

/**
 * @typedef {{
 *   id: string, role: "user" | "assistant", content: string,
 *   images?: string[], imagesDropped?: number,
 *   reasoning?: string, model?: string, error?: string, stopped?: boolean, speed?: number,
 *   continued?: boolean, receipt?: { text: string, title: string }, toolCalls?: import("./tools.js").ToolCall[],
 *   tools?: boolean, runs?: import("./tools.js").ToolRun[], toolNote?: string, cut?: number,
 * }} Message
 * `tools` marks a reply asked for with tools; `runs` holds what became of
 * each of its calls. `receipt` says what came of a network provider's
 * signed receipt.
 * @typedef {{
 *   id: string, title: string, system: string, model: string, messages: Message[], updated: number,
 *   toolsOff?: boolean, folder?: { id: string, path: string } | null,
 * }} Chat
 * @typedef {Record<string, unknown>} ApiMessage
 */

const chats = {
  /** @type {Chat[]} */
  list: [],
  /** @type {string | null} */
  currentId: null,
  /** @type {{ chatId: string, messageId: string, controller: AbortController } | null} */
  streaming: null,
  /** Data URLs of the images the next message carries. @type {string[]} */
  attachments: [],
  /** The call waiting for the person's yes or no. @type {{ runId: string, resolve: (said: "allow" | "refuse" | "stop") => void } | null} */
  asking: null,
};

// --- Chats -------------------------------------------------------------------

/** @returns {Chat} */
function currentChat() {
  let chat = chats.list.find((c) => c.id === chats.currentId);
  if (!chat) {
    chat = chats.list.length ? mostRecentChat() : createChat();
    chats.currentId = chat.id;
  }
  return chat;
}

function mostRecentChat() {
  return chats.list.reduce((a, b) => (b.updated > a.updated ? b : a));
}

/** @returns {Chat} */
function createChat() {
  const chat = { id: newId(), title: tr("New chat"), system: "", model: "", messages: [], updated: Date.now() };
  chats.list.push(chat);
  return chat;
}

function loadChats() {
  /** @type {unknown} */
  const stored = readStored(STORE_CHATS, []);
  chats.list = Array.isArray(stored)
    ? stored.filter((c) => c && typeof c.id === "string" && Array.isArray(c.messages))
    : [];
  // A call the page was asking about or running when it closed never
  // finished: the model reads that it didn't run.
  for (const chat of chats.list) {
    for (const msg of chat.messages) {
      for (const run of msg.runs || []) {
        if (run.state === "asking" || run.state === "running") Object.assign(run, { state: "stopped", forModel: stoppedText(run.name) });
      }
    }
  }
  const current = readStored(STORE_CURRENT, null);
  chats.currentId = typeof current === "string" ? current : null;
}

let saveTimer = 0;
function saveChatsSoon() {
  clearTimeout(saveTimer);
  saveTimer = window.setTimeout(saveChats, 400);
}

function saveChats() {
  clearTimeout(saveTimer);
  writeStored(STORE_CURRENT, chats.currentId);
  // Browser storage holds a few megabytes. When it is full, the oldest
  // pictures go first so the text of every chat is kept.
  let dropped = false;
  while (!writeStored(STORE_CHATS, chats.list)) {
    if (!dropOldestImage()) {
      flash(tr("Browser storage is full, so the latest changes were not saved."), { bad: true });
      return;
    }
    dropped = true;
  }
  if (dropped) flash(tr("Browser storage is full, so some older images were removed from saved chats."));
}

function dropOldestImage() {
  const oldestFirst = [...chats.list].sort((a, b) => a.updated - b.updated);
  for (const chat of oldestFirst) {
    for (const msg of chat.messages) {
      if (msg.images && msg.images.length) {
        msg.images.shift();
        msg.imagesDropped = (msg.imagesDropped || 0) + 1;
        return true;
      }
    }
  }
  return false;
}

/** @param {string} id */
function selectChat(id) {
  chats.currentId = id;
  chats.attachments = [];
  writeStored(STORE_CURRENT, id);
  renderChat();
}

function newChat() {
  const current = currentChat();
  const chat = current.messages.length ? createChat() : current;
  chat.model = $("#chat-model", HTMLSelectElement).value || chat.model;
  selectChat(chat.id);
  closeSidebar();
  $("#message-input", HTMLTextAreaElement).focus();
}

/** @param {Chat} chat */
function deleteChat(chat) {
  if (!confirm(tr`Delete "${chat.title}"? This can't be undone.`)) return;
  if (chats.streaming && chats.streaming.chatId === chat.id) stopAnswer();
  // A reply of it read aloud stops with it: its Stop reading goes too.
  if (chat.messages.some((m) => isReading(m.id))) stopReading();
  // Its session for run_code, if it has one, ends with it.
  if (state.session.authenticated) callJson("/ai/v1/tools/run/stop", "POST", { chat: chat.id }).catch(() => {});
  chats.list = chats.list.filter((c) => c !== chat);
  if (chats.currentId === chat.id) chats.currentId = null;
  currentChat();
  saveChats();
  renderChat();
}

/**
 * @param {HTMLLIElement} item
 * @param {Chat} chat
 */
function startRename(item, chat) {
  const input = el("input", { type: "text", className: "ai-rename", value: chat.title, "aria-label": tr("Chat name") });
  let done = false;
  /** @param {boolean} keep */
  const finish = (keep) => {
    if (done) return;
    done = true;
    const title = input.value.trim();
    if (keep && title) {
      chat.title = title.slice(0, 120);
      saveChats();
    }
    renderChatList();
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") finish(true);
    if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
  item.replaceChildren(input);
  input.focus();
  input.select();
}

function renderChatList() {
  const list = $("#chat-list", HTMLUListElement);
  list.replaceChildren();
  for (const chat of [...chats.list].sort((a, b) => b.updated - a.updated)) {
    const here = chat.id === chats.currentId;
    const item = el("li", { className: `ai-chatitem${here ? " on" : ""}` });
    const open = el("button", { type: "button", className: "ai-chatopen", title: chat.title }, el("span", { textContent: chat.title }));
    if (here) open.setAttribute("aria-current", "true");
    open.addEventListener("click", () => {
      selectChat(chat.id);
      closeSidebar();
    });
    const rename = el("button", { type: "button", className: "ai-chatact", title: tr("Rename"), "aria-label": tr`Rename ${chat.title}` }, icon("edit", ""));
    rename.addEventListener("click", () => startRename(item, chat));
    const remove = el("button", { type: "button", className: "ai-chatact", title: tr("Delete"), "aria-label": tr`Delete ${chat.title}` }, icon("trash", ""));
    remove.addEventListener("click", () => deleteChat(chat));
    item.append(open, rename, remove);
    list.append(item);
  }
}

function renderChat() {
  const chat = currentChat();
  renderChatList();
  syncChatModel();
  $("#system-prompt", HTMLTextAreaElement).value = chat.system || "";
  $("#system-toggle", HTMLButtonElement).classList.toggle("set", !!(chat.system || "").trim());
  renderMessages();
  renderAttachments();
  renderComposer();
  renderTools();
}

// --- Models ------------------------------------------------------------------

/**
 * The model a chat uses: its own if the server still has it, else the last one picked.
 * @param {Chat} chat
 */
function chatModelId(chat) {
  const chatModels = modelsOf("chat");
  if (chat.model && chatModels.some((m) => m.id === chat.model)) return chat.model;
  const last = readStored(STORE_MODEL, "");
  if (chatModels.some((m) => m.id === last)) return last;
  return chatModels.length ? chatModels[0].id : "";
}

function syncChatModel() {
  const select = $("#chat-model", HTMLSelectElement);
  const id = chatModelId(currentChat());
  if (id) select.value = id;
  updateVisionNote();
}

function modelsChanged() {
  fillSelect($("#chat-model", HTMLSelectElement), modelsOf("chat"), modelLabel);
  syncChatModel();
  if (!currentChat().messages.length) renderMessages();
}

// --- Messages ----------------------------------------------------------------

/**
 * The page's answer block (eyebrow, headline, lede and action) for a chat
 * with no messages yet.
 */
function emptyState() {
  /**
   * @param {string} headline
   * @param {string} lede
   * @param {HTMLElement | null} [action]
   */
  const answer = (headline, lede, action = null) => el("div", { className: "ai-empty" }, el("div", { dataset: { answer: "" } },
    el("div", { className: "eyebrow1" }, el("span", { className: "label", textContent: tr("Chat") })),
    el("h1", { className: "display mt12", textContent: headline }),
    el("p", { className: "lede", textContent: lede }),
    action ? el("div", { className: "btns mt20" }, action) : null));
  if (!canCall() && !state.modelsLoaded) {
    const button = el("button", { type: "button", className: "btn btn-ghost", textContent: tr("Paste an app key") });
    button.addEventListener("click", openKeyDialog);
    return answer(tr("Sign in to start."), tr("In a terminal on this computer, run 6529-ai-cli open. It opens this page signed in."), button);
  }
  if (state.modelsLoaded && !modelsOf("chat").length) {
    if (!state.session.authenticated) return answer(tr("No chat models for this key."), tr("The app key names no chat model this server has. Ask whoever made it for another."));
    const button = el("button", { type: "button", className: "btn btn-primary", textContent: tr("Get started") });
    button.addEventListener("click", () => openSection("start"));
    const closed = el("a", { className: "btn btn-ghost", href: "#settings", textContent: tr("Use a company's API") });
    return answer(tr("No model to chat with yet."), noChatModelWords(state.network), el("div", { className: "btns" }, button, closed));
  }
  return answer(tr("Ask a model."), tr("Pick a model above. Attach an image with the clip, by pasting, or by dropping it here."));
}

function renderMessages() {
  const box = $("#messages", HTMLElement);
  const chat = currentChat();
  box.replaceChildren();
  if (!chat.messages.length) {
    box.append(emptyState());
    return;
  }
  for (const msg of chat.messages) box.append(messageView(chat, msg));
  box.scrollTop = box.scrollHeight;
}

/**
 * @param {Chat} chat
 * @param {Message} msg
 */
function messageView(chat, msg) {
  const node = el("article", { className: `ai-msg ${msg.role}`, dataset: { id: msg.id } });
  if (msg.role === "user") {
    if (msg.images && msg.images.length) {
      node.append(el("div", { className: "ai-msgimages" }, ...msg.images.map((src) => el("img", { src, alt: tr("Attached image") }))));
    }
    if (msg.imagesDropped) node.append(el("p", { className: "cap", textContent: tr("An image here was removed to free browser storage.") }));
    if (msg.content) node.append(el("div", { className: "ai-bubble", textContent: msg.content }));
    return node;
  }
  const thinking = el("details", { className: "ai-thinking", hidden: true }, el("summary", { textContent: tr("Thinking") }), el("div", { className: "md" }));
  node.append(thinking, el("div", { className: "md answer" }), el("div", { className: "ai-tools", hidden: true }),
    el("p", { className: "fielderr", hidden: true }), el("div", { className: "ai-meta" }));
  updateReplyView(chat, node, msg);
  return node;
}

/**
 * A reply's thinking, its answer, and the tool calls it holds: written
 * into its text, or sent apart in `tool_calls` by a server that parsed
 * them. The page runs no tool.
 * @param {Message} msg
 */
function replyParts(msg) {
  const split = splitThinking(msg.content || "");
  const thinking = ((msg.reasoning || "") + split.thinking).trim();
  const tools = splitToolCalls(split.answer.replace(/^\s+/, ""));
  for (const c of msg.tools ? [] : msg.toolCalls || []) {
    /** @type {Record<string, unknown>} */
    let args = {};
    try {
      const parsed = JSON.parse(c.arguments || "{}");
      if (parsed && typeof parsed === "object") args = parsed;
    } catch {
      // The arguments are still streaming.
    }
    tools.calls.push({ name: c.name, args });
    tools.raw += `${tools.raw ? "\n" : ""}${c.name}(${c.arguments})`;
  }
  return { thinking, answer: tools.text, tools };
}

/**
 * @param {Chat} chat
 * @param {HTMLElement} node
 * @param {Message} msg
 */
function updateReplyView(chat, node, msg) {
  const live = !!chats.streaming && chats.streaming.messageId === msg.id;
  const { thinking, answer, tools } = replyParts(msg);
  /** @param {string} name */
  const part = (name) => {
    const found = node.querySelector(`:scope > .${name}`);
    if (!(found instanceof HTMLElement)) throw new Error(`a reply has no .${name}`);
    return found;
  };
  const details = part("ai-thinking");
  const body = part("answer");
  const toolBox = part("ai-tools");
  const error = part("fielderr");
  const meta = part("ai-meta");

  // A call made with tools shows as a card with its state. One the page
  // can't run reads as a plain note; what the model sent stays in a fold.
  const cards = msg.tools ? msg.toolCalls || [] : [];
  toolBox.hidden = !cards.length && !tools.raw && !msg.toolNote;
  toolBox.replaceChildren();
  cards.forEach((call, i) => toolBox.append(runView(chat, call, (msg.runs || [])[i])));
  if (!cards.length && tools.raw) {
    toolBox.append(
      el("p", { className: "cap", textContent: toolCallNote(tools.calls, !!msg.tools) }),
      el("details", { className: "ai-thinking" }, el("summary", { textContent: tr("What the model sent") }),
        el("pre", { className: "ai-toolraw", textContent: tools.raw })),
    );
  }
  if (msg.toolNote) toolBox.append(el("p", { className: "cap", textContent: msg.toolNote }));
  if (msg.cut) toolBox.append(el("p", { className: "cap", textContent: cutNote(msg.cut) }));
  toolBox.hidden = toolBox.hidden && !msg.cut;

  details.hidden = !thinking;
  if (thinking && details.firstElementChild && details.lastElementChild) {
    details.firstElementChild.textContent = live && !answer ? tr("Thinking...") : tr("Thinking");
    setMarkdown(details.lastElementChild, thinking);
  }

  if (answer) setMarkdown(body, answer);
  else body.replaceChildren();
  if (live && !answer && !thinking && !tools.raw && !cards.length) {
    body.replaceChildren(el("div", { className: "ai-typing", "aria-label": tr("Waiting for the reply") }, el("span"), el("span"), el("span")));
  }

  error.replaceChildren();
  if (msg.error) error.append(icon("alert", "g bad"), el("span", { textContent: msg.error }));
  error.hidden = !msg.error;

  meta.replaceChildren();
  if (live) return;
  if (msg.model) meta.append(el("span", { textContent: modelName(msg.model), title: msg.model }));
  if (msg.speed) meta.append(el("span", { textContent: tr`${msg.speed.toFixed(1)} tokens/s` }));
  if (msg.stopped) meta.append(el("span", { textContent: tr("Stopped") }));
  if (msg.continued) meta.append(el("span", { textContent: tr("Continued on another provider") }));
  if (msg.receipt) {
    // The reason is on hover, and read out by a screen reader with the words.
    const why = `${msg.receipt.text}. ${msg.receipt.title}`;
    meta.append(el("span", { textContent: msg.receipt.text, title: msg.receipt.title, "aria-label": why }));
  }
  if (answer) {
    const copy = el("button", { type: "button", className: "copy" }, icon("copy", ""), el("span", { textContent: tr("Copy") }));
    copy.addEventListener("click", () => copyText(answer, copy));
    meta.append(copy);
    if (readingModel()) meta.append(readAloudButton(chat, msg, answer));
  }
  const last = chat.messages[chat.messages.length - 1] === msg;
  if (last && msg.cut && !chats.streaming) {
    const goOn = el("button", { type: "button", className: "copy", textContent: tr("Go on") });
    goOn.addEventListener("click", () => goOnFrom(chat));
    meta.append(goOn);
  }
  const unfinished = (msg.runs || []).some((r) => r.state === "stopped");
  if (last && (msg.error || msg.stopped || unfinished) && !chats.streaming) {
    const retry = el("button", { type: "button", className: "copy", textContent: tr("Try again") });
    retry.addEventListener("click", () => retryReply(chat, msg));
    meta.append(retry);
  }
}

/**
 * The reply's Read aloud button, which says "Stop reading" while the
 * reply is read.
 * @param {Chat} chat
 * @param {Message} msg
 * @param {string} answer
 */
function readAloudButton(chat, msg, answer) {
  const on = isReading(msg.id);
  const button = el("button", { type: "button", className: "copy", dataset: { read: msg.id } }, icon("speaker", ""), el("span", { textContent: on ? tr("Stop reading") : tr("Read aloud") }));
  // The reply's view is drawn anew as reading starts and ends; the new
  // button takes the focus the old one had.
  const redraw = () => {
    const focused = document.activeElement instanceof HTMLElement && document.activeElement.dataset.read === msg.id;
    showReply(chat, msg);
    const again = focused && document.querySelector(`[data-read="${CSS.escape(msg.id)}"]`);
    if (again instanceof HTMLElement) again.focus();
  };
  button.addEventListener("click", () => {
    if (isReading(msg.id)) stopReading();
    else readAloud(msg.id, answer, redraw);
  });
  return button;
}

/**
 * One call the model made: what it is, what it acts on and its state. A
 * call that asks first shows what it would do, and the two buttons.
 * @param {Chat} chat
 * @param {import("./tools.js").ToolCall} call
 * @param {import("./tools.js").ToolRun | undefined} run Absent while the call streams.
 */
function runView(chat, call, run) {
  const v = callView(call, toolContext(chat));
  const s = run ? run.state : "running";
  /** @type {Record<string, "ok" | "wait" | "off" | "bad">} */
  const tones = { asking: "wait", running: "wait", done: "ok", refused: "off", failed: "bad", stopped: "off" };
  const node = el("div", { className: "ai-toolrun", dataset: { state: s } },
    el("div", { className: "ai-toolhead" },
      el("b", { textContent: v.title }),
      v.target ? el("span", { className: "mono ai-tooltarget", textContent: v.target, title: v.target }) : null,
      mark(tones[s], run ? runWords(s) : tr("Writing the call"))));
  const asking = chats.asking;
  if (run && s === "asking" && asking && asking.runId === run.id) {
    const detail = run.preview || "";
    const allow = el("button", { type: "button", className: "btn btn-sm btn-primary", textContent: allowWords(call, toolContext(chat)) });
    const refuse = el("button", { type: "button", className: "btn btn-sm btn-ghost", textContent: tr("Refuse") });
    allow.addEventListener("click", () => asking.resolve("allow"));
    refuse.addEventListener("click", () => asking.resolve("refuse"));
    node.append(
      detail ? el("pre", { className: "ai-toolraw ai-toolask", textContent: detail }) : "",
      el("div", { className: "btns mt8" }, allow, refuse));
    queueMicrotask(() => { if (chat.id === chats.currentId) refuse.focus({ preventScroll: true }); });
  }
  if (run && run.result) {
    node.append(el("details", { className: "ai-thinking" },
      el("summary", { textContent: s === "failed" ? tr("Why it failed") : tr("What it got") }),
      el("pre", { className: "ai-toolraw", textContent: run.result })));
  }
  return node;
}

/** @param {HTMLElement} box */
function nearBottom(box) {
  return box.scrollHeight - box.scrollTop - box.clientHeight < 80;
}

let frame = 0;
/**
 * @param {Chat} chat
 * @param {Message} msg
 */
function showReplySoon(chat, msg) {
  if (frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    showReply(chat, msg);
  });
}

/**
 * @param {Chat} chat
 * @param {Message} msg
 */
function showReply(chat, msg) {
  if (chat.id !== chats.currentId) return;
  const box = $("#messages", HTMLElement);
  const node = box.querySelector(`[data-id="${CSS.escape(msg.id)}"]`);
  if (!(node instanceof HTMLElement)) return;
  const stick = nearBottom(box);
  updateReplyView(chat, node, msg);
  if (stick) box.scrollTop = box.scrollHeight;
}

/** The Tools button, and the line that says what this chat's model can do. */
function renderTools() {
  const chat = currentChat();
  const button = $("#tools-toggle", HTMLButtonElement);
  const note = $("#tools-note", HTMLElement);
  const mcpCount = mcpChat().definitions.length;
  const ready = readyDefinitions().length > 0 || mcpCount > 0;
  const on = ready && !chat.toolsOff;
  button.hidden = !ready;
  button.classList.toggle("set", on);
  button.setAttribute("aria-pressed", String(on));
  button.title = on ? tr("Tools are on in this chat.") : tr("Tools are off in this chat.");
  note.hidden = !on;
  const warning = on ? toolsWarning(findModel($("#chat-model", HTMLSelectElement).value)) : "";
  const mcpNote = mcpCount ? tr`Tools of your MCP servers: ${mcpCount}, each asking you first unless you said it needn't.` : "";
  note.textContent = on ? [toolsNote(toolContext(chat).folder), mcpNote, warning].filter(Boolean).join(" ") : "";
  renderFolder();
}

/** The Folder button and its box: the chat's folder, or a path to pick one. */
function renderFolder() {
  const chat = currentChat();
  const button = $("#folder-toggle", HTMLButtonElement);
  const box = $("#folder-box", HTMLElement);
  const ready = folderReady();
  button.hidden = !ready;
  button.classList.toggle("set", ready && !!chat.folder);
  if (!ready) box.hidden = true;
  $("#folder-line", HTMLElement).textContent = chat.folder
    ? tr`This chat's models work in ${chat.folder.path}. Each write and delete asks you first.`
    : tr("No folder yet. Give a folder's full path. Models list and read its files, and ask before changing one.");
  $("#folder-forget", HTMLButtonElement).hidden = !chat.folder;
  const place = folderPlace();
  const placeLine = $("#folder-place", HTMLElement);
  placeLine.hidden = !place;
  placeLine.textContent = place ? placeWords(place) : "";
  $("#folder-make", HTMLButtonElement).hidden = !place || !!chat.folder;
}

/** Makes a folder for this chat in the place for chats' folders, and picks it. */
async function makeFolder() {
  const chat = currentChat();
  const place = folderPlace();
  const said = $("#folder-error", HTMLElement);
  said.hidden = true;
  if (!place) return;
  try {
    /** @type {import("./api-types").PickedFolder} */
    const picked = await callJson("/ai/v1/tools/folders", "POST", { path: placeFolder(place, chat.title, chat.id), create: true });
    chat.folder = { id: picked.id, path: picked.path };
    saveChats();
    renderTools();
  } catch (err) {
    said.textContent = errorText(err, tr("The folder wasn't made."));
    said.hidden = false;
  }
}

/** Picks the folder in the box for this chat. @param {SubmitEvent} e */
async function pickFolder(e) {
  e.preventDefault();
  const chat = currentChat();
  const input = $("#folder-path", HTMLInputElement);
  const said = $("#folder-error", HTMLElement);
  said.hidden = true;
  try {
    /** @type {import("./api-types").PickedFolder} */
    const picked = await callJson("/ai/v1/tools/folders", "POST", { path: input.value });
    chat.folder = { id: picked.id, path: picked.path };
    input.value = "";
    saveChats();
    renderTools();
  } catch (err) {
    said.textContent = errorText(err, tr("The folder wasn't picked."));
    said.hidden = false;
  }
}

function renderComposer() {
  const here = !!chats.streaming && chats.streaming.chatId === chats.currentId;
  const send = $("#send", HTMLButtonElement);
  send.hidden = here;
  $("#stop", HTMLButtonElement).hidden = !here;
  send.disabled = !!chats.streaming;
  send.title = chats.streaming && !here ? tr("Another chat is still answering.") : "";
}

/** @param {string} text */
function makeTitle(text) {
  const line = text.replace(/\s+/g, " ").trim();
  if (!line) return tr("Image");
  return line.length > 48 ? line.slice(0, 47).trimEnd() + "..." : line;
}

/**
 * The conversation as the API wants it, up to (not including) `reply`.
 * With tools, the system message starts with what tool results are.
 * @param {{ system?: string, messages: Message[] }} chat
 * @param {Message} reply
 * @param {boolean} [withTools]
 * @returns {ApiMessage[]}
 */
export function apiMessages(chat, reply, withTools = false) {
  /** @type {ApiMessage[]} */
  const out = [];
  const system = systemText(chat.system || "", withTools);
  if (system) out.push({ role: "system", content: system });
  for (const msg of chat.messages) {
    if (msg === reply) break;
    if (msg.role === "user") {
      if (msg.images && msg.images.length) {
        /** @type {({ type: "text", text: string } | { type: "image_url", image_url: { url: string } })[]} */
        const parts = msg.content ? [{ type: "text", text: msg.content }] : [];
        for (const url of msg.images) parts.push({ type: "image_url", image_url: { url } });
        out.push({ role: "user", content: parts });
      } else {
        out.push({ role: "user", content: msg.content });
      }
    } else {
      // Earlier reasoning is left out: models are trained to see only answers.
      // So are tool calls the page never answered, so no call is left open.
      const answer = splitToolCalls(splitThinking(msg.content || "").answer).text.trim();
      out.push(...turnMessages(msg, answer));
    }
  }
  return out;
}

/** @param {SubmitEvent} event */
function sendMessage(event) {
  event.preventDefault();
  if (chats.streaming) return;
  const input = $("#message-input", HTMLTextAreaElement);
  const text = input.value.trim();
  if (!text && !chats.attachments.length) return;
  const model = $("#chat-model", HTMLSelectElement).value;
  if (!model) {
    if (!canCall()) openKeyDialog();
    else flash(tr("Pick a chat model first."));
    return;
  }
  const chat = currentChat();
  chat.model = model;
  writeStored(STORE_MODEL, model);
  /** @type {Message} */
  const user = { id: newId(), role: "user", content: text };
  if (chats.attachments.length) user.images = chats.attachments;
  if (!chat.messages.length) chat.title = makeTitle(text);
  /** @type {Message} */
  const reply = { id: newId(), role: "assistant", content: "", reasoning: "", model };
  chat.messages.push(user, reply);
  chats.attachments = [];
  input.value = "";
  autosize(input);
  renderAttachments();
  answerWith(chat, reply);
}

/**
 * @param {Chat} chat
 * @param {Message} reply
 */
function retryReply(chat, reply) {
  if (chats.streaming) return;
  Object.assign(reply, { content: "", reasoning: "", toolCalls: undefined, runs: undefined, toolNote: undefined, cut: undefined, error: undefined, stopped: false, speed: undefined, continued: false, receipt: undefined });
  reply.model = chatModelId(chat) || reply.model;
  answerWith(chat, reply);
}

/**
 * Lets a reply that stopped at its step's cap go on: the person's "Go
 * on." and a new reply.
 * @param {Chat} chat
 */
function goOnFrom(chat) {
  if (chats.streaming) return;
  const model = chatModelId(chat);
  if (!model) return;
  /** @type {Message} */
  const user = { id: newId(), role: "user", content: "Go on." };
  /** @type {Message} */
  const reply = { id: newId(), role: "assistant", content: "", reasoning: "", model };
  chat.messages.push(user, reply);
  answerWith(chat, reply);
}

/**
 * The tools this chat gives its model now: none when this browser isn't
 * signed in, the chat has them off, or no tool is on in Settings.
 * @param {Chat} chat
 * @param {string} modelId
 */
function toolsFor(chat, modelId) {
  if (chat.toolsOff) return [];
  void modelId;
  return [...definitionsFor(readyDefinitions(), toolContext(chat)), ...mcpChat().definitions];
}

/**
 * What the chat's tools work with: its folder, while the folder tool is on.
 * @param {Chat} chat
 */
function toolContext(chat) {
  return { folder: folderReady() && chat.folder ? chat.folder : null, chat: chat.id, runHosts: runHosts(), mcp: mcpChat().refs };
}

/** Stops the answer under way: the stream, a call, or the wait for a yes. */
function stopAnswer() {
  if (chats.asking) chats.asking.resolve("stop");
  if (chats.streaming) chats.streaming.controller.abort();
}

/**
 * Answers in `reply`: one streamed reply, or, with tools, the loop that
 * runs the model's calls and streams its next reply after each.
 * @param {Chat} chat
 * @param {Message} reply
 */
async function answerWith(chat, reply) {
  const controller = new AbortController();
  const streaming = { chatId: chat.id, messageId: reply.id, controller };
  chats.streaming = streaming;
  chat.updated = Date.now();
  renderChatList();
  renderMessages();
  renderComposer();
  saveChats();
  const definitions = toolsFor(chat, reply.model || "");
  try {
    if (!definitions.length) {
      await streamReply(chat, reply, controller.signal, []);
      return;
    }
    let model = reply.model || "";
    await toolLoop(reply, {
      stream: async (turn) => {
        streaming.messageId = turn.id;
        const ended = await streamReply(chat, turn, controller.signal, definitions);
        model = turn.model || model;
        return ended;
      },
      ask: (turn, run) => new Promise((resolve) => {
        chats.asking = { runId: run.id, resolve };
        showReply(chat, turn);
      }).finally(() => { chats.asking = null; }),
      call: (path, body) => callJson(path, "POST", body, controller.signal),
      next: () => {
        /** @type {Message} */
        const turn = { id: newId(), role: "assistant", content: "", reasoning: "", model, tools: true };
        chat.messages.push(turn);
        streaming.messageId = turn.id;
        if (chat.id === chats.currentId) renderMessages();
        return turn;
      },
      changed: (turn) => {
        saveChatsSoon();
        showReply(chat, turn);
      },
      stopped: () => controller.signal.aborted,
      ctx: toolContext(chat),
      stepLimit: stepLimit(),
    });
  } finally {
    chats.streaming = null;
    chats.asking = null;
    chat.updated = Date.now();
    saveChats();
    if (chat.id === chats.currentId) renderMessages();
    renderComposer();
  }
}

/**
 * Streams one reply into `reply`, and says how it ended.
 * @param {Chat} chat
 * @param {Message} reply
 * @param {AbortSignal} signal
 * @param {unknown[]} definitions The tools to give the model, or none.
 * @returns {Promise<"done" | "stopped" | "failed" | "cut">}
 */
async function streamReply(chat, reply, signal, definitions) {
  const withTools = definitions.length > 0;
  reply.tools = withTools || undefined;
  const cap = withTools ? stepCap(findModel(reply.model || "")) : null;
  let finish = "";
  /** @type {"done" | "stopped" | "failed" | "cut"} */
  let ended = "done";
  let firstTokenAt = 0;
  let pieces = 0;
  let usageTokens = 0;
  try {
    const response = await api("/v1/chat/completions", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: reply.model,
        messages: apiMessages(chat, reply, withTools),
        stream: true,
        stream_options: { include_usage: true },
        ...(withTools ? { tools: definitions } : {}),
        ...(cap ? { max_tokens: cap } : {}),
      }),
      signal,
    });
    await readEvents(response, (event) => {
      const failure = asObject(event.error);
      if (event.error) throw new ApiError(0, typeof failure.message === "string" ? failure.message : tr("The model stopped with an error."));
      if (typeof event.model === "string" && event.model) reply.model = event.model;
      // A provider on the network stopped, and another went on from there.
      if (asObject(event.x6529).continued === true) reply.continued = true;
      // The last chunk of a reply from the network says what came of the
      // provider's signed receipt.
      const receipt = receiptWords(event.x6529);
      if (receipt) reply.receipt = receipt;
      const choice = asObject(Array.isArray(event.choices) ? event.choices[0] : null);
      if (typeof choice.finish_reason === "string") finish = choice.finish_reason;
      const delta = asObject(choice.delta || choice.message);
      const reasoning = delta.reasoning_content || delta.reasoning;
      if (typeof reasoning === "string" && reasoning) {
        reply.reasoning = (reply.reasoning || "") + reasoning;
        pieces++;
      }
      if (typeof delta.content === "string" && delta.content) {
        reply.content += delta.content;
        pieces++;
      }
      // A server that parsed a tool call sends it apart, in pieces by index.
      if (Array.isArray(delta.tool_calls)) {
        const calls = reply.toolCalls || (reply.toolCalls = []);
        for (const piece of delta.tool_calls) {
          const p = asObject(piece);
          const fn = asObject(p.function);
          const i = typeof p.index === "number" ? p.index : calls.length;
          const call = calls[i] || (calls[i] = { name: "", arguments: "" });
          if (typeof p.id === "string" && p.id) call.id = p.id;
          if (typeof fn.name === "string") call.name += fn.name;
          if (typeof fn.arguments === "string") call.arguments += fn.arguments;
        }
        pieces++;
      }
      if (pieces && !firstTokenAt) firstTokenAt = performance.now();
      const perSecond = asObject(event.timings).predicted_per_second;
      if (typeof perSecond === "number" && perSecond > 0) reply.speed = perSecond;
      const tokens = asObject(event.usage).completion_tokens;
      if (typeof tokens === "number" && tokens > 0) usageTokens = tokens;
      showReplySoon(chat, reply);
    });
    if (!reply.speed && firstTokenAt) {
      // No timings from the engine: estimate from the stream, which sends
      // about one token per event.
      const seconds = (performance.now() - firstTokenAt) / 1000;
      const tokens = (usageTokens || pieces) - 1;
      if (seconds > 0.25 && tokens > 0) reply.speed = tokens / seconds;
    }
    if (!reply.content && !reply.reasoning && !(reply.toolCalls || []).length) {
      reply.error = tr("The model sent an empty reply.");
      ended = "failed";
    } else if (cap && finish === "length") {
      reply.cut = cap;
      ended = "cut";
    }
  } catch (err) {
    if (isAbort(err)) {
      reply.stopped = true;
      ended = "stopped";
    } else {
      reply.error = errorText(err, tr("The connection to the API broke off before the reply was complete."));
      ended = "failed";
    }
  } finally {
    chat.updated = Date.now();
    saveChats();
    showReply(chat, reply);
  }
  return ended;
}

// --- Attachments -------------------------------------------------------------

/**
 * @param {Blob} blob
 * @returns {Promise<string>}
 */
function readAsDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

/** @param {Blob} blob */
async function imageToDataUrl(blob) {
  const bitmap = await createImageBitmap(blob);
  const scale = Math.min(1, IMAGE_MAX_SIDE / Math.max(bitmap.width, bitmap.height));
  // Engines read PNG and JPEG everywhere; other formats are converted.
  const plain = blob.type === "image/png" || blob.type === "image/jpeg";
  if (plain && scale === 1 && blob.size <= IMAGE_MAX_BYTES) {
    bitmap.close();
    return readAsDataUrl(blob);
  }
  const canvas = el("canvas", { width: Math.round(bitmap.width * scale), height: Math.round(bitmap.height * scale) });
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no 2D canvas");
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  return canvas.toDataURL("image/jpeg", 0.9);
}

/** @param {Iterable<File>} files */
async function addImages(files) {
  const images = [...files].filter((f) => f.type.startsWith("image/"));
  if (!images.length) {
    flash(tr("Only images can be attached."));
    return;
  }
  for (const file of images) {
    try {
      chats.attachments.push(await imageToDataUrl(file));
    } catch {
      flash(tr("That image could not be read."), { bad: true });
    }
  }
  renderAttachments();
  $("#message-input", HTMLTextAreaElement).focus();
}

function renderAttachments() {
  const box = $("#attachments", HTMLElement);
  box.replaceChildren();
  chats.attachments.forEach((src, index) => {
    const remove = el("button", { type: "button", title: tr("Remove"), "aria-label": tr("Remove image") }, icon("close", ""));
    remove.addEventListener("click", () => {
      chats.attachments.splice(index, 1);
      renderAttachments();
    });
    box.append(el("div", { className: "ai-attachment" }, el("img", { src, alt: tr("Image to send") }), remove));
  });
  box.hidden = !chats.attachments.length;
  updateVisionNote();
}

/**
 * The lines under the composer: an image the model may not read; for a
 * closed model added in Settings, whose API the messages go to; and for a
 * model another computer serves, what its provider can do with them.
 */
function updateVisionNote() {
  const model = findModel($("#chat-model", HTMLSelectElement).value);
  const note = $("#vision-note", HTMLElement);
  note.hidden = !chats.attachments.length || !model || model.vision;
  note.textContent = model && model.upstream ? visionNote(model.upstream) : VISION_NOTE;
  const where = $("#upstream-note", HTMLElement);
  const words = !model ? "" : model.upstream ? chatNote(model.upstream, !!model.retired) : model.network ? NETWORK_NOTE : "";
  where.hidden = !words;
  where.textContent = words;
}

const VISION_NOTE = tr("This model isn't marked as reading images. Pick one marked \"reads images\".");

function setupDrop() {
  const zone = $("#chat-main", HTMLElement);
  const hint = $("#drop-hint", HTMLElement);
  let depth = 0;
  /** @param {DragEvent} e */
  const hasFiles = (e) => !!e.dataTransfer && [...e.dataTransfer.types].includes("Files");
  zone.addEventListener("dragenter", (e) => {
    if (!hasFiles(e)) return;
    depth++;
    hint.hidden = false;
  });
  zone.addEventListener("dragleave", () => {
    depth = Math.max(0, depth - 1);
    if (!depth) hint.hidden = true;
  });
  zone.addEventListener("drop", (e) => {
    depth = 0;
    hint.hidden = true;
    if (!hasFiles(e) || !e.dataTransfer) return;
    e.preventDefault();
    addImages(e.dataTransfer.files);
  });
  // Without this, a file dropped anywhere on the page replaces the page.
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => e.preventDefault());
}

/**
 * Puts an image (as a data URL) into the chat's next message.
 * @param {string} src
 */
export function sendImageToChat(src) {
  chats.attachments.push(src);
  const select = $("#chat-model", HTMLSelectElement);
  const current = findModel(select.value);
  // Never a closed model: an image doesn't send a chat to a company by itself.
  const vision = modelsOf("chat").find((m) => m.vision && !m.upstream);
  if ((!current || !current.vision) && vision) select.value = vision.id;
  showView("chat");
  renderAttachments();
  $("#message-input", HTMLTextAreaElement).focus();
}

/** @param {string} text */
export function sendTextToChat(text) {
  const input = $("#message-input", HTMLTextAreaElement);
  input.value = input.value ? `${input.value.trimEnd()}\n${text}` : text;
  showView("chat");
  autosize(input);
  input.focus();
}

// --- Layout ------------------------------------------------------------------

function openSidebar() {
  $("#sidebar", HTMLElement).classList.add("open");
  $("#scrim", HTMLElement).hidden = false;
  $("#sidebar-toggle", HTMLButtonElement).setAttribute("aria-expanded", "true");
}

function closeSidebar() {
  $("#sidebar", HTMLElement).classList.remove("open");
  $("#scrim", HTMLElement).hidden = true;
  $("#sidebar-toggle", HTMLButtonElement).setAttribute("aria-expanded", "false");
}

export function startChat() {
  loadChats();
  $("#new-chat", HTMLButtonElement).prepend(icon("plus", ""));
  $("#sidebar-toggle", HTMLButtonElement).append(icon("chat", ""));
  $("#attach", HTMLButtonElement).append(icon("clip", ""));
  $("#new-chat", HTMLButtonElement).addEventListener("click", newChat);
  $("#sidebar-toggle", HTMLButtonElement).addEventListener("click", openSidebar);
  $("#scrim", HTMLElement).addEventListener("click", closeSidebar);
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeSidebar(); });

  const select = $("#chat-model", HTMLSelectElement);
  select.addEventListener("change", () => {
    const chat = currentChat();
    chat.model = select.value;
    writeStored(STORE_MODEL, chat.model);
    saveChatsSoon();
    updateVisionNote();
    renderTools();
  });
  const systemToggle = $("#system-toggle", HTMLButtonElement);
  const systemPrompt = $("#system-prompt", HTMLTextAreaElement);
  systemToggle.addEventListener("click", () => {
    const box = $("#system-box", HTMLElement);
    box.hidden = !box.hidden;
    systemToggle.setAttribute("aria-expanded", String(!box.hidden));
    if (!box.hidden) systemPrompt.focus();
  });
  systemPrompt.addEventListener("input", () => {
    const chat = currentChat();
    chat.system = systemPrompt.value;
    systemToggle.classList.toggle("set", !!chat.system.trim());
    saveChatsSoon();
  });

  const input = $("#message-input", HTMLTextAreaElement);
  const composer = $("#composer", HTMLFormElement);
  composer.addEventListener("submit", sendMessage);
  input.addEventListener("input", () => autosize(input));
  // On a phone's keyboard Enter starts a new line, and the Send button sends.
  const touch = window.matchMedia("(pointer: coarse)").matches;
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing && !touch) {
      e.preventDefault();
      composer.requestSubmit();
    }
  });
  input.addEventListener("paste", (e) => {
    const files = e.clipboardData ? [...e.clipboardData.files].filter((f) => f.type.startsWith("image/")) : [];
    if (files.length) {
      e.preventDefault();
      addImages(files);
    }
  });
  $("#stop", HTMLButtonElement).addEventListener("click", stopAnswer);
  $("#folder-toggle", HTMLButtonElement).addEventListener("click", () => {
    const box = $("#folder-box", HTMLElement);
    box.hidden = !box.hidden;
    $("#folder-toggle", HTMLButtonElement).setAttribute("aria-expanded", String(!box.hidden));
    if (!box.hidden) $("#folder-path", HTMLInputElement).focus();
  });
  $("#folder-form", HTMLFormElement).addEventListener("submit", pickFolder);
  $("#folder-make", HTMLButtonElement).addEventListener("click", makeFolder);
  $("#folder-forget", HTMLButtonElement).addEventListener("click", () => {
    const chat = currentChat();
    chat.folder = null;
    saveChats();
    renderTools();
  });
  $("#tools-toggle", HTMLButtonElement).addEventListener("click", () => {
    const chat = currentChat();
    chat.toolsOff = !chat.toolsOff || undefined;
    saveChatsSoon();
    renderTools();
  });
  const attachInput = $("#attach-input", HTMLInputElement);
  $("#attach", HTMLButtonElement).addEventListener("click", () => attachInput.click());
  attachInput.addEventListener("change", () => {
    if (attachInput.files) addImages(attachInput.files);
    attachInput.value = "";
  });
  $("#messages", HTMLElement).addEventListener("click", (e) => {
    const button = e.target instanceof Element ? e.target.closest(".copy-code") : null;
    const code = button && button.closest(".code");
    const text = code && code.querySelector("code");
    if (button instanceof HTMLElement && text) copyText(text.textContent || "", button);
  });
  setupDrop();
  events.addEventListener("models", modelsChanged);
  events.addEventListener("tools", renderTools);
  events.addEventListener("mcp", renderTools);
  renderChat();
}
