// @ts-check
// Speech: a recording or an audio file, written down by the server's
// speech model.

import { tr } from "./language.js";
import { ApiError, api, errorText, isAbort } from "./api.js";
import { sendTextToChat } from "./chat.js";
import { fillSelect, modelsOf } from "./key.js";
import { $, canCall, copyText, el, events, icon } from "./page.js";

/** @type {MediaRecorder | null} */
let recorder = null;
let recordTimer = 0;
/** @type {{ blob: Blob, name: string } | null} */
let audio = null;
/** @type {AbortController | null} */
let speechController = null;

/** @param {string} type */
function audioExtension(type) {
  if (type.includes("webm")) return "webm";
  if (type.includes("ogg")) return "ogg";
  if (type.includes("mp4") || type.includes("aac")) return "m4a";
  if (type.includes("mpeg")) return "mp3";
  if (type.includes("wav")) return "wav";
  return "audio";
}

/** @param {string} text */
function say(text, bad = false) {
  const status = $("#speech-status", HTMLElement);
  status.replaceChildren();
  if (bad) status.append(icon("alert", "g bad"));
  status.append(el("span", { textContent: text }));
  status.classList.toggle("bad", bad);
}

/**
 * @param {Blob} blob
 * @param {string} name
 */
function setAudio(blob, name) {
  const preview = $("#audio-preview", HTMLAudioElement);
  if (preview.src) URL.revokeObjectURL(preview.src);
  audio = { blob, name };
  preview.src = URL.createObjectURL(blob);
  preview.hidden = false;
  $("#transcribe", HTMLButtonElement).disabled = false;
  transcribe();
}

/** @param {string} text */
function recordLabel(text) {
  const button = $("#record", HTMLButtonElement);
  button.replaceChildren(icon("mic", ""), el("span", { textContent: text }));
}

async function toggleRecording() {
  if (recorder) {
    recorder.stop();
    return;
  }
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia || typeof MediaRecorder === "undefined") {
    say(tr("This browser can't record here. Recording needs a secure address such as 127.0.0.1. You can choose an audio file instead."));
    return;
  }
  const button = $("#record", HTMLButtonElement);
  let stream;
  // The permission prompt can take a while; a second click must not ask twice.
  button.disabled = true;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  } catch (err) {
    const why = err instanceof Error ? err.message || err.name : String(err);
    say(tr`The microphone is not available (${why}).`, true);
    return;
  } finally {
    button.disabled = false;
  }
  /** @type {Blob[]} */
  const chunks = [];
  const active = new MediaRecorder(stream);
  recorder = active;
  active.addEventListener("dataavailable", (e) => { if (e.data.size) chunks.push(e.data); });
  active.addEventListener("stop", () => {
    stream.getTracks().forEach((t) => t.stop());
    const type = active.mimeType || "audio/webm";
    recorder = null;
    clearInterval(recordTimer);
    recordLabel(tr("Record"));
    button.classList.replace("btn-danger", "btn-primary");
    $("#record-time", HTMLElement).textContent = "";
    if (chunks.length) setAudio(new Blob(chunks, { type }), `recording.${audioExtension(type)}`);
  });
  active.start();
  say("");
  const started = Date.now();
  const tick = () => {
    const s = Math.floor((Date.now() - started) / 1000);
    $("#record-time", HTMLElement).textContent = tr`Recording ${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };
  tick();
  recordTimer = window.setInterval(tick, 500);
  recordLabel(tr("Stop recording"));
  button.classList.replace("btn-primary", "btn-danger");
}

/** @param {Event} [event] */
async function transcribe(event) {
  if (event) event.preventDefault();
  if (!audio || speechController) return;
  const model = $("#speech-model", HTMLSelectElement).value;
  say("");
  if (!model) {
    say(canCall() ? tr("This server has no speech model.") : tr("Sign in first: run 6529-ai-cli open on this computer."));
    return;
  }
  const form = new FormData();
  form.append("file", audio.blob, audio.name);
  form.append("model", model);
  form.append("response_format", "json");
  speechController = new AbortController();
  $("#transcribe", HTMLButtonElement).disabled = true;
  $("#transcribe-cancel", HTMLButtonElement).hidden = false;
  say(tr("Turning speech into text..."));
  try {
    const response = await api("/v1/audio/transcriptions", { method: "POST", body: form, signal: speechController.signal });
    const type = response.headers.get("content-type") || "";
    /** @type {unknown} */
    const text = type.includes("json") ? (await response.json()).text : await response.text();
    if (typeof text !== "string") throw new ApiError(0, tr("The API sent no text back."));
    $("#speech-text", HTMLTextAreaElement).value = text.trim();
    $("#speech-result", HTMLElement).hidden = false;
    say(text.trim() ? "" : tr("No speech was found in the audio."));
  } catch (err) {
    say(errorText(err, tr("The API's answer could not be read as text.")), !isAbort(err));
  } finally {
    speechController = null;
    $("#transcribe", HTMLButtonElement).disabled = false;
    $("#transcribe-cancel", HTMLButtonElement).hidden = true;
  }
}

export function startSpeech() {
  recordLabel(tr("Record"));
  $("#record", HTMLButtonElement).addEventListener("click", toggleRecording);
  $("#audio-label", HTMLElement).prepend(icon("out", ""));
  const file = $("#audio-file", HTMLInputElement);
  file.addEventListener("change", () => {
    const chosen = file.files && file.files[0];
    if (chosen) setAudio(chosen, chosen.name);
    file.value = "";
  });
  $("#speech-form", HTMLFormElement).addEventListener("submit", transcribe);
  $("#transcribe-cancel", HTMLButtonElement).addEventListener("click", () => { if (speechController) speechController.abort(); });
  const copy = $("#speech-copy", HTMLButtonElement);
  copy.prepend(icon("copy", ""));
  copy.addEventListener("click", () => copyText($("#speech-text", HTMLTextAreaElement).value, copy));
  const toChat = $("#speech-to-chat", HTMLButtonElement);
  toChat.prepend(icon("chat", ""));
  toChat.addEventListener("click", () => {
    const text = $("#speech-text", HTMLTextAreaElement).value.trim();
    if (text) sendTextToChat(text);
  });
  events.addEventListener("models", () => fillSelect($("#speech-model", HTMLSelectElement), modelsOf("speech")));
}
