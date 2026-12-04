//! Whole-frame tests of the window: the real `App`, driven headless
//! through `egui::Context::run_ui` (no GPU, no window). Most tests feed
//! the scan loop's events directly (the demo airspace at fixed times), so
//! they are deterministic; one runs the real simulated loop.

use airring_core::Mac;
use airring_core::types::Band;
use airring_engine::{Event, Note};
use eframe::egui::{self, Context, Event as UiEvent, Key, Modifiers, Pos2, RawInput, Rect, vec2};

use super::{App, DemoMode, LEFT_NARROW, Options, RING_R_MIN, TABLE_NARROW};
use crate::actions::{Action, CopyWhat, ExportFormat};
use crate::model::Status;
use crate::model::tests::{demo_snapshot, iface};
use crate::settings::{BandFilter, ColorMode, Column, LangPref, ThemePref};

/// An `App` in a window of `size` points.
struct Rig {
    ctx: Context,
    app: App,
    frame: eframe::Frame,
    size: egui::Vec2,
    time: f64,
    seq: u64,
}

impl Rig {
    /// The app without a scan loop (events come from the test).
    fn new(w: f32, h: f32) -> Rig {
        Rig::with(
            w,
            h,
            Options {
                demo: Some(DemoMode::Normal),
                // Script mode: sandboxed state, no clipboard, no links.
                script: Some("wait 600".into()),
                keep_state: false,
                no_monitor: true,
                live: false,
            },
        )
    }

    fn with(w: f32, h: f32, opts: Options) -> Rig {
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = App::new(&cc, opts);
        let mut rig = Rig {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            size: vec2(w, h),
            time: 0.0,
            seq: 0,
        };
        rig.frames(2);
        rig
    }

    /// Runs one frame with `events`; returns the text it put on the
    /// clipboard, if any.
    fn step(&mut self, events: Vec<UiEvent>) -> Option<String> {
        self.time += 0.1;
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..RawInput::default()
        };
        let Rig {
            ctx, app, frame, ..
        } = self;
        let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        out.platform_output
            .commands
            .into_iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t),
                _ => None,
            })
    }

    /// One frame with the harness driving the input (`raw_input_hook`).
    fn hooked_frame(&mut self) {
        self.time += 0.1;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            ..RawInput::default()
        };
        let Rig {
            ctx, app, frame, ..
        } = self;
        eframe::App::raw_input_hook(app, ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.step(Vec::new());
        }
    }

    fn act(&mut self, a: Action) {
        self.app.actions.push(a);
        self.frames(2);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let ev = |pressed| UiEvent::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.step(vec![ev(true), ev(false)]);
        self.frames(1);
    }

    /// The loop started and one demo snapshot arrived (`t_ms` into the
    /// demo).
    fn snapshot(&mut self, t_ms: u64) {
        if self.app.view.active.is_none() {
            self.app.view.apply(
                Event::Started {
                    interfaces: vec![iface("a"), iface("b")],
                    active: iface("a"),
                },
                self.time,
            );
        }
        self.seq += 1;
        let s = demo_snapshot(self.seq, t_ms);
        self.app.view.apply(Event::Snapshot(s), self.time);
        self.frames(2);
    }

    /// The BSSIDs in the table's order.
    fn order(&mut self) -> Vec<Mac> {
        let order = self.app.order();
        let v = &self.app.view;
        order
            .iter()
            .map(|&i| v.bss()[v.rows()[i].index].bssid)
            .collect()
    }

    fn probe(&self, name: &str) -> Option<Pos2> {
        self.app
            .probe_points()
            .into_iter()
            .find(|(k, _)| k == name)
            .map(|(_, p)| p)
    }

    fn click(&mut self, p: Pos2) {
        self.step(vec![UiEvent::PointerMoved(p)]);
        let button = |pressed| UiEvent::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.step(vec![button(true)]);
        self.step(vec![button(false)]);
        self.frames(2);
    }
}

