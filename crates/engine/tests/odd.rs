//! The scan loop and the CLI over a scripted backend that misbehaves:
//! interface sets that change, vanish and come back, empty and huge BSS
//! lists full of junk, extreme values, a clock that jumps backwards, and a
//! consumer that stops reading. Nothing may panic, the loop must keep
//! going, and stopping must stay bounded.

use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use airring_core::bss::Observation;
use airring_core::synth::Rng;
use airring_engine::cli::{CliIo, EXIT_OK, run_cli_with};
use airring_engine::{
    Backend, ConnInfo, Event, IfaceInfo, MonitorConfig, ScanWait, SimBackend, SimScan, Wake, start,
};

const A: &str = "0dd00000-0000-4000-8000-00000000000a";
const B: &str = "0dd00000-0000-4000-8000-00000000000b";
/// Where the scripted clock starts, ms.
const T0: u64 = 50_000_000;
/// How far it jumps back, ms.
const JUMP_BACK: u64 = 3_600_000;

fn iface(id: &str) -> IfaceInfo {
    IfaceInfo {
        id: id.into(),
        description: format!("Odd adapter {}", &id[id.len() - 1..]),
        connected: false,
        state: "disconnected".into(),
        six_ghz: true,
    }
}

/// A plausible entry on a real channel.
fn good(n: u8, ssid: &[u8], rssi: i32, khz: u32) -> Observation {
    Observation {
        bssid: [0x02, 0x11, 0x22, 0x33, 0x44, n],
        ssid: ssid.to_vec(),
        phy_type: 10,
        rssi_dbm: rssi,
        link_quality: 50,
        center_khz: khz,
        beacon_period: 100,
        capability: 0x0011,
        in_reg_domain: true,
        ie: Vec::new(),
        seen_ms: 0,
        connected: false,
    }
}

/// `n` entries of random junk: random BSSIDs (with repeats), SSIDs,
/// frequencies (in and out of every band), RSSI including the extremes,
/// PHY types, element blobs and timestamps (also in the future).
fn junk(rng: &mut Rng, n: usize, now: u64) -> Vec<Observation> {
    const FREQS: [u32; 8] = [
        2_412_000, 2_484_000, 5_180_000, 5_885_000, 5_955_000, 7_115_000, 0, 900_000,
    ];
    (0..n)
        .map(|_| {
            let mut bssid = [0u8; 6];
            for b in &mut bssid {
                *b = u8::try_from(rng.below(4)).unwrap_or(0);
            }
            let ssid_len = usize::try_from(rng.below(40)).unwrap_or(0);
            let ie_len = usize::try_from(rng.below(600)).unwrap_or(0);
            let rssi = match rng.below(6) {
                0 => i32::MIN,
                1 => i32::MAX,
                2 => 0,
                _ => -i32::try_from(rng.below(120)).unwrap_or(0),
            };
            Observation {
                bssid,
                ssid: (0..ssid_len).map(|_| rng.next_u64() as u8).collect(),
                phy_type: rng.next_u64() as u32,
                rssi_dbm: rssi,
                link_quality: rng.next_u64() as u8,
                center_khz: FREQS[usize::try_from(rng.below(8)).unwrap_or(0)],
                beacon_period: rng.next_u64() as u16,
                capability: rng.next_u64() as u16,
                in_reg_domain: rng.chance(0.5),
                ie: (0..ie_len).map(|_| rng.next_u64() as u8).collect(),
                seen_ms: match rng.below(3) {
                    0 => u64::MAX,
                    1 => 0,
                    _ => now,
                },
                connected: rng.chance(0.1),
            }
        })
        .collect()
}

/// The scripted adapter: its clock only moves in `sleep_until` (at most
/// one second per call, like a clock that ticks while the loop sleeps), so
/// a loop that sleeps towards a time far ahead is visible in the times.
struct Odd {
    now: u64,
    iface_calls: u64,
    list_calls: u64,
    rng: Rng,
}

impl Odd {
    /// The whole script from the start.
    fn new() -> Odd {
        Odd::at(0, 0)
    }

    /// The script from a later step (interface and list calls made).
    fn at(iface_calls: u64, list_calls: u64) -> Odd {
        Odd {
            now: T0,
            iface_calls,
            list_calls,
            rng: Rng::new(7),
        }
    }
}

