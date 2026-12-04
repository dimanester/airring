//! The signal history graph (bottom panel): dBm over the history window
//! for the connected access point, the pinned ones and the selected one
//! (SPEC.md §1.4). A custom painter, no plot crate.
//!
//! Behind the history contract (see the crate README): [`HistoryInput`]
//! in, [`HistoryOutput`] out, [`show`] draws into the remaining space.
//!
//! * **Axes.** A fixed −95…−30 dBm scale (a walk around the flat compares
//!   readings, so the scale never jumps) with a grid every 10 dB, and a
//!   time axis that ends at the latest snapshot ("now"), labeled in
//!   relative time ("−2 min").
//! * **Quality bands.** Very faint tints behind the lines: good (≥ −60
//!   dBm), fair (−60…−70, untinted), weak (−70…−75) and poor (< −75), in
//!   the table's signal colors, named in a gutter right of the plot, so
//!   no line ever crosses a word (a narrow graph leaves the words out).
//! * **Lines.** One per series in the color the app gives (the ring's and
//!   the table's); samples further apart than `gap_ms` (stale or missing
//!   scans) break the line, a lone sample is a dot. The focused line (the
//!   hovered one, else the selected one) is bold with a soft fill under
//!   it and the others fade; the others are thinner.
//! * **Hover.** A crosshair follows the pointer with a value bubble per
//!   line that has a sample there (bubbles stack without overlapping) and
//!   the time under the axis. A line within 6 pt counts as hovered: the
//!   ring and the table highlight it, a click selects it.
//! * **Legend chips** under the plot: color, name, current value; a click
//!   selects, ✕ unpins a pinned line, the pin icon pins the selected one.
//! * **Walk mode** (`walk`): a big readout on the left of the selected
//!   (else connected, else first) line's latest level with its quality
//!   word, min / average / max over the window, for walking around with a
//!   laptop.
//! * **Empty states**: waiting for the first scan, nothing pinned, nothing
//!   heard in the window.
//!
//! **Repaints.** The graph draws only on frames the app draws anyway: the
//! right edge is the latest snapshot, not the wall clock, so a resting
//! window needs no timer (CPU at rest stays ~0). When a snapshot moves the
//! edge, the time axis slides to it over [`SLIDE_S`] (ease-out; frames
//! are requested only while it moves), which reads as smooth scrolling.
//! While paused nothing moves: the graph shows what was heard.

use airring_core::Mac;
use airring_core::history::{History, Sample};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    pos2, vec2,
};

use crate::colors;
use crate::i18n::Tr;
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// Weakest level on the axis, dBm.
pub const DBM_MIN: f32 = -95.0;
/// Strongest level on the axis, dBm.
pub const DBM_MAX: f32 = -30.0;
/// How long the time axis takes to slide to a new snapshot, seconds.
pub const SLIDE_S: f64 = 0.45;
/// A line this close to the pointer (points) counts as hovered.
const HOVER_DIST: f32 = 6.0;
/// Height of the legend row.
const LEGEND_H: f32 = 28.0;

/// One line of the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub bssid: Mac,
    /// Name for the legend (label, SSID or "‹hidden›").
    pub name: String,
    /// "5 GHz · 44 · 80 MHz" (the walk readout), empty when unknown.
    pub detail: String,
    pub color: Color32,
    /// The connected access point (listed first).
    pub connected: bool,
    /// Pinned (the legend offers ✕); otherwise the legend offers a pin.
    pub pinned: bool,
}

/// What the app gives the graph every frame.
pub struct HistoryInput<'a> {
    pub history: &'a History,
    /// The lines (connected first, then the pins, then the selected one).
    pub series: &'a [Series],
    /// Engine time of the latest snapshot, ms (the right edge); 0 = none
    /// yet.
    pub now_ms: u64,
    /// Width of the time axis, ms.
    pub window_ms: u64,
    /// Samples further apart than this break the line, ms.
    pub gap_ms: u64,
    pub selected: Option<Mac>,
    /// Hovered elsewhere (ring or table).
    pub hovered: Option<Mac>,
    /// Walk mode: the big readout.
    pub walk: bool,
    /// Pins are full (no pin button on the selected one).
    pub pins_full: bool,
    pub pal: &'a Pal,
    pub tr: Tr,
}

/// What the graph reports back.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryOutput {
    pub rect: Rect,
    /// A line or a legend chip under the pointer.
    pub hovered: Option<Mac>,
    /// A line or a legend chip was clicked (the app selects it).
    pub clicked: Option<Mac>,
    /// The ✕ of a legend chip was clicked.
    pub unpin: Option<Mac>,
    /// The pin of a legend chip was clicked.
    pub pin: Option<Mac>,
}

/// Signal quality words (walk readout, bands).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Excellent,
    Good,
    Fair,
    Weak,
    Poor,
}

/// The quality of a level: excellent ≥ −50, good ≥ −60, fair ≥ −70, weak
/// ≥ −75, poor below.
pub fn quality(dbm: i32) -> Quality {
    match dbm {
        d if d >= -50 => Quality::Excellent,
        d if d >= -60 => Quality::Good,
        d if d >= -70 => Quality::Fair,
        d if d >= -75 => Quality::Weak,
        _ => Quality::Poor,
    }
}

/// The word of a quality.
pub fn quality_word(tr: Tr, q: Quality) -> &'static str {
    let s = tr.s;
    match q {
        Quality::Excellent => s.quality_excellent,
        Quality::Good => s.quality_good,
        Quality::Fair => s.quality_fair,
        Quality::Weak => s.quality_weak,
        Quality::Poor => s.quality_poor,
    }
}

/// Maps engine time to x: the window ends at `edge_ms` on `right`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeMap {
    /// Engine time at the right edge, ms (fractional while sliding).
    pub edge_ms: f64,
    /// Width of the window, ms.
    pub window_ms: f64,
    pub left: f32,
    pub right: f32,
}

impl TimeMap {
    /// The x of a time (left of `left` for older ones).
    pub fn x(&self, t_ms: f64) -> f32 {
        let f = (self.edge_ms - t_ms) / self.window_ms.max(1.0);
        self.right - (f as f32) * (self.right - self.left)
    }

    /// The time at an x.
    pub fn t(&self, x: f32) -> f64 {
        let f = f64::from((self.right - x) / (self.right - self.left).max(1.0));
        self.edge_ms - f * self.window_ms
    }

    /// The oldest time in the window.
    pub fn oldest_ms(&self) -> f64 {
        self.edge_ms - self.window_ms
    }
}

