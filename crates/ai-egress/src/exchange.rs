//! One request in flight, and the body wrapper that measures, hashes and
//! keeps what passes through it.
//!
//! The record is written when the last holder of the exchange lets go: the
//! handler, the request body and the response body, or the tunnel task. So
//! the line lands once both bodies are done, however the request ends.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};
use std::time::Instant;

use hyper::body::{Body, Bytes, Frame, SizeHint};
use sha2::{Digest, Sha256};

use crate::clients::Client;
use crate::policy::Refusal;
use crate::records::{hex, BodyWriter, Record, TlsHandling};
use crate::{lock, now_ms, BoxError};

pub(crate) const CUT_BYTE_CAP: &str = "bytes per day exceeded";
pub(crate) const CUT_ABANDONED: &str = "abandoned before the end";
pub(crate) const CUT_ERROR: &str = "connection error";
/// Why a connection closed when its session's access to the proxy ended:
/// the same words as the refusal.
pub(crate) const CUT_ACCESS_ENDED: &str = "the session's access to the proxy ended";

#[derive(Debug)]
pub(crate) struct Exchange {
    pub(crate) client: Arc<Client>,
    started: Instant,
    pending: Mutex<Pending>,
}

#[derive(Debug, Default)]
struct Pending {
    rec: Record,
    up_kept: bool,
    down_kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leg {
    Up,
    Down,
}

impl Exchange {
    pub(crate) fn new(
        client: Arc<Client>,
        time_ms: u64,
        method: &str,
        host: &str,
        port: u16,
        path: Option<String>,
    ) -> Arc<Exchange> {
        let rec = Record {
            session: client.id.to_string(),
            time_ms,
            method: method.to_string(),
            host: host.to_string(),
            port,
            path,
            egress_provider: client.exit().map(|e| e.name().to_string()),
            ..Record::default()
        };
        client.exchange_opened();
        Arc::new(Exchange {
            client,
            started: Instant::now(),
            pending: Mutex::new(Pending { rec, ..Pending::default() }),
        })
    }

    pub(crate) fn set_status(&self, status: u16) {
        lock(&self.pending).rec.status = status;
    }

    pub(crate) fn set_route(&self, name: &str) {
        lock(&self.pending).rec.route = Some(name.to_string());
    }

    /// Called once the secret is about to leave, so a request refused
    /// before then carries no hash.
    pub(crate) fn set_credential(&self, sha256: String) {
        lock(&self.pending).rec.credential_sha256 = Some(sha256);
    }

    pub(crate) fn set_tls(&self, handling: Option<TlsHandling>, reason: Option<&str>) {
        let mut p = lock(&self.pending);
        p.rec.tls = handling;
        p.rec.tls_reason = reason.map(str::to_string);
    }

    pub(crate) fn refuse(&self, r: Refusal) {
        let mut p = lock(&self.pending);
        p.rec.status = r.status();
        p.rec.refused = Some(r.reason().to_string());
    }

    pub(crate) fn fail(&self, status: u16, why: &str) {
        let mut p = lock(&self.pending);
        p.rec.status = status;
        p.rec.cut = Some(why.to_string());
    }

    pub(crate) fn tunnel_done(&self, up: u64, down: u64, cut: Option<&str>) {
        let mut p = lock(&self.pending);
        p.rec.bytes_up = up;
        p.rec.bytes_down = down;
        if p.rec.cut.is_none() {
            p.rec.cut = cut.map(str::to_string);
        }
    }

