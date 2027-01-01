//! The screen-share picker: which screens or windows an app records.
//!
//! denial-portal starts it with one line per source on stdin, `Monitor: NAME
//! DESCRIPTION` or `Window: TITLE (IDENTIFIER)`, as xdg-desktop-portal-wlr
//! gives them, and reads the picked ones back on stdout, as they came.
//! Leaving without writing one declines. The portal waits for this process
//! to end, so it ends with the answer.
//!
//! `Option:` lines before the sources say what else the app asks for:
//! `multiple`, to record several, and `remember` or `remember-while-running`,
//! to record the same again without a question. The user allows that with a
//! switch, off until they turn it on, and `Option: remember` goes back.

use std::collections::BTreeSet;
use std::io::{Read, Write};

use denial_look_gpui::input::{Submitted, TextInput, press_anywhere};
use denial_look_gpui::{Icon, color, icon, say, solid};
use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    KeyBinding, KeyDownEvent, ScrollStrategy, Stateful, UniformListScrollHandle, Window, actions,
    div, prelude::*, px, uniform_list,
};

use super::choice::Choice;
use super::{Cancel, Confirm, DESKTOP_SIZE, Frame};

actions!(screen_share, [Previous, Next]);

const ROW: f32 = 52.0;
/// Rows shown before the list scrolls.
const ROWS_SHOWN: usize = 6;
const FIELD_HEIGHT: f32 = 44.0;
/// The longest list read from the portal.
const LONGEST: u64 = 1 << 20;
const REMEMBER: &str = "Option: remember";

pub fn run() {
    let mut text = Vec::new();
    if let Err(error) = std::io::stdin().take(LONGEST).read_to_end(&mut text) {
        eprintln!("denial-polkit-agent: could not read what can be shared: {error}");
        std::process::exit(1);
    }
    let text = String::from_utf8_lossy(&text);
    let (request, sources) = (Request::read(&text), sources(&text));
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
                    cx.new(|cx| Share::new(frame, request, sources, window, cx))
                })
                .await
                .expect("the picker's window");
            })
            .detach();
        },
    );
}

/// What the app asks for beside a source.
#[derive(Debug, Default, PartialEq, Eq)]
struct Request {
    multiple: bool,
    /// What the switch says that lets it record the same again.
    remember: Option<&'static str>,
}

impl Request {
    /// Only what stands before the sources: a window's title is the app's own
    /// text and may have lines of any kind.
    fn read(text: &str) -> Self {
        let mut request = Self::default();
        for option in text.lines().map_while(|line| line.strip_prefix("Option: ")) {
            match option {
                "multiple" => request.multiple = true,
                "remember" => request.remember = Some("Share this again without asking"),
                "remember-while-running" => {
                    request.remember = Some("Share this again without asking while the app runs");
                }
                _ => {}
            }
        }
        request
    }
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

/// The picked sources, by their place in `sources`.
#[derive(Default)]
struct Picks {
    multiple: bool,
    picked: BTreeSet<usize>,
    /// The source the arrow keys are on.
    at: Option<usize>,
}

impl Picks {
    /// Picks `index` instead of what was, or where the app takes several,
    /// adds it or takes it away again.
    fn pick(&mut self, index: usize) {
        self.at = Some(index);
        if !self.multiple {
            self.picked = BTreeSet::from([index]);
        } else if !self.picked.remove(&index) {
            self.picked.insert(index);
        }
    }

