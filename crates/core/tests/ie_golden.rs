//! Golden tests of the `ie` parser (SPEC.md §2): synthetic elements of
//! every type (Builder round trips plus hand-written bytes checked against
//! the standard layouts), every `Auth`, width and generation case, layout
//! rules per band, and malformed / truncated inputs.
//!
//! All SSIDs and names here are invented.

use airring_core::ie::build::Builder;
use airring_core::ie::{
    self, Akm, BssLoad, Cipher, EhtOperation, He6GhzInfo, HtOperation, IeSummary, MAX_SSID,
    MAX_TEXT_CHARS, VhtOperation, id,
};
use airring_core::types::{Auth, Band, ChannelWidth, FreqRange, Pmf, Security, WifiGen};

fn r(lo_mhz: u32, hi_mhz: u32) -> FreqRange {
    FreqRange { lo_mhz, hi_mhz }
}

fn sec(auth: Auth, transition: bool, pmf: Pmf) -> Security {
    Security {
        auth,
        transition,
        pmf,
    }
}

// ---------------------------------------------------------------- basics

#[test]
fn empty_blob() {
    let s = ie::parse(&[]);
    assert_eq!(s, IeSummary::default());
    assert!(!s.truncated && !s.capped);
    assert_eq!(s.security(false), sec(Auth::Open, false, Pmf::None));
    assert_eq!(s.security(true), sec(Auth::Wep, false, Pmf::None));
    assert_eq!(s.generation(Band::G2_4), WifiGen::Legacy);
    assert_eq!(s.generation(Band::G6), WifiGen::Wifi6E);
    for band in Band::ALL {
        let primary = airring_core::chan::channels(band)[3];
        let l = s.layout(band, primary);
        assert_eq!(l.width, ChannelWidth::W20);
        assert!(!l.width_known, "{band:?}");
        assert_eq!(l.ranges.len(), 1);
    }
}

#[test]
fn ssid_variants() {
    let s = ie::parse(&Builder::new().ssid(b"Cafe Guest").finish());
    assert_eq!(s.ssid.as_deref(), Some(&b"Cafe Guest"[..]));
    // Hidden: empty element.
    let s = ie::parse(&Builder::new().ssid(b"").finish());
    assert_eq!(s.ssid.as_deref(), Some(&b""[..]));
    // Over-long SSID is capped at 32 bytes.
    let s = ie::parse(&Builder::new().ssid(&[b'x'; 40]).finish());
    assert_eq!(s.ssid.as_ref().map(Vec::len), Some(MAX_SSID));
    // The first SSID element wins; raw bytes are kept as they are.
    let s = ie::parse(
        &Builder::new()
            .ssid(&[0xFF, 0, 0x1B])
            .ssid(b"second")
            .finish(),
    );
    assert_eq!(s.ssid.as_deref(), Some(&[0xFF, 0, 0x1B][..]));
    // No SSID element at all.
    assert_eq!(ie::parse(&Builder::new().ds(6).finish()).ssid, None);
}

#[test]
fn ds_country_load() {
    let blob = Builder::new()
        .ds(11)
        .country(*b"UA")
        .bss_load(17, 200)
        .finish();
    let s = ie::parse(&blob);
    assert_eq!(s.ds_channel, Some(11));
    assert_eq!(s.country, Some(*b"UA"));
    assert_eq!(s.country_env, Some(b' '));
    assert_eq!(
        s.bss_load,
        Some(BssLoad {
            stations: 17,
            utilization: 200
        })
    );
    assert_eq!(s.element_count, 3);
    // Hand-written: Country "DE" outdoor with one triplet; BSS Load
    // 0x0102 stations, 0x80 utilization.
    let s = ie::parse(&[
        7, 6, b'D', b'E', b'O', 36, 4, 23, 11, 5, 0x02, 0x01, 0x80, 0, 0,
    ]);
    assert_eq!(s.country, Some(*b"DE"));
    assert_eq!(s.country_env, Some(b'O'));
    assert_eq!(
        s.bss_load,
        Some(BssLoad {
            stations: 0x0102,
            utilization: 0x80
        })
    );
    // Non-printable country codes are ignored.
    assert_eq!(ie::parse(&[7, 3, 0, 0x1B, b' ']).country, None);
    // Short BSS Load / DS are ignored.
    let s = ie::parse(&[11, 2, 1, 0, 3, 0]);
    assert_eq!(s.bss_load, None);
    assert_eq!(s.ds_channel, None);
}

