//! What a guest restored from a snapshot changes before anything of a
//! session's runs in it: the clock, the kernel's randomness, and for a
//! template's guest its identity.
//!
//! The kernel reseeds its generator on its own when Firecracker gives the
//! VM a new generation ID at a load. What this module asks for on top is
//! the guest's own work: the host's random bytes in the kernel's pool, a
//! reseed from that pool (`RNDRESEEDCRNG`), a new machine ID and the
//! session's host name. A guest from a template that can't do all of
//! that would share them with the template's other guests, so its
//! adoption fails and the host boots the session instead. A wake restores
//! the session's own memory, which no other guest has, so there what
//! doesn't take only becomes a note.

/// The steps, as system calls in the guest. `crate::linux`, on Linux, has
/// the real ones; the tests have stand-ins.
pub trait Refresh {
    fn set_clock(&self, unix_ms: u64) -> Result<(), String>;
    /// Writes the host's bytes to the kernel's input pool.
    fn add_randomness(&self, seed: &[u8]) -> Result<(), String>;
    /// Has the kernel reseed its generator from the pool now.
    fn reseed(&self) -> Result<(), String>;
    /// Writes a new `/etc/machine-id` from the reseeded generator.
    fn new_machine_id(&self) -> Result<(), String>;
    fn set_hostname(&self, name: &str) -> Result<(), String>;
}

/// The refresh at a wake. Returns what didn't take.
pub fn after_wake(r: &dyn Refresh, unix_ms: u64, seed: &[u8]) -> Vec<String> {
    [r.set_clock(unix_ms), r.add_randomness(seed), r.reseed()].into_iter().filter_map(Result::err).collect()
}

/// The refresh at an adoption, randomness first: nothing below draws on
/// the generator before it is this guest's own. A clock that stays as it
/// was is a note; every other step must take, or the adoption fails with
/// why.
pub fn for_adoption(r: &dyn Refresh, unix_ms: u64, seed: &[u8], hostname: &str) -> Result<Vec<String>, String> {
    let fail = |e: String| format!("the guest keeps the template's identity, so no session may have it: {e}");
    r.add_randomness(seed).map_err(fail)?;
    r.reseed().map_err(fail)?;
    r.new_machine_id().map_err(fail)?;
    r.set_hostname(hostname).map_err(fail)?;
    Ok(r.set_clock(unix_ms).err().into_iter().collect())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A guest whose steps record themselves, and fail where told to.
    #[derive(Default)]
    struct Stand {
        fails: Vec<&'static str>,
        done: RefCell<Vec<&'static str>>,
    }

    impl Stand {
        fn step(&self, name: &'static str) -> Result<(), String> {
            if self.fails.contains(&name) {
                return Err(format!("{name} failed"));
            }
            self.done.borrow_mut().push(name);
            Ok(())
        }
    }

    impl Refresh for Stand {
        fn set_clock(&self, _: u64) -> Result<(), String> {
            self.step("clock")
        }
        fn add_randomness(&self, _: &[u8]) -> Result<(), String> {
            self.step("randomness")
        }
        fn reseed(&self) -> Result<(), String> {
            self.step("reseed")
        }
        fn new_machine_id(&self) -> Result<(), String> {
            self.step("machine ID")
        }
        fn set_hostname(&self, _: &str) -> Result<(), String> {
            self.step("host name")
        }
    }

    #[test]
    fn an_adoption_refreshes_randomness_before_identity() {
        let s = Stand::default();
        assert_eq!(for_adoption(&s, 1, &[7; 64], "s-1"), Ok(Vec::new()));
        assert_eq!(*s.done.borrow(), ["randomness", "reseed", "machine ID", "host name", "clock"]);
    }

    #[test]
    fn an_adoption_whose_refresh_fails_fails() {
        for step in ["randomness", "reseed", "machine ID", "host name"] {
            let s = Stand { fails: vec![step], ..Stand::default() };
            let why = for_adoption(&s, 1, &[7; 64], "s-1").unwrap_err();
            assert!(why.contains(&format!("{step} failed")), "{why}");
            assert!(why.contains("no session may have it"), "{why}");
            assert!(!s.done.borrow().contains(&"clock"), "it stops at the failed {step}");
        }
        // The machine ID comes from the generator only once it is reseeded.
        let s = Stand { fails: vec!["reseed"], ..Stand::default() };
        assert!(for_adoption(&s, 1, &[7; 64], "s-1").is_err());
        assert_eq!(*s.done.borrow(), ["randomness"]);
    }

    #[test]
    fn a_clock_that_stays_is_only_a_note() {
        let s = Stand { fails: vec!["clock"], ..Stand::default() };
        assert_eq!(for_adoption(&s, 1, &[7; 64], "s-1"), Ok(vec!["clock failed".to_string()]));
    }

    #[test]
    fn a_wake_notes_what_didnt_take_and_goes_on() {
        let s = Stand { fails: vec!["reseed"], ..Stand::default() };
        assert_eq!(after_wake(&s, 1, &[7; 64]), ["reseed failed"]);
        assert_eq!(*s.done.borrow(), ["clock", "randomness"]);
    }
}
