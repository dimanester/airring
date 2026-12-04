//! The ring area: the app side of the ring contract (`crate::ring`).
//!
//! Builds the [`RingInput`] from the app's state, calls [`ring::show`],
//! and turns its [`RingOutput`] into app state and actions: the hovered
//! access point (the table and the graph highlight it), selection (a
//! click on empty ring clears it), pin/unpin on a double click, the shared
//! access point menu on a secondary click (RingScan's "context target"
//! pattern: the target is fixed when the menu opens). The center disc's
//! verdict comes from the snapshot's advice (after the view's hysteresis):
//! "Your channel is fine" or "Better: channel N"; the advice card's
//! hovered candidate is outlined on the ring. The ring's probe points
//! go to the harness (`@ap:<BSSID>`, `@ap:<n>`, `@center`,
//! `@sector:<band>`).

use airring_core::Mac;
use airring_core::advice::Verdict;
use airring_core::bss::Bss;
use eframe::egui::{self, Pos2, Ui};

use super::App;
use crate::actions::{self, Action};
use crate::platform;
use crate::ring::{self, RingHit, RingInput};
use crate::settings::SixGhz;
use crate::theme;

impl App {
    pub(super) fn ring_ui(&mut self, ui: &mut Ui, six: bool) {
        let ctx = ui.ctx().clone();
        let pal = theme::current(&ctx);
        let tr = self.tr();
        let searching = !self.search_text.trim().is_empty();
        let visible = searching.then(|| self.visible());
        let matches_serial = self.visible_serial();
        let hidden = self.hidden_set();
        let hovered_from_table = self.table.hovered.or(self.history_hover);
        let order = self.order();
        let mut ring_state = std::mem::take(&mut self.ring);
        let st = &self.settings;
        let label = |m: Mac| st.label(m).map(str::to_string);
        let age = |b: &Bss| self.age_secs(b);
        let pinned = |m: Mac| st.is_pinned(m);
        let verdict = self.view.snapshot().and_then(|s| match s.advice.verdict {
            Verdict::Fine => Some(ring::Verdict {
                text: tr.s.ring_fine.to_string(),
                good: true,
            }),
            Verdict::Better { channel, .. } => Some(ring::Verdict {
                text: tr.better(channel),
                good: false,
            }),
            Verdict::NotConnected | Verdict::Unknown => None,
        });
        let inp = RingInput {
            view: &self.view,
            pal: &pal,
            tr,
            color_mode: st.color_mode,
            band: st.band,
            six,
            six_always: st.six_ghz == SixGhz::Always,
            selected: self.selected,
            hovered_from_table,
            matches: visible.as_deref().map(|v| v.as_slice()),
            hidden: &hidden,
            show_stale: st.show_stale,
            matches_serial,
            label: &label,
            age: &age,
            pinned: &pinned,
            verdict,
            advice_hover: self.advice_hover,
            animate: ui.style().animation_time > 0.0 && platform::animations_enabled(),
            popup_was_open: self.popup_was_open,
        };
        let out = ring::show(ui, &mut ring_state, inp);
        self.ring = ring_state;
        self.ring_rect = out.rect;
        self.ring_hover = out.hovered;
        match out.clicked {
            Some(RingHit::Ap(m)) => self.actions.push(Action::Select(Some(m))),
            Some(RingHit::Empty) => self.actions.push(Action::Select(None)),
            Some(RingHit::Center) | None => {}
        }
        if let Some(m) = out.double_clicked {
            let on = !self.settings.is_pinned(m);
            self.actions.push(Action::Pin(m, on));
        }
        if let Some(m) = out.context {
            self.context_target = self.menu_target(m);
            self.selected = Some(m);
        }
        if let Some(resp) = &out.response
            && let Some(a) = actions::attach_menu(resp, tr, self.context_target.as_ref())
        {
            self.actions.push(a);
        }
        if let Some(h) = &mut self.harness {
            // `@ap:<n>`: the n-th row of the table's order.
            let rows = self.view.rows();
            let by_row: Vec<Mac> = order
                .iter()
                .filter_map(|&i| self.view.bss().get(rows[i].index).map(|b| b.bssid))
                .collect();
            h.resolver = out.probes.map(|p| {
                Box::new(move |name: &str| -> Option<Pos2> {
                    if let Some(n) = name
                        .strip_prefix("ap:")
                        .and_then(|n| n.parse::<usize>().ok())
                    {
                        let m = by_row.get(n)?;
                        return p.point(&format!("ap:{m}"));
                    }
                    p.point(name)
                }) as crate::harness::Resolver
            });
        }
        if out.response.is_some_and(|r| !r.context_menu_opened()) && !egui::Popup::is_any_open(&ctx)
        {
            self.context_target = None;
        }
    }
}
