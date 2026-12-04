//! The application: state, frame loop and action handling.
//!
//! # Frame anatomy (RingScan's, as in LanRing)
//!
//! 1. `raw_input_hook`: the test harness (if any) swaps in scripted input.
//! 2. Harness commands, finished shell calls, the save dialog and the scan
//!    loop's events ([`App::poll_monitor`]) are processed; then the
//!    keyboard shortcuts.
//! 3. Panels are drawn: toolbar, status bar, left panel, then either a
//!    status screen (location consent, no adapter, adapter gone) or the
//!    signal history (bottom), the access point table (right) and the ring
//!    (center). Widgets only return [`Action`]s.
//! 4. Actions are applied (scan loop commands, pins, labels, exports,
//!    dialogs).
//!
//! The view ([`AirView`]) changes only in step 2 and 4, and its serial
//! keys the filter, sort and grouping caches the table and the ring read
//! in step 3. The scan loop runs on its own thread; a forwarding thread
//! hands its events over and wakes the UI, so an idle window draws no
//! frames between scans.
//!
//! # Files
//!
//! * `mod.rs`: state, construction, shortcuts and the `eframe::App` loop;
//! * `monitor.rs`: starting the scan loop (simulator or Windows), its
//!   events, and keeping it in step with the settings;
//! * `apply.rs`: executing actions (copies, pins, labels, exports, links);
//! * `ring_view.rs`, `history.rs`: the app side of the ring and history
//!   contracts;
//! * `scripting.rs`: harness commands and the JSON state dump;
//! * `tests.rs`: whole-frame tests of the real `App`, headless.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use airring_core::Mac;
use airring_core::bss::Bss;
use eframe::egui::{
    self, CentralPanel, Context, Frame, Key, Modifiers, Rect, Stroke, TextureHandle, Theme, Ui,
    ViewportCommand, pos2,
};

use crate::actions::{Action, CopyWhat, MenuTarget};
use crate::ap_table::{self, ApTable};
use crate::dialogs::{self, Answer, Confirm, ConfirmKind, LabelEdit, Toasts};
use crate::harness::Harness;
use crate::i18n::Tr;
use crate::model::{AirView, Item, Query, Status};
use crate::panels::{self, SettingsEdit};
use crate::platform::{self, ShellCall};
use crate::ring::RingState;
use crate::settings::{self, BandFilter, Column, Settings};
use crate::theme::{self, UiFont};

mod apply;
mod history;
mod monitor;
mod ring_view;
mod scripting;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_h1;

use monitor::Monitor;

/// Which simulated airspace `--demo` shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DemoMode {
    /// The demo airspace.
    #[default]
    Normal,
    /// Location consent denied (the consent screen).
    ConsentDenied,
    /// No Wi-Fi adapter.
    NoAdapter,
    /// The adapter disappears after the first scans.
    Gone,
    /// A crowded airspace: the demo's access points four times over (a
    /// dense block of flats), for a busy ring.
    Crowded,
    /// An adapter without 6 GHz and no 6 GHz access point: the ring shares
    /// the circle between 2.4 and 5 GHz.
    No6Ghz,
}

impl DemoMode {
    /// `--demo=<key>` and the harness's `sim <key>`.
    pub fn from_key(k: &str) -> Option<DemoMode> {
        Some(match k {
            "normal" => DemoMode::Normal,
            "consent-denied" | "consent" => DemoMode::ConsentDenied,
            "no-adapter" => DemoMode::NoAdapter,
            "gone" => DemoMode::Gone,
            "crowded" => DemoMode::Crowded,
            "no-6ghz" => DemoMode::No6Ghz,
            _ => return None,
        })
    }

    pub fn key(self) -> &'static str {
        match self {
            DemoMode::Normal => "normal",
            DemoMode::ConsentDenied => "consent-denied",
            DemoMode::NoAdapter => "no-adapter",
            DemoMode::Gone => "gone",
            DemoMode::Crowded => "crowded",
            DemoMode::No6Ghz => "no-6ghz",
        }
    }
}

/// What the app was started with.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// `--demo[=state]`: the simulated airspace, no Wi-Fi calls at all.
    pub demo: Option<DemoMode>,
    /// UI test script.
    pub script: Option<String>,
    /// Load and save settings even in script mode (to test persistence;
    /// scripted runs use a throwaway state file, see main.rs).
    pub keep_state: bool,
    /// Do not start the scan loop (headless tests feed events directly).
    pub no_monitor: bool,
    /// `--live`: a scripted run on the real adapter (development). The
    /// harness log then leaves out BSSIDs, names and the window title.
    pub live: bool,
}

/// Rolling frame-time statistics for the harness log.
#[derive(Default)]
struct FrameStats {
    cpu_ms: Vec<f32>,
    interval_ms: Vec<f32>,
    last: Option<Instant>,
    count: u64,
}

impl FrameStats {
    const KEEP: usize = 600;

