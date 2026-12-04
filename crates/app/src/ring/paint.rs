//! The ring's backdrop and overlays: the band sectors (track, DFS tint,
//! level circles, sub-band hairlines, rims, band names, the level scale in
//! the 12 o'clock gap, the channel scale), the scan pulse, the advice
//! highlight and the center disc.

use std::f32::consts::TAU;
use std::sync::Arc;

use airring_core::types::{Band, FreqRange};
use eframe::egui::{self, Color32, FontId, Galley, Mesh, Pos2, Shape, Stroke};

use crate::colors;
use crate::i18n::Tr;
use crate::theme::{self, Pal};

use super::geometry::Geometry;
use super::labels::{self, Label, Tick};
use super::layout::{self, DFS, Layout, N_SPANS, SPANS, SpanKind};
use super::mesh::{annulus, arc_points, ease};

/// Level circles, dBm.
pub const LEVELS: [f32; 6] = [-90.0, -80.0, -70.0, -60.0, -50.0, -40.0];
/// The scan pulse: one revolution in this many seconds.
pub const PULSE_SECS: f32 = 0.6;
/// The angle the pulse's tail spans behind its head.
const PULSE_TAIL: f32 = 0.9;
/// Font size of the channel numbers.
const SCALE_SIZE: f32 = 9.5;

/// The faint lines on the track (level circles, sub-band hairlines).
pub fn grid_color(pal: &Pal) -> Color32 {
    if pal.dark {
        Color32::from_white_alpha(20)
    } else {
        Color32::from_black_alpha(16)
    }
}

/// What the backdrop needs besides the geometry and the layout.
pub struct TrackIn<'a> {
    pub pal: &'a Pal,
    pub tr: Tr,
    /// Spans with access points (an empty span's numbers are fainter).
    pub busy: [bool; N_SPANS],
    /// The connected access point's band and primary channel (its number
    /// is marked on the scale).
    pub own: Option<(Band, u16)>,
}

/// The backdrop: one mesh (track, DFS tint) and the shapes over it
/// (lines, rims, names, scales). Returns them and how many channel
/// numbers the scale shows.
pub fn track(
    painter: &egui::Painter,
    geo: &Geometry,
    lay: &Layout,
    inp: &TrackIn<'_>,
) -> (Mesh, Vec<Shape>, usize) {
    let pal = inp.pal;
    let c = geo.center;
    let mut mesh = Mesh::default();
    let mut shapes = Vec::new();
    let grid = grid_color(pal);
    let radii = (geo.r_in, geo.r_out);
    for band in Band::ALL {
        let Some(sector) = lay.sector(band) else {
            continue;
        };
        annulus(&mut mesh, c, sector, radii, colors::track_color(pal.dark));
        if band == Band::G5
            && let (Some(a0), Some(a1)) = (
                lay.angle_of(DFS.lo_mhz as f32),
                lay.angle_of(DFS.hi_mhz as f32),
            )
        {
            let tint = colors::band_color(Band::G5, pal.dark).gamma_multiply(if pal.dark {
                0.10
            } else {
                0.07
            });
            annulus(&mut mesh, c, (a0, a1), radii, tint);
            // A small "DFS" at the start of the range, inside the edge.
            let r = geo.r_out - 8.0;
            let color = colors::band_color(Band::G5, pal.dark).gamma_multiply(0.8);
            let g = painter.layout_no_wrap("DFS".into(), theme::semibold(8.5), color);
            let w = g.size().x;
            if (a1 - a0) * r > w + 16.0 && geo.r_out >= 110.0 {
                let a = a0 + (w * 0.5 + 6.0) / r;
                shapes.push(Label::centered(g, geo.point(r, a), labels::tangential(a)).shape(1.0));
            }
        }
        for db in LEVELS {
            let r = geo.radius_of(db);
            shapes.push(Shape::line(
                arc_points(c, sector, r),
                Stroke::new(1.0, grid),
            ));
        }
        // The band's rim and name outside the edge.
        let color = colors::band_color(band, pal.dark);
        shapes.push(Shape::line(
            arc_points(c, sector, geo.r_out + 3.5),
            Stroke::new(2.5, color.gamma_multiply(0.85)),
        ));
        let mid = (sector.0 + sector.1) * 0.5;
        let g = painter.layout_no_wrap(inp.tr.band(band).to_string(), theme::semibold(12.5), color);
        shapes.push(
            Label::centered(g, geo.point(geo.r_out + 16.0, mid), labels::tangential(mid))
                .shape(1.0),
        );
    }
    // Hairlines between the sub-bands of a band.
    for i in 1..N_SPANS {
        if SPANS[i].band != SPANS[i - 1].band || SPANS[i].piece || lay.width(i) < 1e-4 {
            continue;
        }
        // The previous span with room (a collapsed extra span between two
        // sub-bands is skipped).
        let prev = (0..i).rev().find(|&k| lay.width(k) > 1e-4);
        if prev.is_none_or(|k| SPANS[k].band != SPANS[i].band) {
            continue;
        }
        let a = lay.spans[i].0;
        shapes.push(Shape::line_segment(
            [geo.point(geo.r_in, a), geo.point(geo.r_out + 2.0, a)],
            Stroke::new(1.0, grid),
        ));
    }
    level_scale(painter, geo, lay, pal, &mut shapes);
    let numbers = if geo.scale {
        channel_scale(painter, geo, lay, inp, &mut shapes)
    } else {
        0
    };
    (mesh, shapes, numbers)
}

