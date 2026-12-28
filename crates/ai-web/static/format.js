// @ts-check
// Words for the Provider and Keys screens: sizes, times and states, the
// request bodies they send, and what they read from answers. No DOM, so
// Node tests it.
import { language, tr } from "./language.js";

/**
 * @typedef {import("./api-types").AddRouteBody} AddRouteBody
 * @typedef {import("./api-types").AppKey} AppKey
 * @typedef {import("./api-types").CheckpointRecord} CheckpointRecord
 * @typedef {import("./api-types").ClientPolicy} ClientPolicy
 * @typedef {import("./api-types").CreateKey} CreateKey
 * @typedef {import("./api-types").CreateSession} CreateSession
 * @typedef {import("./api-types").Disk} Disk
 * @typedef {import("./api-types").EgressCommitment} EgressCommitment
 * @typedef {import("./api-types").Gpu} Gpu
 * @typedef {import("./api-types").GuardStatus} GuardStatus
 * @typedef {import("./api-types").ImageInfo} ImageInfo
 * @typedef {import("./api-types").InternetChange} InternetChange
 * @typedef {import("./api-types").SessionView} SessionView
 * @typedef {import("./api-types").Inject} Inject
 * @typedef {import("./api-types").IssueBody} IssueBody
 * @typedef {import("./api-types").Limits} Limits
 * @typedef {import("./api-types").MachineProfile} MachineProfile
 * @typedef {import("./api-types").Offer} Offer
 * @typedef {import("./api-types").OfferStatus} OfferStatus
 * @typedef {import("./api-types").OfferSwitchBody} OfferSwitchBody
 * @typedef {import("./api-types").OffersReply} OffersReply
 * @typedef {import("./api-types").PinBody} PinBody
 * @typedef {import("./api-types").ProxyCredentials} ProxyCredentials
 * @typedef {import("./api-types").RegistryModelReply} RegistryModelReply
 * @typedef {import("./api-types").SuspendedSession} SuspendedSession
 */

/** @param {number} value @param {string} unit @param {number} [places] */
function quantity(value, unit, places = 0) {
  return new Intl.NumberFormat(language, {
    style: "unit", unit, unitDisplay: "short", minimumFractionDigits: places, maximumFractionDigits: places,
  }).format(value);
}

const UNITS = ["bytes", "KB", "MB", "GB", "TB", "PB"];

/**
 * A size in decimal units, as disks and the API's limits count them:
 * 1 GB is 1,000,000,000 bytes.
 * @param {number} bytes
 */
export function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return tr("unknown");
  if (bytes < 1000 && !language.startsWith("en-")) return quantity(Math.round(bytes), "byte");
  if (bytes < 1000) return `${Math.round(bytes)} ${bytes === 1 ? "byte" : "bytes"}`;
  let value = bytes;
  let unit = 0;
  while (unit < UNITS.length - 1 && value >= 999.5) {
    value /= 1000;
    unit++;
  }
  if (!language.startsWith("en-")) return quantity(value, ["byte", "kilobyte", "megabyte", "gigabyte", "terabyte", "petabyte"][unit], value >= 99.95 ? 0 : 1);
  return `${value >= 99.95 ? Math.round(value) : value.toFixed(1)} ${UNITS[unit]}`;
}

/**
 * A length of time in the two largest units that matter: "45 s",
 * "12 min", "2 h 5 min", "3 days 4 h".
 * @param {number} ms
 */