    fn push(&mut self, cpu: f32, start: Instant) {
        if let Some(last) = self.last {
            self.interval_ms.push((start - last).as_secs_f32() * 1000.0);
        }
        self.last = Some(start);
        self.cpu_ms.push(cpu);
        self.count += 1;
        for v in [&mut self.cpu_ms, &mut self.interval_ms] {
            if v.len() > Self::KEEP {
                v.drain(..v.len() - Self::KEEP);
            }
        }
    }

    fn summary(v: &[f32]) -> serde_json::Value {
        if v.is_empty() {
            return serde_json::Value::Null;
        }
        let mut s = v.to_vec();
        s.sort_by(f32::total_cmp);
        let avg = s.iter().sum::<f32>() / s.len() as f32;
        let p = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize];
        serde_json::json!({
            "n": s.len(), "avg": avg, "p50": p(0.5), "p95": p(0.95), "max": s[s.len() - 1],
        })
    }
}

/// What the app counted in the harness's `idle` window: the frames drawn
/// (0 = no repaint loop) and the process CPU time used.
#[derive(Clone, Debug)]
struct IdleWindow {
    start_frame: u64,
    start_cpu: Option<std::time::Duration>,
    frames: Option<u64>,
    cpu_ms: Option<f64>,
    seconds: f64,
    causes: Vec<String>,
}

/// The outer radius the ring keeps in the smallest window (points): the
/// panels around it yield first.
pub(crate) const RING_R_MIN: f32 = 150.0;
/// The room the ring keeps in both directions: [`RING_R_MIN`] plus the
/// band rims and names outside it.
pub(crate) const RING_MIN: f32 = 2.0 * (RING_R_MIN + crate::ring::geometry::OUTSIDE);
/// The narrowest the left panel gets when the window is too small for
/// its usual minimum next to the ring.
pub(crate) const LEFT_NARROW: f32 = 200.0;
/// The narrowest the table gets when the window is too small for its
/// usual minimum next to the ring (Network, Channel and a compact
/// Signal column).
pub(crate) const TABLE_NARROW: f32 = 268.0;

/// The largest size a panel may take next to the ring: `room` (what is
/// left after the ring's [`RING_MIN`]) within `usual`, but never below
/// `narrow`. Returns the size range for the panel.
fn yielding_range(usual: std::ops::RangeInclusive<f32>, narrow: f32, room: f32) -> (f32, f32) {
    let max = room.min(*usual.end()).max(narrow);
    (usual.start().min(max), max)
}

/// Key of the filter cache: view serial, query, band chip, "show stale",
/// prefs serial (hidden list and labels).
type VisibleKey = (u64, String, BandFilter, bool, u64);
/// Key of the sort cache: the filter key plus column and direction (and
/// the prefs serial again for the pinned marker).
type OrderKey = (VisibleKey, Column, bool);
/// Key of the line cache: the order key plus grouping and its serial.
type ItemsKey = (OrderKey, bool, u64);

