//! The channel advice card (left panel, toggleable; SPEC.md §1.4).
//!
//! Behind the advice contract (see the crate README): [`AdviceInput`] in,
//! [`AdviceOutput`] out, [`show`] adds the card's content to `ui`.
//!
//! * **Verdict** first: a tinted box with one sentence about the own
//!   network ("Your channel 44 is fine" / "Channel 36 (80 MHz) would be
//!   quieter" with "Switch it in your router's Wi-Fi settings", the
//!   estimated gain and the caveats of that channel), or what to read the
//!   list as when the adapter is not connected. The verdict is the
//!   snapshot's, with the view's hysteresis applied (`model.rs`).
//! * **Per band** (the band chip filters; 6 GHz only when it shows): the
//!   band and the width ranked first, then the three best channels at
//!   that width, plus the own channel when it ranks lower. Each line:
//!   "Channel N", the width, a "yours" chip on the own channel, a score
//!   bar, and under it the caveat chips (DFS, not all devices, 1/5/9/13
//!   plan; each with its tooltip) and the reason in words, wrapped (never
//!   cut). "Show all (N)" opens every option of the band, the other
//!   widths under their own heading (kept in egui's memory per band, not
//!   persisted).
//! * **Scores are relative to the band** ([`BandScale`]): a bar's length
//!   is the score over the band's busiest option (at least
//!   [`QUIET_SCALE`], so a quiet band keeps short bars), and its color
//!   compares it with the band's quietest option: green for nothing heard
//!   or close to the quietest, amber further off, red only for options
//!   both far off and busy. Where even the quietest option is busy
//!   ([`ALL_BUSY`]) a calm note says so and names the first channel as
//!   the least crowded (or the least crowded without caveats), so the
//!   recommendation never reads as a warning.
//! * A footer says what it is: an estimate from what this PC hears.
//!
//! Hovering a line reports its band and occupied range (the ring may
//! highlight it). Probes: `advice-<band>-<i>` (lines in order),
//! `advice-more-<band>` (the show-all link).

use airring_core::advice::{Advice, BandAdvice, Candidate, Reason, Verdict};
use airring_core::types::{Band, FreqRange};
use eframe::egui::{
    self, Color32, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::colors;
use crate::i18n::{BusyPick, Tr};
use crate::settings::BandFilter;
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// Candidates shown per band before "Show all".
pub const PER_BAND: usize = 3;
/// Height of a candidate line of two rows (points); a wrapped reason
/// makes it taller.
const LINE_H: f32 = 40.0;

/// What the app gives the card every frame.
pub struct AdviceInput<'a> {
    /// The latest snapshot's advice (`None` before the first one).
    pub advice: Option<&'a Advice>,
    /// The band chip: only that band's block shows.
    pub band: BandFilter,
    /// Show the 6 GHz block when the advice has one.
    pub six: bool,
    pub pal: &'a Pal,
    pub tr: Tr,
}

/// What the card reports back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdviceOutput {
    /// The candidate under the pointer: its band and occupied range.
    pub hovered: Option<(Band, FreqRange)>,
}

/// The lines the card shows for one band before "Show all": the
/// [`PER_BAND`] best at the ranked width, then the own channel's line
/// when it ranks lower (`true` = it is that extra line).
pub fn top(ba: &BandAdvice) -> Vec<(&Candidate, bool)> {
    let ranked = &ba.candidates[..ba.ranked_len()];
    let mut out: Vec<(&Candidate, bool)> =
        ranked.iter().take(PER_BAND).map(|c| (c, false)).collect();
    if let Some(cur) = ranked.iter().skip(PER_BAND).find(|c| c.current) {
        out.push((cur, true));
    }
    out
}

/// The least score a full bar stands for: in a quiet band the bars stay
/// short.
pub const QUIET_SCALE: f32 = 2.0;
/// From this score on a channel is busy (about two strong neighbors
/// sharing it): red is kept for options this busy.
pub const BUSY_SCORE: f32 = 1.5;
/// When the band's quietest option scores this much (about one strong
/// neighbor and a few more on every option), the band is called busy.
pub const ALL_BUSY: f32 = 1.0;
/// Up to this many times the quietest option's score a bar is green …
const NEAR_BEST: f32 = 1.35;
/// … and amber up to this many times (or below [`BUSY_SCORE`]).
const FAR_FROM_BEST: f32 = 3.0;

