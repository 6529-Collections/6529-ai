//! Typed receipts on the network without the chain: the chain's
//! `AiReceipt` (crate `ai-receipts`), signed by a provider's serving key for
//! each request it serves on `/6529/ai/2/infer`, checked and kept by the
//! requester, and proved part of the key's hourly leaf over
//! `/6529/ai/1/receipt`.
//!
//! The provider fills in a receipt so:
//!
//! | Field | Value |
//! | --- | --- |
//! | `provider`, `keyIndex` | The account in the provider's document, and the key's place in the authorization it carries |
//! | `hour`, `index` | The hour at `final`, and the receipt's place in the key's hour book, written to disk before it goes out |
//! | `channelId`, `prevReceipt` | The tab of the opening voucher and the tab's last receipt ([`crate::tabs`]), or zero without a voucher |
//! | `modelId`, `class` | The model's ID, and its class: 1 float, 3 upstream |
//! | `engineBuild` | SHA-256 of `<program>/<version>\n<model name>`, such as `6529-ai/0.1.0-rc.10`: the release pins each engine's build |
//! | `decodeMode`, `temperatureMilli`, `seed`, `samplerHash` | From the request ([`sampler`]) |
//! | `requestCommit` | Over the request's RFC 8785 canonical JSON, as the provider got it |
//! | `inputCommit` | Over the same bytes and `nIn`: the engines show no token IDs |
//! | `outputCommit` | Over the reply's bytes and `nOut`: `text \|\| 0x00 \|\| reasoning`, then `\|\| 0x00 \|\| JCS(tools)` with tool calls, or `0xff \|\| body` for a whole reply |
//! | `nIn` | The engine's count of prompt tokens |
//! | `nOut` | A streamed reply's `tokens` frames' counts added up, or the engine's count of a whole reply's |
//! | prices, `charge`, `cumulative` | 0: offers carry no price |
//! | `startedAt`, `ttftMs`, `durationMs` | When the engine got the request, the time to its first piece, and to its end |
//! | `finish` | 1 stop or a tool call, 2 length, 3 cancel, 4 refused, 5 error |
//!
//! The requester checks each field it can against what it sent and got
//! ([`check`]), then the money fields against its tab, and keeps a receipt
//! that passes in `receipts/held.jsonl`. Nothing in a receipt shows that
//! the model named produced the reply.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, Address, B32};
use ai_pay::tab::ReceiptMoney;
use ai_receipts::held::{Answer, Held, HeldReceipt, Status};
use ai_receipts::hours::{book_dir, HourBook, InclusionWire, NoPath, KEEP_MS};
use ai_receipts::typed::{
    address_word, class_number, finish_number, input_commit, output_commit_hashed, request_commit, AiReceipt,
    SignedReceipt, Wire, HOUR_MS,
};
use futures::io::AsyncWriteExt as _;
use libp2p::{PeerId, Stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::call::Route;
use crate::frames::Usage;
use crate::host::{lock, now_ms, Inner, Waiting};
use crate::network::RECEIPT_PROTOCOL;
use crate::signed::{canonical_any, hex32, parse32};
use crate::tabs::{PayerTabs, ProviderTab, ProviderTabs, PRICES};
use crate::wire::{read_frame, write_frame};

/// How long a requester waits for `receipt` after `final`, and a provider
/// for `ack` after `receipt`.
pub const RECEIPT_WAIT: Duration = Duration::from_secs(10);
/// Tokens a chat template may add to a request: a requester takes a
/// receipt's `nIn` up to the request's bytes and this, since no token is
/// shorter than a byte.
pub const TEMPLATE_TOKENS: u64 = 4096;
/// How far a provider's clock may be from the requester's.
pub const CLOCK_SKEW_MS: u64 = 5 * 60_000;
/// The largest path request or answer.
pub const MAX_PATH_BYTES: usize = 16 << 10;
/// A peer gets at most this many path answers a second: an hour's tree can
/// take 64 MiB to build.
pub const PATHS_EACH_SECOND: u32 = 16;
/// How long a requester keeps a receipt.
pub const HELD_KEEP_MS: u64 = 30 * 24 * HOUR_MS;
/// The requests a requester remembers since it started, for the page,
/// beside the receipts it keeps.
pub const LOG_KEEP: usize = 500;
/// How often the requester asks for the paths of the receipts due, and the
/// provider signs the leaves of the hours that ended.
pub const TICK: Duration = Duration::from_secs(60);
/// The paths a requester asks for in one tick at most.
pub const PATHS_EACH_TICK: usize = 32;
/// The hour books a provider keeps open for paths alone at most, beside the
/// books of the key it signs with.
pub const MAX_BOOKS: usize = 16;
/// The paths a requester asks for at once.
pub const PATHS_AT_ONCE: usize = 8;

/// The request fields that set how the engine samples, other than
/// temperature and seed, which `samplerHash` covers.
pub const SAMPLER_FIELDS: [&str; 8] =
    ["frequency_penalty", "logit_bias", "min_p", "presence_penalty", "repeat_penalty", "top_k", "top_p", "typical_p"];

/// A request's `decodeMode`, `temperatureMilli`, `seed` and `samplerHash`.
/// The temperature is OpenAI's default of 1 when the request leaves it out,
/// and 0 means greedy decoding. The seed is 0 when left out.
/// `samplerHash = H("6529.AI.SamplerHash.v1", keccak256(JCS(settings)))`,
/// with `settings` the request's [`SAMPLER_FIELDS`] that it gives.
pub fn sampler(request: &Value) -> (u8, u32, u64, B32) {
    let t = request.get("temperature").and_then(Value::as_f64).unwrap_or(1.0).max(0.0);
    let milli = (t * 1000.0).round().min(f64::from(u32::MAX)) as u32;
    let seed = request.get("seed").and_then(Value::as_u64).unwrap_or(0);
    let mut settings = Map::new();
    for f in SAMPLER_FIELDS {
        if let Some(v) = request.get(f).filter(|v| !v.is_null()) {
            settings.insert(f.to_string(), v.clone());
        }
    }
    let settings = Value::Object(settings);
    let jcs = canonical_any(&settings);
    let hash = ai_keys::abi::Abi::tagged("6529.AI.SamplerHash.v1").bytes32(&keccak256(&jcs)).hash();
    (u8::from(milli > 0), milli, seed, hash)
}

/// `engineBuild`: SHA-256 of the program and version, a newline, and the
/// model's name on the provider.
pub fn engine_build(software: &str, model: &str) -> B32 {
    let mut h = Sha256::new();
    h.update(software.as_bytes());
    h.update(b"\n");
    h.update(model.as_bytes());
    h.finalize().into()
}

/// The request's canonical JSON, which `requestCommit` and `inputCommit`
/// hash.
fn request_bytes(request: &Value) -> Vec<u8> {
    canonical_any(request)
}

/// What a provider did for one request, for its receipt.
pub struct Work<'a> {
    pub request_id: B32,
    pub model_id: B32,
    pub class: &'a str,
    pub engine_build: B32,
    pub request: &'a Value,
    pub salt_in: B32,
    pub salt_out: B32,
    /// `keccak256` of the reply's bytes ([`crate::call::reply_bytes`] or
    /// [`crate::call::body_bytes`]).
    pub output_hash: B32,
    pub n_in: u64,
    pub n_out: u64,
    pub started_at: u64,
    pub ttft_ms: u32,
    pub duration_ms: u32,
    pub finish: &'a str,
}

