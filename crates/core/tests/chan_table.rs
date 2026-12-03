//! Table tests of `chan` (SPEC.md §2): every channel of every band round
//! trips, widths and segment rules give the right spectrum, overlaps, DFS,
//! the 2.4 GHz DSSS mask, edge frequencies and out-of-band inputs.

use airring_core::chan::{
    band_of, band_range, center_freq, channel_of, channels, is_dfs, is_valid_channel,
    nearest_channel, overlap_mhz, ranges, seg_center_mhz, segments,
};
use airring_core::types::{Band, ChannelWidth, FreqRange};

fn r(lo_mhz: u32, hi_mhz: u32) -> FreqRange {
    FreqRange { lo_mhz, hi_mhz }
}

#[test]
fn channel_counts() {
    assert_eq!(channels(Band::G2_4).len(), 14);
    assert_eq!(channels(Band::G5).len(), 37);
    assert_eq!(channels(Band::G6).len(), 60);
    for band in Band::ALL {
        assert!(
            channels(band).windows(2).all(|w| w[0] < w[1]),
            "{band:?} sorted"
        );
    }
}

#[test]
fn every_channel_round_trips() {
    for band in Band::ALL {
        for &ch in channels(band) {
            let f = center_freq(band, ch).unwrap_or_else(|| panic!("{band:?} {ch}"));
            assert_eq!(channel_of(f), Some((band, ch)), "{band:?} {ch} @ {f}");
            assert_eq!(band_of(f), Some(band));
            assert_eq!(nearest_channel(f), Some((band, ch)));
            assert!(is_valid_channel(band, ch));
            // The 20 MHz channel lies inside the band.
            let rr = ranges(band, ch, ChannelWidth::W20, None, None, false);
            assert_eq!(rr.len(), 1);
            let br = band_range(band);
            assert!(rr[0].lo_mhz >= br.lo_mhz && rr[0].hi_mhz <= br.hi_mhz);
        }
    }
}

#[test]
fn known_centers() {
    let cases = [
        (Band::G2_4, 1, 2412),
        (Band::G2_4, 6, 2437),
        (Band::G2_4, 11, 2462),
        (Band::G2_4, 13, 2472),
        (Band::G2_4, 14, 2484),
        (Band::G5, 32, 5160),
        (Band::G5, 36, 5180),
        (Band::G5, 64, 5320),
        (Band::G5, 68, 5340),
        (Band::G5, 96, 5480),
        (Band::G5, 100, 5500),
        (Band::G5, 144, 5720),
        (Band::G5, 149, 5745),
        (Band::G5, 165, 5825),
        (Band::G5, 177, 5885),
        (Band::G6, 1, 5955),
        (Band::G6, 2, 5935),
        (Band::G6, 5, 5975),
        (Band::G6, 37, 6135),
        (Band::G6, 233, 7115),
    ];
    for (band, ch, f) in cases {
        assert_eq!(center_freq(band, ch), Some(f), "{band:?} {ch}");
        assert_eq!(channel_of(f), Some((band, ch)));
    }
}

#[test]
fn invalid_channels_and_frequencies() {
    for (band, ch) in [
        (Band::G2_4, 0),
        (Band::G2_4, 15),
        (Band::G5, 34),
        (Band::G5, 145),
        (Band::G5, 181),
        (Band::G5, 1),
        (Band::G6, 3),
        (Band::G6, 0),
        (Band::G6, 237),
        (Band::G6, u16::MAX),
    ] {
        assert_eq!(center_freq(band, ch), None, "{band:?} {ch}");
        assert!(ranges(band, ch, ChannelWidth::W80, Some(42), None, false).is_empty());
        assert_eq!(
            segments(band, ch, ChannelWidth::W40, None, None),
            (None, None)
        );
    }
    for f in [
        0,
        1,
        2399,
        2501,
        2477,
        5149,
        5896,
        5900,
        5924,
        7126,
        u32::MAX,
    ] {
        assert_eq!(channel_of(f), None, "{f}");
    }
    // In band but off the grid.
    for f in [2413, 2480, 5170, 5181, 5730, 5936, 5960] {
        assert_eq!(channel_of(f), None, "{f}");
        assert!(nearest_channel(f).is_some(), "{f}");
    }
    assert_eq!(nearest_channel(2413), Some((Band::G2_4, 1)));
    assert_eq!(nearest_channel(5182), Some((Band::G5, 36)));
    assert_eq!(nearest_channel(5170), Some((Band::G5, 32)));
    assert_eq!(nearest_channel(9000), None);
}

