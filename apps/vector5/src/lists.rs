//! The screens of what Firefox keeps: the bookmarks, the history, the
//! downloads. Firefox says what is in one, and what a tap on a row does; the
//! bar over it looks something up in it.

use std::time::Duration;

use denial_look::mobile::{GESTURE_INSET, ISLAND_GAP, TOUCH};
use denial_look::{Look, PRESSED_FILL};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::{
    Icon, Item, Segment, chip, color, icon, island, island_list, list_state, say, solid,
};
use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, Hsla, ListState, MouseButton, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};

use crate::alive::Progress;
use crate::browser::{Browser, View};
use crate::engine::{Entry, List};
use crate::smooth::smooth;
use crate::tabs::Tab;

const PAD: f32 = 16.0;
const ICON: f32 = 22.0;
/// Between a row's icon and its text.
const GAP: f32 = 14.0;
/// Wait briefly before querying Firefox while typing a list filter.
const FILTER_WAIT: Duration = Duration::from_millis(100);

/// The list on screen.
pub struct Listed {
    /// The tab it is in.
    tab: i64,
    pub list: List,
    pub search: Entity<TextInput>,
    /// None until Firefox has said what is in it.
    rows: Option<Vec<(Entry, Segment)>>,
    /// What is looked up in it.
    text: String,
    state: ListState,
    filter: Task<()>,
    _search: Subscription,
}

impl Listed {
    /// Whether it is in one of `tabs`.
    pub(crate) fn is_of(&self, tabs: &[Tab]) -> bool {
        tabs.iter().any(|tab| tab.id == self.tab)
    }
}

impl List {
    /// What the bar says until something is looked up.
    fn hint(self) -> &'static str {
        match self {
            List::Bookmarks => "Search bookmarks",
            List::History => "Search history",
            List::Downloads => "Search downloads",
            List::Passwords => "Search passwords",
            List::Extensions => "Search extensions",
        }
    }

    pub(crate) fn nothing(self) -> &'static str {
        match self {
            List::Bookmarks => "Pages you bookmark show here",
            List::History => "Pages you visit show here",
            List::Downloads => "Files you download show here",
            List::Passwords => "Passwords you save show here",
            List::Extensions => "Extensions you add show here",
        }
    }
}

impl Entry {
    /// What is at its start.
    pub(crate) fn face(&self, side: f32, tint: Hsla) -> Option<AnyElement> {
        if let Some(own) = &self.picture {
            let own = smooth(own, side, px(side / 5.0));
            return Some(own.into_any_element());
        }
        Some(icon(self.icon?, px(side), tint).into_any_element())
    }
}

impl Browser {
    /// Shows a list, which a computer has in the current tab. One that was left
    /// there is as it was.
    pub(crate) fn show_list(&mut self, list: List, window: &mut Window, cx: &mut Context<Self>) {
        self.put_list_by();
        let id = self.current;
        let left = |listed: &Listed| listed.tab == id && listed.list == list;
        let listed = match self.lists.iter().position(left) {
            Some(at) => self.lists.remove(at),
            None => self.new_list(list, cx),
        };
        let text = listed.text.clone();
        self.listed = Some(listed);
        window.focus(&self.focus_handle, cx);
        self.go(View::List, cx);
        if let Some(engine) = &self.engine {
            engine.list(Some(list), &text);
        }
    }

    /// Keeps the list on screen for its tab, which is left.
    pub(crate) fn put_list_by(&mut self) {
        if let Some(listed) = self.listed.take()
            && self.has_screen_tabs()
            && listed.is_of(&self.tabs)
        {
            self.lists.push(listed);
        }
    }

