//! What a `.deb` needs: the relations of its `Pre-Depends` and `Depends`
//! that no installed package meets (`docs/updates.md`, section 8.3).
//! `dpkg -i` doesn't fetch what a package needs: it unpacks the package,
//! fails to configure it, and leaves it unpacked with the service down. So
//! the updater checks first, and installs nothing while one is missing.
//!
//! A relation it can't read counts as met: `dpkg -i` judges it.
//!
//! Only the `.deb`'s updater asks dpkg; elsewhere only the tests use most
//! of this.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// The `dpkg-query -W -f` format [`installed`] reads: one line per package
/// dpkg knows, its fields split by tabs.
pub const QUERY_FORMAT: &str = "${Package}\t${Status}\t${Version}\t${Provides}\n";

/// A package dpkg has installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Have {
    pub name: String,
    pub version: String,
    /// The virtual packages it provides, with the version a `(= V)` names.
    pub provides: Vec<(String, Option<String>)>,
}

/// The installed packages in `dpkg-query`'s output ([`QUERY_FORMAT`]): those
/// whose status ends in `installed`. One removed but with its config kept
/// (`config-files`), or unpacked and not configured, isn't.
pub fn installed(out: &str) -> Vec<Have> {
    out.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (name, status, version) = (f.next()?.trim(), f.next()?, f.next()?.trim());
            if name.is_empty() || status.split_whitespace().nth(2) != Some("installed") {
                return None;
            }
            let provides = f
                .next()
                .unwrap_or("")
                .split(',')
                .filter_map(relation)
                .map(|(n, rule)| (n, rule.and_then(|(op, v)| (op == "=").then_some(v))))
                .collect();
            Some(Have { name: name.to_string(), version: version.to_string(), provides })
        })
        .collect()
}

/// `Pre-Depends` and `Depends` from `dpkg-deb -f FILE Pre-Depends Depends`,
/// which prints `Field: value` for each one the package has, a long value
/// folded onto lines that begin with a space. One list, split by commas.
pub fn relations(fields: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut ours = false;
    for line in fields.lines() {
        if line.starts_with([' ', '\t']) {
            if ours {
                if let Some(last) = out.last_mut() {
                    last.push(' ');
                    last.push_str(line.trim());
                }
            }
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            ours = false;
            continue;
        };
        ours = name.eq_ignore_ascii_case("Depends") || name.eq_ignore_ascii_case("Pre-Depends");
        if ours {
            out.push(value.trim().to_string());
        }
    }
    out.retain(|v| !v.is_empty());
    out.join(", ")
}

/// One relation, `name[:arch] [(op version)]`: the name, and the rule when
/// it has one. None for an empty one.
fn relation(s: &str) -> Option<(String, Option<(String, String)>)> {
    let s = s.trim();
    let end = s.find(|c: char| c.is_whitespace() || c == '(').unwrap_or(s.len());
    let name = s[..end].split(':').next().unwrap_or("").trim();
    if name.is_empty() {
        return None;
    }
    let rule = s[end..].trim_start().strip_prefix('(').and_then(|r| r.split_once(')')).map(|(inner, _)| {
        let inner = inner.trim();
        // A Debian version begins with a digit.
        let at = inner.find(|c: char| c.is_ascii_alphanumeric() || c.is_whitespace()).unwrap_or(inner.len());
        let (op, v) = (inner[..at].trim(), inner[at..].trim());
        // One that can't be read has an operator dpkg doesn't have.
        if v.is_empty() {
            return ("?".to_string(), String::new());
        }
        (op.to_string(), v.to_string())
    });
    Some((name.to_string(), rule))
}

/// The rule's operator as `dpkg --compare-versions` names it. `<` and `>`
/// are dpkg's old spellings of `<=` and `>=`.
fn op_word(op: &str) -> Option<&'static str> {
    Some(match op {
        "<<" => "lt",
        "<=" | "<" => "le",
        "=" => "eq",
        ">=" | ">" => "ge",
        ">>" => "gt",
        _ => return None,
    })
}

/// Whether `have` meets one alternative. `holds(a, op, b)` is
/// `dpkg --compare-versions a op b`.
fn met(alt: &str, have: &[Have], holds: &dyn Fn(&str, &str, &str) -> bool) -> bool {
    let Some((name, rule)) = relation(alt) else { return true };
    let rule = match &rule {
        None => None,
        Some((op, v)) => match op_word(op) {
            Some(w) => Some((w, v.as_str())),
            None => return true,
        },
    };
    have.iter().any(|h| {
        let real = h.name == name && rule.is_none_or(|(op, v)| holds(&h.version, op, v));
        // A versioned relation is met by a virtual package only when it
        // provides a version.
        let virtual_met = h.provides.iter().any(|(p, pv)| {
            *p == name
                && match (rule, pv) {
                    (None, _) => true,
                    (Some((op, v)), Some(pv)) => holds(pv, op, v),
                    (Some(_), None) => false,
                }
        });
        real || virtual_met
    })
}

/// The relations in `depends` (from [`relations`]) that nothing in `have`
/// meets, each as the package writes it, such as `acl` or
/// `debconf (>= 0.5) | debconf-2.0`.
pub fn unmet(depends: &str, have: &[Have], holds: &dyn Fn(&str, &str, &str) -> bool) -> Vec<String> {
    depends
        .split(',')
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .filter(|g| !g.split('|').any(|alt| met(alt, have, holds)))
        .map(str::to_string)
        .collect()
}