/// The y of a level in `plot`.
pub fn y_of(plot: Rect, dbm: f32) -> f32 {
    let f = ((dbm - DBM_MIN) / (DBM_MAX - DBM_MIN)).clamp(0.0, 1.0);
    plot.bottom() - f * plot.height()
}

/// The runs of samples to draw for a window `[from_ms, to_ms]`: samples
/// further apart than `gap_ms` start a new run; the last sample before the
/// window starts the first run when it is within the gap (so the line
/// enters from the left edge). Samples after `to_ms` are left out.
pub fn runs(samples: &[Sample], from_ms: f64, to_ms: f64, gap_ms: u64) -> Vec<Vec<Sample>> {
    let start = samples.partition_point(|s| (s.t_ms as f64) < from_ms);
    let first = start.saturating_sub(1);
    let mut out: Vec<Vec<Sample>> = Vec::new();
    let mut last: Option<u64> = None;
    for (i, s) in samples.iter().enumerate().skip(first) {
        if (s.t_ms as f64) > to_ms {
            break;
        }
        let joined = last.is_some_and(|t| s.t_ms.saturating_sub(t) <= gap_ms);
        if i < start {
            // Before the window: only as the entry point of the next one.
            last = Some(s.t_ms);
            out.push(vec![*s]);
            continue;
        }
        match out.last_mut() {
            Some(run) if joined => run.push(*s),
            _ => out.push(vec![*s]),
        }
        last = Some(s.t_ms);
    }
    // A lone sample before the window that nothing joined is not drawn.
    if let Some(r) = out.first()
        && r.len() == 1
        && start > 0
        && (r[0].t_ms as f64) < from_ms
    {
        out.remove(0);
    }
    out
}