fn u32_of(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The receipt of `w`, before the hour book fills in `v`, `provider`,
/// `keyIndex`, `hour` and `index`, and the tab its money fields.
pub fn receipt_of(w: &Work<'_>) -> AiReceipt {
    let (decode_mode, temperature_milli, seed, sampler_hash) = sampler(w.request);
    let bytes = request_bytes(w.request);
    let (n_in, n_out) = (u32_of(w.n_in), u32_of(w.n_out));
    AiReceipt {
        request_id: w.request_id,
        model_id: w.model_id,
        class: class_number(w.class),
        engine_build: w.engine_build,
        decode_mode,
        temperature_milli,
        seed,
        sampler_hash,
        request_commit: request_commit(&w.salt_in, &bytes),
        input_commit: input_commit(&w.salt_in, n_in, &bytes),
        output_commit: output_commit_hashed(&w.salt_out, n_out, &w.output_hash),
        n_in,
        n_out,
        price_in_per_m: PRICES.in_per_m,
        price_out_per_m: PRICES.out_per_m,
        started_at: w.started_at,
        ttft_ms: w.ttft_ms,
        duration_ms: w.duration_ms,
        finish: finish_number(w.finish),
        ..AiReceipt::default()
    }
}

/// Puts `money` in the receipt's money fields.
pub fn with_money(mut r: AiReceipt, money: &ReceiptMoney) -> AiReceipt {
    r.channel_id = money.channel_id;
    r.prev_receipt = money.prev_receipt;
    r.price_in_per_m = money.prices.in_per_m;
    r.price_out_per_m = money.prices.out_per_m;
    r.charge = money.charge;
    r.cumulative = money.cumulative;
    r
}

/// A receipt's money fields, as a payer's tab checks them.
pub fn money_of(r: &SignedReceipt, network_id: &B32) -> ReceiptMoney {
    let x = &r.receipt;
    ReceiptMoney {
        digest: x.digest(network_id),
        channel_id: x.channel_id,
        prev_receipt: x.prev_receipt,
        prices: ai_pay::tab::Prices { in_per_m: x.price_in_per_m, out_per_m: x.price_out_per_m },
        n_in: u64::from(x.n_in),
        n_out: u64::from(x.n_out),
        charge: x.charge,
        cumulative: x.cumulative,
    }
}

/// What a requester sent and got, which it checks a typed receipt against.
pub struct Expect<'a> {
    pub network_id: &'a B32,
    /// The serving key the offer names, which answered `accepted`.
    pub key: [u8; 32],
    pub account: Address,
    pub key_index: u16,
    pub request_id: B32,
    pub model_id: B32,
    /// The offer's class.
    pub class: &'a str,
    /// The request as sent in `open`.
    pub request: &'a Value,
    pub salt_in: B32,
    pub salt_out: B32,
    /// `keccak256` of the reply's bytes as received.
    pub output_hash: B32,
    /// The `tokens` frames' counts added up, or the usage `final` gave for
    /// a whole reply.
    pub n_out: u64,
    /// The prompt tokens `final` gave.
    pub n_in: u64,
    /// The most `nIn` can be: the request's bytes, its upload's, and
    /// [`TEMPLATE_TOKENS`].
    pub n_in_bound: u64,
    pub finish: &'a str,
    /// Unix milliseconds when this computer sent `open`, and now.
    pub opened_ms: u64,
    pub now_ms: u64,
}

