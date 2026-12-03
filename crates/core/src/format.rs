//! Human-readable numbers in Ukrainian and English (adapted from
//! LanRing / RingScan).
//!
//! * [`count`]: thousands grouped from four digits on, with a no-break
//!   space U+00A0 in Ukrainian (`1 234 567`, as Windows groups for uk-UA)
//!   and a comma in English (`1,234,567`). Not the narrow no-break space
//!   U+202F: in Segoe UI Variable it is no wider than the side bearings of
//!   a "1" or a "7", so `1 137 193` read as `1137193`.
//! * [`percent`]: takes a *ratio* (0.123 = 12.3 %), one decimal; Ukrainian
//!   `12,3 %` (plain space before the sign), English `12.3%`. Positive values
//!   under 0.05 % print as `<0.1%` / `<0,1 %`; NaN and infinities as 0.
//! * [`ago`]: elapsed seconds as `just now` (under a minute, or negative
//!   from clock skew), `5 min ago`, `3 h ago`, `1 day ago`, `2 days ago`;
//!   Ukrainian `щойно`, `5 хв тому`, `3 год тому`, `1 день тому`,
//!   `2 дні тому`, `5 днів тому` (plural by [`uk_plural`]). Units are
//!   floored (119 s = `1 min ago`); days are grouped like [`count`].
//! * [`ago_short`]: elapsed seconds for a "last seen" cell where a minute
//!   is too coarse: `now` / `зараз` under 5 s, `12 s` / `12 с` under a
//!   minute, then `3 min` / `3 хв`, `2 h` / `2 год`, `4 d` / `4 д`.
//! * [`dbm`]: a signal level, `-67 dBm` / `-67 дБм` (ASCII hyphen-minus,
//!   so a copied value parses back).
//! * [`mhz`]: a frequency or a bandwidth, `5180 MHz` / `5180 МГц` (no
//!   grouping: channel frequencies read as identifiers).
//! * [`width`]: a channel width, `80 MHz`, `80+80 MHz` / `80 МГц`; `?`
//!   when the width is not known from the elements.
//! * [`uk_plural`]: the Ukrainian plural category of a number.
//! * [`utc_iso`]: unix seconds as ISO 8601 UTC, `2026-11-28T12:00:00Z`
//!   (for the CSV export).

use crate::Lang;
use crate::types::ChannelWidth;

/// Formats an integer with grouped thousands, e.g. `1,234` / `1 234`.
pub fn count(n: u64, lang: Lang) -> String {
    let sep = match lang {
        Lang::En => ",",
        Lang::Uk => "\u{A0}",
    };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 * sep.len());
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(ch);
    }
    out
}

/// Formats a ratio as a percentage, e.g. `0.123` -> `12.3%` / `12,3 %`.
pub fn percent(ratio: f64, lang: Lang) -> String {
    let p = if ratio.is_finite() {
        ratio * 100.0
    } else {
        0.0
    };
    let number = if p > 0.0 && p < 0.05 {
        "<0.1".to_string()
    } else {
        format!("{p:.1}")
    };
    match lang {
        Lang::En => format!("{number}%"),
        Lang::Uk => format!("{} %", localize_decimal(number, lang)),
    }
}

/// Formats a signal level, e.g. `-67 dBm` / `-67 дБм`.
pub fn dbm(value: i32, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{value} dBm"),
        Lang::Uk => format!("{value} дБм"),
    }
}

/// Formats a frequency or bandwidth in MHz, e.g. `5180 MHz` / `5180 МГц`.
pub fn mhz(value: u32, lang: Lang) -> String {
    match lang {
        Lang::En => format!("{value} MHz"),
        Lang::Uk => format!("{value} МГц"),
    }
}

/// Formats a channel width, e.g. `80 MHz`, `80+80 MHz` / `80 МГц`, or `?`
/// when `known` is false (the elements did not tell the width).
pub fn width(w: ChannelWidth, known: bool, lang: Lang) -> String {
    if !known {
        return "?".to_string();
    }
    match w {
        ChannelWidth::W80p80 => match lang {
            Lang::En => "80+80 MHz".to_string(),
            Lang::Uk => "80+80 МГц".to_string(),
        },
        other => mhz(other.mhz(), lang),
    }
}

