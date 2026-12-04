//! The window chrome around the ring: the toolbar (interface, Pause /
//! Resume, Scan now, interval, band chips, search, color mode, Export,
//! settings), the left panel (interface card, connected network card, band
//! counts, legend, channel advice, Support), the status bar, the settings
//! popup, the About dialog, and the screens shown in place of the ring when
//! there is nothing to show (location consent, no adapter, adapter gone).
//!
//! Each function takes plain inputs and returns [`Action`]s; the settings
//! they edit are passed as `&mut` and compared by the caller. Buttons the
//! harness aims at are reported as probes (`@btn:<name>`).

use airring_core::bss::Bss;
use airring_core::types::{Band, WifiGen};
use airring_engine::IfaceInfo;
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, TextureHandle, Ui,
    pos2, vec2,
};

use crate::actions::{Action, ExportFormat};
use crate::advice_view::{self, AdviceInput, AdviceOutput};
use crate::colors::{self, SecClass};
use crate::i18n::Tr;
use crate::model::{AirView, Counts, Status};
use crate::settings::{
    BandFilter, ColorMode, HISTORY_MIN, INTERVALS_S, LangPref, STALE_S, Settings, SixGhz, ThemePref,
};
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// Named button rects for the harness.
pub type Probes = Vec<(&'static str, Rect)>;

/// Whether the 6 GHz sector, chip and advice show (the setting, the
/// adapter's hint and what was heard).
pub fn six_shown(st: &Settings, view: &AirView) -> bool {
    match st.six_ghz {
        SixGhz::Always => true,
        SixGhz::Never => false,
        SixGhz::Auto => view.active.as_ref().is_some_and(|a| a.six_ghz) || view.has_6ghz(),
    }
}

// ---------------------------------------------------------------------------
// Toolbar
// ---------------------------------------------------------------------------

pub struct ToolbarIn<'a> {
    pub tr: Tr,
    pub pal: Pal,
    pub interfaces: &'a [IfaceInfo],
    pub active: Option<&'a IfaceInfo>,
    pub paused: bool,
    /// The scan loop runs (Pause and Scan now do something).
    pub running: bool,
    /// Show the 6 GHz band chip.
    pub six: bool,
    /// Ask the search box to take keyboard focus.
    pub focus_search: bool,
    /// Something to export.
    pub can_export: bool,
    /// Hidden access points (the settings' "show again" entry).
    pub hidden: usize,
    /// Labels and pins (the settings' "forget" entry).
    pub labels: usize,
}

pub struct ToolbarOut {
    pub actions: Vec<Action>,
    pub probes: Probes,
}

/// State of the settings popup kept between frames.
#[derive(Clone, Debug, Default)]
pub struct SettingsEdit {
    /// The popup is open (harness log).
    pub open: bool,
    /// Height of the popup's content last frame (0 = not measured yet):
    /// the scroll area asks for it, so the popup shows everything when
    /// the window is tall enough.
    pub body_h: f32,
}

pub fn toolbar(
    ui: &mut Ui,
    inp: &ToolbarIn,
    search: &mut String,
    st: &mut Settings,
    edit: &mut SettingsEdit,
) -> ToolbarOut {
    let s = inp.tr.s;
    let tr = inp.tr;
    let pal = inp.pal;
    let mut out = ToolbarOut {
        actions: Vec::new(),
        probes: Vec::new(),
    };
    // Labels of the chips, measured below to decide what fits.
    let interval_labels: Vec<String> = INTERVALS_S.iter().map(|&v| tr.secs(v)).collect();
    let interval_refs: Vec<&str> = interval_labels.iter().map(String::as_str).collect();
    let bands: Vec<BandFilter> = BandFilter::ALL
        .into_iter()
        .filter(|b| *b != BandFilter::G6 || inp.six || st.band == BandFilter::G6)
        .collect();
    let band_labels: Vec<&str> = bands
        .iter()
        .map(|b| match b.band() {
            Some(band) => tr.band_short(band),
            None => s.band_all,
        })
        .collect();
    let color_labels = [s.colors_ssid, s.colors_security, s.colors_generation];
    let fit = toolbar_fit(ui, inp, &interval_refs, &band_labels, &color_labels);
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let r = widgets::icon_button(ui, icon::PANEL_LEFT, s.panel_toggle_tip, true);
        out.probes.push(("panel-left", r.rect));
        if r.clicked() {
            st.left_panel = !st.left_panel;
        }
        ui.add_space(4.0);
        iface_chip(ui, inp, fit.iface_w, &mut out);
        ui.add_space(4.0);
        // Pause / Resume.
        let (glyph, text, tip) = if inp.paused {
            (icon::PLAY, s.resume, s.resume_tip)
        } else {
            (icon::PAUSE, s.pause, s.pause_tip)
        };
        let g = RichText::new(glyph)
            .font(theme::icon_font(13.0))
            .color(pal.text_dim);
        let b = if fit.labels {
            egui::Button::new((g, RichText::new(text).size(13.5))).min_size(vec2(0.0, 30.0))
        } else {
            egui::Button::new(g).min_size(vec2(34.0, 30.0))
        };
        let r = ui
            .add_enabled(inp.running, b)
            .on_hover_text(tip)
            .on_disabled_hover_text(tip);
        out.probes.push(("pause", r.rect));
        if r.clicked() {
            out.actions.push(Action::TogglePause);
        }
        // Scan now.
        let r = ui
            .add_enabled_ui(inp.running, |ui| {
                widgets::filled_button(ui, s.scan_now, pal.accent, pal.accent_hover, pal.on_accent)
            })
            .inner
            .on_hover_text(s.scan_now_tip);
        out.probes.push(("scan", r.rect));
        if r.clicked() {
            out.actions.push(Action::ScanNow);
        }
        // Interval (also in the settings; steps aside on a narrow window).
        if fit.interval {
            ui.add_space(6.0);
            let mut i = INTERVALS_S
                .iter()
                .position(|&v| v == st.interval_s)
                .unwrap_or(1);
            if widgets::segmented(ui, "interval", &interval_refs, &mut i, s.interval_tip) {
                st.interval_s = INTERVALS_S[i];
            }
        }
        ui.add_space(6.0);
        // Band chips.
        let mut i = bands.iter().position(|b| *b == st.band).unwrap_or(0);
        if widgets::segmented(ui, "band", &band_labels, &mut i, s.band_tip) {
            st.band = bands[i];
        }

        // Right-aligned controls.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let r = widgets::icon_button(ui, icon::PANEL_RIGHT, s.panel_toggle_tip, true);
            out.probes.push(("panel-right", r.rect));
            if r.clicked() {
                st.right_panel = !st.right_panel;
            }
            settings_popup(ui, inp, st, edit, &mut out);
            export_button(ui, inp, fit.labels, &mut out);
            let mut cm = ColorMode::ALL
                .iter()
                .position(|m| *m == st.color_mode)
                .unwrap_or(0);
            let changed = if fit.colors_menu {
                colors_menu(ui, inp, &color_labels, &mut cm)
            } else {
                widgets::segmented(ui, "colors", &color_labels, &mut cm, s.color_mode_tip)
            };
            if changed {
                st.color_mode = ColorMode::ALL[cm];
            }
            ui.add_space(4.0);
            search_box(ui, inp, search, &mut out);
        });
    });
    out
}

