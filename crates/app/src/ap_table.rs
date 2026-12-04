//! The access point table (right panel): a virtualized, sortable list of
//! the view's rows (LanRing's `hosts_table` pattern).
//!
//! * Only the visible lines are laid out (`ScrollArea::show_rows`, line
//!   height 26); the header stays put above them.
//! * The app gives the table its lines ([`Item`]s: the visible rows sorted
//!   by the setting's column, optionally grouped by network name; cached
//!   by the view's serial, the filter and the sort), so the table itself
//!   never sorts.
//! * Clicking a header sorts by it (again: reverse); the header's context
//!   menu shows and hides columns and switches the grouping (persisted in
//!   the settings). On a narrow panel the less important columns step
//!   aside for this frame only.
//! * Hovering a row reports the access point back (the ring highlights
//!   it); the ring's hovered access point is highlighted here in turn. A
//!   click selects, a right click opens the menu shared with the ring. A
//!   click on a group line expands or collapses it.
//! * Stale rows (not heard by the last scan) are dimmed.

use std::collections::HashSet;

use airring_core::Mac;
use airring_core::bss::Bss;
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::actions::{self, Action, MenuTarget};
use crate::colors;
use crate::i18n::Tr;
use crate::model::{AirView, Item};
use crate::settings::{ColorMode, Column, Settings};
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// Line height (points).
pub const ROW_H: f32 = 26.0;
/// Header height (points).
const HEADER_H: f32 = 28.0;

/// Table state kept between frames.
#[derive(Default)]
pub struct ApTable {
    /// The access point under the pointer this frame.
    pub hovered: Option<Mac>,
    /// Scroll so that this access point's row shows (once).
    pub scroll_to: Option<Mac>,
    /// Screen rects of the rows drawn this frame (harness `@row:<BSSID>`),
    /// with their line number in the table's order.
    pub row_rects: Vec<(Mac, usize, Rect)>,
    /// The lines shown by the last frame (first, end).
    shown: (usize, usize),
    /// The panel width the table asks for (a column was turned on in the
    /// header menu); the app applies it once, within its limits.
    pub want_width: Option<f32>,
    /// The visible columns of the last frame.
    columns: Option<Vec<Column>>,
    /// The columns the last frame drew (those with room; tests).
    #[cfg(test)]
    drawn: Vec<Column>,
}

#[cfg(test)]
impl ApTable {
    /// The columns drawn by the last frame (empty before the first).
    pub fn shown_columns(&self) -> &[Column] {
        &self.drawn
    }
}

/// Everything the table reads from the app.
pub struct TableIn<'a> {
    pub view: &'a AirView,
    /// The lines in display order.
    pub items: &'a [Item],
    pub tr: Tr,
    pub pal: Pal,
    pub color_mode: ColorMode,
    pub selected: Option<Mac>,
    pub ring_hover: Option<Mac>,
    pub pinned: &'a HashSet<Mac>,
    /// The pin list is full.
    pub pins_full: bool,
    /// The user's label of a BSSID.
    pub label: &'a dyn Fn(Mac) -> Option<String>,
    /// Seconds since an entry was last heard.
    pub age: &'a dyn Fn(&Bss) -> i64,
    /// Nothing heard yet / no access point matches.
    pub empty_text: &'a str,
}

/// Default width of a column; `None` = flexible (shares the rest).
fn width(c: Column) -> Option<f32> {
    match c {
        Column::Marker => Some(42.0),
        Column::Ssid => None,
        Column::Bssid => Some(134.0),
        Column::Vendor => Some(80.0),
        Column::Band => Some(80.0),
        Column::Channel => Some(70.0),
        Column::Width => Some(70.0),
        Column::Signal => Some(102.0),
        Column::Security => Some(86.0),
        Column::Generation => Some(84.0),
        Column::Load => Some(76.0),
        Column::LastSeen => Some(80.0),
    }
}