#[test]
fn rates() {
    let s = ie::parse(&Builder::new().rates(false).finish());
    assert!(s.has_rates && s.only_dsss_rates);
    let s = ie::parse(&Builder::new().rates(true).finish());
    assert!(s.has_rates && !s.only_dsss_rates);
    // OFDM rates only in Extended Supported Rates still count.
    let s = ie::parse(&[1, 4, 0x82, 0x84, 0x8B, 0x96, 50, 1, 0x6C]);
    assert!(!s.only_dsss_rates);
    // BSS membership selectors (HT PHY 127, SAE H2E 123) are not rates.
    let s = ie::parse(&[1, 3, 0x82, 0xFF, 0xFB]);
    assert!(s.has_rates && s.only_dsss_rates);
    let s = ie::parse(&[1, 2, 0xFF, 0xFB]);
    assert!(!s.has_rates && !s.only_dsss_rates);
}

// --------------------------------------------------------------- HT / VHT

#[test]
fn ht_round_trip() {
    for streams in 1..=4u8 {
        let s = ie::parse(&Builder::new().ht(6, 0, streams).finish());
        assert!(s.has_ht);
        assert_eq!(s.max_streams, Some(streams));
        assert_eq!(
            s.ht,
            Some(HtOperation {
                primary: 6,
                secondary_offset: 0,
                sta_width_any: false
            })
        );
    }
    let s = ie::parse(&Builder::new().ht(1, 1, 2).finish());
    assert_eq!(
        s.ht,
        Some(HtOperation {
            primary: 1,
            secondary_offset: 1,
            sta_width_any: true
        })
    );
    let s = ie::parse(&Builder::new().ht(11, -1, 2).finish());
    assert_eq!(s.ht.map(|h| h.secondary_offset), Some(3));
}

#[test]
fn ht_hand_written() {
    // HT Capabilities: cap info 0x012C, A-MPDU 0x1B, MCS 0-23 (3 streams).
    let mut caps = vec![45, 26, 0x2C, 0x01, 0x1B, 0xFF, 0xFF, 0xFF, 0x00];
    caps.extend_from_slice(&[0; 19]);
    // HT Operation: primary 44, info: secondary below (3) + STA width.
    let mut op = vec![61, 22, 44, 0x07];
    op.extend_from_slice(&[0; 20]);
    let blob = [caps, op].concat();
    let s = ie::parse(&blob);
    assert_eq!(s.max_streams, Some(3));
    let l = s.layout(Band::G5, 44);
    assert_eq!(l.width, ChannelWidth::W40);
    assert_eq!(l.seg0, Some(42));
    assert_eq!(l.ranges, vec![r(5190, 5230)]);
    assert!(l.width_known);
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi4);
}

#[test]
fn vht_round_trip_and_hand_written() {
    let s = ie::parse(&Builder::new().vht(1, 42, 0, 3).finish());
    assert!(s.has_vht);
    assert_eq!(s.max_streams, Some(3));
    assert_eq!(
        s.vht,
        Some(VhtOperation {
            width: 1,
            seg0: 42,
            seg1: 0
        })
    );
    // VHT Capabilities: info 0x0F8259B2, Rx map 0xFFEA (3 SS), Tx 0xFFEA.
    // VHT Operation: width 1, seg0 106, seg1 114 → 160 MHz around 114.
    let blob = [
        191, 12, 0xB2, 0x59, 0x82, 0x0F, 0xEA, 0xFF, 0, 0, 0xEA, 0xFF, 0, 0, //
        192, 5, 1, 106, 114, 0xFC, 0xFF,
    ];
    let s = ie::parse(&blob);
    assert_eq!(s.max_streams, Some(3));
    let l = s.layout(Band::G5, 100);
    assert_eq!(l.width, ChannelWidth::W160);
    assert_eq!(l.seg0, Some(114));
    assert_eq!(l.ranges, vec![r(5490, 5650)]);
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi5);
}

// ---------------------------------------------------------------- HE / EHT

#[test]
fn he_round_trip() {
    let s = ie::parse(&Builder::new().he(None).finish());
    assert!(s.has_he);
    assert_eq!(s.max_streams, Some(2));
    assert_eq!(s.he_6ghz, None);
    assert!(s.ids.has(id::EXTENSION));
    assert!(s.ids.has_ext(id::EXT_HE_CAPS) && s.ids.has_ext(id::EXT_HE_OP));
    let s = ie::parse(&Builder::new().he_streams(Some((37, 2, 39, 0)), 4).finish());
    assert_eq!(s.max_streams, Some(4));
    assert_eq!(
        s.he_6ghz,
        Some(He6GhzInfo {
            primary: 37,
            width: 2,
            ccfs0: 39,
            ccfs1: 0
        })
    );
}

