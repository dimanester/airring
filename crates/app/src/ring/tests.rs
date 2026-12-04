//! Tests of the ring: the pure parts (layout, levels, hill shape, hit
//! test, label placement, paint order) and headless frames of [`show`]
//! over odd airspaces.

use std::collections::HashSet;
use std::f32::consts::TAU;
use std::sync::Arc;

use airring_core::Mac;
use airring_core::bss::{BssSet, Observation};
use airring_core::types::{Band, FreqRange};
use airring_engine::{ConnInfo, Event, ScanWait, Snapshot};
use eframe::egui::{self, Context, Pos2, RawInput, Rect, epaint::TextShape, vec2};

use super::geometry::{self, Geometry, HillPart, level_frac, rssi_at_frac};
use super::labels::{self, Slot, Tick};
use super::layout::{self, Activity, BAND_GAP, Layout, MIN_SLICE, N_SPANS, SPANS, TOP_GAP};
use super::*;
use crate::model::AirView;
use crate::model::tests::iface;
use crate::settings::{BandFilter, ColorMode};

fn range(lo: u32, hi: u32) -> FreqRange {
    FreqRange {
        lo_mhz: lo,
        hi_mhz: hi,
    }
}

fn usable(n: usize) -> f32 {
    TAU - TOP_GAP - BAND_GAP * (n as f32 - 1.0)
}

