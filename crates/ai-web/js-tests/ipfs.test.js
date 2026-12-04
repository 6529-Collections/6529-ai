// @ts-check
// Tests for the IPFS section's words (ipfs-words.js): what turning IPFS on
// does and exposes, how Kubo stands, each model's place in IPFS, and the
// storage limit's request body. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import {
  ipfsDoes, ipfsExposes, ipfsFirewall, ipfsModelWords, ipfsOnWarning, ipfsRoom, ipfsStateWords, ipfsTraffic, storageBody,
} from "../static/ipfs-words.js";

/**
 * @typedef {import("../static/api-types").IpfsView} IpfsView
 * @typedef {import("../static/api-types").IpfsModel} IpfsModel
 */

/**
 * A view of IPFS off, with `over` set; the state's own fields come with it.
 * @param {Record<string, unknown>} over
 * @returns {IpfsView}
 */
function view(over) {
  return /** @type {IpfsView} */ (/** @type {unknown} */ ({
    state: "off",
    storageGb: 10,
    announce: true,
    fromPage: false,
    limitBytes: 10e9,
    storedBytes: 0,
    freeBytes: 10e9,
    port: 4001,
    kubo: null,
    models: [],
    other: [],
    ...over,
  }));
}

/**
 * @param {Partial<IpfsModel>} over
 * @returns {IpfsModel}
 */
function model(over) {
  return { name: "qwen3-4b-gguf", files: 2, bytes: 2.5e9, sinceUnix: 1_800_000_000, shared: true, adding: false, note: null, ...over };
}

test("before IPFS turns on, the page says what it exposes and its limits", () => {
  const on = ipfsExposes({ announce: true, port: 4001 });
  const all = on.join(" ");
  assert.match(all, /joins the public IPFS network/);
  assert.match(all, /announces this computer's IP address in the public IPFS DHT/);
  assert.match(all, /up to 48 hours after IPFS is off/);
  assert.match(all, /port 4001, TCP and UDP, on every address/);
  assert.match(all, /doesn't open a port on your router/);
  assert.match(all, /public IPFS relay/);
  assert.match(all, /no limit on bandwidth/);
  assert.match(all, /never goes through Tor/);
  const quiet = ipfsExposes({ announce: false, port: 4111 }).join(" ");
  assert.match(quiet, /announces nothing/);
  assert.match(quiet, /port 4111/);
  assert.doesNotMatch(quiet, /relay/, "without announcing there is no relay to name");
  for (const line of [...on, ...ipfsDoes({ announce: true, storageGb: 10 })]) {
    assert.ok(line.endsWith("."), line);
    for (const s of line.split(/(?<=\.) /)) assert.ok(s.split(/\s+/).length <= 35, `a sentence over 35 words: ${s}`);
  }
  assert.match(ipfsDoes({ announce: true, storageGb: 25 })[0], /up to 25 GB, and shares them/);
  assert.match(ipfsDoes({ announce: false, storageGb: 2.5 })[0], /up to 2.5 GB\. Other computers find them here only/);
});

test("each system's firewall gets its own sentence", () => {
  assert.match(ipfsFirewall("windows"), /Windows Defender Firewall/);
  assert.match(ipfsFirewall("macos"), /macOS asks whether ipfs may accept incoming connections/);
  assert.match(ipfsFirewall("linux"), /ufw/);
  assert.match(ipfsFirewall("other"), /firewall/);
});

test("the Machine switch asks with the settings that will hold", () => {
  assert.equal(
    ipfsOnWarning({ announce: true, storageGb: 10, port: 4001 }),
    "Kubo joins the public IPFS network and takes connections on port 4001. It keeps your models in IPFS, up to 10 GB, and announces this computer's address as their holder. The IPFS section says more.",
  );
  assert.doesNotMatch(ipfsOnWarning({ announce: false, storageGb: 10, port: 4001 }), /announces/);
});

test("IPFS's state reads as a sentence, with Kubo's peers while it runs", () => {
  assert.match(ipfsStateWords(view({})), /^Off\. Kubo doesn't run/);
  assert.equal(ipfsStateWords(view({ state: "failed", reason: "Kubo not found" })), "Failed: Kubo not found");
  const kubo = { version: "0.43.1", peerId: "12D3KooW", peers: 1, addresses: [], blocksSent: 3, bytesSent: 3e9, bytesReceived: 0, totalOut: 3.2e9, totalIn: 1e6 };
  assert.equal(ipfsStateWords(view({ state: "running", kubo })), "On. Kubo 0.43.1 is connected to 1 peer, and announces this computer as a holder of the models below.");
  assert.equal(ipfsStateWords(view({ state: "running", announce: false, kubo: { ...kubo, peers: 12 } })), "On. Kubo 0.43.1 is connected to 12 peers. It announces nothing.");
  assert.equal(ipfsTraffic(kubo), "Sent 3.0 GB of files to peers since Kubo started, and 3.2 GB in all, the DHT's traffic included. Received 0 bytes of files.");
  assert.equal(ipfsRoom(view({ storedBytes: 2.5e9, freeBytes: 7.5e9 })), "The pins take 2.5 GB of 10 GB. 7.5 GB is left.");
});

test("each model says where it stands in IPFS", () => {
  assert.deepEqual(ipfsModelWords(model({})), { tone: "ok", word: "Shared", words: "2 files, 2.5 GB, since 2027-01-15 08:00 UTC." });
  assert.equal(ipfsModelWords(model({ adding: true })).word, "Adding");
  const kept = ipfsModelWords(model({ files: 0, bytes: 0, note: "its files are not in IPFS: they need 15.6 GB, more than the 7.5 GB left under the storage limit" }));
  assert.equal(kept.word, "Kept out");
  assert.equal(kept.words, "Its files are not in IPFS: they need 15.6 GB, more than the 7.5 GB left under the storage limit.");
  assert.match(ipfsModelWords(model({ shared: false, files: 0, bytes: 0 })).words, /still served here/);
  assert.match(ipfsModelWords(model({ shared: false })).words, /pins go when IPFS next starts/);
});

test("the storage limit takes GB as people type them", () => {
  assert.deepEqual(storageBody(" 25 "), { storageGb: 25 });
  assert.deepEqual(storageBody("2.5 GB"), { storageGb: 2.5 });
  for (const bad of ["", "0", "-3", "ten", "Infinity"]) assert.throws(() => storageBody(bad), /above 0/, bad);
  assert.throws(() => storageBody("2000000"), /at most/);
});
