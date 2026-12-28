//! Messages' settings: delivery reports, the SIM dmail uses, the blocked
//! numbers, the sample conversations, and the folder of messages from
//! blocked senders.

use denial_look::words::tr;
use std::time::Instant;

use denial_look::mobile::{AVATAR, CONTENT_EDGE, ISLAND_GAP};
use denial_look::{INSET, MIN_RADIUS, lerp_rgb};
use denial_look_gpui::{
    Icon, chip, color, control_fill, control_radius, icon, island, island_run, lifted,
    motion as gpui_motion, solid,
};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, SharedString, Stateful, div, list, prelude::*,
    px,
};

use super::parts::{Face, Fill, ICON, Pieces, place};
use super::{Ask, Held, Layer, Messages, Screen};
use crate::data;

impl Messages {
    pub(super) fn settings(
        &self,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let live = layer.live();
        let reports = self.delivery_reports;
        let mut report_toggle = div()
            .id("delivery-reports")
            .cursor_pointer()
            .child(self.toggle("delivery-reports-toggle", reports));
        if live {
            report_toggle = report_toggle.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_delivery_reports(!reports, cx);
            }));
        }
        let sending = island(&self.look)
            .child(self.row(
                Icon::Delivered,
                tr("Delivery reports"),
                Some(tr("Ask the network to confirm each message arrived").into()),
                report_toggle,
            ))
            .child(self.separator())
            .child(self.row(
                Icon::Sim,
                tr("SIM for messages"),
                None,
                self.sim_choice(live, cx),
            ));
        let mut blocked = island(&self.look);
        if self.blocked.is_empty() {
            blocked = blocked.child(self.row(Icon::Block, tr("No blocked numbers"), None, div()));
        }
        for (ix, number) in self.blocked.iter().enumerate() {
            let number = number.clone();
            let name = self.people.name(&number).to_owned();
            let detail = (name != number).then(|| number.clone().into());
            let unblock = self.button(
                ("unblock", ix),
                Face::Label(tr("Unblock")),
                Fill::Control,
                live,
                cx,
                move |this, _, cx| this.block(number.clone(), false, cx),
            );
            blocked = blocked
                .when(ix > 0, |island| island.child(self.separator()))
                .child(self.row(Icon::Block, name, detail, unblock));
        }
        let count = self.blocked_messages.len();
        let mut folder = self
            .row(
                Icon::Message,
                tr("Blocked messages"),
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(solid(self.look.palette.secondary))
                    .children((count > 0).then(|| count.to_string()))
                    .child(icon(
                        Icon::Chevron,
                        px(ICON),
                        solid(self.look.palette.secondary),
                    )),
            )
            .id("blocked-messages");
        if live {
            folder =
                self.press(folder, Fill::Clear)
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.open(Screen::Blocked, window, cx)
                    }));
        }
        let blocked = blocked
            .child(self.separator())
            .child(folder.rounded_b(px(self.look.group_radius())));
        let shown = self.samples;
        let mut sample_toggle = div()
            .id("samples")
            .cursor_pointer()
            .child(self.toggle("samples-toggle", shown));
        if live {
            sample_toggle = sample_toggle.on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(Ask::Samples(!shown));
            }));
        }
        let samples = island(&self.look).child(self.row(
            Icon::Message,
            tr("Samples"),
            Some(
                tr("Made-up contacts, calls and chats to try the app. The chats go nowhere").into(),
            ),
            sample_toggle,
        ));
        // A caption keeps the gutter to the island it names; the gap is
        // between sections.
        let section = |caption: Div, island: Div| {
            div()
                .flex()
                .flex_col()
                .gap(px(INSET))
                .child(caption)
                .child(island)
        };
        let parts: [Div; 3] = [
            section(self.chip_row(tr("Sending")), sending),
            section(self.chip_row(tr("Blocked numbers")), blocked),
            section(self.chip_row(tr("Try it")), samples),
        ];
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .px(px(CONTENT_EDGE))
            .pt(px(self.screen_top()))
            .pb(px(self.list_bottom(&Screen::Settings, Instant::now())))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .children(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(ix, part)| place(part, self.item_motion(layer, ix, false, now))),
            )
            .into_any_element()
    }

    /// Messages from blocked senders, newest first, each with its sender and
    /// time on a chip.
    pub(super) fn blocked_folder(
        &self,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.blocked_messages.is_empty() {
            let island = self.state_island(
                Icon::Block,
                tr("No blocked messages"),
                tr("Messages from blocked numbers are kept here, without a notification."),
                None,
            );
            return div()
                .px(px(CONTENT_EDGE))
                .pt(px(self.screen_top()))
                .child(place(island, self.item_motion(layer, 0, false, now)))
                .into_any_element();
        }
        let bottom = self.list_bottom(&Screen::Blocked, now);
        let first = self.blocked_list.logical_scroll_top().item_ix;
        list(
            self.blocked_list.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let now = Instant::now();
                let count = this.blocked_messages.len();
                let Some(item) = this.blocked_item(ix, layer, now, cx) else {
                    return div().into_any_element();
                };
                let held = this.blocked_messages[ix].0;
                let lifted = this.lift(&Held::Message(held), now).is_some();
                place(
                    div()
                        .px(px(CONTENT_EDGE))
                        .when(ix == 0, |item| item.pt(px(this.screen_top() - INSET)))
                        .when(ix + 1 == count, |item| item.pb(px(bottom)))
                        .child(item),
                    this.item_motion(layer, ix.saturating_sub(first), lifted, now),
                )
                .into_any_element()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// Message `ix` of the blocked folder: its sender's avatar, the bubble,
    /// and under it its sender and time on a chip, or its actions while it
    /// is held.
    fn blocked_item(
        &self,
        ix: usize,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (id, sender, text, time) = self.blocked_messages.get(ix)?;
        let held = Held::Message(*id);
        let lift = self.lift(&held, now);
        let mut bubble = island_run(&self.look)
            .id(("blocked", *id as usize))
            .max_w_full()
            .rounded(px(self.look.bubble_radius()))
            .rounded_bl(px(MIN_RADIUS))
            .px(px(14.))
            .py(px(9.))
            .line_height(gpui::relative(1.4))
            .child(text.clone());
        if let Some(t) = lift {
            bubble = bubble.shadow(lifted(t));
        }
        if layer.live() {
            bubble = bubble.on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.dismiss(cx);
            }));
            bubble = self.holdable(bubble, held, cx);
        }
        let under = match lift {
            Some(_) => self.action_group(now, self.copy_delete(*id, cx).into()),
            None => chip(&self.look).child(format!(
                "{} · {}",
                self.people.name(sender),
                data::full_time(*time, data::now())
            )),
        };
        Some(
            div()
                .pt(px(9.))
                .flex()
                .items_end()
                .gap(px(INSET))
                .child(self.peer_avatar(sender, AVATAR))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.))
                        .child(bubble)
                        .child(under),
                ),
        )
    }

    /// A section chip over an island of rows.
    fn chip_row(&self, label: &'static str) -> Div {
        div().flex().child(chip(&self.look).child(label))
    }

    /// A setting: its icon tile, its label and what it says, and its control.
    fn row(
        &self,
        glyph: Icon,
        label: impl Into<SharedString>,
        detail: Option<SharedString>,
        control: impl IntoElement,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(11.))
            .px(px(14.))
            .py(px(11.))
            .child(
                div()
                    .flex_none()
                    .size(px(33.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(control_radius(&self.look))
                    .bg(control_fill(&self.look))
                    .child(icon(glyph, px(20.), solid(self.look.palette.foreground))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(div().truncate().child(label.into()))
                    .children(detail.map(|detail| {
                        div()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(detail)
                    })),
            )
            .child(div().flex_none().child(control))
    }

    fn separator(&self) -> Div {
        div().h(px(1.)).bg(color(
            self.look.palette.separator,
            self.look.palette.separator_alpha,
        ))
    }

    fn toggle(&self, id: impl Into<ElementId>, on: bool) -> AnyElement {
        let track_off = control_fill(&self.look);
        let accent = self.look.accent;
        let on_accent = self.look.on_accent;
        let off_knob = self.look.palette.secondary;
        gpui_motion::eased(id, &self.look, on, move |t| {
            let track = if t > 0.01 {
                track_off.blend(color(accent, t))
            } else {
                track_off
            };
            let knob = lerp_rgb(off_knob, on_accent, t);
            div()
                .w(px(45.))
                .h(px(26.))
                .relative()
                .rounded_full()
                .bg(track)
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left(px(3.0 + 19.0 * t))
                        .size(px(20.))
                        .rounded_full()
                        .bg(solid(knob)),
                )
        })
    }

    /// SIM 1 or SIM 2, as dmail has it; none until dmail says.
    fn sim_choice(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let inner_radius = denial_look::nested_radius(control_radius(&self.look).as_f32(), 3.0);
        let accent = self.look.accent;
        let on_accent = self.look.on_accent;
        let fg = self.look.palette.foreground;
        let has_slot = self.sim_slot == 1 || self.sim_slot == 2;
        let pill = has_slot.then(|| {
            let target = if self.sim_slot == 2 { 1.0 } else { 0.0 };
            gpui_motion::sprung("sim-pill", &self.look, target, move |at| {
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(3.0 + 47.0 * at))
                    .w(px(44.))
                    .h(px(34.))
                    .rounded(px(inner_radius))
                    .bg(solid(accent))
            })
        });
        let segment = |slot: u8, cx: &mut Context<Self>| -> Stateful<Div> {
            let chosen = self.sim_slot == slot;
            let mut segment = div()
                .id(("sim", slot as usize))
                .relative()
                .w(px(44.))
                .h(px(34.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(inner_radius))
                .font_weight(FontWeight::SEMIBOLD)
                .child(gpui_motion::eased(
                    ("sim-ink", slot as usize),
                    &self.look,
                    chosen,
                    move |t| {
                        div()
                            .text_color(solid(lerp_rgb(fg, on_accent, t)))
                            .child(slot.to_string())
                    },
                ));
            if !chosen && live {
                segment = segment
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_sim_slot(slot, cx);
                    }));
            }
            segment
        };
        div()
            .relative()
            .flex()
            .p(px(3.))
            .gap(px(3.))
            .rounded(control_radius(&self.look))
            .bg(control_fill(&self.look))
            .children(pill)
            .child(segment(1, cx))
            .child(segment(2, cx))
    }
}
