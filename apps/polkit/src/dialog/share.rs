//! The screen-share picker: which screen or window an app records.
//!
//! xdg-desktop-portal-wlr starts it as its chooser, in its `dmenu` way: one
//! line per source on stdin, `Monitor: NAME DESCRIPTION` or `Window: TITLE
//! (IDENTIFIER)`, and the line picked back on stdout. Leaving without
//! writing one declines. The portal waits for this process to end, so it
//! ends with the answer.

use std::io::{Read, Write};

use denial_look_gpui::input::{Submitted, TextInput, press_anywhere};
use denial_look_gpui::{Icon, color, icon, say, solid};
use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    KeyBinding, ScrollStrategy, Stateful, UniformListScrollHandle, Window, actions, div,
    prelude::*, px, uniform_list,
};

use super::{Cancel, Confirm, DESKTOP_SIZE, Frame};

actions!(screen_share, [Previous, Next]);

const ROW: f32 = 52.0;
/// Rows shown before the list scrolls.
const ROWS_SHOWN: usize = 6;
const FIELD_HEIGHT: f32 = 44.0;
/// The longest list read from the portal.
const LONGEST: u64 = 1 << 20;

pub fn run() {
    let mut text = Vec::new();
    if let Err(error) = std::io::stdin().take(LONGEST).read_to_end(&mut text) {
        eprintln!("denial-polkit-agent: could not read what can be shared: {error}");
        std::process::exit(1);
    }
    let sources = sources(&String::from_utf8_lossy(&text));
    super::start(
        "dev.denial.ScreenShare",
        "Share your screen",
        DESKTOP_SIZE.0,
        |frame, options, cx| {
            cx.bind_keys([
                KeyBinding::new("up", Previous, Some("Dialog")),
                KeyBinding::new("down", Next, Some("Dialog")),
            ]);
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.open_window(options, |window, cx| {
                    cx.new(|cx| Share::new(frame, sources, window, cx))
                })
                .await
                .expect("the picker's window");
            })
            .detach();
        },
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Screen,
    Window,
}

#[derive(Debug, PartialEq, Eq)]
struct Source {
    /// The portal's line, which goes back as it came.
    line: String,
    kind: Kind,
    name: String,
    /// What tells it apart beside the name: a screen's connector.
    detail: String,
}

/// The portal's lines, screens first as it writes them. What is neither a
/// screen nor a window is the rest of a title that has a line break; the
/// portal reads one line back and could never match that window, so its
/// first line, which lacks the identifier, goes too.
fn sources(text: &str) -> Vec<Source> {
    text.lines().filter_map(source).collect()
}

fn source(line: &str) -> Option<Source> {
    if let Some(screen) = line.strip_prefix("Monitor: ") {
        let (connector, description) = screen.split_once(' ').unwrap_or((screen, ""));
        let name = screen_name(connector, description);
        return Some(Source {
            line: line.to_owned(),
            kind: Kind::Screen,
            detail: match &name {
                Some(_) => connector.to_owned(),
                None => String::new(),
            },
            name: name.unwrap_or_else(|| connector.to_owned()),
        });
    }
    let window = line.strip_prefix("Window: ")?;
    let (title, _) = window.strip_suffix(')')?.rsplit_once(" (")?;
    Some(Source {
        line: line.to_owned(),
        kind: Kind::Window,
        name: title.trim().to_owned(),
        detail: String::new(),
    })
}

