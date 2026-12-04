//! The channel advice card (left panel, toggleable): per band the three
//! best channels with their score and the localized reason (SPEC.md §1.4).
//!
//! **M2 placeholder behind the advice contract** (see the crate README):
//! [`AdviceInput`] in, [`AdviceOutput`] out, [`show`] adds the card's rows
//! to `ui`. One block per band (2.4 GHz and 5 GHz, 6 GHz when the advice
//! has it): the band name, then up to three channels as "Channel N",
//! width, a score bar (0 = nothing heard; bars are relative to the worst
//! of the three), the reason in words, a "yours" marker on the channel the
//! connected access point uses and a "DFS" tag with a tooltip. Hovering a
//! candidate reports its band and occupied range (the ring may highlight
//! it in M3).

use airring_core::advice::{Advice, Candidate, Reason};
use airring_core::types::{Band, FreqRange};
use eframe::egui::{self, RichText, Sense, Ui, vec2};

use crate::colors;
use crate::i18n::Tr;
use crate::settings::BandFilter;
use crate::theme::{self, Pal};
use crate::widgets;

/// Candidates shown per band.
pub const PER_BAND: usize = 3;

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

/// The candidates the card shows for one band (best first): one per
/// channel (its best width), so "Channel 140" does not show twice with
/// two widths.
pub fn top(advice: &Advice, band: Band) -> Vec<&Candidate> {
    let mut out: Vec<&Candidate> = Vec::new();
    for c in advice.band(band).map_or(&[][..], |b| &b.candidates[..]) {
        if out.len() == PER_BAND {
            break;
        }
        if !out.iter().any(|o| o.channel == c.channel) {
            out.push(c);
        }
    }
    out
}

/// Adds the card's rows to `ui`.
pub fn show(ui: &mut Ui, inp: &AdviceInput<'_>) -> AdviceOutput {
    let pal = inp.pal;
    let tr = inp.tr;
    let s = tr.s;
    let mut out = AdviceOutput::default();
    let Some(advice) = inp.advice else {
        ui.label(RichText::new(s.advice_empty).color(pal.text_dim).size(12.5));
        return out;
    };
    let mut any = false;
    for ba in &advice.bands {
        if !inp.band.admits(ba.band) || (ba.band == Band::G6 && !inp.six) {
            continue;
        }
        let cands = top(advice, ba.band);
        if cands.is_empty() {
            continue;
        }
        any = true;
        ui.add_space(2.0);
        ui.label(
            RichText::new(tr.band(ba.band))
                .font(theme::semibold(12.5))
                .color(colors::band_color(ba.band, pal.dark)),
        );
        let worst = cands
            .iter()
            .map(|c| c.score)
            .fold(0.0f32, f32::max)
            .max(1.0);
        for (i, c) in cands.iter().enumerate() {
            let resp = ui
                .scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.horizontal(|ui| {
                        let name = tr.channel_title(c.channel);
                        let mut text = RichText::new(name).size(13.0);
                        if i == 0 {
                            text = text.font(theme::semibold(13.0));
                        }
                        ui.label(text);
                        ui.label(
                            RichText::new(tr.width(c.width, true))
                                .size(11.5)
                                .color(pal.text_dim),
                        );
                        if c.current {
                            ui.label(RichText::new(s.advice_yours).size(11.5).color(pal.accent));
                        }
                        if c.dfs {
                            ui.label(RichText::new("DFS").size(11.0).color(pal.caution))
                                .on_hover_text(s.advice_dfs_tip);
                        }
                        // Score bar on the right.
                        let w = 44.0;
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(w, 6.0), Sense::hover());
                            let frac = (c.score / worst).clamp(0.0, 1.0);
                            // The table's green when nothing or only weak
                            // access points are heard there, its amber
                            // otherwise (blends of the two turn olive).
                            let quiet = c.score <= 0.0
                                || matches!(c.reason, Reason::Free | Reason::OnlyWeak { .. });
                            let fill =
                                colors::signal_color(if quiet { -40 } else { -70 }, pal.dark);
                            widgets::bar(ui.painter(), r, frac.max(0.04), fill, pal.bar_track);
                        });
                    });
                    ui.label(
                        RichText::new(tr.reason(c.reason))
                            .size(11.5)
                            .color(pal.text_dim),
                    );
                })
                .response;
            let resp = ui.interact(resp.rect, resp.id.with("advice-hover"), Sense::hover());
            crate::harness::probe(
                ui.ctx(),
                &format!("advice-{}-{}", band_key(ba.band), i),
                resp.rect,
            );
            if resp.hovered() {
                out.hovered = Some((ba.band, c.range));
            }
            ui.add_space(3.0);
        }
    }
    if !any {
        ui.label(RichText::new(s.advice_empty).color(pal.text_dim).size(12.5));
    }
    out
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

    #[test]
    fn top_takes_three_best_per_band() {
        let snap = crate::model::tests::demo_snapshot(1, 6_000);
        let a = &snap.advice;
        for band in [Band::G2_4, Band::G5] {
            let t = top(a, band);
            assert!(!t.is_empty() && t.len() <= PER_BAND, "{band:?}");
            for w in t.windows(2) {
                assert!(w[0].score <= w[1].score);
            }
            // One line per channel.
            for (i, c) in t.iter().enumerate() {
                assert!(t[..i].iter().all(|o| o.channel != c.channel), "{band:?}");
            }
        }
        assert!(top(&Advice::default(), Band::G5).is_empty());
    }
}
