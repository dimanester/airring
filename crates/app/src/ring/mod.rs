//! The channel ring: the airspace as a circle where the angle is the
//! frequency (SPEC.md §1.4 "Channel ring").
//!
//! # Contract
//!
//! The app talks to the ring only through [`show`]:
//!
//! ```text
//! pub fn show(ui: &mut Ui, state: &mut RingState, inp: RingInput<'_>) -> RingOutput
//! ```
//!
//! * [`RingState`] (kept by the app): the hills of the latest view and
//!   their hit index, the animations (RSSI eases, hills growing in and
//!   fading out, the layout moving, the scan pulse) and the cached meshes;
//!   [`RingState::stats`] for the harness log.
//! * [`RingInput`]: the view and what the app knows about it (palette,
//!   strings, color mode, band chip, the 6 GHz setting, selection and the
//!   table's hover, the search matches, hidden entries, labels, pins, the
//!   advice verdict for the connected band, the advice card's hovered
//!   candidate).
//! * [`RingOutput`]: the rect, the hovered access point, a click
//!   ([`RingHit`]), a double click, a secondary click (`context`: the app
//!   opens the shared menu on `response`) and the harness probes
//!   ([`RingProbes`]: `center`, `ap:<BSSID>` (a hill's peak),
//!   `sector:2.4|5|6`).
//! * The ring never changes app state and never starts anything; it asks
//!   for repaints only while something moves.
//!
//! # Drawing
//!
//! [`layout`] maps frequencies to angles (band sectors, compressed empty
//! sub-bands), [`geometry`] radii and the hill shape, [`mesh`] tessellates,
//! [`paint`] draws the backdrop, the pulse and the center disc, [`labels`]
//! places the names and the channel numbers, [`tooltip`] shows the fields.
//! A frame is: the backdrop (one cached mesh plus its lines and text), the
//! scan pulse, the hills (one mesh of fills in paint order, weak to
//! strong, the connected one and then the selected and hovered on top,
//! plus their outlines), the names, the center disc. At rest both parts
//! come from caches keyed by what they show; while something moves they
//! are rebuilt every frame.

pub mod geometry;
pub mod labels;
pub mod layout;
pub mod mesh;
pub mod paint;
pub mod tooltip;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use airring_core::Mac;
use airring_core::bss::Bss;
use airring_core::types::{Band, FreqRange};
use eframe::egui::{self, Color32, FontId, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, Ui};

use crate::colors;
use crate::i18n::Tr;
use crate::model::AirView;
use crate::settings::{BandFilter, ColorMode};
use crate::theme::{self, Pal};

pub use geometry::{Geometry, HillPart};
use layout::{Activity, LAYOUT_SECS, Layout, N_SPANS};
use mesh::{ease, ease_out};

/// How long an RSSI change takes, seconds.
pub const RSSI_SECS: f32 = 0.25;
/// How long a hill takes to grow in or fade out, seconds.
pub const APPEAR_SECS: f32 = 0.35;
/// Width of a hit-test bucket, MHz.
const BUCKET_MHZ: f32 = 5.0;

/// One access point as the ring draws it (the latest view's values).
#[derive(Clone, Debug, PartialEq)]
struct Hill {
    bssid: Mac,
    band: Band,
    ranges: Vec<FreqRange>,
    /// The snapshot's RSSI, dBm.
    rssi: f32,
    color: Color32,
    connected: bool,
    stale: bool,
    /// Passes the search.
    matches: bool,
    hidden_ssid: bool,
    width_known: bool,
    /// The name its label shows (`None` for a hidden network).
    name: Option<String>,
}

/// The animation of one access point.
#[derive(Clone, Copy, Debug)]
struct Anim {
    from: f32,
    to: f32,
    start: f64,
    /// When it appeared.
    born: f64,
}

impl Anim {
    fn rssi(&self, now: f64) -> f32 {
        let t = ((now - self.start) as f32 / RSSI_SECS).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * ease_out(t)
    }

    fn appear(&self, now: f64) -> f32 {
        ease_out(((now - self.born) as f32 / APPEAR_SECS).clamp(0.0, 1.0))
    }

    fn moving(&self, now: f64) -> bool {
        now - self.start < f64::from(RSSI_SECS) || now - self.born < f64::from(APPEAR_SECS)
    }
}

/// A hill that left the view, fading out where it was.
#[derive(Clone, Debug)]
struct Ghost {
    hill: Hill,
    rssi: f32,
    gone: f64,
}

/// What the cached backdrop shows.
#[derive(Clone, Debug, PartialEq)]
struct TrackKey {
    geo: Geometry,
    lay: Layout,
    dark: bool,
    lang: airring_core::Lang,
    busy: [bool; N_SPANS],
    own: Option<(Band, u16)>,
    ppp: f32,
}