/// What the toolbar shows at the window's width. As the window narrows,
/// these step aside in turn so the search box keeps [`SEARCH_MIN`]: the
/// labels of Pause and Export (icons only), the interval chips (they are
/// also in the settings), the color mode chips (a menu instead), the
/// adapter's name (shortened, then the icon only).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ToolbarFit {
    labels: bool,
    interval: bool,
    colors_menu: bool,
    /// Widest adapter name (0 = the icon only).
    iface_w: f32,
}

/// The search box's least comfortable width (its hint still reads).
const SEARCH_MIN: f32 = 170.0;

fn toolbar_fit(
    ui: &Ui,
    inp: &ToolbarIn,
    intervals: &[&str],
    bands: &[&str],
    colors: &[&str],
) -> ToolbarFit {
    let s = inp.tr.s;
    let painter = ui.painter();
    let tw = |t: &str, size: f32| {
        painter
            .layout_no_wrap(t.to_string(), FontId::proportional(size), Color32::WHITE)
            .size()
            .x
    };
    // The same arithmetic as `widgets::segmented`.
    let seg = |labels: &[&str]| labels.iter().map(|l| tw(l, 13.0) + 22.0).sum::<f32>() + 4.0;
    let iface_name = inp.active.map_or(s.iface_none, |a| a.description.as_str());
    let name_w = tw(iface_name, 13.0);
    let chevron = if inp.interfaces.len() > 1 { 18.0 } else { 0.0 };
    let iface = |max_w: f32| {
        if max_w <= 0.0 {
            38.0 + chevron
        } else {
            name_w.min(max_w) + 50.0 + chevron
        }
    };
    let labelled = |text: f32| text + 17.0 + 22.0;
    let pause = labelled(tw(s.pause, 13.5).max(tw(s.resume, 13.5)));
    let export = labelled(tw(s.export, 13.5));
    let scan = (tw(s.scan_now, 14.0) + 28.0).max(110.0);
    let menu = colors.iter().map(|l| tw(l, 13.0)).fold(0.0, f32::max) + 44.0;
    // Icon buttons, spaces between items, the search box's margin.
    let fixed = 3.0 * 34.0 + 9.0 * 4.0 + 20.0 + 5.0 * 6.0 + 4.0 + 8.0 + scan + seg(bands);
    let avail = ui.available_width();
    let need = |f: &ToolbarFit| {
        fixed
            + iface(f.iface_w)
            + if f.labels { pause + export } else { 2.0 * 34.0 }
            + if f.interval {
                seg(intervals) + 6.0
            } else {
                0.0
            }
            + if f.colors_menu { menu } else { seg(colors) }
            + SEARCH_MIN
    };
    let mut fit = ToolbarFit {
        labels: true,
        interval: true,
        colors_menu: false,
        iface_w: 150.0,
    };
    let steps: [fn(&mut ToolbarFit); 5] = [
        |f| f.labels = false,
        |f| f.interval = false,
        |f| f.colors_menu = true,
        |f| f.iface_w = 90.0,
        |f| f.iface_w = 0.0,
    ];
    for step in steps {
        if need(&fit) <= avail {
            break;
        }
        step(&mut fit);
    }
    fit
}

/// The color mode as a compact menu (a narrow window's stand-in for the
/// segmented control); probes `colors-<i>` while open.
fn colors_menu(ui: &mut Ui, inp: &ToolbarIn, labels: &[&str], cm: &mut usize) -> bool {
    let pal = inp.pal;
    let current = labels.get(*cm).copied().unwrap_or_default();
    let resp = ui
        .add(
            egui::Button::new((
                RichText::new(current).size(13.0),
                RichText::new(format!(" {}", icon::CHEVRON_DOWN))
                    .font(theme::icon_font(9.0))
                    .color(pal.text_faint),
            ))
            .min_size(vec2(0.0, 30.0)),
        )
        .on_hover_text(inp.tr.s.color_mode_tip);
    crate::harness::probe(ui.ctx(), "colors", resp.rect);
    let mut changed = false;
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(150.0);
        for (i, l) in labels.iter().enumerate() {
            let r = ui.add(egui::Button::selectable(*cm == i, *l));
            crate::harness::probe(ui.ctx(), &format!("colors-{i}"), r.rect);
            if r.clicked() {
                changed = *cm != i;
                *cm = i;
                ui.close();
            }
        }
    });
    changed
}

/// The search box with its magnifier and clear button.
fn search_box(ui: &mut Ui, inp: &ToolbarIn, search: &mut String, out: &mut ToolbarOut) {
    let s = inp.tr.s;
    let pal = inp.pal;
    let w = (ui.available_width() - 8.0).clamp(110.0, 240.0);
    // Room on the left for the magnifier, on the right for the clear
    // button only when there is something to clear.
    let right: i8 = if search.is_empty() { 8 } else { 28 };
    let edit = egui::TextEdit::singleline(search)
        .hint_text(RichText::new(s.search_hint).color(pal.text_faint))
        .desired_width(w - 30.0 - f32::from(right))
        .char_limit(64)
        .margin(egui::Margin {
            left: 30,
            right,
            top: 6,
            bottom: 6,
        })
        .id(egui::Id::unique("search-box"));
    let resp = ui.add(edit).on_hover_text(s.search_tip);
    out.probes.push(("search", resp.rect));
    ui.painter().text(
        resp.rect.left_center() + vec2(15.0, 0.0),
        Align2::CENTER_CENTER,
        icon::SEARCH,
        theme::icon_font(13.0),
        pal.text_dim,
    );
    if !search.is_empty() {
        let r =
            Rect::from_center_size(resp.rect.right_center() - vec2(15.0, 0.0), vec2(22.0, 22.0));
        let x = ui.interact(r, egui::Id::unique("search-clear"), Sense::click());
        out.probes.push(("search-clear", r));
        if x.hovered() {
            ui.painter().rect_filled(r, 4.0, pal.card_hover);
        }
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            icon::CANCEL,
            theme::icon_font(10.0),
            pal.text_dim,
        );
        if x.on_hover_text(s.clear_search_tip).clicked() {
            search.clear();
        }
    }
    if inp.focus_search {
        resp.request_focus();
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        search.clear();
        resp.surrender_focus();
    }
}