pub struct App {
    settings: Settings,
    script_mode: bool,
    /// Settings and egui memory are loaded and saved.
    persist: bool,
    /// The settings as loaded: with `--demo` their pins, labels, hidden
    /// list and adapter choice are saved back unchanged (the demo's access
    /// points and adapters are made up and must not take the user's pin
    /// slots or replace the chosen adapter).
    loaded: Settings,
    os_uk: bool,
    ui_font: UiFont,
    clock: Instant,
    /// Unix time (ms) when `clock` started.
    unix_at_start: i64,
    demo: Option<DemoMode>,
    /// `--live` (see [`Options::live`]).
    live: bool,
    no_monitor: bool,
    idle: Option<IdleWindow>,
    monitor: Option<Monitor>,
    /// The monitor was started once (pause on start applies only then).
    started_once: bool,
    view: AirView,
    ring: RingState,
    table: ApTable,
    selected: Option<Mac>,
    ring_hover: Option<Mac>,
    history_hover: Option<Mac>,
    /// The advice candidate under the pointer (band and occupied range;
    /// the ring may highlight it).
    advice_hover: Option<(airring_core::types::Band, airring_core::types::FreqRange)>,
    /// The access point the open ring context menu is for.
    context_target: Option<MenuTarget>,
    search_text: String,
    focus_search: bool,
    /// Bumped when pins, labels or the hidden list change.
    prefs_serial: u64,
    /// Expanded groups (raw SSIDs) and their serial.
    expanded: HashSet<Vec<u8>>,
    expanded_serial: u64,
    visible_cache: Option<(VisibleKey, Arc<Vec<bool>>)>,
    order_cache: Option<(OrderKey, Arc<Vec<usize>>)>,
    items_cache: Option<(ItemsKey, Arc<Vec<Item>>)>,
    confirm: Option<Confirm>,
    label_edit: Option<LabelEdit>,
    toasts: Toasts,
    support: crate::support::Support,
    about_open: bool,
    about_close: Option<Rect>,
    settings_edit: SettingsEdit,
    harness: Option<Harness>,
    frames: FrameStats,
    logo: Option<TextureHandle>,
    taskbar_icon_done: bool,
    actions: Vec<Action>,
    /// Text "copied" in script mode (the clipboard stays the user's).
    last_copied: Option<String>,
    /// Link "opened" in script mode.
    opened_url: Option<&'static str>,
    /// The location settings were "opened" in script mode.
    opened_settings: bool,
    /// Where the last export went.
    last_export: Option<PathBuf>,
    /// A save dialog running on its thread.
    export_rx: Option<Receiver<(Option<PathBuf>, String)>>,
    /// Button rects of this frame (harness `@btn:<name>`).
    probes: Vec<(&'static str, Rect)>,
    /// Rects recorded through `harness::probe` this frame.
    ui_probes: Vec<(String, Rect)>,
    ring_rect: Rect,
    /// Window title last sent to the OS.
    title: String,
    /// A popup (menu) was open when this frame started.
    popup_was_open: bool,
    /// The widths the left panel and the table were shown at last frame
    /// (0 = not shown yet).
    panel_w: (f32, f32),
    /// The height the history panel was shown at last frame (0 = not
    /// shown yet).
    panel_h: f32,
    shell_tx: Sender<(ShellCall, std::io::Result<()>)>,
    shell_rx: Receiver<(ShellCall, std::io::Result<()>)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> App {
        let ctx = &cc.egui_ctx;
        let ui_font = theme::install(ctx);
        let script_mode = opts.script.is_some();
        let persist = !script_mode || opts.keep_state;
        let stored: Option<Settings> = if persist {
            cc.storage
                .and_then(|s| eframe::get_value::<Settings>(s, settings::KEY))
        } else {
            None
        };
        let mut settings: Settings = stored
            .map(|mut s| {
                s.migrate();
                s
            })
            .unwrap_or_default();
        settings.sanitize();
        theme::apply_theme_pref(ctx, settings.theme);
        let loaded = settings.clone();

        let mut toasts = Toasts::default();
        let harness = match opts.script.as_deref().map(Harness::parse) {
            Some(Ok(h)) => Some(h),
            Some(Err(e)) => {
                eprintln!("[airring] bad script: {e}");
                toasts.error(format!("script: {e}"), 0.0);
                // Still run, but quit right away.
                Harness::parse("wait 0.5; quit").ok()
            }
            None => None,
        };
        let logo = {
            let px = crate::icon_art::render(64);
            let img = egui::ColorImage::from_rgba_unmultiplied([64, 64], &px);
            Some(ctx.load_texture("logo", img, egui::TextureOptions::LINEAR))
        };
        let unix_at_start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let (shell_tx, shell_rx) = std::sync::mpsc::channel();
        let mut app = App {
            os_uk: platform::ui_lang_ukrainian(),
            ui_font,
            clock: Instant::now(),
            unix_at_start,
            demo: opts.demo,
            live: opts.live && opts.demo.is_none(),
            no_monitor: opts.no_monitor,
            idle: None,
            monitor: None,
            started_once: false,
            view: AirView::new(u64::from(settings.stale_s) * 1000),
            ring: RingState::default(),
            table: ApTable::default(),
            selected: None,
            ring_hover: None,
            history_hover: None,
            advice_hover: None,
            context_target: None,
            search_text: String::new(),
            focus_search: false,
            prefs_serial: 0,
            expanded: HashSet::new(),
            expanded_serial: 0,
            visible_cache: None,
            order_cache: None,
            items_cache: None,
            confirm: None,
            label_edit: None,
            toasts,
            support: crate::support::Support::default(),
            about_open: false,
            about_close: None,
            settings_edit: SettingsEdit::default(),
            harness,
            frames: FrameStats::default(),
            logo,
            taskbar_icon_done: false,
            actions: Vec::new(),
            last_copied: None,
            opened_url: None,
            opened_settings: false,
            last_export: None,
            export_rx: None,
            probes: Vec::new(),
            ui_probes: Vec::new(),
            ring_rect: Rect::NOTHING,
            title: String::new(),
            popup_was_open: false,
            panel_w: (0.0, 0.0),
            panel_h: 0.0,
            shell_tx,
            shell_rx,
            script_mode,
            persist,
            loaded,
            settings,
        };
        if app.harness.is_some() {
            crate::harness::enable_probes(ctx);
        }
        if !app.no_monitor {
            app.start_monitor(ctx);
        }
        app
    }

    fn tr(&self) -> Tr {
        Tr::new(self.settings.lang(self.os_uk))
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    fn now_unix_ms(&self) -> i64 {
        self.unix_at_start + (self.now() * 1000.0) as i64
    }

    fn demo(&self) -> bool {
        self.demo.is_some()
    }

    /// A modal dialog is open: the global shortcuts stand down.
    fn modal_open(&self) -> bool {
        self.confirm.is_some() || self.label_edit.is_some() || self.support.open || self.about_open
    }

    // ----- pins, labels, hidden -----------------------------------------

    fn hidden_set(&self) -> HashSet<Mac> {
        self.settings
            .hidden
            .iter()
            .filter_map(|s| s.parse().ok())
            .collect()
    }

    fn pinned_set(&self) -> HashSet<Mac> {
        self.settings.pinned_macs().into_iter().collect()
    }

    fn pins_full(&self) -> bool {
        self.settings.pinned.len() >= settings::MAX_PINS
    }

    /// The menu target of an access point.
    fn menu_target(&self, m: Mac) -> Option<MenuTarget> {
        let b = self.view.find(m)?;
        let pinned = self.settings.is_pinned(m);
        Some(MenuTarget {
            bssid: m,
            has_ssid: !b.hidden,
            pinned,
            pins_full: !pinned && self.pins_full(),
        })
    }

    /// Seconds since an entry was last heard (the latest snapshot's age
    /// included).
    fn age_secs(&self, b: &Bss) -> i64 {
        let Some(s) = self.view.snapshot() else {
            return 0;
        };
        let since = self
            .view
            .snapshot_at
            .map_or(0.0, |t| (self.now() - t).max(0.0));
        (s.at_ms.saturating_sub(b.last_seen_ms) / 1000) as i64 + since as i64
    }

    /// The name an access point goes by: its label, its SSID, "‹hidden›".
    fn ap_name(&self, b: &Bss) -> String {
        match self.settings.label(b.bssid) {
            Some(l) => l.to_string(),
            None => b.ssid_or(self.tr().s.hidden_ssid).to_string(),
        }
    }

    // ----- filter and sort ----------------------------------------------

    fn visible_key(&self) -> VisibleKey {
        (
            self.view.serial(),
            self.search_text.trim().to_string(),
            self.settings.band,
            self.settings.show_stale,
            self.prefs_serial,
        )
    }

    /// Which rows pass the filter (cached by the view's serial).
    fn visible(&mut self) -> Arc<Vec<bool>> {
        let key = self.visible_key();
        if let Some((k, v)) = &self.visible_cache
            && *k == key
        {
            return Arc::clone(v);
        }
        let hidden = self.hidden_set();
        let st = &self.settings;
        let label = |m: Mac| st.label(m).map(str::to_string);
        let v = Arc::new(
            self.view
                .visible(&Query::new(&key.1), key.2, key.3, &hidden, &label),
        );
        self.visible_cache = Some((key, Arc::clone(&v)));
        v
    }

    /// The table's row order (cached).
    fn order(&mut self) -> Arc<Vec<usize>> {
        let key = (
            self.visible_key(),
            self.settings.sort,
            self.settings.sort_ascending,
        );
        if let Some((k, v)) = &self.order_cache
            && *k == key
        {
            return Arc::clone(v);
        }
        let vis = self.visible();
        let pinned = self.pinned_set();
        let hidden_name = self.tr().s.hidden_ssid;
        let v = Arc::new(self.view.sorted(&vis, key.1, key.2, &pinned, hidden_name));
        self.order_cache = Some((key, Arc::clone(&v)));
        v
    }

    /// The table's lines (cached).
    fn items(&mut self) -> Arc<Vec<Item>> {
        let order_key = (
            self.visible_key(),
            self.settings.sort,
            self.settings.sort_ascending,
        );
        let key = (order_key, self.settings.group_by_ssid, self.expanded_serial);
        if let Some((k, v)) = &self.items_cache
            && *k == key
        {
            return Arc::clone(v);
        }
        let order = self.order();
        let v = Arc::new(
            self.view
                .items(&order, self.settings.group_by_ssid, &self.expanded),
        );
        self.items_cache = Some((key, Arc::clone(&v)));
        v
    }

    /// A number that changes with the filter (the ring's cache key).
    fn visible_serial(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.visible_key().hash(&mut h);
        h.finish()
    }

    /// Whether a filter (search text or band chip) is active.
    fn filtering(&self) -> bool {
        !self.search_text.trim().is_empty() || self.settings.band != BandFilter::All
    }

    // ----- input --------------------------------------------------------

    /// The keyboard shortcuts of the window: ↑/↓ move the selection in the
    /// table's order, Enter pins or unpins it, Ctrl+C copies the BSSID, F5
    /// scans now, Space pauses or resumes, Ctrl+F goes to the search box,
    /// Esc clears the selection.
    fn shortcuts(&mut self, ctx: &Context) {
        if self.modal_open() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        let target = self.ring_hover.or(self.table.hovered).or(self.selected);
        let selected = self.selected;
        let mut acts = Vec::new();
        let mut find = false;
        let mut step: i32 = 0;
        let mut enter = false;
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::F) {
                find = true;
            }
            if typing {
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::F5) {
                acts.push(Action::ScanNow);
            }
            if i.consume_key(Modifiers::NONE, Key::Space) {
                acts.push(Action::TogglePause);
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                step = 1;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                step = -1;
            }
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                enter = true;
            }
            let copy_event = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let copy_key = i.consume_key(Modifiers::COMMAND, Key::C);
            if copy_event || copy_key {
                acts.extend(target.map(|m| Action::Copy(CopyWhat::Bssid, m)));
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                acts.push(Action::Select(None));
            }
        });
        if find {
            self.focus_search = true;
        }
        if enter && let Some(m) = selected {
            let on = !self.settings.is_pinned(m);
            acts.push(Action::Pin(m, on));
        }
        if step != 0 {
            let order = self.order();
            let rows = self.view.rows();
            let mac = |i: usize| self.view.bss().get(rows[i].index).map(|b| b.bssid);
            let pos = selected.and_then(|s| order.iter().position(|&i| mac(i) == Some(s)));
            let next = match pos {
                None if step > 0 => order.first(),
                None => order.last(),
                Some(p) if step > 0 => order.get(p + 1).or(order.get(p)),
                Some(p) => order.get(p.saturating_sub(1)),
            };
            if let Some(m) = next.and_then(|&i| mac(i)) {
                acts.push(Action::Select(Some(m)));
            }
        }
        self.actions.extend(acts);
    }

    fn set_taskbar_icon(&mut self, frame: &eframe::Frame) {
        if self.taskbar_icon_done {
            return;
        }
        self.taskbar_icon_done = true;
        #[cfg(windows)]
        if let Some(w) = frame.winit_window() {
            use winit::platform::windows::WindowExtWindows;
            let size = 64;
            let rgba = crate::icon_art::render(size);
            if let Ok(icon) = winit::window::Icon::from_rgba(rgba, size, size) {
                w.set_taskbar_icon(Some(icon));
            }
        }
        #[cfg(not(windows))]
        let _ = frame;
    }

    /// Finished background results: shell calls, the save dialog, the
    /// scan loop's events.
    fn poll_background(&mut self, ctx: &Context) {
        while let Ok((kind, result)) = self.shell_rx.try_recv() {
            if let Err(e) = result {
                let now = self.now();
                let msg = match kind {
                    ShellCall::OpenLink | ShellCall::LocationSettings => {
                        self.tr().open_link_failed(e.raw_os_error())
                    }
                };
                self.toasts.error(msg, now);
            }
        }
        if let Some(rx) = &self.export_rx
            && let Ok((path, text)) = rx.try_recv()
        {
            self.export_rx = None;
            if let Some(p) = path {
                self.write_export(&p, &text);
            }
        }
        self.poll_monitor(ctx);
    }

    /// Draws the content layer's background: a lighter surface with a
    /// rounded top-left corner and a hairline on its top and left edges,
    /// as in Windows 11 apps.
    fn content_layer(ui: &Ui, pal: &theme::Pal) {
        let r = ui.available_rect_before_wrap();
        let p = ui.painter();
        p.rect_filled(
            r,
            egui::CornerRadius {
                nw: 8,
                ne: 0,
                sw: 0,
                se: 0,
            },
            pal.bg,
        );
        let (x, y) = (r.left() + 0.5, r.top() + 0.5);
        let mut pts = vec![pos2(x, r.bottom())];
        for k in 0..=8 {
            let a = std::f32::consts::FRAC_PI_2 * k as f32 / 8.0;
            pts.push(pos2(x + 8.0 - 8.0 * a.cos(), y + 8.0 - 8.0 * a.sin()));
        }
        pts.push(pos2(r.right(), y));
        p.add(egui::Shape::line(pts, Stroke::new(1.0, pal.layer_border)));
    }
}

