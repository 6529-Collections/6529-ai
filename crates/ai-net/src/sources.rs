//! Where the providers list comes from. A [`ProviderSource`] gives
//! [`ProviderEntry`]s: the config's `providers`, the ones the page added,
//! and later the 6529 chain's provider records. [`Providers`] puts every
//! source's entries together, each identical entry once, leaves out the
//! ones the page removed on this computer, and [`Providers::follow`] keeps a
//! running host's list in step with them, with no restart
//! ([`crate::Net::set_providers`]).
//!
//! A source that can't be read keeps its last entries on the list, and its
//! [`SourceView`] says why, so a chain node that stops answering doesn't
//! empty the list.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use futures::future::select_all;
use futures::FutureExt as _;
use libp2p::multiaddr::Protocol;
use serde::Serialize;
use tokio::sync::watch;

use crate::host::lock;
use crate::{Net, ProviderEntry};

/// The most providers on the list, from every source together. Past it, the
/// later entries are left out, and the source's [`SourceView`] says so.
pub const MAX_PROVIDERS: usize = 256;
/// The longest problem a [`SourceView`] gives, in characters.
const MAX_PROBLEM: usize = 300;

/// Where an entry on the providers list came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// `providers` in the config's `[network]`.
    Config,
    /// Added on the page, and kept in `network.json` in the data folder.
    Page,
    /// The 6529 chain's provider records.
    Chain,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Source::Config => "config",
            Source::Page => "page",
            Source::Chain => "chain",
        })
    }
}

/// A source of providers to use.
pub trait ProviderSource: Send + Sync + 'static {
    /// Which source it is.
    fn source(&self) -> Source;

    /// The providers it gives now: what it holds, without waiting on the
    /// network, since the page's every read of the network asks for them.
    /// An entry whose contact [`ProviderEntry::check`] refuses is left out
    /// of the list, and the source's problem says so.
    ///
    /// # Errors
    ///
    /// Why it can't give them now, in words the page shows. The list then
    /// keeps this source's last entries.
    fn entries(&self) -> Result<Vec<ProviderEntry>, String>;

    /// Changes whenever [`ProviderSource::entries`] would answer
    /// differently.
    fn changed(&self) -> watch::Receiver<u64>;
}

/// A list that changes only when [`ListSource::set`] changes it: the
/// config's, which never does, and the page's.
pub struct ListSource {
    source: Source,
    entries: Mutex<Vec<ProviderEntry>>,
    tx: watch::Sender<u64>,
}

impl ListSource {
    pub fn new(source: Source, entries: Vec<ProviderEntry>) -> Arc<ListSource> {
        Arc::new(ListSource { source, entries: Mutex::new(entries), tx: watch::channel(0).0 })
    }

    /// Its entries now.
    pub fn get(&self) -> Vec<ProviderEntry> {
        lock(&self.entries).clone()
    }

    /// Puts `entries` in its list's place, and tells whoever follows it.
    pub fn set(&self, entries: Vec<ProviderEntry>) {
        *lock(&self.entries) = entries;
        self.tx.send_modify(|n| *n = n.wrapping_add(1));
    }
}

impl ProviderSource for ListSource {
    fn source(&self) -> Source {
        self.source
    }

    fn entries(&self) -> Result<Vec<ProviderEntry>, String> {
        Ok(self.get())
    }

    fn changed(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }
}

/// The key the page removes an entry by: the peer ID its contact names, or
/// else its contact addresses, joined by spaces.
pub fn entry_key(e: &ProviderEntry) -> String {
    match e.peer() {
        Some(p) => p.to_string(),
        None => e
            .contact
            .iter()
            .map(|a| a.iter().filter(|p| !matches!(p, Protocol::P2p(_))).collect::<libp2p::Multiaddr>().to_string())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// What the page shows of one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    pub source: Source,
    /// The entries it gives that are on the list.
    pub entries: u32,
    /// The entries it gives that the page removed on this computer.
    pub removed: u32,
    /// Why it can't be read now, or why some of its entries are left out.
    pub problem: Option<String>,
}

/// Every source's entries, as the providers list takes them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Combined {
    /// The list: each source's entries in turn, each identical entry once,
    /// under the first source that gave it, without the removed ones.
    pub entries: Vec<(ProviderEntry, Source)>,
    /// The entries the page removed on this computer, from any source.
    pub removed: Vec<(ProviderEntry, Source)>,
    pub sources: Vec<SourceView>,
}

/// The sources, the keys of the entries the page removed, and each
/// source's last entries that it gave.
pub struct Providers {
    sources: Vec<Arc<dyn ProviderSource>>,
    removed: Mutex<BTreeSet<String>>,
    last: Mutex<Vec<Vec<ProviderEntry>>>,
    /// Bumped by [`Providers::set_removed`].
    tx: watch::Sender<u64>,
}