/// The interface chip with its picker (only clickable with two or more
/// adapters).
fn iface_chip(ui: &mut Ui, inp: &ToolbarIn, max_w: f32, out: &mut ToolbarOut) {
    let s = inp.tr.s;
    let pal = inp.pal;
    let full = inp
        .active
        .map(|a| a.description.clone())
        .unwrap_or_else(|| s.iface_none.to_string());
    let label = if max_w > 0.0 {
        widgets::fit_text(ui, &full, &FontId::proportional(13.0), max_w, false)
    } else {
        String::new()
    };
    // A shortened name shows in full on hover.
    let tip = if label == full {
        s.iface_tip.to_string()
    } else {
        format!("{full}\n{}", s.iface_tip)
    };
    let many = inp.interfaces.len() > 1;
    let mut parts = vec![
        RichText::new(icon::WIFI)
            .font(theme::icon_font(13.0))
            .color(if inp.active.is_some() {
                pal.accent
            } else {
                pal.text_faint
            }),
    ];
    if !label.is_empty() {
        parts.push(RichText::new(label).size(13.0));
    }
    if many {
        parts.push(
            RichText::new(icon::CHEVRON_DOWN)
                .font(theme::icon_font(9.0))
                .color(pal.text_faint),
        );
    }
    let mut job = egui::text::LayoutJob::default();
    let style = ui.style().clone();
    for (i, p) in parts.into_iter().enumerate() {
        if i > 0 {
            RichText::new("  ").size(13.0).append_to(
                &mut job,
                &style,
                egui::FontSelection::Default,
                Align::Center,
            );
        }
        p.append_to(
            &mut job,
            &style,
            egui::FontSelection::Default,
            Align::Center,
        );
    }
    let button = egui::Button::new(job)
        .min_size(vec2(0.0, 30.0))
        .frame_when_inactive(many);
    let resp = ui.add(button).on_hover_text(tip);
    out.probes.push(("iface", resp.rect));
    if !many {
        return;
    }
    egui::Popup::menu(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(280.0);
            ui.label(
                RichText::new(s.iface_menu_title)
                    .size(12.0)
                    .color(pal.text_dim),
            );
            for (i, a) in inp.interfaces.iter().enumerate() {
                let on = inp
                    .active
                    .is_some_and(|x| airring_engine::monitor::ids_equal(&x.id, &a.id));
                let text = (
                    RichText::new(icon::WIFI)
                        .font(theme::icon_font(13.0))
                        .color(pal.text_dim),
                    RichText::new(format!(
                        "  {}  ·  {}",
                        a.description,
                        inp.tr.iface_state(&a.state)
                    )),
                );
                let r = ui.add(egui::Button::selectable(on, text));
                crate::harness::probe(ui.ctx(), &format!("iface-{i}"), r.rect);
                if r.clicked() {
                    out.actions.push(Action::SetInterface(a.id.clone()));
                    ui.close();
                }
            }
        });
}

/// "Export" with its format menu; only the icon on a small window (the
/// search box needs the room more).
fn export_button(ui: &mut Ui, inp: &ToolbarIn, wide: bool, out: &mut ToolbarOut) {
    let s = inp.tr.s;
    let pal = inp.pal;
    let glyph = RichText::new(icon::SAVE)
        .font(theme::icon_font(14.0))
        .color(pal.text_dim);
    let button = if wide {
        egui::Button::new((glyph, RichText::new(s.export).size(13.5))).min_size(vec2(0.0, 30.0))
    } else {
        egui::Button::new(glyph).min_size(vec2(34.0, 30.0))
    }
    .frame_when_inactive(false);
    let resp = ui
        .add_enabled(inp.can_export, button)
        .on_hover_text(s.export_tip)
        .on_disabled_hover_text(s.export_tip);
    out.probes.push(("export", resp.rect));
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(170.0);
        let csv = ui.button(s.export_csv);
        crate::harness::probe(ui.ctx(), "export-csv", csv.rect);
        if csv.clicked() {
            out.actions.push(Action::Export(ExportFormat::Csv));
            ui.close();
        }
        let json = ui.button(s.export_json);
        crate::harness::probe(ui.ctx(), "export-json", json.rect);
        if json.clicked() {
            out.actions.push(Action::Export(ExportFormat::Json));
            ui.close();
        }
    });
}

/// The settings popup (gear).
fn settings_popup(
    ui: &mut Ui,
    inp: &ToolbarIn,
    st: &mut Settings,
    edit: &mut SettingsEdit,
    out: &mut ToolbarOut,
) {
    let s = inp.tr.s;
    let pal = inp.pal;
    let button = egui::Button::new(RichText::new(icon::SETTINGS).font(theme::icon_font(16.0)))
        .frame_when_inactive(false)
        .min_size(vec2(34.0, 30.0));
    let resp = ui.add(button).on_hover_text(s.settings);
    out.probes.push(("settings", resp.rect));
    let max_h = (ui.ctx().content_rect().height() - 110.0).max(240.0);
    let shown = egui::Popup::menu(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(340.0);
            ui.add_space(2.0);
            ui.label(RichText::new(s.settings).font(theme::semibold(15.0)));
            ui.add_space(4.0);
            // The popup's first (sizing) frame offers only egui's default
            // area height and the popup keeps the size it had: ask for the
            // content's measured height (a guess before the first frame).
            let want = if edit.body_h > 0.0 {
                edit.body_h
            } else {
                640.0
            };
            egui::ScrollArea::vertical()
                .id_salt("settings-scroll")
                .max_height(max_h)
                .min_scrolled_height(want.min(max_h))
                .show(ui, |ui| settings_body(ui, inp, &pal, st, out))
                .content_size
                .y
        });
    edit.open = shown.is_some();
    if let Some(h) = shown.map(|r| r.inner) {
        // Rounded up so a sub-point wobble does not change it each frame.
        edit.body_h = h.ceil();
    }
}

/// A row of selectable values, each published as a probe.
fn choices<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, &str, String)]) {
    ui.horizontal_wrapped(|ui| {
        for (v, text, probe) in items {
            let r = ui.selectable_value(value, *v, *text);
            crate::harness::probe(ui.ctx(), probe, r.rect);
        }
    });
}

