//! Regressions from the adversarial review of `airring-core` (M1): rate
//! classification, band-edge clipping, the 320-2 grid, hidden networks
//! that reveal their name, the current advice candidate for widths no
//! candidate has, and per-element-type parser checks. All data is
//! synthetic.

use airring_core::advice::advise;
use airring_core::bss::{BssSet, CAP_PRIVACY, Observation};
use airring_core::chan;
use airring_core::ie::{self, build::Builder};
use airring_core::types::{Auth, Band, ChannelWidth, FreqRange, Pmf};

fn r(lo_mhz: u32, hi_mhz: u32) -> FreqRange {
    FreqRange { lo_mhz, hi_mhz }
}

fn obs(last: u8, ssid: &[u8], freq_mhz: u32, ie: Vec<u8>, seen_ms: u64) -> Observation {
    Observation {
        bssid: [0x00, 0x11, 0x22, 0x33, 0x44, last],
        ssid: ssid.to_vec(),
        phy_type: 0,
        rssi_dbm: -60,
        link_quality: 80,
        center_khz: freq_mhz * 1000,
        beacon_period: 100,
        capability: 0x0001 | CAP_PRIVACY,
        in_reg_domain: true,
        ie,
        seen_ms,
        connected: false,
    }
}

#[test]
fn ofdm_rates_below_11_mbps_are_not_dsss() {
    // 1, 2, 5.5, 11 Mb/s plus OFDM 6 and 9 Mb/s: an 802.11g BSS.
    let s = ie::parse(
        &Builder::new()
            .raw(1, &[0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12])
            .finish(),
    );
    assert!(s.has_rates && !s.only_dsss_rates);
    let l = s.layout(Band::G2_4, 6);
    assert!(!l.dsss);
    assert_eq!(l.ranges, vec![r(2427, 2447)]);
    // Only DSSS/CCK (and PBCC 22 Mb/s) rates: 802.11b, 22 MHz mask.
    let s = ie::parse(
        &Builder::new()
            .raw(1, &[0x82, 0x84, 0x8B, 0x96, 0x2C])
            .finish(),
    );
    assert!(s.only_dsss_rates);
    assert_eq!(s.layout(Band::G2_4, 6).ranges, vec![r(2426, 2448)]);
}

