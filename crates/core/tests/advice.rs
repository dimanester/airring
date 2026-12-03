//! Channel advice scenarios with hand-built synthetic BSSs.

use airring_core::Mac;
use airring_core::advice::{Advice, Reason, advise};
use airring_core::bss::{Bss, CAP_PRIVACY, Observation};
use airring_core::chan;
use airring_core::ie::build::Builder;
use airring_core::types::{Auth, Band, ChannelWidth, Pmf};

/// A BSS on `band`/`primary` with `width`, heard at `rssi`; `n` makes the
/// BSSID unique (and far from the others, so no grouping).
fn bss(n: u8, band: Band, primary: u16, width: ChannelWidth, rssi: i32) -> Bss {
    bss_with(n, band, primary, width, rssi, |b| b)
}

fn bss_with(
    n: u8,
    band: Band,
    primary: u16,
    width: ChannelWidth,
    rssi: i32,
    extra: impl FnOnce(Builder) -> Builder,
) -> Bss {
    let p = primary as u8;
    let center = |w| {
        chan::segments(band, primary, w, None, None)
            .0
            .unwrap_or(primary) as u8
    };
    let mut ie = Builder::new().ssid(b"n").rates(true);
    if band == Band::G2_4 {
        ie = ie.ds(p);
    }
    ie = match (band, width) {
        (Band::G6, ChannelWidth::W20) => ie.he(Some((p, 0, p, 0))),
        (Band::G6, ChannelWidth::W80) => ie.he(Some((p, 2, center(ChannelWidth::W80), 0))),
        (Band::G6, _) => ie.he(Some((
            p,
            3,
            center(ChannelWidth::W80),
            center(ChannelWidth::W160),
        ))),
        (_, ChannelWidth::W20) => ie.ht(p, 0, 2),
        (Band::G2_4, _) => ie.ht(p, 1, 2),
        (_, ChannelWidth::W40) => {
            let off = if ((primary - 36) / 4).is_multiple_of(2) {
                1
            } else {
                -1
            };
            ie.ht(p, off, 2).vht(0, 0, 0, 2)
        }
        (_, ChannelWidth::W80) => ie.ht(p, 1, 2).vht(1, center(ChannelWidth::W80), 0, 2),
        _ => ie
            .ht(p, 1, 2)
            .vht(1, center(ChannelWidth::W80), center(ChannelWidth::W160), 2),
    };
    let ie = extra(ie.rsn(Auth::Wpa2Personal, false, Pmf::Capable)).finish();
    let o = Observation {
        bssid: [0x00, 0x11, 0x22, n, 0x00, 0x00],
        ssid: b"n".to_vec(),
        phy_type: 0,
        rssi_dbm: rssi,
        link_quality: 50,
        center_khz: chan::center_freq(band, primary).unwrap() * 1000,
        beacon_period: 100,
        capability: 0x0001 | CAP_PRIVACY,
        in_reg_domain: true,
        ie,
        seen_ms: 0,
        connected: false,
    };
    let b = Bss::from_observation(&o).unwrap();
    assert_eq!(
        (b.band, b.channel, b.width),
        (band, primary, width),
        "test helper"
    );
    b
}

fn channels(a: &Advice, band: Band) -> Vec<(u16, ChannelWidth)> {
    a.band(band)
        .unwrap()
        .candidates
        .iter()
        .map(|c| (c.channel, c.width))
        .collect()
}

#[test]
fn empty_air() {
    let a = advise([], None);
    let bands: Vec<Band> = a.bands.iter().map(|b| b.band).collect();
    assert_eq!(
        bands,
        vec![Band::G2_4, Band::G5],
        "no 6 GHz without 6 GHz BSSs"
    );
    let g24 = a.band(Band::G2_4).unwrap();
    assert!(!g24.alt_plan);
    assert_eq!(
        channels(&a, Band::G2_4),
        vec![
            (1, ChannelWidth::W20),
            (6, ChannelWidth::W20),
            (11, ChannelWidth::W20)
        ]
    );
    assert!(
        g24.candidates
            .iter()
            .all(|c| c.score == 0.0 && c.reason == Reason::Free)
    );
    assert_eq!(g24.current, None);
    let g5 = a.band(Band::G5).unwrap();
    // 6 blocks × (one 80 + two 40 + four 20).
    assert_eq!(g5.candidates.len(), 42);
    let best = g5.best().unwrap();
    assert_eq!(
        (best.channel, best.width, best.dfs),
        (36, ChannelWidth::W80, false)
    );
    assert_eq!(best.center, 42);
    assert_eq!(
        g5.best_of_width(ChannelWidth::W20).map(|c| c.channel),
        Some(36)
    );
    // Blocks 52, 100, 116 and 132 are DFS.
    assert_eq!(g5.candidates.iter().filter(|c| c.dfs).count(), 28);
    // Non-DFS first among equal scores.
    let first_dfs = g5.candidates.iter().position(|c| c.dfs).unwrap();
    assert!(g5.candidates[..first_dfs].iter().all(|c| !c.dfs));
    assert!(g5.candidates[first_dfs..].iter().all(|c| c.dfs));
}

