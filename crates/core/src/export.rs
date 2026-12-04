//! CSV and JSON export (SPEC.md §1.1 `export`, adapted from LanRing).
//!
//! Both formats take the BSSs as [`Bss`] references plus a [`Clock`] that
//! maps the engine's monotonic milliseconds to wall-clock time.
//!
//! * [`to_csv`]: RFC 4180 (CRLF line ends; a cell with a comma, quote, CR
//!   or LF is quoted with inner quotes doubled) under the fixed
//!   [`CSV_HEADER`]. A cell that starts with `=`, `+`, `-`, `@`, TAB or CR
//!   (or a fullwidth `＝ ＋ － ＠`) gets a leading `'` so spreadsheets do
//!   not run it as a formula. So does every `;`-separated part of a cell:
//!   Excel in a locale whose list separator is `;` (Ukrainian, most of
//!   Europe) splits a comma CSV at `;` only and ignores quotes that do not
//!   open a field, so `name;=cmd` would put `=cmd` in a cell of its own.
//!   SSIDs are attacker-controlled text, so this matters here. Negative
//!   numbers (`rssi_dbm`) are written by us, not taken from the radio, and
//!   are left as numbers. Times are ISO 8601 UTC.
//! * [`to_json`]: `schema: 1`; times are unix seconds; absent values are
//!   `null`. Keys keep their documented order.
//!
//! The SSID column holds the display form ([`crate::text::ssid_display`]:
//! control, bidi and invisible characters escaped, empty for a hidden
//! network); `ssid_hex` holds the raw bytes in hex whenever the display
//! form is not the exact name (CSV: invalid UTF-8, an escape or a cut)
//! and always (JSON), so nothing is lost. JSON strings are escaped by
//! `serde_json` (quotes, backslashes and every C0 control).

use std::borrow::Cow;

use serde::Serialize;

use crate::advice::utilization_pct;
use crate::bss::Bss;
use crate::format::utc_iso;
use crate::text::{ssid_display_is_exact, ssid_hex, ssid_is_utf8};
use crate::types::{Auth, Band, ChannelWidth, FreqRange, Pmf, WifiGen};

/// The JSON schema version.
pub const SCHEMA: u32 = 1;

/// The CSV header (fixed; new columns are only ever appended).
pub const CSV_HEADER: &str = "ssid,ssid_hex,hidden,bssid,bssid_private,vendor,band,channel,width,\
center_mhz,rssi_dbm,quality,security,transition,pmf,generation,bss_load_stations,\
bss_load_utilization_pct,first_seen,last_seen,connected,stale";

/// Maps the engine's monotonic clock to wall-clock time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Clock {
    /// Unix time in ms at the reference instant.
    pub unix_ms: i64,
    /// Monotonic time in ms at the same instant.
    pub mono_ms: u64,
}

impl Clock {
    /// Unix seconds of a monotonic time (floored).
    pub fn unix_secs(&self, mono_ms: u64) -> i64 {
        let delta = i128::from(mono_ms) - i128::from(self.mono_ms);
        let ms = i128::from(self.unix_ms) + delta;
        i64::try_from(ms.div_euclid(1000)).unwrap_or(if ms < 0 { i64::MIN } else { i64::MAX })
    }
}

/// Everything about the export besides the BSSs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportMeta {
    /// `airring <version>`.
    pub tool: String,
    /// The Wi-Fi interface description (empty for the demo).
    pub interface: String,
    /// The clock mapping; its reference instant is the export time.
    pub clock: Clock,
    /// Note names from the engine (`ScanThrottled`, …).
    pub notes: Vec<String>,
}

/// Machine label of a band: `2.4`, `5`, `6`.
pub fn band_label(band: Band) -> &'static str {
    match band {
        Band::G2_4 => "2.4",
        Band::G5 => "5",
        Band::G6 => "6",
    }
}

