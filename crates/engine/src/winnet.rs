//! [`WinBackend`]: the real adapter over `airring-win`'s Native Wi-Fi
//! wrappers (read-only: interfaces, `WlanScan`, the BSS list, the current
//! connection).
//!
//! * The WLAN client is opened lazily with notifications
//!   ([`Client::open_with_events`]) and reopened after a failure (the WLAN
//!   service may start later).
//! * Notifications arrive on a channel; a small forwarding thread moves
//!   them into a bounded queue and rings the scan loop's [`Wake`], so the
//!   loop sleeps without polling and still sees a finished scan at once.
//!   The thread ends when the client is dropped (its sender goes with it).
//! * [`Backend::wait_scan`] takes the first `scan_complete`,
//!   `scan_list_refresh` or `scan_fail` of the interface that is not older
//!   than the latest request; the pair `scan_complete` + `scan_list_refresh`
//!   (same millisecond, measured) is therefore one result, and the second
//!   of the pair is dropped at the next request. `interface_removal` ends
//!   the wait with [`ScanWait::InterfaceGone`] (only one not older than the
//!   request: an adapter that was removed and came back with the same GUID
//!   before the request is not gone; one removed before the request makes
//!   the request itself fail with `NotFound`).
//! * Errors: `ERROR_ACCESS_DENIED` keeps its kind `PermissionDenied`
//!   (location consent); `ERROR_NOT_FOUND` ([`wlan::is_interface_gone`])
//!   becomes `NotFound`, as the [`Backend`] conventions want.
//!
//! [`observation`] is the one mapping from a raw entry to the model's
//! [`Observation`]; the `ie_live` example uses it too.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airring_core::bss::Observation;
use airring_core::text;
use airring_win::wlan::{
    self, Client, EventKind, Guid, InterfaceState, RawBss, SixGhzHint, WlanEvent,
};

use crate::backend::{Backend, ConnInfo, ConsentState, IfaceInfo, ScanWait, Wake, gone};

/// Most notifications kept between two waits (older ones are dropped).
const EVENT_QUEUE: usize = 256;
/// Seconds between 1601-01-01 (FILETIME epoch) and 1970-01-01.
const FILETIME_UNIX_OFFSET_S: u64 = 11_644_473_600;
/// An entry's age from its `host_timestamp` is trusted up to this, ms
/// (Windows keeps entries for minutes; a larger value is a clock jump).
const MAX_ENTRY_AGE_MS: u64 = 10 * 60 * 1000;
/// The RSSI range taken from a driver, dBm. Below −127 dBm nothing is
/// receivable (and 802.11 reports stop there); above 0 dBm the reading is
/// a driver bug. Values outside are clamped (BSS list) or dropped (the
/// connection's RSSI, which is optional).
pub const RSSI_RANGE_DBM: std::ops::RangeInclusive<i32> = -127..=0;

/// Now as a FILETIME (100 ns units since 1601), from the system clock.
pub fn filetime_now() -> u64 {
    let since_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = since_unix.as_nanos() / 100 + u128::from(FILETIME_UNIX_OFFSET_S) * 10_000_000;
    u64::try_from(ticks).unwrap_or(u64::MAX)
}

