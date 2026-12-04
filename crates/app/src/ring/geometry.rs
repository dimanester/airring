//! Ring geometry: radii, polar coordinates, the RSSI → radius map, the
//! shape of a hill and the hit test.
//!
//! Angles run clockwise from 12 o'clock. From the center out: the disc,
//! the channel scale (numbers and ticks, left out on a small ring), the
//! inner track `r_in` (−95 dBm, the hills' base) and the outer edge
//! `r_out` (−30 dBm); band rims and names sit just outside.
//!
//! **Level.** The radius of an RSSI is `r_in + (r_out − r_in) · f(x)` with
//! `x` the linear fraction between −95 and −30 dBm and `f(x) = x^0.75`, a
//! gentle curve that gives the weak end more room so an access point at
//! −88 dBm is still a visible hill.
//!
//! **Hills.** An occupied range `[lo, hi]` of width `w` is a polar
//! trapezoid: a flat top over the range at the RSSI's radius, flanks of
//! `w/8` on each side down to the inner track (a spectral mask), shaped
//! with a soft shoulder (`sin(u·π/2)`), so the top corners round off
//! while the feet stay sharp. A flank stays inside the span its top edge
//! is in: where it would run over a span join (into a sub-band folded to
//! its minimum, a closed extra span, a neighbor at another scale) or a
//! band edge, it is clipped there and the hill ends in a straight radial
//! edge, instead of a shoulder sweeping out into the next span as a
//! hook.
//!
//! **Hit test.** The app keeps an index from 5 MHz buckets to the hills
//! whose base touches them; the pointer's angle gives a frequency, the
//! bucket gives the candidates, and [`pick`] takes the one whose outline
//! is nearest above the pointer (a weak hill inside a strong one wins
//! where the pointer is over the weak one), or within a few points above
//! an outline.

use std::f32::consts::{FRAC_PI_2, TAU};

use airring_core::types::{Band, FreqRange};
use eframe::egui::{Pos2, Rect, vec2};

use super::layout::Layout;

/// Weakest level drawn (at the inner track), dBm.
pub const RSSI_MIN: f32 = -95.0;
/// Strongest level drawn (at the outer edge), dBm.
pub const RSSI_MAX: f32 = -30.0;
/// The exponent of the level curve.
pub const LEVEL_GAMMA: f32 = 0.75;
/// Below this outer radius the channel scale is left out (M2's rule).
pub const SCALE_MIN_R_OUT: f32 = 130.0;
/// The inner track as a fraction of the outer radius.
pub const R_IN_FRAC: f32 = 0.42;
/// Room outside the outer edge for the band rims and names, points.
pub const OUTSIDE: f32 = 26.0;
/// The least height of a hill, points (a −95 dBm access point shows).
pub const MIN_HILL_PX: f32 = 3.0;
/// How far above an outline the pointer still hits it, points.
pub const HIT_SLACK: f32 = 3.0;

/// The linear fraction of an RSSI between −95 and −30 dBm.
pub fn rssi_frac(rssi: f32) -> f32 {
    ((rssi - RSSI_MIN) / (RSSI_MAX - RSSI_MIN)).clamp(0.0, 1.0)
}

/// The radial fraction (0 = inner track, 1 = outer edge) of an RSSI.
pub fn level_frac(rssi: f32) -> f32 {
    rssi_frac(rssi).powf(LEVEL_GAMMA)
}

/// The RSSI at a radial fraction (the inverse of [`level_frac`]).
#[cfg(test)]
pub fn rssi_at_frac(y: f32) -> f32 {
    RSSI_MIN + y.clamp(0.0, 1.0).powf(1.0 / LEVEL_GAMMA) * (RSSI_MAX - RSSI_MIN)
}

/// The point at `angle` (from 12 o'clock, clockwise) and `radius`.
pub fn polar(center: Pos2, angle: f32, radius: f32) -> Pos2 {
    let (s, c) = angle.sin_cos();
    center + vec2(s, -c) * radius
}

/// Where the ring is drawn this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub center: Pos2,
    /// The inner track (−95 dBm, the hills' base).
    pub r_in: f32,
    /// The outer edge (−30 dBm).
    pub r_out: f32,
    /// The center disc.
    pub r_disc: f32,
    /// The channel scale is drawn (a ring of at least
    /// [`SCALE_MIN_R_OUT`]).
    pub scale: bool,
    /// The width of the scale between the disc and the track, points.
    pub scale_w: f32,
}

impl Geometry {
    /// The geometry of a rect.
    pub fn new(rect: Rect) -> Geometry {
        let side = rect.width().min(rect.height());
        let r_out = (side * 0.5 - OUTSIDE).max(40.0);
        let r_in = r_out * R_IN_FRAC;
        let scale = r_out >= SCALE_MIN_R_OUT;
        // The scale takes the room between the disc and the track; a small
        // ring gives it to the disc.
        let scale_w = if scale {
            (r_out * 0.09).clamp(13.0, 22.0)
        } else {
            0.0
        };
        let r_disc = (r_in - scale_w - 4.0).max(12.0);
        Geometry {
            center: rect.center(),
            r_in,
            r_out,
            r_disc,
            scale,
            scale_w,
        }
    }

