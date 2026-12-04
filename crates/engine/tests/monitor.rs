//! The scan loop on the simulator with virtual time: schedule, commands,
//! stale aging and every failure path (SPEC.md §2 "engine on
//! `SimBackend`").

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use airring_engine::sim::{DEMO_IFACE, DEMO_IFACE_2, DEMO_SCAN_FAIL_REASON};
use airring_engine::{
    Event, MonitorConfig, MonitorHandle, Note, ScanWait, SimBackend, SimClock, SimControl, SimScan,
    Snapshot, start,
};

const WAIT: Duration = Duration::from_secs(5);

struct Rig {
    h: MonitorHandle,
    rx: Receiver<Event>,
    clock: SimClock,
    ctl: SimControl,
}

impl Rig {
    fn new(sim: SimBackend, cfg: MonitorConfig) -> Rig {
        let clock = sim.clock();
        let ctl = sim.control();
        let (h, rx) = start(Box::new(sim), cfg);
        Rig { h, rx, clock, ctl }
    }

    fn demo() -> Rig {
        Rig::new(SimBackend::demo(1), MonitorConfig::default())
    }

    /// Advances virtual time and returns every event sent up to then.
    fn advance(&self, ms: u64) -> Vec<Event> {
        self.clock.advance(ms);
        self.drain()
    }

    fn drain(&self) -> Vec<Event> {
        self.clock.settle();
        self.rx.try_iter().collect()
    }

    /// Waits (real time) for the first event that matches.
    fn expect(&self, what: &str, f: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(e) if f(&e) => return e,
                Ok(_) => {}
                Err(_) => panic!("no {what} event"),
            }
        }
    }

    fn started(&self) -> String {
        match self.expect("Started", |e| matches!(e, Event::Started { .. })) {
            Event::Started { active, .. } => active.id,
            _ => unreachable!(),
        }
    }
}

fn snaps(events: &[Event]) -> Vec<&Snapshot> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Snapshot(s) => Some(&**s),
            _ => None,
        })
        .collect()
}

fn times(events: &[Event]) -> Vec<u64> {
    snaps(events).iter().map(|s| s.at_ms).collect()
}

