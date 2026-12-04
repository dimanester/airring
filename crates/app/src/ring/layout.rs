//! The band sector layout: where every frequency sits on the circle.
//!
//! Angles run clockwise from 12 o'clock (`0..TAU`). The circle holds the
//! visible bands in frequency order (2.4, 5, 6 GHz), separated by small
//! gaps, with a wider gap at 12 o'clock (the level scale's place). Each
//! band is a run of *spans*: frequency intervals mapped linearly onto
//! angle intervals, contiguous inside the band, so the mapping is
//! piecewise linear, monotonic and continuous within a band.
//!
//! * **Band shares.** 6 GHz takes a share that follows its activity
//!   ([`six_share`]): [`SIX_MIN`] of the usable circle when it holds one
//!   access point (or none, with the setting on Always), growing towards
//!   [`SIX_MAX`] the busier it is next to the other two bands. 2.4 and
//!   5 GHz share the rest 35 : 65, so 2.4 GHz keeps a fair share although
//!   it is narrow in MHz. A band chip shows one band on the whole circle.
//! * **Spans.** 5 GHz is split into its sub-bands (U-NII-1 36–48, U-NII-2
//!   52–64, U-NII-2e 100–144, U-NII-3 149–177) and 6 GHz into U-NII-5 to
//!   U-NII-8, with the wide U-NII-5 (500 MHz) in three 160 MHz pieces so
//!   its empty parts fold away too; the rarely used ranges (5 GHz channel
//!   32, channels 68–96, 2.4 GHz channel 14) are *extra* spans that take
//!   no room unless an access point uses them.
//! * **Activity.** A band where nothing is heard maps its spans by MHz.
//!   Otherwise a span without access points shrinks to a minimum slice
//!   ([`MIN_SLICE`] of the band, enough for its first channel number), and
//!   busy spans share the rest in proportion to their activity (access
//!   points overlapping them, each counted by the share of its spectrum
//!   inside the span) plus a little room per channel.
//!
//! Everything here is pure: [`Layout::compute`] from an [`Activity`], the
//! mappings both ways, and [`Layout::lerp`] for the 0.3 s animation when
//! the activity or the visible bands change (spans of a band that goes
//! away shrink to nothing at its place).

use std::f32::consts::TAU;

use airring_core::chan;
use airring_core::types::{Band, FreqRange};

use crate::settings::BandFilter;

/// The gap at 12 o'clock (radians).
pub const TOP_GAP: f32 = 9.0 * std::f32::consts::PI / 180.0;
/// The gap between two bands (radians).
pub const BAND_GAP: f32 = 3.5 * std::f32::consts::PI / 180.0;
/// How long a layout change takes, seconds.
pub const LAYOUT_SECS: f32 = 0.3;
/// The share of its band an empty main span keeps.
pub const MIN_SLICE: f32 = 0.05;
/// Room per 20 MHz of a busy span, in "access points".
const ROOM_PER_CHANNEL: f32 = 0.5;
/// The share of the usable circle 6 GHz takes with one access point (or
/// none, when the setting says Always).
pub const SIX_MIN: f32 = 0.12;
/// The most 6 GHz takes, however busy.
pub const SIX_MAX: f32 = 0.40;
/// 2.4 GHz's part of what 2.4 and 5 GHz share.
const SHARE_2_4: f32 = 0.35;

/// Whether a span always shows or only when used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    /// A sub-band: shrinks to [`MIN_SLICE`] when empty.
    Main,
    /// A rarely used range: no room unless an access point uses it.
    Extra,
}

/// One span of the layout: a band's frequency interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanDef {
    pub band: Band,
    /// Lower edge, MHz.
    pub lo: u32,
    /// Upper edge, MHz.
    pub hi: u32,
    pub kind: SpanKind,
    /// The span continues the previous one's sub-band (a piece of
    /// U-NII-5): no hairline between them.
    pub piece: bool,
}

const fn span(band: Band, lo: u32, hi: u32, kind: SpanKind) -> SpanDef {
    SpanDef {
        band,
        lo,
        hi,
        kind,
        piece: false,
    }
}

const fn piece(band: Band, lo: u32, hi: u32) -> SpanDef {
    SpanDef {
        band,
        lo,
        hi,
        kind: SpanKind::Main,
        piece: true,
    }
}