fn settings_body(ui: &mut Ui, inp: &ToolbarIn, pal: &Pal, st: &mut Settings, out: &mut ToolbarOut) {
    let tr = inp.tr;
    let s = tr.s;
    let row = |ui: &mut Ui, label: &str| {
        ui.label(RichText::new(label).color(pal.text_dim).size(12.5));
    };
    row(ui, s.language);
    choices(
        ui,
        &mut st.language,
        &[
            (LangPref::Auto, s.lang_auto, "lang-auto".into()),
            (LangPref::Uk, "Українська", "lang-uk".into()),
            (LangPref::En, "English", "lang-en".into()),
        ],
    );
    ui.add_space(4.0);
    row(ui, s.theme);
    choices(
        ui,
        &mut st.theme,
        &[
            (ThemePref::System, s.theme_system, "theme-system".into()),
            (ThemePref::Light, s.theme_light, "theme-light".into()),
            (ThemePref::Dark, s.theme_dark, "theme-dark".into()),
        ],
    );
    ui.separator();

    widgets::caption(ui, s.sec_scanning);
    row(ui, s.interval);
    let labels: Vec<String> = INTERVALS_S.iter().map(|&v| tr.secs(v)).collect();
    let items: Vec<(u32, &str, String)> = INTERVALS_S
        .iter()
        .zip(&labels)
        .map(|(&v, l)| (v, l.as_str(), format!("set-interval-{v}")))
        .collect();
    choices(ui, &mut st.interval_s, &items);
    let r = widgets::toggle(ui, &mut st.pause_on_start, s.pause_on_start)
        .on_hover_text(s.pause_on_start_tip);
    crate::harness::probe(ui.ctx(), "set-pause-on-start", r.rect);
    ui.add_space(2.0);
    row(ui, s.stale_age);
    // "30 s", "1 min", "2 min", "5 min".
    let labels: Vec<String> = STALE_S
        .iter()
        .map(|&v| {
            if v >= 60 && v % 60 == 0 {
                tr.minutes(v / 60)
            } else {
                tr.secs(v)
            }
        })
        .collect();
    let items: Vec<(u32, &str, String)> = STALE_S
        .iter()
        .zip(&labels)
        .map(|(&v, l)| (v, l.as_str(), format!("set-stale-{v}")))
        .collect();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        choices(ui, &mut st.stale_s, &items);
    })
    .response
    .on_hover_text(s.stale_age_tip);
    let r = widgets::toggle(ui, &mut st.show_stale, s.show_stale);
    crate::harness::probe(ui.ctx(), "set-show-stale", r.rect);
    ui.separator();

    widgets::caption(ui, s.sec_view);
    row(ui, s.history_window);
    let labels: Vec<String> = HISTORY_MIN.iter().map(|&v| tr.minutes(v)).collect();
    let items: Vec<(u32, &str, String)> = HISTORY_MIN
        .iter()
        .zip(&labels)
        .map(|(&v, l)| (v, l.as_str(), format!("set-history-{v}")))
        .collect();
    choices(ui, &mut st.history_min, &items);
    ui.add_space(2.0);
    row(ui, s.six_ghz);
    ui.scope(|ui| {
        choices(
            ui,
            &mut st.six_ghz,
            &[
                (SixGhz::Auto, s.six_auto, "set-six-auto".into()),
                (SixGhz::Always, s.six_always, "set-six-always".into()),
                (SixGhz::Never, s.six_never, "set-six-never".into()),
            ],
        );
    })
    .response
    .on_hover_text(s.six_tip);
    let r = widgets::toggle(ui, &mut st.group_by_ssid, s.group_by_ssid)
        .on_hover_text(s.group_by_ssid_tip);
    crate::harness::probe(ui.ctx(), "set-group", r.rect);
    ui.separator();

    widgets::caption(ui, s.sec_pins);
    let quiet = |ui: &mut Ui, glyph: &str, text: &str, enabled: bool| {
        ui.add_enabled(
            enabled,
            egui::Button::new((
                RichText::new(glyph)
                    .font(theme::icon_font(13.0))
                    .color(pal.text_dim),
                RichText::new(text).size(13.0),
            ))
            .frame_when_inactive(false),
        )
    };
    let r = quiet(ui, icon::VIEW, &tr.unhide_all(inp.hidden), inp.hidden > 0);
    crate::harness::probe(ui.ctx(), "unhide-all", r.rect);
    if r.clicked() {
        out.actions.push(Action::UnhideAll);
        ui.close();
    }
    let r = quiet(ui, icon::TAG, s.clear_labels, inp.labels > 0);
    crate::harness::probe(ui.ctx(), "clear-labels", r.rect);
    if r.clicked() {
        out.actions.push(Action::AskClearLabels);
        ui.close();
    }
    ui.separator();
    ui.horizontal(|ui| {
        let b = egui::Button::new((
            RichText::new(icon::HEART)
                .font(theme::icon_font(13.0))
                .color(crate::support::heart_color(pal)),
            s.support_menu,
        ))
        .frame_when_inactive(false);
        let r = ui.add(b);
        crate::harness::probe(ui.ctx(), "settings-support", r.rect);
        if r.clicked() {
            out.actions.push(Action::ShowSupport);
            ui.close();
        }
        let b = egui::Button::new((
            RichText::new(icon::INFO)
                .font(theme::icon_font(13.0))
                .color(pal.text_dim),
            s.about_menu,
        ))
        .frame_when_inactive(false);
        let r = ui.add(b);
        out.probes.push(("about", r.rect));
        if r.clicked() {
            out.actions.push(Action::ShowAbout);
            ui.close();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("AirRing {}", env!("CARGO_PKG_VERSION")))
                    .size(11.5)
                    .color(pal.text_faint),
            );
        });
    });
}

// ---------------------------------------------------------------------------
// Left panel
// ---------------------------------------------------------------------------

/// What the connected network card shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnCard {
    pub ssid: String,
    pub rssi: Option<i32>,
    pub band: Option<Band>,
    /// "Channel 44 · 80 MHz".
    pub channel: Option<String>,
    /// "↓ 866 Mbit/s · ↑ 650 Mbit/s".
    pub rate: Option<String>,
    pub security: Option<String>,
    pub sec_class: Option<SecClass>,
    pub generation: Option<WifiGen>,
}

/// One legend row: color, text, count.
#[derive(Clone, Debug, PartialEq)]
pub struct LegendRow {
    pub color: Color32,
    pub text: String,
    pub count: usize,
}

pub struct LeftIn<'a> {
    pub tr: Tr,
    pub pal: Pal,
    pub logo: Option<&'a TextureHandle>,
    pub status: Status,
    pub iface: Option<&'a IfaceInfo>,
    pub conn: Option<&'a ConnCard>,
    /// A snapshot arrived (without one, "not connected" is not known).
    pub conn_known: bool,
    pub counts: Counts,
    pub six: bool,
    pub legend: &'a [LegendRow],
    /// More legend entries than shown.
    pub legend_more: usize,
    /// The advice card (`None` = hidden by the setting).
    pub advice: Option<AdviceInput<'a>>,
}

