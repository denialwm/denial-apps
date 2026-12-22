//! The settings. Firefox keeps them: a change is asked of it, and the screen
//! shows what it answers.

use denial_look::mobile::{GESTURE_INSET, ISLAND_GAP, TOUCH};
use denial_look::{PRESSED_FILL, motion};
use denial_look_gpui::{
    Icon, Item, Segment, chip, color, control_fill, control_radius, icon, island_list,
    modal_island, modal_layer, say, solid,
};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, div, prelude::*,
    px,
};

use crate::browser::{Browser, Clearing};
use crate::engine::Settings;

const PAD: f32 = 16.0;

/// A row of the settings, as the list has them.
#[derive(Clone, Copy)]
pub(crate) enum Row {
    Caption(&'static str),
    Default,
    /// A search engine, by its place among them, and where it sits.
    Engine(usize, Segment),
    Strict,
    HttpsOnly,
    Searches,
    Clear,
    Version(usize),
}

impl Browser {
    pub(crate) fn setting_rows(settings: &Settings) -> Vec<Row> {
        let count = settings.engines.len();
        let engines = (0..count).map(|ix| Row::Engine(ix, Segment::at(ix, count)));
        [Row::Default, Row::Caption("Search engine")]
            .into_iter()
            .chain(engines)
            .chain([
                Row::Caption("Privacy"),
                Row::Strict,
                Row::HttpsOnly,
                Row::Searches,
                Row::Clear,
                Row::Caption("About"),
                Row::Version(0),
                Row::Version(1),
            ])
            .collect()
    }

    pub(crate) fn settings_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(settings) = &self.settings else {
            // Firefox is still starting.
            return div().into_any_element();
        };
        let rows = Self::setting_rows(settings);
        let list = island_list(
            &self.setting_list,
            &self.look,
            self.screen_top(),
            GESTURE_INSET + ISLAND_GAP,
            cx,
            move |this, ix, _, cx| match (rows.get(ix), &this.settings) {
                (Some(row), Some(settings)) => this.setting(*row, settings, cx),
                _ => Item::None,
            },
        );
        self.column(list).into_any_element()
    }

