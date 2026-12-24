//! The settings. Firefox keeps them: a change is asked of it, and the screen
//! shows what it answers.

use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, ISLAND_GAP, TOUCH};
use denial_look::{PRESSED_FILL, motion};
use denial_look_gpui::{
    Icon, Segment, chip, color, control_fill, control_radius, icon, island_run, modal_island,
    modal_layer, say, solid,
};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, div, prelude::*,
    px,
};

use crate::browser::{Browser, Clearing};

const PAD: f32 = 16.0;

use crate::hover::Toggle;

impl Browser {
    pub(crate) fn settings_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(settings) = &self.settings else {
            // Firefox is still starting.
            return div().into_any_element();
        };
        let separator = color(
            self.look.palette.separator,
            self.look.palette.separator_alpha,
        );
        let section = |rows: Vec<AnyElement>, indent: Option<f32>| {
            let mut group = island_run(&self.look).flex().flex_col();
            for (ix, row) in rows.into_iter().enumerate() {
                if ix > 0
                    && let Some(indent) = indent
                {
                    group = group.child(div().h(px(1.)).ml(px(indent)).bg(separator));
                }
                group = group.child(row);
            }
            group
        };
        let caption = |label: &'static str| div().flex().child(chip(&self.look).child(say(label)));

        let is_default = self.is_default;
        let default_row = self
            .setting_row(
                "default",
                say("Default browser"),
                Some(say("Links in other apps open here")),
                Segment::ALONE,
                self.toggle(is_default),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                // Another one takes its place, and nothing else.
                if !is_default {
                    this.ask_default(true, cx);
                }
            }));

        let engine_count = settings.engines.len();
        let engine_rows: Vec<_> = settings
            .engines
            .iter()
            .enumerate()
            .map(|(ix, name)| {
                let name = name.clone();
                let segment = Segment::at(ix, engine_count);
                let chosen = name == settings.engine;
                let mark = div().size(px(22.)).children(
                    chosen.then(|| icon(Icon::Read, px(22.), solid(self.look.accent_text))),
                );
                self.setting_row(("engine", ix), name.clone(), None, segment, mark)
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.set("engine", name.to_string());
                    }))
                    .into_any_element()
            })
            .collect();

        let mut zoom =
            |id, glyph, by: i64| self.button(id, glyph, cx, move |this, _, _| this.set("zoom", by));
        let zoom_row = self.plain_row(
            "zoom",
            say("Default zoom"),
            Some(say("Websites you zoom yourself keep their own")),
            div()
                .flex()
                .items_center()
                .child(zoom("zoom-out", Icon::Minus, -1))
                .child(
                    div()
                        .w(px(52.))
                        .text_center()
                        .child(format!("{}%", settings.zoom)),
                )
                .child(zoom("zoom-in", Icon::Plus, 1)),
        );

        let strict_on = settings.strict;
        let https_only_on = settings.https_only;
        let searches_on = self.searches.on();
        let closed_on = self.closed.on();
        let clear_state = match self.clearing {
            Clearing::Running => say("Clearing"),
            Clearing::Done => say("Cleared"),
            Clearing::No | Clearing::Asked => SharedString::default(),
        };
        let privacy_rows = vec![
            self.setting_row(
                "strict",
                say("Strict tracking protection"),
                Some(say("Blocks more trackers. Some pages may not work")),
                Segment::at(0, 5),
                self.toggle(strict_on),
            )
            .on_click(cx.listener(move |this, _, _, _| this.set("strict", !strict_on)))
            .into_any_element(),
            self.setting_row(
                "https-only",
                say("Only secure pages"),
                Some(say("Asks before it opens a page without HTTPS")),
                Segment::at(1, 5),
                self.toggle(https_only_on),
            )
            .on_click(cx.listener(move |this, _, _, _| this.set("httpsOnly", !https_only_on)))
            .into_any_element(),
            self.setting_row(
                "searches",
                say("Search history"),
                Some(say("Kept on this device. Turning it off deletes it")),
                Segment::at(2, 5),
                self.toggle(searches_on),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.searches.turn(!searches_on);
                this.save_searches(cx);
                this.find_searches(cx);
            }))
            .into_any_element(),
            self.setting_row(
                "closed",
                say("Reopen closed tabs"),
                Some(say("Until the browser closes. Turning it off forgets them")),
                Segment::at(3, 5),
                self.toggle(closed_on),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.keep_closed(!closed_on, cx)))
            .into_any_element(),
            self.setting_row(
                "clear",
                say("Clear browsing data"),
                Some(say("Cookies, site data, cache and history")),
                Segment::at(4, 5),
                div()
                    .text_color(solid(self.look.palette.secondary))
                    .child(clear_state),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.clearing != Clearing::Running {
                    this.clearing = Clearing::Asked;
                    cx.notify();
                }
            }))
            .into_any_element(),
        ];

        let about_rows = [
            (
                "Vector5 Beta",
                SharedString::from(env!("CARGO_PKG_VERSION")),
            ),
            ("Firefox", settings.version.clone()),
        ]
        .into_iter()
        .map(|(name, version)| {
            div()
                .flex()
                .px(px(PAD))
                .py(px(14.))
                .child(div().flex_1().child(name))
                .child(
                    div()
                        .text_color(solid(self.look.palette.secondary))
                        .child(version),
                )
                .into_any_element()
        })
        .collect();

        let content = div()
            .cull_offscreen()
            .replay_scroll(|_, _, _| false)
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.setting_scroll)
            .px(px(CONTENT_EDGE))
            .pt(px(self.screen_top()))
            .pb(px(GESTURE_INSET + ISLAND_GAP))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .child(section(vec![default_row.into_any_element()], None))
            .child(caption("Search engine"))
            .when(!engine_rows.is_empty(), |col| {
                col.child(section(engine_rows, Some(PAD)))
            })
            .child(caption("Pages"))
            .child(section(vec![zoom_row.into_any_element()], None))
            .child(caption("Privacy"))
            .child(section(privacy_rows, Some(PAD)))
            .child(caption("About"))
            .child(section(about_rows, None));
        self.column(content).into_any_element()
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
        let row = self
            .plain_row(id, title, detail, end)
            .when(segment.first, |row| row.rounded_t(radius))
            .when(segment.last, |row| row.rounded_b(radius))
            .cursor_pointer();
        self.hovers(row).active(move |style| style.bg(pressed))
    }

    /// One that does nothing itself.
    fn plain_row(
        &self,
        id: impl Into<ElementId>,
        title: SharedString,
        detail: Option<SharedString>,
        end: Div,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .min_h(px(TOUCH + 6.0))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(PAD))
            .py(px(10.))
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

    pub(crate) fn toggle(&self, on: bool) -> Div {
        div().child(Toggle::new(self.look.clone(), on))
    }

    pub(crate) fn clear_dialog(&self, up: f32, cx: &mut Context<Self>) -> AnyElement {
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
                .map(|button| self.hovers(button))
                .child(say(label))
        };
        let cancel = button("cancel", "Cancel", control_fill(&self.look), foreground).on_click(
            cx.listener(|this, _, _, cx| {
                // On its way out it is no longer asked.
                if this.clearing == Clearing::Asked {
                    this.clearing = Clearing::No;
                }
                cx.notify();
            }),
        );
        let clear = button(
            "clear-now",
            "Clear",
            solid(self.look.accent),
            solid(self.look.on_accent),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if this.clearing == Clearing::Asked {
                this.clear_data(cx);
            }
        }));
        modal_layer(motion::DIM_ALPHA * up)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                modal_island(&self.look)
                    .map(|face| {
                        if self.wide {
                            self.glass(face, "clear", up)
                        } else {
                            face
                        }
                    })
                    .relative()
                    .top(px((1.0 - up) * motion::IN_RISE))
                    .opacity(up)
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
