//! Fuzz-lite for the `ie` parser and the `chan` math (SPEC.md §2):
//! deterministic, seeded mutations of Builder-made blobs (bit flips,
//! truncation, lying lengths, element ID swaps, extension elements with
//! bogus lengths, splices, random garbage, 64 KiB blobs). Every input must
//! parse without panicking, with bounded output, and parse time must stay
//! linear in the blob size.
//!
//! The release build aborts on panic, so a panic here is a crash in the
//! field. Iteration counts multiply by `AIRRING_FUZZ_SCALE` (default 1).

use std::time::{Duration, Instant};

use airring_core::chan;
use airring_core::ie::build::Builder;
use airring_core::ie::{self, IeSummary, MAX_SSID, MAX_SUITES, MAX_TEXT_CHARS, reader};
use airring_core::types::{Auth, Band, ChannelWidth, Pmf};

/// SplitMix64 (the same generator as RingScan's, LanRing's and
/// `core::synth`).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x2545_f491_4f6c_dd1d)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (0 if `n == 0`).
    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }

    fn byte(&mut self) -> u8 {
        self.next_u64() as u8
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.byte()).collect()
    }
}

fn scale() -> usize {
    std::env::var("AIRRING_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

/// Element IDs worth swapping in: every one the parser looks at.
const IDS: [u8; 16] = [
    0, 1, 3, 7, 11, 45, 48, 50, 54, 61, 70, 127, 191, 192, 221, 255,
];
/// Extension IDs the parser looks at, plus a few neighbours.
const EXT_IDS: [u8; 6] = [35, 36, 106, 108, 0, 255];
/// Values that make length and count bytes lie.
const LIES: [u8; 9] = [0, 1, 2, 3, 4, 0x7F, 0x80, 0xFE, 0xFF];

/// Valid synthetic beacons covering every element the parser knows.
fn seeds() -> Vec<Vec<u8>> {
    let auths = [
        Auth::Owe,
        Auth::Wpa,
        Auth::Wpa2Personal,
        Auth::Wpa2Enterprise,
        Auth::Wpa3Personal,
        Auth::Wpa3Enterprise,
        Auth::Unknown,
    ];
    let mut out = vec![
        Builder::new()
            .ssid(b"seed-legacy")
            .rates(false)
            .ds(1)
            .finish(),
        Builder::new()
            .ssid(b"seed-g")
            .rates(true)
            .ds(6)
            .country(*b"UA")
            .ht(6, 1, 2)
            .rsn(Auth::Wpa2Personal, false, Pmf::None)
            .wpa()
            .finish(),
        Builder::new()
            .ssid(b"seed-ac")
            .rates(true)
            .ht(36, 1, 3)
            .vht(1, 42, 50, 3)
            .bss_load(12, 99)
            .wps("Device", "Maker")
            .roaming(true, true, true)
            .finish(),
        Builder::new()
            .ssid(b"seed-ax")
            .rates(true)
            .ht(149, 1, 4)
            .vht(1, 155, 0, 4)
            .he(None)
            .rsn(Auth::Wpa3Personal, true, Pmf::Capable)
            .finish(),
        Builder::new()
            .ssid(b"seed-6e")
            .he(Some((37, 3, 39, 47)))
            .rsn(Auth::Wpa3Personal, false, Pmf::Required)
            .finish(),
        Builder::new()
            .ssid(b"seed-be")
            .he(Some((1, 3, 7, 15)))
            .eht(4, 15, 31)
            .rsn(Auth::Wpa3Enterprise, false, Pmf::Required)
            .finish(),
        Builder::new()
            .ssid(b"")
            .owe_transition()
            .vht(3, 42, 155, 2)
            .finish(),
        Builder::new()
            .wps(&"w".repeat(400), &"m".repeat(400))
            .finish(),
        // 2.4 GHz 40 MHz below, 802.11b-only rates.
        Builder::new()
            .ssid(b"seed-ht-below")
            .rates(false)
            .ht(11, -1, 1)
            .finish(),
        // HE Operation with every optional field: VHT Operation
        // Information, Max Co-Hosted BSSID Indicator and 6 GHz Operation
        // Information (parameters bits 14, 15 and 17).
        Builder::new()
            .ssid(b"seed-he-opt")
            .ext_raw(
                36,
                &[
                    0x00, 0xC0, 0x02, 0x01, 0xFC, 0xFF, 1, 42, 50, 3, 37, 3, 39, 47, 6,
                ],
            )
            .finish(),
        // EHT Operation with the disabled subchannel bitmap (puncturing).
        Builder::new()
            .ssid(b"seed-eht-punct")
            .ext_raw(106, &[0x03, 0x11, 0x11, 0x11, 0x11, 4, 15, 31, 0x02, 0x00])
            .finish(),
    ];
    for auth in auths {
        for pmf in [Pmf::None, Pmf::Capable, Pmf::Required] {
            out.push(
                Builder::new()
                    .ssid(b"seed-sec")
                    .rsn(auth, pmf != Pmf::None, pmf)
                    .finish(),
            );
        }
    }
    out
}

/// Offsets of element headers in a well-formed prefix of `blob`.
fn headers(blob: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 2 <= blob.len() {
        out.push(pos);
        pos += 2 + usize::from(blob[pos + 1]);
    }
    out
}

/// One random mutation of `blob` in place.
fn mutate(rng: &mut Rng, blob: &mut Vec<u8>, seeds: &[Vec<u8>]) {
    match rng.below(10) {
        // Bit flips.
        0 => {
            for _ in 0..=rng.below(8) {
                if !blob.is_empty() {
                    let i = rng.below(blob.len());
                    blob[i] ^= 1 << rng.below(8);
                }
            }
        }
        // Truncation.
        1 => {
            let n = rng.below(blob.len() + 1);
            blob.truncate(n);
        }
        // A length byte lies.
        2 => {
            let h = headers(blob);
            if !h.is_empty() {
                let at = h[rng.below(h.len())];
                blob[at + 1] = rng.pick(&LIES);
            }
        }
        // Element ID swap.
        3 => {
            let h = headers(blob);
            if !h.is_empty() {
                let at = h[rng.below(h.len())];
                blob[at] = rng.pick(&IDS);
            }
        }
        // Extension element with a bogus length and random body.
        4 => {
            let body_len = rng.below(40);
            let mut el = vec![255, rng.pick(&LIES), rng.pick(&EXT_IDS)];
            el.extend(rng.bytes(body_len));
            let at = rng.below(blob.len() + 1);
            blob.splice(at..at, el);
        }
        // Well-formed element of a known ID with a random body.
        5 => {
            let id = rng.pick(&IDS);
            let n = rng.below(256);
            let mut el = vec![id, n as u8];
            el.extend(rng.bytes(n));
            let h = headers(blob);
            let at = if h.is_empty() {
                0
            } else {
                h[rng.below(h.len())]
            };
            blob.splice(at..at, el);
        }
        // Splice: prefix of this blob + suffix of another seed.
        6 => {
            let other = &seeds[rng.below(seeds.len())];
            let cut = rng.below(blob.len() + 1);
            let from = rng.below(other.len() + 1);
            blob.truncate(cut);
            blob.extend_from_slice(&other[from..]);
        }
        // Random garbage inserted.
        7 => {
            let n = 1 + rng.below(32);
            let garbage = rng.bytes(n);
            let at = rng.below(blob.len() + 1);
            blob.splice(at..at, garbage);
        }
        // Duplicate a chunk (repeated elements).
        8 => {
            if !blob.is_empty() {
                let a = rng.below(blob.len());
                let b = a + rng.below(blob.len() - a + 1);
                let chunk = blob[a..b].to_vec();
                blob.extend(chunk);
            }
        }
        // Random garbage blob.
        _ => {
            let n = rng.below(512);
            *blob = rng.bytes(n);
        }
    }
}

/// Bounds every parse result must satisfy.
fn check(s: &IeSummary) {
    if let Some(ssid) = &s.ssid {
        assert!(ssid.len() <= MAX_SSID);
    }
    for text in [&s.wps_name, &s.wps_manufacturer, &s.wps_model]
        .into_iter()
        .flatten()
    {
        assert!(text.chars().count() <= MAX_TEXT_CHARS);
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }
    for info in [&s.rsn, &s.wpa].into_iter().flatten() {
        assert!(info.pairwise.len() <= MAX_SUITES);
        assert!(info.akms.len() <= MAX_SUITES);
    }
    assert!(usize::from(s.element_count) <= reader::MAX_ELEMENTS);
    if let Some(n) = s.max_streams {
        assert!((1..=8).contains(&n));
    }
    for privacy in [false, true] {
        let _ = s.security(privacy);
    }
    let mut primaries: Vec<(Band, u16)> = Vec::new();
    for band in Band::ALL {
        let _ = s.generation(band);
        let list = chan::channels(band);
        primaries.push((band, list[0]));
        primaries.push((band, list[list.len() - 1]));
        primaries.push((band, 0));
        if let Some(ds) = s.ds_channel {
            primaries.push((band, u16::from(ds)));
        }
        if let Some(ht) = s.ht {
            primaries.push((band, u16::from(ht.primary)));
        }
        if let Some(h) = s.he_6ghz {
            primaries.push((band, u16::from(h.primary)));
        }
    }
    for (band, primary) in primaries {
        let l = s.layout(band, primary);
        assert!(l.ranges.len() <= 2);
        for r in &l.ranges {
            assert!(r.lo_mhz <= r.hi_mhz);
            assert!(r.hi_mhz - r.lo_mhz <= 320);
        }
        if let Some(p) = chan::center_freq(band, primary) {
            let first = l
                .ranges
                .first()
                .copied()
                .unwrap_or_else(|| panic!("no range for a valid primary {band:?} {primary}"));
            assert!(first.lo_mhz <= p && p <= first.hi_mhz);
        } else {
            assert!(l.ranges.is_empty());
        }
    }
}

#[test]
fn fuzz_mutations() {
    let seeds = seeds();
    for seed in &seeds {
        let s = ie::parse(seed);
        assert!(!s.truncated, "seeds are well-formed");
        check(&s);
    }
    let mut rng = Rng::new(0xA1_2B_1C);
    let total = 200_000 * scale();
    let mut truncated = 0usize;
    let mut with_ssid = 0usize;
    let mut hits = [0usize; 15];
    for i in 0..total {
        let mut blob = seeds[i % seeds.len()].clone();
        for _ in 0..=rng.below(3) {
            mutate(&mut rng, &mut blob, &seeds);
        }
        let s = ie::parse(&blob);
        check(&s);
        truncated += usize::from(s.truncated);
        with_ssid += usize::from(s.ssid.is_some());
        for (slot, hit) in hits.iter_mut().zip([
            s.rsn.is_some(),
            s.wpa.is_some(),
            s.ht.is_some(),
            s.vht.is_some(),
            s.he_6ghz.is_some(),
            s.eht.is_some(),
            s.wps_name.is_some(),
            s.capped,
            // VHT Operation Information taken from HE Operation.
            s.vht.is_some() && !s.ids.has(192),
            s.country.is_some(),
            s.bss_load.is_some(),
            s.owe_transition,
            s.roaming.k && s.roaming.v && s.roaming.r,
            s.max_streams.is_some(),
            s.only_dsss_rates,
        ]) {
            *slot += usize::from(hit);
        }
    }
    eprintln!(
        "{total} mutations: truncated {truncated}, ssid {with_ssid}, \
         rsn/wpa/ht/vht/he6/eht/wps/capped/he-vht/country/load/owe/kvr/streams/dsss {hits:?}"
    );
    // Every parse path was reached by mutated input. The element cap
    // (index 7) needs 256+ elements; `giant_blobs_are_bounded` covers it.
    for (i, &n) in hits.iter().enumerate() {
        assert!(i == 7 || n > 0, "path {i} never reached");
    }
    // The mutations hit both clean and broken paths.
    assert!(truncated > total / 10, "truncated {truncated} of {total}");
    assert!(with_ssid > total / 10, "ssid {with_ssid} of {total}");
}

/// 64 KiB blobs of several shapes.
fn giant_blobs(rng: &mut Rng) -> Vec<Vec<u8>> {
    const SIZE: usize = 64 * 1024;
    let mut out = Vec::new();
    // Random garbage.
    out.push(rng.bytes(SIZE));
    // Maximal vendor WPS fragments (the WPS buffer cap).
    let mut wps = Vec::with_capacity(SIZE);
    while wps.len() + 257 <= SIZE {
        wps.extend_from_slice(&[221, 255, 0x00, 0x50, 0xF2, 0x04]);
        for _ in 0..(251 / 4) {
            wps.extend_from_slice(&[0x10, 0x11, 0x00, 0x00]);
        }
        wps.extend_from_slice(&[0x10, 0x11, 0x00]);
    }
    out.push(wps);
    // Zero-length elements (hits the element cap).
    out.push([221u8, 0].repeat(SIZE / 2));
    // A long chain of extension elements with maximal bodies.
    let mut ext = Vec::with_capacity(SIZE);
    while ext.len() + 257 <= SIZE {
        ext.extend_from_slice(&[255, 255, 36, 0xFF, 0xFF, 0xFF]);
        ext.extend(rng.bytes(252));
    }
    out.push(ext);
    // RSN elements whose counts lie.
    let mut rsn = Vec::with_capacity(SIZE);
    while rsn.len() + 257 <= SIZE {
        rsn.extend_from_slice(&[48, 255, 1, 0, 0x00, 0x0F, 0xAC, 4, 0xFF, 0xFF]);
        rsn.extend(rng.bytes(247));
    }
    out.push(rsn);
    out
}

#[test]
fn giant_blobs_are_bounded() {
    let mut rng = Rng::new(64);
    for blob in giant_blobs(&mut rng) {
        assert!(blob.len() > 60 * 1024);
        let s = ie::parse(&blob);
        check(&s);
    }
}

/// Fastest of `runs` samples, each `reps` parses of `blob`.
fn best_time(blob: &[u8], runs: usize, reps: usize) -> Duration {
    (0..runs)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..reps {
                let s = ie::parse(std::hint::black_box(blob));
                std::hint::black_box(&s);
            }
            t.elapsed()
        })
        .min()
        .unwrap_or_default()
}

