//! The demo airspace: determinism and plausibility.

use std::collections::BTreeMap;

use airring_core::advice::advise;
use airring_core::bss::{Bss, BssSet};
use airring_core::oui;
use airring_core::synth::{DEMO_OUIS, demo_airspace};
use airring_core::types::{Auth, Band, ChannelWidth, WifiGen};

#[test]
fn deterministic_per_seed() {
    let a = demo_airspace(7);
    assert_eq!(a, demo_airspace(7));
    for t in [0, 5_000, 123_456, 3_600_000] {
        assert_eq!(a.observations(t), demo_airspace(7).observations(t));
    }
    let b = demo_airspace(8);
    assert_ne!(
        a.bss.iter().map(|x| x.bssid).collect::<Vec<_>>(),
        b.bss.iter().map(|x| x.bssid).collect::<Vec<_>>()
    );
    // Asking out of order changes nothing (pure function of time).
    let later = a.observations(50_000);
    let _ = a.observations(10_000);
    assert_eq!(a.observations(50_000), later);
}

#[test]
fn plausible_building() {
    for seed in [1, 7, 42, 2026] {
        let air = demo_airspace(seed);
        let n = air.len();
        assert!((38..=45).contains(&n), "{n}");
        let models: Vec<Bss> = air
            .bss
            .iter()
            .map(|d| {
                let b = Bss::from_observation(&d.observe(0)).expect("every demo BSS parses");
                assert_eq!((b.band, b.channel), (d.band, d.channel), "{seed}");
                assert_eq!(b.width, d.width, "{seed} ch {}", d.channel);
                assert!(b.width_known);
                assert_eq!(b.generation, d.generation, "{seed} ch {}", d.channel);
                b
            })
            .collect();
        let per_band = |band| models.iter().filter(|b| b.band == band).count();
        assert!(per_band(Band::G2_4) >= 18, "{}", per_band(Band::G2_4));
        assert!(per_band(Band::G5) >= 14, "{}", per_band(Band::G5));
        assert!((2..=5).contains(&per_band(Band::G6)));
        let count = |f: &dyn Fn(&Bss) -> bool| models.iter().filter(|b| f(b)).count();
        assert_eq!(count(&|b| b.connected), 1);
        assert_eq!(count(&|b| b.hidden), 3);
        assert_eq!(count(&|b| b.security.auth == Auth::Open), 1);
        assert_eq!(count(&|b| b.security.auth == Auth::Wep), 1);
        assert!(count(&|b| b.security.auth == Auth::Wpa3Personal && !b.security.transition) >= 1);
        assert!(count(&|b| b.security.auth == Auth::Wpa3Personal && b.security.transition) >= 1);
        assert!(count(&|b| b.security.auth == Auth::Owe) >= 1);
        assert!(count(&|b| b.security.auth == Auth::Wpa2Enterprise) >= 1);
        assert!(count(&|b| b.local_admin) >= 4);
        assert_eq!(
            count(&|b| b.generation == WifiGen::Wifi7 && b.width == ChannelWidth::W320),
            1
        );
        assert!(count(&|b| b.channel == 13) >= 1);
        assert!(count(&|b| b.bss_load.is_some()) >= 5);
        assert!(count(&|b| b.vendor.is_some()) >= 30);
        for b in &models {
            assert!(b.ssid.len() <= 32);
            if !b.hidden {
                assert!(b.ssid.is_ascii(), "invented SSIDs are ASCII");
            }
        }
        // Multi-SSID physical APs.
        let mut set = BssSet::new();
        set.merge(&air.observations(0), 0);
        let groups = set.groups();
        assert!(groups.iter().filter(|g| g.members.len() >= 3).count() >= 3);
        assert!(groups.iter().any(|g| g.members.len() >= 5));
        // The connected network's advice excludes its own AP.
        let own = air.connected().map(|d| d.bssid);
        let adv = advise(set.iter(), own);
        assert!(adv.band(Band::G6).is_some());
        assert_eq!(adv.band(Band::G5).and_then(|b| b.current), Some(44));
    }
}

#[test]
fn demo_ouis_match_the_ieee_table() {
    for (prefix, fragment) in DEMO_OUIS {
        let m = airring_core::Mac([prefix[0], prefix[1], prefix[2], 0x12, 0x34, 0x56]);
        let v = oui::vendor(m).unwrap_or_else(|| panic!("{prefix:02X?}"));
        assert!(v.contains(fragment), "{prefix:02X?}: {v}");
    }
}

#[test]
fn walks_misses_and_the_flaky_extender() {
    let air = demo_airspace(3);
    let mut set = BssSet::new();
    let mut seen: BTreeMap<_, Vec<(u64, i32)>> = BTreeMap::new();
    let flaky: Vec<_> = air
        .bss
        .iter()
        .filter(|b| b.flaky)
        .map(|b| b.bssid)
        .collect();
    assert_eq!(flaky.len(), 2);
    let mut flaky_timeline = Vec::new();
    let mut scans_with_misses = 0;
    for step in 0..=120u64 {
        let t = step * 5000;
        let obs = air.observations(t);
        if obs.len() + 2 < air.len() {
            scans_with_misses += 1;
        }
        set.merge(&obs, t);
        for o in &obs {
            seen.entry(o.bssid).or_default().push((step, o.rssi_dbm));
        }
        flaky_timeline.push(set.get(flaky[0]).map(|b| b.stale));
    }
    // Present until 115 s, stale from 120 s, dropped after 60 s stale,
    // back at 200 s.
    assert_eq!(flaky_timeline[23], Some(false));
    assert_eq!(flaky_timeline[24], Some(true));
    assert_eq!(flaky_timeline[35], Some(true));
    assert_eq!(flaky_timeline[36], None);
    assert_eq!(flaky_timeline[40], Some(false));
    assert_eq!(flaky_timeline[24 + 48], Some(true), "second cycle");
    assert!(scans_with_misses > 10, "weak BSSs are sometimes missed");
    // Slow walks: consecutive scans differ by a few dB, and levels move.
    for levels in seen.values() {
        for w in levels.windows(2) {
            if w[1].0 == w[0].0 + 1 {
                assert!((w[0].1 - w[1].1).abs() <= 7, "{w:?}");
            }
        }
    }
    let moving = seen
        .values()
        .filter(|l| {
            let max = l.iter().map(|x| x.1).max().unwrap();
            let min = l.iter().map(|x| x.1).min().unwrap();
            max - min >= 4
        })
        .count();
    assert!(moving * 2 > seen.len(), "{moving} of {}", seen.len());
}