/// Checks a typed receipt against what this computer sent and got. The
/// money fields are left to the tab ([`crate::tabs::TakenTab::on_receipt`]),
/// or to [`check_no_money`] for a request without a voucher.
///
/// # Errors
///
/// The first field that doesn't match, in words.
pub fn check(r: &SignedReceipt, e: &Expect<'_>) -> Result<(), String> {
    if !r.verify(&e.key, e.network_id) {
        return Err("its signature doesn't check against the offer's serving key".into());
    }
    let x = &r.receipt;
    if x.v != 1 {
        return Err(format!("version {}; this computer reads 1", x.v));
    }
    if x.provider != address_word(&e.account) || x.key_index != e.key_index {
        return Err(format!(
            "it names key {} of {}, and the provider's document names key {} of {}",
            x.key_index,
            Address(x.provider[12..].try_into().unwrap_or([0; 20])),
            e.key_index,
            e.account
        ));
    }
    if x.request_id != e.request_id || x.model_id != e.model_id {
        return Err("it is for another request or model".into());
    }
    if x.class != class_number(e.class) {
        return Err(format!("class {}, and the offer's is {}", x.class, e.class));
    }
    let bytes = request_bytes(e.request);
    if x.request_commit != request_commit(&e.salt_in, &bytes) {
        return Err("its request commitment differs from the request sent".into());
    }
    let (decode_mode, temperature_milli, seed, sampler_hash) = sampler(e.request);
    if (x.decode_mode, x.temperature_milli, x.seed, x.sampler_hash)
        != (decode_mode, temperature_milli, seed, sampler_hash)
    {
        return Err("its sampler settings differ from the request's".into());
    }
    if u64::from(x.n_out) != e.n_out {
        return Err(format!("it counts {} tokens out, and this computer counted {}", x.n_out, e.n_out));
    }
    if u64::from(x.n_in) != e.n_in || u64::from(x.n_in) > e.n_in_bound {
        return Err(format!(
            "it counts {} tokens in, and final said {}, at most {} for this request",
            x.n_in, e.n_in, e.n_in_bound
        ));
    }
    if x.input_commit != input_commit(&e.salt_in, x.n_in, &bytes) {
        return Err("its input commitment differs from the request sent".into());
    }
    if x.output_commit != output_commit_hashed(&e.salt_out, x.n_out, &e.output_hash) {
        return Err("its output commitment differs from the reply received".into());
    }
    if x.finish != finish_number(e.finish) {
        return Err(format!("finish {}, and final said {:?}", x.finish, e.finish));
    }
    let (from, to) = (e.opened_ms.saturating_sub(CLOCK_SKEW_MS), e.now_ms.saturating_add(CLOCK_SKEW_MS));
    if x.started_at < from || x.started_at > to {
        return Err(format!("it started at {}, outside this request's time", x.started_at));
    }
    let took = e.now_ms.saturating_sub(e.opened_ms).saturating_add(CLOCK_SKEW_MS);
    if x.ttft_ms > x.duration_ms || u64::from(x.duration_ms) > took {
        return Err(format!(
            "its times, {} ms to the first piece of {} ms, don't fit the request",
            x.ttft_ms, x.duration_ms
        ));
    }
    let hour = u64::from(x.hour);
    if hour < from / HOUR_MS || hour > to / HOUR_MS {
        return Err(format!("hour {}, outside this request's time", x.hour));
    }
    Ok(())
}

/// Checks the money fields of a receipt for a request that carried no
/// voucher: no tab, no previous receipt, and nothing charged.
///
/// # Errors
///
/// A field that isn't zero.
pub fn check_no_money(r: &SignedReceipt) -> Result<(), String> {
    let x = &r.receipt;
    if x.channel_id != [0; 32] || x.prev_receipt != [0; 32] {
        return Err("it names a tab, and the request opened none".into());
    }
    if x.price_in_per_m != 0 || x.price_out_per_m != 0 || x.charge != 0 || x.cumulative != 0 {
        return Err("it charges, and offers carry no price".into());
    }
    Ok(())
}

/// A path request on `/6529/ai/1/receipt`: the path of the receipt
/// `digest`, which the serving key `key` signed in `hour`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathRequest {
    pub version: u32,
    pub key: String,
    /// The receipt's `provider`, `0x` hex, and its `keyIndex`: with `key`,
    /// they name the hour book.
    pub provider: String,
    pub key_index: u16,
    pub hour: u32,
    pub digest: String,
}

/// A provider's answer to a path request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "camelCase", deny_unknown_fields)]
pub enum PathAnswer {
    /// The path to the key's signed leaf.
    Path { path: InclusionWire },
    /// The key's signed leaf for the hour, which doesn't hold the receipt.
    Unknown { leaf: Wire },
    /// The hour hasn't ended, or its leaf isn't signed yet.
    NotYet,
    /// No record of that key's hour here: none signed, deleted, or lost.
    NoHour,
    /// The peer asked more than [`PATHS_EACH_SECOND`] times in a second.
    Busy,
}

/// What a requester remembers of a request a provider served since it
/// started.
#[derive(Clone, Debug)]
struct Served {
    at: u64,
    peer: PeerId,
    account: Address,
    model_id: B32,
    route: Route,
    usage: Usage,
    digest: Option<B32>,
    kind: Kind,
    note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The typed receipt checked, and is kept.
    Kept,
    /// The provider sent none: it speaks `/6529/ai/1/infer` only.
    Without,
    /// One came and didn't check, or didn't come in time.
    Unchecked,
}

/// One request's receipt as the page lists it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ReceiptView {
    /// Unix milliseconds when this computer got the reply's end.
    pub at: u64,
    pub peer: String,
    pub account: String,
    pub model_id: String,
    /// The model's name, while a provider offers it.
    pub model: Option<String>,
    /// The route, while this computer remembers the request: since it
    /// started.
    pub route: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub ttft_ms: Option<u32>,
    pub duration_ms: Option<u32>,
    pub finish: Option<String>,
    /// The typed receipt's digest, when one came.
    pub digest: Option<String>,
    /// `held`, `included`, `missing`, `conflict`, `refused` or `expired`
    /// for a receipt kept ([`ai_receipts::held`]); `without` when the
    /// provider sent none; `unchecked` when one didn't check.
    pub status: String,
    pub note: String,
    /// Whether the typed receipt came with the serving key's ML-DSA-65
    /// signature beside its Ed25519 one, and both checked. False for a
    /// receipt signed with Ed25519 alone, as 0.1.0-rc.10 providers sign.
    pub post_quantum: bool,
}

/// A receipt's `finish` in words.
pub fn finish_name(n: u8) -> &'static str {
    match n {
        1 => "stop",
        2 => "length",
        3 => "cancel",
        4 => "refused",
        5 => "error",
        6 => "payment",
        _ => "other",
    }
}

/// Counts since the host started.
#[derive(Default)]
pub(crate) struct Counts {
    pub signed: AtomicU64,
    /// Typed receipts also signed with the serving key's ML-DSA key.
    pub pq_signed: AtomicU64,
    pub acks: AtomicU64,
    pub vouchers: AtomicU64,
    pub vouchers_refused: AtomicU64,
    pub paths_answered: AtomicU64,
    pub paths_asked: AtomicU64,
    pub without: AtomicU64,
    pub unchecked: AtomicU64,
}

