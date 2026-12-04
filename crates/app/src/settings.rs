//! User settings, persisted by eframe (`persistence` feature, app id
//! "AirRing": `%APPDATA%\AirRing\data\app.ron`; scripted runs use
//! `%TEMP%\airring-dev\script-state.ron`, see `main.rs`).
//!
//! LanRing's pattern: everything is `#[serde(default)]`, so settings
//! written by an older or newer build load without errors (unknown fields
//! are ignored, missing ones get their defaults); [`Settings::migrate`]
//! runs the one-time changes a file's `version` (0 when missing) still
//! needs, and [`Settings::sanitize`] clamps whatever an edited or old file
//! may hold: intervals and windows snap to the offered choices, BSSIDs that
//! do not parse are dropped, the pin list keeps at most [`MAX_PINS`]
//! entries and the label map [`MAX_LABELS`]. History:
//!
//! * 1: the first layout.
//! * 2: the access point table is a little narrower by default
//!   ([`TABLE_DEFAULT`], was 640 pt) so the ring gets the larger share of
//!   a 1360 × 840 window (Network, Channel, Width, Signal and Security
//!   show; the other columns come back as the table is widened), and the
//!   history panel is taller ([`HISTORY_DEFAULT`], was 180 pt); a file
//!   that still has an old default (the user never resized the panel)
//!   gets the new one.
//!
//! BSSIDs are kept as text (`AA:BB:CC:DD:EE:FF`, the form `Mac` prints),
//! so the file stays readable; [`Settings::sanitize`] normalizes them.

use std::collections::BTreeMap;

use airring_core::{Lang, Mac};
use serde::{Deserialize, Serialize};

/// Storage key for [`Settings`].
pub const KEY: &str = "airring.settings";

/// Current settings version (see the module docs).
pub const VERSION: u32 = 2;

/// Scan intervals offered (seconds); the engine clamps to 2..=60 s.
pub const INTERVALS_S: [u32; 4] = [2, 5, 10, 30];
/// History windows offered (minutes).
pub const HISTORY_MIN: [u32; 4] = [1, 5, 15, 30];
/// Stale ages offered (seconds): how long an access point that was not
/// heard stays in the list.
pub const STALE_S: [u32; 4] = [30, 60, 120, 300];
/// BSSIDs pinned to the history graph at most (SPEC.md §1.4).
pub const MAX_PINS: usize = 8;
/// Labels kept at most.
pub const MAX_LABELS: usize = 256;
/// Longest label (characters).
pub const MAX_LABEL_CHARS: usize = 40;
/// BSSIDs hidden through the context menu at most.
pub const MAX_HIDDEN: usize = 256;
/// Widths the left panel may have.
pub const LEFT_WIDTH: std::ops::RangeInclusive<f32> = 220.0..=360.0;
/// Widths the access point table may have.
pub const TABLE_WIDTH: std::ops::RangeInclusive<f32> = 360.0..=1200.0;
/// Default width of the access point table (since version 2).
pub const TABLE_DEFAULT: f32 = 600.0;
/// Default width of the access point table in version 1.
const TABLE_DEFAULT_V1: f32 = 640.0;
/// Default height of the history panel (since version 2).
pub const HISTORY_DEFAULT: f32 = 210.0;
/// Default height of the history panel in version 1.
const HISTORY_DEFAULT_V1: f32 = 180.0;
/// Heights the history graph may have.
pub const HISTORY_HEIGHT: std::ops::RangeInclusive<f32> = 120.0..=420.0;

/// `version` of a file written before the field existed.
fn version_zero() -> u32 {
    0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LangPref {
    /// Follow the Windows display language.
    #[default]
    Auto,
    Uk,
    En,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePref {
    /// Follow the Windows app theme.
    #[default]
    System,
    Light,
    Dark,
}

/// What the ring and the table's color swatches show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColorMode {
    /// One stable color per network name.
    #[default]
    Ssid,
    /// Open/WEP red, WPA amber, WPA2 neutral, WPA3 green.
    Security,
    /// A ramp from legacy to Wi-Fi 7.
    Generation,
}

impl ColorMode {
    /// Every mode, in the toolbar's order.
    pub const ALL: [ColorMode; 3] = [ColorMode::Ssid, ColorMode::Security, ColorMode::Generation];

    /// The harness name.
    pub fn key(self) -> &'static str {
        match self {
            ColorMode::Ssid => "ssid",
            ColorMode::Security => "security",
            ColorMode::Generation => "generation",
        }
    }

    /// The mode with a harness name.
    pub fn from_key(k: &str) -> Option<ColorMode> {
        ColorMode::ALL.into_iter().find(|m| m.key() == k)
    }
}

