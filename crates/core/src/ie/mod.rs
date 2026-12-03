//! Parser of the raw Information Element blob of a BSS entry (SPEC.md §1.1
//! `ie`).
//!
//! [`parse`] walks the elements once through the bounded
//! [`reader::Reader`] and returns an [`IeSummary`]: SSID, DS channel,
//! country, BSS Load, HT/VHT/HE/EHT presence and operation fields, RSN and
//! WPA suites, WPS names, roaming hints and the spatial streams from the
//! MCS sets. [`IeSummary::layout`], [`IeSummary::security`] and
//! [`IeSummary::generation`] derive the channel layout, the security
//! family and the Wi-Fi generation from it.
//!
//! The blob comes from any transmitter nearby, so:
//!
//! * nothing indexes, unwraps or panics; unknown, short or truncated
//!   elements are skipped, a length that runs past the end stops the walk;
//! * work is linear in the blob size and at most [`reader::MAX_ELEMENTS`]
//!   elements are looked at;
//! * allocations are bounded: SSID ≤ [`MAX_SSID`] bytes, cipher and AKM
//!   lists ≤ [`MAX_SUITES`] entries, WPS data ≤ [`MAX_WPS_BYTES`] bytes,
//!   texts ≤ [`MAX_TEXT_CHARS`] characters after
//!   [`text::sanitize_name`].
//!
//! Element layouts follow IEEE 802.11-2020 (HT, VHT, RSN), 802.11ax-2021
//! (HE) and 802.11be-2024 (EHT); WPA and WPS are the Wi-Fi Alliance
//! vendor elements. [`build`] makes conformant synthetic blobs for tests
//! and the demo airspace.

#![deny(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

pub mod build;
pub mod reader;

use serde::{Deserialize, Serialize};

use crate::chan;
use crate::text;
use crate::types::{Auth, Band, ChannelWidth, FreqRange, Pmf, Security, WifiGen};
use reader::{Element, Elements, Reader};

/// Longest SSID kept, bytes (the 802.11 limit).
pub const MAX_SSID: usize = 32;
/// Longest text (WPS names) kept, characters.
pub const MAX_TEXT_CHARS: usize = 64;
/// Most WPS bytes collected from (possibly fragmented) WPS elements.
pub const MAX_WPS_BYTES: usize = 2048;
/// Most cipher or AKM suites kept per list.
pub const MAX_SUITES: usize = 16;

/// Element IDs this parser understands.
pub mod id {
    /// SSID.
    pub const SSID: u8 = 0;
    /// Supported Rates and BSS Membership Selectors.
    pub const RATES: u8 = 1;
    /// DS Parameter Set (current channel).
    pub const DS_PARAMS: u8 = 3;
    /// Country.
    pub const COUNTRY: u8 = 7;
    /// BSS Load.
    pub const BSS_LOAD: u8 = 11;
    /// HT Capabilities.
    pub const HT_CAPS: u8 = 45;
    /// RSN.
    pub const RSN: u8 = 48;
    /// Extended Supported Rates.
    pub const EXT_RATES: u8 = 50;
    /// Mobility Domain (802.11r).
    pub const MOBILITY_DOMAIN: u8 = 54;
    /// HT Operation.
    pub const HT_OP: u8 = 61;
    /// RM Enabled Capabilities (802.11k).
    pub const RM_ENABLED: u8 = 70;
    /// Extended Capabilities.
    pub const EXT_CAPS: u8 = 127;
    /// VHT Capabilities.
    pub const VHT_CAPS: u8 = 191;
    /// VHT Operation.
    pub const VHT_OP: u8 = 192;
    /// Vendor Specific.
    pub const VENDOR: u8 = 221;
    /// Element ID Extension (the first body byte is the extension ID).
    pub const EXTENSION: u8 = 255;
    /// Extension ID: HE Capabilities.
    pub const EXT_HE_CAPS: u8 = 35;
    /// Extension ID: HE Operation.
    pub const EXT_HE_OP: u8 = 36;
    /// Extension ID: EHT Operation.
    pub const EXT_EHT_OP: u8 = 106;
    /// Extension ID: EHT Capabilities.
    pub const EXT_EHT_CAPS: u8 = 108;
}

/// OUI of IEEE 802.11 cipher and AKM suites.
pub const OUI_IEEE: [u8; 3] = [0x00, 0x0F, 0xAC];
/// OUI of Microsoft / WFA legacy vendor elements (WPA, WPS).
pub const OUI_MS: [u8; 3] = [0x00, 0x50, 0xF2];
/// OUI of the Wi-Fi Alliance (OWE Transition Mode, DPP, …).
pub const OUI_WFA: [u8; 3] = [0x50, 0x6F, 0x9A];
/// Vendor type of the WPA element (with [`OUI_MS`]).
pub const VENDOR_WPA: u8 = 1;
/// Vendor type of the WPS element (with [`OUI_MS`]).
pub const VENDOR_WPS: u8 = 4;
/// Vendor type of the OWE Transition Mode element (with [`OUI_WFA`]).
pub const VENDOR_OWE_TRANSITION: u8 = 0x1C;

/// WPS attribute: Device Name.
pub const WPS_DEVICE_NAME: u16 = 0x1011;
/// WPS attribute: Manufacturer.
pub const WPS_MANUFACTURER: u16 = 0x1021;
/// WPS attribute: Model Name.
pub const WPS_MODEL_NAME: u16 = 0x1023;

/// BSS Load element: associated stations and channel utilization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BssLoad {
    /// Station count.
    pub stations: u16,
    /// Channel utilization, out of 255.
    pub utilization: u8,
}

