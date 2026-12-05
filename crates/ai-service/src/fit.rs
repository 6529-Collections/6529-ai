//! The fit check: before the service starts a served model's engine, it
//! checks that the model fits the memory this computer gives models
//! (`MachineProfile::model_budget`) beside the models it started before.
//! A model too big for this computer would take its memory at every
//! start: on a Mac, or without a GPU, the memory macOS and every app run
//! in, and a tester's 8 GB Mac froze at each start after a reinstall kept
//! the choice in served.json.
//!
//! Two rules, both counted together with the models started before:
//!
//! - the models' files within `ModelBudget::bytes`, the page's estimate;
//! - the files and each engine's working memory within
//!   `ModelBudget::room_bytes`. The working memory is what the engine
//!   holds beside the files, from the flags the service passes it
//!   (`ai_engines::launch::working`): a chat model's context and compute
//!   buffers, an image model's activations. On a 16 GB Mac an image model
//!   and a chat model passed the first rule, and the image model then ran
//!   out of GPU memory beside the other.
//!
//! A model that doesn't fit isn't started, and stays served. The person
//! can start it anyway, which `start-anyway.json` keeps. Both rules are
//! estimates, as their numbers say.
//!
//! A session granted a GPU holds that GPU's memory while it runs
//! ([`Fit::hold`]). On a computer whose models run on NVIDIA or AMD GPUs,
//! the held memory leaves both rules: the files' budget shrinks by its
//! share, and the room by all of it. A hold is refused when the models
//! started need the memory, so a session can't take a GPU from serving,
//! and a model that doesn't fit beside the holds isn't started.

use std::sync::Mutex;

use ai_engines::speed::SLOT_ROOM_PERCENT;
use ai_models::gb;
use ai_types::{MachineProfile, ModelBudget, Os, RunsOn, GPU_SHARE_PERCENT};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The list stays whole between statements.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What one model takes: its files, and what its engine holds beside them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Need {
    pub files: u64,
    pub working: u64,
}

impl Need {
    /// Files alone, for a model whose engine holds nothing here.
    pub fn files(files: u64) -> Need {
        Need { files, working: 0 }
    }

    fn all(&self) -> u64 {
        self.files + self.working
    }
}

/// The models the service started, and the memory this computer gives
/// them.
pub struct Fit {
    budget: Option<ModelBudget>,
    /// "this Mac" or "this computer", in the words a refusal gives.
    here: &'static str,
    /// Each model started, with what it takes, in the order started.
    started: Mutex<Vec<(String, Need)>>,
    /// GPU memory sessions hold, by session.
    held: Mutex<Vec<(String, u64)>>,
}

/// Why a model doesn't fit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TooBig {
    /// What the model needs: its files, or with `working` its files and
    /// its working memory.
    pub bytes: u64,
    /// The models started before it that it doesn't fit beside, when it
    /// fits alone.
    pub beside: Vec<String>,
    /// Its need and theirs.
    pub total: u64,
    /// The limit it passed: the budget for files, or the room for all.
    pub budget: u64,
    /// Whether the working memory made it not fit.
    pub working: bool,
    /// GPU memory sessions hold, which `budget` already leaves out.
    pub held: u64,
    here: &'static str,
}

impl TooBig {
    /// Why, in the words the page shows: "it needs about 6.6 GB, and this
    /// Mac gives models about 2.7 GB", or for the working memory "with its
    /// working memory it needs about 12.0 GB, and this Mac has about 11.5
    /// GB for models".
    pub fn words(&self) -> String {
        let words = self.words_alone();
        match self.held {
            0 => words,
            held => format!("{words}, beside the {} of GPU memory sessions hold", gb(held)),
        }
    }

