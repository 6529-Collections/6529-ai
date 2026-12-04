// @ts-check
// Tests for the Provider and Keys screens' words and requests (format.js):
// sizes, times and states in words, the bodies sent to the management API,
// and what the screens read from its answers. Node only, no packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";

import {
  SANDBOXES_LINUX_ONLY, WAIT_ARGV, accessText, coresHint, isolationKind, isolationLine, sandboxesHere, commandBody, imageLabel, internetBody, sessionBody, timeLimitText, tlsText,
  asleepRows, sleeps, sleptText, wokeText,
  checkpointPlace, checkpointSaved, egressText, errorLine, forgetWarning, formatBytes,
  caFileName, formatClock, formatDuration, formatUtc, guardText, injectText, isolationText, issueBody, andList, keyBody, keyState, limitsText,
  machineFacts, offerName, offerNoun, offerOffWarning, offerPath, offerState, offersAnswer, offerSwitchBody, pinBody,
  proxyUrl, registryHere, registryQuery, registryWhat, resumeBody, routeBody, routeUrl, sentence, shortHash, splitList,
  stopServingWarning, suspendedText, suspendWarning, gpuGrantText, gpuWhoText, freeGpus,
} from "../static/format.js";

/**
 * @typedef {import("../static/api-types").MachineProfile} MachineProfile
 * @typedef {import("../static/api-types").OffersReply} OffersReply
 * @typedef {import("../static/api-types").OfferStatus} OfferStatus
 * @typedef {import("../static/api-types").CheckpointRecord} CheckpointRecord
 * @typedef {import("../static/api-types").SuspendedSession} SuspendedSession
 * @typedef {import("../static/api-types").RegistryModelReply} RegistryModelReply
 */

/** @returns {MachineProfile} */
function machine() {
  return {
    os: "windows",
    arch: "x86_64",
    cpu: { model: "Test CPU", physical_cores: 24, logical_cores: 48, missing_features: [] },
    memory_bytes: 406e9,
    unified_memory: false,
    gpus: [],
    disks: [{ mount: "D:\\", total_bytes: 500e9, free_bytes: 157e9, ephemeral: false }],
    virtualization: { kvm: false, apple_virtualization: false, hyper_v: true, hypervisor_platform: false },
    cloud: { provider: "aws", instance_type: "m8i.12xlarge", charges_egress: true },
    on_battery: null,
    public_address: null,
  };
}

test("sizes are in decimal units, rounded to fit", () => {
  assert.equal(formatBytes(0), "0 bytes");
  assert.equal(formatBytes(1), "1 byte");
  assert.equal(formatBytes(999), "999 bytes");
  assert.equal(formatBytes(1000), "1.0 KB");
  assert.equal(formatBytes(1048576), "1.0 MB");
  assert.equal(formatBytes(5e9), "5.0 GB");
  assert.equal(formatBytes(141e9), "141 GB");
  assert.equal(formatBytes(999.6e6), "1.0 GB");
  assert.equal(formatBytes(-1), "unknown");
  assert.equal(formatBytes(Number.NaN), "unknown");
});

test("durations keep their two largest units", () => {
  assert.equal(formatDuration(45_000), "45 s");
  assert.equal(formatDuration(12 * 60_000 + 5000), "12 min");
  assert.equal(formatDuration((2 * 60 + 5) * 60_000), "2 h 5 min");
  assert.equal(formatDuration(3 * 3600_000), "3 h");
  assert.equal(formatDuration((24 + 4) * 3600_000), "1 day 4 h");
  assert.equal(formatDuration(3 * 86400_000), "3 days");
  assert.equal(formatDuration(-5), "unknown");
});

test("times are UTC, as the command line shows them", () => {
  assert.equal(formatUtc(Date.UTC(2026, 10, 13, 14, 3, 21)), "2026-11-13 14:03 UTC");
  assert.equal(formatClock(Date.UTC(2026, 10, 13, 14, 3, 21)), "14:03:21 UTC");
  assert.equal(formatUtc(0), "unknown");
});

test("offers have their names and their states' words", () => {
  assert.equal(offerName("internet-access"), "Internet access");
  assert.equal(offerName("vm"), "VMs");
  assert.deepEqual(offerState({ offer: "ipfs", state: "failed", reason: "no Kubo" }), { state: "failed", words: "no Kubo" });
  assert.deepEqual(offerState({ offer: "vm", state: "off" }), { state: "off", words: null });
  assert.deepEqual(offerState({ offer: "inference", state: "running", detail: "1 of 1 models ready" }), { state: "running", words: "1 of 1 models ready" });
  assert.deepEqual(offerState({ offer: "hosting", state: "starting" }), { state: "starting", words: null });
});

test("the machine reads as label and value pairs", () => {
  const facts = new Map(machineFacts(machine()));
  assert.equal(facts.get("System"), "Windows, x86_64");
  assert.equal(facts.get("CPU"), "Test CPU, 24 cores, 48 threads");
  assert.equal(facts.get("Memory"), "406 GB");
  assert.equal(facts.get("GPU"), "None found");
  assert.equal(facts.get("Disk"), "D:\\: 157 GB free of 500 GB");
  assert.equal(facts.get("Virtualization"), "Hyper-V");
  assert.equal(facts.get("Cloud"), "AWS m8i.12xlarge, charges for outbound traffic");
  assert.equal(facts.get("Public address"), "Not checked");
  assert.ok(!facts.has("Power"));
  const gpus = { ...machine(), gpus: [{ vendor: /** @type {const} */ ("nvidia"), name: "H200", memory_bytes: 141e9 }] };
  assert.ok(machineFacts(gpus).some(([k, v]) => k === "GPU" && v === "NVIDIA H200, 141 GB"));
});