/// Machine label of a width: `20`, `40`, `80`, `160`, `80+80`, `320`.
pub fn width_label(width: ChannelWidth) -> &'static str {
    match width {
        ChannelWidth::W20 => "20",
        ChannelWidth::W40 => "40",
        ChannelWidth::W80 => "80",
        ChannelWidth::W160 => "160",
        ChannelWidth::W80p80 => "80+80",
        ChannelWidth::W320 => "320",
    }
}

/// Standard name of an authentication family (`WPA2-Personal`, …).
pub fn auth_label(auth: Auth) -> &'static str {
    match auth {
        Auth::Open => "Open",
        Auth::Owe => "OWE",
        Auth::Wep => "WEP",
        Auth::Wpa => "WPA",
        Auth::Wpa2Personal => "WPA2-Personal",
        Auth::Wpa2Enterprise => "WPA2-Enterprise",
        Auth::Wpa3Personal => "WPA3-Personal",
        Auth::Wpa3Enterprise => "WPA3-Enterprise",
        Auth::Unknown => "Unknown",
    }
}

/// Machine label of management frame protection.
pub fn pmf_label(pmf: Pmf) -> &'static str {
    match pmf {
        Pmf::None => "none",
        Pmf::Capable => "capable",
        Pmf::Required => "required",
    }
}

/// Label of a generation (`Wi-Fi 6E`, `Legacy`).
pub fn generation_label(g: WifiGen) -> &'static str {
    g.label()
}

/// Whether a spreadsheet may read a cell that starts with `c` as a
/// formula. The fullwidth forms count too: some spreadsheet locales (an
/// IME typing "＝") accept them as the start of a formula.
fn formula_start(c: char) -> bool {
    matches!(
        c,
        '=' | '+' | '-' | '@' | '\t' | '\r' | '\u{FF1D}' | '\u{FF0B}' | '\u{FF0D}' | '\u{FF20}'
    )
}

/// Whether a `;` at this point is followed (after spaces and quotes) by
/// a formula start: in a `;`-separator locale that part becomes a cell of
/// its own, and a quote there may open a quoted field.
fn formula_after_semicolon(rest: &str) -> bool {
    rest.trim_start_matches([' ', '"'])
        .chars()
        .next()
        .is_some_and(formula_start)
}

/// Prepares one text CSV cell: formula guard (at the start and after
/// every `;`, see the module docs), then RFC 4180 quoting.
pub fn csv_cell(s: &str) -> Cow<'_, str> {
    let guard = s.chars().next().is_some_and(formula_start);
    let guard_parts = s
        .match_indices(';')
        .any(|(i, _)| s.get(i + 1..).is_some_and(formula_after_semicolon));
    let quote = s.contains([',', '"', '\r', '\n']);
    if !guard && !guard_parts && !quote {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 4);
    if quote {
        out.push('"');
    }
    if guard {
        out.push('\'');
    }
    for (i, c) in s.char_indices() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
        if c == ';' && s.get(i + 1..).is_some_and(formula_after_semicolon) {
            out.push('\'');
        }
    }
    if quote {
        out.push('"');
    }
    Cow::Owned(out)
}

/// One cell: text cells go through [`csv_cell`], numbers we wrote
/// ourselves stay as they are (so `-67` remains a number).
enum Cell {
    Text(String),
    Num(String),
}

