//! The running plugins' own pages. The shell describes them (Denial's
//! docs/protocol/control-v1.md, "Plugin settings pages"); what the user
//! picks is kept in Denial's settings document, where the shell reads it.

use std::rc::Rc;
use std::time::Duration;

use denial_look::words::tr;
use denial_look_gpui::{Icon, color, island, solid};
use gpui::{
    AsyncApp, Context, Div, Focusable, SharedString, Stateful, Task, WeakEntity, Window, div,
    prelude::*, px,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Dialog, Layer, Screen, Settings};
use crate::{catalog, lights};

/// How often the pages are read while they show: a rebuild of the desktop
/// changes them.
const READ: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct PluginOptions {
    pages: Vec<Page>,
    /// Their titles, for the home screen.
    titles: SharedString,
    following: Option<Task<()>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Page {
    id: String,
    title: String,
    rows: Vec<Row>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Row {
    id: String,
    label: String,
    #[serde(default)]
    description: String,
    /// Null for a row that opens a page.
    #[serde(default)]
    initial: Value,
    #[serde(flatten)]
    kind: Kind,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Kind {
    Switch,
    Slider {
        min: f64,
        max: f64,
        step: Option<f64>,
        #[serde(default)]
        unit: String,
    },
    Choice {
        choices: Vec<Choice>,
    },
    Text,
    /// A colour, kept as `#rrggbb`; without one, nothing, which is called
    /// `none`.
    Color {
        #[serde(default)]
        none: String,
    },
    /// Opens a page of its own.
    Page {
        on: Option<On>,
        rows: Vec<Row>,
    },
}

/// The switch that turns what a page is about on and off. The page's rows
/// show while it is on.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct On {
    id: String,
    initial: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Choice {
    value: String,
    label: String,
}

impl Page {
    /// The row `id`, which opens a page.
    fn part(&self, id: &str) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| row.id == id && matches!(row.kind, Kind::Page { .. }))
    }
}

impl Row {
    fn detail(&self) -> Option<SharedString> {
        (!self.description.is_empty()).then(|| self.description.clone().into())
    }
}

/// The pages this Settings understands: one from a newer Denial with
/// something else in it is left out.
fn pages(answer: &Value) -> Vec<Page> {
    answer["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|page| Page::deserialize(page).ok())
        .collect()
}

/// Keeps the option `id` in Denial's settings document. An id has a dot in
/// it and is one key.
fn keep(document: &mut Value, id: &str, value: Value) {
    if !document["plugins"].is_object() {
        document["plugins"] = json!({});
    }
    document["plugins"][id] = value;
}

/// The value of a slider from `min` to `max` at `level`, on a step.
fn slid(level: f64, min: f64, max: f64, step: Option<f64>) -> f64 {
    let value = min + level * (max - min);
    match step.filter(|step| *step > 0.0) {
        Some(step) => (min + ((value - min) / step).round() * step).min(max),
        None => (value * 1000.0).round() / 1000.0,
    }
}

impl Settings {
    /// Reads the pages once as Settings starts, for the home screen to know
    /// whether there are any.
    pub(super) async fn find_plugin_pages(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let Ok(link) = this.read_with(cx, |view, _| view.denial.link.clone()) else {
            return;
        };
        let answer = link.plugin_pages().await.unwrap_or_default();
        let _ = this.update(cx, |view, cx| view.take_plugin_pages(&answer, cx));
    }

    fn take_plugin_pages(&mut self, answer: &Value, cx: &mut Context<Self>) {
        let pages = pages(answer);
        catalog::set_plugin_pages(!pages.is_empty());
        if self.plugin_options.pages != pages {
            let titles: Vec<&str> = pages.iter().map(|page| page.title.as_str()).collect();
            self.plugin_options.titles = titles.join(", ").into();
            self.plugin_options.pages = pages;
            cx.notify();
        }
    }

    /// Reads the running plugins' pages while they, or the list of them,
    /// show.
    pub(super) fn follow_plugin_options(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("plugins") && !matches!(self.screen, Screen::PluginOptions { .. }) {
            self.plugin_options.following = None;
            return;
        }
        if self.plugin_options.following.is_some() {
            return;
        }
        let link = self.denial.link.clone();
        self.plugin_options.following = Some(cx.spawn(async move |this, cx| {
            loop {
                // An older Denial does not know the question.
                let answer = link.plugin_pages().await.unwrap_or_default();
                let taken = this.update(cx, |view, cx| view.take_plugin_pages(&answer, cx));
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(READ).await;
            }
        }));
    }

    /// A row for each plugin with options, which opens its page.
    pub(super) fn plugin_pages(&self, live: bool, cx: &mut Context<Self>) -> Option<Div> {
        let pages = &self.plugin_options.pages;
        (!pages.is_empty()).then(|| {
            self.rows_island(pages.iter(), 0., |page, ends| {
                let id: SharedString = page.id.clone().into();
                let row = self
                    .row(
                        SharedString::from(format!("plugin-page:{id}")),
                        None,
                        page.title.clone(),
                        None,
                        ends,
                    )
                    .child(self.chevron());
                self.live(row, live, cx, move |this, window, cx| {
                    let (page, part) = (id.clone(), None);
                    this.open(Screen::PluginOptions { page, part }, window, cx)
                })
            })
        })
    }

    /// The names of the plugins with options.
    pub(super) fn plugin_page_titles(&self) -> SharedString {
        self.plugin_options.titles.clone()
    }

    pub(super) fn plugin_page_title(&self, id: &str, part: Option<&str>) -> SharedString {
        self.plugin_page(id)
            .and_then(|page| match part {
                Some(part) => page.part(part).map(|row| &row.label),
                None => Some(&page.title),
            })
            .map(|title| title.clone().into())
            .unwrap_or_default()
    }

    fn plugin_page(&self, id: &str) -> Option<&Page> {
        self.plugin_options.pages.iter().find(|page| page.id == id)
    }

    pub(super) fn plugin_options_screen(
        &self,
        id: &str,
        part: Option<&str>,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let live = layer.live();
        let shown = self.plugin_page(id).and_then(|page| match part {
            Some(part) => Some((page, Some(page.part(part)?))),
            None => Some((page, None)),
        });
        let Some((page, part)) = shown else {
            return vec![island(&self.look).child(self.row(
                "plugin-page-gone",
                Some(Icon::Alert),
                tr("This plugin is not running."),
                None,
                (true, true),
            ))];
        };
        let mut islands = Vec::new();
        let rows = match part {
            Some(part) => {
                let Kind::Page { on, rows } = &part.kind else {
                    return islands;
                };
                if let Some(on) = on {
                    islands.push(island(&self.look).child(self.plugin_switch(part, on, live, cx)));
                    if !self.plugin_switch_on(on) {
                        return islands;
                    }
                }
                rows
            }
            None => &page.rows,
        };
        if !rows.is_empty() {
            islands.push(self.rows_island(rows.iter(), 0., |row, ends| {
                self.plugin_option(&page.id, row, ends, live, cx)
            }));
        }
        islands
    }

    /// What the user kept for the option `id`.
    fn plugin_value(&self, id: &str) -> &Value {
        self.denial
            .document
            .as_ref()
            .map_or(&Value::Null, |document| &document["plugins"][id])
    }

    fn plugin_switch_on(&self, on: &On) -> bool {
        self.plugin_value(&on.id).as_bool().unwrap_or(on.initial)
    }

    /// The switch at the top of the page `part` opens.
    fn plugin_switch(
        &self,
        part: &Row,
        on: &On,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (id, now) = (on.id.clone(), self.plugin_switch_on(on));
        let row = self.row(
            SharedString::from(format!("plugin-option:{id}")),
            None,
            part.label.clone(),
            part.detail(),
            (true, true),
        );
        self.live(row.child(self.toggle(now)), live, cx, move |this, _, cx| {
            this.keep_plugin_option(id.clone(), json!(!now), cx)
        })
    }

    fn plugin_option(
        &self,
        page: &str,
        row: &Row,
        ends: (bool, bool),
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = SharedString::from(format!("plugin-option:{}", row.id));
        let detail = row.detail();
        let kept = self.plugin_value(&row.id);
        let id = row.id.clone();
        let line = |detail| self.row(key.clone(), None, row.label.clone(), detail, ends);
        match &row.kind {
            Kind::Switch => {
                let on = kept.as_bool().or(row.initial.as_bool()).unwrap_or(false);
                self.live(
                    line(detail).child(self.toggle(on)),
                    live,
                    cx,
                    move |this, _, cx| this.keep_plugin_option(id.clone(), json!(!on), cx),
                )
            }
            &Kind::Slider {
                min,
                max,
                step,
                ref unit,
            } => {
                let value = kept
                    .as_f64()
                    .filter(|value| (min..=max).contains(value))
                    .or(row.initial.as_f64())
                    .unwrap_or(min);
                let level = if max > min {
                    (value - min) / (max - min)
                } else {
                    0.0
                };
                self.slider_row(
                    key.clone(),
                    None,
                    row.label.clone(),
                    detail,
                    format!("{}{unit}", (value * 100.0).round() / 100.0).into(),
                    level as f32,
                    live,
                    ends,
                    cx,
                    Rc::new(move |this, level, done, cx| {
                        let value = json!(slid(level.clamp(0.0, 1.0).into(), min, max, step));
                        if done {
                            this.keep_plugin_option(id.clone(), value, cx);
                        } else if let Some(document) = this.denial.document.as_mut() {
                            keep(document, &id, value);
                            cx.notify();
                        }
                    }),
                )
            }
            Kind::Choice { choices } => {
                let value = kept.as_str().or(row.initial.as_str()).unwrap_or_default();
                let picked = choices.iter().position(|choice| choice.value == value);
                let shown = picked.map_or(value, |ix| &choices[ix].label).to_owned();
                let (title, choices) = (row.label.clone(), choices.clone());
                self.live(
                    line(detail).child(self.value(shown)),
                    live,
                    cx,
                    move |this, _, cx| {
                        let (id, values) = (id.clone(), choices.clone());
                        this.show(
                            Dialog::Pick {
                                title: title.clone().into(),
                                options: choices
                                    .iter()
                                    .map(|choice| choice.label.clone().into())
                                    .collect(),
                                picked: picked.unwrap_or(usize::MAX),
                                pick: Rc::new(move |this, ix, _, cx| {
                                    let value = json!(values[ix].value);
                                    this.keep_plugin_option(id.clone(), value, cx)
                                }),
                            },
                            cx,
                        )
                    },
                )
            }
            Kind::Page { on, .. } => {
                let shown = on.as_ref().map(|on| {
                    let on = self.plugin_switch_on(on);
                    self.value(if on { "On" } else { "Off" })
                });
                let (page, part) = (SharedString::from(page.to_owned()), SharedString::from(id));
                self.live(
                    line(detail).children(shown).child(self.chevron()),
                    live,
                    cx,
                    move |this, window, cx| {
                        let (page, part) = (page.clone(), Some(part.clone()));
                        this.open(Screen::PluginOptions { page, part }, window, cx)
                    },
                )
            }
            Kind::Color { none } => {
                let now = kept.as_str().and_then(lights::parse);
                let shown = match now {
                    Some(rgb) => div()
                        .flex_none()
                        .size(px(26.))
                        .rounded_full()
                        .border_1()
                        .border_color(color(self.look.palette.foreground, 0.3))
                        .bg(solid(rgb)),
                    None => self.value(none.clone()),
                };
                let (title, none) = (
                    SharedString::from(row.label.clone()),
                    SharedString::from(none.clone()),
                );
                self.live(line(detail).child(shown), live, cx, move |this, _, cx| {
                    let id = id.clone();
                    let save =
                        move |this: &mut Self, picked: Option<u32>, cx: &mut Context<Self>| {
                            let value = picked.map(lights::hex).unwrap_or_default();
                            this.keep_plugin_option(id.clone(), json!(value), cx)
                        };
                    this.ask_color(title.clone(), none.clone(), now, Rc::new(save), cx)
                })
            }
            Kind::Text => {
                let text = kept.as_str().or(row.initial.as_str()).unwrap_or_default();
                let (title, text) = (row.label.clone(), text.to_owned());
                self.live(
                    line(detail).child(self.value(text.clone())),
                    live,
                    cx,
                    move |this, window, cx| {
                        this.ask_plugin_text(id.clone(), title.clone(), text.clone(), window, cx)
                    },
                )
            }
        }
    }

    fn ask_plugin_text(
        &mut self,
        id: String,
        title: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.output_field
            .update(cx, |field, cx| field.set_text(text, cx));
        self.show(
            Dialog::TextEdit {
                title: title.into(),
                detail: "",
                valid: Rc::new(|_| true),
                save: Rc::new(move |this, text, cx| {
                    this.keep_plugin_option(id.clone(), json!(text), cx)
                }),
            },
            cx,
        );
        window.focus(&self.output_field.focus_handle(cx), cx);
    }

    fn keep_plugin_option(&mut self, id: String, value: Value, cx: &mut Context<Self>) {
        self.change(
            "Plugin settings",
            move |document| keep(document, &id, value.clone()),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_kind_of_row_and_leaves_out_an_unknown_page() {
        let row = |kind: &str, more: Value| {
            let mut row = json!({"id": "a.b", "label": "B", "initial": true, "kind": kind});
            for (key, value) in more.as_object().unwrap() {
                row[key] = value.clone();
            }
            row
        };
        let answer = json!({"pages": [
            {"id": "a.page", "title": "A", "rows": [
                row("switch", json!({})),
                row("slider", json!({"min": 0.0, "max": 10.0, "unit": " px"})),
                row("choice", json!({"choices": [{"value": "x", "label": "X"}]})),
                row("text", json!({})),
                row("color", json!({"none": "Accent color"})),
            ]},
            {"id": "b.page", "title": "B", "rows": [row("hologram", json!({}))]},
        ]});
        let pages = pages(&answer);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].rows.len(), 5);
    }

    #[test]
    fn a_row_can_open_a_page_with_a_switch() {
        let answer = json!({"pages": [{"id": "a.page", "title": "A", "rows": [
            {"id": "a.b", "label": "B", "initial": true, "kind": "switch"},
            {"id": "a.part", "label": "Part", "description": "", "kind": "page",
             "on": {"id": "a.part.on", "initial": true},
             "rows": [{"id": "a.part.c", "label": "C", "initial": 1.0,
                       "kind": "slider", "min": 0.0, "max": 2.0}]},
            {"id": "a.plain", "label": "Plain", "kind": "page", "rows": []},
        ]}]});
        let pages = pages(&answer);
        assert!(pages[0].part("a.b").is_none());
        let Kind::Page { on, rows } = &pages[0].part("a.part").unwrap().kind else {
            unreachable!()
        };
        let on = on.as_ref().unwrap();
        assert_eq!((on.id.as_str(), on.initial), ("a.part.on", true));
        assert_eq!(rows[0].id, "a.part.c");
        let plain = &pages[0].part("a.plain").unwrap().kind;
        assert!(matches!(plain, Kind::Page { on: None, .. }));
    }

    #[test]
    fn an_option_is_one_key_under_plugins() {
        let mut document = json!({"version": 30});
        keep(&mut document, "a.b", json!(true));
        assert_eq!(document["plugins"], json!({"a.b": true}));
    }

    #[test]
    fn a_slider_stops_on_its_steps() {
        assert_eq!(slid(0.52, 0.0, 10.0, Some(2.0)), 6.0);
        assert_eq!(slid(1.0, 0.0, 9.0, Some(2.0)), 9.0);
        assert_eq!(slid(0.5, 1.0, 2.0, None), 1.5);
    }
}