/// Width of the bar in the Signal column.
pub const SIGNAL_BAR_W: f32 = 36.0;

/// Least width of the flexible column.
const FLEX_MIN: f32 = 110.0;
/// The Signal column without its bar (a dot and the value), when even
/// the essential columns do not fit (the smallest window).
const SIGNAL_COMPACT: f32 = 74.0;
/// The least width of the flexible column next to a compact Signal.
const FLEX_MIN_COMPACT: f32 = 96.0;

/// Which columns step aside first on a narrow panel: the band (the
/// channel number takes the band's color without it) and the age before
/// what describes the access point, and the BSSID (the tooltip and the
/// ring tell the access points apart) before the width, so the default
/// width shows Network, Channel, Width, Signal and Security, and a table
/// widened by about 200 pt adds BSSID, Vendor and Generation.
const DROP_ORDER: [Column; 9] = [
    Column::Load,
    Column::Band,
    Column::LastSeen,
    Column::Vendor,
    Column::Generation,
    Column::Bssid,
    Column::Width,
    Column::Security,
    Column::Marker,
];

/// Extra width of the table panel around its columns (the frame's
/// margins and the scroll bar).
const PANEL_EXTRA: f32 = 20.0;

/// The panel width at which every visible column is drawn.
pub fn needed_width(settings: &Settings) -> f32 {
    Column::ALL
        .into_iter()
        .filter(|&c| settings.column_visible(c))
        .map(|c| width(c).unwrap_or(FLEX_MIN + 40.0))
        .sum::<f32>()
        + PANEL_EXTRA
}

/// The columns to draw at `avail` points and their widths.
pub fn layout(settings: &Settings, avail: f32) -> Vec<(Column, f32)> {
    let mut cols: Vec<Column> = Column::ALL
        .into_iter()
        .filter(|&c| settings.column_visible(c))
        .collect();
    let need = |cols: &[Column]| -> f32 {
        cols.iter()
            .map(|&c| width(c).unwrap_or(FLEX_MIN))
            .sum::<f32>()
    };
    // The sort column steps aside last: the order should show where it
    // comes from.
    let sort_last = DROP_ORDER
        .into_iter()
        .filter(|&d| d != settings.sort)
        .chain(DROP_ORDER.into_iter().filter(|&d| d == settings.sort));
    for d in sort_last {
        if need(&cols) <= avail {
            break;
        }
        cols.retain(|&c| c != d);
    }
    // Still too wide (the table at its narrowest): the Signal column
    // loses its bar.
    let compact = need(&cols) > avail;
    let col_w = |c: Column| match c {
        Column::Signal if compact => Some(SIGNAL_COMPACT),
        c => width(c),
    };
    let fixed: f32 = cols.iter().filter_map(|&c| col_w(c)).sum();
    let flex = (avail - fixed).max(if compact { FLEX_MIN_COMPACT } else { FLEX_MIN });
    cols.into_iter()
        .map(|c| (c, col_w(c).unwrap_or(flex)))
        .collect()
}

/// The header title of a column.
pub fn title(tr: Tr, c: Column) -> &'static str {
    let s = tr.s;
    match c {
        Column::Marker => "",
        Column::Ssid => s.col_ssid,
        Column::Bssid => s.col_bssid,
        Column::Vendor => s.col_vendor,
        Column::Band => s.col_band,
        Column::Channel => s.col_channel,
        Column::Width => s.col_width,
        Column::Signal => s.col_signal,
        Column::Security => s.col_security,
        Column::Generation => s.col_generation,
        Column::Load => s.col_load,
        Column::LastSeen => s.col_last_seen,
    }
}

/// The name of a column in the header's menu.
fn menu_title(tr: Tr, c: Column) -> &'static str {
    match c {
        Column::Marker => tr.s.col_marker,
        other => title(tr, other),
    }
}

/// Right-aligned columns.
fn right_aligned(c: Column) -> bool {
    matches!(c, Column::Channel | Column::Load)
}

