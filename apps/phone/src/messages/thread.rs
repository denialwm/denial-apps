//! A conversation: its bubbles, anchored to the bottom like a chat, the
//! actions of a held message, the composer and the chips over it.

use denial_look::words::tr;
use std::time::Instant;

use denial_contacts::dialable;
use denial_look::mobile::{AVATAR_SMALL, COMPOSER_HEIGHT, TOUCH};
use denial_look::{INSET, MIN_RADIUS, ease_out_cubic, motion};
use denial_look_gpui::{Icon, chip, control_radius, glass_island, icon, island_run, lifted, solid};
use gpui::{
    AnyElement, ClickEvent, Context, Div, Focusable, FontWeight, HighlightStyle, MouseButton,
    ObjectFit, SharedString, StyledText, UnderlineStyle, div, img, list, prelude::*, px, relative,
};

use super::parts::{Face, Fill, ICON, Pieces, direction_icon, place};
use super::{Ask, Confirm, Held, Layer, Link, Messages, Overlay, Picture};
use crate::conversations::{self, Attachment, Message};
use crate::data::{self, Call, Direction};
use crate::segments;
use crate::stage::STILL;
use denial_look_gpui::input;

/// Space beside the bubbles.
const SIDE: f32 = 11.0;
/// The composer shows how much of the last SMS is left from this many
/// characters, and always on a long message.
const COUNTER_FROM: usize = 20;
/// A picture's width in its bubble; its height follows its shape.
const PICTURE_WIDTH: f32 = 232.0;
/// The space a picture takes while it is read.
const PICTURE_WAIT_HEIGHT: f32 = 174.0;

