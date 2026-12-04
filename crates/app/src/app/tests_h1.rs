//! Whole-frame tests of the history graph, the advice card and the M2
//! follow-ups (title, default table, interval), headless like `tests.rs`
//! (they also run on the Windows host, where the UI font is Segoe UI).

use std::sync::Arc;

use airring_core::Mac;
use airring_core::advice::Verdict;
use airring_engine::{Event, Snapshot};
use eframe::egui::{self, Context, Event as UiEvent, Modifiers, Pos2, RawInput, Rect, vec2};

use super::{App, DemoMode, Options};
use crate::actions::Action;
use crate::model::tests::{demo_snapshot, iface};
use crate::settings::{self, Column};

/// An `App` without a scan loop in a window of `size` points.
struct Rig {
    ctx: Context,
    app: App,
    frame: eframe::Frame,
    size: egui::Vec2,
    time: f64,
    seq: u64,
}

impl Rig {
    fn new(w: f32, h: f32) -> Rig {
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = App::new(
            &cc,
            Options {
                demo: Some(DemoMode::Normal),
                script: Some("wait 600".into()),
                keep_state: false,
                no_monitor: true,
                live: false,
            },
        );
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

    fn step(&mut self, events: Vec<UiEvent>) {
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
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.step(Vec::new());
        }
    }

    fn apply(&mut self, s: Arc<Snapshot>) {
        if self.app.view.active.is_none() {
            self.app.view.apply(
                Event::Started {
                    interfaces: vec![iface("a")],
                    active: iface("a"),
                },
                self.time,
            );
        }
        self.app.view.apply(Event::Snapshot(s), self.time);
        self.frames(2);
    }