/// The level numbers ("−40", "−60", "−80") in the gap at 12 o'clock,
/// where they fit.
fn level_scale(
    painter: &egui::Painter,
    geo: &Geometry,
    lay: &Layout,
    pal: &Pal,
    out: &mut Vec<Shape>,
) {
    // The gap is between the last visible span and the first.
    let first = lay
        .spans
        .iter()
        .find(|s| s.1 - s.0 > 1e-4)
        .map_or(0.0, |s| s.0);
    let last = lay
        .spans
        .iter()
        .rev()
        .find(|s| s.1 - s.0 > 1e-4)
        .map_or(TAU, |s| s.1);
    let gap = first + (TAU - last);
    let mid = (last + gap * 0.5).rem_euclid(TAU);
    for db in [-40.0, -60.0, -80.0] {
        let r = geo.radius_of(db);
        let g = painter.layout_no_wrap(
            format!("−{}", -(db as i32)),
            FontId::proportional(9.0),
            pal.text_faint,
        );
        if gap * (r - g.size().y * 0.5) < g.size().x + 2.0 {
            continue;
        }
        out.push(Label::centered(g, geo.point(r, mid), labels::tangential(mid)).shape(1.0));
    }
}

/// The channel scale inside the track: a tick per 20 MHz channel and the
/// numbers [`labels::thin`] keeps. Returns how many numbers it drew.
fn channel_scale(
    painter: &egui::Painter,
    geo: &Geometry,
    lay: &Layout,
    inp: &TrackIn<'_>,
    out: &mut Vec<Shape>,
) -> usize {
    let pal = inp.pal;
    let r_label = geo.r_in - geo.scale_w * 0.5 - 2.0;
    let size = (geo.scale_w * 0.5).clamp(8.5, SCALE_SIZE);
    // A tick per channel where they are at least 3 points apart, else only
    // under the numbers.
    let dense = |i: usize| {
        let n = layout::span_channels(i).count().max(1) as f32;
        lay.width(i) * geo.r_in / n < 3.0
    };
    let mut ticks: Vec<Tick> = Vec::new();
    let mut galleys: Vec<Arc<Galley>> = Vec::new();
    let tick_color = pal.text_faint.gamma_multiply(0.55);
    for i in 0..N_SPANS {
        if lay.width(i) < 1e-4 {
            continue;
        }
        let band = SPANS[i].band;
        let faint = !inp.busy[i] && SPANS[i].kind == SpanKind::Main && inp.busy.iter().any(|&b| b);
        for (k, (ch, f)) in layout::span_channels(i).enumerate() {
            let Some(a) = lay.angle_of(f as f32) else {
                continue;
            };
            if !dense(i) {
                out.push(Shape::line_segment(
                    [geo.point(geo.r_in - 4.0, a), geo.point(geo.r_in - 1.0, a)],
                    Stroke::new(1.0, tick_color),
                ));
            }
            let own = inp.own == Some((band, ch));
            let (font, color) = if own {
                (theme::semibold(size + 0.5), pal.accent)
            } else if faint {
                (
                    FontId::proportional(size),
                    pal.text_faint.gamma_multiply(0.6),
                )
            } else {
                (FontId::proportional(size), pal.text_faint)
            };
            let g = painter.layout_no_wrap(ch.to_string(), font, color);
            ticks.push(Tick {
                ch,
                angle: a,
                prio: if own {
                    0
                } else {
                    labels::tick_prio(band, ch, k, faint)
                },
                width: g.size().x,
            });
            galleys.push(g);
        }
    }
    let kept = labels::thin(&ticks, r_label, 5.0);
    for &k in &kept {
        let a = ticks[k].angle;
        out.push(Shape::line_segment(
            [geo.point(geo.r_in - 4.0, a), geo.point(geo.r_in - 1.0, a)],
            Stroke::new(1.0, tick_color),
        ));
        out.push(
            Label::centered(
                galleys[k].clone(),
                geo.point(r_label, a),
                labels::tangential(a),
            )
            .shape(1.0),
        );
    }
    kept.len()
}