fn add(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// One serving key's hour book.
struct KeyBook {
    /// The serving key whose receipts it holds.
    public: [u8; 32],
    /// The network it signs for.
    book_net: B32,
    /// That key, when this computer signs with it: only then does the book
    /// sign leaves. A book of another key answers paths alone.
    signer: Option<Arc<ServingKey>>,
    provider: B32,
    key_index: u16,
    book: Arc<HourBook>,
}

impl KeyBook {
    fn is(&self, public: &[u8; 32], provider: &B32, key_index: u16) -> bool {
        self.public == *public && self.provider == *provider && self.key_index == key_index
    }
}

/// What both sides keep of typed receipts and vouchers.
pub(crate) struct Receipts {
    /// Where the hour books are, under the data folder's `receipts/hours`.
    root: PathBuf,
    /// A folder of the host's own, deleted when it stops, when there is no
    /// data folder.
    temp: Option<PathBuf>,
    /// The hour books opened since the start, the one used last first.
    books: Mutex<Vec<KeyBook>>,
    pub held: Held,
    log: Mutex<VecDeque<Served>>,
    pub counts: Counts,
    paths: Mutex<HashMap<PeerId, (Instant, u32)>>,
    /// Held while a book is opened from disk, apart from `books`, so that a
    /// slow open holds back no signing, and no folder ever has two books:
    /// a second one's open could cut a line the first is writing.
    opening: Mutex<()>,
    pub payer: PayerTabs,
    pub tabs: ProviderTabs,
}

impl Drop for Receipts {
    fn drop(&mut self) {
        if let Some(t) = &self.temp {
            let _ = std::fs::remove_dir_all(t);
        }
    }
}

impl Receipts {
    /// The stores in `data_dir/receipts`, and the pay key in
    /// `data_dir/keys/pay.key`. Without a data folder, the hour books go in
    /// a temporary folder and the rest stays in memory.
    ///
    /// # Errors
    ///
    /// A store or the pay key that can't be read or made.
    pub fn open(data_dir: Option<&Path>, network_id: B32, local_peer: &PeerId) -> Result<Receipts, String> {
        let (root, temp) = match data_dir {
            Some(d) => (d.join("receipts").join("hours"), None),
            None => {
                let t = std::env::temp_dir().join(format!("6529-ai-receipts-{local_peer}"));
                (t.join("hours"), Some(t))
            }
        };
        let held_dir = data_dir.map(|d| d.join("receipts"));
        let held = Held::open(held_dir.as_deref(), network_id, now_ms(), HELD_KEEP_MS)?;
        let payer = PayerTabs::new(crate::tabs::pay_signer(data_dir)?, network_id);
        Ok(Receipts {
            root,
            temp,
            books: Mutex::default(),
            held,
            log: Mutex::default(),
            counts: Counts::default(),
            paths: Mutex::default(),
            opening: Mutex::default(),
            payer,
            tabs: ProviderTabs::new(network_id),
        })
    }

    /// The hour book of `key` at `key_index` of `account`'s authorization,
    /// opened when it isn't yet.
    fn book(
        &self,
        key: &Arc<ServingKey>,
        provider: B32,
        key_index: u16,
        network_id: &B32,
    ) -> Result<Arc<HourBook>, String> {
        if let Some(b) = self.find(&key.public(), &provider, key_index, Some(key)) {
            return Ok(b);
        }
        let _opening = lock(&self.opening);
        if let Some(b) = self.find(&key.public(), &provider, key_index, Some(key)) {
            return Ok(b);
        }
        let dir = book_dir(&self.root, network_id, &provider, key_index, &key.public());
        let book = Arc::new(
            HourBook::open(&dir, provider, key_index, *network_id).map_err(|e| format!("{}: {e}", dir.display()))?,
        );
        let kb = KeyBook {
            public: key.public(),
            book_net: *network_id,
            signer: Some(key.clone()),
            provider,
            key_index,
            book: book.clone(),
        };
        lock(&self.books).insert(0, kb);
        Ok(book)
    }

    /// The open book of `public` at `key_index` of `provider`'s
    /// authorization. With `signer`, it becomes a book that signs, and the
    /// first of the list.
    fn find(
        &self,
        public: &[u8; 32],
        provider: &B32,
        key_index: u16,
        signer: Option<&Arc<ServingKey>>,
    ) -> Option<Arc<HourBook>> {
        let mut books = lock(&self.books);
        let i = books.iter().position(|b| b.is(public, provider, key_index))?;
        let Some(key) = signer else { return Some(books[i].book.clone()) };
        let mut b = books.remove(i);
        b.signer = Some(key.clone());
        let book = b.book.clone();
        books.insert(0, b);
        Some(book)
    }

    /// The book that holds the receipts `public` signed at `key_index` of
    /// `provider`'s authorization, for a path: one open now, or one on disk,
    /// opened. `current` is the serving key that serves now: a book of that
    /// key signs leaves, any other answers paths alone. None when no book
    /// of that key and place is kept.
    fn book_for_path(
        &self,
        public: [u8; 32],
        provider: B32,
        key_index: u16,
        network_id: &B32,
        current: Option<Arc<ServingKey>>,
    ) -> Option<Arc<HourBook>> {
        if let Some(b) = self.find(&public, &provider, key_index, None) {
            return Some(b);
        }
        let dir = book_dir(&self.root, network_id, &provider, key_index, &public);
        if !dir.is_dir() {
            return None;
        }
        let _opening = lock(&self.opening);
        if let Some(b) = self.find(&public, &provider, key_index, None) {
            return Some(b);
        }
        let book = Arc::new(HourBook::open(&dir, provider, key_index, *network_id).ok()?);
        let signer = current.filter(|k| k.public() == public);
        let mut books = lock(&self.books);
        books.push(KeyBook { public, book_net: *network_id, signer, provider, key_index, book: book.clone() });
        keep_books(&mut books);
        Some(book)
    }

    /// Signs the leaves of the hours that ended, and deletes hours past
    /// [`KEEP_MS`]. `current` is the serving key that serves now, with its
    /// account's address word and its place: its book is opened when it
    /// isn't, so after a restart the hours signed before it get their
    /// leaves and their paths before the next receipt is signed. Only a
    /// book of a key this computer signs with signs leaves.
    fn close_hours(&self, now: u64, prune: bool, current: Option<(Arc<ServingKey>, B32, u16, B32)>) {
        if let Some((key, provider, key_index, net)) = current {
            if let Err(e) = self.book(&key, provider, key_index, &net) {
                log::error!("receipts: the hour book: {e}");
            }
        }
        let books: Vec<(Option<Arc<ServingKey>>, Arc<HourBook>)> =
            lock(&self.books).iter().map(|b| (b.signer.clone(), b.book.clone())).collect();
        for (signer, book) in &books {
            if let Some(key) = signer {
                for leaf in book.close_ended(key, now) {
                    log::info!("receipts: signed the leaf of hour {}: {} receipts", leaf.leaf.hour, leaf.leaf.count);
                }
            }
            if prune {
                book.prune(now, KEEP_MS);
            }
        }
        let open: Vec<PathBuf> = {
            let mut books = lock(&self.books);
            keep_books(&mut books);
            books.iter().map(|b| book_dir(&self.root, &b.book_net, &b.provider, b.key_index, &b.public)).collect()
        };
        if prune {
            prune_closed(&self.root, &open, now);
        }
    }

    fn remember(&self, s: Served) {
        let mut log = lock(&self.log);
        log.push_back(s);
        while log.len() > LOG_KEEP {
            log.pop_front();
        }
    }

    /// The receipts the page lists, newest first: those kept, and the
    /// requests since the host started whose provider sent none or one
    /// that didn't check.
    pub fn list(&self, limit: usize, name_of: impl Fn(&B32) -> Option<String>) -> Vec<ReceiptView> {
        let log: Vec<Served> = lock(&self.log).iter().cloned().collect();
        let route_of: HashMap<B32, Route> = log.iter().filter_map(|s| s.digest.map(|d| (d, s.route))).collect();
        let mut out: Vec<ReceiptView> =
            self.held.list(limit).iter().map(|h| held_view(h, &route_of, &name_of)).collect();
        out.extend(log.iter().filter(|s| s.kind != Kind::Kept).map(|s| ReceiptView {
            at: s.at,
            peer: s.peer.to_string(),
            account: s.account.to_string(),
            model_id: hex32(&s.model_id),
            model: name_of(&s.model_id),
            route: Some(s.route.to_string()),
            tokens_in: s.usage.prompt_tokens,
            tokens_out: s.usage.completion_tokens,
            ttft_ms: None,
            duration_ms: None,
            finish: None,
            digest: s.digest.map(|d| hex32(&d)),
            status: if s.kind == Kind::Without { "without" } else { "unchecked" }.into(),
            note: s.note.clone(),
            post_quantum: false,
        }));
        out.sort_by_key(|v| std::cmp::Reverse(v.at));
        out.truncate(limit);
        out
    }
}

/// Deletes the hours past [`KEEP_MS`] in every book folder under `root` that
/// no open book holds, `open`: books of earlier keys and places that
/// nothing opened since the start. An open book prunes its own.
fn prune_closed(root: &Path, open: &[PathBuf], now: u64) {
    let oldest = ai_receipts::typed::hour_of(now.saturating_sub(KEEP_MS));
    let dirs = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    for net in dirs(root) {
        for provider in dirs(&net) {
            for book in dirs(&provider).into_iter().filter(|b| !open.contains(b)) {
                for e in std::fs::read_dir(&book).into_iter().flatten().flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let hour = name.split_once('.').and_then(|(h, _)| h.parse::<u32>().ok());
                    if hour.is_some_and(|h| h.saturating_add(1) <= oldest) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
                // A folder left empty goes too.
                let _ = std::fs::remove_dir(&book);
            }
        }
    }
}

/// Keeps every book of a key this computer signs with, which no second
/// book may ever open, and the [`MAX_BOOKS`] other books used last.
fn keep_books(books: &mut Vec<KeyBook>) {
    let mut others = 0;
    books.retain(|b| {
        if b.signer.is_some() {
            return true;
        }
        others += 1;
        others <= MAX_BOOKS
    });
}

fn held_view(
    h: &HeldReceipt,
    route_of: &HashMap<B32, Route>,
    name_of: &impl Fn(&B32) -> Option<String>,
) -> ReceiptView {
    let x = &h.receipt.receipt;
    ReceiptView {
        at: h.received_ms,
        peer: h.peer.clone(),
        account: Address(x.provider[12..].try_into().unwrap_or([0; 20])).to_string(),
        model_id: hex32(&x.model_id),
        model: name_of(&x.model_id),
        route: route_of.get(&h.digest).map(ToString::to_string),
        tokens_in: u64::from(x.n_in),
        tokens_out: u64::from(x.n_out),
        ttft_ms: Some(x.ttft_ms),
        duration_ms: Some(x.duration_ms),
        finish: Some(finish_name(x.finish).into()),
        digest: Some(hex32(&h.digest)),
        status: h.status.as_str().into(),
        note: h.note.clone(),
        post_quantum: h.pq.is_some(),
    }
}

/// What a requester records of one provider's part of a request.
pub struct Part<'a> {
    pub peer: PeerId,
    pub account: Address,
    pub key: [u8; 32],
    pub model_id: B32,
    pub route: Route,
    pub usage: Usage,
    pub note: &'a str,
}