/// The scale of a band's bars: its quietest and busiest options (at the
/// ranked width).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandScale {
    /// The lowest score.
    pub best: f32,
    /// The highest score.
    pub worst: f32,
}

impl BandScale {
    /// The scale of a band's ranked options.
    pub fn of(ba: &BandAdvice) -> BandScale {
        let ranked = &ba.candidates[..ba.ranked_len()];
        let best = ranked.iter().map(|c| c.score).fold(f32::INFINITY, f32::min);
        let worst = ranked.iter().map(|c| c.score).fold(0.0, f32::max);
        BandScale {
            best: if best.is_finite() { best } else { 0.0 },
            worst,
        }
    }

    /// How long a score bar is (0…1): the score over the band's busiest
    /// option, at least [`QUIET_SCALE`]; a score above zero shows a
    /// sliver.
    pub fn fraction(&self, score: f32) -> f32 {
        if score <= 0.0 {
            0.0
        } else {
            (score / self.worst.max(QUIET_SCALE)).clamp(0.03, 1.0)
        }
    }

    /// Every option of the band is busy.
    pub fn all_busy(&self) -> bool {
        self.best >= ALL_BUSY
    }
}

/// The quality of a candidate within its band (the bar's color).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Nothing much heard, or about as quiet as the quietest option.
    Good,
    /// Busier than the quietest option.
    Fair,
    /// Far busier than the quietest option, and busy.
    Poor,
}

/// Where a candidate stands in its band (see the module docs).
pub fn standing(c: &Candidate, scale: &BandScale) -> Standing {
    let quiet = matches!(c.reason, Reason::Free | Reason::OnlyWeak { .. }) || c.score < 0.2;
    let ratio = c.score / scale.best.max(0.2);
    if quiet || ratio <= NEAR_BEST {
        Standing::Good
    } else if ratio <= FAR_FROM_BEST || c.score < BUSY_SCORE {
        Standing::Fair
    } else {
        Standing::Poor
    }
}

/// The bar color of a standing (the table's signal colors).
fn standing_color(st: Standing, dark: bool) -> Color32 {
    let level = match st {
        Standing::Good => -40,
        Standing::Fair => -70,
        Standing::Poor => -90,
    };
    colors::signal_color(level, dark)
}

/// The note of a busy band (`None` while its quietest option is not
/// busy): the first channel is named as the least crowded, the least
/// crowded without caveats, or the best choice.
pub fn busy_note(tr: Tr, ba: &BandAdvice) -> Option<String> {
    let scale = BandScale::of(ba);
    let first = ba.candidates.first()?;
    if !scale.all_busy() {
        return None;
    }
    let ranked = &ba.candidates[..ba.ranked_len()];
    let quieter: Vec<&Candidate> = ranked
        .iter()
        .filter(|c| c.score < first.score - 1e-3)
        .collect();
    let pick = if quieter.is_empty() {
        BusyPick::Quietest
    } else if !first.has_caveat() && quieter.iter().all(|c| c.has_caveat()) {
        BusyPick::QuietestPlain
    } else {
        BusyPick::Best
    };
    Some(tr.advice_all_busy(first.channel, pick))
}

/// The kind of verdict box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// All good.
    Fine,
    /// A better channel.
    Better,
    /// Information (not connected, own network unknown).
    Info,
}

/// The verdict as the card words it: tone, headline, the lines under it.
pub fn verdict_text(tr: Tr, advice: &Advice) -> (Tone, String, Vec<String>) {
    let s = tr.s;
    let own = advice.own_band();
    match advice.verdict {
        Verdict::Fine => (
            Tone::Fine,
            tr.advice_fine(own.and_then(|b| b.current)),
            vec![s.advice_fine_sub.to_string()],
        ),
        Verdict::Better {
            channel,
            width,
            gain,
        } => {
            let pct = (gain * 100.0).round().clamp(0.0, 100.0) as u8;
            (
                Tone::Better,
                tr.advice_better(channel, width),
                vec![s.advice_better_sub.to_string(), tr.advice_gain(pct)],
            )
        }
        Verdict::NotConnected => (
            Tone::Info,
            s.advice_not_connected.to_string(),
            vec![s.advice_not_connected_sub.to_string()],
        ),
        Verdict::Unknown => (
            Tone::Info,
            s.advice_unknown.to_string(),
            vec![s.advice_unknown_sub.to_string()],
        ),
    }
}