/// The band chips of the toolbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BandFilter {
    #[default]
    All,
    G2_4,
    G5,
    G6,
}

impl BandFilter {
    /// Every chip, in the toolbar's order.
    pub const ALL: [BandFilter; 4] = [
        BandFilter::All,
        BandFilter::G2_4,
        BandFilter::G5,
        BandFilter::G6,
    ];

    /// The band of a chip (`None` = all).
    pub fn band(self) -> Option<airring_core::types::Band> {
        use airring_core::types::Band;
        match self {
            BandFilter::All => None,
            BandFilter::G2_4 => Some(Band::G2_4),
            BandFilter::G5 => Some(Band::G5),
            BandFilter::G6 => Some(Band::G6),
        }
    }

    /// Whether a BSS of `band` passes.
    pub fn admits(self, band: airring_core::types::Band) -> bool {
        self.band().is_none_or(|b| b == band)
    }

    /// The harness name.
    pub fn key(self) -> &'static str {
        match self {
            BandFilter::All => "all",
            BandFilter::G2_4 => "2.4",
            BandFilter::G5 => "5",
            BandFilter::G6 => "6",
        }
    }

    /// The chip with a harness name.
    pub fn from_key(k: &str) -> Option<BandFilter> {
        BandFilter::ALL.into_iter().find(|b| b.key() == k)
    }
}

/// When the ring shows the 6 GHz sector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SixGhz {
    /// When the adapter may support it or a 6 GHz access point is heard.
    #[default]
    Auto,
    Always,
    Never,
}

/// A column of the access point table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    /// Pinned / connected marker and the color swatch.
    Marker,
    Ssid,
    Bssid,
    Vendor,
    Band,
    Channel,
    Width,
    Signal,
    Security,
    Generation,
    /// BSS Load channel utilization.
    Load,
    LastSeen,
}

impl Column {
    /// Every column, in table order.
    pub const ALL: [Column; 12] = [
        Column::Marker,
        Column::Ssid,
        Column::Bssid,
        Column::Vendor,
        Column::Band,
        Column::Channel,
        Column::Width,
        Column::Signal,
        Column::Security,
        Column::Generation,
        Column::Load,
        Column::LastSeen,
    ];

    /// The harness / log name.
    pub fn key(self) -> &'static str {
        match self {
            Column::Marker => "marker",
            Column::Ssid => "ssid",
            Column::Bssid => "bssid",
            Column::Vendor => "vendor",
            Column::Band => "band",
            Column::Channel => "channel",
            Column::Width => "width",
            Column::Signal => "signal",
            Column::Security => "security",
            Column::Generation => "generation",
            Column::Load => "load",
            Column::LastSeen => "last-seen",
        }
    }

    /// The column with a harness name.
    pub fn from_key(key: &str) -> Option<Column> {
        Column::ALL.into_iter().find(|c| c.key() == key)
    }

    /// Columns that cannot be hidden.
    pub fn required(self) -> bool {
        matches!(self, Column::Ssid)
    }
}