#[test]
fn he_operation_optional_fields_hand_written() {
    // HE Operation with VHT Operation Information (bit 14), Co-Hosted BSS
    // (bit 15) and 6 GHz Operation Information (bit 17): parameters
    // 0x02C000 little-endian, BSS color, basic MCS, VHT info (1, 42, 0),
    // co-hosted indicator, 6 GHz info (primary 53, width 3, 55, 47, 6).
    let body = [
        36, 0x00, 0xC0, 0x02, 0x05, 0xFC, 0xFF, 1, 42, 0, 3, 53, 3, 55, 47, 6,
    ];
    let mut blob = vec![255, body.len() as u8];
    blob.extend_from_slice(&body);
    let s = ie::parse(&blob);
    assert!(s.has_he);
    assert_eq!(
        s.vht,
        Some(VhtOperation {
            width: 1,
            seg0: 42,
            seg1: 0
        })
    );
    assert_eq!(
        s.he_6ghz,
        Some(He6GhzInfo {
            primary: 53,
            width: 3,
            ccfs0: 55,
            ccfs1: 47
        })
    );
    // 6 GHz: width 3 with |47 - 55| = 8 → 160 MHz around 47.
    let l = s.layout(Band::G6, 53);
    assert_eq!(l.width, ChannelWidth::W160);
    assert_eq!(l.seg0, Some(47));
    assert_eq!(l.ranges, vec![r(6105, 6265)]);
    // 5 GHz: the VHT info inside HE Operation gives 80 MHz.
    let l = s.layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W80);
    assert_eq!(l.ranges, vec![r(5170, 5250)]);
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi6);
    assert_eq!(s.generation(Band::G6), WifiGen::Wifi6E);

    // Only the 6 GHz bit, no VHT info, no co-hosted byte.
    let body = [36, 0x00, 0x00, 0x02, 0x05, 0xFC, 0xFF, 5, 1, 3, 0, 6];
    let mut blob = vec![255, body.len() as u8];
    blob.extend_from_slice(&body);
    let s = ie::parse(&blob);
    assert_eq!(s.vht, None);
    assert_eq!(
        s.he_6ghz.map(|h| (h.primary, h.width, h.ccfs0)),
        Some((5, 1, 3))
    );
}

#[test]
fn eht_round_trip_and_hand_written() {
    let s = ie::parse(&Builder::new().eht(4, 31, 31).finish());
    assert!(s.has_eht);
    assert!(s.ids.has_ext(id::EXT_EHT_OP) && s.ids.has_ext(id::EXT_EHT_CAPS));
    assert_eq!(
        s.eht,
        Some(EhtOperation {
            width: 4,
            ccfs0: 31,
            ccfs1: 31
        })
    );
    // EHT Operation: parameters 0x03 (info + disabled subchannel bitmap),
    // basic MCS, control 3 (160), CCFS0 42, CCFS1 50, bitmap 0x0000.
    let blob = [255, 11, 106, 0x03, 0x11, 0x11, 0x11, 0x11, 3, 42, 50, 0, 0];
    let s = ie::parse(&blob);
    assert_eq!(
        s.eht,
        Some(EhtOperation {
            width: 3,
            ccfs0: 42,
            ccfs1: 50
        })
    );
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi7);
    let l = s.layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W160);
    assert_eq!(l.ranges, vec![r(5170, 5330)]);
    // Without the information-present bit there is no operation info.
    let s = ie::parse(&[255, 6, 106, 0x00, 0x11, 0x11, 0x11, 0x11]);
    assert!(s.has_eht);
    assert_eq!(s.eht, None);
}

// ---------------------------------------------------------------- security

#[test]
fn every_auth_round_trips() {
    let cases = [
        (
            Auth::Owe,
            false,
            Pmf::Required,
            sec(Auth::Owe, false, Pmf::Required),
        ),
        (
            Auth::Wpa2Personal,
            false,
            Pmf::None,
            sec(Auth::Wpa2Personal, false, Pmf::None),
        ),
        (
            Auth::Wpa2Personal,
            true,
            Pmf::Capable,
            sec(Auth::Wpa3Personal, true, Pmf::Capable),
        ),
        (
            Auth::Wpa3Personal,
            false,
            Pmf::Required,
            sec(Auth::Wpa3Personal, false, Pmf::Required),
        ),
        (
            Auth::Wpa3Personal,
            true,
            Pmf::Capable,
            sec(Auth::Wpa3Personal, true, Pmf::Capable),
        ),
        (
            Auth::Wpa2Enterprise,
            false,
            Pmf::None,
            sec(Auth::Wpa2Enterprise, false, Pmf::None),
        ),
        (
            Auth::Wpa2Enterprise,
            true,
            Pmf::Capable,
            sec(Auth::Wpa2Enterprise, false, Pmf::Capable),
        ),
        (
            Auth::Wpa3Enterprise,
            false,
            Pmf::Required,
            sec(Auth::Wpa3Enterprise, false, Pmf::Required),
        ),
        (
            Auth::Wpa3Enterprise,
            false,
            Pmf::Capable,
            sec(Auth::Wpa3Enterprise, false, Pmf::Capable),
        ),
        (
            Auth::Unknown,
            false,
            Pmf::None,
            sec(Auth::Unknown, false, Pmf::None),
        ),
        (
            Auth::Wpa,
            false,
            Pmf::None,
            sec(Auth::Wpa, false, Pmf::None),
        ),
        (
            Auth::Wpa,
            true,
            Pmf::None,
            sec(Auth::Wpa2Personal, true, Pmf::None),
        ),
    ];
    for (auth, transition, pmf, want) in cases {
        let s = ie::parse(&Builder::new().rsn(auth, transition, pmf).finish());
        assert_eq!(s.security(true), want, "{auth:?} {transition} {pmf:?}");
    }
    // Open and WEP come from the Privacy bit alone.
    let s = ie::parse(&Builder::new().rsn(Auth::Open, false, Pmf::None).finish());
    assert_eq!(s.security(false), sec(Auth::Open, false, Pmf::None));
    let s = ie::parse(&Builder::new().rsn(Auth::Wep, false, Pmf::None).finish());
    assert_eq!(s.security(true), sec(Auth::Wep, false, Pmf::None));
}

