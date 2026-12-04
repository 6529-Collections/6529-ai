//! The registry models the page or the command line chose to serve, kept
//! in `served.json` in the data folder, such as `["qwen3-4b-gguf"]`. The
//! inference offer serves them beside the config's `[[serve]]`, with the
//! engine's defaults, at every start. The service never writes the config.
//!
//! `start-anyway.json` beside it lists the models the person chose to
//! start even though they don't fit this computer's memory, in the same
//! form. The fit check lets them start at every start, until the person
//! stops serving them. It is a file of its own so `served.json` keeps the
//! form older releases read.

use std::path::{Path, PathBuf};

pub const FILE: &str = "served.json";
pub const ANYWAY_FILE: &str = "start-anyway.json";

/// One list of model names, kept in a file.
struct List {
    path: PathBuf,
    names: Vec<String>,
}

impl List {
    /// A missing file lists nothing; a file that can't be read is logged
    /// and then lists nothing, until the next choice writes it again.
    fn load(path: PathBuf, what: &str) -> List {
        let names = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::error!("{} is not a list of model names ({e}); {what} none of them", path.display());
                Vec::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::error!("cannot read {}: {e}; {what} none of its models", path.display());
                Vec::new()
            }
        };
        List { path, names }
    }

    /// The file is written whole, then renamed over the old one, so a
    /// crash leaves the old file or the new one. On an error nothing
    /// changes.
    fn set(&mut self, name: &str, on: bool) -> Result<(), String> {
        if self.names.iter().any(|n| n == name) == on {
            return Ok(());
        }
        let mut next: Vec<String> = self.names.iter().filter(|n| *n != name).cloned().collect();
        if on {
            next.push(name.to_string());
        }
        let mut text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        text.push('\n');
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, &self.path))
            .map_err(|e| format!("cannot save the choice in {}: {e}; nothing changed", self.path.display()))?;
        self.names = next;
        Ok(())
    }
}

pub struct Served {
    served: List,
    anyway: List,
}

impl Served {
    /// Reads `served.json` and `start-anyway.json` in `data`.
    pub fn load(data: &Path) -> Served {
        Served {
            served: List::load(data.join(FILE), "serving"),
            anyway: List::load(data.join(ANYWAY_FILE), "starting anyway"),
        }
    }

    /// The models served, in the order they were chosen.
    pub fn names(&self) -> &[String] {
        &self.served.names
    }

    /// Serves `name` from the next start on, or stops. Stopping also
    /// forgets a choice to start it anyway, so serving it again checks
    /// that it fits.
    pub fn set(&mut self, name: &str, on: bool) -> Result<(), String> {
        self.served.set(name, on)?;
        if !on {
            self.anyway.set(name, false)?;
        }
        Ok(())
    }

    /// Whether the person chose to start `name` even though it doesn't fit.
    pub fn anyway(&self, name: &str) -> bool {
        self.anyway.names.iter().any(|n| n == name)
    }

    /// Starts `name` whether it fits or not, from now on, or checks again.
    pub fn set_anyway(&mut self, name: &str, on: bool) -> Result<(), String> {
        self.anyway.set(name, on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-service-served-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn choices_are_kept_and_read_back() {
        let dir = temp("choices");
        let mut s = Served::load(&dir);
        assert!(s.names().is_empty());
        s.set("a", true).unwrap();
        s.set("b", true).unwrap();
        s.set("a", true).unwrap();
        s.set("b", false).unwrap();
        assert_eq!(Served::load(&dir).names(), ["a"]);
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert!(Served::load(&dir).names().is_empty());
        // A folder that can't take the file changes nothing.
        let mut gone = Served::load(&dir.join("missing"));
        assert!(gone.set("x", true).is_err());
        assert!(gone.names().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_choice_to_start_anyway_is_kept_beside_and_goes_with_the_model() {
        let dir = temp("anyway");
        let mut s = Served::load(&dir);
        s.set("big", true).unwrap();
        s.set_anyway("big", true).unwrap();
        s.set("small", true).unwrap();
        let read = Served::load(&dir);
        assert!(read.anyway("big") && !read.anyway("small"));
        assert_eq!(read.names(), ["big", "small"]);
        // served.json keeps the form older releases read.
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(serde_json::from_str::<Vec<String>>(&text).unwrap(), ["big", "small"]);
        let anyway = std::fs::read_to_string(dir.join(ANYWAY_FILE)).unwrap();
        assert_eq!(serde_json::from_str::<Vec<String>>(&anyway).unwrap(), ["big"]);
        // Stopping forgets it, so serving it again checks once more.
        s.set("big", false).unwrap();
        assert!(!Served::load(&dir).anyway("big"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