pub struct LeftOut {
    pub actions: Vec<Action>,
    pub probes: Probes,
    pub advice: AdviceOutput,
}

pub fn left_panel(ui: &mut Ui, inp: &LeftIn) -> LeftOut {
    let mut out = LeftOut {
        actions: Vec::new(),
        probes: Vec::new(),
        advice: AdviceOutput::default(),
    };
    let (tr, pal) = (inp.tr, inp.pal);
    let s = tr.s;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        if let Some(logo) = inp.logo {
            ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(22.0, 22.0)));
        }
        ui.label(
            RichText::new(s.app_name)
                .font(theme::semibold(16.0))
                .color(pal.text),
        );
    });
    ui.add_space(10.0);
    // The Support link goes first, pinned to the bottom, so the rest can
    // scroll in the height that is left.
    let avail = ui.available_rect_before_wrap();
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(avail)
            .layout(Layout::bottom_up(Align::Min)),
    );
    bottom.add_space(6.0);
    let link = support_link_ui(&mut bottom, &pal, s.support);
    out.probes.push(("support", link.rect));
    if link.clicked() {
        out.actions.push(Action::ShowSupport);
    }
    let list_h = avail.height() - bottom.min_rect().height() - 8.0;
    let scroll = egui::ScrollArea::vertical()
        .id_salt("left-panel")
        .max_height(list_h.max(0.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            iface_card(ui, inp);
            ui.add_space(8.0);
            conn_card(ui, inp);
            if inp.status == Status::Running {
                if let Some(a) = &inp.advice {
                    ui.add_space(8.0);
                    card(ui, &pal, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(icon::LIGHTBULB)
                                    .font(theme::icon_font(13.0))
                                    .color(pal.caution),
                            );
                            ui.label(RichText::new(s.advice).font(theme::semibold(13.5)));
                        });
                        out.advice = advice_view::show(ui, a);
                    });
                }
                ui.add_space(8.0);
                band_counts(ui, inp);
                ui.add_space(6.0);
                legend(ui, inp);
            }
        });
    // When the list is taller than the panel, its cut edges fade into the
    // panel.
    let r = scroll.inner_rect;
    let top = scroll.state.clamped_offset().y > 0.5;
    let bottom = scroll.state.clamped_offset().y + r.height() < scroll.content_size.y - 0.5;
    widgets::fade_edges(ui.painter(), r, pal.side, top, bottom);
    out
}

/// A card frame of the left panel.
fn card<R>(ui: &mut Ui, pal: &Pal, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.divider))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui)
        })
        .inner
}

/// A label: value line of a card; the value is shortened to fit and shows
/// in full on hover.
fn card_line(ui: &mut Ui, pal: &Pal, label_w: f32, label: &str, value: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(label_w, 16.0), Sense::hover());
        ui.painter().text(
            r.right_center(),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(12.0),
            pal.text_faint,
        );
        ui.add_space(4.0);
        let font = FontId::proportional(12.5);
        let w = ui.available_width();
        let v = widgets::fit_text(ui, value, &font, w, false);
        let short = v != value;
        let resp = ui.label(RichText::new(v).font(font).color(color));
        if short {
            resp.on_hover_text(value);
        }
    });
}

/// The width of the widest label (form style, right-aligned).
fn label_width(ui: &Ui, pal: &Pal, labels: &[&str]) -> f32 {
    labels
        .iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap(l.to_string(), FontId::proportional(12.0), pal.text)
                .size()
                .x
        })
        .fold(0.0_f32, f32::max)
        .ceil()
}

/// The Wi-Fi adapter: description, state, the 6 GHz hint.
fn iface_card(ui: &mut Ui, inp: &LeftIn) {
    let (tr, pal) = (inp.tr, inp.pal);
    let s = tr.s;
    card(ui, &pal, |ui| {
        widgets::caption(ui, s.card_adapter);
        let Some(a) = inp.iface else {
            let text = match inp.status {
                Status::Starting => s.st_starting,
                _ => s.no_adapter_card,
            };
            ui.label(RichText::new(text).color(pal.text_dim).size(12.5));
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::WIFI)
                    .font(theme::icon_font(15.0))
                    .color(pal.accent),
            );
            let w = ui.available_width();
            let name = widgets::fit_text(ui, &a.description, &theme::semibold(13.0), w, false);
            let short = name != a.description;
            let r = ui.label(RichText::new(name).font(theme::semibold(13.0)));
            if short {
                r.on_hover_text(&a.description);
            }
        });
        // State · 6 GHz hint on one line; on a narrow panel the hint gets
        // a line of its own (under the state, without the separator)
        // rather than widening the card.
        let state = tr.iface_state(&a.state);
        let (hint, hint_color) = if a.six_ghz {
            (s.six_possible, colors::band_color(Band::G6, pal.dark))
        } else {
            (s.six_no, pal.text_faint)
        };
        let font = egui::FontId::proportional(12.0);
        let width = |t: &str| {
            ui.painter()
                .layout_no_wrap(t.to_string(), font.clone(), pal.text)
                .size()
                .x
        };
        let one_line = 8.0 + 6.0 + width(&state) + 6.0 + width("·") + 6.0 + width(hint)
            <= ui.available_width();
        let hint_label = |ui: &mut Ui| {
            ui.label(RichText::new(hint).size(12.0).color(hint_color))
                .on_hover_text(s.six_tip);
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if !one_line {
                // Text-high rows, so the hint sits right under the state.
                ui.spacing_mut().interact_size.y = 16.0;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let dot = if a.connected {
                    pal.success
                } else {
                    pal.text_faint
                };
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.5, dot);
                ui.label(RichText::new(&state).size(12.0).color(pal.text_dim));
                if one_line {
                    ui.label(RichText::new("·").size(12.0).color(pal.text_faint));
                    hint_label(ui);
                }
            });
            if !one_line {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(14.0);
                    hint_label(ui);
                });
            }
        });
    });
}

