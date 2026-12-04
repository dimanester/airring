//! Executing [`Action`]s: scan loop commands, copies, pins, labels,
//! hiding, exports, links and dialogs.
//!
//! Scripted runs never touch the user's desktop: copies go to the harness
//! log instead of the clipboard, links and the Settings page are only
//! recorded (with a toast), and exports skip the save dialog.

use std::path::{Path, PathBuf};

use airring_core::Mac;
use airring_core::export::{self, Clock, ExportMeta};
use eframe::egui::Context;

use super::App;
use crate::actions::{Action, CopyWhat, ExportFormat};
use crate::dialogs::{Confirm, ConfirmKind, LabelEdit};
use crate::platform::{self, ShellCall};

impl App {
    pub(super) fn apply(&mut self, ctx: &Context, action: Action) {
        let tr = self.tr();
        let now = self.now();
        match action {
            Action::Select(m) => {
                self.selected = m;
                self.table.scroll_to = m;
            }
            Action::ScanNow => self.scan_now(),
            Action::TogglePause => self.toggle_pause(),
            Action::SetInterface(id) => self.set_interface(id),
            Action::Copy(what, m) => {
                let Some(b) = self.view.find(m) else { return };
                let text = match what {
                    CopyWhat::Ssid => (!b.hidden).then(|| b.ssid_or("").to_string()),
                    CopyWhat::Bssid => Some(m.to_string()),
                    CopyWhat::Row => Some(self.row_text(m)),
                };
                if let Some(t) = text {
                    self.copy(ctx, t);
                }
            }
            Action::Pin(m, on) => {
                if self.settings.set_pinned(m, on) {
                    self.prefs_serial += 1;
                } else if on {
                    self.toasts.info(tr.s.toast_pins_full, now);
                }
            }
            Action::AskLabel(m) => {
                let Some(b) = self.view.find(m) else { return };
                let name = b.ssid_or(tr.s.hidden_ssid).to_string();
                self.label_edit = Some(LabelEdit::new(m, name, self.settings.label(m)));
            }
            Action::Hide(m) => {
                if self.settings.is_hidden(m) {
                    return;
                }
                self.settings.hide(m);
                self.prefs_serial += 1;
                if self.selected == Some(m) {
                    self.selected = None;
                }
            }
            Action::UnhideAll => {
                self.settings.hidden.clear();
                self.prefs_serial += 1;
            }
            Action::AskClearLabels => {
                let count = self.settings.labels.len() + self.settings.pinned.len();
                if count > 0 {
                    self.confirm = Some(Confirm::new(ConfirmKind::ClearLabels { count }));
                }
            }
            Action::Export(format) => self.export(format),
            Action::ToggleGroup(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
                self.expanded_serial += 1;
            }
            Action::ShowSupport => self.support.open = true,
            Action::ShowAbout => self.about_open = true,
            Action::OpenUrl(url) => {
                if self.script_mode {
                    // Scripted runs never start the browser.
                    self.opened_url = Some(url);
                    self.toasts.info(tr.s.toast_script_skipped, now);
                } else {
                    self.shell_call(ctx, ShellCall::OpenLink, move || platform::open_url(url));
                }
            }
            Action::CopyText(text) => self.copy(ctx, text.to_string()),
            Action::OpenLocationSettings => {
                if self.script_mode {
                    self.opened_settings = true;
                    self.toasts.info(tr.s.toast_script_skipped, now);
                } else {
                    self.shell_call(
                        ctx,
                        ShellCall::LocationSettings,
                        platform::open_location_settings,
                    );
                }
            }
            Action::Restart => self.retry(ctx),
        }
    }

    /// Saves (or with an empty text removes) a label.
    pub(super) fn save_label(&mut self, m: Mac, text: &str) {
        let t = text.trim();
        let ok = self.settings.set_label(m, (!t.is_empty()).then_some(t));
        if ok {
            self.prefs_serial += 1;
        } else {
            let now = self.now();
            self.toasts.info(self.tr().s.toast_labels_full, now);
        }
    }

    /// Copies text (to the harness log in scripted runs).
    fn copy(&mut self, ctx: &Context, text: String) {
        let now = self.now();
        let msg = self.tr().s.toast_copied;
        if self.script_mode {
            self.last_copied = Some(text);
        } else {
            ctx.copy_text(text);
        }
        self.toasts.info(msg, now);
    }

    /// Runs a call on the shell thread; its result comes back through
    /// `poll_background`.
    fn shell_call(
        &mut self,
        ctx: &Context,
        kind: ShellCall,
        f: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    ) {
        let tx = self.shell_tx.clone();
        let ctx2 = ctx.clone();
        let queued = platform::on_shell_thread(move || {
            let _ = tx.send((kind, f()));
            ctx2.request_repaint();
        });
        if !queued {
            let now = self.now();
            let msg = self.tr().open_link_failed(None);
            self.toasts.error(msg, now);
        }
    }

