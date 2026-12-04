//! The scan loop (SPEC.md §1.3): [`start`] runs it on its own thread over
//! a [`Backend`] and streams [`Event`]s; [`MonitorHandle`] sends it
//! commands.
//!
//! One **round** (every [`MonitorConfig::interval`], or at once on
//! [`MonitorHandle::scan_now`]):
//!
//! 1. Enumerate the interfaces (cheap). A changed set re-sends
//!    [`Event::Started`]; the active interface missing from it is
//!    [`Event::AdapterGone`].
//! 2. While location consent is denied, only check it again (one cheap
//!    gated read) and send [`Event::ConsentDenied`]; once granted, go on.
//! 3. Request a scan and wait up to [`MonitorConfig::wait_timeout`] for its
//!    end. The wait sleeps in [`Backend::sleep_until`] and wakes at once on
//!    a command or when the backend has the result. Windows merges requests
//!    made during a running scan, and a scan that fails or times out still
//!    leaves the cached list, so the list is read in every case
//!    ([`Snapshot::from_cache`] then says so).
//! 4. Read the list and the connection, mark the connected BSS, merge into
//!    a [`BssSet`] (entries missing from a scan stay as stale until
//!    [`MonitorConfig::stale_ms`] after they were last heard), compute the
//!    channel advice over the **fresh** entries (what the GUI shows by
//!    default; the own network excluded), and send a [`Snapshot`].
//!
//! Failures: no interface (or the WLAN service stopped) sends
//! [`Event::NoAdapter`] and retries every [`NO_ADAPTER_RETRY`]; the active
//! interface going away (`NotFound`, `interface_removal`, missing from the
//! list) sends [`Event::AdapterGone`], forgets the BSS set and continues on
//! another interface ([`Note::InterfaceChanged`] + [`Event::Started`]) or
//! reports [`Event::NoAdapter`]. `ConsentDenied` and `NoAdapter` are sent
//! when the state is entered and again after every explicit
//! [`MonitorHandle::scan_now`] retry that finds it unchanged.
//!
//! The signal history is not part of a snapshot: consumers feed their own
//! [`airring_core::history::History`] from the snapshots.
//!
//! Resources: one thread, one BSS set (bounded by what the adapter hears
//! within `stale_ms`), a bounded event channel ([`EVENT_QUEUE`] events; a
//! snapshot that finds it full is dropped, the next one carries the full
//! state anyway; a state event waits for room, but gives up as soon as the
//! loop is told to stop, so a consumer that stopped reading cannot pin the
//! thread). Dropping the [`MonitorHandle`] stops the loop and joins it for
//! at most [`JOIN_TIMEOUT`].
//!
//! The loop trusts the backend clock only as far as it must: a clock that
//! jumps backwards (a misbehaving backend) restarts the schedule from the
//! new time instead of sleeping until the old one comes back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::Duration;

use airring_core::Mac;
use airring_core::advice::{self, Advice};
use airring_core::bss::{Bss, BssSet};

use crate::backend::{Backend, ConnInfo, ConsentState, IfaceInfo, ScanWait, Wake};

/// Default scan interval.
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);
/// Shortest scan interval (Windows completes scans at most every ≈ 2 s).
pub const MIN_INTERVAL: Duration = Duration::from_secs(2);
/// Longest scan interval.
pub const MAX_INTERVAL: Duration = Duration::from_secs(60);
/// Default wait for a requested scan (measured completes: 1.35–3.54 s).
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
/// Retry period while there is no interface.
pub const NO_ADAPTER_RETRY: Duration = Duration::from_secs(10);
/// Capacity of the event channel.
pub const EVENT_QUEUE: usize = 64;
/// How long dropping a [`MonitorHandle`] waits for the thread.
pub const JOIN_TIMEOUT: Duration = Duration::from_secs(2);
/// How often a state event that finds the channel full retries (real
/// time; only while the consumer lags).
const BACKPRESSURE_POLL: Duration = Duration::from_millis(10);

