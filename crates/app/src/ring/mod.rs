//! The channel ring: the airspace as a circle where the angle is the
//! frequency (SPEC.md §1.4).
//!
//! **This is the M2 placeholder behind the ring contract** (documented in
//! the crate README); M3 replaces the internals (hills with sloped flanks,
//! compressed 5 GHz gaps, animated scan pulse) and keeps the contract:
//!
//! * [`RingState`]: what the ring keeps between frames (its geometry and
//!   hit index, rebuilt when the view's serial, the filter or the size
//!   change);
//! * [`RingInput`]: what the app gives it every frame;
//! * [`RingOutput`]: what it reports back (hover, clicks, the context
//!   menu target, the harness probes);
//! * [`show`]: draws it into the remaining space of `ui`.
//!
//! The placeholder: the circle is split into band sectors (2.4 GHz and
//! 5 GHz; 6 GHz when asked for), each mapping its band edges linearly to
//! its angle span, clockwise from 12 o'clock. Every access point is an
//! annular sector over each of its occupied ranges, from the inner track
//! to a radius given by its RSSI (−95 dBm at the track, −30 dBm at the
//! edge), translucent fill and a solid outline, colored by the color mode.
//! Weak access points are drawn last (on top), the connected one after
//! them with a thick outline; with a selection the others dim. The hit
//! test looks up a 5 MHz bucket of the frequency under the pointer and
//! picks the smallest arc that holds it. The center disc shows the
//! connected network: SSID, dBm, channel and width, and the better channel
//! of the advice when there is one.

use std::collections::{HashMap, HashSet};

use airring_core::Mac;
use airring_core::bss::Bss;
use airring_core::types::{Band, FreqRange};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, Ui,
    vec2,
};

use crate::colors;
use crate::i18n::Tr;
use crate::model::AirView;
use crate::settings::{BandFilter, ColorMode};
use crate::theme::{self, Pal};

/// Weakest level drawn (at the inner track), dBm.
pub const RSSI_MIN: f32 = -95.0;
/// Strongest level drawn (at the outer edge), dBm.
pub const RSSI_MAX: f32 = -30.0;
/// Gap between band sectors, degrees.
const SECTOR_GAP_DEG: f32 = 5.0;
/// Width of a hit-test bucket, MHz.
const BUCKET_MHZ: u32 = 5;
/// Below this outer radius the channel numbers are left out.
const SCALE_MIN_R_OUT: f32 = 130.0;
/// Least distance (points along the scale) between two channel numbers.
const TICK_GAP: f32 = 22.0;
/// Least disc radius for the network name, for the band · channel · width
/// line, and for the "Better: channel N" line.
const DISC_NAME_R: f32 = 34.0;
const DISC_DETAIL_R: f32 = 42.0;
const DISC_BETTER_R: f32 = 50.0;

/// One band sector: its frequency range and angle span (radians, from 12
/// o'clock clockwise).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sector {
    pub band: Band,
    pub range: FreqRange,
    pub a0: f32,
    pub a1: f32,
}

/// The band sectors of the circle: 2.4 GHz and 5 GHz, plus 6 GHz when
/// `six` (angle shares 25/45/30 %, or 35/65 % without 6 GHz).
pub fn sectors(six: bool) -> Vec<Sector> {
    let bands: &[(Band, f32)] = if six {
        &[(Band::G2_4, 0.25), (Band::G5, 0.45), (Band::G6, 0.30)]
    } else {
        &[(Band::G2_4, 0.35), (Band::G5, 0.65)]
    };
    let gap = SECTOR_GAP_DEG.to_radians();
    let usable = std::f32::consts::TAU - gap * bands.len() as f32;
    let mut a = gap * 0.5;
    bands
        .iter()
        .map(|&(band, share)| {
            let span = usable * share;
            let s = Sector {
                band,
                range: airring_core::chan::band_range(band),
                a0: a,
                a1: a + span,
            };
            a += span + gap;
            s
        })
        .collect()
}

