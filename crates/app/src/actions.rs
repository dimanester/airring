//! User intents, and the access point context menu that produces most of
//! them.
//!
//! Widgets never mutate the app directly: they return [`Action`]s, which
//! `App::apply` executes after the frame's UI code ran (RingScan's
//! pattern, as in LanRing). The ring, the table, the keyboard and the menu
//! share one code path that way. [`ap_menu`] is the one context menu of an
//! access point, used by both the table and the ring.

use airring_core::Mac;
use eframe::egui::{self, Button, RichText, Ui};

use crate::i18n::Tr;
use crate::theme::{self, icon};

/// What "Copy" copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyWhat {
    Ssid,
    Bssid,
    /// The row as tab-separated text.
    Row,
}

/// Export file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Select an access point (or clear the selection); the table scrolls
    /// to it.
    Select(Option<Mac>),
    /// Ask Windows for a scan now (F5); also the retry of the consent and
    /// adapter screens.
    ScanNow,
    /// Pause or resume (Space).
    TogglePause,
    /// Listen on another interface (GUID text).
    SetInterface(String),
    Copy(CopyWhat, Mac),
    /// Pin to (`true`) or unpin from the history graph.
    Pin(Mac, bool),
    /// Open the label dialog.
    AskLabel(Mac),
    /// Hide an access point from the ring and the table.
    Hide(Mac),
    /// Show every hidden access point again.
    UnhideAll,
    /// Ask, then forget every label and pin.
    AskClearLabels,
    /// Export the table as shown.
    Export(ExportFormat),
    /// Expand or collapse a group of the table (its raw SSID).
    ToggleGroup(Vec<u8>),
    /// Open the "Support AirRing" dialog.
    ShowSupport,
    /// Open the About dialog.
    ShowAbout,
    /// Open a fixed `https://` link in the default browser.
    OpenUrl(&'static str),
    /// Copy a fixed text (a donation address) to the clipboard.
    CopyText(&'static str),
    /// Open Settings > Privacy & security > Location.
    OpenLocationSettings,
    /// Start the scan loop again (adapter screens).
    Restart,
}

/// What the access point menu needs to know about its target.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuTarget {
    pub bssid: Mac,
    /// The network broadcasts a name.
    pub has_ssid: bool,
    pub pinned: bool,
    /// The pin list is full (and this one is not on it).
    pub pins_full: bool,
}

/// A menu entry with an icon and an optional shortcut (RingScan's
/// `item()`), published to the harness as `@btn:menu-<probe>`; true when
/// clicked.
pub fn item(
    ui: &mut Ui,
    probe: &str,
    glyph: &str,
    text: &str,
    enabled: bool,
    shortcut: Option<&str>,
) -> bool {
    let pal = theme::current(ui.ctx());
    let icon = RichText::new(glyph)
        .font(theme::icon_font(14.0))
        .color(if enabled {
            pal.text_dim
        } else {
            pal.text_faint
        });
    let mut b = Button::new((icon, text)).frame_when_inactive(false);
    if let Some(s) = shortcut {
        b = b.shortcut_text(RichText::new(s).color(pal.text_faint).size(12.0));
    }
    let r = ui.add_enabled(enabled, b);
    crate::harness::probe(ui.ctx(), &format!("menu-{probe}"), r.rect);
    r.clicked()
}

/// A submenu entry with an icon (`@btn:menu-<probe>`).
fn submenu(ui: &mut Ui, probe: &str, glyph: &str, text: &str, add: impl FnOnce(&mut Ui)) {
    let pal = theme::current(ui.ctx());
    let icon = RichText::new(glyph)
        .font(theme::icon_font(14.0))
        .color(pal.text_dim);
    let r = ui.menu_button((icon, text), add);
    crate::harness::probe(ui.ctx(), &format!("menu-{probe}"), r.response.rect);
}

/// Fills the context menu of an access point; returns the chosen action.
pub fn ap_menu(ui: &mut Ui, tr: Tr, t: &MenuTarget) -> Option<Action> {
    let s = tr.s;
    ui.set_min_width(240.0);
    let m = t.bssid;
    let mut out = None;
    submenu(ui, "copy", icon::COPY, s.menu_copy, |ui| {
        if item(
            ui,
            "copy-ssid",
            icon::COPY,
            s.menu_copy_ssid,
            t.has_ssid,
            None,
        ) {
            out = Some(Action::Copy(CopyWhat::Ssid, m));
        }
        if item(
            ui,
            "copy-bssid",
            icon::COPY,
            s.menu_copy_bssid,
            true,
            Some("Ctrl+C"),
        ) {
            out = Some(Action::Copy(CopyWhat::Bssid, m));
        }
        if item(ui, "copy-row", icon::COPY, s.menu_copy_row, true, None) {
            out = Some(Action::Copy(CopyWhat::Row, m));
        }
    });
    ui.separator();
    if t.pinned {
        if item(ui, "unpin", icon::UNPIN, s.menu_unpin, true, None) {
            out = Some(Action::Pin(m, false));
        }
    } else if item(ui, "pin", icon::PIN, s.menu_pin, !t.pins_full, None) {
        out = Some(Action::Pin(m, true));
    }
    if item(ui, "label", icon::TAG, s.menu_label, true, None) {
        out = Some(Action::AskLabel(m));
    }
    ui.separator();
    if item(ui, "hide", icon::HIDE, s.menu_hide, true, None) {
        out = Some(Action::Hide(m));
    }
    if out.is_some() {
        ui.close();
    }
    out
}

/// Shows [`ap_menu`] as the context menu of `resp`.
pub fn attach_menu(resp: &egui::Response, tr: Tr, t: Option<&MenuTarget>) -> Option<Action> {
    let t = t?;
    let mut out = None;
    resp.context_menu(|ui| {
        out = ap_menu(ui, tr, t);
    });
    out
}