/// The model input of one raw BSS entry. `now_ms` is the backend's clock
/// and `filetime_now` the system time ([`filetime_now`]): the entry's
/// `host_timestamp` (when the OS last heard it) becomes `seen_ms` on the
/// backend's clock, clamped to `[now_ms − 10 min, now_ms]`; an entry
/// without a timestamp counts as heard now. `connected` is left `false`
/// (the scan loop sets it from the current connection).
///
/// Sanity: the link quality is clamped to 0–100, the RSSI to
/// [`RSSI_RANGE_DBM`]; the PHY type keeps its raw `DOT11_PHY_TYPE` bits
/// (IHV values above `0x8000_0000` included; the model treats unknown
/// values as unknown). The SSID is the OS's (`dot11Ssid`, up to 32 bytes);
/// the model falls back to the SSID element when it is empty.
pub fn observation(b: &RawBss, now_ms: u64, filetime_now: u64) -> Observation {
    let age_ms = if b.host_timestamp == 0 {
        0
    } else {
        (filetime_now.saturating_sub(b.host_timestamp) / 10_000).min(MAX_ENTRY_AGE_MS)
    };
    Observation {
        bssid: b.bssid,
        ssid: b.ssid.clone(),
        phy_type: b.phy_type.raw().cast_unsigned(),
        rssi_dbm: b
            .rssi_dbm
            .clamp(*RSSI_RANGE_DBM.start(), *RSSI_RANGE_DBM.end()),
        link_quality: u8::try_from(b.link_quality.min(100)).unwrap_or(100),
        center_khz: b.center_khz,
        beacon_period: b.beacon_period,
        capability: b.capability,
        in_reg_domain: b.in_reg_domain,
        ie: b.ie.clone(),
        seen_ms: now_ms.saturating_sub(age_ms),
        connected: false,
    }
}

/// The connection info of a raw `Connection` (plus the RSSI opcode; a
/// reading outside [`RSSI_RANGE_DBM`] is dropped).
pub fn conn_info(c: &wlan::Connection, rssi_dbm: Option<i32>) -> ConnInfo {
    ConnInfo {
        ssid: text::ssid_display(&c.ssid),
        bssid: c.bssid,
        signal_quality: c.signal_quality.min(100),
        rssi_dbm: rssi_dbm.filter(|r| RSSI_RANGE_DBM.contains(r)),
        rx_rate_kbps: c.rx_rate_kbps,
        tx_rate_kbps: c.tx_rate_kbps,
        phy: c.phy.label().to_string(),
        auth: wlan::auth_algorithm_name(c.auth_algorithm).to_string(),
        cipher: wlan::cipher_algorithm_name(c.cipher_algorithm).to_string(),
    }
}

/// Maps a WLAN error to the [`Backend`] conventions.
fn map_err(e: io::Error, iface: &str) -> io::Error {
    if wlan::is_interface_gone(&e) {
        gone(iface)
    } else {
        e
    }
}

#[derive(Default)]
struct Queue {
    events: VecDeque<WlanEvent>,
    wake: Option<Wake>,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

fn lock(s: &Shared) -> MutexGuard<'_, Queue> {
    s.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The real adapter; see the module docs.
pub struct WinBackend {
    client: Option<Client>,
    shared: Shared,
    epoch: Instant,
    /// The latest scan request per interface.
    requested: HashMap<Guid, Instant>,
    /// 6 GHz hints per interface (the capability does not change).
    six_ghz: HashMap<Guid, bool>,
}

impl std::fmt::Debug for WinBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WinBackend")
            .field("open", &self.client.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for WinBackend {
    fn default() -> WinBackend {
        WinBackend::new()
    }
}

impl WinBackend {
    /// A backend; the client opens on first use (errors surface from the
    /// calls, e.g. `Unsupported` off Windows).
    pub fn new() -> WinBackend {
        WinBackend {
            client: None,
            shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())),
            epoch: Instant::now(),
            requested: HashMap::new(),
            six_ghz: HashMap::new(),
        }
    }

    fn client(&mut self) -> io::Result<&Client> {
        if self.client.is_none() {
            let (tx, rx) = mpsc::channel::<WlanEvent>();
            let client = Client::open_with_events(tx)?;
            let shared = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("airring-wlan-events".into())
                .spawn(move || forward(&rx, &shared))?;
            self.client = Some(client);
        }
        self.client
            .as_ref()
            .ok_or_else(|| io::Error::other("WLAN client not open"))
    }

    fn guid(iface: &str) -> io::Result<Guid> {
        iface
            .trim()
            .trim_matches(|c| c == '{' || c == '}')
            .parse()
            .map_err(|_| gone(iface))
    }