    fn new_list(&self, list: List, cx: &mut Context<Self>) -> Listed {
        let search = cx.new(|cx| TextInput::new(say(list.hint()), &self.look, 1, cx));
        let observed = cx.observe(&search, |this, search, cx| {
            let text = search.read(cx).text().to_owned();
            let Some(listed) = &mut this.listed else {
                return;
            };
            if listed.text == text {
                return;
            }
            listed.text = text.clone();
            listed.state.reset(listed.state.item_count());
            let target = listed.list;
            if text.is_empty() {
                listed.filter = Task::ready(());
                if let Some(engine) = &this.engine {
                    engine.list(Some(target), "");
                }
            } else {
                listed.filter = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FILTER_WAIT).await;
                    let _ = this.update(cx, |view, _| {
                        if let (Some(engine), Some(listed)) = (&view.engine, &view.listed)
                            && listed.list == target
                            && listed.text == text
                        {
                            engine.list(Some(target), &text);
                        }
                    });
                });
            }
        });
        Listed {
            tab: self.current,
            list,
            search,
            rows: None,
            text: String::new(),
            state: list_state(0),
            filter: Task::ready(()),
            _search: observed,
        }
    }

    pub(crate) fn take_list(&mut self, list: List, rows: Vec<Entry>) {
        let Some(listed) = self.listed.as_mut().filter(|listed| listed.list == list) else {
            return;
        };
        // The rows between two headings are an island.
        let heading = |at: usize| rows.get(at).is_none_or(|row| row.heading);
        let segments: Vec<_> = (0..rows.len())
            .map(|at| Segment {
                first: at == 0 || heading(at - 1),
                last: heading(at + 1),
            })
            .collect();
        // What stays keeps its place in the scroll.
        let (had, count) = (listed.state.item_count(), rows.len());
        if count < had {
            listed.state.splice(count..had, 0);
        } else if count > had {
            listed.state.splice(had..had, count - had);
        }
        listed.rows = Some(rows.into_iter().zip(segments).collect());
    }

    pub(crate) fn list_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(listed) = &self.listed else {
            return div().into_any_element();
        };
        let Some(rows) = &listed.rows else {
            return div().into_any_element();
        };
        if rows.is_empty() {
            let text = if listed.text.trim().is_empty() {
                listed.list.nothing()
            } else {
                "Nothing found"
            };
            let said = div()
                .pt(px(self.screen_top()))
                .px(px(denial_look::mobile::CONTENT_EDGE))
                .child(
                    island(&self.look)
                        .p(px(PAD))
                        .text_color(solid(self.look.palette.secondary))
                        .child(say(text)),
                );
            return self.column(said).into_any_element();
        }
        let bottom = GESTURE_INSET + ISLAND_GAP + self.keyboard_over_page();
        let list = island_list(
            &listed.state,
            &self.look,
            self.screen_top(),
            bottom,
            cx,
            |this, at, _, cx| {
                let rows = this.listed.as_ref().and_then(|listed| listed.rows.as_ref());
                match rows.and_then(|rows| rows.get(at)) {
                    Some((row, segment)) => this.entry(row, *segment, cx),
                    None => Item::None,
                }
            },
        );
        self.column(list).into_any_element()
    }

    fn entry(&self, row: &Entry, segment: Segment, cx: &mut Context<Self>) -> Item {
        if row.heading {
            return Item::apart(
                div()
                    .flex()
                    .child(chip(&self.look).child(say(row.title.clone()))),
            );
        }
        let secondary = solid(self.look.palette.secondary);
        let radius = px(self.look.group_radius());
        let pressed = color(self.look.palette.foreground, PRESSED_FILL);
        let id = row.id;
        let has_more = row.end == Some(Icon::More);
        let tap = move |this: &mut Self, end: bool, pos: gpui::Point<gpui::Pixels>| {
            this.own_at = Some(pos);
            if let Some(engine) = &this.engine {
                engine.row(id, end);
            }
        };
        let element = div()
            .id(("row", id as usize))
            .w_full()
            .min_h(px(TOUCH + 12.0))
            .flex()
            .items_center()
            .gap(px(GAP))
            .pl(px(PAD))
            .pr(px(4.))
            .py(px(8.))
            .when(segment.first, |row| row.rounded_t(radius))
            .when(segment.last, |row| row.rounded_b(radius))
            .cursor_pointer()
            .map(|row| self.hovers(row))
            .active(move |style| style.bg(pressed))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, _| {
                tap(this, false, event.position())
            }))
            .when(has_more, |row| {
                row.on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if let ClickEvent::Mouse(mouse) = event
                            && mouse.up.button == MouseButton::Right
                        {
                            cx.stop_propagation();
                            tap(this, true, mouse.up.position);
                        }
                    }))
            })
            .children(row.face(ICON, secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().truncate().child(row.title.clone()))
                    .children((!row.detail.is_empty()).then(|| detail(&self.look, &row.detail)))
                    .children(row.progress.map(|at| Progress::new(self.look.clone(), at))),
            )
            .children(row.end.map(|glyph| {
                self.press(("end", id as usize), cx, move |this, window, _| {
                    tap(this, true, window.mouse_position())
                })
                .child(icon(glyph, px(20.), secondary))
            }));
        Item::row(segment, Some(PAD + ICON + GAP), element)
    }
}

/// What a row says under its title.
pub(crate) fn detail(look: &Look, text: &SharedString) -> Div {
    div()
        .truncate()
        .text_size(px(12.))
        .text_color(solid(look.palette.secondary))
        .child(say(text.clone()))
}
