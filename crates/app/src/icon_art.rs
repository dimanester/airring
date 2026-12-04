//! The AirRing logo, rasterized from code.
//!
//! One source of truth for the artwork: `build.rs` includes this file (via
//! `#[path]`) to write the multi-size `.ico` that is embedded into the exe,
//! and the app calls [`render`] at run time for the window and taskbar icon.
//! It must therefore stay dependency-free and use only `core`/`std`.
//!
//! The logo is the app's channel ring in miniature: an outer ring of three
//! arcs, one per Wi-Fi band (2.4, 5 and 6 GHz, in the band colors of the
//! ring), around a slate disc with a white Wi-Fi fan (a dot and two arcs
//! opening upwards). Small sizes (16–24 px) draw a bolder fan: one wide,
//! thick arc, a larger dot, a slightly larger and darker disc for more
//! contrast, so the Wi-Fi sign stays crisp at 16 px. Every pixel is supersampled (8×8) for
//! clean anti-aliased edges.

#![allow(dead_code)]

/// Center disc color (slate blue).
const CENTER: [u8; 3] = [0x3A, 0x48, 0x6B];
/// The disc of the small sizes: a darker slate, for contrast with the fan.
const CENTER_SMALL: [u8; 3] = [0x28, 0x33, 0x50];
/// The Wi-Fi fan inside the disc.
const FAN: [u8; 3] = [0xF4, 0xF7, 0xFC];

/// Band arcs, clockwise from 12 o'clock: (start degree, end degree, color).
/// 2.4 GHz teal, 5 GHz blue (the widest band), 6 GHz violet.
const BANDS: &[(f32, f32, [u8; 3])] = &[
    (0.0, 105.0, [0x12, 0xB5, 0x9E]),
    (105.0, 265.0, [0x2F, 0x7C, 0xF6]),
    (265.0, 360.0, [0x8B, 0x5C, 0xF6]),
];

/// Renders the logo as `size`×`size` RGBA8 pixels (straight alpha, rows top
/// to bottom).
pub fn render(size: u32) -> Vec<u8> {
    let n = size.max(1) as usize;
    let small = size <= 24;
    let style = if small {
        Style {
            center_r: 0.70,
            ring: (0.80, 1.0),
            gap_px: 1.6,
            arcs: &[(0.60, 0.98)],
            dot_r: 0.27,
            fan_y: 0.48,
            spread: 1.3,
            center: CENTER_SMALL,
        }
    } else {
        Style {
            center_r: 0.64,
            ring: (0.76, 1.0),
            gap_px: (n as f32 / 24.0).max(1.5),
            arcs: &[(0.40, 0.56), (0.70, 0.86)],
            dot_r: 0.15,
            fan_y: 0.42,
            spread: 1.0,
            center: CENTER,
        }
    };
    let half = n as f32 / 2.0;
    const SS: usize = 8;
    let mut out = vec![0u8; n * n * 4];
    for py in 0..n {
        for px in 0..n {
            // Straight-alpha accumulation over the subsamples.
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32 - half;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32 - half;
                    if let Some(rgb) = sample(x, y, half, &style) {
                        acc[0] += f32::from(rgb[0]);
                        acc[1] += f32::from(rgb[1]);
                        acc[2] += f32::from(rgb[2]);
                        acc[3] += 1.0;
                    }
                }
            }
            let i = (py * n + px) * 4;
            if acc[3] > 0.0 {
                out[i] = (acc[0] / acc[3]).round() as u8;
                out[i + 1] = (acc[1] / acc[3]).round() as u8;
                out[i + 2] = (acc[2] / acc[3]).round() as u8;
                out[i + 3] = (acc[3] / (SS * SS) as f32 * 255.0).round() as u8;
            }
        }
    }
    out
}

struct Style {
    /// Disc radius and ring radii, as fractions of the half size.
    center_r: f32,
    ring: (f32, f32),
    /// Gap between band arcs, in pixels of the final image.
    gap_px: f32,
    /// Fan arcs as (inner, outer) radii, fractions of the disc radius,
    /// measured from the fan origin.
    arcs: &'static [(f32, f32)],
    /// Fan dot radius, fraction of the disc radius.
    dot_r: f32,
    /// Fan origin below the center, fraction of the disc radius.
    fan_y: f32,
    /// How wide the fan opens: |x| ≤ spread · (−y) from its origin (1 =
    /// 45° each side of straight up).
    spread: f32,
    /// The disc color.
    center: [u8; 3],
}