/// The swatch color of an entry in a color mode.
pub fn swatch(b: &Bss, mode: ColorMode, dark: bool) -> Color32 {
    match mode {
        ColorMode::Ssid => colors::ssid_color(&b.ssid, b.hidden, dark),
        ColorMode::Security => colors::security_color(b.security.auth, dark),
        ColorMode::Generation => colors::generation_color(b.generation, dark),
    }
}

/// The vendor cell: the short vendor, "randomized" for a locally
/// administered BSSID without one.
pub fn vendor_text(tr: Tr, b: &Bss) -> Option<&'static str> {
    match b.vendor {
        Some(v) => Some(v),
        None if b.local_admin => Some(tr.s.randomized),
        None => None,
    }
}

impl ApTable {
    /// Draws the table; returns what the user asked for. Sorting, column
    /// visibility and grouping change `settings` directly.
    pub fn ui(&mut self, ui: &mut Ui, inp: &TableIn<'_>, settings: &mut Settings) -> Vec<Action> {
        let mut out = Vec::new();
        self.hovered = None;
        self.row_rects.clear();
        ui.set_min_width(ui.available_width());
        let pal = inp.pal;
        let tr = inp.tr;
        let avail = ui.available_width();
        let cols = layout(settings, avail - 4.0);
        #[cfg(test)]
        {
            self.drawn = cols.iter().map(|c| c.0).collect();
        }
        let band_shown = cols.iter().any(|&(c, _)| c == Column::Band);
        let dropped: Vec<Column> = Column::ALL
            .into_iter()
            .filter(|&c| settings.column_visible(c) && !cols.iter().any(|&(d, _)| d == c))
            .collect();
        header(ui, inp, settings, &cols, &dropped);
        // A column was turned on (the header menu, a script): widen the
        // panel so it shows (the app keeps the ring's least width).
        let on: Vec<Column> = Column::ALL
            .into_iter()
            .filter(|&c| settings.column_visible(c))
            .collect();
        if let Some(before) = &self.columns
            && on.iter().any(|c| !before.contains(c))
        {
            self.want_width = Some(needed_width(settings));
        }
        self.columns = Some(on);
        if inp.items.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(inp.empty_text).color(pal.text_dim));
            });
            return out;
        }
        let view = inp.view;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("ap-table")
            .auto_shrink([false, false]);
        if let Some(m) = self.scroll_to.take()
            && let Some(pos) = inp.items.iter().position(|it| match it {
                Item::Row { row, .. } => view.bss_of(*row).is_some_and(|b| b.bssid == m),
                Item::Group {
                    members,
                    expanded: false,
                    ..
                } => members
                    .iter()
                    .any(|&r| view.bss_of(r).is_some_and(|b| b.bssid == m)),
                Item::Group { .. } => false,
            })
        {
            let (first, end) = self.shown;
            if pos <= first || pos + 1 >= end {
                let rows_shown = end.saturating_sub(first).max(1) as f32;
                let top = (pos as f32 - rows_shown * 0.5 + 1.0).max(0.0);
                area = area.vertical_scroll_offset(top * ROW_H);
            }
        }
        let mut hovered = None;
        let mut shown = (0, 0);
        let mut rects = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_H, inp.items.len(), |ui, range| {
            shown = (range.start, range.end);
            let w = ui.available_width();
            for line in range {
                let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::click());
                match &inp.items[line] {
                    Item::Group {
                        key,
                        members,
                        expanded,
                    } => {
                        if resp.hovered() {
                            ui.painter().rect_filled(
                                rect.shrink2(vec2(2.0, 1.0)),
                                4.0,
                                pal.card_hover,
                            );
                        }
                        group_line(ui, rect, &cols, inp, members, *expanded);
                        crate::harness::probe(ui.ctx(), &format!("group-{line}"), rect);
                        if resp.clicked() {
                            out.push(Action::ToggleGroup(key.clone()));
                        }
                    }
                    Item::Row { row, child } => {
                        let Some(b) = view.bss_of(*row) else { continue };
                        let m = b.bssid;
                        rects.push((m, line, rect));
                        if resp.hovered() {
                            hovered = Some(m);
                        }
                        let selected = inp.selected == Some(m);
                        let synced = inp.ring_hover == Some(m);
                        let bg = if selected {
                            Some(pal.selection)
                        } else if resp.hovered() || synced {
                            Some(pal.card_hover)
                        } else {
                            None
                        };
                        if let Some(bg) = bg {
                            ui.painter()
                                .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 4.0, bg);
                        }
                        if selected {
                            let bar = Rect::from_min_size(
                                rect.left_top() + vec2(2.0, 7.0),
                                vec2(3.0, ROW_H - 14.0),
                            );
                            ui.painter().rect_filled(bar, 1.5, pal.accent);
                        }
                        let mut x = rect.left();
                        for &(c, cw) in &cols {
                            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cw, ROW_H));
                            x += cw;
                            cell_ui(ui, cell, c, b, inp, *child, band_shown);
                        }
                        let tip = row_tip(tr, b, view, inp);
                        let resp = match tip {
                            Some(t) => resp.on_hover_text(t),
                            None => resp,
                        };
                        if resp.clicked() || resp.secondary_clicked() {
                            out.push(Action::Select(Some(m)));
                        }
                        let target = MenuTarget {
                            bssid: m,
                            has_ssid: !b.hidden,
                            pinned: inp.pinned.contains(&m),
                            pins_full: inp.pins_full,
                        };
                        if let Some(a) = actions::attach_menu(&resp, tr, Some(&target)) {
                            out.push(a);
                        }
                    }
                }
            }
        });
        self.shown = shown;
        self.hovered = hovered;
        self.row_rects = rects;
        out
    }
}