/// What the scan loop does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorConfig {
    /// Time between scan requests (clamped to 2..=60 s).
    pub interval: Duration,
    /// How long to wait for a requested scan before reading the cached
    /// list.
    pub wait_timeout: Duration,
    /// Entries missing from the scans are dropped this long after they
    /// were last heard, ms.
    pub stale_ms: u64,
    /// The interface id to use; `None` (or an id not present) picks the
    /// connected interface, else the first.
    pub interface: Option<String>,
    /// Request scans; `false` only reads the list Windows holds (it
    /// refreshes it by itself about once a minute).
    pub scan: bool,
}

impl Default for MonitorConfig {
    fn default() -> MonitorConfig {
        MonitorConfig {
            interval: DEFAULT_INTERVAL,
            wait_timeout: DEFAULT_WAIT_TIMEOUT,
            stale_ms: airring_core::bss::DEFAULT_STALE_MS,
            interface: None,
            scan: true,
        }
    }
}

/// Clamps a scan interval to [`MIN_INTERVAL`]..=[`MAX_INTERVAL`].
pub fn clamp_interval(d: Duration) -> Duration {
    d.clamp(MIN_INTERVAL, MAX_INTERVAL)
}

/// The state after one round.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// Round number, from 1.
    pub seq: u64,
    /// When the list was read (backend clock, ms).
    pub at_ms: u64,
    /// The interface.
    pub iface: IfaceInfo,
    /// The merged set, stale entries included, ascending by BSSID.
    pub bss: Vec<Bss>,
    /// `bss[i].stale`, for convenience.
    pub stale: Vec<bool>,
    /// The connection, if any.
    pub connection: Option<ConnInfo>,
    /// BSSID of the connected network.
    pub connected_bssid: Option<[u8; 6]>,
    /// Channel advice over the fresh entries, own network excluded.
    pub advice: Advice,
    /// How the wait for this round's scan ended.
    pub scan: ScanWait,
    /// The list was not refreshed by a scan of this round.
    pub from_cache: bool,
}

impl Snapshot {
    /// The entries heard in this round's list.
    pub fn fresh(&self) -> impl Iterator<Item = &Bss> + '_ {
        self.bss.iter().filter(|b| !b.stale)
    }
}

/// Something worth telling that is not a state change. Data only: the GUI
/// and the CLI word it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Windows reported `scan_fail` (or refused the request) with this
    /// code; the cached list was used.
    ScanFailed(u32),
    /// The scan did not end within the wait; the cached list was used.
    ScanTimedOut,
    /// Reading the BSS list failed (no snapshot this round).
    ListReadFailed(String),
    /// The loop moved to another interface by itself (the configured one
    /// is missing, or the active one went away).
    InterfaceChanged,
}

/// What the scan loop reports.
#[derive(Clone, Debug)]
pub enum Event {
    /// The loop runs on `active` (sent at start, after an interface change
    /// and when the set of interfaces changes).
    Started {
        /// Every interface.
        interfaces: Vec<IfaceInfo>,
        /// The one scanned.
        active: IfaceInfo,
    },
    /// A round's result.
    Snapshot(Arc<Snapshot>),
    /// A note.
    Note(Note),
    /// Location consent is denied (the loop retries every round; the next
    /// snapshot means it was granted).
    ConsentDenied,
    /// No Wi-Fi interface (or the WLAN service is stopped); retried every
    /// [`NO_ADAPTER_RETRY`].
    NoAdapter,
    /// The active interface went away.
    AdapterGone,
    /// Paused (`true`) or resumed (`false`).
    Paused(bool),
    /// The loop ended (after [`MonitorHandle::stop`] or when the event
    /// receiver was dropped).
    Stopped,
}

#[derive(Debug)]
enum Cmd {
    Pause,
    Resume,
    ScanNow,
    Interval(Duration),
    Interface(String),
    Stop,
}

