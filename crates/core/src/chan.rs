//! Channel math (SPEC.md §1.1 `chan`): band of a center frequency, channel
//! number ↔ center frequency for every band, the spectrum a BSS occupies
//! from its primary channel, width and segment centers, overlap between
//! ranges and the 5 GHz DFS flag.
//!
//! Conventions:
//!
//! * Frequencies are MHz (`u32`). The OS reports kHz; callers divide.
//! * A *primary* channel is a valid 20 MHz channel of its band
//!   ([`channels`]). Center frequencies: 2.4 GHz `2407 + 5n` for 1–13 and
//!   2484 for 14; 5 GHz `5000 + 5n`; 6 GHz `5950 + 5n`, plus channel 2 at
//!   5935 MHz.
//! * A *segment center* is a channel number on the same `base + 5n` grid
//!   (for example 42 for the 80 MHz block 36–48) and need not be a valid
//!   primary. For contiguous widths (20/40/80/160/320) `seg0` is the center
//!   of the whole channel; for 80+80 `seg0` and `seg1` are the centers of
//!   the two 80 MHz segments, `seg0` being the one with the primary.
//! * Segment centers that come from the radio are validated: a segment
//!   whose range does not contain the primary 20 MHz channel is replaced by
//!   the standard block that contains the primary ([`segments`]).
//!
//! Every function is total: nothing here panics or overflows on any input.

use crate::types::{Band, ChannelWidth, FreqRange};

/// Valid 20 MHz primary channels of 2.4 GHz.
const CH_2G4: [u16; 14] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14];

/// Valid 20 MHz primary channels of 5 GHz (U-NII-1 to U-NII-4, incl. 32
/// and the 68–96 range some regions define).
const CH_5G: [u16; 37] = [
    32, 36, 40, 44, 48, 52, 56, 60, 64, 68, 72, 76, 80, 84, 88, 92, 96, 100, 104, 108, 112, 116,
    120, 124, 128, 132, 136, 140, 144, 149, 153, 157, 161, 165, 169, 173, 177,
];

/// Number of 6 GHz primaries: 1, 5, …, 233 (59 channels) plus channel 2.
const N_6G: usize = 60;

/// Builds the 6 GHz primary list in ascending order: 1, 2, 5, 9, …, 233.
const fn six_ghz_channels() -> [u16; N_6G] {
    let mut out = [0u16; N_6G];
    out[0] = 1;
    out[1] = 2;
    let mut i = 2;
    let mut ch = 5;
    while i < N_6G {
        out[i] = ch;
        ch += 4;
        i += 1;
    }
    out
}

/// Valid 20 MHz primary channels of 6 GHz.
const CH_6G: [u16; N_6G] = six_ghz_channels();

/// Band edges (SPEC.md §1.1).
const RANGE_2G4: FreqRange = FreqRange {
    lo_mhz: 2400,
    hi_mhz: 2500,
};
const RANGE_5G: FreqRange = FreqRange {
    lo_mhz: 5150,
    hi_mhz: 5895,
};
const RANGE_6G: FreqRange = FreqRange {
    lo_mhz: 5925,
    hi_mhz: 7125,
};

/// The 6 GHz channel 2 (a 20 MHz channel outside the `5950 + 5n` grid).
const CH2_6G_MHZ: u32 = 5935;
/// The 2.4 GHz channel 14 (outside the `2407 + 5n` grid).
const CH14_2G4_MHZ: u32 = 2484;

/// Half of the 2.4 GHz DSSS spectral mask (22 MHz wide).
const DSSS_HALF_MHZ: u32 = 11;

/// The band whose range contains `freq_mhz` (edges inclusive), or `None`
/// outside every band.
pub fn band_of(freq_mhz: u32) -> Option<Band> {
    Band::ALL.into_iter().find(|&band| {
        let r = band_range(band);
        (r.lo_mhz..=r.hi_mhz).contains(&freq_mhz)
    })
}