/// The BSSs as CSV (header plus one row per BSS, CRLF line ends).
pub fn to_csv<'a>(bsss: impl IntoIterator<Item = &'a Bss>, clock: Clock) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(CSV_HEADER);
    out.push_str("\r\n");
    for b in bsss {
        let opt_num = |v: Option<String>| Cell::Num(v.unwrap_or_default());
        let cells: [Cell; 22] = [
            Cell::Text(b.ssid_display.clone().unwrap_or_default()),
            Cell::Text(if ssid_display_is_exact(&b.ssid) {
                String::new()
            } else {
                ssid_hex(&b.ssid)
            }),
            Cell::Text(b.hidden.to_string()),
            Cell::Text(b.bssid.to_string()),
            Cell::Text(b.local_admin.to_string()),
            Cell::Text(b.vendor.unwrap_or("").to_string()),
            Cell::Text(band_label(b.band).to_string()),
            Cell::Num(b.channel.to_string()),
            Cell::Text(if b.width_known {
                width_label(b.width).to_string()
            } else {
                String::new()
            }),
            Cell::Num(b.center_mhz.to_string()),
            Cell::Num(b.rssi_dbm.to_string()),
            Cell::Num(b.link_quality.to_string()),
            Cell::Text(auth_label(b.security.auth).to_string()),
            Cell::Text(b.security.transition.to_string()),
            Cell::Text(pmf_label(b.security.pmf).to_string()),
            Cell::Text(generation_label(b.generation).to_string()),
            opt_num(b.bss_load.map(|l| l.stations.to_string())),
            opt_num(
                b.bss_load
                    .map(|l| utilization_pct(l.utilization).to_string()),
            ),
            Cell::Text(utc_iso(clock.unix_secs(b.first_seen_ms))),
            Cell::Text(utc_iso(clock.unix_secs(b.last_seen_ms))),
            Cell::Text(b.connected.to_string()),
            Cell::Text(b.stale.to_string()),
        ];
        for (i, c) in cells.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            match c {
                Cell::Text(s) => out.push_str(&csv_cell(s)),
                Cell::Num(s) => out.push_str(s),
            }
        }
        out.push_str("\r\n");
    }
    out
}

#[derive(Serialize)]
struct JsonSecurity {
    auth: &'static str,
    transition: bool,
    pmf: &'static str,
}

#[derive(Serialize)]
struct JsonLoad {
    stations: u16,
    utilization_pct: u8,
}

#[derive(Serialize)]
struct JsonBss<'a> {
    ssid: Option<&'a str>,
    ssid_hex: String,
    ssid_utf8: bool,
    hidden: bool,
    bssid: String,
    bssid_private: bool,
    vendor: Option<&'static str>,
    ap_group: String,
    band: &'static str,
    channel: u16,
    center_mhz: u32,
    width: Option<&'static str>,
    ranges: &'a [FreqRange],
    rssi_dbm: i32,
    quality: u8,
    security: JsonSecurity,
    generation: &'static str,
    phy_type: u32,
    beacon_period: u16,
    bss_load: Option<JsonLoad>,
    country: Option<String>,
    wps_name: Option<&'a str>,
    wps_manufacturer: Option<&'a str>,
    max_streams: Option<u8>,
    first_seen: i64,
    last_seen: i64,
    connected: bool,
    stale: bool,
}

#[derive(Serialize)]
struct JsonDoc<'a> {
    schema: u32,
    tool: &'a str,
    exported: i64,
    interface: &'a str,
    notes: &'a [String],
    bss: Vec<JsonBss<'a>>,
}

fn json_bss(b: &Bss, clock: Clock) -> JsonBss<'_> {
    JsonBss {
        ssid: b.ssid_display.as_deref(),
        ssid_hex: ssid_hex(&b.ssid),
        ssid_utf8: ssid_is_utf8(&b.ssid),
        hidden: b.hidden,
        bssid: b.bssid.to_string(),
        bssid_private: b.local_admin,
        vendor: b.vendor,
        ap_group: format!("{:012X}", b.group.0),
        band: band_label(b.band),
        channel: b.channel,
        center_mhz: b.center_mhz,
        width: b.width_known.then(|| width_label(b.width)),
        ranges: &b.ranges,
        rssi_dbm: b.rssi_dbm,
        quality: b.link_quality,
        security: JsonSecurity {
            auth: auth_label(b.security.auth),
            transition: b.security.transition,
            pmf: pmf_label(b.security.pmf),
        },
        generation: generation_label(b.generation),
        phy_type: b.phy_type,
        beacon_period: b.beacon_period,
        bss_load: b.bss_load.map(|l| JsonLoad {
            stations: l.stations,
            utilization_pct: utilization_pct(l.utilization),
        }),
        country: b.country.map(|c| String::from_utf8_lossy(&c).into_owned()),
        wps_name: b.wps_name.as_deref(),
        wps_manufacturer: b.wps_manufacturer.as_deref(),
        max_streams: b.max_streams,
        first_seen: clock.unix_secs(b.first_seen_ms),
        last_seen: clock.unix_secs(b.last_seen_ms),
        connected: b.connected,
        stale: b.stale,
    }
}