fn notes(events: &[Event]) -> Vec<Note> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Note(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn count(events: &[Event], f: impl Fn(&Event) -> bool) -> usize {
    events.iter().filter(|e| f(e)).count()
}

#[test]
fn rounds_follow_the_interval() {
    let r = Rig::demo();
    assert_eq!(r.started(), DEMO_IFACE);
    let ev = r.advance(1500);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    let s = s[0];
    assert_eq!((s.seq, s.at_ms), (1, 1500));
    assert_eq!(s.scan, ScanWait::Completed);
    assert!(!s.from_cache);
    assert_eq!(s.iface.id, DEMO_IFACE);
    assert!(s.bss.len() > 30, "{}", s.bss.len());
    assert_eq!(s.stale.len(), s.bss.len());
    assert!(s.stale.iter().all(|x| !x));
    // Stable order: ascending BSSID.
    assert!(s.bss.windows(2).all(|w| w[0].bssid < w[1].bssid));
    // The connected network is marked once, and excluded from advice.
    let c = s.connection.as_ref().expect("connected");
    assert_eq!(s.connected_bssid, Some(c.bssid));
    assert_eq!(s.bss.iter().filter(|b| b.connected).count(), 1);
    assert!(!s.advice.bands.is_empty());
    assert_eq!(s.fresh().count(), s.bss.len());
    // Requests every 5 s, each answered 1.5 s later.
    let ev = r.advance(20_000);
    assert_eq!(times(&ev), vec![6500, 11_500, 16_500, 21_500]);
    assert_eq!(
        snaps(&ev).iter().map(|s| s.seq).collect::<Vec<_>>(),
        vec![2, 3, 4, 5]
    );
    assert_eq!(r.ctl.scan_requests(), 5);
    assert!(notes(&ev).is_empty());
}

#[test]
fn interval_is_clamped_and_applies_at_once() {
    let r = Rig::new(
        SimBackend::demo(1),
        MonitorConfig {
            interval: Duration::from_millis(100),
            ..MonitorConfig::default()
        },
    );
    r.started();
    // Clamped to 2 s.
    assert_eq!(times(&r.advance(6000)), vec![1500, 3500, 5500]);
    r.h.set_interval(Duration::from_secs(10));
    // The round that started at 6000 ends; the next is due at 16000.
    assert_eq!(times(&r.advance(10_000)), vec![7500]);
    r.h.set_interval(Duration::from_secs(600));
    // Clamped to 60 s: after the round of 16000 the next is at 76000.
    assert_eq!(times(&r.advance(59_999)), vec![17_500]);
    assert_eq!(times(&r.advance(1501)), vec![77_500]);
}

#[test]
fn pause_resume_and_scan_now() {
    let r = Rig::demo();
    r.started();
    assert_eq!(times(&r.advance(1500)), vec![1500]);
    r.h.pause();
    r.expect("Paused", |e| matches!(e, Event::Paused(true)));
    let before = r.ctl.scan_requests();
    let ev = r.advance(30_000);
    assert!(snaps(&ev).is_empty());
    assert_eq!(r.ctl.scan_requests(), before);
    // Scan now while paused: one round, still paused.
    r.h.scan_now();
    let ev = r.advance(1500);
    assert_eq!(times(&ev), vec![33_000]);
    assert!(snaps(&r.advance(20_000)).is_empty());
    // Pausing twice says it once.
    r.h.pause();
    assert_eq!(count(&r.advance(10), |e| matches!(e, Event::Paused(_))), 0);
    r.h.resume();
    r.expect("resumed", |e| matches!(e, Event::Paused(false)));
    let ev = r.advance(1500);
    assert_eq!(times(&ev), vec![54_510]);
    // Scan now in between: a round at once, the schedule restarts from it.
    r.advance(1000);
    r.h.scan_now();
    assert_eq!(times(&r.advance(1500)), vec![57_010]);
    assert_eq!(times(&r.advance(5000)), vec![62_010]);
}

#[test]
fn pause_abandons_a_running_scan() {
    let r = Rig::demo();
    r.started();
    r.advance(500);
    r.h.pause();
    r.expect("Paused", |e| matches!(e, Event::Paused(true)));
    let ev = r.advance(10_000);
    assert!(snaps(&ev).is_empty());
    assert_eq!(r.ctl.list_reads(), 0);
}

#[test]
fn stale_entries_age_out() {
    let sim = SimBackend::demo(1);
    let flaky = sim
        .airspace()
        .bss
        .iter()
        .find(|b| b.flaky)
        .expect("the demo has a flaky extender")
        .bssid;
    let r = Rig::new(
        sim,
        MonitorConfig {
            stale_ms: 20_000,
            ..MonitorConfig::default()
        },
    );
    r.started();
    // The extender is absent from 120 s to 200 s of every 240 s.
    let ev = r.advance(126_500);
    let last = *snaps(&ev).last().unwrap();
    assert_eq!(last.at_ms, 126_500);
    let i = last.bss.iter().position(|b| b.bssid == flaky).unwrap();
    assert!(last.stale[i] && last.bss[i].stale);
    assert_eq!(last.bss[i].last_seen_ms, 116_500);
    assert!(last.fresh().all(|b| b.bssid != flaky));
    // Dropped once not heard for more than 20 s.
    let ev = r.advance(15_000);
    let last = *snaps(&ev).last().unwrap();
    assert_eq!(last.at_ms, 141_500);
    assert!(last.bss.iter().all(|b| b.bssid != flaky));
    // Back when it returns.
    let ev = r.advance(65_000);
    let last = *snaps(&ev).last().unwrap();
    assert!(last.fresh().any(|b| b.bssid == flaky));
}

#[test]
fn consent_denied_then_granted() {
    let r = Rig::new(
        SimBackend::demo(1).with_consent_denied(true),
        MonitorConfig::default(),
    );
    r.started();
    r.expect("ConsentDenied", |e| matches!(e, Event::ConsentDenied));
    // Retried every round, quietly and without scans or full reads.
    let ev = r.advance(20_000);
    assert!(snaps(&ev).is_empty());
    assert_eq!(count(&ev, |e| matches!(e, Event::ConsentDenied)), 0);
    assert_eq!(r.ctl.scan_requests(), 0);
    assert_eq!(r.ctl.list_reads(), 0);
    // An explicit retry answers again.
    r.h.scan_now();
    let ev = r.advance(10);
    assert_eq!(count(&ev, |e| matches!(e, Event::ConsentDenied)), 1);
    // Granted: the next round scans normally.
    r.ctl.set_consent_denied(false);
    let ev = r.advance(5000);
    assert!(snaps(&ev).is_empty());
    let ev = r.advance(1500);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].scan, ScanWait::Completed);
    assert!(s[0].bss.len() > 30);
    // Denied again later.
    r.ctl.set_consent_denied(true);
    let ev = r.advance(5000);
    assert_eq!(count(&ev, |e| matches!(e, Event::ConsentDenied)), 1);
}