/// Frequency range of a band: 2.4 GHz 2400–2500, 5 GHz 5150–5895, 6 GHz
/// 5925–7125 MHz.
pub fn band_range(band: Band) -> FreqRange {
    match band {
        Band::G2_4 => RANGE_2G4,
        Band::G5 => RANGE_5G,
        Band::G6 => RANGE_6G,
    }
}

/// The valid 20 MHz primary channels of a band, ascending.
pub fn channels(band: Band) -> &'static [u16] {
    match band {
        Band::G2_4 => &CH_2G4,
        Band::G5 => &CH_5G,
        Band::G6 => &CH_6G,
    }
}

/// Whether `channel` is a valid 20 MHz primary of `band`.
pub fn is_valid_channel(band: Band, channel: u16) -> bool {
    channels(band).binary_search(&channel).is_ok()
}

/// Base of the `base + 5n` channel grid of a band, MHz.
fn grid_base(band: Band) -> u32 {
    match band {
        Band::G2_4 => 2407,
        Band::G5 => 5000,
        Band::G6 => 5950,
    }
}

/// Center frequency of a segment center channel number on the band's
/// `base + 5n` grid, MHz. Unlike [`center_freq`] this accepts any number
/// (segment centers such as 42 or 50 are not primaries); 2.4 GHz channel 14
/// and 6 GHz channel 2 are mapped to their special frequencies.
pub fn seg_center_mhz(band: Band, channel: u16) -> u32 {
    match (band, channel) {
        (Band::G2_4, 14) => CH14_2G4_MHZ,
        (Band::G6, 2) => CH2_6G_MHZ,
        _ => grid_base(band) + 5 * u32::from(channel),
    }
}

/// Center frequency of a valid primary channel, MHz; `None` when `channel`
/// is not a 20 MHz primary of `band`.
pub fn center_freq(band: Band, channel: u16) -> Option<u32> {
    is_valid_channel(band, channel).then(|| seg_center_mhz(band, channel))
}

/// Band and primary channel of a center frequency. Only exact centers of
/// valid primaries map (2412 → (2.4 GHz, 1), 2484 → (2.4 GHz, 14),
/// 5180 → (5 GHz, 36), 5955 → (6 GHz, 1), 5935 → (6 GHz, 2)); see
/// [`nearest_channel`] for off-grid frequencies.
pub fn channel_of(freq_mhz: u32) -> Option<(Band, u16)> {
    let band = band_of(freq_mhz)?;
    let channel = match (band, freq_mhz) {
        (Band::G2_4, CH14_2G4_MHZ) => 14,
        (Band::G6, CH2_6G_MHZ) => 2,
        _ => {
            let off = freq_mhz.checked_sub(grid_base(band))?;
            if !off.is_multiple_of(5) {
                return None;
            }
            u16::try_from(off / 5).ok()?
        }
    };
    (center_freq(band, channel) == Some(freq_mhz)).then_some((band, channel))
}

/// The valid primary channel of `freq_mhz`'s band whose center is closest
/// to `freq_mhz` (ties go to the lower channel); `None` outside every
/// band. Useful when a driver reports a center slightly off the grid.
pub fn nearest_channel(freq_mhz: u32) -> Option<(Band, u16)> {
    let band = band_of(freq_mhz)?;
    channels(band)
        .iter()
        .copied()
        .min_by_key(|&ch| seg_center_mhz(band, ch).abs_diff(freq_mhz))
        .map(|ch| (band, ch))
}

/// Whether a 5 GHz channel is in the DFS range 52–144 (radar detection
/// required in most regulatory domains). Always `false` for other bands.
pub fn is_dfs(band: Band, channel: u16) -> bool {
    band == Band::G5 && (52..=144).contains(&channel)
}

/// Overlap of two closed ranges in MHz (0 when they only touch or are
/// disjoint).
pub fn overlap_mhz(a: FreqRange, b: FreqRange) -> u32 {
    let lo = a.lo_mhz.max(b.lo_mhz);
    let hi = a.hi_mhz.min(b.hi_mhz);
    hi.saturating_sub(lo)
}

