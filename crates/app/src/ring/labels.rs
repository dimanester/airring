//! Text on the ring: the network names at the hills' peaks and the
//! channel numbers of the inner scale.
//!
//! **Names** are tangential (along the circle, flipped on the lower half
//! so they never read upside down), shortened with "…" to the room they
//! have, and placed greedily: the selected and the hovered access point,
//! the connected one, then by RSSI, strongest first. A name sits inside its
//! hill just under the top when the hill is tall enough, else just above
//! the top when that stays inside the ring; hidden networks, stale and
//! filtered-out access points get none. A label is kept only when its
//! *polar box* (the angle and radius interval that contains its rotated
//! rectangle, see [`Slot`]) is disjoint from every label placed before, so
//! labels never overlap. No names on a small ring
//! ([`NAMES_MIN_R_OUT`]).
//!
//! **Channel numbers** (see [`thin`]): every 2.4 GHz channel when there is
//! room (1, 6 and 11 first), in 5 and 6 GHz the 20 MHz channels with the
//! first of each sub-band first, then the starts of 160/80/40 MHz blocks;
//! a number that would come closer than its half-width plus a gap to one
//! already placed is left out.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Galley, Pos2, Shape, epaint::TextShape, text::LayoutJob,
};

use crate::theme;

use super::geometry::Geometry;

/// Names are drawn only on a ring at least this large (outer radius).
pub const NAMES_MIN_R_OUT: f32 = 115.0;
/// Font size of the names.
pub const NAME_SIZE: f32 = 11.5;
/// Longest a name label gets, points.
pub const NAME_MAX_W: f32 = 150.0;

/// One placed label: the galley's top-left corner, the galley and its
/// rotation around that corner.
#[derive(Clone, Debug)]
pub struct Label {
    pub pos: Pos2,
    pub galley: Arc<Galley>,
    pub angle: f32,
}

impl Label {
    /// A label whose text is centered on `c`, rotated by `rot`.
    pub fn centered(galley: Arc<Galley>, c: Pos2, rot: f32) -> Label {
        let (s, co) = rot.sin_cos();
        let (hw, hh) = (galley.size().x * 0.5, galley.size().y * 0.5);
        let pos = Pos2::new(c.x - hw * co + hh * s, c.y - hw * s - hh * co);
        Label {
            pos,
            galley,
            angle: rot,
        }
    }

    /// The label's shape at opacity `alpha`.
    pub fn shape(&self, alpha: f32) -> Shape {
        Shape::Text(
            TextShape::new(self.pos, self.galley.clone(), Color32::PLACEHOLDER)
                .with_angle(self.angle)
                .with_opacity_factor(alpha.clamp(0.0, 1.0)),
        )
    }
}

/// The upright tangential rotation at angle `a` (text along the circle,
/// flipped on the lower half).
pub fn tangential(a: f32) -> f32 {
    let a = a.rem_euclid(TAU);
    if a > TAU * 0.25 && a < TAU * 0.75 {
        a - PI
    } else {
        a
    }
}

/// Lays out `text` (with an optional leading icon glyph) shortened with
/// "…" to at most `max_w` points; `None` when fewer than `min_chars`
/// characters would be left.
pub fn fit_text(
    painter: &egui::Painter,
    glyph: Option<&str>,
    text: &str,
    font: &FontId,
    color: Color32,
    max_w: f32,
    min_chars: usize,
) -> Option<Arc<Galley>> {
    let job = |t: &str| {
        let mut job = LayoutJob::default();
        if let Some(g) = glyph {
            job.append(
                g,
                0.0,
                egui::TextFormat::simple(theme::icon_font(font.size - 0.5), color),
            );
            if !t.is_empty() {
                job.append(t, 4.0, egui::TextFormat::simple(font.clone(), color));
            }
        } else {
            job.append(t, 0.0, egui::TextFormat::simple(font.clone(), color));
        }
        painter.layout_job(job)
    };
    let full = job(text);
    if full.size().x <= max_w {
        return Some(full);
    }
    let chars: Vec<char> = text.chars().collect();
    let per = full.size().x / chars.len().max(1) as f32;
    let mut n = ((max_w / per.max(1.0)) as usize).min(chars.len().saturating_sub(1));
    while n >= min_chars.max(1) {
        let mut s: String = chars[..n].iter().collect::<String>().trim_end().to_string();
        s.push('…');
        let g = job(&s);
        if g.size().x <= max_w {
            return Some(g);
        }
        n -= 1;
    }
    None
}