impl Backend for Odd {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        self.iface_calls += 1;
        Ok(match self.iface_calls {
            1 => vec![iface(A)],
            2 => vec![iface(A), iface(B)],
            3 => vec![iface(B), iface(A)],
            4 => Vec::new(),
            5 => return Err(io::Error::other("service stopped")),
            _ => vec![iface(A)],
        })
    }

    fn request_scan(&mut self, _iface: &str) -> io::Result<()> {
        Ok(())
    }

    fn wait_scan(&mut self, _iface: &str, _timeout: Duration) -> ScanWait {
        ScanWait::Completed
    }

    fn bss_list(&mut self, _iface: &str) -> io::Result<Vec<Observation>> {
        self.list_calls += 1;
        let now = self.now;
        Ok(match self.list_calls {
            1 => Vec::new(),
            2 | 3 => junk(&mut self.rng, 5000, now),
            6 => {
                // The clock jumps back an hour.
                self.now -= JUMP_BACK;
                vec![good(1, b"after the jump", -50, 2_437_000)]
            }
            _ => vec![
                good(1, "日本語のネットワーク".as_bytes(), -40, 2_437_000),
                good(2, "شبكة منزلية".as_bytes(), -60, 5_180_000),
                good(3, b"", -70, 5_955_000),
                good(4, b"\xff\xfe bad \x00 bytes", -90, 2_412_000),
            ],
        })
    }

    fn connection(&mut self, _iface: &str) -> io::Result<Option<ConnInfo>> {
        // Connected to a BSSID that is not in the list.
        Ok(Some(ConnInfo {
            ssid: None,
            bssid: [0x02, 0, 0, 0, 0, 0x99],
            signal_quality: 100,
            rssi_dbm: Some(i32::MIN),
            rx_rate_kbps: u32::MAX,
            tx_rate_kbps: 0,
            phy: String::new(),
            auth: String::new(),
            cipher: String::new(),
        }))
    }

    fn now_ms(&self) -> u64 {
        self.now
    }

    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        // A short real pause keeps the loop from outrunning the consumer.
        if wake.wait(Duration::from_millis(1)) {
            return;
        }
        if until_ms > self.now {
            self.now = until_ms.min(self.now + 1000);
        }
    }
}

/// Collects events until `done` says so (or 20 s of real time).
fn collect(rx: &Receiver<Event>, done: impl Fn(&[Event]) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut v = Vec::new();
    while !done(&v) {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(e) => v.push(e),
            Err(e) => panic!("{e:?} after {} events", v.len()),
        }
    }
    v
}