test("the guard in one line", () => {
  assert.equal(guardText(null), "Not started");
  const guard = { lowPriority: true, polling: "http://127.0.0.1:8080/api/v1/pressure", backingOff: true, reason: "votes late", since: null, lastReading: null, lastError: null };
  assert.equal(guardText(guard), "Below normal priority, backing off: votes late");
  assert.equal(guardText({ ...guard, polling: null }), "Below normal priority, no pressure signal");
});

test("a session's limits in one line", () => {
  assert.equal(limitsText({ cpu_millis: 1500, memory_bytes: 2e9, disk_bytes: 10e9, pids: 256 }), "1.5 cores, 2.0 GB memory, 10.0 GB disk, 256 processes");
  assert.equal(isolationText("firecracker").name, "a Firecracker microVM");
  assert.match(isolationText("firecracker").words, /own Linux kernel/);
  assert.equal(isolationText("gvisor").name, "gVisor");
  assert.equal(isolationText("vz").name, "a Linux VM on Apple's Virtualization framework");
  assert.match(isolationText("vz").words, /no network device: its only way out is the proxy/);
  assert.equal(isolationText("openvmm").name, "a Linux VM through OpenVMM");
  assert.match(isolationText("openvmm").words, /Windows Hypervisor Platform, with no network device: its only way out is the proxy/);
  assert.equal(isolationKind(5), "Linux VMs on OpenVMM on Windows");
  assert.equal(isolationKind(3), "Linux VMs on Apple's Virtualization framework");
  assert.equal(isolationKind(9), "isolation 9");
  assert.equal(isolationLine({ vm: 3, hosting: 3 }), "Its sessions run in Linux VMs on Apple's Virtualization framework.");
  assert.equal(isolationLine({ vm: 2, hosting: 1, ipfs: 1 }), "VM sessions run in gVisor; hosting sessions in microVMs.");
  assert.equal(isolationLine({ hosting: 1 }), "Hosting sessions run in microVMs.");
  assert.equal(isolationLine({}), "");
  assert.equal(isolationText("other").words, "other");
});

test("a key is live, expired or revoked", () => {
  const key = { id: 1, name: "a", models: null, origins: [], createdAt: 10, expiresAt: 100, revokedAt: null, sessions: false, mcp: false, metrics: false };
  assert.equal(keyState(key, 50), "live");
  assert.equal(keyState(key, 100), "expired");
  assert.equal(keyState({ ...key, revokedAt: 60 }, 50), "revoked");
});

test("lists split at commas, spaces and new lines", () => {
  assert.deepEqual(splitList(" a, b\nc  a ,"), ["a", "b", "c"]);
  assert.deepEqual(splitList(""), []);
});

test("a key's body leaves models out for every model", () => {
  assert.deepEqual(keyBody({ name: " app ", models: "", days: "", origins: "http://127.0.0.1:3000" }), {
    name: "app", origins: ["http://127.0.0.1:3000"], expiresInDays: 30,
  });
  assert.deepEqual(keyBody({ name: "app", models: "a, b", days: "7", origins: "" }), {
    name: "app", origins: [], expiresInDays: 7, models: ["a", "b"],
  });
  assert.throws(() => keyBody({ name: " ", models: "", days: "7", origins: "" }), /name/);
  assert.throws(() => keyBody({ name: "a", models: "", days: "91", origins: "" }), /1 to 90/);
  assert.throws(() => keyBody({ name: "a", models: "", days: "1.5", origins: "" }), /whole number/);
  // Sessions are asked for only when ticked.
  assert.equal(keyBody({ name: "agent", models: "", days: "7", origins: "", sessions: true }).sessions, true);
  assert.equal("sessions" in keyBody({ name: "chat", models: "", days: "7", origins: "", sessions: false }), false);
});

test("a pin's body names who it is for only when given", () => {
  assert.deepEqual(pinBody(" bafy1 ", ""), { cid: "bafy1" });
  assert.deepEqual(pinBody("bafy1", " bot "), { cid: "bafy1", requestedBy: "bot" });
  assert.throws(() => pinBody("  ", ""), /CID/);
  assert.throws(() => pinBody("baf y", ""), /spaces/);
  assert.throws(() => pinBody("bafy1", "x".repeat(257)), /256/);
});

