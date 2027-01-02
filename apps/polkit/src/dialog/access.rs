//! denial-portal's Access request: schema 1 of its dialog socket. The
//! caller decides what the answer means and keeps it; this shows the
//! question and relays the answer.

use denial_look_gpui::{say, solid};
use gpui::{
    ClickEvent, Context, Div, FocusHandle, Focusable, FontWeight, ObjectFit, Window, div, img,
    prelude::*, px,
};
use serde_json::{Map, Value, json};

use super::choice::Choice;
use super::link::Link;
use super::{Cancel, Confirm, Frame, Receive, monogram};
use crate::apps;

/// The choice that makes an answer "always" or "never".
const REMEMBER: &str = "remember";
const ICON: f32 = 56.0;
const ICON_PHONE: f32 = 64.0;

pub struct Access {
    frame: Frame,
    link: Link,
    focus: FocusHandle,
    asking: bool,
    app_id: String,
    app: Option<apps::App>,
    title: String,
    subtitle: String,
    body: String,
    grant_label: String,
    deny_label: String,
    choices: Vec<Choice>,
    answered: bool,
}

impl Access {
    pub fn new(frame: Frame, link: Link, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            frame,
            link,
            focus,
            asking: false,
            app_id: String::new(),
            app: None,
            title: String::new(),
            subtitle: String::new(),
            body: String::new(),
            grant_label: String::new(),
            deny_label: String::new(),
            choices: Vec::new(),
            answered: false,
        }
    }

    /// Once-or-always buttons for both answers, in place of a switch.
    fn remembers(&self) -> bool {
        self.choices
            .iter()
            .any(|choice| choice.id == REMEMBER && choice.boolean())
    }

    fn answer(&mut self, grant: bool, always: bool, cx: &mut Context<Self>) {
        if self.answered {
            return;
        }
        // Declining needs no request: without one there is nothing to tell.
        if !self.asking && !grant {
            return cx.quit();
        }
        if !self.asking {
            return;
        }
        self.answered = true;
        let remembers = self.remembers();
        let choices: Map<String, Value> = self
            .choices
            .iter()
            .map(|choice| {
                let value = if choice.id == REMEMBER && remembers {
                    always.to_string()
                } else {
                    choice.value.clone()
                };
                (choice.id.clone(), Value::String(value))
            })
            .collect();
        let message = json!({"type": "answer", "grant": grant, "choices": choices});
        // The portal ends this process once it has the answer.
        if self.link.send(&message).is_err() {
            cx.quit();
        }
        cx.notify();
    }

    fn choose(&mut self, index: usize, value: String, cx: &mut Context<Self>) {
        if let Some(choice) = self.choices.get_mut(index) {
            choice.value = value;
            cx.notify();
        }
    }

    fn app_identity(&self) -> Div {
        let phone = self.frame.phone;
        let icon_size = if phone { ICON_PHONE } else { ICON };
        let name = self
            .app
            .as_ref()
            .map(|app| app.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if self.app_id.is_empty() {
                    say("An app").to_string()
                } else {
                    self.app_id.clone()
                }
            });
        let icon = match self.app.as_ref().and_then(|app| app.icon.clone()) {
            Some(path) => {
                let fallback = name.clone();
                img(path)
                    .size(px(icon_size))
                    .flex_none()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || monogram(&fallback, icon_size).into_any_element())
                    .into_any_element()
            }
            None => monogram(&name, icon_size).into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(if phone { 16. } else { 14. }))
            .child(icon)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if phone { 4. } else { 2. }))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(if phone { 14. } else { 13. }))
                            .line_height(gpui::relative(1.3))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(solid(self.frame.look.palette.secondary))
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(if phone { 21. } else { 16. }))
                            .line_height(gpui::relative(1.28))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_normal()
                            .line_clamp(4)
                            .child(self.title.clone()),
                    ),
            )
    }
}

impl Receive for Access {
    fn receive(&mut self, message: Value, _: &mut Window, cx: &mut Context<Self>) {
        if message["type"] != "request" {
            return;
        }
        let text = |key: &str| message[key].as_str().unwrap_or_default().to_owned();
        self.app_id = text("appId");
        self.app = apps::find(&self.app_id);
        self.title = text("title");
        self.subtitle = text("subtitle");
        self.body = text("body");
        self.grant_label = text("grantLabel");
        self.deny_label = text("denyLabel");
        self.choices = Choice::parse(&message["choices"]);
        self.asking = true;
        cx.notify();
    }
}

impl Render for Access {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.frame.look;
        let phone = self.frame.phone;
        let asking = self.asking && !self.answered;
        let remembers = self.remembers();
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(if phone { 16. } else { 10. }))
            .min_w_0()
            .child(self.app_identity());
        if !self.subtitle.is_empty() {
            content = content.child(
                div()
                    .min_w_0()
                    .text_size(px(if phone { 16. } else { 14. }))
                    .line_height(gpui::relative(1.42))
                    .whitespace_normal()
                    .line_clamp(6)
                    .child(self.subtitle.clone()),
            );
        }
        if !self.body.is_empty() {
            content = content.child(
                div()
                    .min_w_0()
                    .text_size(px(if phone { 16. } else { 13. }))
                    .line_height(gpui::relative(1.42))
                    .whitespace_normal()
                    .line_clamp(8)
                    .text_color(solid(look.palette.secondary))
                    .child(self.body.clone()),
            );
        }
        for (index, choice) in self.choices.iter().enumerate() {
            if remembers && choice.id == REMEMBER {
                continue;
            }
            content = content.child(self.frame.choice(index, choice, cx, Self::choose));
        }
        if remembers {
            // Allow once is the colored answer. Never/Decline sit on their
            // own row, a step below, so a thumb cannot tap them for Allow.
            let gap = if phone { 12. } else { 10. };
            let always = self
                .frame
                .button("always", say("Always allow"), false, asking)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(true, true, cx)));
            let once = self
                .frame
                .button("once", say("Allow once"), true, asking)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(true, false, cx)));
            let never = self
                .frame
                .reject_button("never", say("Never"), asking)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(false, true, cx)));
            let decline = self
                .frame
                .reject_button("decline", say("Decline"), true)
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.answer(false, false, cx)),
                );
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if phone { 16. } else { 10. }))
                    .pt(px(if phone { 12. } else { 8. }))
                    .child(
                        div()
                            .flex()
                            .gap(px(gap))
                            .child(always.flex_1().min_w_0())
                            .child(once.flex_1().min_w_0()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(gap))
                            .child(never.flex_1().min_w_0())
                            .child(decline.flex_1().min_w_0()),
                    ),
            );
        } else {
            let deny = if self.deny_label.is_empty() {
                say("Decline")
            } else {
                self.deny_label.clone().into()
            };
            let grant = if self.grant_label.is_empty() {
                say("Allow")
            } else {
                self.grant_label.clone().into()
            };
            let deny = self.frame.reject_button("deny", deny, true).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.answer(false, false, cx)),
            );
            let grant = self.frame.button("grant", grant, true, asking).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.answer(true, false, cx)),
            );
            if phone {
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .pt(px(12.))
                        .child(grant.w_full())
                        .child(deny.w_full()),
                );
            } else {
                content = content.child(self.frame.buttons([deny, grant]));
            }
        }
        self.frame
            .canvas(0.0, content, window)
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.answer(false, false, cx)))
            // Enter never grants: allowing takes a deliberate press.
            .on_action(cx.listener(|_, _: &Confirm, _, _| {}))
    }
}

impl Focusable for Access {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
