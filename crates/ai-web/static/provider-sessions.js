// @ts-check
// Provider › Sessions: make a VM or hosting session on this computer from
// an image, with its limits and a time limit; run commands in it and read
// their output; save a checkpoint, suspend, resume, forget and stop. The
// sessions suspended here are listed with a resume. Sandboxes run on Linux
// and macOS; elsewhere the section says so in the words the API uses.
// Where an offer gives sessions GPUs, the form offers a free one, each
// session shows the GPU it holds, and a card lists the GPUs and who holds
// each.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import {
  SANDBOXES_LINUX_ONLY, accessText, asleepRows, checkpointPlace, coresHint, sandboxesHere, checkpointSaved, commandBody, egressText, forgetWarning, formatBytes,
  formatDuration, formatUtc, freeGpus, gpuGrantText, gpuWhoText, imageLabel, isolationText, limitsText, offerName, resumeBody, sessionBody,
  shortHash, sleeps, sleptText, suspendedText, suspendWarning, timeLimitText, tlsText, wokeText,
} from "./format.js";
import { btn, el, flash, icon } from "./page.js";
import { recordsView } from "./provider-egress.js";
import { card, copyRow, errorRow, facts, field, howBox, offCard, pressed } from "./ui.js";

/**
 * @typedef {import("./api-types").SessionView} SessionView
 * @typedef {import("./api-types").List<SessionView>} SessionList
 * @typedef {import("./api-types").CheckpointRecord} CheckpointRecord
 * @typedef {import("./api-types").ImageInfo} ImageInfo
 * @typedef {import("./api-types").List<ImageInfo>} ImageList
 * @typedef {import("./api-types").RestoredFrom} RestoredFrom
 * @typedef {import("./api-types").SessionRecord} SessionRecord
 * @typedef {import("./api-types").SuspendedSession} SuspendedSession
 * @typedef {import("./api-types").List<SuspendedSession>} SuspendedList
 * @typedef {import("./api-types").EgressRecordsReply} EgressRecordsReply
 * @typedef {import("./api-types").GpuReply} GpuReply
 * @typedef {import("./provider.js").SectionContext} SectionContext
 * @typedef {import("./page.js").Child} Child
 */

/** @param {string} id */
const path = (id) => `/ai/v1/vm/sessions/${encodeURIComponent(id)}`;

/** The command that turns on the root helper the Linux packages install off. */
const HELPER_ON = "sudo systemctl enable --now 6529-ai-sandbox";

/**
 * What each session's command box has shown, newest last, kept while the
 * page is open.
 * @type {Map<string, { line: string, code: number | null, stdout: string, stderr: string }[]>}
 */
const history = new Map();
const HISTORY = 20;

/**
 * Asks in place before an action that ends something, as the Provider
 * screen's switches do: what happens, and the safe choice first.
 * @param {string} question
 * @param {string} words
 * @param {string} keepLabel
 * @param {string} goLabel
 * @param {() => void} go
 * @param {HTMLElement} into Where the question shows, and is cleared from.
 * @param {HTMLElement | null} [how]
 */
export function ask(question, words, keepLabel, goLabel, go, into, how = null) {
  const keep = btn(keepLabel, "btn-sm btn-primary", () => into.replaceChildren());
  const yes = btn(goLabel, "btn-sm btn-ghost", () => { into.replaceChildren(); go(); });
  into.replaceChildren(el("div", { className: "card tight bad-card mt12", role: "alertdialog", "aria-label": question },
    el("b", { className: "bad", textContent: question }),
    el("p", { className: "small mt4", textContent: words }),
    how,
    el("div", { className: "btns mt12" }, keep, yes)));
  keep.focus({ preventScroll: true });
}

/**
 * Where a session's workspace started, as rows of data.
 * @param {RestoredFrom} from
 * @returns {[string, Child][]}
 */