test("proxy credentials' body follows the policy the proxy reads", () => {
  const tlsOff = { record_tls: false, tls_passthrough: [], tls_unrecordable: "refuse" };
  assert.deepEqual(issueBody({ id: "", allow: "", deny: "example.org", perMinute: "", mbPerDay: "", keepBodies: false }), {
    policy: { allow: null, deny: ["example.org"], requests_per_minute: null, bytes_per_day: null, record_bodies: false, ...tlsOff },
  });
  assert.deepEqual(issueBody({ id: "s-1", allow: "example.com *.example.net", deny: "", perMinute: "30", mbPerDay: "1.5", keepBodies: true }), {
    id: "s-1",
    policy: { allow: ["example.com", "*.example.net"], deny: [], requests_per_minute: 30, bytes_per_day: 1_500_000, record_bodies: true, ...tlsOff },
  });
  const empty = { id: "", allow: "", deny: "", perMinute: "", mbPerDay: "", keepBodies: true };
  const tls = issueBody({ ...empty, recordTls: true, passthrough: "pinned.example, *.bank.example", tunnelUnreadable: true }).policy;
  assert.deepEqual(tls && [tls.record_tls, tls.tls_passthrough, tls.tls_unrecordable], [true, ["pinned.example", "*.bank.example"], "tunnel"]);
  const refuse = issueBody({ ...empty, recordTls: true, passthrough: "", tunnelUnreadable: false }).policy;
  assert.deepEqual(refuse && [refuse.tls_passthrough, refuse.tls_unrecordable], [[], "refuse"]);
  // The passthrough list means nothing without TLS recording, so it isn't sent.
  const off = issueBody({ ...empty, recordTls: false, passthrough: "pinned.example", tunnelUnreadable: true }).policy;
  assert.deepEqual(off && [off.record_tls, off.tls_passthrough, off.tls_unrecordable], [false, [], "refuse"]);
  assert.throws(() => issueBody({ id: "-bad", allow: "", deny: "", perMinute: "", mbPerDay: "", keepBodies: false }), /session ID/);
  assert.throws(() => issueBody({ id: "", allow: "", deny: "", perMinute: "2.5", mbPerDay: "", keepBodies: false }), /whole number/);
  assert.throws(() => issueBody({ id: "", allow: "", deny: "", perMinute: "", mbPerDay: "-1", keepBodies: false }), /above 0/);
  assert.deepEqual(issueBody({ id: "", allow: "", deny: "", perMinute: "", mbPerDay: "", keepBodies: false, routes: [] }).routes, undefined);
  assert.deepEqual(issueBody({ id: "a", allow: "", deny: "", perMinute: "", mbPerDay: "", keepBodies: false, routes: ["gh", "kh"] }).routes, ["gh", "kh"]);
});

test("a session's certificate authority saves under its ID", () => {
  assert.equal(caFileName("p-0a1b2c"), "6529-ai-p-0a1b2c-ca.crt");
});

test("a route's body names where the secret goes, and its errors never quote it", () => {
  const form = { name: " code-host ", base: " https://api.example.com/v1 ", how: "bearer", field: "ignored", secret: "s3cret" };
  assert.deepEqual(routeBody(form), { name: "code-host", base: "https://api.example.com/v1", inject: { type: "bearer" }, secret: "s3cret" });
  assert.deepEqual(routeBody({ ...form, how: "header", field: " X-Api-Key " }).inject, { type: "header", name: "X-Api-Key" });
  assert.deepEqual(routeBody({ ...form, how: "query", field: "key" }).inject, { type: "query", name: "key" });
  assert.throws(() => routeBody({ ...form, name: "Code Host" }), /lowercase/);
  assert.throws(() => routeBody({ ...form, base: "http://api.example.com" }), /must use HTTPS/);
  assert.throws(() => routeBody({ ...form, how: "header", field: " " }), /Name the header/);
  assert.throws(() => routeBody({ ...form, how: "query", field: "" }), /Name the query parameter/);
  assert.throws(() => routeBody({ ...form, secret: "" }), /Paste the secret/);
  for (const secret of [" s3cret", "s3cret\n"]) {
    assert.throws(() => routeBody({ ...form, secret }), (err) => err instanceof Error && /starts or ends/.test(err.message) && !err.message.includes("s3cret"));
  }
});

test("a route reads as where its secret goes and the address a session calls", () => {
  assert.equal(injectText({ type: "bearer" }), "Authorization: Bearer");
  assert.equal(injectText({ type: "header", name: "x-api-key" }), "Header x-api-key");
  assert.equal(injectText({ type: "query", name: "key" }), "Query parameter key");
  assert.equal(routeUrl("127.0.0.1:3128", "code-host"), "http://127.0.0.1:3128/code-host/");
});

test("the proxy address carries the user and password, escaped", () => {
  const url = proxyUrl({ id: "p-1", proxy: "proxy.example.com:3138", username: "p-1", password: "a/b:c", routes: [] });
  assert.equal(url, "http://p-1:a%2Fb%3Ac@proxy.example.com:3138");
});

test("errors show the API's status and message", () => {
  assert.equal(errorLine(503, "the ipfs offer is off"), "HTTP 503: the ipfs offer is off");
  assert.equal(errorLine(0, "Could not reach the API."), "Could not reach the API.");
  assert.equal(sentence("the recording proxy listens on 127.0.0.1:3138"), "The recording proxy listens on 127.0.0.1:3138.");
  assert.equal(sentence("Done."), "Done.");
});

test("a list of names reads as a person writes it", () => {
  assert.equal(andList([]), "");
  assert.equal(andList(["IPFS"]), "IPFS");
  assert.equal(andList(["VMs", "Hosting"]), "VMs and Hosting");
  assert.equal(andList(["Inference", "IPFS", "Internet access"]), "Inference, IPFS and Internet access");
});

test("an offer's name inside a sentence is lower case, but for VMs and IPFS", () => {
  assert.equal(offerNoun("internet-access"), "internet access");
  assert.equal(offerNoun("vm"), "VMs");
  assert.equal(offerNoun("ipfs"), "IPFS");
});