/// A range of `width_mhz` centered on `center_mhz`.
fn around(center_mhz: u32, width_mhz: u32) -> FreqRange {
    let half = width_mhz / 2;
    FreqRange {
        lo_mhz: center_mhz.saturating_sub(half),
        hi_mhz: center_mhz.saturating_add(half),
    }
}

/// Whether `outer` contains `inner` entirely.
fn contains(outer: FreqRange, inner: FreqRange) -> bool {
    outer.lo_mhz <= inner.lo_mhz && inner.hi_mhz <= outer.hi_mhz
}

/// Width of one contiguous block in MHz (80+80 counts per segment: 80).
fn block_mhz(width: ChannelWidth) -> u32 {
    match width {
        ChannelWidth::W80p80 => 80,
        w => w.mhz(),
    }
}

/// The center channel of the standard block of `width` (one 80 MHz segment
/// for 80+80) that contains `primary`. Falls back to `primary` itself when
/// the band has no such block (2.4 GHz channel 14 or above 40 MHz, 5 GHz
/// channel 32 or
/// 320 MHz, 6 GHz channel 2): the range is then symmetric around it.
fn derive_center(band: Band, primary: u16, width: ChannelWidth) -> u16 {
    let mhz = block_mhz(width);
    if mhz <= 20 {
        return primary;
    }
    match band {
        Band::G2_4 => {
            if mhz == 40 && primary < 14 {
                // No element told us the side: secondary above for the
                // lower channels, below for the upper ones. Channel 14 is
                // 20 MHz only.
                if primary <= 9 {
                    primary + 2
                } else {
                    primary.saturating_sub(2)
                }
            } else {
                primary
            }
        }
        Band::G5 => {
            if mhz > 160 || primary < 36 {
                return primary;
            }
            let start = if primary >= 149 { 149 } else { 36 };
            grid_center(primary, start, mhz)
        }
        Band::G6 => {
            if primary == 2 {
                return primary;
            }
            let center = grid_center(primary, 1, mhz);
            // 320 MHz has two overlapping grids: 320-1 (centers 31, 95,
            // 159) and 320-2 (63, 127, 191). Primaries 193-221 have no
            // 320-1 channel inside the band, so they take 320-2.
            let hi = seg_center_mhz(band, center).saturating_add(mhz / 2);
            if mhz == 320 && hi > RANGE_6G.hi_mhz && primary >= 33 {
                grid_center(primary, 33, mhz)
            } else {
                center
            }
        }
    }
}

/// Center channel of the aligned block of `mhz` starting at channel
/// `start` that contains `primary` (channel numbers step 5 MHz).
fn grid_center(primary: u16, start: u16, mhz: u32) -> u16 {
    // Channels per block: 40 MHz = 8, 80 = 16, 160 = 32, 320 = 64.
    let size = u16::try_from(mhz / 5).unwrap_or(u16::MAX);
    let off = primary.saturating_sub(start);
    let block_start = start.saturating_add(off / size * size);
    block_start.saturating_add((size - 4) / 2)
}

/// Validated segment centers of a BSS (see the module docs): for
/// contiguous widths `(Some(center), None)`; for 80+80 `(Some(seg0),
/// Some(seg1))`, or `(Some(seg0), None)` when the second segment is
/// missing, outside the band or overlaps the first. For 80+80 the segment
/// containing the primary comes first (the two are swapped if needed). A
/// `seg0` whose range does not contain the primary 20 MHz channel is
/// replaced by the standard block containing the primary. `(None, None)` when `primary` is not a
/// valid primary of `band`.
pub fn segments(
    band: Band,
    primary: u16,
    width: ChannelWidth,
    seg0: Option<u16>,
    seg1: Option<u16>,
) -> (Option<u16>, Option<u16>) {
    let Some(p_mhz) = center_freq(band, primary) else {
        return (None, None);
    };
    let primary_range = around(p_mhz, 20);
    let block = block_mhz(width);
    let fits = |seg: u16| contains(around(seg_center_mhz(band, seg), block), primary_range);
    // 80+80 with the primary in the second segment: swap, so `seg0` is
    // always the segment with the primary.
    let (seg0, seg1) = match (seg0, seg1) {
        (Some(a), Some(b)) if width == ChannelWidth::W80p80 && !fits(a) && fits(b) => {
            (Some(b), Some(a))
        }
        other => other,
    };
    let center = match seg0 {
        Some(seg) if block > 20 && fits(seg) => seg,
        _ => derive_center(band, primary, width),
    };
    if width != ChannelWidth::W80p80 {
        return (Some(center), None);
    }
    let first = around(seg_center_mhz(band, center), 80);
    let second = seg1.filter(|&seg| {
        let r = around(seg_center_mhz(band, seg), 80);
        contains(band_range(band), r) && overlap_mhz(first, r) == 0
    });
    (Some(center), second)
}