#[test]
fn starts_empty_then_shows_the_airspace() {
    let mut r = Rig::new(1360.0, 840.0);
    assert_eq!(r.app.view.status, Status::Starting);
    assert!(r.app.view.rows().is_empty());
    assert!(r.probe("btn:scan").is_some());
    r.snapshot(6_000);
    assert_eq!(r.app.view.status, Status::Running);
    let rows = r.app.view.rows().len();
    assert!(rows > 10, "{rows}");
    // The table drew rows, the ring drew arcs.
    assert!(!r.app.table.row_rects.is_empty());
    let stats = r.app.ring.stats();
    assert!(stats["arcs"].as_u64().unwrap() > 10, "{stats}");
    // Ring probes resolve through the harness resolver.
    let first = r.order()[0];
    let resolver = r.app.harness.as_ref().unwrap().resolver.as_ref().unwrap();
    assert!(resolver(&format!("ap:{first}")).is_some());
    assert!(resolver("ap:0").is_some());
    assert!(resolver("center").is_some());
    // The title never names the network (taskbar, screen shares).
    assert_eq!(r.app.title, "AirRing");
}

#[test]
fn sorts_and_filters() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    r.app.settings.sort = Column::Signal;
    r.app.settings.sort_ascending = false;
    r.frames(1);
    let order = r.order();
    let rssi: Vec<i32> = order
        .iter()
        .map(|m| r.app.view.find(*m).unwrap().rssi_dbm)
        .collect();
    assert!(rssi.windows(2).all(|w| w[0] >= w[1]), "{rssi:?}");

    r.app.settings.band = BandFilter::G2_4;
    r.frames(1);
    let order = r.order();
    assert!(!order.is_empty());
    assert!(
        order
            .iter()
            .all(|m| r.app.view.find(*m).unwrap().band == Band::G2_4)
    );
    assert!(r.app.filtering());

    r.app.settings.band = BandFilter::All;
    let all = r.order().len();
    let ssid = r
        .app
        .view
        .bss()
        .iter()
        .find(|b| !b.hidden)
        .map(|b| b.ssid_or("").to_string())
        .unwrap();
    r.app.search_text = ssid.clone();
    r.frames(1);
    let some = r.order().len();
    assert!(some >= 1 && some < all, "{some} of {all} for {ssid}");
}

#[test]
fn keyboard_selects_pins_and_copies() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let order = r.order();
    r.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(r.app.selected, Some(order[0]));
    r.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(r.app.selected, Some(order[1]));
    r.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(r.app.selected, Some(order[0]));
    // Enter pins, again unpins.
    r.key(Key::Enter, Modifiers::NONE);
    assert!(r.app.settings.is_pinned(order[0]));
    r.key(Key::Enter, Modifiers::NONE);
    assert!(!r.app.settings.is_pinned(order[0]));
    // Ctrl+C copies the BSSID (to the log in script mode).
    r.key(Key::C, Modifiers::COMMAND);
    assert_eq!(r.app.last_copied, Some(order[0].to_string()));
    r.key(Key::Escape, Modifiers::NONE);
    assert_eq!(r.app.selected, None);
}

#[test]
fn menu_actions_hide_label_and_copy() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let order = r.order();
    let m = order[2];
    r.act(Action::Hide(m));
    assert!(!r.order().contains(&m));
    assert_eq!(r.app.view.counts(&r.app.hidden_set()).hidden, 1);
    r.act(Action::UnhideAll);
    assert!(r.order().contains(&m));

    r.app.save_label(m, "Kitchen");
    r.app.search_text = "kitch".into();
    r.frames(1);
    assert_eq!(r.order(), vec![m]);
    r.app.search_text.clear();

    r.act(Action::Copy(CopyWhat::Row, m));
    let row = r.app.last_copied.clone().unwrap();
    assert!(row.contains(&m.to_string()) && row.contains('\t'), "{row}");

    // Pins are bounded.
    for &x in order.iter().take(crate::settings::MAX_PINS) {
        r.act(Action::Pin(x, true));
    }
    r.act(Action::Pin(order[crate::settings::MAX_PINS], true));
    assert_eq!(r.app.settings.pinned.len(), crate::settings::MAX_PINS);
    assert!(r.app.toasts.items.iter().any(|t| t.text.contains('8')));

    // Forget labels and pins (confirmed).
    r.act(Action::AskClearLabels);
    assert!(r.app.confirm.is_some());
    // The modal's first frame is a sizing pass: aim after it settled.
    r.frames(2);
    let ok = r.probe("btn:ok").expect("confirm button");
    r.click(ok);
    assert!(r.app.confirm.is_none());
    assert!(r.app.settings.labels.is_empty() && r.app.settings.pinned.is_empty());
}