test("a switch posts enabled to the offer's own path", () => {
  assert.equal(offerPath("internet-access"), "/ai/v1/offers/internet-access");
  assert.equal(offerPath("vm"), "/ai/v1/offers/vm");
  assert.deepEqual(offerSwitchBody(true), { enabled: true });
  assert.deepEqual(offerSwitchBody(false), { enabled: false });
  assert.equal(JSON.stringify(offerSwitchBody(false)), '{"enabled":false}');
});

/**
 * The offers' answer with what runs: `counts` sets the sessions, pins and
 * proxy clients.
 * @param {{ vm?: number, hosting?: number, pins?: number, clients?: number }} counts
 * @returns {OffersReply}
 */
function offersWith(counts) {
  return {
    machine: machine(),
    modelBudget: null,
    suggestions: [],
    offers: [],
    ipfs: counts.pins === undefined ? null : { gateway: "127.0.0.1:45080", announce: false, limitBytes: 10e9, freeBytes: 9e9, pins: counts.pins },
    host: counts.vm === undefined ? null : { offers: ["vm", "hosting"], proxy: "10.65.255.254:3128", vmSessions: counts.vm, hostingSessions: counts.hosting || 0 },
    internetAccess: counts.clients === undefined ? null : { listen: "127.0.0.1:3128", sessionsListen: null, clients: counts.clients },
    guard: null,
    territory: null,
    guest: null,
  };
}

test("turning off an offer that serves something says exactly what ends", () => {
  const busy = offersWith({ vm: 2, hosting: 1, pins: 3, clients: 1 });
  assert.equal(offerOffWarning("inference", busy, 3), "Stops 3 models and chat on this computer.");
  assert.equal(offerOffWarning("inference", busy, 1), "Stops 1 model and chat on this computer.");
  assert.equal(offerOffWarning("vm", busy, 0), "Ends 2 sessions.");
  assert.equal(offerOffWarning("hosting", busy, 0), "Ends 1 session.");
  assert.equal(offerOffWarning("ipfs", busy, 0), "Kubo stops, and this computer shares nothing over IPFS. The 3 pins stay for the next time.");
  assert.equal(offerOffWarning("ipfs", offersWith({ pins: 1 }), 0), "Kubo stops, and this computer shares nothing over IPFS. The pin stays for the next time.");
  assert.equal(offerOffWarning("internet-access", busy, 0), "Ends internet access for 1 session.");
});

test("turning off an offer that serves nothing asks nothing", () => {
  const idle = offersWith({ vm: 0, hosting: 0, pins: 0, clients: 0 });
  for (const offer of /** @type {const} */ (["vm", "hosting", "ipfs", "internet-access"])) assert.equal(offerOffWarning(offer, idle, 0), null, offer);
  assert.equal(offerOffWarning("inference", idle, 0), null);
  // An offer that doesn't run has no pieces to count.
  const none = offersWith({});
  for (const offer of /** @type {const} */ (["vm", "hosting", "ipfs", "internet-access"])) assert.equal(offerOffWarning(offer, none, 0), null, offer);
});

/**
 * The five offers' states, in the API's order.
 * @param {Partial<Record<import("../static/api-types").Offer, OfferStatus["state"]>>} states
 * @returns {OfferStatus[]}
 */
function statuses(states) {
  return /** @type {const} */ (["inference", "vm", "hosting", "ipfs", "internet-access"]).map((offer) => {
    const state = states[offer] || "off";
    return /** @type {OfferStatus} */ (state === "failed" ? { offer, state, reason: `${offer} broke` } : { offer, state });
  });
}

test("the answer names the offers by state and gives the next step", () => {
  assert.deepEqual(offersAnswer(statuses({})), { headline: "Every offer is off.", lede: "To turn one on, use its switch below.", step: null, done: false });
  assert.deepEqual(offersAnswer(statuses({ inference: "running", "internet-access": "running" })), {
    headline: "Inference and internet access are on.",
    lede: "VMs, hosting and IPFS are off. To turn one on, use its switch below.",
    step: null,
    done: false,
  });
  assert.deepEqual(offersAnswer(statuses({ inference: "running", vm: "running", hosting: "running", ipfs: "starting" })), {
    headline: "Inference, VMs and hosting are on.",
    lede: "IPFS is starting. Internet access is off. To turn internet access on, use the switch below.",
    step: null,
    done: false,
  });
  assert.deepEqual(offersAnswer(statuses({ vm: "stopping" })).headline, "VMs are stopping.");
  assert.equal(offersAnswer(statuses({ inference: "running", hosting: "running", ipfs: "running", "internet-access": "running" })).lede,
    "VMs are off. To turn VMs on, use the switch below.");
  assert.equal(offersAnswer(statuses({ inference: "stopping" })).headline, "Inference is stopping.");
  const all = offersAnswer(statuses({ inference: "running", vm: "running", hosting: "running", ipfs: "running", "internet-access": "running" }));
  assert.deepEqual(all, { headline: "Every offer is on.", lede: null, step: null, done: true });
});

test("a failed offer leads the answer, with its reason and the step", () => {
  assert.deepEqual(offersAnswer(statuses({ inference: "running", vm: "failed" })), {
    headline: "VMs failed.",
    lede: "Vm broke.",
    step: "Switch VMs off below, or fix what the reason says and switch them on again.",
    done: false,
  });
  assert.equal(offersAnswer(statuses({ ipfs: "failed" })).step, "Switch IPFS off below, or fix what the reason says and switch it on again.");
  const two = offersAnswer(statuses({ ipfs: "failed", "internet-access": "failed" }));
  assert.equal(two.headline, "IPFS and internet access failed.");
  assert.equal(two.lede, "Each offer's reason is below.");
  assert.equal(two.step, "Switch each one off below, or fix what its reason says and switch it on again.");
});

