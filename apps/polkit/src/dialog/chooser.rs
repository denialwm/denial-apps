//! denial-portal's app chooser: which app opens a link or file. Schema 1
//! of its dialog socket. The portal remembers the answer; this shows the
//! apps it offers and relays the one picked, once or always.

use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{color, say, solid};
use gpui::{
    ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, ObjectFit, Stateful,
    Window, div, img, prelude::*, px,
};
use serde_json::{Value, json};

use super::link::Link;
use super::{Cancel, Confirm, Frame, Receive, monogram};
use crate::apps;

const ROW: f32 = 52.0;
const ICON: f32 = 36.0;
/// Rows shown before the list scrolls.
const ROWS_SHOWN: f32 = 6.0;
/// More apps than this bring the search field.
const SEARCH_FROM: usize = 6;
const FIELD_HEIGHT: f32 = 44.0;

struct Entry {
    /// Desktop id without `.desktop`, as the portal names it.
    id: String,
    name: String,
    icon: Option<std::path::PathBuf>,
}

impl Entry {
    fn new(id: &str) -> Self {
        let app = apps::find(id);
        let name = app
            .as_ref()
            .map(|app| app.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.to_owned());
        Self {
            id: id.to_owned(),
            name,
            icon: app.and_then(|app| app.icon),
        }
    }
}

pub struct Chooser {
    frame: Frame,
    link: Link,
    focus: FocusHandle,
    field: Entity<TextInput>,
    asking: bool,
    answered: bool,
    /// What is being opened: the file's name, else the link.
    subject: String,
    /// The app picked last time, first in the list.
    last: String,
    entries: Vec<Entry>,
    selected: Option<String>,
}

impl Chooser {
    pub fn new(frame: Frame, link: Link, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextInput::new(say("Search apps"), &frame.look, 1, cx);
            field.set_text_size(15.0, cx);
            field
        });
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&field, |this, _, _: &Submitted, cx| {
            // Enter in the search field takes the only app left.
            let query = this.query(cx);
            let only = {
                let mut shown = this.shown(&query);
                match (shown.next(), shown.next()) {
                    (Some(only), None) => Some(only.id.clone()),
                    _ => None,
                }
            };
            if let Some(id) = only {
                this.select(id, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            frame,
            link,
            focus,
            field,
            asking: false,
            answered: false,
            subject: String::new(),
            last: String::new(),
            entries: Vec::new(),
            selected: None,
        }
    }

    /// The apps in this order: the last choice, then by name.
    fn set_choices(&mut self, choices: &Value) {
        let mut entries: Vec<Entry> = choices
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(Entry::new)
            .collect();
        entries.sort_by(|a, b| {
            (a.id != self.last)
                .cmp(&(b.id != self.last))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        entries.dedup_by(|a, b| a.id == b.id);
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| !entries.iter().any(|entry| entry.id == *selected))
        {
            self.selected = None;
        }
        self.entries = entries;
    }

    fn query(&self, cx: &Context<Self>) -> String {
        self.field.read(cx).text().trim().to_lowercase()
    }

    fn shown<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a Entry> + 'a {
        self.entries
            .iter()
            .filter(move |entry| query.is_empty() || entry.name.to_lowercase().contains(query))
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id);
        cx.notify();
    }

    fn answer(&mut self, always: bool, cx: &mut Context<Self>) {
        if self.answered || !self.asking {
            return;
        }
        let Some(app) = self.selected.clone() else {
            return;
        };
        self.answered = true;
        let message = json!({
            "type": "answer",
            "grant": true,
            "choices": {"app": app, "always": always.to_string()},
        });
        // The portal ends this process once it has the answer.
        if self.link.send(&message).is_err() {
            cx.quit();
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.answered {
            return;
        }
        if !self.asking || self.link.send(&json!({"type": "cancel"})).is_err() {
            return cx.quit();
        }
        self.answered = true;
        cx.notify();
    }

    fn icon(entry: &Entry) -> gpui::AnyElement {
        match entry.icon.clone() {
            Some(path) => {
                let fallback = entry.name.clone();
                img(path)
                    .size(px(ICON))
                    .flex_none()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || monogram(&fallback, ICON).into_any_element())
                    .into_any_element()
            }
            None => monogram(&entry.name, ICON).into_any_element(),
        }
    }

    fn list(&self, query: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let look = &self.frame.look;
        let foreground = look.palette.foreground;
        let rows = self.shown(query).enumerate().map(|(index, entry)| {
            let selected = self.selected.as_deref() == Some(entry.id.as_str());
            let id = entry.id.clone();
            div()
                .id(("app", index))
                .h(px(ROW))
                .flex_none()
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .cursor_pointer()
                .when(selected, |row| row.bg(color(look.accent, 0.18)))
                .hover(move |style| style.bg(color(foreground, 0.06)))
                .active(move |style| style.bg(color(foreground, 0.1)))
                .child(Self::icon(entry))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(if selected {
                            look.accent_text
                        } else {
                            foreground
                        }))
                        .child(entry.name.clone()),
                )
                .when(selected, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(16.))
                            .text_color(solid(look.accent_text))
                            .child("✓"),
                    )
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.select(id.clone(), cx);
                    // A second tap on the picked app opens it, this once.
                    if event.click_count() > 1 {
                        this.answer(false, cx);
                    }
                }))
        });
        self.frame
            .toolbar(div().id("apps"))
            .w_full()
            .flex()
            .flex_col()
            .max_h(px(ROW * ROWS_SHOWN + ROW / 2.))
            .overflow_y_scroll()
            .children(rows)
    }

    fn search(&self) -> Div {
        self.frame
            .toolbar(div())
            .w_full()
            .h(px(FIELD_HEIGHT))
            .flex()
            .items_center()
            .px(px(16.))
            .child(div().flex_1().min_w_0().child(self.field.clone()))
    }
}