impl Messages {
    /// The thread's top group: Back, then who it is with.
    pub(super) fn thread_top(&self, index: usize, layer: Layer, cx: &mut Context<Self>) -> Div {
        let peer = &self.conversations[index].peer;
        let name = self.people.name(peer);
        let detail = if name == peer {
            "SMS".to_owned()
        } else {
            peer.clone()
        };
        let live = layer.live();
        // Whoever can be called has a page.
        let number = dialable(peer);
        let mut who = div()
            .id("thread-who")
            .flex_1()
            .min_w_0()
            .h(px(TOUCH))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(control_radius(&self.look))
            .child(self.peer_avatar(peer, AVATAR_SMALL))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.2))
                            .child(name.to_owned()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(detail),
                    ),
            );
        if live && number.is_some() {
            let peer = peer.clone();
            who = self
                .press(who, Fill::Clear)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Ask::Person(peer.clone()));
                }));
        }
        let call = number.map(|number| {
            self.button(
                "call",
                Face::Icon(Icon::Phone),
                Fill::Clear,
                live,
                cx,
                move |_, _, cx| cx.emit(Ask::Dial(number.clone())),
            )
        });
        self.top_row()
            .child(self.back_button(layer, cx))
            .child(who)
            .children(call)
    }

    /// The open thread, newest message at the bottom.
    pub(super) fn thread(
        &self,
        index: usize,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.timeline.is_empty() && matches!(self.link, Link::Unavailable(_)) {
            return self.empty_list(false, layer, now, cx);
        }
        list(
            self.thread_list.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let now = Instant::now();
                let count = this.timeline.len();
                let item = this.line_item(index, ix, layer, now, cx);
                place(
                    div()
                        .px(px(SIDE))
                        .when(ix == 0, |item| item.pt(px(this.screen_top())))
                        .when(ix + 1 == count, |item| item.pb(px(this.thread_bottom(now))))
                        .child(item),
                    STILL,
                )
                .into_any_element()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// When line `ix` of the thread happened.
    fn line_time(&self, index: usize, ix: usize) -> Option<i64> {
        let line = self.timeline.get(ix)?;
        if line.call {
            Some(self.log.get(line.ix)?.time)
        } else {
            Some(self.conversations[index].messages.get(line.ix)?.time)
        }
    }

    /// The message on line `ix` of the thread, when it is one.
    fn line_message(&self, index: usize, ix: usize) -> Option<&Message> {
        let line = self.timeline.get(ix).filter(|line| !line.call)?;
        self.conversations[index].messages.get(line.ix)
    }

    /// The thread's line `ix`, a message or a call, under its day when the
    /// day changes.
    fn line_item(
        &self,
        index: usize,
        ix: usize,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(time) = self.line_time(index, ix) else {
            return div();
        };
        let previous = ix.checked_sub(1);
        let new_day = previous
            .and_then(|i| self.line_time(index, i))
            .is_none_or(|previous| !data::same_day(previous, time));
        let line = &self.timeline[ix];
        let written = if line.call {
            Some(&self.log[line.ix].written)
        } else {
            self.line_message(index, ix).map(|message| &message.written)
        };
        let day = written.filter(|_| new_day).map(|written| {
            div()
                .pt(px(12.))
                .flex()
                .justify_center()
                .child(chip(&self.look).child(written.day.clone()))
        });
        if line.call {
            let motion = self.item_motion(layer, self.timeline.len() - 1 - ix, false, now);
            return div()
                .relative()
                .top(px(motion.offset))
                .opacity(motion.opacity)
                .children(day)
                .child(self.call_line(&self.log[line.ix], layer, cx));
        }
        let Some(message) = self.line_message(index, ix) else {
            return div();
        };
        let first = new_day
            || previous
                .and_then(|i| self.line_message(index, i))
                .is_none_or(|p| p.outgoing != message.outgoing);
        // A run of bubbles from one side within one minute shares a time, and
        // the SIM it went over.
        let last = self.line_message(index, ix + 1).is_none_or(|next| {
            next.outgoing != message.outgoing
                || next.slot != message.slot && self.sims.choice()
                || next.time / 60 != message.time / 60
                || !data::same_day(next.time, message.time)
        });
        let held = Held::Message(message.id);
        let lift = self.lift(&held, now);
        let motion = self.item_motion(layer, self.timeline.len() - 1 - ix, lift.is_some(), now);
        let appear = message
            .appear
            .map_or(1.0, |appear| ease_out_cubic(appear.progress(now)));
        let attachments = self.conversations[index]
            .attachments
            .get(&message.id)
            .map_or(&[][..], Vec::as_slice);
        let bubble = self.bubble(message, attachments, last, layer, lift, cx);
        let side = |column: Div| {
            if message.outgoing {
                column.items_end()
            } else {
                column.items_start()
            }
        };
        let details =
            lift.map(|_| chip(&self.look).child(self.with_sim(message.details(), message.slot)));
        let label = match (lift, last) {
            (Some(_), _) => Some(self.message_actions(message, now, cx)),
            (None, true) => Some(div().pt(px(4.)).child(self.label_chip(message))),
            (None, false) => None,
        };
        div()
            .relative()
            .top(px(motion.offset + motion::NEW_MESSAGE_RISE * (1.0 - appear)))
            .opacity(motion.opacity * appear)
            .children(day)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .map(side)
                    .pt(px(if first { 12. } else { 3. }))
                    .children(details.map(|details| div().pb(px(6.)).child(details)))
                    .child(bubble)
                    .children(label),
            )
    }

    /// A call with the thread's peer, on a chip between the messages: what
    /// happened and when. Tapped, it opens the peer's page.
    fn call_line(&self, call: &Call, layer: Layer, cx: &mut Context<Self>) -> Div {
        let missed = call.direction == Direction::Missed;
        let text = format!("{} · {}", call.summary(), call.written.clock);
        let text = self.with_sim(text, call.slot);
        let mut chip = self
            .reason_chip(direction_icon(call.direction), text, missed)
            .id(("thread-call", call.id as usize));
        if layer.live() {
            let number = call.number.clone();
            chip = chip
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.overlay.is_open() {
                        return this.dismiss(cx);
                    }
                    cx.emit(Ask::Person(number.clone()));
                }));
        }
        div().pt(px(12.)).flex().justify_center().child(chip)
    }

    /// What happened to a message, or its time, on the chip under its run.
    fn label_chip(&self, message: &Message) -> Div {
        let (label, error) = message.label();
        if error {
            self.reason_chip(Icon::Alert, label, true)
        } else {
            chip(&self.look).child(self.with_sim(label, message.slot))
        }
    }

    /// `text` with the SIM in `slot` after it, while there are two.
    fn with_sim(&self, text: String, slot: u8) -> String {
        match self.sims.name(slot) {
            Some(sim) => format!("{text} · {sim}"),
            None => text,
        }
    }

    /// The picture tapped in a thread, over the whole screen on black, fading
    /// in. A tap or Back closes it.
    pub(super) fn viewer(
        &self,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let Some(Overlay::Picture(id, index)) = self.overlay.shown() else {
            return None;
        };
        let Some(Picture::Ready(source)) = self.pictures.get(&(*id, *index)) else {
            return None;
        };
        let fade = self.overlay.progress(now);
        let live = self.overlay.is_open();
        Some(
            div()
                .id("viewer")
                .absolute()
                .inset_0()
                .bg(gpui::black())
                .opacity(fade)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(source.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .when(live, |v| {
                    v.on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss(cx);
                    }))
                }),
        )
    }

    /// An attachment in a bubble: the picture, or a line naming the file.
    /// A picture opens over the whole screen when tapped.
    fn attachment(
        &self,
        id: u64,
        part: &Attachment,
        ink: gpui::Hsla,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let radius = px(self.look.bubble_radius() - 4.0);
        let picture = part
            .picture()
            .then(|| self.pictures.get(&(id, part.index)))
            .flatten();
        match picture {
            Some(Picture::Ready(source)) => {
                let index = part.index;
                div()
                    .id(SharedString::from(format!("picture-{id}-{index}")))
                    .child(
                        img(source.clone())
                            .w(px(PICTURE_WIDTH))
                            .object_fit(ObjectFit::Contain)
                            .rounded(radius),
                    )
                    .when(live, |picture| {
                        picture.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.overlay.is_open() {
                                return this.dismiss(cx);
                            }
                            this.show(Overlay::Picture(id, index), cx);
                        }))
                    })
                    .into_any_element()
            }
            Some(Picture::Loading) => div()
                .w(px(PICTURE_WIDTH))
                .h(px(PICTURE_WAIT_HEIGHT))
                .rounded(radius)
                .bg(denial_look_gpui::color(self.look.palette.secondary, 0.15))
                .into_any_element(),
            _ => {
                let what = if part.picture() {
                    tr("Picture that cannot be shown")
                } else {
                    tr("Attachment")
                };
                div()
                    .px(px(10.))
                    .py(px(5.))
                    .flex()
                    .flex_col()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(what))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(ink.opacity(0.8))
                            .child(format!(
                                "{} · {}",
                                part.name,
                                conversations::size(part.size)
                            )),
                    )
                    .into_any_element()
            }
        }
    }

    fn bubble(
        &self,
        message: &Message,
        attachments: &[Attachment],
        last: bool,
        layer: Layer,
        lift: Option<f32>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let ink = if message.outgoing {
            self.look.on_accent
        } else {
            self.look.palette.foreground
        };
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            ..Default::default()
        };
        let text = StyledText::new(message.text.clone()).with_highlights(
            message
                .spans
                .iter()
                .map(|span| (span.range.clone(), underline)),
        );
        let layout = text.layout().clone();
        let radius = px(self.look.bubble_radius());
        let fill = if message.outgoing {
            div().bg(solid(self.look.accent)).rounded(radius)
        } else {
            island_run(&self.look).rounded(radius)
        };
        let mut bubble = fill
            .id(("message", message.id as usize))
            .max_w(relative(0.78))
            .text_color(solid(ink))
            .line_height(relative(1.4));
        bubble = if attachments.is_empty() {
            bubble.px(px(14.)).py(px(9.)).child(text)
        } else {
            // Pictures fill the bubble but for a thin edge; text goes under.
            let ink = solid(ink);
            bubble
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(
                    attachments
                        .iter()
                        .map(|part| self.attachment(message.id, part, ink, layer.live(), cx)),
                )
                .when(!message.text.is_empty(), |bubble| {
                    bubble.child(div().px(px(10.)).py(px(5.)).child(text))
                })
        };
        if last {
            bubble = if message.outgoing {
                bubble.rounded_br(px(MIN_RADIUS))
            } else {
                bubble.rounded_bl(px(MIN_RADIUS))
            };
        }
        if let Some(t) = lift {
            bubble = bubble.shadow(lifted(t));
        }
        if layer.live() {
            let id = message.id;
            // A bubble of pictures alone draws no text: its layout was never
            // measured, and asking it where a tap fell would panic.
            let drawn = attachments.is_empty() || !message.text.is_empty();
            bubble = bubble.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let at = drawn
                    .then(|| layout.index_for_position(event.position()).ok())
                    .flatten();
                this.tap_message(id, at, cx);
            }));
            bubble = self.holdable(bubble, Held::Message(id), cx);
        }
        bubble
    }

    /// The actions under a held message: Copy, Delete, Retry when it did not
    /// go out or arrive, and Add to contacts when it came from a number no
    /// contact has.
    pub(super) fn message_actions(
        &self,
        message: &Message,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = message.id;
        let mut buttons = Vec::new();
        if message.failed() || message.undelivered() {
            buttons.push(self.button(
                "retry",
                Face::Both(Icon::Retry, tr("Retry")),
                Fill::Clear,
                true,
                cx,
                move |this, _, cx| {
                    this.dismiss(cx);
                    this.retry(id, cx);
                },
            ));
        }
        let [copy, delete] = self.copy_delete(id, cx);
        buttons.push(copy);
        let sender = self.message_peer(id).filter(|_| !message.outgoing);
        if let Some(sender) = sender.filter(|sender| self.people.addable(sender)) {
            buttons.push(self.button(
                "add-contact",
                Face::Both(Icon::Plus, tr("Add to contacts")),
                Fill::Clear,
                true,
                cx,
                move |this, _, cx| {
                    this.dismiss(cx);
                    cx.emit(Ask::AddContact(sender.clone()));
                },
            ));
        }
        buttons.push(delete);
        self.action_group(now, buttons)
    }

    /// Copy and Delete for message `id`, in a thread or the blocked folder.
    pub(super) fn copy_delete(&self, id: u64, cx: &mut Context<Self>) -> [gpui::Stateful<Div>; 2] {
        [
            self.button(
                "copy",
                Face::Both(Icon::Copy, tr("Copy")),
                Fill::Clear,
                true,
                cx,
                move |this, _, cx| {
                    this.dismiss(cx);
                    if let Some(text) = this.message_text(id) {
                        this.copy(text, tr("Copied"), cx);
                    }
                },
            ),
            self.button(
                "delete",
                Face::Both(Icon::Delete, tr("Delete")),
                Fill::Danger,
                true,
                cx,
                move |this, _, cx| this.show(Overlay::Confirm(Confirm::DeleteMessage(id)), cx),
            ),
        ]
    }

    /// The thread's bottom zone: a chip that blocks sending, and the
    /// composer, or a chip in its place for a sender that takes no replies.
    pub(super) fn composer_zone(
        &self,
        index: usize,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let peer = &self.conversations[index].peer;
        if !conversations::replyable(peer) {
            return div()
                .flex()
                .justify_center()
                .pb(px(12.))
                .child(chip(&self.look).child(tr("This sender takes no replies")))
                .into_any_element();
        }
        let text = self.composer.read(cx).text().trim();
        let blocked = self.cannot_send_to(peer);
        let ready = !text.is_empty() && blocked.is_none();
        let counter = (!text.is_empty())
            .then(|| segments::count(text))
            .filter(|count| count.parts > 1 || count.left <= COUNTER_FROM)
            .map(|count| match count.parts {
                1 => count.left.to_string(),
                parts => format!("{} · {parts}", count.left),
            });
        let reason = blocked.map(|(glyph, reason)| {
            div()
                .flex()
                .justify_center()
                .child(self.reason_chip(glyph, reason, false))
        });
        // The SIM the message goes out on; a tap takes the other one.
        let sim = self.sim_for(peer).and_then(|slot| self.sims.name(slot));
        let sim = sim.map(|name| {
            let peer = peer.clone();
            div()
                .id("composer-sim")
                .flex_none()
                .occlude()
                .h(px(COMPOSER_HEIGHT))
                .my(px((input::LINE - COMPOSER_HEIGHT) / 2.0))
                .mr(px(-14.))
                .px(px(14.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(self.look.accent_text))
                .child(name)
                .when(layer.live(), |sim| {
                    sim.cursor_pointer()
                        // As on Send, the focus stays in the composer.
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.swap_sim(&peer, cx);
                        }))
                })
        });
        let palette = &self.look.palette;
        let composer = self.composer.clone();
        let mut field = input::press_anywhere(glass_island(&self.look), &self.composer)
            .id("composer")
            .flex_1()
            .min_w_0()
            .min_h(px(COMPOSER_HEIGHT))
            .px(px(14.))
            .py(px((COMPOSER_HEIGHT - input::LINE) / 2.0))
            .flex()
            .items_end()
            .gap(px(8.))
            .child(self.composer.clone())
            .children(counter.map(|counter| {
                div()
                    .flex_none()
                    .line_height(px(input::LINE))
                    .text_size(px(12.))
                    .text_color(solid(palette.secondary))
                    .child(counter)
            }))
            .children(sim);
        if layer.live() {
            field = field.on_click(move |_, window, cx| {
                cx.stop_propagation();
                window.focus(&composer.focus_handle(cx), cx);
            });
        }
        let send = if ready {
            self.button(
                "send",
                Face::Icon(Icon::Send),
                Fill::Accent,
                layer.live(),
                cx,
                |this, _, cx| this.send(cx),
            )
        } else {
            glass_island(&self.look)
                .id("send")
                .text_color(solid(palette.secondary))
                .child(icon(Icon::Send, px(ICON), solid(palette.secondary)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(INSET))
            .children(reason)
            // The field grows upwards as the text wraps; Send stays at its
            // foot.
            .child(
                div().flex().items_end().gap(px(INSET)).child(field).child(
                    send.flex_none()
                        .size(px(TOUCH))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        // A press on Send leaves the focus in the composer, so
                        // the keyboard stays up for the next message.
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
                ),
            )
            .into_any_element()
    }
}
