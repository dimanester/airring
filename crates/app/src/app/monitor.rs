//! The scan loop: starting it on the simulator (`--demo`,
//! `--demo=crowded` with four times as many access points and
//! `--demo=no-6ghz` with neither a 6 GHz adapter nor 6 GHz access points) or on
//! Windows' WLAN API, handing its events to the view, and keeping it in
//! step with the settings (interval, interface, pause).
//!
//! The loop (`airring_engine::start`) runs on its own thread and sends
//! [`Event`]s into a bounded channel. A small forwarding thread moves them
//! into an unbounded one and wakes the UI (`request_repaint`), so the
//! window draws a frame per event and none in between. Dropping
//! [`Monitor`] stops the loop (the engine joins its thread for at most
//! `JOIN_TIMEOUT`); the forwarding thread ends when the loop's sender
//! goes away.
//!
//! The engine keeps stale entries for the longest age offered (5 min);
//! the view drops the older ones by the setting, so changing it needs no
//! restart.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use airring_core::bss::Observation;
use airring_engine::{
    Backend, ConnInfo, ConsentState, Event, IfaceInfo, MonitorConfig, MonitorHandle, ScanWait,
    SimBackend, SimControl, Wake,
};
use eframe::egui::Context;

use super::{App, DemoMode};
use crate::model::{DEMO_SEED, Status};
use crate::settings::{STALE_S, Settings};

/// When the demo adapter disappears (`--demo=gone`), ms after the start.
const DEMO_GONE_AT_MS: u64 = 4_000;

/// A running scan loop.
pub(super) struct Monitor {
    handle: MonitorHandle,
    rx: Receiver<Event>,
    /// The simulator's switches (`--demo` only).
    sim: Option<SimControl>,
}

impl Monitor {
    /// Starts the loop on `backend`; events wake `ctx`.
    fn start(
        ctx: &Context,
        backend: Box<dyn Backend>,
        cfg: MonitorConfig,
        sim: Option<SimControl>,
    ) -> Monitor {
        let (handle, engine_rx) = airring_engine::start(backend, cfg);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("airring-events".into())
            .spawn(move || {
                while let Ok(ev) = engine_rx.recv() {
                    if tx.send(ev).is_err() {
                        break;
                    }
                    ctx2.request_repaint();
                }
            });
        if let Err(e) = spawned {
            eprintln!("[airring] event thread: {e}");
        }
        Monitor { handle, rx, sim }
    }
}

/// The simulator of a demo state.
fn sim_backend(mode: DemoMode) -> SimBackend {
    let sim = SimBackend::demo_realtime(DEMO_SEED);
    match mode {
        DemoMode::Normal | DemoMode::Crowded | DemoMode::No6Ghz => sim.with_second_interface(),
        DemoMode::ConsentDenied => sim.with_consent_denied(true),
        DemoMode::NoAdapter => sim.with_no_adapter(true),
        DemoMode::Gone => sim.with_adapter_gone_at(DEMO_GONE_AT_MS),
    }
}

/// Copies of every demo access point in [`DemoMode::Crowded`] (the
/// airspace has `1 + CROWD_COPIES` times as many).
pub(crate) const CROWD_COPIES: u8 = 3;

/// The demo variants made from the simulator's list.
///
/// `Crowded`: the list plus [`CROWD_COPIES`] copies of every access point
/// but the connected one, as the neighbors of the neighbors would be:
/// other BSSIDs (same vendor), the name with a flat number, 4 to 12 dB
/// weaker, and in 2.4 GHz on a channel nearby. `No6Ghz`: the 6 GHz
/// entries are left out and the adapters say they have no 6 GHz. Pure in
/// the simulator's list, so both stay deterministic.
struct Shaped {
    sim: SimBackend,
    mode: DemoMode,
}

/// The lowest 6 GHz center frequency, kHz.
const SIX_GHZ_KHZ: u32 = 5_925_000;

/// The list of a [`Shaped`] demo `mode` from the simulator's `base`.
pub(crate) fn shape(base: Vec<Observation>, mode: DemoMode) -> Vec<Observation> {
    match mode {
        DemoMode::Crowded => {
            let mut out = base.clone();
            for k in 1..=CROWD_COPIES {
                out.extend(
                    base.iter()
                        .filter(|o| !o.connected)
                        .map(|o| crowd_copy(o, k)),
                );
            }
            out
        }
        DemoMode::No6Ghz => base
            .into_iter()
            .filter(|o| o.center_khz < SIX_GHZ_KHZ)
            .collect(),
        _ => base,
    }
}