/// Number of spans.
pub const N_SPANS: usize = 14;

/// Every span, ascending by frequency (and so by angle).
pub const SPANS: [SpanDef; N_SPANS] = [
    // 2.4 GHz: channels 1–13, then channel 14 (Japan, 802.11b only).
    span(Band::G2_4, 2400, 2483, SpanKind::Main),
    span(Band::G2_4, 2483, 2500, SpanKind::Extra),
    // 5 GHz: channel 32, U-NII-1, U-NII-2, channels 68–96, U-NII-2e,
    // U-NII-3 (with U-NII-4 up to channel 177).
    span(Band::G5, 5150, 5170, SpanKind::Extra),
    span(Band::G5, 5170, 5250, SpanKind::Main),
    span(Band::G5, 5250, 5330, SpanKind::Main),
    span(Band::G5, 5330, 5490, SpanKind::Extra),
    span(Band::G5, 5490, 5730, SpanKind::Main),
    span(Band::G5, 5730, 5895, SpanKind::Main),
    // 6 GHz: U-NII-5 in three 160 MHz pieces (channels 1–29, 33–61,
    // 65–93), then U-NII-6 to U-NII-8.
    span(Band::G6, 5925, 6105, SpanKind::Main),
    piece(Band::G6, 6105, 6265),
    piece(Band::G6, 6265, 6425),
    span(Band::G6, 6425, 6525, SpanKind::Main),
    span(Band::G6, 6525, 6875, SpanKind::Main),
    span(Band::G6, 6875, 7125, SpanKind::Main),
];

/// The index of a band (`Band::ALL` order).
pub fn band_index(b: Band) -> usize {
    match b {
        Band::G2_4 => 0,
        Band::G5 => 1,
        Band::G6 => 2,
    }
}

/// The DFS range of 5 GHz (channels 52–144), MHz.
pub const DFS: FreqRange = FreqRange {
    lo_mhz: 5250,
    hi_mhz: 5730,
};

/// Which bands the ring shows: the band chip's one, or with "All" 2.4 and
/// 5 GHz plus 6 GHz when it is allowed (`six`: the setting is not Never)
/// and either the setting says Always or a 6 GHz access point is in the
/// view (the adapter's 6 GHz hint alone does not open the sector).
pub fn bands_shown(chip: BandFilter, six: bool, six_always: bool, has_six: bool) -> [bool; 3] {
    match chip.band() {
        Some(b) => {
            let mut v = [false; 3];
            v[band_index(b)] = true;
            v
        }
        None => [true, true, six && (six_always || has_six)],
    }
}

/// What a layout is computed from: the visible bands and the activity of
/// every span.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub bands: [bool; 3],
    /// Access points per span (each counted by the share of its spectrum
    /// inside the span).
    pub load: [f32; N_SPANS],
}

impl Activity {
    /// No activity yet on `bands`.
    pub fn new(bands: [bool; 3]) -> Activity {
        Activity {
            bands,
            load: [0.0; N_SPANS],
        }
    }

    /// Counts one occupied range of an access point whose ranges cover
    /// `total_mhz` in all.
    pub fn add(&mut self, r: FreqRange, total_mhz: u32) {
        let total = total_mhz.max(1) as f32;
        for (i, s) in SPANS.iter().enumerate() {
            let lo = r.lo_mhz.max(s.lo);
            let hi = r.hi_mhz.min(s.hi);
            if hi > lo {
                self.load[i] += (hi - lo) as f32 / total;
            }
        }
    }
}

/// The angles of every span (`a0 <= a1`, ascending); the spans of a band
/// that is not shown have no width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub spans: [(f32, f32); N_SPANS],
}

/// The share of the usable circle 6 GHz takes next to other bands:
/// [`SIX_MIN`] with one access point or none, then growing with every
/// further one, the faster the quieter the other bands are (half way to
/// [`SIX_MAX`] at a quarter of their access points), so a lone 6 GHz
/// network does not take a quarter of the ring and a busy 6 GHz band
/// gets room for its hills.
pub fn six_share(act: &Activity) -> f32 {
    let load = |band: Band| -> f32 {
        SPANS
            .iter()
            .zip(act.load.iter())
            .filter(|(s, _)| s.band == band)
            .map(|(_, l)| l)
            .sum()
    };
    let six = load(Band::G6);
    let others = load(Band::G2_4) + load(Band::G5);
    let more = (six - 1.0).max(0.0);
    let half = (others / 4.0).max(2.0);
    SIX_MIN + (SIX_MAX - SIX_MIN) * more / (more + half)
}