/// The angle of a frequency (radians from 12 o'clock, clockwise), `None`
/// outside every sector.
pub fn angle_of(sectors: &[Sector], mhz: f32) -> Option<f32> {
    sectors.iter().find_map(|s| {
        let (lo, hi) = (s.range.lo_mhz as f32, s.range.hi_mhz as f32);
        (lo..=hi)
            .contains(&mhz)
            .then(|| s.a0 + (mhz - lo) / (hi - lo) * (s.a1 - s.a0))
    })
}

/// The frequency at an angle, `None` in a gap.
pub fn freq_at(sectors: &[Sector], angle: f32) -> Option<f32> {
    let a = angle.rem_euclid(std::f32::consts::TAU);
    sectors.iter().find_map(|s| {
        (s.a0..=s.a1).contains(&a).then(|| {
            let (lo, hi) = (s.range.lo_mhz as f32, s.range.hi_mhz as f32);
            lo + (a - s.a0) / (s.a1 - s.a0) * (hi - lo)
        })
    })
}

/// The point at `angle` (from 12 o'clock, clockwise) and `radius`.
pub fn polar(center: Pos2, angle: f32, radius: f32) -> Pos2 {
    center + vec2(angle.sin(), -angle.cos()) * radius
}

/// A radius fraction (0 = inner track, 1 = edge) of an RSSI.
pub fn rssi_frac(rssi: f32) -> f32 {
    ((rssi - RSSI_MIN) / (RSSI_MAX - RSSI_MIN)).clamp(0.0, 1.0)
}

/// Where the ring was drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub center: Pos2,
    /// Inner radius of the access point area (the channel scale inside).
    pub r_in: f32,
    /// Outer radius (−30 dBm).
    pub r_out: f32,
    /// Radius of the center disc.
    pub r_disc: f32,
}

impl Geometry {
    fn radius_of(&self, rssi: f32) -> f32 {
        self.r_in + (self.r_out - self.r_in) * rssi_frac(rssi)
    }
}

/// One drawable access point.
#[derive(Clone, Debug)]
struct Arc {
    bssid: Mac,
    ranges: Vec<FreqRange>,
    /// Drawn (animated) RSSI.
    rssi: f32,
    color: Color32,
    connected: bool,
    stale: bool,
    /// Passes the filter.
    matches: bool,
}

/// What the ring keeps between frames.
#[derive(Default)]
pub struct RingState {
    /// Key of the cached arcs: view serial, filter serial, color mode,
    /// band chip, theme, 6 GHz sector.
    key: Option<(u64, u64, ColorMode, BandFilter, bool, bool)>,
    arcs: Vec<Arc>,
    /// Hit index: bucket (5 MHz) → arcs whose ranges touch it.
    buckets: HashMap<u32, Vec<usize>>,
    sectors: Vec<Sector>,
    geometry: Geometry,
    /// The RSSI each access point was drawn at last (for the animation).
    shown_rssi: HashMap<Mac, f32>,
}

impl RingState {
    /// Statistics for the harness log.
    pub fn stats(&self) -> serde_json::Value {
        serde_json::json!({
            "arcs": self.arcs.len(),
            "buckets": self.buckets.len(),
            "sectors": self.sectors.iter().map(|s| s.band.label()).collect::<Vec<_>>(),
            "r_out": self.geometry.r_out,
        })
    }
}

