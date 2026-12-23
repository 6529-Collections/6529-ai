# Updates: the signed release list and automatic updates

6529 publishes one list of every 6529 AI release, with the size and
SHA-256 of each file, and signs it. The service reads the list and tells
you when a newer release is out. With automatic updates on, the default,
the service downloads the newer release by itself, and a separate
program, the updater, installs it while 6529 AI is idle: answering no
request and loading no model. When a new release doesn't answer within
its watch, the updater tries to restore the previous release if it still
meets the update rules (section 8.5). Only a release in a
list signed with 6529's key installs, and from `0.1.0-rc.12` on the list
must also carry 6529's post-quantum co-signature (section 3.5).

The list, its signature and the rules are the 6529 validator's (its
`docs/releases-feed.md`, sections 2 to 4 and 10), in 6529 AI's own domain
and with 6529 AI's own key. The words on the page are the 6529 release
standard's states U1 to U15. Section 11 lists each place where 6529 AI
differs from the validator, and why.

6529 AI's release-list key was made on 21 November 2026, on 6529's
approval, and its public half is in the code (`ai_releases::RELEASE_KEYS`)
from `0.1.0-rc.3` on. The end-to-end tests used builds made with the Cargo
feature `test-feed`, which trust a test key instead (section 3.1).

The code:

| Crate or file | What it holds |
| --- | --- |
| `crates/ai-releases` | The list's format and rules, both signature checks, the envelope, the order of versions, what a list says to a build, the records the service and the updater pass each other, and the words of each state and result |
| `crates/ai-service/src/update/` | The service's side: the check, the held list, the automatic download, Update now and the safe gap |
| `crates/ai-api/src/update.rs` | The routes the page, the command line and the updater read |
| `crates/ai-cli/src/update.rs` | `6529-ai-cli update check`, `update auto`, `update now` |
| `crates/ai-cli/src/updater/` | The updater, `6529-ai-cli update install-ready`, and its part for each system |
| `crates/ai-web/static/update.js`, `update-view.js` | The page's Update and Settings screens, the indicator, the banner and the result strip |
| `deploy/release/release.py` | `feed`, `withdraw`, `sign-feed`, `verify-feed`, `feed-bundle`, `publish` and `served` |

## 1. Where it is

| File | Address |
| --- | --- |
| The list | `https://6529.io/ai/releases.json` |
| Its signature | `https://6529.io/ai/releases.json.sig` |
| A release's files | `https://6529.io/ai/download/VERSION/FILE` |
| The releases, for people | `https://6529.io/ai` |

Both files are public. The site and its TLS certificate are not trusted
for what the list says: only the signature is (section 3). A copy of both
files from anywhere is as good as one from 6529.io, and a forged or
changed copy fails the check.

`[update] url` in the config points the service elsewhere. It must be an
`https://` address, and the signature must still be 6529's. A release's
files are fetched from beside the list: the folder of `[update] url`,
then `download/VERSION/FILE`.

The releases bucket holds the list and its signature as one object,
`feed/releases.bundle.json`: exactly `{"version":1,"list":"<base64>",
"signature":"<base64>"}`, each part the exact bytes of the file in
standard padded base64. So a publish never lands between two reads. The
site answers both files with the header `X-Release-List-Pair`: the first
32 hex digits of SHA-256 of the list's length in decimal, a line break,
the list and the signature. Two answers with the same header come from
one publish (section 4.1). A release's files are at
`releases/VERSION/FILE` in the same bucket.

## 2. The list

`releases.json` is one JSON object, the validator's format 1. Releases
are listed newest first.

```json
{
  "format": 1,
  "sequence": 1795430400,
  "published": "2026-11-23T12:00:00Z",
  "download_page": "https://6529.io/ai",
  "min_supported": "0.1.0-rc.3",
  "deadline": "2026-12-15T00:00:00Z",
  "deadline_reason": "Releases before 0.1.0-rc.3 have no automatic updates.",
  "unsafe_versions": [{ "version": "0.1.0-rc.1", "reason": "Its page can be read by other programs." }],
  "releases": [
    {
      "version": "0.1.0-rc.4",
      "channel": "test",
      "severity": "urgent",
      "reason": "Fixes a crash when a model is removed while it answers.",
      "date": "2026-11-23",
      "commit": "<40 hex digits>",
      "software_id": "0x<64 hex digits>",
      "notes": "What changed, in a few plain sentences.",
      "notes_url": "https://6529.io/ai/releases#0.1.0-rc.4",
      "files": [
        { "name": "6529-ai-0.1.0-rc.4-windows-x64-setup.exe", "size": 91000000, "sha256": "<64 hex digits>" }
      ]
    }
  ]
}
```

(Shown indented here; section 2.6 gives the bytes that are signed.)

### 2.1 Fields

| Field | Required | Meaning |
| --- | --- | --- |
| `format` | yes | 1. A list of another format is refused whole |
| `sequence` | yes | Grows with every list 6529 signs: the signing time in Unix seconds, or one more than the previous list's when that is larger. The service never takes a lower one than it holds (section 4.3) |
| `published` | yes | When the list was signed, `YYYY-MM-DDTHH:MM:SSZ` |
| `download_page` | no | Where people download releases (`https://`); default `https://6529.io/ai` |
| `min_supported` | no | The oldest version still supported |
| `deadline` | with `min_supported` | When versions below `min_supported` stop being supported, `YYYY-MM-DDTHH:MM:SSZ` |
| `deadline_reason` | no | Why, in one line |
| `unsafe_versions` | no | `[{version, reason}]`: versions that must not be run (section 2.5) |
| `releases` | yes | Newest first |

Each release:

| Field | Required | Meaning |
| --- | --- | --- |
| `version` | yes | `0.1.0-rc.3`, `0.1.1` (section 2.2) |
| `channel` | yes | `test`, `stable`, or another word of lowercase letters (section 2.4) |
| `severity` | no | `normal` (default) or `urgent`. A word the service doesn't know reads as urgent, so a later, stronger word is never played down |
| `reason` | no | Why it is urgent, one line of at most 300 characters |
| `date` | yes | `YYYY-MM-DD` |
| `commit` | yes | The full commit it was built from |
| `software_id` | yes | keccak-256 of the release's `manifest.json`, `0x` and 64 hex digits |
| `notes` | yes | What changed, plain text, at most 1,000 characters, line breaks allowed: the summary |
| `notes_url` | no | The full notes on the site (`https://`) |
| `files` | yes | `[{name, size, sha256}]`: the packages, `manifest.json`, `SHA256SUMS` and `NOTES.md` |

The validator's `checkpoints` and `beacon_checkpoint` are never written
for 6529 AI, and a 6529 AI build ignores them. Unknown fields are
ignored, so a later list can add some and still be read by older
releases. Every rule here is checked (`ai_releases::Feed::check`, and
the same in `release.py`): no control characters in text but line breaks
in notes, lowercase hex, `https://` links, file names without folders, no
version or software ID twice, newest first. A list that breaks one is
refused whole.

### 2.2 Versions

`MAJOR.MINOR.PATCH`, optionally `-` and a pre-release, ordered as Semantic
Versioning 2.0.0 orders them:

```text
0.1.0-rc.2 < 0.1.0-rc.3 < 0.1.0-rc.3.1 < 0.1.0-rc.4 < 0.1.0-rc.10 < 0.1.0 < 0.1.1
```

A release candidate is below the release it leads to; numeric parts
compare as numbers. Build metadata (`+...`) is not used.

### 2.3 Which build am I

Each 6529 AI release is compiled with its own version (`6529-ai
--version` prints it), so a build finds itself in the list by that
version. A build the list doesn't name, such as a development build,
goes by its version too.

`software_id` is written because the format requires it. It ties the
entry to the release's `manifest.json`, which lists every package with
its SHA-256. No 6529 AI program reads it.

### 2.4 Channels

A release candidate follows `test` and a release follows `stable`, by its
version. A build hears of releases on its own channel and on `stable`. A
release on a channel the build doesn't follow is never offered to it.
`[update] channel` in the config replaces the build's channel. The
end-to-end tests set `channel = "endtoend"`, so the test releases they
list on `endtoend` reach the test computers alone. Format 1 allows lowercase
letters only in a channel's name.

### 2.5 Severity, deadlines, unsafe versions

- `urgent`: the update is urgent (state U5). An urgent release anywhere
  above a build makes its update urgent, even when a normal release
  followed it. It downloads within 30 minutes and installs at the first
  moment with nothing in flight (section 7.3).
- `min_supported` and `deadline`: a build below `min_supported` is told to
  move before `deadline`, with the date and time in UTC. From 11 days
  before it, and after it, the state is red. Automatic updates install no
  release below `min_supported`, and never go back to one.
