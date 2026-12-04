//! The access point model and its merge rules (SPEC.md §1.1 `bss`).
//!
//! * [`Observation`]: one BSS entry of one scan, as the engine builds it
//!   from `airring-win`'s raw BSS entry (or the simulator).
//! * [`Bss`]: the parsed model of one BSSID: SSID (raw bytes and display
//!   form), band, primary channel, occupied ranges and width, signal,
//!   security, generation, extras from the Information Elements, vendor
//!   and the physical AP group. [`Bss::from_observation`] builds it.
//! * [`BssSet`]: the merged set over scans. Identity is the BSSID; a newer
//!   observation replaces every field except `first_seen_ms`; an entry
//!   missing from the latest scan is kept as `stale` and dropped once it
//!   has not been heard for `stale_ms` (default [`DEFAULT_STALE_MS`]).
//!   Iteration is in ascending BSSID order.
//!
//! Bounds: the BSSIDs come from the air, and a beacon flood (thousands of
//! fake networks with random BSSIDs) or a crowd of hotspots with
//! randomized addresses must not grow the set without limit. One merge
//! looks at most at [`MAX_OBSERVATIONS`] entries (the connected one
//! always), and the set keeps at most `max_entries` (default
//! [`DEFAULT_MAX_ENTRIES`]): beyond that the stale entries go first
//! (longest unheard first), then the weakest fresh ones; the connected
//! entry is never dropped. Evicted BSSIDs are reported like aged ones in
//! [`MergeReport::dropped`].
//!
//! Physical AP grouping: one radio usually serves several SSIDs (main,
//! guest, IoT, mesh backhaul) with BSSIDs derived from one base address,
//! and a dual- or tri-band AP numbers its radios the same way. Two BSSIDs
//! belong to the same [`ApGroupId`] when they are equal after clearing the
//! locally administered bit and ignoring the low nibble of the last octet
//! (so the OUI base is the same). The id is that masked address, so it is
//! stable across scans and does not depend on which members are present.
//! Two unrelated APs share a group only if their addresses differ in
//! nothing but those bits, which random NIC numbering makes rare.

// Radio and OS data pass through here: no indexing, unwrap or expect
// outside the tests.
#![cfg_attr(
    not(test),
    deny(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)
)]

use std::collections::BTreeMap;

use serde::Serialize;

use crate::chan;
use crate::ie::{self, BssLoad, IeSummary};
use crate::mac::Mac;
use crate::oui;
use crate::text;
use crate::types::{Band, ChannelWidth, FreqRange, Security, WifiGen};

/// Default time after which an entry missing from the scans is dropped,
/// ms.
pub const DEFAULT_STALE_MS: u64 = 60_000;

/// Capability information bit "Privacy" (WEP/WPA/RSN in use).
pub const CAP_PRIVACY: u16 = 0x0010;

/// Longest SSID kept, bytes (802.11 limit).
pub const MAX_SSID_LEN: usize = 32;

/// Default most entries of a [`BssSet`] (see the module docs). Busy
/// places show a few hundred access points; more is a flood.
pub const DEFAULT_MAX_ENTRIES: usize = 1024;

/// Most observations one [`BssSet::merge`] parses (the connected one is
/// always taken). Parsing costs a few microseconds each.
pub const MAX_OBSERVATIONS: usize = 4096;

/// `DOT11_PHY_TYPE` values reported by Windows (`dot11_phy_type_*`).
pub mod phy {
    /// Unknown / any.
    pub const UNKNOWN: u32 = 0;
    /// Frequency-hopping spread spectrum (802.11 original).
    pub const FHSS: u32 = 1;
    /// Direct sequence spread spectrum (802.11 original).
    pub const DSSS: u32 = 2;
    /// Infrared baseband.
    pub const IR_BASEBAND: u32 = 3;
    /// 802.11a (OFDM, 5 GHz).
    pub const OFDM: u32 = 4;
    /// 802.11b (high-rate DSSS).
    pub const HRDSSS: u32 = 5;
    /// 802.11g (ERP).
    pub const ERP: u32 = 6;
    /// 802.11n (HT).
    pub const HT: u32 = 7;
    /// 802.11ac (VHT).
    pub const VHT: u32 = 8;
    /// 802.11ad (DMG, 60 GHz).
    pub const DMG: u32 = 9;
    /// 802.11ax (HE).
    pub const HE: u32 = 10;
    /// 802.11be (EHT).
    pub const EHT: u32 = 11;
}