/// The fields of the HT Operation element used for the layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HtOperation {
    /// Primary channel.
    pub primary: u8,
    /// Secondary channel offset: 0 none, 1 above, 3 below (2 reserved).
    pub secondary_offset: u8,
    /// STA Channel Width bit: any width allowed (40 MHz with an offset).
    pub sta_width_any: bool,
}

/// VHT Operation Information (from the VHT Operation element or the HE
/// Operation element).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VhtOperation {
    /// Channel Width: 0 = 20/40 (see HT), 1 = 80/160/80+80, 2 = 160
    /// (deprecated), 3 = 80+80 (deprecated).
    pub width: u8,
    /// Channel Center Frequency Segment 0 (channel number).
    pub seg0: u8,
    /// Channel Center Frequency Segment 1 (channel number, 0 if none).
    pub seg1: u8,
}

/// 6 GHz Operation Information of the HE Operation element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct He6GhzInfo {
    /// Primary channel.
    pub primary: u8,
    /// Channel Width: 0 = 20, 1 = 40, 2 = 80, 3 = 160 or 80+80.
    pub width: u8,
    /// Channel Center Frequency Segment 0.
    pub ccfs0: u8,
    /// Channel Center Frequency Segment 1.
    pub ccfs1: u8,
}

/// EHT Operation Information of the EHT Operation element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EhtOperation {
    /// Channel Width: 0 = 20, 1 = 40, 2 = 80, 3 = 160, 4 = 320 (others
    /// reserved).
    pub width: u8,
    /// Channel Center Frequency Segment 0.
    pub ccfs0: u8,
    /// Channel Center Frequency Segment 1.
    pub ccfs1: u8,
}

/// A cipher suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Cipher {
    /// Use the group cipher suite (type 0).
    UseGroup,
    /// WEP-40.
    Wep40,
    /// TKIP.
    Tkip,
    /// CCMP-128 (AES).
    Ccmp128,
    /// WEP-104.
    Wep104,
    /// BIP-CMAC-128.
    BipCmac128,
    /// Group addressed traffic not allowed.
    NoGroup,
    /// GCMP-128.
    Gcmp128,
    /// GCMP-256.
    Gcmp256,
    /// CCMP-256.
    Ccmp256,
    /// BIP-GMAC-128.
    BipGmac128,
    /// BIP-GMAC-256.
    BipGmac256,
    /// BIP-CMAC-256.
    BipCmac256,
    /// Anything else: the suite as a big-endian `OUI << 8 | type`.
    Other(u32),
}

impl Cipher {
    /// The cipher of a 4-byte suite; `oui` is the OUI whose type numbers
    /// apply ([`OUI_IEEE`] for RSN, [`OUI_MS`] for WPA).
    fn from_suite(suite: [u8; 4], oui: [u8; 3]) -> Cipher {
        let [a, b, c, kind] = suite;
        if [a, b, c] != oui {
            return Cipher::Other(u32::from_be_bytes(suite));
        }
        match kind {
            0 => Cipher::UseGroup,
            1 => Cipher::Wep40,
            2 => Cipher::Tkip,
            4 => Cipher::Ccmp128,
            5 => Cipher::Wep104,
            6 => Cipher::BipCmac128,
            7 => Cipher::NoGroup,
            8 => Cipher::Gcmp128,
            9 => Cipher::Gcmp256,
            10 => Cipher::Ccmp256,
            11 => Cipher::BipGmac128,
            12 => Cipher::BipGmac256,
            13 => Cipher::BipCmac256,
            _ => Cipher::Other(u32::from_be_bytes(suite)),
        }
    }

    /// Short label ("CCMP", "TKIP", …).
    pub fn label(self) -> &'static str {
        match self {
            Cipher::UseGroup => "group",
            Cipher::Wep40 => "WEP-40",
            Cipher::Tkip => "TKIP",
            Cipher::Ccmp128 => "CCMP",
            Cipher::Wep104 => "WEP-104",
            Cipher::BipCmac128 => "BIP-CMAC-128",
            Cipher::NoGroup => "none",
            Cipher::Gcmp128 => "GCMP-128",
            Cipher::Gcmp256 => "GCMP-256",
            Cipher::Ccmp256 => "CCMP-256",
            Cipher::BipGmac128 => "BIP-GMAC-128",
            Cipher::BipGmac256 => "BIP-GMAC-256",
            Cipher::BipCmac256 => "BIP-CMAC-256",
            Cipher::Other(_) => "other",
        }
    }
}

/// An AKM (authentication and key management) suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Akm {
    /// 802.1X (type 1; WPA type 1).
    Ieee8021x,
    /// PSK (type 2; WPA type 2).
    Psk,
    /// FT over 802.1X (type 3).
    FtIeee8021x,
    /// FT with PSK (type 4).
    FtPsk,
    /// 802.1X with SHA-256 (type 5).
    Ieee8021xSha256,
    /// PSK with SHA-256 (type 6).
    PskSha256,
    /// SAE (type 8).
    Sae,
    /// FT over SAE (type 9).
    FtSae,
    /// Suite B, 802.1X with SHA-256 (type 11).
    SuiteB,
    /// Suite B 192-bit, 802.1X with SHA-384 (type 12).
    SuiteB192,
    /// FT over 802.1X with SHA-384 (type 13).
    FtIeee8021xSha384,
    /// FILS with SHA-256 or SHA-384, plain or FT (types 14–17).
    Fils,
    /// OWE (type 18).
    Owe,
    /// FT with PSK and SHA-384 (type 19).
    FtPskSha384,
    /// PSK with SHA-384 (type 20).
    PskSha384,
    /// 802.1X with SHA-384 (type 23).
    Ieee8021xSha384,
    /// SAE with a group-dependent hash, "SAE-EXT-KEY" (type 24).
    SaeExtKey,
    /// FT over SAE-EXT-KEY (type 25).
    FtSaeExtKey,
    /// Anything else: the suite as a big-endian `OUI << 8 | type`.
    Other(u32),
}

