//! Channel recommendation (SPEC.md §1.1 `advice`).
//!
//! [`advise`] ranks candidate channels per band by how much the visible
//! BSSs would interfere with them, and says whether the own network would
//! gain from a move ([`Verdict`]). For a candidate occupying range `C`:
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
//! # Candidates
//!
//! * **2.4 GHz**: channels 1/6/11 at 20 MHz. When a BSS in the area uses
//!   channel 12 or 13, or a Country element names a country other than
//!   the US or Canada, the 1/5/9/13 plan adds 5, 9 and 13 as alternatives
//!   (`alt_plan`); 13 is also flagged `limited_clients` (devices set to US
//!   rules do not see 12–13). Channel 14 is never offered.
//! * **5 GHz**: the 80 MHz blocks 36–48, 52–64, 100–112, 116–128, 132–144,
//!   149–161 and the 40 and 20 MHz channels inside them; the 160 MHz
//!   blocks 36–64 and 100–128 when the own network uses 160 MHz (or
//!   80+80). DFS (52–144) is flagged.
//! * **6 GHz** (only when a 6 GHz BSS is present): the 80 MHz blocks with
//!   their preferred scanning channel (PSC: 5, 21, 37, …) as the primary;
//!   at the own network's width also the 160 MHz blocks (own 160/320 MHz)
//!   or the PSC channels at 20 MHz (own 20/40 MHz). Only the six blocks of
//!   U-NII-5 (channels 1–93, 5925–6425 MHz: what Europe, Ukraine, the UK
//!   and Japan allow) unless the area shows the whole band is open: a
//!   6 GHz BSS heard above 6425 MHz, or a Country element of a country
//!   that allows 5925–7125 MHz (US, CA, KR, BR, …); then all fourteen.
//!
//! # Ranking
//!
//! A band's list starts with the candidates at its *ranked width*
//! ([`BandAdvice::width`]): the own network's width when it is known and
//! offered (80+80 counts as 160, 320 as 160, and in 2.4 GHz everything as
//! 20), else 80 MHz in 5 and 6 GHz; the other widths follow as
//! alternatives. Within each group candidates are sorted by their *rank
//! score*: the score itself, except that a candidate with a caveat (DFS,
//! the 1/5/9/13 plan, limited clients) counts as
//! `max(score × `[`CAVEAT_FACTOR`]`, score + `[`CAVEAT_FLOOR`]`)`. So a
//! DFS channel ranks above the best non-DFS one only when its score is
//! below half of that one's and clearly lower in absolute terms; the same
//! holds for 5/9 against 1/6/11. Channels 12–13 (`limited_clients`) are
//! never first: when they would be, the best channel every device sees
//! moves up and they follow it. Ties go to no caveat, then wider, then
//! the lower channel.
//!
//! # Verdict
//!
//! [`Verdict`] compares the own network's current layout (its score, as
//! [`BandAdvice::own`]) with the first candidate of its band. A move is
//! suggested (`Better`) only when the own score is at least
//! [`VERDICT_RATIO`] times the candidate's and higher by at least
//! [`VERDICT_FLOOR`], so small differences never nag. [`Advice::verdict_after`]
//! adds hysteresis: a `Better` stays while the same candidate still beats
//! the own channel by [`VERDICT_KEEP_RATIO`] and [`VERDICT_KEEP_FLOOR`].
//!
//! Each candidate carries a [`Reason`] (a value the GUI and CLI localize;
//! no sentences here) that only states what the data shows: how many BSSs
//! overlap, how many are strong (≥ [`STRONG_DBM`]), or the reported
//! utilization.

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
/// A candidate with a caveat (DFS, 1/5/9/13 plan, limited clients) ranks
/// as if its score were this many times higher …
pub const CAVEAT_FACTOR: f32 = 2.0;
/// … and at least this much higher.
pub const CAVEAT_FLOOR: f32 = 0.15;
/// `Better` needs the own score at least this many times the candidate's …
pub const VERDICT_RATIO: f32 = 1.5;
/// … and higher by at least this much.
pub const VERDICT_FLOOR: f32 = 0.25;
/// A `Better` already given stays while the own score is at least this
/// many times the same candidate's …
pub const VERDICT_KEEP_RATIO: f32 = 1.25;
/// … and higher by at least this much.
pub const VERDICT_KEEP_FLOOR: f32 = 0.15;