fn sector_width(l: &Layout, b: Band) -> f32 {
    l.sector(b).map_or(0.0, |(a0, a1)| a1 - a0)
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

#[test]
fn band_shares_are_fair_to_2_4_ghz() {
    // 6 GHz shown with nothing heard there (Always): its minimum, and
    // 2.4 / 5 GHz share the rest 35 : 65.
    let l = Layout::compute(&Activity::new([true, true, true]));
    let u = usable(3);
    let rest = 1.0 - layout::SIX_MIN;
    assert!((sector_width(&l, Band::G2_4) / u - 0.35 * rest).abs() < 1e-3);
    assert!((sector_width(&l, Band::G5) / u - 0.65 * rest).abs() < 1e-3);
    assert!((sector_width(&l, Band::G6) / u - layout::SIX_MIN).abs() < 1e-3);
    let l = Layout::compute(&Activity::new([true, true, false]));
    let u = usable(2);
    assert!((sector_width(&l, Band::G2_4) / u - 0.35).abs() < 1e-3);
    assert!((sector_width(&l, Band::G5) / u - 0.65).abs() < 1e-3);
    assert_eq!(l.sector(Band::G6), None);
    // One band takes the whole circle but the top gap.
    let l = Layout::compute(&Activity::new([false, true, false]));
    assert!((sector_width(&l, Band::G5) - usable(1)).abs() < 1e-4);
    assert_eq!(l.sector(Band::G2_4), None);
    // Sectors in order, clockwise from 12 o'clock, gaps between them.
    let l = Layout::compute(&Activity::new([true, true, true]));
    let (a, b, c) = (
        l.sector(Band::G2_4).unwrap(),
        l.sector(Band::G5).unwrap(),
        l.sector(Band::G6).unwrap(),
    );
    assert!((a.0 - TOP_GAP / 2.0).abs() < 1e-5);
    assert!((b.0 - a.1 - BAND_GAP).abs() < 1e-5 && (c.0 - b.1 - BAND_GAP).abs() < 1e-5);
    assert!((TAU - c.1 - TOP_GAP / 2.0).abs() < 1e-4);
    // Nothing visible falls back to 2.4 + 5 GHz.
    let l = Layout::compute(&Activity::new([false; 3]));
    assert!(l.sector(Band::G2_4).is_some() && l.sector(Band::G5).is_some());
}

#[test]
fn empty_sub_bands_shrink_and_busy_ones_grow() {
    // Quiet air: spans by MHz, extra spans closed.
    let l = Layout::compute(&Activity::new([true, true, false]));
    let w5 = sector_width(&l, Band::G5);
    let mhz: f32 = SPANS
        .iter()
        .filter(|s| s.band == Band::G5 && s.kind == layout::SpanKind::Main)
        .map(|s| (s.hi - s.lo) as f32)
        .sum();
    assert!((l.width(3) / w5 - 80.0 / mhz).abs() < 1e-3);
    assert!((l.width(6) / w5 - 240.0 / mhz).abs() < 1e-3);
    assert_eq!(l.width(2), 0.0);
    assert_eq!(l.width(5), 0.0);
    assert_eq!(l.width(1), 0.0);
    // Six access points in U-NII-1, two in U-NII-3: the empty U-NII-2
    // and U-NII-2e keep the minimum slice, the busy ones share the rest
    // by activity plus room per channel.
    let mut act = Activity::new([true, true, false]);
    for _ in 0..6 {
        act.add(range(5170, 5190), 20);
    }
    for _ in 0..2 {
        act.add(range(5735, 5815), 80);
    }
    let l = Layout::compute(&act);
    let w5 = sector_width(&l, Band::G5);
    assert!((l.width(4) / w5 - MIN_SLICE).abs() < 1e-4);
    assert!((l.width(6) / w5 - MIN_SLICE).abs() < 1e-4);
    let (u1, u3) = (l.width(3), l.width(7));
    let expect = (6.0 + 0.5 * 4.0) / (2.0 + 0.5 * 165.0 / 20.0);
    assert!((u1 / u3 - expect).abs() < 1e-3, "{}", u1 / u3);
    assert!(u1 > 4.0 * l.width(4));
    // A 160 MHz access point over U-NII-1 and U-NII-2 counts half in each.
    let mut act = Activity::new([true, true, false]);
    act.add(range(5170, 5330), 160);
    assert!((act.load[3] - 0.5).abs() < 1e-6 && (act.load[4] - 0.5).abs() < 1e-6);
    // Channel 14 opens its extra span.
    let mut act = Activity::new([true, true, false]);
    act.add(range(2473, 2495), 22);
    assert!(Layout::compute(&act).width(1) > 0.0);
    // 6 GHz compresses the same way, U-NII-5 in 160 MHz pieces: a
    // 320 MHz access point over the first two leaves the other four at
    // the minimum.
    let mut act = Activity::new([true, true, true]);
    act.add(range(5945, 6265), 320);
    let l = Layout::compute(&act);
    let w6 = sector_width(&l, Band::G6);
    for i in 10..14 {
        assert!((l.width(i) / w6 - MIN_SLICE).abs() < 1e-4, "{i}");
    }
    assert!((l.width(8) + l.width(9)) / w6 > 0.75);
    // One 80 MHz access point in the middle piece: that piece takes most
    // of the sector.
    let mut act = Activity::new([true, true, true]);
    act.add(range(6105, 6185), 80);
    let l = Layout::compute(&act);
    let w6 = sector_width(&l, Band::G6);
    assert!(l.width(9) / w6 > 0.7, "{}", l.width(9) / w6);
}

/// An activity with `n24`, `n5` and `n6` 20 MHz access points on 2.4
/// GHz channel 6, 5 GHz channel 36 and 6 GHz channel 5.
fn activity_of(n24: usize, n5: usize, n6: usize) -> Activity {
    let mut act = Activity::new([true, true, true]);
    for _ in 0..n24 {
        act.add(range(2427, 2447), 20);
    }
    for _ in 0..n5 {
        act.add(range(5170, 5190), 20);
    }
    for _ in 0..n6 {
        act.add(range(5965, 5985), 20);
    }
    act
}

#[test]
fn the_6_ghz_share_follows_its_activity() {
    let u = usable(3);
    let six = |n24, n5, n6| sector_width(&Layout::compute(&activity_of(n24, n5, n6)), Band::G6) / u;
    // One access point: the minimum, not a quarter of the ring.
    assert!((six(12, 25, 1) - layout::SIX_MIN).abs() < 1e-3);
    assert!((six(12, 25, 0) - layout::SIX_MIN).abs() < 1e-3);
    // More access points, more room; never past the maximum.
    let mut last = six(12, 25, 1);
    for n in 2..40 {
        let s = six(12, 25, n);
        assert!(s > last && s < layout::SIX_MAX, "{n}: {s}");
        last = s;
    }
    // The demo's mix (about 4 of 41 on 6 GHz) stays well under the old
    // fixed 26 %; the same 6 GHz access points next to quiet bands get
    // more.
    let demo = six(12, 25, 4);
    assert!(demo > 0.15 && demo < 0.22, "{demo}");
    assert!(six(2, 3, 4) > demo + 0.05);
    // Four times the same air keeps the same proportions.
    assert!((six(48, 100, 16) - six(12, 25, 4)).abs() < 0.08);
    // A 6 GHz-heavy airspace gives 6 GHz the larger share.
    assert!(six(2, 2, 30) > 0.33);
    // 2.4 and 5 GHz keep their ratio whatever 6 GHz takes.
    let l = Layout::compute(&activity_of(2, 2, 30));
    let r =
        sector_width(&l, Band::G2_4) / (sector_width(&l, Band::G2_4) + sector_width(&l, Band::G5));
    assert!((r - 0.35).abs() < 1e-3, "{r}");
}

#[test]
fn the_6_ghz_sector_needs_an_access_point_or_always() {
    use layout::bands_shown;
    // The adapter's hint alone is not enough (Automatic, no 6 GHz AP).
    assert_eq!(
        bands_shown(BandFilter::All, true, false, false),
        [true, true, false]
    );
    assert_eq!(
        bands_shown(BandFilter::All, true, false, true),
        [true, true, true]
    );
    assert_eq!(
        bands_shown(BandFilter::All, true, true, false),
        [true, true, true]
    );
    // Never.
    assert_eq!(
        bands_shown(BandFilter::All, false, true, true),
        [true, true, false]
    );
    // A chip shows its band alone.
    assert_eq!(
        bands_shown(BandFilter::G6, true, false, false),
        [false, false, true]
    );
    assert_eq!(
        bands_shown(BandFilter::G2_4, true, true, true),
        [true, false, false]
    );
    assert_eq!(
        bands_shown(BandFilter::G5, false, false, false),
        [false, true, false]
    );
}

/// A layout with some activity in every band.
fn busy_layout() -> Layout {
    Layout::compute(&busy_activity())
}

/// Some activity in every band.
fn busy_activity() -> Activity {
    let mut act = Activity::new([true, true, true]);
    for r in [
        range(2401, 2423),
        range(2426, 2448),
        range(5170, 5250),
        range(5490, 5650),
        range(5735, 5755),
        range(5945, 6265),
    ] {
        act.add(r, r.hi_mhz - r.lo_mhz);
    }
    act
}

#[test]
fn mapping_is_monotonic_and_round_trips() {
    for l in [
        Layout::compute(&Activity::new([true, true, true])),
        Layout::compute(&Activity::new([true, true, false])),
        Layout::compute(&Activity::new([false, false, true])),
        busy_layout(),
    ] {
        // Spans ascend.
        let mut prev = 0.0;
        for &(a0, a1) in &l.spans {
            assert!(a0 >= prev - 1e-6 && a1 >= a0, "{:?}", l.spans);
            prev = a1;
        }
        assert!(prev <= TAU);
        // Angle of a frequency never decreases.
        let mut last = -1.0;
        for f in 2400..=7125 {
            if let Some(a) = l.angle_of(f as f32) {
                assert!(a >= last - 1e-5, "{f}");
                last = a;
            }
        }
        // Round trips inside spans with room.
        for (i, s) in SPANS.iter().enumerate() {
            if l.width(i) < 1e-3 {
                continue;
            }
            for k in 1..10 {
                let f = s.lo as f32 + (s.hi - s.lo) as f32 * k as f32 / 10.0;
                let a = l.angle_of(f).unwrap();
                let back = l.freq_at(a).unwrap();
                assert!((back - f).abs() < 0.05, "{f} → {a} → {back}");
            }
        }
        // Gaps carry no frequency.
        assert_eq!(l.freq_at(0.0), None);
        assert_eq!(l.freq_at(TAU - 0.01), None);
        assert_eq!(l.angle_of(3000.0), None);
    }
    let l = busy_layout();
    let between = |a: Band, b: Band| (l.sector(a).unwrap().1 + l.sector(b).unwrap().0) * 0.5;
    assert_eq!(l.freq_at(between(Band::G2_4, Band::G5)), None);
    assert_eq!(l.freq_at(between(Band::G5, Band::G6)), None);
    // Channels at angles.
    let a = l.angle_of(2437.0).unwrap();
    assert_eq!(l.channel_at(a), Some((Band::G2_4, 6)));
    let a = l.angle_of(5181.0).unwrap();
    assert_eq!(l.channel_at(a), Some((Band::G5, 36)));
    // Flanks past a band edge stay on the edge.
    let (a0, _) = l.sector(Band::G2_4).unwrap();
    assert_eq!(l.angle_in(Band::G2_4, 2390.0), Some(a0));
    // A hidden band has no angles.
    let l = Layout::compute(&Activity::new([true, true, false]));
    assert_eq!(l.angle_of(6000.0), None);
    assert_eq!(l.angle_in(Band::G6, 6000.0), None);
}

#[test]
fn layout_moves_smoothly() {
    let a = Layout::compute(&Activity::new([true, true, false]));
    let b = busy_layout();
    assert_eq!(Layout::lerp(&a, &b, 0.0), a);
    assert_eq!(Layout::lerp(&a, &b, 1.0), b);
    for t in [0.1, 0.33, 0.5, 0.9] {
        let m = Layout::lerp(&a, &b, mesh::ease(t));
        let mut prev = 0.0;
        for &(x, y) in &m.spans {
            assert!(x >= prev - 1e-6 && y >= x - 1e-6);
            prev = y;
        }
        // Continuous: a tiny step in time moves every edge a tiny bit.
        let n = Layout::lerp(&a, &b, mesh::ease(t + 1e-4 / LAYOUT_SECS_T));
        for (p, q) in m.spans.iter().zip(n.spans.iter()) {
            assert!((p.0 - q.0).abs() < 0.01 && (p.1 - q.1).abs() < 0.01);
        }
    }
}

const LAYOUT_SECS_T: f32 = layout::LAYOUT_SECS;

// ---------------------------------------------------------------------------
// Levels, hills, hit test
// ---------------------------------------------------------------------------

#[test]
fn rssi_maps_to_radius_with_room_for_weak_aps() {
    assert_eq!(level_frac(-95.0), 0.0);
    assert_eq!(level_frac(-30.0), 1.0);
    assert_eq!(level_frac(-10.0), 1.0);
    assert_eq!(level_frac(-120.0), 0.0);
    let mut prev = -1.0;
    for k in -95..=-30 {
        let y = level_frac(k as f32);
        assert!(y > prev);
        prev = y;
        assert!((rssi_at_frac(y) - k as f32).abs() < 1e-3);
    }
    // The weak end gets more than its linear share.
    assert!(level_frac(-88.0) > 0.15);
    let g = Geometry::new(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 600.0)));
    assert!(g.radius_of(-95.0) >= g.r_in + geometry::MIN_HILL_PX - 1e-3);
    assert!((g.radius_of(-30.0) - g.r_out).abs() < 1e-3);
    assert!(g.radius_of(-88.0) - g.r_in > 20.0);
    // The scale shows on a large ring only.
    assert!(g.scale);
    assert!(!Geometry::new(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0))).scale);
}

