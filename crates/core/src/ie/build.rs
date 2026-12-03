//! Synthetic Information Element blobs for tests, fuzz seeds and the demo
//! airspace. Every method appends one or more standards-conformant
//! elements (802.11-2020, 802.11ax, 802.11be; WPA/WPS vendor layouts); HE
//! and EHT elements use the minimal valid layouts (no optional 160/320 MHz
//! MCS maps, no PPE thresholds).
//!
//! ```
//! use airring_core::ie::{self, build::Builder};
//! use airring_core::types::{Auth, Pmf};
//!
//! let blob = Builder::new()
//!     .ssid(b"Example")
//!     .rates(true)
//!     .ht(36, 1, 2)
//!     .vht(1, 42, 0, 2)
//!     .rsn(Auth::Wpa2Personal, false, Pmf::Capable)
//!     .finish();
//! let s = ie::parse(&blob);
//! assert_eq!(s.ssid.as_deref(), Some(&b"Example"[..]));
//! assert_eq!(s.max_streams, Some(2));
//! ```

use super::{OUI_IEEE, OUI_MS, OUI_WFA, VENDOR_OWE_TRANSITION, VENDOR_WPA, VENDOR_WPS, id};
use crate::types::{Auth, Pmf};

/// Largest element body.
const MAX_BODY: usize = 255;
/// Longest WPS string the builder writes, bytes.
const MAX_WPS_STRING: usize = 1024;

/// Appends elements to a blob; see the module docs.
#[derive(Clone, Debug, Default)]
pub struct Builder {
    out: Vec<u8>,
}

/// An IEEE 802.11 suite selector (`00-0F-AC:kind`).
fn ieee(kind: u8) -> [u8; 4] {
    let [a, b, c] = OUI_IEEE;
    [a, b, c, kind]
}

/// A WPA suite selector (`00-50-F2:kind`).
fn ms(kind: u8) -> [u8; 4] {
    let [a, b, c] = OUI_MS;
    [a, b, c, kind]
}

/// A VHT/HE MCS map advertising MCS 0–9 (VHT) / 0–11 (HE) on `streams`
/// spatial streams (1–8) and "not supported" on the rest.
fn mcs_map(streams: u8) -> u16 {
    (0..8u16).fold(0, |map, n| {
        let field = if n < u16::from(streams) { 0b10 } else { 0b11 };
        map | (field << (2 * n))
    })
}

/// Appends one suite list (count + selectors).
fn push_suites(body: &mut Vec<u8>, suites: &[[u8; 4]]) {
    let n = u16::try_from(suites.len()).unwrap_or(u16::MAX);
    body.extend_from_slice(&n.to_le_bytes());
    for s in suites {
        body.extend_from_slice(s);
    }
}

/// Appends one WPS attribute (big-endian type and length), the value cut
/// to [`MAX_WPS_STRING`] bytes.
fn push_wps_attr(body: &mut Vec<u8>, kind: u16, value: &[u8]) {
    let value = value.get(..MAX_WPS_STRING).unwrap_or(value);
    let len = u16::try_from(value.len()).unwrap_or(u16::MAX);
    body.extend_from_slice(&kind.to_be_bytes());
    body.extend_from_slice(&len.to_be_bytes());
    body.extend_from_slice(value);
}

impl Builder {
    /// An empty blob.
    pub fn new() -> Self {
        Builder { out: Vec::new() }
    }

    /// Appends element `id` with `body` (cut to 255 bytes).
    fn element(mut self, id: u8, body: &[u8]) -> Self {
        let body = body.get(..MAX_BODY).unwrap_or(body);
        self.out.push(id);
        self.out.push(u8::try_from(body.len()).unwrap_or(u8::MAX));
        self.out.extend_from_slice(body);
        self
    }

    /// Any element, verbatim (body cut to 255 bytes).
    pub fn raw(self, id: u8, body: &[u8]) -> Self {
        self.element(id, body)
    }

    /// An Element ID Extension element (ID 255) with extension ID `ext_id`
    /// and `body` (cut so the element stays ≤ 255 bytes).
    pub fn ext_raw(self, ext_id: u8, body: &[u8]) -> Self {
        let mut b = Vec::with_capacity(body.len().saturating_add(1));
        b.push(ext_id);
        b.extend_from_slice(body);
        self.element(id::EXTENSION, &b)
    }

    /// A Vendor Specific element: OUI, vendor type, body.
    pub fn vendor(self, oui: [u8; 3], kind: u8, body: &[u8]) -> Self {
        let mut b = Vec::with_capacity(body.len().saturating_add(4));
        b.extend_from_slice(&oui);
        b.push(kind);
        b.extend_from_slice(body);
        self.element(id::VENDOR, &b)
    }