test("the answer never says nothing is left to do while an offer is off, starting or failed", () => {
  const states = /** @type {const} */ (["off", "starting", "stopping", "failed"]);
  for (const state of states) {
    const a = offersAnswer(statuses({ inference: "running", vm: "running", hosting: "running", ipfs: "running", "internet-access": state }));
    assert.equal(a.done, false, state);
  }
});

const SHA = "3f".repeat(32);
const CID = "bafkreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq";

/** @param {Partial<CheckpointRecord>} [over] @returns {CheckpointRecord} */
function checkpoint(over = {}) {
  return { sha256: SHA, bytes: 10240, time_ms: 1, stored: "ipfs", cid: CID, local_reason: null, ...over };
}

/** @param {CheckpointRecord} c @returns {SuspendedSession} */
function suspended(c) {
  const limits = { cpu_millis: 1000, memory_bytes: 268435456, disk_bytes: 134217728, pids: 64 };
  return {
    id: "w-1",
    offer: "vm",
    spec: {
      id: "w-1",
      kind: "work",
      image: { digest: `sha256:${"0".repeat(64)}`, path: "rootfs" },
      process: { argv: ["sleep", "3600"], env: { TASK: "fix" }, cwd: "/workspace", uid: 1000, gid: 1000 },
      limits,
      egress: { username: null, password: null },
    },
    policy: {
      allow: ["example.com"], deny: [], requests_per_minute: null, bytes_per_day: null, record_bodies: false,
      record_tls: false, tls_passthrough: [], tls_unrecordable: "refuse",
    },
    checkpoint: c,
    routes: [],
    suspendedMs: 1700000000000,
    record: {
      session: "w-1", kind: "work", backend: "gvisor", isolation: 2, image_digest: `sha256:${"0".repeat(64)}`, limits,
      started_ms: 1, ended_ms: 2, run_ms: 1, restored_from: null, checkpoints: [c], egress: { records: 3, sha256: SHA },
      egress_provider: null, restarts: 0, sleeps: 0, asleep_ms: 0, asleep_since_ms: null,
    },
  };
}

test("suspend says where the workspace goes before it happens", () => {
  assert.equal(suspendWarning(true), "Saves its workspace to IPFS and frees its VM. It resumes from the saved copy.");
  assert.equal(suspendWarning(false), "Saves its workspace on this computer only and frees its VM. It resumes from the saved copy.");
});

test("a checkpoint says where it went, with the API's reason when it stayed here", () => {
  assert.equal(shortHash(SHA), "3f3f3f3f3f3f...3f3f");
  assert.equal(shortHash("abc"), "abc");
  assert.equal(checkpointPlace(checkpoint()), "On IPFS and this computer");
  const local = checkpoint({ stored: "local", cid: null, local_reason: "the IPFS offer is off" });
  assert.equal(checkpointPlace(local), "On this computer only: the IPFS offer is off");
  assert.equal(checkpointSaved(checkpoint()), "Saved checkpoint 3f3f3f3f3f3f...3f3f, 10.2 KB, on IPFS as bafkreibm6jg...4yeq.");
  assert.equal(checkpointSaved(local), "Saved checkpoint 3f3f3f3f3f3f...3f3f, 10.2 KB, on this computer only: the IPFS offer is off.");
  assert.equal(suspendedText(suspended(checkpoint())), "Suspended w-1. Its workspace is on IPFS as bafkreibm6jg...4yeq.");
  assert.equal(suspendedText(suspended(local)), "Suspended w-1. Its workspace is on this computer only: the IPFS offer is off.");
  assert.equal(forgetWarning(checkpoint()), "Removes its record. The saved workspace stays on this computer and on IPFS.");
  assert.equal(forgetWarning(local), "Removes its record. The saved workspace stays on this computer.");
  assert.equal(egressText({ records: 1, sha256: SHA }), "1 record, last hash 3f3f3f3f3f3f...3f3f");
  assert.equal(egressText(null), "Not kept here");
});

/** @type {import("../static/api-types").GpuGrant} */
const L4_GRANT = { index: 0, uuid: "GPU-3d2c1a3e", name: "NVIDIA L4", memory_bytes: 24_152_899_584, driver: "580.95.05" };

test("a resume sends the spec back under its ID, with the checkpoint's hash and CID", () => {
  const s = suspended(checkpoint());
  assert.deepEqual(resumeBody(s), {
    id: "w-1",
    kind: "work",
    image: s.spec.image,
    process: s.spec.process,
    limits: s.spec.limits,
    policy: s.policy,
    restoreFrom: { sha256: SHA, cid: CID },
  });
  const local = resumeBody(suspended(checkpoint({ stored: "local", cid: null, local_reason: "the IPFS offer is off" })));
  assert.deepEqual(local.restoreFrom, { sha256: SHA }, "a local checkpoint goes by its hash alone");
  const withGpu = suspended(checkpoint());
  withGpu.spec = { ...withGpu.spec, gpu: L4_GRANT };
  assert.deepEqual(resumeBody(withGpu).gpu, { device: L4_GRANT.uuid }, "it asks for the same GPU again");
});