    /// A row as tab-separated text (SSID, BSSID, vendor, band, channel,
    /// width, signal, security, standard).
    fn row_text(&self, m: Mac) -> String {
        let tr = self.tr();
        let Some(b) = self.view.find(m) else {
            return String::new();
        };
        [
            b.ssid_or("").to_string(),
            m.to_string(),
            crate::ap_table::vendor_text(tr, b)
                .unwrap_or_default()
                .to_string(),
            tr.band(b.band).to_string(),
            b.channel.to_string(),
            tr.width(b.width, b.width_known),
            tr.dbm(b.rssi_dbm),
            tr.security_short(b.security),
            tr.generation(b.generation).to_string(),
        ]
        .join("\t")
    }

    /// The export's clock: the latest snapshot's engine time and the unix
    /// time it arrived at.
    fn export_clock(&self) -> Clock {
        let (mono_ms, at) = match (self.view.snapshot(), self.view.snapshot_at) {
            (Some(s), Some(t)) => (s.at_ms, t),
            _ => (0, self.now()),
        };
        Clock {
            unix_ms: self.unix_at_start + (at * 1000.0) as i64,
            mono_ms,
        }
    }

    /// The export text of the table's rows (in the table's order).
    pub(super) fn export_text(&mut self, format: ExportFormat) -> String {
        let order = self.order();
        let rows = self.view.rows();
        let bss: Vec<&airring_core::bss::Bss> = order
            .iter()
            .filter_map(|&i| self.view.bss().get(rows[i].index))
            .collect();
        let clock = self.export_clock();
        match format {
            ExportFormat::Csv => export::to_csv(bss, clock),
            ExportFormat::Json => {
                let meta = ExportMeta {
                    tool: format!("airring {}", env!("CARGO_PKG_VERSION")),
                    interface: self
                        .view
                        .active
                        .as_ref()
                        .map(|a| a.description.clone())
                        .unwrap_or_default(),
                    clock,
                    notes: self.view.notes.iter().map(|n| format!("{n:?}")).collect(),
                };
                let mut t = export::to_json(&meta, bss);
                if !t.ends_with('\n') {
                    t.push('\n');
                }
                t
            }
        }
    }

    /// The default export file name (`airring-2026-12-04.csv`), local date.
    pub(super) fn export_name(&self, format: ExportFormat) -> String {
        let secs = self.now_unix_ms().div_euclid(1000);
        let local = if self.demo() {
            secs
        } else {
            platform::local_time(secs)
        };
        let iso = airring_core::format::utc_iso(local);
        export::file_name(iso.get(..10).unwrap_or("1970-01-01"), format.ext())
    }

    /// Export: the save dialog on a thread (scripted runs write to
    /// `%TEMP%\airring-dev`).
    fn export(&mut self, format: ExportFormat) {
        if self.export_rx.is_some() {
            return;
        }
        // The table as shown: a filter that leaves no row leaves nothing
        // to export either.
        if self.order().is_empty() {
            let now = self.now();
            self.toasts.info(self.tr().s.toast_nothing_to_export, now);
            return;
        }
        let text = self.export_text(format);
        if self.script_mode {
            let path = std::env::temp_dir()
                .join("airring-dev")
                .join(self.export_name(format));
            self.write_export(&path, &text);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let tr = self.tr();
        let name = self.export_name(format);
        let title = tr.s.export.to_string();
        let filter = match format {
            ExportFormat::Csv => tr.s.export_csv,
            ExportFormat::Json => tr.s.export_json,
        }
        .to_string();
        let spawned = std::thread::Builder::new()
            .name("airring-save".into())
            .spawn(move || {
                let path = platform::save_file_dialog(&title, &name, format.ext(), &filter);
                let _ = tx.send((path, text));
            });
        if spawned.is_ok() {
            self.export_rx = Some(rx);
        }
    }

    /// The harness `export <file>`: a bare name goes to
    /// `%TEMP%\airring-dev`.
    pub(super) fn export_to(&mut self, file: &Path) {
        let format = match file.extension().and_then(|e| e.to_str()) {
            Some(e) if e.eq_ignore_ascii_case("json") => ExportFormat::Json,
            _ => ExportFormat::Csv,
        };
        let path: PathBuf = if file.is_absolute() {
            file.to_path_buf()
        } else {
            std::env::temp_dir().join("airring-dev").join(file)
        };
        let text = self.export_text(format);
        self.write_export(&path, &text);
    }

    /// Writes an export and says where it went.
    pub(super) fn write_export(&mut self, path: &Path, text: &str) {
        let now = self.now();
        let tr = self.tr();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::write(path, text) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.toasts.info(tr.exported(&name), now);
                self.last_export = Some(path.to_path_buf());
            }
            Err(e) => {
                self.toasts
                    .error(format!("{}: {e}", tr.s.toast_export_failed), now);
            }
        }
    }
}