/// What the app gives the ring every frame.
pub struct RingInput<'a> {
    pub view: &'a AirView,
    pub pal: &'a Pal,
    pub tr: Tr,
    pub color_mode: ColorMode,
    pub band: BandFilter,
    /// Show the 6 GHz sector.
    pub six: bool,
    pub selected: Option<Mac>,
    pub hovered_from_table: Option<Mac>,
    /// Which rows match the search (aligned with the view's rows; `None`
    /// = all); the others are dimmed.
    pub matches: Option<&'a [bool]>,
    /// Hidden by the user: not drawn.
    pub hidden: &'a HashSet<Mac>,
    /// Draw entries the last scan did not hear.
    pub show_stale: bool,
    /// Changes whenever `matches`, `hidden` or `show_stale` change.
    pub matches_serial: u64,
    /// The user's label of a BSSID (tooltip).
    pub label: &'a dyn Fn(Mac) -> Option<String>,
    /// Seconds since an entry was last heard (tooltip).
    pub age: &'a dyn Fn(&Bss) -> i64,
    /// Animate RSSI changes.
    pub animate: bool,
    /// A popup was open when the frame started (its closing click must
    /// not select).
    pub popup_was_open: bool,
}

/// What the ring was clicked on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RingHit {
    Ap(Mac),
    Center,
    /// The ring, but no access point.
    Empty,
}

/// Probe points of the ring for the harness (`@ap:<BSSID>`, `@center`).
#[derive(Clone, Debug, Default)]
pub struct RingProbes {
    pub center: Option<Pos2>,
    pub aps: Vec<(Mac, Pos2)>,
}

impl RingProbes {
    /// The point of a probe name, if the ring has it.
    pub fn point(&self, name: &str) -> Option<Pos2> {
        if name == "center" {
            return self.center;
        }
        let m: Mac = name.strip_prefix("ap:")?.parse().ok()?;
        self.aps.iter().find(|(b, _)| *b == m).map(|&(_, p)| p)
    }
}

/// What the ring reports back.
pub struct RingOutput {
    pub rect: Rect,
    pub hovered: Option<Mac>,
    pub clicked: Option<RingHit>,
    pub double_clicked: Option<Mac>,
    /// The access point a context menu opens for (this frame).
    pub context: Option<Mac>,
    /// The ring's response (the app attaches the context menu to it).
    pub response: Option<Response>,
    pub probes: Option<RingProbes>,
}

/// The color of an access point in a color mode.
pub fn ap_color(b: &Bss, mode: ColorMode, dark: bool) -> Color32 {
    crate::ap_table::swatch(b, mode, dark)
}

/// Draws the ring into the remaining space of `ui`.
pub fn show(ui: &mut Ui, st: &mut RingState, inp: RingInput<'_>) -> RingOutput {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click());
    let pal = inp.pal;
    let side = rect.width().min(rect.height());
    let r_out = (side * 0.5 - 34.0).max(40.0);
    // Room between the disc and the track for the channel numbers; a small
    // ring (the smallest window) leaves them out and gives the disc the
    // room instead.
    let gap = if r_out >= SCALE_MIN_R_OUT { 24.0 } else { 6.0 };
    let g = Geometry {
        center: rect.center(),
        r_in: r_out * 0.42,
        r_out,
        r_disc: r_out * 0.42 - gap,
    };
    st.geometry = g;
    rebuild(st, &inp);
    animate(st, &inp, ui.ctx());

    let painter = ui.painter_at(rect);
    draw_track(&painter, st, g, pal, inp.tr);
    let focus = inp.selected.or(inp.hovered_from_table);
    // Strong (large) first, weak on top; the connected one last.
    let mut order: Vec<usize> = (0..st.arcs.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (&st.arcs[a], &st.arcs[b]);
        x.connected
            .cmp(&y.connected)
            .then(y.rssi.total_cmp(&x.rssi))
    });
    let hover_pos = resp.hover_pos();
    let hovered = hover_pos.and_then(|p| hit(st, g, p));
    for &i in &order {
        let a = &st.arcs[i];
        let emphasized = focus == Some(a.bssid) || hovered == Some(a.bssid);
        let dim = (!a.matches) || (focus.is_some() && !emphasized && !a.connected);
        draw_arc(&painter, g, &st.sectors, a, dim, emphasized, pal);
    }
    let center_hover = hover_pos.is_some_and(|p| p.distance(g.center) <= g.r_disc);
    draw_center(&painter, g, &inp, center_hover);

    // Input.
    let mut out = RingOutput {
        rect,
        hovered,
        clicked: None,
        double_clicked: None,
        context: None,
        response: None,
        probes: None,
    };
    let in_center = |p: Pos2| p.distance(g.center) <= g.r_disc;
    if let Some(p) = resp.interact_pointer_pos() {
        if resp.clicked() && !inp.popup_was_open {
            out.clicked = Some(match hit(st, g, p) {
                Some(m) => RingHit::Ap(m),
                None if in_center(p) => RingHit::Center,
                None => RingHit::Empty,
            });
        }
        if resp.double_clicked() {
            out.double_clicked = hit(st, g, p);
        }
        if resp.secondary_clicked() {
            out.context = hit(st, g, p);
        }
    }
    if let Some(m) = hovered
        && let Some(b) = inp.view.find(m)
    {
        let b = b.clone();
        let resp2 = resp.clone();
        resp2.on_hover_ui_at_pointer(|ui| ap_tooltip(ui, &inp, &b));
    }
    out.probes = Some(RingProbes {
        center: Some(g.center),
        aps: st
            .arcs
            .iter()
            .filter_map(|a| probe_point(g, &st.sectors, a).map(|p| (a.bssid, p)))
            .collect(),
    });
    out.response = Some(resp);
    out
}

