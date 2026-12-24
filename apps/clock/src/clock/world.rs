//! Dedicated World Clock GPUI entity.
//!
//! Aligns its 1 Hz timer to the exact wall-clock second boundary and pre-formats
//! all local + world city readouts on each second tick so `render()` only reads
//! cached strings.

use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_clock::model::WorldCity;
use denial_clock::schedule::{format_time, format_time_with_seconds, now_epoch_ms, now_epoch_secs};
use denial_clock::tz::{WORLD_CITIES, local_datetime, local_timezone_name, zone_datetime};
use denial_look::mobile::{GESTURE_INSET, TOUCH};
use denial_look::words::tr;
use denial_look::{Look, Tween, ease_out_cubic, motion as look_motion};
use denial_look_gpui::input::{TextInput, press_anywhere};
use denial_look_gpui::motion::{self, Reveal};
use denial_look_gpui::{
    Icon, Item, Segment, control_fill, control_radius, icon, island, island_list, keep_count,
    list_state, modal_island, modal_layer, modal_sheet, solid,
};
use gpui::{
    Context, Entity, EventEmitter, Focusable, FontWeight, ListState, Stateful, Task, Window,
    canvas, div, prelude::*, px,
};

use super::parts::{ButtonTone, Glyph, hoverable, icon_button, ink, secondary};
use crate::draw;
use crate::haptics::Haptics;

pub enum WorldEvent {
    CitiesChanged(Vec<WorldCity>),
    PickerChanged,
}

struct CityDisplay {
    city: String,
    zone: String,
    time_text: String,
    offset_text: String,
    daytime: bool,
}

struct PickerHit {
    city: &'static str,
    region: &'static str,
    zone: &'static str,
    time_text: String,
}

pub struct WorldClockView {
    pub look: Rc<Look>,
    pub wide: bool,
    pub twenty_four: bool,
    pub top_pad: f32,
    pub bottom_pad: f32,
    haptics: Haptics,
    cities: Vec<WorldCity>,
    // Pre-computed local clock fields (rebuilt once per second).
    hour: u8,
    minute: u8,
    second: u8,
    digital_text: String,
    date_text: String,
    tz_text: String,
    city_rows: Vec<CityDisplay>,
    list: ListState,
    // City picker modal with open/close reveal animation.
    picker: Reveal,
    search_input: Entity<TextInput>,
    picker_hits: Vec<PickerHit>,
    picker_list: ListState,
    newest_city: Option<(String, Tween)>,
    _ticker: Task<()>,
}

impl EventEmitter<WorldEvent> for WorldClockView {}

impl WorldClockView {
    pub fn new(
        look: Rc<Look>,
        twenty_four: bool,
        haptics: Haptics,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| TextInput::new(tr("Search cities"), &look, 1, cx));
        cx.observe(&search_input, |this, _, cx| {
            this.rebuild_picker_hits(cx);
            cx.notify();
        })
        .detach();

        let ticker = cx.spawn(async |this, cx| {
            loop {
                let now_ms = now_epoch_ms();
                let wait_ms = (1000 - now_ms.rem_euclid(1000)).clamp(50, 1000) as u64;
                cx.background_executor()
                    .timer(Duration::from_millis(wait_ms))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        view.refresh_now(cx);
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });

        let mut view = Self {
            look,
            wide: false,
            twenty_four,
            top_pad: 0.0,
            bottom_pad: 0.0,
            haptics,
            cities: Vec::new(),
            hour: 0,
            minute: 0,
            second: 0,
            digital_text: String::new(),
            date_text: String::new(),
            tz_text: String::new(),
            city_rows: Vec::new(),
            list: list_state(1),
            picker: Reveal::hidden(),
            search_input,
            picker_hits: Vec::new(),
            picker_list: list_state(0),
            newest_city: None,
            _ticker: ticker,
        };
        view.refresh_now(cx);
        view
    }