impl Akm {
    /// The AKM of a 4-byte suite; see [`Cipher::from_suite`] for `oui`.
    fn from_suite(suite: [u8; 4], oui: [u8; 3]) -> Akm {
        let [a, b, c, kind] = suite;
        let other = Akm::Other(u32::from_be_bytes(suite));
        if [a, b, c] != oui {
            return other;
        }
        if oui == OUI_MS {
            return match kind {
                1 => Akm::Ieee8021x,
                2 => Akm::Psk,
                _ => other,
            };
        }
        match kind {
            1 => Akm::Ieee8021x,
            2 => Akm::Psk,
            3 => Akm::FtIeee8021x,
            4 => Akm::FtPsk,
            5 => Akm::Ieee8021xSha256,
            6 => Akm::PskSha256,
            8 => Akm::Sae,
            9 => Akm::FtSae,
            11 => Akm::SuiteB,
            12 => Akm::SuiteB192,
            13 => Akm::FtIeee8021xSha384,
            14..=17 => Akm::Fils,
            18 => Akm::Owe,
            19 => Akm::FtPskSha384,
            20 => Akm::PskSha384,
            23 => Akm::Ieee8021xSha384,
            24 => Akm::SaeExtKey,
            25 => Akm::FtSaeExtKey,
            _ => other,
        }
    }

    /// SAE family (WPA3-Personal).
    pub fn is_sae(self) -> bool {
        matches!(
            self,
            Akm::Sae | Akm::FtSae | Akm::SaeExtKey | Akm::FtSaeExtKey
        )
    }

    /// PSK family (WPA2-Personal).
    pub fn is_psk(self) -> bool {
        matches!(
            self,
            Akm::Psk | Akm::FtPsk | Akm::PskSha256 | Akm::PskSha384 | Akm::FtPskSha384
        )
    }

    /// Fast BSS transition (802.11r) variant.
    pub fn is_ft(self) -> bool {
        matches!(
            self,
            Akm::FtIeee8021x
                | Akm::FtPsk
                | Akm::FtSae
                | Akm::FtIeee8021xSha384
                | Akm::FtPskSha384
                | Akm::FtSaeExtKey
        )
    }
}

/// The suites of an RSN element (or of a WPA vendor element, with its
/// suites mapped to the same names).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RsnInfo {
    /// Group data cipher.
    pub group: Option<Cipher>,
    /// Pairwise ciphers, at most [`MAX_SUITES`].
    pub pairwise: Vec<Cipher>,
    /// AKM suites, at most [`MAX_SUITES`].
    pub akms: Vec<Akm>,
    /// RSN Capabilities field, if present.
    pub capabilities: Option<u16>,
    /// The element ended inside a list (what was read is kept).
    pub malformed: bool,
}

/// RSN Capabilities: Management Frame Protection Required.
const RSN_CAP_MFPR: u16 = 1 << 6;
/// RSN Capabilities: Management Frame Protection Capable.
const RSN_CAP_MFPC: u16 = 1 << 7;

impl RsnInfo {
    /// Management frame protection from the RSN capabilities.
    pub fn pmf(&self) -> Pmf {
        match self.capabilities {
            Some(c) if c & RSN_CAP_MFPR != 0 => Pmf::Required,
            Some(c) if c & RSN_CAP_MFPC != 0 => Pmf::Capable,
            _ => Pmf::None,
        }
    }
}

/// Roaming support hints (802.11k/v/r).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Roaming {
    /// 802.11k: RM Enabled Capabilities element present.
    pub k: bool,
    /// 802.11v: BSS Transition bit of Extended Capabilities.
    pub v: bool,
    /// 802.11r: Mobility Domain element or an FT AKM.
    pub r: bool,
}

/// Which element IDs (and extension IDs) a blob contained: two 256-bit
/// sets, for diagnostics ("which IEs does the driver pass").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ElementIds {
    ids: [u64; 4],
    ext: [u64; 4],
}

/// Sets bit `n` of a 256-bit set.
fn bit_set(set: &mut [u64; 4], n: u8) {
    if let Some(word) = set.get_mut(usize::from(n >> 6)) {
        *word |= 1 << (n & 63);
    }
}

/// Tests bit `n` of a 256-bit set.
fn bit_get(set: &[u64; 4], n: u8) -> bool {
    set.get(usize::from(n >> 6))
        .is_some_and(|word| word & (1 << (n & 63)) != 0)
}

impl ElementIds {
    /// Whether element `id` was present.
    pub fn has(&self, id: u8) -> bool {
        bit_get(&self.ids, id)
    }

    /// Whether extension element `ext_id` (inside ID 255) was present.
    pub fn has_ext(&self, ext_id: u8) -> bool {
        bit_get(&self.ext, ext_id)
    }

    /// Element IDs present, ascending.
    pub fn ids(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=u8::MAX).filter(|&n| self.has(n))
    }

    /// Extension IDs present, ascending.
    pub fn ext_ids(&self) -> impl Iterator<Item = u8> + '_ {
        (0..=u8::MAX).filter(|&n| self.has_ext(n))
    }
}

