//! The deterministic demo airspace (SPEC.md §1.1 `synth`).
//!
//! [`demo_airspace`] invents an apartment building: about forty BSSs on
//! 2.4, 5 and 6 GHz around "our" flat. Nothing in it is real: BSSIDs are
//! well-known public vendor OUI prefixes ([`DEMO_OUIS`]) plus random NIC
//! bytes (or locally administered addresses), SSIDs are made up or follow
//! vendor-default patterns built from the invented BSSID ("TP-Link_3F2A"
//! style), and the Information Elements are built with
//! [`ie::build::Builder`](crate::ie::build::Builder).
//!
//! What the building contains: the connected home network (dual-band,
//! WPA2/WPA3 transition, plus a guest SSID on a virtual BSSID), a
//! tri-band Wi-Fi 7 router (WPA3, 160 MHz DFS on 5 GHz, 320 MHz on
//! 6 GHz), a Wi-Fi 6E AP with a 160 MHz 6 GHz channel, an office mesh with
//! enterprise and OWE guest SSIDs on virtual BSSIDs, a mesh backhaul and
//! two more hidden networks, one open café network on channel 13, one
//! old 802.11b router with WEP, a WPA/WPA2 mixed ISP box, a printer and a
//! TV in Wi-Fi Direct mode, a phone hotspot, an IoT kettle, a crowd of
//! ordinary neighbors on 1/6/11 (and some on 3, 4 and 7), and a range
//! extender that disappears for 80 s every 4 minutes.
//!
//! [`DemoAirspace::observations`] gives the scan result at a time: a pure
//! function of the seed and the time (no internal state), so tests and the
//! simulator can ask for any instant in any order. RSSI follows a slow
//! random walk (smoothed value noise, two octaves) plus a ±1 dB per-scan
//! jitter; BSSs weaker than −86 dBm are missed in about a quarter of the
//! scans. The same seed always gives the same airspace.
//!
//! [`Rng`] is RingScan's / LanRing's tiny SplitMix64 generator, so tests
//! need no extra crates.

use crate::bss::{Observation, phy};
use crate::chan;
use crate::ie::build::Builder;
use crate::mac::Mac;
use crate::types::Band::{G2_4, G5, G6};
use crate::types::ChannelWidth::{W20, W40, W80, W160, W320};
use crate::types::WifiGen::{Legacy, Wifi4, Wifi5, Wifi6, Wifi6E, Wifi7};
use crate::types::{Auth, Band, ChannelWidth, Pmf, WifiGen};
use Ssid::{HiddenEmpty, HiddenZeros, Name};

/// SplitMix64 pseudo-random generator (deterministic, not cryptographic).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator for a seed.
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x2545_f491_4f6c_dd1d)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// Uniform in `0..n` (0 if `n == 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        ((u128::from(self.next_u64()) * u128::from(n)) >> 64) as u64
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// True with probability `p`.
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }

    /// Uniform in `[lo, hi)` as `f32`.
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit() as f32
    }

    /// A uniformly chosen element, `None` for an empty slice.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        items.get(self.below(items.len() as u64) as usize)
    }
}

/// The SplitMix64 finalizer (a good 64-bit hash).
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A hash of three values.
fn hash3(a: u64, b: u64, c: u64) -> u64 {
    mix(a ^ mix(b.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ mix(c.wrapping_add(0x632b_e59b_d9b4_e019))))
}