impl eframe::App for App {
    /// Runs before every `ui` and also while the window is minimized or
    /// hidden (eframe then runs no `ui`): the scan loop's events keep
    /// being applied, so the history has no hole and nothing queues up.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_monitor(ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &Context, raw: &mut egui::RawInput) {
        let now = self.now();
        let snapshots = self.view.snapshots;
        if let Some(h) = &mut self.harness {
            h.drive(raw, now, snapshots);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let started = Instant::now();
        let ctx = ui.ctx().clone();
        self.set_taskbar_icon(frame);
        self.poll_background(&ctx);
        self.run_harness_cmds(&ctx);
        if let Some(h) = &self.harness {
            // The harness drives every frame, except in its `idle` window
            // (the app must rest on its own): then one wake-up at its end.
            match h.idle_left(self.now()) {
                Some(left) => {
                    ctx.request_repaint_after(
                        std::time::Duration::try_from_secs_f64(left)
                            .unwrap_or(std::time::Duration::from_secs(1)),
                    );
                    if let Some(w) = &mut self.idle
                        && w.frames.is_none()
                        && self.frames.count > w.start_frame
                        && w.causes.len() < 12
                    {
                        for c in ctx.repaint_causes() {
                            let c = format!("{c:?}");
                            if !w.causes.contains(&c) && w.causes.len() < 12 {
                                w.causes.push(c);
                            }
                        }
                    }
                }
                None => ctx.request_repaint(),
            }
        }
        // The status bar's "Scanned 5 s ago": a frame when its text changes
        // next ("just now" lasts 5 s, then it counts seconds and minutes),
        // none in between.
        if let Some(at) = self.view.snapshot_at
            && !self.view.paused
        {
            let next = crate::i18n::next_change_of_ago(self.now() - at);
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(next));
        }
        let popup_open = egui::Popup::is_any_open(&ctx);
        // A click that closes a menu must not also select in the ring.
        self.popup_was_open = popup_open;
        if !popup_open {
            self.shortcuts(&ctx);
        }