function restoredRows(from) {
  /** @type {[string, Child][]} */
  const rows = [[tr("Restored from"), tr`Checkpoint ${shortHash(from.sha256)}, ${from.cid ? tr("fetched through IPFS") : tr("on this computer")}`]];
  if (from.suspended) rows.push([tr("Egress before suspend"), egressText(from.egress)]);
  return rows;
}

/**
 * One command's result: what ran, its exit code, and what it printed.
 * @param {{ line: string, code: number | null, stdout: string, stderr: string }} r
 */
function resultView(r) {
  const ended = r.code === null ? tr("ended without an exit code") : tr`exit code ${r.code}`;
  return el("div", { className: "mt8" },
    el("p", { className: "cap" }, el("span", { className: "mono", textContent: `$ ${r.line}` }), el("span", { textContent: `  ${ended}` })),
    r.stdout ? el("pre", { className: "mono ai-wrap ai-out", textContent: r.stdout }) : null,
    r.stderr ? el("pre", { className: "mono ai-wrap ai-out bad", textContent: r.stderr }) : null);
}

/**
 * The command box: one command at a time, run by the image's sh in
 * /workspace, its output shown when it ends.
 * @param {SessionView} s
 */
function commandBox(s) {
  const id = `session-cmd-${s.id}`;
  const input = el("input", { id, type: "text", autocomplete: "off", spellcheck: false, placeholder: "ls -la /workspace" });
  const run = el("button", { type: "submit", className: "btn btn-sm btn-primary" }, icon("arrow", ""), el("span", { textContent: tr("Run") }));
  const out = el("div", { "aria-live": "polite" });
  const shown = () => out.replaceChildren(...(history.get(s.id) || []).map(resultView));
  shown();
  const form = el("form", { className: "ai-form mt12" },
    field(tr("Run a command"), input, tr("Runs with sh -c in /workspace, as the session's user, for up to 10 minutes. Its output shows when it ends.")),
    el("div", { className: "btns" }, run), out);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(run, async () => {
      let body;
      try {
        body = commandBody(input.value);
      } catch (err) {
        out.prepend(errorRow(err));
        return;
      }
      try {
        /** @type {{ code: number | null, stdout: string, stderr: string }} */
        const r = await callJson(`${path(s.id)}/exec`, "POST", body);
        const list = history.get(s.id) || [];
        list.push({ line: input.value.trim(), code: r.code, stdout: r.stdout, stderr: r.stderr });
        history.set(s.id, list.slice(-HISTORY));
        input.value = "";
        shown();
      } catch (err) {
        out.append(errorRow(err));
      }
    });
  });
  return form;
}

/**
 * @param {SessionView} s
 * @param {SectionContext} ctx
 */
