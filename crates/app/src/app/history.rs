//! The signal history panel: the app side of the history contract
//! (`crate::history_view`). A resizable bottom panel with a header (title,
//! the walk-mode toggle, the window choice, close) over the graph of the
//! connected access point, the pinned ones and the selected one; hovering
//! a line highlights the access point in the ring and the table, a click
//! selects it, the legend pins and unpins.

use airring_core::Mac;
use eframe::egui::{self, Align, Color32, Frame, Layout, RichText, Sense, Stroke, Ui, vec2};

use super::App;
use crate::actions::Action;
use crate::ap_table;
use crate::colors;
use crate::history_view::{self, HistoryInput, Series};
use crate::settings::{self, HISTORY_MIN};
use crate::theme::{self, Pal, icon};
use crate::widgets;

impl App {
    /// The graph's lines: the connected access point first, then the
    /// pins, then the selected one, each in its ring and table color (a
    /// later line with the same color gets a lighter or darker shade of
    /// it, so lines stay apart).
    pub(super) fn history_series(&self, dark: bool) -> Vec<Series> {
        let tr = self.tr();
        let mut macs: Vec<(Mac, bool)> = Vec::new();
        if let Some(c) = self.view.connected_bssid() {
            macs.push((c, true));
        }
        for m in self.settings.pinned_macs() {
            if !macs.iter().any(|(x, _)| *x == m) {
                macs.push((m, false));
            }
        }
        if let Some(m) = self.selected
            && !macs.iter().any(|(x, _)| *x == m)
        {
            macs.push((m, false));
        }
        let mut used: Vec<Color32> = Vec::new();
        let mut next_hue = 0usize;
        let mut out = Vec::new();
        for (m, connected) in macs {
            if self.view.history.last(m).is_none() {
                continue;
            }
            let entry = self.view.find(m);
            let mut name = match entry {
                Some(b) => self.ap_name(b),
                None => self
                    .settings
                    .label(m)
                    .map_or_else(|| m.to_string(), str::to_string),
            };
            if connected {
                name = format!("{name} ({})", tr.s.history_connected);
            }
            let base = entry.map(|b| ap_table::swatch(b, self.settings.color_mode, dark));
            let color = match base {
                Some(c) => distinct_shade(c, &used, dark),
                None => loop {
                    let c = colors::palette_color((next_hue * 5) % colors::SSID_HUES, dark);
                    next_hue += 1;
                    if !used.contains(&c) || next_hue > colors::SSID_HUES {
                        break c;
                    }
                },
            };
            used.push(color);
            let detail = entry.map_or_else(String::new, |b| {
                format!(
                    "{} · {} · {}",
                    tr.band(b.band),
                    b.channel,
                    tr.width(b.width, b.width_known)
                )
            });
            out.push(Series {
                bssid: m,
                name,
                detail,
                color,
                connected,
                pinned: self.settings.is_pinned(m),
            });
        }
        out
    }