/// The hover text of a row's marker: connected, pinned, stale.
fn row_tip(tr: Tr, b: &Bss, view: &AirView, inp: &TableIn<'_>) -> Option<String> {
    let mut parts = Vec::new();
    if view.is_connected(b) {
        parts.push(tr.s.connected_tip);
    }
    if inp.pinned.contains(&b.bssid) {
        parts.push(tr.s.pinned_tip);
    }
    if b.stale {
        parts.push(tr.s.stale_tip);
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The header line and its menu.
fn header(
    ui: &mut Ui,
    inp: &TableIn<'_>,
    st: &mut Settings,
    cols: &[(Column, f32)],
    dropped: &[Column],
) {
    let pal = inp.pal;
    let tr = inp.tr;
    let (hrect, hresp) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    let mut x = hrect.left();
    for (k, &(c, w)) in cols.iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, hrect.top()), vec2(w, HEADER_H));
        x += w;
        let resp = ui.interact(r, ui.scope_id().with(("hdr", k)), Sense::click());
        crate::harness::probe(ui.ctx(), &format!("col-{}", c.key()), r);
        if resp.hovered() {
            ui.painter().rect_filled(r.shrink(1.0), 4.0, pal.card_hover);
        }
        if resp.clicked() {
            if st.sort == c {
                st.sort_ascending = !st.sort_ascending;
            } else {
                st.sort = c;
                // Signal, load and generation read best strongest / newest
                // first; the marker puts the marked ones first.
                st.sort_ascending = !matches!(
                    c,
                    Column::Signal | Column::Load | Column::Generation | Column::Width
                );
            }
        }
        let active = st.sort == c;
        let color = if active { pal.text } else { pal.text_dim };
        let font = if active {
            theme::semibold(12.0)
        } else {
            FontId::proportional(12.0)
        };
        let right = right_aligned(c);
        let pos = if right {
            r.right_center() - vec2(if active { 22.0 } else { 8.0 }, 0.0)
        } else {
            r.left_center() + vec2(8.0, 0.0)
        };
        let painter = ui.painter_at(r);
        let g = painter.text(
            pos,
            if right {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            },
            title(tr, c),
            font,
            color,
        );
        if active {
            let arrow = if st.sort_ascending {
                icon::SORT_UP
            } else {
                icon::SORT_DOWN
            };
            let ax = if right {
                r.right() - 14.0
            } else {
                g.right() + 9.0
            };
            painter.text(
                pos2(ax, r.center().y),
                Align2::CENTER_CENTER,
                arrow,
                theme::icon_font(9.0),
                pal.text_dim,
            );
        }
        resp.context_menu(|ui| column_menu(ui, tr, st, dropped));
    }
    hresp.context_menu(|ui| column_menu(ui, tr, st, dropped));
    ui.painter().hline(
        hrect.x_range(),
        hrect.bottom(),
        Stroke::new(1.0, pal.divider),
    );
}