/// The sample nearest to `t_ms` when it is within half the gap (a hover
/// over a break finds nothing).
pub fn value_at(samples: &[Sample], t_ms: f64, gap_ms: u64) -> Option<Sample> {
    let i = samples.partition_point(|s| (s.t_ms as f64) < t_ms);
    let before = i.checked_sub(1).and_then(|k| samples.get(k));
    let after = samples.get(i);
    let best = match (before, after) {
        (Some(a), Some(b)) => {
            if t_ms - a.t_ms as f64 <= b.t_ms as f64 - t_ms {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    ((best.t_ms as f64 - t_ms).abs() <= gap_ms as f64 / 2.0).then_some(*best)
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

/// Bubble positions: the wanted centers `ys` pushed apart to at least
/// `gap` within `[lo, hi]`, order kept (sorted input).
pub fn spread(ys: &[f32], gap: f32, lo: f32, hi: f32) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::with_capacity(ys.len());
    for &y in ys {
        let y = match out.last() {
            Some(&p) => y.max(p + gap),
            None => y.max(lo),
        };
        out.push(y);
    }
    // Overflow at the bottom: shift up from the end.
    let mut limit = hi;
    for y in out.iter_mut().rev() {
        if *y > limit {
            *y = limit;
        }
        limit = *y - gap;
    }
    out
}

/// The right edge of the window this frame: the latest snapshot, reached
/// by an ease-out slide over [`SLIDE_S`] from where the edge was.
fn edge_ms(ui: &Ui, now_ms: u64, window_ms: u64) -> f64 {
    #[derive(Clone, Copy, Default)]
    struct Slide {
        from: f64,
        to: f64,
        start: f64,
    }
    let id = Id::unique("history-edge");
    let time = ui.input(|i| i.time);
    let target = now_ms as f64;
    let stored: Option<Slide> = ui.data(|d| d.get_temp(id));
    let mut slide = stored.unwrap_or(Slide {
        from: target,
        to: target,
        start: time,
    });
    if stored.is_none() {
        ui.data_mut(|d| d.insert_temp(id, slide));
    }
    let current = |s: &Slide| {
        let p = ((time - s.start) / SLIDE_S).clamp(0.0, 1.0);
        let e = 1.0 - (1.0 - p).powi(3);
        s.from + (s.to - s.from) * e
    };
    if slide.to != target {
        let at = current(&slide);
        // A jump back or of more than the window is not animated.
        let jump = target < at || target - at > window_ms as f64;
        slide = Slide {
            from: if jump { target } else { at },
            to: target,
            start: time,
        };
        ui.data_mut(|d| d.insert_temp(id, slide));
    }
    let v = current(&slide);
    if v != slide.to {
        ui.ctx().request_repaint();
    }
    v
}

/// Draws the graph into the remaining space of `ui`.
pub fn show(ui: &mut Ui, inp: &HistoryInput<'_>) -> HistoryOutput {
    let pal = inp.pal;
    let rect = ui.available_rect_before_wrap();
    let mut out = HistoryOutput {
        rect,
        hovered: None,
        clicked: None,
        unpin: None,
        pin: None,
    };
    let resp = ui.allocate_rect(rect, Sense::click());
    if rect.width() < 60.0 || rect.height() < 40.0 {
        return out;
    }
    let painter = ui.painter_at(rect);
    // Walk readout on the left.
    let mut graph = rect;
    if inp.walk {
        let w = (rect.width() * 0.34)
            .clamp(190.0, 320.0)
            .min(rect.width() * 0.6);
        let block = Rect::from_min_size(rect.min, vec2(w, rect.height()));
        walk_readout(ui, &painter, block, inp);
        graph.min.x += w + 8.0;
        painter.vline(
            graph.left() - 4.0,
            (rect.top() + 6.0)..=(rect.bottom() - 6.0),
            Stroke::new(1.0, pal.divider),
        );
    }
    let legend = Rect::from_min_max(pos2(graph.left(), graph.bottom() - LEGEND_H), graph.max);
    // The quality words' gutter, while the plot keeps room for the lines.
    let gutter = quality_gutter(ui, inp.tr);
    let gutter = if graph.width() - 44.0 - gutter >= MIN_PLOT_W_WORDS {
        gutter
    } else {
        0.0
    };
    let plot = Rect::from_min_max(
        pos2(graph.left() + 34.0, graph.top() + 8.0),
        pos2(graph.right() - 10.0 - gutter, legend.top() - 20.0),
    );
    if plot.width() < 40.0 || plot.height() < 24.0 {
        return out;
    }
    let edge = edge_ms(ui, inp.now_ms, inp.window_ms);
    let tm = TimeMap {
        edge_ms: edge,
        window_ms: inp.window_ms.max(1) as f64,
        left: plot.left(),
        right: plot.right(),
    };
    // The crosshair's time label takes the place of the tick labels
    // next to it.
    let cross_x = resp.hover_pos().filter(|p| plot.contains(*p)).map(|p| p.x);
    axes(&painter, plot, tm, cross_x, gutter > 0.0, inp);

    if inp.now_ms == 0 || inp.series.is_empty() {
        let text = if inp.now_ms == 0 {
            inp.tr.s.history_waiting
        } else {
            inp.tr.s.history_empty
        };
        empty_text(ui, &painter, plot, text, pal);
        return out;
    }

    // The samples each line needs (one before the window for the entry).
    let gap = inp.gap_ms;
    let from = tm.oldest_ms();
    let samples: Vec<Vec<Sample>> = inp
        .series
        .iter()
        .map(|se| {
            let lo = (from.max(0.0) as u64).saturating_sub(gap);
            inp.history.window(se.bssid, lo).collect()
        })
        .collect();
    let lines: Vec<Vec<Vec<Pos2>>> = samples
        .iter()
        .map(|ss| {
            runs(ss, from, inp.now_ms as f64, gap)
                .into_iter()
                .map(|run| {
                    run.iter()
                        .map(|s| pos2(tm.x(s.t_ms as f64), y_of(plot, s.rssi_dbm as f32)))
                        .collect()
                })
                .collect()
        })
        .collect();
    if lines.iter().all(Vec::is_empty) {
        empty_text(ui, &painter, plot, inp.tr.s.history_no_samples, pal);
    }

    // Hover: the nearest line within reach.
    let pointer = resp.hover_pos().filter(|p| plot.expand(4.0).contains(*p));
    let near = pointer.and_then(|p| {
        lines
            .iter()
            .enumerate()
            .flat_map(|(i, runs)| {
                runs.iter().map(move |l| {
                    let d = if l.len() == 1 {
                        p.distance(l[0])
                    } else {
                        l.windows(2)
                            .map(|w| seg_dist(p, w[0], w[1]))
                            .fold(f32::INFINITY, f32::min)
                    };
                    (i, d)
                })
            })
            .filter(|&(_, d)| d <= HOVER_DIST)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| inp.series[i].bssid)
    });
    let legend_out = legend_chips(ui, legend, inp);
    let pointed = near.or(legend_out.hovered).or(inp
        .hovered
        .filter(|m| inp.series.iter().any(|s| s.bssid == *m)));
    let focus = pointed.or(inp.selected);
    // A pointer fades the other lines more than a resting selection.
    let fade = if pointed.is_some() { 0.35 } else { 0.6 };

    // Lines: the focused one last and bold.
    let plot_painter = painter.with_clip_rect(plot.expand(3.0));
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by_key(|&i| (focus == Some(inp.series[i].bssid), inp.series[i].connected));
    for i in order {
        let se = &inp.series[i];
        let on = focus == Some(se.bssid);
        let w = if on { 2.6 } else { 1.5 };
        let color = if focus.is_some() && !on {
            se.color.gamma_multiply(fade)
        } else {
            se.color
        };
        for l in &lines[i] {
            if on && l.len() > 1 {
                fill_under(&plot_painter, l, plot.bottom(), se.color, pal.dark);
            }
            if l.len() == 1 {
                plot_painter.circle_filled(l[0], w * 0.9 + 0.6, color);
            } else {
                plot_painter.add(Shape::line(l.clone(), Stroke::new(w, color)));
            }
        }
    }

    // Crosshair and bubbles.
    if let Some(p) = pointer.filter(|p| plot.contains(*p)) {
        crosshair(&painter, plot, tm, p, inp, &samples, focus);
    }

    out.hovered = near.or(legend_out.hovered);
    out.unpin = legend_out.unpin;
    out.pin = legend_out.pin;
    out.clicked = legend_out.clicked;
    if resp.clicked() && near.is_some() {
        out.clicked = near;
    }
    out
}

/// The narrowest plot that still gives the quality words a gutter.
const MIN_PLOT_W_WORDS: f32 = 220.0;
/// The quality words' font.
fn word_font() -> FontId {
    FontId::proportional(10.0)
}

/// The width of the gutter right of the plot for the quality words: the
/// widest word plus its gap.
fn quality_gutter(ui: &Ui, tr: Tr) -> f32 {
    [Quality::Good, Quality::Fair, Quality::Weak, Quality::Poor]
        .into_iter()
        .map(|q| {
            ui.painter()
                .layout_no_wrap(quality_word(tr, q).to_string(), word_font(), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max)
        + 8.0
}

/// Grid, quality bands (named in the gutter when `words`), labels.
fn axes(
    painter: &egui::Painter,
    plot: Rect,
    tm: TimeMap,
    cross_x: Option<f32>,
    words: bool,
    inp: &HistoryInput<'_>,
) {
    let pal = inp.pal;
    let tr = inp.tr;
    // Quality bands; each word beside its band, left of the plot's edge
    // in the gutter, where no line reaches.
    let band = |hi: f32, lo: f32, level: i32, alpha: f32, word: &str| {
        let r = Rect::from_x_y_ranges(plot.x_range(), y_of(plot, hi)..=y_of(plot, lo));
        let c = colors::signal_color(level, pal.dark);
        if alpha > 0.0 {
            painter.rect_filled(r, 0.0, c.gamma_multiply(alpha));
        }
        if words && r.height() > 11.0 {
            let tint = colors::mix(pal.text_faint, c, 0.45);
            painter.text(
                pos2(plot.right() + 6.0, r.center().y),
                Align2::LEFT_CENTER,
                word,
                word_font(),
                tint,
            );
        }
    };
    let k = if pal.dark { 0.075 } else { 0.06 };
    band(DBM_MAX, -60.0, -50, k, quality_word(tr, Quality::Good));
    band(-60.0, -70.0, -65, 0.0, quality_word(tr, Quality::Fair));
    band(-70.0, -75.0, -72, k * 0.7, quality_word(tr, Quality::Weak));
    band(
        -75.0,
        DBM_MIN,
        -90,
        k * 0.8,
        quality_word(tr, Quality::Poor),
    );
    // Level grid: a line every 10 dB, a label on every line while they
    // stand 16 pt apart, on every other one (−40, −60, −80) below that.
    let label_every = if y_of(plot, -50.0) - y_of(plot, -40.0) < 16.0 {
        20
    } else {
        10
    };
    let mut db = -90;
    while db <= -40 {
        let y = y_of(plot, db as f32);
        painter.hline(plot.x_range(), y, Stroke::new(1.0, pal.divider));
        if db % label_every == 0 {
            painter.text(
                pos2(plot.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                minus(&db.to_string()),
                FontId::proportional(10.5),
                pal.text_faint,
            );
        }
        db += 10;
    }
    // The unit sits in the free corner under the level labels, beside the
    // time labels.
    painter.text(
        pos2(plot.left() - 6.0, plot.bottom() + 4.0),
        Align2::RIGHT_TOP,
        dbm_unit(tr),
        FontId::proportional(10.0),
        pal.text_faint,
    );
    painter.rect_stroke(plot, 0.0, Stroke::new(1.0, pal.divider), StrokeKind::Inside);
    // Time ticks, relative to the right edge.
    let window = tm.window_ms;
    let step_ms = match (window / 60_000.0).round() as u64 {
        0..=1 => 15_000.0,
        2..=5 => 60_000.0,
        6..=15 => 300_000.0,
        _ => 300_000.0,
    };
    let mut t = 0.0;
    while t <= window + 1.0 {
        let x = plot.right() - (t / window) as f32 * plot.width();
        if t > 0.0 && t < window {
            painter.vline(
                x,
                plot.y_range(),
                Stroke::new(1.0, pal.divider.gamma_multiply(0.7)),
            );
        }
        let label = if t == 0.0 {
            tr.ago_short(0)
        } else {
            format!("−{}", tr.ago_short((t / 1000.0) as i64))
        };
        let align = if t == 0.0 {
            Align2::RIGHT_TOP
        } else if t >= window {
            Align2::LEFT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let g = painter.layout_no_wrap(label, FontId::proportional(10.5), pal.text_faint);
        let r = align.anchor_size(pos2(x, plot.bottom() + 4.0), g.size());
        // The crosshair's label is about 40 pt wide around its x.
        if cross_x.is_none_or(|cx| r.left() > cx + 26.0 || r.right() < cx - 26.0) {
            painter.galley(r.min, g, pal.text_faint);
        }
        t += step_ms;
    }
}

/// "dBm" / "дБм" (the unit as `Tr::dbm` writes it).
fn dbm_unit(tr: Tr) -> String {
    tr.dbm(0)
        .rsplit([' ', '\u{a0}', '\u{202f}'])
        .next()
        .unwrap_or("dBm")
        .to_string()
}

/// A typographic minus for negative numbers.
fn minus(s: &str) -> String {
    s.replacen('-', "−", 1)
}

/// Centered empty-state text with a chart glyph.
fn empty_text(ui: &Ui, painter: &egui::Painter, plot: Rect, text: &str, pal: &Pal) {
    let font = FontId::proportional(13.0);
    let fitted = widgets::fit_text(ui, text, &font, plot.width() - 24.0, false);
    let c = plot.center();
    painter.text(
        c - vec2(0.0, 12.0),
        Align2::CENTER_CENTER,
        icon::CHART,
        theme::icon_font(18.0),
        pal.text_faint,
    );
    painter.text(
        c + vec2(0.0, 12.0),
        Align2::CENTER_CENTER,
        fitted,
        font,
        pal.text_dim,
    );
}

/// The soft fill under the focused line.
fn fill_under(painter: &egui::Painter, line: &[Pos2], bottom: f32, color: Color32, dark: bool) {
    let top = color.gamma_multiply(if dark { 0.22 } else { 0.16 });
    let low = color.gamma_multiply(0.0);
    let mut mesh = Mesh::default();
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(a, top);
        mesh.colored_vertex(b, top);
        mesh.colored_vertex(pos2(b.x, bottom), low);
        mesh.colored_vertex(pos2(a.x, bottom), low);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    painter.add(Shape::mesh(mesh));
}

/// Black or white text on a fill.
fn on_color(c: Color32) -> Color32 {
    let l = 0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b());
    if l > 150.0 {
        Color32::from_rgb(0x1A, 0x1A, 0x1A)
    } else {
        Color32::WHITE
    }
}

/// The crosshair at `p` with a value bubble per line and the time.
fn crosshair(
    painter: &egui::Painter,
    plot: Rect,
    tm: TimeMap,
    p: Pos2,
    inp: &HistoryInput<'_>,
    samples: &[Vec<Sample>],
    focus: Option<Mac>,
) {
    let pal = inp.pal;
    let tr = inp.tr;
    let t = tm.t(p.x);
    painter.vline(
        p.x,
        plot.y_range(),
        Stroke::new(1.0, pal.text_faint.gamma_multiply(0.7)),
    );
    // Values at the pointer's time.
    let mut hits: Vec<(f32, Pos2, Color32, String, bool)> = Vec::new();
    for (se, ss) in inp.series.iter().zip(samples) {
        let Some(s) = value_at(ss, t, inp.gap_ms) else {
            continue;
        };
        if (s.t_ms as f64) < tm.oldest_ms() || s.t_ms > inp.now_ms {
            continue;
        }
        let at = pos2(tm.x(s.t_ms as f64), y_of(plot, s.rssi_dbm as f32));
        hits.push((
            at.y,
            at,
            se.color,
            minus(&tr.dbm(s.rssi_dbm)),
            focus == Some(se.bssid),
        ));
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ys: Vec<f32> = hits.iter().map(|h| h.0).collect();
    let placed = spread(&ys, 19.0, plot.top() + 9.0, plot.bottom() - 9.0);
    let font = FontId::proportional(11.5);
    let right_side = p.x < plot.right() - 90.0;
    for ((_, at, color, text, on), y) in hits.into_iter().zip(placed) {
        painter.circle(
            at,
            if on { 4.5 } else { 3.5 },
            color,
            Stroke::new(1.5, pal.bg),
        );
        let g = painter.layout_no_wrap(
            text,
            if on {
                theme::semibold(11.5)
            } else {
                font.clone()
            },
            on_color(color),
        );
        let size = vec2(g.size().x + 12.0, 17.0);
        let x = if right_side {
            p.x + 10.0
        } else {
            p.x - 10.0 - size.x
        };
        let r = Rect::from_min_size(pos2(x, y - size.y * 0.5), size);
        painter.rect_filled(
            r.translate(vec2(0.0, 1.0)),
            8.5,
            pal.shadow.gamma_multiply(0.5),
        );
        painter.rect_filled(r, 8.5, color);
        painter.galley(
            pos2(r.left() + 6.0, r.center().y - g.size().y * 0.5),
            g,
            Color32::WHITE,
        );
    }
    // The time under the axis.
    let ago = ((inp.now_ms as f64 - t) / 1000.0).max(0.0).round() as i64;
    let text = if ago < 1 {
        tr.ago_short(0)
    } else {
        format!("−{}:{:02}", ago / 60, ago % 60)
    };
    let g = painter.layout_no_wrap(text, FontId::proportional(10.5), pal.text);
    let size = vec2(g.size().x + 10.0, 16.0);
    let r = Rect::from_center_size(pos2(p.x, plot.bottom() + 4.0 + size.y * 0.5), size)
        .translate(vec2(0.0, 0.0));
    let r = r.translate(vec2(
        (plot.left() - r.left()).max(0.0) - (r.right() - plot.right()).max(0.0),
        0.0,
    ));
    painter.rect(
        r,
        4.0,
        pal.card,
        Stroke::new(1.0, pal.border),
        StrokeKind::Inside,
    );
    painter.galley(r.center() - g.size() * 0.5, g, pal.text);
}

/// What the legend reports.
#[derive(Default)]
struct LegendOut {
    hovered: Option<Mac>,
    clicked: Option<Mac>,
    unpin: Option<Mac>,
    pin: Option<Mac>,
}

/// How much of a legend chip shows: the name (shortened to `cap`), the
/// value, the ✕ / pin button.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ChipFit {
    cap: f32,
    name: bool,
    value: bool,
    button: bool,
}

/// The widths of the chips' parts.
struct ChipParts {
    name: f32,
    value: f32,
    button: bool,
}

/// The width of a chip.
fn chip_width(p: &ChipParts, f: ChipFit) -> f32 {
    let mut w = 8.0 + 14.0 + 8.0;
    if f.name {
        w += 6.0 + p.name.min(f.cap);
    }
    if f.value {
        w += 6.0 + p.value;
    }
    if f.button && p.button {
        w += 4.0 + 16.0;
    }
    w
}

/// The fullest chips that fit one row of `room` points: full names, then
/// the longest names shortened (to 40 pt at least), then no names, then
/// the color alone.
fn fit_chips(parts: &[ChipParts], room: f32, gap: f32) -> ChipFit {
    let total = |f: ChipFit| {
        parts.iter().map(|p| chip_width(p, f)).sum::<f32>()
            + gap * (parts.len().saturating_sub(1)) as f32
    };
    let full = ChipFit {
        cap: f32::INFINITY,
        name: true,
        value: true,
        button: true,
    };
    if total(full) <= room {
        return full;
    }
    // Water-fill a cap over the names.
    let fixed = total(ChipFit { cap: 0.0, ..full });
    let mut names: Vec<f32> = parts.iter().map(|p| p.name).collect();
    names.sort_by(f32::total_cmp);
    let mut left_room = room - fixed;
    let mut cap = 0.0;
    for (k, &w) in names.iter().enumerate() {
        let left = (names.len() - k) as f32;
        if w * left > left_room {
            cap = left_room / left;
            break;
        }
        left_room -= w;
    }
    if cap >= 40.0 {
        return ChipFit { cap, ..full };
    }
    let no_names = ChipFit {
        cap: 0.0,
        name: false,
        value: true,
        button: false,
    };
    if total(no_names) <= room {
        return no_names;
    }
    ChipFit {
        value: false,
        ..no_names
    }
}

/// The legend chips: one per series in one row, as full as fits.
fn legend_chips(ui: &Ui, area: Rect, inp: &HistoryInput<'_>) -> LegendOut {
    let pal = inp.pal;
    let tr = inp.tr;
    let mut out = LegendOut::default();
    if inp.series.is_empty() {
        return out;
    }
    let painter = ui.painter_at(area);
    let name_font = FontId::proportional(12.0);
    let value_font = theme::semibold(12.0);
    let values: Vec<String> = inp
        .series
        .iter()
        .map(|se| match inp.history.last(se.bssid) {
            Some(v) if v.t_ms + inp.window_ms >= inp.now_ms => minus(&tr.dbm(v.rssi_dbm)),
            _ => "—".to_string(),
        })
        .collect();
    let gap = 6.0;
    let width_of = |t: &str, f: &FontId| {
        painter
            .layout_no_wrap(t.to_string(), f.clone(), pal.text)
            .size()
            .x
    };
    let buttons: Vec<Option<(&str, &str, bool)>> = inp
        .series
        .iter()
        .map(|se| {
            if se.pinned {
                Some((icon::CANCEL, tr.s.menu_unpin, true))
            } else if inp.selected == Some(se.bssid) && !inp.pins_full {
                Some((icon::PIN, tr.s.menu_pin, false))
            } else {
                None
            }
        })
        .collect();
    let parts: Vec<ChipParts> = inp
        .series
        .iter()
        .zip(&values)
        .zip(&buttons)
        .map(|((se, v), b)| ChipParts {
            name: width_of(&se.name, &name_font),
            value: width_of(v, &value_font),
            button: b.is_some(),
        })
        .collect();
    let fit = fit_chips(&parts, area.width(), gap);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let mut x = area.left();
    let cy = area.center().y + 1.0;
    for (i, se) in inp.series.iter().enumerate() {
        let w = chip_width(&parts[i], fit);
        let chip = Rect::from_min_size(pos2(x, cy - 11.0), vec2(w, 22.0));
        if chip.right() > area.right() + 0.5 {
            break;
        }
        let selected = inp.selected == Some(se.bssid);
        let resp = ui.interact(
            chip,
            ui.scope_id().with(("legend", se.bssid.0)),
            Sense::click(),
        );
        let fill = if selected {
            pal.selection
        } else if resp.hovered() {
            pal.card_hover
        } else {
            pal.card
        };
        let stroke = if selected {
            Stroke::new(1.0, se.color)
        } else {
            Stroke::new(1.0, pal.divider)
        };
        painter.rect(chip, 11.0, fill, stroke, StrokeKind::Inside);
        let mut cx = chip.left() + 8.0;
        painter.line_segment(
            [pos2(cx, cy), pos2(cx + 14.0, cy)],
            Stroke::new(if se.connected { 3.0 } else { 2.4 }, se.color),
        );
        cx += 14.0;
        let mut shortened = !fit.name;
        if fit.name {
            let name = if parts[i].name > fit.cap {
                shortened = true;
                widgets::fit_text(ui, &se.name, &name_font, fit.cap, false)
            } else {
                se.name.clone()
            };
            let ng = painter.layout_no_wrap(name, name_font.clone(), pal.text);
            cx += 6.0;
            let nw = ng.size().x;
            painter.galley(pos2(cx, cy - ng.size().y * 0.5), ng, pal.text);
            cx += nw;
        }
        if fit.value {
            let vg = painter.layout_no_wrap(values[i].clone(), value_font.clone(), pal.text);
            cx += 6.0;
            let vw = vg.size().x;
            painter.galley(pos2(cx, cy - vg.size().y * 0.5), vg, pal.text);
            cx += vw;
        }
        crate::harness::probe(ui.ctx(), &format!("history:{}", se.bssid), chip);
        // ✕ (pinned) or pin (the selected one).
        let mut on_button = false;
        if let (true, Some((glyph, tip, unpin))) = (fit.button, buttons[i]) {
            let br = Rect::from_center_size(pos2(cx + 4.0 + 8.0, cy), vec2(18.0, 18.0));
            let bresp = ui.interact(
                br,
                ui.scope_id().with(("legend-x", se.bssid.0)),
                Sense::click(),
            );
            on_button = bresp.hovered();
            if on_button {
                painter.circle_filled(br.center(), 9.0, pal.card_pressed);
            }
            painter.text(
                br.center(),
                Align2::CENTER_CENTER,
                glyph,
                theme::icon_font(if unpin { 8.5 } else { 10.5 }),
                if on_button { pal.text } else { pal.text_dim },
            );
            let key = if unpin { "unpin" } else { "pin" };
            // Under "history:" so a live log redacts it with the chips.
            crate::harness::probe(ui.ctx(), &format!("history:{}:{key}", se.bssid), br);
            if bresp.clicked() {
                if unpin {
                    out.unpin = Some(se.bssid);
                } else {
                    out.pin = Some(se.bssid);
                }
            }
            bresp.on_hover_text(tip);
        }
        if pointer.is_some_and(|p| chip.contains(p)) {
            out.hovered = Some(se.bssid);
        }
        if shortened && !on_button {
            resp.clone()
                .on_hover_text(format!("{} {}", se.name, values[i]));
        }
        if resp.clicked() && !on_button {
            out.clicked = Some(se.bssid);
        }
        x = chip.right() + gap;
    }
    out
}

/// The smallest size of the walk readout's big number, pt.
const WALK_BIG_MIN: f32 = 26.0;
/// Heights of the walk readout's lines under the big number: the quality
/// word, the detail ("5 GHz · 44 · 80 MHz") and min / average / max.
const WALK_WORD_H: f32 = 26.0;
const WALK_DETAIL_H: f32 = 17.0;
const WALK_SPREAD_H: f32 = 14.0;

/// The walk readout: the latest level of the selected (else connected,
/// else first) line, big, with its quality and the window's spread.
///
/// Returns whether the min / average / max line was drawn.
fn walk_readout(ui: &Ui, painter: &egui::Painter, block: Rect, inp: &HistoryInput<'_>) -> bool {
    let pal = inp.pal;
    let tr = inp.tr;
    let target = inp
        .selected
        .and_then(|m| inp.series.iter().find(|s| s.bssid == m))
        .or_else(|| inp.series.iter().find(|s| s.connected))
        .or_else(|| inp.series.first());
    let inner = block.shrink2(vec2(10.0, 6.0));
    let Some(se) = target else {
        painter.text(
            inner.center(),
            Align2::CENTER_CENTER,
            widgets::fit_text(
                ui,
                tr.s.history_walk_none,
                &FontId::proportional(13.0),
                inner.width(),
                false,
            ),
            FontId::proportional(13.0),
            pal.text_dim,
        );
        return false;
    };
    let last = inp.history.last(se.bssid);
    let h = inner.height();
    // Title.
    let mut y = inner.top();
    let name_font = theme::semibold(12.5);
    let mut name_x = inner.left();
    painter.line_segment(
        [pos2(name_x, y + 8.0), pos2(name_x + 12.0, y + 8.0)],
        Stroke::new(3.0, se.color),
    );
    name_x += 18.0;
    let name = widgets::fit_text(ui, &se.name, &name_font, inner.right() - name_x, false);
    painter.text(pos2(name_x, y), Align2::LEFT_TOP, name, name_font, pal.text);
    y += 20.0;
    let Some(v) = last else {
        painter.text(
            pos2(inner.left(), y + 4.0),
            Align2::LEFT_TOP,
            tr.s.history_no_samples,
            FontId::proportional(12.5),
            pal.text_dim,
        );
        return false;
    };
    let stale = v.t_ms + inp.gap_ms < inp.now_ms;
    let color = if stale {
        pal.text_faint
    } else {
        colors::signal_color(v.rssi_dbm, pal.dark)
    };
    // The big number scales with the room, and gives way so the lines
    // under it (quality word, detail, min / average / max) still fit.
    let value = minus(&v.rssi_dbm.to_string());
    let mut big = (h * 0.42).clamp(WALK_BIG_MIN, 76.0);
    let mut num = painter.layout_no_wrap(value.clone(), theme::semibold(big), color);
    let below = WALK_WORD_H
        + if se.detail.is_empty() {
            0.0
        } else {
            WALK_DETAIL_H
        }
        + WALK_SPREAD_H;
    let room = inner.bottom() - y - below;
    if num.size().y * 0.95 > room && big > WALK_BIG_MIN {
        let per_pt = num.size().y / big;
        big = (room / (0.95 * per_pt)).floor().clamp(WALK_BIG_MIN, big);
        num = painter.layout_no_wrap(value, theme::semibold(big), color);
    }
    let unit = painter.layout_no_wrap(
        dbm_unit(tr),
        FontId::proportional((big * 0.3).max(12.0)),
        pal.text_dim,
    );
    let num_h = num.size().y;
    let num_w = num.size().x;
    let base_y = y + num_h * 0.82;
    painter.galley(pos2(inner.left() - big * 0.04, y), num, color);
    let unit_h = unit.size().y;
    painter.galley(
        pos2(inner.left() + num_w + 4.0, base_y - unit_h * 0.95),
        unit,
        pal.text_dim,
    );
    y += num_h * 0.95;
    // Quality word (or how long it has not been heard).
    let word = if stale {
        let secs = (inp.now_ms.saturating_sub(v.t_ms) / 1000) as i64;
        tr.not_heard_for(secs)
    } else {
        quality_word(tr, quality(v.rssi_dbm)).to_string()
    };
    if y + 18.0 <= inner.bottom() {
        let g = painter.layout_no_wrap(word, theme::semibold(13.0), color);
        let r = Rect::from_min_size(pos2(inner.left(), y), vec2(g.size().x + 14.0, 20.0));
        painter.rect_filled(
            r,
            10.0,
            color.gamma_multiply(if pal.dark { 0.18 } else { 0.13 }),
        );
        painter.galley(
            pos2(r.left() + 7.0, r.center().y - g.size().y * 0.5),
            g,
            color,
        );
        y += WALK_WORD_H;
    }
    // Detail and the spread over the window.
    if !se.detail.is_empty() && y + 14.0 <= inner.bottom() {
        let d = widgets::fit_text(
            ui,
            &se.detail,
            &FontId::proportional(11.5),
            inner.width(),
            false,
        );
        painter.text(
            pos2(inner.left(), y),
            Align2::LEFT_TOP,
            d,
            FontId::proportional(11.5),
            pal.text_dim,
        );
        y += WALK_DETAIL_H;
    }
    if let Some(st) = inp.history.stats(se.bssid, inp.now_ms, inp.window_ms)
        && st.count > 1
        && y + WALK_SPREAD_H <= inner.bottom()
    {
        let text = tr.spread(
            &minus(&st.min_dbm.to_string()),
            &minus(&(st.avg_dbm.round() as i32).to_string()),
            &minus(&st.max_dbm.to_string()),
        );
        let t = widgets::fit_text(ui, &text, &FontId::proportional(11.0), inner.width(), false);
        painter.text(
            pos2(inner.left(), y),
            Align2::LEFT_TOP,
            t,
            FontId::proportional(11.0),
            pal.text_faint,
        );
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use airring_core::Lang;
    use eframe::egui::{Context, RawInput};

    fn s(t: u64, v: i32) -> Sample {
        Sample {
            t_ms: t,
            rssi_dbm: v,
        }
    }

    #[test]
    fn runs_break_at_gaps_and_enter_from_the_left() {
        let ss = [
            s(1_000, -50),
            s(3_000, -55),
            s(5_000, -60),
            s(20_000, -70),
            s(22_000, -71),
        ];
        // Window 2…22 s: the sample at 1 s is the entry of the first run.
        let r = runs(&ss, 2_000.0, 22_000.0, 6_000);
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0].iter().map(|x| x.t_ms).collect::<Vec<_>>(),
            vec![1_000, 3_000, 5_000]
        );
        assert_eq!(r[1].len(), 2);
        // An entry sample too far before the window is left out.
        let r = runs(&ss, 12_000.0, 22_000.0, 6_000);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0][0].t_ms, 20_000);
        // Samples after the edge (a newer snapshot still sliding in) wait.
        let r = runs(&ss, 0.0, 20_000.0, 6_000);
        assert_eq!(r.last().unwrap().last().unwrap().t_ms, 20_000);
        // A lone sample is its own run.
        let r = runs(&[s(10_000, -60)], 0.0, 20_000.0, 6_000);
        assert_eq!(r.len(), 1);
        assert!(runs(&[], 0.0, 1.0, 1).is_empty());
    }

    #[test]
    fn time_and_level_map() {
        let tm = TimeMap {
            edge_ms: 60_000.0,
            window_ms: 60_000.0,
            left: 100.0,
            right: 400.0,
        };
        assert_eq!(tm.x(60_000.0), 400.0);
        assert_eq!(tm.x(0.0), 100.0);
        assert_eq!(tm.x(30_000.0), 250.0);
        assert!((tm.t(250.0) - 30_000.0).abs() < 1e-6);
        assert_eq!(tm.oldest_ms(), 0.0);
        let plot = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 65.0));
        assert_eq!(y_of(plot, -30.0), 0.0);
        assert_eq!(y_of(plot, -95.0), 65.0);
        assert_eq!(y_of(plot, -120.0), 65.0);
        assert!(seg_dist(pos2(1.0, 1.0), pos2(0.0, 0.0), pos2(2.0, 0.0)) - 1.0 < 1e-6);
    }

    #[test]
    fn hover_finds_the_nearest_sample_but_not_across_a_gap() {
        let ss = [s(0, -50), s(5_000, -55), s(10_000, -60), s(40_000, -70)];
        assert_eq!(
            value_at(&ss, 6_000.0, 17_000).map(|x| x.rssi_dbm),
            Some(-55)
        );
        assert_eq!(
            value_at(&ss, 8_000.0, 17_000).map(|x| x.rssi_dbm),
            Some(-60)
        );
        assert_eq!(value_at(&ss, 25_000.0, 17_000), None);
        assert_eq!(
            value_at(&ss, 45_000.0, 17_000).map(|x| x.rssi_dbm),
            Some(-70)
        );
        assert_eq!(value_at(&[], 1.0, 1), None);
    }

    #[test]
    fn bubbles_do_not_overlap() {
        let ys = [10.0, 12.0, 14.0, 100.0, 101.0];
        let p = spread(&ys, 18.0, 0.0, 110.0);
        for w in p.windows(2) {
            assert!(w[1] - w[0] >= 18.0 - 1e-3, "{p:?}");
        }
        assert!(p.iter().all(|&y| (0.0..=110.0).contains(&y)), "{p:?}");
        assert_eq!(spread(&[], 1.0, 0.0, 1.0), Vec::<f32>::new());
    }

    #[test]
    fn legend_chips_give_way_step_by_step() {
        let parts = |n: usize| -> Vec<ChipParts> {
            (0..n)
                .map(|k| ChipParts {
                    name: 60.0 + 20.0 * k as f32,
                    value: 44.0,
                    button: k > 0,
                })
                .collect()
        };
        let total = |p: &[ChipParts], f: ChipFit| {
            p.iter().map(|x| chip_width(x, f)).sum::<f32>() + 6.0 * (p.len() - 1) as f32
        };
        let p = parts(3);
        let f = fit_chips(&p, 2000.0, 6.0);
        assert!(f.name && f.value && f.button && f.cap.is_infinite());
        // Shortened names, the cap fills the row exactly.
        let f = fit_chips(&p, 460.0, 6.0);
        assert!(f.name && f.cap >= 40.0 && f.cap < 100.0, "{f:?}");
        assert!((total(&p, f) - 460.0).abs() < 1.0, "{}", total(&p, f));
        // Too narrow for 40 pt names: no names.
        let f = fit_chips(&p, 400.0, 6.0);
        assert!(!f.name && f.value, "{f:?}");
        // Nine lines in a narrow graph: values only, then colors only.
        let p = parts(9);
        let f = fit_chips(&p, 800.0, 6.0);
        assert!(!f.name && f.value, "{f:?}");
        assert!(total(&p, f) <= 800.0);
        let f = fit_chips(&p, 400.0, 6.0);
        assert!(!f.name && !f.value, "{f:?}");
        assert!(total(&p, f) <= 400.0);
    }

    #[test]
    fn quality_words() {
        assert_eq!(quality(-45), Quality::Excellent);
        assert_eq!(quality(-60), Quality::Good);
        assert_eq!(quality(-61), Quality::Fair);
        assert_eq!(quality(-72), Quality::Weak);
        assert_eq!(quality(-76), Quality::Poor);
        for lang in [Lang::En, Lang::Uk] {
            assert!(!quality_word(Tr::new(lang), Quality::Fair).is_empty());
        }
    }

    /// The series of `n` access points with samples every 5 s for 2 min
    /// (one of them with a gap).
    fn fixture(n: usize) -> (History, Vec<Series>) {
        let mut h = History::new();
        let mut series = Vec::new();
        for k in 0..n {
            let m = Mac([2, 0, 0, 0, 0, k as u8]);
            for i in 0..=24u64 {
                if k == 1 && (8..12).contains(&i) {
                    continue;
                }
                h.push(
                    m,
                    600_000 + i * 5_000,
                    -45 - (k as i32) * 6 - (i % 5) as i32,
                );
            }
            series.push(Series {
                bssid: m,
                name: format!("Network number {k}"),
                detail: "5 GHz · 44 · 80 MHz".into(),
                color: colors::palette_color(k * 5, false),
                connected: k == 0,
                pinned: k > 0,
            });
        }
        (h, series)
    }

    /// Draws the graph headless at `size` with the pointer at `pointer`.
    fn render(
        ctx: &Context,
        inp: &HistoryInput<'_>,
        size: egui::Vec2,
        pointer: Option<Pos2>,
    ) -> (HistoryOutput, Vec<(String, Rect)>) {
        crate::harness::enable_probes(ctx);
        let mut out = None;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
            ..RawInput::default()
        };
        let mut o = ctx.run_ui(raw, |ui| out = Some(show(ui, inp)));
        o.textures_delta.clear();
        (out.unwrap(), crate::harness::take_probes(ctx))
    }

    #[test]
    fn renders_zero_one_and_eight_lines() {
        let ctx = Context::default();
        let pal = theme::pal(true);
        for n in [0usize, 1, 9] {
            let (h, series) = fixture(n);
            for walk in [false, true] {
                for lang in [Lang::En, Lang::Uk] {
                    let inp = HistoryInput {
                        history: &h,
                        series: &series,
                        now_ms: 720_000,
                        window_ms: 60_000,
                        gap_ms: 17_000,
                        selected: series.get(1).map(|s| s.bssid),
                        hovered: None,
                        walk,
                        pins_full: false,
                        pal: &pal,
                        tr: Tr::new(lang),
                    };
                    // Twice: the pointer resolves against the last frame.
                    let at = Some(pos2(700.0, 60.0));
                    render(&ctx, &inp, vec2(900.0, 180.0), at);
                    let (out, probes) = render(&ctx, &inp, vec2(900.0, 180.0), at);
                    let chips = probes
                        .iter()
                        .filter(|(k, _)| k.starts_with("history:"))
                        .count();
                    if n == 0 {
                        assert_eq!(chips, 0);
                        assert!(out.hovered.is_none());
                    } else {
                        // Every chip fits the row (names give way).
                        assert_eq!(chips, n, "{n} {walk} {lang:?}");
                        for (k, r) in &probes {
                            assert!(r.right() <= 900.5 && r.left() >= -0.5, "{k} {r:?}");
                        }
                    }
                }
            }
        }
        // Hovering a legend chip reports it; the smallest panel still draws.
        let (h, series) = fixture(3);
        let inp = HistoryInput {
            history: &h,
            series: &series,
            now_ms: 720_000,
            window_ms: 300_000,
            gap_ms: 17_000,
            selected: None,
            hovered: None,
            walk: true,
            pins_full: false,
            pal: &pal,
            tr: Tr::new(Lang::En),
        };
        let (_, probes) = render(&ctx, &inp, vec2(520.0, 90.0), None);
        let chip = probes
            .iter()
            .find(|(k, _)| k == &format!("history:{}", series[2].bssid))
            .map(|(_, r)| r.center())
            .expect("chip");
        render(&ctx, &inp, vec2(520.0, 90.0), Some(chip));
        let (out, _) = render(&ctx, &inp, vec2(520.0, 90.0), Some(chip));
        assert_eq!(out.hovered, Some(series[2].bssid));
    }

    #[test]
    fn walk_mode_keeps_min_average_max_in_view() {
        // The default history panel gives the readout about 160 pt; the
        // big number gives way so the spread line stays (the 120 pt
        // minimum panel may drop it).
        let ctx = Context::default();
        let pal = theme::pal(false);
        let (h, series) = fixture(2);
        for lang in [Lang::En, Lang::Uk] {
            let inp = HistoryInput {
                history: &h,
                series: &series,
                now_ms: 720_000,
                window_ms: 300_000,
                gap_ms: 17_000,
                selected: None,
                hovered: None,
                walk: true,
                pins_full: false,
                pal: &pal,
                tr: Tr::new(lang),
            };
            for height in (140..=420).step_by(20) {
                let mut shown = false;
                let raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 500.0))),
                    ..RawInput::default()
                };
                let mut o = ctx.run_ui(raw, |ui| {
                    let block = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, height as f32));
                    shown = walk_readout(ui, ui.painter(), block, &inp);
                });
                o.textures_delta.clear();
                assert!(shown, "{lang:?} at {height} pt");
            }
        }
    }

    #[test]
    fn a_resting_graph_asks_for_no_frames() {
        let ctx = Context::default();
        let pal = theme::pal(false);
        let (h, series) = fixture(2);
        let mut inp = HistoryInput {
            history: &h,
            series: &series,
            now_ms: 715_000,
            window_ms: 60_000,
            gap_ms: 17_000,
            selected: None,
            hovered: None,
            walk: false,
            pins_full: false,
            pal: &pal,
            tr: Tr::new(Lang::En),
        };
        let frame = |ctx: &Context, inp: &HistoryInput<'_>, time: f64| {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 200.0))),
                time: Some(time),
                ..RawInput::default()
            };
            let mut o = ctx.run_ui(raw, |ui| {
                show(ui, inp);
            });
            o.textures_delta.clear();
            o.viewport_output
                .values()
                .any(|v| v.repaint_delay == std::time::Duration::ZERO)
        };
        // egui's own first frames (viewport setup) ask for repaints.
        for t in [0.5, 1.0, 1.5] {
            frame(&ctx, &inp, t);
        }
        assert!(!frame(&ctx, &inp, 2.0), "no frames at rest");
        // A new snapshot slides the axis: frames until it arrives.
        inp.now_ms = 720_000;
        assert!(frame(&ctx, &inp, 3.0));
        assert!(frame(&ctx, &inp, 3.2));
        // egui adds one frame after the last request; then it rests.
        frame(&ctx, &inp, 3.0 + SLIDE_S + 0.1);
        assert!(!frame(&ctx, &inp, 4.0));
        assert!(!frame(&ctx, &inp, 5.0));
    }
}
