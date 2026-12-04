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
//!   bar on a fixed scale (`1 − e^−score`: 0 = nothing heard, the same
//!   length means the same interference in every band), and under it the
//!   caveat chips (DFS, not all devices, 1/5/9/13 plan; each with its
//!   tooltip) and the reason in words. "Show all (N)" opens every option
//!   of the band, the other widths under their own heading (kept in egui's
//!   memory per band, not persisted).
//! * A footer says what it is: an estimate from what this PC hears.
//!
//! Hovering a line reports its band and occupied range (the ring may
//! highlight it). Probes: `advice-<band>-<i>` (lines in order),
//! `advice-more-<band>` (the show-all link).

use airring_core::Lang;
use airring_core::advice::{Advice, BandAdvice, Candidate, Reason, Verdict};
use airring_core::format;
use airring_core::types::{Band, FreqRange};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::colors;
use crate::i18n::Tr;
use crate::settings::BandFilter;
use crate::theme::{self, Pal, icon};
use crate::widgets;

/// Candidates shown per band before "Show all".
pub const PER_BAND: usize = 3;
/// Height of one candidate line (points).
const LINE_H: f32 = 40.0;
/// Height of a line whose caveat chips leave the reason no room beside
/// them: the reason moves to a third row.
const LINE_H3: f32 = 56.0;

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

/// How long a score bar is (0…1): `1 − e^−score`, a fixed scale.
pub fn score_fraction(score: f32) -> f32 {
    if score <= 0.0 {
        0.0
    } else {
        (1.0 - (-score).exp()).clamp(0.03, 1.0)
    }
}

/// Below this score a channel is busy but usable (amber); from it on red:
/// about two strong neighbors sharing it.
const BUSY_SCORE: f32 = 1.5;

/// The bar color of a score: quiet green, some amber, busy red (the
/// table's signal colors).
fn score_color(c: &Candidate, dark: bool) -> Color32 {
    let quiet = matches!(c.reason, Reason::Free | Reason::OnlyWeak { .. }) || c.score < 0.2;
    let level = if quiet {
        -40
    } else if c.score < BUSY_SCORE {
        -70
    } else {
        -90
    };
    colors::signal_color(level, dark)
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
    let uk = tr.lang == Lang::Uk;
    let own = advice.own_band();
    match advice.verdict {
        Verdict::Fine => {
            let head = match own.and_then(|b| b.current) {
                Some(c) if uk => format!("Ваш канал {c} підходить"),
                Some(c) => format!("Your channel {c} is fine"),
                None if uk => "Ваш канал підходить".to_string(),
                None => "Your channel is fine".to_string(),
            };
            (Tone::Fine, head, vec![s.advice_fine_sub.to_string()])
        }
        Verdict::Better {
            channel,
            width,
            gain,
        } => {
            let w = tr.width(width, true);
            let head = if uk {
                format!("Канал {channel} ({w}) був би тихішим")
            } else {
                format!("Channel {channel} ({w}) would be quieter")
            };
            let pct = (gain * 100.0).round().clamp(0.0, 100.0) as u8;
            let gain_line = if uk {
                format!("Завад приблизно на {} менше", tr.pct(pct))
            } else {
                format!("About {} less interference", tr.pct(pct))
            };
            (
                Tone::Better,
                head,
                vec![s.advice_better_sub.to_string(), gain_line],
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

/// A score with two decimals ("0.72" / "0,72").
fn score_text(tr: Tr, score: f32) -> String {
    let t = format!("{score:.2}");
    if tr.lang == Lang::Uk {
        t.replace('.', ",")
    } else {
        t
    }
}

/// "Show all (42)" / "Показати всі (42)".
fn show_all_text(tr: Tr, n: usize) -> String {
    let n = format::count(n as u64, tr.lang);
    if tr.lang == Lang::Uk {
        format!("Показати всі ({n})")
    } else {
        format!("Show all ({n})")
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
        let resp = candidate_line(ui, tr, pal, c, first, ba.current);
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
            show_all_text(tr, ba.candidates.len())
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

/// One candidate line (two rows); returns its hover response. `own` is
/// the own network's primary channel in this band: the own block is
/// titled with it ("Channel 44", not the block's first channel 36).
fn candidate_line(
    ui: &mut Ui,
    tr: Tr,
    pal: &Pal,
    c: &Candidate,
    first: bool,
    own: Option<u16>,
) -> egui::Response {
    let w = ui.available_width();
    let chips = caveats(tr, pal, c);
    let reason = tr.reason(c.reason);
    let rfont = FontId::proportional(11.5);
    let chips_w: f32 = chips.iter().map(|ch| chip_width(ui, ch) + 4.0).sum();
    let reason_w = ui
        .painter()
        .layout_no_wrap(reason.clone(), rfont.clone(), pal.text_dim)
        .size()
        .x;
    // Chips and reason share the second row while both fit; otherwise
    // the reason gets a row of its own rather than a stub.
    let three = !chips.is_empty() && chips_w + reason_w > w - 12.0;
    let line_h = if three { LINE_H3 } else { LINE_H };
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
    let y2 = rect.top() + 29.0;
    // Score bar on the right of the first row.
    let bar_w = 40.0;
    let bar = Rect::from_min_size(pos2(rect.right() - bar_w - 4.0, y1 - 3.0), vec2(bar_w, 6.0));
    widgets::bar(
        &p,
        bar,
        score_fraction(c.score),
        score_color(c, pal.dark),
        pal.bar_track,
    );
    let bar_resp = ui.interact(
        bar.expand(4.0),
        ui.scope_id().with(("bar", c.channel, c.width as u8)),
        Sense::hover(),
    );
    if bar_resp.hovered() {
        bar_resp.on_hover_text(format!(
            "{} ({})",
            tr.s.advice_score_tip,
            score_text(tr, c.score)
        ));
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
    // Second row: caveat chips, then the reason (on the third row when
    // it does not fit beside them).
    let mut x = x0;
    for (k, chip) in chips.iter().enumerate() {
        let cr = paint_chip(ui, x, y2, chip, pal.dark);
        chip_tip(ui, cr, chip, ("chip", c.channel, c.width as u8, k));
        x = cr.right() + 4.0;
    }
    let (x, yr) = if three { (x0, y2 + 16.0) } else { (x, y2) };
    let room = rect.right() - 4.0 - x;
    let fitted = widgets::fit_text(ui, &reason, &rfont, room, false);
    let cut = fitted != reason;
    p.text(
        pos2(x, yr),
        Align2::LEFT_CENTER,
        fitted,
        rfont,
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
    if cut {
        resp.on_hover_text(reason)
    } else {
        resp
    }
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
    fn score_scale_is_fixed() {
        assert_eq!(score_fraction(0.0), 0.0);
        assert!(score_fraction(0.001) >= 0.03);
        assert!((score_fraction(1.0) - 0.632).abs() < 0.01);
        assert!(score_fraction(5.0) > 0.99 && score_fraction(5.0) <= 1.0);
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
        crate::harness::enable_probes(ctx);
        let mut out = AdviceOutput::default();
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(228.0, 1600.0))),
            ..RawInput::default()
        };
        let mut o = ctx.run_ui(raw, |ui| out = show(ui, inp));
        o.textures_delta.clear();
        (out, crate::harness::take_probes(ctx))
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