/// An RSN element with CCMP and the given AKM types (00-0F-AC) and caps.
fn rsn_with(akms: &[u8], caps: u16) -> Vec<u8> {
    let mut body = vec![1, 0, 0x00, 0x0F, 0xAC, 4, 1, 0, 0x00, 0x0F, 0xAC, 4];
    body.extend_from_slice(&(akms.len() as u16).to_le_bytes());
    for &a in akms {
        body.extend_from_slice(&[0x00, 0x0F, 0xAC, a]);
    }
    body.extend_from_slice(&caps.to_le_bytes());
    let mut blob = vec![48, body.len() as u8];
    blob.extend_from_slice(&body);
    blob
}

#[test]
fn akm_table() {
    let none = 0;
    let req = 0x00C0;
    let cases: [(&[u8], u16, Auth, bool); 18] = [
        (&[1], none, Auth::Wpa2Enterprise, false),
        (&[2], none, Auth::Wpa2Personal, false),
        (&[3], none, Auth::Wpa2Enterprise, false),
        (&[4], none, Auth::Wpa2Personal, false),
        (&[5], none, Auth::Wpa2Enterprise, false),
        (&[5], req, Auth::Wpa3Enterprise, false),
        (&[6], none, Auth::Wpa2Personal, false),
        (&[8], req, Auth::Wpa3Personal, false),
        (&[9], req, Auth::Wpa3Personal, false),
        (&[11], req, Auth::Wpa3Enterprise, false),
        (&[12], req, Auth::Wpa3Enterprise, false),
        (&[18], req, Auth::Owe, false),
        (&[24], req, Auth::Wpa3Personal, false),
        (&[2, 8], 0x0080, Auth::Wpa3Personal, true),
        (&[4, 9], 0x0080, Auth::Wpa3Personal, true),
        (&[6, 24], 0x0080, Auth::Wpa3Personal, true),
        (&[14], none, Auth::Wpa2Enterprise, false),
        (&[200], none, Auth::Unknown, false),
    ];
    for (akms, caps, auth, transition) in cases {
        let s = ie::parse(&rsn_with(akms, caps));
        let got = s.security(true);
        assert_eq!(got.auth, auth, "{akms:?}");
        assert_eq!(got.transition, transition, "{akms:?}");
    }
    let s = ie::parse(&rsn_with(
        &[1, 2, 3, 4, 5, 6, 8, 9, 11, 12, 13, 18, 19, 20, 23, 24, 25],
        0,
    ));
    let akms = &s.rsn.as_ref().map(|x| x.akms.clone()).unwrap_or_default();
    assert_eq!(akms.len(), ie::MAX_SUITES, "list capped");
    assert_eq!(akms.first(), Some(&Akm::Ieee8021x));
    assert!(akms.contains(&Akm::SuiteB192) && akms.contains(&Akm::Owe));
    // FT AKM implies 802.11r.
    assert!(ie::parse(&rsn_with(&[4], 0)).roaming.r);
}

#[test]
fn rsn_hand_written_wpa2_psk() {
    // The classic WPA2-PSK CCMP element with PTKSA replay counters.
    let blob = [
        0x30, 0x14, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, 0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04, 0x01,
        0x00, 0x00, 0x0F, 0xAC, 0x02, 0x0C, 0x00,
    ];
    let s = ie::parse(&blob);
    let rsn = s.rsn.clone().unwrap_or_default();
    assert_eq!(rsn.group, Some(Cipher::Ccmp128));
    assert_eq!(rsn.pairwise, vec![Cipher::Ccmp128]);
    assert_eq!(rsn.akms, vec![Akm::Psk]);
    assert_eq!(rsn.capabilities, Some(0x000C));
    assert!(!rsn.malformed);
    assert_eq!(s.security(true), sec(Auth::Wpa2Personal, false, Pmf::None));
}