#[test]
fn parse_time_is_linear() {
    // Maximal elements of known IDs: every element is looked at.
    let mut rng = Rng::new(7);
    let element = |rng: &mut Rng| {
        let id = rng.pick(&IDS);
        let mut el = vec![id, 255];
        el.extend(rng.bytes(255));
        el
    };
    let small: Vec<u8> = (0..16).flat_map(|_| element(&mut rng)).collect();
    let big: Vec<u8> = (0..255).flat_map(|_| element(&mut rng)).collect();
    assert!(big.len() > 64_000);
    // The same number of bytes in both batches: 64 KiB blob 16 times vs
    // 4 KiB blob 255 times.
    let t_small = best_time(&small, 15, 255);
    let t_big = best_time(&big, 15, 16);
    eprintln!(
        "parse x255 of {} B: {:?}; x16 of {} B: {:?}; one 64 KiB parse: {:?}",
        small.len(),
        t_small,
        big.len(),
        t_big,
        t_big / 16
    );
    // Linear: equal bytes take about equal time (slack for timer noise).
    assert!(
        t_big <= t_small * 3 + Duration::from_micros(500),
        "superlinear: {t_small:?} -> {t_big:?}"
    );
    assert!(
        t_big / 16 < Duration::from_millis(20),
        "64 KiB took {t_big:?}"
    );
    for blob in giant_blobs(&mut rng) {
        let t = best_time(&blob, 5, 1);
        assert!(t < Duration::from_millis(20), "giant blob took {t:?}");
    }
}

