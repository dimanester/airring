//! `bss` end to end: observations with synthetic element blobs (built with
//! `ie::build::Builder`) through `Bss::from_observation`, and the merge,
//! stale and grouping rules of `BssSet`. All data is synthetic.

use airring_core::Mac;
use airring_core::bss::{ApGroupId, Bss, BssSet, CAP_PRIVACY, DEFAULT_STALE_MS, Observation, phy};
use airring_core::ie::build::Builder;
use airring_core::types::{Auth, Band, ChannelWidth, FreqRange, Pmf, WifiGen};

/// An observation of `bssid` on `freq_mhz` with the given elements.
fn obs(bssid: [u8; 6], ssid: &[u8], freq_mhz: u32, ie: Vec<u8>) -> Observation {
    Observation {
        bssid,
        ssid: ssid.to_vec(),
        phy_type: phy::UNKNOWN,
        rssi_dbm: -60,
        link_quality: 80,
        center_khz: freq_mhz * 1000,
        beacon_period: 100,
        capability: 0x0001 | CAP_PRIVACY,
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

const TPLINK: [u8; 3] = [0x50, 0xC7, 0xBF];

fn mac(oui: [u8; 3], tail: [u8; 3]) -> [u8; 6] {
    [oui[0], oui[1], oui[2], tail[0], tail[1], tail[2]]
}

#[test]
fn wifi4_2g4_wpa2() {
    let ie = Builder::new()
        .ssid(b"Flat-12")
        .rates(true)
        .ds(6)
        .ht(6, 0, 2)
        .rsn(Auth::Wpa2Personal, false, Pmf::Capable)
        .finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [1, 2, 0x30]), b"Flat-12", 2437, ie)).unwrap();
    assert_eq!((b.band, b.channel, b.center_mhz), (Band::G2_4, 6, 2437));
    assert_eq!((b.width, b.width_known), (ChannelWidth::W20, true));
    assert_eq!(b.ranges, vec![range(2427, 2447)]);
    assert_eq!(b.security.auth, Auth::Wpa2Personal);
    assert!(!b.security.transition);
    assert_eq!(b.generation, WifiGen::Wifi4);
    assert_eq!(b.ssid_display.as_deref(), Some("Flat-12"));
    assert!(!b.hidden);
    assert_eq!(b.max_streams, Some(2));
    assert!(b.vendor.is_some_and(|v| v.starts_with("TP-LINK")));
    assert!(!b.local_admin);
    assert!(!b.stale);
}

#[test]
fn wifi6_5g_80_transition() {
    let ie = Builder::new()
        .ssid(b"Flat-12")
        .rates(true)
        .ht(44, 1, 2)
        .vht(1, 42, 0, 2)
        .he(None)
        .rsn(Auth::Wpa3Personal, true, Pmf::Capable)
        .country(*b"UA")
        .bss_load(7, 64)
        .finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [1, 2, 0x31]), b"Flat-12", 5220, ie)).unwrap();
    assert_eq!((b.band, b.channel), (Band::G5, 44));
    assert_eq!(
        (b.width, b.width_known, b.seg0),
        (ChannelWidth::W80, true, Some(42))
    );
    assert_eq!(b.ranges, vec![range(5170, 5250)]);
    assert_eq!(b.security.auth, Auth::Wpa3Personal);
    assert!(b.security.transition);
    assert_eq!(b.generation, WifiGen::Wifi6);
    assert_eq!(b.country, Some(*b"UA"));
    let load = b.bss_load.unwrap();
    assert_eq!((load.stations, load.utilization), (7, 64));
    assert_eq!(b.occupied_mhz(), 80);
    assert_eq!(b.overlap_mhz(range(5240, 5260)), 10);
}