    /// The demo airspace at `t_ms`.
    fn snapshot(&mut self, t_ms: u64) {
        self.seq += 1;
        let s = demo_snapshot(self.seq, t_ms);
        self.apply(s);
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

    /// The BSSIDs of the table's order.
    fn order(&mut self) -> Vec<Mac> {
        let order = self.app.order();
        let v = &self.app.view;
        order
            .iter()
            .map(|&i| v.bss()[v.rows()[i].index].bssid)
            .collect()
    }
}

/// The demo snapshot without a connection.
fn unconnected(seq: u64, t_ms: u64) -> Arc<Snapshot> {
    let s = demo_snapshot(seq, t_ms);
    let mut s = Snapshot::clone(&s);
    for b in &mut s.bss {
        b.connected = false;
    }
    s.connection = None;
    s.connected_bssid = None;
    s.advice = airring_core::advice::advise(s.bss.iter().filter(|b| !b.stale), None);
    Arc::new(s)
}

#[test]
fn the_default_window_balances_the_ring_and_the_table() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    assert_eq!(r.app.settings.table_width, settings::TABLE_DEFAULT);
    assert_eq!(r.app.panel_w.1, settings::TABLE_DEFAULT);
    let shown = r.app.table.shown_columns().to_vec();
    for c in [
        Column::Ssid,
        Column::Channel,
        Column::Width,
        Column::Signal,
        Column::Security,
    ] {
        assert!(shown.contains(&c), "{c:?} missing: {shown:?}");
    }
    // The ring is the larger part: wide enough for its channel scale and
    // the level scale.
    assert!(r.app.ring_rect.width() >= 480.0, "{:?}", r.app.ring_rect);
    let geo = crate::ring::Geometry::new(r.app.ring_rect);
    assert!(geo.scale && geo.r_out >= 200.0, "{geo:?}");
    // Every header title fits its column in this font (Segoe UI on the
    // Windows host), the sort arrow included; measured on a table wide
    // enough for the eight descriptive columns.
    let widths = crate::ap_table::layout(&r.app.settings, settings::TABLE_DEFAULT + 200.0 - 20.0);
    let mut bad = Vec::new();
    for lang in [crate::settings::LangPref::En, crate::settings::LangPref::Uk] {
        r.app.settings.language = lang;
        r.frames(1);
        let tr = r.app.tr();
        for &(c, w) in &widths {
            let g = r.ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    crate::ap_table::title(tr, c).to_string(),
                    crate::theme::semibold(12.0),
                    egui::Color32::WHITE,
                )
            });
            // Padding and the sort arrow (right-aligned: arrow inside on
            // the right, text 22 pt from the edge).
            let need = g.size().x + if c == Column::Channel { 24.0 } else { 22.0 };
            if need > w + 0.5 {
                bad.push(format!("{lang:?} {c:?}: {need:.1} > {w}"));
            }
        }
    }
    // The widest values of the fixed-width cells fit too.
    let mono = r.ctx.fonts_mut(|f| {
        f.layout_no_wrap(
            "DD:DD:DD:DD:DD:DD".into(),
            egui::FontId::monospace(12.0),
            egui::Color32::WHITE,
        )
    });
    let bssid_w = widths.iter().find(|c| c.0 == Column::Bssid).unwrap().1;
    if mono.size().x + 10.0 > bssid_w {
        bad.push(format!("BSSID value {} > {bssid_w}", mono.size().x + 10.0));
    }
    for lang in [airring_core::Lang::En, airring_core::Lang::Uk] {
        // −99 dBm: the widest level adapters report in practice.
        let dbm = crate::i18n::Tr::new(lang).dbm(-99);
        let g = r.ctx.fonts_mut(|f| {
            f.layout_no_wrap(dbm, egui::FontId::proportional(12.5), egui::Color32::WHITE)
        });
        let need = 8.0 + crate::ap_table::SIGNAL_BAR_W + 8.0 + g.size().x + 1.0;
        let w = widths.iter().find(|c| c.0 == Column::Signal).unwrap().1;
        if need > w {
            bad.push(format!("{lang:?} signal value {need} > {w}"));
        }
    }
    // The longest short security name and the randomized-address vendor
    // fit the text room of their cells (8 pt in, 2 pt out).
    for lang in [airring_core::Lang::En, airring_core::Lang::Uk] {
        let tr = crate::i18n::Tr::new(lang);
        for (c, v) in [
            (Column::Security, "WPA2/WPA3"),
            (Column::Vendor, tr.s.randomized),
        ] {
            let g = r.ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    v.into(),
                    egui::FontId::proportional(13.0),
                    egui::Color32::WHITE,
                )
            });
            let w = widths.iter().find(|x| x.0 == c).unwrap().1;
            if g.size().x > w - 10.0 {
                bad.push(format!(
                    "{lang:?} {c:?} value {v}: {} > {}",
                    g.size().x,
                    w - 10.0
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
    // The smallest window still works (columns step aside).
    r.size = vec2(820.0, 560.0);
    r.frames(3);
    assert!(r.app.table.shown_columns().contains(&Column::Signal));
}

#[test]
fn the_title_is_just_the_app_name_and_the_interval_is_5_s() {
    let mut r = Rig::new(1360.0, 840.0);
    r.snapshot(6_000);
    assert!(r.app.view.connected().is_some());
    assert_eq!(r.app.title, "AirRing");
    assert_eq!(r.app.settings.interval_s, 5);
    assert!(r.probe("btn:interval-1").is_some() || r.probe("btn:interval").is_none());
}

#[test]
fn history_shows_pins_the_selection_and_walk_mode() {
    let mut r = Rig::new(1360.0, 840.0);
    for t in (0..12).map(|i| 2_000 + i * 5_000) {
        r.snapshot(t);
    }
    let own = r.app.view.connected_bssid();
    let order: Vec<Mac> = r.order().into_iter().filter(|m| Some(*m) != own).collect();
    let pins = [order[2], order[4], order[6]];
    for m in pins {
        r.act(Action::Pin(m, true));
    }
    // Connected + 3 pins, plus the selection.
    let sel = order[8];
    r.act(Action::Select(Some(sel)));
    let series = r.app.history_series(false);
    assert_eq!(series.len(), 5, "{series:?}");
    assert!(series[0].connected);
    assert!(series.iter().any(|s| s.bssid == sel && !s.pinned));
    // Distinct colors.
    for (i, a) in series.iter().enumerate() {
        assert!(series[..i].iter().all(|b| b.color != a.color), "{i}");
    }
    // Every line has a legend chip; ✕ unpins, the pin pins the selection.
    for s in &series {
        assert!(
            r.probe(&format!("btn:history:{}", s.bssid)).is_some(),
            "{}",
            s.name
        );
    }
    let x = r
        .probe(&format!("btn:history:{}:unpin", pins[0]))
        .expect("unpin");
    r.click(x);
    assert!(!r.app.settings.is_pinned(pins[0]));
    let p = r.probe(&format!("btn:history:{sel}:pin")).expect("pin");
    r.click(p);
    assert!(r.app.settings.is_pinned(sel));
    // A click on a chip selects its line.
    let c = r.probe(&format!("btn:history:{}", pins[1])).unwrap();
    r.click(c);
    assert_eq!(r.app.selected, Some(pins[1]));
    // Walk mode through the header toggle, persisted in the settings.
    let w = r.probe("btn:history-walk").expect("walk toggle");
    r.click(w);
    assert!(r.app.settings.history_walk);
    r.frames(2);
    // Hovering the plot: a line under the pointer is reported.
    let plot = r
        .app
        .probes
        .iter()
        .find(|(k, _)| *k == "history")
        .map(|(_, rect)| *rect)
        .unwrap();
    for k in 0..40 {
        let p = plot.left_top() + vec2(plot.width() * (0.5 + k as f32 / 100.0), 40.0);
        r.step(vec![UiEvent::PointerMoved(p)]);
    }
    r.frames(1);
    // The smallest window with every panel draws without trouble.
    r.size = vec2(820.0, 560.0);
    r.frames(3);
    assert!(r.probe("btn:history").is_some());
}

#[test]
fn history_without_lines_and_with_one() {
    let mut r = Rig::new(1360.0, 840.0);
    // No snapshot yet: the waiting text, no chips.
    r.frames(2);
    assert!(r.app.history_series(false).is_empty());
    // Not connected, nothing pinned: no lines.
    r.apply(unconnected(1, 6_000));
    assert!(r.app.history_series(false).is_empty());
    assert!(r.probe("btn:history").is_some());
    // One pinned line.
    let m = r.order()[0];
    r.act(Action::Pin(m, true));
    r.apply(unconnected(2, 11_000));
    let series = r.app.history_series(true);
    assert_eq!(series.len(), 1);
    assert!(r.probe(&format!("btn:history:{m}")).is_some());
}

#[test]
fn advice_card_without_a_connection() {
    let mut r = Rig::new(1360.0, 840.0);
    r.apply(unconnected(1, 6_000));
    let snap = r.app.view.snapshot().unwrap();
    assert_eq!(snap.advice.verdict, Verdict::NotConnected);
    for p in ["advice-2.4-0", "advice-5-0", "advice-more-5"] {
        assert!(r.probe(&format!("btn:{p}")).is_some(), "{p}");
    }
    // "Show all" opens every option of the band (the alternative plan
    // included: the demo has a network on 13).
    let more = r.probe("btn:advice-more-2.4").expect("show all");
    assert!(r.probe("btn:advice-2.4-5").is_none());
    r.click(more);
    assert!(r.probe("btn:advice-2.4-5").is_some());
    // Hovering a line reports the candidate for the ring.
    let p = r.probe("btn:advice-2.4-0").unwrap();
    r.step(vec![UiEvent::PointerMoved(p)]);
    r.frames(1);
    assert!(r.app.advice_hover.is_some());
}

impl Rig {
    fn act(&mut self, a: Action) {
        self.app.actions.push(a);
        self.frames(2);
    }
}