/// The crowded copy `k` (1-based) of an observation.
pub(crate) fn crowd_copy(o: &Observation, k: u8) -> Observation {
    let mut c = o.clone();
    // Another BSSID of the same vendor: the fourth byte changes.
    c.bssid[3] ^= k.wrapping_mul(0x35);
    c.connected = false;
    c.rssi_dbm = (o.rssi_dbm - 4 * i32::from(k) - i32::from(o.bssid[5] % 5)).max(-94);
    if !c.ssid.is_empty() {
        let suffix = format!("-{}{}", k + 1, o.bssid[4] % 10);
        c.ssid.truncate(32 - suffix.len());
        c.ssid.extend_from_slice(suffix.as_bytes());
    }
    // 2.4 GHz: spread over the channels nearby (1–13; the IEs keep their
    // width, the channel comes from the center frequency).
    let mhz = o.center_khz / 1000;
    if (2412..=2472).contains(&mhz) {
        let shift = [5u32, 10, 15][usize::from(k - 1) % 3];
        let f = if mhz + shift <= 2472 {
            mhz + shift
        } else {
            mhz - shift
        };
        c.center_khz = f * 1000;
    }
    c
}

impl Backend for Shaped {
    fn interfaces(&mut self) -> std::io::Result<Vec<IfaceInfo>> {
        let mut list = self.sim.interfaces()?;
        if self.mode == DemoMode::No6Ghz {
            for i in &mut list {
                i.six_ghz = false;
                if i.description.contains("6E") {
                    i.description = "Demo Wi-Fi 6 adapter".into();
                }
            }
        }
        Ok(list)
    }

    fn request_scan(&mut self, iface: &str) -> std::io::Result<()> {
        self.sim.request_scan(iface)
    }

    fn wait_scan(&mut self, iface: &str, timeout: Duration) -> ScanWait {
        self.sim.wait_scan(iface, timeout)
    }

    fn bss_list(&mut self, iface: &str) -> std::io::Result<Vec<Observation>> {
        Ok(shape(self.sim.bss_list(iface)?, self.mode))
    }

    fn connection(&mut self, iface: &str) -> std::io::Result<Option<ConnInfo>> {
        self.sim.connection(iface)
    }

    fn now_ms(&self) -> u64 {
        self.sim.now_ms()
    }

    fn consent(&mut self, iface: &str) -> ConsentState {
        self.sim.consent(iface)
    }

    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        self.sim.sleep_until(until_ms, wake);
    }
}

/// The loop's configuration from the settings.
fn config(st: &Settings) -> MonitorConfig {
    MonitorConfig {
        interval: st.interval(),
        // The view filters by the setting; the engine keeps the longest.
        stale_ms: u64::from(STALE_S[STALE_S.len() - 1]) * 1000,
        interface: st.interface.clone(),
        scan: true,
        ..MonitorConfig::default()
    }
}

impl App {
    /// (Re)starts the scan loop: the simulator with `--demo`, else
    /// Windows. The view starts over.
    pub(super) fn start_monitor(&mut self, ctx: &Context) {
        // Stop the old loop first (one loop per adapter at a time).
        self.monitor = None;
        self.view.reset();
        self.view
            .set_stale_ms(u64::from(self.settings.stale_s) * 1000);
        self.selected = None;
        self.ring_hover = None;
        let cfg = config(&self.settings);
        if self.script_mode && self.demo.is_none() && !self.live {
            // `main` refuses scripts without `--demo` or `--live`; should
            // one get here anyway, it still never touches the real adapter.
            self.demo = Some(DemoMode::Normal);
        }
        let m = match self.demo {
            Some(mode) => {
                let sim = sim_backend(mode);
                let ctl = sim.control();
                let backend: Box<dyn Backend> =
                    if matches!(mode, DemoMode::Crowded | DemoMode::No6Ghz) {
                        Box::new(Shaped { sim, mode })
                    } else {
                        Box::new(sim)
                    };
                Monitor::start(ctx, backend, cfg, Some(ctl))
            }
            None => Monitor::start(ctx, Box::new(airring_engine::WinBackend::new()), cfg, None),
        };
        if !self.started_once && self.settings.pause_on_start {
            m.handle.pause();
        }
        self.started_once = true;
        self.monitor = Some(m);
    }

    /// Restarts the simulator in another state (harness `sim`).
    pub(super) fn restart_demo(&mut self, ctx: &Context, mode: DemoMode) {
        self.demo = Some(mode);
        self.start_monitor(ctx);
    }