test("a GPU grant says which GPU, its memory, and who may have one", () => {
  assert.equal(
    gpuGrantText(L4_GRANT),
    "GPU 0, NVIDIA L4: the whole GPU, 24.2 GB of memory, which the models served here can't use while it runs. NVIDIA driver 580.95.05, through gVisor's nvproxy.",
  );
  assert.equal(gpuWhoText({ local: true, network: false }), "this computer's own sessions");
  assert.equal(gpuWhoText({ local: true, network: true }), "this computer's own sessions and sessions from the network");
  assert.equal(gpuWhoText({ local: false, network: true }), "sessions from the network only");
  /** @type {import("../static/api-types").GpuReply} */
  const reply = {
    driver: "580.95.05",
    offers: [{ offer: "vm", local: true, network: false, devices: [0, 1] }, { offer: "hosting", local: false, network: true, devices: [1] }],
    devices: [
      { index: 0, uuid: "GPU-a", name: "NVIDIA L4", memoryBytes: 1, heldBy: "s-1" },
      { index: 1, uuid: "GPU-b", name: "NVIDIA L4", memoryBytes: 1, heldBy: null },
    ],
  };
  assert.deepEqual(freeGpus(reply, "work").map((d) => d.index), [1]);
  assert.deepEqual(freeGpus(reply, "service"), [], "hosting gives GPUs to the network only");
  assert.deepEqual(freeGpus(null, "work"), []);
});

/**
 * @param {Partial<RegistryModelReply>} [over]
 * @returns {RegistryModelReply}
 */
function registryModel(over = {}) {
  return {
    name: "qwen3.8-27b",
    kind: "model",
    inputs: ["text", "image"],
    outputs: ["text"],
    engines: ["llama.cpp"],
    licenseClass: "permissive",
    conditions: 1,
    totalBytes: 29_526_909_728,
    filesCid: "bafybeifyehpcs2sxvtwgw7vkvysuhnipnsj6lwjw65vqnw46oujrhprdmy",
    manifestCid: "bafkreigvsmmn6pgumnhrchhbscgbhdgegpci5smuwek6edbwtz5mptjzwa",
    served: false,
    engineState: null,
    engineDetail: null,
    engineSince: null,
    engineFault: null,
    onDisk: false,
    fetch: null,
    territory: null,
    engine: "llama.cpp",
    cannotServe: null,
    notStarted: null,
    ...over,
  };
}

test("the registry's query names only the filters that are set", () => {
  assert.equal(registryQuery({}), "/ai/v1/registry");
  assert.equal(registryQuery({ output: "image" }), "/ai/v1/registry?output=image");
  assert.equal(registryQuery({ output: "text", served: false }), "/ai/v1/registry?output=text&served=false");
});

test("a registry model reads as what it takes and makes, its engine and size", () => {
  assert.equal(registryWhat(registryModel()), "Text and images to text, llama.cpp, 29.5 GB.");
  const whisper = registryModel({ inputs: ["audio"], outputs: ["text"], engines: ["whisper.cpp"], totalBytes: 147_951_465 });
  assert.equal(registryWhat(whisper), "Audio to text, whisper.cpp, 148 MB.");
});

test("a registry model's state here: fetching, serving, failed, on disk or not here", () => {
  assert.deepEqual(registryHere(registryModel()), { tone: "off", word: "Not here", words: null });
  const fetching = registryModel({
    fetch: { state: "fetching", file: "a.gguf", doneBytes: 1e9, totalBytes: 29.5e9, via: "kubo", detail: null, pinned: false },
  });
  assert.deepEqual(registryHere(fetching), { tone: "wait", word: "Fetching", words: "1.0 GB of 29.5 GB through Kubo." });
  const waiting = registryModel({
    fetch: { state: "fetching", file: null, doneBytes: 0, totalBytes: 0, via: null, detail: "reading the manifest", pinned: false },
  });
  assert.equal(registryHere(waiting).words, "Reading the manifest.");
  assert.deepEqual(registryHere(registryModel({ served: true, engineState: "ready", onDisk: true })), { tone: "ok", word: "Serving", words: null });
  // A served model the service didn't start: its row's own words say why.
  const held = registryModel({ served: true, onDisk: true, notStarted: "it needs about 29.5 GB, and this Mac gives models about 2.7 GB" });
  assert.deepEqual(registryHere(held), { tone: "bad", word: "Not started", words: null });
  assert.equal(registryHere(registryModel({ served: true, engineState: "failed" })).tone, "bad");
  // A tester's model said only "Restarting" for hours: the engine's reason
  // was in the service's reply, and the page left it out.
  assert.deepEqual(registryHere(registryModel({ served: true, engineState: "restarting", engineDetail: "exited (signal: 9 (SIGKILL))" })), {
    tone: "wait",
    word: "Restarting",
    words: "Exited (signal: 9 (SIGKILL)). 6529 AI starts it again by itself. The service's log has the engine's own lines, which say why.",
  });
  assert.equal(registryHere(registryModel({ served: true, engineState: "failed", engineDetail: "cannot start llama-server: not found" })).words, "Cannot start llama-server: not found.");
  assert.equal(registryHere(registryModel({ served: true, engineState: "restarting" })).words, null, "no detail, no words");
  // A tester's image model answered HTTP 500 for every image after its GPU
  // ran out of memory once. Its engine now starts again, and the row says
  // why and what to do, from the service's detail.
  const outOfMemory = registryModel({
    served: true,
    engineState: "restarting",
    engineFault: "out_of_memory",
    engineDetail: "The image model ran out of GPU memory. Stop other models, or try a smaller image.",
  });
  assert.deepEqual(registryHere(outOfMemory), {
    tone: "wait",
    word: "Restarting",
    words: "The image model ran out of GPU memory. Stop other models, or try a smaller image. 6529 AI starts it again by itself.",
  });
  const gpuFailed = registryModel({ served: true, engineState: "restarting", engineFault: "gpu_failed", engineDetail: "The GPU failed a task for the image model." });
  assert.equal(registryHere(gpuFailed).words,
    "The GPU failed a task for the image model. 6529 AI starts it again by itself. The service's log has the engine's own lines, which say why.");
  const failed = registryModel({
    fetch: { state: "failed", file: null, doneBytes: 0, totalBytes: 9, via: "gateway", detail: "a.gguf does not match its pin", pinned: false },
  });
  assert.deepEqual(registryHere(failed), { tone: "bad", word: "Fetch failed", words: "A.gguf does not match its pin." });
  const pinned = registryModel({
    onDisk: true,
    fetch: { state: "fetched", file: null, doneBytes: 9, totalBytes: 9, via: "kubo", detail: null, pinned: true },
  });
  assert.deepEqual(registryHere(pinned), { tone: "ok", word: "On disk", words: "Pinned in IPFS too." });
  assert.equal(stopServingWarning("q"), "Its engine stops, and requests for q fail at once. Its files stay on this computer.");
});

