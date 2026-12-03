//! Channel recommendation (SPEC.md §1.1 `advice`).
//!
//! [`advise`] ranks candidate channels per band by how much the visible
//! BSSs would interfere with them. For a candidate occupying range `C`:
//!
//! ```text
//! score(C) = Σ weight(rssi_b) × overlap(b, C) / min(width_b, width_C)
//!          + Σ (co-channel b with BSS Load) utilization_b / 255 × overlap fraction
//! ```
//!
//! * `weight` is a logistic curve of the signal level, centered at
//!   [`WEIGHT_MID_DBM`] with scale [`WEIGHT_SCALE_DB`]: ≈0.88 at −50 dBm,
//!   ≈0.30 at −70 dBm, ≈0.05 at −85 dBm. It rises steeply around −70 dBm,
//!   where a neighbor starts to hold the medium (CCA), and is small for the
//!   far-away ones.
//! * The overlap fraction is the shared bandwidth over the narrower of the
//!   two: a 20 MHz neighbor inside an 80 MHz candidate blocks it as much as
//!   an 80 MHz neighbor would (any transmission in the band defers ours),
//!   so a wider candidate never scores better than a narrower one inside
//!   it.
//! * A BSS is *co-channel* when its primary channel lies inside `C`; the
//!   channel utilization it reports in the BSS Load element is added as
//!   measured airtime.
//! * The own BSS (the connected one, given as `own`) and every BSS of its
//!   physical AP are excluded: an AP does not interfere with itself.
//!
//! Candidates: 2.4 GHz channels 1/6/11 at 20 MHz, plus 5/9/13 (the
//! 1/5/9/13 plan) when a BSS in the area uses channel 12 or 13 or a
//! Country element names a country other than the US or Canada. 5 GHz:
//! the 80 MHz blocks 36–48, 52–64, 100–112, 116–128, 132–144, 149–161 and
//! the 40 and 20 MHz channels inside them, DFS marked. 6 GHz: the fourteen
//! 80 MHz blocks 1–13 … 209–221, only when a 6 GHz BSS is present.
//!
//! Each candidate carries a [`Reason`] (a value the GUI and CLI localize;
//! no sentences here) that only states what the data shows: how many BSSs
//! overlap, how many are strong (≥ [`STRONG_DBM`]), or the reported
//! utilization. Candidates are sorted best first: lower score, then
//! non-DFS, then wider, then lower channel.

use serde::Serialize;

use crate::bss::{ApGroupId, Bss};
use crate::chan;
use crate::mac::Mac;
use crate::types::{Band, ChannelWidth, FreqRange};

/// Center of the weight curve, dBm.
pub const WEIGHT_MID_DBM: f32 = -64.0;
/// Scale of the weight curve, dB.
pub const WEIGHT_SCALE_DB: f32 = 7.0;
/// A BSS at or above this level counts as strong.
pub const STRONG_DBM: i32 = -70;
/// A BSS below this level counts as weak.
pub const WEAK_DBM: i32 = -82;
/// Utilization (out of 255) from which a co-channel AP counts as busy.
pub const BUSY_UTILIZATION: u8 = 128;

/// The 5 GHz 80 MHz blocks considered, by first channel.
const BLOCKS_5G: [u16; 6] = [36, 52, 100, 116, 132, 149];
/// The 6 GHz 80 MHz blocks considered, by first channel.
const BLOCKS_6G: [u16; 14] = [1, 17, 33, 49, 65, 81, 97, 113, 129, 145, 161, 177, 193, 209];

/// Interference weight of a BSS heard at `rssi_dbm` (0…1, smooth).
pub fn weight(rssi_dbm: i32) -> f32 {
    let x = (rssi_dbm as f32 - WEIGHT_MID_DBM) / WEIGHT_SCALE_DB;
    1.0 / (1.0 + (-x).exp())
}

/// Why a candidate scored as it did. The GUI and the CLI turn it into a
/// localized phrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    /// No visible BSS overlaps the candidate.
    Free,
    /// Only weak BSSs (below [`WEAK_DBM`]) overlap.
    OnlyWeak {
        /// How many.
        count: u16,
    },
    /// Strong BSSs (≥ [`STRONG_DBM`]) overlap.
    Strong {
        /// Strong overlapping BSSs.
        strong: u16,
        /// All overlapping BSSs.
        total: u16,
    },
    /// A co-channel AP reports a busy channel in its BSS Load element.
    Busy {
        /// The highest reported utilization, percent.
        utilization_pct: u8,
    },
    /// BSSs of medium level overlap.
    Overlap {
        /// All overlapping BSSs.
        total: u16,
    },
}