#[test]
fn ranges_are_clipped_to_the_band() {
    // 2.4 GHz channel 13 with the secondary above (not allowed anywhere):
    // the AP's claim is kept but drawn inside the band.
    let s = ie::parse(&Builder::new().rates(true).ht(13, 1, 2).finish());
    let l = s.layout(Band::G2_4, 13);
    assert_eq!(l.width, ChannelWidth::W40);
    assert_eq!(l.ranges, vec![r(2462, 2500)]);
    for band in Band::ALL {
        let edges = chan::band_range(band);
        for &p in chan::channels(band) {
            for w in [
                ChannelWidth::W20,
                ChannelWidth::W40,
                ChannelWidth::W80,
                ChannelWidth::W160,
                ChannelWidth::W80p80,
                ChannelWidth::W320,
            ] {
                for seg in [None, Some(p + 2), Some(p.saturating_sub(2)), Some(250)] {
                    for x in chan::ranges(band, p, w, seg, Some(250), true) {
                        assert!(edges.lo_mhz <= x.lo_mhz && x.lo_mhz < x.hi_mhz);
                        assert!(x.hi_mhz <= edges.hi_mhz, "{band:?} {p} {w:?} {x:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn six_ghz_320_grids() {
    // 320-1 (centers 31/95/159) by default, 320-2 (191) where 320-1 would
    // leave the band.
    assert_eq!(
        chan::segments(Band::G6, 37, ChannelWidth::W320, None, None),
        (Some(31), None)
    );
    assert_eq!(
        chan::ranges(Band::G6, 197, ChannelWidth::W320, None, None, false),
        vec![r(6745, 7065)]
    );
    // EHT says 320-2 explicitly: CCFS1 = 63 around primary 37.
    let s = ie::parse(
        &Builder::new()
            .he(Some((37, 3, 39, 47)))
            .eht(4, 47, 63)
            .finish(),
    );
    let l = s.layout(Band::G6, 37);
    assert_eq!((l.width, l.seg0), (ChannelWidth::W320, Some(63)));
    assert_eq!(l.ranges, vec![r(6105, 6425)]);
}

#[test]
fn vht_160_and_80p80_segment_semantics() {
    // New signaling: width 1, CCFS0 = 80 MHz with the primary, CCFS1 =
    // 160 MHz center. The primary may sit in either 80 MHz half.
    for (primary, ccfs0) in [(36u16, 42u8), (48, 42), (52, 58), (64, 58)] {
        let s = ie::parse(
            &Builder::new()
                .ht(primary as u8, 1, 2)
                .vht(1, ccfs0, 50, 2)
                .finish(),
        );
        let l = s.layout(Band::G5, primary);
        assert_eq!(
            (l.width, l.seg0, l.seg1),
            (ChannelWidth::W160, Some(50), None)
        );
        assert_eq!(l.ranges, vec![r(5170, 5330)]);
    }
    // 80+80 with the primary in the upper segment: segments swapped.
    let s = ie::parse(&Builder::new().ht(157, 1, 2).vht(1, 155, 42, 2).finish());
    let l = s.layout(Band::G5, 157);
    assert_eq!(
        (l.width, l.seg0, l.seg1),
        (ChannelWidth::W80p80, Some(155), Some(42))
    );
    // Deprecated width 2: CCFS0 is the 160 MHz center.
    let s = ie::parse(&Builder::new().ht(100, 1, 2).vht(2, 114, 0, 2).finish());
    assert_eq!(s.layout(Band::G5, 100).ranges, vec![r(5490, 5650)]);
}

#[test]
fn eht_with_disabled_subchannels_parses() {
    let s = ie::parse(
        &Builder::new()
            .ext_raw(106, &[0x03, 0x11, 0x11, 0x11, 0x11, 3, 15, 15, 0x02, 0x00])
            .finish(),
    );
    let e = s.eht.expect("EHT Operation Information");
    assert_eq!((e.width, e.ccfs0, e.ccfs1), (3, 15, 15));
    // Parameters bit 0 clear: no operation information, presence only.
    let s = ie::parse(
        &Builder::new()
            .ext_raw(106, &[0x00, 0x11, 0x11, 0x11, 0x11])
            .finish(),
    );
    assert!(s.has_eht && s.eht.is_none());
}

#[test]
fn hidden_network_keeps_a_revealed_name() {
    let blob = || Builder::new().ssid(b"").rates(true).ds(6).finish();
    let mut set = BssSet::new();
    let mac = airring_core::Mac([0x00, 0x11, 0x22, 0x33, 0x44, 0x01]);
    // Beacon: hidden.
    set.merge(&[obs(1, b"", 2437, blob(), 0)], 0);
    let b = set.get(mac).expect("entry");
    assert!(b.hidden && b.ssid_display.is_none());
    // Probe response: the name.
    set.merge(&[obs(1, b"Attic", 2437, blob(), 5_000)], 5_000);
    let b = set.get(mac).expect("entry");
    assert!(b.hidden);
    assert_eq!(b.ssid_display.as_deref(), Some("Attic"));
    // Beacon again: the name stays, so the table does not flicker.
    set.merge(&[obs(1, b"\0\0\0\0\0", 2437, blob(), 10_000)], 10_000);
    let b = set.get(mac).expect("entry");
    assert!(b.hidden);
    assert_eq!(b.ssid.as_slice(), b"Attic");
    assert_eq!(b.ssid_display.as_deref(), Some("Attic"));
    // A visible network never becomes hidden by itself.
    set.merge(&[obs(2, b"Floor", 2412, blob(), 15_000)], 15_000);
    let other = airring_core::Mac([0x00, 0x11, 0x22, 0x33, 0x44, 0x02]);
    assert!(!set.get(other).expect("entry").hidden);
}

#[test]
fn same_bssid_on_two_bands_in_one_scan() {
    // A BSSID listed twice (the AP moved channel; the cached entry is
    // older): the later-heard one wins, wherever it is.
    let ie5 = Builder::new().ssid(b"n").rates(true).ht(36, 0, 2).finish();
    let ie2 = Builder::new().ssid(b"n").rates(true).ds(1).finish();
    let mut set = BssSet::new();
    let rep = set.merge(
        &[
            obs(3, b"n", 5180, ie5.clone(), 900),
            obs(3, b"n", 2412, ie2.clone(), 100),
        ],
        1_000,
    );
    assert_eq!((rep.added, set.len()), (1, 1));
    let b = set.iter().next().expect("entry");
    assert_eq!((b.band, b.channel), (Band::G5, 36));
}

#[test]
fn current_candidate_for_a_width_without_candidates() {
    // Own BSS on 2.4 GHz channel 6 at 40 MHz: only 20 MHz candidates
    // exist there, so channel 6 is the current one.
    let ie = Builder::new()
        .ssid(b"own")
        .rates(true)
        .ds(6)
        .ht(6, 1, 2)
        .rsn(Auth::Wpa2Personal, false, Pmf::Capable)
        .finish();
    let mut o = obs(4, b"own", 2437, ie, 0);
    o.connected = true;
    let own = airring_core::bss::Bss::from_observation(&o).expect("bss");
    assert_eq!(own.width, ChannelWidth::W40);
    let a = advise([&own], Some(own.bssid));
    let band = a.band(Band::G2_4).expect("2.4 GHz advice");
    let cur = band.current_candidate().expect("current");
    assert_eq!((cur.channel, cur.width), (6, ChannelWidth::W20));
    assert_eq!(band.candidates.iter().filter(|c| c.current).count(), 1);
}

#[test]
fn oui_spot_checks() {
    use airring_core::{Mac, oui};
    for (prefix, want) in [
        ([0x50, 0xC7, 0xBF], "TP-LINK"),
        ([0x00, 0x03, 0x93], "Apple"),
        ([0x4C, 0x5E, 0x0C], "Routerboard"),
        ([0x00, 0x50, 0xF2], "MICROSOFT"),
    ] {
        let mac = Mac([prefix[0], prefix[1], prefix[2], 0x12, 0x34, 0x56]);
        let v = oui::vendor(mac).map(oui::short_vendor).unwrap_or("-");
        eprintln!("{prefix:02X?} -> {v}");
        assert!(
            v.to_ascii_uppercase().contains(&want.to_ascii_uppercase()),
            "{v}"
        );
        // The same address with the locally administered bit: no vendor.
        let la = Mac([prefix[0] | 0x02, prefix[1], prefix[2], 0x12, 0x34, 0x56]);
        assert_eq!(oui::vendor(la), None);
    }
    assert_eq!(oui::vendor(Mac::BROADCAST), None);
    assert_eq!(oui::vendor(Mac::ZERO), None);
}
