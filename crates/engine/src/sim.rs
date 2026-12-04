//! [`SimBackend`]: the adapter simulated over the demo airspace of
//! `airring-core` ([`synth::demo_airspace`]), for the tests and `--demo`.
//!
//! The airspace is a pure function of seed and time, so the simulator only
//! has to model the adapter around it:
//!
//! * **Scans.** [`Backend::request_scan`] starts a scan that ends
//!   [`DEFAULT_SCAN_LATENCY_MS`] later (a request made while one runs is
//!   merged into it, as Windows does); the list then holds the airspace at
//!   the moment the scan ended. Windows' own background scan every
//!   [`BACKGROUND_SCAN_MS`] refreshes the list too, so `--no-scan` still
//!   changes now and then.
//! * **Interfaces.** One demo adapter (6 GHz capable, connected to the
//!   demo's home network), optionally a second one (not connected) to test
//!   the fallback when the first goes away.
//! * **Failures.** Location consent denied, no adapter at all, the adapter
//!   removed at a given time, scans that fail or never finish. Each can be
//!   set up front ([`SimOptions`]) or switched while the scan loop runs
//!   ([`SimControl`]).
//!
//! ## Clocks
//!
//! [`SimBackend::demo_realtime`] runs on the wall clock (for `--demo`).
//! [`SimBackend::demo`] runs on a virtual clock ([`SimClock`]) that moves
//! only when a test calls [`SimClock::advance`]: the advance steps from one
//! wake-up of the sleeping scan loop to the next, and returns once the loop
//! has done its work and sleeps again, so every event up to the new time is
//! in the channel and tests are exact and fast. With
//! [`SimBackend::with_auto_advance`] the virtual clock instead jumps to
//! whatever time the loop sleeps until (free-running; used by CLI tests).

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use airring_core::bss::Observation;
use airring_core::synth::{self, DemoAirspace, DemoBss};
use airring_core::text;
use airring_core::types::WifiGen;

use crate::backend::{Backend, ConnInfo, ConsentState, IfaceInfo, ScanWait, Wake, gone};

/// How long a simulated scan takes, ms (the measured scans took 1.35–3.54
/// s, most about 1.5 s).
pub const DEFAULT_SCAN_LATENCY_MS: u64 = 1500;
/// Windows scans by itself about this often while disconnected, ms
/// (measured: every ≈ 61 s).
pub const BACKGROUND_SCAN_MS: u64 = 61_000;
/// Id of the first demo interface (an invented GUID).
pub const DEMO_IFACE: &str = "a1e0c0de-0000-4000-8000-000000000001";
/// Id of the optional second demo interface.
pub const DEMO_IFACE_2: &str = "a1e0c0de-0000-4000-8000-000000000002";
/// `WLAN_REASON_CODE` a failing simulated scan reports by default.
pub const DEMO_SCAN_FAIL_REASON: u32 = 0x0003_0005;
/// How long a virtual-time sleep blocks in real time before it re-checks
/// (a safety net; rings and advances wake it at once).
const VIRTUAL_SLEEP_CAP: Duration = Duration::from_millis(500);
/// How long [`SimClock::advance`] waits for the scan loop to go to sleep.
const IDLE_WAIT: Duration = Duration::from_secs(3);

/// What a simulated scan does when its time is up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SimScan {
    /// It completes and refreshes the list.
    #[default]
    Complete,
    /// It fails with this reason code (the list stays as it was).
    Fail(u32),
    /// It never ends (no notification at all).
    Never,
}

/// Up-front options of a [`SimBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimOptions {
    /// Location consent is denied.
    pub consent_denied: bool,
    /// No Wi-Fi interface at all.
    pub no_adapter: bool,
    /// The first interface disappears at this time (ms on the backend's
    /// clock).
    pub adapter_gone_at_ms: Option<u64>,
    /// Scan duration, ms.
    pub scan_latency_ms: u64,
    /// A second (disconnected) interface is present.
    pub second_interface: bool,
    /// What scans do.
    pub scan_outcome: SimScan,
}

