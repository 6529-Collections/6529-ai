//! Whom a provider serves, and how much (the specification's section 4.5,
//! without payment).
//!
//! Without vouchers every request is free, so a provider limits who it
//! serves by account and by peer, and how much each one takes:
//! - a denylist of accounts and of peers, which always wins;
//! - an allowlist of accounts and of peers: when either is set, only those
//!   are served;
//! - `require_account`: only requesters that prove an account are served.
//!   An allowlist of accounts sets it;
//! - requests at once, in all and per requester;
//! - requests a minute per requester.
//!
//! A requester is its account when it proves one, else its peer. A peer is
//! cheap to make again, so the per-peer limits slow one connection and
//! stop no one who changes peers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_keys::Address;
use libp2p::PeerId;

use crate::frames::RefuseCode;

/// What a provider allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub allow_accounts: HashSet<Address>,
    pub deny_accounts: HashSet<Address>,
    pub allow_peers: HashSet<PeerId>,
    pub deny_peers: HashSet<PeerId>,
    pub require_account: bool,
    /// Requests at once, in all.
    pub max_concurrent: u32,
    /// Requests at once from one requester.
    pub max_concurrent_each: u32,
    /// Requests a minute from one requester.
    pub requests_per_minute: u32,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            allow_accounts: HashSet::new(),
            deny_accounts: HashSet::new(),
            allow_peers: HashSet::new(),
            deny_peers: HashSet::new(),
            require_account: false,
            max_concurrent: 8,
            max_concurrent_each: 2,
            requests_per_minute: 30,
        }
    }
}

impl Policy {
    /// Whether requesters must prove an account: set, or implied by an
    /// allowlist of accounts.
    pub fn requires_account(&self) -> bool {
        self.require_account || !self.allow_accounts.is_empty()
    }

    /// Whether the lists let this requester in.
    ///
    /// # Errors
    ///
    /// The reason it may not, in words the requester sees.
    pub fn check(&self, peer: &PeerId, account: Option<&Address>) -> Result<(), String> {
        if self.deny_peers.contains(peer) {
            return Err("this provider doesn't serve this peer".into());
        }
        if let Some(a) = account {
            if self.deny_accounts.contains(a) {
                return Err(format!("this provider doesn't serve {a}"));
            }
        }
        if self.requires_account() && account.is_none() && !self.allow_peers.contains(peer) {
            return Err("this provider serves only requesters that prove their account".into());
        }
        let listed = !self.allow_accounts.is_empty() || !self.allow_peers.is_empty();
        if listed {
            let by_account = account.is_some_and(|a| self.allow_accounts.contains(a));
            if !by_account && !self.allow_peers.contains(peer) {
                return Err("this provider serves only the accounts and peers it lists".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Who {
    Peer(PeerId),
    Account(Address),
}

#[derive(Default)]
struct Use {
    running: u32,
    window: Option<Instant>,
    in_window: u32,
}

#[derive(Default)]
struct Counts {
    running: u32,
    each: HashMap<Who, Use>,
}

/// The requests running now, and each requester's last minute.
#[derive(Clone, Default)]
pub struct Limiter {
    counts: Arc<Mutex<Counts>>,
}

/// One admitted request; dropping it frees its place.
pub struct Permit {
    counts: Arc<Mutex<Counts>>,
    who: Who,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        c.running = c.running.saturating_sub(1);
        if let Some(u) = c.each.get_mut(&self.who) {
            u.running = u.running.saturating_sub(1);
        }
    }
}

impl Limiter {
    /// Requests running now.
    pub fn running(&self) -> u32 {
        self.counts.lock().unwrap_or_else(|e| e.into_inner()).running
    }

    /// Admits one request from `peer`, or `account` when it proved one,
    /// under `policy`'s lists and limits.
    ///
    /// # Errors
    ///
    /// The refusal's code and reason.
    pub fn admit(
        &self,
        policy: &Policy,
        peer: &PeerId,
        account: Option<&Address>,
    ) -> Result<Permit, (RefuseCode, String)> {
        policy.check(peer, account).map_err(|e| (RefuseCode::Policy, e))?;
        let who = account.map_or(Who::Peer(*peer), |a| Who::Account(*a));
        let mut c = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if c.running >= policy.max_concurrent {
            return Err((RefuseCode::Capacity, format!("this provider runs {} requests now, its most", c.running)));
        }
        let now = Instant::now();
        // Forget requesters that are idle and past their window, so the
        // table stays as large as the last minute's requesters.
        c.each
            .retain(|_, u| u.running > 0 || u.window.is_some_and(|w| now.duration_since(w) < Duration::from_secs(60)));
        let u = c.each.entry(who).or_default();
        if u.running >= policy.max_concurrent_each {
            return Err((
                RefuseCode::Capacity,
                format!("{} of your requests run here now, the most it takes from one requester", u.running),
            ));
        }
        if u.window.is_none_or(|w| now.duration_since(w) >= Duration::from_secs(60)) {
            u.window = Some(now);
            u.in_window = 0;
        }
        if u.in_window >= policy.requests_per_minute {
            return Err((
                RefuseCode::Capacity,
                format!("you sent {} requests in the last minute, the most this provider takes", u.in_window),
            ));
        }
        u.in_window += 1;
        u.running += 1;
        c.running += 1;
        Ok(Permit { counts: self.counts.clone(), who })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    fn peer() -> PeerId {
        Keypair::generate_ed25519().public().to_peer_id()
    }

    #[test]
    fn lists_decide_first() {
        let (p, q) = (peer(), peer());
        let (a, b) = (Address([1; 20]), Address([2; 20]));
        let mut pol = Policy::default();
        assert!(pol.check(&p, None).is_ok(), "open by default");
        pol.deny_accounts.insert(a);
        assert!(pol.check(&p, Some(&a)).is_err());
        assert!(pol.check(&p, Some(&b)).is_ok());
        assert!(pol.check(&p, None).is_ok(), "a requester that proves nothing isn't on the denylist");
        pol.require_account = true;
        assert!(pol.check(&p, None).is_err());
        pol.require_account = false;
        pol.allow_accounts.insert(b);
        assert!(pol.requires_account());
        assert!(pol.check(&p, Some(&b)).is_ok());
        assert!(pol.check(&p, Some(&Address([3; 20]))).is_err());
        assert!(pol.check(&p, None).is_err());
        pol.allow_peers.insert(q);
        assert!(pol.check(&q, None).is_ok(), "a listed peer");
        pol.deny_peers.insert(q);
        assert!(pol.check(&q, Some(&b)).is_err(), "the denylist wins");
    }

    #[test]
    fn limits_count_running_and_per_minute() {
        let pol = Policy { max_concurrent: 3, max_concurrent_each: 2, requests_per_minute: 3, ..Policy::default() };
        let l = Limiter::default();
        let (p, q) = (peer(), peer());
        let a = l.admit(&pol, &p, None).unwrap();
        let _b = l.admit(&pol, &p, None).unwrap();
        assert_eq!(l.admit(&pol, &p, None).err().unwrap().0, RefuseCode::Capacity, "two at once from one");
        let _c = l.admit(&pol, &q, None).unwrap();
        assert_eq!(l.running(), 3);
        assert!(l.admit(&pol, &q, None).is_err(), "three at once in all");
        drop(a);
        assert_eq!(l.running(), 2);
        let _d = l.admit(&pol, &p, None).unwrap();
        drop(_d);
        let e = l.admit(&pol, &p, None).err().unwrap();
        assert!(e.1.contains("in the last minute"), "{}", e.1);
    }
}