/// A hash mapped to `[-1, 1]`.
fn signed_unit(h: u64) -> f32 {
    ((h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32
}

/// Smoothed value noise in `[-1, 1]`: random values at multiples of
/// `period_ms`, smoothstep-interpolated in between.
fn value_noise(key: u64, salt: u64, t_ms: u64, period_ms: u64) -> f32 {
    let period = period_ms.max(1);
    let k = t_ms / period;
    let f = (t_ms % period) as f32 / period as f32;
    let a = signed_unit(hash3(key, salt, k));
    let b = signed_unit(hash3(key, salt, k.saturating_add(1)));
    let s = f * f * (3.0 - 2.0 * f);
    a + (b - a) * s
}

/// Real, well-known OUI prefixes used for the demo BSSIDs, each with a
/// fragment of its IEEE organization name (checked by a test against the
/// embedded table).
pub const DEMO_OUIS: [([u8; 3], &str); 17] = [
    ([0x50, 0xC7, 0xBF], "TP-LINK"),
    ([0x04, 0xD9, 0xF5], "ASUSTek"),
    ([0x64, 0x09, 0x80], "Xiaomi"),
    ([0x4C, 0x5E, 0x0C], "Routerboard"),
    ([0x50, 0xFF, 0x20], "Keenetic"),
    ([0x00, 0xE0, 0xFC], "HUAWEI"),
    ([0x1C, 0x7E, 0xE5], "D-Link"),
    ([0x24, 0x5A, 0x4C], "Ubiquiti"),
    ([0xA0, 0x40, 0xA0], "NETGEAR"),
    ([0x3C, 0xD9, 0x2B], "Hewlett Packard"),
    ([0x24, 0x0A, 0xC4], "Espressif"),
    ([0xB8, 0xD5, 0x26], "Zyxel"),
    ([0xCC, 0x2D, 0x21], "Tenda"),
    ([0xF8, 0x1A, 0x67], "TP-LINK"),
    ([0xC0, 0xC9, 0xE3], "TP-LINK"),
    ([0x2C, 0xFD, 0xA1], "ASUSTek"),
    ([0xF4, 0xE3, 0xFB], "HUAWEI"),
];

/// Index into [`DEMO_OUIS`], or a random locally administered base.
#[derive(Clone, Copy)]
enum Oui {
    Vendor(usize),
    Random,
}

/// Security of a demo BSS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sec {
    Open,
    Wep,
    WpaMixed,
    Wpa2,
    Trans,
    Wpa3,
    Wpa2Ent,
    Wpa3Ent,
    Owe,
}

/// SSID of a demo BSS. Templates expand `{hex2}`, `{hex4}`, `{hex6}`
/// (the last 1/2/3 bytes of the AP's base address) and `{d4}`, `{d2}`
/// (random digits fixed per AP).
#[derive(Clone, Copy)]
enum Ssid {
    Name(&'static str),
    HiddenEmpty,
    HiddenZeros(usize),
}

/// One physical AP.
struct ApDef {
    oui: Oui,
    rssi: i32,
    country: Option<[u8; 2]>,
    load: bool,
    wps: Option<(&'static str, &'static str)>,
    /// Absent while `t mod 240 s` is in 120–200 s.
    flaky: bool,
    bss: &'static [BssDef],
}

/// One BSS of a physical AP.
struct BssDef {
    /// Low nibble of the last octet.
    nib: u8,
    /// Locally administered variant of the base address.
    virt: bool,
    ssid: Ssid,
    band: Band,
    primary: u16,
    width: ChannelWidth,
    /// 2.4 GHz 40 MHz: secondary channel above (+1) or below (-1).
    ht_offset: i8,
    generation: WifiGen,
    sec: Sec,
    /// Added to the AP's level.
    rssi: i32,
    connected: bool,
}

/// Shorthand for a [`BssDef`].
#[allow(clippy::too_many_arguments)]
const fn b(
    nib: u8,
    virt: bool,
    ssid: Ssid,
    band: Band,
    primary: u16,
    width: ChannelWidth,
    generation: WifiGen,
    sec: Sec,
    rssi: i32,
) -> BssDef {
    BssDef {
        nib,
        virt,
        ssid,
        band,
        primary,
        width,
        ht_offset: 0,
        generation,
        sec,
        rssi,
        connected: false,
    }
}

const UA: Option<[u8; 2]> = Some(*b"UA");

/// The building, floor by floor (see the module docs).
const BUILDING: &[ApDef] = &[
    // Our own router: connected on 5 GHz, guest SSID on a virtual BSSID.
    ApDef {
        oui: Oui::Vendor(0),
        rssi: -43,
        country: UA,
        load: false,
        wps: Some(("Wireless Router", "TP-Link")),
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Kvartyra-42"),
                G2_4,
                6,
                W20,
                Wifi6,
                Sec::Trans,
                0,
            ),
            BssDef {
                connected: true,
                ..b(
                    1,
                    false,
                    Name("Kvartyra-42"),
                    G5,
                    44,
                    W80,
                    Wifi6,
                    Sec::Trans,
                    -3,
                )
            },
            b(
                0,
                true,
                Name("Kvartyra-42-Guest"),
                G2_4,
                6,
                W20,
                Wifi6,
                Sec::Wpa2,
                0,
            ),
        ],
    },
    // Tri-band Wi-Fi 7 next door.
    ApDef {
        oui: Oui::Vendor(1),
        rssi: -66,
        country: UA,
        load: true,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("ASUS_{hex2}"),
                G2_4,
                1,
                W20,
                Wifi7,
                Sec::Wpa3,
                0,
            ),
            b(
                4,
                false,
                Name("ASUS_{hex2}_5G"),
                G5,
                100,
                W160,
                Wifi7,
                Sec::Wpa3,
                -3,
            ),
            b(
                8,
                false,
                Name("ASUS_{hex2}_6G"),
                G6,
                37,
                W320,
                Wifi7,
                Sec::Wpa3,
                -8,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(2),
        rssi: -62,
        country: UA,
        load: false,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Xiaomi_{hex4}"),
                G2_4,
                11,
                W20,
                Wifi6,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("Xiaomi_{hex4}_5G"),
                G5,
                36,
                W80,
                Wifi6,
                Sec::Wpa2,
                -4,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(3),
        rssi: -71,
        country: UA,
        load: true,
        wps: None,
        flaky: false,
        bss: &[
            BssDef {
                ht_offset: 1,
                ..b(
                    0,
                    false,
                    Name("MikroTik-{hex6}"),
                    G2_4,
                    1,
                    W40,
                    Wifi4,
                    Sec::Wpa2,
                    0,
                )
            },
            b(
                1,
                false,
                Name("MikroTik-{hex6}"),
                G5,
                149,
                W80,
                Wifi5,
                Sec::Wpa2,
                -4,
            ),
        ],
    },
    // Mesh with a hidden backhaul on a virtual BSSID.
    ApDef {
        oui: Oui::Vendor(4),
        rssi: -65,
        country: UA,
        load: true,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Keenetic-{d4}"),
                G2_4,
                6,
                W20,
                Wifi6,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("Keenetic-{d4}"),
                G5,
                52,
                W80,
                Wifi6,
                Sec::Wpa2,
                -4,
            ),
            b(2, true, HiddenEmpty, G5, 52, W80, Wifi6, Sec::Wpa2, -4),
        ],
    },
    // ISP box with WPA/WPA2 mixed mode.
    ApDef {
        oui: Oui::Vendor(5),
        rssi: -78,
        country: UA,
        load: false,
        wps: Some(("Home Gateway", "Huawei")),
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("HUAWEI-{hex4}"),
            G2_4,
            11,
            W20,
            Wifi4,
            Sec::WpaMixed,
            0,
        )],
    },
    // An old 802.11b router with WEP.
    ApDef {
        oui: Oui::Vendor(6),
        rssi: -84,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("dlink-{hex4}"),
            G2_4,
            3,
            W20,
            Legacy,
            Sec::Wep,
            0,
        )],
    },
    // The open network of the café on the ground floor, on channel 13.
    ApDef {
        oui: Oui::Vendor(12),
        rssi: -81,
        country: UA,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("Cafe Free WiFi"),
            G2_4,
            13,
            W20,
            Wifi4,
            Sec::Open,
            0,
        )],
    },
    ApDef {
        oui: Oui::Vendor(9),
        rssi: -76,
        country: None,
        load: false,
        wps: Some(("Printer", "HP")),
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("DIRECT-{hex2}-Printer"),
            G2_4,
            6,
            W20,
            Wifi4,
            Sec::Wpa2,
            0,
        )],
    },
    // Small office: enterprise SSID plus an OWE guest SSID on virtual
    // BSSIDs, and a WPA3-Enterprise 6 GHz radio.
    ApDef {
        oui: Oui::Vendor(7),
        rssi: -73,
        country: UA,
        load: true,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Office-5"),
                G2_4,
                1,
                W20,
                Wifi6,
                Sec::Wpa2Ent,
                0,
            ),
            b(
                1,
                false,
                Name("Office-5"),
                G5,
                157,
                W80,
                Wifi6,
                Sec::Wpa2Ent,
                -3,
            ),
            b(
                2,
                false,
                Name("Office-5"),
                G6,
                5,
                W80,
                Wifi6E,
                Sec::Wpa3Ent,
                -9,
            ),
            b(
                0,
                true,
                Name("Office-5-Guest"),
                G2_4,
                1,
                W20,
                Wifi6,
                Sec::Owe,
                0,
            ),
            b(
                1,
                true,
                Name("Office-5-Guest"),
                G5,
                157,
                W80,
                Wifi6,
                Sec::Owe,
                -3,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(8),
        rssi: -77,
        country: None,
        load: false,
        wps: Some(("Router", "NETGEAR")),
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("NETGEAR{d2}"),
                G2_4,
                11,
                W20,
                Wifi4,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("NETGEAR{d2}-5G"),
                G5,
                116,
                W80,
                Wifi5,
                Sec::Wpa2,
                -3,
            ),
        ],
    },
    // Wi-Fi 6E upstairs.
    ApDef {
        oui: Oui::Vendor(11),
        rssi: -70,
        country: UA,
        load: false,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Attic-6E"),
                G6,
                69,
                W160,
                Wifi6E,
                Sec::Wpa3,
                -4,
            ),
            b(1, false, Name("Attic"), G5, 60, W40, Wifi6, Sec::Trans, 0),
        ],
    },
    ApDef {
        oui: Oui::Vendor(10),
        rssi: -80,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("Smart_Kettle_{hex2}"),
            G2_4,
            4,
            W20,
            Wifi4,
            Sec::Wpa2,
            0,
        )],
    },
    // A phone hotspot (random locally administered address).
    ApDef {
        oui: Oui::Random,
        rssi: -61,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("AndroidAP_{d4}"),
            G5,
            149,
            W80,
            Wifi6,
            Sec::Wpa2,
            0,
        )],
    },
    // A TV in Wi-Fi Direct mode.
    ApDef {
        oui: Oui::Random,
        rssi: -69,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("DIRECT-{hex2}-TV"),
            G5,
            161,
            W20,
            Wifi5,
            Sec::Wpa2,
            0,
        )],
    },
    // The range extender that comes and goes.
    ApDef {
        oui: Oui::Vendor(13),
        rssi: -74,
        country: UA,
        load: false,
        wps: None,
        flaky: true,
        bss: &[
            b(
                0,
                false,
                Name("Balcony_EXT"),
                G2_4,
                11,
                W20,
                Wifi5,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("Balcony_EXT"),
                G5,
                36,
                W80,
                Wifi5,
                Sec::Wpa2,
                -4,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(12),
        rssi: -79,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            HiddenZeros(9),
            G2_4,
            6,
            W20,
            Wifi4,
            Sec::Wpa2,
            0,
        )],
    },
    ApDef {
        oui: Oui::Vendor(14),
        rssi: -75,
        country: UA,
        load: false,
        wps: Some(("Wireless Router", "TP-Link")),
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("TP-Link_{hex4}"),
                G2_4,
                1,
                W20,
                Wifi4,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("TP-Link_{hex4}_5G"),
                G5,
                40,
                W80,
                Wifi5,
                Sec::Wpa2,
                -5,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(15),
        rssi: -83,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[BssDef {
            ht_offset: -1,
            ..b(0, false, Name("Room404"), G2_4, 7, W40, Wifi4, Sec::Wpa2, 0)
        }],
    },
    ApDef {
        oui: Oui::Vendor(2),
        rssi: -86,
        country: UA,
        load: false,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Cat_Palace"),
                G2_4,
                11,
                W20,
                Wifi6,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("Cat_Palace_5G"),
                G5,
                100,
                W80,
                Wifi6,
                Sec::Wpa2,
                -3,
            ),
        ],
    },
    // A hidden camera network.
    ApDef {
        oui: Oui::Vendor(7),
        rssi: -82,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            HiddenZeros(6),
            G5,
            36,
            W20,
            Wifi5,
            Sec::Wpa2Ent,
            0,
        )],
    },
    ApDef {
        oui: Oui::Vendor(16),
        rssi: -80,
        country: UA,
        load: true,
        wps: None,
        flaky: false,
        bss: &[
            b(
                0,
                false,
                Name("Kvartyra-17"),
                G2_4,
                6,
                W20,
                Wifi6,
                Sec::Wpa2,
                0,
            ),
            b(
                1,
                false,
                Name("Kvartyra-17"),
                G5,
                132,
                W80,
                Wifi6,
                Sec::Wpa2,
                -5,
            ),
        ],
    },
    ApDef {
        oui: Oui::Vendor(8),
        rssi: -88,
        country: None,
        load: false,
        wps: None,
        flaky: false,
        bss: &[b(
            0,
            false,
            Name("Floor_5"),
            G2_4,
            4,
            W20,
            Wifi4,
            Sec::Wpa2,
            0,
        )],
    },
];

