//! GPUs for the VM and hosting offers' sessions: who may have one, which
//! GPU each session holds, and the memory each hold takes from the models
//! served here.
//!
//! A session asks with `gpu` in its start. The offer must give GPUs to the
//! caller: `local` in its `gpu` table for this computer's own sessions,
//! `network` for sessions other computers start. Every grant is a whole
//! GPU, one session's at a time across both offers, and its memory is held
//! in the service's fit check ([`GpuRoom`]) until the session ends.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use ai_host::{GpuDevice, GpuGrant, SessionId};
use ai_types::Offer;
use serde::{Deserialize, Serialize};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The maps stay whole between statements.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The fit check's side of a grant: the service counts each hold against
/// the GPU memory its models may take.
pub trait GpuRoom: Send + Sync {
    /// Holds `bytes` of GPU memory for `session`, or says why the models
    /// served here leave too little.
    fn hold(&self, session: &str, bytes: u64) -> Result<(), String>;
    /// Frees what `session` holds.
    fn release(&self, session: &str);
}

/// Which of one offer's sessions may have a GPU, and which GPUs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuOffer {
    /// This computer's own sessions: the owner's and an app key's.
    pub local: bool,
    /// Sessions other computers start over the network.
    pub network: bool,
    /// The NVIDIA driver's version, checked against runsc's nvproxy.
    pub driver: String,
    pub devices: Vec<GpuDevice>,
}

/// A session's ask for a GPU.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuAsk {
    /// The GPU's index or UUID, as nvidia-smi gives them. Left out, the
    /// first free GPU the offer gives sessions.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub device: Option<String>,
}

/// Why a session gets no GPU.
#[derive(Debug, PartialEq, Eq)]
pub enum GpuRefusal {
    /// The ask can't be met here as given.
    Invalid(String),
    /// Every GPU it could have is another session's, or the models need
    /// the memory.
    Full(String),
}

/// The GPUs the host offers give sessions, and who holds each.
#[derive(Default)]
pub struct Gpus {
    offers: Mutex<BTreeMap<Offer, GpuOffer>>,
    /// By UUID in capitals.
    held: Mutex<BTreeMap<String, SessionId>>,
    room: Mutex<Option<Arc<dyn GpuRoom>>>,
}

impl Gpus {
    /// Gives `offer`'s sessions GPUs as `gpu` says, or none.
    pub fn set_offer(&self, offer: Offer, gpu: Option<GpuOffer>) {
        let mut offers = lock(&self.offers);
        match gpu {
            Some(g) => offers.insert(offer, g),
            None => offers.remove(&offer),
        };
    }

    pub fn set_room(&self, room: Arc<dyn GpuRoom>) {
        *lock(&self.room) = Some(room);
    }

    /// A GPU for session `id` of `offer`, held until [`Gpus::release`].
    /// `remote` says another computer started it over the network.
    pub fn grant(&self, id: &SessionId, ask: &GpuAsk, offer: Offer, remote: bool) -> Result<GpuGrant, GpuRefusal> {
        let table = format!("[offers.{}.gpu]", crate::offers::config_name(offer));
        let g = lock(&self.offers).get(&offer).cloned().ok_or_else(|| {
            GpuRefusal::Invalid(format!(
                "this computer gives the {} offer's sessions no GPU; its owner turns GPUs on with local = true in {table}",
                crate::offers::config_name(offer)
            ))
        })?;
        if remote && !g.network {
            return Err(GpuRefusal::Invalid(
                "this provider gives GPUs to its own sessions only, so a session from the network gets none".into(),
            ));
        }
        if !remote && !g.local {
            return Err(GpuRefusal::Invalid(format!(
                "this computer gives GPUs to sessions from the network only; its owner sets local = true in {table} \
                 for its own"
            )));
        }
        let mut held = lock(&self.held);
        let candidates: Vec<&GpuDevice> = match &ask.device {
            Some(name) => g.devices.iter().filter(|d| d.is(name)).collect(),
            None => g.devices.iter().collect(),
        };
        if let (Some(name), true) = (&ask.device, candidates.is_empty()) {
            let given: Vec<String> = g.devices.iter().map(|d| format!("{} ({})", d.index, d.uuid)).collect();
            return Err(GpuRefusal::Invalid(format!(
                "no GPU {name} among those the {} offer gives sessions: {}",
                crate::offers::config_name(offer),
                given.join(", ")
            )));
        }
        let free = candidates.into_iter().find(|d| !held.contains_key(&d.uuid.to_ascii_uppercase()));
        let Some(device) = free else {
            return Err(GpuRefusal::Full(match &ask.device {
                Some(name) => format!("GPU {name} is another session's; a GPU is one session's at a time"),
                None => "every GPU this offer gives sessions is another session's".into(),
            }));
        };
        if let Some(room) = lock(&self.room).clone() {
            room.hold(id.as_str(), device.memory_bytes).map_err(GpuRefusal::Full)?;
        }
        held.insert(device.uuid.to_ascii_uppercase(), id.clone());
        Ok(GpuGrant::of(device, &g.driver))
    }