#[test]
fn hills_are_trapezoids_with_flanks() {
    let l = busy_layout();
    let p = HillPart::of(&l, Band::G2_4, range(2401, 2423), 200.0).unwrap();
    assert!(p.b0 < p.t0 && p.t0 < p.t1 && p.t1 < p.b1);
    // The feet sit on the track, the top at the peak.
    assert_eq!(p.r_at(p.b0, 100.0), Some(100.0));
    assert!((p.r_at(p.b1, 100.0).unwrap() - 100.0).abs() < 1e-3);
    assert_eq!(p.r_at(p.peak_angle(), 100.0), Some(200.0));
    assert_eq!(p.r_at(p.b0 - 0.01, 100.0), None);
    // Flanks rise monotonically.
    let mut prev = 99.0;
    for k in 0..=20 {
        let a = p.b0 + (p.t0 - p.b0) * k as f32 / 20.0;
        let r = p.r_at(a, 100.0).unwrap();
        assert!(r >= prev);
        prev = r;
    }
    // The flank is an eighth of the width on each side (here 22 MHz:
    // 2.75 MHz, clamped at the band edge 2400).
    let (lo, hi) = geometry::base_range(range(5170, 5250));
    assert_eq!((lo, hi), (5160.0, 5260.0));
    let s = p.samples();
    assert!(s.windows(2).all(|w| w[0] < w[1]));
    assert!(s.contains(&p.t0) && s.contains(&p.t1));
}