// A model about the size of the memory took 13 minutes to load from a slow
// disk while the page said only "Starting".
test("a model whose engine starts says what the engine does and for how long", () => {
  const since = 1_800_000_000;
  const m = registryModel({
    served: true,
    engineState: "starting",
    engineDetail: "loading the model into memory, 9.8 GB read from disk",
    engineSince: since,
  });
  assert.deepEqual(registryHere(m, since * 1000 + 65_000), {
    tone: "wait",
    word: "Starting",
    words: "Loading the model into memory, 9.8 GB read from disk. 1 min so far.",
  });
  assert.equal(
    registryHere(m, since * 1000 + 13 * 60_000).words,
    "Loading the model into memory, 9.8 GB read from disk. 13 min so far. "
      + "A model about the size of this computer's memory can take many minutes to load from a slow disk.",
  );
  const bare = registryModel({ served: true, engineState: "starting" });
  assert.equal(registryHere(bare).words, null);
  assert.equal(registryHere(registryModel({ served: true, engineState: "preparing", engineSince: since }), since * 1000).words, null);
});

test("Windows gets the sentence the API says, and Linux and Macs run sessions", () => {
  assert.equal(SANDBOXES_LINUX_ONLY, "Sandboxes run on Linux, macOS and Windows; this system runs none.");
  assert.ok(sandboxesHere("linux") && sandboxesHere("macos") && sandboxesHere("windows"));
  assert.ok(!sandboxesHere("other"));
  assert.match(coresHint("macos"), /whole cores: the number rounded down, and at least 1/);
  assert.equal(coresHint("windows"), "A session on Windows gets whole cores: the number rounded down, and at least 1.");
  assert.equal(coresHint("linux"), "Fractions of a core are fine.");
});

/** @type {import("../static/api-types").ImageInfo} */
const HOST_IMAGE = { name: "this-computer", kind: "folder", digest: `sha256:${"1".repeat(64)}`, bytes: 0, host: true };
/** @type {import("../static/api-types").ImageInfo} */
const DEBIAN = { name: "debian", kind: "folder", digest: `sha256:${"2".repeat(64)}`, bytes: 300e6, host: false };

test("an image is named for what it is", () => {
  assert.equal(imageLabel(HOST_IMAGE), "This computer's programs, read-only");
  assert.equal(imageLabel(DEBIAN), "debian (300 MB)");
  assert.equal(imageLabel({ ...DEBIAN, bytes: 0 }), "debian");
});