/// The 5 GHz 80 MHz blocks considered, by first channel.
const BLOCKS_5G: [u16; 6] = [36, 52, 100, 116, 132, 149];
/// The 5 GHz 160 MHz blocks considered, by first channel.
const BLOCKS_5G_160: [u16; 2] = [36, 100];
/// The 6 GHz 80 MHz blocks considered, by first channel.
const BLOCKS_6G: [u16; 14] = [1, 17, 33, 49, 65, 81, 97, 113, 129, 145, 161, 177, 193, 209];
/// The 6 GHz 160 MHz blocks considered, by first channel.
const BLOCKS_6G_160: [u16; 7] = [1, 33, 65, 97, 129, 161, 193];
/// The last 6 GHz channel of U-NII-5 (5925–6425 MHz), the part of the band
/// open in Europe (Ukraine included), the UK and Japan.
const SIX_LOWER_LAST: u16 = 93;
/// The top of U-NII-5, MHz.
const SIX_LOWER_TOP_MHZ: u32 = 6425;

/// Whether a country code opens the whole 6 GHz band (5925–7125 MHz) to
/// Wi-Fi. Countries not listed fall back to U-NII-5, which is right for
/// Europe and does no harm elsewhere.
fn full_six_country(code: [u8; 2]) -> bool {
    let [a, b] = code;
    let upper = [a.to_ascii_uppercase(), b.to_ascii_uppercase()];
    matches!(
        &upper,
        b"US" | b"CA" | b"KR" | b"BR" | b"AR" | b"CL" | b"CO" | b"CR" | b"PE" | b"SA" | b"TW"
    )
}

/// Interference weight of a BSS heard at `rssi_dbm` (0…1, smooth).
pub fn weight(rssi_dbm: i32) -> f32 {
    let x = (rssi_dbm as f32 - WEIGHT_MID_DBM) / WEIGHT_SCALE_DB;
    1.0 / (1.0 + (-x).exp())
}

/// Whether a 6 GHz channel is a preferred scanning channel (5, 21, 37,
/// …, 229): clients that scan 6 GHz passively look there first.
pub fn is_psc(band: Band, channel: u16) -> bool {
    band == Band::G6 && (5..=229).contains(&channel) && (channel - 5).is_multiple_of(16)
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
    /// The primary channel to set: the first (lowest) 20 MHz channel of
    /// the block in 2.4 and 5 GHz, the PSC channel inside the block in
    /// 6 GHz; for a 20 MHz candidate the channel itself.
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
    /// Any channel of the candidate needs DFS (5 GHz 52–144): radar
    /// detection may force the router off it, and switching to it waits
    /// about a minute first.
    pub dfs: bool,
    /// Part of the 1/5/9/13 plan only (2.4 GHz 5, 9, 13).
    pub alt_plan: bool,
    /// Some clients cannot use it (2.4 GHz 12–13: devices set to US rules).
    pub limited_clients: bool,
    /// The primary is a 6 GHz preferred scanning channel.
    pub psc: bool,
    /// The own BSS's primary channel lies in this candidate and its width
    /// matches (the 20 MHz candidate when the own width is unknown or no
    /// candidate has it).
    pub current: bool,
    /// Why.
    pub reason: Reason,
}

impl Candidate {
    /// Whether the candidate carries a caveat that lowers its rank (DFS,
    /// the 1/5/9/13 plan, limited clients).
    pub fn has_caveat(&self) -> bool {
        self.dfs || self.alt_plan || self.limited_clients
    }

    /// The score the ranking uses (see the module docs).
    pub fn rank_score(&self) -> f32 {
        if self.has_caveat() {
            (self.score * CAVEAT_FACTOR).max(self.score + CAVEAT_FLOOR)
        } else {
            self.score
        }
    }
}

/// Advice for one band.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BandAdvice {
    /// The band.
    pub band: Band,
    /// The width ranked first (the own network's when known and offered,
    /// else 80 MHz in 5/6 GHz and 20 MHz in 2.4 GHz).
    pub width: ChannelWidth,
    /// Candidates: those at [`BandAdvice::width`] first, best first, then
    /// the other widths, best first.
    pub candidates: Vec<Candidate>,
    /// The own BSS's primary channel when it is in this band.
    pub current: Option<u16>,
    /// The own network as it is (its primary, width and occupied range,
    /// scored like a candidate) when it is in this band. `current` is set
    /// on it; `channel` is its primary.
    pub own: Option<Candidate>,
    /// The 1/5/9/13 plan candidates were added (2.4 GHz).
    pub alt_plan: bool,
}