#[test]
fn groups_by_network_name() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    r.app.settings.group_by_ssid = true;
    r.frames(1);
    let items = r.app.items();
    let groups: Vec<Vec<u8>> = items
        .iter()
        .filter_map(|i| match i {
            crate::model::Item::Group { key, .. } => Some(key.clone()),
            _ => None,
        })
        .collect();
    assert!(!groups.is_empty());
    let collapsed = items.len();
    r.act(Action::ToggleGroup(groups[0].clone()));
    assert!(r.app.items().len() > collapsed);
}

#[test]
fn status_screens_replace_the_ring() {
    let mut r = Rig::new(1200.0, 760.0);
    r.app.view.apply(Event::ConsentDenied, 0.0);
    r.frames(2);
    let open = r.probe("btn:open-location").expect("open settings button");
    assert!(r.probe("btn:retry").is_some());
    r.click(open);
    assert!(
        r.app.opened_settings,
        "script mode records the Settings page"
    );
    let learn = r.probe("btn:consent-learn").unwrap();
    r.click(learn);
    assert_eq!(r.app.opened_url, Some(crate::platform::CONSENT_DOC_URL));

    r.app.view.apply(Event::NoAdapter, 0.0);
    r.frames(2);
    assert_eq!(r.app.view.status, Status::NoAdapter);
    assert!(r.probe("btn:retry").is_some());
    assert!(r.probe("btn:open-location").is_none());

    // A snapshot brings the ring back.
    r.snapshot(6_000);
    assert!(r.probe("btn:retry").is_none());
    assert!(!r.app.table.row_rects.is_empty());
}

#[test]
fn every_screen_renders_in_both_languages_and_themes() {
    for (lang, theme) in [
        (LangPref::En, ThemePref::Light),
        (LangPref::Uk, ThemePref::Dark),
    ] {
        let mut r = Rig::new(900.0, 600.0);
        r.app.settings.language = lang;
        r.app.settings.theme = theme;
        r.frames(2);
        r.snapshot(6_000);
        for mode in ColorMode::ALL {
            r.app.settings.color_mode = mode;
            r.frames(1);
        }
        r.app.settings.group_by_ssid = true;
        r.app.settings.advice_panel = false;
        r.app.settings.history_panel = false;
        r.frames(2);
        r.app.view.apply(Event::Note(Note::ScanTimedOut), 0.0);
        r.app.view.apply(Event::AdapterGone, 0.0);
        r.frames(2);
        r.app.view.apply(Event::ConsentDenied, 0.0);
        r.frames(2);
        // Dialogs.
        r.act(Action::ShowSupport);
        r.act(Action::ShowAbout);
        assert!(r.app.support.open && r.app.about_open);
    }
}

#[test]
fn settings_popup_and_export() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let gear = r.probe("btn:settings").unwrap();
    r.click(gear);
    assert!(r.app.settings_edit.open);
    let lang = r.probe("btn:lang-uk").expect("language choice");
    r.click(lang);
    assert_eq!(r.app.settings.language, LangPref::Uk);

    let csv = r.app.export_text(ExportFormat::Csv);
    let lines = csv.lines().count();
    assert_eq!(lines, r.order().len() + 1, "header + rows");
    let json = r.app.export_text(ExportFormat::Json);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v.is_object());
    assert!(
        r.app
            .export_name(ExportFormat::Json)
            .starts_with("airring-")
    );
}