    /// SSID element (any bytes; the 802.11 limit of 32 is not enforced so
    /// tests can check the parser's cap).
    pub fn ssid(self, ssid: &[u8]) -> Self {
        self.element(id::SSID, ssid)
    }

    /// DS Parameter Set with the current channel.
    pub fn ds(self, ch: u8) -> Self {
        self.element(id::DS_PARAMS, &[ch])
    }

    /// Supported Rates: 1, 2, 5.5, 11 Mb/s (basic); with `ofdm` also
    /// 6–24 Mb/s and an Extended Supported Rates element with 36–54 Mb/s.
    pub fn rates(self, ofdm: bool) -> Self {
        if ofdm {
            self.element(id::RATES, &[0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24])
                .element(id::EXT_RATES, &[0x30, 0x48, 0x60, 0x6C])
        } else {
            self.element(id::RATES, &[0x82, 0x84, 0x8B, 0x96])
        }
    }

    /// HT Capabilities (26 bytes, MCS 0–7 per stream for `streams` 1–4)
    /// and HT Operation (22 bytes) with `primary` and the secondary channel
    /// `secondary_offset`: > 0 above, < 0 below, 0 none (20 MHz). A
    /// non-zero offset also sets the STA Channel Width bit.
    pub fn ht(self, primary: u8, secondary_offset: i8, streams: u8) -> Self {
        let forty = secondary_offset != 0;
        // HT Capability Information: LDPC (bit 0), 20/40 (bit 1), SGI 20
        // (bit 5), SGI 40 (bit 6) when 40 MHz.
        let cap: u16 = 0x0021 | if forty { 0x0042 } else { 0 };
        let mut caps = Vec::with_capacity(26);
        caps.extend_from_slice(&cap.to_le_bytes());
        caps.push(0x17); // A-MPDU parameters
        let mut mcs = [0u8; 16];
        for b in mcs.iter_mut().take(usize::from(streams.min(4))) {
            *b = 0xFF;
        }
        if let Some(b) = mcs.get_mut(12) {
            *b = 0x01; // Tx MCS Set Defined
        }
        caps.extend_from_slice(&mcs);
        caps.extend_from_slice(&[0; 7]); // HT ext caps, TxBF, ASEL
        let offset = match secondary_offset {
            o if o > 0 => 1,
            o if o < 0 => 3,
            _ => 0,
        };
        let mut op = [0u8; 22];
        if let Some(b) = op.get_mut(0) {
            *b = primary;
        }
        if let Some(b) = op.get_mut(1) {
            *b = offset | if forty { 0x04 } else { 0 };
        }
        self.element(id::HT_CAPS, &caps).element(id::HT_OP, &op)
    }

    /// VHT Capabilities (12 bytes, MCS 0–9 on `streams` streams) and VHT
    /// Operation (5 bytes): channel width code (0 = 20/40, 1 =
    /// 80/160/80+80, 2 = 160, 3 = 80+80), segment centers `seg0`, `seg1`.
    pub fn vht(self, width_code: u8, seg0: u8, seg1: u8, streams: u8) -> Self {
        // Supported Channel Width Set (bits 2-3): 1 = 160, 2 = 160 and
        // 80+80; max MPDU 11454 (bits 0-1 = 2), SGI 80 (bit 5).
        let wide: u32 = match (width_code, seg1) {
            (2, _) => 1,
            (3, _) => 2,
            (1, s) if s != 0 => 2,
            _ => 0,
        };
        let cap: u32 = 0x22 | (wide << 2);
        let map = mcs_map(streams).to_le_bytes();
        let mut caps = Vec::with_capacity(12);
        caps.extend_from_slice(&cap.to_le_bytes());
        caps.extend_from_slice(&map); // Rx MCS map
        caps.extend_from_slice(&[0, 0]); // Rx highest rate
        caps.extend_from_slice(&map); // Tx MCS map
        caps.extend_from_slice(&[0, 0]); // Tx highest rate
        let op = [width_code, seg0, seg1, 0xFC, 0xFF];
        self.element(id::VHT_CAPS, &caps).element(id::VHT_OP, &op)
    }

    /// HE Capabilities and HE Operation with two spatial streams; see
    /// [`Builder::he_streams`].
    pub fn he(self, six_ghz: Option<(u8, u8, u8, u8)>) -> Self {
        self.he_streams(six_ghz, 2)
    }