/// What [`parse`] found in an IE blob. Every field is optional or has a
/// "not seen" default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IeSummary {
    /// SSID bytes of the first SSID element (≤ [`MAX_SSID`] bytes; empty
    /// for a hidden network).
    pub ssid: Option<Vec<u8>>,
    /// DS Parameter Set channel.
    pub ds_channel: Option<u8>,
    /// Country code (two printable ASCII characters).
    pub country: Option<[u8; 2]>,
    /// Third byte of the country string (environment: `' '` any, `'I'`
    /// indoor, `'O'` outdoor, `'X'` non-country, or an operating table).
    pub country_env: Option<u8>,
    /// BSS Load.
    pub bss_load: Option<BssLoad>,
    /// WPS Device Name, sanitized, ≤ [`MAX_TEXT_CHARS`] characters.
    pub wps_name: Option<String>,
    /// WPS Manufacturer, sanitized.
    pub wps_manufacturer: Option<String>,
    /// WPS Model Name, sanitized.
    pub wps_model: Option<String>,
    /// Most spatial streams of the HT, VHT and HE RX MCS sets.
    pub max_streams: Option<u8>,
    /// HT Capabilities or HT Operation present.
    pub has_ht: bool,
    /// VHT Capabilities or VHT Operation present.
    pub has_vht: bool,
    /// HE Capabilities or HE Operation present.
    pub has_he: bool,
    /// EHT Capabilities or EHT Operation present.
    pub has_eht: bool,
    /// Supported / Extended Supported Rates present with at least one rate.
    pub has_rates: bool,
    /// Rates present and none of them OFDM (802.11b only: 1, 2, 5.5, 11
    /// Mb/s and the PBCC extensions).
    pub only_dsss_rates: bool,
    /// HT Operation.
    pub ht: Option<HtOperation>,
    /// VHT Operation (from the VHT Operation element, else from the VHT
    /// Operation Information inside HE Operation).
    pub vht: Option<VhtOperation>,
    /// 6 GHz Operation Information of HE Operation.
    pub he_6ghz: Option<He6GhzInfo>,
    /// EHT Operation Information.
    pub eht: Option<EhtOperation>,
    /// RSN element.
    pub rsn: Option<RsnInfo>,
    /// WPA vendor element.
    pub wpa: Option<RsnInfo>,
    /// OWE Transition Mode element present (the open half of an OWE
    /// transition pair).
    pub owe_transition: bool,
    /// 802.11k/v/r hints.
    pub roaming: Roaming,
    /// Element IDs present.
    pub ids: ElementIds,
    /// Elements walked (≤ [`reader::MAX_ELEMENTS`]).
    pub element_count: u16,
    /// The blob ended inside an element.
    pub truncated: bool,
    /// The walk stopped at [`reader::MAX_ELEMENTS`] with bytes left.
    pub capped: bool,
}

/// The channel layout of a BSS (see [`IeSummary::layout`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Layout {
    /// Primary channel (from the OS center frequency).
    pub primary: u16,
    /// Channel width.
    pub width: ChannelWidth,
    /// Whether an element stated the width (or the BSS is plainly
    /// legacy); `false` means "20 MHz assumed".
    pub width_known: bool,
    /// Center channel of the whole channel (contiguous widths) or of the
    /// first 80 MHz segment (80+80), validated by [`chan::segments`].
    pub seg0: Option<u16>,
    /// Center channel of the second 80 MHz segment (80+80 only).
    pub seg1: Option<u16>,
    /// Occupied spectrum ([`chan::ranges`]).
    pub ranges: Vec<FreqRange>,
    /// 2.4 GHz 802.11b-only BSS: drawn with the 22 MHz DSSS mask.
    pub dsss: bool,
}

/// Parses an IE blob. Never panics; see the module docs for the bounds.
pub fn parse(blob: &[u8]) -> IeSummary {
    let mut s = IeSummary::default();
    let mut st = State::default();
    let mut elements = Elements::new(blob);
    for el in elements.by_ref() {
        s.element_count = s.element_count.saturating_add(1);
        bit_set(&mut s.ids.ids, el.id);
        element(&mut s, &mut st, el);
    }
    s.truncated = elements.truncated();
    s.capped = elements.capped();
    s.only_dsss_rates = s.has_rates && !st.ofdm_rate;
    if s.vht.is_none() {
        s.vht = st.he_vht;
    }
    if s.rsn
        .as_ref()
        .is_some_and(|r| r.akms.iter().any(|a| a.is_ft()))
    {
        s.roaming.r = true;
    }
    wps(&mut s, &st.wps);
    s
}

/// Parse state that is not part of the summary.
#[derive(Default)]
struct State {
    /// An OFDM rate was seen.
    ofdm_rate: bool,
    /// VHT Operation Information found inside HE Operation.
    he_vht: Option<VhtOperation>,
    /// Concatenated WPS attribute bytes (≤ [`MAX_WPS_BYTES`]).
    wps: Vec<u8>,
}