/// The columns hidden by default.
fn default_hidden() -> Vec<Column> {
    vec![Column::Load]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Settings version: missing (0) in old files, [`VERSION`] in new ones
    /// (struct-level `serde(default)` would give the current one).
    #[serde(default = "version_zero")]
    pub version: u32,
    pub language: LangPref,
    pub theme: ThemePref,
    /// Seconds between scan requests (one of [`INTERVALS_S`]).
    pub interval_s: u32,
    /// Start paused (the monitor reads nothing until Resume).
    pub pause_on_start: bool,
    pub color_mode: ColorMode,
    /// The band chips.
    pub band: BandFilter,
    /// Show access points that were not heard in the last scan (dimmed).
    pub show_stale: bool,
    /// How long an access point that is no longer heard is kept (seconds,
    /// one of [`STALE_S`]).
    pub stale_s: u32,
    /// The history graph's window (minutes, one of [`HISTORY_MIN`]).
    pub history_min: u32,
    /// The ring's 6 GHz sector.
    pub six_ghz: SixGhz,
    /// BSSIDs drawn in the history graph (at most [`MAX_PINS`]).
    pub pinned: Vec<String>,
    /// The user's names for BSSIDs (at most [`MAX_LABELS`]).
    pub labels: BTreeMap<String, String>,
    /// BSSIDs hidden through the context menu.
    pub hidden: Vec<String>,
    /// The table groups the access points of one network name.
    pub group_by_ssid: bool,
    pub left_panel: bool,
    /// The access point table.
    pub right_panel: bool,
    /// The history graph at the bottom.
    pub history_panel: bool,
    /// The channel advice card in the left panel.
    pub advice_panel: bool,
    /// The history graph's walk mode (a big readout of the signal).
    pub history_walk: bool,
    pub left_width: f32,
    pub table_width: f32,
    pub history_height: f32,
    /// Columns hidden through the header's context menu.
    pub hidden_columns: Vec<Column>,
    pub sort: Column,
    pub sort_ascending: bool,
    /// The interface picked in the toolbar (GUID text); `None` = the first
    /// (connected) one.
    pub interface: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: VERSION,
            language: LangPref::Auto,
            theme: ThemePref::System,
            interval_s: 5,
            pause_on_start: false,
            color_mode: ColorMode::Ssid,
            band: BandFilter::All,
            show_stale: true,
            stale_s: 60,
            history_min: 5,
            six_ghz: SixGhz::Auto,
            pinned: Vec::new(),
            labels: BTreeMap::new(),
            hidden: Vec::new(),
            group_by_ssid: false,
            left_panel: true,
            right_panel: true,
            history_panel: true,
            advice_panel: true,
            history_walk: false,
            left_width: 248.0,
            table_width: TABLE_DEFAULT,
            history_height: HISTORY_DEFAULT,
            hidden_columns: default_hidden(),
            sort: Column::Signal,
            sort_ascending: false,
            interface: None,
        }
    }
}

/// `v` snapped to the nearest of `choices` (ties to the smaller).
fn snap(v: u32, choices: &[u32]) -> u32 {
    choices
        .iter()
        .copied()
        .min_by_key(|&c| (c.abs_diff(v), c))
        .unwrap_or(v)
}

/// The normalized text of a BSSID, `None` when it does not parse.
pub fn norm_bssid(s: &str) -> Option<String> {
    s.trim().parse::<Mac>().ok().map(|m| m.to_string())
}

impl Settings {
    /// One-time changes for settings loaded from an older file; call once
    /// after loading (see the module docs).
    pub fn migrate(&mut self) {
        // 0/1 → 2: the old default table width becomes the new one (a
        // width the user dragged to stays).
        if self.version < 2 && (self.table_width - TABLE_DEFAULT_V1).abs() < 0.5 {
            self.table_width = TABLE_DEFAULT;
        }
        // 0/1 → 2: the history panel grows by two table rows so the graph
        // reads at the default size (a dragged height stays).
        if self.version < 2 && (self.history_height - HISTORY_DEFAULT_V1).abs() < 0.5 {
            self.history_height = HISTORY_DEFAULT;
        }
        // A newer build's file keeps its version (its migrations ran).
        self.version = self.version.max(VERSION);
    }

