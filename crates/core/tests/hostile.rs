//! Hostile radio input end to end (the M4 security review): SSIDs and WPS
//! names built to attack a terminal, a spreadsheet or the reader's eye,
//! a full-pipeline fuzz (random observations → model → merge → export),
//! and the bounds of the merged set under a beacon flood.
//!
//! Iteration counts multiply by `AIRRING_FUZZ_SCALE` (default 1).

use airring_core::bss::{
    Bss, BssSet, CAP_PRIVACY, DEFAULT_MAX_ENTRIES, MAX_OBSERVATIONS, Observation,
};
use airring_core::export::{Clock, ExportMeta, bss_json_line, csv_cell, to_csv, to_json};
use airring_core::ie::build::Builder;
use airring_core::text::{SSID_MAX_CHARS, ssid_display, ssid_display_is_exact, ssid_hex};
use airring_core::types::{Auth, Pmf};

/// SplitMix64, as in `robustness.rs`.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x2545_f491_4f6c_dd1d)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

fn scale() -> usize {
    std::env::var("AIRRING_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

/// SSIDs (≤ 32 bytes) a hostile transmitter may send.
fn hostile_ssids() -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = vec![
        // Terminal escapes: clear screen, title change (OSC), cursor
        // moves, a bell, a carriage return that overwrites the line.
        b"\x1B[2J\x1B[H\x1B]0;pwned\x07".to_vec(),
        b"ok\rHomeNet".to_vec(),
        b"\x1B[31mred\x1B[0m".to_vec(),
        b"\x9B31m8-bit CSI".to_vec(),
        "\u{9B}31mC1 CSI".as_bytes().to_vec(),
        b"line\nbreak\x0B\x0C".to_vec(),
        // Bidi and invisible characters that make a name look like
        // another one.
        "Home\u{200B}Net".as_bytes().to_vec(),
        "HomeNet\u{200D}".as_bytes().to_vec(),
        "\u{FEFF}HomeNet".as_bytes().to_vec(),
        "Home\u{2060}Net\u{FE0F}".as_bytes().to_vec(),
        "\u{202E}teNemoH".as_bytes().to_vec(),
        "\u{2067}HomeNet\u{2069}".as_bytes().to_vec(),
        "Home\u{AD}Net".as_bytes().to_vec(),
        "Home\u{E0041}Net".as_bytes().to_vec(),
        "Home\u{34F}Net".as_bytes().to_vec(),
        "Home\u{A0}Net".as_bytes().to_vec(),
        "Home\u{3000}Net".as_bytes().to_vec(),
        "Home\u{2028}Net".as_bytes().to_vec(),
        b" HomeNet".to_vec(),
        b"HomeNet ".to_vec(),
        b"\0HomeNet".to_vec(),
        // Invalid UTF-8 and the extremes.
        b"Home\xC0\x80Net".to_vec(),
        b"\xED\xA0\x80surrogate".to_vec(),
        vec![0xFF; 32],
        vec![0x1B; 32],
        "\u{200B}".repeat(10).into_bytes(),
        // Spreadsheet formulas.
        b"=HYPERLINK(\"http://x\",\"y\")".to_vec(),
        b"@SUM(A1)".to_vec(),
        b"-2+3".to_vec(),
        b"+cmd".to_vec(),
        b"\t=1".to_vec(),
        b"a;=1+1".to_vec(),
        "\u{FF1D}1+1".as_bytes().to_vec(),
        b"\"quoted\",x".to_vec(),
    ];
    // Every single byte value, alone and inside a name.
    for b in 0..=255u8 {
        v.push(vec![b]);
        v.push(vec![b'a', b, b'z']);
    }
    v
}

/// What a terminal, a table cell or a text file must never receive from
/// the radio.
fn assert_safe_text(s: &str, what: &str) {
    for c in s.chars() {
        assert!(
            !c.is_control(),
            "{what}: control U+{:04X} in {s:?}",
            u32::from(c)
        );
        assert!(
            !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{2028}' | '\u{2029}'),
            "{what}: invisible U+{:04X} in {s:?}",
            u32::from(c)
        );
    }
}

fn obs(bssid: [u8; 6], ssid: &[u8], rssi: i32, ie: Vec<u8>, seen_ms: u64) -> Observation {
    Observation {
        bssid,
        ssid: ssid.to_vec(),
        phy_type: 7,
        rssi_dbm: rssi,
        link_quality: 50,
        center_khz: 2_437_000,
        beacon_period: 100,
        capability: 0x0001 | CAP_PRIVACY,
        in_reg_domain: true,
        ie,
        seen_ms,
        connected: false,
    }
}

fn clock() -> Clock {
    Clock {
        unix_ms: 1_795_867_200_000,
        mono_ms: 60_000,
    }
}

#[test]
fn hostile_ssids_are_shown_safely_and_distinctly() {
    let lookalike = ssid_display(b"HomeNet").unwrap();
    for raw in hostile_ssids() {
        let Some(shown) = ssid_display(&raw) else {
            assert!(raw.iter().all(|&b| b == 0), "{raw:?} shown as hidden");
            continue;
        };
        assert_safe_text(&shown, "ssid_display");
        assert!(shown.chars().count() <= SSID_MAX_CHARS, "{shown:?}");
        assert!(!shown.starts_with(' ') && !shown.ends_with(' '));
        // A name padded with invisible characters never passes for the
        // plain one.
        if raw != b"HomeNet" {
            assert_ne!(shown, lookalike, "{raw:?} looks like HomeNet");
        }
        // The lossless form is always there for the export.
        assert_eq!(ssid_hex(&raw).len(), raw.len() * 2);
        if !ssid_display_is_exact(&raw) {
            assert!(std::str::from_utf8(&raw).map_or(true, |t| t != shown));
        }
    }
    // Different hostile names stay different on screen.
    let mut seen = std::collections::HashMap::new();
    for raw in hostile_ssids()
        .into_iter()
        .filter(|r| r.len() <= 8 && r.iter().any(|&b| b != 0))
    {
        let shown = ssid_display(&raw).unwrap();
        let trimmed: Vec<u8> = {
            let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
            raw[..end].to_vec()
        };
        if let Some(other) = seen.insert(shown.clone(), trimmed.clone()) {
            assert_eq!(other, trimmed, "two names shown as {shown:?}");
        }
    }
}

#[test]
fn hostile_ssids_in_csv_and_json() {
    let wps_evil = "\u{1B}]0;x\u{7}\u{202E}Router\r\n=cmd";
    let ie = Builder::new()
        .ssid(b"ignored")
        .rates(true)
        .ds(6)
        .wps(wps_evil, "@maker")
        .rsn(Auth::Wpa2Personal, false, Pmf::None)
        .finish();
    let bsss: Vec<Bss> = hostile_ssids()
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let bssid = [0x02, 0, 0, 0, (i >> 8) as u8, i as u8];
            Bss::from_observation(&obs(bssid, raw, -60, ie.clone(), 1_000)).unwrap()
        })
        .collect();
    for b in &bsss {
        for t in [&b.wps_name, &b.wps_manufacturer].into_iter().flatten() {
            assert_safe_text(t, "wps");
        }
    }
    let csv = to_csv(&bsss, clock());
    // CSV: CRLF only between records, and only inside quoted cells;
    // nothing else that a terminal would act on.
    for c in csv.chars() {
        assert!(
            !c.is_control() || c == '\r' || c == '\n',
            "control U+{:04X} in the CSV",
            u32::from(c)
        );
    }
    let records: Vec<&str> = csv.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(records.len(), bsss.len() + 1, "a name split a record");
    for (b, line) in bsss.iter().zip(records.iter().skip(1)) {
        assert!(!line.contains('\n') && !line.contains('\r'), "{line:?}");
        let cell = csv_cell(b.ssid_display.as_deref().unwrap_or(""));
        assert!(line.starts_with(cell.as_ref()), "{line:?} vs {cell:?}");
        // No cell, quoted or not, starts a formula.
        let first = cell.trim_start_matches('"');
        assert!(
            !first.starts_with(['=', '+', '-', '@', '\t', '\r', '\u{FF1D}']),
            "{cell:?}"
        );
        // The raw bytes survive in hex when the shown name is not exact.
        if !ssid_display_is_exact(&b.ssid) {
            assert!(line.contains(&ssid_hex(&b.ssid)), "{line:?}");
        }
    }
    // JSON: valid, and the strings come back unchanged.
    let meta = ExportMeta {
        tool: "airring test".into(),
        interface: "Wi-Fi \u{1B}[2J".into(),
        clock: clock(),
        notes: vec!["note\r\n".into()],
    };
    let json = to_json(&meta, &bsss);
    let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    assert!(!json.chars().any(|c| c.is_control() && c != '\n'));
    let list = v["bss"].as_array().unwrap();
    for (b, j) in bsss.iter().zip(list) {
        assert_eq!(j["ssid"].as_str(), b.ssid_display.as_deref());
        assert_eq!(j["ssid_hex"].as_str(), Some(ssid_hex(&b.ssid).as_str()));
        let line = bss_json_line(b, clock());
        assert!(!line.contains('\n'));
        let one: serde_json::Value = serde_json::from_str(&line).expect("valid line");
        assert_eq!(&one, j);
    }
}