/// The scan pulse `t` seconds after a scan completed: a light wedge that
/// sweeps once around the track; `None` when it is over.
pub fn pulse(geo: &Geometry, t: f32, pal: &Pal) -> Option<Shape> {
    let p = t / PULSE_SECS;
    if !(0.0..1.0).contains(&p) {
        return None;
    }
    let head = ease(p) * (TAU + PULSE_TAIL);
    let fade = if p > 0.75 { (1.0 - p) / 0.25 } else { 1.0 };
    let peak = if pal.dark { 0.10 } else { 0.08 } * fade;
    const N: usize = 28;
    let mut mesh = Mesh::default();
    for k in 0..=N {
        let s = k as f32 / N as f32;
        let a = head - s * PULSE_TAIL;
        let alpha = if (0.0..=TAU).contains(&a) {
            peak * (1.0 - s).powf(1.6)
        } else {
            0.0
        };
        let color = pal.accent.gamma_multiply(alpha);
        mesh.colored_vertex(geo.point(geo.r_in, a), color);
        mesh.colored_vertex(geo.point(geo.r_out, a), color);
    }
    for k in 0..N as u32 {
        let i = 2 * k;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
    Some(Shape::mesh(mesh))
}

/// The advice card's hovered candidate: a light wedge over its range
/// (drawn under the hills) and its outline (`over`: drawn over them, so
/// it shows in a crowded sector too).
pub fn candidate(
    geo: &Geometry,
    lay: &Layout,
    (band, r): (Band, FreqRange),
    pal: &Pal,
    over: bool,
) -> Vec<Shape> {
    let (Some(a0), Some(a1)) = (
        lay.angle_in(band, r.lo_mhz as f32),
        lay.angle_in(band, r.hi_mhz as f32),
    ) else {
        return Vec::new();
    };
    if !over {
        let mut mesh = Mesh::default();
        annulus(
            &mut mesh,
            geo.center,
            (a0, a1),
            (geo.r_in, geo.r_out),
            pal.accent
                .gamma_multiply(if pal.dark { 0.16 } else { 0.12 }),
        );
        return vec![Shape::mesh(mesh)];
    }
    let stroke = Stroke::new(1.6, pal.accent);
    let mut outline = arc_points(geo.center, (a0, a1), geo.r_out + 3.0);
    let mut inner = arc_points(geo.center, (a0, a1), geo.r_in);
    inner.reverse();
    outline.extend(inner);
    vec![Shape::closed_line(outline, stroke)]
}

/// One line of the center disc.
pub struct DiscLine {
    pub text: String,
    pub font: FontId,
    pub color: Color32,
    /// The line is left out on a disc smaller than this.
    pub min_r: f32,
    /// Extra space above the line, points.
    pub space: f32,
    /// Too wide: shrink the font (numbers read better smaller than cut)
    /// instead of shortening the text.
    pub shrink: bool,
    /// A shorter wording tried before the text is cut (a small disc).
    pub short: Option<String>,
}

/// Paints the center disc with its lines, centered vertically, each
/// shortened to the chord of the circle where it sits.
pub fn center_disc(
    painter: &egui::Painter,
    geo: &Geometry,
    pal: &Pal,
    lines: &[DiscLine],
    hovered: bool,
) {
    let r = geo.r_disc;
    let c = geo.center;
    painter.circle_filled(
        c + egui::vec2(0.0, 1.5),
        r + 0.5,
        pal.shadow.gamma_multiply(0.55),
    );
    let fill = if hovered { pal.disc_hover } else { pal.disc };
    painter.circle(c, r, fill, Stroke::new(1.0, pal.border));
    let shown: Vec<&DiscLine> = lines.iter().filter(|l| r >= l.min_r).collect();
    let heights: Vec<f32> = shown
        .iter()
        .map(|l| painter.fonts_mut(|f| f.row_height(&l.font)))
        .collect();
    let total: f32 = shown
        .iter()
        .zip(&heights)
        .map(|(l, h)| h + l.space)
        .sum::<f32>()
        - shown.first().map_or(0.0, |l| l.space);
    let mut y = c.y - total * 0.5;
    for (k, (l, h)) in shown.iter().zip(&heights).enumerate() {
        if k > 0 {
            y += l.space;
        }
        // The narrowest chord over the line's height.
        let dy = (y - c.y).abs().max((y + h - c.y).abs());
        let chord = 2.0 * (r * r - dy * dy).max(0.0).sqrt() - 12.0;
        let fitted = if l.shrink {
            let g = painter.layout_no_wrap(l.text.clone(), l.font.clone(), l.color);
            if g.size().x <= chord {
                Some(g)
            } else {
                let k = (chord / g.size().x.max(1.0)).max(0.55);
                let font = FontId::new(l.font.size * k, l.font.family.clone());
                Some(painter.layout_no_wrap(l.text.clone(), font, l.color))
            }
        } else {
            // A little smaller before it is cut.
            let font = FontId::new(l.font.size * 0.88, l.font.family.clone());
            let full = painter.layout_no_wrap(l.text.clone(), l.font.clone(), l.color);
            if full.size().x <= chord {
                Some(full)
            } else {
                let text = match &l.short {
                    Some(short) => {
                        let g = painter.layout_no_wrap(short.clone(), font.clone(), l.color);
                        if g.size().x <= chord {
                            Some(short)
                        } else {
                            None
                        }
                    }
                    None => None,
                }
                .unwrap_or(&l.text);
                labels::fit_text(painter, None, text, &font, l.color, chord.max(0.0), 3)
            }
        };
        if let Some(g) = fitted {
            painter.galley(
                Pos2::new(c.x - g.size().x * 0.5, y),
                g,
                Color32::PLACEHOLDER,
            );
        }
        y += h;
    }
}