/// `(seq, at_ms)` of the snapshots.
fn snapshot_times(ev: &[Event]) -> Vec<(u64, u64)> {
    ev.iter()
        .filter_map(|e| match e {
            Event::Snapshot(s) => Some((s.seq, s.at_ms)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_loop_survives_odd_interfaces_lists_and_clocks() {
    let (h, rx) = start(Box::new(Odd::new()), MonitorConfig::default());
    let ev = collect(&rx, |v| snapshot_times(v).len() >= 12);
    drop(h);

    // Started for the first set, the added interface and the new order;
    // the empty set and the failing call are one AdapterGone + NoAdapter;
    // then Started again.
    let kinds: Vec<&str> = ev
        .iter()
        .filter_map(|e| match e {
            Event::Started { .. } => Some("started"),
            Event::AdapterGone => Some("gone"),
            Event::NoAdapter => Some("none"),
            Event::ConsentDenied => Some("consent"),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        ["started", "started", "started", "gone", "none", "started"],
        "{ev:?}"
    );

    let snaps: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            Event::Snapshot(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    // The empty list is a snapshot with nothing in it.
    assert!(snaps[0].bss.is_empty());
    // The junk lists: bounded by the distinct BSSIDs, every entry on a
    // real channel, nothing marked connected (the connected BSSID is not
    // in the list), the advice computed.
    for s in &snaps[1..3] {
        assert!(!s.bss.is_empty() && s.bss.len() <= 4096, "{}", s.bss.len());
        assert!(s.bss.iter().all(|b| !b.connected));
        assert!(s.bss.windows(2).all(|w| w[0].bssid < w[1].bssid));
        assert_eq!(s.stale.len(), s.bss.len());
        assert!(!s.advice.bands.is_empty());
    }
    // The junk is gone after the interface was lost (the set was cleared).
    assert!(snaps[3].bss.len() <= 4, "{}", snaps[3].bss.len());

    // The clock jumped back an hour; the rounds go on at the normal pace
    // instead of waiting for the old schedule.
    // (Only consecutive rounds count: a snapshot may be dropped when the
    // channel is full.)
    let t = snapshot_times(&ev);
    let jump = t.windows(2).position(|w| w[1].1 < w[0].1).expect("a jump") + 1;
    let after: Vec<_> = t[jump..]
        .windows(2)
        .filter(|w| w[1].0 == w[0].0 + 1)
        .collect();
    assert!(after.len() >= 3, "{t:?}");
    for w in after {
        assert_eq!(w[1].1 - w[0].1, 5_000, "{t:?}");
    }
}

#[test]
fn a_consumer_that_stops_reading_cannot_pin_the_loop() {
    // Every round sends a note and a snapshot; nobody reads. The channel
    // fills, the next note waits for room, and stop still ends the thread.
    let sim = SimBackend::demo(1)
        .with_auto_advance()
        .with_scan_outcome(SimScan::Never);
    let ctl = sim.control();
    let (h, rx) = start(Box::new(sim), MonitorConfig::default());
    // Two events a round: the channel is full after about 32 rounds, and
    // then the loop waits for room (no more rounds).
    let t = Instant::now();
    let mut last = 0;
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let reads = ctl.list_reads();
        if reads >= 30 && reads == last {
            break;
        }
        last = reads;
        assert!(t.elapsed() < Duration::from_secs(10), "{reads} reads");
    }

    let t = Instant::now();
    drop(h);
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "{:?}",
        t.elapsed()
    );
    // The thread ended: after the queued events the channel is closed.
    let queued = rx.try_iter().count();
    assert!(queued <= airring_engine::monitor::EVENT_QUEUE);
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)),
        Err(RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn the_cli_prints_odd_lists_in_every_format() {
    for args in [
        "",
        "--all",
        "--json",
        "--csv",
        "--advice",
        "--advice --json",
        "--watch 2 --count 4 --json",
        "--watch 2 --count 4 --csv",
    ] {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = {
            let mut io = CliIo {
                out: &mut out,
                err: &mut err,
                interrupt: Arc::new(AtomicBool::new(false)),
                wall_ms: || 1_796_378_400_000,
            };
            let args: Vec<String> = args.split_whitespace().map(String::from).collect();
            // Start at the first junk list, on a stable interface set.
            run_cli_with(&args, Box::new(Odd::at(10, 1)), &mut io)
        };
        let out = String::from_utf8(out).unwrap();
        let err = String::from_utf8(err).unwrap();
        assert_eq!(code, EXIT_OK, "{args}: {err}");
        if args.contains("--json") {
            for line in out.lines().filter(|l| l.starts_with('{')) {
                if args.contains("--watch") {
                    serde_json::from_str::<serde_json::Value>(line)
                        .unwrap_or_else(|e| panic!("{args}: {e}: {line}"));
                }
            }
            if !args.contains("--watch") {
                serde_json::from_str::<serde_json::Value>(&out)
                    .unwrap_or_else(|e| panic!("{args}: {e}"));
            }
        }
        if args.contains("--csv") {
            assert_eq!(
                out.matches("ssid,ssid_hex,").count(),
                1,
                "{args}: one header"
            );
        }
    }
}

#[test]
fn the_table_aligns_wide_and_right_to_left_names() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    // Skip the empty and the junk lists: start on the named entries.
    let odd = Odd::at(10, 10);
    {
        let mut io = CliIo {
            out: &mut out,
            err: &mut err,
            interrupt: Arc::new(AtomicBool::new(false)),
            wall_ms: || 1_796_378_400_000,
        };
        assert_eq!(run_cli_with(&[], Box::new(odd), &mut io), EXIT_OK);
    }
    let out = String::from_utf8(out).unwrap();
    // Every BSSID starts in the same terminal column (wide characters
    // count twice).
    let width = |s: &str| -> usize {
        s.chars()
            .map(|c| {
                if ('\u{3000}'..='\u{9FFF}').contains(&c) {
                    2
                } else {
                    1
                }
            })
            .sum()
    };
    let cols: Vec<usize> = out
        .lines()
        .filter_map(|l| l.find("02:11:22:33:44:").map(|i| width(&l[..i])))
        .collect();
    assert_eq!(cols.len(), 4, "{out}");
    assert!(cols.windows(2).all(|w| w[0] == w[1]), "{cols:?}\n{out}");
    assert!(out.contains("‹hidden›"));
}

/// Consent is denied, but the cheap check cannot tell (it fails for
/// another reason): the loop keeps trying, and says "denied" once, not
/// every round.
struct DeniedUnknown {
    now: u64,
}

impl Backend for DeniedUnknown {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        Ok(vec![iface(A)])
    }
    fn request_scan(&mut self, _iface: &str) -> io::Result<()> {
        Ok(())
    }
    fn wait_scan(&mut self, _iface: &str, _timeout: Duration) -> ScanWait {
        ScanWait::Completed
    }
    fn bss_list(&mut self, _iface: &str) -> io::Result<Vec<Observation>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn connection(&mut self, _iface: &str) -> io::Result<Option<ConnInfo>> {
        Ok(None)
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn consent(&mut self, _iface: &str) -> airring_engine::ConsentState {
        airring_engine::ConsentState::Unknown
    }
    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        if wake.wait(Duration::from_millis(1)) {
            return;
        }
        self.now = self.now.max(until_ms.min(self.now + 1000));
    }
}

#[test]
fn consent_denied_is_told_once_when_the_check_is_unsure() {
    let (h, rx) = start(Box::new(DeniedUnknown { now: 0 }), MonitorConfig::default());
    // 20 rounds of 5 s at most one second per sleep: about 100 sleeps.
    let t = Instant::now();
    let mut denied = 0;
    while t.elapsed() < Duration::from_millis(600) {
        if let Ok(Event::ConsentDenied) = rx.recv_timeout(Duration::from_millis(50)) {
            denied += 1;
        }
    }
    assert_eq!(denied, 1);
    // An explicit retry answers.
    h.scan_now();
    let ev = collect(&rx, |v| v.iter().any(|e| matches!(e, Event::ConsentDenied)));
    assert!(!ev.is_empty());
}
