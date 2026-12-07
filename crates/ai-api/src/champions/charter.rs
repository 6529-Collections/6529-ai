//! A champion's charter: what it is for, the sources it reads, its
//! knowledge stores and its limits. The founder writes it in the page;
//! [`Charter::text`] renders it as one plain-text document, and the
//! document's SHA-256 is the charter's hash. The champion reads the same
//! text before each decision, and its acts are checked against the
//! limits here, never against anything the model says.

use ai_chain::wallet::{amount_text, parse_amount};
use ai_keys::Address;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The charter's text format.
pub const FORMAT_LINE: &str = "6529 AI champion charter, format 1";
/// The most sources, stores and payees a charter names.
pub const MAX_SOURCES: usize = 8;
pub const MAX_STORES: usize = ai_chain::champion::MAX_STORES;
pub const MAX_PAYEES: usize = 8;
/// The longest purpose, name and source address, in characters.
pub const MAX_PURPOSE: usize = 4_000;
pub const MAX_NAME: usize = 60;
pub const MAX_URL: usize = 500;
/// The most posts and documents one wake may add.
pub const MAX_POSTS_PER_WAKE: u8 = 5;
pub const MAX_DOCS_PER_WAKE: u8 = 8;

/// A source the champion reads at each wake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    /// An HTTPS address.
    pub url: String,
    /// Whether the charter counts what it says as trusted. A fact from
    /// untrusted sources alone needs [`Limits::agree`] of them.
    pub trusted: bool,
}

/// A knowledge store: its name, and whether it is public or encrypted.
/// Its index is its place in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoreDecl {
    pub name: String,
    pub encrypted: bool,
}

/// What the champion may do in one day and one act.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    /// The most $fake6529 that leaves the champion's wallet in one UTC day,
    /// each transaction's most fee included, as text such as "1.5".
    pub daily_cap: String,
    /// The most one payment sends.
    pub per_payment: String,
    /// The addresses a payment may go to; none, and it pays no one.
    #[serde(default)]
    pub payees: Vec<String>,
    /// The most one payment channel locks, to buy its thinking.
    pub per_channel: String,
    /// The most posts to its log in one wake.
    pub posts_per_wake: u8,
    /// The most documents it accepts into its stores in one wake.
    pub docs_per_wake: u8,
    /// How many untrusted sources must agree before a fact they alone
    /// give is accepted: 2 or more.
    pub agree: u8,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            daily_cap: "0.5".into(),
            per_payment: "0.1".into(),
            payees: Vec::new(),
            per_channel: "0.2".into(),
            posts_per_wake: 2,
            docs_per_wake: 4,
            agree: 2,
        }
    }
}

/// The charter as the founder sets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Charter {
    pub purpose: String,
    #[serde(default)]
    pub sources: Vec<Source>,
    pub stores: Vec<StoreDecl>,
    #[serde(default)]
    pub limits: Limits,
}