/// Handles one element.
fn element(s: &mut IeSummary, st: &mut State, el: Element<'_>) {
    let body = el.body;
    match el.id {
        id::SSID => {
            if s.ssid.is_none() {
                s.ssid = Some(body.get(..MAX_SSID).unwrap_or(body).to_vec());
            }
        }
        id::RATES | id::EXT_RATES => rates(s, st, body),
        id::DS_PARAMS => {
            if s.ds_channel.is_none() {
                s.ds_channel = body.first().copied();
            }
        }
        id::COUNTRY => {
            if s.country.is_none()
                && let Some([a, b]) = Reader::new(body).array::<2>()
                && a.is_ascii_alphanumeric()
                && b.is_ascii_alphanumeric()
            {
                s.country = Some([a, b]);
                s.country_env = body.get(2).copied();
            }
        }
        id::BSS_LOAD => {
            if s.bss_load.is_none() {
                let mut r = Reader::new(body);
                if let (Some(stations), Some(utilization)) = (r.u16_le(), r.u8()) {
                    s.bss_load = Some(BssLoad {
                        stations,
                        utilization,
                    });
                }
            }
        }
        id::HT_CAPS => {
            s.has_ht = true;
            // HT Capability Information (2), A-MPDU Parameters (1), then the
            // Supported MCS Set whose first 4 bytes are MCS 0–31, 8 per
            // spatial stream.
            if let Some(mask) = body.get(3..7) {
                let streams = mask.iter().rposition(|&b| b != 0).map(|i| i + 1);
                add_streams(s, streams);
            }
        }
        id::HT_OP => {
            s.has_ht = true;
            if s.ht.is_none()
                && let (Some(&primary), Some(&info)) = (body.first(), body.get(1))
            {
                s.ht = Some(HtOperation {
                    primary,
                    secondary_offset: info & 0x03,
                    sta_width_any: info & 0x04 != 0,
                });
            }
        }
        id::RSN => {
            if s.rsn.is_none() {
                s.rsn = Some(suites(body, OUI_IEEE));
            }
        }
        id::MOBILITY_DOMAIN => s.roaming.r = true,
        id::RM_ENABLED => s.roaming.k = true,
        id::EXT_CAPS => {
            // Bit 19: BSS Transition (802.11v).
            if body.get(2).is_some_and(|b| b & 0x08 != 0) {
                s.roaming.v = true;
            }
        }
        id::VHT_CAPS => {
            s.has_vht = true;
            // VHT Capabilities Information (4), then the Rx MCS Map.
            let mut r = Reader::new(body);
            if r.skip(4).is_some()
                && let Some(map) = r.u16_le()
            {
                add_streams(s, streams_from_map(map));
            }
        }
        id::VHT_OP => {
            s.has_vht = true;
            if s.vht.is_none()
                && let Some([width, seg0, seg1]) = Reader::new(body).array::<3>()
            {
                s.vht = Some(VhtOperation { width, seg0, seg1 });
            }
        }
        id::VENDOR => vendor(s, st, body),
        id::EXTENSION => {
            if let Some((&ext_id, ext)) = body.split_first() {
                bit_set(&mut s.ids.ext, ext_id);
                extension(s, st, ext_id, ext);
            }
        }
        _ => {}
    }
}

/// The OFDM (802.11a/g) rates in 500 kb/s units: 6, 9, 12, 18, 24, 36, 48
/// and 54 Mb/s. 6 and 9 Mb/s are below 11 Mb/s, so "above 11 Mb/s" is not
/// the test for an OFDM-capable BSS.
const OFDM_RATES: [u8; 8] = [12, 18, 24, 36, 48, 72, 96, 108];

/// Supported Rates / Extended Supported Rates: 500 kb/s units in the low 7
/// bits; values above 108 (54 Mb/s) are BSS membership selectors.
fn rates(s: &mut IeSummary, st: &mut State, body: &[u8]) {
    for &b in body {
        let rate = b & 0x7F;
        if (1..=108).contains(&rate) {
            s.has_rates = true;
            if OFDM_RATES.contains(&rate) {
                st.ofdm_rate = true;
            }
        }
    }
}

/// Raises `max_streams` to `streams`.
fn add_streams(s: &mut IeSummary, streams: Option<usize>) {
    if let Some(n) = streams.and_then(|n| u8::try_from(n).ok()) {
        s.max_streams = Some(s.max_streams.map_or(n, |m| m.max(n)));
    }
}

/// Spatial streams of a VHT/HE MCS map: the highest NSS whose 2-bit field
/// is not 3 ("not supported").
fn streams_from_map(map: u16) -> Option<usize> {
    (1..=8usize)
        .rev()
        .find(|&n| (map >> (2 * (n - 1))) & 0x3 != 0x3)
}

/// Reads one 4-byte suite.
fn suite(r: &mut Reader<'_>) -> Option<[u8; 4]> {
    r.array::<4>()
}

/// Parses the suite lists shared by RSN (after the element header) and WPA
/// (after OUI and type): version, group cipher, pairwise count + list, AKM
/// count + list, capabilities. Absent trailing fields take the defaults of
/// 802.11 (CCMP / 802.1X for RSN, TKIP / 802.1X for WPA); a list cut short
/// keeps what was read and sets `malformed`.
fn suites(body: &[u8], oui: [u8; 3]) -> RsnInfo {
    let default_cipher = if oui == OUI_MS {
        Cipher::Tkip
    } else {
        Cipher::Ccmp128
    };
    let mut info = RsnInfo::default();
    let mut r = Reader::new(body);
    if r.u16_le().is_none() {
        info.malformed = true;
        return info;
    }
    if r.is_empty() {
        info.group = Some(default_cipher);
        info.pairwise.push(default_cipher);
        info.akms.push(Akm::Ieee8021x);
        return info;
    }
    let Some(group) = suite(&mut r) else {
        info.malformed = true;
        return info;
    };
    info.group = Some(Cipher::from_suite(group, oui));
    if r.is_empty() {
        info.pairwise.push(default_cipher);
        info.akms.push(Akm::Ieee8021x);
        return info;
    }
    let Some(n) = r.u16_le() else {
        info.malformed = true;
        return info;
    };
    for _ in 0..n {
        let Some(sel) = suite(&mut r) else {
            info.malformed = true;
            return info;
        };
        if info.pairwise.len() < MAX_SUITES {
            info.pairwise.push(Cipher::from_suite(sel, oui));
        }
    }
    if r.is_empty() {
        info.akms.push(Akm::Ieee8021x);
        return info;
    }
    let Some(n) = r.u16_le() else {
        info.malformed = true;
        return info;
    };
    for _ in 0..n {
        let Some(sel) = suite(&mut r) else {
            info.malformed = true;
            return info;
        };
        if info.akms.len() < MAX_SUITES {
            info.akms.push(Akm::from_suite(sel, oui));
        }
    }
    // RSN Capabilities; PMKID list and group management cipher follow and
    // are not needed. WPA has no capabilities field in practice, but read
    // it the same way if present.
    info.capabilities = r.u16_le();
    info
}

