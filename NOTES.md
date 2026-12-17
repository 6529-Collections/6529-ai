# 6529 AI 0.1.0-rc.12

If you run `0.1.0-rc.11`, update now. Support for `0.1.0-rc.11` ends
seven days after this release. If you still run it, it won't stop
when support ends.

Releases before `0.1.0-rc.12`
accept a release list with only one signature. From `0.1.0-rc.12` on,
6529 AI requires both the ECDSA signature and a post-quantum signature
(ML-DSA-87).

**If the update to `0.1.0-rc.12` fails, 6529 AI can't go back to
`0.1.0-rc.11` by itself.** Install the newest release from
[6529.io/ai](https://6529.io/ai).

Where automatic updates are available, 6529 AI downloads the update
and installs it when idle. To turn them off, open Settings and switch
off **Install updates automatically**. If automatic updates are off or
unavailable, install the update from [6529.io/ai](https://6529.io/ai).

6529 AI refuses a release list dated more than five minutes ahead of
this computer's clock. It also refuses a different list with the same
sequence number.

## Chat grants

With `POST /ai/v1/chat-grants`, you can give an agent a `6529task_`
key for one exact local chat request. You choose the model, messages
and reply limit. You also set how many times the agent can send that
request and when the key expires.

## Requests after a restart

When you reconnect to a provider, 6529 AI starts a fresh tab for
free requests. This lets you ask again after the provider restarts.
It still checks receipts for earlier requests.

## Paid requests

If a provider can't save a payment voucher, wait and try again later.
You don't need to make another deposit. Your balance stays the same.
The provider can finish work your credit already covers. It retries
the save and takes no more paid requests or vouchers until it succeeds.

If you run a provider, use a data folder for paid requests. If the
service can't read `chain/channels.json` at startup, it leaves the file
alone. Repair the file and restart the service. Free requests can
continue while paid requests are on hold.

## Model downloads and storage

If you change your territory while a model downloads, the current
file can finish. If the license now rules out pinning, the service
uses a gateway for the remaining files and retries. Without a gateway,
the download stops.

When IPFS starts, 6529 AI checks its own Kubo store against the saved
list of pins. It removes leftover pins, keeps pins other tasks are changing and asks
Kubo to reclaim space. A restart can finish a cleanup that stopped
partway through.

If the store holds content and `db/pins.json` is missing or damaged,
restore the file from a backup before starting IPFS. Set the data
folder to its own path. A link to another store won't work.