#[test]
fn turning_a_column_on_widens_the_table() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let before = r.app.settings.table_width;
    // Load is off by default and would not fit at the default width.
    assert!(!r.app.settings.column_visible(Column::Load));
    r.app.settings.set_column(Column::Load, true);
    r.frames(3);
    let after = r.app.settings.table_width;
    assert!(after > before, "{before} -> {after}");
    // The ring keeps its least width beside the table.
    assert!(r.app.ring_rect.width() >= super::RING_MIN - 1.0);
    // The width stays (no new request without a new column).
    r.frames(3);
    assert_eq!(r.app.settings.table_width, after);
    assert!(r.app.table.want_width.is_none());
}

#[test]
fn a_small_window_keeps_the_panel_widths() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let (left, table) = (r.app.settings.left_width, r.app.settings.table_width);
    assert_eq!((left, table), (248.0, crate::settings::TABLE_DEFAULT));
    // The smallest window narrows both panels...
    r.size = vec2(820.0, 560.0);
    r.frames(3);
    assert!(r.app.panel_w.0 < left && r.app.panel_w.1 < table);
    // ...without forgetting the user's widths, and they come back.
    assert_eq!(
        (r.app.settings.left_width, r.app.settings.table_width),
        (left, table)
    );
    r.size = vec2(1360.0, 840.0);
    r.frames(3);
    assert_eq!(r.app.panel_w, (left, table));
    r.frames(2);
    assert_eq!(r.app.panel_w, (left, table));
}

#[test]
fn the_smallest_window_keeps_a_usable_ring() {
    for lang in ["en", "uk"] {
        let mut r = Rig::new(820.0, 560.0);
        r.app.settings.language = if lang == "uk" {
            LangPref::Uk
        } else {
            LangPref::En
        };
        r.snapshot(6_000);
        r.frames(3);
        // The panels yield first: the ring keeps a usable outer radius
        // with its scales.
        let geo = crate::ring::Geometry::new(r.app.ring_rect);
        assert!(geo.r_out >= RING_R_MIN - 0.5, "{lang}: {geo:?}");
        assert!(geo.scale, "{lang}");
        assert!(r.app.panel_w.0 >= LEFT_NARROW - 0.5, "{:?}", r.app.panel_w);
        assert!(r.app.panel_w.1 >= TABLE_NARROW - 0.5, "{:?}", r.app.panel_w);
        assert!(r.app.panel_h >= *crate::settings::HISTORY_HEIGHT.start() - 0.5);
        // The table still shows the name, the channel and the signal.
        let cols: Vec<_> = crate::ap_table::layout(&r.app.settings, r.app.panel_w.1 - 20.0)
            .into_iter()
            .map(|c| c.0)
            .collect();
        for c in [Column::Ssid, Column::Channel, Column::Signal] {
            assert!(cols.contains(&c), "{c:?} {cols:?}");
        }
        let total: f32 = crate::ap_table::layout(&r.app.settings, r.app.panel_w.1 - 20.0)
            .iter()
            .map(|c| c.1)
            .sum();
        assert!(total <= r.app.panel_w.1 - 20.0 + 0.5, "{total}");
        // The preferences stay for a larger window.
        assert_eq!(r.app.settings.left_width, 248.0);
        assert_eq!(r.app.settings.table_width, crate::settings::TABLE_DEFAULT);
        assert_eq!(
            r.app.settings.history_height,
            crate::settings::HISTORY_DEFAULT
        );
        // The default window keeps its layout: the table at 600 pt and a
        // ring of 230 pt.
        r.size = vec2(1360.0, 840.0);
        r.frames(3);
        assert_eq!(r.app.panel_w.1, crate::settings::TABLE_DEFAULT);
        let geo = crate::ring::Geometry::new(r.app.ring_rect);
        assert!((geo.r_out - 230.0).abs() < 1.0, "{geo:?}");
    }
}

#[test]
fn an_empty_filter_exports_nothing() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    r.app.search_text = "no such network".into();
    r.frames(1);
    assert!(r.order().is_empty());
    r.act(Action::Export(ExportFormat::Csv));
    assert!(r.app.last_export.is_none());
    let nothing = r.app.tr().s.toast_nothing_to_export;
    assert!(r.app.toasts.items.iter().any(|t| t.text == nothing));
}

