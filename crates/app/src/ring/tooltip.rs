//! The ring's tooltip: a custom `Area` next to the pointer, placed toward
//! the side of the window with more room (RingScan's pattern), with every
//! field of the access point under it.

use airring_core::bss::Bss;
use eframe::egui::{self, Align2, Color32, Frame, Id, Pos2, RichText, Stroke, Ui, vec2};

use crate::theme::{self, Pal};

use super::RingInput;

/// The rows of the tooltip's grid (name, value), in order; tests read
/// them.
pub fn rows(b: &Bss, inp: &RingInput<'_>) -> Vec<(&'static str, String)> {
    let tr = inp.tr;
    let s = tr.s;
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let who = match b.vendor {
        Some(v) => Some(v),
        None if b.local_admin => Some(s.tip_randomized),
        None => None,
    };
    out.push((
        "BSSID",
        match who {
            Some(w) => format!("{} · {w}", b.bssid),
            None => b.bssid.to_string(),
        },
    ));
    out.push((
        s.card_channel,
        format!(
            "{} · {} · {}",
            tr.band(b.band),
            b.channel,
            tr.width(b.width, b.width_known)
        ),
    ));
    out.push((s.tip_center, tr.mhz(b.center_mhz)));
    out.push((
        s.card_signal,
        format!(
            "{} · {} {}",
            tr.dbm(b.rssi_dbm),
            s.tip_quality.to_lowercase(),
            tr.pct(b.link_quality)
        ),
    ));
    out.push((s.card_security, tr.security_long(b.security)));
    out.push((s.card_standard, tr.generation(b.generation).to_string()));
    if let Some(n) = b.max_streams {
        out.push((s.tip_streams, n.to_string()));
    }
    if let Some(l) = b.bss_load {
        out.push((
            s.tip_load,
            format!(
                "{} · {} {}",
                tr.pct(airring_core::advice::utilization_pct(l.utilization)),
                s.tip_stations.to_lowercase(),
                l.stations
            ),
        ));
    }
    if let Some([a, c]) = b.country {
        let code: String = [a, c]
            .iter()
            .map(|&x| {
                if x.is_ascii_alphanumeric() {
                    x as char
                } else {
                    '?'
                }
            })
            .collect();
        out.push((s.tip_country, code));
    }
    if let Some(w) = b.wps_name.as_deref().or(b.wps_manufacturer.as_deref()) {
        out.push((s.tip_wps, w.to_string()));
    }
    let heard = (inp.age)(b);
    out.push((s.tip_seen, ago(inp, heard)));
    let first = heard + (b.last_seen_ms.saturating_sub(b.first_seen_ms) / 1000) as i64;
    if first - heard >= 5 {
        out.push((s.tip_first_seen, ago(inp, first)));
    }
    out
}

/// "now" / "12 s ago".
fn ago(inp: &RingInput<'_>, secs: i64) -> String {
    let short = inp.tr.ago_short(secs);
    if secs < 5 {
        short
    } else {
        format!("{short} {}", inp.tr.s.tip_ago)
    }
}

/// Shows the tooltip of `b` near `pos`.
pub fn show(ctx: &egui::Context, pos: Pos2, b: &Bss, inp: &RingInput<'_>, color: Color32) {
    let pal = inp.pal;
    let screen = ctx.content_rect();
    let right = pos.x > screen.center().x + screen.width() * 0.05;
    let below = pos.y < screen.center().y + screen.height() * 0.2;
    let (pivot, offset) = match (right, below) {
        (false, true) => (Align2::LEFT_TOP, vec2(18.0, 20.0)),
        (true, true) => (Align2::RIGHT_TOP, vec2(-14.0, 20.0)),
        (false, false) => (Align2::LEFT_BOTTOM, vec2(18.0, -12.0)),
        (true, false) => (Align2::RIGHT_BOTTOM, vec2(-14.0, -12.0)),
    };
    egui::Area::new(Id::unique("ring-tooltip"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos + offset)
        .pivot(pivot)
        .interactable(false)
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(pal.card)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: pal.shadow,
                })
                .show(ui, |ui| body(ui, b, inp, color));
        });
}

fn body(ui: &mut Ui, b: &Bss, inp: &RingInput<'_>, color: Color32) {
    let pal: &Pal = inp.pal;
    let s = inp.tr.s;
    ui.set_max_width(360.0);
    ui.spacing_mut().item_spacing.y = 3.0;
    let connected = inp.view.is_connected(b);
    let pinned = (inp.pinned)(b.bssid);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 18.0), egui::Sense::hover());
        ui.painter().rect_filled(
            egui::Rect::from_center_size(r.center(), vec2(10.0, 10.0)),
            2.5,
            color,
        );
        let (name, name_color) = match b
            .ssid_display
            .as_deref()
            .filter(|n| !b.hidden && !n.is_empty())
        {
            Some(n) => (n, pal.text),
            None => (s.hidden_ssid, pal.text_dim),
        };
        ui.label(
            RichText::new(name)
                .font(theme::semibold(14.5))
                .color(name_color),
        );
        if connected {
            ui.label(
                RichText::new(theme::icon::WIFI)
                    .font(theme::icon_font(13.0))
                    .color(pal.accent),
            );
        }
        if pinned {
            ui.label(
                RichText::new(theme::icon::PIN)
                    .font(theme::icon_font(12.0))
                    .color(pal.text_dim),
            );
        }
    });
    if let Some(l) = (inp.label)(b.bssid) {
        ui.label(RichText::new(l).size(12.5).color(pal.accent));
    }
    ui.add_space(2.0);
    egui::Grid::new("ring-tip-grid")
        .num_columns(2)
        .spacing(vec2(12.0, 3.0))
        .min_row_height(16.0)
        .show(ui, |ui| {
            for (k, v) in rows(b, inp) {
                ui.label(RichText::new(k).size(12.0).color(pal.text_faint));
                ui.label(RichText::new(v).size(12.5).color(pal.text_dim));
                ui.end_row();
            }
        });
    let mut notes: Vec<&str> = Vec::new();
    if connected {
        notes.push(s.connected_tip);
    }
    if pinned {
        notes.push(s.pinned_tip);
    }
    if b.stale {
        notes.push(s.tip_stale);
    }
    if !notes.is_empty() {
        ui.add_space(2.0);
        for n in notes {
            ui.label(RichText::new(n).size(12.0).color(pal.text_faint));
        }
    }
}