/// Angle shares of the visible bands (2.4, 5, 6 GHz order).
fn shares(act: &Activity, bands: [bool; 3]) -> [f32; 3] {
    let [a, b, c] = bands;
    if u8::from(a) + u8::from(b) + u8::from(c) == 1 {
        return [
            f32::from(u8::from(a)),
            f32::from(u8::from(b)),
            f32::from(u8::from(c)),
        ];
    }
    let six = if c { six_share(act) } else { 0.0 };
    let rest = 1.0 - six;
    match (a, b) {
        (true, true) => [rest * SHARE_2_4, rest * (1.0 - SHARE_2_4), six],
        (true, false) => [rest, 0.0, six],
        _ => [0.0, rest, six],
    }
}

impl Layout {
    /// The layout of an activity (see the module docs). No visible band
    /// at all is drawn as 2.4 and 5 GHz.
    pub fn compute(act: &Activity) -> Layout {
        let bands = if act.bands.iter().any(|&b| b) {
            act.bands
        } else {
            [true, true, false]
        };
        let n = bands.iter().filter(|&&b| b).count();
        let usable = TAU - TOP_GAP - BAND_GAP * (n as f32 - 1.0);
        let share = shares(act, bands);
        let mut spans = [(0.0, 0.0); N_SPANS];
        let mut a = TOP_GAP * 0.5;
        let mut placed = 0;
        for band in Band::ALL {
            let bi = band_index(band);
            let idx: Vec<usize> = (0..N_SPANS).filter(|&i| SPANS[i].band == band).collect();
            if !bands[bi] {
                for &i in &idx {
                    spans[i] = (a, a);
                }
                continue;
            }
            if placed > 0 {
                a += BAND_GAP;
            }
            placed += 1;
            let total = usable * share[bi];
            let mhz = |i: usize| (SPANS[i].hi - SPANS[i].lo) as f32 / 20.0;
            let busy = idx.iter().any(|&i| act.load[i] > 0.0);
            // Fixed slices of empty main spans, the rest by weight.
            let mut fixed = 0.0;
            let mut weights = vec![0.0; idx.len()];
            for (k, &i) in idx.iter().enumerate() {
                let load = act.load[i];
                if !busy {
                    if SPANS[i].kind == SpanKind::Main {
                        weights[k] = mhz(i);
                    }
                } else if load > 0.0 {
                    weights[k] = load + ROOM_PER_CHANNEL * mhz(i);
                } else if SPANS[i].kind == SpanKind::Main {
                    fixed += MIN_SLICE;
                }
            }
            let wsum: f32 = weights.iter().sum::<f32>().max(1e-6);
            let rest = total * (1.0 - fixed).max(0.0);
            for (k, &i) in idx.iter().enumerate() {
                let w = if weights[k] > 0.0 {
                    rest * weights[k] / wsum
                } else if busy && SPANS[i].kind == SpanKind::Main {
                    total * MIN_SLICE
                } else {
                    0.0
                };
                spans[i] = (a, a + w);
                a += w;
            }
        }
        Layout { spans }
    }

    /// The layout `t` of the way from `a` to `b` (both monotonic, so the
    /// blend is too).
    pub fn lerp(a: &Layout, b: &Layout, t: f32) -> Layout {
        let t = t.clamp(0.0, 1.0);
        let mut spans = a.spans;
        for (s, (x, y)) in spans.iter_mut().zip(a.spans.iter().zip(b.spans.iter())) {
            *s = (x.0 + (y.0 - x.0) * t, x.1 + (y.1 - x.1) * t);
        }
        Layout { spans }
    }

    /// The angular width of span `i`.
    pub fn width(&self, i: usize) -> f32 {
        self.spans.get(i).map_or(0.0, |s| s.1 - s.0)
    }

    /// The angle span of a band, `None` when it is not shown.
    pub fn sector(&self, band: Band) -> Option<(f32, f32)> {
        let mut out: Option<(f32, f32)> = None;
        for (i, s) in SPANS.iter().enumerate() {
            if s.band == band {
                let (a0, a1) = self.spans[i];
                out = Some(match out {
                    None => (a0, a1),
                    Some((x, _)) => (x, a1),
                });
            }
        }
        out.filter(|(a0, a1)| a1 - a0 > 1e-3)
    }