/// Period of the extender's absence cycle, ms.
const FLAKY_PERIOD_MS: u64 = 240_000;
/// The extender is absent while `t mod period` is in this range, ms.
const FLAKY_ABSENT_MS: (u64, u64) = (120_000, 200_000);
/// BSSs weaker than this are sometimes missed by a scan.
const MISS_BELOW_DBM: i32 = -86;

/// One BSS of the demo airspace with what it transmits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoBss {
    /// The BSSID.
    pub bssid: Mac,
    /// The SSID as the OS would report it (empty for hidden ones).
    pub ssid: Vec<u8>,
    /// Band.
    pub band: Band,
    /// Primary channel.
    pub channel: u16,
    /// Width.
    pub width: ChannelWidth,
    /// Generation the elements advertise.
    pub generation: WifiGen,
    /// Primary channel center, kHz.
    pub center_khz: u32,
    /// `DOT11_PHY_TYPE`.
    pub phy_type: u32,
    /// Capability information.
    pub capability: u16,
    /// The IE blob.
    pub ie: Vec<u8>,
    /// Mean signal level, dBm.
    pub base_rssi: i32,
    /// The adapter is connected to it.
    pub connected: bool,
    /// Disappears periodically (the range extender).
    pub flaky: bool,
    /// Per-BSS noise key.
    key: u64,
}

