// @ts-check
// Tests for what the page shows of updates (update-view.js): the tab
// bar's indicator, the red banner, the result strip, the buttons and the
// switches, against the 6529 release standard's rules. Node only:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { bannerOf, buttonsOf, installsNow, mb, notesOf, pillOf, pollSecondsOf, resultOf, stopWordsOf, switchesOf, whatsNewOf } from "../static/update-view.js";

/** @typedef {import("../static/api-types").UpdateView} UpdateView */

/**
 * @param {Partial<UpdateView>} v
 * @returns {UpdateView}
 */
function view(v) {
  return {
    state: "CURRENT", current: "0.1.0-rc.3", channel: "test", latest: "0.1.0-rc.3", newer: false, urgent: false,
    reason: null, unsafeReason: null, deadlineUnix: null, deadlineReason: null, date: "2026-11-17", notes: "Notes.",
    notesFull: null, notesUrl: null, downloadPage: "https://6529.io/ai", file: null, sequence: 9, published: "2026-11-17T12:00:00Z",
    checkedUnix: 1, error: null, check: true, autoOn: true, transport: "tor", install: "windows", testFeed: false,
    label: "Up to date", tone: "quiet", headline: "You're on the newest release. Checked 12:00 UTC.", details: [],
    buttons: ["Check now"], banner: null, auto: { state: "IDLE", downloadAt: null, progress: null, refused: null, blocked: null, probationUntil: null },
    result: null, whatsNew: null, leaves: "What leaves.", ...v,
  };
}

test("the indicator shows the standard's short labels in its tones", () => {
  assert.deepEqual(pillOf(view({})), { words: "Up to date", tone: "ok", glyph: "checkc" });
  assert.equal(pillOf(view({ label: "Update available" }))?.tone, "calm");
  assert.equal(pillOf(view({ label: "Updating" }))?.tone, "busy");
  assert.equal(pillOf(view({ label: "Needs you" }))?.tone, "need");
  assert.equal(pillOf(view({ label: "Urgent update" }))?.tone, "need");
  assert.equal(pillOf(view({ label: null })), null, "U2, U3 and U13 have no label");
  assert.equal(pillOf(null), null);
});

test("a rolled-back or failed result shows Update failed until closed", () => {
  const result = { outcome: "ROLLED_BACK", line: "0.1.0-rc.3.2 didn't run properly, so 6529 AI went back to 0.1.0-rc.3.1.", atUnix: 500, from: "0.1.0-rc.3.1", to: "0.1.0-rc.3.2", modelsStarting: false };
  const v = view({ result });
  assert.equal(pillOf(v)?.words, "Update failed");
  assert.deepEqual(resultOf(v), { lines: [result.line], tone: "warning", atUnix: 500 });
  assert.equal(resultOf(v, 500), null, "closed in this browser");
  assert.equal(pillOf(v, 500)?.words, "Up to date");
});

test("after an update the strip says so, and that models are starting", () => {
  const v = view({ result: { outcome: "UPDATED", line: "Updated to 0.1.0-rc.3.1.", atUnix: 9, from: "0.1.0-rc.3", to: "0.1.0-rc.3.1", modelsStarting: true } });
  assert.deepEqual(resultOf(v)?.lines, ["Updated to 0.1.0-rc.3.1.", "Models are starting."]);
  assert.equal(resultOf(v)?.tone, "quiet");
});

test("a red state puts its banner on every screen", () => {
  assert.equal(bannerOf(view({})), null);
  const red = "0.1.0-rc.3 is listed as unsafe. It can leak a token. 6529 AI installs 0.1.0-rc.4 by itself.";
  assert.equal(bannerOf(view({ banner: red, tone: "red" })), red);
});

test("the buttons keep the standard's names, the state's own first", () => {
  assert.deepEqual(buttonsOf(view({ buttons: ["Check now", "Update now"] })), ["Update now", "Check now"]);
  assert.deepEqual(buttonsOf(view({ buttons: ["Install now", "Check now"] })), ["Install now", "Check now"]);
  assert.deepEqual(buttonsOf(view({ buttons: ["Try again", "Download", "Check now"] })), ["Try again", "Check now"], "no other words");
  assert.deepEqual(buttonsOf(null), []);
});