#[test]
fn wifi7_6g_320() {
    let ie = Builder::new()
        .ssid(b"Tower")
        .he(Some((37, 3, 39, 47)))
        .eht(4, 47, 31)
        .rsn(Auth::Wpa3Personal, false, Pmf::Required)
        .finish();
    // 6 GHz channel 37: 5950 + 5 * 37 = 6135 MHz.
    let b = Bss::from_observation(&obs(mac(TPLINK, [9, 9, 0x90]), b"Tower", 6135, ie)).unwrap();
    assert_eq!((b.band, b.channel), (Band::G6, 37));
    assert_eq!((b.width, b.width_known), (ChannelWidth::W320, true));
    // 320 MHz centered on channel 31 (6105 MHz).
    assert_eq!(b.ranges, vec![range(5945, 6265)]);
    assert_eq!(b.generation, WifiGen::Wifi7);
    assert_eq!(b.security.pmf, Pmf::Required);
}

#[test]
fn wifi6e_160_and_phy_fallback() {
    let ie = Builder::new()
        .ssid(b"Loft")
        .he(Some((69, 3, 71, 79)))
        .rsn(Auth::Wpa3Personal, false, Pmf::Required)
        .finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [9, 9, 0xA0]), b"Loft", 6295, ie)).unwrap();
    assert_eq!(
        (b.band, b.channel, b.width),
        (Band::G6, 69, ChannelWidth::W160)
    );
    assert_eq!(b.generation, WifiGen::Wifi6E);
    // A driver that passes no HT/VHT/HE elements: the PHY type still tells
    // the generation, the width stays unknown.
    let mut o = obs(mac(TPLINK, [9, 9, 0xB0]), b"Bare", 5180, Vec::new());
    o.phy_type = phy::HE;
    let b = Bss::from_observation(&o).unwrap();
    assert_eq!(b.generation, WifiGen::Wifi6);
    assert_eq!((b.width, b.width_known), (ChannelWidth::W20, false));
}

#[test]
fn legacy_wep_dsss_and_open() {
    let ie = Builder::new().ssid(b"old").rates(false).ds(3).finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [3, 3, 0x30]), b"old", 2422, ie)).unwrap();
    assert_eq!(b.generation, WifiGen::Legacy);
    assert_eq!(b.security.auth, Auth::Wep);
    // 802.11b: the 22 MHz DSSS mask.
    assert_eq!(b.ranges, vec![range(2411, 2433)]);
    let ie = Builder::new()
        .ssid(b"cafe")
        .rates(true)
        .ds(11)
        .ht(11, 0, 1)
        .finish();
    let mut o = obs(mac(TPLINK, [3, 3, 0x40]), b"cafe", 2462, ie);
    o.capability = 0x0001;
    let b = Bss::from_observation(&o).unwrap();
    assert_eq!(b.security.auth, Auth::Open);
}

#[test]
fn hidden_and_odd_ssids() {
    let ie = Builder::new().ssid(&[0; 8]).rates(true).ds(1).finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [4, 4, 0x40]), b"", 2412, ie)).unwrap();
    assert!(b.hidden);
    assert_eq!(b.ssid_display, None);
    assert_eq!(b.ssid_or("<hidden>"), "<hidden>");
    // The OS gave no SSID but the element has one.
    let ie = Builder::new().ssid(b"FromIe").rates(true).ds(1).finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [4, 4, 0x50]), b"", 2412, ie)).unwrap();
    assert_eq!(b.ssid, b"FromIe");
    assert!(!b.hidden);
    // Invalid UTF-8 is escaped for display, kept raw.
    let raw = b"caf\xE9";
    let b = Bss::from_observation(&obs(mac(TPLINK, [4, 4, 0x60]), raw, 2412, Vec::new())).unwrap();
    assert_eq!(b.ssid, raw);
    assert_eq!(b.ssid_display.as_deref(), Some("caf\\xE9"));
    // An over-long OS SSID is cut to 32 bytes.
    let long = [b'x'; 40];
    let b =
        Bss::from_observation(&obs(mac(TPLINK, [4, 4, 0x70]), &long, 2412, Vec::new())).unwrap();
    assert_eq!(b.ssid.len(), 32);
}