#[test]
fn rsn_defaults_and_truncation() {
    // Version only: defaults CCMP / CCMP / 802.1X.
    let s = ie::parse(&[48, 2, 1, 0]);
    let rsn = s.rsn.clone().unwrap_or_default();
    assert_eq!(rsn.group, Some(Cipher::Ccmp128));
    assert_eq!(rsn.akms, vec![Akm::Ieee8021x]);
    assert_eq!(s.security(true).auth, Auth::Wpa2Enterprise);
    // Version + group: pairwise and AKM defaults.
    let s = ie::parse(&[48, 6, 1, 0, 0x00, 0x0F, 0xAC, 2]);
    let rsn = s.rsn.clone().unwrap_or_default();
    assert_eq!(rsn.group, Some(Cipher::Tkip));
    assert_eq!(rsn.pairwise, vec![Cipher::Ccmp128]);
    // AKM count says 2 but only one suite follows: keep it, flag it.
    let s = ie::parse(&[
        48, 18, 1, 0, 0x00, 0x0F, 0xAC, 4, 1, 0, 0x00, 0x0F, 0xAC, 4, 2, 0, 0x00, 0x0F, 0xAC, 8,
    ]);
    let rsn = s.rsn.clone().unwrap_or_default();
    assert!(rsn.malformed);
    assert_eq!(rsn.akms, vec![Akm::Sae]);
    assert_eq!(s.security(true).auth, Auth::Wpa3Personal);
    // Pairwise count lies (0xFFFF): stops cleanly, no AKMs.
    let s = ie::parse(&[48, 10, 1, 0, 0x00, 0x0F, 0xAC, 4, 0xFF, 0xFF, 0x00, 0x0F]);
    let rsn = s.rsn.clone().unwrap_or_default();
    assert!(rsn.malformed);
    assert!(rsn.akms.is_empty());
    assert_eq!(s.security(true).auth, Auth::Unknown);
    // Empty and 1-byte RSN bodies.
    assert!(ie::parse(&[48, 0]).rsn.is_some_and(|x| x.malformed));
    assert!(ie::parse(&[48, 1, 1]).rsn.is_some_and(|x| x.malformed));
    // Zero AKMs: Unknown.
    assert_eq!(
        ie::parse(&rsn_with(&[], 0)).security(true).auth,
        Auth::Unknown
    );
}

#[test]
fn wpa_vendor_hand_written() {
    let blob = [
        0xDD, 0x16, 0x00, 0x50, 0xF2, 0x01, 0x01, 0x00, 0x00, 0x50, 0xF2, 0x02, 0x01, 0x00, 0x00,
        0x50, 0xF2, 0x02, 0x01, 0x00, 0x00, 0x50, 0xF2, 0x02,
    ];
    let s = ie::parse(&blob);
    let wpa = s.wpa.clone().unwrap_or_default();
    assert_eq!(wpa.group, Some(Cipher::Tkip));
    assert_eq!(wpa.pairwise, vec![Cipher::Tkip]);
    assert_eq!(wpa.akms, vec![Akm::Psk]);
    assert_eq!(s.security(true), sec(Auth::Wpa, false, Pmf::None));
    assert_eq!(ie::parse(&Builder::new().wpa().finish()).wpa, Some(wpa));
    // WPA + RSN: mixed mode.
    let blob = Builder::new()
        .wpa()
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .finish();
    assert_eq!(
        ie::parse(&blob).security(true),
        sec(Auth::Wpa2Personal, true, Pmf::None)
    );
}

#[test]
fn owe_transition_open_side_stays_open() {
    let s = ie::parse(&Builder::new().ssid(b"open-side").owe_transition().finish());
    assert!(s.owe_transition);
    assert_eq!(s.security(false), sec(Auth::Open, false, Pmf::None));
}

// --------------------------------------------------------------------- WPS