#[test]
fn one_strong_neighbor_on_6() {
    let n = bss(1, Band::G2_4, 6, ChannelWidth::W20, -45);
    let a = advise([&n], None);
    let g = a.band(Band::G2_4).unwrap();
    let six = g.candidates.iter().find(|c| c.channel == 6).unwrap();
    assert_eq!(
        six.reason,
        Reason::Strong {
            strong: 1,
            total: 1
        }
    );
    assert!(six.score > 0.8);
    assert_eq!(g.candidates.last().map(|c| c.channel), Some(6));
    assert_eq!(
        g.best().map(|c| (c.channel, c.reason)),
        Some((1, Reason::Free))
    );
    let eleven = g.candidates.iter().find(|c| c.channel == 11).unwrap();
    assert_eq!(eleven.overlapping, 0);
}

#[test]
fn crowded_2g4() {
    let list = [
        bss(1, Band::G2_4, 1, ChannelWidth::W20, -55),
        bss(2, Band::G2_4, 1, ChannelWidth::W20, -62),
        bss(3, Band::G2_4, 2, ChannelWidth::W20, -68),
        bss(4, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(5, Band::G2_4, 6, ChannelWidth::W20, -66),
        bss(6, Band::G2_4, 7, ChannelWidth::W20, -73),
        bss(7, Band::G2_4, 11, ChannelWidth::W20, -86),
        bss(8, Band::G2_4, 11, ChannelWidth::W20, -88),
    ];
    let a = advise(&list, None);
    let g = a.band(Band::G2_4).unwrap();
    let best = g.best().unwrap();
    assert_eq!(best.channel, 11);
    assert_eq!(best.reason, Reason::OnlyWeak { count: 2 });
    assert_eq!(best.strong, 0);
    let one = g.candidates.iter().find(|c| c.channel == 1).unwrap();
    // Channel 2 overlaps channel 1 by 15 of 20 MHz.
    assert_eq!(one.overlapping, 3);
    assert_eq!(
        one.reason,
        Reason::Strong {
            strong: 3,
            total: 3
        }
    );
    // Sorted best first.
    assert!(g.candidates.windows(2).all(|w| w[0].score <= w[1].score));
}

#[test]
fn dfs_only_free() {
    let mut list = Vec::new();
    // Every non-DFS 80 MHz block is taken by a strong AP.
    for (i, ch) in [36u16, 149].into_iter().enumerate() {
        list.push(bss(i as u8 + 1, Band::G5, ch, ChannelWidth::W80, -55));
    }
    // And the DFS block 52–64 too; 100–144 are free.
    list.push(bss(9, Band::G5, 56, ChannelWidth::W80, -60));
    let a = advise(&list, None);
    let g = a.band(Band::G5).unwrap();
    let best = g.best().unwrap();
    assert!(best.dfs);
    assert_eq!(
        (best.channel, best.width, best.reason),
        (100, ChannelWidth::W80, Reason::Free)
    );
    let non_dfs_80: Vec<_> = g
        .candidates
        .iter()
        .filter(|c| !c.dfs && c.width == ChannelWidth::W80)
        .collect();
    assert_eq!(non_dfs_80.len(), 2);
    assert!(
        non_dfs_80
            .iter()
            .all(|c| matches!(c.reason, Reason::Strong { .. }))
    );
    // A 20 MHz candidate inside a busy 80 MHz block still overlaps it.
    let c44 = g
        .candidates
        .iter()
        .find(|c| c.channel == 44 && c.width == ChannelWidth::W20)
        .unwrap();
    assert_eq!(c44.overlapping, 1);
}

#[test]
fn own_network_excluded() {
    // Our router on 6 (and its guest SSID on a virtual BSSID), one weak
    // neighbor on 11.
    let own = bss(1, Band::G2_4, 6, ChannelWidth::W20, -40);
    let mut guest = bss(1, Band::G2_4, 6, ChannelWidth::W20, -41);
    guest.bssid = Mac([0x02, 0x11, 0x22, 1, 0x00, 0x05]);
    guest.group = airring_core::bss::ApGroupId::of(guest.bssid);
    assert_eq!(guest.group, own.group);
    let far = bss(2, Band::G2_4, 11, ChannelWidth::W20, -84);
    let list = [own.clone(), guest, far];

    let with_own = advise(&list, Some(own.bssid));
    let g = with_own.band(Band::G2_4).unwrap();
    assert_eq!(g.current, Some(6));
    let six = g.candidates.iter().find(|c| c.channel == 6).unwrap();
    assert_eq!(six.reason, Reason::Free);
    assert!(six.current);
    assert_eq!(g.current_candidate().map(|c| c.channel), Some(6));
    assert_eq!(with_own.band(Band::G5).unwrap().current, None);

    let without = advise(&list, None);
    let six = without
        .band(Band::G2_4)
        .unwrap()
        .candidates
        .iter()
        .find(|c| c.channel == 6)
        .unwrap();
    assert_eq!(
        six.reason,
        Reason::Strong {
            strong: 2,
            total: 2
        }
    );
    assert!(!six.current);
}

#[test]
fn alternative_plan_and_country() {
    let on13 = bss(1, Band::G2_4, 13, ChannelWidth::W20, -80);
    let a = advise([&on13], None);
    let g = a.band(Band::G2_4).unwrap();
    assert!(g.alt_plan);
    let mut chs: Vec<u16> = g.candidates.iter().map(|c| c.channel).collect();
    chs.sort();
    assert_eq!(chs, vec![1, 5, 6, 9, 11, 13]);
    assert!(
        g.candidates
            .iter()
            .filter(|c| c.alt_plan)
            .all(|c| [5, 9, 13].contains(&c.channel))
    );

    let de = bss_with(2, Band::G2_4, 6, ChannelWidth::W20, -80, |b| {
        b.country(*b"DE")
    });
    assert!(advise([&de], None).band(Band::G2_4).unwrap().alt_plan);
    let us = bss_with(3, Band::G2_4, 6, ChannelWidth::W20, -80, |b| {
        b.country(*b"US")
    });
    assert!(!advise([&us], None).band(Band::G2_4).unwrap().alt_plan);
}

#[test]
fn six_ghz_blocks() {
    let six = bss(1, Band::G6, 37, ChannelWidth::W80, -60);
    let a = advise([&six], None);
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.candidates.len(), 14);
    assert!(
        g.candidates
            .iter()
            .all(|c| c.width == ChannelWidth::W80 && !c.dfs)
    );
    let busy = g.candidates.iter().find(|c| c.channel == 33).unwrap();
    assert_eq!(busy.overlapping, 1);
    assert_eq!(g.best().map(|c| c.channel), Some(1));
}

#[test]
fn bss_load_counts_for_co_channel_aps() {
    let quiet = bss(1, Band::G2_4, 11, ChannelWidth::W20, -80);
    let busy = bss_with(1, Band::G2_4, 11, ChannelWidth::W20, -80, |b| {
        b.bss_load(12, 200)
    });
    let s_quiet = advise([&quiet], None).band(Band::G2_4).unwrap().candidates[..]
        .iter()
        .find(|c| c.channel == 11)
        .unwrap()
        .clone();
    let a = advise([&busy], None);
    let s_busy = a
        .band(Band::G2_4)
        .unwrap()
        .candidates
        .iter()
        .find(|c| c.channel == 11)
        .unwrap();
    assert!(s_busy.score > s_quiet.score + 0.7);
    assert_eq!(
        s_busy.reason,
        Reason::Busy {
            utilization_pct: 78
        }
    );
    assert_eq!(s_quiet.reason, Reason::Overlap { total: 1 });
}
