//! Sanitizing strings that came from the radio (SPEC.md §1.1, §4).
//!
//! Every SSID, WPS device name or manufacturer a transmitter sends goes
//! through [`sanitize_name`] before it is shown (copied from LanRing). The
//! function makes the string safe to show in a single table cell:
//!
//! * C0 controls (U+0000–U+001F), DEL (U+007F) and C1 controls
//!   (U+0080–U+009F) are dropped, except that tab, line feed, carriage
//!   return and NEL count as whitespace;
//! * bidirectional embeddings and overrides (U+202A–U+202E), isolates
//!   (U+2066–U+2069) and the Arabic letter mark (U+061C) are dropped, so a
//!   name cannot reverse the text that follows it ("RTL override spoofing");
//! * zero-width and invisible characters are dropped: U+200B–U+200F
//!   (ZWSP, ZWNJ, ZWJ, LRM, RLM), U+2060–U+2064 (word joiner, invisible
//!   operators), U+FEFF (BOM / ZWNBSP), U+180E, U+00AD (soft hyphen),
//!   U+FFF9–U+FFFB (interlinear annotations), the Hangul fillers (U+115F,
//!   U+1160, U+3164, U+FFA0) and the tag block U+E0000–U+E007F;
//! * any run of Unicode whitespace (including no-break spaces and the line
//!   and paragraph separators) becomes one ASCII space; leading and
//!   trailing whitespace is removed;
//! * the result is capped at `max_chars` Unicode scalar values: a longer
//!   string is cut on a char boundary to `max_chars - 1` characters plus a
//!   horizontal ellipsis `…` (U+2026), so the cut is visible. Any trailing
//!   space before the ellipsis is removed. `max_chars == 0` gives an empty
//!   string.
//!
//! Combining marks and emoji (including the variation selectors they use)
//! are kept: they render inside their own cell and cannot move other text.
//!
//! SSIDs are up to 32 arbitrary bytes, not necessarily UTF-8:
//! [`ssid_display`] turns them into the display form (or `None` for a
//! hidden network) and [`ssid_hex`] gives the lossless form for export.
//! An SSID is the name a user picks a network by, so its display form
//! does not drop what it cannot show: it **escapes** it. Invalid UTF-8,
//! control characters (ESC, CR, BEL, …), bidi controls, zero-width and
//! other invisible characters, whitespace other than the plain space, and
//! leading or trailing spaces all become visible `\xNN` / `\u{…}`
//! escapes. So a terminal never receives a raw escape sequence, and a
//! name padded with invisible characters cannot pass for another
//! network's name ("Home\u{200B}Net" next to "HomeNet"). Look-alike
//! letters from other scripts (Cyrillic "о" for Latin "o") are not
//! detected; the BSSID column tells such networks apart.

// Radio and OS data pass through here: no indexing, unwrap or expect
// outside the tests.
#![cfg_attr(
    not(test),
    deny(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)
)]

/// Maximum visible characters of a displayed SSID.
pub const SSID_MAX_CHARS: usize = 32;

use std::fmt::Write as _;

/// The ellipsis appended to a string that was cut.
pub const ELLIPSIS: char = '\u{2026}';