/// Vendor Specific element: WPA, WPS (fragments collected), OWE
/// Transition Mode.
fn vendor(s: &mut IeSummary, st: &mut State, body: &[u8]) {
    let mut r = Reader::new(body);
    let Some([a, b, c, kind]) = r.array::<4>() else {
        return;
    };
    let rest = r.rest();
    match ([a, b, c], kind) {
        (OUI_MS, VENDOR_WPA) => {
            if s.wpa.is_none() {
                s.wpa = Some(suites(rest, OUI_MS));
            }
        }
        (OUI_MS, VENDOR_WPS) => {
            let room = MAX_WPS_BYTES.saturating_sub(st.wps.len());
            st.wps.extend_from_slice(rest.get(..room).unwrap_or(rest));
        }
        (OUI_WFA, VENDOR_OWE_TRANSITION) => s.owe_transition = true,
        _ => {}
    }
}

/// WPS attributes (big-endian type and length): Device Name,
/// Manufacturer, Model Name; first occurrence of each wins.
fn wps(s: &mut IeSummary, data: &[u8]) {
    let mut r = Reader::new(data);
    while let (Some(kind), Some(len)) = (r.u16_be(), r.u16_be()) {
        let Some(value) = r.bytes(usize::from(len)) else {
            break;
        };
        let slot = match kind {
            WPS_DEVICE_NAME => &mut s.wps_name,
            WPS_MANUFACTURER => &mut s.wps_manufacturer,
            WPS_MODEL_NAME => &mut s.wps_model,
            _ => continue,
        };
        if slot.is_none() {
            *slot = clean_text(value);
        }
    }
}

/// Radio bytes → display text: lossy UTF-8, then
/// [`text::sanitize_opt`] with [`MAX_TEXT_CHARS`]. The input is cut to a
/// bound first so the work stays small whatever the attribute length.
fn clean_text(raw: &[u8]) -> Option<String> {
    let raw = raw.get(..MAX_TEXT_CHARS * 4).unwrap_or(raw);
    text::sanitize_opt(&String::from_utf8_lossy(raw), MAX_TEXT_CHARS)
}

/// Element ID Extension: HE Capabilities, HE Operation, EHT Operation,
/// EHT Capabilities. `body` is after the extension ID byte.
fn extension(s: &mut IeSummary, st: &mut State, ext_id: u8, body: &[u8]) {
    match ext_id {
        id::EXT_HE_CAPS => {
            s.has_he = true;
            // HE MAC Capabilities (6), HE PHY Capabilities (11), then the
            // Rx HE-MCS Map for ≤ 80 MHz.
            let mut r = Reader::new(body);
            if r.skip(17).is_some()
                && let Some(map) = r.u16_le()
            {
                add_streams(s, streams_from_map(map));
            }
        }
        id::EXT_HE_OP => {
            s.has_he = true;
            he_operation(s, st, body);
        }
        id::EXT_EHT_OP => {
            s.has_eht = true;
            if s.eht.is_none() {
                s.eht = eht_operation(body);
            }
        }
        id::EXT_EHT_CAPS => s.has_eht = true,
        _ => {}
    }
}

/// HE Operation Parameters: VHT Operation Information Present.
const HE_OP_VHT_INFO: u32 = 1 << 14;
/// HE Operation Parameters: Co-Hosted BSS.
const HE_OP_CO_HOSTED: u32 = 1 << 15;
/// HE Operation Parameters: 6 GHz Operation Information Present.
const HE_OP_6GHZ_INFO: u32 = 1 << 17;

/// HE Operation: Parameters (3), BSS Color Information (1), Basic HE-MCS
/// and NSS Set (2), then the optional VHT Operation Information (3),
/// Max Co-Hosted BSSID Indicator (1) and 6 GHz Operation Information (5)
/// as flagged in the parameters.
fn he_operation(s: &mut IeSummary, st: &mut State, body: &[u8]) {
    let mut r = Reader::new(body);
    let Some(params) = r.u24_le() else {
        return;
    };
    if r.skip(3).is_none() {
        return;
    }
    if params & HE_OP_VHT_INFO != 0 {
        let Some([width, seg0, seg1]) = r.array::<3>() else {
            return;
        };
        if st.he_vht.is_none() {
            st.he_vht = Some(VhtOperation { width, seg0, seg1 });
        }
    }
    if params & HE_OP_CO_HOSTED != 0 && r.skip(1).is_none() {
        return;
    }
    if params & HE_OP_6GHZ_INFO != 0
        && s.he_6ghz.is_none()
        && let Some([primary, control, ccfs0, ccfs1]) = r.array::<4>()
    {
        s.he_6ghz = Some(He6GhzInfo {
            primary,
            width: control & 0x03,
            ccfs0,
            ccfs1,
        });
    }
}