/// Checks that the flanks of `p` (range `r` in `band`) are clean: no
/// wider than an eighth of the range at the scale of the top edge's span,
/// never past that span's edges (no hook into a neighbor), inside the
/// band, and falling monotonically from the top to the track.
fn assert_clean_flanks(l: &Layout, band: Band, r: FreqRange, p: &HillPart) {
    let f = geometry::flank_mhz(r.hi_mhz - r.lo_mhz);
    let s0 = l.scale_at(band, r.lo_mhz as f32, true).expect("lo");
    let s1 = l.scale_at(band, r.hi_mhz as f32, false).expect("hi");
    assert!(p.t0 - p.b0 <= s0 * f + 1e-4, "{band:?} {r:?} {p:?}");
    assert!(p.b1 - p.t1 <= s1 * f + 1e-4, "{band:?} {r:?} {p:?}");
    let (e0, _) = l.span_edges(band, r.lo_mhz as f32, true).unwrap();
    let (_, e1) = l.span_edges(band, r.hi_mhz as f32, false).unwrap();
    assert!(p.b0 >= l.angle_of(e0).unwrap() - 1e-5, "{band:?} {r:?}");
    assert!(p.b1 <= l.angle_of(e1).unwrap() + 1e-5, "{band:?} {r:?}");
    let (a0, a1) = l.sector(band).unwrap();
    assert!(p.b0 >= a0 - 1e-5 && p.b1 <= a1 + 1e-5, "{band:?} {r:?}");
    for (from, to) in [(p.t0, p.b0), (p.t1, p.b1)] {
        let mut prev = f32::INFINITY;
        for k in 0..=24 {
            let a = from + (to - from) * k as f32 / 24.0;
            let rr = p.r_at(a.clamp(p.b0, p.b1), 100.0).expect("on the hill");
            assert!(rr <= prev + 1e-3, "{band:?} {r:?}");
            prev = rr;
        }
    }
}

