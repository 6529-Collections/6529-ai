//! The offers the person turned on or off in the page, kept in
//! `offers.json` in the data folder, such as `{"ipfs": true, "vm": false}`.
//!
//! An offer the file lists is on or off as the file says, whatever the
//! config's `enabled`. An offer it doesn't list follows the config. The
//! config gives every offer's settings either way, and the service never
//! writes the config.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ai_types::Offer;

pub const FILE: &str = "offers.json";

pub struct Choices {
    path: PathBuf,
    on: BTreeMap<Offer, bool>,
}

impl Choices {
    /// Reads `offers.json` in `data`. A missing file lists nothing; a file
    /// that can't be read is logged and then lists nothing, until the next
    /// switch writes it again.
    pub fn load(data: &Path) -> Choices {
        let path = data.join(FILE);
        let on = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(on) => on,
                Err(e) => {
                    log::error!(
                        "{} is not a list of offers ({e}); every offer follows the config until one is switched \
                         in the page",
                        path.display()
                    );
                    BTreeMap::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => {
                log::error!("cannot read {}: {e}; every offer follows the config", path.display());
                BTreeMap::new()
            }
        };
        Choices { path, on }
    }

    pub fn get(&self, offer: Offer) -> Option<bool> {
        self.on.get(&offer).copied()
    }

    /// Keeps `offer` on or off. The file is written whole, then renamed
    /// over the old one, so a crash leaves the old file or the new one.
    /// On an error nothing changes.
    pub fn set(&mut self, offer: Offer, on: bool) -> Result<(), String> {
        let mut next = self.on.clone();
        next.insert(offer, on);
        let mut text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        text.push('\n');
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.path)).map_err(|e| {
            format!("cannot save the choice in {}: {e}; the offer stays as it was", self.path.display())
        })?;
        self.on = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-service-choices-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn choices_are_kept_across_a_restart() {
        let data = temp_dir("kept");
        let mut c = Choices::load(&data);
        assert_eq!(c.get(Offer::Ipfs), None, "no file lists nothing");
        c.set(Offer::Ipfs, true).unwrap();
        c.set(Offer::InternetAccess, false).unwrap();
        c.set(Offer::Ipfs, false).unwrap();
        let text = std::fs::read_to_string(data.join(FILE)).unwrap();
        assert_eq!(text, "{\n  \"ipfs\": false,\n  \"internet-access\": false\n}\n");
        let again = Choices::load(&data);
        assert_eq!((again.get(Offer::Ipfs), again.get(Offer::InternetAccess)), (Some(false), Some(false)));
        assert_eq!(again.get(Offer::Vm), None);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_broken_file_lists_nothing_until_a_switch_writes_it() {
        let data = temp_dir("broken");
        std::fs::write(data.join(FILE), "{\"ipfs\": tru").unwrap();
        let mut c = Choices::load(&data);
        assert_eq!(c.get(Offer::Ipfs), None);
        c.set(Offer::Vm, true).unwrap();
        assert_eq!(Choices::load(&data).get(Offer::Vm), Some(true));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_choice_that_cannot_be_saved_changes_nothing() {
        let data = temp_dir("unsaved");
        let mut c = Choices::load(&data.join("no-such-folder"));
        assert!(c.set(Offer::Ipfs, true).unwrap_err().contains("cannot save the choice"));
        assert_eq!(c.get(Offer::Ipfs), None);
        let _ = std::fs::remove_dir_all(&data);
    }
}