    /// The radius of an RSSI.
    pub fn radius_of(&self, rssi: f32) -> f32 {
        (self.r_in + (self.r_out - self.r_in) * level_frac(rssi)).max(self.r_in + MIN_HILL_PX)
    }

    /// The point at radius `r` and angle `a`.
    pub fn point(&self, r: f32, a: f32) -> Pos2 {
        polar(self.center, a, r)
    }

    /// Radius and clockwise angle from 12 o'clock (`0..TAU`) of a point.
    pub fn polar_of(&self, p: Pos2) -> (f32, f32) {
        let d = p - self.center;
        (d.length(), d.x.atan2(-d.y).rem_euclid(TAU))
    }
}

/// The shape of one hill over one occupied range: the angles of its feet
/// (`b0`, `b1`) and of its flat top (`t0`, `t1`), and the radius of the
/// top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HillPart {
    pub b0: f32,
    pub t0: f32,
    pub t1: f32,
    pub b1: f32,
    pub r_peak: f32,
}

/// The flank of a range of `w` MHz on each side, MHz.
pub fn flank_mhz(w: u32) -> f32 {
    w as f32 / 8.0
}

/// A range widened by its flanks, MHz (for the hit index).
pub fn base_range(r: FreqRange) -> (f32, f32) {
    let f = flank_mhz(r.hi_mhz.saturating_sub(r.lo_mhz));
    (r.lo_mhz as f32 - f, r.hi_mhz as f32 + f)
}

/// The soft shoulder of a flank: 0 at the foot, 1 at the top.
fn shoulder(u: f32) -> f32 {
    (u.clamp(0.0, 1.0) * FRAC_PI_2).sin()
}

impl HillPart {
    /// The hill of `range` in `band` with its top at `r_peak`; `None` when
    /// the band is not shown.
    pub fn of(layout: &Layout, band: Band, range: FreqRange, r_peak: f32) -> Option<HillPart> {
        let (lo, hi) = (range.lo_mhz as f32, range.hi_mhz as f32);
        let (f0, f1) = base_range(range);
        // The flanks stop at the edges of the spans the top's edges are
        // in (see the module docs).
        let (s0, _) = layout.span_edges(band, lo, true).unwrap_or((f0, f1));
        let (_, s1) = layout.span_edges(band, hi, false).unwrap_or((f0, f1));
        Some(HillPart {
            b0: layout.angle_in(band, f0.max(s0))?,
            t0: layout.angle_in(band, lo)?,
            t1: layout.angle_in(band, hi)?,
            b1: layout.angle_in(band, f1.min(s1))?,
            r_peak,
        })
    }

    /// The outline's radius at angle `a` (`r_in` at the feet), `None`
    /// outside the hill.
    pub fn r_at(&self, a: f32, r_in: f32) -> Option<f32> {
        if a < self.b0 || a > self.b1 {
            return None;
        }
        let h = self.r_peak - r_in;
        let t = if a < self.t0 {
            shoulder((a - self.b0) / (self.t0 - self.b0).max(1e-6))
        } else if a > self.t1 {
            shoulder((self.b1 - a) / (self.b1 - self.t1).max(1e-6))
        } else {
            1.0
        };
        Some(r_in + h * t)
    }

    /// The angle of the middle of the top.
    pub fn peak_angle(&self) -> f32 {
        (self.t0 + self.t1) * 0.5
    }

    /// The angles to sample the outline at: about every 3 points along the
    /// top, plus the corners exactly.
    pub fn samples(&self) -> Vec<f32> {
        let span = (self.b1 - self.b0).max(0.0);
        let n = ((span * self.r_peak) / 3.0).ceil().clamp(6.0, 480.0) as usize;
        let mut out: Vec<f32> = (0..=n)
            .map(|k| self.b0 + span * k as f32 / n as f32)
            .collect();
        out.extend([self.t0, self.t1]);
        out.sort_by(f32::total_cmp);
        out.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        out
    }
}

/// Picks the hill under a pointer at radius `r` and angle `a` among
/// `cands` (index, part): the one whose outline is nearest above the
/// pointer, or at most [`HIT_SLACK`] points below it (the pointer just
/// outside the outline). Ties go to the later candidate (drawn on top).
pub fn pick<'a>(
    cands: impl IntoIterator<Item = (usize, &'a HillPart)>,
    a: f32,
    r: f32,
    r_in: f32,
) -> Option<usize> {
    if r < r_in - 1.0 {
        return None;
    }
    let mut best: Option<(f32, usize)> = None;
    for (i, part) in cands {
        let Some(edge) = part.r_at(a, r_in) else {
            continue;
        };
        let d = edge - r;
        if d < -HIT_SLACK {
            continue;
        }
        // Inside: the distance to the outline above; just outside: a
        // little worse than the same distance inside.
        let score = if d >= 0.0 { d } else { -d * 1.5 };
        if best.is_none_or(|(s, _)| score <= s) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}
