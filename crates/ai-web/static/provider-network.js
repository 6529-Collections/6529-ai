// @ts-check
// Provider › Network: this computer on the 6529 AI network, the transport
// it uses and what peers see, the requests it served and sent, what it
// serves for others beside inference, the models the listed providers
// offer, the providers the config lists and each one's state, and its
// peers. It reads GET /ai/v1/network, every 10 seconds while it is open.

import { callJson } from "./api.js";
import { count, formatUtc, listedText, networkOffers, servingText, shortHash, transportText } from "./format.js";
import { el } from "./page.js";
import { networkCard } from "./provider-start.js";
import { card, copyRow, facts, howBox, mark, setrow } from "./ui.js";

/**
 * @typedef {import("./api-types").NetworkReply} NetworkReply
 * @typedef {import("./api-types").NetStatus} NetStatus
 * @typedef {import("./api-types").ListedView} ListedView
 */

/**
 * The addresses this computer's document gives: its onion address first,
 * then the announced ones, or else those it listens on.
 * @param {NetStatus} s
 */
function documentGives(s) {
  if (!s.announce.length) return "The addresses it listens on";
  return [...(s.transport.onion ? [s.transport.onion] : []), ...s.announce].join(", ");
}

/** @param {NetStatus} s */
function thisComputer(s) {
  const serving = servingText(s.serving);
  const transport = transportText(s.transport);
  return card("This computer",
    setrow("Serving", serving.words, mark(serving.tone, serving.word),
      howBox("A model listed under offer is served once your account's authorization lists this computer's key, and while its engine is ready. An offer listed under offers is made on the network while it runs here.", "When it serves")),
    setrow("Transport", transport.words, mark(transport.tone, transport.word), howBox(transport.sees, "What peers see")),
    facts([
      ["Network", `${s.network} (${s.tag})`],
      ["Peer ID", copyRow(s.peerId, "the peer ID")],
      ...(s.transport.onion ? /** @type {[string, HTMLElement][]} */ ([["Onion address", copyRow(s.transport.onion, "the onion address")]]) : []),
      ["Listening on", s.listening.length ? s.listening.join(", ") : "Nothing: it only dials out"],
      ...(s.serving.state === "off" ? [] : /** @type {[string, string][]} */ ([
        ["Its document gives", documentGives(s)],
        ["Requests at once", `${s.serving.running} of ${s.serving.maxConcurrent}`],
        ["Serves", s.serving.requireAccount ? "Only requesters that prove their account" : "Anyone its lists allow"],
      ])),
    ]));
}

/** @param {NetStatus} s */
function requests(s) {
  const c = s.counts;
  return card("Requests since the service started", facts([
    ["Served here", String(c.served)],
    ["Refused here", String(c.refused)],
    ["Failed here", String(c.failed)],
    ["Sent to others", String(c.sent)],
    ["Moved to another provider", String(c.failovers)],
    ["Served by nobody", String(c.sendFailed)],
    ["Proofs of holding checked on others", String(s.services.holdsChecked)],
  ]));
}

/**
 * The sessions and egress tunnels this computer serves for others, and
 * its counts on those protocols. Null while it makes none of those offers.
 * @param {NetStatus} s
 */
function served(s) {
  const v = s.services;
  if (!v.offers.length && !v.sessions.length && !v.tunnels.length) return null;
  /** @type {[string, string][]} */
  const rows = [["Offers", v.offers.length ? networkOffers(v.offers) : "None beside inference now"]];
  for (const x of v.sessions) rows.push([x.id, `A session for ${x.requester}, since ${formatUtc(x.started)}${x.suspended ? ", suspended now" : ""}`]);
  for (const t of v.tunnels) {
    rows.push([t.client, `The egress tunnel of session ${t.session} on ${shortHash(t.peerId)}, for ${t.requester}: ${t.openNow} open, ${t.connections} since ${formatUtc(t.opened)}`]);
  }
  rows.push(
    ["Session calls answered", String(v.sessionCalls)],
    ["Proofs of holding", `${v.holdsAnswered} answered, ${v.holdsFailed} not`],
    ["Connections for others' tunnels", String(v.egressConnections)],
    ["Refused on these protocols", String(v.refused)],
  );
  return card("Served for others beside inference", facts(rows),
    howBox("The Sessions section shows each session started over the network with the account or peer it runs for, and the Internet access section reads a tunnel's records by its client ID.", "Where to look"));
}

/** @param {NetStatus} s */
function models(s) {
  if (!s.models.length) {
    return card("Models on the network", el("p", { className: "cap", textContent: "No other provider offers a model yet." }));
  }
  return card("Models on the network",
    facts(s.models.map((m) => [m.id, `${count(m.providers, "provider", "providers")}, ${m.class} class`])),
    el("p", { className: "cap mt8", textContent: "Chat lists them with (network) after the name." }));
}

/**
 * A provider the config lists, by its account once known, else by its
 * contact.
 * @param {ListedView} l
 */
function listedRow(l) {
  const title = l.state === "this" ? "This computer" : l.account ? shortHash(l.account) : l.contact[0] || "A provider";
  const row = listedText(l);
  const details = [
    `Contact ${l.contact.join(", ")}.`,
    l.peerId ? `Peer ${l.peerId}.` : "",
    l.account ? `Account ${l.account}.` : "",
    l.fetched ? `Its document came ${formatUtc(l.fetched)}.` : "",
  ].filter(Boolean).join(" ");
  return setrow(title, row.words, mark(row.tone, row.word), howBox(details, "Details"));
}

/** @param {NetStatus} s */
function providers(s) {
  const from = howBox("Each entry under providers in [network] gives a provider's contact: its onion address, or the direct addresses it chose to give. Requests go to these providers only.", "Where they come from");
  if (!s.listed.length) {
    return card("Providers", el("p", { className: "cap", textContent: "The config lists no provider to use." }), from);
  }
  return card("Providers", ...s.listed.map(listedRow), from);
}

/** @param {NetStatus} s */
function peers(s) {
  if (!s.peers.length) {
    return card("Peers", el("p", { className: "cap", textContent: "No peer is connected." }));
  }
  // A peer that reached this computer's onion service has no address.
  const none = s.transport.onion ? "through Tor, with no address" : "address unknown";
  return card("Peers", facts(s.peers.map((p) => [
    shortHash(p.peerId),
    `${p.address || none}${p.network === "other" ? ", on another network" : ""}${p.agent ? `, ${p.agent}` : ""}${p.rttMs === null ? "" : `, round trip ${p.rttMs} ms`}`,
  ])));
}

/** @type {import("./provider.js").Section} */
export const networkSection = {
  id: "network",
  label: "Network",
  poll: true,
  async load(box, ctx) {
    /** @type {NetworkReply} */
    const reply = await callJson("/ai/v1/network");
    const s = reply.status;
    if ((!reply.enabled || !s) && reply.choice) {
      box.replaceChildren(networkCard(reply, ctx));
      return;
    }
    if (!reply.enabled || !s) {
      box.replaceChildren(card("Network",
        el("p", { className: "small", textContent: "The network is off on this computer." }),
        el("p", { className: "cap mt8", textContent: "To turn it on, add [network] with enabled = true to the config file, then start the service again." }),
        howBox("With the network on, chat, images and speech can use models other providers serve, and this computer can offer the models listed under offer.", "What it does")));
      return;
    }
    box.replaceChildren(...(reply.choice ? [networkCard(reply, ctx)] : []), thisComputer(s), models(s), requests(s), ...[served(s)].filter((c) => c !== null), providers(s), peers(s));
  },
};