impl Inner {
    /// Keeps a typed receipt that checked, with its ML-DSA signature when
    /// it came with one that checked.
    ///
    /// # Errors
    ///
    /// The receipts file can't be written: then the receipt isn't kept.
    pub(crate) fn keep_receipt(
        &self,
        p: &Part<'_>,
        r: SignedReceipt,
        pq: Option<ai_receipts::held::HeldPq>,
    ) -> Result<(), String> {
        let now = now_ms();
        let digest = r.receipt.digest(self.net.id());
        self.receipts.held.take_pq(r, p.key, &p.peer.to_string(), now, pq)?;
        self.receipts.remember(Served {
            at: now,
            peer: p.peer,
            account: p.account,
            model_id: p.model_id,
            route: p.route,
            usage: p.usage,
            digest: Some(digest),
            kind: Kind::Kept,
            note: String::new(),
        });
        Ok(())
    }

    /// Records a part served with no typed receipt (`digest` None) or with
    /// one that didn't check.
    pub(crate) fn note_no_receipt(&self, p: &Part<'_>, digest: Option<B32>, without: bool) {
        add(if without { &self.receipts.counts.without } else { &self.receipts.counts.unchecked });
        self.receipts.remember(Served {
            at: now_ms(),
            peer: p.peer,
            account: p.account,
            model_id: p.model_id,
            route: p.route,
            usage: p.usage,
            digest,
            kind: if without { Kind::Without } else { Kind::Unchecked },
            note: p.note.to_string(),
        });
    }