impl BandAdvice {
    /// The best candidate (at the ranked width).
    pub fn best(&self) -> Option<&Candidate> {
        self.candidates.first()
    }

    /// The best candidate of one width.
    pub fn best_of_width(&self, width: ChannelWidth) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.width == width)
    }

    /// The candidate marked current with the lowest rank.
    pub fn current_candidate(&self) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.current)
    }

    /// How many candidates are at the ranked width (they come first).
    pub fn ranked_len(&self) -> usize {
        self.candidates
            .iter()
            .take_while(|c| c.width == self.width)
            .count()
    }

    /// The verdict for the own network in this band, without history
    /// (`Unknown` when the own network is not in this band).
    pub fn verdict(&self) -> Verdict {
        self.verdict_after(None)
    }

    /// The verdict with hysteresis against the previous one (see the
    /// module docs).
    pub fn verdict_after(&self, previous: Option<&Verdict>) -> Verdict {
        let Some(own) = &self.own else {
            return Verdict::Unknown;
        };
        // Still ranked above the own channel (caveats count), and clearly
        // quieter in raw terms.
        let better = |c: &Candidate, ratio: f32, floor: f32| {
            !c.current
                && c.range != own.range
                && c.rank_score() < own.rank_score()
                && own.score >= c.score * ratio
                && own.score - c.score >= floor
        };
        let gain = |c: &Candidate| {
            if own.score > 0.0 {
                (1.0 - c.score / own.score).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        if let Some(Verdict::Better { channel, width, .. }) = previous
            && let Some(c) = self
                .candidates
                .iter()
                .find(|c| c.channel == *channel && c.width == *width)
            && better(c, VERDICT_KEEP_RATIO, VERDICT_KEEP_FLOOR)
        {
            return Verdict::Better {
                channel: c.channel,
                width: c.width,
                gain: gain(c),
            };
        }
        match self.best() {
            Some(c) if better(c, VERDICT_RATIO, VERDICT_FLOOR) => Verdict::Better {
                channel: c.channel,
                width: c.width,
                gain: gain(c),
            },
            _ => Verdict::Fine,
        }
    }
}

/// Whether the own network would gain from another channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Verdict {
    /// The own channel is as good as the best candidate, or the difference
    /// is too small to matter.
    Fine,
    /// The first candidate of the own band is clearly quieter.
    Better {
        /// Its primary channel.
        channel: u16,
        /// Its width.
        width: ChannelWidth,
        /// The share of the own score it would remove (0…1).
        gain: f32,
    },
    /// No own network (the adapter is not connected).
    NotConnected,
    /// Connected, but the own network is not in the list.
    #[default]
    Unknown,
}

/// Channel advice for every band that has candidates (2.4 and 5 GHz
/// always, 6 GHz when 6 GHz BSSs are visible), low band first.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Advice {
    /// Per band.
    pub bands: Vec<BandAdvice>,
    /// The verdict for the own network (without hysteresis; see
    /// [`Advice::verdict_after`]).
    pub verdict: Verdict,
}

impl Advice {
    /// The advice of one band.
    pub fn band(&self, band: Band) -> Option<&BandAdvice> {
        self.bands.iter().find(|b| b.band == band)
    }

    /// The band the own network is in.
    pub fn own_band(&self) -> Option<&BandAdvice> {
        self.bands.iter().find(|b| b.own.is_some())
    }