    /// Takes the queued events of `guid` and returns the outcome of the
    /// latest request, if one arrived.
    fn take_outcome(q: &mut Queue, guid: Guid, since: Instant) -> Option<ScanWait> {
        while let Some(ev) = q.events.pop_front() {
            if ev.iface != guid {
                continue;
            }
            match ev.kind {
                EventKind::InterfaceRemoval if ev.at >= since => {
                    return Some(ScanWait::InterfaceGone);
                }
                EventKind::ScanComplete | EventKind::ScanListRefresh if ev.at >= since => {
                    return Some(ScanWait::Completed);
                }
                EventKind::ScanFail { reason } if ev.at >= since => {
                    return Some(ScanWait::Failed(reason));
                }
                _ => {}
            }
        }
        None
    }
}

/// The forwarding thread: notifications into the queue, then a ring.
fn forward(rx: &mpsc::Receiver<WlanEvent>, shared: &Shared) {
    while let Ok(ev) = rx.recv() {
        let wake = {
            let mut q = lock(shared);
            if q.events.len() >= EVENT_QUEUE {
                q.events.pop_front();
            }
            q.events.push_back(ev);
            q.wake.clone()
        };
        shared.1.notify_all();
        if let Some(w) = wake {
            w.ring();
        }
    }
}