/// A caveat or marker chip on a line.
struct Chip {
    text: &'static str,
    color: Color32,
    tip: Option<String>,
}

/// The caveat chips of a candidate.
fn caveats(tr: Tr, pal: &Pal, c: &Candidate) -> Vec<Chip> {
    let s = tr.s;
    let mut v = Vec::new();
    if c.dfs {
        v.push(Chip {
            text: "DFS",
            color: pal.caution,
            tip: Some(format!("{}.\n{}.", s.advice_dfs_tip, s.advice_dfs_wait)),
        });
    }
    if c.limited_clients {
        v.push(Chip {
            text: s.advice_limited,
            color: pal.caution,
            tip: Some(s.advice_limited_tip.to_string()),
        });
    } else if c.alt_plan {
        v.push(Chip {
            text: "1/5/9/13",
            color: pal.text_dim,
            tip: Some(s.advice_plan_tip.to_string()),
        });
    }
    v
}

/// Paints a chip with its left edge at `x`, centered on `y`; returns its
/// rect.
/// The width `paint_chip` gives `chip`.
fn chip_width(ui: &Ui, chip: &Chip) -> f32 {
    let g = ui.painter().layout_no_wrap(
        chip.text.to_string(),
        FontId::proportional(10.5),
        chip.color,
    );
    g.size().x + 10.0
}

fn paint_chip(ui: &Ui, x: f32, y: f32, chip: &Chip, dark: bool) -> Rect {
    let font = FontId::proportional(10.5);
    let g = ui
        .painter()
        .layout_no_wrap(chip.text.to_string(), font, chip.color);
    let r = Rect::from_min_size(pos2(x, y - 8.0), vec2(g.size().x + 10.0, 16.0));
    let fill = chip.color.gamma_multiply(if dark { 0.20 } else { 0.13 });
    ui.painter().rect_filled(r, 8.0, fill);
    ui.painter()
        .galley(pos2(r.left() + 5.0, y - g.size().y * 0.5), g, chip.color);
    r
}

/// Adds the card's content to `ui`.
pub fn show(ui: &mut Ui, inp: &AdviceInput<'_>) -> AdviceOutput {
    let pal = inp.pal;
    let tr = inp.tr;
    let s = tr.s;
    let mut out = AdviceOutput::default();
    let Some(advice) = inp.advice else {
        ui.label(RichText::new(s.advice_empty).color(pal.text_dim).size(12.5));
        return out;
    };
    let shown: Vec<&BandAdvice> = advice
        .bands
        .iter()
        .filter(|ba| inp.band.admits(ba.band) && (ba.band != Band::G6 || inp.six))
        .filter(|ba| !ba.candidates.is_empty())
        .collect();
    if shown.is_empty() {
        ui.label(RichText::new(s.advice_empty).color(pal.text_dim).size(12.5));
        return out;
    }
    // The verdict, unless the chip filters the own band away.
    let own_band = advice.own_band().map(|b| b.band);
    if own_band.is_none_or(|b| inp.band.admits(b)) {
        verdict_box(ui, tr, pal, advice);
        ui.add_space(6.0);
    }
    for ba in shown {
        band_block(ui, tr, pal, ba, &mut out);
    }
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new(s.advice_estimate)
                .size(11.0)
                .color(pal.text_faint),
        )
        .wrap(),
    );
    out
}