    /// Signs the typed receipt of `receipt`'s work with the serving key
    /// `key`, at its place in the hour book, moving `tab` on when the
    /// request opened one. The book writes it to disk before it returns.
    pub(crate) async fn sign_typed(
        self: &Arc<Self>,
        key: Arc<ServingKey>,
        receipt: AiReceipt,
        tab: Option<Arc<Mutex<ProviderTab>>>,
    ) -> Result<SignedReceipt, String> {
        let (account, key_index) = lock(&self.book)
            .key_place(&key.public())
            .ok_or("this computer holds no document of its serving key, so it can't name its place")?;
        let provider = address_word(&account);
        let net = *self.net.id();
        let inner = self.clone();
        // Opening the book can read its files: done with the signing, off
        // the async threads.
        let signed = tokio::task::spawn_blocking(move || {
            let book = inner.receipts.book(&key, provider, key_index, &net)?;
            let n = (u64::from(receipt.n_in), u64::from(receipt.n_out));
            let mut guard = tab.as_ref().map(|t| lock(t));
            let receipt = match guard.as_mut() {
                Some(t) => with_money(receipt, &t.meter.finish(n.0, n.1)),
                None => receipt,
            };
            let mut receipt = receipt;
            if inner.wrong_typed.load(Ordering::Relaxed) {
                receipt.output_commit[0] ^= 1;
            }
            let signed = book.sign(&key, receipt, now_ms())?;
            // The meter moves on to it once the requester says it took it.
            if let Some(t) = guard.as_mut() {
                let money = money_of(&signed, &net);
                let digest = money.digest;
                t.pending = Some((money, digest));
            }
            Ok::<_, String>(signed)
        })
        .await
        .map_err(|e| format!("signing the receipt: {e}"))??;
        add(&self.receipts.counts.signed);
        Ok(signed)
    }
}

/// Answers a path request from `peer` on `/6529/ai/1/receipt`. The request
/// holds `waiting` until it is read.
pub(crate) async fn serve_path(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let req =
        match tokio::time::timeout(Duration::from_secs(10), read_frame::<_, PathRequest>(&mut stream, MAX_PATH_BYTES))
            .await
        {
            Ok(Ok(r)) => r,
            _ => return,
        };
    drop(waiting);
    let busy = {
        let mut p = lock(&inner.receipts.paths);
        p.retain(|_, (since, _)| since.elapsed() < Duration::from_secs(1));
        let e = p.entry(peer).or_insert((Instant::now(), 0));
        e.1 += 1;
        e.1 > PATHS_EACH_SECOND
    };
    let answer = if busy {
        PathAnswer::Busy
    } else {
        match (parse32(&req.key), parse32(&req.provider), parse32(&req.digest)) {
            (Ok(key), Ok(provider), Ok(digest)) if req.version == 1 => {
                let current = lock(&inner.provider).as_ref().map(|s| s.key.clone());
                let (i, hour, key_index, net) = (inner.clone(), req.hour, req.key_index, *inner.net.id());
                // Opening a book from disk and building an hour's tree both
                // read files.
                let found = tokio::task::spawn_blocking(move || {
                    let book = i.receipts.book_for_path(key, provider, key_index, &net, current)?;
                    Some(book.path(hour, &digest))
                });
                match found.await {
                    Ok(Some(Ok(p))) => PathAnswer::Path { path: p.wire() },
                    Ok(Some(Err(NoPath::Unknown(leaf)))) => PathAnswer::Unknown { leaf: leaf.wire() },
                    Ok(Some(Err(NoPath::NotYet))) => PathAnswer::NotYet,
                    Ok(Some(Err(NoPath::NoHour)) | None) | Err(_) => PathAnswer::NoHour,
                }
            }
            _ => PathAnswer::NoHour,
        }
    };
    add(&inner.receipts.counts.paths_answered);
    let _ = write_frame(&mut stream, &answer, MAX_PATH_BYTES).await;
    let _ = stream.close().await;
}

