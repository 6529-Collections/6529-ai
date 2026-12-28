// @ts-check
// Words for the Linux guest that sessions boot on a Mac, on Windows, and
// with Firecracker on Linux: what the Provider screen says before it
// downloads, the guest's row under Offers, and when a failed session offer
// gets a Try again. No DOM, so Node tests it.

import { tr } from "./language.js";
import { formatBytes, offerNoun, sentence } from "./format.js";

/**
 * @typedef {import("./api-types").GuestView} GuestView
 * @typedef {import("./api-types").Offer} Offer
 * @typedef {import("./api-types").OfferStatus} OfferStatus
 */

/**
 * Whether turning `offer` on asks first: a session offer, on a computer
 * whose sessions boot the guest, which isn't on disk, and whose download
 * the person hasn't agreed to. Once they have, a later guest downloads
 * without asking.
 * @param {Offer} offer
 * @param {GuestView | null} guest
 */
export function guestAsksFirst(offer, guest) {
  return (offer === "vm" || offer === "hosting") && !!guest && guest.state !== "ready" && !guest.accepted;
}

/**
 * Where the guest's source and licenses are: its folder through the first
 * gateway, or by CID with none.
 * @param {GuestView} guest
 */
export function guestSourceLink(guest) {
  const href = guest.folderUrl || `ipfs://${guest.folderCid}/`;
  return { href, text: href };
}

/**
 * What the screen says before the guest downloads, and its two buttons:
 * the download first, keeping `offer` off second.
 * @param {Offer} offer
 * @param {GuestView} guest
 */
export function guestAsk(offer, guest) {
  return {
    question: tr("Download the Linux guest?"),
    words: tr`Sessions boot a Linux guest, which 6529 publishes apart from the app: ${formatBytes(guest.archiveBytes)} to download, ${formatBytes(guest.unpackedBytes)} on disk.`,
    license: tr("Linux and most of the programs in it are under the GPL. Its source and licenses are here:"),
    how: tr("6529 AI fetches it by its IPFS CID, through Kubo when IPFS is on and through an IPFS gateway otherwise. It keeps it only if its SHA-256 matches the one this app was built with."),
    go: tr("Download and turn on"),
    keep: tr`Keep ${offerNoun(offer)} off`,
  };
}

/**
 * The guest's row under Offers: the word beside it, its tone, and one
 * sentence.
 * @param {GuestView} guest
 * @returns {{ tone: "ok" | "wait" | "bad" | "off", word: string, words: string }}
 */
export function guestRow(guest) {
  switch (guest.state) {
    case "ready":
      return { tone: "ok", word: tr("Ready"), words: tr`Linux ${guest.linux} and Debian 13, ${formatBytes(guest.unpackedBytes)} on disk.` };
    case "fetching": {
      const via = guest.via === "kubo" ? tr(" through Kubo") : guest.via === "gateway" ? tr(" through a gateway") : "";
      return { tone: "wait", word: tr("Downloading"), words: tr`${formatBytes(guest.doneBytes)} of ${formatBytes(guest.archiveBytes)}${via}.` };
    }
    case "unpacking":
      return { tone: "wait", word: tr("Unpacking"), words: tr("Checking its files and unpacking them.") };
    case "failed":
      return { tone: "bad", word: tr("Failed"), words: sentence(guest.reason || tr("Its download failed")) };
    default:
      return { tone: "off", word: tr("Not downloaded"), words: tr`${formatBytes(guest.archiveBytes)} to download the first time sessions start.` };
  }
}

/**
 * Whether a session offer failed because its guest didn't download, so its
 * row offers Try again, which turns it on again and downloads once more.
 * @param {OfferStatus} status
 * @param {GuestView | null} guest
 */
export function guestRetry(status, guest) {
  return (status.offer === "vm" || status.offer === "hosting") && status.state === "failed" && !!guest && guest.state === "failed";
}
