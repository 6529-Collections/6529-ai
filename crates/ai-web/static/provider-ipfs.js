// @ts-check
// Provider › IPFS: what turning IPFS on does and exposes, said before it
// happens; then how Kubo stands, the storage limit, whether Kubo
// announces, each model in IPFS with Remove, other pins, and a form to pin
// a CID. Proofs of holding serve the 6529 AI network, so their route
// stays in the API and out of this section.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import { formatBytes, formatUtc, offerSwitchBody, pinBody } from "./format.js";
import { ipfsDoes, ipfsExposes, ipfsFirewall, ipfsModelWords, ipfsRoom, ipfsStateWords, ipfsTraffic, storageBody } from "./ipfs-words.js";
import { btn, el, icon } from "./page.js";
import { card, errorRow, facts, field, howBox, mark, pressed, setrow, switchEl } from "./ui.js";

/**
 * @typedef {import("./api-types").IpfsView} IpfsView
 * @typedef {import("./api-types").IpfsModel} IpfsModel
 * @typedef {import("./api-types").PinRecord} PinRecord
 * @typedef {import("./provider.js").SectionContext} SectionContext
 */

/** @param {string[]} lines */
function bullets(lines) {
  return el("ul", { className: "ai-points mt8" }, ...lines.map((l) => el("li", { textContent: l })));
}

/**
 * Turns IPFS on as the page does: the first time, with announcing on, so
 * the models are shared, then the offer's switch.
 * @param {IpfsView} [known] The section's view, when it has one.
 */
export async function turnIpfsOn(known) {
  /** @type {IpfsView} */
  const v = known || await callJson("/ai/v1/ipfs");
  if (!v.fromPage) await callJson("/ai/v1/ipfs/settings", "POST", { announce: true });
  await callJson("/ai/v1/offers/ipfs", "POST", offerSwitchBody(true));
}

/**
 * The card while IPFS is off: what turning it on does and exposes, the
 * storage limit, announcing, and the button.
 * @param {IpfsView} v
 * @param {SectionContext} ctx
 */
