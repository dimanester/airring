//! Channel advice scenarios with hand-built synthetic BSSs.

use airring_core::Mac;
use airring_core::advice::{Advice, Candidate, Reason, Verdict, advise};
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
    assert_eq!(a.verdict, Verdict::NotConnected);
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
    assert_eq!(g24.own, None);
    let g5 = a.band(Band::G5).unwrap();
    // 6 blocks × (one 80 + two 40 + four 20).
    assert_eq!(g5.candidates.len(), 42);
    assert_eq!(g5.width, ChannelWidth::W80);
    assert_eq!(g5.ranked_len(), 6);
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
    // The 80 MHz options first, non-DFS before DFS among equal scores.
    let ranked: Vec<(u16, bool)> = g5.candidates[..6]
        .iter()
        .map(|c| (c.channel, c.dfs))
        .collect();
    assert_eq!(
        ranked,
        vec![
            (36, false),
            (149, false),
            (52, true),
            (100, true),
            (116, true),
            (132, true)
        ]
    );
    assert!(
        g5.candidates[6..]
            .iter()
            .all(|c| c.width != ChannelWidth::W80)
    );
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
    // Nothing says the whole band is open: U-NII-5 only (channels 1–93,
    // what Europe and Ukraine allow).
    let six = bss(1, Band::G6, 37, ChannelWidth::W80, -60);
    let a = advise([&six], None);
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.candidates.len(), 6);
    assert!(g.candidates.iter().all(|c| c.range.hi_mhz <= 6425), "{g:?}");
    let de = bss_with(2, Band::G6, 37, ChannelWidth::W80, -60, |b| {
        b.country(*b"DE")
    });
    assert_eq!(
        advise([&de], None).band(Band::G6).unwrap().candidates.len(),
        6
    );
    // A network heard above U-NII-5 shows the band is open there.
    let high = bss(3, Band::G6, 101, ChannelWidth::W80, -80);
    let a = advise([&six, &high], None);
    assert_eq!(a.band(Band::G6).unwrap().candidates.len(), 14);
    // So does a country that opens the whole band.
    let six = bss_with(1, Band::G6, 37, ChannelWidth::W80, -60, |b| {
        b.country(*b"US")
    });
    let a = advise([&six], None);
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.candidates.len(), 14);
    assert_eq!(g.width, ChannelWidth::W80);
    assert!(
        g.candidates
            .iter()
            .all(|c| c.width == ChannelWidth::W80 && !c.dfs && c.psc)
    );
    // The primary of each block is its PSC channel.
    let mut chs: Vec<u16> = g.candidates.iter().map(|c| c.channel).collect();
    chs.sort();
    assert_eq!(chs.first(), Some(&5));
    assert_eq!(chs.get(1), Some(&21));
    assert!(chs.iter().all(|&c| (c - 5) % 16 == 0));
    let busy = g.candidates.iter().find(|c| c.channel == 37).unwrap();
    assert_eq!((busy.overlapping, busy.center), (1, 39));
    assert_eq!(g.best().map(|c| c.channel), Some(5));
}

#[test]
fn six_ghz_follows_the_own_width() {
    // Own network on 6 GHz at 20 MHz (in a country with the whole band):
    // 20 MHz PSC channels are ranked.
    let us = |b: Builder| b.country(*b"US");
    let own = bss_with(1, Band::G6, 53, ChannelWidth::W20, -45, us);
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.width, ChannelWidth::W20);
    assert_eq!(g.ranked_len(), 14);
    assert!(
        g.candidates[..14]
            .iter()
            .all(|c| c.width == ChannelWidth::W20
                && airring_core::advice::is_psc(Band::G6, c.channel))
    );
    // Own at 160 MHz: the 160 MHz blocks lead, PSC primaries.
    let own = bss_with(2, Band::G6, 37, ChannelWidth::W160, -45, us);
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.width, ChannelWidth::W160);
    assert_eq!(g.ranked_len(), 7);
    assert!(g.candidates[..7].iter().all(|c| c.psc));
    assert_eq!(a.verdict, Verdict::Fine);
    // Without the country: the three 160 MHz blocks of U-NII-5.
    let own = bss(2, Band::G6, 37, ChannelWidth::W160, -45);
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G6).unwrap();
    assert_eq!(g.ranked_len(), 3);
    assert!(g.candidates.iter().all(|c| c.range.hi_mhz <= 6425));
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