    /// The verdict with hysteresis against the previous one (pass the
    /// verdict shown for the same own network; `None` = none yet).
    /// `NotConnected` and `Unknown` stay as they are.
    pub fn verdict_after(&self, previous: Option<&Verdict>) -> Verdict {
        match (self.verdict, self.own_band()) {
            (Verdict::Fine | Verdict::Better { .. }, Some(b)) => b.verdict_after(previous),
            (v, _) => v,
        }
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

/// The width a BSS counts as when matching candidates of `band`.
fn slot_width(band: Band, w: ChannelWidth) -> ChannelWidth {
    match (band, w) {
        (Band::G2_4, _) => ChannelWidth::W20,
        (_, ChannelWidth::W80p80 | ChannelWidth::W320) => ChannelWidth::W160,
        (_, w) => w,
    }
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
        let own_here = own_bss.filter(|b| b.band == band);
        // The own width as the candidates count it, when it is known.
        let own_slot_width = own_here
            .filter(|o| o.width_known)
            .map(|o| slot_width(band, o.width));
        let (slots, alt_plan) = slots(band, &all, own_slot_width);
        let ranked_width = match band {
            Band::G2_4 => ChannelWidth::W20,
            _ => own_slot_width
                .filter(|w| slots.iter().any(|s| s.width == *w))
                .unwrap_or(ChannelWidth::W80),
        };
        // When no slot has the own BSS's width (40 MHz in 2.4 GHz, …), the
        // 20 MHz slot with its primary is the current one.
        let current_width = own_slot_width
            .filter(|w| slots.iter().any(|s| s.width == *w))
            .unwrap_or(ChannelWidth::W20);
        let mut candidates: Vec<Candidate> = slots
            .iter()
            .filter_map(|s| {
                let ranges = chan::ranges(band, s.channel, s.width, None, None, false);
                let range = *ranges.first()?;
                let mut c = candidate(band, s.channel, s.width, None, range, &in_band);
                c.alt_plan = s.alt_plan;
                c.current = own_here.is_some_and(|o| {
                    s.width == current_width
                        && chan::center_freq(band, o.channel)
                            .is_some_and(|f| range.lo_mhz < f && f < range.hi_mhz)
                });
                Some(c)
            })
            .collect();
        candidates.sort_by(|a, b| {
            (a.width != ranked_width)
                .cmp(&(b.width != ranked_width))
                .then(a.rank_score().total_cmp(&b.rank_score()))
                .then(a.has_caveat().cmp(&b.has_caveat()))
                .then(b.width.cmp(&a.width))
                .then(a.channel.cmp(&b.channel))
        });
        // Channels some devices cannot use (12–13) never come first: they
        // stay the alternative next to the best channel every device sees.
        if candidates.first().is_some_and(|c| c.limited_clients)
            && let Some(k) = candidates
                .iter()
                .position(|c| c.width == ranked_width && !c.limited_clients)
        {
            let c = candidates.remove(k);
            candidates.insert(0, c);
        }
        let own_candidate = own_here.and_then(|o| {
            let range = *o.ranges.first()?;
            let mut c = candidate(band, o.channel, o.width, o.seg0, range, &in_band);
            c.current = true;
            Some(c)
        });
        bands.push(BandAdvice {
            band,
            width: ranked_width,
            candidates,
            current: own_here.map(|b| b.channel),
            own: own_candidate,
            alt_plan,
        });
    }
    let verdict = match (own, own_bss) {
        (None, _) => Verdict::NotConnected,
        (Some(_), None) => Verdict::Unknown,
        (Some(_), Some(o)) => bands
            .iter()
            .find(|b| b.band == o.band)
            .map_or(Verdict::Unknown, BandAdvice::verdict),
    };
    Advice { bands, verdict }
}

/// The candidate slots of a band; for 2.4 GHz also whether the 1/5/9/13
/// plan was added. `own_width` is the own network's width as the slots
/// count it, when known.
fn slots(band: Band, all: &[&Bss], own_width: Option<ChannelWidth>) -> (Vec<Slot>, bool) {
    let mut out = Vec::new();
    let mut push = |channel: u16, width: ChannelWidth, alt_plan: bool| {
        out.push(Slot {
            channel,
            width,
            alt_plan,
        });
    };
    match band {
        Band::G2_4 => {
            for ch in [1, 6, 11] {
                push(ch, ChannelWidth::W20, false);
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
                    push(ch, ChannelWidth::W20, true);
                }
            }
            (out, alt)
        }
        Band::G5 => {
            if own_width == Some(ChannelWidth::W160) {
                for start in BLOCKS_5G_160 {
                    push(start, ChannelWidth::W160, false);
                }
            }
            for start in BLOCKS_5G {
                push(start, ChannelWidth::W80, false);
                for ch in [start, start + 8] {
                    push(ch, ChannelWidth::W40, false);
                }
                for ch in [start, start + 4, start + 8, start + 12] {
                    push(ch, ChannelWidth::W20, false);
                }
            }
            (out, false)
        }
        Band::G6 => {
            // The PSC channel of a block starting at `start` (every 80 MHz
            // block holds exactly one).
            let psc_in = |start: u16, mhz: u16| {
                (0..mhz / 20)
                    .map(|i| start + 4 * i)
                    .find(|&c| is_psc(Band::G6, c))
                    .unwrap_or(start)
            };
            // Above U-NII-5 only where the area shows it is allowed: a 6 GHz
            // network heard up there, or a country that opens the whole
            // band (Europe and Ukraine allow 5945–6425 MHz only).
            let upper = all.iter().any(|b| {
                b.band == Band::G6 && b.ranges.iter().any(|r| r.hi_mhz > SIX_LOWER_TOP_MHZ)
            }) || all.iter().filter_map(|b| b.country).any(full_six_country);
            let fits = |start: u16, mhz: u16| upper || start + 4 * (mhz / 20 - 1) <= SIX_LOWER_LAST;
            let blocks_80 = || BLOCKS_6G.into_iter().filter(|&s| fits(s, 80));
            if own_width == Some(ChannelWidth::W160) {
                for start in BLOCKS_6G_160.into_iter().filter(|&s| fits(s, 160)) {
                    push(psc_in(start, 160), ChannelWidth::W160, false);
                }
            }
            for start in blocks_80() {
                push(psc_in(start, 80), ChannelWidth::W80, false);
            }
            match own_width {
                Some(ChannelWidth::W20) => {
                    for start in blocks_80() {
                        push(psc_in(start, 80), ChannelWidth::W20, false);
                    }
                }
                Some(ChannelWidth::W40) => {
                    for start in blocks_80() {
                        let psc = psc_in(start, 80);
                        push(psc, ChannelWidth::W40, false);
                    }
                }
                _ => {}
            }
            (out, false)
        }
    }
}