/// Rebuilds the arcs and the hit index when their inputs changed.
fn rebuild(st: &mut RingState, inp: &RingInput<'_>) {
    let key = (
        inp.view.serial(),
        inp.matches_serial,
        inp.color_mode,
        inp.band,
        inp.pal.dark,
        inp.six,
    );
    if st.key == Some(key) {
        return;
    }
    st.key = Some(key);
    st.sectors = sectors(inp.six);
    let view = inp.view;
    st.arcs = view
        .rows()
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let b = view.bss().get(r.index)?;
            if !inp.band.admits(b.band)
                || (b.band == Band::G6 && !inp.six)
                || inp.hidden.contains(&b.bssid)
                || (b.stale && !inp.show_stale)
            {
                return None;
            }
            let matches = inp
                .matches
                .is_none_or(|m| m.get(i).copied().unwrap_or(false));
            Some(Arc {
                bssid: b.bssid,
                ranges: b.ranges.clone(),
                rssi: st
                    .shown_rssi
                    .get(&b.bssid)
                    .copied()
                    .unwrap_or(b.rssi_dbm as f32),
                color: ap_color(b, inp.color_mode, inp.pal.dark),
                connected: view.is_connected(b),
                stale: b.stale,
                matches,
            })
        })
        .collect();
    st.buckets.clear();
    for (i, a) in st.arcs.iter().enumerate() {
        for r in &a.ranges {
            for k in (r.lo_mhz / BUCKET_MHZ)..=(r.hi_mhz / BUCKET_MHZ) {
                st.buckets.entry(k).or_default().push(i);
            }
        }
    }
    st.shown_rssi
        .retain(|m, _| st.arcs.iter().any(|a| a.bssid == *m));
}

/// Moves each drawn RSSI toward the snapshot's (0.25 s ease).
fn animate(st: &mut RingState, inp: &RingInput<'_>, ctx: &egui::Context) {
    for a in &mut st.arcs {
        let target = inp.view.find(a.bssid).map_or(a.rssi, |b| b.rssi_dbm as f32);
        let v = if inp.animate {
            ctx.animate_value_with_time(egui::Id::unique("ring-rssi").with(a.bssid.0), target, 0.25)
        } else {
            target
        };
        a.rssi = v;
        st.shown_rssi.insert(a.bssid, v);
    }
}

