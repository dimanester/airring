//! Dialogs and toast notifications (from RingScan via LanRing).
//!
//! * A [`Confirm`] asks before something the user should think about
//!   twice (forgetting every label and pin). Keyboard focus starts on
//!   **Cancel**, so Enter never confirms by accident; Esc and a click on
//!   the backdrop cancel too.
//! * A [`LabelEdit`] asks for the user's name of an access point ("Set
//!   label…" in the context menu): Enter saves, Esc cancels, an empty text
//!   removes the label.
//! * [`Toasts`] are short messages in the corner of the ring.

use airring_core::Mac;
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Stroke, StrokeKind, pos2,
    vec2,
};

use crate::i18n::Tr;
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// What a confirmation is for; confirming applies it.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfirmKind {
    /// Forget every label and pin.
    ClearLabels {
        /// Labels and pins there are, for the text.
        count: usize,
    },
}

/// A pending confirmation.
#[derive(Clone, Debug)]
pub struct Confirm {
    pub kind: ConfirmKind,
    /// Frames shown so far (focus goes to Cancel on the first one).
    pub frames: u32,
    /// Screen rects of the confirm and cancel buttons as last drawn
    /// (harness probes `@btn:ok` / `@btn:cancel`).
    pub ok_rect: Option<Rect>,
    pub cancel_rect: Option<Rect>,
}

impl Confirm {
    pub fn new(kind: ConfirmKind) -> Confirm {
        Confirm {
            kind,
            frames: 0,
            ok_rect: None,
            cancel_rect: None,
        }
    }
}

/// Result of showing a dialog this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Pending,
    Cancel,
    Confirm,
}

/// The standard modal frame of AirRing's dialogs.
pub fn modal(id: &str, pal: &Pal) -> egui::Modal {
    egui::Modal::new(Id::unique(id))
        .backdrop_color(Color32::from_black_alpha(if pal.dark { 120 } else { 70 }))
        .frame(
            egui::Frame::new()
                .fill(pal.card)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(24))
                .shadow(egui::Shadow {
                    offset: [0, 8],
                    blur: 32,
                    spread: 0,
                    color: Color32::from_black_alpha(if pal.dark { 120 } else { 60 }),
                }),
        )
}

pub fn show_confirm(ctx: &egui::Context, c: &mut Confirm, tr: Tr, pal: &Pal) -> Answer {
    let s = tr.s;
    let mut answer = Answer::Pending;
    let first = c.frames == 0;
    c.frames += 1;
    let (title, body, ok_text, danger) = match &c.kind {
        ConfirmKind::ClearLabels { count } => (
            s.dlg_clear_labels_title,
            tr.clear_labels_text(*count),
            s.btn_forget,
            true,
        ),
    };
    let resp = modal("confirm-dialog", pal).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::WARNING)
                    .font(theme::icon_font(20.0))
                    .color(if danger { pal.danger } else { pal.caution }),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(title)
                    .font(theme::semibold(20.0))
                    .color(pal.text),
            );
        });
        ui.add_space(12.0);
        ui.label(RichText::new(body).color(pal.text));
        ui.add_space(20.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let cancel = widgets::plain_button(ui, s.cancel);
            let ok = if danger {
                widgets::filled_button(ui, ok_text, pal.danger, pal.danger_hover, pal.on_danger)
            } else {
                widgets::filled_button(ui, ok_text, pal.accent, pal.accent_hover, pal.on_accent)
            };
            c.ok_rect = Some(ok.rect);
            c.cancel_rect = Some(cancel.rect);
            if first {
                cancel.request_focus();
            }
            if cancel.clicked() {
                answer = Answer::Cancel;
            }
            if ok.clicked() {
                answer = Answer::Confirm;
            }
        });
    });
    if resp.should_close() && answer == Answer::Pending {
        answer = Answer::Cancel;
    }
    answer
}

/// The "Set label…" dialog.
#[derive(Clone, Debug)]
pub struct LabelEdit {
    /// The access point.
    pub bssid: Mac,
    /// What it is called now (SSID or "hidden"), for the text.
    pub name: String,
    /// The label as typed.
    pub text: String,
    /// Frames shown so far (the text field takes the focus on the first).
    pub frames: u32,
    /// Button rects as last drawn (`@btn:label-save`, `@btn:label-cancel`).
    pub save_rect: Option<Rect>,
    pub cancel_rect: Option<Rect>,
}