function offCard(v, ctx) {
  // The first time, sharing is the page's choice; after that, the saved one.
  const announce = v.fromPage ? v.announce : true;
  const limit = el("input", { id: "ipfs-limit-off", type: "text", inputMode: "decimal", autocomplete: "off", value: String(v.storageGb) });
  const share = el("input", { id: "ipfs-share-off", type: "checkbox", checked: announce });
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "button", className: "btn btn-primary" }, icon("globe", ""), el("span", { textContent: tr("Turn IPFS on") }));
  go.addEventListener("click", () => pressed(go, async () => {
    try {
      const body = { ...storageBody(limit.value), announce: share.checked };
      await callJson("/ai/v1/ipfs/settings", "POST", body);
      await callJson("/ai/v1/offers/ipfs", "POST", offerSwitchBody(true));
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  const s = { announce, storageGb: v.storageGb, port: v.port };
  const os = ctx.offers.machine.os;
  return card("IPFS",
    el("p", { className: "small", textContent: ipfsStateWords(v) }),
    el("p", { className: "small mt12" }, el("b", { textContent: tr("Turned on, it") })),
    bullets(ipfsDoes(s)),
    el("p", { className: "small mt12" }, el("b", { textContent: tr("What it exposes") })),
    bullets(ipfsExposes(s)),
    el("p", { className: "cap mt8", textContent: ipfsFirewall(os) }),
    el("div", { className: "ai-form mt12" },
      field(tr("Storage limit, in GB"), limit, tr("The most the models in IPFS may take. A model from a gateway, or on disk before, takes its size on disk once; one that comes through Kubo is kept twice.")),
      el("label", { className: "small", htmlFor: "ipfs-share-off" }, share, el("span", { textContent: tr(" Announce this computer as a holder, so others find the models here") })),
      el("div", { className: "btns mt12" }, go), said));
}

/**
 * The storage limit's row, with a box to change it.
 * @param {IpfsView} v
 * @param {SectionContext} ctx
 */
function limitRow(v, ctx) {
  const input = el("input", { id: "ipfs-limit", type: "text", inputMode: "decimal", autocomplete: "off", value: String(v.storageGb) });
  const said = el("div", { "aria-live": "polite" });
  const save = btn(tr("Save"), "btn-sm btn-ghost", null);
  save.addEventListener("click", () => pressed(save, async () => {
    try {
      await callJson("/ai/v1/ipfs/settings", "POST", storageBody(input.value));
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  return el("div", {},
    setrow(tr("Storage limit"), ipfsRoom(v), [el("label", { className: "vh", htmlFor: "ipfs-limit", textContent: tr("Storage limit, in GB") }), el("div", { className: "input ai-territory" }, input), el("span", { className: "small", textContent: "GB" }), save],
      howBox(tr("A new limit holds at once, and never below what the pins take: remove a model first. A model goes into IPFS whole or not at all. A model from a gateway, or on disk before, takes its size on disk once: Kubo keeps references into its files. One that came through Kubo, from a peer, is kept twice, in its folder and in Kubo's store."), tr("How it counts"))),
    said);
}

/**
 * The announcing row: its switch starts Kubo again with the new setting.
 * @param {IpfsView} v
 * @param {SectionContext} ctx
 */
function announceRow(v, ctx) {
  const said = el("div", { "aria-live": "polite" });
  const sw = switchEl(v.announce, (on) => {
    pressed(/** @type {HTMLButtonElement} */ (sw), async () => {
      try {
        await callJson("/ai/v1/ipfs/settings", "POST", { announce: on });
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  }, false, tr("Announce this computer"));
  const words = v.announce
    ? tr("Kubo announces this computer's IP address in the public IPFS DHT beside each file it keeps, so others find the models here.")
    : tr("Kubo announces nothing. Peers connected to it can still ask for what it keeps.");
  return el("div", {},
    setrow(tr("Announce this computer"), words, sw, howBox(tr("Turning it on or off starts Kubo again, which takes a few seconds. An announcement already made stays in the DHT for up to 48 hours."), tr("When it changes"))),
    said);
}

/**
 * One model's row, with Remove or Share again.
 * @param {IpfsModel} m
 * @param {SectionContext} ctx
 */
function modelRow(m, ctx) {
  const w = ipfsModelWords(m);
  const said = el("div", { "aria-live": "polite" });
  const act = m.shared
    ? btn(tr("Remove"), "btn-sm btn-ghost", null)
    : btn(tr("Share again"), "btn-sm btn-ghost", null);
  act.disabled = m.adding;
  act.addEventListener("click", () => pressed(act, async () => {
    try {
      await callJson(`/ai/v1/ipfs/models/${encodeURIComponent(m.name)}`, "POST", { shared: !m.shared });
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  return el("div", {}, setrow(m.name, w.words, [mark(w.tone, w.word), act]), said);
}

/**
 * Another pin's row, with Remove.
 * @param {PinRecord} p
 * @param {SectionContext} ctx
 */
function pinRow(p, ctx) {
  const said = el("div", { "aria-live": "polite" });
  const remove = btn(tr("Remove"), "btn-sm btn-ghost", null);
  remove.addEventListener("click", () => pressed(remove, async () => {
    try {
      await callJson("/ai/v1/ipfs/unpin", "POST", { cid: p.cid, requestedBy: p.requestedBy });
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  return el("div", {},
    setrow(p.requestedBy, tr`${formatBytes(p.bytes)}, since ${formatUtc(p.sinceUnix * 1000)}.`, remove),
    el("p", { className: "mono ai-wrap cap", textContent: p.cid }),
    said);
}

/** @param {SectionContext} ctx */
function pinForm(ctx) {
  const cid = el("input", { id: "pin-cid", type: "text", autocomplete: "off", spellcheck: false, placeholder: "bafy..." });
  const who = el("input", { id: "pin-for", type: "text", autocomplete: "off", placeholder: tr("owner") });
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Pin it") }));
  const form = el("form", { className: "ai-form" },
    field("CID", cid, null),
    field(tr("Who it is for"), who, tr("Your own words. Left empty, the pin is the owner's.")),
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      let body;
      try {
        body = pinBody(cid.value, who.value);
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      const started = Date.now();
      const tick = () => said.replaceChildren(el("p", { className: "cap", textContent: tr`Pinning, ${Math.round((Date.now() - started) / 1000)} s. Kubo fetches every block first.` }));
      tick();
      const timer = setInterval(tick, 1000);
      try {
        /** @type {PinRecord} */
        const pin = await callJson("/ai/v1/ipfs/pins", "POST", body);
        said.replaceChildren(el("p", { className: "small", textContent: tr`Pinned ${pin.cid}, ${formatBytes(pin.bytes)}.` }));
        cid.value = "";
        ctx.reload();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      } finally {
        clearInterval(timer);
      }
    });
  });
  return card(tr("Pin a CID"), el("p", { className: "cap", textContent: tr("Any CID, such as a file of your own. It counts against the storage limit, and Kubo announces it with the models.") }), form);
}

/**
 * The cards while IPFS is on.
 * @param {IpfsView} v
 * @param {SectionContext} ctx
 */
function onCards(v, ctx) {
  const k = v.kubo;
  const off = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, el("span", { textContent: tr("Turn IPFS off") }));
  const said = el("div", { "aria-live": "polite" });
  off.addEventListener("click", () => pressed(off, async () => {
    try {
      await callJson("/ai/v1/offers/ipfs", "POST", offerSwitchBody(false));
      ctx.reload();
    } catch (err) {
      said.replaceChildren(errorRow(err));
    }
  }));
  /** @type {[string, import("./page.js").Child][]} */
  const rows = [[tr("Port"), tr`${v.port}, TCP and UDP, on every address`]];
  if (k) {
    rows.push([tr("Peer ID"), el("span", { className: "mono ai-wrap", textContent: k.peerId })]);
    rows.push([tr("Addresses"), k.addresses.length ? el("div", {}, ...k.addresses.map((a) => el("div", { className: "mono ai-wrap", textContent: a }))) : tr("None yet: Kubo is still finding the addresses others reach it at")]);
  }
  const models = v.models;
  return [
    card("IPFS",
      el("p", { className: "small", textContent: ipfsStateWords(v) }),
      k ? el("p", { className: "cap mt8", textContent: ipfsTraffic(k) }) : null,
      facts(rows),
      announceRow(v, ctx),
      limitRow(v, ctx),
      howBox(ipfsExposes({ announce: v.announce, port: v.port }).join(" "), tr("What it exposes")),
      el("div", { className: "btns mt12" }, off),
      el("p", { className: "cap mt8", textContent: tr("Turned off, Kubo stops and this computer shares nothing. The pins stay for the next time; Remove takes a model out of IPFS.") }),
      said),
    card(tr("Models in IPFS"),
      models.length ? el("div", {}, ...models.map((m) => modelRow(m, ctx))) : el("p", { className: "cap", textContent: tr("No model is in IPFS yet. A model you fetch now goes in, and so does each one on disk once Kubo has read it.") }),
      el("p", { className: "cap mt8", textContent: tr("Remove unpins a model's files and has Kubo drop their blocks. The files stay on this computer, and the model is still served here.") })),
    v.other.length ? card(tr("Other pins"), ...v.other.map((p) => pinRow(p, ctx))) : null,
    pinForm(ctx),
  ].filter((c) => c !== null);
}

/** @type {import("./provider.js").Section} */
export const ipfsSection = {
  id: "ipfs",
  label: "IPFS",
  poll: false,
  async load(box, ctx) {
    /** @type {IpfsView} */
    const v = await callJson("/ai/v1/ipfs");
    if (v.state === "running") {
      box.replaceChildren(...onCards(v, ctx));
    } else if (v.state === "off") {
      box.replaceChildren(offCard(v, ctx));
    } else {
      const off = btn(tr("Turn IPFS off"), "btn-sm btn-ghost", () => { callJson("/ai/v1/offers/ipfs", "POST", offerSwitchBody(false)).finally(() => ctx.reload()); });
      box.replaceChildren(card("IPFS",
        el("p", { className: "small", textContent: ipfsStateWords(v) }),
        v.state === "failed" ? el("p", { className: "cap mt8", textContent: tr("Kubo's own log, logs/kubo.log in the data folder, says more.") }) : null,
        el("div", { className: "btns mt12" }, off)));
    }
  },
};
