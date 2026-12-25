//! A caller's choice, as Access and the file chooser show it: a switch for
//! a yes-or-no choice, buttons for the others.

use denial_look::{CONTROL_FILL, floating};
use denial_look_gpui::{color, solid};
use gpui::{ClickEvent, Context, Div, div, prelude::*, px};
use serde_json::Value;

use super::Frame;

/// One of the caller's choices. Without options it is a boolean, "true" or
/// "false".
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub value: String,
}

impl Choice {
    pub fn boolean(&self) -> bool {
        self.options.is_empty()
    }

    /// A request's `choices`: `[{id, label, options: [{id, label}],
    /// initial}]`.
    pub fn parse(choices: &Value) -> Vec<Self> {
        choices
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|choice| {
                Some(Self {
                    id: choice["id"].as_str()?.to_owned(),
                    label: choice["label"].as_str()?.to_owned(),
                    value: choice["initial"].as_str()?.to_owned(),
                    options: choice["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|option| {
                            Some((
                                option["id"].as_str()?.to_owned(),
                                option["label"].as_str()?.to_owned(),
                            ))
                        })
                        .collect(),
                })
            })
            .collect()
    }
}

impl Frame {
    /// Choice `index`; a click calls `choose` with the value it picks.
    pub(super) fn choice<V: 'static>(
        &self,
        index: usize,
        choice: &Choice,
        cx: &mut Context<V>,
        choose: fn(&mut V, usize, String, &mut Context<V>),
    ) -> Div {
        let look = &self.look;
        let phone = self.phone;
        let label = div()
            .flex_1()
            .min_w_0()
            .text_size(px(if phone { 15. } else { 14. }))
            .line_height(gpui::relative(1.3))
            .whitespace_normal()
            .child(choice.label.clone());
        if choice.boolean() {
            let on = choice.value == "true";
            let track = div()
                .id(("switch", index))
                .flex_none()
                .w(px(if phone { 52. } else { 46. }))
                .h(px(if phone { 32. } else { 28. }))
                .p(px(3.))
                .rounded_full()
                .cursor_pointer()
                .flex()
                .when(on, |track| track.justify_end())
                .bg(if on {
                    solid(look.accent)
                } else {
                    color(look.palette.foreground, CONTROL_FILL * 2.)
                })
                .border(px(floating::EDGE_WIDTH))
                .border_color(color(look.palette.foreground, look.palette.edge_alpha))
                .child(div().size(px(if phone { 26. } else { 22. })).rounded_full().bg(solid(if on {
                    look.on_accent
                } else {
                    look.palette.foreground
                })))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    choose(this, index, (!on).to_string(), cx)
                }));
            return div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(label)
                .child(track);
        }
        let options = choice
            .options
            .iter()
            .enumerate()
            .map(|(option, (id, text))| {
                let picked = *id == choice.value;
                let id = id.clone();
                self.button(("option", index * 64 + option), text.clone(), picked, true)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        choose(this, index, id.clone(), cx)
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label)
            .child(div().flex().flex_wrap().gap(px(8.)).children(options))
    }
}