/// The generation a PHY type implies on its own (a fallback for drivers
/// that pass partial elements).
pub fn generation_from_phy(phy_type: u32, band: Band) -> WifiGen {
    match phy_type {
        phy::HT => WifiGen::Wifi4,
        phy::VHT => WifiGen::Wifi5,
        phy::HE if band == Band::G6 => WifiGen::Wifi6E,
        phy::HE => WifiGen::Wifi6,
        phy::EHT => WifiGen::Wifi7,
        _ if band == Band::G6 => WifiGen::Wifi6E,
        _ => WifiGen::Legacy,
    }
}

/// One BSS entry of one scan.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Observation {
    /// The BSSID.
    pub bssid: [u8; 6],
    /// SSID from the OS entry (at most 32 bytes are used).
    pub ssid: Vec<u8>,
    /// `DOT11_PHY_TYPE` (see [`phy`]).
    pub phy_type: u32,
    /// Signal level, dBm.
    pub rssi_dbm: i32,
    /// Link quality 0–100 as the OS computes it.
    pub link_quality: u8,
    /// Center frequency of the primary channel, kHz.
    pub center_khz: u32,
    /// Beacon interval, time units (1.024 ms).
    pub beacon_period: u16,
    /// Capability information field.
    pub capability: u16,
    /// Whether the channel is in the adapter's regulatory domain.
    pub in_reg_domain: bool,
    /// The raw Information Element blob.
    pub ie: Vec<u8>,
    /// When it was heard (monotonic ms).
    pub seen_ms: u64,
    /// This is the BSS the adapter is connected to.
    pub connected: bool,
}

/// Identifier of a physical AP: the masked base address (see the module
/// docs). Deterministic and stable across scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ApGroupId(pub u64);

impl ApGroupId {
    /// The group of a BSSID.
    pub fn of(bssid: Mac) -> ApGroupId {
        ApGroupId(bssid.universal().to_u64() & !0xF)
    }
}

/// One BSSID as the model knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bss {
    /// The BSSID.
    pub bssid: Mac,
    /// Raw SSID bytes (at most 32): the OS entry's, or the SSID element's
    /// when the OS gave none.
    pub ssid: Vec<u8>,
    /// Display form of the SSID ([`text::ssid_display`]); `None` for a
    /// hidden network whose name was never seen (see [`BssSet::merge`]).
    pub ssid_display: Option<String>,
    /// Hidden network: it advertised an empty or all-zero SSID (in a
    /// [`BssSet`], at least once while the entry lived; the name may still
    /// be known from a probe response).
    pub hidden: bool,
    /// Band.
    pub band: Band,
    /// Primary 20 MHz channel number.
    pub channel: u16,
    /// Center frequency of the primary channel, MHz (as the OS reports).
    pub center_mhz: u32,
    /// Channel width (20 MHz when unknown).
    pub width: ChannelWidth,
    /// Whether the elements told the width.
    pub width_known: bool,
    /// Center channel of the whole channel for contiguous widths, or of
    /// the 80 MHz segment with the primary for 80+80 ([`ie::Layout`]).
    pub seg0: Option<u16>,
    /// Center channel of the second 80 MHz segment (80+80 only).
    pub seg1: Option<u16>,
    /// Occupied spectrum (two ranges for 80+80).
    pub ranges: Vec<FreqRange>,
    /// Signal level, dBm.
    pub rssi_dbm: i32,
    /// Link quality 0–100.
    pub link_quality: u8,
    /// Advertised security.
    pub security: Security,
    /// Wi-Fi generation.
    pub generation: WifiGen,
    /// `DOT11_PHY_TYPE` (see [`phy`]).
    pub phy_type: u32,
    /// Beacon interval, time units.
    pub beacon_period: u16,
    /// Capability information field.
    pub capability: u16,
    /// The channel is in the adapter's regulatory domain.
    pub in_reg_domain: bool,
    /// BSS Load element.
    pub bss_load: Option<BssLoad>,
    /// Country element code (two ASCII letters as sent).
    pub country: Option<[u8; 2]>,
    /// WPS device name (sanitized).
    pub wps_name: Option<String>,
    /// WPS manufacturer (sanitized).
    pub wps_manufacturer: Option<String>,
    /// Maximum spatial streams advertised.
    pub max_streams: Option<u8>,
    /// Short IEEE vendor of the BSSID; `None` when unknown or locally
    /// administered.
    pub vendor: Option<&'static str>,
    /// The BSSID is locally administered (a virtual BSSID or a hotspot).
    pub local_admin: bool,
    /// Physical AP group.
    pub group: ApGroupId,
    /// First heard (monotonic ms).
    pub first_seen_ms: u64,
    /// Last heard (monotonic ms).
    pub last_seen_ms: u64,
    /// The adapter is connected to this BSS.
    pub connected: bool,
    /// Missing from the latest scan.
    pub stale: bool,
}