impl LabelEdit {
    pub fn new(bssid: Mac, name: String, current: Option<&str>) -> LabelEdit {
        LabelEdit {
            bssid,
            name,
            text: current.unwrap_or_default().to_string(),
            frames: 0,
            save_rect: None,
            cancel_rect: None,
        }
    }
}

/// Shows the label dialog; `Confirm` means "save `e.text`".
pub fn show_label_edit(ctx: &egui::Context, e: &mut LabelEdit, tr: Tr, pal: &Pal) -> Answer {
    let s = tr.s;
    let mut answer = Answer::Pending;
    let first = e.frames == 0;
    e.frames += 1;
    let resp = modal("label-dialog", pal).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::TAG)
                    .font(theme::icon_font(20.0))
                    .color(pal.accent),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(s.dlg_label_title)
                    .font(theme::semibold(20.0))
                    .color(pal.text),
            );
        });
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!("{} · {}", e.name, e.bssid))
                .size(13.0)
                .color(pal.text_dim),
        );
        ui.add_space(10.0);
        let te = ui.add(
            egui::TextEdit::singleline(&mut e.text)
                .hint_text(RichText::new(s.label_hint).color(pal.text_faint))
                .char_limit(crate::settings::MAX_LABEL_CHARS)
                .desired_width(f32::INFINITY)
                .margin(vec2(8.0, 6.0))
                .id(Id::unique("label-edit")),
        );
        crate::harness::probe(ui.ctx(), "label-text", te.rect);
        if first {
            te.request_focus();
        }
        let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(20.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let cancel = widgets::plain_button(ui, s.cancel);
            let save =
                widgets::filled_button(ui, s.btn_save, pal.accent, pal.accent_hover, pal.on_accent);
            e.save_rect = Some(save.rect);
            e.cancel_rect = Some(cancel.rect);
            if cancel.clicked() {
                answer = Answer::Cancel;
            }
            if save.clicked() || enter {
                answer = Answer::Confirm;
            }
        });
    });
    if resp.should_close() && answer == Answer::Pending {
        answer = Answer::Cancel;
    }
    answer
}

/// A short message in the bottom-right corner.
pub struct Toast {
    pub text: String,
    pub error: bool,
    pub born: f64,
}

#[derive(Default)]
pub struct Toasts {
    pub items: Vec<Toast>,
}

const TOAST_SECS: f64 = 4.0;

impl Toasts {
    pub fn info(&mut self, text: impl Into<String>, now: f64) {
        self.push(text.into(), false, now);
    }

    pub fn error(&mut self, text: impl Into<String>, now: f64) {
        self.push(text.into(), true, now);
    }

    fn push(&mut self, text: String, error: bool, now: f64) {
        self.items.retain(|t| t.text != text);
        self.items.push(Toast {
            text,
            error,
            born: now,
        });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    /// Paints the toasts above `area`'s bottom-right corner.
    pub fn show(&mut self, ctx: &egui::Context, area: Rect, pal: &Pal, now: f64) {
        self.items.retain(|t| now - t.born < TOAST_SECS);
        if self.items.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::unique("toasts"),
        ));
        let mut y = area.bottom() - 16.0;
        for t in self.items.iter().rev() {
            let age = now - t.born;
            let alpha = (((TOAST_SECS - age) / 0.3).min(age / 0.15)).clamp(0.0, 1.0) as f32;
            let font = FontId::proportional(13.5);
            let galley = painter.layout(t.text.clone(), font, pal.text, 360.0);
            let size = galley.size() + vec2(48.0, 22.0);
            let rect = Rect::from_min_size(pos2(area.right() - 16.0 - size.x, y - size.y), size);
            painter.rect(
                rect.translate(vec2(0.0, 3.0)),
                8.0,
                pal.shadow.gamma_multiply(alpha * 0.6),
                Stroke::NONE,
                StrokeKind::Inside,
            );
            painter.rect(
                rect,
                8.0,
                pal.card.gamma_multiply(alpha),
                Stroke::new(1.0, pal.border.gamma_multiply(alpha)),
                StrokeKind::Inside,
            );
            let (glyph, color) = if t.error {
                (icon::WARNING, pal.danger)
            } else {
                (icon::INFO, pal.accent)
            };
            painter.text(
                pos2(rect.left() + 20.0, rect.center().y),
                Align2::CENTER_CENTER,
                glyph,
                theme::icon_font(15.0),
                color.gamma_multiply(alpha),
            );
            painter.galley(
                pos2(rect.left() + 36.0, rect.top() + 11.0),
                galley,
                pal.text.gamma_multiply(alpha),
            );
            y = rect.top() - 8.0;
        }
    }
}