/// Color of the point `(x, y)` (pixels from the icon center), if covered.
fn sample(x: f32, y: f32, half: f32, s: &Style) -> Option<[u8; 3]> {
    let r = (x * x + y * y).sqrt();
    // A hair inside the edge so the ring is not clipped by the bitmap.
    let rn = r / (half - 0.25);
    if rn <= s.center_r {
        // Fan origin sits below the center so the fan looks centered.
        let disc = s.center_r * (half - 0.25);
        let (fx, fy) = (x / disc, y / disc - s.fan_y);
        let d = (fx * fx + fy * fy).sqrt();
        if d <= s.dot_r {
            return Some(FAN);
        }
        // Within the fan's opening, straight up from the origin.
        let up = fy < 0.0 && fx.abs() <= -fy * s.spread;
        if up && s.arcs.iter().any(|&(a, b)| d >= a && d <= b) {
            return Some(FAN);
        }
        return Some(s.center);
    }
    let (ri, ro) = s.ring;
    if rn < ri || rn > ro {
        return None;
    }
    // Clockwise from 12 o'clock, in degrees 0..360.
    let mut deg = x.atan2(-y).to_degrees();
    if deg < 0.0 {
        deg += 360.0;
    }
    // Gaps are a constant pixel width: convert to an angle at radius r.
    let gap_deg = (s.gap_px / 2.0 / r.max(1.0)).to_degrees();
    BANDS
        .iter()
        .find(|(a0, a1, _)| deg >= a0 + gap_deg && deg <= a1 - gap_deg)
        .map(|(_, _, c)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_every_size() {
        for size in [16, 24, 32, 48, 64, 256] {
            let px = render(size);
            assert_eq!(px.len(), (size * size * 4) as usize);
            // The center pixel is the opaque disc.
            let c = ((size / 2 * size + size / 2) * 4) as usize;
            assert_eq!(px[c + 3], 255);
            // The corners are transparent.
            assert_eq!(px[3], 0);
        }
    }

    /// With `AIRRING_ICON_DIR` set, writes the icon sizes as PNGs there to
    /// look at: each size at 1× on a light and a dark background (the
    /// taskbar's), and 8× (nearest neighbor). Does nothing otherwise.
    #[test]
    fn writes_the_icon_sizes_to_look_at() {
        let Some(dir) = std::env::var_os("AIRRING_ICON_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let bgs: [(&str, [u8; 3]); 2] =
            [("light", [0xF3, 0xF3, 0xF3]), ("dark", [0x20, 0x20, 0x20])];
        for size in [16u32, 20, 24, 32, 48, 256] {
            let px = render(size);
            let n = size as usize;
            for (name, bg) in bgs {
                for zoom in [1usize, 8] {
                    if zoom > 1 && size > 48 {
                        continue;
                    }
                    let m = n * zoom;
                    let mut img = eframe::egui::ColorImage::filled(
                        [m + 2 * zoom, m + 2 * zoom],
                        eframe::egui::Color32::from_rgb(bg[0], bg[1], bg[2]),
                    );
                    for y in 0..m {
                        for x in 0..m {
                            let i = ((y / zoom) * n + x / zoom) * 4;
                            let a = f32::from(px[i + 3]) / 255.0;
                            let mixc = |k: usize| {
                                (f32::from(px[i + k]) * a + f32::from(bg[k]) * (1.0 - a)).round()
                                    as u8
                            };
                            let w = m + 2 * zoom;
                            img.pixels[(y + zoom) * w + x + zoom] =
                                eframe::egui::Color32::from_rgb(mixc(0), mixc(1), mixc(2));
                        }
                    }
                    let file = dir.join(format!("icon-{size}-{name}-x{zoom}.png"));
                    crate::harness::save_png(&file, &img).expect("write the png");
                }
            }
        }
    }
}