    /// HE Capabilities (MAC 6, PHY 11, ≤ 80 MHz Rx/Tx HE-MCS maps with
    /// `streams` streams) and HE Operation (Parameters, BSS Color, Basic
    /// HE-MCS set, then the 6 GHz Operation Information when `six_ghz` is
    /// `Some((primary, width code 0..3, ccfs0, ccfs1))`).
    pub fn he_streams(self, six_ghz: Option<(u8, u8, u8, u8)>, streams: u8) -> Self {
        let mut caps = Vec::with_capacity(21);
        caps.extend_from_slice(&[0x01, 0, 0, 0, 0, 0]); // HE MAC capabilities
        let mut phy = [0u8; 11];
        if let Some(b) = phy.get_mut(0) {
            // Channel Width Set: 40 MHz in 2.4 GHz (B1), 40/80 MHz in
            // 5/6 GHz (B2). No 160 MHz bit, so no 160 MHz MCS map follows.
            *b = 0x06;
        }
        caps.extend_from_slice(&phy);
        let map = mcs_map(streams).to_le_bytes();
        caps.extend_from_slice(&map);
        caps.extend_from_slice(&map);
        // HE Operation Parameters: TXOP Duration RTS Threshold = 1023
        // (disabled), 6 GHz Operation Information Present (bit 17).
        let params: u32 = 0x3FF0 | if six_ghz.is_some() { 1 << 17 } else { 0 };
        let mut op = Vec::with_capacity(11);
        op.extend_from_slice(params.to_le_bytes().get(..3).unwrap_or(&[]));
        op.push(0x01); // BSS Color 1
        op.extend_from_slice(&[0xFC, 0xFF]); // Basic HE-MCS: 1 SS MCS 0-7
        if let Some((primary, width, ccfs0, ccfs1)) = six_ghz {
            // Primary, Control (width in bits 0-1), CCFS0, CCFS1, Minimum
            // Rate (Mb/s).
            op.extend_from_slice(&[primary, width & 0x03, ccfs0, ccfs1, 6]);
        }
        self.ext_raw(super::id::EXT_HE_CAPS, &caps)
            .ext_raw(super::id::EXT_HE_OP, &op)
    }

    /// EHT Capabilities (MAC 2, PHY 9, ≤ 80 MHz EHT-MCS map) and EHT
    /// Operation with the EHT Operation Information: width code (0 = 20,
    /// 1 = 40, 2 = 80, 3 = 160, 4 = 320), CCFS0, CCFS1.
    pub fn eht(self, width_code: u8, ccfs0: u8, ccfs1: u8) -> Self {
        let mut caps = Vec::with_capacity(14);
        caps.extend_from_slice(&[0, 0]); // EHT MAC capabilities
        caps.extend_from_slice(&[0; 9]); // EHT PHY capabilities
        caps.extend_from_slice(&[0x22, 0x22, 0x22]); // ≤ 80 MHz: 2 SS MCS 0-13
        // Parameters: EHT Operation Information Present; Basic EHT-MCS and
        // NSS set; Control, CCFS0, CCFS1.
        let op = [
            0x01,
            0x11,
            0x11,
            0x11,
            0x11,
            width_code & 0x07,
            ccfs0,
            ccfs1,
        ];
        self.ext_raw(super::id::EXT_EHT_CAPS, &caps)
            .ext_raw(super::id::EXT_EHT_OP, &op)
    }