impl DemoBss {
    /// Whether the BSS transmits at `t_ms` (the extender's absence).
    pub fn present_at(&self, t_ms: u64) -> bool {
        if !self.flaky {
            return true;
        }
        let phase = t_ms % FLAKY_PERIOD_MS;
        !(FLAKY_ABSENT_MS.0..FLAKY_ABSENT_MS.1).contains(&phase)
    }

    /// The signal level at `t_ms`: base + slow walk (±4 dB over ~30 s,
    /// ±1.5 dB over ~12 s) + per-scan jitter (±1 dB), clamped to −95…−20.
    pub fn rssi_at(&self, t_ms: u64) -> i32 {
        let walk = 4.0 * value_noise(self.key, 1, t_ms, 30_000)
            + 1.5 * value_noise(self.key, 2, t_ms, 12_000);
        let jitter = signed_unit(hash3(self.key, 3, t_ms / 1000));
        let v = self.base_rssi as f32 + walk + jitter;
        (v.round() as i32).clamp(-95, -20)
    }

    /// Whether a scan at `t_ms` hears it (present, and weak ones are
    /// missed about a quarter of the time).
    pub fn heard_at(&self, t_ms: u64) -> bool {
        if !self.present_at(t_ms) {
            return false;
        }
        self.rssi_at(t_ms) >= MISS_BELOW_DBM || !hash3(self.key, 4, t_ms / 1000).is_multiple_of(4)
    }

