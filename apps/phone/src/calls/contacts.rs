//! Contacts: the favourites island, then one island per initial letter with
//! the letter inside it; the search bar at the top of Recents and Contacts;
//! and the detail of a contact, or of a number no one has.

use denial_look::words::{fill, tr};
use std::ops::Range;
use std::time::Instant;

use denial_contacts::sim::is_sim_uid;
use denial_contacts::{dialable, same_number};
use denial_look::mobile::{AVATAR, CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::{INSET, floating};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{
    Icon, chip, color, control_fill, control_radius, glass_group, icon, island, shadow, solid,
};
use gpui::{
    AnyElement, Context, Div, Focusable, FontWeight, SharedString, Stateful, StyledText, Window,
    div, list, prelude::*, px, relative,
};

use super::parts::{Face, Fill, ICON, Pieces, ROW_AVATAR, ROW_PAD, Segment, direction_icon, place};
use super::{Calls, Confirm, Entry, Found, Held, Layer, Overlay, Screen, Who};
use crate::data::{self, Call, Direction};

/// A favourite's avatar.
const FAVOURITE_AVATAR: f32 = 54.0;
/// The avatar over a name island.
pub(super) const LARGE_AVATAR: f32 = 88.0;

impl Calls {
    /// What the contacts list holds: the favourites, when there are any,
    /// then everyone by name.
    pub(super) fn contact_entries(&self) -> Vec<Entry> {
        let count = self.people.all().len();
        let favourites = (0..count).any(|index| self.favourite(index));
        favourites
            .then_some(Entry::Favourites)
            .into_iter()
            .chain((0..count).map(Entry::Contact))
            .collect()
    }

    fn favourite(&self, index: usize) -> bool {
        self.favourites.contains(self.people.key(index))
    }

    /// The contacts, with a state in their place when there are none.
    pub(super) fn contacts_list(
        &self,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.entries.is_empty() {
            let mut actions = div().flex().flex_wrap().gap(px(INSET)).child(self.button(
                "empty-new-contact",
                Face::Both(Icon::Plus, tr("New contact")),
                Fill::Accent,
                layer.live(),
                cx,
                |this, window, cx| this.new_contact(None, window, cx),
            ));
            if !self.samples_shown.on() {
                actions = actions.child(self.button(
                    "show-samples",
                    Face::Both(Icon::Person, tr("Show sample contacts")),
                    Fill::Control,
                    layer.live(),
                    cx,
                    |this, _, cx| this.show_samples(true, cx),
                ));
            }
            let island = self.state_island(
                Icon::Person,
                tr("No contacts"),
                tr("Add people you call or message."),
                Some(actions.into_any_element()),
            );
            return div()
                .px(px(CONTENT_EDGE))
                .pt(px(self.screen_top()))
                .child(place(island, self.item_motion(layer, 0, false, now)))
                .into_any_element();
        }
        let first = self.contacts.logical_scroll_top().item_ix;
        let bottom = self.bottom_padding(&Screen::Contacts, now);
        list(
            self.contacts.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let entries = &this.entries;
                let count = entries.len();
                let Some(&entry) = entries.get(ix) else {
                    return div().into_any_element();
                };
                let motion =
                    |lifted| this.item_motion(layer, ix.saturating_sub(first), lifted, now);
                let (item, motion) = match entry {
                    Entry::Favourites => (this.favourites_island(layer, cx), motion(false)),
                    Entry::Contact(index) => {
                        let letter = |ix: usize| match entries[ix] {
                            Entry::Favourites => String::new(),
                            Entry::Contact(index) => data::letter(&this.people.all()[index].name),
                        };
                        let segment = Segment::of(ix, count, letter);
                        let label = segment.first.then(|| letter(ix));
                        let held = Held::Contact(this.people.key(index).to_owned());
                        let lift = this.lift(&held, now);
                        let row = this.contact_row(index, segment, label, layer, lift, now, cx);
                        (row, motion(lift.is_some()))
                    }
                };
                place(
                    div()
                        .px(px(CONTENT_EDGE))
                        .when(ix == 0, |item| item.pt(px(this.first_item_top())))
                        .when(ix + 1 == count, |item| item.pb(px(bottom)))
                        .child(item),
                    motion,
                )
                .into_any_element()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// The favourites, four to a line, in one island.
    fn favourites_island(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let mut tiles = div().flex().flex_wrap().px(px(6.)).pb(px(8.));
        for index in (0..self.people.all().len()).filter(|&index| self.favourite(index)) {
            let contact = &self.people.all()[index];
            let first_name = contact.name.split_whitespace().next().unwrap_or_default();
            let mut tile = div()
                .id(("favourite", index))
                .w(relative(0.25))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .py(px(8.))
                .rounded(control_radius(&self.look))
                .child(self.avatar(Some(index), "", FAVOURITE_AVATAR))
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(13.))
                        .child(first_name.to_owned()),
                );
            if layer.live() {
                let who = Who::Contact(self.people.key(index).to_owned());
                tile = self.press(tile, Fill::Clear).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        if this.overlay.is_some() {
                            return this.dismiss(cx);
                        }
                        this.open(Screen::Person(who.clone()), window, cx)
                    },
                ));
            }
            tiles = tiles.child(tile);
        }
        self.segment(
            Segment::ALONE,
            Some(tr("Favourites").into()),
            None,
            None,
            tiles,
        )
    }

    /// Contact `index` as a row of its letter's island. Tapped, it opens the
    /// contact; held, it lifts and its actions show under it.
    #[allow(clippy::too_many_arguments)]
    fn contact_row(
        &self,
        index: usize,
        segment: Segment,
        label: Option<String>,
        layer: Layer,
        lift: Option<f32>,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let contact = &self.people.all()[index];
        let key = self.people.key(index).to_owned();
        let mut row = self
            .segment_row(("contact", index), segment)
            .py(px(8.))
            .child(self.avatar(Some(index), "", ROW_AVATAR))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(contact.name.clone()),
            )
            .when(contact.sim.is_some(), |row| {
                let ink = solid(self.look.palette.secondary);
                row.child(icon(Icon::Sim, px(18.), ink))
            });
        if layer.live() {
            let who = Who::Contact(key.clone());
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if this.overlay.is_some() {
                    return this.dismiss(cx);
                }
                this.open(Screen::Person(who.clone()), window, cx);
            }));
            row = self.holdable(row, Held::Contact(key), cx);
        }
        div()
            .child(self.segment(segment, label, None, lift, row))
            .children(lift.map(|_| self.contact_actions(index, now, cx)))
    }

    /// The actions under a held contact: Call and Message on their first
    /// number, Favourite, and Edit and Delete for saved contacts.
    fn contact_actions(&self, index: usize, now: Instant, cx: &mut Context<Self>) -> Div {
        let contact = &self.people.all()[index];
        let key = self.people.key(index).to_owned();
        let name = contact.name.clone();
        let (saved, on_sim) = (contact.is_saved(), contact.sim.is_some());
        let favourite = self.favourite(index);
        let mut buttons = Vec::new();
        if let Some(phone) = contact.phones.first() {
            let (dial, write) = (phone.number.clone(), phone.number.clone());
            buttons.push(self.button(
                "call",
                Face::Both(Icon::Phone, tr("Call")),
                Fill::Clear,
                true,
                cx,
                move |this, window, cx| this.dial(dial.clone(), window, cx),
            ));
            buttons.push(self.button(
                "message",
                Face::Both(Icon::Message, tr("Message")),
                Fill::Clear,
                true,
                cx,
                move |this, window, cx| this.message(&write, window, cx),
            ));
        }
        let fav_key = key.clone();
        buttons.push(self.button(
            "favourite",
            if favourite {
                Face::Both(Icon::Starred, tr("Unfavourite"))
            } else {
                Face::Both(Icon::Star, tr("Favourite"))
            },
            Fill::Clear,
            true,
            cx,
            move |this, _, cx| this.toggle_favourite(fav_key.clone(), cx),
        ));
        if saved {
            buttons.push(self.button(
                "edit",
                Face::Both(Icon::New, tr("Edit")),
                Fill::Clear,
                true,
                cx,
                move |this, window, cx| {
                    this.overlay = None;
                    this.edit_contact(index, None, window, cx);
                },
            ));
            buttons.push(self.button(
                "delete",
                Face::Both(Icon::Delete, tr("Delete")),
                Fill::Danger,
                true,
                cx,
                move |this, _, cx| {
                    this.show(
                        Overlay::Confirm(Confirm::DeleteContact {
                            key: key.clone(),
                            name: name.clone(),
                            on_sim,
                        }),
                        cx,
                    );
                },
            ));
        }
        self.action_group(now, buttons)
    }

    /// The search bar at the top of Recents and Contacts: a glass group
    /// with the field, and Clear while it holds anything. A tap anywhere on
    /// it starts typing; the keyboard rises over the screen and the bar stays
    /// where it is.
    pub(super) fn search_bar(&self, layer: Layer, cx: &mut Context<Self>) -> Stateful<Div> {
        let live = layer.live();
        let ink = solid(self.look.palette.foreground);
        let clear = (live && self.searched(cx)).then(|| {
            self.button(
                "clear-search",
                Face::Icon(Icon::Close),
                Fill::Clear,
                true,
                cx,
                |this, window, cx| this.end_search(window, cx),
            )
            // A press on it is not one on the field around it.
            .block_mouse_except_scroll()
        });
        let end_pad = if clear.is_some() { 4. } else { 16. };
        let mut bar = glass_group(&self.look)
            .id(match layer {
                Layer::Shown => "search-bar",
                Layer::Leaving => "leaving-search-bar",
            })
            .flex_1()
            .min_w_0()
            .h(px(GROUP_HEIGHT))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(16.))
            .pr(px(end_pad))
            .child(icon(Icon::Search, px(ICON), ink))
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .children(clear);
        if live {
            bar = press_anywhere(bar, &self.search).on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss(cx);
                window.focus(&this.search.focus_handle(cx), cx);
            }));
        }
        bar
    }

    /// What the search field's text finds, best first: the typed number when
    /// no contact has it, then the contacts whose name or number match.
    pub(super) fn find_items(&self, cx: &gpui::App) -> Vec<Found> {
        let query = self.search.read(cx).text().trim().to_owned();
        if query.is_empty() {
            return Vec::new();
        }
        let lower = query.to_lowercase();
        let number = dialable(&query);
        let digits = data::digits(&query);
        let people = self.people.all();
        let matches: Vec<usize> = (0..people.len())
            .filter(|&index| {
                let contact = &people[index];
                contact.name.to_lowercase().contains(&lower)
                    || contact
                        .organization
                        .as_deref()
                        .is_some_and(|org| org.to_lowercase().contains(&lower))
                    || contact
                        .emails
                        .iter()
                        .any(|email| email.address.to_lowercase().contains(&lower))
                    || (number.is_some()
                        && digits.len() >= 2
                        && contact
                            .phones
                            .iter()
                            .any(|phone| data::digits(&phone.number).contains(&digits)))
            })
            .collect();
        let mut items = Vec::new();
        if let Some(number) = number {
            let known = matches.iter().any(|&index| {
                people[index]
                    .phones
                    .iter()
                    .any(|phone| same_number(&phone.number, &number))
            });
            if !known {
                items.push(Found::Dial(query.clone()));
            }
        }
        items.extend(matches.into_iter().map(Found::Contact));
        if items.is_empty() {
            items.push(Found::Chip(tr("No contact matches")));
        }
        items
    }

    /// The search results under the bar, on `screen`.
    pub(super) fn found_list(
        &self,
        screen: &Screen,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let screen = screen.clone();
        list(
            self.found.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let now = Instant::now();
                let bottom = this.bottom_padding(&screen, now);
                let items = &this.found_items;
                let count = items.len();
                let motion = this.item_motion(layer, ix, false, now);
                let item = match items.get(ix) {
                    Some(Found::Chip(label)) => div()
                        .pt(px(10.))
                        .pl(px(AVATAR) + px(INSET))
                        .flex()
                        .child(chip(&this.look).child(*label)),
                    Some(Found::Dial(number)) => this.dial_row(number.clone(), layer, cx),
                    Some(&Found::Contact(index)) => {
                        let segment =
                            Segment::of(ix, count, |ix| matches!(items[ix], Found::Contact(_)));
                        let label = segment.first.then(|| {
                            let matched = items
                                .iter()
                                .filter(|item| matches!(item, Found::Contact(_)))
                                .count();
                            fill("Contacts · {count}", &[("count", &matched.to_string())])
                        });
                        this.found_contact(index, segment, label, layer, cx)
                    }
                    None => div(),
                };
                place(
                    div()
                        .px(px(CONTENT_EDGE))
                        .when(ix == 0, |item| item.pt(px(this.first_item_top())))
                        .when(ix + 1 == count, |item| item.pb(px(bottom)))
                        .child(item),
                    motion,
                )
                .into_any_element()
            }),
        )
        .size_full()
        .into_any_element()
    }

    /// A typed number no contact has, on an accent island of its own, with a
    /// quick button to save it as a contact.
    fn dial_row(&self, number: String, layer: Layer, cx: &mut Context<Self>) -> Div {
        let ink = self.look.on_accent;
        let save_number = number.clone();
        let mut save_btn = div()
            .id("save-typed")
            .flex_none()
            .size(px(TOUCH))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(color(ink, 0.15))
            .child(icon(Icon::Plus, px(ICON), solid(ink)));
        if layer.live() {
            save_btn = save_btn
                .cursor_pointer()
                .active(move |s| s.bg(color(ink, 0.28)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.new_contact(Some(save_number.clone()), window, cx);
                }));
        }
        let mut row = self
            .segment_row("dial-typed", Segment::ALONE)
            .text_color(solid(ink))
            .child(
                div()
                    .flex_none()
                    .size(px(ROW_AVATAR))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color(ink, 0.15))
                    .child(icon(Icon::Phone, px(ICON), solid(ink))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(fill("Call {number}", &[("number", &number)])),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .opacity(0.8)
                            .child(tr("Not in your contacts")),
                    ),
            )
            .child(save_btn);
        if layer.live() {
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dial(number.clone(), window, cx);
            }));
        }
        self.segment(Segment::ALONE, None, Some(self.look.accent), None, row)
    }

    /// A contact the search found, the part of its name that matches marked,
    /// with its matching number and a button that calls it.
    fn found_contact(
        &self,
        index: usize,
        segment: Segment,
        label: Option<String>,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.search.read(cx).text().trim().to_owned();
        let contact = &self.people.all()[index];
        let digits = data::digits(&query);
        let phone = contact
            .phones
            .iter()
            .find(|phone| !digits.is_empty() && data::digits(&phone.number).contains(&digits))
            .or(contact.phones.first());
        let detail = phone.map_or_else(
            || tr("No number").to_owned(),
            |phone| format!("{} · {}", tr(phone.kind.label()), phone.number),
        );
        let name = StyledText::new(contact.name.clone())
            .with_highlights(mark(&contact.name, &query).map(|range| (range, self.mark_style())));
        let live = layer.live();
        let mut row = self
            .segment_row(("found", index), segment)
            .child(self.avatar(Some(index), "", ROW_AVATAR))
            .child(self.row_text(name, None, div().truncate().child(detail)));
        if let Some(phone) = phone {
            let number = phone.number.clone();
            row = row.child(self.button(
                ("found-dial", index),
                Face::Icon(Icon::Phone),
                Fill::Clear,
                live,
                cx,
                move |this, window, cx| this.dial(number.clone(), window, cx),
            ));
        }
        if live {
            let who = Who::Contact(self.people.key(index).to_owned());
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open(Screen::Person(who.clone()), window, cx);
            }));
        }
        self.segment(segment, label, None, None, row)
    }

    /// A detail screen's top group: Back, Favourite, and Edit for a saved
    /// contact.
    pub(super) fn person_top(&self, who: &Who, layer: Layer, cx: &mut Context<Self>) -> Div {
        let contact = self.contact_of(who);
        let star = contact.map(|index| {
            let key = self.people.key(index).to_owned();
            let glyph = if self.favourite(index) {
                Icon::Starred
            } else {
                Icon::Star
            };
            self.button(
                "favourite",
                Face::Icon(glyph),
                Fill::Clear,
                layer.live(),
                cx,
                move |this, _, cx| this.toggle_favourite(key.clone(), cx),
            )
        });
        let edit = contact
            .filter(|&index| self.people.all()[index].is_saved())
            .map(|index| {
                self.button(
                    "edit-contact",
                    Face::Icon(Icon::New),
                    Fill::Clear,
                    layer.live(),
                    cx,
                    move |this, window, cx| this.edit_contact(index, None, window, cx),
                )
            });
        self.titled_top("", layer, cx).children(star).children(edit)
    }

    /// The detail of a contact, or of a number no one has: who, the commands
    /// for them, their numbers, emails, birthday, notes, recent calls, and
    /// management actions.
    pub(super) fn person(
        &self,
        who: &Who,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let live = layer.live();
        let contact = self.contact_of(who);
        let history: Vec<&Call> = self
            .page
            .history
            .iter()
            .filter_map(|&ix| self.log.get(ix))
            .collect();
        let mut parts: Vec<Div> = Vec::new();
        let mut manage: Option<Div> = None;
        match (who, contact) {
            (Who::Contact(key), None) => parts.push(self.state_island(
                Icon::Person,
                tr("This contact is gone"),
                if is_sim_uid(key) {
                    tr("It is no longer on the SIM card.")
                } else {
                    tr("Its card was removed from the contacts folder.")
                },
                None,
            )),
            (Who::Contact(_), Some(index)) => {
                let card = &self.people.all()[index];
                let detail = match history.first() {
                    Some(call) => fill(
                        "Last call {time}",
                        &[("time", &data::full_time(call.time, data::now()))],
                    ),
                    None => tr("No calls yet").into(),
                };
                let mut lines = Vec::new();
                if let Some(org) = &card.organization {
                    lines.push(self.secondary(org.clone()));
                }
                if card.sim.is_some() {
                    lines.push(self.secondary(format!("{detail} · {}", tr("SIM card"))));
                } else if card.is_saved() {
                    lines.push(self.secondary(detail));
                } else {
                    lines.push(self.secondary(format!("{detail} · {}", tr("Sample contact"))));
                }
                let name = card.name.clone();
                parts.push(self.name_island(Some(index), "", name.clone(), lines));
                let number = self.number_of(who);
                parts.push(self.commands(number, Some(index), live, cx));
                parts.push(self.numbers(index, live, cx));
                if !card.emails.is_empty() {
                    parts.push(self.emails(index, live, cx));
                }
                if let Some(birthday) = &card.birthday {
                    parts.push(self.detail_island(tr("Birthday"), data::birthday(birthday)));
                }
                if let Some(note) = &card.note {
                    parts.push(self.detail_island(tr("Notes"), note.clone()));
                }
                if card.is_saved() {
                    manage = Some(self.manage_island(index, live, cx));
                }
            }
            (Who::Number(number), _) => {
                parts.push(self.name_island(
                    None,
                    number,
                    number.clone(),
                    vec![self.secondary(tr("Not in your contacts"))],
                ));
                parts.push(self.commands(Some(number.clone()), None, live, cx));
                if dialable(number).is_some() {
                    parts.push(self.save_number_island(number, live, cx));
                }
            }
        }
        if !self.page.talks.is_empty() {
            parts.push(self.talks(live, cx));
        }
        if !history.is_empty() {
            let mut calls = island(&self.look).child(self.island_label(tr("Recent calls")));
            for call in history {
                let missed = call.direction == Direction::Missed;
                let ink = if missed {
                    self.look.palette.error
                } else {
                    self.look.palette.foreground
                };
                let glyph = direction_icon(call.direction);
                calls = calls.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(11.))
                        .px(px(ROW_PAD))
                        .py(px(9.))
                        .child(
                            div()
                                .flex_none()
                                .size(px(33.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(control_radius(&self.look))
                                .bg(control_fill(&self.look))
                                .child(icon(glyph, px(18.), solid(ink))),
                        )
                        .child(self.row_text(
                            call.summary(),
                            missed.then_some(ink),
                            div().child(format!(
                                "{} · {}",
                                data::full_time(call.time, data::now()),
                                call.number
                            )),
                        )),
                );
            }
            parts.push(calls.pb(px(6.)));
        }
        parts.extend(manage);
        div()
            .cull_offscreen()
            .id("person")
            .size_full()
            .overflow_y_scroll()
            .px(px(CONTENT_EDGE))
            .pt(px(self.screen_top()))
            .pb(px(self.bottom_padding(&Screen::Person(who.clone()), now)))
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .children(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(ix, part)| place(part, self.item_motion(layer, ix, false, now))),
            )
            .into_any_element()
    }

    /// An island with a name, a large avatar bare over its top edge, and
    /// `lines` under the name: a contact, a number, or whom a call is with.
    pub(super) fn name_island(
        &self,
        contact: Option<usize>,
        number: &str,
        name: String,
        lines: Vec<Div>,
    ) -> Div {
        let half = LARGE_AVATAR / 2.0;
        div().pt(px(half)).child(
            island(&self.look)
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.))
                .px(px(20.))
                .pt(px(half + 12.))
                .pb(px(20.))
                .child(
                    div()
                        .absolute()
                        .top(-px(half))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            self.avatar(contact, number, LARGE_AVATAR)
                                .rounded_full()
                                .shadow(shadow(&self.look)),
                        ),
                )
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.25))
                        .child(name),
                )
                .children(lines),
        )
    }

    pub(super) fn secondary(&self, text: impl Into<SharedString>) -> Div {
        div()
            .max_w_full()
            .truncate()
            .text_color(solid(self.look.palette.secondary))
            .child(text.into())
    }

    /// Call, Message, and Share for a contact or Copy for a number, in one
    /// glass group.
    fn commands(
        &self,
        number: Option<String>,
        contact: Option<usize>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut group = glass_group(&self.look).flex().p(px(4.)).gap(px(4.));
        if let Some(number) = number.clone() {
            group = group.child(self.command("call", Icon::Phone, tr("Call"), live, cx, {
                move |this, window, cx| this.dial(number.clone(), window, cx)
            }));
        }
        if let Some(number) = number.clone() {
            group = group.child(
                self.command("message", Icon::Message, tr("Message"), live, cx, {
                    move |this, window, cx| this.message(&number, window, cx)
                }),
            );
        }
        group = match (contact, number) {
            (Some(index), _) => group.child(self.command(
                "share",
                Icon::Share,
                tr("Share"),
                live,
                cx,
                move |this, _, cx| this.share(index, cx),
            )),
            (None, Some(number)) => group.child(self.command(
                "copy",
                Icon::Copy,
                tr("Copy"),
                live,
                cx,
                move |this, _, cx| this.copy(number.clone(), tr("Number copied"), cx),
            )),
            (None, None) => group,
        };
        group
    }

    /// A command of a glass group: its icon over its name.
    fn command(
        &self,
        id: &'static str,
        glyph: Icon,
        label: &'static str,
        live: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let ink = solid(self.look.palette.foreground);
        let command = div()
            .id(id)
            .flex_1()
            .min_h(px(TOUCH))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .py(px(8.))
            .rounded(control_radius(&self.look))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(glyph, px(ICON), ink))
            .child(label);
        if !live {
            return command;
        }
        self.press(command, Fill::Clear)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx)
            }))
    }

    /// A contact's numbers in one island, each with its own Message and Call.
    /// A long press copies one.
    fn numbers(&self, index: usize, live: bool, cx: &mut Context<Self>) -> Div {
        let contact = &self.people.all()[index];
        let palette = &self.look.palette;
        let mut numbers = island(&self.look).child(self.island_label(tr("Phone")));
        if contact.phones.is_empty() {
            numbers = numbers.child(
                div()
                    .px(px(ROW_PAD))
                    .pt(px(4.))
                    .pb(px(14.))
                    .text_color(solid(palette.secondary))
                    .child(tr("No phone number")),
            );
        }
        let radius = px(self.look.group_radius());
        for (ix, phone) in contact.phones.iter().enumerate() {
            let last = ix + 1 == contact.phones.len();
            let (dial, write, copy) = (
                phone.number.clone(),
                phone.number.clone(),
                phone.number.clone(),
            );
            let mut row = div()
                .id(("number", ix))
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(ROW_PAD))
                .pr(px(8.))
                .py(px(6.))
                .when(last, |row| row.rounded_b(radius))
                .when(ix > 0, |row| {
                    row.border_t(px(floating::EDGE_WIDTH))
                        .border_color(color(palette.separator, palette.separator_alpha))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(phone.number.clone()))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(solid(palette.secondary))
                                .child(tr(phone.kind.label())),
                        ),
                )
                .child(self.button(
                    ("write", ix),
                    Face::Icon(Icon::Message),
                    Fill::Control,
                    live,
                    cx,
                    move |this, window, cx| this.message(&write, window, cx),
                ))
                .child(self.button(
                    ("ring", ix),
                    Face::Icon(Icon::Phone),
                    Fill::Control,
                    live,
                    cx,
                    move |this, window, cx| this.dial(dial.clone(), window, cx),
                ));
            if live {
                row = self.long_press(row, cx, move |this, cx| {
                    this.copy(copy.clone(), tr("Number copied"), cx)
                });
            }
            numbers = numbers.child(row);
        }
        numbers.when(!contact.phones.is_empty(), |numbers| numbers.pb(px(4.)))
    }

    /// A contact's email addresses in one island, each with Copy and long-press
    /// copy.
    fn emails(&self, index: usize, live: bool, cx: &mut Context<Self>) -> Div {
        let contact = &self.people.all()[index];
        let palette = &self.look.palette;
        let radius = px(self.look.group_radius());
        let mut island = island(&self.look).child(self.island_label(tr("Email")));
        for (ix, email) in contact.emails.iter().enumerate() {
            let last = ix + 1 == contact.emails.len();
            let (copy_btn, copy_hold) = (email.address.clone(), email.address.clone());
            let mut row = div()
                .id(("email", ix))
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(ROW_PAD))
                .pr(px(8.))
                .py(px(6.))
                .when(last, |row| row.rounded_b(radius))
                .when(ix > 0, |row| {
                    row.border_t(px(floating::EDGE_WIDTH))
                        .border_color(color(palette.separator, palette.separator_alpha))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(email.address.clone()))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(solid(palette.secondary))
                                .child(tr(email.kind.label())),
                        ),
                )
                .child(self.button(
                    ("copy-email", ix),
                    Face::Icon(Icon::Copy),
                    Fill::Control,
                    live,
                    cx,
                    move |this, _, cx| this.copy(copy_btn.clone(), tr("Email copied"), cx),
                ));
            if live {
                row = self.long_press(row, cx, move |this, cx| {
                    this.copy(copy_hold.clone(), tr("Email copied"), cx)
                });
            }
            island = island.child(row);
        }
        island.pb(px(4.))
    }

    /// The conversations with whom the page is about, each as it stands, in
    /// one island. A tap opens it.
    fn talks(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let palette = &self.look.palette;
        let count = self.page.talks.len();
        let mut island = island(&self.look).child(self.island_label(tr("Messages")));
        for (ix, talk) in self.page.talks.iter().enumerate() {
            let when = data::full_time(talk.time, data::now());
            // Whose number it is matters once there are two.
            let detail = if count > 1 {
                format!("{when} · {}", talk.peer)
            } else {
                when
            };
            let mut row = div()
                .id(("talk", ix))
                .flex()
                .items_center()
                .gap(px(11.))
                .px(px(ROW_PAD))
                .py(px(9.))
                .when(ix + 1 == count, |row| {
                    row.rounded_b(px(self.look.group_radius()))
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(33.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(control_radius(&self.look))
                        .bg(control_fill(&self.look))
                        .child(icon(Icon::Message, px(18.), solid(palette.foreground))),
                )
                .child(self.row_text(talk.preview.clone(), None, div().child(detail)))
                .children(talk.unread.then(|| {
                    div()
                        .flex_none()
                        .size(px(10.))
                        .rounded_full()
                        .bg(solid(self.look.accent))
                }));
            if live {
                let peer = talk.peer.clone();
                row = self.press(row, Fill::Clear).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.message(&peer, window, cx)
                    },
                ));
            }
            island = island.child(row);
        }
        island
    }

    /// A single-value detail island such as Birthday or Notes.
    fn detail_island(&self, label: &'static str, value: impl Into<SharedString>) -> Div {
        island(&self.look).child(self.island_label(label)).child(
            div()
                .px(px(ROW_PAD))
                .pt(px(4.))
                .pb(px(14.))
                .child(value.into()),
        )
    }

    /// Copy to phone for a contact on the SIM, and Delete contact, at the
    /// bottom of a saved contact's detail.
    fn manage_island(&self, index: usize, live: bool, cx: &mut Context<Self>) -> Div {
        let contact = self.people.all()[index].clone();
        let on_sim = contact.sim.is_some();
        let (key, name) = (self.people.key(index).to_owned(), contact.name.clone());
        let copy = on_sim.then(|| {
            self.button(
                "person-copy-to-phone",
                Face::Both(Icon::Copy, tr("Copy to phone")),
                Fill::Clear,
                live,
                cx,
                move |this, _, cx| this.copy_to_phone(vec![contact.clone()], cx),
            )
            .w_full()
            .justify_start()
        });
        let delete = self
            .button(
                "person-delete-contact",
                Face::Both(Icon::Delete, tr("Delete contact")),
                Fill::Danger,
                live,
                cx,
                move |this, _, cx| {
                    this.show(
                        Overlay::Confirm(Confirm::DeleteContact {
                            key: key.clone(),
                            name: name.clone(),
                            on_sim,
                        }),
                        cx,
                    );
                },
            )
            .w_full()
            .justify_start();
        island(&self.look).p(px(6.)).children(copy).child(delete)
    }

    /// Save-to-contacts actions on an unknown number's detail screen.
    fn save_number_island(&self, number: &str, live: bool, cx: &mut Context<Self>) -> Div {
        let new_num = number.to_owned();
        let existing_num = number.to_owned();
        let mut card = island(&self.look)
            .flex()
            .flex_col()
            .child(self.island_label(tr("Contacts")))
            .child(
                div().px(px(6.)).child(
                    self.button(
                        "number-new-contact",
                        Face::Both(Icon::Plus, tr("New contact")),
                        Fill::Link,
                        live,
                        cx,
                        move |this, window, cx| this.new_contact(Some(new_num.clone()), window, cx),
                    )
                    .w_full()
                    .justify_start(),
                ),
            );
        if self.has_saved_contacts() {
            let palette = &self.look.palette;
            card = card
                .child(
                    div()
                        .h(px(1.))
                        .mx(px(ROW_PAD))
                        .bg(color(palette.separator, palette.separator_alpha)),
                )
                .child(
                    div().px(px(6.)).child(
                        self.button(
                            "number-add-existing",
                            Face::Both(Icon::Person, tr("Add to existing contact")),
                            Fill::Clear,
                            live,
                            cx,
                            move |this, window, cx| {
                                this.open(Screen::PickContact(existing_num.clone()), window, cx)
                            },
                        )
                        .w_full()
                        .justify_start(),
                    ),
                );
        }
        card.pb(px(6.))
    }
}

/// Where `query` is in `name`, case ignored, to mark it. Names whose lower
/// case changes their length are left unmarked.
fn mark(name: &str, query: &str) -> Option<Range<usize>> {
    let lower = name.to_lowercase();
    if query.is_empty() || lower.len() != name.len() {
        return None;
    }
    let query = query.to_lowercase();
    let start = lower.find(&query)?;
    Some(start..start + query.len())
}