#[test]
fn chan_random_inputs() {
    let mut rng = Rng::new(0xC4A7);
    let widths = [
        ChannelWidth::W20,
        ChannelWidth::W40,
        ChannelWidth::W80,
        ChannelWidth::W160,
        ChannelWidth::W80p80,
        ChannelWidth::W320,
    ];
    for _ in 0..50_000 * scale() {
        let band = rng.pick(&Band::ALL);
        let primary = if rng.below(2) == 0 {
            rng.pick(chan::channels(band))
        } else {
            rng.next_u64() as u16
        };
        let seg = |rng: &mut Rng| match rng.below(3) {
            0 => None,
            1 => Some(rng.next_u64() as u16),
            _ => Some(rng.below(240) as u16),
        };
        let (seg0, seg1) = (seg(&mut rng), seg(&mut rng));
        let width = rng.pick(&widths);
        let rr = chan::ranges(band, primary, width, seg0, seg1, rng.below(2) == 0);
        assert!(rr.len() <= 2);
        for r in &rr {
            assert!(r.lo_mhz <= r.hi_mhz);
        }
        let f = rng.next_u64() as u32 % 8000;
        if let Some((b, c)) = chan::channel_of(f) {
            assert_eq!(chan::center_freq(b, c), Some(f));
        }
        let _ = chan::nearest_channel(f);
        let _ = chan::overlap_mhz(
            rr.first().copied().unwrap_or(chan::band_range(band)),
            chan::band_range(band),
        );
    }
}