/// Controls a running scan loop. Commands are handled promptly (the
/// loop's waits wake on them). Dropping the handle stops the loop.
#[derive(Debug)]
pub struct MonitorHandle {
    tx: Sender<Cmd>,
    wake: Wake,
    /// Set by [`MonitorHandle::stop`]: seen even while the loop waits for
    /// room in the event channel.
    halt: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<()>,
}

impl MonitorHandle {
    fn send(&self, c: Cmd) {
        // A loop that has ended ignores commands.
        let _ = self.tx.send(c);
        self.wake.ring();
    }

    /// Stops requesting scans (a round in progress is abandoned).
    pub fn pause(&self) {
        self.send(Cmd::Pause);
    }

    /// Resumes, with a round at once.
    pub fn resume(&self) {
        self.send(Cmd::Resume);
    }

    /// Runs a round now (also while paused, or as a retry after
    /// `ConsentDenied` / `NoAdapter`).
    pub fn scan_now(&self) {
        self.send(Cmd::ScanNow);
    }

    /// Changes the interval (clamped to 2..=60 s); the next round is due
    /// one new interval after the last one started.
    pub fn set_interval(&self, d: Duration) {
        self.send(Cmd::Interval(d));
    }

    /// Switches to another interface (by id), with a fresh BSS set.
    pub fn set_interface(&self, id: String) {
        self.send(Cmd::Interface(id));
    }

    /// Stops the loop (it sends [`Event::Stopped`] if the channel has
    /// room; otherwise the consumer sees the channel close); does not
    /// wait.
    pub fn stop(&self) {
        self.halt.store(true, Ordering::SeqCst);
        self.send(Cmd::Stop);
    }
}

impl Drop for MonitorHandle {
    /// Stops the loop and joins it, waiting at most [`JOIN_TIMEOUT`] (a
    /// backend call in progress is not interrupted; past the bound the
    /// thread is left to finish on its own).
    fn drop(&mut self) {
        self.stop();
        if self.done.recv_timeout(JOIN_TIMEOUT).is_ok()
            && let Some(t) = self.thread.take()
        {
            let _ = t.join();
        }
    }
}

/// Starts the scan loop on its own thread. The first round runs at once.
pub fn start(backend: Box<dyn Backend>, cfg: MonitorConfig) -> (MonitorHandle, Receiver<Event>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::sync_channel(EVENT_QUEUE);
    let (done_tx, done_rx) = mpsc::channel();
    let wake = Wake::new();
    let loop_wake = wake.clone();
    let halt = Arc::new(AtomicBool::new(false));
    let loop_halt = Arc::clone(&halt);
    let thread = std::thread::Builder::new()
        .name("airring-scan".into())
        .spawn(move || {
            let mut l = Loop::new(backend, cfg, cmd_rx, ev_tx, loop_wake, loop_halt);
            l.run();
            let _ = done_tx.send(());
        });
    // If the thread cannot start, the event channel is closed at once and
    // the consumer sees it disconnected.
    let thread = thread.ok();
    (
        MonitorHandle {
            tx: cmd_tx,
            wake,
            halt,
            thread,
            done: done_rx,
        },
        ev_rx,
    )
}

/// Why a round (or the loop) ends early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Go,
    /// Abandon the round (paused, interface switch).
    Abandon,
    /// End the loop.
    Stop,
}

struct Loop {
    b: Box<dyn Backend>,
    cfg: MonitorConfig,
    cmds: Receiver<Cmd>,
    events: SyncSender<Event>,
    wake: Wake,
    halt: Arc<AtomicBool>,
    interval: Duration,
    paused: bool,
    stop: bool,
    /// A round is due regardless of the schedule.
    force: bool,
    /// The retry was asked for explicitly (scan now): repeat a state event.
    explicit: bool,
    /// A requested interface switch.
    want_iface: Option<String>,
    next_ms: u64,
    last_start_ms: Option<u64>,
    interfaces: Vec<IfaceInfo>,
    active: Option<IfaceInfo>,
    no_adapter: bool,
    consent_denied: bool,
    set: BssSet,
    seq: u64,
}

