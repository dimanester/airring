//! The signal history graph (bottom panel): dBm over the history window
//! for the connected access point and the pinned ones (SPEC.md §1.4).
//!
//! **M2 placeholder behind the history contract** (see the crate README):
//! [`HistoryInput`] in, [`HistoryOutput`] out, [`show`] draws into the
//! remaining space. One polyline per series over a −95…−30 dBm axis with
//! grid lines every 10 dB and a time axis ending at "now" (the latest
//! snapshot); gaps of more than three scan intervals break the line. The
//! legend under the plot names every series with its last level; hovering
//! a line or a legend entry reports its BSSID, a click selects it.

use airring_core::Mac;
use airring_core::history::History;
use eframe::egui::{
    Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use crate::i18n::Tr;
use crate::theme::{self, Pal};

/// Weakest level on the axis, dBm.
const DBM_MIN: f32 = -95.0;
/// Strongest level on the axis, dBm.
const DBM_MAX: f32 = -30.0;

/// One line of the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub bssid: Mac,
    /// Name for the legend (label, SSID or "‹hidden›").
    pub name: String,
    pub color: Color32,
    /// The connected access point (drawn thicker, listed first).
    pub connected: bool,
}

/// What the app gives the graph every frame.
pub struct HistoryInput<'a> {
    pub history: &'a History,
    /// The lines (connected first, then the pins).
    pub series: &'a [Series],
    /// Engine time of the latest snapshot, ms (the right edge).
    pub now_ms: u64,
    /// Width of the time axis, ms.
    pub window_ms: u64,
    /// Samples further apart than this break the line, ms.
    pub gap_ms: u64,
    pub selected: Option<Mac>,
    /// Hovered elsewhere (ring or table).
    pub hovered: Option<Mac>,
    pub pal: &'a Pal,
    pub tr: Tr,
}

/// What the graph reports back.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryOutput {
    pub rect: Rect,
    pub hovered: Option<Mac>,
    pub clicked: Option<Mac>,
}

/// The y of a level in `plot`.
fn y_of(plot: Rect, dbm: f32) -> f32 {
    let f = ((dbm - DBM_MIN) / (DBM_MAX - DBM_MIN)).clamp(0.0, 1.0);
    plot.bottom() - f * plot.height()
}

/// The polylines of one series (split at gaps), in screen points.
pub fn polylines(inp: &HistoryInput<'_>, plot: Rect, bssid: Mac) -> Vec<Vec<Pos2>> {
    let from = inp.now_ms.saturating_sub(inp.window_ms);
    let span = inp.window_ms.max(1) as f32;
    let mut out: Vec<Vec<Pos2>> = Vec::new();
    let mut last_t: Option<u64> = None;
    for s in inp.history.window(bssid, from) {
        if s.t_ms > inp.now_ms {
            continue;
        }
        let x = plot.right() - (inp.now_ms - s.t_ms) as f32 / span * plot.width();
        let p = pos2(x, y_of(plot, s.rssi_dbm as f32));
        match last_t {
            Some(t) if s.t_ms.saturating_sub(t) <= inp.gap_ms => {
                if let Some(line) = out.last_mut() {
                    line.push(p);
                }
            }
            _ => out.push(vec![p]),
        }
        last_t = Some(s.t_ms);
    }
    out
}