#[test]
fn history_follows_the_connected_and_pinned() {
    let mut r = Rig::new(1360.0, 840.0);
    for t in [2_000, 7_000, 12_000, 17_000] {
        r.snapshot(t);
    }
    let pinned = r.order()[3];
    r.act(Action::Pin(pinned, true));
    let series = r.app.history_series(false);
    assert!(series.iter().any(|s| s.connected));
    assert!(series.iter().any(|s| s.bssid == pinned));
    assert!(r.probe("btn:history").is_some());
    // Hiding the panel.
    r.app.settings.history_panel = false;
    r.frames(2);
    assert!(r.probe("btn:history").is_none());
}

#[test]
fn harness_commands_drive_the_app() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    let h = crate::harness::Harness::parse(
        "color security; band 5; set sort signal desc; select 0; pin 1; label 1 Hall; \
         panel advice off; set column vendor off; set stale 120",
    )
    .unwrap();
    r.app.harness = Some(h);
    for _ in 0..20 {
        r.hooked_frame();
    }
    let st = &r.app.settings;
    assert_eq!(st.color_mode, ColorMode::Security);
    assert_eq!(st.band, BandFilter::G5);
    assert_eq!(st.sort, Column::Signal);
    assert!(!st.sort_ascending);
    assert!(!st.advice_panel);
    assert!(!st.column_visible(Column::Vendor));
    assert_eq!(st.stale_s, 120);
    assert_eq!(st.pinned.len(), 1);
    assert_eq!(st.labels.len(), 1);
    assert!(r.app.selected.is_some());
    let errors = &r.app.harness.as_ref().unwrap().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let log = r.app.state_json(&r.ctx.clone());
    assert_eq!(log["filter"]["band"], "5");
}