#[test]
fn band_edges() {
    assert_eq!(band_of(2400), Some(Band::G2_4));
    assert_eq!(band_of(2500), Some(Band::G2_4));
    assert_eq!(band_of(2399), None);
    assert_eq!(band_of(2501), None);
    assert_eq!(band_of(5150), Some(Band::G5));
    assert_eq!(band_of(5895), Some(Band::G5));
    assert_eq!(band_of(5149), None);
    assert_eq!(band_of(5896), None);
    assert_eq!(band_of(5925), Some(Band::G6));
    assert_eq!(band_of(7125), Some(Band::G6));
    assert_eq!(band_of(5924), None);
    assert_eq!(band_of(7126), None);
    assert_eq!(band_range(Band::G2_4), r(2400, 2500));
    assert_eq!(band_range(Band::G5), r(5150, 5895));
    assert_eq!(band_range(Band::G6), r(5925, 7125));
}

#[test]
fn dfs() {
    let dfs: Vec<u16> = channels(Band::G5)
        .iter()
        .copied()
        .filter(|&c| is_dfs(Band::G5, c))
        .collect();
    assert_eq!(dfs.first(), Some(&52));
    assert_eq!(dfs.last(), Some(&144));
    assert_eq!(dfs.len(), 24);
    for c in [32, 36, 48, 149, 165, 177] {
        assert!(!is_dfs(Band::G5, c), "{c}");
    }
    assert!(!is_dfs(Band::G2_4, 100));
    assert!(!is_dfs(Band::G6, 53));
}

#[test]
fn twenty_and_dsss() {
    assert_eq!(
        ranges(Band::G2_4, 1, ChannelWidth::W20, None, None, true),
        vec![r(2401, 2423)]
    );
    assert_eq!(
        ranges(Band::G2_4, 1, ChannelWidth::W20, None, None, false),
        vec![r(2402, 2422)]
    );
    assert_eq!(
        ranges(Band::G2_4, 14, ChannelWidth::W20, None, None, true),
        vec![r(2473, 2495)]
    );
    // DSSS applies to 2.4 GHz only.
    assert_eq!(
        ranges(Band::G5, 36, ChannelWidth::W20, None, None, true),
        vec![r(5170, 5190)]
    );
}

#[test]
fn forty() {
    // 2.4 GHz with explicit centers (from HT: primary ± 2).
    assert_eq!(
        ranges(Band::G2_4, 1, ChannelWidth::W40, Some(3), None, false),
        vec![r(2402, 2442)]
    );
    assert_eq!(
        ranges(Band::G2_4, 11, ChannelWidth::W40, Some(9), None, false),
        vec![r(2432, 2472)]
    );
    // 2.4 GHz without a center: above for low channels, below for high.
    assert_eq!(
        segments(Band::G2_4, 6, ChannelWidth::W40, None, None),
        (Some(8), None)
    );
    assert_eq!(
        segments(Band::G2_4, 13, ChannelWidth::W40, None, None),
        (Some(11), None)
    );
    // 5 GHz derived and explicit.
    assert_eq!(
        ranges(Band::G5, 40, ChannelWidth::W40, None, None, false),
        vec![r(5170, 5210)]
    );
    assert_eq!(
        ranges(Band::G5, 157, ChannelWidth::W40, Some(159), None, false),
        vec![r(5775, 5815)]
    );
    // 6 GHz derived.
    assert_eq!(
        ranges(Band::G6, 5, ChannelWidth::W40, None, None, false),
        vec![r(5945, 5985)]
    );
}