impl Bss {
    /// Builds the model of one observation: parses the elements, derives
    /// band and channel from the center frequency (falling back to the DS
    /// Parameter channel when the frequency is not a channel center), the
    /// layout, security (privacy bit from the capability field) and the
    /// generation (the higher of what the elements and the PHY type say).
    /// `None` when the frequency is outside every band.
    pub fn from_observation(obs: &Observation) -> Option<Bss> {
        let summary = ie::parse(&obs.ie);
        let freq = obs.center_khz / 1000;
        let (band, channel) = match chan::channel_of(freq) {
            Some(bc) => bc,
            None => {
                let band = chan::band_of(freq)?;
                let ds = summary.ds_channel.map(u16::from)?;
                chan::center_freq(band, ds)?;
                (band, ds)
            }
        };
        Some(Bss::build(obs, &summary, band, channel, freq))
    }

    fn build(obs: &Observation, s: &IeSummary, band: Band, channel: u16, freq: u32) -> Bss {
        let bssid = Mac(obs.bssid);
        let os_ssid = obs.ssid.get(..MAX_SSID_LEN).unwrap_or(&obs.ssid);
        let ssid: Vec<u8> = if os_ssid.is_empty() {
            let from_ie = s.ssid.as_deref().unwrap_or(&[]);
            from_ie.get(..MAX_SSID_LEN).unwrap_or(from_ie).to_vec()
        } else {
            os_ssid.to_vec()
        };
        let ssid_display = text::ssid_display(&ssid);
        let layout = s.layout(band, channel);
        let generation = s
            .generation(band)
            .max(generation_from_phy(obs.phy_type, band));
        Bss {
            bssid,
            hidden: ssid_display.is_none(),
            ssid,
            ssid_display,
            band,
            channel,
            center_mhz: freq,
            width: layout.width,
            width_known: layout.width_known,
            seg0: layout.seg0,
            seg1: layout.seg1,
            ranges: layout.ranges,
            rssi_dbm: obs.rssi_dbm,
            link_quality: obs.link_quality.min(100),
            security: s.security(obs.capability & CAP_PRIVACY != 0),
            generation,
            phy_type: obs.phy_type,
            beacon_period: obs.beacon_period,
            capability: obs.capability,
            in_reg_domain: obs.in_reg_domain,
            bss_load: s.bss_load,
            country: s.country,
            wps_name: s.wps_name.clone(),
            wps_manufacturer: s.wps_manufacturer.clone(),
            max_streams: s.max_streams,
            vendor: oui::vendor(bssid).map(oui::short_vendor),
            local_admin: bssid.is_local_admin(),
            group: ApGroupId::of(bssid),
            first_seen_ms: obs.seen_ms,
            last_seen_ms: obs.seen_ms,
            connected: obs.connected,
            stale: false,
        }
    }

    /// The SSID for display, or the given placeholder for a hidden
    /// network (the GUI passes its localized "‹hidden›").
    pub fn ssid_or<'a>(&'a self, hidden: &'a str) -> &'a str {
        self.ssid_display.as_deref().unwrap_or(hidden)
    }