- `unsafe_versions`: a build that runs one shows U12 on every screen, with
  the list's reason and one step. The service keeps running. Automatic
  updates never install an unsafe version or go back to one, and an
  unsafe running version cuts the updater's probation short (section 8.5).

### 2.6 The bytes that are signed

The producer writes the list as compact JSON: no whitespace between
tokens, object keys in the order of section 2.1, strings escaped only
where JSON requires it, and one final line break.
`ai_releases::Feed::canonical` writes them, and `canonical` in
`release.py` writes the same bytes, which a test checks. The service
verifies the bytes it received, as received, and never encodes them again. The list holds at
most 56 KiB; when it would grow past that, `release.py` leaves out the
oldest test releases first.

### 2.7 This computer's file

The service and the updater pick the one file of a release that this
install updates from, by its name:

| Install | The file |
| --- | --- |
| Windows, installed in `C:\Program Files\6529 AI` | `6529-ai-VERSION-windows-x64-setup.exe` |
| The Mac app | `6529-ai-VERSION-macos-arm64.dmg` |
| Linux `.deb`, package `6529-ai`, x86_64 | `6529-ai_VERSION_amd64.deb` |
| Linux `.deb`, package `6529-ai-cuda`, x86_64 | `6529-ai-cuda_VERSION_amd64.deb` |
| Linux `.deb`, package `6529-ai`, arm64 | `6529-ai_VERSION_arm64.deb` |
| Linux `.deb`, package `6529-ai-cuda`, arm64 | `6529-ai-cuda_VERSION_arm64.deb` |

The service and the updater know a `.deb` install by dpkg's record of
the package: `/var/lib/dpkg/info/6529-ai.list` or `6529-ai-cuda.list`,
or with `:ARCH` before `.list` on a system with more than one
architecture. They know its architecture by their own program's. Each
takes its own package's file of its own architecture and no other, and the
updater installs a `.deb` only when its Package and Architecture fields
are this install's. Anything else
updates by hand and shows no switch: a `.tar.gz` unpacked with
`install.sh`, a development build, a Windows install in another folder.
So does a release whose list names no file of the kind.

### 2.8 Full notes

A release's full notes are a file of the release, `NOTES.md`, listed in
`files` with its size and SHA-256. The file is at most 65,536 bytes of
UTF-8, in the validator's plain subset of Markdown. It has no control
character but a line break or a tab, no U+2028 or U+2029, no byte-order
mark and no direction control (`ai_releases::notes::check`). The service
fetches the notes of the releases offered, newest first, 8 a round, after each check
that holds a list, and keeps a file only when its size and SHA-256 are
the list's. The page draws notes as text, never as HTML.

## 3. The signature

### 3.1 The key

The release-list key is an ECDSA key on secp256k1 in AWS KMS, kind
`ECC_SECG_P256K1`, usage `SIGN_VERIFY`, in 6529's release-signing
account. Only one role can sign with it (deploy/release/README.md,
Signing). Its public half and
Ethereum-style address go in
[deploy/release/release-key.pub](../deploy/release/release-key.pub) and
in every release (`ai_releases::RELEASE_KEYS`), and no other key is
trusted. A successor key goes into `ai_releases::TRUSTED_KEYS` beside it
in a release, and lists are signed with the successor only once every
supported release trusts it. The `key` field of each signature names the
key by its address, so a build picks the right one. The key's address is
`0xe8FA289405f8Bd4227aec6256cCD412aE9d0a37B`.

The Ed25519 key that signed the `SHA256SUMS.sig` of `0.1.0-rc.1` and
`0.1.0-rc.2`, and the list in the format those releases' site read, is
another key in AWS KMS, and its public half is
[deploy/release/release-key-ed25519.pub](../deploy/release/release-key-ed25519.pub).
From `0.1.0-rc.3` on, `SHA256SUMS` is published unsigned; the signed list
carries each file's SHA-256.

A build made with the Cargo feature `test-feed` trusts a test key for the
end-to-end tests, whose secret is kept outside the repository.
`6529-ai --version` says so on a second line, and the service logs it at
start. No release is such a build: `release.py info` finds the line in a
test-feed build's programs, and `release.py manifest` refuses its
packages.

### 3.2 What is signed

```text
digest = SHA-256( "6529 AI releases v1" || 0x00 || releases.json )
```

The domain string is ASCII; the zero byte ends it, and JSON never holds
one. No other 6529 signature uses this domain, so nothing else 6529 signs
passes for a 6529 AI release list. The validator's list is signed in its
own domain with its own key, so it fails 6529 AI's check twice over, and
the reverse: a test checks this on the validator's own published list.
KMS signs the digest: `Sign` with `SigningAlgorithm = ECDSA_SHA_256` and
`MessageType = DIGEST`.

### 3.3 `releases.json.sig`

```json
{"format":1,"algorithm":"ecdsa-secp256k1-sha256","key":"0x<40 hex digits>","signature":"0x<128 hex digits>"}
```

`signature` is `r || s`, 32 bytes each, with `s` in its low form (KMS
returns DER and either form of `s`; `release.py` converts it). The
service also accepts the high form.

### 3.4 The check

1. Both files within their sizes: 56 KiB and 1 KiB.
2. `releases.json.sig` parses, format 1, the algorithm above.
3. `key` is the address of a key built into this release; otherwise the
   list is refused ("signed by a key this release does not know").
4. The ECDSA signature verifies over the digest of section 3.2 with that
   key.
5. From `0.1.0-rc.12` on, the list's post-quantum co-signature verifies
   with a key built into this release (section 3.5).
6. Only then is `releases.json` parsed and checked against section 2.

`6529-ai-cli update check --feed releases.json` checks a list and its
`.sig` beside it with the keys built into the program, offline, and lists
its releases.

### 3.5 The post-quantum co-signature

6529 also signs each list with a second key, made for a time when the
ECDSA key above can be forged: ML-DSA-87 (FIPS 204), in AWS KMS.

| | |
| --- | --- |
| Where | AWS KMS, in 6529's release-signing account; alias `alias/6529-ai-releases-pq` |
| Kind | `ML_DSA_87`, `SIGN_VERIFY`, made 2026-12-06 |
| Who signs | One AWS role can call `Sign`, only with `ML_DSA_SHAKE_256`; the account's administrators can't. The private key can't leave KMS |
| Key id | `0x2b508766bdbe8baaf07b42aeb8e7cbad855ff5cc`: the first 20 bytes of keccak-256 of the public key |
| Public key | `crates/ai-releases/keys/releases-pq.ml-dsa-87.hex` (2,592 bytes, raw), built into each release (`ai_releases::pq::RELEASES_PQ_KEY`), and [deploy/release/release-key-pq.pub](../deploy/release/release-key-pq.pub) |

**Where it goes.** The co-signature travels inside `releases.json`, as its
last member:

```text
...,"pq_signatures":[{"algorithm":"ml-dsa-87","key":"0x<key id>","signature":"<base64>"}]}
```

`signature` is the 4,627-byte ML-DSA signature in padded base64. A list
holds at most 8 entries.

**What it covers.** The list without that member: the bytes before
`,"pq_signatures":` and the closing `}` with what follows it.

```text
message = "6529 AI releases v1" || 0x00 || the list without the member
```

It is pure ML-DSA with an empty context string. The ECDSA signature of
section 3.2 covers the whole list, the member included. KMS signs with
`MessageType = EXTERNAL_MU`, because a list is longer than the 4,096 bytes
KMS signs whole. `release.py sign-feed` computes `mu`, and KMS signs that:

```text
tr = SHAKE256(public key), 64 bytes
mu = SHAKE256(tr || 0x00 || 0x00 || message), 64 bytes
```

The result is the signature of the whole message. Before it puts the
member in the list, `sign-feed` checks that KMS holds the key in
`release-key-pq.pub` and checks the signature over the whole message with
OpenSSL 3.5 or later. Then it has the ECDSA key sign the list with the
member, as section 3.2 says.

**Older releases.** Every release from `0.1.0-rc.3` to `0.1.0-rc.10`
reads the list as before, because a list's fields it doesn't know are
ignored. The service and the updater keep and check its bytes unchanged.
`0.1.0-rc.11` checks the co-signature, logs what it found, and takes the
list either way.
`releases.json.sig`, the bundle of section 1, the envelope of section 4.3
and the sizes of section 3.4 don't change.