/// The access point under a point: the smallest arc that holds it.
fn hit(st: &RingState, g: Geometry, p: Pos2) -> Option<Mac> {
    let d = p - g.center;
    let r = d.length();
    if r < g.r_in || r > g.r_out + 2.0 {
        return None;
    }
    let angle = d.x.atan2(-d.y);
    let f = freq_at(&st.sectors, angle)?;
    let bucket = st.buckets.get(&(f as u32 / BUCKET_MHZ))?;
    bucket
        .iter()
        .map(|&i| &st.arcs[i])
        .filter(|a| {
            a.ranges
                .iter()
                .any(|x| (x.lo_mhz as f32..=x.hi_mhz as f32).contains(&f))
                && r <= g.radius_of(a.rssi) + 1.0
        })
        .min_by(|a, b| a.rssi.total_cmp(&b.rssi))
        .map(|a| a.bssid)
}

/// A point inside an access point's first arc (harness probes).
fn probe_point(g: Geometry, sectors: &[Sector], a: &Arc) -> Option<Pos2> {
    let r = a.ranges.first()?;
    let mid = (r.lo_mhz + r.hi_mhz) as f32 * 0.5;
    let ang = angle_of(sectors, mid)?;
    let rad = g.r_in + (g.radius_of(a.rssi) - g.r_in) * 0.85;
    Some(polar(g.center, ang, rad))
}

/// The sector backgrounds, the DFS tint, the channel scale and the band
/// labels.
fn draw_track(p: &egui::Painter, st: &RingState, g: Geometry, pal: &Pal, tr: Tr) {
    let track = colors::track_color(pal.dark);
    for s in &st.sectors {
        annulus(p, g.center, s.a0, s.a1, g.r_in, g.r_out, track);
        // Level circles every 10 dB.
        for db in [-90.0, -80.0, -70.0, -60.0, -50.0, -40.0] {
            let r = g.radius_of(db);
            arc_line(p, g.center, s.a0, s.a1, r, Stroke::new(1.0, pal.divider));
        }
        if s.band == Band::G5 {
            // DFS channels 52–144: 5250–5730 MHz.
            if let (Some(a0), Some(a1)) =
                (angle_of(&st.sectors, 5250.0), angle_of(&st.sectors, 5730.0))
            {
                let tint = colors::band_color(Band::G5, pal.dark).gamma_multiply(0.07);
                annulus(p, g.center, a0, a1, g.r_in - 10.0, g.r_in - 2.0, tint);
            }
        }
        // Band name outside the edge.
        let mid = (s.a0 + s.a1) * 0.5;
        p.text(
            polar(g.center, mid, g.r_out + 16.0),
            Align2::CENTER_CENTER,
            tr.band(s.band),
            theme::semibold(12.5),
            colors::band_color(s.band, pal.dark),
        );
        // Channel numbers on the inner scale.
        let ticks: &[u16] = match s.band {
            Band::G2_4 => &[1, 6, 11, 13],
            Band::G5 => &[36, 52, 100, 120, 149, 165],
            Band::G6 => &[1, 33, 65, 97, 129, 161, 193, 225],
        };
        if g.r_out < SCALE_MIN_R_OUT {
            continue;
        }
        // Numbers closer than this (along the scale) to the last one drawn
        // are left out, so they never run into each other.
        let label_r = g.r_in - 12.0;
        let mut last: Option<f32> = None;
        for &ch in ticks {
            let Some(f) = airring_core::chan::center_freq(s.band, ch) else {
                continue;
            };
            let Some(a) = angle_of(&st.sectors, f as f32) else {
                continue;
            };
            if last.is_some_and(|l| (a - l).abs() * label_r < TICK_GAP) {
                continue;
            }
            last = Some(a);
            p.line_segment(
                [polar(g.center, a, g.r_in - 4.0), polar(g.center, a, g.r_in)],
                Stroke::new(1.0, pal.text_faint),
            );
            p.text(
                polar(g.center, a, label_r),
                Align2::CENTER_CENTER,
                ch.to_string(),
                FontId::proportional(10.0),
                pal.text_faint,
            );
        }
    }
}