/// Whether `c` is removed outright (control, bidi, invisible).
fn is_stripped(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{8}'
            | '\u{B}'..='\u{C}'
            | '\u{E}'..='\u{1F}'
            | '\u{7F}'..='\u{84}'
            | '\u{86}'..='\u{9F}'
            | '\u{AD}'
            | '\u{61C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Cleans a string from the network for display: see the module docs for
/// the exact rules. The result never contains control, bidi or zero-width
/// characters, never starts or ends with a space, never has two spaces in
/// a row and has at most `max_chars` characters.
pub fn sanitize_name(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(s.len().min(max_chars.saturating_mul(4)));
    let mut chars = 0usize;
    let mut pending_space = false;
    let mut cut = false;
    for c in s.chars() {
        if c.is_whitespace() {
            // Leading whitespace is dropped; inner runs become one space.
            pending_space = chars > 0;
            continue;
        }
        if is_stripped(c) {
            continue;
        }
        let need = usize::from(pending_space) + 1;
        if chars + need > max_chars {
            cut = true;
            break;
        }
        if pending_space {
            out.push(' ');
            chars += 1;
            pending_space = false;
        }
        out.push(c);
        chars += 1;
    }
    if cut {
        // Make room for the ellipsis: drop the last character (and a space
        // that would end up right before the ellipsis).
        while chars + 1 > max_chars || out.ends_with(' ') {
            if out.pop().is_none() {
                break;
            }
            chars = chars.saturating_sub(1);
        }
        out.push(ELLIPSIS);
    }
    out
}

/// [`sanitize_name`] that gives `None` for a string that is empty after
/// cleaning (the usual way merge functions treat junk names).
pub fn sanitize_opt(s: &str, max_chars: usize) -> Option<String> {
    let clean = sanitize_name(s, max_chars);
    (!clean.is_empty()).then_some(clean)
}

/// Appends `b` as `\xNN` (upper-case hex).
fn push_escaped(out: &mut String, b: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push_str("\\x");
    for nibble in [b >> 4, b & 0x0F] {
        if let Some(&h) = HEX.get(usize::from(nibble)) {
            out.push(char::from(h));
        }
    }
}

/// Whether `c` is an invisible character an SSID must not hide behind,
/// beyond [`is_stripped`]: the combining grapheme joiner, the Khmer
/// inherent vowels, the braille blank and the supplementary variation
/// selectors.
fn is_invisible_extra(c: char) -> bool {
    matches!(
        c,
        '\u{34F}' | '\u{17B4}' | '\u{17B5}' | '\u{2800}' | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Appends `c` as a visible escape: `\xNN` below U+0100 (the control
/// bytes), `\u{XXXX}` above.
fn push_escaped_char(out: &mut String, c: char) {
    match u8::try_from(u32::from(c)) {
        Ok(b) => push_escaped(out, b),
        // Writing into a String cannot fail.
        Err(_) => {
            let _ = write!(out, "\\u{{{:X}}}", u32::from(c));
        }
    }
}

/// The display form of a raw SSID, or `None` for a hidden network.
///
/// * Empty and all-zero SSIDs (how hidden networks advertise themselves)
///   give `None`. Trailing zero bytes (padding) are dropped.
/// * Valid UTF-8 is kept, except that these become visible escapes (see
///   the module docs): every byte that is not part of valid UTF-8
///   (`\xNN`), control characters (`\x1B` for ESC), bidi controls,
///   zero-width and other invisible characters (`\u{202E}`), whitespace
///   other than U+0020 (`\x09`, `\u{A0}`), a variation selector after
///   an ASCII character (where it shows nothing), and spaces at the start
///   or the end (`\x20`). Spaces inside the name are kept as they are.
/// * The result has at most [`SSID_MAX_CHARS`] characters: a longer one
///   is cut to `SSID_MAX_CHARS - 1` plus `…`.
///
/// The result therefore never contains a control, bidi, zero-width or
/// non-space whitespace character, and never starts or ends with a
/// space. [`ssid_hex`] is the lossless form.
pub fn ssid_display(raw: &[u8]) -> Option<String> {
    let end = raw.iter().rposition(|&b| b != 0)? + 1;
    let raw = raw.get(..end).unwrap_or(raw);
    // Plain spaces at either end are escaped (an ASCII byte is never part
    // of a multi-byte UTF-8 sequence, so this split is safe).
    let lead = raw.iter().take_while(|&&b| b == b' ').count();
    let trail = raw
        .get(lead..)
        .unwrap_or_default()
        .iter()
        .rev()
        .take_while(|&&b| b == b' ')
        .count();
    let middle = raw.get(lead..end - trail).unwrap_or_default();
    let mut text = String::with_capacity(raw.len() + 8);
    for _ in 0..lead {
        push_escaped(&mut text, b' ');
    }
    let mut prev_ascii = false;
    for chunk in middle.utf8_chunks() {
        for c in chunk.valid().chars() {
            let variation = matches!(c, '\u{FE00}'..='\u{FE0F}') && prev_ascii;
            if c != ' '
                && (c.is_whitespace()
                    || c.is_control()
                    || is_stripped(c)
                    || is_invisible_extra(c)
                    || variation)
            {
                push_escaped_char(&mut text, c);
            } else {
                text.push(c);
            }
            prev_ascii = c.is_ascii();
        }
        for &b in chunk.invalid() {
            push_escaped(&mut text, b);
            prev_ascii = false;
        }
    }
    for _ in 0..trail {
        push_escaped(&mut text, b' ');
    }
    Some(cap_chars(text, SSID_MAX_CHARS))
}

/// `s` cut to `max` characters: a longer string keeps `max - 1` plus
/// [`ELLIPSIS`] (no space right before it).
fn cap_chars(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push(ELLIPSIS);
    out
}

/// Whether [`ssid_display`] shows `raw` exactly: valid UTF-8 that needed
/// no escape and no cut (trailing zero padding aside). When it does not,
/// exports add the [`ssid_hex`] form.
pub fn ssid_display_is_exact(raw: &[u8]) -> bool {
    let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let raw = raw.get(..end).unwrap_or(raw);
    match (std::str::from_utf8(raw), ssid_display(raw)) {
        (Ok(text), Some(shown)) => text == shown,
        (Ok(text), None) => text.is_empty(),
        (Err(_), _) => false,
    }
}

/// The raw SSID bytes as lower-case hex without separators (lossless, for
/// export); empty for an empty SSID.
pub fn ssid_hex(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw {
        // Writing into a String cannot fail.
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Whether the raw SSID is valid UTF-8 (then the display form is
/// lossless apart from sanitizing).
pub fn ssid_is_utf8(raw: &[u8]) -> bool {
    std::str::from_utf8(raw).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_unchanged() {
        assert_eq!(sanitize_name("TP-Link_3F2A", 64), "TP-Link_3F2A");
        assert_eq!(sanitize_name("Кухня", 64), "Кухня");
        assert_eq!(sanitize_name("Living room TV", 64), "Living room TV");
        assert_eq!(sanitize_name("café ☕", 64), "café ☕");
    }

    #[test]
    fn whitespace_collapsed_and_trimmed() {
        assert_eq!(sanitize_name("  a \t\r\n b  ", 64), "a b");
        assert_eq!(sanitize_name("a\u{A0}\u{2028}b", 64), "a b");
        assert_eq!(sanitize_name("\n\n", 64), "");
        assert_eq!(sanitize_name("", 64), "");
    }

    #[test]
    fn controls_stripped() {
        assert_eq!(sanitize_name("ab\u{0}c\u{7}d\u{1B}[31m", 64), "abcd[31m");
        assert_eq!(sanitize_name("x\u{7F}y\u{9B}z\u{85}w", 64), "xyz w");
    }

    #[test]
    fn rtl_override_spoofing_removed() {
        // "192.0.2.1" followed by an RLO that would show "gpj.exe" as
        // "exe.jpg" and could make a name look like another IP.
        let evil = "printer\u{202E}1.2.0.291\u{202C}";
        let clean = sanitize_name(evil, 64);
        assert_eq!(clean, "printer1.2.0.291");
        for c in clean.chars() {
            assert!(!('\u{202A}'..='\u{202E}').contains(&c));
        }
        assert_eq!(
            sanitize_name("\u{2066}a\u{2067}b\u{2068}c\u{2069}\u{61C}", 64),
            "abc"
        );
    }

    #[test]
    fn zero_width_stripped() {
        assert_eq!(
            sanitize_name("\u{FEFF}ro\u{200B}ut\u{200D}er\u{200E}\u{200F}", 64),
            "router"
        );
        assert_eq!(sanitize_name("a\u{2060}b\u{AD}c\u{E0041}", 64), "abc");
        // Only invisible characters: nothing left.
        assert_eq!(sanitize_name("\u{200B}\u{3164}\u{115F}", 64), "");
        assert_eq!(sanitize_opt("\u{200B} \u{200C}", 64), None);
        assert_eq!(sanitize_opt(" nas ", 64).as_deref(), Some("nas"));
    }

    #[test]
    fn length_cap_with_ellipsis() {
        assert_eq!(sanitize_name("abcdef", 6), "abcdef");
        assert_eq!(sanitize_name("abcdefg", 6), "abcde…");
        assert_eq!(sanitize_name("ab cdefg", 4), "ab…");
        assert_eq!(sanitize_name("abc", 0), "");
        assert_eq!(sanitize_name("abc", 1), "…");
        // Multi-byte characters are counted as characters, cut on a
        // boundary.
        assert_eq!(sanitize_name("ПринтерВітальня", 8), "Принтер…");
        assert_eq!(sanitize_name("🙂🙂🙂🙂", 3), "🙂🙂…");
        // Stripped characters do not count towards the cap.
        assert_eq!(sanitize_name("a\u{200B}\u{200B}\u{200B}b", 2), "ab");
        // Trailing whitespace past the cap does not force a cut.
        assert_eq!(sanitize_name("abcd    ", 4), "abcd");
    }

    #[test]
    fn output_invariants_on_noise() {
        let mut rng = crate::synth::Rng::new(7);
        let alphabet: Vec<char> =
            "a Я🙂\u{0}\u{9}\u{A}\u{202E}\u{2066}\u{200B}\u{FEFF}\u{A0}\u{85}\u{E0001}é"
                .chars()
                .collect();
        for _ in 0..2000 {
            let len = rng.below(40) as usize;
            let s: String = (0..len)
                .filter_map(|_| alphabet.get(rng.below(alphabet.len() as u64) as usize))
                .collect();
            let max = rng.below(20) as usize;
            let out = sanitize_name(&s, max);
            assert!(out.chars().count() <= max, "{s:?} -> {out:?}");
            assert!(!out.starts_with(' ') && !out.ends_with(' '), "{out:?}");
            assert!(!out.contains("  "), "{out:?}");
            assert!(
                out.chars()
                    .all(|c| !is_stripped(c) && (c == ' ' || !c.is_whitespace()))
            );
            // Idempotent when nothing was cut.
            if !out.ends_with(ELLIPSIS) {
                assert_eq!(sanitize_name(&out, max), out);
            }
        }
    }

    #[test]
    fn ssid_forms() {
        assert_eq!(ssid_display(b""), None);
        assert_eq!(ssid_display(&[0; 7]), None);
        assert_eq!(ssid_display(&[0; 32]), None);
        assert_eq!(ssid_display(b"Kitchen-5G").as_deref(), Some("Kitchen-5G"));
        assert_eq!(
            ssid_display("Кухня 🙂".as_bytes()).as_deref(),
            Some("Кухня 🙂")
        );
        // Invalid UTF-8 bytes are escaped, the valid parts kept.
        assert_eq!(
            ssid_display(b"ab\xFFcd\xC3").as_deref(),
            Some("ab\\xFFcd\\xC3")
        );
        // Trailing NUL padding is dropped; a NUL inside is escaped.
        assert_eq!(ssid_display(b"net\0\0").as_deref(), Some("net"));
        assert_eq!(ssid_display(b"\0net").as_deref(), Some("\\x00net"));
        // Bidi tricks and invisible characters are shown, not removed.
        assert_eq!(
            ssid_display("free\u{202E}ifiw".as_bytes()).as_deref(),
            Some("free\\u{202E}ifiw")
        );
        assert_eq!(
            ssid_display("Home\u{200B}Net\u{FE0F}".as_bytes()).as_deref(),
            Some("Home\\u{200B}Net\\u{FE0F}")
        );
        // An emoji keeps its variation selector.
        assert_eq!(
            ssid_display("Tea \u{2615}\u{FE0F}".as_bytes()).as_deref(),
            Some("Tea \u{2615}\u{FE0F}")
        );
        // Terminal escapes and line breaks become text.
        assert_eq!(
            ssid_display(b"\x1B[2J\rok\x07").as_deref(),
            Some("\\x1B[2J\\x0Dok\\x07")
        );
        assert_eq!(
            ssid_display("a\tb\u{A0}c\u{85}".as_bytes()).as_deref(),
            Some("a\\x09b\\xA0c\\x85")
        );
        // Spaces: kept inside, escaped at the ends.
        assert_eq!(ssid_display(b"My  Net").as_deref(), Some("My  Net"));
        assert_eq!(
            ssid_display(b" HomeNet ").as_deref(),
            Some("\\x20HomeNet\\x20")
        );
        assert_eq!(ssid_display(b"  ").as_deref(), Some("\\x20\\x20"));
        assert_eq!(ssid_display(b"\x01\0").as_deref(), Some("\\x01"));
        // Exactness (when exports add the hex form).
        assert!(ssid_display_is_exact(b"Kitchen"));
        assert!(ssid_display_is_exact(b"net\0"));
        assert!(ssid_display_is_exact(b""));
        assert!(ssid_display_is_exact(&[0; 4]));
        assert!(!ssid_display_is_exact(b"caf\xE9"));
        assert!(!ssid_display_is_exact("a\u{200B}".as_bytes()));
        assert!(!ssid_display_is_exact(b" a"));
        // At most 32 visible characters.
        let long = ssid_display(&[0xFF; 32]).unwrap();
        assert_eq!(long.chars().count(), SSID_MAX_CHARS);
        assert!(long.ends_with(ELLIPSIS));
        let exact = "x".repeat(32);
        assert_eq!(
            ssid_display(exact.as_bytes()).as_deref(),
            Some(exact.as_str())
        );
        assert_eq!(ssid_hex(b""), "");
        assert_eq!(ssid_hex(b"A\xFF\0"), "41ff00");
        assert!(ssid_is_utf8("Кухня".as_bytes()));
        assert!(!ssid_is_utf8(b"\xFF"));
    }

    #[test]
    fn ssid_display_never_panics_on_noise() {
        let mut rng = crate::synth::Rng::new(11);
        for _ in 0..5000 {
            let len = rng.below(33) as usize;
            let raw: Vec<u8> = (0..len).map(|_| rng.next_u64() as u8).collect();
            if let Some(s) = ssid_display(&raw) {
                assert!(!s.is_empty());
                assert!(s.chars().count() <= SSID_MAX_CHARS);
                assert!(!s.starts_with(' ') && !s.ends_with(' '), "{s:?}");
                assert!(
                    s.chars()
                        .all(|c| c == ' '
                            || !(c.is_whitespace() || c.is_control() || is_stripped(c))),
                    "{s:?}"
                );
            } else {
                assert!(raw.iter().all(|&b| b == 0));
            }
            assert_eq!(ssid_hex(&raw).len(), raw.len() * 2);
        }
    }
}