/// The polar box of a tangential label: the angle and radius intervals
/// that contain its rectangle (`w` × `h` centered at radius `r` on angle
/// `a`), padded. Two labels whose boxes are disjoint do not overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// Center angle and half-width (radians).
    pub a: f32,
    pub half: f32,
    /// Radius interval.
    pub r0: f32,
    pub r1: f32,
}

/// Gap kept between two labels, points.
const LABEL_PAD: f32 = 2.0;

impl Slot {
    /// The box of a `w` × `h` label centered at radius `r` on angle `a`.
    pub fn of(a: f32, r: f32, w: f32, h: f32) -> Slot {
        let inner = (r - h * 0.5 - LABEL_PAD).max(1.0);
        let outer = ((r + h * 0.5).powi(2) + (w * 0.5).powi(2)).sqrt() + LABEL_PAD;
        let half = ((w * 0.5 + LABEL_PAD) / inner).atan();
        Slot {
            a,
            half,
            r0: inner,
            r1: outer,
        }
    }

    /// The box of a `w` × `h` radial label centered at radius `r` on
    /// angle `a`.
    pub fn radial(a: f32, r: f32, w: f32, h: f32) -> Slot {
        let inner = (r - w * 0.5 - LABEL_PAD).max(1.0);
        let outer = ((r + w * 0.5).powi(2) + (h * 0.5).powi(2)).sqrt() + LABEL_PAD;
        let half = ((h * 0.5 + LABEL_PAD) / inner).atan();
        Slot {
            a,
            half,
            r0: inner,
            r1: outer,
        }
    }

    /// Whether two boxes intersect.
    pub fn hits(&self, o: &Slot) -> bool {
        let d = (self.a - o.a).rem_euclid(TAU);
        let d = d.min(TAU - d);
        d < self.half + o.half && self.r0 < o.r1 && o.r0 < self.r1
    }
}

/// How a name runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orient {
    /// Along the circle, centered at `r`.
    Tangential,
    /// Along the radius, ending at `r` (just under the top).
    Radial,
}

/// Where a name may go on a hill: its peak angle, a radius (see
/// [`Orient`]), the widest the label may be there and the orientation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NameSpot {
    pub a: f32,
    pub r: f32,
    pub max_w: f32,
    pub orient: Orient,
}

impl NameSpot {
    /// The label's center radius and rotation, and its box, for a galley
    /// of `w` × `h`.
    pub fn place(&self, w: f32, h: f32) -> (f32, f32, Slot) {
        match self.orient {
            Orient::Tangential => (self.r, tangential(self.a), Slot::of(self.a, self.r, w, h)),
            Orient::Radial => {
                let rc = self.r - w * 0.5;
                (rc, radial(self.a), Slot::radial(self.a, rc, w, h))
            }
        }
    }
}

/// The spot for a tangential name of height `h` on a hill whose top is
/// at `r_peak` over the angles `t0..t1` (feet `b0..b1`): inside just
/// under the top when the hill is tall enough, else just above the top
/// when that stays inside the ring.
pub fn name_spot(
    geo: &Geometry,
    (b0, t0, t1, b1): (f32, f32, f32, f32),
    r_peak: f32,
    h: f32,
) -> Option<NameSpot> {
    let a = (t0 + t1) * 0.5;
    // Halfway down the flanks.
    let span = (t1 - t0) + 0.5 * ((t0 - b0) + (b1 - t1));
    let orient = Orient::Tangential;
    if r_peak - geo.r_in >= h + 8.0 {
        let r = r_peak - h * 0.5 - 3.0;
        let max_w = (span * (r - h * 0.5) - 6.0).min(NAME_MAX_W);
        return (max_w >= 24.0).then_some(NameSpot {
            a,
            r,
            max_w,
            orient,
        });
    }
    let r = r_peak + h * 0.5 + 3.0;
    if r + h * 0.5 > geo.r_out - 1.0 {
        return None;
    }
    let max_w = (span * r * 1.3).clamp(40.0, NAME_MAX_W);
    Some(NameSpot {
        a,
        r,
        max_w,
        orient,
    })
}