impl Receive for Chooser {
    fn receive(&mut self, message: Value, _: &mut Window, cx: &mut Context<Self>) {
        match message["type"].as_str() {
            Some("request") => {
                let text = |key: &str| message[key].as_str().unwrap_or_default().to_owned();
                self.last = text("lastChoice");
                let filename = text("filename");
                self.subject = if filename.is_empty() {
                    text("uri")
                } else {
                    filename
                };
                self.set_choices(&message["choices"]);
                if self.entries.iter().any(|entry| entry.id == self.last) {
                    self.selected = Some(self.last.clone());
                }
                self.asking = true;
            }
            Some("choices") => self.set_choices(&message["choices"]),
            _ => return,
        }
        cx.notify();
    }
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.frame.look;
        let live = self.asking && !self.answered && self.selected.is_some();
        let query = self.query(cx);
        let mut content = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(say("Open with")),
                )
                .when(!self.subject.is_empty(), |title| {
                    title.child(
                        div()
                            .text_size(px(13.))
                            .text_color(solid(look.palette.secondary))
                            .truncate()
                            .child(self.subject.clone()),
                    )
                }),
        );
        if self.asking && self.entries.is_empty() {
            content = content.child(
                div()
                    .text_size(px(14.))
                    .text_color(solid(look.palette.secondary))
                    .child(say("No app on this device opens this.")),
            );
        } else {
            if self.entries.len() > SEARCH_FROM {
                content = content.child(self.search());
            }
            content = content.child(self.list(&query, cx));
        }
        let buttons = [
            self.frame
                .button("always", say("Always"), false, live)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(true, cx))),
            self.frame
                .button("once", say("Just once"), true, live)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.answer(false, cx))),
        ];
        let buttons: Vec<Stateful<Div>> = if self.asking && self.entries.is_empty() {
            vec![
                self.frame
                    .button("cancel", say("Cancel"), false, true)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx))),
            ]
        } else if self.frame.phone {
            buttons
                .into_iter()
                .map(|button| button.flex_1().min_w_0())
                .collect()
        } else {
            buttons.into()
        };
        content = content.child(self.frame.buttons(buttons));
        self.frame
            .canvas(0.0, content, window)
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.cancel(cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.answer(false, cx)))
    }
}

impl Focusable for Chooser {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
