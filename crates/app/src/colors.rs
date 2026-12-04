//! Ring, table and legend colors.
//!
//! Colors are designed in OKLCH (perceptual lightness, chroma, hue) and
//! converted to sRGB, as in RingScan and LanRing, so hues spaced around the
//! wheel look equally bright. Out-of-gamut colors keep their lightness and
//! hue and lose chroma until they fit.
//!
//! * **SSID mode** ([`ssid_color`]): one of [`SSID_HUES`] hues per network
//!   name, chosen by a hash of the raw SSID bytes, so the same name gets
//!   the same hue in both themes, on every BSSID and in every run. Hidden
//!   networks are a neutral gray.
//! * **Security mode** ([`security_color`]): open and WEP red, WPA amber,
//!   WPA2 (and Enhanced Open) a neutral slate, WPA3 green.
//! * **Generation mode** ([`generation_color`]): a ramp from gray (legacy)
//!   over amber, green and cyan to blue and violet (Wi-Fi 7).
//! * **Bands** ([`band_color`]): 2.4 GHz teal, 5 GHz blue, 6 GHz violet,
//!   as in the logo.
//!
//! Every color is checked against both theme backgrounds in the tests (a
//! minimum contrast, so an access point never vanishes into the track).

use airring_core::types::{Auth, Band, WifiGen};
use eframe::egui::Color32;

/// sRGB color from OKLCH (`l` 0..1, chroma ~0..0.37, hue in degrees),
/// reducing chroma until it fits the sRGB gamut.
pub fn oklch(l: f32, c: f32, h_deg: f32) -> Color32 {
    let h = h_deg.to_radians();
    let (sin, cos) = h.sin_cos();
    let mut lo = 0.0f32;
    let mut hi = c.max(0.0);
    if let Some(rgb) = oklab_to_srgb(l, hi * cos, hi * sin) {
        return to_color(rgb);
    }
    // Binary search for the largest chroma inside the gamut.
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if oklab_to_srgb(l, mid * cos, mid * sin).is_some() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    to_color(oklab_to_srgb(l, lo * cos, lo * sin).unwrap_or([l, l, l]))
}

/// OKLab → gamma-encoded sRGB in 0..1, or None if outside the gamut.
fn oklab_to_srgb(l: f32, a: f32, b: f32) -> Option<[f32; 3]> {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let lin = [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ];
    const EPS: f32 = 1e-4;
    if lin.iter().any(|&v| !(-EPS..=1.0 + EPS).contains(&v)) {
        return None;
    }
    Some(lin.map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }))
}

fn to_color(rgb: [f32; 3]) -> Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(q(rgb[0]), q(rgb[1]), q(rgb[2]))
}

/// Linear interpolation in gamma space (good enough for UI tints).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

// ---------------------------------------------------------------------------
// SSID palette
// ---------------------------------------------------------------------------

/// Number of hues of the SSID palette.
pub const SSID_HUES: usize = 16;

/// (lightness, chroma, hue) of the 16 SSID hues on the light theme. Hues
/// step around the wheel by 22.5°; the order interleaves them (0°, 180°,
/// 90°, 270°, ...) so two neighbors in the list are far apart, and the
/// lightness alternates a little so hues close on the wheel stay apart.
const SSID_LCH: [(f32, f32, f32); SSID_HUES] = [
    (0.60, 0.17, 25.0),
    (0.60, 0.13, 205.0),
    (0.72, 0.15, 115.0),
    (0.58, 0.17, 295.0),
    (0.70, 0.15, 70.0),
    (0.62, 0.15, 250.0),
    (0.66, 0.16, 160.0),
    (0.62, 0.19, 340.0),
    (0.66, 0.16, 47.0),
    (0.52, 0.14, 232.0),
    (0.74, 0.16, 92.0),
    (0.56, 0.18, 318.0),
    (0.68, 0.13, 182.0),
    (0.58, 0.16, 272.0),
    (0.64, 0.15, 138.0),
    (0.64, 0.18, 2.0),
];