**From `0.1.0-rc.12` on, a release requires it.** `ai_releases::verify`
checks the co-signature right after the ECDSA signature, with the
post-quantum keys built into the release (`ai_releases::TRUSTED_PQ_KEYS`:
6529's key above). It takes the list only when an entry by such a key
verifies and no entry by such a key fails; entries by other keys or
algorithms are skipped. Every list goes through that one check: the
service's fetch, the list the service kept before a restart, the
updater's lists, and `6529-ai-cli update check --feed`. Any other list is
refused as a whole, like a list whose signature isn't 6529's (section
4.3), and the reason says what the check found:

| The list | The reason |
| --- | --- |
| Has no co-signature | "it carries no post-quantum co-signature, which this release requires" |
| Has an entry by a known key that doesn't verify | "its post-quantum co-signature by key 0x... does not verify" |
| Has no entry by a key the release knows | "its post-quantum co-signature is by a key this release does not know" |
| Has a member that can't be read | "its post-quantum co-signature cannot be read (why)" |

**What you see when it is missing.** A refused list changes nothing on
the computer: the service keeps the list it held, and nothing downloads
or installs from the refused one. The Update screen shows U3 in the quiet
look, for example "Couldn't check for updates. The release list at
https://6529.io/ai/releases.json: it carries no post-quantum co-signature,
which this release requires. 6529 AI keeps working." With a list held,
the screen goes on showing what that list says, with this line under it.
The service fetches again as after any failed check (section 4.1):
within 5 to 15 minutes, up to three times, then hourly. The updater acts on the list it kept, or, with none,
installs nothing and logs "waiting: no release list that verifies:" with
the reason. The service logs the list it holds once for each new list,
with the key that co-signed it.

**A list kept from before.** A list the service kept from before the
co-signature has the ECDSA signature alone. At start the service doesn't
hold it, and says so in an info line of its log. A kept list whose
co-signature fails or can't be read gets a warning line instead: the
file changed after it was kept. The Update screen says
"Not checked yet." until the first check, 15 to 75 seconds after the
start, brings a co-signed list. Until then the service has no floor of
its own. The updater keeps its own floor in its folder (section 8.1), so
an older list still installs nothing while that file reads.

**Co-signed lists come first.** A release that requires the
co-signature goes out only in a co-signed list, once co-signed lists are
already served. `sign-feed` with 6529's key always co-signs, and a real
`release.py publish` refuses a list without a co-signature that
verifies with 6529's key. The automatic way back depends on it. From
`0.1.0-rc.12` on, an updater that holds no list it can take installs
nothing, and an install or a restart it began waits. In a new release's
watch (section 8.5) it can't go back to the release before, because it
goes back by the list. Releases before `0.1.0-rc.12` take a list
without a co-signature. Such a list offering `0.1.0-rc.12` would install
it and leave each computer with no list it can use.

**The first enforcing release needs a separate way back.** For a list
offering `0.1.0-rc.12` or later, the release tool requires
`min_supported` of at least `0.1.0-rc.12` before signing or publishing.
That stops an older updater acting on this list from restoring a version
that accepts ECDSA alone. An older updater still trusts a different list
signed with ECDSA alone. Check the first enforcing installer independently
and keep a tested copy for manual repair. The first enforcing release
has no earlier enforcing version to restore.

**The command line.** `6529-ai-cli update check --feed` runs the same
check. It exits 0 only for a list the release takes, and prints "post-quantum
co-signature verified (key 0x...)" under the releases. Any other list
exits 1 with the reason, a list without a co-signature too. The release
procedure runs the new release's own command line on the signed list
before it goes out (deploy/release/README.md, Release checklist).

**Test-feed builds** trust 6529's post-quantum key and the end-to-end
tests' key: ML-DSA-87 from the public key-generation seed `[0x65; 32]`
(`ai_releases::pq::TEST_PQ_KEY`, key id
`0x1424d792f069405597873acf4f2970d2e8812501`), the key of the test
vectors. Anyone can sign with that key, so only a test-feed build, whose
ECDSA key is a test key too, trusts it. `release.py sign-feed
--secret-file` refuses to sign an end-to-end test list unless
`--pq-secret-file` co-signs it with that key.

The check is `ai_releases::pq::check`, with ML-DSA from aws-lc-rs.
`crates/ai-releases/vectors/pq-cosign.json` holds its test vectors: every
verdict, made with the test key and OpenSSL by `make_pq_vectors.py` beside
it. A unit test runs each vector, signed with a test ECDSA key, through
`ai_releases::verify`: every verdict but verified refuses the list for its
co-signature, and the real list that verifies is taken.

## 4. The check

### 4.1 Fetching

`[update] check`, on by default, and `[update] url`. The service fetches
the list and its signature:

- once, 15 to 75 seconds after it starts, so Tor can connect;
- then once an hour, at a random second of each hour;
- after a failure, again within 5 to 15 minutes, up to three times, then
  hourly.

The fetch goes through a Tor client of the service's own for updates,
with its state in `update/tor/` in the data folder, and fails closed
without it: never from this computer's address. With `[network]
transport = "direct"`, the default in gateway mode, it goes direct. The
User-Agent is a common browser's. A request has 60 seconds, and an answer
larger than the file's limit is refused.

When the two answers carry different `X-Release-List-Pair` headers, or
only one carries it, the list is being published. The service then keeps
the list it holds, reports no refusal, and fetches both again with
`Cache-Control: no-cache` and one fresh query string, at most twice. Then
the check ends as "couldn't check" until the next one.

### 4.2 The setting

`[update]` in the config:

| Key | Default | Meaning |
| --- | --- | --- |
| `check` | `true` | Fetch the list |
| `auto` | `true` | Download and install newer releases by themselves (section 6) |
| `url` | `https://6529.io/ai/releases.json` | Where the list is |
| `channel` | the build's | The channel this computer follows (section 2.4) |

The page's switches in Settings, About, "Check for new releases" and
"Install updates automatically", take effect at once, with no restart.
The second needs the first. The config is in Program Files on Windows
and in `/etc` on Linux, where the service can't write, so the service
keeps them in `update.json` in the data folder. That file wins over the
config, as `network.json` does for the network.

With no `update.json`, the config applies. A switch missing from both
files takes its default. The updater pauses new installs if it can't
read the config or the saved choices. It checks both again after staging
the package. If the service can't read `update.json` at startup, it turns
both switches off and leaves the file alone. Check the file's permissions
and contents, or restore a known copy, then restart 6529 AI. The file is
a JSON object with up to two switches, for example
`{"check":true,"auto":false}`. Each value must be `true` or `false`.
The file can occupy up to 4,096 bytes.

### 4.3 What it refuses, quietly

The newest list the service verified is kept in
`update/releases.envelope` in the data folder: `"6529RLS1"`, the list's
length as a 32-bit big-endian number, the list, then the signature. It is
written to a temporary file, flushed and renamed over the old one, so a
crash leaves the list kept before or the new one, whole. Its sequence is
the floor:

- a list with a lower sequence is refused, so a stale or replayed copy
  can't hide a newer release;
- a list that changes a field the service reads must have a new
  sequence. Signing the same list again leaves the held copy in place;
- a list dated more than five minutes ahead of this computer's clock
  is refused, on fetch and after a restart;
- a list whose signature isn't 6529's is refused;
- a list without a valid post-quantum co-signature is refused (section
  3.5);
- an unreachable list changes nothing.

Each failure leaves the held list as it was and shows U3 in the quiet
look: "Couldn't check for updates." with the reason, and "6529 AI keeps
working." A list published more than 90 days ago never says "You're on
the newest release."; it shows U3 with the reason that the list is out of
date.

## 5. What you see

### 5.1 Where

- The Update screen holds the full state, the release's notes and the
  buttons. The indicator and Settings open it.
- The indicator in the tab bar shows the short label: Up to date, Update
  available, Urgent update, Updating, Update failed or Needs you.
- A red state shows a banner on every screen until it clears.
- The updater's last result shows in a strip under the top bar, until
  you close it or 3 days pass. After "Updated to V." it adds "Models are
  starting." while the models served before load again.
- Settings, About shows the release that runs, the two switches, a link
  to its release notes and the button Update.
- After an update, "What's new in V" shows once on the Update screen,
  with the release's notes and a link to `6529.io/ai/releases#V`.

### 5.2 The states and their words

`GET /ai/v1/update` gives the view (`ai_api::update::UpdateView`): what
the list says, the state's sentence (`headline`), the lines under it
(`details`), the short label (`label`), the look (`tone`: `quiet`,
`warning` or `red`), the red banner's text (`banner`), the buttons, and
automatic updates' part (`auto`). The words are `ai_releases::words`.
Times are in UTC.

| State | Label | The words |
| --- | --- | --- |
| U1 Up to date | Up to date | "You're on the newest release. Checked 14:20 UTC." |
| U2 Not checked yet | none | "Not checked yet." |
| U3 Couldn't check | none | "Couldn't check for updates. \<Why\>. 6529 AI keeps working." |
| U4 Update available | Update available | "0.1.0-rc.4 is available." |
| U5 Urgent update | Urgent update | "0.1.0-rc.4 is an urgent update. \<Reason\>." and "Install it before 15 Dec 2026, 00:00 UTC." when a deadline applies |
| U6 Waiting to download | Update available | "6529 AI downloads 0.1.0-rc.4 by itself at about 14:20 UTC." |
| U7 Downloading | Updating | "Downloading 0.1.0-rc.4: 42 MB of 94 MB, about 9 minutes left." |
| U8 Ready | Updating | "0.1.0-rc.4 is ready to install. It installs once 6529 AI is idle." or "It installs within 15 minutes." |
| U9 Installing, checking | Updating | "Installing 0.1.0-rc.4.", then "Checking that 0.1.0-rc.4 runs properly. The check takes up to 10 minutes." |
| U10 Updated | none | "Updated to 0.1.0-rc.4." |
| U11 Went back, failed | Update failed | Section 6.3 |
| U12 Unsafe | Needs you | "0.1.0-rc.3 is listed as unsafe. \<Reason\>. 6529 AI installs 0.1.0-rc.4 by itself." |
| U13 Automatic updates off | none | "Automatic updates are off (Settings)." |
| U14 Can't install by itself | none | "Updates don't install by themselves now. \<Why and what to do\>." |
| U15 Needs you | Needs you | "Restart this computer to install it.", on a Mac "Log in again or restart this Mac to install it.", or "Restart Windows to finish installing 0.1.0-rc.4." |

U12's step is "6529 AI installs V by itself." while automatic updates
bring the newer release. Use Update now only when both switches are on
and the release is eligible. Otherwise use the download at 6529.io/ai.
With no newer release, the page says "A fixed release isn't out yet. Check
6529.io/ai for it." U8's second sentence is
"It installs once 6529 AI is idle, after 01:30 UTC." in the
validator's vote window (section 7.3).

The look follows the release standard: U1, U3, U4, U6 to U10 and U13 are
quiet; U11 and U14 are a warning. Red is only for U5 when you must act,
U12, a passed deadline and U15. An urgent release that automatic updates
install by themselves is a quiet note under the state's own sentence.
The note includes the deadline in UTC if this computer runs a release
below the minimum and the list gives a deadline.

The buttons have the standard's names:

- Check now;
- Update now, when both switches are on and the release is eligible.
  This downloads the newest release and asks the updater to install it.
- Install now, once the download is ready, which does the same at once;
- Try again, after a failed check or download;
- Update, in Settings, which opens the Update screen.

### 5.3 The command line

- `6529-ai-cli update check` asks the running service to check now and
  prints the state in the page's words, with the file for this computer
  and its SHA-256 when a newer release is out.
- `6529-ai-cli update check --feed FILE` checks a list offline
  (section 3.4).
- `6529-ai-cli update auto` prints whether updates install by
  themselves, with the switch's words, and the state. `update auto on`
  and `update auto off` change the setting through the running service,
  at once.
- `6529-ai-cli update now` is Update now.
- `6529-ai-cli status` adds a line "Update: ..." while a newer release is
  out, the state isn't quiet, the updater is blocked, or its last result
  shows.

## 6. Automatic updates

With automatic updates on, the service downloads a newer release by
itself, and the updater installs it once 6529 AI is idle (section 7.2). If the
new release doesn't run properly, the updater tries to restore the
previous release if it can (section 8.5). It can't restore `0.1.0-rc.11`
after an update to `0.1.0-rc.12`.

### 6.1 The switches

- "Check for new releases", on by default: "6529 AI asks 6529.io once an
  hour for 6529's signed release list, through Tor." (or "directly").
- "Install updates automatically", on by default, which needs the first:
  - on: "When 6529 releases an update, 6529 AI installs it by itself
    while it is idle, answering no request and loading no model. If the
    new release doesn't start, you may need to reinstall 6529 AI by hand."
  - off: "Download each update from 6529.io/ai and install it yourself."
- With the check off, the second switch shows off and can't be turned
  on, and "Updates can't install by themselves while Check for new
  releases is off." sits under it.
- The switches show only where this install updates by itself: Windows in
  `C:\Program Files\6529 AI`, the Mac app, and the Linux `.deb`.
  Elsewhere Settings and the Update screen say "This install updates by
  hand: download each release from 6529.io/ai."

### 6.2 Why a newer release doesn't install by itself

`auto.state` is `OFF`, `IDLE`, `WAITING`, `DOWNLOADING`, `READY`,
`INSTALLING` or `BLOCKED`. In `IDLE` with a newer release, the screen
says why, for as long as the updater refuses it:

- the updater went back from it: "6529 AI went back from 0.1.0-rc.4, so
  it doesn't install it by itself. The next release installs by itself
  once it's out.";
- it failed to install: "0.1.0-rc.4 didn't install here, so 6529 AI
  doesn't try it again by itself.";
- you went back from it by hand: "You went back from 0.1.0-rc.4, so it
  doesn't install by itself. Update now installs it.";
- the running release was installed again by hand: "6529 AI was installed
  again by hand here, so 0.1.0-rc.4 doesn't install by itself. Update now
  installs it, and then updates install by themselves again.";
- the list has no file of it for this computer: "6529's list has no file
  of 0.1.0-rc.4 for this computer, so it doesn't install by itself.";
- it is below `min_supported` or listed unsafe: "0.1.0-rc.4 doesn't
  install by itself here. Download it from 6529.io/ai."

The updater doesn't try a release again while the list offers that same
file.

What stops automatic updates (`BLOCKED`, U14) follows "Updates don't
install by themselves now.":

- Windows, not in its own Program Files folder: "The automatic updater
  isn't set up on this computer. The installer sets it up when 6529 AI
  is in its own folder in Program Files. Install it there again from
  6529.io/ai."
- the updater isn't set up (no timer, no agent): "The automatic updater
  isn't set up on this computer. Install 6529 AI again from 6529.io/ai."
- the Mac account can't replace the app: "This Mac account can't replace
  6529 AI in Applications. Install each update from 6529.io/ai, with an
  administrator's name and password."
- the list held is more than 30 days old: "6529's release list on this
  computer is more than 30 days old. Install the update from
  6529.io/ai."
- a full disk: "This computer's disk is full. Free some space. The
  updater tries again within an hour."
- dpkg has an install it didn't finish: "An earlier package install on
  this computer didn't finish. Run sudo dpkg --configure -a in a
  terminal, and the update then installs by itself."

U15 is red: "Restart this computer to install it. Updates install from a
separate program that hasn't run here for an hour." when a download is
ready and the updater hasn't run for an hour of the service's own running
time. So a computer that slept isn't told this before the updater's next
run. On a Mac, where the updater runs only while you are logged in, it
starts "Log in again or restart this Mac to install it." When Windows
asks for a restart to finish, U15 reads "Restart Windows to finish
installing 0.1.0-rc.4." When a `.deb` needs a package the computer lacks, it shows
the U11 line that names the package (section 6.3), with Update now.

### 6.3 The updater's last result (U10, U11)

| Outcome | When | The line |
| --- | --- | --- |
| `UPDATED` | Installed and checked | "Updated to 0.1.0-rc.4." |
| `ROLLED_BACK` | Didn't answer in the watch | "0.1.0-rc.4 didn't run properly, so 6529 AI went back to 0.1.0-rc.3." |
| `ROLLED_BACK` | Stopped answering on probation | "0.1.0-rc.4 stopped answering, so 6529 AI went back to 0.1.0-rc.3." |
| `ROLLED_BACK` | A model failed to start | "0.1.0-rc.4 couldn't start qwen3-4b, which 0.1.0-rc.3 served, so 6529 AI went back to 0.1.0-rc.3." |
| `FAILED` | Couldn't be installed, a first or second try | "0.1.0-rc.4 couldn't be installed: \<why\>. 6529 AI still runs 0.1.0-rc.3, and tries 0.1.0-rc.4 again within 15 minutes." With a full disk, "in an hour". |
| `FAILED` | Couldn't be installed, the third try or a refused file | "0.1.0-rc.4 couldn't be installed: \<why\>. 6529 AI still runs 0.1.0-rc.3, and installs the next release by itself." |
| `FAILED` | Couldn't be installed, while you had stopped 6529 AI | The same, with "still has" for "still runs" |
| `FAILED` | The `.deb` needs a package the computer lacks (section 8.3) | "0.1.0-rc.6 needs the package acl: run sudo apt install acl, then Update now. 6529 AI still runs 0.1.0-rc.5 until then." With more than one: "needs the packages acl and passwd: run sudo apt install acl passwd" |
| `FAILED` | Couldn't be installed, and the release before didn't answer | "0.1.0-rc.4 couldn't be installed, and 0.1.0-rc.3 didn't answer within 10 minutes after it. If 6529 AI isn't running now, restart this computer, and if it still doesn't start, install the newest release from 6529.io/ai." |
| `FAILED` | Can't go back: releases in between | "0.1.0-rc.4 didn't run properly, and 6529 AI can't go back to 0.1.0-rc.3 by itself: releases came out between the two. This computer stays on 0.1.0-rc.4. Install the next release from 6529.io/ai once it's out." |
| `FAILED` | The updater rules out the previous release | "0.1.0-rc.12 didn't run properly. The updater can't restore 0.1.0-rc.11. Releases before 0.1.0-rc.12 accept a release list with only one signature. Install the newest release from 6529.io/ai now." |
| `FAILED` | Can't go back: no copy of the release before | "0.1.0-rc.4 didn't run properly, and going back to 0.1.0-rc.3 failed: no installer of 0.1.0-rc.3 is kept on this computer, and 6529 AI hasn't downloaded it. Install the next release from 6529.io/ai once it's out." On Linux, "package" for "installer". |
| `FAILED` | Going back failed | "0.1.0-rc.4 didn't run properly, and going back to 0.1.0-rc.3 failed: \<why\>. Install the next release from 6529.io/ai once it's out." |
| `FAILED` | Went back, and the release before didn't answer | "0.1.0-rc.4 didn't run properly, and 0.1.0-rc.3 didn't answer within 10 minutes after it. If 6529 AI isn't running now, restart this computer, and if it still doesn't start, install the newest release from 6529.io/ai." |

When going back put the config back, the line adds "Settings changed
since 0.1.0-rc.4 was installed are back as they were." Close sends
`POST /ai/v1/update/seen` with the result's time; the browser keeps the
close too.

## 7. The service's side

### 7.1 The wait and the download

A newer release downloads 30 minutes to 12 hours after the service first
holds a list that offers it, at a random time kept in `update/auto.json`
in the data folder. An urgent one downloads within 30 minutes. So
computers don't all restart at once. No download starts in the
validator's vote window, 23:00 to 01:30 UTC. A time that falls in it
moves to 01:30 UTC. A download under way when the window begins stops
there, keeps its part, and goes on after. Update now's never waits.

The download fetches this computer's file (section 2.7) from beside the
list, through the same connection as the list: through Tor, failing
closed without it, or direct. It follows at most 3 redirects, each to an
`https://` address, as 6529.io's download route answers with a redirect
to the releases bucket. At most the listed size is read.

- **It resumes.** The bytes go to `update/download/NAME.part` as they
  arrive, beside `partial.json`, which names the file they are of. After a
  dropped connection, 2 minutes with no byte, or a restart of the
  service, the next attempt asks for the rest (`Range: bytes=N-`). A
  server that answers with the whole file (200) starts the part again; a
  partial answer (206) must start at the byte asked for. One attempt lasts
  at most an hour, and the next goes on from there. Three attempts in a
  row that bring nothing end the download as failed; it is tried again an
  hour or two later.
- **The check.** Once the file is whole, its size and SHA-256 must be the
  list's. A file that doesn't match is downloaded once more from byte 0;
  if that one doesn't match either, it is removed and the download fails
  for good while the list offers that file.
- **Kept.** The checked file under its name in `update/download/`, then
  `update/ready.json`: the version, the file's name, size and SHA-256, and
  whether Update now asked for it. Both are replaced in one step. Once the
  release runs, both are removed, and so they are once it won't install
  by itself: the list no longer offers it, or the updater refused it.
- **The way back.** On Windows and the `.deb`, going back means
  installing the release before's own package, and 6529.io serves only
  the newest release's files. So while this release is the newest in the
  list held, the service downloads its own file once, the same way, into
  `update/way-back/`, with `way-back.json`, as the validator downloads
  its `Setup.exe`. It does so at a random time within 6 hours of the
  first list that names it the newest, kept in
  `update/way-back-plan.json`, and never in the vote window. A test-feed
  build takes 5 minutes in place of 6 hours. When a newer release is
  listed before then, the file never comes: an update from this release
  then has no way back, unless the updater installed it and kept its
  copy (section 8.5). On Linux this can require a manual decision before
  replacing the package (section 8.3).

An archive installation updates by hand. If a Debian package owns the
service, use the matching CPU or CUDA package for updates. The archive
scripts stop before changing the service when dpkg owns it. To change
formats, back up the configuration and data first and remove the old
package without purging its data.

### 7.2 The safe gap

`GET /ai/v1/update/gap` tells the updater whether a restart would
interrupt work. The reply includes the running version, each model's
state and whether the service has paused new work.

| `gap` | When |
| --- | --- |
| `safe` | No inference request in flight, none started in the last 5 minutes, and no model download, startup or active VM or hosting session |
| `idle` | No active request, model download, startup, VM or hosting session, but a request started within the last 5 minutes |
| `busy` | A request in flight, a model downloading or starting, or a VM or hosting session |

An inference request counts from when the API takes it until its reply's
last byte, streamed replies included (`ai_engines::Activity`). That holds
on the local API and the gateway, and for the network's requests this
computer serves and those it sends on. A model counts as downloading or starting while
its engine is preparing, starting or restarting.

After checking the packages, the updater locks `shown/admission.lock`
and asks for the gap again. The service pauses new work before it counts
requests and sessions, including sessions it has reserved but has yet
to start. It reports `draining: true`. If work is still running, an
automatic update waits and the service takes new work again.

During the pause, the local API and gateway return HTTP 503 with the
error code `updating` for new inference requests. Try again after the
install. A service that starts during the install checks the same lock
before it opens the API. The updater releases the lock when the installer
returns, before it checks the new service. The operating system releases
it if the updater exits early. The empty file can stay in place.

### 7.3 When the updater installs

- Nothing installs in the validator's vote window, 23:00 to 01:30 UTC,
  whatever else the gap says, but Update now. Many people run 6529 AI
  beside a validator.
- A normal release: at a `safe` gap. When none came within 24 hours of the
  release being ready, at the next `idle` or `safe` one.
- An urgent release, or a running version listed unsafe: at the first
  `idle` or `safe` gap.
- Update now: at once, whatever the gap.
- If you stopped the service yourself, the updater can install at once
  outside the vote window. After an hour without a reply, it can also
  install if the operating system confirms that the service crashed.
  Silence alone leaves the update waiting.
- If a running service predates the pause, this updater waits for you
  to stop the service or choose Update now. An older updater still
  follows the rules it shipped with.

The updater runs about every 15 minutes, so an install begins within 15
minutes of the gap it takes, or at once after Update now (section 7.4).

### 7.4 Update now

Turn on both switches before you use Update now. It can interrupt a
request, model download, VM or hosting session and can run during the
validator's vote window. The request applies only to the selected file.
The updater checks the settings and the selected release again after it
copies the file. With either switch off, install by hand from 6529.io/ai.

On `POST /ai/v1/update/now`, Update now or Install now on the Update
screen, or `6529-ai-cli update now`, the service downloads this
computer's file of the newest release at once, if it hasn't, and checks
it. It then writes `ready.json` with Update now's mark, and starts the
updater:

- Windows: it runs the updater's task, `schtasks /Run /TN "\6529 AI\Update"`.
  The task's security descriptor lets the user who installed 6529 AI start
  it. A run only checks again, so starting it does nothing the next
  scheduled run wouldn't.
- Linux: it writes `update/now` in the data folder, which the unit
  `6529-ai-update.path` watches; systemd then starts the updater.
- macOS: `launchctl kickstart gui/UID/io.6529.ai.updater`.

Update now installs a release the updater refuses after you went back
from it by hand or installed the release before again, and clears that
refusal. It installs nothing below `min_supported`, nothing listed
unsafe, and no release that failed or went back with the same file.

## 8. The updater

The updater is the installed release's command line, `6529-ai-cli update
install-ready`, run by the system about every 15 minutes and 5 minutes
after boot. It never downloads anything, and trusts nothing the service
wrote but as a pointer.

| Install | Who runs it | As | Its folder |
| --- | --- | --- | --- |
| Windows | The scheduled task `\6529 AI\Update`, every 15 minutes and 5 minutes after boot | SYSTEM | `%ProgramData%\6529-ai-updater` |
| Linux `.deb` | `6529-ai-update.timer`, every 15 minutes and 5 minutes after boot, and `6529-ai-update.path` for Update now | root | `/var/lib/6529-ai-updater` |
| Mac app | The LaunchAgent `io.6529.ai.updater`, every 15 minutes and at login | You | `~/Library/Application Support/6529 AI/updater` |

### 8.1 Its checks, on every run

1. Automatic updates and the check are on: the config's `[update]`, then
   `update.json` in the data folder.
2. The list the service holds (`update/releases.envelope`) carries 6529's
   signature and post-quantum co-signature, checked with the keys built
   into the updater. Its sequence
   is no lower than the highest the updater checked before, which it
   keeps in its own folder with that list. So the service can't hand it an
   older list. The updater uses the copy it kept only if both signatures
   still verify and its sequence meets that same floor. If two lists at
   one sequence disagree on a field the updater reads, it waits.
3. The list is at most 30 days old and dated no more than five minutes
   ahead of the computer's clock. The updater checks
   its age again before going back, since the list can expire during
   the watch or probation.
4. The newest release the list offers this install is newer than the
   installed one, isn't listed in `unsafe_versions`, and isn't below
   `min_supported`. It isn't a release the updater refused with the same
   file. The installed release is what the installed service's
   `--version` prints.
5. `update/ready.json` names exactly that release's file for this
   install. The updater copies the file into its own folder and checks the
   copy's size and SHA-256 against the list. The copy is what installs.
6. The system's own check of the copy:
   - Windows: `Get-AuthenticodeSignature` (WinVerifyTrust) says the
     signature is valid and the signer's certificate names 6529 Collection
     LLC.
   - macOS: Gatekeeper's check of the disk image, `spctl -a -t open
     --context context:primary-signature`, which must accept it as
     "Notarized Developer ID". spctl comes with every Mac and reads the
     ticket stapled to the disk image without the network; `release.py
     feed` refuses a disk image with no stapled ticket. Then the app
     copied out of it: `codesign --verify --deep --strict`, the bundle ID
     `io.6529.ai.app`, the Developer ID team of the app in place, and the
     version the list names.
   - Linux: the SHA-256 is the check, as with apt by hand. `dpkg-deb -f`
     must name the installed package, its architecture and the version.
     Then each relation of its `Pre-Depends` and `Depends` must be met by
     a package dpkg has installed (section 8.3).
7. Pause new work and check the gap again (sections 7.2 and 7.3).

A check that fails installs nothing, and the updater's status says why.
A file that fails the system's check is refused for good, with the
result "V couldn't be installed: its signer is ..." (U11). A `.deb` that
needs a package the computer lacks isn't refused (section 8.3).

### 8.2 Windows

- **Set up by the installer.** `share\service.ps1`, which the installer
  runs elevated, sets the updater up only when 6529 AI is in its own
  folder in Program Files, `C:\Program Files\6529 AI`. It copies
  `bin\6529-ai-cli.exe` to `C:\Program Files\6529 AI Updater\6529-ai-updater.exe`,
  so the installer can replace the programs while the updater waits; a
  copy that runs is renamed aside, which Windows allows, and removed at
  the next install. Only SYSTEM and the administrators may make a folder
  in Program Files. It makes `%ProgramData%\6529-ai-updater` with access
  for SYSTEM and the administrators alone, and gives the user who
  installed 6529 AI read access to its `shown` folder. A folder found
  there that another account owns or may change is moved aside and made
  again. It writes `install.json` there: the user, the user's SID and the
  data folder. It registers the task `\6529 AI\Update` as SYSTEM, and
  gives the task a security descriptor that lets that user start it. The
  service's own task is `\6529 AI\Service`; the task `\6529 AI` of
  0.1.0-rc.1 and 0.1.0-rc.2 is removed.
- **The service finds the updater** at `C:\Program Files\6529 AI
  Updater\6529-ai-updater.exe`. The service runs with a normal user's
  token, and that folder lets only SYSTEM and the administrators read it.
  Windows then refuses to read the program's attributes, and that refusal
  counts as the updater being there; "not found" counts as its being
  missing. `0.1.0-rc.5` took the refusal for a missing updater, and
  updates by hand only.
- **Each run** checks that SYSTEM runs it and that only SYSTEM and the
  administrators own and may change its folder, or does nothing.
- **The data folder is the user's,** `%LOCALAPPDATA%\6529-ai`, which the
  user's programs may change. The updater opens each file there, and each
  folder on the way to it, with no link or junction followed. It refuses
  one that is a link or a junction, and holds each folder open without
  sharing deletion until the read ends. It writes nothing there.
- **Installing.** `Setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
  /RESTARTEXITCODE=3010 /SP- /LOG=FILE /NOSTART=0|1`, as SYSTEM, from the
  updater's copy. The installer keeps the config, `6529-ai.toml` in
  Program Files, and its answers from the install before: alone or beside
  a validator, and the engines. `/NOSTART=1` keeps a service you stopped
  stopped. Setup's exit codes:
  - 0: installed.
  - 3010: installed, and Windows needs a restart to finish (U15). Nothing
    installs again until then; if Windows started again and the release
    before still runs, that counts as a failed try.
  - 7, Setup's Preparing to Install page couldn't go on, as when another
    program holds a file: the next run tries again, and the try doesn't
    count.
  - 20 means Setup copied the files but failed to register the service
    or updater. The updater refuses that file and attempts a checked
    rollback when the service was running and recovery is allowed.
    A stopped service stays stopped. If Setup needs repair, check Task
    Scheduler and run the installer again as an administrator. Add
    `/LOG` to record the registration error.
  - 2 and 5, stopped before it finished, and any other code: a failed
    try. After the third failed try of one release, it isn't tried again.
  - A file the system's check refuses: no try; refused at once.
- **Uninstalling** runs `service.ps1 -Action uninstall`, which deletes
  the tasks, the updater's program folder and `%ProgramData%\6529-ai-updater`.
- **The tray icon.** Setup ends every program in the install folder
  before it replaces them, the tray icon too. `service.ps1 -Action
  install` then starts the task `\6529 AI\Tray`, as SYSTEM can, so the
  icon shows again in the user's session when they are signed in. Over
  an install from before the icon, it registers that task first.

### 8.3 Linux `.deb`

- The `.deb` ships `6529-ai-update.service` (a one-shot run of the updater
  as root), `6529-ai-update.timer` (5 minutes after boot, then every 15
  minutes) and `6529-ai-update.path` (Update now). Its postinst turns the
  timer and the path unit on the first time and checks that both are enabled and
  active. The mark `/var/lib/6529-ai-updater/turned-on-once` reads
  `incomplete` until both checks pass. If setup fails, check
  `systemctl status 6529-ai-update.timer 6529-ai-update.path`. To enable
  both, run `sudo systemctl enable --now 6529-ai-update.timer 6529-ai-update.path`.
  An upgrade checks incomplete setup again without turning anything on.
  This preserves a timer you turned off. Removing the package turns both off and
  removes the mark. Its scripts never stop the updater's unit on an
  upgrade, since it runs dpkg. A `.tar.gz` install has none of these, and
  updates by hand.
- The data folder, `/var/lib/6529-ai`, is the service's. The updater opens
  each file there with no link followed, one folder at a time
  (`openat` with `O_NOFOLLOW`).
- **Installing.** `dpkg -i` of the checked `.deb` of the same package
  (`6529-ai` or `6529-ai-cuda`) and architecture, with
  `DEBIAN_FRONTEND=noninteractive`. The postinst keeps the config in
  `/etc/6529-ai` and the debconf answer. While another program holds
  dpkg's lock, nothing installs until the next run, and the try doesn't
  count. A failed `dpkg -i` is a failed try, three in all; a full disk
  waits an hour before the next.
- **A way back.** Before an unattended update the Linux updater requires
  the previous package to pass the signed file, package identity and
  architecture checks. If a copy is missing or fails verification, or a
  normal update skips an intermediate release, the updater leaves the
  current installation in place and shows **Needs you**. Back up the
  configuration, models and application data. Then choose **Update now**
  for the offered package or use the matching verified Debian installer
  by hand. A fresh request for that exact file authorizes proceeding
  without automatic rollback. It never authorizes an unsafe target.
  An urgent update can proceed without a rollback if the signed list
  forbids going back, as can an update away from an unsafe or unsupported
  version. Where rollback is allowed, even an urgent unattended update
  still needs the checked previous package. A skip never permits going
  back across the skipped versions.

  RC12's own updater controls the first migration from RC12. It lacks
  this safeguard. Before offering the next release, allow the preparatory
  download while RC12 is still current. If its package was not retained,
  back up the data and keep a verified recovery installer before updating
  by hand. The new behavior starts with the upgraded updater.
- **Interruptions.** Before starting dpkg, the Linux updater syncs the
  checked installer, the available rollback file, the saved configuration
  and its update record to disk. When it resumes an interrupted installation
  and dpkg reports the new version, it checks the package kept for a future
  rollback. An interruption during an upgrade from RC12 can leave this
  file missing. The updater checks the staged copy or service download
  against the signed list and saved hash before keeping it. A missing
  copy is logged. The health check still runs. Following a rollback a valid
  retained package can serve as the way back again on the next update.
- **What the package needs.** `dpkg -i` doesn't install the packages a
  `.deb` depends on: it unpacks the new release, can't configure it, and
  leaves it unpacked, with the service down. So before `dpkg -i` the
  updater reads the new `.deb`'s `Pre-Depends` and `Depends` with
  `dpkg-deb -f`, and checks each relation against the packages
  `dpkg-query -W` lists as installed. A virtual package counts when an
  installed package provides it, and `dpkg --compare-versions` compares
  versions. When a relation isn't met, nothing installs, the running
  release stays, and the result is "0.1.0-rc.6 needs the package acl:
  run sudo apt install acl, then Update now. 6529 AI still runs
  0.1.0-rc.5 until then." (U11), written once for each set of missing
  packages. The release isn't refused, and the try doesn't count. Each
  run asks dpkg again about what was missing, without copying the
  package. Once it is there, the next run or Update now installs the
  release. A relation the updater can't read is left to dpkg. A
  check that can't run, such as a `dpkg-query` that fails, installs
  nothing until the next run. The updater of the release installed does
  this, so an update to `0.1.0-rc.5` isn't checked: `0.1.0-rc.4`'s
  updater installs it.
- A service you stopped (`systemctl stop`) stays stopped after the
  install: the updater stops it again after dpkg's scripts start it. A
  service that crashed (`failed`) is not a stop.

### 8.4 macOS

- The app writes the LaunchAgent `~/Library/LaunchAgents/io.6529.ai.updater.plist`
  beside the service's `io.6529.ai` each time it opens, and loads it. It
  runs the app's `Contents/Resources/6529-ai/bin/6529-ai-cli update
  install-ready` every 15 minutes and at login, and logs to
  `~/Library/Logs/6529-ai-updater.log`. Nothing runs while you are logged
  out, as with the service itself.
- **The disk image's check** (section 8.1, step 6) runs only programs that
  every Mac has, and Gatekeeper reads the stapled ticket with no network.
  `6529-ai-cli update check-disk-image FILE` runs the same check on any
  disk image, with no service. `test-macos-app.sh`, given the release's
  disk image in `DMG`, runs it with `DEVELOPER_DIR` naming no folder and
  the network denied.
- **Installing.** The updater attaches the checked disk image read-only,
  copies the app with `ditto` to `~/Library/Application Support/6529 AI/update/copying`
  and detaches the image. It checks the app (section 8.1, step 6). If the
  service was running, the updater asks launchd to stop it. If launchd
  cannot confirm the stop within a minute, the updater defers the install.
  A service you stopped stays stopped.
- The updater puts the checked app in `update/previous` and exchanges it
  with the installed app in one step (`renameatx_np` with `RENAME_SWAP`).
  The installed path stays in place and `update/previous` holds the old app
  as soon as the exchange finishes. The updater restarts the service and
  menu bar icon if they were running.
- A Mac account that can't replace the app, such as a standard account
  with the app in Applications, installs nothing by itself, and the
  Update screen says so (section 6.2).
- **Going back.** The updater checks the kept app before exchanging the
  apps again. An interrupted update from an older release can leave a
  copy in `update/back` or `update/new`. The updater checks those copies
  if `update/previous` has no valid copy of the required release.

### 8.5 Healthy, or back

- **The watch.** After the install the updater asks the service every 10
  seconds, for up to 10 minutes. It must answer as the new release for 2
  minutes in a row, from the same run (the same process ID). Otherwise the
  updater tries to go back. The minutes are counted on a clock that never goes
  back. A service you stopped isn't watched: the result is "Updated to
  V.", and nothing goes back.
- **The probation**, 24 hours after the watch:
  - Each run checks that the new release answers, asking three times over
    about two minutes before it counts the run as silent. After two silent
    runs in a row, the updater tries to go back unless you stopped the
    service. A gap of more than 40 minutes between two runs, or a restart
    of the computer, starts the count again.
  - The updater checks only models that were ready when the install
    began. It skips any you removed. If one of those models reports
    `failed`, the updater tries to go back. Starting 30 minutes after
    the watch ends, it also tries to go back if one of those models
    reports a state other than `ready` or `unhealthy`.
  - A newer release offered during the probation waits for it to end,
    unless it is urgent or the running version is listed unsafe.
  - Turning automatic updates off ends the probation, and so does an
    install by hand.
- **Going back.**
  - The updater pauses new work for recovery too. It waits for a running
    service to confirm the pause and for the vote window to end.
  - If Windows needs a restart to finish restoring the previous version,
    the updater waits for it. It checks the running service before it
    reports that recovery succeeded.
  - Only to the release before, and only when no release in the list, nor
    a version it names unsafe, lies between the two, and the list allows
    it: listed, not unsafe, not below `min_supported`.
  - From `0.1.0-rc.12` on, the updater also refuses to go back below
    that version, even if the signed list allows it.
  - Windows: the release before's own `Setup.exe`, checked against the
    list and with the system's check, from the copy the updater installed
    last time or the service's way-back download.
  - Linux: the release before's `.deb`, the same way, with `dpkg -i`.
  - With neither, as after the first install by hand when a newer
    release came out before the service's download, the updater can't go
    back. On Linux section 8.3 limits when an install can proceed without
    that copy. If the new release doesn't run properly,
    the result is the validator's line for a way back that failed: "V
    didn't run properly, and going back to P failed: no installer of P is
    kept on this computer, and 6529 AI hasn't downloaded it." On Linux it
    says "package".
  - macOS: the kept app, checked.
  - On Windows and the Mac the updater puts the saved `6529-ai.toml` back
    before and after the return to the previous release. With no copy,
    the config stays as it is.
  - On Debian the updater leaves `/etc/6529-ai/6529-ai.toml` in place.
    This keeps your changes, the file owner and its permissions. Setup
    can add defaults for sessions. If the previous release cannot use
    newer settings, check the service log and review the settings for
    your models before restarting it.
  - For a manual comparison, the Debian updater checks the copy it saves
    in `/var/lib/6529-ai-updater/kept/config-before` against the live file
    before installing. Check its SHA-256 against `config_before_sha256`
    in the updater's `state.json`. A power cut can leave an older
    updater's copy empty or incomplete. If the digest is missing or
    differs, leave that copy alone.
- **Checked after going back.** The release before must answer again, for
  2 minutes within 10, before the line says 6529 AI went back to it.
- **No second try.** A release that failed or went back isn't tried again
  while the list offers that same file.
- **By hand.** Each run notes the installed release and its main
  program's file (size and times, and on Linux and the Mac its inode).
  - A release older than the one noted, that the updater didn't install,
    was put back by hand (`BY_HAND`): the newer one isn't installed again
    by itself.
  - The same release in another file was installed again by hand
    (`REINSTALLED`): no newer release installs by itself until Update now
    or another release installed by hand.
- **A fresh list.** A list published more than 30 days ago installs
  nothing, so a service that holds back newer lists can't keep an old one
  in force. If the list passes 30 days during the watch or probation,
  the updater waits for a fresh list before it can go back. Only the
  service fetches lists. If the new service won't start, this computer
  stays on the broken release. Install the newest release from 6529.io/ai
  by hand.

### 8.6 What it writes

In its folder:

- `state.json`: where it is (idle, installing, waiting for Windows'
  restart, probation), the list's floor, the refused releases, the
  installed release it noted;
- `kept/releases.envelope`: the newest list it verified;
- `kept/`: the way back and the config's copy;
- `work/`: its copy of the file it installs;
- `updater.log`: one line per step, in UTC. It holds no key, token or
  sign-in link: the updater writes none, and takes out any word that
  looks like one;
- `shown/status.json`, written on every run, and `shown/result.json`, the
  last result: the outcome, its line, the release before, the release it
  tried, when, and the sequence of the list that allowed it. The service
  reads both and shows them.

## 9. What leaves the computer

- The check: two HTTPS requests an hour to 6529.io, for the list and its
  signature, through Tor unless `[network] transport = "direct"`. 6529.io
  sees that some computer fetched the list, never this computer's address
  when the check goes through Tor. With the check off, nothing is fetched.
- The notes: after a check, the `NOTES.md` of up to 8 releases offered,
  the same way.
- The download, with automatic updates on or with Update now: this
  computer's file of the newest release, from 6529.io's download route,
  which answers with a redirect to the releases bucket, the same way. On
  Windows and the `.deb`, also, once, this release's own package. The file
  names say the system, so 6529.io and the bucket learn which system
  fetched them.
- Nothing else: no identifier of this computer, no models, no settings.
  The updater makes no request beyond this computer.

The page's Update screen and Settings say this under "What leaves this
computer?", and [install/privacy.md](install/privacy.md) lists it.

## 10. Limits

- **The signature says who listed a release, never how it was built.** A
  list that checks shows that someone who can sign with the release key
  listed these files. The builds are not reproducible.
- **Whoever can use one AWS role can sign with the key.** The role is in
  the release-signing account. The account's administrators can't sign, and
  an organization policy denies them changes to the key's policy and the
  signer role.
- **The floor stops a rollback only once a list is held.** A fresh install
  holds no list and can take an older list with both signatures. The
  updater acts on no list published more than 30 days ago.
- **Releases before `0.1.0-rc.12` take a list on the ECDSA key alone.**
  `0.1.0-rc.11` checks the post-quantum co-signature and logs what it
  found; older releases don't check it. Whoever can forge the ECDSA key
  can sign a list those releases take. From `0.1.0-rc.12` on, a forger
  needs both keys.
- **Tor hides this computer's address from 6529.io; the fetch shows.** The
  site sees the list fetched, at the hour's random second, and the file
  names. A Tor exit sees a TLS connection to 6529.io.
- **The updater runs with the system's rights** (SYSTEM, root) on Windows
  and Linux. The service runs as a user, and everything it writes is read
  as a pointer: the updater checks the list's signature, its sequence
  against its own floor, and the file's size, SHA-256 and code signature.
  A program running as that user can make the updater install a genuine,
  newer release that 6529 listed, or stop updates. It can't make the
  updater install anything else.
- **On Windows, a link or junction in the data folder is refused.** The
  updater opens each folder with no link followed and holds it open,
  without sharing deletion, until its read ends. A version of Windows that
  ignores those flags would follow a junction; what the updater then
  reads is still checked by signature and hash, and it writes nothing in
  that folder.
- **On a Mac, the updater runs as you,** and its folder is yours. It
  checks the disk image's notarization and the app's Developer ID team,
  which holds against a service in error. A program running as you can
  change the app in place anyway.
- **The Linux check is the SHA-256 alone.** The `.deb` carries no
  signature of its own; the signed list ties it to 6529.
- **Going back reaches one release back.** The updater goes back only to
  the release before, and only when the list names no release between.
- **The watch can't see everything.** A release that answers and starts
  its models passes, even if a later request fails.

SECURITY.md lists these limits.

## 11. Where 6529 AI differs from the validator

| | Validator | 6529 AI | Why |
| --- | --- | --- | --- |
| Domain and key | `6529 Validator releases v1`, the validator's release key | `6529 AI releases v1`, 6529 AI's release key | A list of one product never passes for another's |
| Which build am I | By software ID, since every 0.1.0 candidate is compiled as 0.1.0 | By the compiled version | Each 6529 AI release compiles its own version |
| `software_id` | keccak-256 of `release.json` | keccak-256 of the release's `manifest.json`, read by no program | The format requires it; 6529 AI has no `release.json` |
| `checkpoints`, `beacon_checkpoint` | Read | Never written, ignored | 6529 AI reads no chain |
| Peers | Lists travel between validators | None | 6529 AI has no gossip of lists |
| The bundle and the pair header | Two objects | One object, `feed/releases.bundle.json`, and `X-Release-List-Pair` | Two uploads can be read as a mixed pair; 6529 Desktop does the same |
| When to install | After the day's vote | At a safe gap (section 7.2), at most 24 hours' wait, never in the vote window | 6529 AI's duty is the requests it answers |
| Probation | Until the first day's vote is judged | 24 hours after the watch ends. The updater checks for silence and checks the models that were ready when the install began (section 8.5). | A model that no longer starts is 6529 AI's failed vote |
| Update now | Downloads; the app installs on Install | Downloads, and the updater installs at its next run, at once | 6529 AI has no app with an Install button on Windows and Linux |
| Windows installer | `.msi` through `Setup.exe` | Inno Setup's `Setup.exe`; exit codes in section 8.2 | The installer 6529 AI ships |
| Windows task | `\6529 Validator\Update` | `\6529 AI\Update`, beside `\6529 AI\Service` | A task folder can't share its name with a task |
| Linux way back | A `.deb` rebuilt from dpkg's record, or a copy of the files | The release before's `.deb`, as on Windows: downloaded by the service while that release is the newest, or the copy the updater installed | The `.deb` that installed it is the release before as it was; the rule is the validator's for `Setup.exe` |
| Update now on Linux | None | `6529-ai-update.path` starts the updater at once | The service can't start a root unit |
| Unsafe, deadline | Pause signing, alerts | The red state; nothing pauses | 6529 AI signs nothing |
| Settings | Settings › About | A Settings screen, added in 0.1.0-rc.3, with About | The page had none |
| `k256` | 0.13.4 | 0.14.0 | 0.13.4's crypto-bigint carries an advisory that `cargo deny` refuses |

The words, against the validator's section 10.2 and the release
standard's U-states. Where a sentence is the same but for "this
validator" becoming "6529 AI", it isn't listed.

| State | Validator | 6529 AI | Why |
| --- | --- | --- | --- |
| U1 | "You're on the latest release (checked ...)" | "You're on the newest release. Checked 14:20 UTC." | The standard's words |
| U3 | "Couldn't check for updates: ..." | "Couldn't check for updates. \<Why\>. 6529 AI keeps working." | The standard's words |
| U6 | "This validator downloads 0.1.1 by itself at about 14:20 UTC." | "6529 AI downloads 0.1.0-rc.4 by itself at about 14:20 UTC." | `{self}` |
| U8 | "It installs once the day's vote is sent." | "0.1.0-rc.4 is ready to install. It installs once 6529 AI is idle." | The safe gap in place of the vote |
| U9 | "Installing 0.1.1." | The same, then "Checking that V runs properly. The check takes up to 10 minutes." | As the validator |
| U10 | "Updated to 0.1.1." | The same, then "Models are starting." while they load | A large model takes minutes, and the model list is empty meanwhile |
| U11 | "0.1.1 didn't sign the day's result, so ..." | "V couldn't start M, which P served, so 6529 AI went back to P." | The model check in place of the day's vote |
| U13 | "Automatic updates are off (Settings)." | The same | Settings now exists |
| U14 | "Updates don't install by themselves now." with the blocked line | The same, with 6529 AI's reasons (section 6.2) | As the validator |
| U15 | "Restart this computer to install it." | The same; on a Mac "Log in again or restart this Mac to install it." | The Mac's updater runs only while you are logged in |
| Probation | "This validator checks it through its first day's vote, about 19:30 UTC." | "V is installed. 6529 AI watches it until about 19:30 UTC." | No vote to name |
| Refused | "Update now installs it by hand." | "Update now installs it." | Update now installs at once here |

## 12. Tests

- `cargo test -p ai-releases`: the format's rules, the order of versions,
  signature vectors made with the test secret `[0x65; 32]`, a list signed
  with another key or naming the wrong key, the envelope and the words.
  The co-signature's vectors, made with OpenSSL, give each verdict of
  section 3.5, and only a verified one is taken. A list without a
  co-signature, with one that fails, by another key or that can't be read
  is refused by `verify`, `Held::verify` and `Held::from_envelope`. The
  test key is checked to come from its seed and to have the vectors' id.
  Two lists come from outside the crate. One `release.py` wrote,
  co-signed and signed, which the service reads and writes again byte for
  byte. The other is the validator's own published list, which 6529 AI
  refuses under its domain and key.
- `cargo test -p ai-service update`: the check's timing, the floor, quiet
  refusals, the pair header, the download's resume and check, the safe
  gap and the view's states. A list without a valid co-signature is
  refused and a later co-signed one taken, and a kept list without one
  isn't held at start.
- `cargo test -p ai-cli`: the updater with a stand-in system. Each
  refusal: a list by another key, a bad signature, a list without a
  valid co-signature, a wrong SHA-256, a file the system's check refuses,
  a lower sequence, a list over 30 days old. A later co-signed list is
  taken and installs. Then the gap rules and the vote window, the watch,
  and probation by silence and by a model. Going back with the config put
  back, `BY_HAND` and `REINSTALLED`, and the reading of Inno Setup's and
  dpkg's results. `update check --feed` passes only a co-signed list.
- `node --test crates/ai-web/js-tests/update.test.js`: the indicator, the
  banner, the strip, the buttons and the switches.
- `python3 -I deploy/release/release.py self-test`: the list's steps and
  each refusal.

[TESTING.md](TESTING.md) says how the end-to-end tests on Windows, Linux
and macOS ran.
