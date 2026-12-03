//! Element shapes seen on a real host (M1 real-data check), rebuilt from
//! synthetic values: the element-ID mix and order of typical consumer APs
//! (TIM only in beacons, ERP, Extended Rates, AP Channel Report, Operating
//! Classes, OBSS Scan Parameters, Extended Capabilities, WMM next to the
//! WPA element under the same Microsoft OUI, WPS). SSIDs, BSSIDs, WPS
//! strings and the country code are invented; no captured bytes are used.
//!
//! The real check (`airring-engine` example `ie_live`) found every entry
//! parsed, every width known and every element channel in agreement with
//! the center frequency. These tests pin that behaviour for the same shapes.

use airring_core::bss::{Bss, CAP_PRIVACY, Observation, phy};
use airring_core::ie::build::Builder;
use airring_core::ie::{self, OUI_MS};
use airring_core::types::{Auth, Band, ChannelWidth, FreqRange, Pmf, WifiGen};

/// WMM Parameter element body after OUI and type: subtype 1, version 1,
/// QoS info, reserved, four AC parameter records.
const WMM_PARAM: [u8; 22] = [
    0x01, 0x01, 0x80, 0x00, 0x03, 0xA4, 0x00, 0x00, 0x27, 0xA4, 0x00, 0x00, 0x42, 0x43, 0x5E, 0x00,
    0x62, 0x32, 0x2F, 0x00, 0x00, 0x00,
];

fn obs(bssid: [u8; 6], ssid: &[u8], freq_mhz: u32, phy_type: u32, ie: Vec<u8>) -> Observation {
    Observation {
        bssid,
        ssid: ssid.to_vec(),
        phy_type,
        rssi_dbm: -70,
        link_quality: 60,
        center_khz: freq_mhz * 1000,
        beacon_period: 100,
        capability: 0x0401 | CAP_PRIVACY,
        in_reg_domain: true,
        ie,
        seen_ms: 0,
        connected: false,
    }
}

fn range(lo: u32, hi: u32) -> FreqRange {
    FreqRange {
        lo_mhz: lo,
        hi_mhz: hi,
    }
}

/// Common middle part of a 2.4 GHz element list after the HT elements.
fn tail_2g4(b: Builder) -> Builder {
    b.raw(
        74,
        &[
            0x14, 0x00, 0x0A, 0x00, 0x2C, 0x01, 0xC8, 0x00, 0x14, 0x00, 0x05, 0x00, 0x19, 0x00,
        ],
    )
    .raw(127, &[0x05, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x40])
}

/// 2.4 GHz HT40 (secondary above) on channel 1, WPA+WPA2 mixed, WMM, WPS,
/// BSS Load, as a beacon (with TIM).
fn ht40_mixed_beacon() -> Vec<u8> {
    let b = Builder::new()
        .ssid(b"Synth-A")
        .rates(false)
        .ds(1)
        .raw(5, &[0x00, 0x01, 0x00, 0x00])
        .country(*b"ZZ")
        .bss_load(4, 40)
        .raw(42, &[0x00])
        .ht(1, 1, 2)
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .raw(50, &[0x0C, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6C])
        .raw(59, &[0x53, 0x51, 0x53, 0x54]);
    tail_2g4(b)
        .wpa()
        .vendor(OUI_MS, 2, &WMM_PARAM)
        .wps("Synth AP", "Synth Inc")
        .finish()
}

/// 2.4 GHz HT20 on channel 1, WPA+WPA2 mixed, as a probe response (no TIM).
fn ht20_mixed_probe() -> Vec<u8> {
    let b = Builder::new()
        .ssid(b"Synth-B")
        .rates(true)
        .ds(1)
        .bss_load(1, 10)
        .raw(42, &[0x04])
        .ht(1, 0, 2)
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .raw(51, &[0x51, 0x01, 0x06, 0x0B]);
    tail_2g4(b)
        .wpa()
        .vendor(OUI_MS, 2, &WMM_PARAM)
        .wps("Synth Box", "Synth Ltd")
        .finish()
}

