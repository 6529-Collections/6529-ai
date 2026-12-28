// @ts-check
// Requests to the API, signed in by the page's session or with the app key
// saved in this browser, and the errors they end in.

import { tr } from "./language.js";
import { flash, forgetSession, setKeyState, state } from "./page.js";

/** An HTTP error from the API, or status 0 when the API didn't answer. */
export class ApiError extends Error {
  /**
   * @param {number} status
   * @param {string} message The API's own message, or the page's when it sent none.
   * @param {string} [code] The API's error code, such as "scope_denied".
   */
  constructor(status, message, code = "") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/**
 * Whether `err` is a request the page stopped itself.
 * @param {unknown} err
 */
export function isAbort(err) {
  return err instanceof Error && err.name === "AbortError";
}

/** What fixes a missing sign-in, said wherever the page needs one. */
export const SIGN_IN = tr("Run 6529-ai-cli open on this computer to sign in.");

/**
 * The headers that sign a request in: the app key on /v1, never on the
 * management API; the page's session on the management API, and on /v1
 * when there is no key; and the session's CSRF token on every change.
 * @param {string} path
 * @param {string} method
 * @param {string} key The saved app key, or "".
 * @param {{ csrf: string | null, id: string }} session
 * @returns {Record<string, string>}
 */
export function signInHeaders(path, method, key, session) {
  /** @type {Record<string, string>} */
  const headers = {};
  const management = path.startsWith("/ai/");
  if (key && !management) headers.Authorization = `Bearer ${key}`;
  else if (session.id) headers.Authorization = `Session ${session.id}`;
  const m = method.toUpperCase();
  if (session.csrf && m !== "GET" && m !== "HEAD") headers["X-CSRF-Token"] = session.csrf;
  return headers;
}

/**
 * Sends a request with the headers that sign it in, and no cookie.
 * Resolves with a response that is OK, or throws an ApiError. A 401 also
 * says what fixes it.
 * @param {string} path
 * @param {RequestInit} [options]
 * @returns {Promise<Response>}
 */
export async function api(path, options = {}) {
  const headers = new Headers(options.headers || {});
  const management = path.startsWith("/ai/");
  const method = (options.method || "GET").toUpperCase();
  for (const [name, value] of Object.entries(signInHeaders(path, method, state.key, state.session))) headers.set(name, value);
  let response;
  try {
    response = await fetch(path, { ...options, headers, credentials: "omit" });
  } catch (err) {
    if (isAbort(err)) throw err;
    setKeyState("lost");
    throw new ApiError(0, tr("Could not reach the API. Check that 6529 AI is running."));
  }
  if (response.ok) return response;
  let message = tr`The API answered ${response.status} ${response.statusText}.`.replace(" .", ".");
  let code = "";
  try {
    const body = await response.json();
    const error = body && typeof body === "object" ? body.error : null;
    if (error && typeof error.message === "string") message = error.message;
    if (error && typeof error.code === "string") code = error.code;
  } catch {
    // Not JSON: keep the status line.
  }
  if (response.status === 401 && management) {
    // The session ended on the server, if there was one.
    forgetSession();
    message = tr`This needs a sign-in. ${SIGN_IN}`;
  } else if (response.status === 401) {
    message = state.key
      ? tr("The API refused this app key. Check it and paste it again.")
      : tr`This server needs a sign-in or an app key. ${SIGN_IN}`;
    setKeyState(state.key ? "refused" : "none");
    // With no key saved, each screen says how to sign in; a refused key
    // is news, and the strip says so.
    if (state.key) flash(message, { bad: true, offerKey: true });
  }
  throw new ApiError(response.status, message, code);
}

/**
 * Sends JSON, or nothing, and reads the JSON answer. The management API's
 * answers have the types api-types.d.ts gives, generated from the Rust
 * that writes them, so the caller names the type it expects.
 * @template T
 * @param {string} path
 * @param {string} [method]
 * @param {unknown} [body]
 * @param {AbortSignal} [signal]
 * @returns {Promise<T>}
 */
export async function callJson(path, method = "GET", body = undefined, signal = undefined) {
  /** @type {RequestInit} */
  const options = { method, signal };
  if (body !== undefined) {
    options.headers = { "Content-Type": "application/json" };
    options.body = JSON.stringify(body);
  }
  const response = await api(path, options);
  return response.json();
}

/**
 * What to tell the person when a request fails. Browser errors such as
 * "Failed to fetch" or a JSON syntax error mean nothing to them.
 * @param {unknown} err
 * @param {string} otherwise
 */
export function errorText(err, otherwise) {
  if (isAbort(err)) return tr("Stopped.");
  return err instanceof ApiError ? err.message : otherwise;
}