#[test]
fn frequencies_and_misc() {
    // 60 GHz and nonsense frequencies are outside every band.
    assert!(
        Bss::from_observation(&obs(mac(TPLINK, [5, 5, 0]), b"x", 58_320, Vec::new())).is_none()
    );
    assert!(Bss::from_observation(&obs(mac(TPLINK, [5, 5, 0]), b"x", 0, Vec::new())).is_none());
    // A center off the channel grid falls back to the DS channel.
    let ie = Builder::new().ssid(b"x").rates(true).ds(1).finish();
    let b = Bss::from_observation(&obs(mac(TPLINK, [5, 5, 1]), b"x", 2413, ie)).unwrap();
    assert_eq!((b.band, b.channel), (Band::G2_4, 1));
    // Locally administered BSSID: no vendor, flagged.
    let mut o = obs([0x52, 0xC7, 0xBF, 5, 5, 2], b"x", 2412, Vec::new());
    o.link_quality = 250;
    let b = Bss::from_observation(&o).unwrap();
    assert!(b.local_admin);
    assert_eq!(b.vendor, None);
    assert_eq!(b.link_quality, 100);
    assert_eq!(b.age_ms(5000), 5000);
    assert_eq!(b.span(), Some(range(2402, 2422)));
}

/// A plain 2.4 GHz observation for merge tests.
fn simple(last: u8, seen_ms: u64, rssi: i32, connected: bool) -> Observation {
    let mut o = obs(
        mac(TPLINK, [0x10, 0x20, last]),
        b"Net",
        2412,
        Builder::new().ssid(b"Net").rates(true).ds(1).finish(),
    );
    o.seen_ms = seen_ms;
    o.rssi_dbm = rssi;
    o.connected = connected;
    o
}

fn m(last: u8) -> Mac {
    Mac(mac(TPLINK, [0x10, 0x20, last]))
}

#[test]
fn merge_replace_stale_drop() {
    let mut set = BssSet::new();
    assert_eq!(set.stale_ms(), DEFAULT_STALE_MS);
    let r = set.merge(
        &[simple(0x01, 0, -50, true), simple(0x02, 0, -70, false)],
        0,
    );
    assert_eq!((r.added, r.updated, r.rejected, r.went_stale), (2, 0, 0, 0));
    assert_eq!(set.connected().map(|b| b.bssid), Some(m(0x01)));

    // Second scan: only 0x01, now weaker and no longer connected; 0x02
    // connected elsewhere is gone.
    let r = set.merge(&[simple(0x01, 5000, -55, false)], 5000);
    assert_eq!((r.added, r.updated, r.went_stale), (0, 1, 1));
    let a = set.get(m(0x01)).unwrap();
    assert_eq!(
        (a.first_seen_ms, a.last_seen_ms, a.rssi_dbm),
        (0, 5000, -55)
    );
    assert!(!a.connected && !a.stale);
    let b = set.get(m(0x02)).unwrap();
    assert!(b.stale);
    assert_eq!(set.counts().g2_4, 1, "stale entries are not counted");
    assert_eq!(set.len(), 2);
    assert_eq!(set.live().count(), 1);
    assert_eq!(set.connected(), None);

    // 0x02 comes back before its stale age: same first_seen.
    set.merge(&[simple(0x02, 30_000, -71, true)], 30_000);
    let b = set.get(m(0x02)).unwrap();
    assert!(!b.stale && b.connected);
    assert_eq!(b.first_seen_ms, 0);
    assert!(set.get(m(0x01)).unwrap().stale);

    // Nothing heard for long: 0x01 (last 5 s) is dropped at 65.001 s,
    // 0x02 (last 30 s) survives until 90 s.
    let r = set.merge(&[], 65_001);
    assert_eq!(r.dropped, vec![m(0x01)]);
    assert_eq!(set.len(), 1);
    assert!(!set.get(m(0x02)).unwrap().connected);
    let r = set.merge(&[], 90_000);
    assert!(r.dropped.is_empty(), "exactly stale_ms old is kept");
    let r = set.merge(&[], 90_001);
    assert_eq!(r.dropped, vec![m(0x02)]);
    assert!(set.is_empty());
}