    /// The observation a scan at `t_ms` gives.
    pub fn observe(&self, t_ms: u64) -> Observation {
        let rssi = self.rssi_at(t_ms);
        Observation {
            bssid: self.bssid.bytes(),
            ssid: self.ssid.clone(),
            phy_type: self.phy_type,
            rssi_dbm: rssi,
            link_quality: quality_of(rssi),
            center_khz: self.center_khz,
            beacon_period: 100,
            capability: self.capability,
            in_reg_domain: true,
            ie: self.ie.clone(),
            seen_ms: t_ms,
            connected: self.connected,
        }
    }
}

/// Link quality as Windows roughly maps it: −100 dBm → 0, −50 dBm → 100.
fn quality_of(rssi: i32) -> u8 {
    u8::try_from((2 * (rssi + 100)).clamp(0, 100)).unwrap_or(0)
}

/// The demo airspace; see the module docs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoAirspace {
    /// The seed it was built from.
    pub seed: u64,
    /// Every BSS of the building.
    pub bss: Vec<DemoBss>,
}

impl DemoAirspace {
    /// The scan result at `t_ms` (monotonic ms): every BSS heard, in a
    /// fixed order. Pure: the same seed and time always give the same
    /// list.
    pub fn observations(&self, t_ms: u64) -> Vec<Observation> {
        self.bss
            .iter()
            .filter(|b| b.heard_at(t_ms))
            .map(|b| b.observe(t_ms))
            .collect()
    }