/// One ranked channel option.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    /// The first (lowest) 20 MHz channel of the candidate; for a 20 MHz
    /// candidate the channel itself.
    pub channel: u16,
    /// Center channel number of the whole candidate.
    pub center: u16,
    /// Width.
    pub width: ChannelWidth,
    /// Occupied spectrum.
    pub range: FreqRange,
    /// Interference score (lower is better; 0 = nothing heard).
    pub score: f32,
    /// BSSs that overlap the candidate.
    pub overlapping: u16,
    /// Of those, the strong ones (≥ [`STRONG_DBM`]).
    pub strong: u16,
    /// Any channel of the candidate needs DFS (5 GHz 52–144).
    pub dfs: bool,
    /// Part of the 1/5/9/13 plan only (2.4 GHz 5, 9, 13).
    pub alt_plan: bool,
    /// The own BSS's primary channel lies in this candidate and its width
    /// matches (the 20 MHz candidate when the own width is unknown or no
    /// candidate has it).
    pub current: bool,
    /// Why.
    pub reason: Reason,
}

/// Advice for one band.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BandAdvice {
    /// The band.
    pub band: Band,
    /// Candidates, best first.
    pub candidates: Vec<Candidate>,
    /// The own BSS's primary channel when it is in this band.
    pub current: Option<u16>,
    /// The 1/5/9/13 plan candidates were added (2.4 GHz).
    pub alt_plan: bool,
}

impl BandAdvice {
    /// The best candidate.
    pub fn best(&self) -> Option<&Candidate> {
        self.candidates.first()
    }

    /// The best candidate of one width.
    pub fn best_of_width(&self, width: ChannelWidth) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.width == width)
    }

    /// The candidate marked current with the lowest score.
    pub fn current_candidate(&self) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.current)
    }
}

/// Channel advice for every band that has candidates (2.4 and 5 GHz
/// always, 6 GHz when 6 GHz BSSs are visible), low band first.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Advice {
    /// Per band.
    pub bands: Vec<BandAdvice>,
}

impl Advice {
    /// The advice of one band.
    pub fn band(&self, band: Band) -> Option<&BandAdvice> {
        self.bands.iter().find(|b| b.band == band)
    }
}

/// A candidate before scoring.
struct Slot {
    channel: u16,
    width: ChannelWidth,
    alt_plan: bool,
}

/// Whether a country code allows only channels 1–11 in 2.4 GHz.
fn eleven_channel_country(code: [u8; 2]) -> bool {
    let [a, b] = code;
    let upper = [a.to_ascii_uppercase(), b.to_ascii_uppercase()];
    matches!(&upper, b"US" | b"CA")
}

/// Ranks candidate channels per band (see the module docs). `own` is the
/// BSSID of the connected network; it and its physical AP siblings are
/// excluded from the interference. Every given BSS counts, stale or not:
/// the caller decides what to pass.
pub fn advise<'a>(bsss: impl IntoIterator<Item = &'a Bss>, own: Option<Mac>) -> Advice {
    let all: Vec<&Bss> = bsss.into_iter().collect();
    let own_bss = own.and_then(|m| all.iter().copied().find(|b| b.bssid == m));
    let own_group = own.map(ApGroupId::of);
    let others: Vec<&Bss> = all
        .iter()
        .copied()
        .filter(|b| Some(b.group) != own_group)
        .collect();

    let mut bands = Vec::new();
    for band in Band::ALL {
        let present = all.iter().any(|b| b.band == band);
        if band == Band::G6 && !present {
            continue;
        }
        let in_band: Vec<&Bss> = others.iter().copied().filter(|b| b.band == band).collect();
        let (slots, alt_plan) = slots(band, &all);
        let own_here = own_bss.filter(|b| b.band == band);
        // When no slot has the own BSS's width (40 MHz in 2.4 GHz, 160 MHz
        // in 5 GHz, …), the 20 MHz slot with its primary is the current one.
        let own_width = own_here
            .filter(|o| o.width_known && slots.iter().any(|s| s.width == o.width))
            .map(|o| o.width);
        let mut candidates: Vec<Candidate> = slots
            .iter()
            .filter_map(|s| score(band, s, &in_band, own_here, own_width))
            .collect();
        candidates.sort_by(|a, b| {
            a.score
                .total_cmp(&b.score)
                .then(a.dfs.cmp(&b.dfs))
                .then(b.width.cmp(&a.width))
                .then(a.channel.cmp(&b.channel))
        });
        bands.push(BandAdvice {
            band,
            candidates,
            current: own_here.map(|b| b.channel),
            alt_plan,
        });
    }
    Advice { bands }
}

/// The candidate slots of a band; for 2.4 GHz also whether the 1/5/9/13
/// plan was added.
fn slots(band: Band, all: &[&Bss]) -> (Vec<Slot>, bool) {
    let mut out = Vec::new();
    match band {
        Band::G2_4 => {
            for ch in [1, 6, 11] {
                out.push(Slot {
                    channel: ch,
                    width: ChannelWidth::W20,
                    alt_plan: false,
                });
            }
            let high_used = all
                .iter()
                .any(|b| b.band == Band::G2_4 && (12..=13).contains(&b.channel));
            let foreign = all
                .iter()
                .filter_map(|b| b.country)
                .any(|c| !eleven_channel_country(c));
            let alt = high_used || foreign;
            if alt {
                for ch in [5, 9, 13] {
                    out.push(Slot {
                        channel: ch,
                        width: ChannelWidth::W20,
                        alt_plan: true,
                    });
                }
            }
            (out, alt)
        }
        Band::G5 => {
            for start in BLOCKS_5G {
                out.push(Slot {
                    channel: start,
                    width: ChannelWidth::W80,
                    alt_plan: false,
                });
                for ch in [start, start + 8] {
                    out.push(Slot {
                        channel: ch,
                        width: ChannelWidth::W40,
                        alt_plan: false,
                    });
                }
                for ch in [start, start + 4, start + 8, start + 12] {
                    out.push(Slot {
                        channel: ch,
                        width: ChannelWidth::W20,
                        alt_plan: false,
                    });
                }
            }
            (out, false)
        }
        Band::G6 => {
            for start in BLOCKS_6G {
                out.push(Slot {
                    channel: start,
                    width: ChannelWidth::W80,
                    alt_plan: false,
                });
            }
            (out, false)
        }
    }
}