/// The tinted verdict box.
fn verdict_box(ui: &mut Ui, tr: Tr, pal: &Pal, advice: &Advice) {
    let (tone, head, lines) = verdict_text(tr, advice);
    let (glyph, color) = match tone {
        Tone::Fine => ("\u{E73E}", pal.success),
        Tone::Better => (icon::LIGHTBULB, pal.accent),
        Tone::Info => (icon::INFO, pal.text_dim),
    };
    let fill = color.gamma_multiply(if pal.dark { 0.14 } else { 0.10 });
    let better = advice.own_band().and_then(|b| match advice.verdict {
        Verdict::Better { channel, width, .. } => b
            .candidates
            .iter()
            .find(|c| c.channel == channel && c.width == width),
        _ => None,
    });
    egui::Frame::new()
        .fill(fill)
        .corner_radius(6.0)
        .inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 7,
            bottom: 7,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(glyph)
                        .font(theme::icon_font(14.0))
                        .color(color),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(
                        egui::Label::new(
                            RichText::new(head)
                                .font(theme::semibold(13.0))
                                .color(pal.text),
                        )
                        .wrap(),
                    );
                    for l in &lines {
                        ui.add(
                            egui::Label::new(RichText::new(l).size(11.5).color(pal.text_dim))
                                .wrap(),
                        );
                    }
                    if let Some(c) = better {
                        let chips = caveats(tr, pal, c);
                        if !chips.is_empty() {
                            ui.add_space(2.0);
                            let (r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 18.0),
                                Sense::hover(),
                            );
                            let mut x = r.left();
                            for chip in &chips {
                                let cr = paint_chip(ui, x, r.center().y, chip, pal.dark);
                                chip_tip(ui, cr, chip, ("verdict-chip", chip.text));
                                x = cr.right() + 4.0;
                            }
                        }
                    }
                });
            });
        });
}

/// A chip's tooltip.
fn chip_tip(ui: &Ui, r: Rect, chip: &Chip, salt: impl std::hash::Hash + std::fmt::Debug) {
    if let Some(t) = &chip.tip {
        let resp = ui.interact(r, ui.scope_id().with(salt), Sense::hover());
        resp.on_hover_text(t);
    }
}