/// The connected network: SSID, signal, channel, rate, security, standard.
fn conn_card(ui: &mut Ui, inp: &LeftIn) {
    let (tr, pal) = (inp.tr, inp.pal);
    let s = tr.s;
    card(ui, &pal, |ui| {
        widgets::caption(ui, s.card_connected);
        let Some(c) = inp.conn else {
            let text = match inp.status {
                _ if inp.conn_known => s.not_connected,
                Status::ConsentDenied => s.conn_unknown,
                Status::NoAdapter | Status::AdapterGone | Status::Stopped => s.not_connected,
                Status::Starting | Status::Running => s.st_waiting,
            };
            ui.label(RichText::new(text).color(pal.text_dim).size(12.5));
            return;
        };
        let w = ui.available_width();
        let name = widgets::fit_text(ui, &c.ssid, &theme::semibold(15.0), w, false);
        ui.label(RichText::new(name).font(theme::semibold(15.0)));
        if let Some(r) = c.rssi {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr.dbm(r))
                        .font(theme::semibold(13.0))
                        .color(colors::signal_color(r, pal.dark)),
                );
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
                let bar = Rect::from_min_size(
                    pos2(rect.left(), rect.center().y - 2.5),
                    vec2(rect.width().min(140.0), 5.0),
                );
                widgets::bar(
                    ui.painter(),
                    bar,
                    colors::signal_fraction(r),
                    colors::signal_color(r, pal.dark),
                    pal.bar_track,
                );
            });
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        let lw = label_width(
            ui,
            &pal,
            &[
                s.card_channel,
                s.card_rate,
                s.card_security,
                s.card_standard,
            ],
        );
        if let Some(ch) = &c.channel {
            let color = c.band.map_or(pal.text, |b| colors::band_color(b, pal.dark));
            card_line(ui, &pal, lw, s.card_channel, ch, color);
        }
        if let Some(r) = &c.rate {
            card_line(ui, &pal, lw, s.card_rate, r, pal.text);
        }
        if let Some(sec) = &c.security {
            let color = c
                .sec_class
                .map_or(pal.text, |k| colors::sec_class_color(k, pal.dark));
            card_line(ui, &pal, lw, s.card_security, sec, color);
        }
        if let Some(g) = c.generation {
            card_line(ui, &pal, lw, s.card_standard, tr.generation(g), pal.text);
        }
    });
}

/// Access points per band.
fn band_counts(ui: &mut Ui, inp: &LeftIn) {
    let (tr, pal) = (inp.tr, inp.pal);
    widgets::caption(ui, tr.s.bands);
    ui.spacing_mut().item_spacing.y = 2.0;
    let bands: &[Band] = if inp.six {
        &[Band::G2_4, Band::G5, Band::G6]
    } else {
        &[Band::G2_4, Band::G5]
    };
    for &b in bands {
        let n = inp.counts.bands.get(b);
        swatch_row(
            ui,
            &pal,
            colors::band_color(b, pal.dark),
            tr.band(b),
            Some(n),
            true,
        );
    }
}

/// One legend row: a round swatch, text and a count on the right.
fn swatch_row(ui: &mut Ui, pal: &Pal, color: Color32, text: &str, n: Option<usize>, round: bool) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
        if round {
            ui.painter().circle_filled(r.center(), 4.5, color);
        } else {
            ui.painter().rect_filled(
                Rect::from_center_size(r.center(), vec2(10.0, 10.0)),
                2.0,
                color,
            );
        }
        let w = ui.available_width() - 36.0;
        let t = widgets::fit_text(ui, text, &FontId::proportional(12.5), w, false);
        ui.label(RichText::new(t).size(12.5).color(pal.text));
        if let Some(n) = n {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(n.to_string())
                        .size(12.0)
                        .color(pal.text_faint),
                );
            });
        }
    });
}

/// The legend of the color mode.
fn legend(ui: &mut Ui, inp: &LeftIn) {
    let (tr, pal) = (inp.tr, inp.pal);
    widgets::caption(ui, tr.s.legend);
    ui.spacing_mut().item_spacing.y = 2.0;
    for row in inp.legend {
        swatch_row(ui, &pal, row.color, &row.text, Some(row.count), false);
    }
    if inp.legend_more > 0 {
        ui.label(
            RichText::new(tr.more(inp.legend_more))
                .size(12.0)
                .color(pal.text_faint),
        );
    }
}

/// The legend rows of the color mode over `entries` (the visible access
/// points), at most `max` rows (network names by count; security and
/// generations in their fixed order); returns the rows and how many more
/// names there are.
pub fn legend_rows(
    tr: Tr,
    mode: ColorMode,
    dark: bool,
    entries: &[&Bss],
    max: usize,
) -> (Vec<LegendRow>, usize) {
    match mode {
        ColorMode::Ssid => {
            let mut names: Vec<(Vec<u8>, String, usize)> = Vec::new();
            let mut hidden = 0;
            for b in entries {
                if b.hidden {
                    hidden += 1;
                    continue;
                }
                match names.iter_mut().find(|(k, _, _)| *k == b.ssid) {
                    Some(e) => e.2 += 1,
                    None => {
                        names.push((b.ssid.clone(), b.ssid_or(tr.s.hidden_ssid).to_string(), 1))
                    }
                }
            }
            names.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
            let more = names.len().saturating_sub(max);
            let mut rows: Vec<LegendRow> = names
                .into_iter()
                .take(max)
                .map(|(k, name, n)| LegendRow {
                    color: colors::ssid_color(&k, false, dark),
                    text: name,
                    count: n,
                })
                .collect();
            if hidden > 0 {
                rows.push(LegendRow {
                    color: colors::hidden_color(dark),
                    text: tr.s.legend_hidden.to_string(),
                    count: hidden,
                });
            }
            (rows, more)
        }
        ColorMode::Security => {
            let rows = SecClass::ALL
                .into_iter()
                .map(|c| LegendRow {
                    color: colors::sec_class_color(c, dark),
                    text: tr.sec_class(c).to_string(),
                    count: entries
                        .iter()
                        .filter(|b| SecClass::of(b.security.auth) == c)
                        .count(),
                })
                .filter(|r| r.count > 0)
                .collect();
            (rows, 0)
        }
        ColorMode::Generation => {
            let rows = colors::GENERATIONS
                .into_iter()
                .map(|g| LegendRow {
                    color: colors::generation_color(g, dark),
                    text: tr.generation(g).to_string(),
                    count: entries.iter().filter(|b| b.generation == g).count(),
                })
                .filter(|r| r.count > 0)
                .collect();
            (rows, 0)
        }
    }
}

