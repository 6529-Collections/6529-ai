// @ts-check
// How a section of the page follows something under way, such as a model's
// download or its engine's start: it reads itself again every few seconds
// until nothing is under way. It touches the page only through what it is
// given, so the tests run it in Node.

/**
 * What following needs from the browser.
 * @typedef {{ hidden: () => boolean, later: (fn: () => void, ms: number) => unknown }} PollEnv
 */

/** @type {PollEnv} */
const BROWSER = {
  hidden: () => document.hidden,
  later: (fn, ms) => window.setTimeout(fn, ms),
};

/**
 * Reads the section in `box` again `ms` from now. If the page is hidden
 * then (another tab in front, the screen asleep) or a question waits for
 * an answer in the section, it waits another `ms` and looks again, so the
 * section catches up as soon as it can be read. It stops only once the
 * section is gone from the page: a redraw put a new one in its place.
 * @param {{ readonly isConnected: boolean, querySelector: (selector: string) => unknown }} box
 * @param {() => void} reload Draws the section again; the new drawing follows on if still needed.
 * @param {number} ms
 * @param {PollEnv} [env]
 */
export function followWhileBusy(box, reload, ms, env = BROWSER) {
  env.later(() => {
    if (!box.isConnected) return;
    if (env.hidden() || box.querySelector("[role=alertdialog]")) followWhileBusy(box, reload, ms, env);
    else reload();
  }, ms);
}