/// Ukrainian plural category of `n`: 0 = one (1, 21, 101), 1 = few (2–4,
/// 22–24), 2 = many (0, 5–20, 25–30, 111…).
pub fn uk_plural(n: u64) -> usize {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        0
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        1
    } else {
        2
    }
}

/// Formats elapsed seconds, e.g. `3 h ago` / `3 год тому`.
pub fn ago(seconds: i64, lang: Lang) -> String {
    const MIN: i64 = 60;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    if seconds < MIN {
        return match lang {
            Lang::En => "just now".to_string(),
            Lang::Uk => "щойно".to_string(),
        };
    }
    if seconds < HOUR {
        let n = seconds / MIN;
        return match lang {
            Lang::En => format!("{n} min ago"),
            Lang::Uk => format!("{n} хв тому"),
        };
    }
    if seconds < DAY {
        let n = seconds / HOUR;
        return match lang {
            Lang::En => format!("{n} h ago"),
            Lang::Uk => format!("{n} год тому"),
        };
    }
    let n = (seconds / DAY).unsigned_abs();
    let num = count(n, lang);
    match lang {
        Lang::En if n == 1 => "1 day ago".to_string(),
        Lang::En => format!("{num} days ago"),
        Lang::Uk => {
            let word = ["день", "дні", "днів"]
                .get(uk_plural(n))
                .copied()
                .unwrap_or("днів");
            format!("{num} {word} тому")
        }
    }
}

/// Formats elapsed seconds compactly for a "last seen" cell, e.g. `now`,
/// `12 s`, `3 min`, `2 h`, `4 d` / `зараз`, `12 с`, `3 хв`, `2 год`, `4 д`.
/// Negative values (clock skew) count as now; units are floored.
pub fn ago_short(seconds: i64, lang: Lang) -> String {
    const MIN: i64 = 60;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    let (n, en, uk) = if seconds < 5 {
        return match lang {
            Lang::En => "now".to_string(),
            Lang::Uk => "зараз".to_string(),
        };
    } else if seconds < MIN {
        (seconds, "s", "с")
    } else if seconds < HOUR {
        (seconds / MIN, "min", "хв")
    } else if seconds < DAY {
        (seconds / HOUR, "h", "год")
    } else {
        (seconds / DAY, "d", "д")
    };
    let num = count(n.unsigned_abs(), lang);
    match lang {
        Lang::En => format!("{num} {en}"),
        Lang::Uk => format!("{num} {uk}"),
    }
}