    fn leg_done(&self, leg: Leg, bytes: u64, sha256: String, kept: bool, cut: Option<&str>) {
        let mut p = lock(&self.pending);
        match leg {
            Leg::Up => {
                p.rec.bytes_up = bytes;
                p.rec.request_sha256 = Some(sha256);
                p.up_kept = kept;
            }
            Leg::Down => {
                p.rec.bytes_down = bytes;
                p.rec.response_sha256 = Some(sha256);
                p.down_kept = kept;
            }
        }
        if p.rec.cut.is_none() {
            p.rec.cut = cut.map(str::to_string);
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        let p = std::mem::take(self.pending.get_mut().unwrap_or_else(|e| e.into_inner()));
        let mut rec = p.rec;
        rec.duration_ms = self.started.elapsed().as_millis() as u64;
        rec.bodies_kept = p.up_kept && p.down_kept;
        rec.request_kept = p.up_kept;
        rec.response_kept = p.down_kept;
        // A failed write marks the log failed, and the proxy then refuses
        // the session's traffic; there is no one to return the error to here.
        let _ = self.client.log.append(rec);
        self.client.exchange_written();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum TapState {
    Open,
    /// The cap allowed only part of a frame and that part went out. The
    /// next poll yields once so hyper flushes it, and the one after ends
    /// the body with an error; ending it cleanly would make a chunked
    /// response look complete.
    CapReached {
        flushed: bool,
    },
    Done,
}

/// How much of a session's bodies the proxy keeps: of one body, and of all
/// the session's.
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeepLimits {
    pub(crate) body: u64,
    pub(crate) session: u64,
}

/// Wraps a request or response body.
pub(crate) struct TapBody<B> {
    inner: B,
    leg: Leg,
    exchange: Arc<Exchange>,
    hasher: Sha256,
    bytes: u64,
    keep: Option<BodyWriter>,
    limits: KeepLimits,
    /// Bytes of this body counted against the session's kept bytes.
    reserved: u64,
    state: TapState,
}

impl<B> TapBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    pub(crate) fn new(
        inner: B,
        leg: Leg,
        exchange: Arc<Exchange>,
        keep: Option<BodyWriter>,
        limits: KeepLimits,
    ) -> Self {
        let mut tap = TapBody {
            inner,
            leg,
            exchange,
            hasher: Sha256::new(),
            bytes: 0,
            keep,
            limits,
            reserved: 0,
            state: TapState::Open,
        };
        // hyper never polls a body that says it has ended, so an empty one
        // is finished here or it would look abandoned.
        if tap.inner.is_end_stream() {
            tap.finish(None);
        }
        tap
    }
}

impl<B> TapBody<B> {
    fn observe(&mut self, data: &[u8]) {
        self.hasher.update(data);
        self.bytes += data.len() as u64;
        if self.bytes > self.limits.body {
            self.stop_keeping();
        }
        if self.keep.is_some() {
            // The session's limit counts each byte before it is written, so
            // bodies kept at once can't pass it together.
            let log = &self.exchange.client.log;
            if log.reserve_kept(data.len() as u64, self.limits.session) {
                self.reserved += data.len() as u64;
            } else {
                self.stop_keeping();
            }
        }
        if let Some(w) = self.keep.as_mut() {
            // Writes go to local disk in small pieces; blocking here is
            // cheaper than handing each frame to another task.
            if w.write(data).is_err() {
                self.stop_keeping();
            }
        }
    }

    /// Drops what was kept of this body, its temporary file and its count
    /// against the session's limit.
    fn stop_keeping(&mut self) {
        self.keep = None;
        self.exchange.client.log.release_kept(std::mem::take(&mut self.reserved));
    }

    fn finish(&mut self, cut: Option<&str>) {
        if self.state == TapState::Done {
            return;
        }
        self.state = TapState::Done;
        let sha = hex(&std::mem::take(&mut self.hasher).finalize());
        // A cut body is still kept: its hash names exactly the bytes that
        // went through, which is what a replay needs.
        let kept = match self.keep.take() {
            Some(w) => w.finish(&sha).is_ok(),
            None => false,
        };
        if !kept {
            self.stop_keeping();
        }
        self.exchange.leg_done(self.leg, self.bytes, sha, kept, cut);
    }
}

fn cap_error() -> BoxError {
    Box::new(io::Error::other(CUT_BYTE_CAP))
}

impl<B> Body for TapBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        match this.state {
            TapState::Done => return Poll::Ready(None),
            TapState::CapReached { flushed: false } => {
                this.state = TapState::CapReached { flushed: true };
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            TapState::CapReached { flushed: true } => {
                this.finish(Some(CUT_BYTE_CAP));
                return Poll::Ready(Some(Err(cap_error())));
            }
            TapState::Open => {}
        }
        match ready!(Pin::new(&mut this.inner).poll_frame(cx)) {
            None => {
                this.finish(None);
                Poll::Ready(None)
            }
            Some(Err(e)) => {
                this.finish(Some(CUT_ERROR));
                Poll::Ready(Some(Err(e.into())))
            }
            Some(Ok(frame)) => match frame.into_data() {
                Ok(mut data) => {
                    let want = data.len() as u64;
                    let granted = this.exchange.client.take_bytes(want, now_ms());
                    if granted < want {
                        data.truncate(granted as usize);
                        if data.is_empty() {
                            this.finish(Some(CUT_BYTE_CAP));
                            return Poll::Ready(Some(Err(cap_error())));
                        }
                        this.state = TapState::CapReached { flushed: false };
                    }
                    this.observe(&data);
                    // hyper may stop polling once the inner body says it
                    // has ended, so finish now rather than on a later poll.
                    if this.state == TapState::Open && this.inner.is_end_stream() {
                        this.finish(None);
                    }
                    Poll::Ready(Some(Ok(Frame::data(data))))
                }
                // Trailers carry no body bytes.
                Err(frame) => Poll::Ready(Some(Ok(frame))),
            },
        }
    }

    fn is_end_stream(&self) -> bool {
        match self.state {
            TapState::Done => true,
            TapState::CapReached { .. } => false,
            TapState::Open => self.inner.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl<B> Drop for TapBody<B> {
    fn drop(&mut self) {
        let cut = match self.state {
            TapState::Done => return,
            TapState::CapReached { .. } => CUT_BYTE_CAP,
            TapState::Open => CUT_ABANDONED,
        };
        self.finish(Some(cut));
    }
}
