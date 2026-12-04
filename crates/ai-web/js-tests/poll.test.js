// @ts-check
// Tests for how a Provider section follows a download or an engine's start
// (poll.js). Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { followWhileBusy } from "../static/poll.js";

/**
 * A page with a clock the test moves by hand.
 * @param {{ hidden?: boolean, dialog?: boolean }} [start]
 */
function fakePage(start = {}) {
  /** @type {{ fn: () => void, ms: number }[]} */
  const timers = [];
  const page = {
    hidden: !!start.hidden,
    dialog: !!start.dialog,
    reloads: 0,
    box: {
      isConnected: true,
      /** @param {string} selector */
      querySelector(selector) {
        return selector === "[role=alertdialog]" && page.dialog ? {} : null;
      },
    },
    env: {
      hidden: () => page.hidden,
      /** @param {() => void} fn @param {number} ms */
      later(fn, ms) { timers.push({ fn, ms }); },
    },
    /** Runs the timers due now, as one tick of the clock. */
    tick() {
      for (const t of timers.splice(0)) t.fn();
    },
    pending: () => timers.length,
  };
  return page;
}

test("a visible section is read again after the wait", () => {
  const p = fakePage();
  followWhileBusy(p.box, () => { p.reloads++; }, 3000, p.env);
  assert.equal(p.pending(), 1);
  p.tick();
  assert.equal(p.reloads, 1);
});

test("a page hidden when the time comes keeps following, and catches up once shown", () => {
  // A tester's Mac slept with a 21.4 GB download under way: the page stayed
  // at 1.3 GB, because the check found the page hidden once and stopped.
  const p = fakePage({ hidden: true });
  followWhileBusy(p.box, () => { p.reloads++; }, 3000, p.env);
  for (let i = 0; i < 100; i++) {
    p.tick();
    assert.equal(p.reloads, 0, "nothing is read while the page is hidden");
    assert.equal(p.pending(), 1, "it never stops looking");
  }
  p.hidden = false;
  p.tick();
  assert.equal(p.reloads, 1);
});

test("a question waiting in the section holds the reading back without ending it", () => {
  const p = fakePage({ dialog: true });
  followWhileBusy(p.box, () => { p.reloads++; }, 3000, p.env);
  p.tick();
  assert.equal(p.reloads, 0);
  assert.equal(p.pending(), 1);
  p.dialog = false;
  p.tick();
  assert.equal(p.reloads, 1);
});

test("a section drawn anew in the meantime ends the old one's following", () => {
  const p = fakePage({ hidden: true });
  followWhileBusy(p.box, () => { p.reloads++; }, 3000, p.env);
  p.tick();
  p.box.isConnected = false;
  p.hidden = false;
  p.tick();
  assert.equal(p.reloads, 0);
  assert.equal(p.pending(), 0);
});

test("the wait asked for is the wait used", () => {
  /** @type {number[]} */
  const waits = [];
  const box = { isConnected: true, querySelector: () => null };
  followWhileBusy(box, () => {}, 1234, { hidden: () => false, later: (_fn, ms) => { waits.push(ms); } });
  assert.deepEqual(waits, [1234]);
});