/// The limits in base units, as a wake checks them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caps {
    pub daily: u128,
    pub per_payment: u128,
    pub per_channel: u128,
    pub payees: Vec<Address>,
    pub posts: u8,
    pub docs: u8,
    pub agree: u8,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Charter {
    /// Checks the charter, `name` with it, and gives its limits in base
    /// units.
    ///
    /// # Errors
    ///
    /// The first field that is empty, too long, or not a value it takes.
    pub fn check(&self, name: &str) -> Result<Caps, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(['\n', '\r']) {
            return Err(format!("a name of 1 to {MAX_NAME} characters on one line"));
        }
        if self.purpose.trim().is_empty() || self.purpose.chars().count() > MAX_PURPOSE {
            return Err(format!("a purpose of 1 to {MAX_PURPOSE} characters"));
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(format!("at most {MAX_SOURCES} sources"));
        }
        for s in &self.sources {
            check_source(&s.url)?;
        }
        let mut urls: Vec<&str> = self.sources.iter().map(|s| s.url.trim()).collect();
        urls.sort_unstable();
        if urls.windows(2).any(|w| w[0] == w[1]) {
            return Err("a source is listed twice".into());
        }
        if self.stores.is_empty() || self.stores.len() > MAX_STORES {
            return Err(format!("1 to {MAX_STORES} knowledge stores"));
        }
        for s in &self.stores {
            let n = s.name.trim();
            if n.is_empty() || n.chars().count() > MAX_NAME || n.contains(['\n', '\r']) {
                return Err(format!("a store's name of 1 to {MAX_NAME} characters on one line"));
            }
        }
        let l = &self.limits;
        let amount = |what: &str, t: &str| parse_amount(t).map_err(|e| format!("{what}: {e}"));
        let daily = amount("the daily cap", &l.daily_cap)?;
        if daily == 0 {
            return Err("a daily cap above 0".into());
        }
        let per_payment = amount("the most for one payment", &l.per_payment)?;
        let per_channel = amount("the most for one channel", &l.per_channel)?;
        if l.payees.len() > MAX_PAYEES {
            return Err(format!("at most {MAX_PAYEES} payees"));
        }
        let payees = l
            .payees
            .iter()
            .map(|p| Address::parse(p.trim()).map_err(|e| format!("payee {p:?}: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        if l.posts_per_wake > MAX_POSTS_PER_WAKE {
            return Err(format!("at most {MAX_POSTS_PER_WAKE} posts a wake"));
        }
        if l.docs_per_wake > MAX_DOCS_PER_WAKE {
            return Err(format!("at most {MAX_DOCS_PER_WAKE} documents a wake"));
        }
        if l.agree < 2 {
            return Err("untrusted sources agree in twos or more".into());
        }
        Ok(Caps {
            daily,
            per_payment,
            per_channel,
            payees,
            posts: l.posts_per_wake,
            docs: l.docs_per_wake,
            agree: l.agree,
        })
    }

    /// The charter as one plain-text document: the format line, the name,
    /// the purpose, then the sources, stores and limits, one per line. Its
    /// SHA-256 is [`Charter::hash`].
    pub fn text(&self, name: &str) -> String {
        let mut t = format!("{FORMAT_LINE}\nName: {}\n\nPurpose\n", one_line(name));
        for line in self.purpose.trim().lines() {
            t.push_str(line.trim_end());
            t.push('\n');
        }
        t.push_str("\nSources\n");
        if self.sources.is_empty() {
            t.push_str("- none\n");
        }
        for s in &self.sources {
            t.push_str(&format!("- {} {}\n", if s.trusted { "trusted" } else { "untrusted" }, s.url.trim()));
        }
        t.push_str("\nKnowledge stores\n");
        for (i, s) in self.stores.iter().enumerate() {
            let kind = if s.encrypted { "encrypted" } else { "public" };
            t.push_str(&format!("- {i} {kind}: {}\n", one_line(&s.name)));
        }
        let l = &self.limits;
        let amt = |s: &str| parse_amount(s).map(amount_text).unwrap_or_else(|_| s.trim().to_string());
        t.push_str("\nLimits\n");
        t.push_str(&format!("- Daily cap, fees included: {} $fake6529\n", amt(&l.daily_cap)));
        t.push_str(&format!("- Most for one payment: {} $fake6529\n", amt(&l.per_payment)));
        let payees: Vec<String> = l.payees.iter().map(|p| p.trim().to_ascii_lowercase()).collect();
        t.push_str(&format!("- Payees: {}\n", if payees.is_empty() { "none".into() } else { payees.join(", ") }));
        t.push_str(&format!("- Most for one payment channel: {} $fake6529\n", amt(&l.per_channel)));
        t.push_str(&format!("- Posts a wake: {}\n", l.posts_per_wake));
        t.push_str(&format!("- Documents a wake: {}\n", l.docs_per_wake));
        t.push_str(&format!("- Untrusted sources that must agree: {}\n", l.agree));
        t
    }

    /// The SHA-256 of [`Charter::text`].
    pub fn hash(&self, name: &str) -> [u8; 32] {
        Sha256::digest(self.text(name).as_bytes()).into()
    }

    /// Whether `next` keeps each store this charter has, by place, name
    /// and kind: a store's root records name it by index, so a store never
    /// changes or goes.
    ///
    /// # Errors
    ///
    /// The first store `next` drops or changes.
    pub fn keeps_stores(&self, next: &Charter) -> Result<(), String> {
        for (i, s) in self.stores.iter().enumerate() {
            match next.stores.get(i) {
                Some(n) if n.name.trim() == s.name.trim() && n.encrypted == s.encrypted => {}
                _ => return Err(format!("store {i}, {}, stays as it is: stores can be added, not changed", s.name)),
            }
        }
        Ok(())
    }
}

/// A source's address: HTTPS, at most [`MAX_URL`] characters, with a host.
///
/// # Errors
///
/// Why the address isn't one.
pub fn check_source(url: &str) -> Result<reqwest::Url, String> {
    let url = url.trim();
    if url.len() > MAX_URL {
        return Err(format!("a source's address is at most {MAX_URL} characters"));
    }
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("{url:?} is not an address: {e}"))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(str::is_empty) {
        return Err(format!("{url:?}: a source is an https:// address"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("{url:?}: a source carries no name or password"));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> Charter {
        Charter {
            purpose: "Keep notes on the 6529 network's\nreleases.".into(),
            sources: vec![
                Source { url: "https://example.org/releases".into(), trusted: true },
                Source { url: "https://example.com/news".into(), trusted: false },
            ],
            stores: vec![
                StoreDecl { name: "notes".into(), encrypted: false },
                StoreDecl { name: "private".into(), encrypted: true },
            ],
            limits: Limits { payees: vec!["0x00000000000000000000000000000000000000aa".into()], ..Limits::default() },
        }
    }

    #[test]
    fn the_text_names_every_field_and_its_hash_follows_it() {
        let c = sample();
        let t = c.text("Scribe");
        assert!(t.starts_with("6529 AI champion charter, format 1\nName: Scribe\n"));
        assert!(t.contains("- trusted https://example.org/releases\n"));
        assert!(t.contains("- 1 encrypted: private\n"));
        assert!(t.contains("- Daily cap, fees included: 0.5 $fake6529\n"));
        assert!(t.contains("- Payees: 0x00000000000000000000000000000000000000aa\n"));
        assert_eq!(c.hash("Scribe"), <[u8; 32]>::from(Sha256::digest(t.as_bytes())));
        let mut other = c.clone();
        other.limits.daily_cap = "0.6".into();
        assert_ne!(other.hash("Scribe"), c.hash("Scribe"));
        assert_ne!(c.hash("Scribe 2"), c.hash("Scribe"));
    }

    #[test]
    fn the_checks_refuse_what_a_wake_could_not_keep() {
        let c = sample();
        let caps = c.check("Scribe").unwrap();
        assert_eq!(caps.daily, 500_000_000_000_000_000);
        assert_eq!(caps.payees.len(), 1);
        let bad = |f: &dyn Fn(&mut Charter)| {
            let mut x = sample();
            f(&mut x);
            x.check("Scribe").is_err()
        };
        assert!(bad(&|x| x.purpose = " ".into()));
        assert!(bad(&|x| x.sources.push(Source { url: "http://example.org".into(), trusted: true })));
        assert!(bad(&|x| x.sources.push(Source { url: "https://u:p@example.org/".into(), trusted: true })));
        assert!(bad(&|x| x.sources.push(x.sources[0].clone())));
        assert!(bad(&|x| x.stores.clear()));
        assert!(bad(&|x| x.stores.extend(vec![x.stores[0].clone(); 3])));
        assert!(bad(&|x| x.limits.daily_cap = "0".into()));
        assert!(bad(&|x| x.limits.payees.push("not an address".into())));
        assert!(bad(&|x| x.limits.agree = 1));
        assert!(bad(&|x| x.limits.posts_per_wake = 9));
        assert!(sample().check("").is_err());
        assert!(sample().check("two\nlines").is_err());
    }

    #[test]
    fn stores_are_added_never_changed() {
        let c = sample();
        let mut more = c.clone();
        more.stores.push(StoreDecl { name: "more".into(), encrypted: false });
        assert!(c.keeps_stores(&more).is_ok());
        let mut changed = c.clone();
        changed.stores[1].encrypted = false;
        assert!(c.keeps_stores(&changed).is_err());
        let mut fewer = c.clone();
        fewer.stores.pop();
        assert!(c.keeps_stores(&fewer).is_err());
    }
}
