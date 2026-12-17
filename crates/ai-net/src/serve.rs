//! The provider's side: serving `/6529/ai/1/infer`, `/quote` and `/docs`,
//! and signing this computer's document and standing offers, which `/docs`
//! answers with. A provider sends nothing to anyone unasked, and answers
//! `/docs` with its own document only.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_keys::B32;
use futures::io::AsyncReadExt as _;
use futures::StreamExt;
use libp2p::{PeerId, Stream};
use serde_json::Value;
use tokio::sync::watch;

use crate::book::{Verdict, DOC_INTERVAL_MS, OFFER_INTERVAL_MS};
use crate::call::{
    engine_request, file_of, read_data, reply_commit, sha256_hex, typed_reply_bytes, whole_hashes, write_data, Call,
    Upload, MAX_REPLY_BYTES,
};
use crate::doc::{DocModel, Offer, ProviderDoc, INFERENCE, LIFETIME_MS};
use crate::frames::{
    input_commit, DocsAnswer, DocsRequest, Frame, QuoteAnswer, QuoteRequest, Receipt, RefuseCode, Usage,
    MAX_DOCS_ANSWER, MAX_OPEN_BYTES, MAX_PROVIDER_FRAME, MAX_QUOTE_BYTES, MAX_REQUEST_BYTES, VERSION, VERSION_2,
    VERSION_3,
};
use crate::grant::GrantProof;
use crate::host::{lock, now_ms, Counters, Inner, ProviderSetup, Serving, Waiting};
use crate::receipts::{receipt_of, Work, RECEIPT_WAIT};
use crate::services::{prove, until_revoked, SERVICE_OFFERS};
use crate::signed::{hex32, parse32, Signed};
use crate::wire::{read_frame, write_frame};
use crate::Piece;

/// Tokens go out at least this often while the engine sends them.
const FLUSH_EVERY: Duration = Duration::from_millis(50);
/// Or once this many are waiting.
const FLUSH_TOKENS: u32 = 16;
/// The most time between two `data` frames of a transcription's upload.
const UPLOAD_GAP: Duration = Duration::from_secs(30);
/// The most time a whole upload may take: the requester's own limit. An
/// upload holds one of the provider's places, so a requester that sends
/// a byte at a time holds it no longer than this.
const UPLOAD_TOTAL: Duration = Duration::from_secs(120);

/// What waits to go out in the next `tokens` frame.
#[derive(Default)]
struct Pending {
    text: String,
    reasoning: String,
    tools: Vec<Value>,
    count: u32,
}

async fn send(stream: &mut (impl futures::io::AsyncWrite + Unpin), f: &Frame) -> bool {
    write_frame(stream, f, MAX_PROVIDER_FRAME).await.is_ok()
}

