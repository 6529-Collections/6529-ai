// @ts-check
// Words for the Provider screen's IPFS section: what turning IPFS on does
// and exposes, said before it happens, how Kubo stands, each model's place
// in IPFS, and the settings' request bodies. No DOM, so Node tests it.

import { tr } from "./language.js";
import { formatBytes, formatUtc } from "./format.js";

/**
 * @typedef {import("./api-types").IpfsView} IpfsView
 * @typedef {import("./api-types").IpfsModel} IpfsModel
 * @typedef {import("./api-types").IpfsSettingsBody} IpfsSettingsBody
 * @typedef {import("./api-types").MachineProfile} MachineProfile
 */

/**
 * "10 GB", from a limit in GB as the config and the page set it.
 * @param {number} gb
 */
function gbWords(gb) {
  return tr`${gb} GB`;
}

/**
 * What turning IPFS on does for this computer.
 * @param {{ announce: boolean, storageGb: number }} s
 * @returns {string[]}
 */
export function ipfsDoes(s) {
  const keep = tr`Keeps the models you download in IPFS, up to ${gbWords(s.storageGb)}`;
  return [
    s.announce ? tr`${keep}, and shares them with other computers that fetch the same models.` : tr`${keep}. Other computers find them here only over a connection they already have.`,
    tr("Fetches your next models from IPFS peers first, such as other computers that share them. The HTTPS gateways serve a model only when no peer sends its first block within 30 seconds."),
    tr("Models you downloaded before go into IPFS too, one at a time. A model that doesn't fit under the limit stays out, and this section says so."),
  ];
}

/**
 * What turning IPFS on exposes, said before it happens: one sentence or two
 * per fact, and the limit of each.
 * @param {{ announce: boolean, port: number }} s
 * @returns {string[]}
 */
export function ipfsExposes(s) {
  const out = [
    tr("Kubo, the IPFS program 6529 AI runs, joins the public IPFS network. Every peer it connects to sees this computer's IP address, and which files it asks for."),
    s.announce
      ? tr("It announces this computer's IP address in the public IPFS DHT as a holder of each file it keeps. Anyone can look that up, and each announcement lasts up to 48 hours after IPFS is off.")
      : tr("It announces nothing, so the DHT doesn't list this computer. A peer connected to it can still ask for any file it keeps."),
    tr`It takes connections on port ${s.port}, TCP and UDP, on every address of this computer. It doesn't open a port on your router.`,
    tr("It sends each file it keeps to any peer that asks, with no limit on bandwidth beyond your connection's."),
    tr("Its traffic never goes through Tor, even when the 6529 AI network does."),
  ];
  if (s.announce) {
    out.splice(3, 0, tr("Behind a home router, it keeps a reservation on a public IPFS relay, so a peer can reach it there and then try a direct connection through the router."));
  }
  return out;
}

/**
 * What this computer's firewall does when Kubo takes connections.
 * @param {MachineProfile["os"]} os
 */
export function ipfsFirewall(os) {
  if (os === "windows") return tr("The installer let Kubo, kubo\\ipfs.exe, through Windows Defender Firewall, so Windows doesn't ask. Uninstalling removes that rule.");
  if (os === "macos") return tr("With the macOS firewall on, macOS lets the signed Kubo take connections. If you turned off its automatic allowing of signed software, macOS asks whether ipfs may accept incoming connections.");
  if (os === "linux") return tr("A firewall such as ufw, when you turned one on, refuses peers until you allow the port.");
  return tr("Your firewall decides whether peers reach the port.");
}

/**
 * The confirmation the Machine section's IPFS switch shows before it turns
 * IPFS on.
 * @param {{ announce: boolean, storageGb: number, port: number }} s
 */
export function ipfsOnWarning(s) {
  const share = s.announce ? tr(" and announces this computer's address as their holder") : "";
  return tr`Kubo joins the public IPFS network and takes connections on port ${s.port}. It keeps your models in IPFS, up to ${gbWords(s.storageGb)},${share}. The IPFS section says more.`;
}

/**
 * How IPFS stands, in a sentence or two.
 * @param {IpfsView} v
 */
export function ipfsStateWords(v) {
  if (v.state === "off") return tr("Off. Kubo doesn't run, and this computer shares nothing over IPFS.");
  if (v.state === "starting") return tr("Starting. Kubo opens its repository and connects to the IPFS network.");
  if (v.state === "stopping") return tr("Stopping.");
  if (v.state === "failed") return tr`Failed: ${v.reason}`;
  const k = v.kubo;
  const peers = k ? tr`Kubo ${k.version} is connected to ${k.peers} ${k.peers === 1 ? tr("peer") : tr("peers")}` : tr("Kubo runs");
  return v.announce
    ? tr`On. ${peers}, and announces this computer as a holder of the models below.`
    : tr`On. ${peers}. It announces nothing.`;
}

/**
 * What Kubo sent and received since it started.
 * @param {NonNullable<IpfsView["kubo"]>} k
 */
export function ipfsTraffic(k) {
  return tr`Sent ${formatBytes(k.bytesSent)} of files to peers since Kubo started, and ${formatBytes(k.totalOut)} in all, the DHT's traffic included. Received ${formatBytes(k.bytesReceived)} of files.`;
}

/**
 * One model's place in IPFS: a mark's tone and word, and a sentence.
 * @param {IpfsModel} m
 * @returns {{ tone: "ok" | "wait" | "off" | "bad", word: string, words: string }}
 */
export function ipfsModelWords(m) {
  if (!m.shared) {
    return { tone: "off", word: tr("Not shared"), words: m.files ? tr`${formatBytes(m.bytes)} still pinned; the pins go when IPFS next starts.` : tr("Taken out of IPFS. Its files stay on this computer, and it is still served here.") };
  }
  if (m.adding) return { tone: "wait", word: tr("Adding"), words: tr("Kubo reads its files from disk and pins them.") };
  if (m.note) return { tone: "bad", word: tr("Kept out"), words: sentenceOf(m.note) };
  const files = `${m.files} ${m.files === 1 ? tr("file") : tr("files")}`;
  return { tone: "ok", word: tr("Shared"), words: tr`${files}, ${formatBytes(m.bytes)}, since ${formatUtc(m.sinceUnix * 1000)}.` };
}

/**
 * @param {string} text
 */
function sentenceOf(text) {
  const t = text.trim();
  const c = t.charAt(0).toUpperCase() + t.slice(1);
  return /[.!?]$/.test(c) ? c : `${c}.`;
}

/**
 * The storage limit typed into the box, as `POST /ai/v1/ipfs/settings`
 * takes it. Throws an Error that says what to fix.
 * @param {string} text GB, such as "25" or "2.5".
 * @returns {IpfsSettingsBody}
 */
export function storageBody(text) {
  const t = String(text).trim().replace(/\s*GB$/i, "");
  const gb = Number(t);
  if (!t || !Number.isFinite(gb) || gb <= 0) throw new Error(tr("The storage limit is a number of GB above 0, such as 25."));
  if (gb > 1e6) throw new Error(tr("The storage limit is at most 1,000,000 GB."));
  return { storageGb: gb };
}

/**
 * The room the pins take and leave, in a sentence.
 * @param {IpfsView} v
 */
export function ipfsRoom(v) {
  return tr`The pins take ${formatBytes(v.storedBytes)} of ${gbWords(v.storageGb)}. ${formatBytes(v.freeBytes)} is left.`;
}