    pub(super) fn history_ui(&mut self, ui: &mut Ui, pal: &Pal) {
        let tr = self.tr();
        let s = tr.s;
        let series = self.history_series(pal.dark);
        let now_ms = self.view.snapshot().map_or(0, |s| s.at_ms);
        let interval_ms = u64::from(self.settings.interval_s) * 1000;
        let mut settings = std::mem::take(&mut self.settings);
        let hovered = self.ring_hover.or(self.table.hovered);
        let pins_full = settings.pinned.len() >= settings::MAX_PINS;
        // The ring keeps RING_MIN above the graph: in a low window the
        // graph yields (down to its minimum) and the preference stays.
        let (min_h, max_h) = super::yielding_range(
            settings::HISTORY_HEIGHT,
            *settings::HISTORY_HEIGHT.start(),
            ui.available_height() - super::RING_MIN,
        );
        let mut panel = egui::Panel::bottom("history")
            .frame(Frame::new().inner_margin(egui::Margin {
                left: 10,
                right: 8,
                top: 4,
                bottom: 4,
            }))
            .resizable(true)
            .default_size(settings.history_height)
            .size_range(min_h..=max_h);
        if let Some(h) = super::restore_width(settings.history_height, self.panel_h, max_h) {
            panel = panel.exact_size(h);
        }
        let resp = panel.show(ui, |ui| {
            let mut probes: Vec<(&'static str, egui::Rect)> = Vec::new();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icon::CHART)
                        .font(theme::icon_font(13.0))
                        .color(pal.text_dim),
                );
                ui.label(RichText::new(s.history).font(theme::semibold(13.5)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = widgets::icon_button(ui, icon::CANCEL, s.toggle_history_tip, true);
                    probes.push(("history-close", r.rect));
                    if r.clicked() {
                        settings.history_panel = false;
                    }
                    let labels: Vec<String> = HISTORY_MIN.iter().map(|&m| tr.minutes(m)).collect();
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    let mut i = HISTORY_MIN
                        .iter()
                        .position(|&m| m == settings.history_min)
                        .unwrap_or(1);
                    if widgets::segmented(ui, "history-window", &refs, &mut i, s.history_window) {
                        settings.history_min = HISTORY_MIN[i];
                    }
                    ui.add_space(4.0);
                    let r = walk_toggle(ui, pal, s.history_walk, settings.history_walk)
                        .on_hover_text(s.history_walk_tip);
                    probes.push(("history-walk", r.rect));
                    if r.clicked() {
                        settings.history_walk = !settings.history_walk;
                    }
                });
            });
            let inp = HistoryInput {
                history: &self.view.history,
                series: &series,
                now_ms,
                window_ms: settings.history_ms(),
                // Three missed rounds break the line.
                gap_ms: interval_ms * 3 + 2_000,
                selected: self.selected,
                hovered,
                walk: settings.history_walk,
                pins_full,
                pal,
                tr,
            };
            let out = history_view::show(ui, &inp);
            (out, probes)
        });
        let shown = resp.response.rect.height().round();
        super::remember_width(&mut settings.history_height, shown, max_h);
        self.panel_h = shown;
        self.settings = settings;
        let (out, probes) = resp.inner;
        self.probes.extend(probes);
        self.history_hover = out.hovered;
        if let Some(m) = out.clicked {
            self.actions.push(Action::Select(Some(m)));
        }
        if let Some(m) = out.unpin {
            self.actions.push(Action::Pin(m, false));
        }
        if let Some(m) = out.pin {
            self.actions.push(Action::Pin(m, true));
        }
        if out.rect.is_positive() {
            self.probes.push(("history", out.rect));
        }
    }
}

/// `base`, or a lighter / darker shade of it when an earlier line already
/// has that color.
fn distinct_shade(base: Color32, used: &[Color32], dark: bool) -> Color32 {
    let toward = |t: f32| {
        if t >= 0.0 {
            colors::mix(base, Color32::WHITE, t)
        } else {
            colors::mix(base, Color32::BLACK, -t)
        }
    };
    // Dark backgrounds take lighter shades first, light ones darker.
    let order: [f32; 5] = if dark {
        [0.0, 0.35, -0.3, 0.6, -0.5]
    } else {
        [0.0, -0.3, 0.35, -0.5, 0.55]
    };
    order
        .iter()
        .map(|&t| toward(t))
        .find(|c| !used.contains(c))
        .unwrap_or(base)
}

/// The walk-mode toggle of the header: a pill with the Wi-Fi glyph,
/// filled in the accent color while on.
fn walk_toggle(ui: &mut Ui, pal: &Pal, label: &str, on: bool) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let fg = if on { pal.on_accent } else { pal.text };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let size = vec2(g.size().x + 40.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = match (on, resp.hovered()) {
        (true, false) => pal.accent,
        (true, true) => pal.accent_hover,
        (false, true) => pal.card_hover,
        (false, false) => pal.card,
    };
    let stroke = if on {
        Stroke::NONE
    } else {
        Stroke::new(1.0, pal.border)
    };
    ui.painter()
        .rect(rect, 6.0, fill, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.left_center() + vec2(16.0, 0.0),
        egui::Align2::CENTER_CENTER,
        icon::WIFI,
        theme::icon_font(13.0),
        fg,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 30.0, rect.center().y - g.size().y * 0.5),
        g,
        fg,
    );
    resp
}