/// Fills an annular sector.
fn annulus(p: &egui::Painter, c: Pos2, a0: f32, a1: f32, r0: f32, r1: f32, color: Color32) {
    if a1 <= a0 || r1 <= r0 {
        return;
    }
    let n = (((a1 - a0) * r1 / 4.0).ceil() as usize).clamp(2, 256);
    let mut mesh = Mesh::default();
    for k in 0..=n {
        let a = a0 + (a1 - a0) * k as f32 / n as f32;
        mesh.colored_vertex(polar(c, a, r0), color);
        mesh.colored_vertex(polar(c, a, r1), color);
        if k > 0 {
            let i = (2 * k) as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// An arc line at radius `r`.
fn arc_line(p: &egui::Painter, c: Pos2, a0: f32, a1: f32, r: f32, stroke: Stroke) {
    let n = (((a1 - a0) * r / 4.0).ceil() as usize).clamp(2, 256);
    let pts: Vec<Pos2> = (0..=n)
        .map(|k| polar(c, a0 + (a1 - a0) * k as f32 / n as f32, r))
        .collect();
    p.add(Shape::line(pts, stroke));
}

fn draw_arc(
    p: &egui::Painter,
    g: Geometry,
    sectors: &[Sector],
    a: &Arc,
    dim: bool,
    emphasized: bool,
    pal: &Pal,
) {
    let r1 = g.radius_of(a.rssi).max(g.r_in + 3.0);
    let fill_alpha = match (dim, a.stale) {
        (true, _) => 0.05,
        (false, true) => 0.08,
        (false, false) if emphasized => 0.40,
        (false, false) => 0.20,
    };
    let line_alpha = if dim { 0.25 } else { 1.0 };
    let width = if a.connected {
        2.6
    } else if emphasized {
        2.0
    } else {
        1.2
    };
    for r in &a.ranges {
        let (Some(a0), Some(a1)) = (
            angle_of(sectors, r.lo_mhz as f32),
            angle_of(sectors, r.hi_mhz as f32),
        ) else {
            continue;
        };
        annulus(
            p,
            g.center,
            a0,
            a1,
            g.r_in,
            r1,
            a.color.gamma_multiply(fill_alpha),
        );
        // Outline: the two flanks and the top.
        let n = (((a1 - a0) * r1 / 4.0).ceil() as usize).clamp(2, 128);
        let mut pts = vec![polar(g.center, a0, g.r_in)];
        pts.extend((0..=n).map(|k| polar(g.center, a0 + (a1 - a0) * k as f32 / n as f32, r1)));
        pts.push(polar(g.center, a1, g.r_in));
        let mut color = a.color.gamma_multiply(line_alpha);
        if a.stale && !dim {
            color = colors::mix(color, pal.bg, 0.45);
        }
        p.add(Shape::line(pts, Stroke::new(width, color)));
    }
}

/// A short message centered on `at`, wrapped to `width`.
fn wrapped_center(p: &egui::Painter, at: Pos2, width: f32, text: &str, color: Color32) {
    let mut job =
        egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(13.0), color, width);
    job.halign = Align::Center;
    let galley = p.layout_job(job);
    let h = galley.size().y;
    p.galley(at - vec2(0.0, h * 0.5), galley, color);
}

/// The center disc: the connected network, or "not connected".
fn draw_center(p: &egui::Painter, g: Geometry, inp: &RingInput<'_>, hover: bool) {
    let pal = inp.pal;
    let tr = inp.tr;
    p.circle_filled(g.center + vec2(0.0, 2.0), g.r_disc, pal.shadow);
    let fill = if hover { pal.disc_hover } else { pal.disc };
    p.circle(g.center, g.r_disc, fill, Stroke::new(1.0, pal.border));
    let view = inp.view;
    let w = g.r_disc * 1.7;
    let fit = |s: &str, f: &FontId| -> String {
        let galley = p.layout_no_wrap(s.to_string(), f.clone(), pal.text);
        if galley.size().x <= w {
            return s.to_string();
        }
        let mut t: String = s.to_string();
        while !t.is_empty()
            && p.layout_no_wrap(format!("{t}…"), f.clone(), pal.text)
                .size()
                .x
                > w
        {
            t.pop();
        }
        format!("{t}…")
    };
    let Some(snap) = view.snapshot() else {
        wrapped_center(p, g.center, w, tr.s.ring_empty, pal.text_dim);
        return;
    };
    let Some(conn) = &snap.connection else {
        wrapped_center(p, g.center, w, tr.s.ring_not_connected, pal.text_dim);
        return;
    };
    let entry = view.connected();
    let name = conn
        .ssid
        .clone()
        .or_else(|| entry.and_then(|b| b.ssid_display.clone()))
        .unwrap_or_else(|| tr.s.hidden_ssid.to_string());
    let rssi = conn.rssi_dbm.or(entry.map(|b| b.rssi_dbm));
    let big = (g.r_disc * 0.34).clamp(14.0, 30.0);
    let small = (g.r_disc * 0.13).clamp(10.0, 13.0);
    let name_font = theme::semibold(small + 1.5);
    // A small disc keeps the level and drops the lines that would only
    // show a letter and an ellipsis.
    if g.r_disc >= DISC_NAME_R {
        p.text(
            g.center - vec2(0.0, big * 0.95),
            Align2::CENTER_CENTER,
            fit(&name, &name_font),
            name_font,
            pal.text,
        );
    }
    if let Some(r) = rssi {
        p.text(
            g.center,
            Align2::CENTER_CENTER,
            tr.dbm(r),
            theme::semibold(big),
            colors::signal_color(r, pal.dark),
        );
    }
    if let Some(b) = entry
        && g.r_disc >= DISC_DETAIL_R
    {
        let width = tr.width(b.width, b.width_known);
        let mut line = format!("{} · {} · {width}", tr.band(b.band), tr.channel(b.channel));
        if p.layout_no_wrap(line.clone(), FontId::proportional(small), pal.text)
            .size()
            .x
            > w
        {
            // A small disc drops the word "channel" before it cuts.
            line = format!("{} · {} · {width}", tr.band(b.band), b.channel);
        }
        p.text(
            g.center + vec2(0.0, big * 0.85),
            Align2::CENTER_CENTER,
            fit(&line, &FontId::proportional(small)),
            FontId::proportional(small),
            pal.text_dim,
        );
        // The better channel of its band, when the advice has one.
        if let Some(best) = snap.advice.band(b.band).and_then(|a| a.best())
            && !best.current
            && g.r_disc >= DISC_BETTER_R
        {
            p.text(
                g.center + vec2(0.0, big * 0.85 + small * 1.5),
                Align2::CENTER_CENTER,
                fit(&tr.better(best.channel), &FontId::proportional(small)),
                FontId::proportional(small),
                pal.accent,
            );
        }
    }
}

/// The tooltip of an access point: every field.
pub fn ap_tooltip(ui: &mut Ui, inp: &RingInput<'_>, b: &Bss) {
    let tr = inp.tr;
    let pal = inp.pal;
    let s = tr.s;
    ui.set_max_width(320.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
        ui.painter().rect_filled(
            Rect::from_center_size(r.center(), vec2(10.0, 10.0)),
            2.0,
            ap_color(b, inp.color_mode, pal.dark),
        );
        let name = b.ssid_or(s.hidden_ssid);
        ui.label(egui::RichText::new(name).font(theme::semibold(14.0)));
    });
    if let Some(l) = (inp.label)(b.bssid) {
        ui.label(egui::RichText::new(l).color(pal.accent));
    }
    // Field names in one column, values aligned in the next.
    let mut lines: Vec<(&str, String)> = Vec::new();
    let mut line = |k: &'static str, v: String| lines.push((k, v));
    let vendor = crate::ap_table::vendor_text(tr, b).unwrap_or("—");
    line("BSSID", format!("{} · {vendor}", b.bssid));
    line(
        s.card_channel,
        format!(
            "{} · {} · {}",
            tr.band(b.band),
            b.channel,
            tr.width(b.width, b.width_known)
        ),
    );
    line(s.tip_center, tr.mhz(b.center_mhz));
    line(
        s.card_signal,
        format!(
            "{} · {} {}",
            tr.dbm(b.rssi_dbm),
            s.tip_quality,
            tr.pct(b.link_quality)
        ),
    );
    line(s.card_security, tr.security_long(b.security));
    line(s.card_standard, tr.generation(b.generation).to_string());
    if let Some(l) = b.bss_load {
        line(
            s.tip_load,
            format!(
                "{} · {} {}",
                tr.pct(airring_core::advice::utilization_pct(l.utilization)),
                s.tip_stations,
                l.stations
            ),
        );
    }
    if let Some(n) = b.max_streams {
        line(s.tip_streams, n.to_string());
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
        line(s.tip_country, code);
    }
    if let Some(w) = b.wps_name.as_deref().or(b.wps_manufacturer.as_deref()) {
        line(s.tip_wps, w.to_string());
    }
    line(s.tip_seen, tr.ago_short((inp.age)(b)));
    ui.add_space(2.0);
    egui::Grid::new("ap-tip")
        .num_columns(2)
        .spacing(vec2(10.0, 3.0))
        .min_row_height(16.0)
        .show(ui, |ui| {
            for (k, v) in lines {
                ui.label(egui::RichText::new(k).size(12.0).color(pal.text_dim));
                ui.label(egui::RichText::new(v).size(12.5));
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn angle_and_frequency_map_both_ways() {
        for six in [false, true] {
            let s = sectors(six);
            assert_eq!(s.len(), if six { 3 } else { 2 });
            // Sectors in order, inside the circle, with gaps.
            assert!(s[0].a0 > 0.0);
            for w in s.windows(2) {
                assert!(w[1].a0 > w[0].a1);
            }
            assert!(s.last().unwrap().a1 < std::f32::consts::TAU);
            for f in [2412.0, 2437.0, 2484.0, 5180.0, 5500.0, 5825.0] {
                let a = angle_of(&s, f).unwrap();
                let back = freq_at(&s, a).unwrap();
                assert!((back - f).abs() < 0.05, "{f} → {a} → {back}");
            }
            // Clockwise: higher frequency, larger angle.
            assert!(angle_of(&s, 2412.0).unwrap() < angle_of(&s, 2462.0).unwrap());
            assert!(angle_of(&s, 2462.0).unwrap() < angle_of(&s, 5180.0).unwrap());
            assert_eq!(angle_of(&s, 3000.0), None);
            assert_eq!(angle_of(&s, 6500.0).is_some(), six);
            // The gaps between sectors have no frequency.
            assert_eq!(freq_at(&s, (s[0].a1 + s[1].a0) * 0.5), None);
        }
        assert_eq!(rssi_frac(-95.0), 0.0);
        assert_eq!(rssi_frac(-30.0), 1.0);
        assert_eq!(rssi_frac(-10.0), 1.0);
        let c = pos2(100.0, 100.0);
        let top = polar(c, 0.0, 10.0);
        assert!((top.y - 90.0).abs() < 1e-4 && (top.x - 100.0).abs() < 1e-4);
        let right = polar(c, std::f32::consts::FRAC_PI_2, 10.0);
        assert!((right.x - 110.0).abs() < 1e-4);
    }
}