/// One band: heading, the top lines, "Show all".
fn band_block(ui: &mut Ui, tr: Tr, pal: &Pal, ba: &BandAdvice, out: &mut AdviceOutput) {
    let s = tr.s;
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(tr.band(ba.band))
                .font(theme::semibold(12.5))
                .color(colors::band_color(ba.band, pal.dark)),
        );
        ui.label(
            RichText::new(format!("· {}", tr.width(ba.width, true)))
                .size(11.5)
                .color(pal.text_faint),
        );
    });
    if let Some(note) = busy_note(tr, ba) {
        ui.add_space(1.0);
        let r = ui.add(egui::Label::new(RichText::new(note).size(11.5).color(pal.text_dim)).wrap());
        crate::harness::probe(
            ui.ctx(),
            &format!("advice-busy-{}", band_key(ba.band)),
            r.rect,
        );
        ui.add_space(3.0);
    }
    let scale = BandScale::of(ba);
    let id = Id::unique("advice-all").with(ba.band as u8);
    let all = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let key = band_key(ba.band);
    let mut i = 0usize;
    let mut line = |ui: &mut Ui, c: &Candidate, extra: bool, first: bool, i: &mut usize| {
        if extra {
            // The own channel, further down the ranking.
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            let y = r.center().y;
            for k in 0..3 {
                ui.painter().circle_filled(
                    pos2(r.left() + 12.0 + 6.0 * k as f32, y),
                    1.2,
                    pal.text_faint,
                );
            }
        }
        let resp = candidate_line(ui, tr, pal, c, first, ba.current, &scale);
        crate::harness::probe(ui.ctx(), &format!("advice-{key}-{i}"), resp.rect);
        if resp.hovered() {
            out.hovered = Some((ba.band, c.range));
        }
        *i += 1;
    };
    if all {
        let ranked = ba.ranked_len();
        for (k, c) in ba.candidates.iter().enumerate() {
            if k == ranked {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(s.advice_other_widths)
                        .font(theme::semibold(11.5))
                        .color(pal.text_dim),
                );
            }
            line(ui, c, false, k == 0, &mut i);
        }
    } else {
        for (k, (c, extra)) in top(ba).into_iter().enumerate() {
            line(ui, c, extra, k == 0, &mut i);
        }
    }
    let more = ba.candidates.len() > top(ba).len();
    if more || all {
        let text = if all {
            s.advice_show_less.to_string()
        } else {
            tr.show_all(ba.candidates.len())
        };
        let r = ui
            .add(
                egui::Label::new(RichText::new(text).size(11.5).color(pal.accent))
                    .sense(Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::harness::probe(ui.ctx(), &format!("advice-more-{key}"), r.rect);
        if r.clicked() {
            ui.data_mut(|d| d.insert_temp(id, !all));
        }
    }
    ui.add_space(6.0);
}

/// One candidate line; returns its hover response. `own` is the own
/// network's primary channel in this band: the own block is titled with
/// it ("Channel 44", not the block's first channel 36). The first row
/// has the title and the score bar; under it the caveat chips and the
/// reason, which wraps (on a row of its own when it does not fit beside
/// the chips) so nothing is cut.
fn candidate_line(
    ui: &mut Ui,
    tr: Tr,
    pal: &Pal,
    c: &Candidate,
    first: bool,
    own: Option<u16>,
    scale: &BandScale,
) -> egui::Response {
    let w = ui.available_width();
    let chips = caveats(tr, pal, c);
    let reason = tr.reason(c.reason);
    let rfont = FontId::proportional(11.5);
    let chips_w: f32 = chips.iter().map(|ch| chip_width(ui, ch) + 4.0).sum();
    let one_line = ui
        .painter()
        .layout_no_wrap(reason.clone(), rfont.clone(), pal.text_dim);
    let (reason_w, row_h) = (one_line.size().x, one_line.size().y);
    // The text column: from the left padding to the right one.
    let text_w = (w - 12.0).max(40.0);
    // Chips and reason share the second row while the reason fits beside
    // them in one line; otherwise the reason gets rows of its own.
    let beside = chips.is_empty() || chips_w + reason_w <= text_w;
    let indent = if chips.is_empty() || !beside {
        0.0
    } else {
        chips_w
    };
    let galley = ui
        .painter()
        .layout(reason, rfont, pal.text_dim, (text_w - indent).max(40.0));
    // Row 1 centered at 12, row 2 at 29 (as the two-row line of 40 pt).
    let y2_off = 29.0;
    let reason_top = if beside {
        y2_off - row_h * 0.5
    } else {
        y2_off + 8.0 + 1.0
    };
    let line_h = (reason_top + galley.size().y + (LINE_H - y2_off - row_h * 0.5)).max(LINE_H);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, line_h), Sense::hover());
    let p = ui.painter_at(rect.expand(1.0));
    if resp.hovered() {
        p.rect_filled(rect, 5.0, pal.card_hover);
    }
    if c.current {
        // The own channel: an accent stripe on the left.
        p.rect_filled(
            Rect::from_min_size(rect.left_top() + vec2(0.0, 6.0), vec2(3.0, line_h - 12.0)),
            1.5,
            pal.accent,
        );
    }
    let x0 = rect.left() + 8.0;
    let y1 = rect.top() + 12.0;
    let y2 = rect.top() + y2_off;
    // Score bar on the right of the first row.
    let bar_w = 40.0;
    let bar = Rect::from_min_size(pos2(rect.right() - bar_w - 4.0, y1 - 3.0), vec2(bar_w, 6.0));
    widgets::bar(
        &p,
        bar,
        scale.fraction(c.score),
        standing_color(standing(c, scale), pal.dark),
        pal.bar_track,
    );
    let bar_resp = ui.interact(
        bar.expand(4.0),
        ui.scope_id().with(("bar", c.channel, c.width as u8)),
        Sense::hover(),
    );
    if bar_resp.hovered() {
        bar_resp.on_hover_text(format!("{} ({})", tr.s.advice_score_tip, tr.score(c.score)));
    }
    // "Channel 36", the width, "yours".
    let font = if first {
        theme::semibold(13.0)
    } else {
        FontId::proportional(13.0)
    };
    let channel = match own {
        Some(ch) if c.current => ch,
        _ => c.channel,
    };
    let title = p.layout_no_wrap(tr.channel_title(channel), font, pal.text);
    let tw = title.size().x;
    p.galley(pos2(x0, y1 - title.size().y * 0.5), title, pal.text);
    let wg = p.layout_no_wrap(
        tr.width(c.width, true),
        FontId::proportional(11.0),
        pal.text_faint,
    );
    // "yours" outranks the width (the band heading names the width too).
    let yours = c.current.then_some(Chip {
        text: tr.s.advice_yours,
        color: pal.accent,
        tip: None,
    });
    let yours_w = yours.as_ref().map_or(0.0, |ch| chip_width(ui, ch) + 6.0);
    let mut x = x0 + tw + 6.0;
    if x + wg.size().x + yours_w < bar.left() - 6.0 {
        let wx = wg.size().x;
        p.galley(pos2(x, y1 - wg.size().y * 0.5), wg, pal.text_faint);
        x += wx + 6.0;
    }
    if let Some(chip) = &yours
        && x + yours_w < bar.left() - 4.0
    {
        paint_chip(ui, x, y1, chip, pal.dark);
    }
    // Second row: caveat chips, then the reason (beside them, or wrapped
    // on rows of its own).
    let mut x = x0;
    for (k, chip) in chips.iter().enumerate() {
        let cr = paint_chip(ui, x, y2, chip, pal.dark);
        chip_tip(ui, cr, chip, ("chip", c.channel, c.width as u8, k));
        x = cr.right() + 4.0;
    }
    p.galley(
        pos2(x0 + indent, rect.top() + reason_top),
        galley,
        pal.text_dim,
    );
    if c.current {
        p.rect_stroke(
            rect.shrink(0.5),
            5.0,
            Stroke::new(1.0, pal.accent.gamma_multiply(0.35)),
            StrokeKind::Inside,
        );
    }
    resp
}