#[test]
fn flanks_stop_cleanly_at_span_joins() {
    // The no-6ghz demo's case: U-NII-2 busy (wide), U-NII-1 holds an
    // 80 MHz access point whose upper flank (5250–5260 MHz) would run
    // into U-NII-2: it ends in a straight edge at the join instead.
    let mut act = Activity::new([true, true, false]);
    for _ in 0..8 {
        act.add(range(5250, 5330), 80);
    }
    act.add(range(5170, 5250), 80);
    let l = Layout::compute(&act);
    let r = range(5170, 5250);
    let p = HillPart::of(&l, Band::G5, r, 200.0).unwrap();
    assert_clean_flanks(&l, Band::G5, r, &p);
    assert!((p.b1 - p.t1).abs() < 1e-5);
    // Its lower flank runs into the closed channel 32 span: clipped at
    // the join (a straight edge).
    assert!((p.t0 - p.b0).abs() < 1e-5);
    // The same at a join to a compressed sub-band (U-NII-2 empty); a
    // flank inside its span keeps its slope.
    let mut act = Activity::new([true, true, false]);
    for _ in 0..8 {
        act.add(range(5170, 5250), 80);
    }
    let l = Layout::compute(&act);
    let p = HillPart::of(&l, Band::G5, r, 200.0).unwrap();
    assert_clean_flanks(&l, Band::G5, r, &p);
    assert!((p.b1 - p.t1).abs() < 1e-5);
    let mid = range(5180, 5220);
    let p = HillPart::of(&l, Band::G5, mid, 200.0).unwrap();
    assert!(p.t0 - p.b0 > 1e-3 && p.b1 - p.t1 > 1e-3);
    // Every channel of every band at every width over the demo-like
    // layouts: clean.
    for l in [
        busy_layout(),
        Layout::compute(&Activity::new([true, true, true])),
    ] {
        for band in Band::ALL {
            for &ch in airring_core::chan::channels(band) {
                for w in [
                    airring_core::types::ChannelWidth::W20,
                    airring_core::types::ChannelWidth::W40,
                    airring_core::types::ChannelWidth::W80,
                    airring_core::types::ChannelWidth::W160,
                ] {
                    for r in airring_core::chan::ranges(band, ch, w, None, None, false) {
                        if let Some(p) = HillPart::of(&l, band, r, 200.0) {
                            assert_clean_flanks(&l, band, r, &p);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn hit_test_picks_the_nearest_outline() {
    let l = busy_layout();
    let r_in = 100.0;
    let weak = HillPart::of(&l, Band::G2_4, range(2426, 2448), 150.0).unwrap();
    let strong = HillPart::of(&l, Band::G2_4, range(2426, 2448), 220.0).unwrap();
    // Overlapping, offset: channel 1 (DSSS).
    let left = HillPart::of(&l, Band::G2_4, range(2401, 2423), 180.0).unwrap();
    let cands = [(0, &weak), (1, &strong), (2, &left)];
    let a = weak.peak_angle();
    assert_eq!(geometry::pick(cands, a, 140.0, r_in), Some(0));
    assert_eq!(geometry::pick(cands, a, 170.0, r_in), Some(1));
    // Just above an outline still hits it.
    assert_eq!(geometry::pick(cands, a, 222.0, r_in), Some(1));
    assert_eq!(geometry::pick(cands, a, 152.0, r_in), Some(0));
    assert_eq!(geometry::pick(cands, a, 230.0, r_in), None);
    // Inside the disc: nothing.
    assert_eq!(geometry::pick(cands, a, 50.0, r_in), None);
    // Where two channels overlap, the lower outline wins.
    let between = (left.t1 + left.b1) * 0.5;
    if let (Some(e1), Some(e2)) = (left.r_at(between, r_in), weak.r_at(between, r_in)) {
        let r = e1.min(e2) - 2.0;
        let expect = if e1 < e2 { 2 } else { 0 };
        assert_eq!(geometry::pick(cands, between, r, r_in), Some(expect));
    }
    // Equal hills: the one drawn later (on top) wins.
    let twin = strong;
    assert_eq!(
        geometry::pick([(1, &strong), (3, &twin)], a, 200.0, r_in),
        Some(3)
    );
}

#[test]
fn paint_order_is_weak_to_strong_with_focus_on_top() {
    let items = [
        (-50.0, false, 0),
        (-80.0, false, 0),
        (-60.0, true, 0),
        (-90.0, false, 2),
        (-40.0, false, 1),
        (-70.0, false, 0),
    ];
    assert_eq!(paint_order(&items), vec![1, 5, 0, 2, 4, 3]);
}

// ---------------------------------------------------------------------------
// Labels
// ---------------------------------------------------------------------------

/// The corners of a `w` × `h` label centered at radius `r` on angle `a`
/// (center at the origin), tangential or radial.
fn rect_corners(a: f32, r: f32, w: f32, h: f32, radial: bool) -> [Pos2; 4] {
    let c = geometry::polar(Pos2::ZERO, a, r);
    let rot = if radial {
        labels::radial(a)
    } else {
        labels::tangential(a)
    };
    let (s, co) = rot.sin_cos();
    let x = vec2(co, s);
    let y = vec2(-s, co);
    let (hw, hh) = (w * 0.5, h * 0.5);
    [
        c - x * hw - y * hh,
        c + x * hw - y * hh,
        c + x * hw + y * hh,
        c - x * hw + y * hh,
    ]
}

/// Whether two convex quads intersect (separating axis test).
fn quads_intersect(p: &[Pos2; 4], q: &[Pos2; 4]) -> bool {
    for poly in [p, q] {
        for k in 0..4 {
            let e = poly[(k + 1) % 4] - poly[k];
            let n = vec2(-e.y, e.x);
            let proj = |pts: &[Pos2; 4]| {
                let v: Vec<f32> = pts.iter().map(|x| x.to_vec2().dot(n)).collect();
                (
                    v.iter().copied().fold(f32::MAX, f32::min),
                    v.iter().copied().fold(f32::MIN, f32::max),
                )
            };
            let (a0, a1) = proj(p);
            let (b0, b1) = proj(q);
            if a1 < b0 || b1 < a0 {
                return false;
            }
        }
    }
    true
}

#[test]
fn placed_labels_never_overlap() {
    let mut rng = airring_core::synth::Rng::new(7);
    for _ in 0..30 {
        let boxes: Vec<(f32, f32, f32, f32)> = (0..60)
            .map(|_| {
                (
                    rng.range_f32(0.0, TAU),
                    rng.range_f32(110.0, 260.0),
                    rng.range_f32(20.0, 150.0),
                    15.0,
                )
            })
            .collect();
        let slots: Vec<Slot> = boxes
            .iter()
            .enumerate()
            .map(|(k, &(a, r, w, h))| {
                if k % 3 == 0 {
                    Slot::radial(a, r, w, h)
                } else {
                    Slot::of(a, r, w, h)
                }
            })
            .collect();
        let kept = labels::place(&slots);
        assert!(!kept.is_empty());
        for (i, &x) in kept.iter().enumerate() {
            for &y in &kept[i + 1..] {
                let (a, b) = (boxes[x], boxes[y]);
                let p = rect_corners(a.0, a.1, a.2, a.3, x % 3 == 0);
                let q = rect_corners(b.0, b.1, b.2, b.3, y % 3 == 0);
                assert!(!quads_intersect(&p, &q), "{a:?} {b:?}");
            }
        }
        // Every box left out hits one that was kept.
        for i in 0..slots.len() {
            if !kept.contains(&i) {
                assert!(kept.iter().any(|&k| slots[k].hits(&slots[i])));
            }
        }
    }
}

#[test]
fn channel_numbers_thin_out_without_overlap() {
    let act = busy_activity();
    let l = Layout::compute(&act);
    for (r, gap) in [(60.0, 5.0), (120.0, 5.0), (200.0, 5.0)] {
        let mut ticks = Vec::new();
        for i in 0..N_SPANS {
            if l.width(i) < 1e-4 {
                continue;
            }
            let quiet = act.load[i] == 0.0;
            for (k, (ch, f)) in layout::span_channels(i).enumerate() {
                if let Some(a) = l.angle_of(f as f32) {
                    ticks.push(Tick {
                        ch,
                        angle: a,
                        prio: labels::tick_prio(SPANS[i].band, ch, k, quiet),
                        width: 6.0 * ch.to_string().len() as f32,
                    });
                }
            }
        }
        let kept = labels::thin(&ticks, r, gap);
        for w in kept.windows(2) {
            let (a, b) = (&ticks[w[0]], &ticks[w[1]]);
            assert!((b.angle - a.angle) * r >= (a.width + b.width) * 0.5 + gap - 1e-3);
        }
        let chans: Vec<u16> = kept.iter().map(|&k| ticks[k].ch).collect();
        // The first channel of a busy sub-band always shows.
        assert!(chans.contains(&36) && chans.contains(&100), "{chans:?}");
        if r >= 200.0 {
            assert!(chans.contains(&1) && chans.contains(&6) && chans.contains(&11));
        }
    }
    // Priorities: 1/6/11 first in 2.4; block starts before the rest.
    assert_eq!(labels::tick_prio(Band::G2_4, 6, 5, false), 0);
    assert!(labels::tick_prio(Band::G2_4, 3, 2, false) > 0);
    assert_eq!(labels::tick_prio(Band::G5, 36, 0, false), 0);
    assert!(labels::tick_prio(Band::G5, 52, 0, true) > labels::tick_prio(Band::G5, 36, 0, false));
    assert!(
        labels::tick_prio(Band::G5, 116, 4, false) < labels::tick_prio(Band::G5, 108, 2, false)
    );
    assert!(
        labels::tick_prio(Band::G5, 108, 2, false) < labels::tick_prio(Band::G5, 104, 1, false)
    );
}

// ---------------------------------------------------------------------------
// Headless frames
// ---------------------------------------------------------------------------

/// A snapshot of `obs` merged like the engine does.
fn snapshot_of(seq: u64, t_ms: u64, obs: &[Observation]) -> Arc<Snapshot> {
    snapshot_edit(seq, t_ms, obs, |_| {})
}

/// A snapshot of `obs` with every entry changed by `edit`.
fn snapshot_edit(
    seq: u64,
    t_ms: u64,
    obs: &[Observation],
    edit: impl Fn(&mut airring_core::bss::Bss),
) -> Arc<Snapshot> {
    let mut set = BssSet::new();
    set.merge(obs, t_ms);
    let mut bss: Vec<airring_core::bss::Bss> = set.iter().cloned().collect();
    bss.iter_mut().for_each(edit);
    let connected = bss.iter().find(|b| b.connected).map(|b| b.bssid.0);
    let advice = airring_core::advice::advise(bss.iter().filter(|b| !b.stale), connected.map(Mac));
    Arc::new(Snapshot {
        seq,
        at_ms: t_ms,
        iface: iface("a"),
        stale: bss.iter().map(|b| b.stale).collect(),
        bss,
        connection: connected.map(|c| ConnInfo {
            ssid: Some("HomeNet".into()),
            bssid: c,
            signal_quality: 80,
            rssi_dbm: Some(-52),
            rx_rate_kbps: 866_700,
            tx_rate_kbps: 650_000,
            phy: String::new(),
            auth: String::new(),
            cipher: String::new(),
        }),
        connected_bssid: connected,
        advice,
        scan: ScanWait::Completed,
        from_cache: false,
    })
}

fn demo_obs(t_ms: u64) -> Vec<Observation> {
    airring_core::synth::demo_airspace(crate::model::DEMO_SEED).observations(t_ms)
}

fn view_of(obs: &[Observation]) -> AirView {
    let mut v = AirView::new(60_000);
    v.apply(
        Event::Started {
            interfaces: vec![iface("a")],
            active: iface("a"),
        },
        0.0,
    );
    v.apply(Event::Snapshot(snapshot_of(1, 6_000, obs)), 0.0);
    v
}

/// A headless rig around [`show`].
struct Rig {
    ctx: Context,
    st: RingState,
    time: f64,
    size: egui::Vec2,
    dark: bool,
    mode: ColorMode,
    band: BandFilter,
    six: bool,
    selected: Option<Mac>,
    animate: bool,
    /// Hidden by the user.
    hidden: HashSet<Mac>,
}

/// What a frame reported, plus whether egui was asked for another frame.
struct Frame {
    hovered: Option<Mac>,
    clicked: Option<RingHit>,
    probes: RingProbes,
    rect: Rect,
    repaint: bool,
}

impl Rig {
    fn new() -> Rig {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        crate::harness::enable_probes(&ctx);
        Rig {
            ctx,
            st: RingState::default(),
            time: 0.0,
            size: vec2(900.0, 700.0),
            dark: false,
            mode: ColorMode::Ssid,
            band: BandFilter::All,
            six: true,
            selected: None,
            animate: true,
            hidden: HashSet::new(),
        }
    }

    fn frame(&mut self, view: &AirView, events: Vec<egui::Event>) -> Frame {
        self.time += 1.0 / 60.0;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..RawInput::default()
        };
        let pal = crate::theme::pal(self.dark);
        let tr = Tr::new(airring_core::Lang::En);
        let hidden = self.hidden.clone();
        let mut result = None;
        let st = &mut self.st;
        let (mode, band, six, selected, animate) =
            (self.mode, self.band, self.six, self.selected, self.animate);
        let mut out = self.ctx.run_ui(raw, |ui| {
            let inp = RingInput {
                view,
                pal: &pal,
                tr,
                color_mode: mode,
                band,
                six,
                six_always: false,
                selected,
                hovered_from_table: None,
                matches: None,
                hidden: &hidden,
                show_stale: true,
                matches_serial: 0,
                label: &|_| None,
                age: &|_| 3,
                pinned: &|_| false,
                verdict: Some(Verdict {
                    text: tr.better(36),
                    good: false,
                }),
                advice_hover: None,
                animate,
                popup_was_open: false,
            };
            let o = show(ui, st, inp);
            result = Some((o.hovered, o.clicked, o.probes.unwrap_or_default(), o.rect));
        });
        out.textures_delta.clear();
        let repaint = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.repaint_delay < std::time::Duration::from_secs(1));
        let (hovered, clicked, probes, rect) = result.expect("drawn");
        Frame {
            hovered,
            clicked,
            probes,
            rect,
            repaint,
        }
    }

    /// Frames until the animations settle (about a second).
    fn settle(&mut self, view: &AirView) -> Frame {
        for _ in 0..70 {
            self.frame(view, Vec::new());
        }
        self.frame(view, Vec::new())
    }

    fn hover(&mut self, view: &AirView, p: Pos2) -> Frame {
        self.frame(view, vec![egui::Event::PointerMoved(p)])
    }

    /// The names drawn on the hills (their rotated corners).
    fn name_quads(&self) -> Vec<[Pos2; 4]> {
        let Some(c) = &self.st.hill_cache else {
            return Vec::new();
        };
        c.shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Text(t) => Some(text_corners(t)),
                _ => None,
            })
            .collect()
    }
}

fn text_corners(t: &TextShape) -> [Pos2; 4] {
    let (s, c) = t.angle.sin_cos();
    let (w, h) = (t.galley.size().x, t.galley.size().y);
    let x = vec2(c, s);
    let y = vec2(-s, c);
    [t.pos, t.pos + x * w, t.pos + x * w + y * h, t.pos + y * h]
}

#[test]
fn the_demo_airspace_renders_and_settles() {
    let view = view_of(&demo_obs(6_000));
    let mut r = Rig::new();
    let f = r.frame(&view, Vec::new());
    // Hills grow in: the first frames repaint.
    assert!(f.repaint);
    let f = r.settle(&view);
    assert!(!f.repaint, "no repaint at rest");
    let stats = r.st.stats();
    let n = view.rows().len();
    assert_eq!(stats["arcs"].as_u64().unwrap() as usize, n, "{stats}");
    assert!(stats["labels"].as_u64().unwrap() >= 4, "{stats}");
    assert!(stats["numbers"].as_u64().unwrap() >= 10, "{stats}");
    // Three sectors: the demo has 6 GHz access points.
    assert_eq!(stats["sectors"].as_array().unwrap().len(), 3, "{stats}");
    // Probes: every hill, every sector, the center.
    assert_eq!(f.probes.aps.len(), n);
    for b in ["2.4", "5", "6"] {
        let p = f.probes.point(&format!("sector:{b}")).unwrap();
        assert!(f.rect.contains(p));
    }
    assert!(f.probes.point("center").is_some());
    // Names never overlap.
    let quads = r.name_quads();
    assert!(quads.len() >= 4);
    for (i, p) in quads.iter().enumerate() {
        for q in &quads[i + 1..] {
            assert!(!quads_intersect(p, q));
        }
    }
    // The peak probe of a hill hovers that hill (unless an identical
    // hill shares the spot).
    let bss = view.bss();
    let mut ok = 0;
    for (m, p) in f.probes.aps.clone() {
        let got = r.hover(&view, p).hovered;
        if got == Some(m) {
            ok += 1;
            continue;
        }
        let me = bss.iter().find(|b| b.bssid == m).unwrap();
        let other = bss.iter().find(|b| Some(b.bssid) == got).unwrap();
        assert!(
            other.ranges == me.ranges && (other.rssi_dbm - me.rssi_dbm).abs() <= 3,
            "{m} at {p:?} hovered {got:?}"
        );
    }
    assert!(ok * 10 >= n * 8, "{ok} of {n}");
    // A click on the disc selects the connected access point.
    let center = f.probes.point("center").unwrap();
    r.frame(&view, vec![egui::Event::PointerMoved(center)]);
    let press = |pressed| egui::Event::PointerButton {
        pos: center,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    r.frame(&view, vec![press(true)]);
    let f = r.frame(&view, vec![press(false)]);
    assert_eq!(
        f.clicked,
        Some(RingHit::Ap(view.connected_bssid().unwrap()))
    );
}

#[test]
fn a_new_scan_pulses_and_eases_then_rests() {
    let mut view = view_of(&demo_obs(6_000));
    let mut r = Rig::new();
    r.settle(&view);
    view.apply(
        Event::Snapshot(snapshot_of(2, 12_000, &demo_obs(12_000))),
        1.0,
    );
    let f = r.frame(&view, Vec::new());
    assert!(f.repaint);
    assert!(r.st.pulse_start.is_some());
    let f = r.settle(&view);
    assert!(
        !f.repaint,
        "{} {:?} {}",
        r.st.stats(),
        r.st.pulse_start,
        r.st.ghosts.len()
    );
    assert!(r.st.pulse_start.is_none());
    // Animations off: nothing moves at all (egui's own first frames
    // aside).
    let mut r = Rig::new();
    r.animate = false;
    r.frame(&view, Vec::new());
    r.frame(&view, Vec::new());
    let f = r.frame(&view, Vec::new());
    assert!(!f.repaint);
    assert!(!r.st.stats.animating);
}

#[test]
fn odd_airspaces_render_without_panic() {
    let base = demo_obs(6_000);
    let in_band =
        |o: &Observation, lo: u32, hi: u32| (lo * 1000..=hi * 1000).contains(&o.center_khz);
    let crowd: Vec<Observation> = (0..500u32)
        .map(|k| {
            let mut o = base[k as usize % base.len()].clone();
            o.bssid = [0x02, 0xAA, 0, 0, (k >> 8) as u8, k as u8];
            o.rssi_dbm = -92 + (k as i32 * 7) % 60;
            o.connected = k == 3;
            o
        })
        .collect();
    let mut cases: Vec<(&str, Vec<Observation>)> = vec![
        ("none", Vec::new()),
        ("one", base[..1].to_vec()),
        ("crowd", crowd),
        ("hidden", base.clone()),
        (
            "2.4 only",
            base.iter()
                .filter(|o| in_band(o, 2400, 2500))
                .cloned()
                .collect(),
        ),
        (
            "6 only",
            base.iter()
                .filter(|o| in_band(o, 5925, 7125))
                .cloned()
                .collect(),
        ),
    ];
    cases.extend([("width unknown", base.clone()), ("80+80", base.clone())]);
    let view_for = |name: &str, obs: &[Observation]| {
        let edit: fn(&mut airring_core::bss::Bss) = match name {
            "hidden" => |b| {
                b.hidden = true;
                b.ssid.clear();
                b.ssid_display = None;
            },
            // A driver that passed no width elements: 20 MHz, unknown.
            "width unknown" => |b| {
                b.width_known = false;
                b.width = airring_core::types::ChannelWidth::W20;
                let c = b.center_mhz;
                b.ranges = vec![FreqRange {
                    lo_mhz: c.saturating_sub(10),
                    hi_mhz: c + 10,
                }];
            },
            // Every 5 GHz 80 MHz access point as 80+80 (a second segment
            // in U-NII-3, or in U-NII-1 for those already there).
            "80+80" => |b| {
                if b.band == Band::G5
                    && b.ranges.len() == 1
                    && b.ranges[0].hi_mhz - b.ranges[0].lo_mhz == 80
                {
                    b.width = airring_core::types::ChannelWidth::W80p80;
                    let second = if b.ranges[0].lo_mhz >= 5735 {
                        FreqRange {
                            lo_mhz: 5170,
                            hi_mhz: 5250,
                        }
                    } else {
                        FreqRange {
                            lo_mhz: 5735,
                            hi_mhz: 5815,
                        }
                    };
                    b.ranges.push(second);
                    b.ranges.sort_by_key(|r| r.lo_mhz);
                }
            },
            _ => return view_of(obs),
        };
        let mut v = view_of(&[]);
        v.apply(Event::Snapshot(snapshot_edit(2, 6_000, obs, edit)), 0.0);
        v
    };
    for (name, obs) in cases {
        let view = view_for(name, &obs);
        for (w, h, dark) in [
            (900.0, 700.0, false),
            (300.0, 260.0, true),
            (60.0, 40.0, false),
        ] {
            for band in BandFilter::ALL {
                for mode in [ColorMode::Ssid, ColorMode::Security, ColorMode::Generation] {
                    let mut r = Rig::new();
                    r.size = vec2(w, h);
                    r.dark = dark;
                    r.band = band;
                    r.mode = mode;
                    let f = r.settle(&view);
                    assert!(!f.repaint, "{name}");
                    let stats = r.st.stats();
                    let drawn = stats["arcs"].as_u64().unwrap() as usize;
                    assert!(drawn <= view.rows().len(), "{name}");
                    // Hover everywhere: no panic.
                    for k in 0..12 {
                        let a = TAU * k as f32 / 12.0;
                        let p = f.rect.center() + vec2(a.sin(), -a.cos()) * (w.min(h) * 0.35);
                        r.hover(&view, p);
                    }
                    if w < 100.0 {
                        continue;
                    }
                    let quads = r.name_quads();
                    for (i, p) in quads.iter().enumerate() {
                        for q in &quads[i + 1..] {
                            assert!(!quads_intersect(p, q), "{name}");
                        }
                    }
                }
            }
        }
        // The rules on the sector set.
        let view = view_for(name, &obs);
        let mut r = Rig::new();
        r.settle(&view);
        let sectors = r.st.stats()["sectors"].as_array().unwrap().len();
        match name {
            "6 only" => assert_eq!(sectors, 3, "6 GHz shows with its access points"),
            "2.4 only" | "none" => assert_eq!(sectors, 2, "{name}"),
            _ => {}
        }
        // Hidden names get no labels.
        if name == "hidden" {
            let texts: Vec<String> =
                r.st.hill_cache
                    .as_ref()
                    .unwrap()
                    .shapes
                    .iter()
                    .filter_map(|s| match s {
                        egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                        _ => None,
                    })
                    .collect();
            assert!(texts.len() <= 1, "only the connected glyph: {texts:?}");
        }
    }
}

#[test]
fn every_access_point_hidden_by_the_user() {
    let view = view_of(&demo_obs(6_000));
    let mut r = Rig::new();
    r.hidden = view
        .rows()
        .iter()
        .filter_map(|row| view.bss().get(row.index).map(|b| b.bssid))
        .collect();
    let f = r.settle(&view);
    assert!(!f.repaint);
    assert_eq!(r.st.stats.arcs, 0);
    assert!(f.probes.aps.is_empty());
    // 2.4 and 5 GHz stay (the 6 GHz sector needs a visible access point).
    assert_eq!(r.st.stats()["sectors"].as_array().unwrap().len(), 2);
    for k in 0..24 {
        let a = TAU * k as f32 / 24.0;
        let p = f.rect.center() + vec2(a.sin(), -a.cos()) * 200.0;
        assert_eq!(r.hover(&view, p).hovered, None);
    }
}

#[test]
fn selection_dims_the_others() {
    let view = view_of(&demo_obs(6_000));
    let pal = crate::theme::pal(false);
    let b = &view.bss()[0];
    let hill = Hill {
        bssid: b.bssid,
        band: b.band,
        ranges: b.ranges.clone(),
        rssi: -50.0,
        color: egui::Color32::from_rgb(200, 40, 40),
        connected: false,
        stale: false,
        matches: true,
        hidden_ssid: false,
        width_known: true,
        name: Some("x".into()),
    };
    let other = Mac([2, 0, 0, 0, 0, 1]);
    let normal = style(&hill, None, None, &pal);
    let selected = style(&hill, Some(hill.bssid), None, &pal);
    let dimmed = style(&hill, Some(other), None, &pal);
    assert!(selected.fill.a() > normal.fill.a());
    assert!(dimmed.fill.a() < normal.fill.a() && dimmed.line.a() < normal.line.a());
    assert!(selected.width > normal.width);
    // Hidden names and unknown widths are dashed; stale ones fade.
    assert!(
        style(
            &Hill {
                hidden_ssid: true,
                ..hill.clone()
            },
            None,
            None,
            &pal
        )
        .dashed
    );
    assert!(
        style(
            &Hill {
                width_known: false,
                ..hill.clone()
            },
            None,
            None,
            &pal
        )
        .dashed
    );
    let stale = style(
        &Hill {
            stale: true,
            ..hill.clone()
        },
        None,
        None,
        &pal,
    );
    assert!(stale.fill.a() < normal.fill.a() && stale.text == 0.0);
    // The connected one has the thick outline.
    assert!(
        style(
            &Hill {
                connected: true,
                ..hill
            },
            None,
            None,
            &pal
        )
        .width
            >= 2.5
    );
}