function sessionItem(s, ctx) {
  if (s.state === "asleep") return asleepItem(s, ctx);
  const r = s.record;
  const said = el("div", { className: "kwt" });
  const checkpoint = btn(tr("Save a checkpoint"), "btn-sm btn-ghost", null, "down");
  checkpoint.addEventListener("click", () => pressed(checkpoint, async () => {
    said.replaceChildren(el("p", { className: "cap", textContent: tr("Saving a checkpoint of the workspace...") }));
    try {
      /** @type {CheckpointRecord} */
      const cp = await callJson(`${path(s.id)}/checkpoint`, "POST");
      said.replaceChildren(el("p", { className: "small", textContent: checkpointSaved(cp) }));
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  const actions = [checkpoint];
  if (s.egressRecorded) {
    const records = btn(tr("Connection log"), "btn-sm btn-ghost", null, "history");
    records.addEventListener("click", () => pressed(records, async () => {
      try {
        /** @type {EgressRecordsReply} */
        const reply = await callJson(`/ai/v1/egress/sessions/${encodeURIComponent(s.id)}`);
        said.replaceChildren(recordsView(reply));
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    }));
    actions.push(records);
  }
  const ipfsRuns = !!ctx.offers.ipfs;
  const suspend = btn(tr("Suspend"), "btn-sm btn-ghost", null, "pause");
  suspend.addEventListener("click", () => ask(tr`Suspend ${s.id}?`, suspendWarning(ipfsRuns), tr("Keep it running"), tr("Suspend"), () => {
    pressed(suspend, async () => {
      said.replaceChildren(el("p", { className: "cap", textContent: tr("Stopping it and saving the workspace...") }));
      try {
        /** @type {SuspendedSession} */
        const done = await callJson(`${path(s.id)}/suspend`, "POST");
        flash(suspendedText(done));
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  }, said, ipfsRuns ? howBox(tr("Kubo serves the saved copy to any IPFS peer that asks for its CID, encrypted with a key this computer keeps."), tr("Who can read it")) : null));
  actions.push(suspend);
  if (s.state === "running" && sleeps(r.backend) && !r.gpu) {
    const sleep = btn(tr("Put to sleep"), "btn-sm btn-ghost", null, "pause");
    sleep.addEventListener("click", () => pressed(sleep, async () => {
      said.replaceChildren(el("p", { className: "cap", textContent: tr("Saving its memory and workspace to this computer's disk...") }));
      try {
        /** @type {SessionView} */
        const slept = await callJson(`${path(s.id)}/sleep`, "POST");
        flash(sleptText(slept));
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    }));
    actions.push(sleep);
  }
  const stop = el("button", { type: "button", className: "btn btn-sm btn-danger kstop" }, icon("stop", ""), el("span", { textContent: tr("Stop") }));
  stop.addEventListener("click", () => {
    if (!confirm(tr`Stop session ${s.id}? The service ends it and deletes its workspace. Its checkpoints stay on this machine.`)) return;
    pressed(stop, async () => {
      try {
        /** @type {SessionRecord} */
        const ended = await callJson(`${path(s.id)}/stop`, "POST");
        const egress = ended.egress ? tr` Its egress records end at ${ended.egress.records}, last hash ${shortHash(ended.egress.sha256)}.` : "";
        history.delete(s.id);
        flash(tr`Session ${s.id} ended after ${formatDuration(ended.run_ms)} of running.${egress}`);
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  actions.push(stop);

  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon(s.offer === "hosting" ? "globe" : "computer", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: s.id }), el("span", { className: "tag", textContent: s.state })),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: tr`${offerName(s.offer)}, a ${r.kind} session in ${isolationText(r.backend).name}` }))),
    el("div", { className: "kact" }, ...actions),
    el("div", { className: "kdays" }, facts([
      [tr("Started"), r.started_ms ? formatUtc(r.started_ms) : tr("Not yet")],
      [tr("Running time"), formatDuration(r.run_ms)],
      [tr("Time limit"), timeLimitText(s)],
      [tr("Image"), el("span", { className: "mono", textContent: r.image_digest })],
      [tr("Isolation"), isolationText(r.backend).words],
      [tr("Limits"), limitsText(r.limits)],
      ...(r.gpu ? [/** @type {[string, Child]} */ (["GPU", gpuGrantText(r.gpu)])] : []),
      [tr("Internet"), tr`${accessText(s.policy, s.egressRecorded)}. Change it under Internet access.`],
      ...(s.routes.length ? [/** @type {[string, Child]} */ ([tr("Credential routes"), s.routes.join(", ")])] : []),
      [tr("TLS recording"), s.policy.record_tls ? tr("On") : tr("Off")],
      [tr("Address"), tr`${s.net.guest_ip}, through the proxy at ${s.proxy}`],
      ...(r.egress_provider ? [/** @type {[string, Child]} */ ([tr("Leaves through"), tr`The proxy of ${shortHash(r.egress_provider.peer)}, over the network's egress tunnel. That provider's address is the one sites see.`])] : []),
      ...(s.requester ? [/** @type {[string, Child]} */ ([tr("Runs for"), tr`${s.requester}, which started it over the network`])] : []),
      ...(s.appKey ? [/** @type {[string, Child]} */ ([tr("Started by"), tr`App key ${s.appKey}`])] : []),
      [tr("Checkpoints"), r.checkpoints.length ? r.checkpoints.map((c) => `${shortHash(c.sha256)} (${formatBytes(c.bytes)}${c.cid ? tr(", on IPFS") : ""})`).join(", ") : tr("None yet")],
      ...(r.restored_from ? restoredRows(r.restored_from) : []),
    ])),
    s.state === "running" ? commandBox(s) : null,
    said);
}

/**
 * A session asleep here: since when, what it holds of the disk, and Wake.
 * @param {SessionView} s
 * @param {SectionContext} ctx
 */
function asleepItem(s, ctx) {
  const r = s.record;
  const said = el("div", { className: "kwt" });
  const wake = btn(tr("Wake"), "btn-sm btn-primary", null, "arrow");
  wake.addEventListener("click", () => pressed(wake, async () => {
    said.replaceChildren(el("p", { className: "cap", textContent: tr("Loading its memory and starting its VM again...") }));
    try {
      /** @type {SessionView} */
      const woke = await callJson(`${path(s.id)}/wake`, "POST");
      flash(wokeText(woke));
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  const stop = el("button", { type: "button", className: "btn btn-sm btn-danger kstop" }, icon("stop", ""), el("span", { textContent: tr("Stop") }));
  stop.addEventListener("click", () => ask(tr`Stop ${s.id}?`, tr("The service ends it and deletes its memory and workspace. Its checkpoints stay on this computer."), tr("Keep it asleep"), tr("Stop"), () => {
    pressed(stop, async () => {
      try {
        await callJson(`${path(s.id)}/stop`, "POST");
        history.delete(s.id);
        flash(tr`Session ${s.id} ended while asleep.`);
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  }, said));

  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("pause", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: s.id }), el("span", { className: "tag", textContent: tr("asleep") })),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: tr`${offerName(s.offer)}, a ${r.kind} session in ${isolationText(r.backend).name}` }))),
    el("div", { className: "kact" }, wake, stop),
    el("div", { className: "kdays" }, facts([
      ...asleepRows(s),
      [tr("Running time"), formatDuration(r.run_ms)],
      [tr("Image"), el("span", { className: "mono", textContent: r.image_digest })],
      [tr("Limits"), limitsText(r.limits)],
      [tr("Address"), tr`${s.net.guest_ip}, kept for its wake`],
      [tr("Checkpoints"), r.checkpoints.length ? r.checkpoints.map((c) => `${shortHash(c.sha256)} (${formatBytes(c.bytes)}${c.cid ? tr(", on IPFS") : ""})`).join(", ") : tr("None yet")],
    ])),
    howBox(tr("A wake loads its memory and runs it on from where it stopped. Its open connections are gone, and programs see the clock jump forward."), tr("What a wake does")),
    said);
}

/**
 * @param {SuspendedSession} s
 * @param {SectionContext} ctx
 */
function suspendedItem(s, ctx) {
  const c = s.checkpoint;
  const said = el("div", { className: "kwt" });
  const resume = btn(tr("Resume"), "btn-sm btn-ghost", null, "arrow");
  resume.addEventListener("click", () => pressed(resume, async () => {
    said.replaceChildren(el("p", { className: "cap", textContent: tr("Starting it from the saved copy...") }));
    try {
      /** @type {SessionView} */
      const started = await callJson("/ai/v1/vm/sessions", "POST", resumeBody(s));
      flash(tr`Session ${started.id} runs again, from its saved workspace.`);
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  const forget = btn(tr("Forget"), "btn-sm btn-ghost", null, "trash");
  forget.addEventListener("click", () => ask(tr`Forget ${s.id}?`, forgetWarning(c), tr("Keep it"), tr("Forget"), () => {
    pressed(forget, async () => {
      try {
        await callJson(`/ai/v1/vm/suspended/${encodeURIComponent(s.id)}`, "DELETE");
        flash(tr`Forgot ${s.id}. Its saved workspace stays.`);
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  }, said));

  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("pause", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: s.id }), el("span", { className: "tag", textContent: tr("suspended") })),
      el("div", { className: "kfp" }, el("span", { className: "cap", textContent: tr`${offerName(s.offer)}, a ${s.spec.kind} session` }))),
    el("div", { className: "kact" }, resume, forget),
    el("div", { className: "kdays" }, facts([
      [tr("Suspended"), formatUtc(s.suspendedMs)],
      ...(s.reason ? [/** @type {[string, Child]} */ ([tr("Why"), s.reason])] : []),
      [tr("Saved"), checkpointPlace(c)],
      ...(c.cid ? [/** @type {[string, Child]} */ (["CID", copyRow(c.cid, tr("the CID"))])] : []),
      ["SHA-256", el("span", { className: "mono", textContent: c.sha256 })],
      [tr("Size"), formatBytes(c.bytes)],
      [tr("Running time"), formatDuration(s.record.run_ms)],
      [tr("Egress records"), egressText(s.record.egress)],
      ...(s.requester ? [/** @type {[string, Child]} */ ([tr("Ran for"), tr`${s.requester}, over the network`])] : []),
      [tr("Image"), el("span", { className: "mono", textContent: s.spec.image.digest })],
      [tr("Limits"), limitsText(s.spec.limits)],
    ])),
    said);
}

/**
 * How to add an image, for a computer with none.
 * @param {string} os
 */
function noImages(os) {
  if (os === "macos") {
    return el("p", { className: "small", textContent: tr("No image yet. The app brings a Debian image, which the VM offer copies into its images folder as it starts; to copy it again, turn VMs off and on under Machine.") });
  }
  if (os === "windows") {
    return el("p", { className: "small", textContent: tr("No image yet. The installer brings a Debian image, which the VM offer copies into its images folder as it starts; to copy it again, turn VMs off and on under Machine.") });
  }
  return el("div", {},
    el("p", { className: "small", textContent: tr("No image yet. An image is a folder with a root file system, in the sandbox helper's images folder.") }),
    howBox(tr("On Ubuntu or Debian, mmdebstrap makes one: sudo apt install mmdebstrap, then sudo mmdebstrap --variant=minbase --include=python3,git,curl,ca-certificates noble /var/lib/6529-ai-sandbox/images/ubuntu. The image of this computer's own programs needs a computer whose /bin links into /usr, as Ubuntu 22.04 and Debian 12 and later have."), tr("How to add one")));
}

/**
 * The form that makes a session: image, kind, limits, time limit, and the
 * hosts it may reach, none unless listed.
 * @param {ImageInfo[]} images
 * @param {SectionContext} ctx
 */
function makeForm(images, ctx) {
  const running = ctx.offers.host ? ctx.offers.host.offers : [];
  const image = el("select", { id: "session-image", className: "input ai-select" },
    ...images.map((im, i) => el("option", { value: String(i), textContent: imageLabel(im) })));
  const kind = el("select", { id: "session-kind", className: "input ai-select" },
    ...(running.includes("vm") ? [el("option", { value: "work", textContent: tr("A work session (VMs)") })] : []),
    ...(running.includes("hosting") ? [el("option", { value: "service", textContent: tr("A service (hosting)") })] : []));
  const cores = el("input", { id: "session-cores", type: "number", min: "0.1", step: "0.1", value: "1", inputMode: "decimal" });
  const memory = el("input", { id: "session-memory", type: "number", min: "128", step: "1", value: "1024", inputMode: "numeric" });
  const disk = el("input", { id: "session-disk", type: "number", min: "64", step: "1", value: "2048", inputMode: "numeric" });
  const minutes = el("input", { id: "session-minutes", type: "number", min: "1", step: "1", value: "60", inputMode: "numeric" });
  const sleepAtLimit = el("input", { id: "session-sleep", type: "checkbox" });
  const idle = el("input", { id: "session-idle", type: "number", min: "1", step: "1", value: "", inputMode: "numeric", placeholder: tr("None") });
  const allow = el("textarea", { id: "session-allow", className: "input", rows: 2, spellcheck: false, placeholder: "pypi.org, *.pythonhosted.org" });
  const tls = el("input", { id: "session-tls", type: "checkbox" });
  const gpuReply = ctx.offers.host ? ctx.offers.host.gpu : null;
  const gpu = el("select", { id: "session-gpu", className: "input ai-select" });
  // The GPUs on offer depend on the kind: each offer gives its own.
  const gpuChoices = () => {
    const free = freeGpus(gpuReply, kind.value);
    gpu.replaceChildren(el("option", { value: "", textContent: tr("None") }),
      ...free.map((d) => el("option", { value: d.uuid, textContent: tr`GPU ${d.index}, ${d.name}, ${formatBytes(d.memoryBytes)}` })));
  };
  gpuChoices();
  kind.addEventListener("change", gpuChoices);
  const internetOn = !!ctx.offers.internetAccess;
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Make the session") }));
  const form = el("form", { className: "ai-form" },
    field(tr("Image"), image, images.some((i) => i.host) ? tr("This computer's programs: its /usr, read-only, with none of its files elsewhere.") : null),
    field(tr("Kind"), kind, null),
    field(tr("Cores"), cores, coresHint(ctx.offers.machine.os)),
    field(tr("Memory, in MiB"), memory, tr("At least 128.")),
    field(tr("Disk, in MiB"), disk, tr("Its workspace at /workspace, kept by checkpoints and suspends. At least 64.")),
    field(tr("Time limit, in minutes"), minutes, tr("At the limit the service suspends it, and its workspace waits as a checkpoint. Empty for none.")),
    el("label", { className: "ai-check", htmlFor: "session-sleep" }, sleepAtLimit, el("span", { textContent: tr("Put it to sleep at the limit instead") })),
    field(tr("Sleep when idle for, in minutes"), idle, tr("With no command, no connection out and next to no CPU for this long. Empty for never.")),
    howBox(tr("A sleeping session keeps its memory and workspace on this computer's disk, and uses no CPU or memory. A call or Wake runs it on. Sessions in Firecracker and gVisor sleep; others are suspended."), tr("What sleep keeps")),
    field(tr("Hosts it may reach"), allow, internetOn
      ? tr("Empty: internet access stays off. Separate hosts with commas; *.example.com covers the names under it, * every host.")
      : tr("Internet access is off on this computer, so the session reaches nothing until you turn it on under Machine.")),
    el("label", { className: "ai-check", htmlFor: "session-tls" }, tls, el("span", { textContent: tr("Read and record inside HTTPS (TLS recording)") })),
    howBox(tr`Off, as it starts: ${tlsText(false)} On: ${tlsText(true)} It can't be turned on or off once the session runs.`, tr("What TLS recording does")),
    gpuReply ? field("GPU", gpu, tr("A whole NVIDIA GPU, for as long as the session runs. The models served here can't use its memory meanwhile, and the session can't sleep.")) : null,
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      said.replaceChildren();
      let body;
      try {
        body = sessionBody({ image: images[Number(image.value)] || null, kind: kind.value, cores: cores.value, memoryMib: memory.value,
          diskMib: disk.value, minutes: minutes.value, allow: allow.value, recordTls: tls.checked,
          sleepAtLimit: sleepAtLimit.checked, idleMinutes: idle.value, gpu: gpu.value });
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      try {
        /** @type {SessionView} */
        const made = await callJson("/ai/v1/vm/sessions", "POST", body);
        flash(tr`Session ${made.id} runs. Run a command in it below.`);
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return card(tr("Make a session"), images.length ? form : noImages(ctx.offers.machine.os));
}

/**
 * The GPUs the host offers give sessions: each GPU, its memory and the
 * session that holds it, and who may have one from each offer.
 * @param {GpuReply} g
 */
function gpuCard(g) {
  const rows = g.devices.map((d) => /** @type {[string, Child]} */ ([
    tr`GPU ${d.index}`,
    `${d.name}, ${formatBytes(d.memoryBytes)}. ${d.heldBy ? tr`Session ${d.heldBy} holds it.` : tr("Free.")}`,
  ]));
  const offers = g.offers.map((o) => /** @type {[string, Child]} */ ([
    offerName(o.offer),
    tr`GPU ${o.devices.join(tr(" and "))}, for ${gpuWhoText(o)}`,
  ]));
  return card(tr("GPUs"),
    facts([...rows, ...offers, [tr("Driver"), tr`NVIDIA ${g.driver}, which this computer's runsc supports`]]),
    howBox(tr("Each session gets a whole GPU through gVisor's nvproxy, which passes only the driver calls it knows for this driver. A flaw in the NVIDIA driver can still give a session this computer. 6529 AI doesn't clear a GPU's memory when its session ends; it relies on the driver, which gave the next session cleared memory on the GPU it was tested on. A served model without gpus in the config shares every GPU with the sessions, with nothing between their memory or timing."), tr("What a session can reach through its GPU")));
}

/**
 * Why the section can't list sessions: off, waiting for the helper, or
 * failed.
 * @param {unknown} err
 */
function unavailableCard(err) {
  const off = offCard(tr("Sessions"), err, tr("VMs and hosting are off."), tr("To turn one on, use its switch under Machine."));
  if (off) return off;
  const helper = err instanceof Error && err.message.includes("6529-ai-sandbox");
  return card(tr("Sessions"), errorRow(err),
    helper ? el("div", { className: "mt8" },
      el("p", { className: "small", textContent: tr("Sessions run in the sandbox helper, which runs as root, and the packages install it off. To turn it on, run this in a terminal, then turn VMs on again under Machine:") }),
      copyRow(HELPER_ON, tr("the command")),
      howBox(tr("The helper makes each session's network, workspace and gVisor sandbox. It takes requests only from the 6529 AI service, on a socket in /run/6529-ai-sandbox, and runs only images from its own folder. sudo systemctl disable --now 6529-ai-sandbox turns it off."), tr("What it can do")))
      : null);
}

/** @type {import("./provider.js").Section} */
export const sessionsSection = {
  id: "sessions",
  label: tr("Sessions"),
  async load(box, ctx) {
    if (!sandboxesHere(ctx.offers.machine.os)) {
      box.replaceChildren(card(tr("Sessions"), el("p", { className: "small", textContent: SANDBOXES_LINUX_ONLY })));
      return;
    }
    /** @type {SessionList} */
    let list;
    /** @type {SuspendedList} */
    let suspended;
    /** @type {ImageList} */
    let images;
    try {
      [list, suspended, images] = await Promise.all([
        callJson("/ai/v1/vm/sessions"), callJson("/ai/v1/vm/suspended"), callJson("/ai/v1/vm/images"),
      ]);
    } catch (err) {
      box.replaceChildren(unavailableCard(err));
      return;
    }
    const items = list.data.map((s) => sessionItem(s, ctx));
    box.replaceChildren(
      makeForm(images.data, ctx),
      card(
        tr("Sessions here"),
        items.length ? el("div", { className: "keylist" }, ...items) : el("p", { className: "cap", textContent: tr("No session runs here now.") }),
        el("p", { className: "cap mt12", textContent: tr("Apps start sessions through the API too, POST /ai/v1/vm/sessions, with the owner token or an app key made for sessions.") }),
      ));
    const gpu = ctx.offers.host ? ctx.offers.host.gpu : null;
    if (gpu) box.append(gpuCard(gpu));
    if (suspended.data.length) {
      box.append(card(
        tr("Suspended sessions"),
        el("div", { className: "keylist" }, ...suspended.data.map((s) => suspendedItem(s, ctx))),
        howBox(tr("Resume starts it again under its ID from the saved copy, once the copy's SHA-256 matches. Another computer running VMs and IPFS, with the same image, can start it from the CID through the API.")),
      ));
    }
  },
};