    /// Clamps values that may come from an edited or old settings file.
    pub fn sanitize(&mut self) {
        self.interval_s = snap(self.interval_s, &INTERVALS_S);
        self.history_min = snap(self.history_min, &HISTORY_MIN);
        self.stale_s = snap(self.stale_s, &STALE_S);
        // Stops at `max`, so an edited file with a huge list costs
        // O(len · max) at most, never O(len²).
        let clean = |list: &mut Vec<String>, max: usize| {
            let mut out: Vec<String> = Vec::new();
            for s in list.iter() {
                if out.len() >= max {
                    break;
                }
                if let Some(n) = norm_bssid(s)
                    && !out.contains(&n)
                {
                    out.push(n);
                }
            }
            out.truncate(max);
            *list = out;
        };
        clean(&mut self.pinned, MAX_PINS);
        clean(&mut self.hidden, MAX_HIDDEN);
        let labels = std::mem::take(&mut self.labels);
        for (k, v) in labels {
            if self.labels.len() >= MAX_LABELS {
                break;
            }
            let Some(k) = norm_bssid(&k) else { continue };
            let v = airring_core::text::sanitize_name(&v, MAX_LABEL_CHARS);
            if !v.trim().is_empty() && self.labels.len() < MAX_LABELS {
                self.labels.insert(k, v.trim().to_string());
            }
        }
        let w = |v: f32, r: &std::ops::RangeInclusive<f32>, d: f32| {
            if v.is_finite() {
                v.clamp(*r.start(), *r.end())
            } else {
                d
            }
        };
        self.left_width = w(self.left_width, &LEFT_WIDTH, 248.0);
        self.table_width = w(self.table_width, &TABLE_WIDTH, TABLE_DEFAULT);
        self.history_height = w(self.history_height, &HISTORY_HEIGHT, HISTORY_DEFAULT);
        self.hidden_columns.retain(|c| !c.required());
        self.hidden_columns.sort_by_key(|c| *c as u8);
        self.hidden_columns.dedup();
        if self.hidden_columns.contains(&self.sort) {
            self.sort = Column::Signal;
            self.hidden_columns.retain(|&c| c != Column::Signal);
        }
        if let Some(i) = &self.interface
            && (i.is_empty()
                || i.len() > 64
                || !i.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        {
            self.interface = None;
        }
    }

    /// The UI language: the explicit choice, or the OS language for Auto.
    pub fn lang(&self, os_ukrainian: bool) -> Lang {
        match self.language {
            LangPref::Uk => Lang::Uk,
            LangPref::En => Lang::En,
            LangPref::Auto if os_ukrainian => Lang::Uk,
            LangPref::Auto => Lang::En,
        }
    }

    /// Whether a column is shown.
    pub fn column_visible(&self, c: Column) -> bool {
        !self.hidden_columns.contains(&c)
    }

    /// Shows or hides a column (the SSID column always shows).
    pub fn set_column(&mut self, c: Column, visible: bool) {
        if visible {
            self.hidden_columns.retain(|&h| h != c);
        } else if !c.required() && !self.hidden_columns.contains(&c) {
            self.hidden_columns.push(c);
        }
        self.sanitize();
    }

    /// Whether a BSSID is pinned to the history graph.
    pub fn is_pinned(&self, bssid: Mac) -> bool {
        let k = bssid.to_string();
        self.pinned.contains(&k)
    }

    /// Pins (`true`) or unpins a BSSID. Returns false when the pin list is
    /// full (nothing changed).
    pub fn set_pinned(&mut self, bssid: Mac, on: bool) -> bool {
        let k = bssid.to_string();
        if !on {
            self.pinned.retain(|p| *p != k);
            return true;
        }
        if self.pinned.contains(&k) {
            return true;
        }
        if self.pinned.len() >= MAX_PINS {
            return false;
        }
        self.pinned.push(k);
        true
    }

    /// The pinned BSSIDs, parsed.
    pub fn pinned_macs(&self) -> Vec<Mac> {
        self.pinned.iter().filter_map(|s| s.parse().ok()).collect()
    }

    /// The user's label of a BSSID.
    pub fn label(&self, bssid: Mac) -> Option<&str> {
        self.labels.get(&bssid.to_string()).map(String::as_str)
    }

    /// Sets (non-empty text) or removes a label. Returns false when the
    /// label map is full (nothing changed).
    pub fn set_label(&mut self, bssid: Mac, text: Option<&str>) -> bool {
        let k = bssid.to_string();
        let text = text
            .map(|t| airring_core::text::sanitize_name(t, MAX_LABEL_CHARS))
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        match text {
            None => {
                self.labels.remove(&k);
                true
            }
            Some(t) => {
                if !self.labels.contains_key(&k) && self.labels.len() >= MAX_LABELS {
                    return false;
                }
                self.labels.insert(k, t);
                true
            }
        }
    }

    /// Whether a BSSID is hidden.
    pub fn is_hidden(&self, bssid: Mac) -> bool {
        let k = bssid.to_string();
        self.hidden.contains(&k)
    }

    /// Hides a BSSID (the list keeps the newest [`MAX_HIDDEN`]).
    pub fn hide(&mut self, bssid: Mac) {
        let k = bssid.to_string();
        if !self.hidden.contains(&k) {
            self.hidden.push(k);
            if self.hidden.len() > MAX_HIDDEN {
                self.hidden.remove(0);
            }
        }
        self.pinned.retain(|p| *p != bssid.to_string());
    }

    /// The scan interval.
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.interval_s))
    }

    /// The history window in ms.
    pub fn history_ms(&self) -> u64 {
        u64::from(self.history_min) * 60_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(json: &str) -> Settings {
        let mut s: Settings = serde_json::from_str(json).expect("settings");
        s.migrate();
        s.sanitize();
        s
    }

    fn mac(s: &str) -> Mac {
        s.parse().unwrap()
    }

    #[test]
    fn defaults_follow_the_spec() {
        let s = Settings::default();
        assert_eq!(s.version, VERSION);
        assert_eq!(s.interval_s, 5);
        assert!(!s.pause_on_start && s.show_stale);
        assert_eq!((s.color_mode, s.band), (ColorMode::Ssid, BandFilter::All));
        assert_eq!((s.history_min, s.stale_s), (5, 60));
        assert_eq!((s.sort, s.sort_ascending), (Column::Signal, false));
        assert!(!s.column_visible(Column::Load));
        assert!(s.column_visible(Column::Signal));
        let mut t = s.clone();
        t.sanitize();
        assert_eq!(t, s, "the defaults are already sane");
    }

    #[test]
    fn old_and_new_files_load() {
        // No version: the first layout's defaults fill in.
        let s = load(r#"{"interval_s": 10}"#);
        assert_eq!((s.version, s.interval_s), (VERSION, 10));
        assert_eq!(load("{}").version, VERSION);
        // A newer file keeps its version and its known fields.
        let s = load(r#"{"version": 9, "hidden_columns": ["Bssid"], "future_field": 3}"#);
        assert_eq!(s.version, 9);
        assert_eq!(s.hidden_columns, vec![Column::Bssid]);
        // Garbage in one field resets the file to the defaults rather
        // than failing the start (eframe::get_value gives None).
        assert!(serde_json::from_str::<Settings>(r#"{"color_mode": "Nope"}"#).is_err());
    }

    #[test]
    fn sanitize_clamps_what_a_file_may_hold() {
        let s = load(
            r#"{"interval_s": 0, "history_min": 1000, "stale_s": 45,
                "left_width": 5000.0, "table_width": -3.0, "history_height": 1.0,
                "hidden_columns": ["Ssid", "Bssid", "Bssid", "Signal"], "sort": "Signal",
                "interface": "not a guid!"}"#,
        );
        assert_eq!((s.interval_s, s.history_min, s.stale_s), (2, 30, 30));
        assert_eq!(
            (s.left_width, s.table_width, s.history_height),
            (360.0, 360.0, 120.0)
        );
        // SSID cannot be hidden; the sort column must show.
        assert_eq!(s.hidden_columns, vec![Column::Bssid]);
        assert_eq!(s.sort, Column::Signal);
        assert_eq!(s.interface, None);
        let mut s = Settings {
            table_width: f32::NAN,
            ..Settings::default()
        };
        s.sanitize();
        assert_eq!(s.table_width, TABLE_DEFAULT);
    }

    #[test]
    fn version_two_resets_an_untouched_table() {
        // The old default (never resized) becomes the new one…
        let s = load(r#"{"version": 1, "table_width": 640.0}"#);
        assert_eq!((s.version, s.table_width), (2, TABLE_DEFAULT));
        let s = load(r#"{"table_width": 640.0}"#);
        assert_eq!(s.table_width, TABLE_DEFAULT);
        // … a width the user chose stays, and so does a newer file's.
        let s = load(r#"{"version": 1, "table_width": 700.0}"#);
        assert_eq!(s.table_width, 700.0);
        let s = load(r#"{"version": 2, "table_width": 640.0}"#);
        assert_eq!(s.table_width, 640.0);
        // The history panel likewise.
        let s = load(r#"{"version": 1, "history_height": 180.0}"#);
        assert_eq!(s.history_height, HISTORY_DEFAULT);
        let s = load(r#"{"version": 1, "history_height": 260.0}"#);
        assert_eq!(s.history_height, 260.0);
        let s = load(r#"{"version": 2, "history_height": 180.0}"#);
        assert_eq!(s.history_height, 180.0);
        // Walk mode is off unless chosen.
        assert!(!load("{}").history_walk);
        assert!(load(r#"{"history_walk": true}"#).history_walk);
    }

    #[test]
    fn pins_labels_and_hidden_are_bounded_and_normalized() {
        let pins: Vec<String> = (0..20).map(|i| format!("02-00-00-00-00-{i:02x}")).collect();
        let json = serde_json::json!({
            "pinned": pins,
            "hidden": ["nonsense", "02:00:00:00:00:01", "02:00:00:00:00:01"],
            "labels": {"02:00:00:00:00:01": "  Kitchen\u{202E}  ", "bad": "x", "02:00:00:00:00:02": "   "},
        });
        let s = load(&json.to_string());
        assert_eq!(s.pinned.len(), MAX_PINS);
        assert_eq!(s.pinned[0], "02:00:00:00:00:00");
        assert_eq!(s.hidden, vec!["02:00:00:00:00:01".to_string()]);
        assert_eq!(s.labels.len(), 1);
        let l = s.label(mac("02:00:00:00:00:01")).unwrap();
        assert!(l.starts_with("Kitchen") && !l.contains('\u{202E}'), "{l:?}");

        let mut s = Settings::default();
        for i in 0..MAX_PINS {
            assert!(s.set_pinned(Mac([2, 0, 0, 0, 0, i as u8]), true));
        }
        assert!(!s.set_pinned(mac("02:00:00:00:01:00"), true), "full");
        assert!(s.set_pinned(mac("02:00:00:00:00:00"), true), "already in");
        assert!(s.is_pinned(mac("02:00:00:00:00:03")));
        assert!(s.set_pinned(mac("02:00:00:00:00:03"), false));
        assert!(!s.is_pinned(mac("02:00:00:00:00:03")));
        assert_eq!(s.pinned_macs().len(), MAX_PINS - 1);
        // Hiding unpins.
        s.hide(mac("02:00:00:00:00:04"));
        assert!(s.is_hidden(mac("02:00:00:00:00:04")));
        assert!(!s.is_pinned(mac("02:00:00:00:00:04")));
        // Labels: set, replace, clear; the map is bounded.
        let m = mac("02:00:00:00:00:09");
        assert!(s.set_label(m, Some("Office")));
        assert_eq!(s.label(m), Some("Office"));
        assert!(s.set_label(m, Some("   ")));
        assert_eq!(s.label(m), None);
        for i in 0..MAX_LABELS {
            assert!(s.set_label(Mac([2, 0, 0, 0, (i >> 8) as u8, i as u8]), Some("x")));
        }
        assert!(!s.set_label(mac("02:00:00:01:00:00"), Some("y")));
        assert!(s.set_label(Mac([2, 0, 0, 0, 0, 1]), Some("z")), "replace");
        let long = "y".repeat(200);
        assert!(s.set_label(Mac([2, 0, 0, 0, 0, 2]), Some(&long)));
        assert!(s.label(Mac([2, 0, 0, 0, 0, 2])).unwrap().chars().count() <= MAX_LABEL_CHARS);
    }

    #[test]
    fn huge_lists_in_an_edited_file_load_quickly() {
        // Distinct entries: deduplicating them all before the cut would be
        // quadratic (minutes); the loops stop at the cap instead.
        const N: usize = 200_000;
        let macs: Vec<String> = (0..N)
            .map(|i| {
                format!(
                    "02:00:00:{:02x}:{:02x}:{:02x}",
                    i >> 16,
                    (i >> 8) & 0xFF,
                    i & 0xFF
                )
            })
            .collect();
        let mut s = Settings {
            pinned: macs.clone(),
            hidden: macs.clone(),
            labels: macs.iter().map(|m| (m.clone(), "x".to_string())).collect(),
            ..Settings::default()
        };
        let started = std::time::Instant::now();
        s.sanitize();
        let took = started.elapsed();
        assert_eq!(s.pinned.len(), MAX_PINS);
        assert_eq!(s.hidden.len(), MAX_HIDDEN);
        assert_eq!(s.labels.len(), MAX_LABELS);
        assert_eq!(s.pinned[0], "02:00:00:00:00:00");
        assert!(took.as_secs() < 5, "{took:?}");
    }

    #[test]
    fn keys_round_trip() {
        for c in Column::ALL {
            assert_eq!(Column::from_key(c.key()), Some(c));
        }
        for m in ColorMode::ALL {
            assert_eq!(ColorMode::from_key(m.key()), Some(m));
        }
        for b in BandFilter::ALL {
            assert_eq!(BandFilter::from_key(b.key()), Some(b));
        }
        assert_eq!(Column::from_key("nope"), None);
        let mut s = Settings::default();
        s.set_column(Column::Ssid, false);
        assert!(s.column_visible(Column::Ssid));
        s.set_column(Column::Vendor, false);
        assert!(!s.column_visible(Column::Vendor));
        assert!(BandFilter::G5.admits(airring_core::types::Band::G5));
        assert!(!BandFilter::G5.admits(airring_core::types::Band::G6));
        assert!(BandFilter::All.admits(airring_core::types::Band::G6));
    }
}