/// Serves one inference stream from `peer`, which holds `waiting` until
/// the provider admits it. `protocol` is the stream's version: from 2 the
/// stream takes vouchers and a typed receipt follows `final`, and on 3 the
/// typed receipt carries the serving key's ML-DSA signature.
pub(crate) async fn infer(inner: Arc<Inner>, peer: PeerId, stream: Stream, waiting: Waiting, protocol: u32) {
    let v2 = protocol >= 2;
    let (mut rd, mut wr) = stream.split();
    let open =
        match tokio::time::timeout(Duration::from_secs(10), read_frame::<_, Frame>(&mut rd, MAX_OPEN_BYTES)).await {
            Ok(Ok(Frame::Open(o))) => o,
            Ok(Ok(_)) => {
                send(&mut wr, &Frame::Cancel { reason: "a stream starts with open".into() }).await;
                return;
            }
            Ok(Err(e)) => {
                log::debug!("network: {peer}'s open frame: {e}");
                return;
            }
            Err(_) => return,
        };
    let refuse = |code: RefuseCode, reason: String| {
        Counters::add(&inner.counters.refused);
        log::info!("network: refused {peer}: {}: {reason}", code.as_str());
        Frame::Refused { code, reason }
    };
    let setup = lock(&inner.provider).clone();
    let serving = lock(&inner.serving).clone();
    let model = match (&setup, serving) {
        (Some(s), Serving::On) => {
            parse32(&open.model_id).ok().and_then(|id| s.models.iter().find(|m| m.model_id == id))
        }
        _ => None,
    };
    let (Some(setup), Some(model)) = (setup.as_ref(), model) else {
        send(&mut wr, &refuse(RefuseCode::Model, "this computer doesn't serve that model on the network now".into()))
            .await;
        return;
    };
    let model = model.clone();
    let route = open.route;
    if model.modality != route.modality() {
        let why = format!(
            "{} is a {} model here, and {route} needs a {} model",
            model.name,
            model.modality,
            route.modality()
        );
        send(&mut wr, &refuse(RefuseCode::Model, why)).await;
        return;
    }
    let version = match protocol {
        3 => VERSION_3,
        2 => VERSION_2,
        _ => VERSION,
    };
    if open.version != version {
        send(
            &mut wr,
            &refuse(
                RefuseCode::Policy,
                format!("version {} of the protocol; this stream speaks {version}", open.version),
            ),
        )
        .await;
        return;
    }
    // On /6529/ai/3/infer: the ML-DSA key the requester holds for this
    // provider's serving key, if it named one.
    let pq = (protocol == 3).then(|| PqAsk { holds: open.pq_key.as_deref().and_then(|k| parse32(k).ok()) });
    if !v2 && open.voucher.is_some() {
        let why = "vouchers travel on /6529/ai/2/infer";
        send(&mut wr, &refuse(RefuseCode::Policy, why.into())).await;
        return;
    }
    let size = serde_json::to_vec(&open.request).map(|b| b.len()).unwrap_or(usize::MAX);
    if size > MAX_REQUEST_BYTES || !open.request.is_object() {
        send(
            &mut wr,
            &refuse(
                RefuseCode::Context,
                format!("the request must be a JSON object of at most {MAX_REQUEST_BYTES} bytes"),
            ),
        )
        .await;
        return;
    }
    // A stream carries one choice. More would cost the provider, or the
    // upstream account it pays for, for choices nobody sees.
    let more_than_one = |k: &str| open.request.get(k).is_some_and(|v| !v.is_null() && v.as_u64() != Some(1));
    if route.streams() && (more_than_one("n") || more_than_one("best_of")) {
        let why = "the network carries one choice of a streamed reply: n and best_of must be 1 or left out";
        send(&mut wr, &refuse(RefuseCode::Context, why.into())).await;
        return;
    }
    let (Ok(request_id), Ok(salt_in), Ok(salt_out)) =
        (parse32(&open.request_id), parse32(&open.salt_in), parse32(&open.salt_out))
    else {
        send(&mut wr, &Frame::Cancel { reason: "the request ID and the salts are 32 bytes of 0x hex each".into() })
            .await;
        return;
    };
    let file = match file_of(route, &open.request) {
        Ok(f) => f,
        Err(e) => {
            send(&mut wr, &refuse(RefuseCode::Context, e)).await;
            return;
        }
    };
    let proved = match &open.requester {
        Some(p) => match prove(&inner, p, &request_id, &peer) {
            Ok(k) => Some(k),
            Err(e) => {
                send(&mut wr, &refuse(RefuseCode::Policy, format!("the account proof: {e}"))).await;
                return;
            }
        },
        None => None,
    };
    let account = proved.map(|k| k.account);
    let permit = match inner.limiter.admit(&inner.policy, &peer, account.as_ref()) {
        Ok(p) => p,
        Err((code, reason)) => {
            send(&mut wr, &refuse(code, reason)).await;
            return;
        }
    };
    // Only an admitted request's opening voucher reaches the tabs: it binds
    // a new tab to its key, or moves on a tab this computer keeps
    // ([`crate::tabs`]). A priced model needs a voucher on a channel of the
    // chain.
    let prices = *lock(&inner.prices);
    if open.voucher.is_none() && !prices.is_free() {
        Counters::add(&inner.receipts.counts.vouchers_refused);
        let paused =
            inner.channels.read().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|c| c.provider_paused());
        let why = if paused {
            crate::tabs::TRY_LATER
        } else {
            "this model is priced: open a channel to this provider on the 6529 chain first"
        };
        send(&mut wr, &refuse(RefuseCode::Payment, why.into())).await;
        return;
    }
    let tab = match &open.voucher {
        Some(w) => {
            let place = lock(&inner.book).key_place(&setup.key.public());
            let Some((own, _)) = place else {
                send(&mut wr, &refuse(RefuseCode::Model, "this computer holds no document of its own yet".into()))
                    .await;
                return;
            };
            let channels = inner.channels.read().unwrap_or_else(|p| p.into_inner()).clone();
            let served = match (&channels, crate::signed::parse32(&w.channel_id)) {
                (Some(c), Ok(id)) => c.provider_channel(&id).await,
                _ => None,
            };
            let at = tab_now(&inner, served.is_some());
            match inner.receipts.tabs.open_recorded(
                channels.as_deref(),
                w,
                ai_receipts::typed::address_word(&own),
                at,
                served,
                prices,
            ) {
                Ok(t) => {
                    Counters::add(&inner.receipts.counts.vouchers);
                    Some(t)
                }
                Err(e) => {
                    Counters::add(&inner.receipts.counts.vouchers_refused);
                    send(&mut wr, &refuse(RefuseCode::Payment, format!("the opening voucher: {e}"))).await;
                    return;
                }
            }
        }
        None => None,
    };
    // Admitted: the limits on requests at once count it from here.
    drop(waiting);
    let mut permit = Some(permit);
    let queue = inner.limiter.running().saturating_sub(1);
    let delay = *lock(&inner.accept_delay);
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    if !send(&mut wr, &Frame::Accepted { queue, key: hex32(&setup.key.public()) }).await {
        return;
    }
    // A transcription's audio follows `accepted`, as the request's `file`
    // names it.
    let upload = match file {
        Some(meta) => match tokio::time::timeout(UPLOAD_TOTAL, read_data(&mut rd, meta.bytes, UPLOAD_GAP))
            .await
            .unwrap_or_else(|_| Err(format!("the upload took over {} s", UPLOAD_TOTAL.as_secs())))
        {
            Ok(bytes) if sha256_hex(&bytes) == meta.sha256 => {
                Some(Upload { name: meta.name, content_type: meta.content_type, bytes })
            }
            Ok(_) => {
                send(&mut wr, &Frame::Cancel { reason: "the audio's SHA-256 differs from the request's".into() }).await;
                return;
            }
            Err(e) => {
                log::info!("network: {peer}'s upload: {e}");
                send(&mut wr, &Frame::Cancel { reason: format!("the upload: {e}") }).await;
                return;
            }
        },
        None => None,
    };
    let started = now_ms();
    // The most input tokens the request can come to, as the requester
    // bounds them for its opening voucher: no token is shorter than a byte.
    let n_in_bound = serde_json::to_vec(&open.request).map_or(0, |b| b.len() as u64) + crate::receipts::TEMPLATE_TOKENS;
    let t0 = Instant::now();
    let request = engine_request(route, &open.request, &model.name);
    // On /6529/ai/1/infer the requester sends nothing more but `cancel`;
    // any frame, or the end of its side, ends the request, a write under
    // way included. On /6529/ai/2/infer its `voucher` and `ack` frames come
    // to `paid`, and any other frame ends the request.
    let (gone_tx, mut gone) = watch::channel(false);
    let (paid_tx, mut paid) = tokio::sync::mpsc::channel::<Frame>(8);
    let reader = tokio::spawn(async move {
        loop {
            match read_frame::<_, Frame>(&mut rd, 4096).await {
                Ok(f @ (Frame::Voucher { .. } | Frame::Ack { .. })) if v2 => {
                    if paid_tx.send(f).await.is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
        let _ = gone_tx.send(true);
    });
    let mut pieces = setup.engine.run(&model.name, Call { route, request, upload });
    let mut from = 0u64;
    let (mut text, mut reasoning, mut tools) = (String::new(), String::new(), Vec::<Value>::new());
    let mut pend = Pending::default();
    // The commitment to a whole reply, once one went out, and on
    // /6529/ai/2/infer the hash its typed receipt commits to.
    let mut whole: Option<[u8; 32]> = None;
    let mut whole_hash: Option<[u8; 32]> = None;
    let mut flush_at: Option<tokio::time::Instant> = None;
    let mut first: Option<Duration> = None;
    // A request the requester's proof opened ends once a newer
    // authorization leaves its key out.
    let mut revoked = until_revoked(inner.clone(), proved);
    let mut credit = CreditWait::default();
    let result: Result<(Option<Usage>, String), String>;
    loop {
        let sleep = async {
            match flush_at {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = ended(&mut gone) => {
                log::debug!("network: {peer} ended its request");
                reader.abort();
                return;
            }
            Some(f) = paid.recv() => {
                // A voucher while the reply streams. Price 0 owes nothing,
                // so the reply never waits for one.
                take_voucher(&inner, &peer, f, tab.as_deref(), &mut credit);
            }
            why = &mut revoked => {
                log::info!("network: ending {peer}'s request: {why}");
                let cancel = Frame::Cancel { reason: format!("the account proof no longer counts: {why}") };
                let _ = tokio::time::timeout(CANCEL_WAIT, unless_gone(send(&mut wr, &cancel), &mut gone)).await;
                reader.abort();
                return;
            }
            _ = sleep => {
                if !unless_gone(flush(&mut wr, &mut from, &mut pend), &mut gone).await {
                    reader.abort();
                    return;
                }
                flush_at = None;
            }
            p = pieces.next() => {
                let streamed = match p {
                    Some(Ok(Piece::Text { text: t, reasoning: r })) if whole.is_none() => {
                        text.push_str(&t);
                        reasoning.push_str(&r);
                        pend.text.push_str(&t);
                        pend.reasoning.push_str(&r);
                        true
                    }
                    Some(Ok(Piece::Tools(t))) if whole.is_none() => {
                        tools.extend(t.iter().cloned());
                        pend.tools.extend(t);
                        true
                    }
                    Some(Ok(Piece::Text { .. } | Piece::Tools(_))) => {
                        result = Err("the engine sent text after a whole reply".into());
                        break;
                    }
                    Some(Ok(Piece::Reply { status, content_type, body })) => {
                        if from > 0 || pend.count > 0 || whole.is_some() {
                            result = Err("the engine sent a whole reply after its text".into());
                            break;
                        }
                        if body.len() > MAX_REPLY_BYTES {
                            result = Err(format!("the engine's reply has {} bytes, over {MAX_REPLY_BYTES}", body.len()));
                            break;
                        }
                        first.get_or_insert_with(|| t0.elapsed());
                        let head = Frame::Reply { status, content_type, bytes: body.len() as u64 };
                        let reply = async { send(&mut wr, &head).await && write_data(&mut wr, &body).await.is_ok() };
                        if !unless_gone(reply, &mut gone).await {
                            reader.abort();
                            return;
                        }
                        let (commit, hash) = whole_hashes(&salt_out, &body);
                        whole = Some(commit);
                        whole_hash = Some(hash);
                        false
                    }
                    Some(Ok(Piece::Done { usage, finish })) => {
                        result = Ok((usage, finish));
                        break;
                    }
                    Some(Err(e)) => {
                        result = Err(e);
                        break;
                    }
                    None => {
                        result = Ok((None, "stop".into()));
                        break;
                    }
                };
                // A priced stream sends no token past what its vouchers
                // authorize: it waits a while for the next voucher, then
                // stops.
                if streamed && !prices.is_free() {
                    if let Some(t) = &tab {
                        let deadline = tokio::time::Instant::now() + VOUCHER_WAIT;
                        while !lock(t).meter.may_send(n_in_bound, from + u64::from(pend.count) + 1) {
                            match tokio::time::timeout_at(deadline, paid.recv()).await {
                                Ok(Some(f)) => take_voucher(&inner, &peer, f, Some(&**t), &mut credit),
                                _ => {
                                    credit.starved = true;
                                    break;
                                }
                            }
                        }
                        if credit.starved {
                            result = Err("the requester's vouchers stopped covering the reply".into());
                            break;
                        }
                    }
                }
                if streamed {
                    first.get_or_insert_with(|| t0.elapsed());
                    pend.count += 1;
                    if pend.count >= FLUSH_TOKENS {
                        if !unless_gone(flush(&mut wr, &mut from, &mut pend), &mut gone).await {
                            reader.abort();
                            return;
                        }
                        flush_at = None;
                    } else if flush_at.is_none() {
                        flush_at = Some(tokio::time::Instant::now() + FLUSH_EVERY);
                    }
                }
            }
        }
    }
    if !unless_gone(flush(&mut wr, &mut from, &mut pend), &mut gone).await {
        reader.abort();
        return;
    }
    match result {
        Ok((usage, finish)) => {
            let usage = usage.unwrap_or(Usage { prompt_tokens: 0, completion_tokens: from });
            let mut output = whole.unwrap_or_else(|| reply_commit(&salt_out, &text, &reasoning, &tools));
            if inner.wrong_receipts.load(std::sync::atomic::Ordering::Relaxed) {
                output[0] ^= 1;
            }
            let receipt = Receipt {
                request_id: open.request_id.clone(),
                model_id: open.model_id.clone(),
                route,
                account: setup.grant.account.clone(),
                peer: inner.local_peer.to_string(),
                input: hex32(&input_commit(&salt_in, &open.request)),
                output: hex32(&output),
                usage,
                finish: finish.clone(),
                started,
                ended: now_ms(),
            };
            match Signed::sign(receipt, &setup.key, &inner.net) {
                Ok(receipt) => {
                    let last = Frame::Final { usage, finish: finish.clone(), receipt: Box::new(receipt) };
                    if unless_gone(send(&mut wr, &last), &mut gone).await {
                        Counters::add(&inner.counters.served);
                        record(&inner, first, t0.elapsed(), usage.completion_tokens);
                        if v2 {
                            let output_hash = match whole_hash {
                                Some(h) => h,
                                None => ai_keys::keccak256(&typed_reply_bytes(&text, &reasoning, &tools)),
                            };
                            let ms = |d: Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
                            let work = Work {
                                request_id,
                                model_id: model.model_id,
                                class: &model.class,
                                engine_build: crate::receipts::engine_build(&inner.software, &model.name),
                                request: &open.request,
                                salt_in,
                                salt_out,
                                output_hash,
                                n_in: usage.prompt_tokens,
                                n_out: if whole.is_some() { usage.completion_tokens } else { from },
                                started_at: started,
                                ttft_ms: first.map_or(0, ms),
                                duration_ms: ms(t0.elapsed()),
                                finish: &finish,
                            };
                            let receipt = receipt_of(&work);
                            if let Some(digest) =
                                send_typed(&inner, &peer, &setup.key, receipt, tab.clone(), &mut wr, pq.as_ref()).await
                            {
                                // The request's place is free once its receipt is out.
                                drop(permit.take());
                                if let Some(t) = &tab {
                                    wait_ack(&inner, &peer, t, &digest, &mut paid).await;
                                    send_close(&inner, &peer, t, &mut wr).await;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    log::error!("network: cannot sign a receipt: {e}");
                    let cancel = Frame::Cancel { reason: "the provider couldn't sign the receipt".into() };
                    unless_gone(send(&mut wr, &cancel), &mut gone).await;
                }
            }
        }
        Err(e) => {
            Counters::add(&inner.counters.failed);
            log::warn!("network: {} failed for {peer}: {e}", model.name);
            let cancel = Frame::Cancel { reason: credit.reason(&e) };
            unless_gone(send(&mut wr, &cancel), &mut gone).await;
        }
    }
    let _ = futures::io::AsyncWriteExt::close(&mut wr).await;
    reader.abort();
    drop(permit);
}

/// Signs the typed receipt of a request served on `/6529/ai/2/infer` or
/// later, and sends it right after `final`. Its digest once it went out.
/// With `pq`, on `/6529/ai/3/infer`, the serving key's ML-DSA key signs it
/// too, and the binding goes with it unless the requester holds that key.
async fn send_typed(
    inner: &Arc<Inner>,
    peer: &PeerId,
    key: &Arc<ai_keys::serving::ServingKey>,
    receipt: ai_receipts::typed::AiReceipt,
    tab: Option<Arc<std::sync::Mutex<crate::tabs::ProviderTab>>>,
    wr: &mut (impl futures::io::AsyncWrite + Unpin),
    pq: Option<&PqAsk>,
) -> Option<B32> {
    let signed = match inner.sign_typed(key.clone(), receipt, tab).await {
        Ok(s) => s,
        Err(e) => {
            log::error!("network: no typed receipt for {peer}: {e}");
            return None;
        }
    };
    let digest = signed.receipt.digest(inner.net.id());
    let omit = inner.omit_pq.load(std::sync::atomic::Ordering::Relaxed);
    let pq = pq.filter(|_| !omit).and_then(|ask| match pq_wire(inner, key, &signed.receipt, ask) {
        Ok(w) => Some(w),
        // The Ed25519 receipt still goes, and the requester records it as
        // unchecked: one on /6529/ai/3/infer requires the ML-DSA signature.
        Err(e) => {
            log::error!("network: no ML-DSA signature on {peer}'s receipt: {e}");
            None
        }
    });
    let signed_pq = pq.is_some();
    let sent = send(wr, &Frame::Typed { receipt: signed.wire(), pq }).await;
    if sent && signed_pq {
        Counters::add(&inner.receipts.counts.pq_signed);
    }
    sent.then_some(digest)
}

/// What a requester's `open` on `/6529/ai/3/infer` said of the ML-DSA key:
/// the ID of the one it holds for this serving key, if any.
pub(crate) struct PqAsk {
    pub holds: Option<B32>,
}

/// The ML-DSA signature over a typed receipt, and the binding when the
/// requester doesn't hold the key.
fn pq_wire(
    inner: &Inner,
    key: &ai_keys::serving::ServingKey,
    receipt: &ai_receipts::typed::AiReceipt,
    ask: &PqAsk,
) -> Result<ai_receipts::pq::PqWire, String> {
    let (pq, binding) = inner.pq_key_of(key)?;
    let mut sig = pq.sign_receipt(receipt, inner.net.id())?;
    if inner.wrong_pq.load(std::sync::atomic::Ordering::Relaxed) {
        sig[0] ^= 1;
    }
    Ok(ai_receipts::pq::PqWire {
        alg: ai_receipts::pq::ALGORITHM.into(),
        sig: ai_receipts::pq::b64(&sig),
        binding: (ask.holds != Some(pq.id())).then(|| binding.wire()),
    })
}

/// Waits up to [`RECEIPT_WAIT`] for the requester's `ack` of the typed
/// receipt `digest`, and takes it on `tab`.
async fn wait_ack(
    inner: &Inner,
    peer: &PeerId,
    tab: &std::sync::Mutex<crate::tabs::ProviderTab>,
    digest: &B32,
    paid: &mut tokio::sync::mpsc::Receiver<Frame>,
) {
    match tokio::time::timeout(RECEIPT_WAIT, paid.recv()).await {
        Ok(Some(Frame::Ack { voucher })) => {
            let channels = inner.channels.read().unwrap_or_else(|p| p.into_inner()).clone();
            match crate::tabs::take_recorded(
                channels.as_deref(),
                tab,
                &voucher,
                Some(digest),
                tab_now(inner, chain_tab(tab)),
            ) {
                Ok(()) => Counters::add(&inner.receipts.counts.acks),
                Err(e) => log::info!("network: {peer}'s ack: {e}"),
            }
        }
        Ok(Some(_)) => log::info!("network: {peer} sent a voucher where its ack belongs"),
        Ok(None) => log::debug!("network: {peer} sent no ack"),
        Err(_) => log::info!("network: {peer} sent no ack within {} s", RECEIPT_WAIT.as_secs()),
    }
}

/// "Now" for a provider's tab: on the chain's clock for a tab that is a
/// channel there, since the meter checks its end date; on this computer's
/// otherwise.
fn tab_now(inner: &Inner, chain: bool) -> u64 {
    if chain {
        if let Some(c) = inner.channels.read().unwrap_or_else(|p| p.into_inner()).as_ref() {
            return c.chain_now_ms();
        }
    }
    now_ms()
}

/// Whether a provider's tab is a channel on the chain.
fn chain_tab(tab: &std::sync::Mutex<crate::tabs::ProviderTab>) -> bool {
    tab.lock().unwrap_or_else(|p| p.into_inner()).chain.is_some()
}

/// How long a priced stream waits for a voucher that covers its next token.
const VOUCHER_WAIT: Duration = Duration::from_secs(10);

// A refused voucher matters only if the work already covered runs out.
// Another voucher can cover the reply once the provider saves the file.
#[derive(Default)]
struct CreditWait {
    paused: bool,
    starved: bool,
}

impl CreditWait {
    fn observe(&mut self, taken: &Result<(), String>) {
        match taken {
            Ok(()) => self.paused = false,
            Err(e) if e == crate::tabs::TRY_LATER => self.paused = true,
            Err(_) => {}
        }
    }

    fn reason(&self, error: &str) -> String {
        if self.starved && self.paused {
            crate::tabs::TRY_LATER.into()
        } else {
            format!("the engine failed: {error}")
        }
    }
}

/// Takes a frame that came while the reply streams: a voucher on the tab,
/// kept at once for a chain channel.
fn take_voucher(
    inner: &Inner,
    peer: &PeerId,
    f: Frame,
    tab: Option<&std::sync::Mutex<crate::tabs::ProviderTab>>,
    credit: &mut CreditWait,
) {
    let taken = match (f, tab) {
        (Frame::Voucher { voucher }, Some(t)) => {
            let channels = inner.channels.read().unwrap_or_else(|p| p.into_inner()).clone();
            crate::tabs::take_recorded(channels.as_deref(), t, &voucher, None, tab_now(inner, chain_tab(t)))
        }
        _ => Err("a voucher with no tab, or an ack before the receipt".into()),
    };
    credit.observe(&taken);
    match taken {
        Ok(()) => {
            Counters::add(&inner.receipts.counts.vouchers);
        }
        Err(e) => {
            Counters::add(&inner.receipts.counts.vouchers_refused);
            log::info!("network: {peer}'s voucher: {e}");
        }
    }
}

/// For a tab that is a chain channel: keeps how far it got and its best
/// voucher, then sends the requester a close at what it charged, signed by
/// this computer's wallet, when the wallet can sign.
async fn send_close(
    inner: &Inner,
    peer: &PeerId,
    tab: &std::sync::Mutex<crate::tabs::ProviderTab>,
    wr: &mut (impl futures::io::AsyncWrite + Unpin),
) {
    let Some(channels) = inner.channels.read().unwrap_or_else(|p| p.into_inner()).clone() else { return };
    let Some(close) = crate::tabs::finish_served(channels.as_ref(), tab) else { return };
    let Some(sig) = channels.provider_close(&close) else { return };
    let wire = crate::frames::CloseWire {
        channel_id: hex32(&close.channel_id),
        final_paid: close.final_paid.to_string(),
        valid_until: close.valid_until,
        sig: ai_keys::hex::encode0x(&sig),
    };
    if !send(wr, &Frame::Close { close: wire }).await {
        log::info!("network: {peer} took no close");
    }
}

/// How long a provider tries to tell a requester that its request ends.
const CANCEL_WAIT: Duration = Duration::from_secs(5);

/// Resolves once the requester ends its request.
async fn ended(gone: &mut watch::Receiver<bool>) {
    let _ = gone.wait_for(|g| *g).await;
}

/// Runs the write `w`, unless the requester ends its request first: a
/// requester that stops reading and cancels leaves a write waiting for room
/// that never comes. False when it ended, or the write failed.
async fn unless_gone(w: impl std::future::Future<Output = bool>, gone: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        ok = w => ok,
        _ = ended(gone) => false,
    }
}

async fn flush(wr: &mut (impl futures::io::AsyncWrite + Unpin), from: &mut u64, pend: &mut Pending) -> bool {
    if pend.count == 0 {
        return true;
    }
    let p = std::mem::take(pend);
    let f = Frame::Tokens { from: *from, count: p.count, text: p.text, reasoning: p.reasoning, tools: p.tools };
    *from += u64::from(p.count);
    send(wr, &f).await
}

fn record(inner: &Inner, first: Option<Duration>, total: Duration, tokens: u64) {
    if let Some(f) = first {
        let mut t = lock(&inner.ttfts);
        t.push_back(f.as_millis().min(u128::from(u32::MAX)) as u32);
        while t.len() > 100 {
            t.pop_front();
        }
        let gen = total.saturating_sub(f).as_secs_f64();
        if gen > 0.2 && tokens > 1 {
            let mut r = lock(&inner.rates);
            r.push_back(((tokens - 1) as f64 / gen) as u32);
            while r.len() > 100 {
                r.pop_front();
            }
        }
    }
}

fn percentile(values: &[u32], p: usize) -> u32 {
    if values.is_empty() {
        return 0;
    }
    let mut v = values.to_vec();
    v.sort_unstable();
    v[((v.len() - 1) * p) / 100]
}

/// Answers a quote from `peer`, which holds `waiting` until its request is
/// read and checked.
pub(crate) async fn quote(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let req = match tokio::time::timeout(
        Duration::from_secs(10),
        read_frame::<_, QuoteRequest>(&mut stream, MAX_QUOTE_BYTES),
    )
    .await
    {
        Ok(Ok(r)) => r,
        _ => return,
    };
    let answer = quote_answer(&inner, &peer, &req);
    drop((waiting, req));
    let _ = write_frame(&mut stream, &answer, MAX_QUOTE_BYTES).await;
    let _ = futures::io::AsyncWriteExt::close(&mut stream).await;
}

fn quote_answer(inner: &Inner, peer: &PeerId, req: &QuoteRequest) -> QuoteAnswer {
    let refused = |code: RefuseCode, reason: String| QuoteAnswer::Refused { code, reason };
    let setup = lock(&inner.provider).clone();
    let Some(setup) = setup.filter(|_| *lock(&inner.serving) == Serving::On) else {
        return refused(RefuseCode::Model, "this computer serves no model on the network now".into());
    };
    let account = match (&req.requester, parse32(&req.nonce)) {
        (Some(p), Ok(nonce)) => match prove(inner, p, &nonce, peer) {
            Ok(k) => Some(k.account),
            Err(e) => return refused(RefuseCode::Policy, format!("the account proof: {e}")),
        },
        (Some(_), Err(e)) => return refused(RefuseCode::Policy, format!("the nonce: {e}")),
        (None, _) => None,
    };
    if let Err(e) = inner.policy.check(peer, account.as_ref()) {
        return refused(RefuseCode::Policy, e);
    }
    let want = req.model_id.as_deref().and_then(|m| parse32(m).ok());
    let offers: Vec<Signed<Offer>> = lock(&inner.book)
        .from_key(&setup.key.public(), now_ms())
        .1
        .into_iter()
        .filter(|o| want.is_none_or(|w| parse32(&o.body.model_id).ok() == Some(w)))
        .collect();
    if offers.is_empty() {
        return refused(RefuseCode::Model, "this computer doesn't offer that model".into());
    }
    QuoteAnswer::Offers { offers, running: inner.limiter.running(), max_concurrent: inner.policy.max_concurrent }
}

/// A peer gets at most one answer on `/6529/ai/1/docs` this often: each
/// answer can be 144 KiB for a request of a few bytes.
const DOCS_EVERY: Duration = Duration::from_secs(1);

/// What `/6529/ai/1/docs` answers at `now`: this computer's own document
/// and offers while it has a provider setup, and nothing else.
pub(crate) fn own_docs(inner: &Inner, now: u64) -> DocsAnswer {
    if let Some(a) = lock(&inner.docs_answer).clone() {
        return a;
    }
    let key = lock(&inner.provider).as_ref().map(|s| s.key.public());
    let Some(key) = key else { return DocsAnswer::default() };
    let (doc, offers) = lock(&inner.book).from_key(&key, now);
    match doc {
        Some(doc) => DocsAnswer { doc: Some(doc), offers },
        None => DocsAnswer::default(),
    }
}

/// The largest docs request.
pub(crate) const MAX_DOCS_REQUEST: usize = 1024;

/// Answers `/6529/ai/1/docs` with this computer's own document and offers.
/// The request holds `waiting` until it is read.
pub(crate) async fn docs(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let read =
        tokio::time::timeout(Duration::from_secs(10), read_frame::<_, DocsRequest>(&mut stream, MAX_DOCS_REQUEST));
    match read.await {
        Ok(Ok(_)) => {}
        _ => return,
    }
    drop(waiting);
    {
        let mut peers = lock(&inner.peers);
        let Some(p) = peers.get_mut(&peer) else { return };
        if p.docs_answered.is_some_and(|t| t.elapsed() < DOCS_EVERY) {
            log::debug!("network: {peer} asked for documents again within {} s", DOCS_EVERY.as_secs());
            return;
        }
        p.docs_answered = Some(Instant::now());
    }
    let answer = own_docs(&inner, now_ms());
    log::debug!(
        "network: sending {peer} {} and {} offers",
        if answer.doc.is_some() { "this computer's document" } else { "no document" },
        answer.offers.len()
    );
    // A document of at most 16 KiB and its 64 offers of 2 KiB each fit
    // within MAX_DOCS_ANSWER, so nothing is cut.
    let _ = write_frame(&mut stream, &answer, MAX_DOCS_ANSWER).await;
    let _ = futures::io::AsyncWriteExt::close(&mut stream).await;
}

/// The authorization a provider's document carries: the one signed here,
/// or the one the book prefers if it also lists this computer's key.
fn current_grant(inner: &Inner, setup: &ProviderSetup) -> Result<GrantProof, String> {
    let mine = setup.grant.verify(&inner.net)?;
    let latest = lock(&inner.book).latest_grant(&mine.account);
    if let Some(l) = latest {
        let v = l.verify(&inner.net)?;
        if crate::grant::outranks(v.auth_version, &v.keys, mine.auth_version, &mine.keys) {
            if !v.lists(&setup.key.public()) {
                return Err(format!(
                    "authorization {} of {} leaves this computer's key out. It serves nothing until one lists it",
                    v.auth_version, v.account
                ));
            }
            return Ok(l);
        }
    }
    Ok(setup.grant.clone())
}

/// Signs this computer's document and offers when its setup changes, and
/// again every `publish_every`, for `/6529/ai/1/docs` to answer with.
pub(crate) async fn publisher(inner: Arc<Inner>, mut stop: watch::Receiver<bool>) {
    let mut last_doc: Option<(u64, ProviderDoc)> = None;
    let mut last_offer: HashMap<B32, u64> = HashMap::new();
    let every = inner.timing.publish_every;
    loop {
        let setup = lock(&inner.provider).clone();
        let mut wait = every;
        match setup {
            // Net::set_provider and set_waiting say why. The last document
            // is kept, so the next one waits the minute the book asks for.
            None => {}
            Some(setup) => match publish_once(&inner, &setup, &mut last_doc, &mut last_offer) {
                Ok(Some(retry)) => wait = retry,
                Ok(None) => {}
                Err(e) => {
                    log::warn!("network: not serving: {e}");
                    *lock(&inner.serving) = Serving::Waiting(e);
                }
            },
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = inner.republish.notified() => {
                // Let a burst of changes settle into one document.
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// The addresses a provider's document gives: its onion service's from
/// `listen`, first so the cap of 16 never drops it, then the direct ones,
/// `announce` or else the direct addresses in `listen`. On Tor there are no
/// direct ones, `allow_direct` or not.
pub(crate) fn doc_addrs(
    listen: &[libp2p::Multiaddr],
    announce: &[libp2p::Multiaddr],
    dialing: &crate::transport::Dialing,
) -> (Vec<libp2p::Multiaddr>, Vec<libp2p::Multiaddr>) {
    use crate::onion::is_onion;
    let onion: Vec<libp2p::Multiaddr> = listen.iter().filter(|a| is_onion(a)).cloned().collect();
    let direct = if !dialing.listens_direct() {
        Vec::new()
    } else if announce.is_empty() {
        listen.iter().filter(|a| !is_onion(a)).cloned().collect()
    } else {
        announce.iter().filter(|a| !is_onion(a)).cloned().collect()
    };
    (onion, direct)
}

/// One round of signing. Returns when to try again, if sooner than the
/// usual interval.
fn publish_once(
    inner: &Inner,
    setup: &ProviderSetup,
    last_doc: &mut Option<(u64, ProviderDoc)>,
    last_offer: &mut HashMap<B32, u64>,
) -> Result<Option<Duration>, String> {
    let grant = current_grant(inner, setup)?;
    let now = now_ms();
    let (onion, direct) = doc_addrs(&lock(&inner.listen), &inner.announce, &inner.dialing);
    let addrs: Vec<String> = onion.iter().chain(&direct).map(ToString::to_string).collect();
    let models: Vec<DocModel> = setup
        .models
        .iter()
        .map(|m| DocModel { name: m.name.clone(), model_id: hex32(&m.model_id), class: m.class.clone() })
        .collect();
    let mut offers: Vec<String> = if models.is_empty() { vec![] } else { vec![INFERENCE.into()] };
    let services = lock(&inner.ext.services).clone();
    offers.extend(SERVICE_OFFERS.iter().filter(|o| services.makes(o)).map(|o| o.to_string()));
    let addrs: Vec<String> = addrs.into_iter().take(crate::doc::MAX_ADDRS).collect();
    // Kubo takes connections directly, so a computer on Tor gives no Kubo
    // address: it would be this computer's IP address.
    let ipfs_addrs = match &services.ipfs {
        Some(kubo) if services.makes(crate::services::IPFS) && inner.dialing.listens_direct() => {
            let direct: Vec<String> = direct.iter().map(ToString::to_string).collect();
            kubo.addrs(&direct)
        }
        _ => Vec::new(),
    };
    let isolation =
        services.isolation.iter().filter(|(o, _)| offers.contains(o)).map(|(o, k)| (o.clone(), *k)).collect();
    let mut body = ProviderDoc {
        version: now,
        expires: now + LIFETIME_MS,
        grant: grant.clone(),
        peer: inner.local_peer.to_string(),
        addrs,
        offers,
        ipfs_addrs,
        isolation,
        models,
        upstreams: setup.upstreams.clone(),
        require_account: inner.policy.requires_account(),
        software: inner.software.clone(),
    };
    let offers_any = !body.offers.is_empty();
    let changed = last_doc.as_ref().is_none_or(|(_, d)| {
        d.grant != body.grant
            || d.addrs != body.addrs
            || d.models != body.models
            || d.upstreams != body.upstreams
            || d.offers != body.offers
            || d.ipfs_addrs != body.ipfs_addrs
            || d.isolation != body.isolation
    });
    let due = last_doc.as_ref().is_none_or(|(at, _)| now >= at + inner.timing.publish_every.as_millis() as u64);
    if changed || due {
        if let Some((at, d)) = last_doc.as_ref() {
            // The book takes one document a minute from a key, unless it
            // carries a newer authorization.
            let soonest = at + DOC_INTERVAL_MS;
            if now < soonest && d.grant.auth_version == grant.auth_version {
                return Ok(Some(Duration::from_millis(soonest - now + 50)));
            }
        }
        let signed = Signed::sign(body.clone(), &setup.key, &inner.net)?;
        let bytes = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
        if bytes.len() > crate::MAX_DOC_BYTES {
            return Err(format!(
                "this computer's provider document is {} bytes, over the {} a requester takes: offer fewer models",
                bytes.len(),
                crate::MAX_DOC_BYTES
            ));
        }
        match lock(&inner.book).accept_doc(signed, now) {
            Verdict::Accept => {}
            Verdict::Ignore(e) | Verdict::Reject(e) => return Err(format!("this computer's own document: {e}")),
        }
        log::info!(
            "network: signed this computer's document for {} with {} models{}",
            grant.account,
            body.models.len(),
            match body.offers.iter().filter(|o| *o != INFERENCE).cloned().collect::<Vec<_>>() {
                v if v.is_empty() => String::new(),
                v => format!(", offering {}", v.join(", ")),
            }
        );
        body.version = now;
        *last_doc = Some((now, body));
        last_offer.retain(|id, _| setup.models.iter().any(|m| m.model_id == *id));
    }
    *lock(&inner.serving) = if !offers_any {
        Serving::Waiting("no model to offer is ready, and no other offer runs".into())
    } else {
        Serving::On
    };
    let ttft = percentile(&lock(&inner.ttfts).iter().copied().collect::<Vec<_>>(), 95);
    let rate = percentile(&lock(&inner.rates).iter().copied().collect::<Vec<_>>(), 50);
    let prices = *lock(&inner.prices);
    for m in &setup.models {
        if last_offer.get(&m.model_id).is_some_and(|at| now < at + OFFER_INTERVAL_MS) {
            continue;
        }
        let offer = Offer {
            account: grant.account.clone(),
            peer: inner.local_peer.to_string(),
            model: m.name.clone(),
            model_id: hex32(&m.model_id),
            class: m.class.clone(),
            modality: m.modality.clone(),
            max_context: m.max_context,
            max_concurrent: inner.policy.max_concurrent,
            ttft_p95_ms: ttft,
            tokens_per_sec: rate,
            require_account: inner.policy.requires_account(),
            issued: now,
            valid_until: now + LIFETIME_MS,
            price_in_per_m: crate::doc::price_text(prices.in_per_m),
            price_out_per_m: crate::doc::price_text(prices.out_per_m),
        };
        let signed = Signed::sign(offer, &setup.key, &inner.net)?;
        let bytes = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
        if bytes.len() > crate::MAX_OFFER_BYTES {
            log::warn!(
                "network: the offer for {} is {} bytes, over {}; not sent",
                m.name,
                bytes.len(),
                crate::MAX_OFFER_BYTES
            );
            continue;
        }
        match lock(&inner.book).accept_offer(signed, now) {
            Verdict::Accept => {
                last_offer.insert(m.model_id, now);
            }
            Verdict::Ignore(e) | Verdict::Reject(e) => log::warn!("network: this computer's offer for {}: {e}", m.name),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Dialing, Transport};

    #[test]
    fn only_credit_lost_to_a_pause_gets_retry_advice() {
        let mut credit = CreditWait::default();
        credit.observe(&Err(crate::tabs::TRY_LATER.into()));
        assert_eq!(credit.reason("stopped"), "the engine failed: stopped");
        credit.starved = true;
        assert_eq!(credit.reason("stopped"), crate::tabs::TRY_LATER);
        credit.observe(&Ok(()));
        assert_eq!(credit.reason("stopped"), "the engine failed: stopped");
        credit.observe(&Err("wrong key".into()));
        assert_eq!(credit.reason("stopped"), "the engine failed: stopped");
    }

    const ONION: &str = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
    const TCP: &str = "/ip4/198.51.100.7/tcp/4529";
    const QUIC: &str = "/ip4/198.51.100.7/udp/4529/quic-v1";

    fn a(list: &[&str]) -> Vec<libp2p::Multiaddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    /// On Tor the document gives the onion address alone; on both, the
    /// onion address first, then the announced or the listened ones; on
    /// direct, the direct ones.
    #[test]
    fn the_document_gives_the_onion_address_on_tor() {
        let listen = a(&[TCP, ONION, QUIC]);
        let announce = a(&["/ip4/203.0.113.9/tcp/4529"]);
        let on = |transport, allow_direct, announce: &[libp2p::Multiaddr]| {
            let (o, d) = doc_addrs(&listen, announce, &Dialing { transport, allow_direct });
            o.into_iter().chain(d).map(|x| x.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(on(Transport::Tor, false, &announce), [ONION]);
        assert_eq!(on(Transport::Tor, true, &[]), [ONION], "allow_direct never publishes a direct address");
        assert_eq!(on(Transport::Both, false, &announce), [ONION, "/ip4/203.0.113.9/tcp/4529"]);
        assert_eq!(on(Transport::Both, false, &[]), [ONION, TCP, QUIC]);
        let (o, d) = doc_addrs(&a(&[TCP]), &[], &Dialing { transport: Transport::Direct, allow_direct: false });
        assert!(o.is_empty());
        assert_eq!(d, a(&[TCP]));
    }
}