test("only a retry that starts an update warns about interrupting requests", () => {
  const newer = view({ newer: true, install: "deb" });
  assert.equal(installsNow("Check now", newer), false);
  assert.equal(installsNow("Update now", newer), true);
  assert.equal(installsNow("Install now", newer), true);
  assert.equal(installsNow("Try again", newer), true);
  assert.equal(installsNow("Try again", view({ sequence: null })), false);
  assert.equal(installsNow("Try again", view({})), false);
  assert.equal(installsNow("Try again", null), false);
});

test("the second switch needs the first, and an install by hand shows none", () => {
  const on = switchesOf(view({}));
  assert.equal(on?.auto, true);
  assert.equal(on?.autoLocked, false);
  assert.equal(on?.autoWords,
    "When 6529 releases an update, 6529 AI installs it by itself while it is idle, answering no request and loading no model. If the new release doesn't start, you may need to reinstall 6529 AI by hand.");
  const off = switchesOf(view({ check: false }));
  assert.equal(off?.auto, false);
  assert.equal(off?.autoLocked, true);
  assert.equal(off?.autoWords, "Download each update from 6529.io/ai and install it yourself.");
  assert.equal(switchesOf(view({ install: "deb", autoOn: false }))?.autoWords, off?.autoWords);
  assert.deepEqual(off?.notes, ["Updates can't install by themselves while Check for new releases is off."]);
  assert.equal(switchesOf(view({ install: null })), null);
  const blocked = switchesOf(view({ auto: { state: "BLOCKED", downloadAt: null, progress: null, refused: null, blocked: "Updates don't install by themselves now. X.", probationUntil: null } }));
  assert.deepEqual(blocked?.notes, ["Updates don't install by themselves now. X."]);
});

test("Settings says how to stop 6529 AI on each system", () => {
  assert.equal(stopWordsOf("mac"),
    "Choose Stop 6529 AI in its icon in the menu bar, and Start 6529 AI there to start it again. It also starts when you open 6529 AI or log in.");
  assert.equal(stopWordsOf("windows"),
    "Choose Stop 6529 AI in its icon in the taskbar's notification area, and Start 6529 AI there to start it again. It also starts when the computer starts.");
  const linux = "In a terminal, sudo systemctl stop 6529-ai stops it, and sudo systemctl start 6529-ai starts it again. It also starts when the computer starts, unless you run sudo systemctl disable 6529-ai.";
  assert.equal(stopWordsOf("deb"), linux);
  // A .tar.gz install updates by hand, and runs the same systemd service.
  assert.equal(stopWordsOf(null, "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"), linux);
  // An install by hand on a Mac or Windows has no icon.
  assert.equal(stopWordsOf(null, "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15"), "Stop the 6529-ai program the way you started it.");
  assert.equal(stopWordsOf(null, "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36"), "Stop the 6529-ai program the way you started it.");
  assert.equal(stopWordsOf(null), "Stop the 6529-ai program the way you started it.");
});

test("notes show as text, What's new once", () => {
  assert.equal(notesOf(view({})), null, "nothing newer");
  const n = notesOf(view({ newer: true, latest: "0.1.0-rc.4", notes: "Short.", notesFull: "# 0.1.0-rc.4\n\n- Long." }));
  assert.deepEqual(n, { title: "Release notes of 0.1.0-rc.4", notes: "# 0.1.0-rc.4\n\n- Long.", full: true, url: "https://6529.io/ai/releases#0.1.0-rc.4" });
  const w = view({ whatsNew: { version: "0.1.0-rc.3", notes: "Notes.", full: false, url: "https://6529.io/ai/releases#0.1.0-rc.3" } });
  assert.equal(whatsNewOf(w)?.title, "What's new in 0.1.0-rc.3");
  assert.equal(whatsNewOf(w, "0.1.0-rc.3"), null, "closed in this browser");
});

test("the page asks often while something moves", () => {
  assert.equal(pollSecondsOf(view({})), 60);
  assert.equal(pollSecondsOf(view({ auto: { state: "DOWNLOADING", downloadAt: null, progress: null, refused: null, blocked: null, probationUntil: null } })), 5);
  assert.equal(pollSecondsOf(null), 60);
  assert.equal(mb(94_000_001), "95 MB");
});
