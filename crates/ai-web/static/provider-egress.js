// @ts-check
// Provider › Internet access: each session on this computer, with the
// hosts it may reach, none until its list names one, its credential
// routes, whether the proxy reads inside its HTTPS, and its connection log.
// Then proxy credentials for a session elsewhere, shown once, with the
// certificate authority it installs when the proxy records inside its
// HTTPS; a session's egress records; the end of its access; and the
// credential routes, through which the proxy adds a secret to a session's
// requests to an outside API.

import { tr } from "./language.js";
import { callJson } from "./api.js";
import {
  SANDBOXES_LINUX_ONLY, accessText, sandboxesHere, caFileName, formatBytes, formatUtc, injectText, internetBody, issueBody, proxyUrl, routeBody,
  routeUrl, tlsText,
} from "./format.js";
import { copyText, el, flash, icon } from "./page.js";
import { card, copyRow, errorRow, facts, field, howBox, pressed } from "./ui.js";

/**
 * @typedef {import("./api-types").ProxyCredentials} ProxyCredentials
 * @typedef {import("./api-types").EgressRecordsReply} EgressRecordsReply
 * @typedef {import("./api-types").EgressEndedReply} EgressEndedReply
 * @typedef {import("./api-types").EgressRecord} EgressRecord
 * @typedef {import("./api-types").Route} Route
 * @typedef {import("./api-types").List<Route>} RouteList
 * @typedef {import("./api-types").SessionView} SessionView
 * @typedef {import("./api-types").List<SessionView>} SessionList
 * @typedef {import("./provider.js").SectionContext} SectionContext
 */

/** @param {string} id */
const path = (id) => `/ai/v1/egress/sessions/${encodeURIComponent(id)}`;
const ROUTES = "/ai/v1/egress/routes";

/**
 * One record as a line: when, what, and how it ended.
 * @param {EgressRecord} r
 */
function recordLine(r) {
  const tls = r.tls === "recorded" ? tr("read inside HTTPS") : r.tls === "tunneled" ? tr("HTTPS tunneled unread") : "";
  const how = [r.route ? tr`route ${r.route}` : "", tls].filter(Boolean);
  const target = `${r.method} ${r.host}:${r.port}${r.path || ""}${how.length ? `, ${how.join(", ")}` : ""}`;
  const end = r.refused ? tr`refused: ${r.refused}` : r.cut ? tr`cut: ${r.cut}` : tr`${r.status}, ${formatBytes(r.bytes_up)} up, ${formatBytes(r.bytes_down)} down, ${r.duration_ms} ms`;
  const why = r.tls_reason ? ` (${r.tls_reason})` : "";
  return el("li", {}, el("span", {},
    el("b", { textContent: formatUtc(r.time_ms) }), " ",
    el("span", { className: "mono ai-wrap", textContent: target }), el("br"),
    el("span", { className: "cap", textContent: end + why })));
}

/**
 * A session's egress records: the head, then the last records, newest first.
 * @param {EgressRecordsReply} reply
 * @param {(() => void) | null} [onEnd] Ends its access; shown while it is active.
 */
export function recordsView(reply, onEnd = null) {
  const end = onEnd && reply.active ? el("button", { type: "button", className: "btn btn-sm btn-danger" }, icon("stop", ""), el("span", { textContent: tr("End access") })) : null;
  if (end && onEnd) end.addEventListener("click", onEnd);
  return el("div", { className: "mt12" },
    facts([
      ["Session", el("span", { className: "mono", textContent: reply.id })],
      [tr("Access"), reply.active ? tr("Open") : tr("Ended")],
      [tr("Records"), String(reply.head.records)],
      [tr("Last record's hash"), el("span", { className: "mono ai-wrap", textContent: reply.head.sha256 })],
    ]),
    reply.records.length
      ? el("ul", { className: "list tight mt12", dataset: { words: "data" } }, ...[...reply.records].reverse().map(recordLine))
      : el("p", { className: "cap mt8", textContent: tr("No requests yet.") }),
    end ? el("div", { className: "btns mt12" }, end) : null);
}