    /// Frees the GPU session `id` holds, if it holds one.
    pub fn release(&self, id: &SessionId) {
        let had = {
            let mut held = lock(&self.held);
            let before = held.len();
            held.retain(|_, s| s != id);
            held.len() != before
        };
        if had {
            if let Some(room) = lock(&self.room).clone() {
                room.release(id.as_str());
            }
        }
    }

    /// The GPUs and who may have them, for the page. None when no offer
    /// gives sessions a GPU.
    pub fn reply(&self) -> Option<GpuReply> {
        let offers = lock(&self.offers);
        let held = lock(&self.held);
        let driver = offers.values().next()?.driver.clone();
        let mut devices: Vec<GpuDeviceView> = Vec::new();
        for d in offers.values().flat_map(|g| &g.devices) {
            if devices.iter().any(|v| v.uuid == d.uuid) {
                continue;
            }
            devices.push(GpuDeviceView {
                index: d.index,
                uuid: d.uuid.clone(),
                name: d.name.clone(),
                memory_bytes: d.memory_bytes,
                held_by: held.get(&d.uuid.to_ascii_uppercase()).map(|s| s.to_string()),
            });
        }
        devices.sort_by_key(|d| d.index);
        let offers = offers
            .iter()
            .map(|(&offer, g)| GpuOfferView {
                offer,
                local: g.local,
                network: g.network,
                devices: g.devices.iter().map(|d| d.index).collect(),
            })
            .collect();
        Some(GpuReply { driver, offers, devices })
    }
}

