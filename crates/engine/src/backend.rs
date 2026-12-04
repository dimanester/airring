//! The adapter seen through a trait, so the scan loop runs the same over
//! the real Windows API ([`WinBackend`](crate::WinBackend)) and the
//! simulator ([`SimBackend`](crate::SimBackend)).
//!
//! Error conventions every backend follows (the scan loop relies on them):
//!
//! * [`io::ErrorKind::PermissionDenied`]: Windows withholds Wi-Fi data
//!   (location consent off, Windows 11 24H2 and later).
//! * [`io::ErrorKind::NotFound`]: the interface does not exist (any more):
//!   the adapter was removed or disabled.
//! * anything else: a transient failure of that one call.
//!
//! Interfaces are named by their id, the GUID in text form
//! (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use airring_core::bss::Observation;

/// One Wi-Fi interface.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IfaceInfo {
    /// The interface GUID in text form; the id every other call takes.
    pub id: String,
    /// The adapter description as Windows reports it.
    pub description: String,
    /// The interface is connected to a network.
    pub connected: bool,
    /// Short English state label ("connected", "disconnected", ...).
    pub state: String,
    /// The adapter may use 6 GHz (a hint: `false` is certain, `true` only
    /// means an 802.11ax/be PHY; a 6 GHz BSS in the list settles it).
    pub six_ghz: bool,
}

/// Whether Windows lets this process read Wi-Fi data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsentState {
    /// A gated call succeeded.
    Granted,
    /// A gated call was refused: location services are off or desktop
    /// apps may not use them.
    Denied,
    /// The check failed for another reason (no adapter, service stopped).
    Unknown,
}

impl ConsentState {
    /// Consent from the result of a gated call.
    pub fn from_result<T>(r: &io::Result<T>) -> ConsentState {
        match r {
            Ok(_) => ConsentState::Granted,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => ConsentState::Denied,
            Err(_) => ConsentState::Unknown,
        }
    }

    /// Short English label ("granted", "denied", "unknown").
    pub fn label(self) -> &'static str {
        match self {
            ConsentState::Granted => "granted",
            ConsentState::Denied => "denied",
            ConsentState::Unknown => "unknown",
        }
    }
}

/// The network the interface is connected to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConnInfo {
    /// SSID in display form (sanitized); `None` when it is empty.
    pub ssid: Option<String>,
    /// BSSID of the access point.
    pub bssid: [u8; 6],
    /// Signal quality 0–100 as Windows computes it.
    pub signal_quality: u32,
    /// RSSI in dBm, when the driver reports it.
    pub rssi_dbm: Option<i32>,
    /// Receive rate, kbit/s.
    pub rx_rate_kbps: u32,
    /// Transmit rate, kbit/s.
    pub tx_rate_kbps: u32,
    /// PHY name ("802.11ax", ...).
    pub phy: String,
    /// Authentication name ("WPA3-Personal", ...).
    pub auth: String,
    /// Cipher name ("CCMP", ...).
    pub cipher: String,
}

/// How a wait for a requested scan ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScanWait {
    /// The scan finished (`scan_complete` or `scan_list_refresh`).
    Completed,
    /// Windows reported `scan_fail` with this `WLAN_REASON_CODE`.
    Failed(u32),
    /// Nothing arrived within the timeout (the cached list is read
    /// anyway).
    TimedOut,
    /// The interface went away while waiting.
    InterfaceGone,
    /// No scan was requested this round (`MonitorConfig::scan == false`,
    /// or the request itself failed): the list is whatever Windows holds.
    NotRequested,
}

/// Wakes a thread that sleeps in [`Wake::wait`]: a flag plus a condition
/// variable. A ring is remembered until the next wait consumes it, so a
/// ring that comes before the wait is not lost. Cheap to clone (shared).
#[derive(Clone, Debug, Default)]
pub struct Wake(Arc<(Mutex<bool>, Condvar)>);

impl Wake {
    /// A new, unrung wake.
    pub fn new() -> Wake {
        Wake::default()
    }