    /// Applies the scan loop's events.
    pub(super) fn poll_monitor(&mut self, _ctx: &Context) {
        let Some(m) = &self.monitor else { return };
        let now = self.now();
        let mut events = Vec::new();
        loop {
            match m.rx.try_recv() {
                Ok(ev) => events.push(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.view.status != Status::Stopped {
                        events.push(Event::Stopped);
                    }
                    break;
                }
            }
        }
        for ev in events {
            self.view.apply(ev, now);
        }
        if self.view.status == Status::Stopped {
            self.monitor = None;
        }
        if let Some(sel) = self.selected
            && self.view.snapshot().is_some()
            && self.view.find(sel).is_none()
        {
            // The selected access point aged out.
            self.selected = None;
        }
    }

    /// Keeps the loop in step with settings changed this frame.
    pub(super) fn sync_monitor(&mut self, before: &Settings) {
        let st = &self.settings;
        if st.stale_s != before.stale_s {
            self.view.set_stale_ms(u64::from(st.stale_s) * 1000);
        }
        let Some(m) = &self.monitor else { return };
        if st.interval_s != before.interval_s {
            m.handle.set_interval(st.interval());
        }
    }

    /// Ask for a scan now (F5; also "Try again").
    pub(super) fn scan_now(&mut self) {
        if let Some(m) = &self.monitor {
            m.handle.scan_now();
        }
    }

    /// Pause or resume.
    pub(super) fn toggle_pause(&mut self) {
        if let Some(m) = &self.monitor {
            if self.view.paused {
                m.handle.resume();
            } else {
                m.handle.pause();
            }
        }
    }

    /// Listen on another interface.
    pub(super) fn set_interface(&mut self, id: String) {
        self.settings.interface = Some(id.clone());
        self.settings.sanitize();
        if let Some(m) = &self.monitor {
            m.handle.set_interface(id);
        }
    }

    /// "Try again" on a status screen: in the demo, the simulated trouble
    /// goes away; on Windows the loop is asked to look again at once (it
    /// retries by itself too). A stopped loop starts over.
    pub(super) fn retry(&mut self, ctx: &Context) {
        let Some(m) = &self.monitor else {
            self.start_monitor(ctx);
            return;
        };
        if let Some(sim) = &m.sim {
            match self.view.status {
                Status::ConsentDenied => sim.set_consent_denied(false),
                Status::NoAdapter => sim.set_no_adapter(false),
                Status::AdapterGone => {
                    // A fresh simulator: the adapter is back.
                    self.restart_demo(ctx, DemoMode::Normal);
                    return;
                }
                _ => {}
            }
            if !matches!(self.demo, Some(DemoMode::Crowded | DemoMode::No6Ghz)) {
                self.demo = Some(DemoMode::Normal);
            }
        }
        m.handle.scan_now();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use airring_core::bss::Bss;
    use airring_core::types::Band;

    use super::*;

    #[test]
    fn the_crowded_demo_is_four_distinct_airspaces() {
        let base = airring_core::synth::demo_airspace(DEMO_SEED).observations(6_000);
        let all = shape(base.clone(), DemoMode::Crowded);
        let ids: HashSet<[u8; 6]> = all.iter().map(|o| o.bssid).collect();
        assert_eq!(ids.len(), all.len(), "BSSIDs stay unique");
        assert!(all.len() >= 4 * base.len() - 3);
        assert_eq!(all.iter().filter(|o| o.connected).count(), 1);
        for o in &all {
            let b = Bss::from_observation(o).expect("a valid entry");
            if b.band == Band::G2_4 {
                assert!((1..=13).contains(&b.channel), "{}", b.channel);
            }
            assert!(b.ssid.len() <= 32);
            assert!((-95..=-20).contains(&b.rssi_dbm));
        }
        // Deterministic.
        assert_eq!(crowd_copy(&base[0], 2), crowd_copy(&base[0], 2));
    }

    #[test]
    fn the_no_6ghz_demo_keeps_2_4_and_5_ghz() {
        let base = airring_core::synth::demo_airspace(DEMO_SEED).observations(6_000);
        let bands = |list: &[Observation]| -> HashSet<Band> {
            list.iter()
                .filter_map(|o| Bss::from_observation(o).map(|b| b.band))
                .collect()
        };
        assert!(bands(&base).contains(&Band::G6), "the demo has 6 GHz");
        let two = shape(base.clone(), DemoMode::No6Ghz);
        assert_eq!(bands(&two), HashSet::from([Band::G2_4, Band::G5]));
        assert_eq!(two.iter().filter(|o| o.connected).count(), 1);
        assert_eq!(shape(base.clone(), DemoMode::Normal), base);
    }
}