    /// The connected BSS.
    pub fn connected(&self) -> Option<&DemoBss> {
        self.bss.iter().find(|b| b.connected)
    }

    /// Number of BSSs.
    pub fn len(&self) -> usize {
        self.bss.len()
    }

    /// No BSSs (never for [`demo_airspace`]).
    pub fn is_empty(&self) -> bool {
        self.bss.is_empty()
    }
}

/// Upper-case hex of the last `n` bytes of `mac`.
fn tail_hex(mac: Mac, n: usize) -> String {
    let b = mac.bytes();
    b.iter()
        .skip(6usize.saturating_sub(n))
        .map(|x| format!("{x:02X}"))
        .collect()
}

/// Expands an SSID template (see [`Ssid`]).
fn expand(template: &str, base: Mac, d4: u64) -> String {
    template
        .replace("{hex2}", &tail_hex(base, 1))
        .replace("{hex4}", &tail_hex(base, 2))
        .replace("{hex6}", &tail_hex(base, 3))
        .replace("{d4}", &format!("{:04}", d4 % 10_000))
        .replace("{d2}", &format!("{:02}", d4 % 100))
}

/// The address of one BSS of an AP.
fn bss_address(base: Mac, def: &BssDef) -> Mac {
    let mut b = base.bytes();
    b[5] = (b[5] & 0xF0) | (def.nib & 0x0F);
    if def.virt {
        b[0] |= 0x02;
    }
    Mac(b)
}

/// The segment center of `width` around `primary` (C1's standard blocks).
fn center(band: Band, primary: u16, width: ChannelWidth) -> u8 {
    let c = chan::segments(band, primary, width, None, None)
        .0
        .unwrap_or(primary);
    u8::try_from(c).unwrap_or(0)
}