impl Default for SimOptions {
    fn default() -> SimOptions {
        SimOptions {
            consent_denied: false,
            no_adapter: false,
            adapter_gone_at_ms: None,
            scan_latency_ms: DEFAULT_SCAN_LATENCY_MS,
            second_interface: false,
            scan_outcome: SimScan::Complete,
        }
    }
}

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Mode {
    Real(Instant),
    Virtual { auto: bool },
}

#[derive(Debug, Clone, Copy)]
struct Sleeper {
    epoch: u64,
    until: u64,
}

#[derive(Debug, Default)]
struct ClockState {
    now: u64,
    epoch: u64,
    sleeper: Option<Sleeper>,
    wakes: Vec<Wake>,
}

#[derive(Debug)]
struct ClockInner {
    mode: Mode,
    state: Mutex<ClockState>,
    idle: Condvar,
}

/// The simulator's clock: wall-clock or virtual (see the module docs).
/// Clones share the clock, so a test keeps one while the backend runs in
/// the scan loop.
#[derive(Clone, Debug)]
pub struct SimClock(Arc<ClockInner>);

impl SimClock {
    fn new(mode: Mode) -> SimClock {
        SimClock(Arc::new(ClockInner {
            mode,
            state: Mutex::new(ClockState::default()),
            idle: Condvar::new(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, ClockState> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the clock is virtual.
    pub fn is_virtual(&self) -> bool {
        matches!(self.0.mode, Mode::Virtual { .. })
    }

    /// The current time, ms.
    pub fn now_ms(&self) -> u64 {
        match self.0.mode {
            Mode::Real(t0) => u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX),
            Mode::Virtual { .. } => self.state().now,
        }
    }

    /// Sleeps until `until_ms` or a ring of `wake` (see
    /// [`Backend::sleep_until`]).
    fn sleep(&self, until_ms: u64, wake: &Wake) {
        match self.0.mode {
            Mode::Real(_) => {
                let now = self.now_ms();
                if until_ms > now {
                    wake.wait(Duration::from_millis(until_ms - now));
                }
            }
            Mode::Virtual { auto } => {
                {
                    let mut st = self.state();
                    if !st.wakes.iter().any(|w| w.same(wake)) {
                        st.wakes.push(wake.clone());
                    }
                    if st.now >= until_ms {
                        return;
                    }
                    if auto && until_ms != u64::MAX {
                        // Free-running: the time jumps to the wake-up, but
                        // a pending ring (a command) is served first.
                        if !wake.take() {
                            st.now = until_ms;
                            st.epoch += 1;
                        } else {
                            // Leave the ring for the caller's loop to see.
                            wake.ring();
                        }
                        return;
                    }
                    st.sleeper = Some(Sleeper {
                        epoch: st.epoch,
                        until: until_ms,
                    });
                    self.0.idle.notify_all();
                }
                wake.wait(VIRTUAL_SLEEP_CAP);
                self.state().sleeper = None;
            }
        }
    }

    /// Moves a virtual clock forward by `ms`, stepping from one wake-up of
    /// the sleeping scan loop to the next, and returns when the loop sleeps
    /// again after the last step (so its events up to the new time have
    /// been sent). If the loop does not go to sleep within a few seconds
    /// (it has stopped), the time is moved anyway. No effect on a
    /// wall-clock.
    pub fn advance(&self, ms: u64) {
        if !self.is_virtual() {
            return;
        }
        let end = self.state().now.saturating_add(ms);
        loop {
            let (mut st, idle) = self.wait_idle(self.state());
            if st.now >= end {
                break;
            }
            let target = match st.sleeper {
                Some(s) if idle && s.until > st.now && s.until < end => s.until,
                _ => end,
            };
            st.now = target;
            st.epoch += 1;
            let wakes = st.wakes.clone();
            drop(st);
            for w in &wakes {
                w.ring();
            }
            if !idle {
                // Nobody sleeps (the loop has ended): no point waiting.
                break;
            }
        }
    }

    /// Waits (bounded) until the scan loop sleeps at the current time.
    pub fn settle(&self) {
        if self.is_virtual() {
            drop(self.wait_idle(self.state()).0);
        }
    }

    /// Waits until the loop sleeps at the current epoch; `false` on
    /// timeout.
    fn wait_idle<'a>(
        &'a self,
        st: MutexGuard<'a, ClockState>,
    ) -> (MutexGuard<'a, ClockState>, bool) {
        let (st, res) = self
            .0
            .idle
            .wait_timeout_while(st, IDLE_WAIT, |st| {
                // Asleep at the current time, with no command waiting.
                !(st.sleeper.is_some_and(|s| s.epoch == st.epoch)
                    && st.wakes.iter().all(|w| !w.is_rung()))
            })
            .unwrap_or_else(PoisonError::into_inner);
        (st, !res.timed_out())
    }
}

// ---------------------------------------------------------------------------
// Control
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Control {
    consent_denied: AtomicBool,
    no_adapter: AtomicBool,
    /// `u64::MAX` = never.
    gone_at: AtomicU64,
    /// 0 complete, 1 fail, 2 never.
    scan_mode: AtomicU32,
    fail_reason: AtomicU32,
    scan_requests: AtomicU64,
    list_reads: AtomicU64,
}

/// Switches the simulated failures while the scan loop runs, and counts
/// what the loop asked for. Clones share the state.
#[derive(Clone, Debug)]
pub struct SimControl(Arc<Control>);

impl SimControl {
    fn new(o: &SimOptions) -> SimControl {
        let c = SimControl(Arc::new(Control {
            consent_denied: AtomicBool::new(o.consent_denied),
            no_adapter: AtomicBool::new(o.no_adapter),
            gone_at: AtomicU64::new(o.adapter_gone_at_ms.unwrap_or(u64::MAX)),
            scan_mode: AtomicU32::new(0),
            fail_reason: AtomicU32::new(0),
            scan_requests: AtomicU64::new(0),
            list_reads: AtomicU64::new(0),
        }));
        c.set_scan_outcome(o.scan_outcome);
        c
    }

    /// Denies or grants location consent.
    pub fn set_consent_denied(&self, denied: bool) {
        self.0.consent_denied.store(denied, Ordering::SeqCst);
    }

    /// Removes (or brings back) every interface.
    pub fn set_no_adapter(&self, none: bool) {
        self.0.no_adapter.store(none, Ordering::SeqCst);
    }

    /// The first interface is gone from this time on (`None`: present).
    pub fn set_adapter_gone_at(&self, at_ms: Option<u64>) {
        self.0
            .gone_at
            .store(at_ms.unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// What scans do from now on.
    pub fn set_scan_outcome(&self, s: SimScan) {
        let (mode, reason) = match s {
            SimScan::Complete => (0, 0),
            SimScan::Fail(r) => (1, r),
            SimScan::Never => (2, 0),
        };
        self.0.fail_reason.store(reason, Ordering::SeqCst);
        self.0.scan_mode.store(mode, Ordering::SeqCst);
    }

    fn scan_outcome(&self) -> SimScan {
        match self.0.scan_mode.load(Ordering::SeqCst) {
            1 => SimScan::Fail(self.0.fail_reason.load(Ordering::SeqCst)),
            2 => SimScan::Never,
            _ => SimScan::Complete,
        }
    }

    /// How many scans were requested so far.
    pub fn scan_requests(&self) -> u64 {
        self.0.scan_requests.load(Ordering::SeqCst)
    }

    /// How many times the BSS list was read so far.
    pub fn list_reads(&self) -> u64 {
        self.0.list_reads.load(Ordering::SeqCst)
    }

    fn consent_denied(&self) -> bool {
        self.0.consent_denied.load(Ordering::SeqCst)
    }

    fn present(&self, iface: &str, second: bool, now: u64) -> bool {
        if self.0.no_adapter.load(Ordering::SeqCst) {
            return false;
        }
        match iface {
            DEMO_IFACE => now < self.0.gone_at.load(Ordering::SeqCst),
            DEMO_IFACE_2 => second,
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Backend
// ---------------------------------------------------------------------------

/// The simulated adapter; see the module docs.
#[derive(Debug)]
pub struct SimBackend {
    air: DemoAirspace,
    clock: SimClock,
    ctl: SimControl,
    latency_ms: u64,
    second: bool,
    /// The running scan: interface and end time.
    pending: Option<(String, u64)>,
    /// When the latest requested scan ended (the list's time), ms.
    list_ms: u64,
    /// For waits made without the loop's wake.
    own_wake: Wake,
    /// The end of a finished, uncollected scan that a sleep already woke
    /// for (a loop paused mid-scan does not collect it: waking for it
    /// again would spin).
    told_end: Option<u64>,
}

impl SimBackend {
    /// The demo airspace of `seed` on a virtual clock (tests).
    pub fn demo(seed: u64) -> SimBackend {
        SimBackend::new(seed, SimOptions::default(), false)
    }

    /// The demo airspace of `seed` on the wall clock (`--demo`).
    pub fn demo_realtime(seed: u64) -> SimBackend {
        SimBackend::new(seed, SimOptions::default(), true)
    }

    /// A simulator with explicit options, on the wall clock (`realtime`)
    /// or a virtual one.
    pub fn new(seed: u64, opts: SimOptions, realtime: bool) -> SimBackend {
        let mode = if realtime {
            Mode::Real(Instant::now())
        } else {
            Mode::Virtual { auto: false }
        };
        SimBackend {
            air: synth::demo_airspace(seed),
            clock: SimClock::new(mode),
            ctl: SimControl::new(&opts),
            latency_ms: opts.scan_latency_ms,
            second: opts.second_interface,
            pending: None,
            list_ms: 0,
            own_wake: Wake::new(),
            told_end: None,
        }
    }

    /// Makes a virtual clock free-running: it jumps to whatever time the
    /// scan loop sleeps until (no effect on a wall-clock).
    pub fn with_auto_advance(mut self) -> SimBackend {
        if self.clock.is_virtual() {
            self.clock = SimClock::new(Mode::Virtual { auto: true });
        }
        self
    }

    /// Location consent denied (or granted).
    pub fn with_consent_denied(self, denied: bool) -> SimBackend {
        self.ctl.set_consent_denied(denied);
        self
    }

    /// No Wi-Fi interface at all (or the normal set).
    pub fn with_no_adapter(self, none: bool) -> SimBackend {
        self.ctl.set_no_adapter(none);
        self
    }

    /// The first interface disappears at `at_ms`.
    pub fn with_adapter_gone_at(self, at_ms: u64) -> SimBackend {
        self.ctl.set_adapter_gone_at(Some(at_ms));
        self
    }

    /// Scan duration, ms.
    pub fn with_scan_latency(mut self, ms: u64) -> SimBackend {
        self.latency_ms = ms;
        self
    }

    /// Adds a second, disconnected interface.
    pub fn with_second_interface(mut self) -> SimBackend {
        self.second = true;
        self
    }

    /// What scans do.
    pub fn with_scan_outcome(self, s: SimScan) -> SimBackend {
        self.ctl.set_scan_outcome(s);
        self
    }

    /// The clock (keep a clone to advance a virtual clock from a test).
    pub fn clock(&self) -> SimClock {
        self.clock.clone()
    }

    /// The failure switches and counters.
    pub fn control(&self) -> SimControl {
        self.ctl.clone()
    }

    /// Advances a virtual clock (see [`SimClock::advance`]).
    pub fn advance(&self, ms: u64) {
        self.clock.advance(ms);
    }

    /// The demo airspace.
    pub fn airspace(&self) -> &DemoAirspace {
        &self.air
    }

    fn check(&self, iface: &str) -> io::Result<()> {
        if !self.ctl.present(iface, self.second, self.clock.now_ms()) {
            return Err(gone(iface));
        }
        if self.ctl.consent_denied() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "location consent denied (simulated)",
            ));
        }
        Ok(())
    }

    /// Settles a running scan whose time is up; returns its outcome.
    fn settle_scan(&mut self, now: u64) -> Option<ScanWait> {
        let (_, end) = self.pending.as_ref()?;
        let end = *end;
        let outcome = self.ctl.scan_outcome();
        if outcome == SimScan::Never || now < end {
            return None;
        }
        self.pending = None;
        Some(match outcome {
            SimScan::Fail(r) => ScanWait::Failed(r),
            _ => {
                self.list_ms = self.list_ms.max(end);
                ScanWait::Completed
            }
        })
    }

    /// The next time something happens by itself: the running scan ends
    /// or the first interface goes away.
    fn next_news(&self, now: u64) -> u64 {
        let scan = match &self.pending {
            Some((_, end)) if self.ctl.scan_outcome() != SimScan::Never => *end,
            _ => u64::MAX,
        };
        scan.min(self.gone_news(now))
    }

    /// When the first interface goes away, if that is still ahead.
    fn gone_news(&self, now: u64) -> u64 {
        let gone_at = self.ctl.0.gone_at.load(Ordering::SeqCst);
        if gone_at > now { gone_at } else { u64::MAX }
    }

    fn iface_info(&self, id: &str) -> IfaceInfo {
        let first = id == DEMO_IFACE;
        let connected = first && self.air.connected().is_some();
        IfaceInfo {
            id: id.to_string(),
            description: if first {
                "Demo Wi-Fi 6E adapter".into()
            } else {
                "Demo USB Wi-Fi adapter".into()
            },
            connected,
            state: if connected {
                "connected".into()
            } else {
                "disconnected".into()
            },
            six_ghz: first,
        }
    }
}

/// The PHY name of a demo BSS's generation.
fn phy_name(g: WifiGen) -> &'static str {
    match g {
        WifiGen::Legacy => "802.11g",
        WifiGen::Wifi4 => "802.11n",
        WifiGen::Wifi5 => "802.11ac",
        WifiGen::Wifi6 | WifiGen::Wifi6E => "802.11ax",
        WifiGen::Wifi7 => "802.11be",
    }
}

/// The connection to a demo BSS at `t_ms`.
fn demo_connection(b: &DemoBss, t_ms: u64) -> ConnInfo {
    let rssi = b.rssi_at(t_ms);
    ConnInfo {
        ssid: text::ssid_display(&b.ssid),
        bssid: b.bssid.bytes(),
        signal_quality: u32::try_from((2 * (rssi + 100)).clamp(0, 100)).unwrap_or(0),
        rssi_dbm: Some(rssi),
        rx_rate_kbps: 1_201_000,
        tx_rate_kbps: 960_800,
        phy: phy_name(b.generation).into(),
        auth: "WPA3-Personal".into(),
        cipher: "CCMP".into(),
    }
}

impl Backend for SimBackend {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        let now = self.clock.now_ms();
        Ok([DEMO_IFACE, DEMO_IFACE_2]
            .into_iter()
            .filter(|id| self.ctl.present(id, self.second, now))
            .map(|id| self.iface_info(id))
            .collect())
    }

    fn request_scan(&mut self, iface: &str) -> io::Result<()> {
        self.check(iface)?;
        self.ctl.0.scan_requests.fetch_add(1, Ordering::SeqCst);
        let now = self.clock.now_ms();
        let _ = self.settle_scan(now);
        match &self.pending {
            // Merged into the running scan.
            Some((id, end)) if id == iface && *end > now => {}
            _ => self.pending = Some((iface.to_string(), now.saturating_add(self.latency_ms))),
        }
        Ok(())
    }

    fn wait_scan(&mut self, iface: &str, timeout: Duration) -> ScanWait {
        let start = self.clock.now_ms();
        let deadline = start.saturating_add(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX));
        loop {
            let now = self.clock.now_ms();
            if !self.ctl.present(iface, self.second, now) {
                self.pending = None;
                return ScanWait::InterfaceGone;
            }
            if !self.pending.as_ref().is_some_and(|(id, _)| id == iface) {
                return ScanWait::TimedOut;
            }
            if let Some(w) = self.settle_scan(now) {
                return w;
            }
            if now >= deadline {
                return ScanWait::TimedOut;
            }
            let until = deadline.min(self.next_news(now));
            let wake = self.own_wake.clone();
            self.clock.sleep(until, &wake);
        }
    }

    fn bss_list(&mut self, iface: &str) -> io::Result<Vec<Observation>> {
        self.check(iface)?;
        self.ctl.0.list_reads.fetch_add(1, Ordering::SeqCst);
        let now = self.clock.now_ms();
        let _ = self.settle_scan(now);
        let background = now / BACKGROUND_SCAN_MS * BACKGROUND_SCAN_MS;
        Ok(self.air.observations(self.list_ms.max(background)))
    }

    fn connection(&mut self, iface: &str) -> io::Result<Option<ConnInfo>> {
        self.check(iface)?;
        if iface != DEMO_IFACE {
            return Ok(None);
        }
        let now = self.clock.now_ms();
        Ok(self.air.connected().map(|b| demo_connection(b, now)))
    }

    fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    fn consent(&mut self, iface: &str) -> ConsentState {
        if !self.ctl.present(iface, self.second, self.clock.now_ms()) {
            ConsentState::Unknown
        } else if self.ctl.consent_denied() {
            ConsentState::Denied
        } else {
            ConsentState::Granted
        }
    }

    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        let now = self.clock.now_ms();
        let mut news = self.next_news(now);
        if news <= now {
            // A finished scan nobody collected wakes the sleeper once (as
            // WinBackend's notification ring does); a paused loop leaves it
            // there, and waking for it again would spin.
            let end = self.pending.as_ref().map(|(_, end)| *end);
            if self.told_end == end {
                news = self.gone_news(now);
            } else {
                self.told_end = end;
            }
        }
        self.clock.sleep(until_ms.min(news), wake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_cycle_on_virtual_time() {
        let mut s = SimBackend::demo(1).with_auto_advance();
        let ifaces = s.interfaces().unwrap();
        assert_eq!(ifaces.len(), 1);
        assert_eq!(ifaces[0].id, DEMO_IFACE);
        assert!(ifaces[0].connected && ifaces[0].six_ghz);
        s.request_scan(DEMO_IFACE).unwrap();
        assert_eq!(s.wait_scan(DEMO_IFACE, Duration::ZERO), ScanWait::TimedOut);
        assert_eq!(
            s.wait_scan(DEMO_IFACE, Duration::from_secs(5)),
            ScanWait::Completed
        );
        assert_eq!(s.now_ms(), DEFAULT_SCAN_LATENCY_MS);
        let list = s.bss_list(DEMO_IFACE).unwrap();
        assert!(list.len() > 30);
        assert!(list.iter().all(|o| o.seen_ms == DEFAULT_SCAN_LATENCY_MS));
        let c = s.connection(DEMO_IFACE).unwrap().unwrap();
        assert!(list.iter().any(|o| o.bssid == c.bssid && o.connected));
        // No request pending: nothing to wait for.
        assert_eq!(s.wait_scan(DEMO_IFACE, Duration::ZERO), ScanWait::TimedOut);
    }

    #[test]
    fn requests_merge_and_failures() {
        let mut s = SimBackend::demo(1).with_auto_advance();
        s.request_scan(DEMO_IFACE).unwrap();
        s.request_scan(DEMO_IFACE).unwrap();
        assert_eq!(s.control().scan_requests(), 2);
        assert_eq!(
            s.wait_scan(DEMO_IFACE, Duration::from_secs(5)),
            ScanWait::Completed
        );
        assert_eq!(s.now_ms(), DEFAULT_SCAN_LATENCY_MS);
        s.control().set_scan_outcome(SimScan::Fail(7));
        s.request_scan(DEMO_IFACE).unwrap();
        assert_eq!(
            s.wait_scan(DEMO_IFACE, Duration::from_secs(5)),
            ScanWait::Failed(7)
        );
        s.control().set_scan_outcome(SimScan::Never);
        s.request_scan(DEMO_IFACE).unwrap();
        let t = s.now_ms();
        assert_eq!(
            s.wait_scan(DEMO_IFACE, Duration::from_secs(5)),
            ScanWait::TimedOut
        );
        assert_eq!(s.now_ms(), t + 5000);
    }

    #[test]
    fn consent_and_adapters() {
        let mut s = SimBackend::demo(1)
            .with_auto_advance()
            .with_consent_denied(true)
            .with_second_interface();
        assert_eq!(s.interfaces().unwrap().len(), 2);
        let e = s.bss_list(DEMO_IFACE).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(s.consent(DEMO_IFACE), ConsentState::Denied);
        s.control().set_consent_denied(false);
        assert_eq!(s.consent(DEMO_IFACE), ConsentState::Granted);
        assert!(s.connection(DEMO_IFACE_2).unwrap().is_none());
        s.control().set_adapter_gone_at(Some(0));
        let ids: Vec<String> = s.interfaces().unwrap().into_iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![DEMO_IFACE_2.to_string()]);
        let e = s.bss_list(DEMO_IFACE).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        s.control().set_no_adapter(true);
        assert!(s.interfaces().unwrap().is_empty());
    }

    #[test]
    fn manual_clock_steps_to_the_sleeper() {
        let s = SimBackend::demo(1);
        let clock = s.clock();
        let wake = Wake::new();
        let w2 = wake.clone();
        let c2 = clock.clone();
        let h = std::thread::spawn(move || {
            // Sleep to 1000, then to 2500.
            while c2.now_ms() < 1000 {
                c2.sleep(1000, &w2);
            }
            let a = c2.now_ms();
            while c2.now_ms() < 2500 {
                c2.sleep(2500, &w2);
            }
            (a, c2.now_ms())
        });
        clock.advance(10_000);
        let (a, b) = h.join().unwrap();
        assert_eq!(a, 1000);
        assert_eq!(b, 2500);
        assert_eq!(clock.now_ms(), 10_000);
    }

    #[test]
    fn realtime_clock_moves() {
        let s = SimBackend::demo_realtime(1);
        let t = s.now_ms();
        std::thread::sleep(Duration::from_millis(15));
        assert!(s.now_ms() >= t + 10);
        // advance is a no-op on the wall clock.
        s.advance(100_000);
        assert!(s.now_ms() < 100_000);
    }

    #[test]
    fn an_uncollected_scan_wakes_a_sleeper_once() {
        // A loop paused mid-scan never collects the scan: the first sleep
        // returns at once (the news), the next ones really sleep.
        let opts = SimOptions {
            scan_latency_ms: 5,
            ..SimOptions::default()
        };
        let mut s = SimBackend::new(1, opts, true);
        s.request_scan(DEMO_IFACE).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let wake = Wake::new();
        let t = Instant::now();
        s.sleep_until(s.now_ms() + 2_000, &wake);
        assert!(t.elapsed() < Duration::from_millis(1_000));
        let t = Instant::now();
        s.sleep_until(s.now_ms() + 150, &wake);
        assert!(t.elapsed() >= Duration::from_millis(100));
        // It is still there for the wait to collect.
        assert_eq!(s.wait_scan(DEMO_IFACE, Duration::ZERO), ScanWait::Completed);
    }
}