/// Distance from a point to a segment.
fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Draws the graph into the remaining space of `ui`.
pub fn show(ui: &mut Ui, inp: &HistoryInput<'_>) -> HistoryOutput {
    let pal = inp.pal;
    let tr = inp.tr;
    let s = tr.s;
    let mut out = HistoryOutput {
        rect: Rect::NOTHING,
        hovered: None,
        clicked: None,
    };
    let legend_h = 22.0;
    let rect = ui.available_rect_before_wrap();
    out.rect = rect;
    let resp = ui.allocate_rect(rect, Sense::click());
    let painter = ui.painter_at(rect);
    let plot = Rect::from_min_max(
        rect.min + vec2(44.0, 8.0),
        rect.max - vec2(14.0, 20.0 + legend_h),
    );
    if plot.width() < 40.0 || plot.height() < 30.0 {
        return out;
    }
    // Grid and axes.
    let mut db = -90.0;
    while db <= -30.0 {
        let y = y_of(plot, db);
        painter.line_segment(
            [pos2(plot.left(), y), pos2(plot.right(), y)],
            Stroke::new(1.0, pal.divider),
        );
        painter.text(
            pos2(plot.left() - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{}", db as i32),
            FontId::proportional(10.5),
            pal.text_faint,
        );
        db += 10.0;
    }
    let minutes = (inp.window_ms / 60_000).max(1);
    let step = match minutes {
        0..=1 => 15_000,
        2..=5 => 60_000,
        6..=15 => 180_000,
        _ => 300_000,
    };
    let mut t = 0u64;
    while t <= inp.window_ms {
        let x = plot.right() - t as f32 / inp.window_ms.max(1) as f32 * plot.width();
        painter.line_segment(
            [pos2(x, plot.top()), pos2(x, plot.bottom())],
            Stroke::new(1.0, pal.divider.gamma_multiply(0.6)),
        );
        painter.text(
            pos2(x, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            if t == 0 {
                "0".to_string()
            } else {
                format!("−{}", tr.ago_short((t / 1000) as i64))
            },
            FontId::proportional(10.5),
            pal.text_faint,
        );
        t += step;
    }
    painter.text(
        plot.left_top() + vec2(4.0, 2.0),
        Align2::LEFT_TOP,
        // The unit as `Tr::dbm` writes it ("dBm" / "дБм").
        tr.dbm(0)
            .rsplit([' ', '\u{a0}', '\u{202f}'])
            .next()
            .unwrap_or("dBm")
            .to_string(),
        FontId::proportional(10.5),
        pal.text_faint,
    );

    if inp.series.is_empty() {
        painter.text(
            plot.center(),
            Align2::CENTER_CENTER,
            s.history_empty,
            FontId::proportional(13.0),
            pal.text_dim,
        );
        return out;
    }

    // Lines; the hovered or selected one on top and thicker.
    let lines: Vec<(usize, Vec<Vec<Pos2>>)> = inp
        .series
        .iter()
        .enumerate()
        .map(|(i, se)| (i, polylines(inp, plot, se.bssid)))
        .collect();
    let pointer = resp.hover_pos().filter(|p| plot.expand(4.0).contains(*p));
    let near = pointer.and_then(|p| {
        lines
            .iter()
            .flat_map(|(i, ls)| {
                ls.iter().flat_map(move |l| {
                    let d = if l.len() == 1 {
                        p.distance(l[0])
                    } else {
                        l.windows(2)
                            .map(|w| seg_dist(p, w[0], w[1]))
                            .fold(f32::INFINITY, f32::min)
                    };
                    std::iter::once((*i, d))
                })
            })
            .filter(|&(_, d)| d <= 6.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| inp.series[i].bssid)
    });
    let focus = near.or(inp.hovered).or(inp.selected);
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by_key(|&i| (focus == Some(inp.series[i].bssid), inp.series[i].connected));
    for i in order {
        let se = &inp.series[i];
        let on = focus == Some(se.bssid);
        let w = if on {
            2.6
        } else if se.connected {
            2.0
        } else {
            1.4
        };
        let color = if focus.is_some() && !on {
            se.color.gamma_multiply(0.45)
        } else {
            se.color
        };
        for l in &lines[i].1 {
            if l.len() == 1 {
                painter.circle_filled(l[0], w, color);
            } else {
                painter.add(Shape::line(l.clone(), Stroke::new(w, color)));
            }
        }
    }

    // Legend.
    let mut x = rect.left() + 44.0;
    let y = rect.bottom() - legend_h * 0.5 - 2.0;
    for se in inp.series {
        let last = inp.history.last(se.bssid).map(|v| tr.dbm(v.rssi_dbm));
        let text = match &last {
            Some(l) => format!("{} {l}", se.name),
            None => se.name.clone(),
        };
        let font = if se.connected {
            theme::semibold(12.0)
        } else {
            FontId::proportional(12.0)
        };
        let g = painter.layout_no_wrap(text, font, pal.text);
        let item = Rect::from_min_size(pos2(x, y - 9.0), vec2(g.size().x + 22.0, 18.0));
        if item.right() > rect.right() {
            break;
        }
        painter.line_segment(
            [pos2(x + 2.0, y), pos2(x + 14.0, y)],
            Stroke::new(if se.connected { 2.6 } else { 2.0 }, se.color),
        );
        painter.galley(pos2(x + 18.0, y - g.size().y * 0.5), g, pal.text);
        crate::harness::probe(ui.ctx(), &format!("history:{}", se.bssid), item);
        if pointer.is_none()
            && let Some(p) = resp.hover_pos()
            && item.contains(p)
        {
            out.hovered = Some(se.bssid);
        }
        x = item.right() + 14.0;
    }
    if near.is_some() {
        out.hovered = near;
    }
    if let Some(m) = out.hovered
        && let Some(se) = inp.series.iter().find(|x| x.bssid == m)
    {
        let tip = match inp.history.last(m) {
            Some(v) => format!("{} · {}", se.name, tr.dbm(v.rssi_dbm)),
            None => se.name.clone(),
        };
        resp.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(tip).size(12.5));
        });
    }
    if resp.clicked() {
        out.clicked = out.hovered;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_break_at_gaps_and_follow_the_window() {
        let m: Mac = "02:00:00:00:00:01".parse().unwrap();
        let mut h = History::new();
        for (t, v) in [
            (1_000, -50),
            (3_000, -55),
            (5_000, -60),
            (20_000, -70),
            (22_000, -71),
        ] {
            h.push(m, t, v);
        }
        let pal = theme::pal(false);
        let series = [Series {
            bssid: m,
            name: "a".into(),
            color: Color32::RED,
            connected: true,
        }];
        let inp = HistoryInput {
            history: &h,
            series: &series,
            now_ms: 22_000,
            window_ms: 20_000,
            gap_ms: 6_000,
            selected: None,
            hovered: None,
            pal: &pal,
            tr: Tr::new(airring_core::Lang::En),
        };
        let plot = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 65.0));
        let lines = polylines(&inp, plot, m);
        // The sample at 1 s lies before the window (from 2 s).
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 2);
        assert_eq!(lines[1].len(), 2);
        // The newest sample sits at the right edge; −30 dBm is the top.
        assert_eq!(lines[1][1].x, 200.0);
        assert_eq!(y_of(plot, -30.0), 0.0);
        assert_eq!(y_of(plot, -95.0), 65.0);
        assert!(seg_dist(pos2(1.0, 1.0), pos2(0.0, 0.0), pos2(2.0, 0.0)) - 1.0 < 1e-6);
    }
}