/// The 2.4 GHz candidate on `ch`.
fn cand(a: &Advice, band: Band, ch: u16, w: ChannelWidth) -> Candidate {
    a.band(band)
        .unwrap()
        .candidates
        .iter()
        .find(|c| c.channel == ch && c.width == w)
        .unwrap()
        .clone()
}

#[test]
fn twelve_thirteen_only_when_twice_as_quiet() {
    // A far AP on 13 brings in the 1/5/9/13 plan; 1, 6 and 11 are a bit
    // busy, 13 is quieter but not by half: 1/6/11 stay first.
    let list = [
        bss(1, Band::G2_4, 13, ChannelWidth::W20, -85),
        bss(2, Band::G2_4, 1, ChannelWidth::W20, -72),
        bss(3, Band::G2_4, 6, ChannelWidth::W20, -72),
        bss(4, Band::G2_4, 11, ChannelWidth::W20, -72),
    ];
    let a = advise(&list, None);
    let g = a.band(Band::G2_4).unwrap();
    assert!(g.alt_plan);
    let c13 = cand(&a, Band::G2_4, 13, ChannelWidth::W20);
    let c11 = cand(&a, Band::G2_4, 11, ChannelWidth::W20);
    assert!(c13.limited_clients && c13.alt_plan);
    assert!(c13.score < c11.score, "13 is quieter in raw terms");
    let best = g.best().unwrap();
    assert!(!best.alt_plan && !best.limited_clients);
    assert!([1, 6, 11].contains(&best.channel));
    let pos = |ch: u16| g.candidates.iter().position(|c| c.channel == ch).unwrap();
    assert!(pos(13) > pos(1) && pos(13) > pos(6) && pos(13) > pos(11));
    // 5 and 9 belong to the plan but do not limit clients.
    let c5 = cand(&a, Band::G2_4, 5, ChannelWidth::W20);
    assert!(c5.alt_plan && !c5.limited_clients);

    // Now 1/6/11 are all crowded (9 too, which half-covers 11) and 13 is
    // nearly free: more than twice as quiet, so it ranks right after the
    // best channel every device sees, flagged, but never first (devices
    // set to US rules would lose the network), and no verdict suggests it.
    let list = [
        bss(1, Band::G2_4, 13, ChannelWidth::W20, -85),
        bss(2, Band::G2_4, 1, ChannelWidth::W20, -50),
        bss(3, Band::G2_4, 1, ChannelWidth::W20, -52),
        bss(4, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(5, Band::G2_4, 6, ChannelWidth::W20, -52),
        bss(6, Band::G2_4, 9, ChannelWidth::W20, -50),
        bss(7, Band::G2_4, 9, ChannelWidth::W20, -52),
    ];
    let a = advise(&list, None);
    let g = a.band(Band::G2_4).unwrap();
    let best = g.best().unwrap();
    assert!(!best.limited_clients, "{best:?}");
    let second = &g.candidates[1];
    assert_eq!(second.channel, 13);
    assert!(second.limited_clients);
    let main_best = g
        .candidates
        .iter()
        .filter(|c| !c.alt_plan)
        .map(|c| c.score)
        .fold(f32::INFINITY, f32::min);
    assert!(main_best >= 2.0 * second.score);
    // Connected on a crowded 1: the verdict names a channel all devices
    // see.
    let mut list = list.to_vec();
    list.push(bss(8, Band::G2_4, 1, ChannelWidth::W20, -40));
    let a = advise(&list, Some(list[7].bssid));
    if let Verdict::Better { channel, .. } = a.verdict {
        assert!(channel <= 11, "{channel}");
    }
}

#[test]
fn never_channel_14_or_12() {
    let list = [
        bss(1, Band::G2_4, 13, ChannelWidth::W20, -60),
        bss(2, Band::G2_4, 12, ChannelWidth::W20, -60),
        bss_with(3, Band::G2_4, 1, ChannelWidth::W20, -50, |b| {
            b.country(*b"JP")
        }),
        bss(4, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(5, Band::G2_4, 11, ChannelWidth::W20, -50),
    ];
    let a = advise(&list, None);
    let chs: Vec<u16> = channels(&a, Band::G2_4).iter().map(|c| c.0).collect();
    assert!(!chs.contains(&14) && !chs.contains(&12), "{chs:?}");
}

#[test]
fn dfs_first_only_when_much_quieter() {
    // The non-DFS 80 MHz blocks have one far AP each; DFS ones are free.
    // Free is not "much" better than nearly free: no DFS first.
    let list = [
        bss(1, Band::G5, 36, ChannelWidth::W80, -80),
        bss(2, Band::G5, 149, ChannelWidth::W80, -80),
    ];
    let a = advise(&list, None);
    let best = a.band(Band::G5).unwrap().best().unwrap();
    assert!(!best.dfs, "{best:?}");
    assert_eq!(best.width, ChannelWidth::W80);

    // Strong neighbors on both non-DFS blocks: a free DFS block is much
    // quieter and leads, flagged.
    let list = [
        bss(1, Band::G5, 36, ChannelWidth::W80, -60),
        bss(2, Band::G5, 149, ChannelWidth::W80, -60),
    ];
    let a = advise(&list, None);
    let g = a.band(Band::G5).unwrap();
    let best = g.best().unwrap();
    assert!(best.dfs);
    assert_eq!((best.channel, best.width), (52, ChannelWidth::W80));
    let non_dfs = g.candidates.iter().find(|c| !c.dfs).unwrap();
    assert!(best.score < 0.5 * non_dfs.score);

    // Half-way: DFS at 0.6× the non-DFS score is not enough.
    let list = [
        bss(1, Band::G5, 36, ChannelWidth::W80, -60),
        bss(2, Band::G5, 149, ChannelWidth::W80, -60),
        bss(3, Band::G5, 52, ChannelWidth::W80, -66),
        bss(4, Band::G5, 100, ChannelWidth::W80, -66),
        bss(5, Band::G5, 116, ChannelWidth::W80, -66),
        bss(6, Band::G5, 132, ChannelWidth::W80, -66),
    ];
    let a = advise(&list, None);
    let g = a.band(Band::G5).unwrap();
    let c52 = cand(&a, Band::G5, 52, ChannelWidth::W80);
    let c36 = cand(&a, Band::G5, 36, ChannelWidth::W80);
    assert!(c52.score < c36.score && c52.score > 0.5 * c36.score);
    assert!(!g.best().unwrap().dfs);
}

#[test]
fn ranked_width_follows_the_own_network() {
    // Own at 40 MHz on 44/48: the 40 MHz options lead.
    let own = bss(1, Band::G5, 44, ChannelWidth::W40, -45);
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G5).unwrap();
    assert_eq!(g.width, ChannelWidth::W40);
    assert_eq!(g.ranked_len(), 12);
    assert!(
        g.candidates[..12]
            .iter()
            .all(|c| c.width == ChannelWidth::W40)
    );
    assert_eq!(
        g.current_candidate().map(|c| (c.channel, c.width)),
        Some((44, ChannelWidth::W40))
    );
    let own_c = g.own.as_ref().unwrap();
    assert_eq!(
        (own_c.channel, own_c.width, own_c.center),
        (44, ChannelWidth::W40, 46)
    );

    // Own at 160 MHz: the two 160 MHz blocks lead (both hold DFS
    // channels), then 80 MHz.
    let own = bss(2, Band::G5, 36, ChannelWidth::W160, -45);
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G5).unwrap();
    assert_eq!(g.width, ChannelWidth::W160);
    let lead: Vec<(u16, ChannelWidth, bool)> = g.candidates[..2]
        .iter()
        .map(|c| (c.channel, c.width, c.dfs))
        .collect();
    assert_eq!(
        lead,
        vec![
            (36, ChannelWidth::W160, true),
            (100, ChannelWidth::W160, true)
        ]
    );
    assert_eq!(g.candidates[2].width, ChannelWidth::W80);
    assert!(g.current_candidate().is_some_and(|c| c.channel == 36));

    // Width unknown: 80 MHz is ranked, the 20 MHz option is "current".
    let mut own = bss(3, Band::G5, 44, ChannelWidth::W80, -45);
    own.width_known = false;
    let a = advise([&own], Some(own.bssid));
    let g = a.band(Band::G5).unwrap();
    assert_eq!(g.width, ChannelWidth::W80);
    assert_eq!(
        g.current_candidate().map(|c| (c.channel, c.width)),
        Some((44, ChannelWidth::W20))
    );
    // No 160 MHz options without a 160 MHz own network.
    assert!(g.candidates.iter().all(|c| c.width != ChannelWidth::W160));
}