/// The IE blob of one BSS.
fn build_ie(ap: &ApDef, def: &BssDef, ssid_ie: &[u8], load: (u16, u8), streams: u8) -> Vec<u8> {
    let p = u8::try_from(def.primary).unwrap_or(0);
    let band = def.band;
    let dsss_only = def.generation == Legacy && band == G2_4;
    let mut ie = Builder::new().ssid(ssid_ie).rates(!dsss_only);
    if band == G2_4 {
        ie = ie.ds(p);
    }
    if let Some(c) = ap.country {
        ie = ie.country(c);
    }
    if ap.load {
        ie = ie.bss_load(load.0, load.1);
    }
    let w = def.width;
    if def.generation >= Wifi4 && band != G6 {
        let offset = match (band, w) {
            (_, W20) => 0,
            (G2_4, _) => def.ht_offset,
            _ => {
                // Position of the primary inside its 40 MHz pair.
                let first = if def.primary >= 149 { 149 } else { 36 };
                if (def.primary.saturating_sub(first) / 4).is_multiple_of(2) {
                    1
                } else {
                    -1
                }
            }
        };
        ie = ie.ht(p, offset, streams);
    }
    if def.generation >= Wifi5 && band == G5 {
        ie = match w {
            W80 => ie.vht(1, center(band, def.primary, W80), 0, streams),
            W160 | W320 => ie.vht(
                1,
                center(band, def.primary, W80),
                center(band, def.primary, W160),
                streams,
            ),
            _ => ie.vht(0, 0, 0, streams),
        };
    }
    if def.generation >= Wifi6 {
        let six = (band == G6).then(|| match w {
            W20 => (p, 0, p, 0),
            W40 => (p, 1, center(band, def.primary, W40), 0),
            W80 => (p, 2, center(band, def.primary, W80), 0),
            _ => (
                p,
                3,
                center(band, def.primary, W80),
                center(band, def.primary, W160),
            ),
        });
        ie = ie.he_streams(six, streams);
    }
    if def.generation == Wifi7 {
        ie = match w {
            W20 => ie.eht(0, p, 0),
            W40 => ie.eht(1, center(band, def.primary, W40), 0),
            W80 => ie.eht(2, center(band, def.primary, W80), 0),
            W320 => ie.eht(
                4,
                center(band, def.primary, W160),
                center(band, def.primary, W320),
            ),
            _ => ie.eht(
                3,
                center(band, def.primary, W80),
                center(band, def.primary, W160),
            ),
        };
    }
    ie = match def.sec {
        Sec::Open | Sec::Wep => ie,
        Sec::WpaMixed => ie.rsn(Auth::Wpa, true, Pmf::None),
        Sec::Wpa2 => ie.rsn(Auth::Wpa2Personal, false, Pmf::Capable),
        Sec::Trans => ie.rsn(Auth::Wpa3Personal, true, Pmf::Capable),
        Sec::Wpa3 => ie.rsn(Auth::Wpa3Personal, false, Pmf::Required),
        Sec::Wpa2Ent => ie.rsn(Auth::Wpa2Enterprise, false, Pmf::Capable),
        Sec::Wpa3Ent => ie.rsn(Auth::Wpa3Enterprise, false, Pmf::Required),
        Sec::Owe => ie.rsn(Auth::Owe, false, Pmf::Required),
    };
    if let Some((name, maker)) = ap.wps {
        ie = ie.wps(name, maker);
    }
    ie.finish()
}

/// The PHY type Windows would report for a BSS of this generation.
fn phy_of(generation: WifiGen, band: Band) -> u32 {
    match generation {
        Legacy if band == G2_4 => phy::HRDSSS,
        Legacy => phy::OFDM,
        Wifi4 => phy::HT,
        Wifi5 => phy::VHT,
        Wifi6 | Wifi6E => phy::HE,
        Wifi7 => phy::EHT,
    }
}

/// Center frequency of a primary channel, kHz.
fn center_khz(band: Band, primary: u16) -> u32 {
    chan::center_freq(band, primary)
        .unwrap_or(0)
        .saturating_mul(1000)
}