/// The header's context menu: grouping, then one checkbox per column (a
/// column that is on but has no room says so).
fn column_menu(ui: &mut Ui, tr: Tr, st: &mut Settings, dropped: &[Column]) {
    ui.set_min_width(200.0);
    let r = ui.checkbox(&mut st.group_by_ssid, tr.s.group_by_ssid);
    crate::harness::probe(ui.ctx(), "col-menu-group", r.rect);
    ui.separator();
    ui.label(
        RichText::new(tr.s.columns)
            .font(theme::semibold(12.5))
            .color(theme::current(ui.ctx()).text_dim),
    );
    for c in Column::ALL {
        let mut on = st.column_visible(c);
        let text = if dropped.contains(&c) {
            format!("{} · {}", menu_title(tr, c), tr.s.column_no_room)
        } else {
            menu_title(tr, c).to_string()
        };
        let r = ui.add_enabled(!c.required(), egui::Checkbox::new(&mut on, text));
        crate::harness::probe(ui.ctx(), &format!("col-menu-{}", c.key()), r.rect);
        if r.changed() {
            st.set_column(c, on);
        }
    }
}

/// A group line: chevron, swatch and "name · N access points" in the SSID
/// column, the strongest signal, the channels.
fn group_line(
    ui: &Ui,
    rect: Rect,
    cols: &[(Column, f32)],
    inp: &TableIn<'_>,
    members: &[usize],
    expanded: bool,
) {
    let pal = inp.pal;
    let tr = inp.tr;
    let view = inp.view;
    let bss: Vec<&Bss> = members.iter().filter_map(|&r| view.bss_of(r)).collect();
    let Some(first) = bss.first() else { return };
    let has_bssid = cols.iter().any(|&(c, _)| c == Column::Bssid);
    let cy = rect.center().y;
    let mut x = rect.left();
    for &(c, cw) in cols {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(cw, ROW_H));
        x += cw;
        let painter = ui.painter_at(cell.shrink2(vec2(1.0, 0.0)));
        let x0 = cell.left() + 8.0;
        match c {
            Column::Marker => {
                painter.text(
                    pos2(x0 + 6.0, cy),
                    Align2::CENTER_CENTER,
                    if expanded {
                        icon::CHEVRON_DOWN
                    } else {
                        icon::CHEVRON_RIGHT
                    },
                    theme::icon_font(10.0),
                    pal.text_dim,
                );
                let sw = Rect::from_center_size(pos2(x0 + 24.0, cy), vec2(10.0, 10.0));
                painter.rect_filled(sw, 2.0, swatch(first, inp.color_mode, pal.dark));
            }
            Column::Ssid => {
                let name = first.ssid_or(tr.s.hidden_ssid);
                // The count goes into the BSSID column when it shows, so
                // the name keeps its room.
                let text = if has_bssid {
                    name.to_string()
                } else {
                    tr.group_row(name, bss.len())
                };
                let font = theme::semibold(13.0);
                let shown = widgets::fit_text(ui, &text, &font, cell.width() - 14.0, false);
                let color = if first.hidden { pal.text_dim } else { pal.text };
                painter.text(pos2(x0, cy), Align2::LEFT_CENTER, shown, font, color);
            }
            Column::Bssid => {
                let font = FontId::proportional(12.5);
                let text = tr.n_aps(bss.len() as u64);
                let shown = widgets::fit_text(ui, &text, &font, cell.width() - 14.0, false);
                painter.text(pos2(x0, cy), Align2::LEFT_CENTER, shown, font, pal.text_dim);
            }
            Column::Signal => {
                let best = bss.iter().map(|b| b.rssi_dbm).max().unwrap_or(-100);
                signal_cell(&painter, cell, best, tr, pal, false);
            }
            Column::Channel => {
                let mut chans: Vec<u16> = bss.iter().map(|b| b.channel).collect();
                chans.sort_unstable();
                chans.dedup();
                let text = chans
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let font = FontId::proportional(12.0);
                let shown = widgets::fit_text(ui, &text, &font, cell.width() - 14.0, false);
                painter.text(
                    pos2(cell.right() - 8.0, cy),
                    Align2::RIGHT_CENTER,
                    shown,
                    font,
                    pal.text_dim,
                );
            }
            _ => {}
        }
    }
}

