// @ts-check
// Tests for the Linux guest's words (guest-words.js): what the Provider
// screen says before the guest downloads, its row under Offers, and when a
// failed session offer offers Try again. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import { guestAsk, guestAsksFirst, guestRetry, guestRow, guestSourceLink } from "../static/guest-words.js";

/**
 * @typedef {import("../static/api-types").GuestView} GuestView
 * @typedef {import("../static/api-types").OfferStatus} OfferStatus
 */

const FOLDER = "bafybeihkoviema7g3gxyt6la7vd5ho32ictqbilu3wnlo3rs7ewhnp7lly";

/**
 * A guest not yet downloaded, with `over` set.
 * @param {Partial<GuestView>} [over]
 * @returns {GuestView}
 */
function guest(over = {}) {
  return {
    state: "missing",
    accepted: false,
    linux: "6.18.63",
    archive: "6529-ai-guest-arm64.tar.zst",
    archiveBytes: 74_598_615,
    sha256: "bcdc7536c1ae1312a34bf893c6a4b87c261b81a9a7cce76157eceedc1e9d6b74",
    cid: "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi",
    unpackedBytes: 483_662_336,
    doneBytes: 0,
    via: null,
    reason: null,
    folderCid: FOLDER,
    folderUrl: `https://gateway.example/ipfs/${FOLDER}/`,
    sourceBytes: 900_000_000,
    ...over,
  };
}

test("turning sessions on asks first only before the person agreed to the download", () => {
  assert.equal(guestAsksFirst("vm", guest()), true);
  assert.equal(guestAsksFirst("hosting", guest({ state: "failed" })), true);
  assert.equal(guestAsksFirst("vm", guest({ accepted: true })), false, "a later guest downloads without asking");
  assert.equal(guestAsksFirst("vm", guest({ state: "ready" })), false);
  assert.equal(guestAsksFirst("ipfs", guest()), false);
  assert.equal(guestAsksFirst("vm", null), false, "Linux with gVisor boots no guest");
});

test("the question says what downloads, its size, its license and where its source is", () => {
  const w = guestAsk("vm", guest());
  assert.equal(w.question, "Download the Linux guest?");
  assert.equal(w.words, "Sessions boot a Linux guest, which 6529 publishes apart from the app: 74.6 MB to download, 484 MB on disk.");
  assert.equal(w.license, "Linux and most of the programs in it are under the GPL. Its source and licenses are here:");
  assert.equal(w.go, "Download and turn on");
  assert.equal(w.keep, "Keep VMs off");
  assert.equal(guestAsk("hosting", guest()).keep, "Keep hosting off");
  assert.ok(w.how.includes("SHA-256") && w.how.includes("IPFS CID"));
  // A How? holds 35 words at most; a button 4, starting with a verb.
  assert.ok(w.how.split(/\s+/).length <= 35, w.how);
  assert.ok(w.go.split(" ").length <= 4 && w.keep.split(" ").length <= 4);
});

test("the source is the published folder through the gateway, or its CID with none", () => {
  assert.deepEqual(guestSourceLink(guest()), { href: `https://gateway.example/ipfs/${FOLDER}/`, text: `https://gateway.example/ipfs/${FOLDER}/` });
  assert.deepEqual(guestSourceLink(guest({ folderUrl: null })), { href: `ipfs://${FOLDER}/`, text: `ipfs://${FOLDER}/` });
});

test("the guest's row says where it stands in one short sentence", () => {
  assert.deepEqual(guestRow(guest()), { tone: "off", word: "Not downloaded", words: "74.6 MB to download the first time sessions start." });
  assert.deepEqual(guestRow(guest({ state: "fetching", doneBytes: 12_000_000, via: "gateway" })),
    { tone: "wait", word: "Downloading", words: "12.0 MB of 74.6 MB through a gateway." });
  assert.equal(guestRow(guest({ state: "fetching", doneBytes: 0, via: "kubo" })).words, "0 bytes of 74.6 MB through Kubo.");
  assert.equal(guestRow(guest({ state: "unpacking" })).word, "Unpacking");
  assert.deepEqual(guestRow(guest({ state: "ready" })), { tone: "ok", word: "Ready", words: "Linux 6.18.63 and Debian 13, 484 MB on disk." });
  const offline = "the Linux guest didn't download: download failed: error sending request. Check that this computer is online, then try again";
  assert.deepEqual(guestRow(guest({ state: "failed", reason: offline })), { tone: "bad", word: "Failed", words: `T${offline.slice(1)}.` });
  for (const state of /** @type {const} */ (["missing", "fetching", "unpacking", "ready"])) {
    const words = guestRow(guest({ state, doneBytes: 1_000_000, via: "kubo" })).words;
    assert.ok(words.split(" ").length <= 12, words);
  }
});

test("a session offer that failed for its guest offers Try again", () => {
  /** @type {OfferStatus} */
  const failed = { offer: "vm", state: "failed", reason: "the Linux guest didn't download" };
  assert.equal(guestRetry(failed, guest({ state: "failed" })), true);
  assert.equal(guestRetry({ ...failed, offer: "hosting" }, guest({ state: "failed" })), true);
  assert.equal(guestRetry(failed, guest({ state: "ready" })), false, "it failed for another reason");
  assert.equal(guestRetry({ offer: "vm", state: "off" }, guest({ state: "failed" })), false);
  assert.equal(guestRetry({ ...failed, offer: "ipfs" }, guest({ state: "failed" })), false);
  assert.equal(guestRetry(failed, null), false);
});