/// FNV-1a (64 bit) of the raw SSID bytes: stable across runs, builds and
/// platforms (no `std` hasher, whose seed may change).
pub fn ssid_hash(raw: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in raw {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The palette index of an SSID.
pub fn ssid_index(raw: &[u8]) -> usize {
    // Fold the high bits in: FNV's low bits alone mix poorly for short
    // inputs.
    let h = ssid_hash(raw);
    ((h ^ (h >> 29) ^ (h >> 47)) % SSID_HUES as u64) as usize
}

/// The color of palette entry `i` (mod [`SSID_HUES`]).
pub fn palette_color(i: usize, dark: bool) -> Color32 {
    let (l, c, h) = SSID_LCH[i % SSID_HUES];
    if dark {
        oklch(l + 0.08, c * 0.92, h)
    } else {
        oklch(l, c, h)
    }
}

/// The SSID-mode color: a palette hue per name, gray for a hidden network
/// (`raw` empty or all zero).
pub fn ssid_color(raw: &[u8], hidden: bool, dark: bool) -> Color32 {
    if hidden || raw.iter().all(|&b| b == 0) {
        return hidden_color(dark);
    }
    palette_color(ssid_index(raw), dark)
}

/// Hidden networks (no name broadcast).
pub fn hidden_color(dark: bool) -> Color32 {
    if dark {
        oklch(0.64, 0.0, 0.0)
    } else {
        oklch(0.66, 0.0, 0.0)
    }
}

// ---------------------------------------------------------------------------
// Bands
// ---------------------------------------------------------------------------

/// The band colors of the logo (2.4 teal, 5 blue, 6 violet); a little
/// lighter on the dark theme.
pub fn band_color(band: Band, dark: bool) -> Color32 {
    match (band, dark) {
        (Band::G2_4, false) => Color32::from_rgb(0x0E, 0x9E, 0x8A),
        (Band::G2_4, true) => Color32::from_rgb(0x2F, 0xC8, 0xB0),
        (Band::G5, false) => Color32::from_rgb(0x2F, 0x7C, 0xF6),
        (Band::G5, true) => Color32::from_rgb(0x5C, 0x9C, 0xFF),
        (Band::G6, false) => Color32::from_rgb(0x8B, 0x5C, 0xF6),
        (Band::G6, true) => Color32::from_rgb(0xA7, 0x86, 0xFF),
    }
}

// ---------------------------------------------------------------------------
// Security
// ---------------------------------------------------------------------------

/// The legend groups of the Security mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecClass {
    /// Open or WEP: anyone nearby can read the traffic.
    Insecure,
    /// WPA (TKIP era).
    Weak,
    /// WPA2 and Enhanced Open.
    Wpa2,
    /// WPA3.
    Wpa3,
    /// Elements present but not understood.
    Unknown,
}

impl SecClass {
    /// All classes, in legend order.
    pub const ALL: [SecClass; 5] = [
        SecClass::Insecure,
        SecClass::Weak,
        SecClass::Wpa2,
        SecClass::Wpa3,
        SecClass::Unknown,
    ];

    /// The class of an authentication family.
    pub fn of(auth: Auth) -> SecClass {
        match auth {
            Auth::Open | Auth::Wep => SecClass::Insecure,
            Auth::Wpa => SecClass::Weak,
            Auth::Wpa2Personal | Auth::Wpa2Enterprise | Auth::Owe => SecClass::Wpa2,
            Auth::Wpa3Personal | Auth::Wpa3Enterprise => SecClass::Wpa3,
            Auth::Unknown => SecClass::Unknown,
        }
    }
}

/// The Security-mode color of a class.
pub fn sec_class_color(c: SecClass, dark: bool) -> Color32 {
    let (l, ch, h) = match c {
        SecClass::Insecure => (0.58, 0.20, 27.0),
        SecClass::Weak => (0.72, 0.16, 70.0),
        SecClass::Wpa2 => (0.60, 0.05, 250.0),
        SecClass::Wpa3 => (0.62, 0.16, 148.0),
        SecClass::Unknown => (0.70, 0.0, 0.0),
    };
    if dark {
        oklch(l + 0.08, ch * 0.92, h)
    } else {
        oklch(l, ch, h)
    }
}

/// The Security-mode color of an authentication family.
pub fn security_color(auth: Auth, dark: bool) -> Color32 {
    sec_class_color(SecClass::of(auth), dark)
}

// ---------------------------------------------------------------------------
// Generations
// ---------------------------------------------------------------------------

/// Every generation, oldest first (the legend's order).
pub const GENERATIONS: [WifiGen; 6] = [
    WifiGen::Legacy,
    WifiGen::Wifi4,
    WifiGen::Wifi5,
    WifiGen::Wifi6,
    WifiGen::Wifi6E,
    WifiGen::Wifi7,
];

/// The Generation-mode color: gray for legacy, then amber, green, cyan,
/// blue and violet.
pub fn generation_color(g: WifiGen, dark: bool) -> Color32 {
    let (l, c, h) = match g {
        WifiGen::Legacy => (0.62, 0.02, 60.0),
        WifiGen::Wifi4 => (0.70, 0.15, 68.0),
        WifiGen::Wifi5 => (0.64, 0.16, 140.0),
        WifiGen::Wifi6 => (0.64, 0.12, 205.0),
        WifiGen::Wifi6E => (0.58, 0.16, 258.0),
        WifiGen::Wifi7 => (0.56, 0.19, 305.0),
    };
    if dark {
        oklch(l + 0.08, c * 0.92, h)
    } else {
        oklch(l, c, h)
    }
}

/// The faint track behind bars and the ring (alpha ≈ 0.06 of the text
/// color).
pub fn track_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 14)
    }
}