/**
 * Ends a session's access, after asking.
 * @param {string} id
 * @param {HTMLElement} said Where the outcome shows.
 */
async function endAccess(id, said) {
  if (!confirm(tr`End internet access for ${id}? Its proxy credentials stop working at once, and its records close.`)) return;
  try {
    /** @type {EgressEndedReply} */
    const ended = await callJson(path(id), "DELETE");
    said.replaceChildren(el("p", { className: "small", textContent: tr`Access for ${ended.id} ended after ${ended.head.records} ${ended.head.records === 1 ? tr("record") : tr("records")}.` }));
    flash(tr`Internet access for ${ended.id} ended.`);
  } catch (err) {
    said.replaceChildren(errorRow(err));
  }
}

/**
 * Shows a session's records in `said`.
 * @param {string} id
 * @param {HTMLElement} said
 * @param {boolean} [withEnd] Adds End access under them, where the
 *   screen has no End access of its own.
 */
async function showRecords(id, said, withEnd = true) {
  try {
    /** @type {EgressRecordsReply} */
    const reply = await callJson(path(id));
    said.replaceChildren(recordsView(reply, withEnd ? () => endAccess(id, said) : null));
  } catch (err) {
    said.replaceChildren(errorRow(err));
  }
}

/**
 * The certificate authority the proxy made for these credentials, shown
 * once with them: to copy or save, and where it goes.
 * @param {string} id
 * @param {string} pem
 */
function caBlock(id, pem) {
  const text = el("textarea", { id: `egress-ca-${id}`, className: "input mono", rows: 5, readOnly: true, spellcheck: false, value: pem });
  const copy = el("button", { type: "button", className: "btn btn-sm btn-ghost", "aria-label": tr("Copy the certificate") }, icon("copy", ""), el("span", { textContent: tr("Copy") }));
  copy.addEventListener("click", () => copyText(pem, copy));
  const file = URL.createObjectURL(new Blob([pem], { type: "application/x-pem-file" }));
  const save = el("a", { className: "btn btn-sm btn-ghost", href: file, download: caFileName(id) }, icon("down", ""), el("span", { textContent: tr("Save") }));
  return [
    el("p", { className: "label mt12", textContent: tr("Certificate authority") }),
    el("p", { className: "small", textContent: tr("The proxy reads this session's HTTPS, so the session's tools must trust this certificate. Shown only now, like the password.") }),
    text,
    el("div", { className: "btns mt8" }, copy, save),
    howBox(
      tr("Add the certificate to the trusted roots of the computer or container the session runs on, as its operating system's documentation says, and take it out when access ends. ") +
      tr("Node adds a file to its roots through NODE_EXTRA_CA_CERTS. curl takes one with --cacert; on Windows also give it --ssl-revoke-best-effort, since these certificates name no revocation list. ") +
      tr("Python reads SSL_CERT_FILE in place of its own roots, so point it at a bundle that holds this certificate and the roots it had. ") +
      tr("The proxy keeps the authority's key in memory only and drops it when access ends. Until then, whoever holds the key can sign a certificate that a computer trusting this one accepts."),
      tr("How to install it")),
  ];
}

/** @param {ProxyCredentials} c */
function credentialsCard(c) {
  const said = el("div", {});
  const records = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("history", ""), el("span", { textContent: tr("Show the records") }));
  records.addEventListener("click", () => pressed(records, () => showRecords(c.id, said, false)));
  const end = el("button", { type: "button", className: "btn btn-sm btn-danger" }, icon("stop", ""), el("span", { textContent: tr("End access") }));
  end.addEventListener("click", () => pressed(end, () => endAccess(c.id, said)));
  const routes = c.routes.length
    ? [el("p", { className: "label mt12", textContent: tr("Credential routes") }),
      ...c.routes.map((name) => copyRow(routeUrl(c.proxy, name), tr`the address of the route ${name}`)),
      el("p", { className: "cap", textContent: tr("The session sends these through the proxy, with the password, as any other request.") })]
    : [];
  return el("div", { className: "card you mt20" },
    el("span", { className: "label", textContent: tr`Credentials for ${c.id}` }),
    el("p", { className: "small", textContent: tr("Shown only now. The proxy keeps only the password's hash.") }),
    facts([
      [tr("Proxy"), el("span", { className: "mono", textContent: c.proxy })],
      [tr("User"), el("span", { className: "mono", textContent: c.username })],
    ]),
    el("p", { className: "label mt12", textContent: tr("Password") }), copyRow(c.password, tr("the password")),
    el("p", { className: "label mt12", textContent: tr("Proxy address with both") }), copyRow(proxyUrl(c), tr("the proxy address")),
    ...routes,
    ...(c.tlsCa ? caBlock(c.id, c.tlsCa) : []),
    el("div", { className: "btns mt16" }, records, end), said);
}

