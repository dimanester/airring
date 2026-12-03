//! Small value types shared by several modules (`chan`, `ie`, `bss`,
//! `advice`, `export`): bands, channel widths, frequency ranges, security
//! and Wi-Fi generations. They carry no logic beyond display helpers, so
//! every module can depend on them without depending on each other.

use serde::{Deserialize, Serialize};

/// A Wi-Fi band.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Band {
    /// 2.4 GHz (2400–2500 MHz).
    G2_4,
    /// 5 GHz (5150–5895 MHz).
    G5,
    /// 6 GHz (5925–7125 MHz).
    G6,
}

impl Band {
    /// Every band, low to high.
    pub const ALL: [Band; 3] = [Band::G2_4, Band::G5, Band::G6];

    /// Short label: "2.4 GHz", "5 GHz", "6 GHz".
    pub fn label(self) -> &'static str {
        match self {
            Band::G2_4 => "2.4 GHz",
            Band::G5 => "5 GHz",
            Band::G6 => "6 GHz",
        }
    }
}

/// Channel width of a BSS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ChannelWidth {
    /// 20 MHz (22 MHz DSSS in 2.4 GHz legacy mode).
    W20,
    /// 40 MHz.
    W40,
    /// 80 MHz.
    W80,
    /// 160 MHz (contiguous).
    W160,
    /// 80+80 MHz (two non-contiguous 80 MHz segments).
    W80p80,
    /// 320 MHz (Wi-Fi 7).
    W320,
}

impl ChannelWidth {
    /// Total occupied bandwidth in MHz (80+80 counts as 160).
    pub fn mhz(self) -> u32 {
        match self {
            ChannelWidth::W20 => 20,
            ChannelWidth::W40 => 40,
            ChannelWidth::W80 => 80,
            ChannelWidth::W160 | ChannelWidth::W80p80 => 160,
            ChannelWidth::W320 => 320,
        }
    }
}

/// A closed frequency range in MHz, `lo_mhz <= hi_mhz`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FreqRange {
    /// Lower edge, MHz.
    pub lo_mhz: u32,
    /// Upper edge, MHz.
    pub hi_mhz: u32,
}

/// Authentication / key management family of a BSS, strongest first when
/// a BSS advertises several (the transition flag keeps the mix visible).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Auth {
    /// No RSN/WPA element and the privacy capability bit clear.
    Open,
    /// Opportunistic Wireless Encryption (Enhanced Open).
    Owe,
    /// Privacy bit set without RSN/WPA elements.
    Wep,
    /// WPA (vendor element, TKIP era).
    Wpa,
    /// WPA2 with a pre-shared key.
    Wpa2Personal,
    /// WPA2 with 802.1X.
    Wpa2Enterprise,
    /// WPA3 with SAE.
    Wpa3Personal,
    /// WPA3 with 802.1X (incl. Suite B).
    Wpa3Enterprise,
    /// Elements present but not understood.
    Unknown,
}

/// Management frame protection advertised in RSN capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pmf {
    /// Not advertised.
    None,
    /// MFP capable.
    Capable,
    /// MFP required.
    Required,
}

/// Security of a BSS as advertised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Security {
    /// The strongest family advertised.
    pub auth: Auth,
    /// WPA2/WPA3 transition mode (both PSK and SAE), or WPA/WPA2 mixed.
    pub transition: bool,
    /// Management frame protection.
    pub pmf: Pmf,
}

/// Wi-Fi generation, from the elements present and the band.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WifiGen {
    /// 802.11a/b/g.
    Legacy,
    /// 802.11n (HT).
    Wifi4,
    /// 802.11ac (VHT).
    Wifi5,
    /// 802.11ax (HE) in 2.4/5 GHz.
    Wifi6,
    /// 802.11ax in 6 GHz.
    Wifi6E,
    /// 802.11be (EHT).
    Wifi7,
}

impl WifiGen {
    /// Marketing label: "Wi-Fi 4" … "Wi-Fi 7", "Legacy".
    pub fn label(self) -> &'static str {
        match self {
            WifiGen::Legacy => "Legacy",
            WifiGen::Wifi4 => "Wi-Fi 4",
            WifiGen::Wifi5 => "Wi-Fi 5",
            WifiGen::Wifi6 => "Wi-Fi 6",
            WifiGen::Wifi6E => "Wi-Fi 6E",
            WifiGen::Wifi7 => "Wi-Fi 7",
        }
    }
}