/// EHT Operation: Parameters (1), Basic EHT-MCS and NSS Set (4), then the
/// EHT Operation Information (Control, CCFS0, CCFS1, optional disabled
/// subchannel bitmap) when Parameters bit 0 is set.
fn eht_operation(body: &[u8]) -> Option<EhtOperation> {
    let mut r = Reader::new(body);
    let params = r.u8()?;
    if params & 0x01 == 0 {
        return None;
    }
    r.skip(4)?;
    let [control, ccfs0, ccfs1] = r.array::<3>()?;
    Some(EhtOperation {
        width: control & 0x07,
        ccfs0,
        ccfs1,
    })
}

/// 40 MHz from HT Operation: the center channel when the STA width bit and
/// a secondary offset (1 above, 3 below) are set.
fn ht_center(ht: HtOperation, primary: u16) -> Option<u16> {
    if !ht.sta_width_any {
        return None;
    }
    match ht.secondary_offset {
        1 => primary.checked_add(2),
        3 => primary.checked_sub(2),
        _ => None,
    }
}

/// Width and segments from a VHT-style width code with the 160/80+80
/// segment rule: code 1 with CCFS1 set means 160 MHz centered on CCFS1
/// when |CCFS1 − CCFS0| = 8, or 80+80 when it is > 16; codes 2 and 3 are
/// the deprecated 160 and 80+80 signaling.
fn vht_width(v: VhtOperation) -> Option<(ChannelWidth, u16, Option<u16>)> {
    let (s0, s1) = (u16::from(v.seg0), u16::from(v.seg1));
    match v.width {
        1 => Some(wide(ChannelWidth::W80, s0, s1)),
        2 => Some((ChannelWidth::W160, s0, None)),
        3 => Some((ChannelWidth::W80p80, s0, Some(s1))),
        _ => None,
    }
}

/// Applies the CCFS1 rule to an 80 MHz (VHT) or 160 MHz (HE 6 GHz)
/// signaling: CCFS1 at distance 8 → 160 MHz around CCFS1; distance > 16 →
/// 80+80; otherwise `base` around CCFS0.
fn wide(base: ChannelWidth, s0: u16, s1: u16) -> (ChannelWidth, u16, Option<u16>) {
    if s1 != 0 {
        let d = s0.abs_diff(s1);
        if d == 8 {
            return (ChannelWidth::W160, s1, None);
        }
        if d > 16 {
            return (ChannelWidth::W80p80, s0, Some(s1));
        }
    }
    (base, s0, None)
}

/// Width and segment from HE 6 GHz Operation Information.
fn he6_width(h: He6GhzInfo) -> (ChannelWidth, u16, Option<u16>) {
    let (s0, s1) = (u16::from(h.ccfs0), u16::from(h.ccfs1));
    match h.width {
        0 => (ChannelWidth::W20, s0, None),
        1 => (ChannelWidth::W40, s0, None),
        2 => (ChannelWidth::W80, s0, None),
        _ => wide(ChannelWidth::W160, s0, s1),
    }
}

/// Width and center from EHT Operation Information: for 160 and 320 MHz
/// the whole channel is centered on CCFS1 (CCFS0 is the 80/160 MHz
/// subchannel with the primary); a zero CCFS1 falls back to CCFS0.
fn eht_width(e: EhtOperation) -> Option<(ChannelWidth, u16)> {
    let (s0, s1) = (u16::from(e.ccfs0), u16::from(e.ccfs1));
    let outer = if s1 != 0 { s1 } else { s0 };
    match e.width {
        0 => Some((ChannelWidth::W20, s0)),
        1 => Some((ChannelWidth::W40, s0)),
        2 => Some((ChannelWidth::W80, s0)),
        3 => Some((ChannelWidth::W160, outer)),
        4 => Some((ChannelWidth::W320, outer)),
        _ => None,
    }
}

impl IeSummary {
    /// The channel layout in `band` around `primary` (the channel of the
    /// OS-reported center frequency). Elements refine the width:
    ///
    /// * 2.4 GHz: HT Operation secondary offset + STA width → 40 MHz,
    ///   else 20 (22 MHz DSSS mask for 802.11b-only BSSs without HT);
    /// * 5 GHz: HT as above, then VHT Operation (or the VHT information in
    ///   HE Operation): width 0 keeps HT, 1 → 80 / 160 / 80+80 by the
    ///   segment rule, 2 → 160, 3 → 80+80;
    /// * 6 GHz: HE 6 GHz Operation Information (20/40/80/160 or 80+80);
    /// * 5 and 6 GHz: EHT Operation overrides when it is wider (160/320;
    ///   320 is ignored in 5 GHz).
    ///
    /// With no element stating a width the result is 20 MHz with
    /// `width_known = false`; a BSS with rates and no HT/VHT/HE/EHT at all
    /// (2.4 / 5 GHz legacy) is a known 20 MHz. Segment centers are
    /// validated by [`chan::segments`].
    pub fn layout(&self, band: Band, primary: u16) -> Layout {
        let mut width = ChannelWidth::W20;
        let mut seg0: Option<u16> = None;
        let mut seg1: Option<u16> = None;
        let mut known = false;
        if band != Band::G6
            && let Some(ht) = self.ht
        {
            known = true;
            if let Some(center) = ht_center(ht, primary) {
                width = ChannelWidth::W40;
                seg0 = Some(center);
            }
        }
        if band == Band::G5
            && let Some((w, s0, s1)) = self.vht.and_then(vht_width)
        {
            (width, seg0, seg1, known) = (w, Some(s0), s1, true);
        }
        if band == Band::G6
            && let Some(h) = self.he_6ghz
        {
            let (w, s0, s1) = he6_width(h);
            (width, seg0, seg1, known) = (w, Some(s0), s1, true);
        }
        if band != Band::G2_4
            && let Some((w, s0)) = self.eht.and_then(eht_width)
            && !(band == Band::G5 && w == ChannelWidth::W320)
            && (!known || w.mhz() > width.mhz())
        {
            (width, seg0, seg1, known) = (w, Some(s0), None, true);
        }
        if !known
            && band != Band::G6
            && self.has_rates
            && !(self.has_ht || self.has_vht || self.has_he || self.has_eht)
        {
            known = true;
        }
        let dsss = band == Band::G2_4
            && width == ChannelWidth::W20
            && self.only_dsss_rates
            && !self.has_ht;
        let (seg0, seg1) = chan::segments(band, primary, width, seg0, seg1);
        let ranges = chan::ranges(band, primary, width, seg0, seg1, dsss);
        Layout {
            primary,
            width,
            width_known: known,
            seg0,
            seg1,
            ranges,
            dsss,
        }
    }