impl Providers {
    pub fn new(sources: Vec<Arc<dyn ProviderSource>>, removed: BTreeSet<String>) -> Arc<Providers> {
        let last = vec![Vec::new(); sources.len()];
        Arc::new(Providers { sources, removed: Mutex::new(removed), last: Mutex::new(last), tx: watch::channel(0).0 })
    }

    /// The keys of the entries the page removed, as [`entry_key`] makes them.
    pub fn removed(&self) -> BTreeSet<String> {
        lock(&self.removed).clone()
    }

    /// The sources whose last entries give one with the key `key`, as
    /// [`entry_key`] makes it, the removed ones included.
    pub fn given_by(&self, key: &str) -> Vec<Source> {
        let _ = self.current();
        let last = lock(&self.last);
        let mut out: Vec<Source> = self
            .sources
            .iter()
            .zip(last.iter())
            .filter(|(_, entries)| entries.iter().any(|e| entry_key(e) == key))
            .map(|(s, _)| s.source())
            .collect();
        out.dedup();
        out
    }

    /// Leaves out the entries whose keys `keys` holds, from now on.
    pub fn set_removed(&self, keys: BTreeSet<String>) {
        *lock(&self.removed) = keys;
        self.tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Every source's entries now.
    pub fn current(&self) -> Combined {
        let removed = self.removed();
        // Read without the lock, so one source's read holds up no other.
        let read: Vec<Result<Vec<ProviderEntry>, String>> = self.sources.iter().map(|s| s.entries()).collect();
        let mut last = lock(&self.last);
        let mut out = Combined::default();
        for (i, (s, r)) in self.sources.iter().zip(read).enumerate() {
            let source = s.source();
            let mut problem = None;
            match r {
                Ok(e) => last[i] = e,
                Err(why) => problem = Some(why),
            }
            let (mut entries, mut gone, mut over) = (0u32, 0u32, 0u32);
            let mut refused: Option<(u32, String)> = None;
            for e in &last[i] {
                if let Err(why) = e.check() {
                    let r = refused.get_or_insert((0, why));
                    r.0 += 1;
                    continue;
                }
                if removed.contains(&entry_key(e)) {
                    if !out.removed.iter().any(|(r, _)| r == e) {
                        out.removed.push((e.clone(), source));
                    }
                    gone += 1;
                } else if out.entries.iter().any(|(k, _)| k == e) {
                    entries += 1;
                } else if out.entries.len() >= MAX_PROVIDERS {
                    over += 1;
                } else {
                    out.entries.push((e.clone(), source));
                    entries += 1;
                }
            }
            let mut add =
                |left: String| problem = Some(problem.take().map_or(left.clone(), |p| format!("{p}; {left}")));
            if let Some((n, why)) = refused {
                add(format!("{n} of its providers are left out, as their contacts can't be used: {why}"));
            }
            if over > 0 {
                add(format!("{over} of its providers are left out: the list takes at most {MAX_PROVIDERS}"));
            }
            let problem = problem.map(|p| p.chars().take(MAX_PROBLEM).collect());
            out.sources.push(SourceView { source, entries, removed: gone, problem });
        }
        out
    }

    /// Keeps `net`'s providers list as [`Providers::current`] gives it, from
    /// now until the task is aborted or `net` stops. A list `net` refuses
    /// is logged, and the old one stays.
    pub async fn follow(self: Arc<Self>, net: Arc<Net>) {
        let mut rxs: Vec<watch::Receiver<u64>> = self.sources.iter().map(|s| s.changed()).collect();
        rxs.push(self.tx.subscribe());
        let mut stop = net.stopped();
        loop {
            let c = self.current();
            if let Err(e) = net.set_providers(c.entries, c.sources) {
                log::warn!("network: the providers list didn't change: {e}");
            }
            let next = {
                let changes = rxs.iter_mut().map(|rx| rx.changed().boxed());
                tokio::select! {
                    _ = stop.changed() => None,
                    (r, i, _) = select_all(changes) => Some((r.is_err(), i)),
                }
            };
            match next {
                None => return,
                // That source is gone, and changes no more.
                Some((true, i)) => {
                    rxs.swap_remove(i);
                    if rxs.is_empty() {
                        return;
                    }
                }
                Some((false, _)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(s: &str) -> ProviderEntry {
        ProviderEntry::at(s.parse().unwrap())
    }

    struct Failing(watch::Sender<u64>, Mutex<Option<Vec<ProviderEntry>>>);

    impl ProviderSource for Failing {
        fn source(&self) -> Source {
            Source::Chain
        }
        fn entries(&self) -> Result<Vec<ProviderEntry>, String> {
            lock(&self.1).clone().ok_or_else(|| "the chain node doesn't answer".to_string())
        }
        fn changed(&self) -> watch::Receiver<u64> {
            self.0.subscribe()
        }
    }

    /// Each identical entry is listed once, under the first source; a
    /// removed one is left out and kept apart; a source that fails keeps
    /// its last entries and says why.
    #[test]
    fn the_sources_are_put_together_in_order() {
        let a = entry("/ip4/198.51.100.1/tcp/4529");
        let b = entry("/ip4/198.51.100.2/tcp/4529");
        let c = entry("/ip4/198.51.100.3/tcp/4529");
        let config = ListSource::new(Source::Config, vec![a.clone(), b.clone()]);
        let page = ListSource::new(Source::Page, vec![b.clone(), c.clone()]);
        let chain = Arc::new(Failing(watch::channel(0).0, Mutex::new(Some(vec![c.clone()]))));
        let p = Providers::new(vec![config.clone(), page.clone(), chain.clone()], BTreeSet::new());
        let got = p.current();
        assert_eq!(
            got.entries,
            vec![(a.clone(), Source::Config), (b.clone(), Source::Config), (c.clone(), Source::Page)]
        );
        assert_eq!(got.sources.iter().map(|s| s.entries).collect::<Vec<_>>(), [2, 2, 1]);

        assert_eq!(p.given_by(&entry_key(&b)), [Source::Config, Source::Page]);
        assert!(p.given_by("/ip4/198.51.100.9/tcp/4529").is_empty());
        p.set_removed([entry_key(&b)].into());
        let got = p.current();
        assert_eq!(got.entries, vec![(a.clone(), Source::Config), (c.clone(), Source::Page)]);
        assert_eq!(got.removed, vec![(b.clone(), Source::Config)]);
        assert_eq!((got.sources[0].removed, got.sources[1].removed), (1, 1));

        *lock(&chain.1) = None;
        page.set(vec![]);
        let got = p.current();
        assert_eq!(got.entries, vec![(a, Source::Config), (c, Source::Chain)], "the chain's last entries stay");
        assert_eq!(got.sources[2].problem.as_deref(), Some("the chain node doesn't answer"));
    }

    #[test]
    fn an_entry_is_removed_by_its_peer_or_its_contact() {
        let peer = "12D3KooWHxtAdzWjDiGZ6RnCMoNt3Aw1JuDszFJYeMXFbt1RsPDy";
        let named = ProviderEntry {
            contact: vec![format!("/ip4/198.51.100.7/tcp/4529/p2p/{peer}").parse().unwrap()],
            account: None,
            keys: vec![],
        };
        assert_eq!(entry_key(&named), peer);
        let two = ProviderEntry {
            contact: vec![
                "/ip4/198.51.100.7/tcp/4529".parse().unwrap(),
                "/ip4/198.51.100.7/udp/4529/quic-v1".parse().unwrap(),
            ],
            account: None,
            keys: vec![],
        };
        assert_eq!(entry_key(&two), "/ip4/198.51.100.7/tcp/4529 /ip4/198.51.100.7/udp/4529/quic-v1");
    }

    /// An entry a source gives whose contact can't be used is left out and
    /// counted, and the rest of the list still changes.
    #[test]
    fn a_bad_entry_from_a_source_is_left_out_and_said() {
        let good = entry("/ip4/198.51.100.1/tcp/4529");
        let bad = ProviderEntry { contact: vec![], account: None, keys: vec![] };
        let chain = Arc::new(Failing(watch::channel(0).0, Mutex::new(Some(vec![bad, good.clone()]))));
        let p = Providers::new(vec![chain], BTreeSet::new());
        let got = p.current();
        assert_eq!(got.entries, vec![(good, Source::Chain)]);
        let why = got.sources[0].problem.clone().unwrap();
        assert!(
            why.starts_with("1 of its providers are left out, as their contacts can't be used: contact gives 0"),
            "{why}"
        );
        // A long reason is cut.
        let long = Arc::new(Failing(watch::channel(0).0, Mutex::new(None)));
        struct Long(Arc<Failing>);
        impl ProviderSource for Long {
            fn source(&self) -> Source {
                Source::Chain
            }
            fn entries(&self) -> Result<Vec<ProviderEntry>, String> {
                Err("x".repeat(5000))
            }
            fn changed(&self) -> watch::Receiver<u64> {
                self.0.changed()
            }
        }
        let p = Providers::new(vec![Arc::new(Long(long))], BTreeSet::new());
        assert_eq!(p.current().sources[0].problem.clone().unwrap().len(), MAX_PROBLEM);
    }

    #[test]
    fn the_list_takes_at_most_its_limit() {
        let many: Vec<ProviderEntry> =
            (0..MAX_PROVIDERS + 3).map(|i| entry(&format!("/ip4/198.51.100.{}/tcp/{}", i % 250, 1000 + i))).collect();
        let p = Providers::new(vec![ListSource::new(Source::Chain, many)], BTreeSet::new());
        let got = p.current();
        assert_eq!(got.entries.len(), MAX_PROVIDERS);
        assert!(got.sources[0].problem.as_deref().unwrap().starts_with("3 of its providers are left out"));
    }
}