#[test]
fn no_adapter_retries_every_ten_seconds() {
    let r = Rig::new(
        SimBackend::demo(1).with_no_adapter(true),
        MonitorConfig::default(),
    );
    r.expect("NoAdapter", |e| matches!(e, Event::NoAdapter));
    let ev = r.advance(9000);
    assert!(ev.is_empty(), "{ev:?}");
    r.ctl.set_no_adapter(false);
    // The retry at 10 s finds it.
    let ev = r.advance(1000);
    assert_eq!(count(&ev, |e| matches!(e, Event::Started { .. })), 1);
    assert_eq!(times(&r.advance(1500)), vec![11_500]);
    // Back to the normal interval.
    assert_eq!(times(&r.advance(5000)), vec![16_500]);
}

#[test]
fn no_adapter_answers_an_explicit_retry() {
    let r = Rig::new(
        SimBackend::demo(1).with_no_adapter(true),
        MonitorConfig::default(),
    );
    r.expect("NoAdapter", |e| matches!(e, Event::NoAdapter));
    let ev = r.advance(25_000);
    assert_eq!(count(&ev, |e| matches!(e, Event::NoAdapter)), 0);
    r.h.scan_now();
    let ev = r.advance(10);
    assert_eq!(count(&ev, |e| matches!(e, Event::NoAdapter)), 1);
}

#[test]
fn adapter_gone_falls_back_to_another_interface() {
    let r = Rig::new(
        SimBackend::demo(1)
            .with_second_interface()
            .with_adapter_gone_at(5800),
        MonitorConfig::default(),
    );
    assert_eq!(r.started(), DEMO_IFACE);
    assert_eq!(times(&r.advance(1500)), vec![1500]);
    // Gone in the middle of the second scan.
    let ev = r.advance(4400);
    let kinds: Vec<&str> = ev
        .iter()
        .map(|e| match e {
            Event::AdapterGone => "gone",
            Event::Note(Note::InterfaceChanged) => "changed",
            Event::Started { .. } => "started",
            Event::Snapshot(_) => "snapshot",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, vec!["gone", "changed", "started"]);
    let Some(Event::Started { interfaces, active }) = ev.get(2) else {
        unreachable!()
    };
    assert_eq!(active.id, DEMO_IFACE_2);
    assert_eq!(interfaces.len(), 1);
    // A fresh set on the new interface, at once.
    let ev = r.advance(1500);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].iface.id, DEMO_IFACE_2);
    assert_eq!(s[0].seq, 2);
    assert!(s[0].connection.is_none());
    assert!(s[0].bss.iter().all(|b| !b.stale && b.first_seen_ms == 7300));
}

#[test]
fn adapter_gone_without_another_is_no_adapter() {
    let r = Rig::new(
        SimBackend::demo(1).with_adapter_gone_at(8000),
        MonitorConfig::default(),
    );
    r.started();
    let ev = r.advance(9000);
    assert_eq!(times(&ev), vec![1500, 6500]);
    // Noticed at the next round.
    let ev = r.advance(1000);
    assert_eq!(count(&ev, |e| matches!(e, Event::AdapterGone)), 1);
    assert_eq!(count(&ev, |e| matches!(e, Event::NoAdapter)), 1);
    r.ctl.set_adapter_gone_at(None);
    let ev = r.advance(10_000);
    assert_eq!(count(&ev, |e| matches!(e, Event::Started { .. })), 1);
}

#[test]
fn timed_out_and_failed_scans_read_the_cache() {
    let r = Rig::new(
        SimBackend::demo(1).with_scan_outcome(SimScan::Never),
        MonitorConfig::default(),
    );
    r.started();
    let ev = r.advance(5000);
    assert_eq!(notes(&ev), vec![Note::ScanTimedOut]);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(
        (s[0].at_ms, s[0].scan, s[0].from_cache),
        (5000, ScanWait::TimedOut, true)
    );
    assert!(s[0].bss.len() > 30);
    r.ctl.set_scan_outcome(SimScan::Fail(DEMO_SCAN_FAIL_REASON));
    // The round of 5000 (already running) ends at its deadline as failed.
    let ev = r.advance(5000);
    assert_eq!(notes(&ev), vec![Note::ScanFailed(DEMO_SCAN_FAIL_REASON)]);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].scan, ScanWait::Failed(DEMO_SCAN_FAIL_REASON));
    assert!(s[0].from_cache);
}