/// The spot for a radial name of height `h` inside a hill: from just
/// above the track to just under the top, where the top is at least as
/// wide as the text is high.
pub fn radial_spot(
    geo: &Geometry,
    (b0, t0, t1, b1): (f32, f32, f32, f32),
    r_peak: f32,
    h: f32,
) -> Option<NameSpot> {
    let a = (t0 + t1) * 0.5;
    let len = r_peak - geo.r_in - 8.0;
    let span = (t1 - t0) + 0.5 * ((t0 - b0) + (b1 - t1));
    let thick = span * (geo.r_in + 4.0);
    (len >= 30.0 && thick >= h + 2.0).then_some(NameSpot {
        a,
        r: r_peak - 4.0,
        max_w: len.min(NAME_MAX_W),
        orient: Orient::Radial,
    })
}

/// The rotation of a radial label at angle `a`: reading outward on the
/// right half, inward on the left (never upside down).
pub fn radial(a: f32) -> f32 {
    if a.rem_euclid(TAU) >= PI {
        a + PI / 2.0
    } else {
        a - PI / 2.0
    }
}

/// Places boxes greedily in the given order: index `i` is kept when its
/// box hits none kept before. Returns the kept indices (the reference
/// rule the ring's label pass follows; tests check it).
#[cfg(test)]
pub fn place(slots: &[Slot]) -> Vec<usize> {
    let mut kept: Vec<usize> = Vec::new();
    for (i, s) in slots.iter().enumerate() {
        if kept.iter().all(|&k| !slots[k].hits(s)) {
            kept.push(i);
        }
    }
    kept
}

/// A channel number candidate of the scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    pub ch: u16,
    pub angle: f32,
    /// Lower = placed first.
    pub prio: u8,
    /// Width of the number, points.
    pub width: f32,
}

/// The priority of a channel number on the scale: `k` is its position
/// among the 20 MHz channels of its sub-band (0 = the first); `quiet`: no
/// access point uses the sub-band (its numbers yield to those of busy
/// ones).
pub fn tick_prio(band: airring_core::types::Band, ch: u16, k: usize, quiet: bool) -> u8 {
    use airring_core::types::Band;
    let base = match band {
        Band::G2_4 => {
            if matches!(ch, 1 | 6 | 11) {
                0
            } else {
                1
            }
        }
        _ if band == Band::G6 && ch == 2 => 9,
        _ if k == 0 => 0,
        // Starts of 320/160/80/40 MHz blocks before the rest.
        _ => 1 + 5u8.saturating_sub(k.trailing_zeros().min(5) as u8),
    };
    if quiet { base + 3 } else { base }
}

/// The ticks kept on the scale at radius `r`: greedy by priority, then
/// angle; a number keeps its half-width plus `gap` points from every
/// number kept before. Returns the kept indices, ascending by angle.
pub fn thin(ticks: &[Tick], r: f32, gap: f32) -> Vec<usize> {
    let mut order: Vec<usize> = (0..ticks.len()).collect();
    order.sort_by(|&a, &b| {
        ticks[a]
            .prio
            .cmp(&ticks[b].prio)
            .then(ticks[a].angle.total_cmp(&ticks[b].angle))
    });
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        let t = &ticks[i];
        let clear = kept.iter().all(|&k| {
            let o = &ticks[k];
            let d = (t.angle - o.angle).rem_euclid(TAU);
            d.min(TAU - d) * r >= (t.width + o.width) * 0.5 + gap
        });
        if clear {
            kept.push(i);
        }
    }
    kept.sort_by(|&a, &b| ticks[a].angle.total_cmp(&ticks[b].angle));
    kept
}