    /// The angle of a frequency, `None` outside every span or in a band
    /// that is not shown.
    pub fn angle_of(&self, mhz: f32) -> Option<f32> {
        let i = SPANS
            .iter()
            .position(|s| (s.lo as f32..=s.hi as f32).contains(&mhz))?;
        let s = SPANS[i];
        self.sector(s.band)?;
        let (a0, a1) = self.spans[i];
        Some(a0 + (mhz - s.lo as f32) / (s.hi - s.lo) as f32 * (a1 - a0))
    }

    /// The angle of a frequency clamped to its band's edges (the flanks of
    /// a hill at a band edge); `None` when the band is not shown.
    pub fn angle_in(&self, band: Band, mhz: f32) -> Option<f32> {
        let r = chan::band_range(band);
        let lo = SPANS
            .iter()
            .find(|s| s.band == band)
            .map_or(r.lo_mhz, |s| s.lo);
        let hi = SPANS
            .iter()
            .rev()
            .find(|s| s.band == band)
            .map_or(r.hi_mhz, |s| s.hi);
        self.angle_of(mhz.clamp(lo as f32, hi as f32))
    }

    /// The index of the span of `band` that holds the spectrum just
    /// above `mhz` (`above`) or just below it.
    fn span_of(band: Band, mhz: f32, above: bool) -> Option<usize> {
        SPANS.iter().position(|s| {
            let (lo, hi) = (s.lo as f32, s.hi as f32);
            s.band == band
                && if above {
                    lo <= mhz && mhz < hi
                } else {
                    lo < mhz && mhz <= hi
                }
        })
    }

    /// The edges (MHz) of the span of `band` that holds the spectrum just
    /// above `mhz` (`above`) or just below it.
    pub fn span_edges(&self, band: Band, mhz: f32, above: bool) -> Option<(f32, f32)> {
        let s = SPANS[Self::span_of(band, mhz, above)?];
        Some((s.lo as f32, s.hi as f32))
    }

    /// Radians per MHz of the span that holds the spectrum just above
    /// `mhz` (`above`) or just below it, in `band`; `None` when the band
    /// is not shown or `mhz` is outside it.
    #[cfg(test)]
    pub fn scale_at(&self, band: Band, mhz: f32, above: bool) -> Option<f32> {
        self.sector(band)?;
        let i = Self::span_of(band, mhz, above)?;
        Some(self.width(i) / (SPANS[i].hi - SPANS[i].lo) as f32)
    }

    /// The span at an angle (with width), if any.
    fn span_at(&self, angle: f32) -> Option<usize> {
        let a = angle.rem_euclid(TAU);
        // Spans ascend in angle: the first whose end reaches `a`.
        let i = self.spans.partition_point(|s| s.1 < a);
        (i..N_SPANS)
            .take_while(|&k| self.spans[k].0 <= a)
            .find(|&k| self.width(k) > 1e-6)
    }

    /// The frequency at an angle, `None` in a gap.
    pub fn freq_at(&self, angle: f32) -> Option<f32> {
        let a = angle.rem_euclid(TAU);
        let i = self.span_at(a)?;
        let s = SPANS[i];
        let (a0, a1) = self.spans[i];
        Some(s.lo as f32 + (a - a0) / (a1 - a0) * (s.hi - s.lo) as f32)
    }

    /// The band and the 20 MHz channel at an angle (the nearest primary of
    /// the band to the frequency there).
    #[cfg(test)]
    pub fn channel_at(&self, angle: f32) -> Option<(Band, u16)> {
        let i = self.span_at(angle)?;
        let f = self.freq_at(angle)?;
        chan::nearest_channel(f.round() as u32).filter(|(b, _)| *b == SPANS[i].band)
    }
}

/// The 20 MHz channels of a span (centers inside it), ascending.
pub fn span_channels(i: usize) -> impl Iterator<Item = (u16, u32)> {
    let s = SPANS[i.min(N_SPANS - 1)];
    chan::channels(s.band).iter().filter_map(move |&ch| {
        let f = chan::center_freq(s.band, ch)?;
        (f > s.lo && f <= s.hi).then_some((ch, f))
    })
}
