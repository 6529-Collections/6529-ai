//! The times and dates a release list writes: `2026-12-01T00:00:00Z` (UTC,
//! whole seconds, always `Z`) and `2026-11-02`. Nothing else is accepted, so
//! every list reads the same in every time zone.

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `YYYY-MM-DD` as days since 1970-01-01.
pub fn parse_date(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (digits(&s[0..4])?, digits(&s[5..7])?, digits(&s[8..10])?);
    let y = i64::from(y);
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// `YYYY-MM-DDTHH:MM:SSZ` as Unix seconds (from 1970 on).
pub fn parse_utc(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let day = parse_date(&s[0..10])?;
    let (h, mi, se) = (digits(&s[11..13])?, digits(&s[14..16])?, digits(&s[17..19])?);
    if h > 23 || mi > 59 || se > 59 {
        return None;
    }
    let t = day * 86_400 + i64::from(h * 3600 + mi * 60 + se);
    u64::try_from(t).ok()
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_utc(t: u64) -> String {
    let (y, m, d, secs) = civil(t);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn month(m: i64) -> &'static str {
    MONTHS[usize::try_from(m - 1).unwrap_or(0) % 12]
}

/// A time for a sentence: `14:20 UTC` on the same UTC day as `now`, else
/// `18 Nov 14:20 UTC`.
pub fn clock(t: u64, now: u64) -> String {
    let (_, m, d, secs) = civil(t);
    let hm = format!("{:02}:{:02} UTC", secs / 3600, secs % 3600 / 60);
    if t / 86_400 == now / 86_400 {
        hm
    } else {
        format!("{d} {} {hm}", month(m))
    }
}

/// A date and a time for a deadline: `15 Dec 2026, 00:00 UTC`.
pub fn date_time(t: u64) -> String {
    let (y, m, d, secs) = civil(t);
    format!("{d} {} {y}, {:02}:{:02} UTC", month(m), secs / 3600, secs % 3600 / 60)
}

/// Unix seconds as the year, month, day and seconds of the day
/// (`civil_from_days`).
fn civil(t: u64) -> (i64, i64, i64, u64) {
    let days = i64::try_from(t / 86_400).unwrap_or(0);
    let secs = t % 86_400;
    // civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_times_round_trip() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc("2026-12-01T00:00:00Z"), Some(1_796_083_200));
        assert_eq!(parse_utc("2024-02-29T23:59:59Z"), Some(1_709_251_199));
        for t in [0, 1_796_083_200, 1_709_251_199, 4_102_444_800, 951_782_400] {
            assert_eq!(parse_utc(&format_utc(t)), Some(t), "{t}");
        }
        assert_eq!(parse_date("2026-11-02"), Some(20_759));
    }

    #[test]
    fn times_read_as_a_person_writes_them() {
        let t = parse_utc("2026-11-17T14:20:59Z").unwrap();
        assert_eq!(clock(t, t - 3600), "14:20 UTC");
        assert_eq!(clock(t, t + 86_400), "17 Nov 14:20 UTC");
        assert_eq!(date_time(parse_utc("2026-12-15T00:00:00Z").unwrap()), "15 Dec 2026, 00:00 UTC");
        assert_eq!(date_time(parse_utc("2027-01-01T09:05:00Z").unwrap()), "1 Jan 2027, 09:05 UTC");
    }

    #[test]
    fn only_the_one_form_is_read() {
        for bad in [
            "2026-12-01",
            "2026-12-01T00:00:00",
            "2026-12-01T00:00:00+00:00",
            "2026-12-01 00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-12-01T24:00:00Z",
            "2026-12-01T00:00:00.5Z",
            "+026-12-01T00:00:00Z",
        ] {
            assert_eq!(parse_utc(bad), None, "{bad}");
        }
        for bad in ["2026-1-02", "2026-11-31", "26-11-02", "2026/11/02"] {
            assert_eq!(parse_date(bad), None, "{bad}");
        }
    }
}