    fn words_alone(&self) -> String {
        if self.working {
            let has = format!("{} has about {} for models", self.here, gb(self.budget));
            return match self.beside.as_slice() {
                [] => format!("with its working memory it needs about {}, and {has}", gb(self.bytes)),
                names => {
                    let all: Vec<String> = std::iter::once("it".to_string()).chain(names.iter().cloned()).collect();
                    format!(
                        "with their working memory {} need about {} together, and {has}",
                        and_list(&all),
                        gb(self.total)
                    )
                }
            };
        }
        let gives = format!("{} gives models about {}", self.here, gb(self.budget));
        match self.beside.as_slice() {
            [] => format!("it needs about {}, and {gives}", gb(self.bytes)),
            names => {
                let all: Vec<String> = std::iter::once("it".to_string()).chain(names.iter().cloned()).collect();
                format!("{} need about {} together, and {gives}", and_list(&all), gb(self.total))
            }
        }
    }
}

fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl Fit {
    /// The check for this computer, from the probe's profile.
    pub fn new(machine: &MachineProfile) -> Fit {
        let here = if machine.os == Os::Macos { "this Mac" } else { "this computer" };
        Fit { budget: machine.model_budget(), here, started: Mutex::new(Vec::new()), held: Mutex::new(Vec::new()) }
    }

    /// The budget less what sessions hold, where models run on GPUs with
    /// memory of their own. A Mac's or the CPU's budget is the computer's
    /// memory, which no NVIDIA GPU's grant takes from.
    fn left(&self, budget: &ModelBudget, held: u64) -> ModelBudget {
        if budget.runs_on != RunsOn::Gpu || held == 0 {
            return *budget;
        }
        let bytes = budget.bytes.saturating_sub(held / 100 * GPU_SHARE_PERCENT);
        ModelBudget {
            bytes,
            suggest_bytes: budget.suggest_bytes.min(bytes),
            room_bytes: budget.room_bytes.saturating_sub(held),
            runs_on: budget.runs_on,
        }
    }

    fn held_bytes(&self) -> u64 {
        lock(&self.held).iter().map(|(_, b)| b).sum()
    }

    /// Whether `name`, needing `need`, fits beside the models started, but
    /// itself. `failed` says whether a model's engine failed, so it holds
    /// no memory, as the page counts.
    pub fn check(&self, name: &str, need: Need, failed: impl Fn(&str) -> bool) -> Result<(), TooBig> {
        let Some(budget) = self.budget else { return Ok(()) };
        let started = lock(&self.started);
        self.fits(&started, name, need, &budget, failed)
    }

    /// Holds `bytes` of GPU memory for session `holder` while it runs, when
    /// the models started leave that much: their files within the files'
    /// budget less the hold's share, and with their working memory within
    /// the room less the hold. Checking and holding are one step. Where
    /// models don't run on GPUs with memory of their own, a hold takes
    /// nothing from them and always passes.
    pub fn hold(&self, holder: &str, bytes: u64) -> Result<(), String> {
        let started = lock(&self.started);
        let mut held = lock(&self.held);
        if let Some(budget) = self.budget.filter(|b| b.runs_on == RunsOn::Gpu) {
            let others: u64 = held.iter().filter(|(h, _)| h != holder).map(|(_, b)| b).sum();
            let after = self.left(&budget, others + bytes);
            let files: u64 = started.iter().map(|(_, n)| n.files).sum();
            let all: u64 = started.iter().map(|(_, n)| n.all()).sum();
            if files > after.bytes || all > after.room_bytes {
                let names: Vec<String> = started.iter().map(|(n, _)| n.clone()).collect();
                let verb = if names.len() == 1 { "needs" } else { "need" };
                return Err(format!(
                    "{} {verb} about {} of the GPUs' {} with working memory, so a session can't hold {} of it; \
                     stop a model, or place models with gpus in [[serve]] and give sessions another GPU",
                    and_list(&names),
                    gb(all),
                    gb(budget.room_bytes.saturating_sub(others)),
                    gb(bytes)
                ));
            }
        }
        held.retain(|(h, _)| h != holder);
        held.push((holder.to_string(), bytes));
        Ok(())
    }

    /// Stops holding session `holder`'s GPU memory, once it ends.
    pub fn unhold(&self, holder: &str) {
        lock(&self.held).retain(|(h, _)| h != holder);
    }

    fn fits(
        &self,
        started: &[(String, Need)],
        name: &str,
        need: Need,
        budget: &ModelBudget,
        failed: impl Fn(&str) -> bool,
    ) -> Result<(), TooBig> {
        let held = self.held_bytes();
        let budget = &self.left(budget, held);
        let beside: Vec<&(String, Need)> = started.iter().filter(|(n, _)| n != name && !failed(n)).collect();
        let names = |alone: bool| if alone { Vec::new() } else { beside.iter().map(|(n, _)| n.clone()).collect() };
        // The files first: the page's estimate, and the words it knows.
        let files = beside.iter().map(|(_, b)| b.files).sum::<u64>() + need.files;
        if files > budget.bytes {
            let alone = need.files > budget.bytes;
            let beside = names(alone);
            return Err(TooBig {
                bytes: need.files,
                beside,
                total: files,
                budget: budget.bytes,
                working: false,
                held,
                here: self.here,
            });
        }
        let all = beside.iter().map(|(_, b)| b.all()).sum::<u64>() + need.all();
        if all > budget.room_bytes {
            // Too big alone: the others don't matter.
            let alone = need.all() > budget.room_bytes;
            let beside = names(alone);
            return Err(TooBig {
                bytes: need.all(),
                beside,
                total: all,
                budget: budget.room_bytes,
                working: true,
                held,
                here: self.here,
            });
        }
        Ok(())
    }

    /// Counts `name` among the models started, when it fits beside them
    /// or `force` says to start it anyway. Checking and counting are one
    /// step, so two models starting at once can't both take the last room.
    /// A model counted already is counted again with `need`, as when its
    /// files arrive and its header gives its working memory.
    pub fn admit(&self, name: &str, need: Need, force: bool, failed: impl Fn(&str) -> bool) -> Result<(), TooBig> {
        let mut started = lock(&self.started);
        if let (Some(budget), false) = (self.budget, force) {
            self.fits(&started, name, need, &budget, failed)?;
        }
        started.retain(|(n, _)| n != name);
        started.push((name.to_string(), need));
        Ok(())
    }

    /// Counts `name` with the largest of `needs` that fits beside the models
    /// started, and takes at most [`SLOT_ROOM_PERCENT`] of the room the
    /// smallest leaves, so another model still finds room. `needs` holds a
    /// slot count and what the model needs with it, largest first. Returns
    /// the slot count chosen: the smallest's without a budget, and 0 when
    /// `needs` is empty, which counts nothing.
    pub fn admit_largest(
        &self,
        name: &str,
        needs: &[(u32, Need)],
        failed: impl Fn(&str) -> bool,
    ) -> Result<u32, TooBig> {
        let Some(&(least_slots, least)) = needs.last() else { return Ok(0) };
        let mut started = lock(&self.started);
        let pick = match self.budget {
            None => (least_slots, least),
            Some(budget) => {
                self.fits(&started, name, least, &budget, &failed)?;
                let room = self.left(&budget, self.held_bytes()).room_bytes;
                let others: u64 = started.iter().filter(|(n, _)| n != name && !failed(n)).map(|(_, b)| b.all()).sum();
                let spare = room.saturating_sub(others + least.all()) / 100 * SLOT_ROOM_PERCENT;
                needs
                    .iter()
                    .copied()
                    .find(|(_, need)| need.files == least.files && need.all() <= least.all() + spare)
                    .unwrap_or((least_slots, least))
            }
        };
        started.retain(|(n, _)| n != name);
        started.push((name.to_string(), pick.1));
        Ok(pick.0)
    }

    /// Stops counting `name`, once it stops or fails before its engine.
    pub fn release(&self, name: &str) {
        lock(&self.started).retain(|(n, _)| n != name);
    }

    /// Stops counting every model, when the inference offer stops. Sessions'
    /// holds stay, since sessions run on.
    pub fn clear(&self) {
        lock(&self.started).clear();
    }

    /// What the check counts now, for `GET /metrics`: its two limits, and
    /// the models started but those whose engine `failed`, as `check`
    /// counts them. None without a budget.
    pub fn usage(&self, failed: impl Fn(&str) -> bool) -> Option<ai_api::metrics::FitUse> {
        let budget = self.budget?;
        // The same order of locks as `hold`, so neither waits on the other.
        let started = lock(&self.started);
        let models: Vec<(String, u64, u64)> =
            started.iter().filter(|(n, _)| !failed(n)).map(|(n, need)| (n.clone(), need.files, need.working)).collect();
        // Sessions' GPU memory comes off the limits, as `check` takes it;
        // only its sum and count leave here, never a session's name.
        let (held_bytes, holders) = {
            let held = lock(&self.held);
            (held.iter().map(|(_, b)| b).sum::<u64>(), held.len() as u64)
        };
        let left = self.left(&budget, held_bytes);
        Some(ai_api::metrics::FitUse {
            files_limit: left.bytes,
            files_used: models.iter().map(|(_, f, _)| f).sum(),
            all_limit: left.room_bytes,
            all_used: models.iter().map(|(_, f, w)| f + w).sum(),
            models,
            held_bytes,
            holders,
        })
    }
}

