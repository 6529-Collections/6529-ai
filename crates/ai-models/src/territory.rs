//! A license's territories (specification section 3.2) against the
//! territory a provider states.
//!
//! A manifest's `license.conditions.territories` lists ISO 3166-1 alpha-2
//! codes where the license doesn't apply, with `EU` for the European
//! Union, and says whether that covers serving, pinning or both. `EU`
//! covers the member states and the parts of the Union with a code of
//! their own; `US` covers the United States' territories with a code of
//! their own; `GB` covers Gibraltar and the Crown Dependencies. A
//! provider states its own territory as country codes, `territory` in the
//! service's config. The check here only compares codes: it can't tell
//! where a computer is.

use crate::registry::Territories;

/// What a provider does with a model that a license's territories can
/// exclude.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Serving it to others: on the network.
    Serve,
    /// Pinning its files with the IPFS offer, which hands them to any IPFS
    /// peer that asks.
    Pin,
}

impl Use {
    /// The word `territories.appliesTo` uses.
    pub fn word(self) -> &'static str {
        match self {
            Use::Serve => "serve",
            Use::Pin => "pin",
        }
    }
}

/// The 27 member states of the European Union, as ISO 3166-1 alpha-2
/// codes: Greece is `GR` there, where the Union writes `EL`.
pub const EU_MEMBERS: [&str; 27] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IT", "LT", "LU", "LV",
    "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

/// The parts of the European Union with an ISO 3166-1 alpha-2 code of
/// their own: Åland (Finland), and France's French Guiana, Guadeloupe,
/// Saint Martin, Martinique, Réunion and Mayotte. An excluded `EU`
/// covers them with the member states.
pub const EU_PARTS: [&str; 7] = ["AX", "GF", "GP", "MF", "MQ", "RE", "YT"];

/// The United States' territories with an ISO 3166-1 alpha-2 code of
/// their own: American Samoa, Guam, the Northern Mariana Islands, Puerto
/// Rico, the Minor Outlying Islands and the US Virgin Islands. An excluded
/// `US` covers them.
pub const US_PARTS: [&str; 6] = ["AS", "GU", "MP", "PR", "UM", "VI"];

/// Gibraltar and the Crown Dependencies, Guernsey, the Isle of Man and
/// Jersey. They aren't part of the United Kingdom, but an excluded `GB`
/// covers them, so that a license that names the United Kingdom is never
/// read too narrowly. The other British overseas territories stay outside.
pub const GB_PARTS: [&str; 4] = ["GG", "GI", "IM", "JE"];

/// The 249 officially assigned ISO 3166-1 alpha-2 codes, and `XK` for
/// Kosovo, a user-assigned code that the European Commission uses.
const COUNTRIES: &str = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ \
     BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ \
     CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ \
     DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR \
     GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY \
     HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP \
     KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY \
     MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ \
     NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA \
     RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ \
     TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ \
     VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";

/// Whether `code`, in capitals, is a country's ISO 3166-1 alpha-2 code.
pub fn is_country(code: &str) -> bool {
    code.len() == 2 && COUNTRIES.split(' ').filter(|c| !c.is_empty()).any(|c| c == code)
}

/// Checks a code of the provider's territory and returns it in capitals.
/// The codes people write in place of the ISO ones get the ISO one named.
pub fn check_country(code: &str) -> Result<String, String> {
    let upper = code.trim().to_ascii_uppercase();
    let hint = match upper.as_str() {
        "UK" => Some("the United Kingdom is GB"),
        "EL" => Some("Greece is GR"),
        "EU" => Some("EU is not a country; name the member state, such as DE"),
        _ => None,
    };
    if let Some(hint) = hint {
        return Err(format!("{code:?} is not an ISO 3166-1 alpha-2 country code: {hint}"));
    }
    if !is_country(&upper) {
        return Err(format!("{code:?} is not an ISO 3166-1 alpha-2 country code, such as DE or US"));
    }
    Ok(upper)
}