impl Loop {
    fn new(
        b: Box<dyn Backend>,
        cfg: MonitorConfig,
        cmds: Receiver<Cmd>,
        events: SyncSender<Event>,
        wake: Wake,
        halt: Arc<AtomicBool>,
    ) -> Loop {
        let now = b.now_ms();
        Loop {
            interval: clamp_interval(cfg.interval),
            set: BssSet::with_stale_ms(cfg.stale_ms),
            want_iface: cfg.interface.clone(),
            b,
            cfg,
            cmds,
            events,
            wake,
            halt,
            paused: false,
            stop: false,
            force: true,
            explicit: false,
            next_ms: now,
            last_start_ms: None,
            interfaces: Vec::new(),
            active: None,
            no_adapter: false,
            consent_denied: false,
            seq: 0,
        }
    }

    /// Sends an event; `false` when the receiver is gone or the loop was
    /// told to stop while waiting for room (the loop ends). A snapshot
    /// that finds the channel full is dropped; any other event waits for
    /// room, polling the stop flag.
    fn emit(&mut self, ev: Event) -> bool {
        let snapshot = matches!(ev, Event::Snapshot(_));
        let mut ev = ev;
        let ok = loop {
            match self.events.try_send(ev) {
                Ok(()) => break true,
                Err(TrySendError::Disconnected(_)) => break false,
                Err(TrySendError::Full(_)) if snapshot => break true,
                Err(TrySendError::Full(back)) => {
                    if self.halted() {
                        break false;
                    }
                    ev = back;
                    std::thread::sleep(BACKPRESSURE_POLL);
                }
            }
        };
        if !ok {
            self.stop = true;
        }
        ok
    }

    /// [`MonitorHandle::stop`] was called (or the handle dropped).
    fn halted(&self) -> bool {
        self.halt.load(Ordering::SeqCst)
    }

    /// A backend clock that went backwards leaves `at` far in the future:
    /// bring it back to at most `span` from now.
    fn rebase(at: u64, now: u64, span: u64) -> u64 {
        at.min(now.saturating_add(span))
    }

    fn ms(d: Duration) -> u64 {
        u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
    }

    /// Applies the queued commands.
    fn drain(&mut self) -> Flow {
        let mut flow = Flow::Go;
        while let Ok(c) = self.cmds.try_recv() {
            match c {
                Cmd::Stop => {
                    self.stop = true;
                }
                Cmd::Pause => {
                    if !self.paused {
                        self.paused = true;
                        self.emit(Event::Paused(true));
                    }
                    flow = Flow::Abandon;
                }
                Cmd::Resume => {
                    if self.paused {
                        self.paused = false;
                        self.force = true;
                        self.emit(Event::Paused(false));
                    }
                }
                Cmd::ScanNow => {
                    self.force = true;
                    self.explicit = true;
                }
                Cmd::Interval(d) => {
                    self.interval = clamp_interval(d);
                    if let Some(s) = self.last_start_ms {
                        self.next_ms = s.saturating_add(Self::ms(self.interval));
                    }
                }
                Cmd::Interface(id) => {
                    if self.active.as_ref().is_none_or(|a| a.id != id) {
                        self.want_iface = Some(id);
                        self.force = true;
                        flow = Flow::Abandon;
                    }
                }
            }
        }
        if self.stop { Flow::Stop } else { flow }
    }

    fn run(&mut self) {
        loop {
            self.drain();
            if self.stop || self.halted() {
                break;
            }
            let now = self.b.now_ms();
            let span = Self::ms(if self.no_adapter {
                NO_ADAPTER_RETRY
            } else {
                self.interval
            });
            self.next_ms = Self::rebase(self.next_ms, now, span);
            if self.force || (!self.paused && now >= self.next_ms) {
                let explicit = std::mem::take(&mut self.explicit);
                self.force = false;
                self.last_start_ms = Some(now);
                self.next_ms = now.saturating_add(Self::ms(self.interval));
                self.round(explicit);
                if self.stop {
                    break;
                }
                if self.no_adapter {
                    // Retry on the slower schedule while nothing is there.
                    self.next_ms = now.saturating_add(Self::ms(NO_ADAPTER_RETRY));
                }
                continue;
            }
            let until = if self.paused { u64::MAX } else { self.next_ms };
            self.b.sleep_until(until, &self.wake);
        }
        // Best effort: a full channel must not keep the thread alive (the
        // consumer then sees the channel close, which means the same).
        let _ = self.events.try_send(Event::Stopped);
    }