/// The fit check as `GET /metrics` reads it, with the engines it asks
/// whether a model failed.
pub struct FitRoom {
    pub fit: std::sync::Arc<Fit>,
    pub engines: ai_engines::Engines,
}

impl ai_api::metrics::FitRoom for FitRoom {
    fn room(&self) -> Option<ai_api::metrics::FitUse> {
        self.fit.usage(|n| self.engines.find(n).is_some_and(|h| h.state() == ai_engines::EngineState::Failed))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ai_types::{Gpu, GpuVendor};

    const GIB: u64 = 1 << 30;

    /// A Mac with `gib` GiB, its GPU's share as the probe gives it.
    pub(crate) fn mac(gib: u64) -> MachineProfile {
        let share = match gib {
            8 => 5_726_633_984,
            16 => 11_453_251_584,
            24 => 16 * GIB,
            _ => unreachable!("no Mac of {gib} GiB here"),
        };
        MachineProfile {
            os: Os::Macos,
            arch: "aarch64".into(),
            memory_bytes: gib * GIB,
            unified_memory: true,
            gpus: vec![Gpu { vendor: GpuVendor::Apple, name: "Apple M2 GPU".into(), memory_bytes: share }],
            ..MachineProfile::default()
        }
    }

    const NONE_FAILED: fn(&str) -> bool = |_| false;

    #[test]
    fn usage_counts_the_models_started_but_failed_ones() {
        let fit = Fit::new(&mac(16));
        fit.admit("a", Need { files: 1_000, working: 500 }, false, NONE_FAILED).unwrap();
        fit.admit("b", Need { files: 2_000, working: 0 }, false, NONE_FAILED).unwrap();
        let u = fit.usage(|n| n == "b").unwrap();
        assert_eq!((u.files_used, u.all_used), (1_000, 1_500));
        assert_eq!(u.models, vec![("a".to_string(), 1_000, 500)]);
        let budget = mac(16).model_budget().unwrap();
        assert_eq!((u.files_limit, u.all_limit), (budget.bytes, budget.room_bytes));
        fit.release("a");
        assert_eq!(fit.usage(NONE_FAILED).unwrap().files_used, 2_000);
        // Without a budget the check counts nothing, and says so.
        assert!(Fit::new(&MachineProfile::default()).usage(NONE_FAILED).is_none());
    }

    /// What a model needs with `n` slots: 1 GB of files, 1 GB of working
    /// memory for 4 slots and 0.5 GB for each 2 more.
    fn with_slots(n: u32) -> (u32, Need) {
        (n, Need { files: 1_000_000_000, working: 1_000_000_000 + u64::from(n - 4) * 250_000_000 })
    }

    #[test]
    fn slots_take_at_most_half_the_room_the_smallest_count_leaves() {
        let needs: Vec<(u32, Need)> = [32, 16, 8, 4].map(with_slots).to_vec();
        let budget = l4().model_budget().unwrap();
        // Alone on an L4: 4 slots leave about 22 GB, half of it 11 GB, and 32
        // slots take 7 GB more than 4.
        let fit = Fit::new(&l4());
        assert_eq!(fit.admit_largest("a", &needs, NONE_FAILED), Ok(32));
        assert_eq!(fit.usage(NONE_FAILED).unwrap().all_used, needs[0].1.all());
        // Beside a model that leaves 4 slots 4 GB, half of it is 2 GB: 8 slots.
        let fit = Fit::new(&l4());
        let big = budget.room_bytes - 2_000_000_000 - 4_000_000_000;
        fit.admit("big", Need { files: 1_000_000_000, working: big - 1_000_000_000 }, false, NONE_FAILED).unwrap();
        assert_eq!(fit.admit_largest("a", &needs, NONE_FAILED), Ok(8));
        // A failed model holds nothing, so its room counts again.
        assert_eq!(fit.admit_largest("a", &needs, |n| n == "big"), Ok(32));
        // When even 4 slots don't fit, nothing is counted and the reason
        // is the fit check's own.
        let fit = Fit::new(&l4());
        fit.admit(
            "full",
            Need { files: 1_000_000_000, working: budget.room_bytes - 1_500_000_000 },
            false,
            NONE_FAILED,
        )
        .unwrap();
        assert!(fit.admit_largest("a", &needs, NONE_FAILED).unwrap_err().working);
        assert_eq!(fit.usage(NONE_FAILED).unwrap().models.len(), 1);
        // Without a budget, the smallest count; with no counts, nothing.
        let unknown = Fit::new(&MachineProfile::default());
        assert_eq!(unknown.admit_largest("a", &needs, NONE_FAILED), Ok(4));
        assert_eq!(Fit::new(&l4()).admit_largest("a", &[], NONE_FAILED), Ok(0));
    }

    #[test]
    fn usage_takes_a_sessions_gpu_memory_off_the_limits_and_names_no_session() {
        let fit = Fit::new(&l4());
        let budget = l4().model_budget().unwrap();
        let before = fit.usage(NONE_FAILED).unwrap();
        assert_eq!((before.held_bytes, before.holders), (0, 0));
        assert_eq!((before.files_limit, before.all_limit), (budget.bytes, budget.room_bytes));
        fit.hold("a-session-id", 8_000_000_000).unwrap();
        let u = fit.usage(NONE_FAILED).unwrap();
        assert_eq!((u.held_bytes, u.holders), (8_000_000_000, 1));
        assert_eq!(u.all_limit, budget.room_bytes - 8_000_000_000);
        assert_eq!(u.files_limit, budget.bytes - 8_000_000_000 / 100 * GPU_SHARE_PERCENT);
        assert!(!format!("{u:?}").contains("a-session-id"), "{u:?}");
        fit.unhold("a-session-id");
        assert_eq!(fit.usage(NONE_FAILED).unwrap().holders, 0);
    }

    #[test]
    fn on_an_8_gb_mac_a_small_model_starts_and_a_big_one_doesnt() {
        let fit = Fit::new(&mac(8));
        let too_big = fit.admit("qwen3.5-9b", Need::files(6_600_000_000), false, NONE_FAILED).unwrap_err();
        assert_eq!(too_big.words(), "it needs about 6.6 GB, and this Mac gives models about 2.7 GB");
        fit.admit("qwen3-4b-gguf", Need::files(2_500_000_000), false, NONE_FAILED).unwrap();
        // The refused model counts for nothing; a second small one doesn't fit beside the first.
        let beside = fit.check("lfm3-1.7b", Need::files(1_900_000_000), NONE_FAILED).unwrap_err();
        assert_eq!(
            beside.words(),
            "it and qwen3-4b-gguf need about 4.4 GB together, and this Mac gives models about 2.7 GB"
        );
        // A model too big alone says so, whatever else runs.
        assert_eq!(
            fit.check("qwen3.5-9b", Need::files(6_600_000_000), NONE_FAILED).unwrap_err().beside,
            Vec::<String>::new()
        );
    }

    #[test]
    fn on_a_16_gb_mac_two_models_that_each_fit_dont_fit_together() {
        let fit = Fit::new(&mac(16));
        fit.admit("gemma-4-e2b", Need::files(5_950_000_000), false, NONE_FAILED).unwrap();
        let second = fit.admit("qwen3.5-4b", Need::files(5_160_000_000), false, NONE_FAILED).unwrap_err();
        assert_eq!(
            second.words(),
            "it and gemma-4-e2b need about 11.1 GB together, and this Mac gives models about 9.7 GB"
        );
        // Once the first fails, or stops, it holds nothing.
        fit.check("qwen3.5-4b", Need::files(5_160_000_000), |n| n == "gemma-4-e2b").unwrap();
        fit.release("gemma-4-e2b");
        fit.admit("qwen3.5-4b", Need::files(5_160_000_000), false, NONE_FAILED).unwrap();
    }

    #[test]
    fn on_a_24_gb_mac_force_starts_a_model_that_doesnt_fit_and_it_counts() {
        let fit = Fit::new(&mac(24));
        assert!(fit.admit("qwen3-coder-30b-a3b", Need::files(17_990_000_000), false, NONE_FAILED).is_err());
        fit.admit("qwen3-coder-30b-a3b", Need::files(17_990_000_000), true, NONE_FAILED).unwrap();
        let after = fit.check("qwen3-4b-gguf", Need::files(2_500_000_000), NONE_FAILED).unwrap_err();
        assert_eq!(
            after.words(),
            "it and qwen3-coder-30b-a3b need about 20.5 GB together, and this Mac gives models about 14.6 GB"
        );
        fit.clear();
        fit.check("qwen3-4b-gguf", Need::files(2_500_000_000), NONE_FAILED).unwrap();
    }

    /// sdxl-base-1.0 and qwen3-0.6b as the pinned registry and the
    /// engines' flags on a 16 GB Mac give them: the files, and the working
    /// memory `ai_engines::launch::working` counts.
    const SDXL: Need = Need { files: 6_938_092_443, working: 2 << 30 };
    const QWEN3_0_6B: Need = Need { files: 639_458_232, working: (1792 << 20) + 512 * 151_936 * 4 * 14 / 10 };

    #[test]
    fn on_a_16_gb_mac_an_image_model_and_a_chat_model_dont_fit_together_with_their_working_memory() {
        // On an M1 with 16 GB the two fit by their files, 7.6 GB of the
        // 9.7 GB, and the image model's next image ran out of GPU memory.
        let fit = Fit::new(&mac(16));
        fit.admit("qwen3-0.6b", QWEN3_0_6B, false, NONE_FAILED).unwrap();
        let both = fit.admit("sdxl-base-1.0", SDXL, false, NONE_FAILED).unwrap_err();
        assert!(both.working);
        assert_eq!(
            both.words(),
            "with their working memory it and qwen3-0.6b need about 12.0 GB together, and this Mac has about 11.5 GB for models"
        );
        // Each fits alone: once the chat model fails, or stops, the image
        // model starts.
        fit.check("sdxl-base-1.0", SDXL, |n| n == "qwen3-0.6b").unwrap();
        fit.release("qwen3-0.6b");
        fit.admit("sdxl-base-1.0", SDXL, false, NONE_FAILED).unwrap();
        // And the chat model's files alone would still fit beside it.
        fit.check("qwen3-0.6b", Need::files(QWEN3_0_6B.files), NONE_FAILED).unwrap();
    }

    #[test]
    fn a_model_whose_working_memory_alone_passes_the_room_says_so() {
        let fit = Fit::new(&mac(16));
        // 9 GB of files fits the 9.7 GB; with a 4 GB context it doesn't fit
        // the 11.5 GB, whatever else runs.
        let big = Need { files: 9_000_000_000, working: 4_000_000_000 };
        fit.admit("qwen3-0.6b", QWEN3_0_6B, false, NONE_FAILED).unwrap();
        let too_big = fit.check("big", big, NONE_FAILED).unwrap_err();
        assert_eq!(too_big.beside, Vec::<String>::new());
        assert_eq!(
            too_big.words(),
            "with its working memory it needs about 13.0 GB, and this Mac has about 11.5 GB for models"
        );
        // Counted again, as when its files arrive, a model takes its new need.
        fit.admit("qwen3-0.6b", Need::files(QWEN3_0_6B.files), false, NONE_FAILED).unwrap();
        fit.check("sdxl-base-1.0", SDXL, NONE_FAILED).unwrap();
    }

    /// A computer with one NVIDIA L4 of 22.5 GiB, as nvidia-smi gives it.
    fn l4() -> MachineProfile {
        MachineProfile {
            os: Os::Linux,
            memory_bytes: 16 * GIB,
            gpus: vec![Gpu { vendor: GpuVendor::Nvidia, name: "NVIDIA L4".into(), memory_bytes: 23034 << 20 }],
            ..MachineProfile::default()
        }
    }

    #[test]
    fn a_session_holding_the_gpu_keeps_models_off_it_and_a_model_keeps_sessions_off() {
        let fit = Fit::new(&l4());
        let gpu = 23034u64 << 20;
        // A model started first: a session can't take the GPU from it.
        fit.admit("qwen3-4b-gguf", Need { files: 2_500_000_000, working: 1 << 30 }, false, NONE_FAILED).unwrap();
        let refused = fit.hold("s-1", gpu).unwrap_err();
        assert_eq!(
            refused,
            "qwen3-4b-gguf needs about 3.6 GB of the GPUs' 24.2 GB with working memory, so a session can't hold \
             24.2 GB of it; stop a model, or place models with gpus in [[serve]] and give sessions another GPU"
        );
        // A smaller share fits beside it.
        fit.hold("s-1", 8_000_000_000).unwrap();
        fit.unhold("s-1");
        // With no model, the session takes the GPU, and then no model fits.
        fit.release("qwen3-4b-gguf");
        fit.hold("s-1", gpu).unwrap();
        let too_big = fit.check("qwen3-4b-gguf", Need::files(2_500_000_000), NONE_FAILED).unwrap_err();
        assert_eq!(too_big.held, gpu);
        assert_eq!(
            too_big.words(),
            "it needs about 2.5 GB, and this computer gives models about 0.0 GB, beside the 24.2 GB of GPU memory \
             sessions hold"
        );
        // Stopping the inference offer keeps the session's hold.
        fit.clear();
        assert!(fit.check("qwen3-4b-gguf", Need::files(2_500_000_000), NONE_FAILED).is_err());
        fit.unhold("s-1");
        fit.admit("qwen3-4b-gguf", Need::files(2_500_000_000), false, NONE_FAILED).unwrap();
    }

    #[test]
    fn on_two_gpus_a_session_holds_one_and_models_fit_in_the_other() {
        let mut two = l4();
        two.gpus.push(two.gpus[0].clone());
        let fit = Fit::new(&two);
        let gpu = 23034u64 << 20;
        fit.hold("s-1", gpu).unwrap();
        // A second session's hold of the other GPU leaves nothing.
        fit.hold("s-2", gpu).unwrap();
        assert!(fit.check("m", Need::files(1_000_000_000), NONE_FAILED).is_err());
        fit.unhold("s-2");
        // 85% of the GPU left is about 20.5 GB of files.
        fit.admit("m", Need { files: 20_000_000_000, working: 1 << 30 }, false, NONE_FAILED).unwrap();
        let over = fit.check("n", Need::files(1_000_000_000), NONE_FAILED).unwrap_err();
        assert!(over.words().ends_with("beside the 24.2 GB of GPU memory sessions hold"), "{}", over.words());
        // The second session can't take the GPU the model fills.
        assert!(fit.hold("s-2", gpu).is_err());
    }

    #[test]
    fn on_a_mac_or_the_cpu_a_hold_takes_nothing_from_models() {
        let fit = Fit::new(&mac(8));
        fit.hold("s-1", 24 * GIB).unwrap();
        fit.admit("qwen3-4b-gguf", Need::files(2_500_000_000), false, NONE_FAILED).unwrap();
    }

    #[test]
    fn elsewhere_the_words_say_this_computer_and_without_a_budget_nothing_is_checked() {
        let pc = MachineProfile { os: Os::Windows, memory_bytes: 16 * GIB, ..MachineProfile::default() };
        let too_big = Fit::new(&pc).admit("gpt-oss-20b", Need::files(12_110_000_000), false, NONE_FAILED).unwrap_err();
        assert_eq!(too_big.words(), "it needs about 12.1 GB, and this computer gives models about 8.6 GB");
        let unknown = Fit::new(&MachineProfile::default());
        unknown.admit("huge", Need::files(500_000_000_000), false, NONE_FAILED).unwrap();
    }
}