/// What the cached hills show (at rest).
#[derive(Clone, Debug, PartialEq)]
struct HillKey {
    serial: u64,
    geo: Geometry,
    lay: Layout,
    selected: Option<Mac>,
    hovered: Option<Mac>,
    dark: bool,
    ppp: f32,
}

/// What the hills' probe points were found for: the hills as cached and
/// the table's hover (it decides the hit order).
type ProbeKey = (HillKey, Option<Mac>);

/// A cached mesh and the shapes over it.
struct Cached<K> {
    key: K,
    mesh: Arc<Mesh>,
    shapes: Vec<Shape>,
    count: usize,
}

/// Numbers for the harness log.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct RingStats {
    /// Hills drawn (fading ones included).
    pub arcs: usize,
    /// Vertices of the last hill mesh.
    pub vertices: usize,
    /// Time of the last hill mesh build, ms.
    pub mesh_ms: f32,
    /// Mesh builds so far.
    pub builds: u64,
    /// Names drawn in the last frame.
    pub labels: usize,
    /// Channel numbers on the scale.
    pub numbers: usize,
    /// Something moved in the last frame.
    pub animating: bool,
}

/// What the ring keeps between frames.
#[derive(Default)]
pub struct RingState {
    /// Key of the hills: view serial, filter serial, color mode, band
    /// chip, theme, the 6 GHz rule.
    key: Option<(u64, u64, ColorMode, BandFilter, bool, bool, bool)>,
    /// Bumped whenever `hills` is rebuilt.
    serial: u64,
    hills: Vec<Hill>,
    /// Hit index: 5 MHz bucket → hills whose base touches it.
    buckets: HashMap<u32, Vec<usize>>,
    anims: HashMap<Mac, Anim>,
    ghosts: Vec<Ghost>,
    /// The activity the target layout was computed for.
    activity: Option<Activity>,
    lay_from: Option<Layout>,
    lay_to: Option<Layout>,
    lay_start: f64,
    /// The snapshot round shown (a new one starts the pulse).
    seq: Option<u64>,
    pulse_start: Option<f64>,
    geo: Geometry,
    lay: Option<Layout>,
    track: Option<Cached<TrackKey>>,
    hill_cache: Option<Cached<HillKey>>,
    /// The hills' probe points (scripted runs only) and what they were
    /// found for: the hills as cached and the table's hover (the hit
    /// order). Each point takes a few hit tests, so with a thousand
    /// hills they are worth keeping between frames.
    ap_probes: Option<(ProbeKey, Vec<(Mac, Pos2)>)>,
    /// The font atlas' fill ratio at the end of the last frame: a lower
    /// one at the start of a frame means egui cleared the atlas, and the
    /// cached text points into the old one.
    atlas_fill: f32,
    stats: RingStats,
}

impl RingState {
    /// Statistics for the harness log.
    pub fn stats(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self.stats).unwrap_or_default();
        if let Some(m) = v.as_object_mut() {
            let lay = self
                .lay
                .unwrap_or_else(|| Layout::compute(&Activity::new([true, true, false])));
            let sectors: Vec<serde_json::Value> = Band::ALL
                .iter()
                .filter_map(|&b| {
                    lay.sector(b).map(|(a0, a1)| {
                        serde_json::json!([b.label(), (a1 - a0).to_degrees().round()])
                    })
                })
                .collect();
            m.insert("sectors".into(), sectors.into());
            let spans: Vec<f32> = (0..N_SPANS)
                .map(|i| (lay.width(i).to_degrees() * 10.0).round() / 10.0)
                .collect();
            m.insert("spans".into(), serde_json::json!(spans));
            m.insert("r_out".into(), serde_json::json!(self.geo.r_out));
        }
        v
    }
}

/// The advice's verdict on the connected access point's channel, worded
/// by the app ("Your channel is fine", "Better: channel 36").
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub text: String,
    /// Fine as it is (drawn in the success color; otherwise the accent).
    pub good: bool,
}

/// What the app gives the ring every frame.
pub struct RingInput<'a> {
    pub view: &'a AirView,
    pub pal: &'a Pal,
    pub tr: Tr,
    pub color_mode: ColorMode,
    /// The band chip: only that band is drawn, on the whole circle.
    pub band: BandFilter,
    /// The 6 GHz sector may show (the setting is not Never).
    pub six: bool,
    /// The 6 GHz setting is Always (otherwise the sector shows only when a
    /// 6 GHz access point is in the view).
    pub six_always: bool,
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
    /// Whether a BSSID is pinned to the history (tooltip).
    pub pinned: &'a dyn Fn(Mac) -> bool,
    /// The advice's verdict for the connected band (center disc).
    pub verdict: Option<Verdict>,
    /// The advice card's hovered candidate (highlighted on the ring).
    pub advice_hover: Option<(Band, FreqRange)>,
    /// Animate (RSSI eases, hills growing in, the layout, the pulse).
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