        let tr = self.tr();
        let pal = theme::current(&ctx);
        let now = self.now();
        let before = self.settings.clone();
        // The graph and the table are drawn before the ring and read the
        // hover of the others from the frame before.
        let hover_before = (self.ring_hover, self.table.hovered, self.history_hover);
        self.probes.clear();
        let six = panels::six_shown(&self.settings, &self.view);

        // Toolbar.
        let tb_in = panels::ToolbarIn {
            tr,
            pal,
            interfaces: &self.view.interfaces,
            active: self.view.active.as_ref(),
            paused: self.view.paused,
            running: self.monitor.is_some() && self.view.status == Status::Running,
            six,
            focus_search: std::mem::take(&mut self.focus_search),
            can_export: !self.view.rows().is_empty(),
            hidden: self.settings.hidden.len(),
            labels: self.settings.labels.len() + self.settings.pinned.len(),
        };
        let mut search_text = std::mem::take(&mut self.search_text);
        let mut settings = std::mem::take(&mut self.settings);
        let mut edit = std::mem::take(&mut self.settings_edit);
        let tb_out = egui::Panel::top("toolbar")
            .frame(
                Frame::new()
                    .fill(pal.side)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                panels::toolbar(ui, &tb_in, &mut search_text, &mut settings, &mut edit)
            })
            .inner;
        self.search_text = search_text;
        self.settings = settings;
        self.settings_edit = edit;
        self.actions.extend(tb_out.actions);
        self.probes.extend(tb_out.probes);

        // Status bar.
        let hidden = self.hidden_set();
        let counts = self.view.counts(&hidden);
        let shown = if self.filtering() {
            let vis = self.visible();
            Some((vis.iter().filter(|&&b| b).count(), counts.aps))
        } else {
            None
        };
        let st_in = panels::StatusIn {
            tr,
            pal,
            view: &self.view,
            counts,
            last_scan: self.view.snapshot_at.map(|t| (now - t).max(0.0) as i64),
            time: ctx.input(|i| i.time),
            shown,
        };
        let mut settings = std::mem::take(&mut self.settings);
        let st_out = egui::Panel::bottom("status")
            .frame(
                Frame::new()
                    .fill(pal.side)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show_separator_line(false)
            .exact_size(30.0)
            .show(ui, |ui| panels::status_bar(ui, &st_in, &mut settings))
            .inner;
        self.settings = settings;
        self.probes.extend(st_out.probes);
        if self.view.status == Status::Starting && self.monitor.is_some() {
            // The spinner turns until the first event.
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        let win_w = ctx.content_rect().width();
        // Left panel.
        if self.settings.left_panel {
            self.left_panel_ui(ui, &pal, six, counts, win_w);
        } else {
            self.advice_hover = None;
        }

        Self::content_layer(ui, &pal);
        let screen = matches!(
            self.view.status,
            Status::ConsentDenied | Status::NoAdapter | Status::AdapterGone | Status::Stopped
        );
        if screen {
            self.table.hovered = None;
            self.table.row_rects.clear();
            self.ring_hover = None;
            let status = self.view.status;
            CentralPanel::default()
                .frame(Frame::new().inner_margin(egui::Margin::symmetric(24, 16)))
                .show(ui, |ui| {
                    if let Some((acts, probes)) = panels::status_screen(ui, tr, &pal, status) {
                        self.actions.extend(acts);
                        self.probes.extend(probes);
                    }
                    self.ring_rect = ui.max_rect();
                });
        } else {
            // Signal history (bottom, under the ring and the table).
            if self.settings.history_panel {
                self.history_ui(ui, &pal);
            } else {
                self.history_hover = None;
            }
            // Access point table.
            if self.settings.right_panel {
                let items = self.items();
                let empty_text = if self.view.rows().is_empty() {
                    tr.s.table_empty
                } else {
                    tr.s.table_no_match
                };
                let mut settings = self.settings.clone();
                let mut table = std::mem::take(&mut self.table);
                let pinned = self.pinned_set();
                let st = &self.settings;
                let label = |m: Mac| st.label(m).map(str::to_string);
                let age = |b: &Bss| self.age_secs(b);
                let inp = ap_table::TableIn {
                    view: &self.view,
                    items: &items,
                    tr,
                    pal,
                    color_mode: st.color_mode,
                    selected: self.selected,
                    ring_hover: self.ring_hover.or(self.history_hover),
                    pinned: &pinned,
                    pins_full: self.settings.pinned.len() >= settings::MAX_PINS,
                    label: &label,
                    age: &age,
                    empty_text,
                };
                // The ring keeps at least RING_MIN beside the table; in a
                // small window the table yields down to TABLE_NARROW.
                let (min_w, max_w) = yielding_range(
                    settings::TABLE_WIDTH,
                    TABLE_NARROW,
                    (ui.available_width() - RING_MIN).min(win_w * 0.7),
                );
                let mut panel = egui::Panel::right("table")
                    .frame(Frame::new().inner_margin(egui::Margin::symmetric(8, 4)))
                    .resizable(true)
                    .default_size(settings.table_width)
                    .size_range(min_w..=max_w);
                if let Some(w) = table.want_width.take()
                    && w > settings.table_width
                {
                    // Widened once for a column turned on (the user can
                    // drag it back); an automatic widening leaves the ring
                    // more room than a drag may.
                    panel =
                        panel.exact_size(w.min(win_w * 0.6).max(settings.table_width).min(max_w));
                } else if let Some(w) = restore_width(settings.table_width, self.panel_w.1, max_w) {
                    panel = panel.exact_size(w);
                }
                let resp = panel.show(ui, |ui| table.ui(ui, &inp, &mut settings));
                let shown = resp.response.rect.width().round();
                remember_width(&mut settings.table_width, shown, max_w);
                self.panel_w.1 = shown;
                self.table = table;
                self.settings = settings;
                self.actions.extend(resp.inner);
            } else {
                self.table.hovered = None;
                self.table.row_rects.clear();
            }

            // Ring.
            CentralPanel::default()
                .frame(Frame::new())
                .show(ui, |ui| self.ring_ui(ui, six));
        }

        if (self.ring_hover, self.table.hovered, self.history_hover) != hover_before {
            // One more frame, so every view shows the new hover (otherwise
            // a row stays highlighted after the pointer left the ring for
            // outside the window).
            ctx.request_repaint();
        }

        // Dialogs and toasts.
        if let Some(mut c) = self.confirm.take() {
            match dialogs::show_confirm(&ctx, &mut c, tr, &pal) {
                Answer::Pending => self.confirm = Some(c),
                Answer::Cancel => {}
                Answer::Confirm => self.confirmed(c),
            }
        }
        if let Some(mut e) = self.label_edit.take() {
            match dialogs::show_label_edit(&ctx, &mut e, tr, &pal) {
                Answer::Pending => self.label_edit = Some(e),
                Answer::Cancel => {}
                Answer::Confirm => self.save_label(e.bssid, &e.text),
            }
        }
        let acts = self.support.show(&ctx, tr, &pal);
        self.actions.extend(acts);
        self.about_close =
            panels::about_dialog(&ctx, tr, &pal, &mut self.about_open, &mut self.actions);
        let area = self.ring_rect;
        self.toasts.show(&ctx, area, &pal, now);

        // Settings that need more than a redraw.
        if self.settings.theme != before.theme {
            theme::apply_theme_pref(&ctx, self.settings.theme);
        }
        self.settings.sanitize();
        self.sync_monitor(&before);

        // Apply what the UI asked for.
        for a in std::mem::take(&mut self.actions) {
            self.apply(&ctx, a);
        }
        // Just the app's name: the network's name in the title would show
        // in the taskbar, Alt+Tab and screen shares.
        let title = "AirRing".to_string();
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.ui_probes = crate::harness::take_probes(&ctx);
        self.publish_probes();
        self.frames
            .push(started.elapsed().as_secs_f32() * 1000.0, started);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.persist {
            eframe::set_value(storage, settings::KEY, &self.settings_to_save());
        }
    }

    fn persist_egui_memory(&self) -> bool {
        self.persist
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::pal(visuals.dark_mode).side.to_normalized_gamma_f32()
    }
}