/**
 * The routes a session can be given, as checkboxes, drawn again whenever
 * the list changes.
 * @param {HTMLElement} box
 * @param {Route[] | null} routes Null when the list couldn't be read.
 */
function drawPicks(box, routes) {
  if (!routes) {
    box.replaceChildren();
    return;
  }
  box.replaceChildren(el("p", { className: "label", textContent: tr("Credential routes") }),
    ...(routes.length
      ? routes.map((r) => el("label", { className: "ai-check", htmlFor: `egress-route-${r.name}` },
        el("input", { id: `egress-route-${r.name}`, type: "checkbox", value: r.name }),
        el("span", { className: "mono", textContent: r.name })))
      : [el("p", { className: "cap", textContent: tr("No routes yet. Add one under Credentials for outside APIs.") })]));
}

/** @param {HTMLElement} picks */
function issueForm(picks) {
  const id = el("input", { id: "egress-id", type: "text", autocomplete: "off", spellcheck: false, placeholder: tr("Optional") });
  const allow = el("textarea", { id: "egress-allow", className: "input", rows: 2, spellcheck: false, placeholder: tr("example.com, *.example.org") });
  const deny = el("textarea", { id: "egress-deny", className: "input", rows: 2, spellcheck: false });
  const perMinute = el("input", { id: "egress-rpm", type: "number", min: "1", step: "1", inputMode: "numeric" });
  const mb = el("input", { id: "egress-mb", type: "number", min: "0", step: "any", inputMode: "decimal" });
  const keep = el("input", { id: "egress-keep", type: "checkbox" });
  const tls = el("input", { id: "egress-tls", type: "checkbox" });
  const passthrough = el("textarea", { id: "egress-passthrough", className: "input", rows: 2, spellcheck: false, placeholder: "pinned.example.com" });
  const tunnel = el("input", { id: "egress-tunnel", type: "checkbox" });
  const tlsFields = el("div", { hidden: true },
    field(tr("Hosts to leave unread"), passthrough, tr("Their HTTPS goes through a plain tunnel: sites that pin their certificate or want a client certificate.")),
    el("label", { className: "ai-check", htmlFor: "egress-tunnel" }, tunnel, el("span", { textContent: tr("Tunnel HTTPS the proxy can't read, in place of refusing it") })));
  tls.addEventListener("change", () => { tlsFields.hidden = !tls.checked; });
  const result = el("div", {});
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("key", ""), el("span", { textContent: tr("Issue credentials") }));
  const form = el("form", { className: "ai-form" },
    field(tr("Session ID"), id, tr("Left empty, the service makes one.")),
    field(tr("Allowed hosts"), allow, tr("Empty lets the session reach any host the provider's policy allows.")),
    field(tr("Denied hosts"), deny, null),
    field(tr("Requests per minute"), perMinute, tr("Empty for no limit.")),
    field(tr("MB per day"), mb, tr("Both ways, over a UTC day. Empty for no limit.")),
    el("label", { className: "ai-check", htmlFor: "egress-keep" }, keep, el("span", { textContent: tr("Keep the bodies the proxy reads, as well as their hashes") })),
    el("label", { className: "ai-check", htmlFor: "egress-tls" }, tls, el("span", { textContent: tr("Read and record inside HTTPS") })),
    tlsFields,
    picks,
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      said.replaceChildren();
      const routes = [...picks.querySelectorAll("input:checked")].map((i) => /** @type {HTMLInputElement} */ (i).value);
      let body;
      try {
        body = issueBody({ id: id.value, allow: allow.value, deny: deny.value, perMinute: perMinute.value, mbPerDay: mb.value, keepBodies: keep.checked, routes,
          recordTls: tls.checked, passthrough: passthrough.value, tunnelUnreadable: tunnel.checked });
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      try {
        /** @type {ProxyCredentials} */
        const creds = await callJson("/ai/v1/egress/sessions", "POST", body);
        result.replaceChildren(credentialsCard(creds));
        form.reset();
        tlsFields.hidden = true;
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return [card(tr("Give a program elsewhere internet access"), form,
    howBox(tr("The proxy applies these rules and the provider's own, refuses addresses that aren't public, and records every request in a hash-chained log. ") +
      tr("Of HTTPS it records the host, port, time and bytes, unless it reads inside HTTPS: then it sees and records each request and answer, API keys included."), tr("What the proxy does"))), result];
}

/**
 * One route: its name, where it goes, how the secret goes, and Remove.
 * @param {Route} r
 * @param {string} proxy
 * @param {() => Promise<void>} changed
 */
function routeItem(r, proxy, changed) {
  const said = el("div", { className: "kwt" });
  const remove = el("button", { type: "button", className: "btn btn-sm btn-danger kstop" }, icon("stop", ""), el("span", { textContent: tr("Remove") }));
  remove.addEventListener("click", () => {
    if (!confirm(tr`Remove the route ${r.name}? Sessions given it lose it at once, and the service deletes its secret.`)) return;
    pressed(remove, async () => {
      try {
        /** @type {Route} */
        const gone = await callJson(`${ROUTES}/${encodeURIComponent(r.name)}`, "DELETE");
        flash(tr`The route ${gone.name} is removed.`);
        await changed();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("key", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: r.name })),
      el("div", { className: "kfp" }, el("span", { className: "mono ai-wrap cap", textContent: r.base }))),
    el("div", { className: "kact" }, remove),
    el("div", { className: "kdays" }, facts([
      [tr("The secret goes in"), injectText(r.inject)],
      [tr("Sessions call"), el("span", { className: "mono ai-wrap", textContent: routeUrl(proxy, r.name) })],
      [tr("Added"), formatUtc(r.addedMs)],
    ])),
    said);
}

/**
 * The form that adds a route. The secret goes to the service once, and
 * the form is cleared once the service has it.
 * @param {string} proxy
 * @param {() => Promise<void>} changed
 */
function routeForm(proxy, changed) {
  const name = el("input", { id: "route-name", type: "text", autocomplete: "off", spellcheck: false, maxLength: 64, placeholder: "code-host" });
  const base = el("input", { id: "route-base", type: "url", autocomplete: "off", spellcheck: false });
  const how = el("select", { id: "route-how", className: "input ai-select" },
    el("option", { value: "bearer", textContent: tr("Authorization: Bearer") }),
    el("option", { value: "header", textContent: tr("A header you name") }),
    el("option", { value: "query", textContent: tr("A query parameter you name") }));
  const fieldName = el("input", { id: "route-field", type: "text", autocomplete: "off", spellcheck: false, placeholder: "X-Api-Key" });
  const fieldBox = field(tr("Header or parameter name"), fieldName, null);
  fieldBox.hidden = true;
  how.addEventListener("change", () => { fieldBox.hidden = how.value === "bearer"; });
  const secret = el("input", { id: "route-secret", type: "password", autocomplete: "off", spellcheck: false });
  const said = el("div", { className: "mt8", "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-primary" }, icon("plus", ""), el("span", { textContent: tr("Add the route") }));
  const form = el("form", { className: "ai-form" },
    field(tr("Name"), name, tr`Lowercase letters, digits, - and _. Sessions call ${`http://${proxy}/<name>/`} followed by the API's path.`),
    field(tr("Base URL"), base, tr("HTTPS only. The session's path goes after it.")),
    field(tr("The API takes the secret as"), how, null),
    fieldBox,
    field(tr("Secret"), secret, tr("Entered here once. The page never shows it, and the service never sends it back.")),
    el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(go, async () => {
      said.replaceChildren();
      let body;
      try {
        body = routeBody({ name: name.value, base: base.value, how: how.value, field: fieldName.value, secret: secret.value });
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      try {
        /** @type {Route} */
        const route = await callJson(ROUTES, "POST", body);
        form.reset();
        fieldBox.hidden = true;
        flash(tr`The route ${route.name} is added.`);
        await changed();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  return form;
}

/**
 * Credentials for outside APIs: the routes, Remove on each, and the form
 * that adds one. `picks` is the issue form's list of routes, drawn again
 * with this one.
 * @param {string} proxy
 * @param {HTMLElement} picks
 */
async function routesCard(proxy, picks) {
  const list = el("div", {});
  const changed = async () => {
    try {
      /** @type {RouteList} */
      const reply = await callJson(ROUTES);
      list.replaceChildren(reply.data.length
        ? el("div", { className: "keylist" }, ...reply.data.map((r) => routeItem(r, proxy, changed)))
        : el("p", { className: "cap mt8", textContent: tr("No routes yet.") }));
      drawPicks(picks, reply.data);
    } catch (err) {
      list.replaceChildren(errorRow(err));
      drawPicks(picks, null);
    }
  };
  await changed();
  return card(tr("Credentials for outside APIs"),
    el("p", { className: "small", textContent: tr("The proxy adds the secret to each request a session sends through a route, so the session never needs it.") }),
    howBox(tr("The session can use the API through the route until its access ends. The secret sits in this computer's data folder. An API that echoes it back hands it to the session."), tr("What it doesn't stop")),
    list,
    routeForm(proxy, changed));
}

/**
 * One session on this computer: the hosts it reaches, which the form
 * changes at once, its credential routes, TLS recording, and its log.
 * @param {SessionView} s
 * @param {Route[]} routes Every route there is, to give or take.
 */
function sessionAccess(s, routes) {
  const said = el("div", { className: "kwt", "aria-live": "polite" });
  const allow = el("textarea", { id: `access-allow-${s.id}`, className: "input", rows: 2, spellcheck: false, placeholder: "example.com, *.example.org",
    value: (s.policy.allow || []).join(", ") });
  const picks = routes.map((r) => el("label", { className: "ai-check", htmlFor: `access-route-${s.id}-${r.name}` },
    el("input", { id: `access-route-${s.id}-${r.name}`, type: "checkbox", value: r.name, checked: s.routes.includes(r.name) }),
    el("span", { className: "mono", textContent: r.name })));
  const save = el("button", { type: "submit", className: "btn btn-sm btn-primary" }, icon("check", ""), el("span", { textContent: tr("Save") }));
  const form = el("form", { className: "ai-form mt12" },
    field(tr("Hosts it may reach"), allow, tr("Empty: it reaches no host. Separate hosts with commas; *.example.com covers the names under it, * every host the provider's rules allow. A change applies to its next connection.")),
    ...(picks.length ? [el("p", { className: "label", textContent: tr("Credential routes it may call") }), ...picks] : []),
    el("div", { className: "btns" }, save));
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    pressed(save, async () => {
      let body;
      try {
        const given = [...form.querySelectorAll("input[type=checkbox]:checked")].map((i) => /** @type {HTMLInputElement} */ (i).value);
        body = internetBody(allow.value, routes.length ? given : null);
      } catch (err) {
        said.replaceChildren(errorRow(err));
        return;
      }
      try {
        /** @type {SessionView} */
        const now = await callJson(`/ai/v1/vm/sessions/${encodeURIComponent(s.id)}/internet`, "POST", body);
        reaches.textContent = accessText(now.policy, now.egressRecorded);
        flash(`${s.id}: ${accessText(now.policy, now.egressRecorded)}.`);
        said.replaceChildren();
      } catch (err) {
        said.replaceChildren(errorRow(err));
      }
    });
  });
  const log = el("button", { type: "button", className: "btn btn-sm btn-ghost" }, icon("history", ""), el("span", { textContent: tr("Connection log") }));
  log.addEventListener("click", () => pressed(log, () => showRecords(s.id, said, false)));
  const reaches = el("span", { textContent: accessText(s.policy, s.egressRecorded) });
  return el("div", { className: "keyitem" },
    el("div", { className: "face" }, icon("globe", "")),
    el("div", { className: "kid" },
      el("div", { className: "kname" }, el("span", { className: "mono", textContent: s.id }), el("span", { className: "tag", textContent: s.state }))),
    el("div", { className: "kact" }, log),
    el("div", { className: "kdays" }, facts([
      [tr("Reaches"), reaches],
      [tr("TLS recording"), `${s.policy.record_tls ? tr("On") : tr("Off")}. ${tlsText(s.policy.record_tls)}`],
      [tr("Credential routes"), s.routes.length ? s.routes.join(", ") : tr("None")],
    ])),
    form,
    said);
}

/**
 * The sessions on this computer and their internet access.
 * @param {SectionContext} ctx
 */
async function sessionsCard(ctx) {
  if (!ctx.offers.host) return null;
  try {
    /** @type {[SessionList, RouteList]} */
    const [list, routes] = await Promise.all([callJson("/ai/v1/vm/sessions"), callJson(ROUTES)]);
    return card(tr("Sessions on this computer"),
      el("p", { className: "small", textContent: tr("A session reaches no host until its list names one. The proxy refuses every other connection and records it in the session's log.") }),
      list.data.length
        ? el("div", { className: "keylist" }, ...list.data.map((s) => sessionAccess(s, routes.data)))
        : el("p", { className: "cap mt8", textContent: tr("No session runs here now. Make one under Sessions.") }));
  } catch (err) {
    return card(tr("Sessions on this computer"), errorRow(err));
  }
}

function lookUp() {
  const id = el("input", { id: "egress-look", type: "text", autocomplete: "off", spellcheck: false });
  const said = el("div", { "aria-live": "polite" });
  const go = el("button", { type: "submit", className: "btn btn-ghost" }, icon("history", ""), el("span", { textContent: tr("Show the records") }));
  const form = el("form", { className: "ai-form" }, field(tr("Session ID"), id, null), el("div", { className: "btns" }, go), said);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const name = id.value.trim();
    if (name) pressed(go, () => showRecords(name, said));
  });
  return card(tr("Look up a session"), form,
    el("p", { className: "cap mt8", textContent: tr("To see a session's access, enter its ID. Listing every session isn't built yet.") }));
}

/** @type {import("./provider.js").Section} */
export const egressSection = {
  id: "internet",
  label: tr("Internet access"),
  async load(box, ctx) {
    const ia = ctx.offers.internetAccess;
    const state = ctx.offers.offers.find((o) => o.offer === "internet-access");
    const failed = state && state.state === "failed" ? state : null;
    // Sessions run on Linux and macOS; the proxy, for programs elsewhere,
    // runs on every system.
    const notHere = sandboxesHere(ctx.offers.machine.os)
      ? null
      : card(tr("Sessions' internet access"), el("p", { className: "small", textContent: SANDBOXES_LINUX_ONLY }));
    if (!ia) {
      // Credentials and records need the proxy; while it is off, say so
      // and nothing else.
      box.replaceChildren(failed
        ? card(tr("Internet access"), errorRow(null, tr`The internet access offer failed: ${failed.reason}`))
        : card(tr("Internet access"), el("p", { className: "small", textContent: tr("Internet access is off, so sessions on this computer reach no host.") }),
          el("p", { className: "cap mt8", textContent: tr("To turn it on, use its switch under Machine.") })), ...(notHere ? [notHere] : []));
      return;
    }
    const where = el("p", { className: "small", textContent: tr`The egress proxy listens on ${ia.listen}.` });
    const picks = el("div", { className: "ai-field" });
    const [sessions, routes] = await Promise.all([sessionsCard(ctx), routesCard(ia.listen, picks)]);
    box.replaceChildren(where, ...(notHere ? [notHere] : []), ...(sessions ? [sessions] : []), ...issueForm(picks), ...(routes ? [routes] : []), lookUp());
  },
};
