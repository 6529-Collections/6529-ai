# 6529 AI 0.1.0-rc.12

If you run `0.1.0-rc.11`, update now. Releases before `0.1.0-rc.12`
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

## Export a chain transaction

To save a draft for a wallet on another page, run
`6529-ai-cli chain export provider --account ADDRESS --out FILE`.
For a serving grant, replace `provider` with `grant`. To register a
model, replace `provider` with `model` and add `--model NAME`.
Your wallet still has to sign the transaction. The grant file says
when the grant expires.

If a current serving grant file lacks its network, setup now tells you
the file is damaged and asks you to move it out of the account folder.

## Model downloads and IPFS

If you change your territory during a download and the model's license
rules out sharing there, Kubo can finish the current file. The next
file or retry uses a gateway if you configured one. Without a gateway,
the download stops and the status tells you why.

Each time Kubo starts, 6529 AI removes pins missing from its saved
list and asks Kubo to collect unused blocks. This finishes cleanup
interrupted by a stop.