impl Backend for WinBackend {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        let list = match self.client()?.interfaces() {
            Ok(l) => l,
            Err(e) => {
                // The service may have restarted: reopen next time.
                self.client = None;
                return Err(e);
            }
        };
        let mut out = Vec::with_capacity(list.len());
        for i in list {
            let six = match self.six_ghz.get(&i.guid) {
                Some(&v) => v,
                None => {
                    let v = self
                        .client()?
                        .capability(i.guid)
                        .is_ok_and(|c| c.six_ghz == SixGhzHint::Possible);
                    self.six_ghz.insert(i.guid, v);
                    v
                }
            };
            out.push(IfaceInfo {
                id: i.guid.to_string(),
                description: text::sanitize_name(&i.description, 128),
                connected: i.state == InterfaceState::Connected,
                state: i.state.label().to_string(),
                six_ghz: six,
            });
        }
        Ok(out)
    }

    fn request_scan(&mut self, iface: &str) -> io::Result<()> {
        let guid = Self::guid(iface)?;
        let at = Instant::now();
        self.client()?.scan(guid).map_err(|e| map_err(e, iface))?;
        self.requested.insert(guid, at);
        Ok(())
    }

    fn wait_scan(&mut self, iface: &str, timeout: Duration) -> ScanWait {
        let Ok(guid) = Self::guid(iface) else {
            return ScanWait::InterfaceGone;
        };
        let Some(&since) = self.requested.get(&guid) else {
            return ScanWait::TimedOut;
        };
        // A timeout too large for an `Instant` waits as long as it can.
        let now = Instant::now();
        let deadline = now
            .checked_add(timeout)
            .unwrap_or_else(|| now + Duration::from_secs(86_400 * 365));
        let shared = Arc::clone(&self.shared);
        let mut q = lock(&shared);
        loop {
            if let Some(w) = Self::take_outcome(&mut q, guid, since) {
                drop(q);
                if !matches!(w, ScanWait::InterfaceGone) {
                    self.requested.remove(&guid);
                }
                return w;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return ScanWait::TimedOut;
            };
            if left.is_zero() {
                return ScanWait::TimedOut;
            }
            q = shared
                .1
                .wait_timeout(q, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn bss_list(&mut self, iface: &str) -> io::Result<Vec<Observation>> {
        let guid = Self::guid(iface)?;
        let list = self
            .client()?
            .bss_list(guid)
            .map_err(|e| map_err(e, iface))?;
        let now = self.now_ms();
        let ft = filetime_now();
        Ok(list.iter().map(|b| observation(b, now, ft)).collect())
    }

    fn connection(&mut self, iface: &str) -> io::Result<Option<ConnInfo>> {
        let guid = Self::guid(iface)?;
        let client = self.client()?;
        let Some(c) = client
            .current_connection(guid)
            .map_err(|e| map_err(e, iface))?
        else {
            return Ok(None);
        };
        let rssi = client.rssi(guid).ok().flatten();
        Ok(Some(conn_info(&c, rssi)))
    }

    /// Milliseconds since the backend was created, plus
    /// [`MAX_ENTRY_AGE_MS`]: an entry heard before that (the list Windows
    /// already held) still gets its true age as `seen_ms`.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(MAX_ENTRY_AGE_MS)
    }

    fn consent(&mut self, iface: &str) -> ConsentState {
        let Ok(guid) = Self::guid(iface) else {
            return ConsentState::Unknown;
        };
        match self.client() {
            Ok(c) => match wlan::consent_state(c, guid) {
                wlan::Consent::Granted => ConsentState::Granted,
                wlan::Consent::Denied => ConsentState::Denied,
                wlan::Consent::Unknown => ConsentState::Unknown,
            },
            Err(_) => ConsentState::Unknown,
        }
    }

    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        {
            let mut q = lock(&self.shared);
            if !q.wake.as_ref().is_some_and(|w| w.same(wake)) {
                q.wake = Some(wake.clone());
                // A notification queued before this wake was installed
                // rang nothing: return so the caller polls the queue
                // (an early return is always allowed).
                if !q.events.is_empty() {
                    return;
                }
            }
        }
        let now = self.now_ms();
        if until_ms > now {
            wake.wait(Duration::from_millis(until_ms - now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airring_win::wlan::{BssType, Phy};

    fn raw(host_timestamp: u64) -> RawBss {
        RawBss {
            bssid: [2, 0, 0, 0, 0, 1],
            ssid: b"x".to_vec(),
            bss_type: BssType::from_raw(1),
            phy_type: Phy::Vht,
            phy_id: 0,
            rssi_dbm: -60,
            link_quality: 140,
            in_reg_domain: true,
            beacon_period: 100,
            timestamp: 0,
            host_timestamp,
            capability: 0x11,
            center_khz: 5_180_000,
            rates: Vec::new(),
            ie: vec![0, 1, b'x'],
            ie_out_of_bounds: false,
        }
    }

    #[test]
    fn maps_raw_entries() {
        let ft = 134_000_000_000_000_000;
        let o = observation(&raw(ft - 25_000_000), 100_000, ft);
        assert_eq!(o.seen_ms, 97_500);
        assert_eq!(o.phy_type, 8);
        assert_eq!(o.link_quality, 100);
        assert_eq!(o.center_khz, 5_180_000);
        assert!(!o.connected);
        // No timestamp: heard now; a future one: now; a huge age: capped.
        assert_eq!(observation(&raw(0), 5_000, ft).seen_ms, 5_000);
        assert_eq!(observation(&raw(ft + 1_000_000), 5_000, ft).seen_ms, 5_000);
        assert_eq!(
            observation(&raw(1), 1_000_000, ft).seen_ms,
            1_000_000 - MAX_ENTRY_AGE_MS
        );
        assert!(filetime_now() > FILETIME_UNIX_OFFSET_S * 10_000_000);
    }

    #[test]
    fn odd_driver_values_are_sane() {
        let ft = 134_000_000_000_000_000;
        let mut r = raw(ft);
        for (rssi, want) in [
            (i32::MIN, -127),
            (-200, -127),
            (-127, -127),
            (-60, -60),
            (0, 0),
            (5, 0),
            (i32::MAX, 0),
        ] {
            r.rssi_dbm = rssi;
            assert_eq!(observation(&r, 1_000, ft).rssi_dbm, want, "{rssi}");
        }
        r.link_quality = u32::MAX;
        assert_eq!(observation(&r, 1_000, ft).link_quality, 100);
        // An IHV PHY type keeps its raw bits (the model calls it unknown).
        r.phy_type = Phy::from_raw(i32::MIN);
        assert_eq!(observation(&r, 1_000, ft).phy_type, 0x8000_0000);
        // A zero-length OS SSID is passed on empty (the model then reads
        // the SSID element).
        r.ssid.clear();
        assert!(observation(&r, 1_000, ft).ssid.is_empty());

        let c = wlan::Connection {
            state: wlan::InterfaceState::Connected,
            ssid: b"home\0".to_vec(),
            bssid: [2, 0, 0, 0, 0, 1],
            bss_type: BssType::from_raw(1),
            phy: Phy::He,
            signal_quality: 250,
            rx_rate_kbps: 1,
            tx_rate_kbps: 2,
            security_enabled: true,
            onex_enabled: false,
            auth_algorithm: 0,
            cipher_algorithm: 0,
        };
        let ci = conn_info(&c, Some(-55));
        assert_eq!((ci.signal_quality, ci.rssi_dbm), (100, Some(-55)));
        assert_eq!(conn_info(&c, Some(3)).rssi_dbm, None);
        assert_eq!(conn_info(&c, Some(-500)).rssi_dbm, None);
        assert_eq!(conn_info(&c, None).rssi_dbm, None);
    }

    #[test]
    fn dedupes_the_notification_pair() {
        let g: Guid = "01234567-89ab-cdef-0123-456789abcdef".parse().unwrap();
        let other: Guid = "11234567-89ab-cdef-0123-456789abcdef".parse().unwrap();
        let t0 = Instant::now();
        let req = t0 + Duration::from_millis(10);
        let ev = |at, iface, kind| WlanEvent { at, iface, kind };
        let mut q = Queue::default();
        q.events.push_back(ev(t0, g, EventKind::ScanComplete));
        q.events.push_back(ev(req, other, EventKind::ScanComplete));
        assert_eq!(WinBackend::take_outcome(&mut q, g, req), None);
        q.events.push_back(ev(req, g, EventKind::ScanComplete));
        q.events.push_back(ev(req, g, EventKind::ScanListRefresh));
        assert_eq!(
            WinBackend::take_outcome(&mut q, g, req),
            Some(ScanWait::Completed)
        );
        // The second of the pair is older than the next request.
        let req2 = req + Duration::from_millis(5);
        assert_eq!(WinBackend::take_outcome(&mut q, g, req2), None);
        q.events
            .push_back(ev(req2, g, EventKind::ScanFail { reason: 9 }));
        assert_eq!(
            WinBackend::take_outcome(&mut q, g, req2),
            Some(ScanWait::Failed(9))
        );
        // A removal older than the request (the adapter came back with the
        // same GUID) is not news; a newer one ends the wait.
        q.events.push_back(ev(t0, g, EventKind::InterfaceRemoval));
        assert_eq!(WinBackend::take_outcome(&mut q, g, req2), None);
        q.events.push_back(ev(req2, g, EventKind::InterfaceRemoval));
        assert_eq!(
            WinBackend::take_outcome(&mut q, g, req2),
            Some(ScanWait::InterfaceGone)
        );
    }

    #[test]
    fn off_windows_every_call_fails_cleanly() {
        if cfg!(windows) {
            return;
        }
        let mut b = WinBackend::new();
        assert!(b.interfaces().is_err());
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        assert!(b.request_scan(id).is_err());
        assert!(b.bss_list(id).is_err());
        assert_eq!(b.wait_scan(id, Duration::ZERO), ScanWait::TimedOut);
        assert_eq!(b.consent(id), ConsentState::Unknown);
        assert_eq!(
            b.wait_scan("nonsense", Duration::ZERO),
            ScanWait::InterfaceGone
        );
        assert_eq!(
            b.bss_list("nonsense").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
