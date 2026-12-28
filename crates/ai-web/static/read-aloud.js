// @ts-check
// Read aloud: a chat reply spoken by the server's text-to-speech model,
// one piece at a time. The next piece is asked for while one plays, so the
// first words come after one piece's wait, not the whole reply's.

import { tr } from "./language.js";
import { api, errorText, isAbort } from "./api.js";
import { modelsOf } from "./key.js";
import { flash } from "./page.js";

/** The most characters one request speaks: the server's own piece size. */
export const PIECE_CHARS = 250;

/**
 * A reply's words as they are said: code blocks, link targets, images and
 * markdown's marks left out, each line kept as a line.
 * @param {string} markdown
 * @returns {string}
 */
export function spokenText(markdown) {
  return markdown
    // Code blocks, fenced as markdown.js fences them: three or more
    // backticks or tildes, closed by a line of at least as many of the
    // same, or by the end of the reply.
    .replace(/^[ \t]*(`{3,}|~{3,})[^\n]*(\n[\s\S]*?)?(\n[ \t]*\1[`~]*[ \t]*(?=\n|$)|$(?![\s\S]))/gm, "\n")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    // HTML tags, not a comparison such as "x < 5 and y > 2".
    .replace(/<\/?[a-zA-Z][a-zA-Z0-9-]*(\s[^<>\n]*)?\/?>/g, "")
    .replace(/https?:\/\/\S+/g, "")
    .split("\n")
    .map((line) => line
      .replace(/^\s{0,3}(#{1,6}|>+|[-*+]|\d+[.)])\s+/, "")
      .replace(/^\s*\|?(\s*:?-{3,}:?\s*\|)+\s*$/, "")
      .replace(/^\s*([-*_]\s*){3,}$/, "")
      .replace(/\s*\|\s*/g, ", ")
      .replace(/(\*\*|__|\*|~~|`)/g, "")
      // A pair of underscores around words marks emphasis; snake_case,
      // _private and trailing_ keep theirs.
      .replace(/(^|\W)_([^_\s](?:[^_]*[^_\s])?)_(?=\W|$)/g, "$1$2")
      .replace(/^[,\s]+|[,\s]+$/g, "")
      .replace(/\s{2,}/g, " "))
    .filter((line) => line)
    .join("\n");
}

/** Marks that end a sentence, and those that may follow one. */
const ENDS = ".!?…";
const CLOSERS = "\"')]”’.!?";

/**
 * The sentences of `text`, as the server's speech route finds them: each
 * ends after `.`, `!`, `?` or `…` and the marks that close it, before
 * whitespace, and at a line break.
 * @param {string} text
 * @returns {string[]}
 */
export function sentences(text) {
  /** @type {string[]} */
  const out = [];
  let current = "";
  const push = () => {
    if (current.trim()) out.push(current.trim());
    current = "";
  };
  const chars = [...text];
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i];
    if (c === "\n") {
      push();
      continue;
    }
    if (/\s/.test(c)) {
      if (current && !current.endsWith(" ")) current += " ";
      continue;
    }
    current += c;
    if (ENDS.includes(c)) {
      while (i + 1 < chars.length && CLOSERS.includes(chars[i + 1])) current += chars[++i];
      if (i + 1 >= chars.length || /\s/.test(chars[i + 1])) push();
    }
  }
  push();
  return out;
}

/**
 * `text` in pieces of at most `most` characters, cut at the ends of
 * sentences, else after a word, else wherever the count runs out: as the
 * server's speech route cuts it.
 * @param {string} text
 * @param {number} [most]
 * @returns {string[]}
 */
export function pieces(text, most = PIECE_CHARS) {
  const length = (/** @type {string} */ s) => [...s].length;
  /** @type {string[]} */
  const out = [];
  let current = "";
  for (const sentence of sentences(text)) {
    const n = length(current);
    if (n > 0 && n + length(sentence) + 1 > most) {
      out.push(current);
      current = "";
    }
    if (length(sentence) <= most) {
      current = current ? `${current} ${sentence}` : sentence;
      continue;
    }
    let rest = sentence;
    while (length(rest) > most) {
      const head = [...rest].slice(0, most).join("");
      const space = head.lastIndexOf(" ");
      const cut = space > 0 ? space : head.length;
      out.push(rest.slice(0, cut).trim());
      rest = rest.slice(cut).trimStart();
    }
    current = rest;
  }
  out.push(current);
  return out.filter((p) => p.trim());
}

/** The text-to-speech model chat reads with: the first this computer serves. */
export function readingModel() {
  const m = modelsOf("voice").find((v) => !v.network && !v.upstream);
  return m ? m.id : "";
}

/**
 * The reading under way: which reply, and how to stop it.
 * @type {{ key: unknown, stop: () => void } | null}
 */
let reading = null;

/**
 * Whether `key`'s reply is being read now.
 * @param {unknown} key
 */
export function isReading(key) {
  return !!reading && reading.key === key;
}

/** Stops the reading under way, if any. */
export function stopReading() {
  if (reading) reading.stop();
}

/**
 * Reads `text` aloud, stopping any other reading first. `changed` runs
 * when it starts and when it ends, so the reply's button can say so.
 * @param {unknown} key The reply, so its button knows it is the one read.
 * @param {string} text Its markdown.
 * @param {() => void} changed
 */
export async function readAloud(key, text, changed) {
  stopReading();
  const model = readingModel();
  const parts = pieces(spokenText(text));
  if (!model || !parts.length) return;
  const controller = new AbortController();
  /** @type {HTMLAudioElement | null} */
  let playing = null;
  const me = {
    key,
    stop: () => {
      controller.abort();
      if (playing) playing.pause();
    },
  };
  reading = me;
  changed();
  /** @param {string} input */
  const speak = async (input) => {
    const response = await api("/v1/audio/speech", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ model, input, response_format: "wav" }),
      signal: controller.signal,
    });
    return URL.createObjectURL(await response.blob());
  };
  /** @type {Promise<string> | null} */
  let next = speak(parts[0]);
  let url = "";
  try {
    for (let i = 0; i < parts.length && next; i++) {
      // Awaiting a request that failed throws here, in its turn.
      url = await next;
      next = i + 1 < parts.length ? speak(parts[i + 1]) : null;
      // .catch makes a new promise: until its turn, the next request's
      // failure counts as handled, and awaiting `next` still throws it.
      if (next) next.catch(() => {});
      const audio = new Audio(url);
      playing = audio;
      await new Promise((resolve, reject) => {
        audio.addEventListener("ended", resolve, { once: true });
        audio.addEventListener("pause", resolve, { once: true });
        audio.addEventListener("error", () => reject(new Error(tr("This browser could not play the audio."))), { once: true });
        audio.play().catch(reject);
      });
      URL.revokeObjectURL(url);
      url = "";
      if (controller.signal.aborted) break;
    }
  } catch (err) {
    if (!isAbort(err) && !controller.signal.aborted) {
      flash(errorText(err, err instanceof Error ? err.message : tr("The reply could not be read aloud.")), { bad: true });
    }
  } finally {
    // Every piece's audio is let go: the one playing, and the next one
    // once its request ends.
    if (url) URL.revokeObjectURL(url);
    if (next) next.then((u) => URL.revokeObjectURL(u), () => {});
    if (reading === me) reading = null;
    changed();
  }
}