#[test]
fn the_demo_loop_delivers_a_snapshot() {
    // The real (simulated) scan loop, on the wall clock: the first
    // snapshot arrives within a few seconds.
    let mut r = Rig::with(
        1000.0,
        700.0,
        Options {
            demo: Some(DemoMode::Normal),
            script: Some("wait 600".into()),
            keep_state: false,
            no_monitor: false,
            live: false,
        },
    );
    let started = std::time::Instant::now();
    while r.app.view.snapshots == 0 && started.elapsed().as_secs() < 15 {
        r.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(r.app.view.snapshots > 0, "no snapshot");
    assert_eq!(r.app.view.interfaces.len(), 2);
    // Pause and resume go through the loop.
    r.act(Action::TogglePause);
    let started = std::time::Instant::now();
    while !r.app.view.paused && started.elapsed().as_secs() < 5 {
        r.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(r.app.view.paused);
    // Restart in another demo state.
    r.app.restart_demo(&r.ctx.clone(), DemoMode::ConsentDenied);
    let started = std::time::Instant::now();
    while r.app.view.status != Status::ConsentDenied && started.elapsed().as_secs() < 10 {
        r.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(r.app.view.status, Status::ConsentDenied);
}

/// A snapshot of `obs` merged like the engine does (`connected`: the
/// adapter reports a connection to the entry marked connected, if any).
fn snapshot_of(
    seq: u64,
    t_ms: u64,
    obs: &[airring_core::bss::Observation],
) -> std::sync::Arc<airring_engine::Snapshot> {
    let mut set = airring_core::bss::BssSet::new();
    set.merge(obs, t_ms);
    let bss: Vec<airring_core::bss::Bss> = set.iter().cloned().collect();
    let connected = bss.iter().find(|b| b.connected).map(|b| b.bssid.0);
    let advice = airring_core::advice::advise(bss.iter().filter(|b| !b.stale), connected.map(Mac));
    std::sync::Arc::new(airring_engine::Snapshot {
        seq,
        at_ms: t_ms,
        iface: iface("a"),
        stale: bss.iter().map(|b| b.stale).collect(),
        bss,
        connection: connected.map(|c| airring_engine::ConnInfo {
            ssid: None,
            bssid: c,
            signal_quality: 80,
            rssi_dbm: None,
            rx_rate_kbps: 0,
            tx_rate_kbps: 0,
            phy: String::new(),
            auth: String::new(),
            cipher: String::new(),
        }),
        connected_bssid: connected,
        advice,
        scan: airring_engine::ScanWait::Completed,
        from_cache: false,
    })
}

/// SSIDs a hostile or broken transmitter may send.
fn odd_ssids() -> Vec<Vec<u8>> {
    vec![
        Vec::new(),
        vec![0; 8],
        vec![0xFF, 0xFE, b'x', 0xC3],
        "\u{202E}evil\u{202C}name".as_bytes().to_vec(),
        "Довга-назва-мережі-на-32-бай".as_bytes().to_vec(),
        b"WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW".to_vec(),
        "\u{200B}\u{200B}".as_bytes().to_vec(),
        b"  \t\n ".to_vec(),
        "😀😀😀😀😀😀😀😀".as_bytes().to_vec(),
        b"=cmd|' /C calc'!A0".to_vec(),
    ]
}

/// Runs a few frames in every layout that matters: the default and the
/// smallest window, grouped, both languages, the panels on and off.
fn render_everywhere(r: &mut Rig) {
    for (w, h) in [(1360.0, 840.0), (820.0, 560.0)] {
        r.size = vec2(w, h);
        for lang in [LangPref::En, LangPref::Uk] {
            r.app.settings.language = lang;
            for group in [false, true] {
                r.app.settings.group_by_ssid = group;
                r.frames(2);
            }
        }
        r.app.settings.left_panel = false;
        r.app.settings.history_panel = false;
        r.frames(2);
        r.app.settings.left_panel = true;
        r.app.settings.history_panel = true;
    }
    r.size = vec2(1360.0, 840.0);
    r.frames(1);
}

#[test]
fn odd_and_crowded_airspaces_render() {
    let air = airring_core::synth::demo_airspace(crate::model::DEMO_SEED);
    let base = air.observations(6_000);
    assert!(!base.is_empty());
    let ssids = odd_ssids();
    // 500 access points, odd names among them, no connection.
    let crowd: Vec<_> = (0..500u32)
        .map(|k| {
            let mut o = base[k as usize % base.len()].clone();
            o.bssid = [0x02, 0xAA, 0, 0, (k >> 8) as u8, k as u8];
            o.connected = false;
            if k % 7 == 0 {
                o.ssid = ssids[(k as usize / 7) % ssids.len()].clone();
            }
            o
        })
        .collect();
    let mut r = Rig::new(1360.0, 840.0);
    r.app.view.apply(
        Event::Started {
            interfaces: vec![iface("a")],
            active: iface("a"),
        },
        r.time,
    );
    r.app
        .view
        .apply(Event::Snapshot(snapshot_of(1, 6_000, &crowd)), r.time);
    r.frames(2);
    assert_eq!(r.app.view.rows().len(), 500);
    assert!(r.app.view.connected().is_none());
    render_everywhere(&mut r);
    // Every name the table and the ring show is single-line and safe.
    for b in r.app.view.bss() {
        let name = b.ssid_or("‹hidden›");
        assert!(
            !name
                .chars()
                .any(|c| c.is_control() || ('\u{202A}'..='\u{202E}').contains(&c)),
            "{name:?}"
        );
        assert!(name.chars().count() <= airring_core::text::SSID_MAX_CHARS);
    }
    // A selection and a search over the odd names.
    let odd = r.app.view.bss()[0].bssid;
    r.act(Action::Select(Some(odd)));
    r.app.search_text = "evil".into();
    r.frames(2);
    assert!(
        !r.app.order().is_empty(),
        "the bidi override is gone, the name stays"
    );
    r.app.search_text.clear();
    // Everything hidden: an empty ring and table, no panic.
    r.snapshot(6_000);
    let all: Vec<Mac> = r.app.view.bss().iter().map(|b| b.bssid).collect();
    assert!(all.len() < crate::settings::MAX_HIDDEN);
    for m in all {
        r.app.settings.hide(m);
    }
    r.app.prefs_serial += 1;
    render_everywhere(&mut r);
    assert!(r.app.order().is_empty());
    // Nothing heard at all.
    r.app
        .view
        .apply(Event::Snapshot(snapshot_of(2, 12_000, &[])), r.time);
    render_everywhere(&mut r);
    assert!(r.app.view.rows().is_empty());
}

/// The engine's cap on the merged set (`core::bss::DEFAULT_MAX_ENTRIES`,
/// 1024): a full set renders, and in a release build (`cargo test
/// --release`) a snapshot's frame (the ring's mesh rebuilt) and a resting
/// frame stay within budget, for a user (no harness) and for a scripted
/// run (the ring's probe points, cached between frames). Prints the
/// timings.
#[test]
fn a_full_set_of_access_points_stays_fast() {
    let air = airring_core::synth::demo_airspace(crate::model::DEMO_SEED);
    let base = air.observations(6_000);
    let n = airring_core::bss::DEFAULT_MAX_ENTRIES as u32;
    let crowd = |t_rssi: i32| -> Vec<_> {
        (0..n)
            .map(|k| {
                let mut o = base[k as usize % base.len()].clone();
                o.bssid = [0x02, 0xBB, 0, 0, (k >> 8) as u8, k as u8];
                o.connected = k == 0;
                o.rssi_dbm = (o.rssi_dbm - (k % 23) as i32 + t_rssi).clamp(-94, -30);
                o
            })
            .collect()
    };
    for scripted in [false, true] {
        let mut r = if scripted {
            Rig::new(1360.0, 840.0)
        } else {
            Rig::with(
                1360.0,
                840.0,
                Options {
                    demo: Some(DemoMode::Normal),
                    script: None,
                    keep_state: false,
                    no_monitor: true,
                    live: false,
                },
            )
        };
        r.app.view.apply(
            Event::Started {
                interfaces: vec![iface("a")],
                active: iface("a"),
            },
            r.time,
        );
        let mut snap_ms = Vec::new();
        let mut rest_ms = Vec::new();
        for round in 0..4u64 {
            let obs = crowd(round as i32 % 3 - 1);
            r.app.view.apply(
                Event::Snapshot(snapshot_of(round + 1, 6_000 + round * 2_000, &obs)),
                r.time,
            );
            let t = std::time::Instant::now();
            r.frames(1);
            snap_ms.push(t.elapsed().as_secs_f64() * 1e3);
            // Past the eases and the 0.6 s scan pulse: resting frames.
            r.frames(8);
            let t = std::time::Instant::now();
            r.frames(5);
            rest_ms.push(t.elapsed().as_secs_f64() * 1e3 / 5.0);
        }
        assert_eq!(r.app.view.rows().len(), n as usize);
        let stats = r.app.ring.stats();
        assert!(
            stats["arcs"].as_u64().unwrap_or(0) >= u64::from(n),
            "{stats}"
        );
        if let Some(h) = &r.app.harness {
            let resolve = h.resolver.as_ref().expect("ring probes");
            assert!(resolve("ap:0").is_some() && resolve("ap:1023").is_some());
        }
        eprintln!(
            "{n} access points, scripted {scripted}: snapshot frame {snap_ms:.1?} ms, \
             resting frame {rest_ms:.1?} ms, mesh {:.1} ms",
            stats["mesh_ms"].as_f64().unwrap_or(0.0)
        );
        render_everywhere(&mut r);
        if !cfg!(debug_assertions) {
            // A snapshot comes every 2 s at most; a frame of 150 ms after
            // it is a hitch, not a freeze. Resting frames stay smooth.
            let worst = snap_ms.iter().skip(1).copied().fold(0.0, f64::max);
            let rest = rest_ms.iter().copied().fold(0.0, f64::max);
            assert!(worst < 150.0, "snapshot frame {worst:.1} ms");
            assert!(rest < 16.0, "resting frame {rest:.1} ms");
        }
    }
}

#[test]
fn the_toolbar_fits_the_smallest_window() {
    for lang in [LangPref::En, LangPref::Uk] {
        for (w, many) in [
            (820.0, true),
            (1000.0, false),
            (1360.0, true),
            (1100.0, true),
        ] {
            let mut r = Rig::new(w, 600.0);
            r.app.settings.language = lang;
            r.app.settings.six_ghz = crate::settings::SixGhz::Always;
            r.snapshot(6_000);
            if !many {
                r.app.view.interfaces.truncate(1);
            }
            r.frames(2);
            let rect = |name: &str| {
                r.app
                    .probes
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, r)| *r)
                    .or_else(|| {
                        r.app
                            .ui_probes
                            .iter()
                            .find(|(k, _)| k == name)
                            .map(|(_, r)| *r)
                    })
            };
            let search = rect("search").expect("search box");
            let last_band = rect("band-3").expect("the 6 GHz chip");
            let colors = rect("colors-0")
                .or_else(|| rect("colors"))
                .expect("color mode");
            let ctx = format!("{lang:?} {w}");
            assert!(
                last_band.right() <= search.left() - 4.0,
                "{ctx}: {last_band:?} {search:?}"
            );
            assert!(search.right() <= colors.left(), "{ctx}");
            // Windows' Segoe UI is wider than the Linux fallback font: at
            // the 820 pt minimum the box measured ~130 pt there, which still
            // shows the placeholder, so the bound leaves room for that.
            assert!(search.width() >= 120.0, "{ctx}: {search:?}");
            assert!(rect("settings").unwrap().right() <= w, "{ctx}");
            // The ring keeps its room beside the table (at the smallest
            // window the left panel and the table are at their minimum).
            assert!(
                r.app.ring_rect.width() >= 235.0,
                "{ctx}: {:?}",
                r.app.ring_rect
            );
        }
    }
}

#[test]
fn a_demo_run_keeps_the_real_pins_and_adapter() {
    let mut r = Rig::new(1360.0, 840.0);
    r.app.loaded.pinned = vec!["00:11:22:33:44:55".into()];
    r.app.loaded.interface = Some("0000-real".into());
    r.app.settings = r.app.loaded.clone();
    r.snapshot(6_000);
    let demo_ap = r.order()[0];
    r.act(Action::Pin(demo_ap, true));
    r.app.settings.interface = Some("a1e0c0de".into());
    r.app.settings.language = LangPref::Uk;
    let saved = r.app.settings_to_save();
    assert_eq!(saved.pinned, vec!["00:11:22:33:44:55".to_string()]);
    assert_eq!(saved.interface.as_deref(), Some("0000-real"));
    // Other choices made in the demo are kept.
    assert_eq!(saved.language, LangPref::Uk);
    // A real run saves its pins.
    r.app.demo = None;
    assert_eq!(r.app.settings_to_save().pinned.len(), 2);
}

#[test]
fn a_live_log_names_no_access_point() {
    // `--live` (no `--demo`, no loop here: the events come from the test):
    // the harness log keeps counts and states but no BSSID, label, copied
    // text or window title.
    let mut r = Rig::with(
        1360.0,
        840.0,
        Options {
            demo: None,
            script: Some("wait 600".into()),
            keep_state: false,
            no_monitor: true,
            live: true,
        },
    );
    r.snapshot(10_000);
    let bssids: Vec<String> = r
        .app
        .view
        .bss()
        .iter()
        .map(|b| b.bssid.to_string())
        .collect();
    assert!(!bssids.is_empty());
    let first = r.app.view.bss()[0].bssid;
    r.act(Action::Select(Some(first)));
    r.act(Action::Copy(CopyWhat::Row, first));
    let log = r.app.state_json(&r.ctx.clone());
    assert_eq!(log["live"], true);
    assert_eq!(log["order"], serde_json::json!(r.app.order().len()));
    assert_eq!(log["selected"]["bssid"], "<redacted>");
    assert_eq!(log["clipboard"], "<redacted>");
    assert!(log["counts"]["aps"].as_u64().unwrap() > 0);
    let text = log.to_string();
    for b in &bssids {
        let at = text
            .find(b.as_str())
            .map(|i| &text[i.saturating_sub(120)..i]);
        assert!(at.is_none(), "{b} in the live log: {at:?}");
    }
    for b in r.app.view.bss() {
        if let Some(name) = b.ssid_display.as_deref().filter(|n| n.len() > 3) {
            assert!(!text.contains(name), "{name} in the live log");
        }
    }
}