#[test]
fn eighty_and_wider() {
    assert_eq!(
        ranges(Band::G5, 36, ChannelWidth::W80, Some(42), None, false),
        vec![r(5170, 5250)]
    );
    assert_eq!(
        ranges(Band::G5, 48, ChannelWidth::W80, None, None, false),
        vec![r(5170, 5250)]
    );
    assert_eq!(
        ranges(Band::G5, 161, ChannelWidth::W80, None, None, false),
        vec![r(5735, 5815)]
    );
    assert_eq!(
        ranges(Band::G5, 100, ChannelWidth::W160, Some(114), None, false),
        vec![r(5490, 5650)]
    );
    assert_eq!(
        ranges(Band::G5, 64, ChannelWidth::W160, None, None, false),
        vec![r(5170, 5330)]
    );
    assert_eq!(
        ranges(Band::G6, 37, ChannelWidth::W160, Some(47), None, false),
        vec![r(6105, 6265)]
    );
    assert_eq!(
        ranges(Band::G6, 1, ChannelWidth::W320, Some(31), None, false),
        vec![r(5945, 6265)]
    );
    assert_eq!(
        ranges(Band::G6, 65, ChannelWidth::W320, Some(63), None, false),
        vec![r(6105, 6425)]
    );
    assert_eq!(
        ranges(Band::G6, 233, ChannelWidth::W20, None, None, false),
        vec![r(7105, 7125)]
    );
}

#[test]
fn eighty_plus_eighty() {
    let rr = ranges(
        Band::G5,
        36,
        ChannelWidth::W80p80,
        Some(42),
        Some(155),
        false,
    );
    assert_eq!(rr, vec![r(5170, 5250), r(5735, 5815)]);
    // Primary in the second segment: swapped.
    let rr = ranges(
        Band::G5,
        157,
        ChannelWidth::W80p80,
        Some(42),
        Some(155),
        false,
    );
    assert_eq!(rr, vec![r(5735, 5815), r(5170, 5250)]);
    // Overlapping second segment is dropped.
    let rr = ranges(
        Band::G5,
        36,
        ChannelWidth::W80p80,
        Some(42),
        Some(46),
        false,
    );
    assert_eq!(rr, vec![r(5170, 5250)]);
    // Second segment outside the band is dropped.
    let rr = ranges(
        Band::G5,
        36,
        ChannelWidth::W80p80,
        Some(42),
        Some(250),
        false,
    );
    assert_eq!(rr, vec![r(5170, 5250)]);
    // Missing second segment.
    let rr = ranges(Band::G5, 36, ChannelWidth::W80p80, Some(42), None, false);
    assert_eq!(rr.len(), 1);
    let total: u32 = ranges(Band::G6, 1, ChannelWidth::W80p80, Some(7), Some(39), false)
        .iter()
        .map(|x| x.hi_mhz - x.lo_mhz)
        .sum();
    assert_eq!(total, 160);
}

#[test]
fn bogus_segments_fall_back_to_the_primary_block() {
    // A center that does not contain the primary is replaced.
    assert_eq!(
        ranges(Band::G5, 36, ChannelWidth::W80, Some(155), None, false),
        vec![r(5170, 5250)]
    );
    assert_eq!(
        ranges(Band::G5, 36, ChannelWidth::W80, Some(0), None, false),
        vec![r(5170, 5250)]
    );
    assert_eq!(
        ranges(
            Band::G5,
            36,
            ChannelWidth::W160,
            Some(u16::MAX),
            None,
            false
        ),
        vec![r(5170, 5330)]
    );
    // No standard block: symmetric around the primary, clipped to the
    // band edges.
    assert_eq!(
        ranges(Band::G6, 2, ChannelWidth::W80, None, None, false),
        vec![r(5925, 5975)]
    );
    assert_eq!(
        ranges(Band::G2_4, 6, ChannelWidth::W80, None, None, false),
        vec![r(2400, 2477)]
    );
    assert_eq!(
        ranges(Band::G2_4, 11, ChannelWidth::W80, None, None, false),
        vec![r(2422, 2500)]
    );
}