/// The GPUs the host offers give sessions, as the page shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GpuReply {
    /// The NVIDIA driver's version, which runsc's nvproxy supports.
    pub driver: String,
    /// Which offers' sessions may have a GPU, and from where.
    pub offers: Vec<GpuOfferView>,
    /// Every GPU an offer gives sessions, and the session that holds it.
    pub devices: Vec<GpuDeviceView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GpuOfferView {
    pub offer: Offer,
    /// This computer's own sessions may have one.
    pub local: bool,
    /// Sessions from the network may have one.
    pub network: bool,
    /// The GPUs it gives, by index.
    pub devices: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GpuDeviceView {
    pub index: u32,
    pub uuid: String,
    pub name: String,
    /// All of its memory, which a session holding it takes from the models.
    pub memory_bytes: u64,
    /// The session that holds it.
    #[cfg_attr(test, ts(optional = nullable))]
    pub held_by: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(index: u32) -> GpuDevice {
        GpuDevice {
            index,
            uuid: format!("GPU-{index}abc"),
            name: "NVIDIA L4".into(),
            memory_bytes: 24_000_000_000,
            minor: index,
            mig: false,
        }
    }

    /// A room with this much GPU memory, of which the models take `models`.
    struct Room {
        total: u64,
        models: u64,
        held: Mutex<BTreeMap<String, u64>>,
    }

    impl GpuRoom for Room {
        fn hold(&self, session: &str, bytes: u64) -> Result<(), String> {
            let mut held = lock(&self.held);
            let others: u64 = held.iter().filter(|(s, _)| *s != session).map(|(_, b)| b).sum();
            if self.models + others + bytes > self.total {
                return Err("the models need it".into());
            }
            held.insert(session.into(), bytes);
            Ok(())
        }
        fn release(&self, session: &str) {
            lock(&self.held).remove(session);
        }
    }

    fn id(s: &str) -> SessionId {
        SessionId::new(s).unwrap()
    }

    fn gpus(local: bool, network: bool) -> Gpus {
        let g = Gpus::default();
        let offer = GpuOffer { local, network, driver: "580.95.05".into(), devices: vec![device(0), device(1)] };
        g.set_offer(Offer::Vm, Some(offer.clone()));
        g.set_offer(Offer::Hosting, Some(GpuOffer { devices: vec![device(1)], ..offer }));
        g
    }

    #[test]
    fn local_and_network_sessions_get_gpus_only_where_the_owner_says() {
        let any = GpuAsk::default();
        let off = Gpus::default();
        let e = off.grant(&id("a"), &any, Offer::Vm, false).unwrap_err();
        assert_eq!(
            e,
            GpuRefusal::Invalid(
                "this computer gives the vm offer's sessions no GPU; its owner turns GPUs on with local = true in \
                 [offers.vm.gpu]"
                    .into()
            )
        );
        assert_eq!(off.reply(), None);
        let local = gpus(true, false);
        let e = local.grant(&id("n"), &any, Offer::Vm, true).unwrap_err();
        assert!(matches!(&e, GpuRefusal::Invalid(w) if w.contains("its own sessions only")), "{e:?}");
        let g = local.grant(&id("a"), &any, Offer::Vm, false).unwrap();
        assert_eq!((g.index, g.driver.as_str()), (0, "580.95.05"));
        let network = gpus(false, true);
        let e = network.grant(&id("a"), &any, Offer::Vm, false).unwrap_err();
        assert!(matches!(&e, GpuRefusal::Invalid(w) if w.contains("local = true")), "{e:?}");
        network.grant(&id("n"), &any, Offer::Vm, true).unwrap();
    }

    #[test]
    fn a_gpu_is_one_sessions_across_both_offers_and_frees_at_the_end() {
        let g = gpus(true, false);
        let one = GpuAsk { device: Some("1".into()) };
        assert_eq!(g.grant(&id("a"), &one, Offer::Vm, false).unwrap().index, 1);
        // The hosting offer gives GPU 1 too, and it is taken.
        let e = g.grant(&id("b"), &GpuAsk::default(), Offer::Hosting, false).unwrap_err();
        assert_eq!(e, GpuRefusal::Full("every GPU this offer gives sessions is another session's".into()));
        let e = g.grant(&id("b"), &GpuAsk { device: Some("GPU-1ABC".into()) }, Offer::Vm, false).unwrap_err();
        assert!(matches!(&e, GpuRefusal::Full(w) if w.contains("GPU GPU-1ABC is another session's")), "{e:?}");
        let e = g.grant(&id("b"), &GpuAsk { device: Some("7".into()) }, Offer::Vm, false).unwrap_err();
        assert!(matches!(&e, GpuRefusal::Invalid(w) if w.contains("0 (GPU-0abc), 1 (GPU-1abc)")), "{e:?}");
        assert_eq!(g.grant(&id("b"), &GpuAsk::default(), Offer::Vm, false).unwrap().index, 0);
        let reply = g.reply().unwrap();
        assert_eq!(reply.devices.iter().map(|d| d.held_by.as_deref()).collect::<Vec<_>>(), [Some("b"), Some("a")]);
        assert_eq!(reply.offers.iter().map(|o| o.devices.clone()).collect::<Vec<_>>(), [vec![0, 1], vec![1]]);
        g.release(&id("a"));
        assert_eq!(g.grant(&id("c"), &GpuAsk::default(), Offer::Hosting, false).unwrap().index, 1);
        // Turning an offer's GPUs off leaves the other's.
        g.set_offer(Offer::Hosting, None);
        assert!(g.grant(&id("d"), &GpuAsk::default(), Offer::Hosting, false).is_err());
        assert_eq!(g.reply().unwrap().offers.len(), 1);
    }

    #[test]
    fn the_fit_check_can_refuse_and_frees_what_it_held() {
        let g = gpus(true, false);
        let room = Arc::new(Room { total: 48_000_000_000, models: 20_000_000_000, held: Mutex::default() });
        g.set_room(room.clone());
        g.grant(&id("a"), &GpuAsk::default(), Offer::Vm, false).unwrap();
        let e = g.grant(&id("b"), &GpuAsk::default(), Offer::Vm, false).unwrap_err();
        assert_eq!(e, GpuRefusal::Full("the models need it".into()));
        // A refused grant holds nothing, so GPU 1 is still free.
        assert_eq!(g.reply().unwrap().devices[1].held_by, None);
        g.release(&id("a"));
        assert!(lock(&room.held).is_empty());
        g.release(&id("nobody"));
    }
}
