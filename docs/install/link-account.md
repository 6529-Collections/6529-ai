# Link this computer to your 6529 account

A provider of 6529 AI is the holder of a 6529 account. Each computer that
serves has its own serving key, and your account's wallet names the keys
that serve for it by signing one message, the **authorization**.

In `0.1.0-rc.9.1`, a fix of the ninth release candidate, the page leaves the
network out: its configs set `show_in_page = false` under `[network]`,
and everything runs on your own computer. Linking an account needs a
config that sets it to `true`.

- It is a signed message (EIP-712 typed data), **not a transaction**: it
  costs nothing and puts nothing on chain. See [what your wallet
  shows](#what-your-wallet-shows) below: the name "6529 AI", the sentence
  "These keys may serve 6529 AI offers for this account and nothing else.
  They cannot move NFTs or funds.", and your computers' keys. It names no
  chain.
- The latest authorization is the one that counts, so each one lists
  **every** key you want to serve.
- Up to 64 keys per account, one per computer.
- **The network carries it while this computer serves.** The service
  keeps the signed authorization on this computer, in `account/` in its
  data folder. While this computer serves on the 6529 AI network, chosen
  as **Use them, and serve to others** on Provider, Start, its provider
  document carries it to every peer, and each one checks it. With the
  network off, or used without serving, nothing reads it.
- Only sign an authorization your own computer's page drafted. 6529 never
  starts a DM with you or asks for a seed phrase. It never sends you an
  authorization to sign.

## What you need

- 6529 AI running on this computer.
- A browser wallet on this computer: MetaMask, Rabby, Coinbase Wallet,
  Frame or another, or a hardware wallet such as a Ledger or a Trezor
  connected through one of them.
- The wallet whose 6529 account this computer serves.

## Sign in to the page

The page's Provider and Keys screens need a sign-in. In a terminal on
this computer, run:

```bash
6529-ai-cli open
```

Give `--data DIR` too when the config sets `data_dir`. The command
prints a one-time link and opens it in your default browser, signed in:

```text
http://127.0.0.1:8137/login?token=<64 hex digits>
The page is at http://127.0.0.1:8137. This one-time link works once, within 24 hours.
Opened it in your browser, signed in.
```

`6529-ai-cli open --print` prints the link without opening a browser, so
you can open it in the browser that has your wallet. At each start the
service also writes a link to `run/login-url` in its data folder.

A link works once, within 24 hours. Used again or too late, it signs no
browser in, and the page says so. The sign-in lasts 7 days from its last use, or
until you sign out, and outlasts a restart. The top bar then says **Signed in**.

The page never sees the owner token. It keeps no token of its own: the
browser keeps the session's cookie, which no script on the page can read.

## On the page

Open **Keys**. Its side column shows your 6529 account, this computer's
serving key, and the account's other keys. Provider, Start has the same
**Link this computer** in its **Your 6529 account** card, with the steps
and the sentence your wallet shows; it opens Keys at the first step.

### Link this computer

The first time the account section is read, the service makes this
computer's serving key and keeps it in `keys/serving.key` in its data
folder.

1. Press **Link this computer**.
2. Press your wallet's name under **Your wallet**. The wallet asks to
   connect; allow it.
3. The page asks the service to draft the authorization, then checks the
   draft itself: the domain, the type, the sentence, the account and the
   keys. A draft that fails any check never reaches the wallet, and the
   page says "This request doesn't look like a 6529 AI authorization".
4. Read **Two things to check**: the key codes the wallet must show, in
   that order, and that the request comes from `127.0.0.1`.
5. Press **Open MetaMask to sign**, or the same button with your
   wallet's name. Check what the wallet shows
   ([below](#what-your-wallet-shows)), and sign.

The service recovers the signer's address from the signature, and keeps
the authorization only when that address is the account's. The page then
says "This computer's key is linked." A signature from any other
wallet is refused: "the signature is by 0x..., not by 0x...".

If your wallet can't reach the browser, open **A hardware wallet or a
signing tool** on the signing step. **Save the message** saves the typed
data as `authorization.json`. Sign it with a tool such as Foundry's
`cast wallet sign --data --from-file authorization.json`, paste the
signature, and press **Send the signature**.

Signing on your phone is not built. It needs a page at
`6529.io/ai/authorize`, which doesn't exist yet.

### Add a computer

On the new computer, run 6529 AI, sign in, and open Keys. Open **Linked on
another computer?**, paste the account's wallet address, and press **Show
this computer's join code**. The join code is one line: the new
computer's public key, a proof that it holds that key for this account,
and the address. None of it can sign anything.

On a computer whose key the account's authorization lists:

1. Press **Add a computer** and paste the join code.
2. Connect the wallet that signed the authorization in force. Another
   wallet can't keep its keys, since each key's proof is made for one
   account.
3. Check the key codes and sign. The new authorization lists every key
   before it, and the new computer's.

A join code is for one network, so make it with both computers on the
same network. The new computer learns of the authorization only from the
network: it lists the computer that signed it in `[network] providers`
and fetches that computer's provider document, once it serves. Then the
new computer serves too. Its page still
says "Not linked yet", since its own `account/` holds no authorization.

### Stop a lost computer's key

Press **Stop a lost computer's key**, choose its key, connect the
account's wallet, and sign. The new authorization lists every key but
that one.

### Stop every key

Press **Stop every key**, connect the account's wallet, and sign. The
new authorization lists no keys. Linking this computer again later takes
a new signature.

## What your wallet shows

The request is EIP-712 typed data (`eth_signTypedData_v4`). Before you
sign, check it:

| Field | What it must say |
| --- | --- |
| Where it comes from | `127.0.0.1` and the page's port: your own computer. Any other site: reject it |
| Name, version, salt | `6529 AI`, `1`, and `0x01f526c73688025024ae60ff78aaf44cb0b2a5e53dac8176aff293f02c3f3004` |
| Type | `ServingGrant` |
| `purpose` | These keys may serve 6529 AI offers for this account and nothing else. They cannot move NFTs or funds. |
| `account` | Your wallet's address: the one signing |
| `networkId` | The ID of the 6529 AI network this computer uses, made from the name in `[network]`. The authorization counts on that network only |
| `authVersion` | One above the last authorization this computer signed for your wallet |
| `keys` | Each key's `pubkey`, 64 hex digits. The last 8 must match the key codes the page shows. An empty list stops every key |

The salt is `registryDomain("6529-ai")`, the hash the validator uses for
its own network family, made from the name `6529-ai`. It ties the
authorization to 6529 AI, so it is never a validator grant. The domain has
no chain ID and no contract, so the authorization is valid on no chain
and can never be replayed as a transaction.

The authorization names one 6529 AI network in `networkId`, and counts
on no other, so a computer moved to another network needs a new
signature. That network isn't your wallet's chain. Some wallets show the
chain they happen to be connected to; the authorization does not depend
on it, and there is no need to switch. Some hardware wallets show
only a hash: it must equal the code the signing tool's fold on the page
shows, which starts and ends with the digits it names.

Never sign an authorization that names a key you did not make, or that
someone sent you.

## What is built and what isn't

These run on Windows Server 2025: sign-in by one-time link, the serving
key, drafting, the page's checks, signing, the service's check of the
signer, and keeping the authorization. The browser had a stand-in wallet,
whose signatures came from a test key. The tests sign with
fixed test keys, never a real wallet. Nobody has signed with a real
wallet yet.

Not built:

- **Publishing beyond the network.** The signed authorization stays in
  `account/`, and the network without the chain carries it only in
  provider documents. "Stop every key" lists no key, so no document can
  carry it. `GET /ai/v1/account/authorization` returns it whole, with each
  key's proof, for the chain once it carries authorizations.
- **Signing on a phone,** which needs `6529.io/ai/authorize`.
- **A signing tool with no browser wallet.** The signing tool's fold
  appears once a browser wallet has connected and given the account's
  address, so a browser with no wallet never reaches it.
- **Checking the account.** Nothing checks that the wallet holds TDH or
  is in a consolidated account, or sees the account's other wallets.
- **Drafting past another computer's authorization.** The Keys screen
  and the next draft read only the authorizations signed on this
  computer. A later one signed on another computer of the account
  reaches this one in that computer's provider document, and this
  computer serves under it. Its next draft can still use an
  `authVersion` that is already taken.
- **The key in the operating system's keystore.** `keys/serving.key` is a
  plain file, readable by its owner only on Linux and macOS. On Windows it
  takes the data folder's permissions.
