//! Test-harness glue: applying [`AppCmd`]s, the probe points scripts aim
//! at, and the JSON state dump (`log <file>`).
//!
//! The dump describes the demo airspace only in aggregates and BSSIDs of
//! the simulator. A `--live` run (the real adapter) gets a redacted dump:
//! counts, states and timings, but no BSSID, network name, label, copied
//! text or window title, so the log of a real airspace can be kept.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use airring_core::Mac;
use eframe::egui::{Context, Pos2, ViewportCommand};

use super::{App, DemoMode};
use crate::actions::Action;
use crate::harness::{self, AppCmd, Target};
use crate::settings::{Column, LangPref, SixGhz, ThemePref};
use crate::theme;

/// What a `--live` log shows instead of a BSSID, a name or copied text.
const REDACTED: &str = "<redacted>";

impl App {
    /// The BSSID a harness target names (`n` = row in the table's order).
    fn target_mac(&mut self, t: &Target) -> Option<Mac> {
        match t {
            Target::Bssid(m) => Some(*m),
            Target::Row(n) => {
                let order = self.order();
                let i = *order.get(*n)?;
                let row = self.view.rows().get(i)?;
                self.view.bss().get(row.index).map(|b| b.bssid)
            }
        }
    }

    pub(super) fn run_harness_cmds(&mut self, ctx: &Context) {
        let Some(h) = &mut self.harness else { return };
        let cmds = h.take_app_cmds();
        let pending = Arc::clone(&h.shots_pending);
        for cmd in cmds {
            match cmd {
                AppCmd::Resize(v) => ctx.send_viewport_cmd(ViewportCommand::InnerSize(v)),
                AppCmd::Shot(path) => {
                    let pending = Arc::clone(&pending);
                    let ctx2 = ctx.clone();
                    ctx.request_screenshot(move |img| {
                        if let Err(e) = harness::save_png(&path, &img) {
                            eprintln!("[airring] screenshot {} failed: {e}", path.display());
                        }
                        pending.fetch_sub(1, Ordering::AcqRel);
                        ctx2.request_repaint();
                    });
                }
                AppCmd::Lang(l) => {
                    self.settings.language = match l.as_str() {
                        "uk" => LangPref::Uk,
                        "en" => LangPref::En,
                        _ => LangPref::Auto,
                    }
                }
                AppCmd::Theme(t) => {
                    self.settings.theme = match t.as_str() {
                        "light" => ThemePref::Light,
                        "dark" => ThemePref::Dark,
                        _ => ThemePref::System,
                    };
                    theme::apply_theme_pref(ctx, self.settings.theme);
                }
                AppCmd::Color(c) => self.settings.color_mode = c,
                AppCmd::Band(b) => self.settings.band = b,
                AppCmd::Filter(t) => self.search_text = t,
                AppCmd::Select(t) => match t {
                    None => self.actions.push(Action::Select(None)),
                    Some(t) => match self.target_mac(&t) {
                        Some(m) => self.actions.push(Action::Select(Some(m))),
                        None => self.harness_error(format!("select: no access point {t:?}")),
                    },
                },
                AppCmd::Pause(p) => {
                    if p.is_none_or(|on| on != self.view.paused) {
                        self.actions.push(Action::TogglePause);
                    }
                }
                AppCmd::Scan => self.actions.push(Action::ScanNow),
                AppCmd::Pin(t, on) => match self.target_mac(&t) {
                    Some(m) => self.actions.push(Action::Pin(m, on)),
                    None => self.harness_error(format!("pin: no access point {t:?}")),
                },
                AppCmd::Label(t, text) => match self.target_mac(&t) {
                    Some(m) => self.save_label(m, text.as_deref().unwrap_or("")),
                    None => self.harness_error(format!("label: no access point {t:?}")),
                },
                AppCmd::Hide(t) => match self.target_mac(&t) {
                    Some(m) => self.actions.push(Action::Hide(m)),
                    None => self.harness_error(format!("hide: no access point {t:?}")),
                },
                AppCmd::UnhideAll => self.actions.push(Action::UnhideAll),
                AppCmd::Export(p) => self.export_to(&p),
                AppCmd::Panel(p, on) => match p.as_str() {
                    "left" => self.settings.left_panel = on,
                    "table" => self.settings.right_panel = on,
                    "history" => self.settings.history_panel = on,
                    "advice" => self.settings.advice_panel = on,
                    _ => self.harness_error(format!("panel: {p}?")),
                },
                AppCmd::Set(k, v) => self.harness_set(&k, &v),
                AppCmd::Sim(state) => match DemoMode::from_key(&state) {
                    Some(mode) if self.demo() => self.restart_demo(ctx, mode),
                    Some(_) => self.harness_error("sim: only with --demo".into()),
                    None => self.harness_error(format!("sim: {state}?")),
                },
                AppCmd::Log(path) => {
                    let v = self.state_json(ctx);
                    let text = serde_json::to_string_pretty(&v).unwrap_or_default();
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if let Err(e) = std::fs::write(&path, text) {
                        eprintln!("[airring] log {} failed: {e}", path.display());
                    }
                }
                AppCmd::IdleStart => {
                    self.idle = Some(super::IdleWindow {
                        start_frame: self.frames.count,
                        start_cpu: airring_win::process::cpu_time(),
                        frames: None,
                        cpu_ms: None,
                        seconds: 0.0,
                        causes: Vec::new(),
                    });
                }
                AppCmd::IdleEnd(secs) => {
                    if let Some(w) = &mut self.idle {
                        // The wake-up frame that ends the window is not
                        // counted (this command runs in it).
                        w.frames = Some(self.frames.count.saturating_sub(w.start_frame + 1));
                        w.cpu_ms = w
                            .start_cpu
                            .zip(airring_win::process::cpu_time())
                            .map(|(a, b)| b.saturating_sub(a).as_secs_f64() * 1000.0);
                        w.seconds = secs;
                    }
                }
                AppCmd::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }

    fn harness_error(&mut self, e: String) {
        eprintln!("[airring] {e}");
        if let Some(h) = &mut self.harness {
            h.errors.push(e);
        }
    }

    /// `set <key> <value>` (see `harness.rs`).
    fn harness_set(&mut self, k: &str, v: &str) {
        let on = matches!(v, "on" | "true" | "1" | "yes");
        let num = || v.parse::<u32>().ok();
        let s = &mut self.settings;
        match k {
            "interval" => s.interval_s = num().unwrap_or(s.interval_s),
            "history" => s.history_min = num().unwrap_or(s.history_min),
            "stale" => s.stale_s = num().unwrap_or(s.stale_s),
            "show-stale" => s.show_stale = on,
            "group" => s.group_by_ssid = on,
            "pause-on-start" => s.pause_on_start = on,
            "six" => {
                s.six_ghz = match v {
                    "auto" => SixGhz::Auto,
                    "always" => SixGhz::Always,
                    "never" => SixGhz::Never,
                    _ => return self.harness_error(format!("set six: {v}?")),
                }
            }
            "column" => {
                let (name, state) = v.split_once(' ').unwrap_or((v, "on"));
                match Column::from_key(name) {
                    Some(c) => s.set_column(c, matches!(state.trim(), "on" | "true" | "1")),
                    None => return self.harness_error(format!("set column: {name}?")),
                }
            }
            "sort" => {
                let (name, dir) = v.split_once(' ').unwrap_or((v, "asc"));
                match Column::from_key(name) {
                    Some(c) => {
                        s.sort = c;
                        s.sort_ascending = dir.trim() != "desc";
                    }
                    None => return self.harness_error(format!("set sort: {name}?")),
                }
            }
            _ => return self.harness_error(format!("set: {k}?")),
        }
        // Snapped to the offered values (the loop and the view follow at
        // the end of the frame, as for the settings popup).
        self.settings.sanitize();
    }

    /// Named probe points: buttons (`btn:<name>`), the dialogs' buttons
    /// (`btn:ok`, `btn:cancel`, `btn:label-save`, `btn:label-cancel`,
    /// `btn:about-close`, the Support dialog's), the table rows
    /// (`row:<BSSID>`, `row:<n>`) and what menus and popups recorded
    /// through `harness::probe`. The ring's (`ap:`, `center`) are resolved
    /// from its geometry (see `ring_view.rs`).
    pub(super) fn probe_points(&self) -> Vec<(String, Pos2)> {
        let mut out: Vec<(String, Pos2)> = self
            .probes
            .iter()
            .map(|(k, r)| (format!("btn:{k}"), r.center()))
            .collect();
        if let Some(c) = &self.confirm {
            if let Some(r) = c.ok_rect {
                out.push(("btn:ok".into(), r.center()));
            }
            if let Some(r) = c.cancel_rect {
                out.push(("btn:cancel".into(), r.center()));
            }
        }
        if let Some(e) = &self.label_edit {
            if let Some(r) = e.save_rect {
                out.push(("btn:label-save".into(), r.center()));
            }
            if let Some(r) = e.cancel_rect {
                out.push(("btn:label-cancel".into(), r.center()));
            }
        }
        for &(k, r) in &self.support.probes {
            out.push((format!("btn:{k}"), r.center()));
        }
        if let Some(r) = self.about_close {
            out.push(("btn:about-close".into(), r.center()));
        }
        for (m, line, r) in &self.table.row_rects {
            out.push((format!("row:{m}"), r.center()));
            out.push((format!("row:{line}"), r.center()));
        }
        for (k, r) in &self.ui_probes {
            out.push((format!("btn:{k}"), r.center()));
        }
        out
    }

    /// Hands the probe points to the harness (once per frame).
    pub(super) fn publish_probes(&mut self) {
        if self.harness.is_none() {
            return;
        }
        let probes = self.probe_points().into_iter().collect();
        if let Some(h) = &mut self.harness {
            h.probes = probes;
        }
    }

    pub(super) fn state_json(&mut self, ctx: &Context) -> serde_json::Value {
        let tr = self.tr();
        let order: Vec<String> = {
            let order = self.order();
            let v = &self.view;
            order
                .iter()
                .filter_map(|&i| v.bss().get(v.rows()[i].index))
                .map(|b| b.bssid.to_string())
                .collect()
        };
        let visible = self.visible().iter().filter(|&&b| b).count();
        let hidden = self.hidden_set();
        let v = &self.view;
        let c = v.counts(&hidden);
        let live = self.live;
        let mac_text = |m: Mac| -> serde_json::Value {
            if live {
                serde_json::Value::from(REDACTED)
            } else {
                serde_json::Value::from(m.to_string())
            }
        };
        let ap_json = |m: Mac| -> serde_json::Value {
            match v.find(m) {
                Some(b) => serde_json::json!({
                    "bssid": mac_text(m), "band": b.band.label(), "channel": b.channel,
                    "rssi": b.rssi_dbm, "hidden": b.hidden, "stale": b.stale,
                    "connected": v.is_connected(b),
                }),
                None => serde_json::json!({ "bssid": mac_text(m) }),
            }
        };
        let redact = |t: Option<String>| -> Option<String> {
            if live {
                t.map(|_| REDACTED.to_string())
            } else {
                t
            }
        };
        let screen = ctx.content_rect();
        let probes: serde_json::Map<String, serde_json::Value> = self
            .probe_points()
            .into_iter()
            .filter(|(k, _)| !k.starts_with("row:"))
            // Live: the per-access-point probes are named by BSSID.
            .filter(|(k, _)| !live || !["ap:", "btn:history:"].iter().any(|p| k.starts_with(p)))
            .map(|(k, p)| (k, serde_json::json!([p.x.round(), p.y.round()])))
            .collect();
        let st = &self.settings;
        let snap = v.snapshot();
        serde_json::json!({
            "demo": self.demo.map(|d| d.key()), "script": self.script_mode, "live": live,
            "monitor": {
                "running": self.monitor.is_some(),
                "status": format!("{:?}", v.status),
                "paused": v.paused,
                "snapshots": v.snapshots,
                "seq": snap.map(|s| s.seq),
                "from_cache": snap.map(|s| s.from_cache),
                "interfaces": v.interfaces.len(),
                "notes": v.notes.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>(),
                "serial": v.serial(),
            },
            "counts": { "rows": v.rows().len(), "visible": visible, "networks": c.networks,
                        "aps": c.aps, "stale": c.stale, "hidden": c.hidden,
                        "g2_4": c.bands.g2_4, "g5": c.bands.g5, "g6": c.bands.g6 },
            "history": { "series": v.history.len(), "samples": v.history.total_samples() },
            "advice": snap.map(|s| s.advice.bands.iter().map(|b| serde_json::json!({
                "band": b.band.label(),
                "best": b.best().map(|c| c.channel),
                "reason": b.best().map(|c| tr.reason(c.reason)),
            })).collect::<Vec<_>>()),
            "order": if live { serde_json::json!(order.len()) } else { serde_json::json!(order) },
            "selected": self.selected.map(ap_json),
            "hovered": self.ring_hover.or(self.table.hovered).map(ap_json),
            "connected": v.connected_bssid().map(ap_json),
            "filter": { "text": self.search_text, "band": st.band.key() },
            "settings": {
                "lang": format!("{:?}", tr.lang), "theme": super::theme_name(ctx),
                "color_mode": st.color_mode.key(),
                "interval_s": st.interval_s, "history_min": st.history_min,
                "stale_s": st.stale_s, "show_stale": st.show_stale,
                "six_ghz": format!("{:?}", st.six_ghz), "group_by_ssid": st.group_by_ssid,
                "pause_on_start": st.pause_on_start,
                "pinned": st.pinned.len(), "labels": st.labels.len(), "hidden": st.hidden.len(),
                "left_panel": st.left_panel, "right_panel": st.right_panel,
                "history_panel": st.history_panel, "advice_panel": st.advice_panel,
                "left_width": st.left_width, "table_width": st.table_width,
                "history_height": st.history_height,
                "hidden_columns": st.hidden_columns.iter().map(|c| c.key()).collect::<Vec<_>>(),
                "sort": st.sort.key(), "sort_ascending": st.sort_ascending,
            },
            "probes": probes,
            "idle": self.idle.as_ref().map(|w| serde_json::json!({
                "frames": w.frames, "cpu_ms": w.cpu_ms, "seconds": w.seconds,
                "causes": w.causes })),
            "frames": { "count": self.frames.count,
                        "cpu_ms": super::FrameStats::summary(&self.frames.cpu_ms),
                        "interval_ms": super::FrameStats::summary(&self.frames.interval_ms) },
            "window": { "width": screen.width(), "height": screen.height(), "ppp": ctx.pixels_per_point() },
            "ring": self.ring.stats(),
            "ring_rect": [self.ring_rect.min.x, self.ring_rect.min.y, self.ring_rect.max.x, self.ring_rect.max.y],
            "font": self.ui_font,
            "toasts": self.toasts.items.iter().map(|t| t.text.clone()).collect::<Vec<_>>(),
            "clipboard": redact(self.last_copied.clone()),
            "last_export": self.last_export.as_ref().map(|p| p.display().to_string()),
            "support": { "open": self.support.open, "opened_url": self.opened_url },
            "opened_settings": self.opened_settings,
            "about": self.about_open,
            "settings_open": self.settings_edit.open,
            "label_edit": self.label_edit.as_ref().map(|e| mac_text(e.bssid)),
            "title": redact(Some(self.title.clone())),
            "confirm": self.confirm.as_ref().map(|c| format!("{:?}", c.kind)),
            "errors": self.harness.as_ref().map(|h| h.errors.clone()).unwrap_or_default(),
        })
    }
}