    fn setting(&self, row: Row, settings: &Settings, cx: &mut Context<Self>) -> Item {
        let island = |ix, row: Stateful<Div>| Item::row(Segment::at(ix, 4), Some(PAD), row);
        match row {
            Row::Caption(caption) => {
                Item::apart(div().flex().child(chip(&self.look).child(say(caption))))
            }
            Row::Default => {
                let is = self.is_default;
                let row = self
                    .setting_row(
                        "default",
                        say("Default browser"),
                        Some(say("Links in other apps open here")),
                        Segment::ALONE,
                        self.toggle(is),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Another one takes its place, and nothing else.
                        if !is {
                            this.ask_default(true, cx);
                        }
                    }));
                Item::row(Segment::ALONE, None, row)
            }
            Row::Engine(ix, segment) => {
                let name = settings.engines[ix].clone();
                let chosen = name == settings.engine;
                let mark = div().size(px(22.)).children(
                    chosen.then(|| icon(Icon::Read, px(22.), solid(self.look.accent_text))),
                );
                let row = self
                    .setting_row(("engine", ix), name.clone(), None, segment, mark)
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.set("engine", name.to_string());
                    }));
                Item::row(segment, Some(PAD), row)
            }
            Row::Strict => {
                let on = settings.strict;
                let row = self
                    .setting_row(
                        "strict",
                        say("Strict tracking protection"),
                        Some(say("Blocks more trackers. Some pages may not work")),
                        Segment::at(0, 4),
                        self.toggle(on),
                    )
                    .on_click(cx.listener(move |this, _, _, _| this.set("strict", !on)));
                island(0, row)
            }
            Row::HttpsOnly => {
                let on = settings.https_only;
                let row = self
                    .setting_row(
                        "https-only",
                        say("Only secure pages"),
                        Some(say("Asks before it opens a page without HTTPS")),
                        Segment::at(1, 4),
                        self.toggle(on),
                    )
                    .on_click(cx.listener(move |this, _, _, _| this.set("httpsOnly", !on)));
                island(1, row)
            }
            Row::Searches => {
                let on = self.searches.on();
                let row = self
                    .setting_row(
                        "searches",
                        say("Search history"),
                        Some(say("Kept on this device. Turning it off deletes it")),
                        Segment::at(2, 4),
                        self.toggle(on),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.searches.turn(!on);
                        this.find_searches(cx);
                    }));
                island(2, row)
            }
            Row::Clear => {
                let state = match self.clearing {
                    Clearing::Running => say("Clearing"),
                    Clearing::Done => say("Cleared"),
                    Clearing::No | Clearing::Asked => SharedString::default(),
                };
                let state = div()
                    .text_color(solid(self.look.palette.secondary))
                    .child(state);
                let row = self
                    .setting_row(
                        "clear",
                        say("Clear browsing data"),
                        Some(say("Cookies, site data, cache and history")),
                        Segment::at(3, 4),
                        state,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.clearing != Clearing::Running {
                            this.clearing = Clearing::Asked;
                            cx.notify();
                        }
                    }));
                island(3, row)
            }
            Row::Version(ix) => {
                let (name, version) = match ix {
                    0 => ("Browser Beta", env!("CARGO_PKG_VERSION").into()),
                    _ => ("Firefox", settings.version.clone()),
                };
                Item::row(
                    Segment::at(ix, 2),
                    None,
                    div()
                        .flex()
                        .px(px(PAD))
                        .py(px(14.))
                        .child(div().flex_1().child(name))
                        .child(
                            div()
                                .text_color(solid(self.look.palette.secondary))
                                .child(version),
                        ),
                )
            }
        }
    }

    fn set(&self, name: &str, value: impl Into<serde_json::Value>) {
        if let Some(engine) = &self.engine {
            engine.set(name, value);
        }
    }

    fn setting_row(
        &self,
        id: impl Into<ElementId>,
        title: SharedString,
        detail: Option<SharedString>,
        segment: Segment,
        end: Div,
    ) -> Stateful<Div> {
        let radius = px(self.look.group_radius());
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        div()
            .id(id)
            .min_h(px(TOUCH + 6.0))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(PAD))
            .py(px(10.))
            .when(segment.first, |row| row.rounded_t(radius))
            .when(segment.last, |row| row.rounded_b(radius))
            .cursor_pointer()
            .active(move |style| style.bg(pressed))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(title)
                    .children(detail.map(|detail| {
                        div()
                            .text_size(px(12.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(detail)
                    })),
            )
            .child(end.flex_none())
    }

    fn toggle(&self, on: bool) -> Div {
        let (track, knob) = if on {
            (solid(self.look.accent), self.look.on_accent)
        } else {
            (control_fill(&self.look), self.look.palette.secondary)
        };
        div()
            .w(px(45.))
            .h(px(26.))
            .p(px(3.))
            .flex()
            .when(on, |toggle| toggle.justify_end())
            .rounded_full()
            .bg(track)
            .child(div().size(px(20.)).rounded_full().bg(solid(knob)))
    }

    pub(crate) fn clear_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let foreground = solid(self.look.palette.foreground);
        let button = |id: &'static str, label, fill: Hsla, text: Hsla| {
            div()
                .id(id)
                .flex_1()
                .h(px(TOUCH))
                .flex()
                .items_center()
                .justify_center()
                .rounded(control_radius(&self.look))
                .bg(fill)
                .text_color(text)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(say(label))
        };
        let cancel = button("cancel", "Cancel", control_fill(&self.look), foreground).on_click(
            cx.listener(|this, _, _, cx| {
                this.clearing = Clearing::No;
                cx.notify();
            }),
        );
        let clear = button(
            "clear-now",
            "Clear",
            solid(self.look.accent),
            solid(self.look.on_accent),
        )
        .on_click(cx.listener(|this, _, _, cx| this.clear_data(cx)));
        modal_layer(motion::DIM_ALPHA)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                modal_island(&self.look)
                    .w_full()
                    .max_w(px(420.))
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(say("Clear browsing data?")),
                    )
                    .child(say(
                        "This signs you out of websites and closes all tabs. It cannot be undone.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .pt(px(6.))
                            .child(cancel)
                            .child(clear),
                    ),
            )
            .into_any_element()
    }
}