    /// Milliseconds since this BSS was last heard (0 when `now_ms` is
    /// earlier).
    pub fn age_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.last_seen_ms)
    }

    /// The occupied spectrum as one span (lowest to highest edge); for
    /// 80+80 it includes the gap. `None` only for an empty range list.
    pub fn span(&self) -> Option<FreqRange> {
        let lo = self.ranges.iter().map(|r| r.lo_mhz).min()?;
        let hi = self.ranges.iter().map(|r| r.hi_mhz).max()?;
        Some(FreqRange {
            lo_mhz: lo,
            hi_mhz: hi,
        })
    }

    /// MHz of `range` that this BSS occupies.
    pub fn overlap_mhz(&self, range: FreqRange) -> u32 {
        self.ranges
            .iter()
            .map(|&r| chan::overlap_mhz(r, range))
            .sum()
    }

    /// Total occupied bandwidth, MHz (sum of the ranges).
    pub fn occupied_mhz(&self) -> u32 {
        self.ranges
            .iter()
            .map(|r| r.hi_mhz.saturating_sub(r.lo_mhz))
            .sum()
    }
}

/// Number of BSSs per band.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct BandCounts {
    /// 2.4 GHz.
    pub g2_4: usize,
    /// 5 GHz.
    pub g5: usize,
    /// 6 GHz.
    pub g6: usize,
}

impl BandCounts {
    /// The count of one band.
    pub fn get(&self, band: Band) -> usize {
        match band {
            Band::G2_4 => self.g2_4,
            Band::G5 => self.g5,
            Band::G6 => self.g6,
        }
    }

    /// Adds one BSS of `band`.
    pub fn add(&mut self, band: Band) {
        match band {
            Band::G2_4 => self.g2_4 += 1,
            Band::G5 => self.g5 += 1,
            Band::G6 => self.g6 += 1,
        }
    }

    /// All bands together.
    pub fn total(&self) -> usize {
        self.g2_4 + self.g5 + self.g6
    }
}

/// What a [`BssSet::merge`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// BSSIDs heard for the first time (or again after being dropped).
    pub added: usize,
    /// Known BSSIDs updated.
    pub updated: usize,
    /// Observations whose frequency is outside every band.
    pub rejected: usize,
    /// Entries that just became stale.
    pub went_stale: usize,
    /// BSSIDs dropped for being stale longer than `stale_ms`, or evicted
    /// by the entry cap (the engine forgets their history).
    pub dropped: Vec<Mac>,
    /// Observations not looked at because the scan listed more than
    /// [`MAX_OBSERVATIONS`].
    pub ignored: usize,
    /// Entries evicted by the cap (`max_entries`), also in `dropped`.
    pub evicted: usize,
}

/// A physical AP: the BSSIDs of one [`ApGroupId`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApGroup {
    /// The group id.
    pub id: ApGroupId,
    /// Member BSSIDs, ascending.
    pub members: Vec<Mac>,
    /// The vendor of the first member that has one (virtual BSSIDs are
    /// locally administered and have none of their own).
    pub vendor: Option<&'static str>,
}

/// The merged set of BSSs over scans; see the module docs.
#[derive(Clone, Debug)]
pub struct BssSet {
    entries: BTreeMap<Mac, Bss>,
    stale_ms: u64,
    max_entries: usize,
}

impl Default for BssSet {
    fn default() -> BssSet {
        BssSet::new()
    }
}

impl BssSet {
    /// An empty set with the default stale age.
    pub fn new() -> BssSet {
        BssSet::with_stale_ms(DEFAULT_STALE_MS)
    }