#[test]
fn no_scan_mode_only_reads_the_list() {
    let r = Rig::new(
        SimBackend::demo(1),
        MonitorConfig {
            scan: false,
            ..MonitorConfig::default()
        },
    );
    r.started();
    let ev = r.advance(10);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(
        (s[0].at_ms, s[0].scan, s[0].from_cache),
        (0, ScanWait::NotRequested, true)
    );
    assert_eq!(times(&r.advance(10_000)), vec![5000, 10_000]);
    assert_eq!(r.ctl.scan_requests(), 0);
}

#[test]
fn interface_switch_and_configured_interface() {
    let r = Rig::new(
        SimBackend::demo(1).with_second_interface(),
        MonitorConfig {
            interface: Some(format!("{{{}}}", DEMO_IFACE_2.to_uppercase())),
            ..MonitorConfig::default()
        },
    );
    assert_eq!(r.started(), DEMO_IFACE_2);
    r.advance(1500);
    r.h.set_interface(DEMO_IFACE.to_string());
    assert_eq!(r.started(), DEMO_IFACE);
    let ev = r.advance(1500);
    let s = snaps(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].iface.id, DEMO_IFACE);
    assert!(s[0].connection.is_some());
    // An unknown id keeps the active interface.
    r.h.set_interface("nonsense".into());
    let ev = r.advance(10);
    assert_eq!(count(&ev, |e| matches!(e, Event::Started { .. })), 0);
}

#[test]
fn a_missing_configured_interface_falls_back_with_a_note() {
    let r = Rig::new(
        SimBackend::demo(1),
        MonitorConfig {
            interface: Some("00000000-0000-0000-0000-000000000000".into()),
            ..MonitorConfig::default()
        },
    );
    r.expect("note", |e| matches!(e, Event::Note(Note::InterfaceChanged)));
    assert_eq!(r.started(), DEMO_IFACE);
}

#[test]
fn commands_are_served_promptly_in_real_time() {
    let sim = SimBackend::demo_realtime(1).with_scan_latency(3000);
    let (h, rx) = start(Box::new(sim), MonitorConfig::default());
    let recv = |what: &str, f: &dyn Fn(&Event) -> bool| -> Duration {
        let t = Instant::now();
        loop {
            match rx.recv_timeout(WAIT) {
                Ok(e) if f(&e) => return t.elapsed(),
                Ok(_) => {}
                Err(_) => panic!("no {what}"),
            }
        }
    };
    recv("Started", &|e| matches!(e, Event::Started { .. }));
    // In the middle of a scan wait.
    std::thread::sleep(Duration::from_millis(50));
    h.pause();
    let d = recv("Paused", &|e| matches!(e, Event::Paused(true)));
    assert!(d < Duration::from_millis(250), "{d:?}");
    h.resume();
    let d = recv("resumed", &|e| matches!(e, Event::Paused(false)));
    assert!(d < Duration::from_millis(250), "{d:?}");
    let t = Instant::now();
    h.stop();
    recv("Stopped", &|e| matches!(e, Event::Stopped));
    assert!(t.elapsed() < Duration::from_millis(250));
    let t = Instant::now();
    drop(h);
    assert!(t.elapsed() < Duration::from_millis(250));
}

#[test]
fn dropping_the_handle_stops_the_loop() {
    let sim = SimBackend::demo_realtime(1);
    let (h, rx) = start(Box::new(sim), MonitorConfig::default());
    let t = Instant::now();
    drop(h);
    assert!(t.elapsed() < Duration::from_secs(1));
    let ev: Vec<Event> = rx.try_iter().collect();
    assert!(matches!(ev.last(), Some(Event::Stopped)), "{ev:?}");
}

#[test]
fn dropping_the_receiver_ends_the_loop() {
    let r = Rig::demo();
    r.started();
    let Rig { h, rx, clock, .. } = r;
    drop(rx);
    // The next event fails to send and the loop ends.
    clock.advance(1500);
    let t = Instant::now();
    drop(h);
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_slow_consumer_loses_snapshots_not_state() {
    let r = Rig::demo();
    r.started();
    // 100 rounds without reading: the channel keeps 64 events.
    r.clock.advance(500_000);
    let ev = r.drain();
    assert!(ev.len() <= airring_engine::monitor::EVENT_QUEUE);
    // The loop is still alive and in step.
    r.h.scan_now();
    let ev = r.advance(1500);
    assert_eq!(times(&ev), vec![501_500]);
}