/// Scores one slot against the interfering BSSs of its band. `own_width`
/// is the own BSS's width when some slot has it (else the 20 MHz slots
/// stand for it).
fn score(
    band: Band,
    slot: &Slot,
    in_band: &[&Bss],
    own: Option<&Bss>,
    own_width: Option<ChannelWidth>,
) -> Option<Candidate> {
    let ranges = chan::ranges(band, slot.channel, slot.width, None, None, false);
    let range = *ranges.first()?;
    let cand_mhz = range.hi_mhz.saturating_sub(range.lo_mhz).max(1);
    let mut total = 0f32;
    let mut overlapping = 0u16;
    let mut strong = 0u16;
    let mut weak = 0u16;
    let mut busiest: Option<u8> = None;
    for b in in_band {
        let shared = b.overlap_mhz(range);
        if shared == 0 {
            continue;
        }
        let narrower = b.occupied_mhz().min(cand_mhz).max(1);
        let frac = (shared as f32 / narrower as f32).min(1.0);
        total += weight(b.rssi_dbm) * frac;
        overlapping = overlapping.saturating_add(1);
        if b.rssi_dbm >= STRONG_DBM {
            strong = strong.saturating_add(1);
        }
        if b.rssi_dbm < WEAK_DBM {
            weak = weak.saturating_add(1);
        }
        let co_channel = chan::center_freq(band, b.channel)
            .is_some_and(|f| range.lo_mhz < f && f < range.hi_mhz);
        if let (true, Some(load)) = (co_channel, b.bss_load) {
            total += f32::from(load.utilization) / 255.0 * frac;
            busiest = Some(busiest.map_or(load.utilization, |u| u.max(load.utilization)));
        }
    }
    let reason = if overlapping == 0 {
        Reason::Free
    } else if strong > 0 {
        Reason::Strong {
            strong,
            total: overlapping,
        }
    } else if let Some(u) = busiest.filter(|&u| u >= BUSY_UTILIZATION) {
        Reason::Busy {
            utilization_pct: utilization_pct(u),
        }
    } else if weak == overlapping {
        Reason::OnlyWeak { count: overlapping }
    } else {
        Reason::Overlap { total: overlapping }
    };
    let center = chan::segments(band, slot.channel, slot.width, None, None)
        .0
        .unwrap_or(slot.channel);
    let step = u16::try_from(slot.width.mhz() / 5).unwrap_or(4);
    let dfs = (0..step / 4).any(|i| chan::is_dfs(band, slot.channel + 4 * i));
    let current = own.is_some_and(|o| {
        let width_matches = slot.width == own_width.unwrap_or(ChannelWidth::W20);
        width_matches
            && chan::center_freq(band, o.channel)
                .is_some_and(|f| range.lo_mhz < f && f < range.hi_mhz)
    });
    Some(Candidate {
        channel: slot.channel,
        center,
        width: slot.width,
        range,
        score: total,
        overlapping,
        strong,
        dfs,
        alt_plan: slot.alt_plan,
        current,
        reason,
    })
}

/// Utilization out of 255 as a rounded percentage.
pub fn utilization_pct(u: u8) -> u8 {
    u8::try_from((u32::from(u) * 100 + 127) / 255).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_curve() {
        assert!((weight(-50) - 0.88).abs() < 0.03, "{}", weight(-50));
        assert!((weight(-70) - 0.30).abs() < 0.03, "{}", weight(-70));
        assert!((weight(-85) - 0.05).abs() < 0.02, "{}", weight(-85));
        assert!(weight(-30) > 0.95 && weight(-30) <= 1.0);
        assert!(weight(-100) < 0.01);
        // Monotonic and smooth.
        for r in -110..-20 {
            assert!(weight(r + 1) > weight(r));
            assert!(weight(r + 1) - weight(r) < 0.04);
        }
    }

    #[test]
    fn utilization_percent() {
        assert_eq!(utilization_pct(0), 0);
        assert_eq!(utilization_pct(255), 100);
        assert_eq!(utilization_pct(128), 50);
        assert_eq!(utilization_pct(64), 25);
    }

    #[test]
    fn countries() {
        assert!(eleven_channel_country(*b"US"));
        assert!(eleven_channel_country(*b"ca"));
        assert!(!eleven_channel_country(*b"UA"));
        assert!(!eleven_channel_country(*b"DE"));
    }
}