impl App {
    /// The left panel: cards, band counts, legend, advice, Support.
    fn left_panel_ui(
        &mut self,
        ui: &mut Ui,
        pal: &theme::Pal,
        six: bool,
        counts: crate::model::Counts,
        win_w: f32,
    ) {
        let tr = self.tr();
        let conn = self.conn_card(tr);
        let vis = self.visible();
        let entries: Vec<&Bss> = self
            .view
            .rows()
            .iter()
            .zip(vis.iter())
            .filter(|&(_, v)| *v)
            .filter_map(|(r, _)| self.view.bss().get(r.index))
            .collect();
        let (legend, legend_more) =
            panels::legend_rows(tr, self.settings.color_mode, pal.dark, &entries, 6);
        let advice = self
            .settings
            .advice_panel
            .then(|| crate::advice_view::AdviceInput {
                advice: self.view.snapshot().map(|s| &s.advice),
                band: self.settings.band,
                six,
                pal,
                tr,
            });
        let left_in = panels::LeftIn {
            tr,
            pal: *pal,
            logo: self.logo.as_ref(),
            status: self.view.status,
            iface: self.view.active.as_ref(),
            conn: conn.as_ref(),
            conn_known: self.view.snapshot().is_some(),
            counts,
            six,
            legend: &legend,
            legend_more,
            advice,
        };
        // About a quarter of the window; in a small window it yields to
        // the ring (with the table at its narrowest beside it).
        let table = if self.settings.right_panel {
            TABLE_NARROW
        } else {
            0.0
        };
        let (min_w, max_w) = yielding_range(
            settings::LEFT_WIDTH,
            LEFT_NARROW,
            (win_w * 0.26)
                .max(*settings::LEFT_WIDTH.start())
                .min(win_w - RING_MIN - table),
        );
        let mut panel = egui::Panel::left("left")
            .frame(
                Frame::new()
                    .fill(pal.side)
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show_separator_line(false)
            .resizable(true)
            .default_size(self.settings.left_width)
            .size_range(min_w..=max_w);
        if let Some(w) = restore_width(self.settings.left_width, self.panel_w.0, max_w) {
            panel = panel.exact_size(w);
        }
        let resp = panel.show(ui, |ui| panels::left_panel(ui, &left_in));
        let shown = resp.response.rect.width().round();
        remember_width(&mut self.settings.left_width, shown, max_w);
        self.panel_w.0 = shown;
        let out = resp.inner;
        self.actions.extend(out.actions);
        self.probes.extend(out.probes);
        if out.advice.hovered != self.advice_hover {
            self.advice_hover = out.advice.hovered;
            // The ring is drawn after the left panel, but one more frame
            // keeps every view in step when the hover ends.
            ui.ctx().request_repaint();
        }
    }

    /// The connected network card's content.
    fn conn_card(&self, tr: Tr) -> Option<panels::ConnCard> {
        let snap = self.view.snapshot()?;
        let conn = snap.connection.as_ref()?;
        let entry = self.view.connected();
        let ssid = conn
            .ssid
            .clone()
            .or_else(|| entry.and_then(|b| b.ssid_display.clone()))
            .unwrap_or_else(|| tr.s.hidden_ssid.to_string());
        // "↓ 1,201 / ↑ 960 Mbit/s".
        let rate = (conn.rx_rate_kbps > 0 || conn.tx_rate_kbps > 0).then(|| {
            format!(
                "↓ {} / ↑ {}",
                tr.count(u64::from(conn.rx_rate_kbps / 1000)),
                tr.rate(conn.tx_rate_kbps)
            )
        });
        Some(panels::ConnCard {
            ssid,
            rssi: conn.rssi_dbm.or(entry.map(|b| b.rssi_dbm)),
            band: entry.map(|b| b.band),
            channel: entry.map(|b| {
                format!(
                    "{} · {} · {}",
                    tr.band(b.band),
                    b.channel,
                    tr.width(b.width, b.width_known)
                )
            }),
            rate,
            security: entry.map(|b| tr.security_long(b.security)),
            sec_class: entry.map(|b| crate::colors::SecClass::of(b.security.auth)),
            generation: entry.map(|b| b.generation),
        })
    }

    /// What [`eframe::App::save`] writes: the settings, except that a
    /// demo run keeps the loaded pins, labels, hidden list and adapter.
    fn settings_to_save(&self) -> Settings {
        let mut st = self.settings.clone();
        if self.demo.is_some() {
            st.pinned.clone_from(&self.loaded.pinned);
            st.labels.clone_from(&self.loaded.labels);
            st.hidden.clone_from(&self.loaded.hidden);
            st.interface.clone_from(&self.loaded.interface);
        }
        st
    }

    /// A confirmed dialog.
    fn confirmed(&mut self, c: Confirm) {
        match c.kind {
            ConfirmKind::ClearLabels { .. } => {
                self.settings.labels.clear();
                self.settings.pinned.clear();
                self.prefs_serial += 1;
            }
        }
    }
}

/// The width a side panel should be forced to this frame: the user's
/// preferred width `pref`, when the panel was shown narrower (`last`, 0 =
/// not shown yet) because the window was too small and there is room again
/// (`max`).
fn restore_width(pref: f32, last: f32, max: f32) -> Option<f32> {
    (last > 0.0 && pref > last + 0.5 && last < max - 0.5).then(|| pref.min(max))
}

/// Keeps the user's preferred panel width: the width shown, unless the
/// panel sits at its limit `max` because the window is too small for the
/// wider preference (then the preference stays for when room returns).
fn remember_width(pref: &mut f32, shown: f32, max: f32) {
    if !(shown >= max - 0.5 && *pref > shown) {
        *pref = shown;
    }
}

/// `Theme::Dark` for the harness log.
fn theme_name(ctx: &Context) -> &'static str {
    match ctx.theme() {
        Theme::Dark => "dark",
        Theme::Light => "light",
    }
}