/// Builds the demo airspace for a seed (see the module docs).
pub fn demo_airspace(seed: u64) -> DemoAirspace {
    let mut rng = Rng::new(seed);
    let mut out = Vec::new();
    let mut bases: Vec<Mac> = Vec::new();
    for (ap_index, ap) in BUILDING.iter().enumerate() {
        // A base address with a free low nibble, unique per AP.
        let base = loop {
            let r = rng.next_u64().to_le_bytes();
            let prefix = match ap.oui {
                Oui::Vendor(i) => DEMO_OUIS.get(i).map_or([0x02, 0, 0], |(p, _)| *p),
                // Locally administered, unicast.
                Oui::Random => [(r[3] & 0xFC) | 0x02, r[4], r[5]],
            };
            let m = Mac([prefix[0], prefix[1], prefix[2], r[0], r[1], r[2] & 0xF0]);
            let group = crate::bss::ApGroupId::of(m);
            if !bases.iter().any(|&x| crate::bss::ApGroupId::of(x) == group) {
                break m;
            }
        };
        bases.push(base);
        let digits = rng.next_u64();
        let ap_offset = rng.below(5) as i32 - 2;
        let load = (rng.below(25) as u16, rng.below(200) as u8 + 20);
        let streams = match ap.oui {
            Oui::Vendor(1) => 4,
            Oui::Vendor(10) => 1,
            _ => 2,
        };
        for (i, def) in ap.bss.iter().enumerate() {
            let bssid = bss_address(base, def);
            let (os_ssid, ie_ssid) = match def.ssid {
                Name(t) => {
                    let s = expand(t, base, digits).into_bytes();
                    (s.clone(), s)
                }
                HiddenEmpty => (Vec::new(), Vec::new()),
                HiddenZeros(n) => (Vec::new(), vec![0u8; n]),
            };
            let ie = build_ie(ap, def, &ie_ssid, load, streams);
            let mut capability = 0x0001; // ESS
            if def.sec != Sec::Open && def.sec != Sec::Owe {
                capability |= crate::bss::CAP_PRIVACY;
            }
            if def.band == G2_4 && def.generation != Legacy {
                capability |= 0x0400; // short slot time
            }
            out.push(DemoBss {
                bssid,
                ssid: os_ssid,
                band: def.band,
                channel: def.primary,
                width: def.width,
                generation: def.generation,
                center_khz: center_khz(def.band, def.primary),
                phy_type: phy_of(def.generation, def.band),
                capability,
                ie,
                base_rssi: ap.rssi + def.rssi + ap_offset,
                connected: def.connected,
                flaky: ap.flaky,
                key: hash3(seed, ap_index as u64, i as u64),
            });
        }
    }
    DemoAirspace { seed, bss: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_matches_ringscan() {
        // Same constants as RingScan's synth::Rng: first values for seed 1.
        let mut a = Rng::new(1);
        assert_eq!(a.next_u64(), 0x81bc_610d_115f_8513);
        assert_eq!(a.next_u64(), 0x022d_8194_34ed_d04e);
        assert_eq!(a.next_u64(), 0xd720_2067_0968_427f);
        let mut r = Rng::new(42);
        for _ in 0..1000 {
            assert!(r.below(7) < 7);
            let u = r.unit();
            assert!((0.0..1.0).contains(&u));
            let f = r.range_f32(-2.0, 3.0);
            assert!((-2.0..3.0).contains(&f));
        }
        assert_eq!(r.below(0), 0);
        assert!(r.pick::<u8>(&[]).is_none());
        assert!(r.pick(&[1, 2, 3]).is_some());
        let mut c = Rng::new(1);
        let hits = (0..10_000).filter(|_| c.chance(0.25)).count();
        assert!((2000..3000).contains(&hits), "{hits}");
    }

    #[test]
    fn noise_is_bounded_and_smooth() {
        for t in (0..600_000).step_by(997) {
            let v = value_noise(7, 1, t, 20_000);
            assert!((-1.0..=1.0).contains(&v));
            let w = value_noise(7, 1, t + 1000, 20_000);
            assert!((v - w).abs() < 0.3, "{t}: {v} {w}");
        }
    }

    #[test]
    fn templates() {
        let base = Mac([0x50, 0xC7, 0xBF, 0x12, 0x3F, 0x20]);
        assert_eq!(expand("TP-Link_{hex4}", base, 7), "TP-Link_3F20");
        assert_eq!(expand("ASUS_{hex2}_5G", base, 7), "ASUS_20_5G");
        assert_eq!(expand("MikroTik-{hex6}", base, 7), "MikroTik-123F20");
        assert_eq!(expand("Keenetic-{d4}", base, 123_456), "Keenetic-3456");
        assert_eq!(expand("NETGEAR{d2}", base, 1205), "NETGEAR05");
        assert_eq!(quality_of(-50), 100);
        assert_eq!(quality_of(-75), 50);
        assert_eq!(quality_of(-120), 0);
    }
}