    /// Picks an interface: the connected one, else the first (never
    /// `avoid`).
    fn pick(&self, list: &[IfaceInfo], avoid: Option<&str>) -> Option<IfaceInfo> {
        let usable = |i: &&IfaceInfo| Some(i.id.as_str()) != avoid;
        list.iter()
            .filter(usable)
            .find(|i| i.connected)
            .or_else(|| list.iter().find(usable))
            .cloned()
    }

    /// Enters the "no adapter" state.
    fn enter_no_adapter(&mut self, explicit: bool) {
        self.active = None;
        self.interfaces.clear();
        self.set.clear();
        if !self.no_adapter || explicit {
            self.no_adapter = true;
            self.emit(Event::NoAdapter);
        }
    }

    /// Makes `iface` active and announces it.
    fn activate(&mut self, iface: IfaceInfo, list: Vec<IfaceInfo>, changed_by_itself: bool) {
        let switched = self.active.as_ref().is_none_or(|a| a.id != iface.id);
        if switched {
            self.set.clear();
            self.consent_denied = false;
        }
        if changed_by_itself {
            self.emit(Event::Note(Note::InterfaceChanged));
        }
        self.no_adapter = false;
        self.interfaces = list.clone();
        self.active = Some(iface.clone());
        self.emit(Event::Started {
            interfaces: list,
            active: iface,
        });
    }

    /// Step 1 of a round: the interface list. `None` = no round.
    fn refresh_interfaces(&mut self, explicit: bool) -> Option<IfaceInfo> {
        let list = match self.b.interfaces() {
            Ok(l) if !l.is_empty() => l,
            _ => {
                if self.active.is_some() {
                    self.emit(Event::AdapterGone);
                }
                self.enter_no_adapter(explicit);
                return None;
            }
        };
        // A requested (or configured) interface.
        if let Some(want) = self.want_iface.take()
            && self
                .active
                .as_ref()
                .is_none_or(|a| !ids_equal(&a.id, &want))
        {
            match list.iter().find(|i| ids_equal(&i.id, &want)).cloned() {
                Some(found) => {
                    self.activate(found, list, false);
                    return self.active.clone();
                }
                // Missing: keep the active one, or run on another and say
                // so.
                None if self.active.is_none() => {
                    let pick = self.pick(&list, None)?;
                    self.activate(pick, list, true);
                    return self.active.clone();
                }
                None => {}
            }
        }
        match self.active.clone() {
            None => {
                let pick = self.pick(&list, None)?;
                self.activate(pick, list, false);
            }
            Some(a) => match list.iter().find(|i| i.id == a.id) {
                Some(cur) => {
                    let cur = cur.clone();
                    if !same_ids(&self.interfaces, &list) {
                        self.activate(cur, list, false);
                    } else {
                        self.interfaces = list;
                        self.active = Some(cur);
                    }
                }
                None => {
                    self.gone(explicit);
                }
            },
        }
        self.active.clone()
    }

    /// The active interface went away: tell, then fall back.
    fn gone(&mut self, explicit: bool) {
        let old = self.active.take().map(|a| a.id);
        self.set.clear();
        self.emit(Event::AdapterGone);
        let list = self.b.interfaces().unwrap_or_default();
        match self.pick(&list, old.as_deref()) {
            Some(next) => {
                self.force = true;
                self.activate(next, list, true);
            }
            None => self.enter_no_adapter(explicit),
        }
    }

