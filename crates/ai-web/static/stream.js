// @ts-check
// Reads a Server-Sent Events stream, as the chat route sends it. No DOM,
// so Node tests it.

/**
 * Calls `onData` with each JSON object the stream sends, until `[DONE]`
 * or the end. An answer sent in one piece, as JSON, counts as one event.
 * A line that isn't a JSON object is skipped.
 * @param {Response} response
 * @param {(event: Record<string, unknown>) => void} onData
 * @returns {Promise<void>}
 */
export async function readEvents(response, onData) {
  /** @param {unknown} value */
  const give = (value) => {
    if (value !== null && typeof value === "object" && !Array.isArray(value)) {
      onData(/** @type {Record<string, unknown>} */ (value));
    }
  };
  const type = response.headers.get("content-type") || "";
  if (type.includes("application/json")) {
    // The server answered in one piece instead of streaming.
    give(await response.json());
    return;
  }
  if (!response.body) return;
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  /** @type {string[]} */
  let data = [];
  const dispatch = () => {
    const payload = data.join("\n");
    data = [];
    if (payload.trim() === "") return false;
    if (payload.trim() === "[DONE]") return true;
    /** @type {unknown} */
    let event;
    try {
      event = JSON.parse(payload);
    } catch {
      return false;
    }
    give(event);
    return false;
  };
  try {
    for (;;) {
      const { value, done } = await reader.read();
      buffer += decoder.decode(value || new Uint8Array(), { stream: !done });
      let end;
      while ((end = buffer.indexOf("\n")) !== -1) {
        const line = buffer.slice(0, end).replace(/\r$/, "");
        buffer = buffer.slice(end + 1);
        if (line === "") {
          if (dispatch()) return;
        } else if (line.startsWith("data:")) {
          data.push(line.slice(5).replace(/^ /, ""));
        }
      }
      if (done) {
        if (buffer.startsWith("data:")) data.push(buffer.slice(5).replace(/^ /, ""));
        dispatch();
        return;
      }
    }
  } finally {
    reader.cancel().catch(() => {});
  }
}