    pub fn restyle(&mut self, look: Rc<Look>, twenty_four: bool, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.restyle(&look, cx));
        self.look = look;
        self.twenty_four = twenty_four;
        self.refresh_now(cx);
    }

    pub fn set_cities(&mut self, cities: Vec<WorldCity>, cx: &mut Context<Self>) {
        if self.cities != cities {
            self.cities = cities;
            self.refresh_now(cx);
        }
    }

    pub fn is_picker_open(&self) -> bool {
        self.picker.is_shown()
    }

    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.set(true, &self.look);
        self.search_input.update(cx, |input, cx| input.clear(cx));
        self.rebuild_picker_hits(cx);
        window.focus(&self.search_input.focus_handle(cx), cx);
        cx.emit(WorldEvent::PickerChanged);
        cx.notify();
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.is_shown() {
            self.picker.set(false, &self.look);
            cx.emit(WorldEvent::PickerChanged);
            cx.notify();
        }
    }

    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        let now = now_epoch_secs();
        let local = local_datetime(now);
        self.hour = local.hour;
        self.minute = local.minute;
        self.second = local.second;
        self.digital_text =
            format_time_with_seconds(local.hour, local.minute, local.second, self.twenty_four);
        self.date_text = format!(
            "{}, {} {} {}",
            local.weekday_name(),
            local.month_short(),
            local.day,
            local.year
        );
        self.tz_text = format!("{} · {}", local_timezone_name(), local.utc_offset_label());

        let local_days = local.date_days();
        self.city_rows = self
            .cities
            .iter()
            .map(|c| {
                let dt = zone_datetime(&c.zone, now);
                let diff_mins = (dt.utc_offset_secs - local.utc_offset_secs) / 60;
                let day_diff = dt.date_days() - local_days;
                let day_word = match day_diff {
                    1 => tr("Tomorrow"),
                    -1 => tr("Yesterday"),
                    _ => tr("Today"),
                };
                let diff_text = if diff_mins == 0 {
                    tr("Same time").to_owned()
                } else {
                    let sign = if diff_mins > 0 { '+' } else { '-' };
                    let abs = diff_mins.unsigned_abs();
                    let h = abs / 60;
                    let m = abs % 60;
                    if m == 0 {
                        format!("{day_word}, {sign}{h}h")
                    } else {
                        format!("{day_word}, {sign}{h}h {m}m")
                    }
                };
                CityDisplay {
                    city: c.city.clone(),
                    zone: c.zone.clone(),
                    time_text: format_time(dt.hour, dt.minute, self.twenty_four),
                    offset_text: diff_text,
                    daytime: (6..19).contains(&dt.hour),
                }
            })
            .collect();
        keep_count(&self.list, 1 + self.city_rows.len());
        if self.picker.is_shown() {
            self.rebuild_picker_hits(cx);
        }
        cx.notify();
    }

    fn rebuild_picker_hits(&mut self, cx: &Context<Self>) {
        let q = self.search_input.read(cx).text().trim().to_lowercase();
        let now = now_epoch_secs();
        self.picker_hits = WORLD_CITIES
            .iter()
            .filter(|(city, region, zone)| {
                if self
                    .cities
                    .iter()
                    .any(|saved| saved.city == *city && saved.zone == *zone)
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                city.to_lowercase().contains(&q)
                    || region.to_lowercase().contains(&q)
                    || zone.to_lowercase().contains(&q)
            })
            .map(|&(city, region, zone)| {
                let dt = zone_datetime(zone, now);
                PickerHit {
                    city,
                    region,
                    zone,
                    time_text: format_time(dt.hour, dt.minute, self.twenty_four),
                }
            })
            .collect();
        keep_count(&self.picker_list, self.picker_hits.len().max(1));
    }

    fn add_city(&mut self, city: &str, zone: &str, cx: &mut Context<Self>) {
        self.haptics.click();
        self.cities.push(WorldCity {
            city: city.to_owned(),
            zone: zone.to_owned(),
        });
        self.newest_city = Some((zone.to_owned(), self.look.tween(look_motion::NEW_MESSAGE)));
        self.picker.set(false, &self.look);
        self.refresh_now(cx);
        cx.emit(WorldEvent::PickerChanged);
        cx.emit(WorldEvent::CitiesChanged(self.cities.clone()));
    }

    fn remove_city(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.cities.len() {
            self.haptics.tick();
            self.cities.remove(index);
            self.refresh_now(cx);
            cx.emit(WorldEvent::CitiesChanged(self.cities.clone()));
        }
    }

    fn hero_card(&self) -> gpui::Div {
        let look = self.look.clone();
        let draw_ink = ink(&look);
        let (h, m, s) = (self.hour, self.minute, self.second);
        let dial_size = if self.wide { 156.0 } else { 132.0 };

        let dial = div().flex_none().size(px(dial_size)).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    draw::analog_clock(bounds, h, m, s, draw_ink, window);
                },
            )
            .size_full(),
        );

        let readout = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.accent_text))
                    .child(tr("Local time").to_uppercase()),
            )
            .child(
                div()
                    .text_size(px(if self.wide { 42. } else { 34. }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(self.digital_text.clone()),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(solid(look.palette.foreground))
                    .child(self.date_text.clone()),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(secondary(&look))
                    .truncate()
                    .child(self.tz_text.clone()),
            );

        island(&look)
            .p(px(20.))
            .flex()
            .items_center()
            .gap(px(20.))
            .child(dial)
            .child(readout)
    }

    fn city_row(&self, ix: usize, now: Instant, cx: &mut Context<Self>) -> Item {
        let Some(row_data) = self.city_rows.get(ix) else {
            return Item::None;
        };
        let look = self.look.clone();
        let appear = self
            .newest_city
            .as_ref()
            .filter(|(z, _)| *z == row_data.zone)
            .map_or(1.0, |(_, tween)| ease_out_cubic(tween.progress(now)));
        let glyph = if row_data.daytime {
            Icon::Sun
        } else {
            Icon::Moon
        };
        let glyph_color = if row_data.daytime {
            solid(look.accent_text)
        } else {
            secondary(&look)
        };
        let row = div()
            .relative()
            .top(px(look_motion::NEW_MESSAGE_RISE * (1.0 - appear)))
            .opacity(appear)
            .px(px(16.))
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .size(px(36.))
                    .rounded_full()
                    .bg(control_fill(&look))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, px(18.), glyph_color)),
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
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .text_color(solid(look.palette.foreground))
                            .child(row_data.city.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .truncate()
                            .child(format!("{} · {}", row_data.offset_text, row_data.zone)),
                    ),
            )
            .child(
                div()
                    .text_size(px(22.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(row_data.time_text.clone()),
            )
            .child(icon_button(
                ("rm-city", ix),
                &look,
                Glyph::Std(Icon::Close),
                ButtonTone::Clear,
                true,
                self.wide,
                cx,
                move |this, _, cx| this.remove_city(ix, cx),
            ));
        Item::row(Segment::at(ix, self.city_rows.len()), Some(64.0), row)
    }

    fn picker_overlay(&self, progress: f32, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let look = self.look.clone();
        let live = self.picker.is_shown();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(18.))
            .pt(px(16.))
            .pb(px(10.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.palette.foreground))
                    .child(tr("Add city")),
            )
            .child(icon_button(
                "picker-close",
                &look,
                Glyph::Std(Icon::Close),
                ButtonTone::Clear,
                true,
                self.wide,
                cx,
                |this, _, cx| this.close_picker(cx),
            ));

        let search_box = div().px(px(18.)).pb(px(10.)).child(
            press_anywhere(div(), &self.search_input)
                .h(px(TOUCH))
                .px(px(12.))
                .rounded(control_radius(&look))
                .bg(control_fill(&look))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::Search, px(18.), secondary(&look)))
                .child(div().flex_1().min_w_0().child(self.search_input.clone())),
        );

        let hits_list = div().flex_1().min_h_0().child(island_list(
            &self.picker_list,
            &look,
            4.0,
            if self.wide {
                16.0
            } else {
                GESTURE_INSET + 12.0
            },
            cx,
            |view, ix, _, cx| {
                let look = view.look.clone();
                if view.picker_hits.is_empty() {
                    if ix == 0 {
                        return Item::apart(
                            div()
                                .py(px(24.))
                                .flex()
                                .justify_center()
                                .text_size(px(14.))
                                .text_color(secondary(&look))
                                .child(tr("No matching cities")),
                        );
                    }
                    return Item::None;
                }
                let Some(hit) = view.picker_hits.get(ix) else {
                    return Item::None;
                };
                let (city, region, zone, time_text) =
                    (hit.city, hit.region, hit.zone, hit.time_text.clone());
                let row = hoverable(
                    div()
                        .id(("pick-city", ix))
                        .px(px(14.))
                        .py(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(solid(look.palette.foreground))
                                        .child(city),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(secondary(&look))
                                        .child(format!("{region} · {zone}")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(solid(look.palette.foreground))
                                .child(time_text),
                        ),
                    &look,
                    view.wide,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.add_city(city, zone, cx);
                }));
                Item::row(Segment::at(ix, view.picker_hits.len()), Some(14.0), row)
            },
        ));

        let body = if self.wide {
            modal_island(&look)
                .id("city-picker-card")
                .relative()
                .top(px(look_motion::IN_RISE * (1.0 - progress)))
                .opacity(progress)
                .on_click(|_, _, cx| cx.stop_propagation())
                .w(px(460.))
                .h(px(520.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(header)
                .child(search_box)
                .child(hits_list)
        } else {
            modal_sheet(&look)
                .id("city-picker-card")
                .relative()
                .top(px(look_motion::BOTTOM_TRAVEL * 1.4 * (1.0 - progress)))
                .opacity(progress)
                .on_click(|_, _, cx| cx.stop_propagation())
                .w_full()
                .h(px(560.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(header)
                .child(search_box)
                .child(hits_list)
        };

        modal_layer(look_motion::DIM_ALPHA * progress)
            .id("city-picker-backdrop")
            .flex()
            .when(self.wide, |el| {
                el.items_center().justify_center().p(px(24.))
            })
            .when(!self.wide, |el| el.items_end().justify_center())
            .when(live, |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_picker(cx);
                }))
            })
            .child(body)
    }
}

impl Render for WorldClockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.picker.tick(now);
        if self.newest_city.as_ref().is_some_and(|(_, t)| !t.running(now)) {
            self.newest_city = None;
        }
        let animating = self.picker.running(now) || self.newest_city.is_some();
        motion::drive(window, animating);

        let look = self.look.clone();
        let picker_visible = self.picker.visible(now);
        let picker_progress = self.picker.progress(now);
        div()
            .size_full()
            .relative()
            .child(island_list(
                &self.list,
                &look,
                self.top_pad,
                self.bottom_pad,
                cx,
                move |view, ix, _, cx| {
                    if ix == 0 {
                        Item::apart(view.hero_card())
                    } else {
                        view.city_row(ix - 1, now, cx)
                    }
                },
            ))
            .children(picker_visible.then(|| self.picker_overlay(picker_progress, cx)))
    }
}