    /// Waits for the requested scan; commands are served meanwhile.
    fn wait(&mut self, id: &str) -> Result<ScanWait, Flow> {
        let span = Self::ms(self.cfg.wait_timeout);
        let mut deadline = self.b.now_ms().saturating_add(span);
        loop {
            match self.b.wait_scan(id, Duration::ZERO) {
                ScanWait::TimedOut => {}
                other => return Ok(other),
            }
            match self.drain() {
                Flow::Go => {}
                f => return Err(f),
            }
            let now = self.b.now_ms();
            if now >= deadline {
                return Ok(ScanWait::TimedOut);
            }
            deadline = Self::rebase(deadline, now, span);
            self.b.sleep_until(deadline, &self.wake);
        }
    }

    fn round(&mut self, explicit: bool) {
        let Some(iface) = self.refresh_interfaces(explicit) else {
            return;
        };
        let id = iface.id.clone();

        if self.consent_denied {
            match self.b.consent(&id) {
                ConsentState::Denied => {
                    if explicit {
                        self.emit(Event::ConsentDenied);
                    }
                    return;
                }
                // Unknown (a transient failure of the check): try the round;
                // its own calls tell denied from granted.
                ConsentState::Granted => self.consent_denied = false,
                ConsentState::Unknown => {}
            }
        }

        let mut scan = ScanWait::NotRequested;
        let mut note = None;
        if self.cfg.scan {
            match self.b.request_scan(&id) {
                Ok(()) => match self.wait(&id) {
                    Ok(w) => scan = w,
                    Err(_) => return,
                },
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    self.deny(explicit);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.gone(explicit);
                    return;
                }
                Err(e) => {
                    let code = e.raw_os_error().and_then(|c| u32::try_from(c).ok());
                    note = Some(Note::ScanFailed(code.unwrap_or(0)));
                }
            }
        }
        match scan {
            ScanWait::InterfaceGone => {
                self.gone(explicit);
                return;
            }
            ScanWait::Failed(r) => note = Some(Note::ScanFailed(r)),
            ScanWait::TimedOut => note = Some(Note::ScanTimedOut),
            ScanWait::Completed | ScanWait::NotRequested => {}
        }

        let mut list = match self.b.bss_list(&id) {
            Ok(l) => {
                self.consent_denied = false;
                l
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.deny(explicit);
                return;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.gone(explicit);
                return;
            }
            Err(e) => {
                self.emit(Event::Note(Note::ListReadFailed(e.to_string())));
                return;
            }
        };
        let connection = match self.b.connection(&id) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.gone(explicit);
                return;
            }
            Err(_) => None,
        };
        let connected_bssid = connection.as_ref().map(|c| c.bssid);
        for o in &mut list {
            o.connected = connected_bssid == Some(o.bssid);
        }
        let now = self.b.now_ms();
        self.set.merge(&list, now);
        let own = connected_bssid.map(Mac);
        let advice = advice::advise(self.set.live(), own);
        let bss: Vec<Bss> = self.set.iter().cloned().collect();
        let stale = bss.iter().map(|b| b.stale).collect();
        if let Some(n) = note {
            self.emit(Event::Note(n));
        }
        self.seq += 1;
        let snap = Snapshot {
            seq: self.seq,
            at_ms: now,
            iface,
            bss,
            stale,
            connection,
            connected_bssid,
            advice,
            scan,
            from_cache: scan != ScanWait::Completed,
        };
        self.emit(Event::Snapshot(Arc::new(snap)));
    }

    /// Consent found denied: tell when the state is entered (or on an
    /// explicit retry), not on every round.
    fn deny(&mut self, explicit: bool) {
        let was = std::mem::replace(&mut self.consent_denied, true);
        if !was || explicit {
            self.emit(Event::ConsentDenied);
        }
    }
}

/// Interface ids compare without case and braces.
pub fn ids_equal(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_matches(|c| c == '{' || c == '}').to_owned();
    norm(a).eq_ignore_ascii_case(&norm(b))
}

fn same_ids(a: &[IfaceInfo], b: &[IfaceInfo]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.id == y.id)
}