/// The package to install for a relation: its first alternative's name.
pub fn package_of(relation_text: &str) -> String {
    relation_text
        .split('|')
        .next()
        .and_then(relation)
        .map(|(n, _)| n)
        .unwrap_or_else(|| relation_text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Versions as dot-separated numbers, enough for these tests; the
    /// updater asks dpkg.
    fn holds(a: &str, op: &str, b: &str) -> bool {
        let n = |s: &str| s.split(['.', '-', '~']).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
        let o = n(a).cmp(&n(b));
        match op {
            "lt" => o.is_lt(),
            "le" => o.is_le(),
            "eq" => o.is_eq(),
            "ge" => o.is_ge(),
            "gt" => o.is_gt(),
            _ => panic!("{op}"),
        }
    }

    const RC5: &str = "libc6 (>= 2.34), libstdc++6, libgcc-s1, debconf (>= 0.5) | debconf-2.0, passwd";

    fn stock() -> String {
        [
            "libc6\tinstall ok installed\t2.39-0ubuntu8.6\t",
            "libstdc++6\tinstall ok installed\t14.2.0-4ubuntu2~24.04\t",
            "libgcc-s1\tinstall ok installed\t14.2.0-4ubuntu2~24.04\t",
            "debconf\tinstall ok installed\t1.5.86ubuntu1\tdebconf-2.0",
            "passwd\tinstall ok installed\t1:4.13+dfsg1-4ubuntu3.2\t",
            "acl\tdeinstall ok config-files\t2.3.2-1build1\t",
            "ffmpeg\tunknown ok not-installed\t\t",
        ]
        .join("\n")
    }

    #[test]
    fn a_stock_server_meets_rc5_and_lacks_acl() {
        let have = installed(&stock());
        assert_eq!(have.len(), 5, "config-files and not-installed aren't installed: {have:?}");
        assert!(unmet(RC5, &have, &holds).is_empty());
        assert_eq!(unmet(&format!("{RC5}, acl"), &have, &holds), ["acl"]);
        assert_eq!(package_of("acl"), "acl");
    }

    #[test]
    fn a_version_rule_counts() {
        let old = "libc6\tinstall ok installed\t2.31-13\t\n";
        let have = installed(old);
        assert_eq!(unmet("libc6 (>= 2.34)", &have, &holds), ["libc6 (>= 2.34)"]);
        assert!(unmet("libc6 (>= 2.31)", &have, &holds).is_empty());
        assert!(unmet("libc6 (<< 3)", &have, &holds).is_empty());
        assert_eq!(unmet("libc6 (>> 2.31-13)", &have, &holds), ["libc6 (>> 2.31-13)"]);
        assert_eq!(package_of("libc6 (>= 2.34)"), "libc6");
    }

    #[test]
    fn an_alternative_or_a_virtual_package_meets_a_relation() {
        // cdebconf in place of debconf, as on some Debian systems.
        let have = installed("cdebconf\tinstall ok installed\t0.270\tdebconf-2.0\n");
        assert!(unmet("debconf (>= 0.5) | debconf-2.0", &have, &holds).is_empty());
        assert_eq!(package_of("debconf (>= 0.5) | debconf-2.0"), "debconf");
        // A versioned relation needs a versioned Provides.
        assert_eq!(unmet("debconf-2.0 (>= 1)", &have, &holds), ["debconf-2.0 (>= 1)"]);
        let have = installed("x\tinstall ok installed\t1\tdebconf-2.0 (= 2.0), other\n");
        assert!(unmet("debconf-2.0 (>= 1)", &have, &holds).is_empty());
        assert!(unmet("other", &have, &holds).is_empty());
    }

    #[test]
    fn half_installed_packages_dont_count() {
        let have = installed("acl\tinstall ok unpacked\t2.3.2-1\t\nacl\tinstall reinstreq half-installed\t2.3.2-1\t\n");
        assert!(have.is_empty());
        assert_eq!(unmet("acl", &have, &holds), ["acl"]);
    }

    #[test]
    fn architecture_qualifiers_and_what_cant_be_read_are_left_to_dpkg() {
        let have = installed("python3\tinstall ok installed\t3.12.3-0ubuntu2\t\n");
        assert!(unmet("python3:any (>= 3.10)", &have, &holds).is_empty());
        // An operator dpkg doesn't have, a rule that can't be read, and an
        // empty alternative: dpkg's to judge.
        assert!(unmet("nothing (~= 1)", &have, &holds).is_empty());
        assert!(unmet("nothing (1.0)", &have, &holds).is_empty());
        assert!(unmet("nothing ()", &have, &holds).is_empty());
        assert!(unmet("nothing | ", &have, &holds).is_empty());
        assert!(unmet(" , ,", &have, &holds).is_empty());
    }

    #[test]
    fn dpkg_deb_fields_folded_or_not_make_one_list() {
        let out = "Pre-Depends: dpkg (>= 1.17)\nDepends: libc6 (>= 2.34), acl,\n passwd\n";
        assert_eq!(relations(out), "dpkg (>= 1.17), libc6 (>= 2.34), acl, passwd");
        assert_eq!(relations("Depends: acl\n"), "acl");
        assert_eq!(relations(""), "");
        assert_eq!(relations("Package: 6529-ai\nDepends: acl\nRecommends: ffmpeg\n ffmpeg2\n"), "acl");
    }
}