    /// An empty set that drops entries not heard for `stale_ms`.
    pub fn with_stale_ms(stale_ms: u64) -> BssSet {
        BssSet {
            entries: BTreeMap::new(),
            stale_ms,
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }

    /// The entry cap (see the module docs).
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Changes the entry cap (at least 1; applies at the next merge).
    pub fn set_max_entries(&mut self, max_entries: usize) {
        self.max_entries = max_entries.max(1);
    }

    /// The stale age, ms.
    pub fn stale_ms(&self) -> u64 {
        self.stale_ms
    }

    /// Changes the stale age (applies at the next merge).
    pub fn set_stale_ms(&mut self, stale_ms: u64) {
        self.stale_ms = stale_ms;
    }

    /// Merges one scan. Every observation replaces the entry of its BSSID
    /// (keeping `first_seen_ms`); when a scan lists a BSSID twice the
    /// later-heard one wins. Entries not in the scan become stale and lose
    /// the connected flag; entries not heard for longer than `stale_ms`
    /// before `now_ms` are dropped.
    ///
    /// Hidden networks: Windows lists a hidden BSS with an empty SSID when
    /// the entry came from a beacon and with its name when it came from a
    /// probe response, so the name would flicker between scans. A name
    /// once seen is kept while the newer observations of the same BSSID
    /// are hidden, and `hidden` stays set once seen.
    ///
    /// Bounds: see the module docs ([`MAX_OBSERVATIONS`], `max_entries`).
    pub fn merge(&mut self, observations: &[Observation], now_ms: u64) -> MergeReport {
        let mut report = MergeReport::default();
        let mut fresh: BTreeMap<Mac, Bss> = BTreeMap::new();
        let taken = observations
            .iter()
            .enumerate()
            .filter(|&(i, o)| i < MAX_OBSERVATIONS || o.connected)
            .map(|(_, o)| o);
        report.ignored = observations.len().saturating_sub(MAX_OBSERVATIONS);
        for obs in taken {
            let Some(b) = Bss::from_observation(obs) else {
                report.rejected += 1;
                continue;
            };
            match fresh.get(&b.bssid) {
                Some(prev) if prev.last_seen_ms > b.last_seen_ms => {}
                _ => {
                    fresh.insert(b.bssid, b);
                }
            }
        }
        for entry in self.entries.values_mut() {
            if !fresh.contains_key(&entry.bssid) {
                if !entry.stale {
                    report.went_stale += 1;
                }
                entry.stale = true;
                entry.connected = false;
            }
        }
        for (mac, mut b) in fresh {
            match self.entries.get_mut(&mac) {
                Some(old) => {
                    b.first_seen_ms = old.first_seen_ms.min(b.first_seen_ms);
                    if b.ssid_display.is_none() && old.ssid_display.is_some() {
                        b.ssid = std::mem::take(&mut old.ssid);
                        b.ssid_display = old.ssid_display.take();
                    }
                    b.hidden |= old.hidden;
                    *old = b;
                    report.updated += 1;
                }
                None => {
                    self.entries.insert(mac, b);
                    report.added += 1;
                }
            }
        }
        let stale_ms = self.stale_ms;
        self.entries.retain(|mac, b| {
            let keep = !b.stale || b.age_ms(now_ms) <= stale_ms;
            if !keep {
                report.dropped.push(*mac);
            }
            keep
        });
        self.evict_over_cap(&mut report);
        report
    }

    /// Applies `max_entries`: drops stale entries first (longest unheard
    /// first), then the weakest fresh ones; never the connected one.
    fn evict_over_cap(&mut self, report: &mut MergeReport) {
        let excess = self.entries.len().saturating_sub(self.max_entries);
        if excess == 0 {
            return;
        }
        // Lowest key goes first: stale before fresh, then the older (stale)
        // or the weaker (fresh) entry, then the BSSID for a stable order.
        let mut order: Vec<(bool, u64, i32, Mac)> = self
            .entries
            .values()
            .filter(|b| !b.connected)
            .map(|b| (!b.stale, b.last_seen_ms, b.rssi_dbm, b.bssid))
            .collect();
        order.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0).then(if a.0 {
                // Both fresh: weaker first.
                a.2.cmp(&b.2).then(a.3.cmp(&b.3))
            } else {
                // Both stale: longest unheard first.
                a.1.cmp(&b.1).then(a.3.cmp(&b.3))
            })
        });
        for (_, _, _, mac) in order.into_iter().take(excess) {
            self.entries.remove(&mac);
            report.dropped.push(mac);
            report.evicted += 1;
        }
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of entries (stale ones included).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// No entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry, ascending by BSSID.
    pub fn iter(&self) -> impl Iterator<Item = &Bss> + '_ {
        self.entries.values()
    }

    /// Entries heard in the latest scan, ascending by BSSID.
    pub fn live(&self) -> impl Iterator<Item = &Bss> + '_ {
        self.entries.values().filter(|b| !b.stale)
    }

    /// The entry of one BSSID.
    pub fn get(&self, bssid: Mac) -> Option<&Bss> {
        self.entries.get(&bssid)
    }

    /// The connected BSS, if the latest scan had one.
    pub fn connected(&self) -> Option<&Bss> {
        self.entries.values().find(|b| b.connected)
    }

    /// Entries per band (stale ones excluded).
    pub fn counts(&self) -> BandCounts {
        let mut c = BandCounts::default();
        for b in self.live() {
            c.add(b.band);
        }
        c
    }

    /// The other entries of the same physical AP as `bssid` (not
    /// including itself), ascending.
    pub fn siblings(&self, bssid: Mac) -> impl Iterator<Item = &Bss> + '_ {
        let g = ApGroupId::of(bssid);
        self.entries
            .values()
            .filter(move |b| b.group == g && b.bssid != bssid)
    }

    /// Physical AP groups, ascending by id; single-BSSID groups included.
    pub fn groups(&self) -> Vec<ApGroup> {
        let mut by_id: BTreeMap<ApGroupId, ApGroup> = BTreeMap::new();
        for b in self.entries.values() {
            let g = by_id.entry(b.group).or_insert_with(|| ApGroup {
                id: b.group,
                members: Vec::new(),
                vendor: None,
            });
            g.members.push(b.bssid);
            if g.vendor.is_none() {
                g.vendor = b.vendor;
            }
        }
        by_id.into_values().collect()
    }

    /// The vendor of the physical AP of `bssid`: its own, or a sibling's
    /// (a virtual BSSID borrows the radio's vendor).
    pub fn group_vendor(&self, bssid: Mac) -> Option<&'static str> {
        self.get(bssid)
            .and_then(|b| b.vendor)
            .or_else(|| self.siblings(bssid).find_map(|b| b.vendor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_ids() {
        let base = Mac([0x50, 0xC7, 0xBF, 0x12, 0x34, 0x50]);
        let radio2 = Mac([0x50, 0xC7, 0xBF, 0x12, 0x34, 0x51]);
        let virt = Mac([0x52, 0xC7, 0xBF, 0x12, 0x34, 0x5A]);
        let other = Mac([0x50, 0xC7, 0xBF, 0x12, 0x34, 0x60]);
        let other_oui = Mac([0x50, 0xC7, 0xBE, 0x12, 0x34, 0x50]);
        assert_eq!(ApGroupId::of(base), ApGroupId::of(radio2));
        assert_eq!(ApGroupId::of(base), ApGroupId::of(virt));
        assert_ne!(ApGroupId::of(base), ApGroupId::of(other));
        assert_ne!(ApGroupId::of(base), ApGroupId::of(other_oui));
        assert_eq!(ApGroupId::of(base).0, 0x50C7_BF12_3450);
    }

    #[test]
    fn phy_generation() {
        assert_eq!(generation_from_phy(phy::ERP, Band::G2_4), WifiGen::Legacy);
        assert_eq!(generation_from_phy(phy::HT, Band::G2_4), WifiGen::Wifi4);
        assert_eq!(generation_from_phy(phy::VHT, Band::G5), WifiGen::Wifi5);
        assert_eq!(generation_from_phy(phy::HE, Band::G5), WifiGen::Wifi6);
        assert_eq!(generation_from_phy(phy::HE, Band::G6), WifiGen::Wifi6E);
        assert_eq!(generation_from_phy(phy::EHT, Band::G6), WifiGen::Wifi7);
        assert_eq!(generation_from_phy(phy::UNKNOWN, Band::G6), WifiGen::Wifi6E);
    }

    #[test]
    fn band_counts() {
        let mut c = BandCounts::default();
        c.add(Band::G5);
        c.add(Band::G5);
        c.add(Band::G6);
        assert_eq!(
            (c.get(Band::G2_4), c.get(Band::G5), c.get(Band::G6)),
            (0, 2, 1)
        );
        assert_eq!(c.total(), 3);
    }
}