#[test]
fn wps_names() {
    let s = ie::parse(&Builder::new().wps("Router One", "Example Corp").finish());
    assert_eq!(s.wps_name.as_deref(), Some("Router One"));
    assert_eq!(s.wps_manufacturer.as_deref(), Some("Example Corp"));
    assert_eq!(s.wps_model.as_deref(), Some("AR-1"));
    // Controls and bidi overrides are removed, whitespace collapsed.
    let s = ie::parse(
        &Builder::new()
            .wps("A\u{202E}B\u{0}\tC\n\nD", "  x  ")
            .finish(),
    );
    assert_eq!(s.wps_name.as_deref(), Some("AB C D"));
    assert_eq!(s.wps_manufacturer.as_deref(), Some("x"));
    // Long names are capped; the data spans several WPS elements.
    let long = "n".repeat(500);
    let blob = Builder::new().wps(&long, &long).finish();
    let s = ie::parse(&blob);
    assert!(s.element_count >= 4, "fragmented: {}", s.element_count);
    assert_eq!(
        s.wps_name.as_ref().map(|x| x.chars().count()),
        Some(MAX_TEXT_CHARS)
    );
    assert_eq!(
        s.wps_manufacturer.as_ref().map(|x| x.chars().count()),
        Some(MAX_TEXT_CHARS)
    );
    // Invalid UTF-8 is replaced, not fatal.
    let mut body = vec![
        0x00, 0x50, 0xF2, 0x04, 0x10, 0x11, 0x00, 0x03, 0xFF, b'o', b'k',
    ];
    let mut blob = vec![221, body.len() as u8];
    blob.append(&mut body);
    assert_eq!(ie::parse(&blob).wps_name.as_deref(), Some("\u{FFFD}ok"));
    // An attribute whose length lies stops the attribute walk.
    let mut body = vec![0x00, 0x50, 0xF2, 0x04, 0x10, 0x11, 0xFF, 0xFF, b'x'];
    let mut blob = vec![221, body.len() as u8];
    blob.append(&mut body);
    assert_eq!(ie::parse(&blob).wps_name, None);
    // Empty-after-cleaning names are None.
    let s = ie::parse(&Builder::new().wps("\u{200B}\u{0}", "").finish());
    assert_eq!(s.wps_name, None);
    assert_eq!(s.wps_manufacturer, None);
}

#[test]
fn roaming_hints() {
    let s = ie::parse(&Builder::new().roaming(true, true, true).finish());
    assert!(s.roaming.k && s.roaming.v && s.roaming.r);
    let s = ie::parse(&Builder::new().roaming(false, true, false).finish());
    assert!(!s.roaming.k && s.roaming.v && !s.roaming.r);
}

// ------------------------------------------------------------------ layout

#[test]
fn layout_2g4() {
    // 802.11b only: DSSS 22 MHz, known.
    let s = ie::parse(&Builder::new().rates(false).ds(1).finish());
    let l = s.layout(Band::G2_4, 1);
    assert!(l.dsss && l.width_known);
    assert_eq!(l.ranges, vec![r(2401, 2423)]);
    assert_eq!(s.generation(Band::G2_4), WifiGen::Legacy);
    // 802.11g: OFDM 20 MHz, known.
    let l = ie::parse(&Builder::new().rates(true).finish()).layout(Band::G2_4, 6);
    assert!(!l.dsss && l.width_known);
    assert_eq!(l.ranges, vec![r(2427, 2447)]);
    // HT 40 above / below.
    let l = ie::parse(&Builder::new().rates(true).ht(1, 1, 2).finish()).layout(Band::G2_4, 1);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W40, Some(3)));
    assert_eq!(l.ranges, vec![r(2402, 2442)]);
    let l = ie::parse(&Builder::new().rates(true).ht(11, -1, 2).finish()).layout(Band::G2_4, 11);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W40, Some(9)));
    // HT 20.
    let s = ie::parse(&Builder::new().rates(false).ht(6, 0, 1).finish());
    let l = s.layout(Band::G2_4, 6);
    assert_eq!(l.width, ChannelWidth::W20);
    assert!(l.width_known && !l.dsss);
    // Offset without the STA width bit stays 20 MHz.
    let l = ie::parse(&[61, 6, 6, 0x01, 0, 0, 0, 0]).layout(Band::G2_4, 6);
    assert_eq!(l.width, ChannelWidth::W20);
    // HE/VHT/EHT elements do not widen 2.4 GHz beyond HT.
    let blob = Builder::new()
        .ht(6, 0, 2)
        .vht(1, 42, 0, 2)
        .he(None)
        .eht(2, 42, 0)
        .finish();
    let s = ie::parse(&blob);
    assert_eq!(s.layout(Band::G2_4, 6).width, ChannelWidth::W20);
    assert_eq!(s.generation(Band::G2_4), WifiGen::Wifi7);
    // HT elements without operation info: unknown.
    let l = ie::parse(&[45, 4, 0, 0, 0, 0xFF]).layout(Band::G2_4, 6);
    assert!(!l.width_known);
}