/// The signal bar color of an RSSI: green at -60 dBm and above, amber to
/// -75, red below.
pub fn signal_color(rssi_dbm: i32, dark: bool) -> Color32 {
    let (l, c, h) = if rssi_dbm >= -60 {
        (0.64, 0.16, 145.0)
    } else if rssi_dbm >= -75 {
        (0.72, 0.15, 75.0)
    } else {
        (0.60, 0.19, 28.0)
    };
    if dark {
        oklch(l + 0.06, c * 0.92, h)
    } else {
        oklch(l, c, h)
    }
}

/// How far an RSSI fills a signal bar: -95 dBm empty, -30 dBm full.
pub fn signal_fraction(rssi_dbm: i32) -> f32 {
    ((rssi_dbm as f32 + 95.0) / 65.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    /// Relative luminance (0..1) of an opaque color.
    fn luminance(c: Color32) -> f32 {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }

    /// WCAG contrast ratio of two opaque colors.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Distance in OKLab-ish terms: plain sRGB distance is enough to tell
    /// "the same color" from "a different one".
    fn dist(a: Color32, b: Color32) -> f32 {
        let d = |x: u8, y: u8| (f32::from(x) - f32::from(y)).powi(2);
        (d(a.r(), b.r()) + d(a.g(), b.g()) + d(a.b(), b.b())).sqrt()
    }

    #[test]
    fn oklch_known_values() {
        assert_eq!(oklch(1.0, 0.0, 0.0), Color32::from_rgb(255, 255, 255));
        assert_eq!(oklch(0.0, 0.0, 0.0), Color32::from_rgb(0, 0, 0));
        // Out-of-gamut chroma is reduced, never panics.
        let c = oklch(0.9, 0.4, 260.0);
        assert!(c.b() >= c.r());
    }

    /// Every palette color stands out from the content background of both
    /// themes, and the 16 hues are told apart.
    #[test]
    fn palette_reads_in_both_themes() {
        for dark in [false, true] {
            let bg = theme::pal(dark).bg;
            let colors: Vec<Color32> = (0..SSID_HUES).map(|i| palette_color(i, dark)).collect();
            for (i, &c) in colors.iter().enumerate() {
                assert!(
                    contrast(c, bg) >= 1.8,
                    "{i} dark={dark}: {}",
                    contrast(c, bg)
                );
                for (j, &d) in colors.iter().enumerate().skip(i + 1) {
                    assert!(dist(c, d) >= 24.0, "{i} vs {j} dark={dark}: {}", dist(c, d));
                }
            }
            for c in [
                hidden_color(dark),
                band_color(Band::G2_4, dark),
                band_color(Band::G5, dark),
                band_color(Band::G6, dark),
                signal_color(-50, dark),
                signal_color(-70, dark),
                signal_color(-90, dark),
            ]
            .into_iter()
            .chain(SecClass::ALL.map(|s| sec_class_color(s, dark)))
            .chain(GENERATIONS.map(|g| generation_color(g, dark)))
            {
                assert!(contrast(c, bg) >= 1.6, "dark={dark}: {c:?}");
            }
        }
    }

    /// The same SSID gets the same palette entry every time (the hash is
    /// fixed, not seeded), in both themes; names spread over the palette.
    #[test]
    fn ssid_colors_are_deterministic_and_spread() {
        // Pinned values: changing the hash would recolor every user's
        // networks between versions.
        assert_eq!(ssid_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(ssid_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
        let a = ssid_index(b"HomeNet");
        assert_eq!(a, ssid_index(b"HomeNet"));
        for dark in [false, true] {
            assert_eq!(ssid_color(b"HomeNet", false, dark), palette_color(a, dark));
        }
        // 1000 synthetic names use every hue, none more than 3x its share.
        let mut counts = [0usize; SSID_HUES];
        for i in 0..1000 {
            counts[ssid_index(format!("net-{i}").as_bytes())] += 1;
        }
        let fair = 1000 / SSID_HUES;
        for (i, &n) in counts.iter().enumerate() {
            assert!(n > 0 && n < 3 * fair, "hue {i}: {n}");
        }
        // Hidden networks are gray.
        assert_eq!(ssid_color(b"", false, true), hidden_color(true));
        assert_eq!(ssid_color(&[0, 0, 0], false, false), hidden_color(false));
        assert_eq!(ssid_color(b"x", true, false), hidden_color(false));
    }

    #[test]
    fn security_and_generation_colors() {
        assert_eq!(SecClass::of(Auth::Open), SecClass::Insecure);
        assert_eq!(SecClass::of(Auth::Wep), SecClass::Insecure);
        assert_eq!(SecClass::of(Auth::Wpa), SecClass::Weak);
        assert_eq!(SecClass::of(Auth::Owe), SecClass::Wpa2);
        assert_eq!(SecClass::of(Auth::Wpa3Enterprise), SecClass::Wpa3);
        let open = security_color(Auth::Open, false);
        assert!(open.r() > open.g() && open.r() > open.b(), "red: {open:?}");
        let wpa3 = security_color(Auth::Wpa3Personal, false);
        assert!(
            wpa3.g() > wpa3.r() && wpa3.g() > wpa3.b(),
            "green: {wpa3:?}"
        );
        let wpa = security_color(Auth::Wpa, false);
        assert!(wpa.r() > wpa.b() && wpa.g() > wpa.b(), "amber: {wpa:?}");
        let mut seen = Vec::new();
        for g in GENERATIONS {
            let c = generation_color(g, false);
            assert!(!seen.contains(&c), "{g:?}");
            seen.push(c);
        }
        assert_eq!(signal_fraction(-95), 0.0);
        assert_eq!(signal_fraction(-30), 1.0);
        assert_eq!(signal_fraction(-200), 0.0);
        assert!((signal_fraction(-62) - 0.5077).abs() < 0.01);
    }
}