/// The BSSs as pretty-printed JSON (`schema: 1`).
pub fn to_json<'a>(meta: &ExportMeta, bsss: impl IntoIterator<Item = &'a Bss>) -> String {
    let doc = JsonDoc {
        schema: SCHEMA,
        tool: &meta.tool,
        exported: meta.clock.unix_secs(meta.clock.mono_ms),
        interface: &meta.interface,
        notes: &meta.notes,
        bss: bsss.into_iter().map(|b| json_bss(b, meta.clock)).collect(),
    };
    // Serializing plain structs of strings and numbers cannot fail; an
    // empty object is a safe fallback all the same.
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| String::from("{}"))
}

/// One BSS as a single-line JSON object (for `--watch --json` lines).
pub fn bss_json_line(b: &Bss, clock: Clock) -> String {
    serde_json::to_string(&json_bss(b, clock)).unwrap_or_else(|_| String::from("{}"))
}

/// The default export file name: `airring-2026-12-03.csv` for date
/// `2026-12-03` and extension `csv`. Characters that Windows forbids in
/// file names become `-`.
pub fn file_name(date: &str, ext: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    };
    format!("airring-{}.{}", clean(date.trim()), clean(ext.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell(""), "");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("line\nbreak"), "\"line\nbreak\"");
        for evil in [
            "=1+1",
            "+1",
            "-1",
            "@SUM(A1)",
            "\tx",
            "\rx",
            "\u{FF1D}1+1",
            "\u{FF0B}1",
            "\u{FF0D}1",
            "\u{FF20}SUM(A1)",
        ] {
            let c = csv_cell(evil);
            assert!(
                c.starts_with('\'') || c.starts_with("\"'"),
                "{evil:?} -> {c:?}"
            );
        }
        assert_eq!(csv_cell("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_cell("a=b"), "a=b");
        assert_eq!(csv_cell("x;=1+1"), "x;'=1+1");
        assert_eq!(csv_cell("x; @SUM(A1)"), "x;' @SUM(A1)");
        assert_eq!(csv_cell("=a;-b;c"), "'=a;'-b;c");
        assert_eq!(csv_cell("a;"), "a;");
        assert_eq!(csv_cell("a,b;=c"), "\"a,b;'=c\"");
        assert_eq!(csv_cell(";\"=1"), "\";'\"\"=1\"");
    }

    #[test]
    fn clock_mapping() {
        let c = Clock {
            unix_ms: 1_795_867_200_000,
            mono_ms: 50_000,
        };
        assert_eq!(c.unix_secs(50_000), 1_795_867_200);
        assert_eq!(c.unix_secs(40_500), 1_795_867_190);
        assert_eq!(c.unix_secs(0), 1_795_867_150);
        let _ = c.unix_secs(u64::MAX);
        let neg = Clock {
            unix_ms: 0,
            mono_ms: 10_000,
        };
        assert_eq!(neg.unix_secs(9_500), -1);
    }

    #[test]
    fn labels_and_names() {
        assert_eq!(band_label(Band::G2_4), "2.4");
        assert_eq!(width_label(ChannelWidth::W80p80), "80+80");
        assert_eq!(auth_label(Auth::Wpa3Personal), "WPA3-Personal");
        assert_eq!(pmf_label(Pmf::Required), "required");
        assert_eq!(file_name("2026-12-03", "csv"), "airring-2026-12-03.csv");
        assert_eq!(file_name("a:b\\c", "json"), "airring-a-b-c.json");
    }
}