#[test]
fn layout_5g() {
    let base = || Builder::new().rates(true).ht(36, 1, 2);
    // HT only.
    let l = ie::parse(&base().finish()).layout(Band::G5, 36);
    assert_eq!(
        (l.width, l.ranges.clone()),
        (ChannelWidth::W40, vec![r(5170, 5210)])
    );
    // VHT width 0 keeps HT.
    let l = ie::parse(&base().vht(0, 0, 0, 2).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W40);
    // VHT 80.
    let s = ie::parse(&base().vht(1, 42, 0, 2).finish());
    let l = s.layout(Band::G5, 36);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W80, Some(42)));
    assert_eq!(l.ranges, vec![r(5170, 5250)]);
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi5);
    // VHT 160, new signaling (seg1 = 160 center, |diff| = 8).
    let l = ie::parse(&base().vht(1, 42, 50, 2).finish()).layout(Band::G5, 36);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W160, Some(50)));
    assert_eq!(l.ranges, vec![r(5170, 5330)]);
    // VHT 160, deprecated code 2.
    let l = ie::parse(&base().vht(2, 50, 0, 2).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W160);
    assert_eq!(l.ranges, vec![r(5170, 5330)]);
    // VHT 80+80, new and deprecated signaling.
    for code in [1, 3] {
        let l = ie::parse(&base().vht(code, 42, 155, 2).finish()).layout(Band::G5, 36);
        assert_eq!(l.width, ChannelWidth::W80p80, "code {code}");
        assert_eq!((l.seg0, l.seg1), (Some(42), Some(155)));
        assert_eq!(l.ranges, vec![r(5170, 5250), r(5735, 5815)]);
    }
    // seg1 at distance 16 with code 1: plain 80.
    let l = ie::parse(&base().vht(1, 42, 58, 2).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W80);
    // EHT 160 overrides VHT 80; EHT 320 is ignored in 5 GHz.
    let l =
        ie::parse(&base().vht(1, 42, 0, 2).he(None).eht(3, 42, 50).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W160);
    assert_eq!(l.ranges, vec![r(5170, 5330)]);
    let l =
        ie::parse(&base().vht(1, 42, 0, 2).he(None).eht(4, 42, 50).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W80);
    // A narrower EHT does not shrink the VHT width.
    let l = ie::parse(&base().vht(1, 42, 0, 2).eht(1, 38, 0).finish()).layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W80);
    // Bogus VHT segment: width kept, block derived from the primary.
    let l = ie::parse(&base().vht(1, 200, 0, 2).finish()).layout(Band::G5, 44);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W80, Some(42)));
    // Legacy 11a: known 20.
    let l = ie::parse(&Builder::new().rates(true).finish()).layout(Band::G5, 149);
    assert!(l.width_known);
    assert_eq!(l.ranges, vec![r(5735, 5755)]);
}

#[test]
fn layout_6g() {
    let cases = [
        ((5, 0, 5, 0), ChannelWidth::W20, vec![r(5965, 5985)]),
        ((5, 1, 3, 0), ChannelWidth::W40, vec![r(5945, 5985)]),
        ((5, 2, 7, 0), ChannelWidth::W80, vec![r(5945, 6025)]),
        ((5, 3, 7, 15), ChannelWidth::W160, vec![r(5945, 6105)]),
        ((5, 3, 15, 0), ChannelWidth::W160, vec![r(5945, 6105)]),
        (
            (5, 3, 7, 39),
            ChannelWidth::W80p80,
            vec![r(5945, 6025), r(6105, 6185)],
        ),
    ];
    for (info, width, ranges) in cases {
        let s = ie::parse(&Builder::new().he(Some(info)).finish());
        let l = s.layout(Band::G6, 5);
        assert_eq!(l.width, width, "{info:?}");
        assert_eq!(l.ranges, ranges, "{info:?}");
        assert!(l.width_known);
        assert_eq!(s.generation(Band::G6), WifiGen::Wifi6E);
    }
    // EHT 320 on top of HE 160.
    let s = ie::parse(
        &Builder::new()
            .he(Some((5, 3, 7, 15)))
            .eht(4, 15, 31)
            .finish(),
    );
    let l = s.layout(Band::G6, 5);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W320, Some(31)));
    assert_eq!(l.ranges, vec![r(5945, 6265)]);
    assert_eq!(s.generation(Band::G6), WifiGen::Wifi7);
    // EHT alone in 6 GHz.
    let l = ie::parse(&Builder::new().eht(2, 7, 0).finish()).layout(Band::G6, 1);
    assert_eq!(l.width, ChannelWidth::W80);
    assert!(l.width_known);
    // HE without 6 GHz info: unknown 20.
    let l = ie::parse(&Builder::new().he(None).rates(true).finish()).layout(Band::G6, 5);
    assert_eq!(l.width, ChannelWidth::W20);
    assert!(!l.width_known);
    // HT/VHT elements are ignored in 6 GHz.
    let l = ie::parse(&Builder::new().ht(5, 1, 2).vht(1, 7, 0, 2).finish()).layout(Band::G6, 5);
    assert!(!l.width_known);
}