    /// Security elements for `auth`:
    ///
    /// * `Open`, `Wep`: nothing (WEP is the Privacy bit, outside the blob);
    /// * `Owe`: RSN with AKM 18;
    /// * `Wpa`: the WPA vendor element ([`Builder::wpa`]); with
    ///   `transition` also RSN PSK (WPA/WPA2 mixed);
    /// * `Wpa2Personal`: PSK (2); `Wpa3Personal`: SAE (8); with
    ///   `transition` either becomes PSK + SAE;
    /// * `Wpa2Enterprise`: 802.1X (1), with `transition` plus 802.1X-SHA256
    ///   (5);
    /// * `Wpa3Enterprise`: 802.1X-SHA256 (5) when `pmf` is `Required`,
    ///   else Suite B 192 (12) with GCMP-256; with `transition` 1 + 5;
    /// * `Unknown`: RSN with a vendor AKM nobody knows.
    ///
    /// RSN carries CCMP-128 group and pairwise ciphers, the PMF bits in
    /// RSN Capabilities and, with PMF, an empty PMKID list and the
    /// BIP-CMAC-128 group management cipher.
    pub fn rsn(self, auth: Auth, transition: bool, pmf: Pmf) -> Self {
        let akms: Vec<[u8; 4]> = match (auth, transition) {
            (Auth::Open | Auth::Wep, _) => return self,
            (Auth::Wpa, false) => return self.wpa(),
            (Auth::Wpa, true) => return self.wpa().rsn(Auth::Wpa2Personal, false, pmf),
            (Auth::Owe, _) => vec![ieee(18)],
            (Auth::Wpa2Personal | Auth::Wpa3Personal, true) => vec![ieee(2), ieee(8)],
            (Auth::Wpa2Personal, false) => vec![ieee(2)],
            (Auth::Wpa3Personal, false) => vec![ieee(8)],
            (Auth::Wpa2Enterprise | Auth::Wpa3Enterprise, true) => vec![ieee(1), ieee(5)],
            (Auth::Wpa2Enterprise, false) => vec![ieee(1)],
            (Auth::Wpa3Enterprise, false) if pmf == Pmf::Required => vec![ieee(5)],
            (Auth::Wpa3Enterprise, false) => vec![ieee(12)],
            (Auth::Unknown, _) => vec![[0x00, 0x11, 0x22, 0x07]],
        };
        let cipher = if akms.contains(&ieee(12)) {
            ieee(9)
        } else {
            ieee(4)
        };
        let caps: u16 = match pmf {
            Pmf::None => 0,
            Pmf::Capable => 0x0080,
            Pmf::Required => 0x00C0,
        };
        let mut body = Vec::with_capacity(32);
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&cipher);
        push_suites(&mut body, &[cipher]);
        push_suites(&mut body, &akms);
        body.extend_from_slice(&caps.to_le_bytes());
        if pmf != Pmf::None {
            body.extend_from_slice(&0u16.to_le_bytes()); // PMKID count
            body.extend_from_slice(&ieee(6)); // BIP-CMAC-128
        }
        self.element(id::RSN, &body)
    }

    /// The WPA vendor element: version 1, TKIP group and pairwise, PSK.
    pub fn wpa(self) -> Self {
        let mut body = Vec::with_capacity(18);
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&ms(2));
        push_suites(&mut body, &[ms(2)]);
        push_suites(&mut body, &[ms(2)]);
        self.vendor(OUI_MS, VENDOR_WPA, &body)
    }

    /// Country element: the code, environment "any" (space) and one
    /// subband triplet (channels 1–13, 20 dBm).
    pub fn country(self, code: [u8; 2]) -> Self {
        let [a, b] = code;
        self.element(id::COUNTRY, &[a, b, b' ', 1, 13, 20])
    }

    /// BSS Load: station count, channel utilization (/255), available
    /// admission capacity 0.
    pub fn bss_load(self, stations: u16, utilization: u8) -> Self {
        let [lo, hi] = stations.to_le_bytes();
        self.element(id::BSS_LOAD, &[lo, hi, utilization, 0, 0])
    }

    /// The WPS vendor element: Version, WPS State, Manufacturer, Model
    /// Name ("AR-1"), Device Name. Longer data is fragmented over several
    /// consecutive WPS elements, as the WSC specification does.
    pub fn wps(mut self, name: &str, manufacturer: &str) -> Self {
        let mut data = Vec::new();
        push_wps_attr(&mut data, 0x104A, &[0x10]);
        push_wps_attr(&mut data, 0x1044, &[0x02]);
        push_wps_attr(&mut data, super::WPS_MANUFACTURER, manufacturer.as_bytes());
        push_wps_attr(&mut data, super::WPS_MODEL_NAME, b"AR-1");
        push_wps_attr(&mut data, super::WPS_DEVICE_NAME, name.as_bytes());
        for chunk in data.chunks(MAX_BODY - 4) {
            self = self.vendor(OUI_MS, VENDOR_WPS, chunk);
        }
        self
    }

    /// The OWE Transition Mode vendor element (zero BSSID, SSID "owe")
    /// that the open half of an OWE transition pair carries.
    pub fn owe_transition(self) -> Self {
        let mut body = vec![0u8; 6];
        body.push(3);
        body.extend_from_slice(b"owe");
        self.vendor(OUI_WFA, VENDOR_OWE_TRANSITION, &body)
    }

    /// Roaming elements: RM Enabled Capabilities (802.11k), Extended
    /// Capabilities with BSS Transition (802.11v), Mobility Domain
    /// (802.11r).
    pub fn roaming(mut self, k: bool, v: bool, r: bool) -> Self {
        if k {
            self = self.element(id::RM_ENABLED, &[0x02, 0, 0, 0, 0]);
        }
        if v {
            self = self.element(id::EXT_CAPS, &[0, 0, 0x08, 0, 0, 0, 0, 0x40]);
        }
        if r {
            self = self.element(id::MOBILITY_DOMAIN, &[0x34, 0x12, 0x01]);
        }
        self
    }

    /// The blob.
    pub fn finish(self) -> Vec<u8> {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcs_maps() {
        assert_eq!(mcs_map(1), 0xFFFE);
        assert_eq!(mcs_map(2), 0xFFFA);
        assert_eq!(mcs_map(8), 0xAAAA);
        assert_eq!(mcs_map(0), 0xFFFF);
    }

    #[test]
    fn element_body_is_capped() {
        let blob = Builder::new().raw(221, &[7; 300]).finish();
        assert_eq!(blob.len(), 257);
        assert_eq!(blob.get(1), Some(&255));
    }
}
