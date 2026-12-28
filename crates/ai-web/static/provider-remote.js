// @ts-check
// Provider › Other providers: the VM, hosting, IPFS and internet access
// offers other providers make on the network, this computer's sessions on
// them, and a proof of holding that checks a provider's pin. It reads
// GET /ai/v1/network and GET /ai/v1/network/sessions when it opens, and
// doesn't poll, so the form keeps what is typed.

import { tr } from "./language.js";
import { ApiError, callJson } from "./api.js";
import { formatUtc, holdBody, holdText, isolationLine, networkOffers, shortHash } from "./format.js";
import { el, icon } from "./page.js";
import { card, errorRow, facts, field, howBox, mark, pressed, setrow } from "./ui.js";

/**
 * @typedef {import("./api-types").NetworkReply} NetworkReply
 * @typedef {import("./api-types").ProviderView} ProviderView
 * @typedef {import("./api-types").RemoteSessionsReply} RemoteSessionsReply
 * @typedef {import("./api-types").RemoteSessionsAt} RemoteSessionsAt
 * @typedef {import("./api-types").HoldReport} HoldReport
 * @typedef {import("./page.js").Child} Child
 */

const OTHER_OFFERS = ["vm", "hosting", "ipfs", "internet-access"];

/** @param {ProviderView[]} providers */
function offersCard(providers) {
  const making = providers.filter((p) => p.offers.some((o) => OTHER_OFFERS.includes(o)));
  if (!making.length) {
    return card(tr("Offers beside inference"), el("p", { className: "cap", textContent: tr("No provider document that has reached this computer names VMs, hosting, IPFS storage or internet access.") }));
  }
  return card(tr("Offers beside inference"), ...making.map((p) => setrow(
    tr`${shortHash(p.account)}, key ${p.key}`,
    tr`Offers ${networkOffers(p.offers)}.${isolationLine(p.isolation) ? ` ${isolationLine(p.isolation)}` : ""}`,
    p.connected ? mark("ok", tr("Connected")) : mark("off", tr("Known")),
    howBox(tr`Peer ${p.peerId}. Start a session on it with POST /ai/v1/network/sessions and "provider": "${p.peerId}".`, tr("Details")))));
}

/**
 * @param {RemoteSessionsAt} at
 * @returns {[string, Child][]}
 */
function sessionRows(at) {
  if (at.error) return [[shortHash(at.provider), tr`Didn't answer: ${at.error}`]];
  /** @type {[string, Child][]} */
  const rows = at.sessions.map((s) => [s.id, tr`${s.state}, a ${s.record.kind} session on ${shortHash(at.provider)}${s.record.started_ms ? tr`, since ${formatUtc(s.record.started_ms)}` : ""}`]);
  for (const s of at.suspended) rows.push([s.id, tr`Suspended on ${shortHash(at.provider)} at ${formatUtc(s.suspendedMs)}, checkpoint ${shortHash(s.checkpoint.sha256)}`]);
  return rows;
}

/** @param {RemoteSessionsReply} reply */
function sessionsCard(reply) {
  const rows = reply.data.flatMap(sessionRows);
  return card(tr("Your sessions on other providers"),
    rows.length ? facts(rows) : el("p", { className: "cap", textContent: tr("This computer holds no session on another provider.") }),
    howBox(tr`Start one through the API: POST /ai/v1/network/sessions, with the body of POST /ai/v1/vm/sessions and "provider". Each session's secret stays in keys/sessions.json in this computer's data folder, and whoever has that file reaches the session.`, tr("How to start one")));
}

/** @param {ProviderView[]} providers */
function holdCard(providers) {
  const holders = providers.filter((p) => p.offers.includes("ipfs"));
  const provider = el("select", { id: "hold-provider" },
    ...holders.map((p) => el("option", { value: p.peerId, textContent: tr`${shortHash(p.account)}, key ${p.key}` })));
  const cid = el("input", { id: "hold-cid", type: "text", autocomplete: "off", spellcheck: false, placeholder: "bafy..." });
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("shield", ""), el("span", { textContent: tr("Check it") }));
  const form = el("form", { className: "ai-form" },
    field(tr("Provider"), provider, holders.length ? null : tr("No provider's document names IPFS storage yet.")),
    field("CID", cid, tr("A CID the provider pins.")),
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      let body;
      try {
        body = holdBody(provider.value, cid.value);
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      said.replaceChildren(el("p", { className: "cap", textContent: tr("Sending a challenge with a seed drawn here...") }));
      try {
        /** @type {HoldReport} */
        const report = await callJson("/ai/v1/network/hold", "POST", body);
        const t = holdText(report);
        said.replaceChildren(setrow(t.word, t.words, mark(t.tone, t.word),
          howBox(tr`Seed ${report.seed}. The DAG has ${report.dagBlocks} blocks; their order came from ${report.orderFrom === "earlier" ? tr("an earlier check on this computer") : tr("the provider's nodes, each checked against its CID")}.`, tr("Details"))));
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return card(tr("Check a provider's pin"), form,
    howBox(tr("A seed drawn here picks the blocks. Each must be the one chosen and match its CID, in time. A pass shows the provider produced them then. It doesn't show it keeps a copy."), tr("What it proves")));
}

/** @type {import("./provider.js").Section} */
export const remoteSection = {
  id: "remote",
  label: tr("Other providers"),
  async load(box) {
    /** @type {NetworkReply} */
    const reply = await callJson("/ai/v1/network");
    const s = reply.status;
    if (!reply.enabled || !s) {
      box.replaceChildren(card(tr("Other providers"), el("p", { className: "small", textContent: tr("The network is off on this computer, so it reaches no other provider.") })));
      return;
    }
    const providers = s.providers.filter((p) => !p.thisComputer);
    /** @type {Child} */
    let sessionsBox;
    try {
      /** @type {RemoteSessionsReply} */
      const sessions = await callJson("/ai/v1/network/sessions");
      sessionsBox = sessionsCard(sessions);
    } catch (err) {
      if (!(err instanceof ApiError)) throw err;
      sessionsBox = card(tr("Your sessions on other providers"), errorRow(err));
    }
    box.replaceChildren(offersCard(providers), sessionsBox, holdCard(providers));
  },
};