export function formatDuration(ms) {
  if (!Number.isFinite(ms) || ms < 0) return tr("unknown");
  const s = Math.floor(ms / 1000);
  if (!language.startsWith("en-")) {
    const parts = [Math.floor(s / 86400), Math.floor(s / 3600) % 24, Math.floor(s / 60) % 60, s % 60];
    const first = parts.findIndex((value) => value > 0);
    if (first < 0) return quantity(0, "second");
    const units = ["day", "hour", "minute", "second"];
    return parts.slice(first, first + 2).map((n, i) => n ? quantity(n, units[first + i]) : "").join(" ").trim();
  }
  if (s < 60) return `${s} s`;
  const min = Math.floor(s / 60);
  if (min < 60) return tr`${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 ? tr`${h} h ${min % 60} min` : `${h} h`;
  const days = Math.floor(h / 24);
  const word = days === 1 ? "day" : "days";
  return h % 24 ? `${days} ${word} ${h % 24} h` : `${days} ${word}`;
}

/**
 * A moment in UTC, as the command line shows times: "2026-11-13 14:03 UTC".
 * @param {number} ms Unix milliseconds.
 */
export function formatUtc(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return tr("unknown");
  const iso = new Date(ms).toISOString();
  return tr`${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`;
}

/**
 * The time of day in UTC, with seconds: "14:03:21 UTC".
 * @param {number} ms Unix milliseconds.
 */
export function formatClock(ms) {
  return tr`${new Date(ms).toISOString().slice(11, 19)} UTC`;
}

/** @type {Record<Offer, string>} */
const OFFER_NAMES = { inference: tr("Inference"), vm: "VMs", hosting: tr("Hosting"), ipfs: "IPFS", "internet-access": tr("Internet access") };

/** @param {Offer} offer */
export function offerName(offer) {
  return OFFER_NAMES[offer] || offer;
}

const OFFER_NOUNS = { inference: tr("inference"), vm: "VMs", hosting: tr("hosting"), ipfs: "IPFS", "internet-access": tr("internet access") };

/**
 * An offer's name inside a sentence: lower case, except VMs and IPFS.
 * @param {Offer} offer
 */
export function offerNoun(offer) {
  return OFFER_NOUNS[offer] || offer;
}

/**
 * Words joined as a person lists them: "A", "A and B", "A, B and C".
 * @param {string[]} words
 */
export function andList(words) {
  if (words.length < 2) return words.join("");
  if (!language.startsWith("en-")) return new Intl.ListFormat(language).format(words);
  return tr`${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}`;
}

/**
 * An offer's state and the words that go with it: its detail while it
 * starts or runs, its reason when it failed.
 * @param {OfferStatus} status
 * @returns {{ state: OfferStatus["state"], words: string | null }}
 */
export function offerState(status) {
  if (status.state === "failed") return { state: "failed", words: status.reason };
  if (status.state === "off") return { state: "off", words: null };
  return { state: status.state, words: status.detail || null };
}

/** @param {string} text */
const capital = (text) => text.charAt(0).toUpperCase() + text.slice(1);

/**
 * A count and its noun: "1 session", "2 sessions".
 * @param {number} n
 * @param {string} one
 * @param {string} many
 */
export const count = (n, one, many) => `${n} ${n === 1 ? tr(one) : tr(many)}`;

/**
 * The route that turns an offer on or off.
 * @param {Offer} offer
 */
export function offerPath(offer) {
  return `/ai/v1/offers/${encodeURIComponent(offer)}`;
}

/**
 * The body of POST /ai/v1/offers/{offer}.
 * @param {boolean} on
 * @returns {OfferSwitchBody}
 */
export function offerSwitchBody(on) {
  return { enabled: on };
}

/**
 * What turning `offer` off ends, said before it happens, or null when it
 * serves nothing and the switch asks nothing.
 * @param {Offer} offer
 * @param {OffersReply} offers
 * @param {number} models The models the engines serve or prepare.
 * @returns {string | null}
 */
export function offerOffWarning(offer, offers, models) {
  if (offer === "inference") return models ? tr`Stops ${count(models, "model", "models")} and chat on this computer.` : null;
  if (offer === "vm" || offer === "hosting") {
    const n = offers.host ? (offer === "vm" ? offers.host.vmSessions : offers.host.hostingSessions) : 0;
    return n ? tr`Ends ${count(n, "session", "sessions")}.` : null;
  }
  if (offer === "ipfs") {
    const n = offers.ipfs ? offers.ipfs.pins : 0;
    return n ? tr`Kubo stops, and this computer shares nothing over IPFS. ${n === 1 ? tr("The pin stays") : tr`The ${n} pins stay`} for the next time.` : null;
  }
  const n = offers.internetAccess ? offers.internetAccess.clients : 0;
  return n ? tr`Ends internet access for ${count(n, "session", "sessions")}.` : null;
}

/**
 * The Provider screen's answer: the offers' states by name, the step when
 * there is one, and whether nothing is left to do.
 * @param {OfferStatus[]} statuses
 * @returns {{ headline: string, lede: string | null, step: string | null, done: boolean }}
 */
export function offersAnswer(statuses) {
  /** @param {OfferStatus["state"]} state */
  const having = (state) => statuses.filter((s) => s.state === state).map((s) => s.offer);
  // "VMs" is the one plural name.
  /** @param {Offer[]} offers */
  const plural = (offers) => offers.length > 1 || offers[0] === "vm";
  /** @param {Offer[]} offers */
  const names = (offers) => andList(offers.map(offerNoun));
  /** @param {Offer[]} offers @param {string} words */
  const say = (offers, words) => plural(offers)
    ? tr`${capital(names(offers))} are ${tr(words)}.`
    : tr`${capital(names(offers))} is ${tr(words)}.`;
  const failed = statuses.flatMap((s) => (s.state === "failed" ? [s] : []));
  if (failed.length === 1) {
    const offer = failed[0].offer;
    return {
      headline: tr`${capital(offerNoun(offer))} failed.`,
      lede: sentence(failed[0].reason),
      step: tr`Switch ${offerNoun(offer)} off below, or fix what the reason says and switch ${plural([offer]) ? tr("them") : tr("it")} on again.`,
      done: false,
    };
  }
  if (failed.length) {
    return {
      headline: tr`${capital(names(failed.map((s) => s.offer)))} failed.`,
      lede: tr("Each offer's reason is below."),
      step: tr("Switch each one off below, or fix what its reason says and switch it on again."),
      done: false,
    };
  }
  const off = having("off");
  if (off.length === statuses.length) return { headline: tr("Every offer is off."), lede: tr("To turn one on, use its switch below."), step: null, done: false };
  if (having("running").length === statuses.length) return { headline: tr("Every offer is on."), lede: null, step: null, done: true };
  /** @type {[Offer[], string][]} */
  const groups = [[having("running"), "on"], [having("starting"), "starting"], [having("stopping"), "stopping"], [off, "off"]];
  const [[first, words], ...rest] = groups.filter(([offers]) => offers.length);
  const lede = rest.map(([offers, w]) => say(offers, w));
  if (off.length) lede.push(off.length === 1 ? tr`To turn ${offerNoun(off[0])} on, use the switch below.` : tr("To turn one on, use its switch below."));
  return { headline: say(first, words), lede: lede.join(" "), step: null, done: false };
}

/**
 * The machine profile as label and value pairs, in the command line's
 * order.
 * @param {MachineProfile} m
 * @returns {[string, string][]}
 */
export function machineFacts(m) {
  const os = { linux: "Linux", macos: "macOS", windows: "Windows", other: tr("Another system") }[m.os] || m.os;
  /** @type {[string, string][]} */
  const rows = [
    [tr("System"), m.arch ? `${os}, ${m.arch}` : os],
    ["CPU", tr`${m.cpu.model || tr("Unknown model")}, ${m.cpu.physical_cores} cores, ${m.cpu.logical_cores} threads`],
    [tr("Memory"), `${formatBytes(m.memory_bytes)}${m.unified_memory ? tr(", shared with the GPU") : ""}`],
  ];
  if (!m.gpus.length) rows.push(["GPU", tr("None found")]);
  for (const g of m.gpus) rows.push(["GPU", gpuText(g)]);
  for (const d of m.disks) rows.push([tr("Disk"), diskText(d)]);
  const v = m.virtualization;
  /** @type {string[]} */
  const virt = [];
  if (v.kvm) virt.push("KVM");
  if (v.apple_virtualization) virt.push("Apple Virtualization");
  if (v.hyper_v) virt.push("Hyper-V");
  rows.push([tr("Virtualization"), virt.length ? virt.join(", ") : tr("None found")]);
  if (m.cloud) {
    const c = m.cloud;
    const name = { aws: "AWS", gcp: "Google Cloud", azure: "Azure", other: tr("A cloud") }[c.provider] || c.provider;
    rows.push([tr("Cloud"), `${name}${c.instance_type ? ` ${c.instance_type}` : ""}${c.charges_egress ? tr(", charges for outbound traffic") : ""}`]);
  } else {
    rows.push([tr("Cloud"), tr("None found")]);
  }
  if (m.on_battery !== null) rows.push([tr("Power"), m.on_battery ? tr("Battery") : tr("Mains")]);
  rows.push([tr("Public address"), m.public_address === null ? tr("Not checked") : m.public_address ? tr("Yes") : tr("No")]);
  return rows;
}

/** @param {Gpu} g */
export function gpuText(g) {
  const vendor = { nvidia: "NVIDIA", amd: "AMD", apple: "Apple", intel: "Intel", other: "" }[g.vendor] || "";
  const name = vendor && !g.name.toLowerCase().startsWith(vendor.toLowerCase()) ? `${vendor} ${g.name}` : g.name;
  return `${name}, ${formatBytes(g.memory_bytes)}`;
}

/** @param {Disk} d */
export function diskText(d) {
  return tr`${d.mount}: ${formatBytes(d.free_bytes)} free of ${formatBytes(d.total_bytes)}${d.ephemeral ? tr(", erased when the machine stops") : ""}`;
}

/**
 * What the guard is doing, in one line.
 * @param {GuardStatus | null} g
 */
export function guardText(g) {
  if (!g) return tr("Not started");
  const priority = g.lowPriority ? tr("Below normal priority") : tr("Normal priority");
  if (!g.polling) return tr`${priority}, no pressure signal`;
  if (g.backingOff) return tr`${priority}, backing off: ${g.reason || "pressure"}`;
  return tr`${priority}, no pressure${g.lastError ? tr`, last poll failed: ${g.lastError}` : ""}`;
}

/**
 * A session's limits in one line.
 * @param {Limits} l
 */
export function limitsText(l) {
  const cores = l.cpu_millis / 1000;
  return tr`${cores} ${cores === 1 ? tr("core") : tr("cores")}, ${formatBytes(l.memory_bytes)} memory, ${formatBytes(l.disk_bytes)} disk, ${l.pids} processes`;
}

/**
 * The sandbox a session runs in, named from its record's backend, short
 * and with what stands between it and this machine.
 * @param {string} backend
 * @returns {{ name: string, words: string }}
 */
export function isolationText(backend) {
  if (backend === "firecracker") {
    return { name: "a Firecracker microVM", words: tr("A Firecracker microVM, with its own Linux kernel, on this machine's KVM") };
  }
  if (backend === "vz") {
    return {
      name: "a Linux VM on Apple's Virtualization framework",
      words: tr("A Linux VM with its own kernel, on Apple's Virtualization framework, with no network device: its only way out is the proxy, over the VM's vsock"),
    };
  }
  if (backend === "openvmm") {
    return {
      name: "a Linux VM through OpenVMM",
      words: tr("A Linux VM with its own kernel, through OpenVMM on Windows Hypervisor Platform, with no network device: its only way out is the proxy, over the VM's vsock"),
    };
  }
  if (backend === "gvisor") {
    return { name: "gVisor", words: tr("gVisor, which handles the session's system calls in user space") };
  }
  return { name: backend, words: backend };
}

/**
 * The sandbox an offer's `isolation` number names, as the specification
 * numbers it (section 3.4).
 * @param {number} kind
 */
export function isolationKind(kind) {
  /** @type {Record<number, string>} */
  const names = {
    1: tr("microVMs"),
    2: "gVisor",
    3: tr("Linux VMs on Apple's Virtualization framework"),
    4: tr("confidential VMs"),
    5: tr("Linux VMs on OpenVMM on Windows"),
    6: tr("gVisor inside WSL2"),
  };
  return names[kind] || tr`isolation ${kind}`;
}

/**
 * What a provider document says of the sandbox its session offers run in,
 * as a sentence, or "" when it says nothing.
 * @param {{ [offer in string]?: number }} isolation
 */
export function isolationLine(isolation) {
  const vm = isolation && typeof isolation.vm === "number" ? isolation.vm : 0;
  const hosting = isolation && typeof isolation.hosting === "number" ? isolation.hosting : 0;
  if (vm && vm === hosting) return tr`Its sessions run in ${isolationKind(vm)}.`;
  const parts = [];
  if (vm) parts.push(tr`VM sessions run in ${isolationKind(vm)}`);
  if (hosting) parts.push(vm ? tr`hosting sessions in ${isolationKind(hosting)}` : tr`Hosting sessions run in ${isolationKind(hosting)}`);
  return parts.length ? `${parts.join("; ")}.` : "";
}

/**
 * A hash or a CID cut to its first 12 and last 4 characters.
 * @param {string} text
 */
export function shortHash(text) {
  return text.length > 16 ? `${text.slice(0, 12)}...${text.slice(-4)}` : text;
}

/**
 * What Suspend does, said before it happens. The saved copy goes to IPFS
 * only while the IPFS offer runs here.
 * @param {boolean} ipfsRuns
 */
export function suspendWarning(ipfsRuns) {
  return ipfsRuns
    ? tr("Saves its workspace to IPFS and frees its VM. It resumes from the saved copy.")
    : tr("Saves its workspace on this computer only and frees its VM. It resumes from the saved copy.");
}

/**
 * Where a checkpoint is kept, and why only here when that is so.
 * @param {CheckpointRecord} c
 */
export function checkpointPlace(c) {
  if (c.stored === "ipfs") return tr("On IPFS and this computer");
  return c.local_reason ? tr`On this computer only: ${c.local_reason}` : tr("On this computer only");
}

/**
 * The line after a checkpoint is saved.
 * @param {CheckpointRecord} c
 */
export function checkpointSaved(c) {
  const where = c.cid ? tr`on IPFS as ${shortHash(c.cid)}` : tr`on this computer only${c.local_reason ? `: ${c.local_reason}` : ""}`;
  return tr`Saved checkpoint ${shortHash(c.sha256)}, ${formatBytes(c.bytes)}, ${where}.`;
}

/**
 * The line after a session is suspended.
 * @param {SuspendedSession} s
 */
export function suspendedText(s) {
  const c = s.checkpoint;
  if (c.cid) return tr`Suspended ${s.id}. Its workspace is on IPFS as ${shortHash(c.cid)}.`;
  return tr`Suspended ${s.id}. Its workspace is on this computer only${c.local_reason ? `: ${c.local_reason}` : ""}.`;
}

/**
 * What forgetting a suspended session ends, and what stays.
 * @param {CheckpointRecord} c
 */
export function forgetWarning(c) {
  return tr`Removes its record. The saved workspace stays on this computer${c.cid ? tr(" and on IPFS") : ""}.`;
}

/**
 * The head of egress records in a few words.
 * @param {EgressCommitment | null} e
 */
export function egressText(e) {
  return e ? tr`${count(e.records, "record", "records")}, last hash ${shortHash(e.sha256)}` : tr("Not kept here");
}

/**
 * The body of POST /ai/v1/vm/sessions that resumes a suspended session:
 * its spec back, under its ID, and its checkpoint by SHA-256, and by CID
 * when it went to IPFS.
 * @param {SuspendedSession} s
 * @returns {CreateSession}
 */
export function resumeBody(s) {
  const c = s.checkpoint;
  /** @type {CreateSession} */
  const body = {
    id: s.id,
    kind: s.spec.kind,
    image: s.spec.image,
    process: s.spec.process,
    limits: s.spec.limits,
    policy: s.policy,
    restoreFrom: c.cid ? { sha256: c.sha256, cid: c.cid } : { sha256: c.sha256 },
  };
  if (s.routes && s.routes.length) body.routes = s.routes;
  if (s.timeLimitSecs) body.timeLimitSecs = s.timeLimitSecs;
  // A session that had a GPU asks for the same one again.
  if (s.spec.gpu) body.gpu = { device: s.spec.gpu.uuid };
  return body;
}

/**
 * A session's GPU as its row shows it: which GPU, and the memory it holds.
 * @param {import("./api-types").GpuGrant} g
 */
export function gpuGrantText(g) {
  return tr`GPU ${g.index}, ${g.name}: the whole GPU, ${formatBytes(g.memory_bytes)} of memory, which the models served here can't use while it runs. NVIDIA driver ${g.driver}, through gVisor's nvproxy.`;
}

/**
 * Who may have a GPU from an offer, as the GPU card says it.
 * @param {{ local: boolean, network: boolean }} o
 */
export function gpuWhoText(o) {
  if (o.local && o.network) return tr("this computer's own sessions and sessions from the network");
  if (o.local) return tr("this computer's own sessions");
  return tr("sessions from the network only");
}

/**
 * The GPUs the make-session form offers for a kind of session: those the
 * offer gives this computer's own sessions and no session holds.
 * @param {import("./api-types").GpuReply | null | undefined} gpu
 * @param {string} kind "work" or "service"
 * @returns {import("./api-types").GpuDeviceView[]}
 */
export function freeGpus(gpu, kind) {
  if (!gpu) return [];
  const offer = gpu.offers.find((o) => o.offer === (kind === "service" ? "hosting" : "vm"));
  if (!offer || !offer.local) return [];
  return gpu.devices.filter((d) => offer.devices.includes(d.index) && !d.heldBy);
}

/** What the Sessions and Internet access sections, and the API, say where sandboxes don't run. */
export const SANDBOXES_LINUX_ONLY = tr("Sandboxes run on Linux, macOS and Windows; this system runs none.");

/**
 * Whether sessions run on a computer of this system, as the API's
 * session routes decide.
 * @param {string} os
 */
export function sandboxesHere(os) {
  return os === "linux" || os === "macos" || os === "windows";
}

/**
 * What the Cores field says: a Mac and Windows give a VM whole cores.
 * @param {string} os
 */
export function coresHint(os) {
  if (os === "macos") return tr("A session on a Mac gets whole cores: the number rounded down, and at least 1.");
  if (os === "windows") return tr("A session on Windows gets whole cores: the number rounded down, and at least 1.");
  return tr("Fractions of a core are fine.");
}

/** What a session the page starts runs, so it waits for commands until its time limit or its stop. */
export const WAIT_ARGV = ["sleep", "2147483647"];

const MIB = 1024 * 1024;

/**
 * An image in the picker: this computer's programs, or an image by its name.
 * @param {ImageInfo} image
 */
export function imageLabel(image) {
  if (image.host) return tr("This computer's programs, read-only");
  return image.bytes ? `${image.name} (${formatBytes(image.bytes)})` : image.name;
}

/**
 * The backends whose sessions sleep: their memory saved to files, their
 * processes going on from there at a wake.
 * @param {string} backend
 */
export function sleeps(backend) {
  return backend === "firecracker" || backend === "gvisor";
}

/**
 * The body of POST /ai/v1/vm/sessions for a session the page starts: the
 * image, the limits, a time limit, the hosts it may reach, none unless
 * listed, and when it may sleep. Throws an Error that says what to fix.
 * @param {{ image: ImageInfo | null, kind: string, cores: string, memoryMib: string, diskMib: string, minutes: string, allow: string, recordTls: boolean, sleepAtLimit?: boolean, idleMinutes?: string, gpu?: string }} form
 * @returns {CreateSession}
 */
export function sessionBody(form) {
  if (!form.image) throw new Error(tr("Choose an image. The Sessions section says how to add one."));
  /** @param {string} text @param {string} what @param {number} least */
  const number = (text, what, least) => {
    const n = Number(String(text).trim());
    if (!String(text).trim() || !Number.isFinite(n) || n < least) throw new Error(tr`${what} must be a number of at least ${least}.`);
    return n;
  };
  const cores = number(form.cores, tr("Cores"), 0.1);
  const memory = number(form.memoryMib, tr("Memory"), 128);
  const disk = number(form.diskMib, tr("Disk"), 64);
  if (!Number.isInteger(memory) || !Number.isInteger(disk)) throw new Error(tr("Memory and disk are whole numbers of MiB."));
  /** @type {CreateSession} */
  const body = {
    kind: form.kind === "service" ? "service" : "work",
    image: { digest: form.image.digest, path: form.image.name },
    process: { argv: [...WAIT_ARGV], env: {}, cwd: "/workspace", uid: 1000, gid: 1000 },
    limits: { cpu_millis: Math.round(cores * 1000), memory_bytes: memory * MIB, disk_bytes: disk * MIB, pids: 512 },
    policy: {
      allow: splitList(form.allow),
      deny: [],
      requests_per_minute: null,
      bytes_per_day: null,
      record_bodies: false,
      record_tls: form.recordTls,
      tls_passthrough: [],
      tls_unrecordable: "refuse",
    },
  };
  const minutes = String(form.minutes).trim();
  if (minutes) {
    const m = Number(minutes);
    if (!Number.isInteger(m) || m < 1 || m > 30 * 24 * 60) throw new Error(tr("The time limit is a whole number of minutes, from 1 to 43200 (30 days), or empty for none."));
    body.timeLimitSecs = m * 60;
  }
  const idle = String(form.idleMinutes || "").trim();
  if (idle) {
    const m = Number(idle);
    if (!Number.isInteger(m) || m < 1 || m > 30 * 24 * 60) throw new Error(tr("The idle time is a whole number of minutes, from 1 to 43200 (30 days), or empty for none."));
    body.sleep = { idleSecs: m * 60 };
  } else if (form.sleepAtLimit) {
    body.sleep = {};
  }
  if (form.gpu) {
    if (body.sleep) throw new Error(tr("A session with a GPU can't sleep. Clear the sleep settings, or the GPU."));
    body.gpu = { device: form.gpu };
  }
  return body;
}

/**
 * A sleeping session's facts: since when, why, and what it holds of this
 * computer's disk.
 * @param {SessionView} s
 * @returns {[string, string][]}
 */
export function asleepRows(s) {
  const a = s.asleep;
  if (!a) return [];
  /** @type {[string, string][]} */
  const rows = [[tr("Asleep since"), formatUtc(a.sleptMs)]];
  if (a.reason) rows.push([tr("Why"), a.reason]);
  rows.push([tr("On disk"), tr`${formatBytes(a.diskBytes)}, its memory, VM state and workspace`]);
  rows.push([tr("Memory kept"), tr`${formatBytes(a.memoryKeptBytes)} of ${formatBytes(a.memoryBytes)}; the rest held zeros`]);
  rows.push([tr("Sleep"), tr`Generation ${a.generation}, which wakes once`]);
  return rows;
}

/**
 * What the page says once a session sleeps.
 * @param {SessionView} s
 */
export function sleptText(s) {
  const a = s.asleep;
  if (!a) return tr`Session ${s.id} sleeps.`;
  return tr`Session ${s.id} sleeps, in ${formatBytes(a.diskBytes)} of this computer's disk. Wake it to go on where it stopped.`;
}

/**
 * What the page says once a session wakes.
 * @param {SessionView} s
 */
export function wokeText(s) {
  const w = s.lastWake;
  const took = w ? tr` in ${formatDuration(w.tookMs)}` : "";
  return tr`Session ${s.id} woke${took}, and its processes go on where they stopped.`;
}

/**
 * The body of POST /ai/v1/vm/sessions/{id}/exec for a command line typed
 * into the page: run by the image's sh, for up to 10 minutes.
 * @param {string} line
 */
export function commandBody(line) {
  const text = line.trim();
  if (!text) throw new Error(tr("Type a command."));
  return { argv: ["sh", "-c", text], timeoutMs: 600000 };
}

/**
 * The body of POST /ai/v1/vm/sessions/{id}/internet: the hosts a session
 * reaches, none when the box is empty.
 * @param {string} allow
 * @param {string[] | null} [routes] The credential routes, when the owner changes them.
 * @returns {InternetChange}
 */
export function internetBody(allow, routes = null) {
  const hosts = splitList(allow);
  const bad = hosts.find((h) => h !== "*" && !/^(\*\.)?[A-Za-z0-9.:\[\]-]+$/.test(h));
  if (bad) throw new Error(tr`${bad} is not a host: write example.com, *.example.com, or * for every host.`);
  /** @type {InternetChange} */
  const body = { allow: hosts };
  if (routes) body.routes = routes;
  return body;
}

/**
 * A session's internet access in a line: off, or the hosts it reaches.
 * @param {ClientPolicy} policy
 * @param {boolean} recorded Whether this computer's proxy knows the session.
 */
export function accessText(policy, recorded) {
  if (!recorded) return tr("None: internet access was off when it started. Change its list to give it access now.");
  const allow = policy.allow;
  if (allow === null) return tr("Every host the provider's rules allow");
  if (!allow.length) return tr("Off: it reaches no host");
  if (allow.includes("*")) return tr("Every host the provider's rules allow");
  return tr`Only ${andList(allow)}`;
}

/**
 * What the proxy reads of a session's HTTPS, with TLS recording on or off.
 * @param {boolean} on
 */
export function tlsText(on) {
  return on
    ? tr("The proxy ends the session's HTTPS with a certificate authority it made for this session alone, so it reads every request and answer, passwords and API keys included, and records each one as it records plain HTTP.")
    : tr("Of HTTPS the proxy records the host, the port, the times and the bytes each way, and never what's inside.");
}

/**
 * When a session's time limit runs out, or that it has none.
 * @param {SessionView} s
 */
export function timeLimitText(s) {
  if (!s.endsMs || !s.timeLimitSecs) return tr("None: it runs until you stop or suspend it");
  const what = s.sleep ? tr("puts it to sleep") : tr("suspends it");
  return tr`${Math.round(s.timeLimitSecs / 60)} minutes; the service ${what} at ${formatUtc(s.endsMs)}`;
}

/**
 * Whether a key works now, and if not, why.
 * @param {AppKey} key
 * @param {number} nowSeconds
 * @returns {"live" | "expired" | "revoked"}
 */
export function keyState(key, nowSeconds) {
  if (key.revokedAt !== null) return "revoked";
  return key.expiresAt <= nowSeconds ? "expired" : "live";
}

/**
 * Words from a list typed into a box: split at commas, spaces and new
 * lines, without empties or repeats.
 * @param {string} text
 */
export function splitList(text) {
  return [...new Set(String(text).split(/[\s,]+/).map((w) => w.trim()).filter(Boolean))];
}

/** The most days a key may last; ai-store's MAX_KEY_DAYS. */
export const MAX_KEY_DAYS = 90;

/**
 * The body of POST /ai/v1/keys. Throws an Error that says what to fix.
 * @param {{ name: string, models: string, days: string, origins: string, sessions?: boolean, mcp?: boolean }} form
 * @returns {CreateKey}
 */
export function keyBody(form) {
  const name = form.name.trim();
  if (!name) throw new Error(tr("Give the key a name, such as the app that uses it."));
  const days = Number(form.days.trim() || "30");
  if (!Number.isInteger(days) || days < 1 || days > MAX_KEY_DAYS) throw new Error(tr`Days must be a whole number from 1 to ${MAX_KEY_DAYS}.`);
  /** @type {CreateKey} */
  const body = { name, origins: splitList(form.origins), expiresInDays: days };
  const models = splitList(form.models);
  if (models.length) body.models = models;
  if (form.sessions) body.sessions = true;
  if (form.mcp) body.mcp = true;
  return body;
}

/**
 * The body of POST /ai/v1/ipfs/pins. Throws an Error that says what to fix.
 * @param {string} cid
 * @param {string} requestedBy Empty means the owner.
 * @returns {PinBody}
 */
export function pinBody(cid, requestedBy) {
  const root = cid.trim();
  if (!root) throw new Error(tr("Paste the CID to pin."));
  if (/\s/.test(root)) throw new Error(tr("A CID has no spaces."));
  const who = requestedBy.trim();
  if (who.length > 256) throw new Error(tr("The name of who asked can be at most 256 characters."));
  return who ? { cid: root, requestedBy: who } : { cid: root };
}

const SESSION_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

/**
 * The body of POST /ai/v1/egress/sessions. Throws an Error that says what
 * to fix.
 * @param {{ id: string, allow: string, deny: string, perMinute: string, mbPerDay: string, keepBodies: boolean, routes?: string[], recordTls?: boolean, passthrough?: string, tunnelUnreadable?: boolean }} form
 *   `recordTls` turns TLS recording on; `passthrough` lists hosts it
 *   leaves alone, and `tunnelUnreadable` tunnels HTTPS it can't read
 *   instead of refusing it.
 * @returns {IssueBody}
 */
export function issueBody(form) {
  const id = form.id.trim();
  if (id && !SESSION_ID.test(id)) throw new Error(tr("A session ID is 1 to 128 letters, digits, '-', '_' or '.', starting with a letter or digit."));
  const allow = splitList(form.allow);
  /** @param {string} text @param {string} what */
  const whole = (text, what) => {
    if (!text.trim()) return null;
    const n = Number(text.trim());
    if (!Number.isFinite(n) || n <= 0) throw new Error(tr`${what} must be a number above 0, or empty for no limit.`);
    return n;
  };
  const perMinute = whole(form.perMinute, tr("Requests per minute"));
  if (perMinute !== null && !Number.isInteger(perMinute)) throw new Error(tr("Requests per minute must be a whole number."));
  const mb = whole(form.mbPerDay, tr("MB per day"));
  /** @type {ClientPolicy} */
  const policy = {
    allow: allow.length ? allow : null,
    deny: splitList(form.deny),
    requests_per_minute: perMinute,
    bytes_per_day: mb === null ? null : Math.round(mb * 1e6),
    record_bodies: form.keepBodies,
    record_tls: Boolean(form.recordTls),
    tls_passthrough: form.recordTls ? splitList(form.passthrough || "") : [],
    tls_unrecordable: form.recordTls && form.tunnelUnreadable ? "tunnel" : "refuse",
  };
  /** @type {IssueBody} */
  const body = id ? { id, policy } : { policy };
  if (form.routes && form.routes.length) body.routes = form.routes;
  return body;
}

const ROUTE_NAME = /^[a-z0-9][a-z0-9_-]{0,63}$/;

/**
 * The body of POST /ai/v1/egress/routes. Throws an Error that says what to
 * fix, and never quotes the secret.
 * @param {{ name: string, base: string, how: string, field: string, secret: string }} form
 *   `how` is "bearer", "header" or "query"; `field` names the header or
 *   the query parameter.
 * @returns {AddRouteBody}
 */
export function routeBody(form) {
  const name = form.name.trim();
  if (!ROUTE_NAME.test(name)) throw new Error(tr("A route's name is 1 to 64 lowercase letters, digits, '-' or '_', starting with a letter or digit."));
  const base = form.base.trim();
  if (!/^https:\/\/[^/?#\s]+/i.test(base)) throw new Error(tr("The base URL must use HTTPS, so the secret never crosses the network in the clear."));
  const field = form.field.trim();
  /** @type {Inject} */
  let inject;
  if (form.how === "bearer") inject = { type: "bearer" };
  else if (form.how === "header") {
    if (!field) throw new Error(tr("Name the header that takes the secret."));
    inject = { type: "header", name: field };
  } else if (form.how === "query") {
    if (!field) throw new Error(tr("Name the query parameter that takes the secret."));
    inject = { type: "query", name: field };
  } else throw new Error(tr("Choose where the API takes the secret."));
  if (!form.secret) throw new Error(tr("Paste the secret."));
  if (form.secret.trim() !== form.secret) throw new Error(tr("The secret starts or ends with a space or a line break. Paste it without."));
  return { name, base, inject, secret: form.secret };
}

/**
 * Where a route puts the secret, as a row of data says it.
 * @param {Inject} inject
 */
export function injectText(inject) {
  if (inject.type === "bearer") return "Authorization: Bearer";
  if (inject.type === "header") return tr`Header ${inject.name}`;
  return tr`Query parameter ${inject.name}`;
}

/**
 * The file a session's certificate authority saves as. Session IDs are
 * safe in a file name.
 * @param {string} id
 */
export function caFileName(id) {
  return `6529-ai-${id}-ca.crt`;
}

/**
 * The address a session calls for a route, with the API's path after it.
 * @param {string} proxy The proxy's host:port.
 * @param {string} name
 */
export function routeUrl(proxy, name) {
  return `http://${proxy}/${name}/`;
}

/**
 * The proxy as an address with its user and password, the form HTTP_PROXY
 * and curl's --proxy take. The proxy asks for Basic authentication.
 * @param {ProxyCredentials} c
 */
export function proxyUrl(c) {
  const user = encodeURIComponent(c.username);
  const pass = encodeURIComponent(c.password);
  return `http://${user}:${pass}@${c.proxy}`;
}

/**
 * The registry list's query: what the model makes, and whether this
 * service serves it.
 * @param {{ output?: string, served?: boolean }} filter
 */
export function registryQuery(filter) {
  const q = new URLSearchParams();
  if (filter.output) q.set("output", filter.output);
  if (filter.served !== undefined) q.set("served", String(filter.served));
  const s = q.toString();
  return `/ai/v1/registry${s ? `?${s}` : ""}`;
}

/**
 * What a registry model reads and makes, its engine and its size, in a
 * row's sentence: "Text and images to text, llama.cpp, 29.5 GB."
 * @param {RegistryModelReply} m
 */
export function registryWhat(m) {
  /** @param {string} w */
  const plural = (w) => (w === "text" || w === "audio" || w === "speech" || w.endsWith("s") ? w : `${w}s`);
  const reads = andList(m.inputs.map(plural));
  const makes = andList(m.outputs.map(plural));
  return sentence(tr`${reads} to ${makes}, ${m.engines.join(", ")}, ${formatBytes(m.totalBytes)}`);
}

/**
 * How a registry model stands on this computer: a mark's tone and word,
 * and a sentence when the state needs one. A model whose engine still
 * starts says what the engine does and for how long: "Loading the model
 * into memory, 9.8 GB read from disk. 4 min so far." After 3 minutes it
 * also says why loading can take long.
 * @param {RegistryModelReply} m
 * @param {number} [nowMs] Unix milliseconds, for the time so far.
 * @returns {{ tone: "ok" | "wait" | "off" | "bad", word: string, words: string | null }}
 */
export function registryHere(m, nowMs = Date.now()) {
  const f = m.fetch;
  if (f && f.state === "fetching") {
    const via = f.via === "kubo" ? tr(" through Kubo") : f.via === "gateway" ? tr(" through a gateway") : "";
    const words = f.totalBytes && f.file
      ? tr`${formatBytes(f.doneBytes)} of ${formatBytes(f.totalBytes)}${via}.`
      : f.detail ? sentence(f.detail) : null;
    return { tone: "wait", word: tr("Fetching"), words };
  }
  // The row's own words say why and what to do (notStartedWords).
  if (m.served && m.notStarted) return { tone: "bad", word: tr("Not started"), words: null };
  if (m.served) {
    const state = m.engineState || "preparing";
    const tone = state === "ready" ? "ok" : state === "failed" || state === "unhealthy" ? "bad" : "wait";
    const words = state === "starting" ? startingWords(m, nowMs) : state === "restarting" || state === "failed" || state === "unhealthy" ? stoppedWords(m, state) : null;
    return { tone, word: state === "ready" ? tr("Serving") : capital(state), words };
  }
  if (f && f.state === "failed") return { tone: "bad", word: tr("Fetch failed"), words: f.detail ? sentence(f.detail) : null };
  if (m.onDisk) {
    const pinned = f && f.state === "fetched" && f.pinned ? tr("Pinned in IPFS too.") : null;
    return { tone: "ok", word: tr("On disk"), words: pinned };
  }
  return { tone: "off", word: tr("Not here"), words: null };
}

/**
 * Why an engine isn't serving, from the engine's own detail, such as
 * "exited (signal: 9 (SIGKILL))". A restarting engine also says it starts
 * again by itself, and where the reason's long form is. After its GPU ran
 * out of memory the detail already says why and what to do, so the log
 * goes unmentioned. Without a detail, null.
 * @param {RegistryModelReply} m
 * @param {string} state
 */
function stoppedWords(m, state) {
  if (!m.engineDetail) return null;
  const said = sentence(m.engineDetail);
  if (state !== "restarting") return said;
  const again = tr`${said} 6529 AI starts it again by itself.`;
  return m.engineFault === "out_of_memory" ? again : tr`${again} The service's log has the engine's own lines, which say why.`;
}

/**
 * A starting engine's words: its own detail, and the time since it
 * started, as registryHere says them.
 * @param {RegistryModelReply} m
 * @param {number} nowMs
 */
function startingWords(m, nowMs) {
  const parts = [];
  if (m.engineDetail) parts.push(sentence(m.engineDetail));
  const since = m.engineSince ? nowMs - m.engineSince * 1000 : NaN;
  if (Number.isFinite(since) && since >= 0) {
    parts.push(tr`${formatDuration(since)} so far.`);
    if (since >= 3 * 60_000) {
      parts.push(tr("A model about the size of this computer's memory can take many minutes to load from a slow disk."));
    }
  }
  return parts.length ? parts.join(" ") : null;
}

/**
 * What Stop serving ends, said before it happens.
 * @param {string} name
 */
export function stopServingWarning(name) {
  return tr`Its engine stops, and requests for ${name} fail at once. Its files stay on this computer.`;
}

/**
 * An API error as the screens show it: the HTTP status, then the API's
 * own message.
 * @param {number} status 0 when the API didn't answer.
 * @param {string} message
 */
export function errorLine(status, message) {
  return status ? tr`HTTP ${status}: ${message}` : message;
}

/**
 * The first character of a headline is a capital, and it ends with a
 * period, as the validator's headlines do.
 * @param {string} text
 */
export function sentence(text) {
  const t = capital(String(text).trim());
  return /[.!?]$/.test(t) ? t : `${t}.`;
}

/** @type {Record<string, string>} */
const NETWORK_OFFER_NOUNS = { vm: "VMs", hosting: "hosting", ipfs: tr("IPFS storage"), "internet-access": tr("internet access") };

/**
 * The offers beside inference that a provider document names, as words in
 * a sentence: "VMs, hosting and IPFS storage".
 * @param {string[]} offers
 */
export function networkOffers(offers) {
  return andList(offers.filter((o) => o !== "inference").map((o) => NETWORK_OFFER_NOUNS[o] || o));
}

/**
 * The Network section's row for a provider the config lists: its mark,
 * and one sentence. A problem is the service's words, as it gives them.
 * @param {import("./api-types").ListedView} l
 * @returns {{ tone: "ok" | "wait" | "off", word: string, words: string }}
 */
export function listedText(l) {
  if (l.state === "this") return { tone: "ok", word: tr("Here"), words: tr("The list names this computer, which never dials itself.") };
  if (l.state === "reached") {
    const other = networkOffers(l.offers);
    const words = l.models.length ? `${andList(l.models)}${other ? tr`, and ${other}` : ""}.` : other ? tr`Offers ${other}.` : tr("Offers nothing now.");
    return { tone: "ok", word: tr("Reached"), words };
  }
  if (l.state === "connected") return { tone: "wait", word: tr("Connected"), words: l.problem ? sentence(l.problem) : tr("Its document hasn't come yet.") };
  return { tone: "off", word: tr("Not reached"), words: l.problem ? sentence(l.problem) : tr("No connection is up yet.") };
}

/**
 * The Network section's row for this computer as a provider: its mark,
 * and one sentence.
 * @param {import("./api-types").ServingView} s
 * @param {boolean} [chooses] Whether the page can make it serve; else the config does.
 * @returns {{ tone: "ok" | "wait" | "off", word: string, words: string }}
 */
export function servingText(s, chooses = true) {
  if (s.state === "on") {
    const who = s.account ? tr` for ${shortHash(s.account)}` : "";
    const what = [...s.models, ...s.offers.map((o) => NETWORK_OFFER_NOUNS[o] || o)];
    return { tone: "ok", word: tr("On"), words: tr`Offers ${andList(what)}${who}.` };
  }
  if (s.state === "waiting") return { tone: "wait", word: tr("Waiting"), words: sentence(s.detail || tr("It can't serve yet")) };
  if (!chooses) return { tone: "off", word: tr("Off"), words: tr("To offer a model, list it under offer in [network]. To offer VMs, hosting, IPFS storage or internet access, list them under offers.") };
  return { tone: "off", word: tr("Off"), words: tr("To offer models to others, choose Use them, and serve to others above.") };
}

/**
 * The Network section's row for the transport: its mark, one sentence, and
 * what peers see, for its How?.
 * @param {import("./api-types").TransportView} t
 * @returns {{ tone: "ok" | "wait" | "off" | "bad", word: string, words: string, sees: string }}
 */
export function transportText(t) {
  if (t.mode === "direct") {
    return {
      tone: "off", word: tr("Direct"), words: tr("Peers see this computer's IP address."),
      sees: tr("Each provider it sends a request to sees its IP address, and so does every peer that reads its document while it offers anything. transport = \"tor\" in [network] keeps it from them."),
    };
  }
  const sees = t.mode === "both"
    ? tr("Its document gives its IP address beside its onion address. A requester that dials the onion address keeps its own address from this computer.")
    : t.allowDirect
      ? tr("Peers see an onion address and a Tor circuit. A provider with no onion address is dialed directly, as allow_direct says, and sees this computer's IP address.")
      : tr("Peers see an onion address and a Tor circuit, never this computer's IP address. Its connections to peers all go through Tor. A provider still reads every prompt it serves.");
  const word = t.mode === "both" ? tr("Tor and direct") : "Tor";
  const tor = t.tor;
  if (tor && !tor.connectedMs) {
    return tor.blocked
      ? { tone: "bad", word: tr("Not connected"), words: sentence(tr`Tor can't connect: ${tor.blocked}`), sees }
      : { tone: "wait", word: tr("Connecting"), words: tr`Tor is connecting: ${tor.percent}%.`, sees };
  }
  if (t.onion && t.onionState && !["running", "degraded-reachable"].includes(t.onionState)) {
    const words = t.onionState === "bootstrapping"
      ? tr("Tor is publishing its onion address.")
      : sentence(tr`Its onion service is ${t.onionState.replace("-", " ")}${t.onionProblem ? `: ${t.onionProblem}` : ""}`);
    return { tone: "wait", word, words, sees };
  }
  const words = t.mode === "both"
    ? tr("Peers see its onion address and its IP address.")
    : t.allowDirect
      ? tr("Peers see Tor, except providers with no onion address.")
      : tr("Peers see Tor, never this computer's IP address.");
  return { tone: "ok", word, words, sees };
}

/**
 * The body of POST /ai/v1/network/hold. Throws an Error that says what to
 * fix.
 * @param {string} provider A peer ID.
 * @param {string} cid
 * @returns {import("./api-types").HoldBody}
 */
export function holdBody(provider, cid) {
  const peer = provider.trim();
  if (!peer) throw new Error(tr("Choose a provider whose document names IPFS storage."));
  const root = cid.trim();
  if (!root) throw new Error(tr("Paste the CID the provider pins."));
  if (/\s/.test(root)) throw new Error(tr("A CID has no spaces."));
  return { provider: peer, cid: root };
}

/**
 * What a proof of holding from another provider found: its mark, and one
 * sentence.
 * @param {import("./api-types").HoldReport} r
 * @returns {{ tone: "ok" | "wait" | "bad", word: string, words: string }}
 */
export function holdText(r) {
  const blocks = r.asked === 1 ? tr("block") : tr("blocks");
  const timing = tr`in ${r.tookMs} ms, of ${r.allowedMs} ms allowed`;
  if (r.verdict === "held") {
    return { tone: "ok", word: tr("Held"), words: tr`It sent the ${r.answered} ${blocks} the seed chose, each matching its CID, ${timing}.` };
  }
  if (r.verdict === "unchecked") return { tone: "wait", word: tr("Not checked"), words: sentence(r.detail || tr("This computer couldn't check the answer")) };
  return { tone: "bad", word: tr("Failed"), words: sentence(r.detail || tr("The answer failed the check")) };
}

/** A wallet address: 0x and 40 hex digits. */
const WALLET = /^0x[0-9a-fA-F]{40}$/;

/**
 * Where a provider on the list came from, for its row's How?.
 * @param {import("./api-types").Source} source
 */
export function sourceWords(source) {
  if (source === "page") return tr("Added on this page.");
  if (source === "chain") return tr("From the 6529 chain's provider records.");
  return tr("From providers in the config's [network].");
}

/**
 * A provider's last round trip, as libp2p's ping measured it, or nothing
 * before one is measured.
 * @param {number | null | undefined} rttMs
 */
export function latencyWords(rttMs) {
  return rttMs === null || rttMs === undefined ? "" : tr`Round trip ${rttMs} ms.`;
}

/** What the Receipts card's How? says: what a receipt shows, and its limit. */
export const RECEIPT_HOW =
  tr("Each provider signs a receipt for each request: the model it names, tokens in and out, and times. It doesn't prove the reply came from that model. Nothing is redeemed.");

/** The line the Receipts card always shows. */
export const VOUCHERS_LINE = tr("Vouchers are signed for 0: no money moves.");

/**
 * A receipt's status in the Network section's list: what checking its
 * path to its provider's hourly leaf found, or why there is none.
 * @param {string} status
 */
export function receiptStatusWords(status) {
  switch (status) {
    case "held": return tr("waiting for its hour's leaf");
    case "included": return tr("under its provider's leaf");
    case "missing": return tr("left out of its leaf, the provider says");
    case "conflict": return tr("two leaves for one hour");
    case "refused": return tr("a path that didn't check");
    case "expired": return tr("no path within 48 hours");
    case "without": return tr("no signed receipt");
    case "unchecked": return tr("didn't check");
    default: return status;
  }
}

/**
 * The Receipts card's rows of data: the receipts kept here, by what
 * checking each one found, the requests served with none, and what this
 * computer signed and took as a provider. A count of 0 is left out, but
 * for the receipts kept.
 * @param {import("./api-types").ReceiptsView} r
 * @returns {[string, string][]}
 */
export function receiptRows(r) {
  const kept = r.held + r.included + r.missing + r.conflict + r.refused + r.expired;
  /** @type {[string, number][]} */
  const counts = [
    [tr("Under their provider's leaf"), r.included],
    [tr("Waiting for their hour's leaf"), r.held],
    [tr("Left out of a leaf, the provider says"), r.missing],
    [tr("Two leaves for one hour"), r.conflict],
    [tr("A path that didn't check"), r.refused],
    [tr("No path within 48 hours"), r.expired],
    [tr("Served with no signed receipt"), r.without],
    [tr("Receipts that didn't check"), r.unchecked],
  ];
  /** @type {[string, string][]} */
  const rows = [[tr("Kept here"), String(kept)], ...counts.filter(([, n]) => n > 0).map(([label, n]) => /** @type {[string, string]} */ ([label, String(n)]))];
  if (kept > 0) rows.splice(1, 0, [tr("Signed with ML-DSA-65 too"), tr`${r.postQuantum} of ${kept}`]);
  if (r.signed > 0) {
    rows.push([tr("Signed for others"), tr`${r.signed}, ${r.acks} acknowledged${r.pqSigned > 0 ? tr`, ${r.pqSigned} with ML-DSA-65 too` : ""}`]);
  }
  if (r.vouchersTaken > 0 || r.vouchersRefused > 0) {
    rows.push([tr("Vouchers taken"), tr`${r.vouchersTaken}, each for 0${r.vouchersRefused ? tr`; ${r.vouchersRefused} refused` : ""}`]);
  }
  rows.push([tr("Pay key"), shortHash(r.payKey)]);
  return rows;
}

/**
 * What secures a peer's connections, in words for the Peers card: each
 * connection's key exchange, and whether it is post-quantum. A connection
 * whose handshake wasn't recorded says so.
 * @param {import("./api-types").ConnectionView[]} connections
 * @returns {string}
 */
export function connectionWords(connections) {
  const one = (/** @type {import("./api-types").ConnectionView} */ c) => {
    if (!c.security || !c.keyExchange) return tr("key exchange unknown");
    return `${c.postQuantum ? tr("post-quantum") : tr("classical")}, ${c.keyExchange}`;
  };
  if (connections.length === 0) return "";
  if (connections.length === 1) return one(connections[0]);
  return tr`${connections.length} connections: ${connections.map(one).join("; ")}`;
}

/**
 * The newest receipts as rows of data: when each came, then the model, the
 * provider, the tokens, what checking found and, for a receipt kept, its
 * signatures: Ed25519 alone, or ML-DSA-65 beside it.
 * @param {import("./api-types").ReceiptView[]} list
 * @returns {[string, string][]}
 */
export function receiptListRows(list) {
  return list.map((v) => {
    const kept = v.status !== "without" && v.status !== "unchecked";
    const sigs = kept ? (v.postQuantum ? tr(", ML-DSA-65 and Ed25519") : tr(", Ed25519 only")) : "";
    return [
      formatUtc(v.at),
      tr`${v.model || shortHash(v.modelId)} from ${shortHash(v.peer)}: ${v.tokensIn} in, ${v.tokensOut} out, ${receiptStatusWords(v.status)}${sigs}`,
    ];
  });
}

/**
 * What Chat shows under a reply from another computer, from the `x6529`
 * object the network adds to its last chunk: the provider's signed receipt
 * was checked and kept, it didn't check, or none came, with why on hover.
 * Null for any other chunk, and for a reply from this computer.
 * @param {unknown} x6529
 * @returns {{ text: string, title: string } | null}
 */
export function receiptWords(x6529) {
  if (!x6529 || typeof x6529 !== "object") return null;
  const x = /** @type {Record<string, unknown>} */ (x6529);
  if (x.tier !== "network") return null;
  if (typeof x.unverified === "string") return { text: tr("Receipt doesn't check"), title: x.unverified };
  const r = x.receipt && typeof x.receipt === "object" ? /** @type {Record<string, unknown>} */ (x.receipt) : null;
  if (r && typeof r.digest === "string") {
    return { text: tr("Signed receipt kept"), title: tr`Receipt ${shortHash(r.digest)}. It doesn't prove the reply came from the model it names.` };
  }
  if (typeof x.noReceipt === "string") return { text: tr("No signed receipt"), title: x.noReceipt };
  return null;
}

/**
 * The models this computer offers while it serves.
 * @param {string[] | null} offer Null offers every model served here.
 * @param {string[]} models The models served here now.
 */
export function offerWords(offer, models) {
  if (offer === null) return models.length ? tr`Every model served here: ${andList(models)}.` : tr("Every model served here, once one runs.");
  if (!offer.length) return tr("No model, only the offers beside inference.");
  return `${andList(offer)}.`;
}

/**
 * Whom this computer serves while it serves.
 * @param {import("./api-types").Whom} whom
 */
export function whomWords(whom) {
  const n = whom.allowAccounts.length;
  if (n) return tr`Only ${count(n, "account", "accounts")}: ${andList(whom.allowAccounts.map(shortHash))}.`;
  return whom.requireAccount ? tr("Only requesters that prove their 6529 account.") : tr("Anyone on the network, within the limits.");
}

/**
 * The body of POST /ai/v1/network/providers, from the add form: contact
 * addresses separated by spaces or commas, and an optional account.
 * Throws an Error that says what to fix.
 * @param {string} contact
 * @param {string} account
 * @returns {import("./api-types").ProviderBody}
 */
export function providerBody(contact, account) {
  const addrs = contact.split(/[\s,]+/).filter(Boolean);
  if (!addrs.length) throw new Error(tr("Give the provider's contact address."));
  if (addrs.length > 3) throw new Error(tr("A provider's contact takes at most 3 addresses."));
  const bad = addrs.find((a) => !a.startsWith("/"));
  if (bad) throw new Error(tr`${bad} isn't a multiaddr. One starts with /, such as /ip4/203.0.113.7/tcp/4529.`);
  const a = account.trim();
  if (a && !WALLET.test(a)) throw new Error(tr("The account is a wallet address: 0x and 40 hex digits."));
  return a ? { contact: addrs, account: a } : { contact: addrs };
}

/**
 * The accounts an allowlist names, from its box: wallet addresses
 * separated by spaces, commas or lines, each once, in lowercase. Throws an
 * Error that says what to fix.
 * @param {string} text
 */
export function accountList(text) {
  const list = text.split(/[\s,]+/).filter(Boolean);
  const bad = list.find((a) => !WALLET.test(a));
  if (bad) throw new Error(tr`${bad} isn't a wallet address: 0x and 40 hex digits.`);
  const out = [...new Set(list.map((a) => a.toLowerCase()))];
  if (out.length > 64) throw new Error(tr("List at most 64 accounts."));
  return out;
}

/** The sentence every change that starts the network again ends with. */
export const RESTART = tr("The network starts again, so requests under way end.");

/**
 * What a provider sees once this computer uses it, said before it is
 * added.
 * @param {string} transport The network's transport: tor, direct or both.
 * @param {boolean} allowDirect
 * @param {string[]} contact The provider's contact addresses.
 */
export function addWarning(transport, allowDirect, contact) {
  const reads = tr("It reads every prompt you send it, and can keep them.");
  if (transport === "tor") {
    const onion = contact.some((a) => a.startsWith("/onion3/"));
    if (!onion && allowDirect) return tr`It gives no onion address, so this computer dials it directly and it sees this computer's IP address. ${reads}`;
    return tr`Requests to it go through Tor, so it sees a Tor relay's address, never this computer's. ${reads}`;
  }
  return tr`It sees this computer's IP address, at home your home's address. ${reads}`;
}

/**
 * What a change of transport shows that the transport in force doesn't,
 * said before it happens; null when it shows nothing more.
 * @param {string} now
 * @param {string} next
 */
export function transportWarning(now, next) {
  if (now !== "tor" || next === "tor") return null;
  const both = next === "both" ? tr(" Its document gives that address beside its onion address.") : "";
  return tr`Every computer this one connects to sees its IP address, at home your home's address.${both}`;
}

/**
 * Whether `after` serves requesters that `before` doesn't.
 * @param {import("./api-types").Whom} before
 * @param {import("./api-types").Whom} after
 */
export function widens(before, after) {
  /** @param {import("./api-types").Whom} w */
  const rank = (w) => (w.allowAccounts.length ? 0 : w.requireAccount ? 1 : 2);
  if (rank(after) !== rank(before)) return rank(after) > rank(before);
  return after.allowAccounts.some((a) => !before.allowAccounts.includes(a));
}

/**
 * Who more can send requests after a change of whom it serves, said
 * before it happens.
 * @param {import("./api-types").Whom} before
 * @param {import("./api-types").Whom} after
 */
export function widenWarning(before, after) {
  if (after.allowAccounts.length) {
    const more = after.allowAccounts.filter((a) => !before.allowAccounts.includes(a)).length;
    return tr`${count(more, "more account", "more accounts")} can send requests, within the limits.`;
  }
  if (after.requireAccount) return tr("Any 6529 account that proves itself can send requests, within the limits.");
  return tr("Any peer can send requests, within the limits. One that proves no account is known only by its peer ID, which costs nothing to change.");
}

/**
 * The models picked after one check box changes: from the picks so far,
 * or every model while none were picked one by one.
 * @param {Set<string> | null | undefined} draft The picks so far; null for every model; undefined while untouched.
 * @param {string[] | null} offer What is offered now; null for every model.
 * @param {string[]} models The models served here.
 * @param {string} name The model whose box changed.
 * @param {boolean} on Whether its box is checked now.
 */
export function toggleOffer(draft, offer, models, name, on) {
  const set = new Set(draft instanceof Set ? draft : draft === null || offer === null ? models : offer);
  if (on) set.add(name);
  else set.delete(name);
  return set;
}

/**
 * Where a provider stays when the page removes it, said before it does.
 * @param {import("./api-types").Source} source
 */
export function removeWords(source) {
  const rest = tr("No new request goes to it; one under way finishes.");
  if (source === "page") return tr`${rest} It goes from this computer's list.`;
  if (source === "chain") return tr`${rest} The 6529 chain keeps it; this computer leaves it out.`;
  return tr`${rest} The config keeps it; this computer leaves it out.`;
}

/**
 * The models a change of what it offers adds, by name.
 * @param {string[] | null} before Null offers every model served here.
 * @param {string[] | null} after
 * @param {string[]} models The models served here now.
 */
export function newlyOffered(before, after, models) {
  const was = before === null ? models : before;
  const will = after === null ? models : after;
  return will.filter((m) => !was.includes(m));
}