/// Seeds for the pipeline fuzz.
fn seed_ies() -> Vec<Vec<u8>> {
    vec![
        Vec::new(),
        Builder::new().ssid(b"a").rates(false).ds(1).finish(),
        Builder::new()
            .ssid(b"ac")
            .rates(true)
            .ht(36, 1, 3)
            .vht(1, 42, 50, 3)
            .wps("W", "M")
            .rsn(Auth::Wpa3Personal, true, Pmf::Capable)
            .finish(),
        Builder::new()
            .ssid(b"6e")
            .he(Some((37, 3, 39, 47)))
            .eht(4, 15, 31)
            .rsn(Auth::Wpa3Enterprise, false, Pmf::Required)
            .finish(),
    ]
}

/// Center frequencies worth trying: band edges, channel centers, off-grid
/// values and nonsense.
const CENTERS_KHZ: [u32; 16] = [
    0,
    1,
    2_400_000,
    2_412_000,
    2_484_000,
    2_500_000,
    2_437_500,
    5_150_000,
    5_180_000,
    5_895_000,
    5_935_000,
    5_955_000,
    7_115_000,
    7_125_000,
    60_480_000,
    u32::MAX,
];

#[test]
fn pipeline_fuzz_never_panics_and_stays_bounded() {
    let mut rng = Rng::new(0x5EC);
    let seeds = seed_ies();
    let mut set = BssSet::with_stale_ms(5_000);
    set.set_max_entries(64);
    let rounds = 400 * scale();
    for round in 0..rounds {
        let n = rng.below(80);
        let list: Vec<Observation> = (0..n)
            .map(|_| {
                let mut ie = seeds[rng.below(seeds.len())].clone();
                for _ in 0..rng.below(4) {
                    if ie.is_empty() {
                        break;
                    }
                    let i = rng.below(ie.len());
                    ie[i] ^= rng.next_u64() as u8;
                }
                if rng.below(8) == 0 {
                    ie.truncate(rng.below(ie.len() + 1));
                }
                let ssid_len = rng.below(40);
                let ssid: Vec<u8> = (0..ssid_len).map(|_| rng.next_u64() as u8).collect();
                // A small BSSID pool so entries are updated, go stale and
                // come back.
                let bssid = [
                    rng.pick(&[0x00, 0x02, 0x50, 0xFF]),
                    0x11,
                    0x22,
                    0x33,
                    0x44,
                    rng.below(120) as u8,
                ];
                Observation {
                    bssid,
                    ssid,
                    phy_type: rng.next_u64() as u32,
                    rssi_dbm: rng.pick(&[i32::MIN, -127, -95, -60, -30, 0, 5, i32::MAX]),
                    link_quality: rng.next_u64() as u8,
                    center_khz: if rng.below(3) == 0 {
                        rng.next_u64() as u32
                    } else {
                        rng.pick(&CENTERS_KHZ)
                    },
                    beacon_period: rng.next_u64() as u16,
                    capability: rng.next_u64() as u16,
                    in_reg_domain: rng.below(2) == 0,
                    ie,
                    seen_ms: (round as u64) * 1_000 + rng.below(900) as u64,
                    connected: rng.below(50) == 0,
                }
            })
            .collect();
        for o in &list {
            if let Some(b) = Bss::from_observation(o) {
                assert!(b.link_quality <= 100);
                assert!(b.ssid.len() <= 32);
                assert!(b.ranges.len() <= 2);
                if let Some(s) = &b.ssid_display {
                    assert_safe_text(s, "pipeline ssid");
                }
            }
        }
        let now = (round as u64) * 1_000 + 999;
        let report = set.merge(&list, now);
        // The cap holds; only connected entries are never evicted.
        let connected = set.iter().filter(|b| b.connected).count();
        assert!(set.len() <= 64 + connected, "{} entries", set.len());
        assert!(report.dropped.len() >= report.evicted);
        if round % 50 == 0 {
            let csv = to_csv(set.iter(), clock());
            assert_eq!(csv.matches("\r\n").count(), set.len() + 1);
            let json = to_json(&ExportMeta::default(), set.iter());
            serde_json::from_str::<serde_json::Value>(&json).expect("valid JSON");
        }
    }
}