/// A quiet "♥ Support" text link, centered (from RingScan).
fn support_link_ui(ui: &mut Ui, pal: &Pal, text: &str) -> egui::Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), pal.text_dim);
    let w = galley.size().x + 22.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let rect = Rect::from_center_size(row.center(), vec2(w + 12.0, 24.0));
    let resp = ui
        .interact(rect, egui::Id::unique("support-link"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 4.0, pal.card_hover);
    }
    let color = if resp.hovered() {
        pal.text
    } else {
        pal.text_dim
    };
    let x = rect.left() + 6.0;
    p.text(
        pos2(x + 7.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon::HEART,
        theme::icon_font(12.0),
        crate::support::heart_color(pal),
    );
    p.text(
        pos2(x + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
    resp
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

pub struct StatusIn<'a> {
    pub tr: Tr,
    pub pal: Pal,
    pub view: &'a AirView,
    pub counts: Counts,
    /// Seconds since the latest snapshot arrived.
    pub last_scan: Option<i64>,
    pub time: f64,
    /// While a filter (search or band) is active: the rows shown and all
    /// rows.
    pub shown: Option<(usize, usize)>,
}

pub struct StatusOut {
    pub probes: Probes,
}

pub fn status_bar(ui: &mut Ui, inp: &StatusIn, st: &mut Settings) -> StatusOut {
    let (tr, pal) = (inp.tr, inp.pal);
    let s = tr.s;
    let v = inp.view;
    let mut probes = Vec::new();
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let font = FontId::proportional(12.5);
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        let (text, dot) = match v.status {
            Status::Starting => (s.st_starting.to_string(), None),
            Status::ConsentDenied => (s.st_consent.to_string(), Some(pal.danger)),
            Status::NoAdapter => (s.st_no_adapter.to_string(), Some(pal.caution)),
            Status::AdapterGone | Status::Stopped => (s.st_gone.to_string(), Some(pal.caution)),
            Status::Running if v.paused => (s.st_paused.to_string(), Some(pal.text_faint)),
            Status::Running => match inp.last_scan {
                Some(secs) => (tr.last_scan(secs), Some(pal.success)),
                None => (s.st_waiting.to_string(), None),
            },
        };
        match dot {
            Some(c) => {
                ui.painter().circle_filled(rect.center(), 4.0, c);
            }
            None => widgets::spinner(ui.painter(), rect.center(), 6.0, pal.accent, inp.time),
        }
        ui.label(
            RichText::new(text)
                .font(theme::semibold(12.5))
                .color(pal.text),
        );
        if v.status == Status::Running && v.snapshot().is_some_and(|s| s.from_cache) {
            ui.label(
                RichText::new(format!("({})", s.st_from_cache))
                    .size(12.0)
                    .color(pal.caution),
            )
            .on_hover_text(s.st_from_cache_tip);
        }
        if v.snapshot().is_some() {
            let notes_w = if v.notes.is_empty() {
                0.0
            } else {
                ui.painter()
                    .layout_no_wrap(
                        tr.n_notes(v.notes.len() as u64),
                        FontId::proportional(12.0),
                        pal.text,
                    )
                    .size()
                    .x
                    + 44.0
            };
            let divider = |ui: &mut Ui| {
                let (r, _) = ui.allocate_exact_size(vec2(1.0, 14.0), Sense::hover());
                ui.painter()
                    .vline(r.center().x, r.y_range(), Stroke::new(1.0, pal.divider));
            };
            divider(ui);
            if let Some((n, total)) = inp.shown {
                ui.label(
                    RichText::new(tr.shown_of(n as u64, total as u64))
                        .font(theme::semibold(12.5))
                        .color(pal.accent),
                );
                divider(ui);
            }
            let c = inp.counts;
            let line = tr.counts_line(c.networks, c.aps, c.hidden);
            let w = (ui.available_width() - 120.0 - notes_w).max(40.0);
            let short = widgets::fit_text(ui, &line, &font, w, false);
            let cut = short != line;
            let resp = ui.label(RichText::new(short).font(font.clone()).color(pal.text_dim));
            if cut {
                resp.on_hover_text(line);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (glyph, tip, probe, on) in [
                (
                    icon::PANEL_RIGHT,
                    s.toggle_table_tip,
                    "toggle-table",
                    &mut st.right_panel,
                ),
                (
                    icon::CHART,
                    s.toggle_history_tip,
                    "toggle-history",
                    &mut st.history_panel,
                ),
                (
                    icon::LIGHTBULB,
                    s.toggle_advice_tip,
                    "toggle-advice",
                    &mut st.advice_panel,
                ),
                (
                    icon::PANEL_LEFT,
                    s.toggle_left_tip,
                    "toggle-left",
                    &mut st.left_panel,
                ),
            ] {
                let r = small_icon_button(ui, glyph, tip, *on);
                probes.push((probe, r.rect));
                if r.clicked() {
                    *on = !*on;
                }
            }
            if !v.notes.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(1.0, 14.0), Sense::hover());
                ui.painter()
                    .vline(r.center().x, r.y_range(), Stroke::new(1.0, pal.divider));
                let b = egui::Button::new((
                    RichText::new(icon::WARNING)
                        .font(theme::icon_font(12.0))
                        .color(pal.caution),
                    RichText::new(tr.n_notes(v.notes.len() as u64))
                        .size(12.0)
                        .color(pal.text_dim),
                ))
                .frame_when_inactive(false)
                .min_size(vec2(0.0, 22.0));
                let resp = ui.add(b);
                probes.push(("notes", resp.rect));
                egui::Popup::menu(&resp)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_max_width(380.0);
                        ui.label(RichText::new(s.notes).font(theme::semibold(13.5)));
                        for n in &v.notes {
                            ui.add_space(2.0);
                            ui.label(RichText::new(tr.note(n)).size(12.5).color(pal.text));
                        }
                    });
            }
        });
    });
    StatusOut { probes }
}

