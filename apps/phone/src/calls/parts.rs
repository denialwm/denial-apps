//! What Calls adds to the pieces: what it lifts on a long press, a row's two
//! lines, the marks of a search, and its questions.

use denial_look::motion;
use denial_look::words::{fill, tr};
use std::time::Instant;

use denial_look_gpui::{Icon, solid};
use gpui::{Context, Div, FontWeight, HighlightStyle, Stateful, div, prelude::*, px};

use super::{Calls, Confirm, Held};
pub(super) use crate::pieces::*;

impl Calls {
    /// Lifts `held` on a long press.
    pub(super) fn holdable(
        &self,
        element: Stateful<Div>,
        held: Held,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.long_press(element, cx, move |this, cx| this.hold(held.clone(), cx))
    }

    /// The overlay's lift, 0 to 1, when it is `held`.
    pub(super) fn lift(&self, held: &Held, now: Instant) -> Option<f32> {
        match &self.overlay {
            Some((super::Overlay::Held(shown), lift)) if shown == held => Some(
                denial_look::ease_out_cubic(lift.segment(0, motion::LIFT).progress(now)),
            ),
            _ => None,
        }
    }

    /// What marks the part of a name or number that matched.
    pub(super) fn mark_style(&self) -> HighlightStyle {
        HighlightStyle {
            color: Some(solid(self.look.accent_text)),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        }
    }

    /// A row's two lines of text: `title`, and under it `detail` in the
    /// secondary colour, `title_ink` when given.
    pub(super) fn row_text(
        &self,
        title: impl IntoElement,
        title_ink: Option<u32>,
        detail: impl IntoElement,
    ) -> Div {
        let palette = &self.look.palette;
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(title_ink.unwrap_or(palette.foreground)))
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .min_w_0()
                    .text_size(px(14.))
                    .text_color(solid(palette.secondary))
                    .child(detail),
            )
    }

    /// The question asked before `confirm` is done.
    pub(super) fn dialog(&self, confirm: &Confirm, cx: &mut Context<Self>) -> Div {
        let delete = (Icon::Delete, tr("Delete"));
        let (asked, action) = match confirm {
            Confirm::DeleteCall(_) => (
                (
                    tr("Delete this call?").into(),
                    tr("It is removed from Recents on this phone.").into(),
                ),
                delete,
            ),
            Confirm::DeleteContact { name, on_sim, .. } => (
                (
                    fill("Delete {name}?", &[("name", name)]).into(),
                    if *on_sim {
                        tr("It is removed from the SIM card.").into()
                    } else {
                        tr("Its card is removed from your contacts on this phone.").into()
                    },
                ),
                delete,
            ),
            Confirm::Import { count, .. } => (
                (
                    fill("Import {count} contacts?", &[("count", &count.to_string())]).into(),
                    tr("Those you do not have yet are added to your contacts.").into(),
                ),
                (Icon::Plus, tr("Import")),
            ),
        };
        let confirm = confirm.clone();
        self.question(asked, action, cx, move |this, window, cx| {
            this.confirmed(confirm.clone(), window, cx)
        })
    }
}