#[test]
fn beacon_flood_is_capped() {
    let mut set = BssSet::new();
    assert_eq!(set.max_entries(), DEFAULT_MAX_ENTRIES);
    let ie = Builder::new().ssid(b"x").rates(true).ds(6).finish();
    let mut rng = Rng::new(0xF100D);
    let own = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55];
    for round in 0..30u64 {
        // A fresh crowd of random (locally administered) BSSIDs every
        // round, more than one merge looks at, plus the own network
        // listed last.
        let mut list: Vec<Observation> = (0..MAX_OBSERVATIONS + 500)
            .map(|_| {
                let r = rng.next_u64().to_le_bytes();
                obs(
                    [0x02 | (r[0] & 0xFC), r[1], r[2], r[3], r[4], r[5]],
                    format!("free-wifi-{}", r[6]).as_bytes(),
                    -40 - (r[7] % 50) as i32,
                    ie.clone(),
                    round * 2_000,
                )
            })
            .collect();
        let mut mine = obs(own, b"Mine", -90, ie.clone(), round * 2_000);
        mine.connected = true;
        list.push(mine);
        let report = set.merge(&list, round * 2_000);
        assert_eq!(report.ignored, 501);
        assert!(set.len() <= DEFAULT_MAX_ENTRIES, "{}", set.len());
        // The connected network stays, however weak.
        let me = set.get(airring_core::Mac(own)).expect("own network kept");
        assert!(me.connected);
        // The kept fresh entries are the strongest ones heard.
        let weakest_kept = set
            .live()
            .filter(|b| !b.connected)
            .map(|b| b.rssi_dbm)
            .min()
            .unwrap();
        assert!(weakest_kept >= -89, "{weakest_kept}");
    }
    // Stale entries go before fresh ones: a quiet round keeps the old set
    // as stale (under the cap), the next flood replaces it.
    let before = set.len();
    set.merge(&[], 61_000);
    assert_eq!(set.len(), before);
    assert!(set.iter().all(|b| b.stale));
}
