//! The signal history panel: the app side of the history contract
//! (`crate::history_view`). A resizable bottom panel with a header (title,
//! window choice, close) over the graph of the connected access point and
//! the pinned ones; hovering a line highlights the access point in the
//! ring and the table, a click selects it.

use airring_core::Mac;
use eframe::egui::{self, Align, Color32, Frame, Layout, RichText, Ui};

use super::App;
use crate::actions::Action;
use crate::colors;
use crate::history_view::{self, HistoryInput, Series};
use crate::settings::{self, ColorMode, HISTORY_MIN};
use crate::theme::{self, Pal, icon};
use crate::widgets;

impl App {
    /// The graph's lines: the connected access point first, then the
    /// pins, each in a distinct color (its network's color when the color
    /// mode is Network and no earlier line has it).
    pub(super) fn history_series(&self, dark: bool) -> Vec<Series> {
        let mut macs: Vec<(Mac, bool)> = Vec::new();
        if let Some(c) = self.view.connected_bssid() {
            macs.push((c, true));
        }
        for m in self.settings.pinned_macs() {
            if !macs.iter().any(|(x, _)| *x == m) {
                macs.push((m, false));
            }
        }
        let by_network = self.settings.color_mode == ColorMode::Ssid;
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
                name = format!("{name} ({})", self.tr().s.history_connected);
            }
            // In the Network color mode a line takes its network's color
            // (as on the ring and in the table) unless an earlier line has
            // it; otherwise, and in the other modes, the next distinct hue.
            let own = entry
                .filter(|b| by_network && !b.hidden)
                .map(|b| colors::ssid_color(&b.ssid, false, dark))
                .filter(|c| !used.contains(c));
            let color = own.unwrap_or_else(|| {
                loop {
                    let c = colors::palette_color((next_hue * 5) % colors::SSID_HUES, dark);
                    next_hue += 1;
                    if !used.contains(&c) || next_hue > colors::SSID_HUES {
                        break c;
                    }
                }
            });
            used.push(color);
            out.push(Series {
                bssid: m,
                name,
                color,
                connected,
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
        let resp = egui::Panel::bottom("history")
            .frame(Frame::new().inner_margin(egui::Margin {
                left: 10,
                right: 8,
                top: 4,
                bottom: 4,
            }))
            .resizable(true)
            .default_size(settings.history_height)
            .size_range(settings::HISTORY_HEIGHT)
            .show(ui, |ui| {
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
                        let labels: Vec<String> =
                            HISTORY_MIN.iter().map(|&m| tr.minutes(m)).collect();
                        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                        let mut i = HISTORY_MIN
                            .iter()
                            .position(|&m| m == settings.history_min)
                            .unwrap_or(1);
                        if widgets::segmented(ui, "history-window", &refs, &mut i, s.history_window)
                        {
                            settings.history_min = HISTORY_MIN[i];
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
                    pal,
                    tr,
                };
                let out = history_view::show(ui, &inp);
                (out, probes)
            });
        settings.history_height = resp.response.rect.height().round();
        self.settings = settings;
        let (out, probes) = resp.inner;
        self.probes.extend(probes);
        self.history_hover = out.hovered;
        if let Some(m) = out.clicked {
            self.actions.push(Action::Select(Some(m)));
        }
        if out.rect.is_positive() {
            self.probes.push(("history", out.rect));
        }
    }
}