/// The signal cell: a bar and the dBm value (a dot and the value in a
/// compact column).
fn signal_cell(painter: &egui::Painter, cell: Rect, rssi: i32, tr: Tr, pal: Pal, dim: bool) {
    let cy = cell.center().y;
    let fill = colors::signal_color(rssi, pal.dark);
    let fill = if dim { fill.gamma_multiply(0.5) } else { fill };
    let text_x = if cell.width() < SIGNAL_COMPACT + 1.0 {
        painter.circle_filled(pos2(cell.left() + 11.0, cy), 3.5, fill);
        cell.left() + 20.0
    } else {
        let bar = Rect::from_min_size(pos2(cell.left() + 8.0, cy - 2.5), vec2(SIGNAL_BAR_W, 5.0));
        widgets::bar(
            painter,
            bar,
            colors::signal_fraction(rssi),
            fill,
            pal.bar_track,
        );
        bar.right() + 8.0
    };
    painter.text(
        pos2(text_x, cy),
        Align2::LEFT_CENTER,
        tr.dbm(rssi),
        FontId::proportional(12.5),
        if dim { pal.text_faint } else { pal.text },
    );
}

/// One cell (`band_shown`: the Band column is on screen).
fn cell_ui(
    ui: &Ui,
    cell: Rect,
    c: Column,
    b: &Bss,
    inp: &TableIn<'_>,
    child: bool,
    band_shown: bool,
) {
    let painter = &ui.painter_at(cell.shrink2(vec2(1.0, 0.0)));
    let pal = inp.pal;
    let tr = inp.tr;
    let cy = cell.center().y;
    let x0 = cell.left() + 8.0;
    let font = FontId::proportional(13.0);
    // 8 pt in from the left; on the right the next cell's own 8 pt inset
    // keeps the text apart, so 2 pt are enough here.
    let room = cell.width() - 10.0;
    let stale = b.stale;
    let (main, dim) = if stale {
        (pal.text_faint, pal.text_faint)
    } else {
        (pal.text, pal.text_dim)
    };
    let text = |s: &str, color: Color32| {
        let shown = widgets::fit_text(ui, s, &font, room, false);
        painter.text(
            pos2(x0, cy),
            Align2::LEFT_CENTER,
            shown,
            font.clone(),
            color,
        );
    };
    match c {
        Column::Marker => {
            let connected = inp.view.is_connected(b);
            let pinned = inp.pinned.contains(&b.bssid);
            let glyph = if connected {
                Some((icon::WIFI, pal.accent))
            } else if pinned {
                Some((icon::PIN, pal.text_dim))
            } else {
                None
            };
            if let Some((g, color)) = glyph {
                painter.text(
                    pos2(x0 + 6.0, cy),
                    Align2::CENTER_CENTER,
                    g,
                    theme::icon_font(12.0),
                    color,
                );
            }
            let sw = Rect::from_center_size(pos2(x0 + 24.0, cy), vec2(10.0, 10.0));
            let color = swatch(b, inp.color_mode, pal.dark);
            if stale {
                painter.rect_stroke(sw, 2.0, Stroke::new(1.2, color), egui::StrokeKind::Inside);
            } else {
                painter.rect_filled(sw, 2.0, color);
            }
        }
        Column::Ssid => {
            let indent = if child { 14.0 } else { 0.0 };
            let x = x0 + indent;
            let name = b.ssid_or(tr.s.hidden_ssid);
            let name_font = if inp.view.is_connected(b) {
                theme::semibold(13.0)
            } else {
                font.clone()
            };
            let label = (inp.label)(b.bssid);
            let label_w = label.as_ref().map_or(0.0, |l| {
                painter
                    .layout_no_wrap(l.clone(), FontId::proportional(11.5), pal.text)
                    .size()
                    .x
                    + 16.0
            });
            let name_room = (room - indent - label_w.min(room * 0.5)).max(30.0);
            let shown = widgets::fit_text(ui, name, &name_font, name_room, false);
            let color = if b.hidden { dim } else { main };
            let g = painter.text(pos2(x, cy), Align2::LEFT_CENTER, shown, name_font, color);
            if let Some(l) = label {
                let lroom = cell.right() - g.right() - 18.0;
                if lroom > 24.0 {
                    let l = widgets::fit_text(ui, &l, &FontId::proportional(11.5), lroom, false);
                    let galley =
                        painter.layout_no_wrap(l, FontId::proportional(11.5), pal.text_dim);
                    let pill = Rect::from_min_size(
                        pos2(g.right() + 6.0, cy - 9.0),
                        vec2(galley.size().x + 10.0, 18.0),
                    );
                    painter.rect_filled(pill, 9.0, pal.bar_track);
                    painter.galley(
                        pos2(pill.left() + 5.0, cy - galley.size().y * 0.5),
                        galley,
                        pal.text_dim,
                    );
                }
            }
        }
        Column::Bssid => {
            let color = if b.local_admin { pal.text_faint } else { dim };
            painter.text(
                pos2(x0, cy),
                Align2::LEFT_CENTER,
                b.bssid.to_string(),
                FontId::monospace(12.0),
                color,
            );
        }
        Column::Vendor => {
            if let Some(v) = vendor_text(tr, b) {
                let color = if b.vendor.is_none() {
                    pal.text_faint
                } else {
                    dim
                };
                text(v, color);
            }
        }
        Column::Band => {
            painter.circle_filled(
                pos2(x0 + 3.0, cy),
                3.5,
                colors::band_color(b.band, pal.dark),
            );
            painter.text(
                pos2(x0 + 12.0, cy),
                Align2::LEFT_CENTER,
                tr.band(b.band),
                FontId::proportional(12.5),
                dim,
            );
        }
        Column::Channel => {
            // Without the Band column the number alone is ambiguous (6 GHz
            // channel 1 is not 2.4 GHz channel 1): it takes the band's color.
            let color = if band_shown || stale {
                main
            } else {
                colors::band_color(b.band, pal.dark)
            };
            painter.text(
                pos2(cell.right() - 8.0, cy),
                Align2::RIGHT_CENTER,
                b.channel.to_string(),
                font.clone(),
                color,
            );
        }
        Column::Width => {
            let color = if b.width_known { dim } else { pal.text_faint };
            text(&tr.width(b.width, b.width_known), color);
        }
        Column::Signal => signal_cell(painter, cell, b.rssi_dbm, tr, pal, stale),
        Column::Security => {
            let class = colors::SecClass::of(b.security.auth);
            let color = match class {
                colors::SecClass::Insecure if !stale => pal.danger,
                _ => dim,
            };
            text(&tr.security_short(b.security), color);
        }
        Column::Generation => text(tr.generation(b.generation), dim),
        Column::Load => {
            if let Some(l) = b.bss_load {
                painter.text(
                    pos2(cell.right() - 8.0, cy),
                    Align2::RIGHT_CENTER,
                    tr.pct(airring_core::advice::utilization_pct(l.utilization)),
                    FontId::proportional(12.5),
                    dim,
                );
            }
        }
        Column::LastSeen => text(&tr.ago_short((inp.age)(b)), dim),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_panels_drop_the_least_important_columns() {
        let mut s = Settings::default();
        let wide = layout(&s, 1400.0);
        let cols: Vec<Column> = wide.iter().map(|c| c.0).collect();
        assert_eq!(
            cols,
            Column::ALL
                .into_iter()
                .filter(|&c| c != Column::Load)
                .collect::<Vec<_>>()
        );
        let total: f32 = wide.iter().map(|c| c.1).sum();
        assert!((total - 1400.0).abs() < 1.0, "{total}");
        // The default width (640): the essentials stay.
        let narrow: Vec<Column> = layout(&s, 636.0).iter().map(|c| c.0).collect();
        for c in [
            Column::Marker,
            Column::Ssid,
            Column::Signal,
            Column::Channel,
        ] {
            assert!(narrow.contains(&c), "{narrow:?}");
        }
        let w: f32 = layout(&s, 636.0).iter().map(|c| c.1).sum();
        assert!(w <= 636.5, "{w}");
        // The narrowest panel (360 pt) still has room for the name.
        let min = layout(&s, 356.0);
        assert!(min.iter().any(|c| c.0 == Column::Ssid && c.1 >= FLEX_MIN));
        let w: f32 = min.iter().map(|c| c.1).sum();
        assert!(w <= 356.5, "{w}: {min:?}");
        // The sort column stays while it fits.
        s.sort = Column::LastSeen;
        let by_age: Vec<Column> = layout(&s, 636.0).iter().map(|c| c.0).collect();
        assert!(by_age.contains(&Column::LastSeen), "{by_age:?}");
        s.sort = Column::Bssid;
        let w: f32 = layout(&s, 356.0).iter().map(|c| c.1).sum();
        assert!(w <= 356.5, "{w}");
        s.sort = Column::Signal;
        // Hidden columns stay hidden however wide.
        s.set_column(Column::Bssid, false);
        assert!(!layout(&s, 2000.0).iter().any(|c| c.0 == Column::Bssid));
        s.set_column(Column::Load, true);
        assert!(layout(&s, 2000.0).iter().any(|c| c.0 == Column::Load));
    }

    #[test]
    fn the_default_width_shows_the_essential_columns() {
        let s = Settings::default();
        let cols: Vec<Column> = layout(&s, crate::settings::TABLE_DEFAULT - PANEL_EXTRA)
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(
            cols,
            vec![
                Column::Marker,
                Column::Ssid,
                Column::Channel,
                Column::Width,
                Column::Signal,
                Column::Security,
            ]
        );
        let name = layout(&s, crate::settings::TABLE_DEFAULT - PANEL_EXTRA)
            .into_iter()
            .find(|c| c.0 == Column::Ssid)
            .map_or(0.0, |c| c.1);
        assert!(name >= 180.0, "{name}");
        // About 200 pt more bring back what describes the access point.
        let wide: Vec<Column> = layout(&s, crate::settings::TABLE_DEFAULT + 200.0 - PANEL_EXTRA)
            .iter()
            .map(|c| c.0)
            .collect();
        for c in [Column::Bssid, Column::Vendor, Column::Generation] {
            assert!(wide.contains(&c), "{c:?} {wide:?}");
        }
    }
}
