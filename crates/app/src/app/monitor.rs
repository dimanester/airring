//! The scan loop: starting it on the simulator (`--demo`) or on Windows'
//! WLAN API, handing its events to the view, and keeping it in step with
//! the settings (interval, interface, pause).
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

use airring_engine::{Backend, Event, MonitorConfig, MonitorHandle, SimBackend, SimControl};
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
        DemoMode::Normal => sim.with_second_interface(),
        DemoMode::ConsentDenied => sim.with_consent_denied(true),
        DemoMode::NoAdapter => sim.with_no_adapter(true),
        DemoMode::Gone => sim.with_adapter_gone_at(DEMO_GONE_AT_MS),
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
                Monitor::start(ctx, Box::new(sim), cfg, Some(ctl))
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
            self.demo = Some(DemoMode::Normal);
        }
        m.handle.scan_now();
    }
}
