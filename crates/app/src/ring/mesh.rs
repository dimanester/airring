//! Tessellation (RingScan's / LanRing's machinery, adapted to hills):
//! annular sectors and hill fills as triangle strips in one [`Mesh`], arc
//! and hill outlines as polylines, and the ease curve.
//!
//! Edges of fills are smoothed by the window's 4× MSAA (egui only
//! feathers paths); outlines are paths and get egui's feathering. A strip
//! has about one segment per 3–4 points of its outer edge.

use eframe::egui::{Color32, Mesh, Pos2};

use super::geometry::{HillPart, polar};

/// Target length of one tessellation segment, points.
const SEG_LEN: f32 = 4.0;

/// Appends an annular sector (`a0..a1`, `r0..r1`) to `mesh`.
pub fn annulus(
    mesh: &mut Mesh,
    c: Pos2,
    (a0, a1): (f32, f32),
    (r0, r1): (f32, f32),
    color: Color32,
) {
    let span = a1 - a0;
    if span <= 1e-5 || r1 - r0 <= 0.05 || color.a() == 0 {
        return;
    }
    let n = ((span * r1) / SEG_LEN).ceil().clamp(1.0, 720.0) as usize;
    let base = mesh.vertices.len() as u32;
    mesh.reserve_vertices(2 * (n + 1));
    mesh.reserve_triangles(2 * n);
    for k in 0..=n {
        let a = a0 + span * k as f32 / n as f32;
        mesh.colored_vertex(polar(c, a, r0), color);
        mesh.colored_vertex(polar(c, a, r1), color);
    }
    strip_triangles(mesh, base, n);
}

/// The triangles of a strip of `n` segments starting at vertex `base`
/// (vertices in inner/outer pairs).
fn strip_triangles(mesh: &mut Mesh, base: u32, n: usize) {
    for k in 0..n as u32 {
        let i = base + 2 * k;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
}

/// Appends the fill of a hill (from the inner track `r_in` up to its
/// outline) to `mesh`.
pub fn hill_fill(mesh: &mut Mesh, c: Pos2, part: &HillPart, r_in: f32, color: Color32) {
    if color.a() == 0 || part.b1 - part.b0 <= 1e-5 {
        return;
    }
    let samples = part.samples();
    let n = samples.len().saturating_sub(1);
    if n == 0 {
        return;
    }
    let base = mesh.vertices.len() as u32;
    mesh.reserve_vertices(2 * samples.len());
    mesh.reserve_triangles(2 * n);
    for &a in &samples {
        let r = part.r_at(a, r_in).unwrap_or(r_in);
        mesh.colored_vertex(polar(c, a, r_in), color);
        mesh.colored_vertex(polar(c, a, r), color);
    }
    strip_triangles(mesh, base, n);
}

/// The outline of a hill: from its left foot over the top to its right
/// foot. A flank clipped at a span join or a band edge (no width) is a
/// straight radial edge down to the track.
pub fn hill_outline(c: Pos2, part: &HillPart, r_in: f32) -> Vec<Pos2> {
    let samples = part.samples();
    let mut out = Vec::with_capacity(samples.len() + 2);
    let r_of = |a: f32| part.r_at(a, r_in).unwrap_or(r_in);
    if let Some(&a) = samples.first()
        && r_of(a) > r_in + 0.5
    {
        out.push(polar(c, a, r_in));
    }
    out.extend(samples.iter().map(|&a| polar(c, a, r_of(a))));
    if let Some(&a) = samples.last()
        && r_of(a) > r_in + 0.5
    {
        out.push(polar(c, a, r_in));
    }
    out
}

/// Points along an arc of radius `r`.
pub fn arc_points(c: Pos2, (a0, a1): (f32, f32), r: f32) -> Vec<Pos2> {
    let span = (a1 - a0).max(0.0);
    let n = ((span * r) / SEG_LEN).ceil().clamp(1.0, 720.0) as usize;
    (0..=n)
        .map(|k| polar(c, a0 + span * k as f32 / n as f32, r))
        .collect()
}

/// easeInOutCubic
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// easeOutCubic (things that appear).
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}