/// Scores the range `range` (primary `channel`, `width`, the first
/// segment center `seg0` when known) against the interfering BSSs of its
/// band. `alt_plan` and `current` are left `false` for the caller.
fn candidate(
    band: Band,
    channel: u16,
    width: ChannelWidth,
    seg0: Option<u16>,
    range: FreqRange,
    in_band: &[&Bss],
) -> Candidate {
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
    let center = chan::segments(band, channel, width, seg0, None)
        .0
        .unwrap_or(channel);
    // DFS when any 20 MHz channel of the range is.
    let dfs = band == Band::G5
        && chan::channels(band).iter().any(|&c| {
            chan::is_dfs(band, c)
                && chan::center_freq(band, c).is_some_and(|f| range.lo_mhz < f && f < range.hi_mhz)
        });
    Candidate {
        channel,
        center,
        width,
        range,
        score: total,
        overlapping,
        strong,
        dfs,
        alt_plan: false,
        limited_clients: band == Band::G2_4 && (12..=13).contains(&channel),
        psc: is_psc(band, channel),
        current: false,
        reason,
    }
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

    #[test]
    fn psc_channels() {
        let psc: Vec<u16> = (1..=233).filter(|&c| is_psc(Band::G6, c)).collect();
        assert_eq!(psc.len(), 15);
        assert_eq!(psc.first(), Some(&5));
        assert_eq!(psc.get(1), Some(&21));
        assert_eq!(psc.last(), Some(&229));
        assert!(!is_psc(Band::G5, 37));
    }

    #[test]
    fn rank_score_penalizes_caveats() {
        let mut c = Candidate {
            channel: 100,
            center: 106,
            width: ChannelWidth::W80,
            range: FreqRange {
                lo_mhz: 5490,
                hi_mhz: 5570,
            },
            score: 0.0,
            overlapping: 0,
            strong: 0,
            dfs: true,
            alt_plan: false,
            limited_clients: false,
            psc: false,
            current: false,
            reason: Reason::Free,
        };
        assert_eq!(c.rank_score(), CAVEAT_FLOOR);
        c.score = 1.0;
        assert_eq!(c.rank_score(), 2.0);
        c.dfs = false;
        assert_eq!(c.rank_score(), 1.0);
    }
}