#[test]
fn generations() {
    let cases = [
        (Builder::new().rates(true), Band::G5, WifiGen::Legacy),
        (Builder::new().ht(36, 0, 1), Band::G5, WifiGen::Wifi4),
        (Builder::new().vht(1, 42, 0, 1), Band::G5, WifiGen::Wifi5),
        (Builder::new().he(None), Band::G2_4, WifiGen::Wifi6),
        (Builder::new().he(None), Band::G5, WifiGen::Wifi6),
        (
            Builder::new().he(Some((1, 0, 1, 0))),
            Band::G6,
            WifiGen::Wifi6E,
        ),
        (Builder::new().eht(0, 1, 0), Band::G2_4, WifiGen::Wifi7),
        (Builder::new().eht(4, 31, 31), Band::G6, WifiGen::Wifi7),
        (Builder::new(), Band::G6, WifiGen::Wifi6E),
    ];
    for (b, band, want) in cases {
        assert_eq!(ie::parse(&b.finish()).generation(band), want, "{want:?}");
    }
}

// --------------------------------------------------------------- malformed

#[test]
fn truncated_and_malformed() {
    // Last element runs past the end: earlier elements kept.
    let mut blob = Builder::new().ssid(b"ok").ds(6).finish();
    blob.extend_from_slice(&[48, 20, 1, 0]);
    let s = ie::parse(&blob);
    assert!(s.truncated);
    assert_eq!(s.ssid.as_deref(), Some(&b"ok"[..]));
    assert_eq!(s.ds_channel, Some(6));
    assert_eq!(s.rsn, None);
    // A lone trailing byte.
    let s = ie::parse(&[3, 1, 6, 0]);
    assert!(s.truncated);
    assert_eq!(s.ds_channel, Some(6));
    // Short operation elements flag presence but carry no info.
    let s = ie::parse(&[61, 1, 6, 192, 2, 1, 42, 255, 3, 36, 0, 0]);
    assert!(s.has_ht && s.has_vht && s.has_he);
    assert_eq!((s.ht, s.vht, s.he_6ghz), (None, None, None));
    // HE Operation claiming 6 GHz info without the bytes.
    let s = ie::parse(&[255, 8, 36, 0, 0, 0x02, 5, 0xFC, 0xFF, 5]);
    assert_eq!(s.he_6ghz, None);
    // HE Operation claiming VHT info and co-hosted with nothing after.
    let s = ie::parse(&[255, 7, 36, 0, 0xC0, 0x02, 5, 0xFC, 0xFF]);
    assert_eq!((s.vht, s.he_6ghz), (None, None));
    // EHT info flag without info bytes.
    let s = ie::parse(&[255, 4, 106, 1, 0x11, 0x11]);
    assert!(s.has_eht);
    assert_eq!(s.eht, None);
    // Empty extension element and short vendor element.
    let s = ie::parse(&[255, 0, 221, 2, 0x00, 0x50]);
    assert_eq!(s.element_count, 2);
    assert!(!s.has_he && s.wpa.is_none());
    // Short HE / VHT / HT caps: presence only.
    let s = ie::parse(&[255, 3, 35, 0, 0, 191, 4, 0, 0, 0, 0, 45, 3, 0, 0, 0]);
    assert!(s.has_he && s.has_vht && s.has_ht);
    assert_eq!(s.max_streams, None);
    // Unknown elements are skipped.
    let s = ie::parse(&[200, 3, 1, 2, 3, 3, 1, 9]);
    assert_eq!(s.ds_channel, Some(9));
    assert!(s.ids.has(200) && s.ids.has(3) && !s.ids.has(0));
}

#[test]
fn element_cap() {
    let mut blob = Vec::new();
    for _ in 0..300 {
        blob.extend_from_slice(&[221, 0]);
    }
    blob.extend_from_slice(&[3, 1, 6]);
    let s = ie::parse(&blob);
    assert!(s.capped);
    assert_eq!(usize::from(s.element_count), ie::reader::MAX_ELEMENTS);
    assert_eq!(s.ds_channel, None);
}

#[test]
fn full_beacon_like_blob() {
    let blob = Builder::new()
        .ssid(b"Home 5G")
        .rates(true)
        .ds(36)
        .country(*b"US")
        .bss_load(3, 40)
        .ht(36, 1, 2)
        .rsn(Auth::Wpa3Personal, true, Pmf::Capable)
        .vht(1, 42, 50, 2)
        .he(None)
        .wps("Home Router", "Example")
        .roaming(true, true, false)
        .finish();
    let s = ie::parse(&blob);
    assert!(!s.truncated && !s.capped);
    let l = s.layout(Band::G5, 36);
    assert_eq!(l.width, ChannelWidth::W160);
    assert!(l.width_known);
    assert_eq!(s.generation(Band::G5), WifiGen::Wifi6);
    assert_eq!(
        s.security(true),
        sec(Auth::Wpa3Personal, true, Pmf::Capable)
    );
    assert_eq!(s.max_streams, Some(2));
    let ids: Vec<u8> = s.ids.ids().collect();
    assert_eq!(
        ids,
        vec![0, 1, 3, 7, 11, 45, 48, 50, 61, 70, 127, 191, 192, 221, 255]
    );
}