    fn flag(&self) -> MutexGuard<'_, bool> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes the waiter (or the next wait, if none waits now).
    pub fn ring(&self) {
        *self.flag() = true;
        self.0.1.notify_all();
    }

    /// Whether a ring is pending (not consumed yet).
    pub fn is_rung(&self) -> bool {
        *self.flag()
    }

    /// Takes a pending ring without waiting; `true` if there was one.
    pub fn take(&self) -> bool {
        std::mem::take(&mut *self.flag())
    }

    /// Waits up to `timeout` (real time) for a ring; `true` if it rang
    /// (the ring is consumed), `false` on timeout.
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.flag();
        let (mut guard, _) = self
            .0
            .1
            .wait_timeout_while(guard, timeout, |rung| !*rung)
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }

    /// Whether two handles are the same wake.
    pub fn same(&self, other: &Wake) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The adapter as the scan loop sees it. Object safe; every call is made
/// from the scan loop's thread (hence `&mut self` and `Send`).
pub trait Backend: Send + 'static {
    /// The Wi-Fi interfaces. An empty list or an error means "no adapter"
    /// (an error also covers a stopped WLAN service).
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>>;

    /// Asks for a fresh scan; returns at once. A request made while a
    /// scan runs may be merged into it (Windows does this silently).
    fn request_scan(&mut self, iface: &str) -> io::Result<()>;

    /// Waits up to `timeout` for the end of the scan requested last on
    /// `iface` (only notifications newer than that request count, so the
    /// `scan_complete` / `scan_list_refresh` pair is one result).
    /// `Duration::ZERO` only polls.
    fn wait_scan(&mut self, iface: &str, timeout: Duration) -> ScanWait;

    /// The BSS list Windows currently holds for `iface`, one observation
    /// per entry (`seen_ms` on the [`Backend::now_ms`] clock; `connected`
    /// is set by the scan loop from [`Backend::connection`]).
    fn bss_list(&mut self, iface: &str) -> io::Result<Vec<Observation>>;

    /// The network `iface` is connected to; `Ok(None)` when it is not.
    fn connection(&mut self, iface: &str) -> io::Result<Option<ConnInfo>>;

    /// Monotonic milliseconds (virtual in the simulator's test mode).
    fn now_ms(&self) -> u64;

    /// Location consent, from a cheap gated read. The default reads the
    /// BSS list.
    fn consent(&mut self, iface: &str) -> ConsentState {
        ConsentState::from_result(&self.bss_list(iface))
    }

    /// Sleeps until [`Backend::now_ms`] reaches `until_ms`, `wake` rings,
    /// or the backend has news for the loop (a requested scan ended).
    /// Returning early is always allowed: the loop re-checks its state.
    /// The default waits on `wake` in real time.
    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        let now = self.now_ms();
        if until_ms > now {
            wake.wait(Duration::from_millis(until_ms - now));
        }
    }
}

/// A `NotFound` error for an interface id that is unknown or gone.
pub(crate) fn gone(iface: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("Wi-Fi interface {iface} not found"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn wake_remembers_a_ring() {
        let w = Wake::new();
        assert!(!w.take());
        w.ring();
        assert!(w.wait(Duration::from_secs(5)));
        let t = Instant::now();
        assert!(!w.wait(Duration::from_millis(20)));
        assert!(t.elapsed() >= Duration::from_millis(15));
        let w2 = w.clone();
        assert!(w.same(&w2));
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            w2.ring();
        });
        assert!(w.wait(Duration::from_secs(5)));
        h.join().unwrap();
    }

    #[test]
    fn consent_from_results() {
        let ok: io::Result<()> = Ok(());
        let denied: io::Result<()> = Err(io::ErrorKind::PermissionDenied.into());
        let other: io::Result<()> = Err(io::ErrorKind::Other.into());
        assert_eq!(ConsentState::from_result(&ok), ConsentState::Granted);
        assert_eq!(ConsentState::from_result(&denied), ConsentState::Denied);
        assert_eq!(ConsentState::from_result(&other), ConsentState::Unknown);
        assert_eq!(gone("x").kind(), io::ErrorKind::NotFound);
    }
}