/// 802.11g only (no HT) on channel 3, WPA2-Personal.
fn legacy_g() -> Vec<u8> {
    Builder::new()
        .ssid(b"Synth-C")
        .rates(true)
        .ds(3)
        .raw(42, &[0x00])
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .vendor(OUI_MS, 2, &WMM_PARAM)
        .finish()
}

/// 5 GHz VHT80 on channel 149 (block 149-161, center 155), WPA2-Personal,
/// country, BSS Load, WPS.
fn vht80_5g() -> Vec<u8> {
    Builder::new()
        .ssid(b"Synth-D")
        .raw(1, &[0x8C, 0x12, 0x98, 0x24, 0xB0, 0x48, 0x60, 0x6C])
        .ds(149)
        .country(*b"ZZ")
        .bss_load(2, 25)
        .ht(149, 1, 2)
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .raw(127, &[0x04, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x40])
        .vht(1, 155, 0, 2)
        .vendor(OUI_MS, 2, &WMM_PARAM)
        .wps("Synth AP", "Synth Inc")
        .finish()
}

#[test]
fn real_shapes_parse_to_the_expected_model() {
    let cases = [
        (
            obs(
                [0x02, 0, 0, 0, 0, 0xA1],
                b"Synth-A",
                2412,
                phy::HT,
                ht40_mixed_beacon(),
            ),
            (Band::G2_4, 1, ChannelWidth::W40, WifiGen::Wifi4),
            vec![range(2402, 2442)],
            true,
        ),
        (
            obs(
                [0x02, 0, 0, 0, 0, 0xB1],
                b"Synth-B",
                2412,
                phy::HT,
                ht20_mixed_probe(),
            ),
            (Band::G2_4, 1, ChannelWidth::W20, WifiGen::Wifi4),
            vec![range(2402, 2422)],
            true,
        ),
        (
            obs(
                [0x02, 0, 0, 0, 0, 0xC1],
                b"Synth-C",
                2422,
                phy::ERP,
                legacy_g(),
            ),
            (Band::G2_4, 3, ChannelWidth::W20, WifiGen::Legacy),
            vec![range(2412, 2432)],
            false,
        ),
        (
            obs(
                [0x02, 0, 0, 0, 0, 0xD1],
                b"Synth-D",
                5745,
                phy::VHT,
                vht80_5g(),
            ),
            (Band::G5, 149, ChannelWidth::W80, WifiGen::Wifi5),
            vec![range(5735, 5815)],
            false,
        ),
    ];
    for (o, (band, channel, width, generation), ranges, transition) in cases {
        let s = ie::parse(&o.ie);
        assert!(!s.truncated && !s.capped, "{:?}", o.ssid);
        assert_eq!(s.ds_channel.map(u16::from), Some(channel));
        if let Some(ht) = s.ht {
            assert_eq!(u16::from(ht.primary), channel);
        }
        // WMM shares the Microsoft OUI with WPA but is not WPA.
        assert_eq!(s.wpa.is_some(), transition, "{:?}", o.ssid);
        assert!(s.rsn.as_ref().is_some_and(|r| !r.malformed));

        let b = Bss::from_observation(&o).expect("in band");
        assert_eq!((b.band, b.channel), (band, channel));
        assert_eq!((b.width, b.width_known), (width, true), "{:?}", o.ssid);
        assert_eq!(b.ranges, ranges, "{:?}", o.ssid);
        assert_eq!(b.generation, generation);
        assert_eq!(b.security.auth, Auth::Wpa2Personal);
        assert_eq!(b.security.transition, transition);
        assert_eq!(b.security.pmf, Pmf::None);
        assert_eq!(
            b.ssid_display.as_deref().map(str::as_bytes),
            Some(o.ssid.as_slice())
        );
        assert!(!b.hidden);
    }
}

/// A WMM element alone (no WPA, no RSN, privacy bit clear) is an open
/// network, not WPA.
#[test]
fn wmm_alone_is_not_wpa() {
    let blob = Builder::new()
        .ssid(b"Synth-Open")
        .rates(true)
        .ds(6)
        .vendor(OUI_MS, 2, &WMM_PARAM)
        .finish();
    let s = ie::parse(&blob);
    assert!(s.wpa.is_none());
    assert_eq!(s.security(false).auth, Auth::Open);
}