#[test]
fn every_width_contains_the_primary() {
    let widths = [
        ChannelWidth::W20,
        ChannelWidth::W40,
        ChannelWidth::W80,
        ChannelWidth::W160,
        ChannelWidth::W80p80,
        ChannelWidth::W320,
    ];
    for band in Band::ALL {
        for &ch in channels(band) {
            let p = center_freq(band, ch).unwrap_or_default();
            for w in widths {
                let rr = ranges(band, ch, w, None, None, false);
                assert!(!rr.is_empty());
                let first = rr[0];
                assert!(
                    first.lo_mhz + 10 <= p && p + 10 <= first.hi_mhz,
                    "{band:?} {ch} {w:?} {first:?}"
                );
                let span: u32 = rr.iter().map(|x| x.hi_mhz - x.lo_mhz).sum();
                let expect = if w == ChannelWidth::W80p80 {
                    80
                } else {
                    w.mhz()
                };
                // Ranges are clipped to the band; a layout that exists in
                // the band keeps its full width.
                let exists = match band {
                    Band::G2_4 => w.mhz() <= 40 && ch < 14,
                    Band::G5 => ch >= 36 && w != ChannelWidth::W320,
                    Band::G6 => ch != 2 && ch <= 221,
                };
                assert!(span <= expect, "{band:?} {ch} {w:?}");
                if exists || w == ChannelWidth::W20 {
                    assert_eq!(span, expect, "{band:?} {ch} {w:?}");
                }
            }
        }
    }
}

#[test]
fn overlaps() {
    let ch = |c| ranges(Band::G2_4, c, ChannelWidth::W20, None, None, false)[0];
    let dsss = |c| ranges(Band::G2_4, c, ChannelWidth::W20, None, None, true)[0];
    assert_eq!(overlap_mhz(ch(1), ch(1)), 20);
    assert_eq!(overlap_mhz(ch(1), ch(2)), 15);
    assert_eq!(overlap_mhz(ch(1), ch(5)), 0);
    assert_eq!(overlap_mhz(ch(1), ch(6)), 0);
    assert_eq!(overlap_mhz(dsss(1), dsss(5)), 2);
    assert_eq!(overlap_mhz(dsss(1), dsss(6)), 0);
    assert_eq!(overlap_mhz(r(0, 10), r(10, 20)), 0);
    assert_eq!(overlap_mhz(r(0, 100), r(10, 20)), 10);
    assert_eq!(overlap_mhz(r(10, 20), r(0, 100)), 10);
    assert_eq!(overlap_mhz(r(50, 60), r(0, 10)), 0);
    let eighty = ranges(Band::G5, 36, ChannelWidth::W80, None, None, false)[0];
    let ch44 = ranges(Band::G5, 44, ChannelWidth::W20, None, None, false)[0];
    let ch52 = ranges(Band::G5, 52, ChannelWidth::W20, None, None, false)[0];
    assert_eq!(overlap_mhz(eighty, ch44), 20);
    assert_eq!(overlap_mhz(eighty, ch52), 0);
}

#[test]
fn segment_center_grid() {
    assert_eq!(seg_center_mhz(Band::G5, 42), 5210);
    assert_eq!(seg_center_mhz(Band::G5, 50), 5250);
    assert_eq!(seg_center_mhz(Band::G6, 31), 6105);
    assert_eq!(seg_center_mhz(Band::G6, 2), 5935);
    assert_eq!(seg_center_mhz(Band::G2_4, 14), 2484);
    assert_eq!(seg_center_mhz(Band::G2_4, 3), 2422);
    // No overflow on any input.
    let _ = seg_center_mhz(Band::G6, u16::MAX);
}