test("a session the page makes reaches no host unless its list names one", () => {
  const form = { image: DEBIAN, kind: "work", cores: "1.5", memoryMib: "1024", diskMib: "2048", minutes: "60", allow: "", recordTls: false };
  const body = sessionBody(form);
  assert.deepEqual(body.image, { digest: DEBIAN.digest, path: "debian" });
  assert.deepEqual(body.process && body.process.argv, WAIT_ARGV);
  assert.deepEqual(body.limits, { cpu_millis: 1500, memory_bytes: 1024 * 1048576, disk_bytes: 2048 * 1048576, pids: 512 });
  assert.equal(body.timeLimitSecs, 3600);
  assert.deepEqual(body.policy && body.policy.allow, [], "internet access off");
  assert.equal(body.policy && body.policy.record_tls, false, "TLS recording off");
  assert.equal(body.kind, "work");
  const open = sessionBody({ ...form, allow: "pypi.org, *.pythonhosted.org", recordTls: true, kind: "service", minutes: "" });
  assert.deepEqual(open.policy && open.policy.allow, ["pypi.org", "*.pythonhosted.org"]);
  assert.equal(open.policy && open.policy.record_tls, true);
  assert.equal(open.kind, "service");
  assert.equal("timeLimitSecs" in open, false, "no time limit");
  assert.throws(() => sessionBody({ ...form, image: null }), /Choose an image/);
  assert.throws(() => sessionBody({ ...form, memoryMib: "64" }), /Memory/);
  assert.throws(() => sessionBody({ ...form, diskMib: "100.5" }), /whole numbers/);
  assert.throws(() => sessionBody({ ...form, cores: "" }), /Cores/);
  assert.throws(() => sessionBody({ ...form, minutes: "0" }), /time limit/);
  assert.throws(() => sessionBody({ ...form, minutes: "43201" }), /time limit/);
  assert.equal("sleep" in body, false, "it never sleeps of the service's accord");
  assert.equal("gpu" in body, false, "no GPU unless chosen");
  assert.deepEqual(sessionBody({ ...form, gpu: "GPU-b" }).gpu, { device: "GPU-b" });
  assert.throws(() => sessionBody({ ...form, gpu: "GPU-b", sleepAtLimit: true }), /can't sleep/);
});

test("a session may sleep at its time limit or when idle", () => {
  const form = { image: DEBIAN, kind: "work", cores: "1", memoryMib: "1024", diskMib: "2048", minutes: "60", allow: "", recordTls: false };
  assert.deepEqual(sessionBody({ ...form, sleepAtLimit: true }).sleep, {});
  assert.deepEqual(sessionBody({ ...form, idleMinutes: " 15 " }).sleep, { idleSecs: 900 });
  assert.deepEqual(sessionBody({ ...form, sleepAtLimit: true, idleMinutes: "5" }).sleep, { idleSecs: 300 });
  assert.equal("sleep" in sessionBody({ ...form, idleMinutes: "" }), false);
  assert.throws(() => sessionBody({ ...form, idleMinutes: "0" }), /idle time/);
  assert.throws(() => sessionBody({ ...form, idleMinutes: "2.5" }), /idle time/);
  assert.equal(sleeps("firecracker"), true);
  assert.equal(sleeps("gvisor"), true);
  assert.equal(sleeps("openvmm"), false);
});

test("a sleeping session's facts and the words after a sleep and a wake", () => {
  const s = /** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({
    id: "s-1",
    asleep: { generation: 2, sleptMs: Date.UTC(2026, 10, 27, 23, 0), diskBytes: 900e6, memoryBytes: 1073741824, memoryKeptBytes: 300e6, tookMs: 1200, reason: "it was idle for 15 minutes" },
  }));
  const rows = asleepRows(s);
  assert.deepEqual(rows[0], ["Asleep since", "2026-11-27 23:00 UTC"]);
  assert.deepEqual(rows[1], ["Why", "it was idle for 15 minutes"]);
  assert.match(rows[2][1], /^900 MB/);
  assert.match(rows[4][1], /Generation 2, which wakes once/);
  assert.match(sleptText(s), /^Session s-1 sleeps, in 900 MB/);
  const woke = /** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({ id: "s-1", lastWake: { generation: 2, tookMs: 850 } }));
  assert.match(wokeText(woke), /^Session s-1 woke in /);
  assert.deepEqual(asleepRows(/** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({ id: "x" }))), []);
  const limited = /** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({ timeLimitSecs: 3600, endsMs: Date.UTC(2026, 10, 22, 12, 0), sleep: {} }));
  assert.equal(timeLimitText(limited), "60 minutes; the service puts it to sleep at 2026-11-22 12:00 UTC");
});

test("a command line runs through sh for up to 10 minutes", () => {
  assert.deepEqual(commandBody("  ls -la | head  "), { argv: ["sh", "-c", "ls -la | head"], timeoutMs: 600000 });
  assert.throws(() => commandBody("   "), /Type a command/);
});

test("a session's list changes as typed, and routes only when given", () => {
  assert.deepEqual(internetBody(""), { allow: [] });
  assert.deepEqual(internetBody("example.com, *.example.org\n*"), { allow: ["example.com", "*.example.org", "*"] });
  assert.deepEqual(internetBody("example.com", ["code-host"]), { allow: ["example.com"], routes: ["code-host"] });
  assert.deepEqual(internetBody("", []), { allow: [], routes: [] });
  assert.throws(() => internetBody("https://example.com/path"), /not a host/);
});

test("a session's access, TLS recording and time limit in words", () => {
  /** @type {import("../static/api-types").ClientPolicy} */
  const policy = { allow: [], deny: [], requests_per_minute: null, bytes_per_day: null, record_bodies: false, record_tls: false, tls_passthrough: [], tls_unrecordable: "refuse" };
  assert.equal(accessText(policy, true), "Off: it reaches no host");
  assert.equal(accessText({ ...policy, allow: ["a.example", "b.example"] }, true), "Only a.example and b.example");
  assert.match(accessText({ ...policy, allow: ["*"] }, true), /^Every host/);
  assert.match(accessText(policy, false), /was off when it started/);
  assert.match(tlsText(false), /never what's inside/);
  assert.match(tlsText(true), /passwords and API keys included/);
  const view = /** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({ timeLimitSecs: 5400, endsMs: Date.UTC(2026, 10, 22, 12, 0) }));
  assert.equal(timeLimitText(view), "90 minutes; the service suspends it at 2026-11-22 12:00 UTC");
  assert.match(timeLimitText(/** @type {import("../static/api-types").SessionView} */ (/** @type {unknown} */ ({}))), /^None/);
});

test("a resume brings back the session's routes and time limit", () => {
  const s = suspended(checkpoint());
  const again = resumeBody({ ...s, routes: ["code-host"], timeLimitSecs: 3600 });
  assert.deepEqual(again.routes, ["code-host"]);
  assert.equal(again.timeLimitSecs, 3600);
  assert.equal("routes" in resumeBody(s), false);
});
