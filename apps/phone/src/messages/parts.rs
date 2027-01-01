//! What Messages adds to the pieces: a peer's avatar, what it lifts on a long
//! press, section chips, and its questions.

use denial_look::words::{fill, tr};
use std::time::Instant;

use denial_look::INSET;
use denial_look::mobile::AVATAR;
use denial_look_gpui::Icon;
use gpui::{Context, Div, Stateful, div, prelude::*, px};

use super::{Confirm, Held, Messages};
pub(super) use crate::pieces::*;

impl Messages {
    /// The photo or initials of whom `peer` reaches, a number or a sender
    /// name.
    pub(super) fn peer_avatar(&self, peer: &str, diameter: f32) -> Div {
        self.avatar(self.people.find(peer), peer, diameter)
    }

    /// Lifts `held` on a long press, or on a right click with a mouse.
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
        match self.overlay.shown() {
            Some(super::Overlay::Held(shown)) if shown == held => Some(self.overlay.progress(now)),
            _ => None,
        }
    }

    /// A section chip over a list of avatars and islands, in line with the
    /// islands.
    pub(super) fn section(&self, label: impl Into<gpui::SharedString>) -> Div {
        div()
            .pt(px(10.))
            .pl(px(AVATAR) + px(INSET))
            .flex()
            .child(denial_look_gpui::chip(&self.look).child(label.into()))
    }

    /// The question asked before `confirm` is done.
    pub(super) fn dialog(&self, confirm: &Confirm, cx: &mut Context<Self>) -> Div {
        let (asked, action) = match confirm {
            Confirm::DeleteMessage(id) => {
                let peer = self.message_peer(*id).unwrap_or_default();
                let name = self.people.name(&peer);
                (
                    (
                        tr("Delete this message?").into(),
                        fill(
                            "It is removed from this phone. {name} keeps their copy.",
                            &[("name", name)],
                        )
                        .into(),
                    ),
                    (Icon::Delete, tr("Delete")),
                )
            }
            Confirm::DeleteConversation(_) => (
                (
                    tr("Delete this conversation?").into(),
                    tr("Its messages are removed from this phone.").into(),
                ),
                (Icon::Delete, tr("Delete")),
            ),
            Confirm::Block(peer) => (
                (
                    fill("Block {name}?", &[("name", self.people.name(peer))]).into(),
                    tr("Their messages go to Blocked messages in settings, without a notification.")
                        .into(),
                ),
                (Icon::Block, tr("Block")),
            ),
        };
        let confirm = confirm.clone();
        self.question(asked, action, cx, move |this, _, cx| {
            this.confirmed(confirm.clone(), cx)
        })
    }

    /// The peer a message is with, or from, in the blocked folder.
    pub(super) fn message_peer(&self, id: u64) -> Option<String> {
        self.conversations
            .iter()
            .find(|c| c.messages.iter().any(|m| m.id == id))
            .map(|c| c.peer.clone())
            .or_else(|| {
                self.blocked_messages
                    .iter()
                    .find(|(row, _)| row.0 == id)
                    .map(|(row, _)| row.1.clone())
            })
    }
}