/// The spectrum a BSS occupies: one range for contiguous widths, two for
/// 80+80 (one when the second segment is unusable, see [`segments`]).
/// 20 MHz in 2.4 GHz with `dsss_only` gives the 22 MHz DSSS mask around
/// the primary; otherwise 20 MHz OFDM. Segment centers are channel numbers
/// (see the module docs). Ranges are clipped to [`band_range`]: an AP that
/// advertises an impossible layout (2.4 GHz channel 13 with the secondary
/// channel above, a 320 MHz channel on the top 6 GHz channels) is drawn
/// inside its band. Empty when `primary` is not a valid primary of `band`.
pub fn ranges(
    band: Band,
    primary: u16,
    width: ChannelWidth,
    seg0: Option<u16>,
    seg1: Option<u16>,
    dsss_only: bool,
) -> Vec<FreqRange> {
    let Some(p_mhz) = center_freq(band, primary) else {
        return Vec::new();
    };
    if width == ChannelWidth::W20 {
        let r = if band == Band::G2_4 && dsss_only {
            FreqRange {
                lo_mhz: p_mhz - DSSS_HALF_MHZ,
                hi_mhz: p_mhz + DSSS_HALF_MHZ,
            }
        } else {
            around(p_mhz, 20)
        };
        return vec![r];
    }
    let (c0, c1) = segments(band, primary, width, seg0, seg1);
    let block = block_mhz(width);
    let edges = band_range(band);
    c0.into_iter()
        .chain(c1)
        .map(|seg| {
            let r = around(seg_center_mhz(band, seg), block);
            // `segments` keeps the primary inside the first range and the
            // second range inside the band, so the clipped range is never
            // empty.
            FreqRange {
                lo_mhz: r.lo_mhz.max(edges.lo_mhz),
                hi_mhz: r.hi_mhz.min(edges.hi_mhz),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_ghz_table_shape() {
        assert_eq!(CH_6G.first(), Some(&1));
        assert_eq!(CH_6G.get(1), Some(&2));
        assert_eq!(CH_6G.last(), Some(&233));
        assert!(CH_6G.windows(2).all(|w| w[0] < w[1]));
        assert!(CH_5G.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn grid_centers() {
        assert_eq!(derive_center(Band::G5, 36, ChannelWidth::W40), 38);
        assert_eq!(derive_center(Band::G5, 48, ChannelWidth::W80), 42);
        assert_eq!(derive_center(Band::G5, 161, ChannelWidth::W80), 155);
        assert_eq!(derive_center(Band::G5, 100, ChannelWidth::W160), 114);
        assert_eq!(derive_center(Band::G6, 37, ChannelWidth::W320), 31);
        assert_eq!(derive_center(Band::G6, 65, ChannelWidth::W320), 95);
        // 320-1 has no channel above 189; 193-221 use the 320-2 block 191.
        assert_eq!(derive_center(Band::G6, 189, ChannelWidth::W320), 159);
        assert_eq!(derive_center(Band::G6, 193, ChannelWidth::W320), 191);
        assert_eq!(derive_center(Band::G6, 221, ChannelWidth::W320), 191);
    }
}
