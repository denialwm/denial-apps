//! The settings. Firefox keeps them: a change is asked of it, and the screen
//! shows what it answers.

use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, ISLAND_GAP, TOUCH};
use denial_look::{PRESSED_FILL, motion};
use denial_look_gpui::{
    Icon, Segment, chip, color, control_fill, control_radius, icon, island_run, modal_island,
    modal_layer, say, solid,
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, FontWeight, Hsla, Pixels, Point, SharedString,
    Stateful, div, prelude::*, px,
};

use crate::browser::{Browser, Clearing};
use crate::engine::{Answer, Ask, Choice, Field, SearchEngine};
use crate::hover::Toggle;
use crate::shortcuts::Own;
use crate::sites;

const PAD: f32 = 16.0;
const ENGINE_EDIT: i64 = 1;
const ENGINE_REMOVE: i64 = 2;
const ENGINE_HINT: &str = "Put %s where the search words go, as in https://example.com/search?q=%s";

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

        let engine_count = settings.engines.len() + 1;
        let secondary = solid(self.look.palette.secondary);
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let mut engine_rows: Vec<_> = settings
            .engines
            .iter()
            .enumerate()
            .map(|(ix, entry)| {
                let name = entry.name.clone();
                let segment = Segment::at(ix, engine_count);
                let chosen = name == settings.engine;
                let custom = entry.url.is_some();
                let mut end = div().flex().items_center().gap(px(4.));
                if chosen {
                    end = end.child(icon(Icon::Read, px(22.), solid(self.look.accent_text)));
                } else if !custom {
                    end = end.child(div().size(px(22.)));
                }
                if custom {
                    let for_menu = name.clone();
                    end = end.child(
                        div()
                            .id(("engine-menu", ix))
                            .flex_none()
                            .size(px(self.control()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(control_radius(&self.look))
                            .cursor_pointer()
                            .map(|button| self.hovers(button))
                            .active(move |style| style.bg(pressed))
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.ask_engine_menu(for_menu.clone(), event.position(), cx);
                            }))
                            .child(icon(Icon::MoreVertical, px(20.), secondary)),
                    );
                }
                let for_select = name.clone();
                let detail = entry.url.as_ref().map(|url| {
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(secondary)
                        .child(url.clone())
                });
                let mut row = self
                    .setting_row_custom(("engine", ix), name.clone(), detail, segment, end)
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.set("engine", for_select.to_string());
                    }));
                if custom {
                    let for_context = name;
                    row = row.on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.is_right_click() {
                            this.ask_engine_menu(for_context.clone(), event.position(), cx);
                        }
                    }));
                }
                row.into_any_element()
            })
            .collect();
        engine_rows.push(
            self.setting_row(
                "engine-add",
                say("Add search engine"),
                None,
                Segment::at(settings.engines.len(), engine_count),
                div()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Plus, px(20.), solid(self.look.accent_text))),
            )
            .on_click(cx.listener(|this, _, _, cx| this.edit_search_engine(None, cx)))
            .into_any_element(),
        );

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
            .child(section(engine_rows, Some(PAD)))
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

    fn ask_engine_menu(&mut self, name: SharedString, at: Point<Pixels>, cx: &mut Context<Self>) {
        let choice = |label: &'static str, value, glyph| Choice {
            label: label.into(),
            value,
            icon: Some(glyph),
            ..Choice::default()
        };
        let ask = Ask {
            options: vec![
                choice("Edit", ENGINE_EDIT, Icon::New),
                choice("Remove", ENGINE_REMOVE, Icon::Delete),
            ],
            ..Ask::default()
        };
        self.ask_own(Own::EngineMenu(name), Some(at), ask, cx);
    }

    fn edit_search_engine(&mut self, was: Option<SharedString>, cx: &mut Context<Self>) {
        let existing = was.as_ref().and_then(|was| {
            self.settings
                .as_ref()?
                .engines
                .iter()
                .find(|entry| entry.name == *was)
        });
        let (title, name, url) = match existing {
            Some(entry) => (
                "Edit search engine",
                entry.name.to_string(),
                entry.url.as_deref().unwrap_or_default().to_owned(),
            ),
            None => ("Add search engine", String::new(), String::new()),
        };
        self.ask_engine_fields(was, title, ENGINE_HINT, name, url, cx);
    }

    fn ask_engine_fields(
        &mut self,
        was: Option<SharedString>,
        title: &'static str,
        text: &'static str,
        name: String,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let field = |label: &'static str, value| Field {
            label: label.into(),
            value,
            secret: false,
        };
        let ask = Ask {
            title: title.into(),
            text: text.into(),
            fields: vec![field("Name", name), field("Search URL", url)],
            buttons: vec![Some("Save".into()), None],
            ..Ask::default()
        };
        self.ask_own(Own::EditEngine(was), None, ask, cx);
    }

    pub(crate) fn engine_menu_answered(
        &mut self,
        name: SharedString,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        match answer.option {
            Some(ENGINE_EDIT) => self.edit_search_engine(Some(name), cx),
            Some(ENGINE_REMOVE) => {
                if let Some(engine) = &self.engine {
                    engine.remove_engine(&name);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn edit_engine_answered(
        &mut self,
        was: Option<SharedString>,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        let [typed_name, typed_url] = &answer.fields[..] else {
            return;
        };
        let existing = self
            .settings
            .as_ref()
            .map_or(&[][..], |settings| settings.engines.as_slice());
        match validate_engine(was.as_deref(), typed_name, typed_url, existing) {
            Ok((name, url)) => {
                if let Some(engine) = &self.engine {
                    match was {
                        Some(was) => engine.edit_engine(&was, &name, &url),
                        None => engine.add_engine(&name, &url),
                    }
                }
            }
            Err(wrong) => {
                let title = if was.is_some() {
                    "Edit search engine"
                } else {
                    "Add search engine"
                };
                self.ask_engine_fields(
                    was,
                    title,
                    wrong,
                    typed_name.clone(),
                    typed_url.clone(),
                    cx,
                );
            }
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
        let secondary = solid(self.look.palette.secondary);
        let detail =
            detail.map(|detail| div().text_size(px(12.)).text_color(secondary).child(detail));
        self.setting_row_custom(id, title, detail, segment, end)
    }

    fn setting_row_custom(
        &self,
        id: impl Into<ElementId>,
        title: SharedString,
        detail: Option<Div>,
        segment: Segment,
        end: Div,
    ) -> Stateful<Div> {
        let radius = px(self.look.group_radius());
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let row = self
            .plain_row_custom(id, title, detail, end)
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
        let secondary = solid(self.look.palette.secondary);
        let detail =
            detail.map(|detail| div().text_size(px(12.)).text_color(secondary).child(detail));
        self.plain_row_custom(id, title, detail, end)
    }

    fn plain_row_custom(
        &self,
        id: impl Into<ElementId>,
        title: SharedString,
        detail: Option<Div>,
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
                    .child(div().truncate().child(title))
                    .children(detail),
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

/// Validates and normalizes a custom search engine URL template, accepting
/// either `%s` or `{searchTerms}` after the host.
fn search_url(typed: &str) -> Result<String, &'static str> {
    let normalized = typed.trim().replace("{searchTerms}", "%s");
    let Some(url) = sites::address(&normalized) else {
        return Err("This is not the address of a website");
    };
    let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
    let (host, after_host) = rest
        .find(['/', '?', '#'])
        .map_or((rest, ""), |at| rest.split_at(at));
    if host.contains("%s") {
        return Err("This is not the address of a website");
    }
    if !after_host.contains("%s") {
        return Err("Include %s where the search words go");
    }
    Ok(url)
}

fn validate_engine(
    was: Option<&str>,
    name: &str,
    typed_url: &str,
    existing: &[SearchEngine],
) -> Result<(String, String), &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name");
    }
    let taken = existing.iter().any(|entry| {
        let same_as_was = was.is_some_and(|was| entry.name.eq_ignore_ascii_case(was));
        !same_as_was && entry.name.eq_ignore_ascii_case(name)
    });
    if taken {
        return Err("A search engine with that name already exists");
    }
    let url = search_url(typed_url)?;
    Ok((name.to_owned(), url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engines() -> Vec<SearchEngine> {
        vec![
            SearchEngine {
                name: "Google".into(),
                url: None,
            },
            SearchEngine {
                name: "Kagi".into(),
                url: Some("https://kagi.com/search?q=%s".into()),
            },
        ]
    }

    #[test]
    fn accepts_valid_search_urls_and_normalizes_placeholder() {
        assert_eq!(
            search_url("https://kagi.com/search?q=%s"),
            Ok("https://kagi.com/search?q=%s".into())
        );
        assert_eq!(
            search_url("kagi.com/search?q={searchTerms}"),
            Ok("https://kagi.com/search?q=%s".into())
        );
        assert_eq!(
            search_url("localhost:8080/search?q=%s"),
            Ok("http://localhost:8080/search?q=%s".into())
        );
    }

    #[test]
    fn rejects_invalid_or_placeholderless_search_urls() {
        assert_eq!(
            search_url("https://kagi.com/search?q="),
            Err("Include %s where the search words go")
        );
        assert_eq!(
            search_url("https://%s.example.com/"),
            Err("This is not the address of a website")
        );
        assert_eq!(
            search_url("javascript:alert(%s)"),
            Err("This is not the address of a website")
        );
    }

    #[test]
    fn validates_name_uniqueness_for_add_and_edit() {
        let existing = engines();
        assert_eq!(
            validate_engine(None, "  ", "https://a.b/?q=%s", &existing),
            Err("Enter a name")
        );
        assert_eq!(
            validate_engine(None, "google", "https://a.b/?q=%s", &existing),
            Err("A search engine with that name already exists")
        );
        assert_eq!(
            validate_engine(Some("Kagi"), "kagi", "https://kagi.com/?q=%s", &existing),
            Ok(("kagi".into(), "https://kagi.com/?q=%s".into()))
        );
        assert_eq!(
            validate_engine(Some("Kagi"), "Google", "https://kagi.com/?q=%s", &existing),
            Err("A search engine with that name already exists")
        );
    }
}