#[test]
fn merge_details() {
    let mut set = BssSet::with_stale_ms(1000);
    // Duplicates in one scan: the later-heard one wins, then the later
    // one in the list.
    let r = set.merge(
        &[
            simple(0x05, 200, -40, false),
            simple(0x05, 100, -90, false),
            simple(0x04, 100, -61, false),
            simple(0x04, 100, -62, false),
        ],
        200,
    );
    assert_eq!(r.added, 2);
    assert_eq!(set.get(m(0x05)).unwrap().rssi_dbm, -40);
    assert_eq!(set.get(m(0x04)).unwrap().rssi_dbm, -62);
    // Out-of-band observations are rejected.
    let mut bad = simple(0x06, 300, -50, false);
    bad.center_khz = 900_000;
    let r = set.merge(&[bad], 300);
    assert_eq!(r.rejected, 1);
    // Iteration is ascending by BSSID whatever the scan order.
    set.merge(
        &[
            simple(0x09, 400, -50, false),
            simple(0x03, 400, -50, false),
            simple(0x07, 400, -50, false),
        ],
        400,
    );
    let order: Vec<Mac> = set.iter().map(|b| b.bssid).collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    set.set_stale_ms(10);
    let r = set.merge(&[simple(0x09, 500, -50, false)], 500);
    assert_eq!(r.dropped.len(), 4);
    set.clear();
    assert!(set.is_empty());
}

#[test]
fn physical_ap_grouping() {
    let base = [0x50, 0xC7, 0xBF, 0x44, 0x55, 0x60];
    let radio5 = [0x50, 0xC7, 0xBF, 0x44, 0x55, 0x61];
    let guest = [0x52, 0xC7, 0xBF, 0x44, 0x55, 0x60];
    let neighbor = [0x50, 0xC7, 0xBF, 0x44, 0x55, 0x70];
    let hotspot = [0x9A, 0x11, 0x22, 0x33, 0x44, 0x50];
    let mut list = Vec::new();
    for (bssid, ssid, f) in [
        (base, &b"Home"[..], 2437),
        (radio5, &b"Home"[..], 5220),
        (guest, &b"Home-Guest"[..], 2437),
        (neighbor, &b"Other"[..], 2412),
        (hotspot, &b"Phone"[..], 5745),
    ] {
        list.push(obs(bssid, ssid, f, Vec::new()));
    }
    let mut set = BssSet::new();
    set.merge(&list, 0);
    let g = set.get(Mac(base)).unwrap().group;
    assert_eq!(set.get(Mac(radio5)).unwrap().group, g);
    assert_eq!(set.get(Mac(guest)).unwrap().group, g);
    assert_ne!(set.get(Mac(neighbor)).unwrap().group, g);
    assert_eq!(g, ApGroupId::of(Mac(guest)));
    let sib: Vec<Mac> = set.siblings(Mac(base)).map(|b| b.bssid).collect();
    assert_eq!(sib, vec![Mac(radio5), Mac(guest)]);
    let groups = set.groups();
    assert_eq!(groups.len(), 3);
    let home = groups.iter().find(|x| x.id == g).unwrap();
    assert_eq!(home.members.len(), 3);
    assert!(home.vendor.is_some_and(|v| v.starts_with("TP-LINK")));
    // The guest BSSID is locally administered but borrows the radio's
    // vendor through the group.
    assert_eq!(set.get(Mac(guest)).unwrap().vendor, None);
    assert!(set.group_vendor(Mac(guest)).is_some());
    assert_eq!(set.group_vendor(Mac(hotspot)), None);
    // Group ids are deterministic: a new set from the scan in another
    // order gives the same groups.
    let mut rev = list.clone();
    rev.reverse();
    let mut set2 = BssSet::new();
    set2.merge(&rev, 0);
    assert_eq!(set2.groups(), groups);
    let counts = set.counts();
    assert_eq!(
        (counts.g2_4, counts.g5, counts.g6, counts.total()),
        (3, 2, 0, 5)
    );
}