/// Asks the provider of a held receipt for its path.
async fn ask_path(inner: &Inner, h: &HeldReceipt) -> Answer {
    let Ok(peer) = h.peer.parse::<PeerId>() else { return Answer::NoAnswer("its peer ID doesn't parse".into()) };
    if !inner.connected(&peer) {
        inner.dial_peer(&peer);
    }
    if !inner.wait_connected(&peer, inner.timing.connect).await {
        return Answer::NoAnswer("no connection to the provider".into());
    }
    let r = &h.receipt.receipt;
    let req = PathRequest {
        version: 1,
        key: hex32(&h.key),
        provider: hex32(&r.provider),
        key_index: r.key_index,
        hour: r.hour,
        digest: hex32(&h.digest),
    };
    add(&inner.receipts.counts.paths_asked);
    let work = async {
        let mut s = inner.control().open_stream(peer, RECEIPT_PROTOCOL).await.map_err(|e| e.to_string())?;
        write_frame(&mut s, &req, MAX_PATH_BYTES).await.map_err(|e| e.to_string())?;
        let a: PathAnswer = read_frame(&mut s, MAX_PATH_BYTES).await.map_err(|e| e.to_string())?;
        let _ = s.close().await;
        Ok::<_, String>(a)
    };
    match tokio::time::timeout(Duration::from_secs(20), work).await {
        Err(_) => Answer::NoAnswer("no answer in 20 s".into()),
        Ok(Err(e)) => Answer::NoAnswer(e),
        Ok(Ok(PathAnswer::Path { path })) => match ai_receipts::hours::Inclusion::from_wire(&path) {
            Ok(p) => Answer::Path(p),
            Err(e) => Answer::NoAnswer(format!("a path that doesn't parse: {e}")),
        },
        Ok(Ok(PathAnswer::Unknown { leaf })) => match ai_receipts::typed::SignedLeaf::from_wire(&leaf) {
            Ok(l) => Answer::Unknown(l),
            Err(e) => Answer::NoAnswer(format!("a leaf that doesn't parse: {e}")),
        },
        Ok(Ok(PathAnswer::NotYet)) => Answer::NotYet,
        Ok(Ok(PathAnswer::NoHour)) => Answer::NoAnswer("the provider has no record of that hour".into()),
        Ok(Ok(PathAnswer::Busy)) => Answer::NoAnswer("the provider was busy".into()),
    }
}

/// Every [`TICK`], as a provider: signs the leaves of the hours that
/// ended, and once an hour deletes those past [`KEEP_MS`].
pub(crate) async fn keep_leaves(inner: Arc<Inner>, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(TICK);
    let mut last_prune: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tick.tick() => {}
        }
        let prune = last_prune.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600));
        if prune {
            last_prune = Some(Instant::now());
        }
        leaves(&inner, now_ms(), prune).await;
    }
}

/// Every [`TICK`], as a requester: asks for the paths of the receipts due,
/// [`PATHS_AT_ONCE`] at a time, and records what each answer shows. It runs
/// apart from [`keep_leaves`], so providers that don't answer never hold
/// back this computer's own leaves.
pub(crate) async fn keep_paths(inner: Arc<Inner>, mut stop: tokio::sync::watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(TICK);
    let mut last_prune: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tick.tick() => {}
        }
        // Once an hour, the receipts past their keep go, from the file too.
        if last_prune.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600)) {
            last_prune = Some(Instant::now());
            let i = inner.clone();
            let pruned = tokio::task::spawn_blocking(move || i.receipts.held.prune(now_ms(), HELD_KEEP_MS)).await;
            if let Ok(Err(e)) = pruned {
                log::warn!("receipts: pruning the receipts kept: {e}");
            }
        }
        paths(&inner, now_ms()).await;
    }
}

/// [`keep_leaves`]' work, as at `now`, Unix milliseconds.
async fn leaves(inner: &Arc<Inner>, now: u64, prune: bool) {
    let key = lock(&inner.provider).as_ref().map(|s| s.key.clone());
    let current = key.and_then(|k| {
        let (account, key_index) = lock(&inner.book).key_place(&k.public())?;
        Some((k, address_word(&account), key_index, *inner.net.id()))
    });
    let i = inner.clone();
    let _ = tokio::task::spawn_blocking(move || i.receipts.close_hours(now, prune, current)).await;
}

/// [`keep_paths`]' work, as at `now`.
async fn paths(inner: &Arc<Inner>, now: u64) {
    use futures::StreamExt as _;
    let due = inner.receipts.held.due(now);
    futures::stream::iter(due.into_iter().take(PATHS_EACH_TICK))
        .for_each_concurrent(PATHS_AT_ONCE, |h| async move {
            let answer = ask_path(inner, &h).await;
            let status = inner.receipts.held.answered(&h.digest, answer, now);
            if !matches!(status, Status::Held | Status::Included) {
                log::warn!("receipts: {}'s receipt {} is {}", h.peer, hex32(&h.digest), status.as_str());
            }
        })
        .await;
}