/// Probe points of the ring for the harness.
#[derive(Clone, Debug, Default)]
pub struct RingProbes {
    pub center: Option<Pos2>,
    /// The peak of every hill.
    pub aps: Vec<(Mac, Pos2)>,
    /// The middle of every band sector shown.
    pub sectors: Vec<(Band, Pos2)>,
}

impl RingProbes {
    /// The point of a probe name (without the `@`): `center`,
    /// `ap:<BSSID>`, `sector:2.4|5|6`.
    pub fn point(&self, name: &str) -> Option<Pos2> {
        if name == "center" {
            return self.center;
        }
        if let Some(b) = name.strip_prefix("sector:") {
            let band = match b {
                "2.4" | "2,4" | "24" => Band::G2_4,
                "5" => Band::G5,
                "6" => Band::G6,
                _ => return None,
            };
            return self
                .sectors
                .iter()
                .find(|(x, _)| *x == band)
                .map(|&(_, p)| p);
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

/// The paint order of hills given as (RSSI, connected, emphasis: 0 none,
/// 1 hovered, 2 selected): weak to strong, the connected one after them,
/// then the hovered and the selected one on top.
pub fn paint_order(items: &[(f32, bool, u8)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (items[a], items[b]);
        x.2.cmp(&y.2).then(x.1.cmp(&y.1)).then(x.0.total_cmp(&y.0))
    });
    order
}

/// How a hill is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Style {
    fill: Color32,
    line: Color32,
    width: f32,
    dashed: bool,
    /// Its label's opacity.
    text: f32,
}

/// The style of a hill (see the module docs of the crate README: fill
/// alpha per theme, emphasis, dimming, stale, hidden, unknown width).
fn style(h: &Hill, selected: Option<Mac>, hovered: Option<Mac>, pal: &Pal) -> Style {
    let mut color = h.color;
    if h.hidden_ssid {
        color = colors::mix(color, pal.text_faint, 0.35);
    }
    let base = if pal.dark { 0.14 } else { 0.10 };
    let emph = selected == Some(h.bssid) || hovered == Some(h.bssid);
    let (mut fill, mut line, mut text): (f32, f32, f32) = if emph {
        (base * 2.8, 1.0, 1.0)
    } else if selected.is_some() {
        (0.045, 0.30, 0.35)
    } else if hovered.is_some() {
        (base * 0.6, 0.65, 0.7)
    } else {
        (base, 1.0, 1.0)
    };
    if !h.matches {
        fill = fill.min(0.03);
        line = line.min(0.22);
        text = 0.0;
    }
    if h.stale {
        fill *= 0.45;
        line *= 0.55;
        text = 0.0;
    }
    let mut width = if h.connected { 2.6 } else { 1.3 };
    if emph {
        width += 0.7;
    }
    Style {
        fill: color.gamma_multiply(fill),
        line: color.gamma_multiply(line),
        width,
        dashed: h.hidden_ssid || !h.width_known,
        text,
    }
}

/// Draws the ring into the remaining space of `ui`.
pub fn show(ui: &mut Ui, st: &mut RingState, inp: RingInput<'_>) -> RingOutput {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click());
    let pal = inp.pal;
    let now = ui.input(|i| i.time);
    let ppp = ui.ctx().pixels_per_point();
    let geo = Geometry::new(rect);
    st.geo = geo;
    if ui.ctx().fonts(|f| f.font_atlas_fill_ratio()) < st.atlas_fill {
        st.track = None;
        st.hill_cache = None;
    }
    rebuild(st, &inp, now);
    let mut animating = false;

    // The layout, moving toward its target.
    let lay = match (st.lay_from, st.lay_to) {
        (Some(from), Some(to)) => {
            let t = ((now - st.lay_start) as f32 / LAYOUT_SECS).clamp(0.0, 1.0);
            if t < 1.0 && inp.animate {
                animating = true;
                Layout::lerp(&from, &to, ease(t))
            } else {
                to
            }
        }
        (_, Some(to)) => to,
        _ => Layout::compute(&Activity::new([true, true, false])),
    };
    st.lay = Some(lay);

    // The hills as drawn this frame: (hill, rssi, appear 0..1, ghost).
    let mut shown: Vec<(&Hill, f32, f32, bool)> =
        Vec::with_capacity(st.hills.len() + st.ghosts.len());
    for h in &st.hills {
        let (rssi, appear) = match st.anims.get(&h.bssid) {
            Some(a) if inp.animate => {
                animating |= a.moving(now);
                (a.rssi(now), a.appear(now))
            }
            _ => (h.rssi, 1.0),
        };
        shown.push((h, rssi, appear, false));
    }
    st.ghosts
        .retain(|g| inp.animate && ((now - g.gone) as f32) < APPEAR_SECS);
    for g in &st.ghosts {
        animating = true;
        let fade = 1.0 - ease_out(((now - g.gone) as f32 / APPEAR_SECS).clamp(0.0, 1.0));
        shown.push((&g.hill, g.rssi, fade, true));
    }
    // Parts per shown hill.
    let parts: Vec<Vec<HillPart>> = shown
        .iter()
        .map(|&(h, rssi, appear, ghost)| {
            let grow = if ghost { 1.0 } else { appear };
            let r_peak = geo.r_in + (geo.radius_of(rssi) - geo.r_in) * grow;
            h.ranges
                .iter()
                .filter_map(|&r| HillPart::of(&lay, h.band, r, r_peak))
                .collect()
        })
        .collect();

    // Hover and the hit test (live hills only).
    let hover_pos = resp.hover_pos();
    let n_live = st.hills.len();
    let selected = inp.selected;
    let table_hover = inp.hovered_from_table;
    let order_items = |hover: Option<Mac>| -> Vec<usize> {
        let items: Vec<(f32, bool, u8)> = shown
            .iter()
            .map(|&(h, rssi, _, _)| {
                let e = if selected == Some(h.bssid) {
                    2
                } else if hover == Some(h.bssid) {
                    1
                } else {
                    0
                };
                (rssi, h.connected, e)
            })
            .collect();
        paint_order(&items)
    };
    let mut rank = vec![usize::MAX; shown.len()];
    for (k, &i) in order_items(table_hover).iter().enumerate() {
        rank[i] = k;
    }
    let hit_at = |p: Pos2| -> Option<usize> {
        let (r, a) = geo.polar_of(p);
        if r > geo.r_out + 6.0 {
            return None;
        }
        let f = lay.freq_at(a)?;
        let bucket = st.buckets.get(&((f / BUCKET_MHZ) as u32))?;
        let mut cands: Vec<usize> = bucket.iter().copied().filter(|&i| i < n_live).collect();
        cands.sort_by_key(|&i| rank[i]);
        geometry::pick(
            cands
                .iter()
                .flat_map(|&i| parts[i].iter().map(move |p| (i, p))),
            a,
            r,
            geo.r_in,
        )
    };
    let hit_idx = hover_pos.and_then(&hit_at);
    let hovered = hit_idx.map(|i| st.hills[i].bssid);
    let in_disc = |p: Pos2| p.distance(geo.center) <= geo.r_disc;
    let connected_hill = st.hills.iter().find(|h| h.connected).map(|h| h.bssid);
    let disc_hover = hover_pos.is_some_and(in_disc) && connected_hill.is_some();
    let emph_hover = hovered.or(table_hover);

    let painter = ui.painter_at(rect);

    // Backdrop.
    let busy = {
        let mut b = [false; N_SPANS];
        if let Some(act) = &st.activity {
            for (k, x) in b.iter_mut().enumerate() {
                *x = act.load[k] > 0.0;
            }
        }
        b
    };
    let own = inp.view.connected().map(|b| (b.band, b.channel));
    let tkey = TrackKey {
        geo,
        lay,
        dark: pal.dark,
        lang: inp.tr.lang,
        busy,
        own,
        ppp,
    };
    if st.track.as_ref().is_none_or(|c| c.key != tkey) {
        let tin = paint::TrackIn {
            pal,
            tr: inp.tr,
            busy,
            own,
        };
        let (mesh, shapes, numbers) = paint::track(&painter, &geo, &lay, &tin);
        st.track = Some(Cached {
            key: tkey,
            mesh: Arc::new(mesh),
            shapes,
            count: numbers,
        });
    }
    if let Some(c) = &st.track {
        painter.add(Shape::Mesh(Arc::clone(&c.mesh)));
        painter.extend(c.shapes.iter().cloned());
        st.stats.numbers = c.count;
    }
    if let Some(cand) = inp.advice_hover {
        painter.extend(paint::candidate(&geo, &lay, cand, pal, false));
    }

    // The scan pulse.
    if let Some(start) = st.pulse_start {
        match paint::pulse(&geo, (now - start) as f32, pal) {
            Some(s) if inp.animate => {
                painter.add(s);
                animating = true;
            }
            _ => st.pulse_start = None,
        }
    }

    // Hills.
    let hkey = HillKey {
        serial: st.serial,
        geo,
        lay,
        selected,
        hovered: emph_hover,
        dark: pal.dark,
        ppp,
    };
    let fresh = animating || st.hill_cache.as_ref().is_none_or(|c| c.key != hkey);
    let probe_key = (hkey.clone(), table_hover);
    if fresh {
        let started = Instant::now();
        let order = order_items(emph_hover);
        let mut mesh = Mesh::default();
        let mut lines: Vec<Shape> = Vec::new();
        for &i in &order {
            let (h, _, appear, _) = shown[i];
            let s = style(h, selected, emph_hover, pal);
            for p in &parts[i] {
                mesh::hill_fill(
                    &mut mesh,
                    geo.center,
                    p,
                    geo.r_in,
                    s.fill.gamma_multiply(appear),
                );
            }
            hill_lines(&mut lines, &geo, &parts[i], s, appear);
        }
        let mut shapes = vec![Shape::mesh(mesh)];
        let vertices = match &shapes[0] {
            Shape::Mesh(m) => m.vertices.len(),
            _ => 0,
        };
        shapes.extend(lines);
        let names = name_labels(
            &painter, &geo, &shown, &parts, &order, selected, emph_hover, pal,
        );
        let count = names.len();
        shapes.extend(names);
        st.stats.mesh_ms = started.elapsed().as_secs_f32() * 1000.0;
        st.stats.vertices = vertices;
        st.stats.builds += 1;
        st.stats.labels = count;
        // Split the mesh out again so the cache holds it by `Arc`.
        let mesh = match shapes.remove(0) {
            Shape::Mesh(m) => m,
            _ => Arc::new(Mesh::default()),
        };
        st.hill_cache = Some(Cached {
            key: hkey,
            mesh,
            shapes,
            count,
        });
    }
    if let Some(c) = &st.hill_cache {
        painter.add(Shape::Mesh(Arc::clone(&c.mesh)));
        painter.extend(c.shapes.iter().cloned());
    }
    st.stats.arcs = shown.len();
    if let Some(cand) = inp.advice_hover {
        painter.extend(paint::candidate(&geo, &lay, cand, pal, true));
    }

    // Center disc.
    paint::center_disc(&painter, &geo, pal, &disc_lines(&inp, st), disc_hover);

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
    if hovered.is_some() || disc_hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if let Some(p) = resp.interact_pointer_pos() {
        let hit = hit_at(p).map(|i| st.hills[i].bssid);
        if resp.clicked() && !inp.popup_was_open {
            out.clicked = Some(match hit {
                Some(m) => RingHit::Ap(m),
                None if in_disc(p) => connected_hill.map_or(RingHit::Center, RingHit::Ap),
                None => RingHit::Empty,
            });
        }
        if resp.double_clicked() {
            out.double_clicked = hit;
        }
        if resp.secondary_clicked() {
            out.context = hit;
        }
    }
    // Tooltip.
    if let (Some(i), Some(p)) = (hit_idx, hover_pos)
        && !egui::Popup::is_any_open(ui.ctx())
        && let Some(b) = inp.view.find(st.hills[i].bssid)
    {
        let color = style(&st.hills[i], None, None, pal).line;
        tooltip::show(ui.ctx(), p, b, &inp, color);
    }

    // Probes.
    let mut probes = RingProbes {
        center: Some(geo.center),
        ..RingProbes::default()
    };
    // The hills' points only for scripted runs (`harness::enable_probes`):
    // each takes up to 21 hit tests.
    if crate::harness::probes_enabled(ui.ctx()) {
        let stale = fresh || st.ap_probes.as_ref().is_none_or(|(k, _)| *k != probe_key);
        if stale {
            let mut aps = Vec::with_capacity(n_live);
            for (i, h) in st.hills.iter().enumerate() {
                if let Some(p) = probe_point(&geo, &parts[i], |q| hit_at(q) == Some(i)) {
                    aps.push((h.bssid, p));
                }
            }
            st.ap_probes = Some((probe_key, aps));
        }
        if let Some((_, aps)) = &st.ap_probes {
            probes.aps.clone_from(aps);
        }
    }
    for band in Band::ALL {
        if let Some((a0, a1)) = lay.sector(band) {
            let r = (geo.r_in + geo.r_out) * 0.5;
            probes.sectors.push((band, geo.point(r, (a0 + a1) * 0.5)));
        }
    }
    out.probes = Some(probes);
    out.response = Some(resp);
    st.stats.animating = animating;
    st.atlas_fill = ui.ctx().fonts(|f| f.font_atlas_fill_ratio());
    if animating {
        ui.ctx().request_repaint();
    }
    out
}

/// The probe point of a hill: a point just under its top where the hit
/// test finds it (`hits`), searched across the top and a little deeper;
/// the middle of the top when none is.
fn probe_point(geo: &Geometry, parts: &[HillPart], hits: impl Fn(Pos2) -> bool) -> Option<Pos2> {
    let first = parts.first()?;
    let mid = |p: &HillPart| {
        let depth = ((p.r_peak - geo.r_in) * 0.5).min(4.0);
        geo.point(p.r_peak - depth, p.peak_angle())
    };
    for p in parts {
        let h = p.r_peak - geo.r_in;
        for depth in [4.0f32, 1.5, 8.0] {
            for t in [0.5f32, 0.3, 0.7, 0.15, 0.85, 0.02, 0.98] {
                let q = geo.point(p.r_peak - depth.min(h * 0.5), p.t0 + (p.t1 - p.t0) * t);
                if hits(q) {
                    return Some(q);
                }
            }
        }
    }
    Some(mid(first))
}

/// The outline of a hill (dashed when its width is unknown or its name
/// hidden) and, for 80+80, the thin line joining its two parts.
fn hill_lines(out: &mut Vec<Shape>, geo: &Geometry, parts: &[HillPart], s: Style, alpha: f32) {
    let stroke = Stroke::new(s.width, s.line.gamma_multiply(alpha));
    for p in parts {
        let pts = mesh::hill_outline(geo.center, p, geo.r_in);
        if s.dashed {
            out.extend(Shape::dashed_line(&pts, stroke, 5.0, 3.5));
        } else {
            out.push(Shape::line(pts, stroke));
        }
    }
    if let [a, b] = parts {
        let (x, y) = if a.t1 <= b.t0 { (a, b) } else { (b, a) };
        let r = x.r_peak.min(y.r_peak);
        out.push(Shape::line(
            mesh::arc_points(geo.center, (x.t1, y.t0), r),
            Stroke::new(1.0, s.line.gamma_multiply(alpha * 0.7)),
        ));
    }
}

/// The names at the peaks (see [`labels`]) and the Wi-Fi glyph of the
/// connected access point.
#[allow(clippy::too_many_arguments)]
fn name_labels(
    painter: &egui::Painter,
    geo: &Geometry,
    shown: &[(&Hill, f32, f32, bool)],
    parts: &[Vec<HillPart>],
    order: &[usize],
    selected: Option<Mac>,
    hovered: Option<Mac>,
    pal: &Pal,
) -> Vec<Shape> {
    let mut out = Vec::new();
    let small = geo.r_out < labels::NAMES_MIN_R_OUT;
    let font = FontId::proportional((geo.r_out * 0.065).clamp(10.0, labels::NAME_SIZE));
    let h = painter.fonts_mut(|f| f.row_height(&font));
    // Candidates: selected, hovered, connected, then by RSSI.
    let mut cands: Vec<usize> = order
        .iter()
        .rev()
        .copied()
        .filter(|&i| {
            let (_, _, appear, ghost) = shown[i];
            !ghost && appear > 0.5 && !parts[i].is_empty()
        })
        .collect();
    let prio = |i: usize| {
        let b = shown[i].0.bssid;
        if Some(b) == selected {
            0
        } else if Some(b) == hovered {
            1
        } else if shown[i].0.connected {
            2
        } else {
            3
        }
    };
    cands.sort_by(|&a, &b| {
        prio(a)
            .cmp(&prio(b))
            .then(shown[b].1.total_cmp(&shown[a].1))
    });
    let max = ((geo.r_out / 14.0) as usize).clamp(4, 32);
    let mut slots: Vec<labels::Slot> = Vec::new();
    let mut glyph_done = false;
    for i in cands {
        let (hill, _, appear, _) = shown[i];
        let s = style(hill, selected, hovered, pal);
        let p = parts[i][0];
        let connected = hill.connected;
        if small || slots.len() >= max || s.text <= 0.0 {
            if connected && !glyph_done && !small {
                glyph_done = true;
                glyph_at(painter, geo, &p, s, &mut out);
            }
            continue;
        }
        let glyph = connected.then_some(theme::icon::WIFI);
        let text = hill.name.as_deref().unwrap_or("");
        let color = pal.text.gamma_multiply(s.text);
        let feet = (p.b0, p.t0, p.t1, p.b1);
        // Both orientations, the one that shows more of the name first
        // (tangential on a tie); the next one when the first collides.
        let mut options: Vec<(usize, labels::NameSpot, Arc<egui::Galley>)> = [
            labels::name_spot(geo, feet, p.r_peak, h),
            labels::radial_spot(geo, feet, p.r_peak, h),
        ]
        .into_iter()
        .flatten()
        .filter_map(|spot| {
            let g = if text.is_empty() {
                glyph.and_then(|gl| {
                    labels::fit_text(painter, Some(gl), "", &font, color, spot.max_w, 0)
                })
            } else {
                labels::fit_text(painter, glyph, text, &font, color, spot.max_w, 6)
            }?;
            let shown = g.text().chars().filter(|&c| c != '…').count();
            Some((shown, spot, g))
        })
        .collect();
        options.sort_by_key(|o| std::cmp::Reverse(o.0));
        let mut placed = false;
        for (_, spot, g) in options {
            let (rc, rot, slot) = spot.place(g.size().x, g.size().y);
            if slots.iter().any(|o| o.hits(&slot)) {
                continue;
            }
            slots.push(slot);
            out.push(labels::Label::centered(g, geo.point(rc, spot.a), rot).shape(appear));
            placed = true;
            break;
        }
        if connected && !glyph_done {
            glyph_done = true;
            if !placed {
                glyph_at(painter, geo, &p, s, &mut out);
            }
        }
    }
    out
}

/// The connected access point's Wi-Fi glyph at its peak (inside when the
/// hill is tall enough, else just above).
fn glyph_at(painter: &egui::Painter, geo: &Geometry, p: &HillPart, s: Style, out: &mut Vec<Shape>) {
    let r = if p.r_peak - geo.r_in >= 18.0 {
        p.r_peak - 9.0
    } else {
        p.r_peak + 9.0
    };
    let a = p.peak_angle();
    let galley = painter.layout_no_wrap(
        theme::icon::WIFI.to_string(),
        theme::icon_font(11.0),
        s.line,
    );
    out.push(labels::Label::centered(galley, geo.point(r, a), labels::tangential(a)).shape(1.0));
}

/// The lines of the center disc: the connected network (name, level,
/// band · channel · width, rates, the advice's verdict), or "Not
/// connected" with the counts, or "Nothing heard yet".
fn disc_lines(inp: &RingInput<'_>, st: &RingState) -> Vec<paint::DiscLine> {
    let tr = inp.tr;
    let s = tr.s;
    let pal = inp.pal;
    let r = st.geo.r_disc;
    let big = (r * 0.40).clamp(16.0, 40.0);
    let name_size = (r * 0.19).clamp(11.0, 16.0);
    let small = (r * 0.155).clamp(9.5, 12.5);
    let line =
        |text: String, font: FontId, color: Color32, min_r: f32, space: f32| paint::DiscLine {
            text,
            font,
            color,
            min_r,
            space,
            shrink: false,
            short: None,
        };
    let view = inp.view;
    let Some(snap) = view.snapshot() else {
        return vec![paint::DiscLine {
            shrink: true,
            ..line(
                s.ring_empty.into(),
                FontId::proportional(13.0),
                pal.text_dim,
                0.0,
                0.0,
            )
        }];
    };
    let entry = view.connected();
    let Some(conn) = snap.connection.as_ref() else {
        let c = view.counts(inp.hidden);
        return vec![
            paint::DiscLine {
                shrink: true,
                ..line(
                    s.ring_not_connected.into(),
                    theme::semibold(name_size),
                    pal.text_dim,
                    0.0,
                    0.0,
                )
            },
            line(
                tr.n_aps(c.aps as u64),
                FontId::proportional(small),
                pal.text_faint,
                40.0,
                4.0,
            ),
            line(
                tr.n_networks(c.networks as u64),
                FontId::proportional(small),
                pal.text_faint,
                48.0,
                1.0,
            ),
        ];
    };
    let name = conn
        .ssid
        .clone()
        .or_else(|| entry.and_then(|b| b.ssid_display.clone()))
        .unwrap_or_else(|| s.hidden_ssid.to_string());
    let mut out = vec![line(name, theme::semibold(name_size), pal.text, 34.0, 0.0)];
    if let Some(rssi) = conn.rssi_dbm.or(entry.map(|b| b.rssi_dbm)) {
        out.push(paint::DiscLine {
            shrink: true,
            ..line(
                tr.dbm(rssi),
                theme::semibold(big),
                colors::signal_color(rssi, pal.dark),
                0.0,
                0.0,
            )
        });
    }
    if let Some(b) = entry {
        let ch_w = format!(
            "{} {} · {}",
            s.ring_ch,
            b.channel,
            tr.width(b.width, b.width_known)
        );
        out.push(paint::DiscLine {
            // A small disc drops the band (the rim names it).
            short: Some(ch_w.clone()),
            ..line(
                format!("{} · {ch_w}", tr.band(b.band)),
                FontId::proportional(small),
                pal.text_dim,
                36.0,
                0.0,
            )
        });
    }
    if conn.rx_rate_kbps > 0 || conn.tx_rate_kbps > 0 {
        out.push(line(
            format!(
                "↓ {} ↑ {}",
                tr.count(u64::from(conn.rx_rate_kbps / 1000)),
                tr.rate(conn.tx_rate_kbps)
            ),
            FontId::proportional(small),
            pal.text_faint,
            58.0,
            1.0,
        ));
    }
    if let Some(v) = &inp.verdict {
        let color = if v.good { pal.success } else { pal.accent };
        out.push(paint::DiscLine {
            shrink: true,
            ..line(v.text.clone(), theme::semibold(small), color, 46.0, 4.0)
        });
    }
    out
}

/// Rebuilds the hills and their hit index when the view or the filters
/// changed, and updates the animations, the layout target and the pulse.
fn rebuild(st: &mut RingState, inp: &RingInput<'_>, now: f64) {
    let view = inp.view;
    let seq = view.snapshot().map(|s| s.seq);
    if seq != st.seq {
        if st.seq.is_some() && seq.is_some() && inp.animate {
            st.pulse_start = Some(now);
        }
        st.seq = seq;
    }
    let has_six = view.rows().iter().any(|r| {
        view.bss().get(r.index).is_some_and(|b| {
            b.band == Band::G6 && !inp.hidden.contains(&b.bssid) && (!b.stale || inp.show_stale)
        })
    });
    let bands = layout::bands_shown(inp.band, inp.six, inp.six_always, has_six);
    let key = (
        view.serial(),
        inp.matches_serial,
        inp.color_mode,
        inp.band,
        inp.pal.dark,
        bands[2],
        inp.six_always,
    );
    if st.key == Some(key) {
        return;
    }
    st.key = Some(key);
    st.serial = st.serial.wrapping_add(1);
    let mut hills: Vec<Hill> = Vec::with_capacity(view.rows().len());
    for (i, r) in view.rows().iter().enumerate() {
        let Some(b) = view.bss().get(r.index) else {
            continue;
        };
        if !bands[layout::band_index(b.band)]
            || inp.hidden.contains(&b.bssid)
            || (b.stale && !inp.show_stale)
            || b.ranges.is_empty()
        {
            continue;
        }
        let matches = inp
            .matches
            .is_none_or(|m| m.get(i).copied().unwrap_or(false));
        let hidden_ssid = b.hidden || b.ssid_display.as_deref().is_none_or(str::is_empty);
        hills.push(Hill {
            bssid: b.bssid,
            band: b.band,
            ranges: b.ranges.clone(),
            rssi: b.rssi_dbm as f32,
            color: ap_color(b, inp.color_mode, inp.pal.dark),
            connected: view.is_connected(b),
            stale: b.stale,
            matches,
            hidden_ssid,
            width_known: b.width_known,
            name: (!hidden_ssid).then(|| b.ssid_display.clone()).flatten(),
        });
    }
    // Animations: eases toward new levels, new hills grow in, gone ones
    // fade out where they were.
    let new_set: HashSet<Mac> = hills.iter().map(|h| h.bssid).collect();
    for old in &st.hills {
        if !new_set.contains(&old.bssid) && inp.animate {
            let rssi = st.anims.get(&old.bssid).map_or(old.rssi, |a| a.rssi(now));
            st.ghosts.push(Ghost {
                hill: old.clone(),
                rssi,
                gone: now,
            });
        }
    }
    st.ghosts.retain(|g| !new_set.contains(&g.hill.bssid));
    let mut anims = HashMap::with_capacity(hills.len());
    for h in &hills {
        let a = match st.anims.get(&h.bssid) {
            Some(a) if a.to != h.rssi => Anim {
                from: a.rssi(now),
                to: h.rssi,
                start: now,
                born: a.born,
            },
            Some(a) => *a,
            None => Anim {
                from: h.rssi,
                to: h.rssi,
                start: f64::NEG_INFINITY,
                born: if inp.animate { now } else { f64::NEG_INFINITY },
            },
        };
        anims.insert(h.bssid, a);
    }
    st.anims = anims;
    // The hit index.
    st.buckets.clear();
    for (i, h) in hills.iter().enumerate() {
        for &r in &h.ranges {
            let (lo, hi) = geometry::base_range(r);
            for k in (lo.max(0.0) / BUCKET_MHZ) as u32..=(hi / BUCKET_MHZ) as u32 {
                st.buckets.entry(k).or_default().push(i);
            }
        }
    }
    // The layout's target.
    let mut act = Activity::new(bands);
    for h in &hills {
        let total: u32 = h.ranges.iter().map(|r| r.hi_mhz - r.lo_mhz).sum();
        for &r in &h.ranges {
            act.add(r, total);
        }
    }
    if st.activity.as_ref() != Some(&act) {
        let target = Layout::compute(&act);
        match (st.lay, inp.animate) {
            (Some(cur), true) => {
                st.lay_from = Some(cur);
                st.lay_start = now;
            }
            _ => {
                st.lay_from = None;
            }
        }
        st.lay_to = Some(target);
        st.activity = Some(act);
    }
    st.hills = hills;
}