/// "2.4" / "5" / "6" (probe names).
fn band_key(b: Band) -> &'static str {
    match b {
        Band::G2_4 => "2.4",
        Band::G5 => "5",
        Band::G6 => "6",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airring_core::Lang;
    use airring_core::types::ChannelWidth;
    use eframe::egui::{Context, RawInput};

    #[test]
    fn top_takes_three_best_at_the_ranked_width() {
        let snap = crate::model::tests::demo_snapshot(1, 6_000);
        let a = &snap.advice;
        for band in [Band::G2_4, Band::G5] {
            let ba = a.band(band).unwrap();
            let t = top(ba);
            assert!(t.len() >= PER_BAND && t.len() <= PER_BAND + 1, "{band:?}");
            for (c, extra) in &t {
                assert_eq!(c.width, ba.width);
                if *extra {
                    assert!(c.current);
                }
            }
            // One line per channel.
            for (i, (c, _)) in t.iter().enumerate() {
                assert!(
                    t[..i].iter().all(|(o, _)| o.channel != c.channel),
                    "{band:?}"
                );
            }
        }
    }

    #[test]
    fn bars_are_relative_to_the_band() {
        let quiet = BandScale {
            best: 0.1,
            worst: 0.8,
        };
        assert_eq!(quiet.fraction(0.0), 0.0);
        assert!(quiet.fraction(0.001) >= 0.03);
        // A quiet band keeps short bars.
        assert!((quiet.fraction(0.8) - 0.4).abs() < 1e-4);
        assert!(!quiet.all_busy());
        let busy = BandScale {
            best: 1.2,
            worst: 7.2,
        };
        assert!((busy.fraction(7.2) - 1.0).abs() < 1e-4);
        assert!((busy.fraction(3.6) - 0.5).abs() < 1e-4);
        assert!(busy.all_busy());
    }

    #[test]
    fn verdicts_read_in_both_languages() {
        let mut a = crate::model::tests::demo_snapshot(1, 6_000).advice.clone();
        for lang in [Lang::En, Lang::Uk] {
            let tr = Tr::new(lang);
            a.verdict = Verdict::Fine;
            let (tone, head, _) = verdict_text(tr, &a);
            assert_eq!(tone, Tone::Fine);
            assert!(head.contains("44"), "{head}");
            a.verdict = Verdict::Better {
                channel: 149,
                width: ChannelWidth::W80,
                gain: 0.62,
            };
            let (tone, head, lines) = verdict_text(tr, &a);
            assert_eq!(tone, Tone::Better);
            assert!(head.contains("149") && head.contains("80"), "{head}");
            assert!(lines.iter().any(|l| l.contains("62")), "{lines:?}");
            a.verdict = Verdict::NotConnected;
            assert_eq!(verdict_text(tr, &a).0, Tone::Info);
        }
        let (_, head, _) = {
            a.verdict = Verdict::Fine;
            verdict_text(Tr::new(Lang::Uk), &a)
        };
        assert_eq!(head, "Ваш канал 44 підходить");
    }

    /// Draws the card headless in a 228 pt column and returns the output
    /// and the probes recorded.
    fn render(inp: &AdviceInput<'_>, ctx: &Context) -> (AdviceOutput, Vec<(String, Rect)>) {
        render_w(inp, ctx, 228.0)
    }

    /// Draws the card headless in a column `w` pt wide.
    fn render_w(
        inp: &AdviceInput<'_>,
        ctx: &Context,
        w: f32,
    ) -> (AdviceOutput, Vec<(String, Rect)>) {
        crate::harness::enable_probes(ctx);
        let mut out = AdviceOutput::default();
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, 2400.0))),
            ..RawInput::default()
        };
        let mut o = ctx.run_ui(raw, |ui| out = show(ui, inp));
        o.textures_delta.clear();
        (out, crate::harness::take_probes(ctx))
    }

    #[test]
    fn long_reasons_wrap_in_a_narrow_column() {
        let ctx = Context::default();
        let pal = theme::pal(false);
        let snap = crate::model::tests::demo_snapshot(1, 6_000);
        for lang in [Lang::En, Lang::Uk] {
            let inp = AdviceInput {
                advice: Some(&snap.advice),
                band: BandFilter::All,
                six: true,
                pal: &pal,
                tr: Tr::new(lang),
            };
            let (_, probes) = render_w(&inp, &ctx, 160.0);
            let lines: Vec<&(String, Rect)> = probes
                .iter()
                .filter(|(n, _)| n.starts_with("advice-") && !n.starts_with("advice-more"))
                .collect();
            assert!(!lines.is_empty());
            for (n, r) in &lines {
                assert!(r.right() <= 160.5, "{n} {r:?}");
            }
            // Some reason needed more than one row there: its line grew
            // instead of cutting it.
            assert!(
                lines.iter().any(|(_, r)| r.height() > LINE_H + 1.0),
                "{lang:?}"
            );
        }
    }

    #[test]
    fn renders_without_a_connection_and_with_one() {
        let ctx = Context::default();
        let pal = theme::pal(false);
        // Not connected: the advice of the same air without an own BSS.
        let snap = crate::model::tests::demo_snapshot(1, 6_000);
        let fresh: Vec<_> = snap.bss.iter().filter(|b| !b.stale).collect();
        let free = airring_core::advice::advise(fresh.iter().copied(), None);
        assert_eq!(free.verdict, Verdict::NotConnected);
        for lang in [Lang::En, Lang::Uk] {
            for advice in [&free, &snap.advice] {
                let inp = AdviceInput {
                    advice: Some(advice),
                    band: BandFilter::All,
                    six: true,
                    pal: &pal,
                    tr: Tr::new(lang),
                };
                let (_, probes) = render(&inp, &ctx);
                let names: Vec<&str> = probes.iter().map(|(n, _)| n.as_str()).collect();
                for want in ["advice-2.4-0", "advice-5-0", "advice-6-0", "advice-more-5"] {
                    assert!(names.contains(&want), "{want}: {names:?}");
                }
                // The lines stay inside the column.
                for (n, r) in &probes {
                    assert!(r.right() <= 228.5, "{n} {r:?}");
                }
            }
        }
        // The band chip filters the blocks; nothing before a snapshot.
        let inp = AdviceInput {
            advice: Some(&free),
            band: BandFilter::G5,
            six: true,
            pal: &pal,
            tr: Tr::new(Lang::En),
        };
        let (_, probes) = render(&inp, &ctx);
        assert!(probes.iter().all(|(n, _)| !n.starts_with("advice-2.4")));
        let inp = AdviceInput {
            advice: None,
            band: BandFilter::All,
            six: true,
            pal: &pal,
            tr: Tr::new(Lang::En),
        };
        let (out, probes) = render(&inp, &ctx);
        assert!(probes.is_empty() && out.hovered.is_none());
    }
}