/// Whether the excluded code `by` covers the country `here`: the same
/// code, `EU` and a member state or one of `EU_PARTS`, `US` and one of
/// `US_PARTS`, or `GB` and one of `GB_PARTS`.
pub fn covers(by: &str, here: &str) -> bool {
    by.eq_ignore_ascii_case(here)
        || (by.eq_ignore_ascii_case("EU") && (EU_MEMBERS.contains(&here) || EU_PARTS.contains(&here)))
        || (by.eq_ignore_ascii_case("US") && US_PARTS.contains(&here))
        || (by.eq_ignore_ascii_case("GB") && GB_PARTS.contains(&here))
}

impl Territories {
    /// Whether the exclusion covers `what`.
    pub fn covers_use(&self, what: Use) -> bool {
        self.applies_to.iter().any(|a| a == what.word())
    }

    /// The provider's countries in `here` that the exclusion covers, each
    /// with the excluded code that covers it, in `here`'s order.
    pub fn excluded_here(&self, here: &[String]) -> Vec<(String, String)> {
        here.iter()
            .filter_map(|h| self.excluded.iter().find(|by| covers(by, h)).map(|by| (h.clone(), by.clone())))
            .collect()
    }
}

/// Checks a manifest's territories: at least one excluded code, each a
/// country's ISO 3166-1 alpha-2 code in capitals or `EU`, and `appliesTo`
/// of `serve`, `pin` or both.
pub fn check_territories(t: &Territories) -> Result<(), String> {
    if t.excluded.is_empty() {
        return Err("license.conditions.territories excludes no territory".into());
    }
    for (i, code) in t.excluded.iter().enumerate() {
        if code != "EU" && !is_country(code) {
            return Err(format!(
                "license.conditions.territories: {code:?} is neither an ISO 3166-1 alpha-2 code in capitals nor EU"
            ));
        }
        if t.excluded[..i].contains(code) {
            return Err(format!("license.conditions.territories lists {code} twice"));
        }
    }
    if t.applies_to.is_empty() {
        return Err("license.conditions.territories.appliesTo names neither serve nor pin".into());
    }
    for (i, a) in t.applies_to.iter().enumerate() {
        if a != "serve" && a != "pin" {
            return Err(format!("license.conditions.territories.appliesTo: {a:?} is neither serve nor pin"));
        }
        if t.applies_to[..i].contains(a) {
            return Err(format!("license.conditions.territories.appliesTo lists {a} twice"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn territories(excluded: &[&str], applies_to: &[&str]) -> Territories {
        Territories {
            excluded: excluded.iter().map(|s| s.to_string()).collect(),
            applies_to: applies_to.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn here(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_code_list_has_every_assigned_code_once() {
        let codes: Vec<&str> = COUNTRIES.split(' ').filter(|c| !c.is_empty()).collect();
        assert_eq!(codes.len(), 250, "249 assigned codes and XK");
        let mut sorted = codes.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, codes, "in order, each once");
        assert!(EU_MEMBERS.iter().all(|m| is_country(m)));
        assert!(is_country("GB") && is_country("US") && is_country("KR") && !is_country("UK") && !is_country("EU"));
    }

    #[test]
    fn the_providers_codes_are_checked_and_capitalized() {
        assert_eq!(check_country("de").unwrap(), "DE");
        assert_eq!(check_country(" US ").unwrap(), "US");
        for (bad, want) in [("UK", "GB"), ("EL", "GR"), ("EU", "member state"), ("ZZ", "such as DE"), ("DEU", "DE")] {
            let e = check_country(bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
    }

    #[test]
    fn eu_covers_its_member_states_and_a_code_covers_itself() {
        let t = territories(&["EU", "GB", "KR"], &["serve", "pin"]);
        assert_eq!(t.excluded_here(&here(&["DE"])), [("DE".to_string(), "EU".to_string())]);
        assert_eq!(t.excluded_here(&here(&["GB"])), [("GB".to_string(), "GB".to_string())]);
        assert_eq!(t.excluded_here(&here(&["US", "FR", "KR"])).len(), 2);
        assert!(t.excluded_here(&here(&["US"])).is_empty());
        assert!(t.excluded_here(&here(&["CH", "NO"])).is_empty(), "outside the Union");
        assert!(t.excluded_here(&[]).is_empty());
        assert!(t.covers_use(Use::Serve) && t.covers_use(Use::Pin));
        let pin_only = territories(&["US"], &["pin"]);
        assert!(pin_only.covers_use(Use::Pin) && !pin_only.covers_use(Use::Serve));
    }

    #[test]
    fn eu_us_and_gb_cover_their_parts_with_codes_of_their_own() {
        assert!(EU_PARTS.iter().chain(US_PARTS.iter()).chain(GB_PARTS.iter()).all(|p| is_country(p)));
        assert!(EU_PARTS.iter().all(|p| !EU_MEMBERS.contains(p)));
        let eu = territories(&["EU"], &["serve", "pin"]);
        for part in ["RE", "GP", "MQ", "GF", "YT", "MF", "AX"] {
            assert_eq!(eu.excluded_here(&here(&[part])), [(part.to_string(), "EU".to_string())], "{part}");
        }
        let all_four = territories(&["EU", "GB", "KR", "US"], &["serve", "pin"]);
        for part in ["PR", "GU", "VI", "AS", "MP", "UM"] {
            assert_eq!(all_four.excluded_here(&here(&[part])), [(part.to_string(), "US".to_string())], "{part}");
        }
        assert_eq!(all_four.excluded_here(&here(&["PR", "RE"])).len(), 2);
        // An excluded GB covers Gibraltar and the Crown Dependencies; an
        // exclusion of the EU or the US alone doesn't.
        let gb_only = territories(&["GB"], &["serve"]);
        let eu_and_us = territories(&["EU", "US"], &["serve", "pin"]);
        for part in ["GI", "JE", "GG", "IM"] {
            assert_eq!(gb_only.excluded_here(&here(&[part])), [(part.to_string(), "GB".to_string())], "{part}");
            assert_eq!(all_four.excluded_here(&here(&[part])), [(part.to_string(), "GB".to_string())], "{part}");
            assert!(eu_and_us.excluded_here(&here(&[part])).is_empty(), "{part}");
        }
        assert!(gb_only.excluded_here(&here(&["PR", "RE", "DE"])).is_empty());
        // Outside them all: Saint Barthélemy left the Union in 2012,
        // Greenland and the Faroes are Danish but outside it, and the other
        // British overseas territories stay outside GB.
        for outside in ["BL", "GL", "FO", "PM", "NC", "PF", "BM", "KY", "FK", "VG", "CA"] {
            assert!(all_four.excluded_here(&here(&[outside])).is_empty(), "{outside}");
        }
    }

    #[test]
    fn a_manifests_territories_must_be_well_formed() {
        check_territories(&territories(&["EU", "GB", "KR", "US"], &["serve", "pin"])).unwrap();
        check_territories(&territories(&["CN"], &["pin"])).unwrap();
        for (excluded, applies, want) in [
            (vec![], vec!["pin"], "no territory"),
            (vec!["gb"], vec!["pin"], "capitals"),
            (vec!["UK"], vec!["pin"], "ISO"),
            (vec!["GB", "GB"], vec!["pin"], "twice"),
            (vec!["GB"], vec![], "neither serve nor pin"),
            (vec!["GB"], vec!["distribute"], "neither serve nor pin"),
            (vec!["GB"], vec!["pin", "pin"], "twice"),
        ] {
            let e = check_territories(&territories(&excluded, &applies)).unwrap_err();
            assert!(e.contains(want), "{excluded:?} {applies:?}: {e}");
        }
    }
}