/// Unix seconds as ISO 8601 UTC (`2026-11-28T12:00:00Z`), proleptic
/// Gregorian; years outside 0..=9999 are printed with more digits or a
/// sign as needed.
pub fn utc_iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day) (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn localize_decimal(number: String, lang: Lang) -> String {
    match lang {
        Lang::En => number,
        Lang::Uk => number.replace('.', ","),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        assert_eq!(count(0, Lang::En), "0");
        assert_eq!(count(999, Lang::En), "999");
        assert_eq!(count(1000, Lang::En), "1,000");
        assert_eq!(count(1_234_567, Lang::En), "1,234,567");
        assert_eq!(count(1_234_567, Lang::Uk), "1\u{A0}234\u{A0}567");
        assert_eq!(count(12_345, Lang::Uk), "12\u{A0}345");
        assert_eq!(count(100_000, Lang::En), "100,000");
        assert_eq!(count(u64::MAX, Lang::En), "18,446,744,073,709,551,615");
    }

    #[test]
    fn radio_units() {
        assert_eq!(dbm(-67, Lang::En), "-67 dBm");
        assert_eq!(dbm(-67, Lang::Uk), "-67 дБм");
        assert_eq!(dbm(0, Lang::En), "0 dBm");
        assert_eq!(mhz(5180, Lang::En), "5180 MHz");
        assert_eq!(mhz(2412, Lang::Uk), "2412 МГц");
        assert_eq!(width(ChannelWidth::W80, true, Lang::En), "80 MHz");
        assert_eq!(width(ChannelWidth::W320, true, Lang::Uk), "320 МГц");
        assert_eq!(width(ChannelWidth::W80p80, true, Lang::En), "80+80 MHz");
        assert_eq!(width(ChannelWidth::W80p80, true, Lang::Uk), "80+80 МГц");
        assert_eq!(width(ChannelWidth::W20, false, Lang::En), "?");
    }

    #[test]
    fn plurals_uk() {
        let forms: Vec<usize> = [0, 1, 2, 4, 5, 11, 12, 14, 21, 22, 25, 101, 111, 112, 122]
            .iter()
            .map(|&n| uk_plural(n))
            .collect();
        assert_eq!(forms, vec![2, 0, 1, 1, 2, 2, 2, 2, 0, 1, 2, 0, 2, 2, 1]);
    }

    #[test]
    fn agos() {
        let cases: [(i64, &str, &str); 16] = [
            (-50, "just now", "щойно"),
            (0, "just now", "щойно"),
            (59, "just now", "щойно"),
            (60, "1 min ago", "1 хв тому"),
            (119, "1 min ago", "1 хв тому"),
            (300, "5 min ago", "5 хв тому"),
            (3599, "59 min ago", "59 хв тому"),
            (3600, "1 h ago", "1 год тому"),
            (3 * 3600 + 59, "3 h ago", "3 год тому"),
            (86_399, "23 h ago", "23 год тому"),
            (86_400, "1 day ago", "1 день тому"),
            (2 * 86_400, "2 days ago", "2 дні тому"),
            (5 * 86_400, "5 days ago", "5 днів тому"),
            (11 * 86_400, "11 days ago", "11 днів тому"),
            (21 * 86_400, "21 days ago", "21 день тому"),
            (1234 * 86_400, "1,234 days ago", "1\u{A0}234 дні тому"),
        ];
        for (s, en, uk) in cases {
            assert_eq!(ago(s, Lang::En), en, "{s}");
            assert_eq!(ago(s, Lang::Uk), uk, "{s}");
        }
        assert!(ago(i64::MAX, Lang::Uk).ends_with("тому"));
        assert_eq!(ago(i64::MIN, Lang::En), "just now");
    }

    #[test]
    fn short_agos() {
        let cases: [(i64, &str, &str); 9] = [
            (-3, "now", "зараз"),
            (4, "now", "зараз"),
            (5, "5 s", "5 с"),
            (59, "59 s", "59 с"),
            (60, "1 min", "1 хв"),
            (3599, "59 min", "59 хв"),
            (7200, "2 h", "2 год"),
            (86_400 * 4 + 5, "4 d", "4 д"),
            (86_400 * 1500, "1,500 d", "1\u{A0}500 д"),
        ];
        for (s, en, uk) in cases {
            assert_eq!(ago_short(s, Lang::En), en, "{s}");
            assert_eq!(ago_short(s, Lang::Uk), uk, "{s}");
        }
        let _ = ago_short(i64::MAX, Lang::En);
        let _ = ago_short(i64::MIN, Lang::Uk);
    }

    #[test]
    fn iso_times() {
        assert_eq!(utc_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_iso(1_795_867_200), "2026-11-28T12:00:00Z");
        assert_eq!(utc_iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_iso(-1), "1969-12-31T23:59:59Z");
        assert_eq!(utc_iso(4_102_444_799), "2099-12-31T23:59:59Z");
        // Extremes do not panic.
        let _ = utc_iso(i64::MAX / 2);
        let _ = utc_iso(i64::MIN / 2);
    }

    #[test]
    fn percents() {
        assert_eq!(percent(0.123, Lang::En), "12.3%");
        assert_eq!(percent(0.123, Lang::Uk), "12,3 %");
        assert_eq!(percent(0.0, Lang::En), "0.0%");
        assert_eq!(percent(1.0, Lang::Uk), "100,0 %");
        assert_eq!(percent(0.0004, Lang::En), "<0.1%");
        assert_eq!(percent(0.0004, Lang::Uk), "<0,1 %");
        assert_eq!(percent(0.0006, Lang::En), "0.1%");
        assert_eq!(percent(f64::NAN, Lang::En), "0.0%");
        assert_eq!(percent(f64::INFINITY, Lang::Uk), "0,0 %");
        assert_eq!(percent(0.99999, Lang::En), "100.0%");
    }
}