/// Both ticks' work, as at `now`: for tests that can't wait for an hour to
/// end.
pub(crate) async fn once(inner: &Arc<Inner>, now: u64) {
    leaves(inner, now, false).await;
    paths(inner, now).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_sampler_fields_come_from_the_request() {
        let (mode, milli, seed, h) = sampler(&json!({"messages": []}));
        assert_eq!((mode, milli, seed), (1, 1000, 0), "OpenAI's default temperature of 1, sampled");
        let (mode, milli, _, _) = sampler(&json!({"temperature": 0}));
        assert_eq!((mode, milli), (0, 0), "greedy");
        let (_, milli, seed, h2) = sampler(&json!({"temperature": 0.7, "seed": 42, "top_p": 0.9}));
        assert_eq!((milli, seed), (700, 42));
        assert_ne!(h, h2, "top_p counts");
        let (_, _, _, h3) = sampler(&json!({"top_p": 0.9, "stream": true, "max_tokens": 5}));
        assert_eq!(h2, h3, "only the sampler fields count");
        let (_, _, _, h4) = sampler(&json!({"top_p": null}));
        assert_eq!(h, h4, "a null field counts as left out");
    }

    /// A provider that stops after signing a receipt, and starts again
    /// with the same data folder, signs that hour's leaf once it ends and
    /// answers the receipt's path, with no receipt signed since.
    #[test]
    fn after_a_restart_the_hours_signed_before_get_their_leaves_and_paths() {
        let dir = std::env::temp_dir().join(format!("ai-net-receipts-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (net, peer) = ([7u8; 32], libp2p::identity::Keypair::generate_ed25519().public().to_peer_id());
        let key = Arc::new(ServingKey::from_secret([5; 32]));
        let provider = address_word(&Address([0x42; 20]));
        let now = now_ms();
        let digest = {
            let r = Receipts::open(Some(&dir), net, &peer).unwrap();
            let book = r.book(&key, provider, 1, &net).unwrap();
            book.sign(&key, AiReceipt { n_out: 3, ..AiReceipt::default() }, now).unwrap().receipt.digest(&net)
        };
        let r = Receipts::open(Some(&dir), net, &peer).unwrap();
        assert!(lock(&r.books).is_empty(), "no book is open after the start");
        let later = now + 2 * HOUR_MS;
        r.close_hours(later, false, Some((key.clone(), provider, 1, net)));
        let book = lock(&r.books).first().map(|b| b.book.clone()).unwrap();
        let path = book.path(ai_receipts::typed::hour_of(now), &digest).unwrap();
        assert_eq!((path.index, path.leaf.leaf.count), (0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hours past the provider's keep, in a book folder no open book
    /// holds, are deleted, and an emptied folder with them; an open book's
    /// folder is left to that book.
    #[test]
    fn hours_past_the_keep_go_from_folders_no_book_holds() {
        let root = std::env::temp_dir().join(format!("ai-net-receipts-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let now = 100 * 24 * HOUR_MS;
        let old = ai_receipts::typed::hour_of(now - KEEP_MS - 2 * HOUR_MS);
        let new = ai_receipts::typed::hour_of(now - HOUR_MS);
        let (open, closed, gone) = (root.join("n/p/0-a"), root.join("n/p/1-b"), root.join("n/q/0-c"));
        for d in [&open, &closed] {
            std::fs::create_dir_all(d).unwrap();
            for h in [old, new] {
                std::fs::write(d.join(format!("{h}.receipts")), b"x").unwrap();
            }
        }
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(gone.join(format!("{old}.leaf")), b"x").unwrap();
        prune_closed(&root, std::slice::from_ref(&open), now);
        assert!(open.join(format!("{old}.receipts")).exists(), "an open book prunes its own");
        assert!(!closed.join(format!("{old}.receipts")).exists());
        assert!(closed.join(format!("{new}.receipts")).exists());
        assert!(!gone.exists(), "an emptied folder goes");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A receipt as a provider signs it in its hour book, and what the
    /// requester expects of it.
    fn signed_and_expected(dir: &Path) -> (SignedReceipt, Address, B32, Value, Vec<u8>, u64) {
        let net = [7u8; 32];
        let key = ServingKey::from_secret([5; 32]);
        let account = Address([0x42; 20]);
        let request =
            json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "temperature": 0.5, "seed": 9});
        let output = crate::call::typed_reply_bytes("hello", "", &[]);
        let now = now_ms();
        let w = Work {
            request_id: [1; 32],
            model_id: [2; 32],
            class: "float",
            engine_build: engine_build("6529-ai/0.1.0", "m"),
            request: &request,
            salt_in: [3; 32],
            salt_out: [4; 32],
            output_hash: keccak256(&output),
            n_in: 12,
            n_out: 2,
            started_at: now,
            ttft_ms: 40,
            duration_ms: 90,
            finish: "stop",
        };
        let book = HourBook::open(dir, address_word(&account), 1, net).unwrap();
        let r = book.sign(&key, receipt_of(&w), now).unwrap();
        (r, account, net, request, output, now)
    }

    #[test]
    fn a_requester_checks_each_field_it_can() {
        let dir = std::env::temp_dir().join(format!("ai-net-receipt-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (r, account, net, request, output, now) = signed_and_expected(&dir);
        let key = ServingKey::from_secret([5; 32]).public();
        let expect = |r: &SignedReceipt| -> Result<(), String> {
            check(
                r,
                &Expect {
                    network_id: &net,
                    key,
                    account,
                    key_index: 1,
                    request_id: [1; 32],
                    model_id: [2; 32],
                    class: "float",
                    request: &request,
                    salt_in: [3; 32],
                    salt_out: [4; 32],
                    output_hash: keccak256(&output),
                    n_out: 2,
                    n_in: 12,
                    n_in_bound: 4096,
                    finish: "stop",
                    opened_ms: now - 100,
                    now_ms: now + 100,
                },
            )
        };
        expect(&r).unwrap();
        check_no_money(&r).unwrap();
        assert_eq!((r.receipt.decode_mode, r.receipt.temperature_milli, r.receipt.seed), (1, 500, 9));
        // Each change below is re-signed with the provider's key, so only
        // the field itself can fail it.
        let resign = |f: &dyn Fn(&mut AiReceipt)| {
            let mut x = r.receipt.clone();
            f(&mut x);
            SignedReceipt::sign(x, &ServingKey::from_secret([5; 32]), &net)
        };
        type Change = fn(&mut AiReceipt);
        let cases: Vec<(&str, Change)> = vec![
            ("another account", |x| x.provider[31] ^= 1),
            ("another key place", |x| x.key_index = 2),
            ("another request", |x| x.request_id[0] ^= 1),
            ("another model", |x| x.model_id[0] ^= 1),
            ("another class", |x| x.class = 3),
            ("another request commitment", |x| x.request_commit[0] ^= 1),
            ("another temperature", |x| x.temperature_milli = 700),
            ("another sampler hash", |x| x.sampler_hash[0] ^= 1),
            ("more tokens out than counted", |x| x.n_out = 3),
            ("other tokens in than final said", |x| x.n_in = 13),
            ("another input commitment", |x| x.input_commit[0] ^= 1),
            ("another output commitment", |x| x.output_commit[0] ^= 1),
            ("another finish", |x| x.finish = 2),
            ("a start an hour before", |x| x.started_at -= HOUR_MS),
            ("a first piece after the end", |x| x.ttft_ms = 100),
            ("a duration past the request's", |x| x.duration_ms = 10 * 60_000),
            ("an hour a day off", |x| x.hour += 24),
            ("version 2", |x| x.v = 2),
        ];
        for (what, f) in cases {
            assert!(expect(&resign(&f)).is_err(), "{what}");
        }
        let mut forged = r.clone();
        forged.receipt.charge = 0;
        forged.sig[0] ^= 1;
        assert!(expect(&forged).unwrap_err().contains("signature"));
        assert!(check_no_money(&resign(&|x| x.charge = 1)).is_err());
        assert!(check_no_money(&resign(&|x| x.channel_id = [1; 32])).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