/// A 22 px icon button that fits the status bar; `on` draws it pressed.
fn small_icon_button(ui: &mut Ui, glyph: &str, tooltip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let pal = theme::current(ui.ctx());
    let fill = if resp.is_pointer_button_down_on() {
        pal.card_pressed
    } else if resp.hovered() {
        pal.card_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        theme::icon_font(12.0),
        if on { pal.text } else { pal.text_faint },
    );
    resp.on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------
// Status screens (consent, no adapter, adapter gone)
// ---------------------------------------------------------------------------

/// The screen in place of the ring when there is nothing to show: the
/// location consent (what and why, the two switches, "Open location
/// settings", Try again), no Wi-Fi adapter, the adapter gone. `None` for
/// the other states.
pub fn status_screen(
    ui: &mut Ui,
    tr: Tr,
    pal: &Pal,
    status: Status,
) -> Option<(Vec<Action>, Probes)> {
    let s = tr.s;
    let (glyph, title, color) = match status {
        Status::ConsentDenied => (icon::LOCATION, s.consent_title, pal.accent),
        Status::NoAdapter => (icon::WIFI, s.no_adapter_title, pal.caution),
        Status::AdapterGone | Status::Stopped => (icon::WIFI, s.gone_title, pal.caution),
        Status::Starting | Status::Running => return None,
    };
    let mut actions = Vec::new();
    let mut probes: Probes = Vec::new();
    let rect = ui.available_rect_before_wrap();
    let w = (rect.width() - 80.0).clamp(280.0, 560.0);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Center)),
    );
    let ui = &mut child;
    ui.add_space((rect.height() * 0.14).clamp(16.0, 120.0));
    ui.allocate_ui(vec2(w, rect.height()), |ui| {
        ui.set_width(w);
        ui.vertical(|ui| {
            // Icon in a soft circle.
            let (r, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
            let c = pos2(r.left() + 32.0, r.center().y);
            ui.painter()
                .circle_filled(c, 30.0, color.gamma_multiply(0.14));
            ui.painter().text(
                c,
                Align2::CENTER_CENTER,
                glyph,
                theme::icon_font(26.0),
                color,
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new(title)
                    .font(theme::semibold(20.0))
                    .color(pal.text),
            );
            ui.add_space(8.0);
            match status {
                Status::ConsentDenied => {
                    ui.label(RichText::new(s.consent_what).size(14.0).color(pal.text));
                    ui.add_space(4.0);
                    ui.label(RichText::new(s.consent_why).size(13.0).color(pal.text_dim));
                    ui.add_space(12.0);
                    ui.label(RichText::new(s.consent_steps).size(13.5).color(pal.text));
                    ui.add_space(2.0);
                    for (i, step) in [s.consent_step1, s.consent_step2].iter().enumerate() {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                            ui.painter().circle_filled(
                                r.center(),
                                10.0,
                                pal.accent.gamma_multiply(0.16),
                            );
                            ui.painter().text(
                                r.center(),
                                Align2::CENTER_CENTER,
                                (i + 1).to_string(),
                                theme::semibold(12.0),
                                pal.accent,
                            );
                            ui.label(RichText::new(*step).size(13.5).color(pal.text));
                        });
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let b = widgets::filled_button(
                            ui,
                            s.consent_open,
                            pal.accent,
                            pal.accent_hover,
                            pal.on_accent,
                        );
                        probes.push(("open-location", b.rect));
                        if b.clicked() {
                            actions.push(Action::OpenLocationSettings);
                        }
                        let b = widgets::plain_button(ui, s.consent_retry);
                        probes.push(("retry", b.rect));
                        if b.clicked() {
                            actions.push(Action::Restart);
                        }
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(icon::LOCK)
                                .font(theme::icon_font(12.0))
                                .color(pal.success),
                        );
                        ui.label(
                            RichText::new(s.consent_promise)
                                .size(12.5)
                                .color(pal.text_dim),
                        );
                    });
                    ui.add_space(4.0);
                    let l = ui.add(
                        egui::Button::new(
                            RichText::new(s.consent_learn).size(12.5).color(pal.accent),
                        )
                        .frame(false),
                    );
                    probes.push(("consent-learn", l.rect));
                    if l.clicked() {
                        actions.push(Action::OpenUrl(crate::platform::CONSENT_DOC_URL));
                    }
                }
                _ => {
                    let text = if status == Status::NoAdapter {
                        s.no_adapter_text
                    } else {
                        s.gone_text
                    };
                    ui.label(RichText::new(text).size(14.0).color(pal.text_dim));
                    ui.add_space(14.0);
                    let b = widgets::plain_button(ui, s.retry);
                    probes.push(("retry", b.rect));
                    if b.clicked() {
                        actions.push(Action::Restart);
                    }
                }
            }
        });
    });
    Some((actions, probes))
}

// ---------------------------------------------------------------------------
// About
// ---------------------------------------------------------------------------

/// The About dialog while `open`; returns the Close button's rect. The
/// project link adds [`Action::OpenUrl`] to `actions`.
pub fn about_dialog(
    ctx: &egui::Context,
    tr: Tr,
    pal: &Pal,
    open: &mut bool,
    actions: &mut Vec<Action>,
) -> Option<Rect> {
    if !*open {
        return None;
    }
    let s = tr.s;
    let mut close = None;
    let resp = crate::dialogs::modal("about-dialog", pal).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(
            RichText::new(format!("AirRing {}", env!("CARGO_PKG_VERSION")))
                .font(theme::semibold(20.0))
                .color(pal.text),
        );
        ui.add_space(4.0);
        ui.label(RichText::new(s.about_text).color(pal.text_dim));
        ui.add_space(10.0);
        let oui_date = airring_core::oui::data_date().unwrap_or("—");
        ui.label(
            RichText::new(tr.oui_data(oui_date))
                .size(13.0)
                .color(pal.text),
        );
        ui.label(
            RichText::new(airring_core::oui::ATTRIBUTION)
                .size(12.0)
                .color(pal.text_dim),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(s.about_licenses)
                .size(12.5)
                .color(pal.text_dim),
        );
        ui.add_space(6.0);
        let link = ui.add(
            egui::Button::new((
                RichText::new(icon::LINK)
                    .font(theme::icon_font(12.0))
                    .color(pal.accent),
                RichText::new(crate::platform::PROJECT_URL.trim_start_matches("https://"))
                    .size(12.5)
                    .color(pal.accent),
            ))
            .frame(false),
        );
        crate::harness::probe(ctx, "about-link", link.rect);
        if link.clicked() {
            actions.push(Action::OpenUrl(crate::platform::PROJECT_URL));
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let b = widgets::plain_button(ui, s.close);
            close = Some(b.rect);
            if b.clicked() {
                *open = false;
            }
        });
    });
    if resp.should_close() {
        *open = false;
    }
    close
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::demo_snapshot;

    #[test]
    fn legend_rows_follow_the_mode() {
        let snap = demo_snapshot(1, 6_000);
        let entries: Vec<&Bss> = snap.bss.iter().collect();
        let tr = Tr::new(airring_core::Lang::En);
        let (rows, more) = legend_rows(tr, ColorMode::Ssid, false, &entries, 6);
        assert!(rows.len() <= 7);
        let named: usize = rows.iter().map(|r| r.count).sum();
        assert!(named <= entries.len());
        assert!(more > 0 || rows.len() < 7);
        // Most access points first.
        let first = rows.iter().take_while(|r| r.text != tr.s.legend_hidden);
        let counts: Vec<usize> = first.map(|r| r.count).collect();
        assert!(counts.windows(2).all(|w| w[0] >= w[1]), "{counts:?}");
        for mode in [ColorMode::Security, ColorMode::Generation] {
            let (rows, more) = legend_rows(tr, mode, true, &entries, 6);
            assert_eq!(more, 0);
            assert_eq!(rows.iter().map(|r| r.count).sum::<usize>(), entries.len());
        }
    }
}