    /// Goes to the source below in `shown`, or above; to the first or the
    /// last from none. Its place, if there is any.
    fn step(&mut self, shown: &[usize], down: bool) -> Option<usize> {
        let last = shown.len().checked_sub(1)?;
        let place = self
            .at
            .and_then(|at| shown.iter().position(|&index| index == at));
        let place = match (place, down) {
            (Some(place), true) => (place + 1).min(last),
            (Some(place), false) => place.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        if self.multiple {
            self.at = Some(shown[place]);
        } else {
            self.pick(shown[place]);
        }
        Some(place)
    }

    /// What a search leaves of `count` sources. What is shared is always in
    /// sight: several stay in the list beside what `matches`, while one that
    /// does not match is no longer picked.
    fn search(&mut self, count: usize, matches: impl Fn(usize) -> bool) -> Vec<usize> {
        if !self.multiple {
            self.picked.retain(|&index| matches(index));
        }
        let shown: Vec<usize> = (0..count)
            .filter(|&index| matches(index) || self.picked.contains(&index))
            .collect();
        self.at = self.at.filter(|at| shown.contains(at));
        shown
    }

    /// The lines that go back; none without a source.
    fn answer(&self, sources: &[Source], remember: bool) -> Option<String> {
        let mut lines: Vec<&str> = self
            .picked
            .iter()
            .filter_map(|&index| Some(sources.get(index)?.line.as_str()))
            .collect();
        if lines.is_empty() {
            return None;
        }
        if remember {
            lines.push(REMEMBER);
        }
        Some(lines.join("\n") + "\n")
    }
}

struct Share {
    frame: Frame,
    focus: FocusHandle,
    field: Entity<TextInput>,
    sources: Vec<Source>,
    /// The sources the search leaves, by their place in `sources`.
    shown: Vec<usize>,
    picks: Picks,
    /// The switch that lets the app record the same again.
    remember: Option<Choice>,
    scroll: UniformListScrollHandle,
}

impl Share {
    fn new(
        frame: Frame,
        request: Request,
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
            let mut left = this
                .shown
                .iter()
                .filter(|index| !this.picks.picked.contains(index));
            if let (Some(&only), None) = (left.next(), left.next()) {
                this.pick(only, cx);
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
            picks: Picks {
                multiple: request.multiple,
                ..Picks::default()
            },
            remember: request.remember.map(|label| Choice {
                id: "remember".to_owned(),
                label: say(label).to_string(),
                options: Vec::new(),
                value: "false".to_owned(),
            }),
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text().trim().to_lowercase();
        let shown = self.picks.search(self.sources.len(), |index| {
            let source = &self.sources[index];
            source.name.to_lowercase().contains(&query)
                || source.detail.to_lowercase().contains(&query)
        });
        if shown != self.shown {
            self.shown = shown;
            cx.notify();
        }
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.picks.pick(index);
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(place) = self.picks.step(&self.shown, down) {
            self.scroll.scroll_to_item(place, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn remember(&mut self, _: usize, value: String, cx: &mut Context<Self>) {
        if let Some(switch) = &mut self.remember {
            switch.value = value;
            cx.notify();
        }
    }

    fn share(&self) {
        let remember = self
            .remember
            .as_ref()
            .is_some_and(|switch| switch.value == "true");
        let Some(answer) = self.picks.answer(&self.sources, remember) else {
            return;
        };
        let mut portal = std::io::stdout().lock();
        let written = portal
            .write_all(answer.as_bytes())
            .and_then(|()| portal.flush());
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
        let selected = self.picks.picked.contains(&index);
        let multiple = self.picks.multiple;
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
                .when(
                    multiple && !selected && self.picks.at == Some(index),
                    |row| row.bg(color(foreground, Frame::HOVERED)),
                )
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
                .when(multiple, |row| row.child(self.mark(selected)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.pick(index, cx);
                    // A second tap on the picked source shares it. Of several,
                    // it takes the source away again.
                    if event.click_count() > 1 && !this.picks.multiple {
                        this.share();
                    }
                })),
        )
    }

    /// Whether a source is among those picked: a ring, checked when it is.
    fn mark(&self, picked: bool) -> Div {
        const SIZE: f32 = 20.0;
        let look = &self.frame.look;
        let mark = div().flex_none().size(px(SIZE));
        if picked {
            return mark.child(icon(Icon::Delivered, px(SIZE), solid(look.accent)));
        }
        mark.flex().items_center().justify_center().child(
            div()
                .size(px(SIZE * 5. / 6.))
                .rounded_full()
                .border(px(1.5))
                .border_color(solid(look.palette.secondary)),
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
        } else if self.picks.multiple {
            say("Choose what the app will see. You can pick several.")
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
            if let Some(switch) = &self.remember {
                content = content.child(self.frame.choice(0, switch, cx, Self::remember));
            }
            let picked = !self.picks.picked.is_empty();
            buttons.push(
                self.frame
                    .button("share", say("Share"), true, picked)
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
            // Of several, the arrow keys only go to a source. In the search
            // field a space is a letter.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "space"
                    && this.focus.is_focused(window)
                    && let Some(at) = this.picks.at.filter(|_| this.picks.multiple)
                {
                    this.pick(at, cx);
                }
            }))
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
    fn the_app_may_ask_for_several_and_to_come_back() {
        let plain = Request::default();
        assert_eq!(Request::read("Monitor: DP-1\n"), plain);
        let asked =
            Request::read("Option: multiple\nOption: new\nOption: remember\nMonitor: DP-1\n");
        assert!(asked.multiple && asked.remember.is_some());
        let running = Request::read("Option: remember-while-running\n");
        assert!(!running.multiple && running.remember.is_some());
        assert_ne!(running.remember, asked.remember);
        // A window's title says nothing for the app.
        let title = "Window: one\nOption: multiple\nOption: remember (a1b2c3)\n";
        assert_eq!(Request::read(title), plain);
        assert_eq!(sources("Option: multiple\nOption: remember\n"), []);
    }

    const LIST: &str = "Monitor: DP-1\nMonitor: DP-2\nWindow: notes (a1b2c3)\n";

    #[test]
    fn one_source_replaces_another() {
        let sources = sources(LIST);
        let mut picks = Picks::default();
        assert_eq!(picks.answer(&sources, true), None);
        picks.pick(1);
        picks.pick(0);
        assert_eq!(
            picks.answer(&sources, false).as_deref(),
            Some("Monitor: DP-1\n")
        );
        // The arrow keys pick as they go, and a search lets go of it.
        assert_eq!(picks.step(&[0, 1, 2], true), Some(1));
        assert_eq!(
            picks.answer(&sources, true).as_deref(),
            Some("Monitor: DP-2\nOption: remember\n")
        );
        assert_eq!(picks.search(3, |index| index == 2), [2]);
        assert_eq!(picks.answer(&sources, true), None);
    }

    #[test]
    fn several_sources_are_picked_one_by_one() {
        let sources = sources(LIST);
        let mut picks = Picks {
            multiple: true,
            ..Picks::default()
        };
        // The arrow keys only go there.
        assert_eq!(picks.step(&[0, 1, 2], false), Some(2));
        assert_eq!(picks.answer(&sources, false), None);
        picks.pick(2);
        picks.pick(0);
        picks.pick(1);
        picks.pick(1);
        // A search for another keeps the ones picked in sight.
        assert_eq!(picks.search(3, |index| index == 1), [0, 1, 2]);
        assert_eq!(
            picks.answer(&sources, true).as_deref(),
            Some("Monitor: DP-1\nWindow: notes (a1b2c3)\nOption: remember\n")
        );
    }

    #[test]
    fn a_title_with_a_line_break_is_left_out() {
        assert_eq!(sources("Window: one\ntwo (a1b2c3)\n"), []);
    }
}