#[test]
fn verdict_states() {
    // Not connected, and connected to something not in the list.
    let n = bss(1, Band::G2_4, 6, ChannelWidth::W20, -50);
    assert_eq!(advise([&n], None).verdict, Verdict::NotConnected);
    let ghost = Mac([0x00, 0x11, 0x22, 99, 0, 0]);
    let a = advise([&n], Some(ghost));
    assert_eq!(a.verdict, Verdict::Unknown);
    assert!(a.own_band().is_none());

    // Own on 6 with two strong neighbors there, 1 and 11 free: Better.
    let own = bss(1, Band::G2_4, 6, ChannelWidth::W20, -40);
    let list = [
        own.clone(),
        bss(2, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(3, Band::G2_4, 6, ChannelWidth::W20, -55),
    ];
    let a = advise(&list, Some(own.bssid));
    match a.verdict {
        Verdict::Better {
            channel,
            width,
            gain,
        } => {
            assert_eq!((channel, width), (1, ChannelWidth::W20));
            assert!(gain > 0.95, "{gain}");
        }
        v => panic!("{v:?}"),
    }
    assert_eq!(a.own_band().map(|b| b.band), Some(Band::G2_4));

    // Own already on the quietest channel: Fine.
    let own = bss(1, Band::G2_4, 1, ChannelWidth::W20, -40);
    let list = [
        own.clone(),
        bss(2, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(3, Band::G2_4, 11, ChannelWidth::W20, -55),
    ];
    assert_eq!(advise(&list, Some(own.bssid)).verdict, Verdict::Fine);

    // One far neighbor on the own channel, the others free: the
    // difference is below the floor, so no nagging.
    let own = bss(1, Band::G2_4, 1, ChannelWidth::W20, -40);
    let list = [own.clone(), bss(2, Band::G2_4, 1, ChannelWidth::W20, -80)];
    let a = advise(&list, Some(own.bssid));
    assert!(a.band(Band::G2_4).unwrap().own.as_ref().unwrap().score > 0.0);
    assert_eq!(a.verdict, Verdict::Fine);
}

#[test]
fn verdict_hysteresis() {
    // Own on 6: 1.38; channel 1: 1.07 (1.29×), channel 11: 1.18 (1.17×).
    let own = bss(1, Band::G2_4, 6, ChannelWidth::W20, -40);
    let list = [
        own.clone(),
        bss(2, Band::G2_4, 6, ChannelWidth::W20, -50),
        bss(3, Band::G2_4, 6, ChannelWidth::W20, -64),
        bss(4, Band::G2_4, 1, ChannelWidth::W20, -50),
        bss(5, Band::G2_4, 1, ChannelWidth::W20, -74),
        bss(6, Band::G2_4, 11, ChannelWidth::W20, -50),
        bss(7, Band::G2_4, 11, ChannelWidth::W20, -70),
    ];
    let a = advise(&list, Some(own.bssid));
    let g = a.band(Band::G2_4).unwrap();
    let own_score = g.own.as_ref().unwrap().score;
    let c1 = cand(&a, Band::G2_4, 1, ChannelWidth::W20);
    let ratio = own_score / c1.score;
    assert!((1.25..1.5).contains(&ratio), "{ratio}");
    // Not enough to start suggesting a move …
    assert_eq!(a.verdict, Verdict::Fine);
    assert_eq!(a.verdict_after(Some(&Verdict::Fine)), Verdict::Fine);
    assert_eq!(a.verdict_after(None), Verdict::Fine);
    // … but enough to keep a suggestion already shown.
    let prev = Verdict::Better {
        channel: 1,
        width: ChannelWidth::W20,
        gain: 0.4,
    };
    assert!(matches!(
        a.verdict_after(Some(&prev)),
        Verdict::Better { channel: 1, .. }
    ));
    // A previous suggestion that no longer holds is dropped.
    let prev11 = Verdict::Better {
        channel: 11,
        width: ChannelWidth::W20,
        gain: 0.4,
    };
    assert_eq!(a.verdict_after(Some(&prev11)), Verdict::Fine);
    // Not connected stays not connected whatever came before.
    let none = advise(&list, None);
    assert_eq!(none.verdict_after(Some(&prev)), Verdict::NotConnected);
}

#[test]
fn verdict_compares_at_the_own_width() {
    // Own at 80 MHz on 36–48 with a strong 80 MHz neighbor; 149–161 free.
    let own = bss(1, Band::G5, 44, ChannelWidth::W80, -40);
    let list = [own.clone(), bss(2, Band::G5, 36, ChannelWidth::W80, -52)];
    let a = advise(&list, Some(own.bssid));
    assert_eq!(
        a.verdict,
        Verdict::Better {
            channel: 149,
            width: ChannelWidth::W80,
            gain: 1.0
        }
    );
}