/// A screen's maker and model from its description, which Denial writes as
/// `MAKE - MODEL - CONNECTOR`; none when it knows neither.
fn screen_name(connector: &str, description: &str) -> Option<String> {
    let description = description.trim();
    let named = description
        .strip_suffix(connector)
        .and_then(|rest| rest.trim_end().strip_suffix('-'))
        .unwrap_or(description);
    let words: Vec<&str> = named
        .split(" - ")
        .map(str::trim)
        .filter(|word| !["", "(null)", "Unknown", connector].contains(word))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

struct Share {
    frame: Frame,
    focus: FocusHandle,
    field: Entity<TextInput>,
    sources: Vec<Source>,
    /// The sources the search leaves, by their place in `sources`.
    shown: Vec<usize>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl Share {
    fn new(
        frame: Frame,
        mut sources: Vec<Source>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        for source in &mut sources {
            if source.name.is_empty() {
                source.name = say("Untitled window").to_string();
            }
        }
        let field = cx.new(|cx| {
            let mut field = TextInput::new(say("Search"), &frame.look, 1, cx);
            field.set_text_size(15.0, cx);
            field
        });
        cx.observe(&field, |this, _, cx| this.search(cx)).detach();
        // Enter in the search field picks the only source left.
        cx.subscribe(&field, |this, _, _: &Submitted, cx| {
            if let [only] = this.shown[..] {
                this.select(only, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            frame,
            focus,
            field,
            shown: (0..sources.len()).collect(),
            sources,
            selected: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text().trim().to_lowercase();
        let shown: Vec<usize> = (0..self.sources.len())
            .filter(|&index| {
                let source = &self.sources[index];
                source.name.to_lowercase().contains(&query)
                    || source.detail.to_lowercase().contains(&query)
            })
            .collect();
        if shown != self.shown {
            // What is shared is always in sight.
            self.selected = self.selected.filter(|index| shown.contains(index));
            self.shown = shown;
            cx.notify();
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.selected != Some(index) {
            self.selected = Some(index);
            cx.notify();
        }
    }

    /// Picks the source below the picked one, or above it; the first or the
    /// last when none is.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.shown.len().checked_sub(1) else {
            return;
        };
        let place = self
            .selected
            .and_then(|index| self.shown.iter().position(|&shown| shown == index));
        let place = match (place, down) {
            (Some(place), true) => (place + 1).min(last),
            (Some(place), false) => place.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.scroll.scroll_to_item(place, ScrollStrategy::Nearest);
        self.select(self.shown[place], cx);
    }

    fn share(&self) {
        let Some(source) = self.selected.and_then(|index| self.sources.get(index)) else {
            return;
        };
        let mut portal = std::io::stdout().lock();
        let written = writeln!(portal, "{}", source.line).and_then(|()| portal.flush());
        if let Err(error) = written {
            eprintln!("denial-polkit-agent: could not answer the portal: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }

    fn row(&self, place: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let look = &self.frame.look;
        let foreground = look.palette.foreground;
        let index = *self.shown.get(place)?;
        let source = self.sources.get(index)?;
        let selected = self.selected == Some(index);
        let text = if selected {
            look.accent_text
        } else {
            foreground
        };
        let glyph = match source.kind {
            Kind::Screen => Icon::Display,
            Kind::Window => Icon::Apps,
        };
        Some(
            div()
                .id(("source", place))
                .h(px(ROW))
                .w_full()
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(12.))
                .cursor_pointer()
                .when(selected, |row| row.bg(color(look.accent, 0.18)))
                .hover(move |style| style.bg(color(foreground, Frame::HOVERED)))
                .active(move |style| style.bg(color(foreground, Frame::PRESSED)))
                .child(icon(
                    glyph,
                    px(20.),
                    solid(if selected {
                        look.accent_text
                    } else {
                        look.palette.secondary
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(text))
                        .child(source.name.clone()),
                )
                .when(!source.detail.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(solid(look.palette.secondary))
                            .child(source.detail.clone()),
                    )
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.select(index, cx);
                    // A second tap on the picked source shares it.
                    if event.click_count() > 1 {
                        this.share();
                    }
                })),
        )
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        // The search does not change the card's height.
        let rows = self.sources.len().min(ROWS_SHOWN) as f32;
        self.frame
            .toolbar(div())
            .w_full()
            .h(px(ROW * rows))
            .overflow_hidden()
            .child(
                uniform_list(
                    "sources",
                    self.shown.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|place| this.row(place, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
    }
}

impl Render for Share {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.frame.look;
        let note = if self.sources.is_empty() {
            say("There is nothing to share.")
        } else {
            say("Choose what the app will see.")
        };
        let mut content = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(say("Share your screen")),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(solid(look.palette.secondary))
                        .child(note),
                ),
        );
        if self.sources.len() > ROWS_SHOWN {
            content = content.child(
                self.frame
                    .toolbar(press_anywhere(div(), &self.field))
                    .w_full()
                    .h(px(FIELD_HEIGHT))
                    .flex()
                    .items_center()
                    .px(px(16.))
                    .child(div().flex_1().min_w_0().child(self.field.clone())),
            );
        }
        let mut buttons = vec![
            self.frame
                .button("cancel", say("Cancel"), false, true)
                .on_click(|_, _, cx| cx.quit()),
        ];
        if !self.sources.is_empty() {
            content = content.child(self.list(cx));
            buttons.push(
                self.frame
                    .button("share", say("Share"), true, self.selected.is_some())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| this.share())),
            );
        }
        content = content.child(self.frame.buttons(buttons));
        self.frame
            .canvas(0.0, content, window)
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(|_: &Cancel, _, cx| cx.quit())
            .on_action(cx.listener(|this, _: &Confirm, _, _| this.share()))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(true, cx)))
    }
}

impl Focusable for Share {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portals_lines_become_screens_and_windows() {
        let text = "Monitor: DP-4 AOC - Q27G3XMN - DP-4\n\
                    Window: notes (draft) - Editor (a1b2c3)\n\
                    Window:  (d4e5f6)\n";
        let sources = sources(text);
        let seen: Vec<_> = sources
            .iter()
            .map(|source| (source.kind, source.name.as_str(), source.detail.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (Kind::Screen, "AOC Q27G3XMN", "DP-4"),
                (Kind::Window, "notes (draft) - Editor", ""),
                (Kind::Window, "", ""),
            ]
        );
        // Each goes back exactly as it came.
        let lines: Vec<_> = sources.iter().map(|source| source.line.as_str()).collect();
        assert_eq!(lines, text.lines().collect::<Vec<_>>());
    }

    #[test]
    fn a_screen_without_a_model_goes_by_its_connector() {
        for line in [
            "Monitor: DSI-1",
            "Monitor: DSI-1 (null)",
            "Monitor: DSI-1 Unknown - DSI-1 - DSI-1",
        ] {
            let source = source(line).unwrap();
            assert_eq!(
                (source.name.as_str(), source.detail.as_str()),
                ("DSI-1", "")
            );
        }
        let source = source("Monitor: HDMI-A-1 Goldstar Company Ltd LG TV (HDMI-A-1)").unwrap();
        assert_eq!(source.name, "Goldstar Company Ltd LG TV (HDMI-A-1)");
    }

    #[test]
    fn a_title_with_a_line_break_is_left_out() {
        assert_eq!(sources("Window: one\ntwo (a1b2c3)\n"), []);
    }
}