    /// The security of the BSS given the Privacy bit of its capability
    /// field:
    ///
    /// * RSN: the strongest family among its AKMs — WPA3-Enterprise (Suite
    ///   B, 802.1X-SHA384, or 802.1X-SHA256 with PMF required),
    ///   WPA3-Personal (SAE, SAE-EXT-KEY, FT variants), WPA2-Enterprise
    ///   (802.1X, FT, SHA-256, FILS), WPA2-Personal (PSK variants), OWE;
    ///   `Unknown` when no AKM is understood. `transition` when PSK and
    ///   SAE are both offered, or WPA and RSN are both present; PMF from
    ///   the RSN capabilities.
    /// * WPA vendor element only: `Wpa`.
    /// * Neither: `Wep` with the Privacy bit, else `Open` (also for the
    ///   open half of an OWE transition pair).
    pub fn security(&self, privacy_bit: bool) -> Security {
        if let Some(rsn) = &self.rsn {
            let pmf = rsn.pmf();
            let has = |f: fn(Akm) -> bool| rsn.akms.iter().any(|&a| f(a));
            let sae = has(Akm::is_sae);
            let psk = has(Akm::is_psk);
            let ent3 = has(|a| {
                matches!(
                    a,
                    Akm::SuiteB | Akm::SuiteB192 | Akm::Ieee8021xSha384 | Akm::FtIeee8021xSha384
                )
            }) || (pmf == Pmf::Required && has(|a| a == Akm::Ieee8021xSha256));
            let ent2 = has(|a| {
                matches!(
                    a,
                    Akm::Ieee8021x | Akm::FtIeee8021x | Akm::Ieee8021xSha256 | Akm::Fils
                )
            });
            let owe = has(|a| a == Akm::Owe);
            let auth = if ent3 {
                Auth::Wpa3Enterprise
            } else if sae {
                Auth::Wpa3Personal
            } else if ent2 {
                Auth::Wpa2Enterprise
            } else if psk {
                Auth::Wpa2Personal
            } else if owe {
                Auth::Owe
            } else {
                Auth::Unknown
            };
            return Security {
                auth,
                transition: (sae && psk) || self.wpa.is_some(),
                pmf,
            };
        }
        let auth = if self.wpa.is_some() {
            Auth::Wpa
        } else if privacy_bit {
            Auth::Wep
        } else {
            Auth::Open
        };
        Security {
            auth,
            transition: false,
            pmf: Pmf::None,
        }
    }

    /// The Wi-Fi generation: EHT → Wi-Fi 7; HE → Wi-Fi 6E in 6 GHz, else
    /// Wi-Fi 6; VHT → Wi-Fi 5; HT → Wi-Fi 4; else Legacy. A 6 GHz BSS is
    /// at least Wi-Fi 6E even when the driver passed no HE element.
    pub fn generation(&self, band: Band) -> WifiGen {
        if self.has_eht {
            WifiGen::Wifi7
        } else if self.has_he || band == Band::G6 {
            if band == Band::G6 {
                WifiGen::Wifi6E
            } else {
                WifiGen::Wifi6
            }
        } else if self.has_vht {
            WifiGen::Wifi5
        } else if self.has_ht {
            WifiGen::Wifi4
        } else {
            WifiGen::Legacy
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_map() {
        assert_eq!(streams_from_map(0xFFFF), None);
        assert_eq!(streams_from_map(0xFFFE), Some(1));
        assert_eq!(streams_from_map(0xFFFA), Some(2));
        assert_eq!(streams_from_map(0x0000), Some(8));
    }

    #[test]
    fn element_ids_bitmap() {
        let mut ids = ElementIds::default();
        bit_set(&mut ids.ids, 0);
        bit_set(&mut ids.ids, 255);
        bit_set(&mut ids.ext, 106);
        assert!(ids.has(0) && ids.has(255) && !ids.has(1));
        assert_eq!(ids.ids().collect::<Vec<_>>(), vec![0, 255]);
        assert_eq!(ids.ext_ids().collect::<Vec<_>>(), vec![106]);
    }

    #[test]
    fn wide_rule() {
        assert_eq!(
            wide(ChannelWidth::W80, 42, 50),
            (ChannelWidth::W160, 50, None)
        );
        assert_eq!(
            wide(ChannelWidth::W80, 42, 155),
            (ChannelWidth::W80p80, 42, Some(155))
        );
        assert_eq!(
            wide(ChannelWidth::W80, 42, 0),
            (ChannelWidth::W80, 42, None)
        );
    }
}
