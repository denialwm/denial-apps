//! The wallpaper screen: where the shown wallpaper sits, in a preview of
//! the screen with its zoom and position on sliders; then two tabs, three
//! pictures to a row in the screen's shape, the one shown ringed in the
//! accent. Local names the wallpaper folder and holds Denial's own
//! wallpaper and the pictures in it; Wallhaven holds Wallhaven's, found as
//! the shell's picker finds them, with a field to search and More for the
//! next page. A tap shows a picture on every screen at once; one from
//! Wallhaven is downloaded into the wallpaper folder first, its share
//! received on it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::INSET;
use denial_look::words::fill;
use denial_look_gpui::{Icon, icon, island, say, solid};
use gpui::{
    AnyElement, Context, Div, Focusable, ObjectFit, SharedString, Stateful, StyledImage, Task,
    Window, div, img, prelude::*, px,
};

use super::parts::{Fill, ICON};
use super::{Layer, Screen, Settings};
use crate::wallhaven::{self, Found};
use crate::wallpaper::{self, Choice, MAX_ZOOM, Placement};

/// Pictures to a row, and the space between them.
const COLUMNS: usize = 3;
const GAP: f32 = 8.0;
const PAD: f32 = 10.0;

/// How long typing rests before Wallhaven is asked.
const TYPING: Duration = Duration::from_millis(700);
/// Thumbnails fetched at once.
const FETCHING: usize = 4;
/// The placement preview's width.
const PREVIEW_WIDTH: f32 = 150.0;

/// Where the pictures offered come from: the screen's tabs.
#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::settings) enum Tab {
    #[default]
    Local,
    Wallhaven,
}

/// Wallhaven's wallpapers, as the screen shows them.
#[derive(Default)]
pub(in crate::settings) struct Online {
    /// The words the pages found were asked for; None before the first
    /// search.
    asked: Option<String>,
    found: Vec<Found>,
    /// Whether the screen they were asked for is wider than high.
    landscape: bool,
    /// Pages read so far, and whether more follow.
    pages: u32,
    more: bool,
    /// Why the last page did not come.
    failed: Option<String>,
    /// Each thumbnail, by the wallpaper's id, once fetched.
    thumbs: HashMap<String, PathBuf>,
    /// The wallpaper being downloaded, by id, and the share received.
    downloading: Option<(String, f32)>,
    /// Reading a page and its thumbnails.
    reading: Option<Task<()>>,
    /// Waits for typing to rest.
    typing: Option<Task<()>>,
}

/// `tiles` three to a row.
fn rows(tiles: Vec<Stateful<Div>>) -> Vec<Div> {
    let mut tiles = tiles.into_iter().peekable();
    let mut rows = Vec::new();
    while tiles.peek().is_some() {
        rows.push(
            div()
                .flex()
                .gap(px(GAP))
                .children(tiles.by_ref().take(COLUMNS)),
        );
    }
    rows
}

impl Settings {
    /// The screen the wallpapers are for, in pixels, wide by high: what
    /// Wallhaven's are at least, and the placement preview's shape.
    fn wallpaper_screen(&self) -> (u32, u32) {
        match (&self.wallpapers.output, &self.monitor) {
            (Some(_), Some(monitor)) => monitor.size,
            _ => self.window_pixels,
        }
    }

    /// The placement, then the tabs and the pictures of the one picked;
    /// `width` is the window's.
    pub(super) fn wallpapers_screen(
        &self,
        width: f32,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let shown = &self.wallpapers;
        let live = layer.live();
        let mut parts = Vec::new();
        if self.screen == Screen::Wallpapers {
            parts.push(div().child(self.segmented(
                &["Desktop", "Lock screen"],
                usize::from(shown.lock_screen),
                live && shown.online.downloading.is_none(),
                cx,
                Rc::new(|this, option, _, cx| this.pick_wallpaper_target(option == 1, cx)),
            )));
        }
        let (target_dx, target_dy) = shown.target_enter.offset(now);
        let target_op = shown.target_enter.opacity(now);
        let place_target = |part: Div| {
            part.relative()
                .left(px(target_dx))
                .top(px(target_dy))
                .opacity(target_op)
        };
        if shown.lock_screen {
            parts.push(place_target(self.lock_wallpaper_island(width, live, cx)));
        } else {
            let status = match shown.status.as_deref() {
                None => "Wallpaper status unavailable".into(),
                Some([]) => "Saved wallpaper".into(),
                Some(apps) => {
                    let names = apps
                        .iter()
                        .filter(|app| !app.is_empty())
                        .cloned()
                        .collect::<Vec<_>>();
                    if names.is_empty() {
                        "Live / app-managed wallpaper active".into()
                    } else {
                        fill(
                            "Live / app-managed wallpaper: {apps}",
                            &[("apps", &names.join(", "))],
                        )
                    }
                }
            };
            parts.push(place_target(self.notice_row(status)));
            if shown.current.is_some() {
                let label = if shown.status.as_ref().is_some_and(|apps| !apps.is_empty()) {
                    "Fallback wallpaper placement"
                } else {
                    "Placement"
                };
                parts.push(place_target(self.chip_row(label)));
                parts.push(place_target(self.placement_island(width, live, cx)));
            }
        }
        let tabs = self.segmented(
            &["Local", "Wallhaven"],
            usize::from(shown.tab == Tab::Wallhaven),
            live,
            cx,
            Rc::new(|this, option, _, cx| {
                this.show_tab(
                    if option == 0 {
                        Tab::Local
                    } else {
                        Tab::Wallhaven
                    },
                    cx,
                )
            }),
        );
        parts.push(div().pt(px(6.)).child(tabs));
        let (tab_dx, tab_dy) = shown.tab_enter.offset(now);
        let tab_op = shown.tab_enter.opacity(now);
        let tab_body = match shown.tab {
            Tab::Local => self.local_island(width, live, cx),
            Tab::Wallhaven => self.wallhaven_island(width, live, cx),
        };
        parts.push(
            tab_body
                .relative()
                .left(px(tab_dx))
                .top(px(tab_dy))
                .opacity(tab_op),
        );
        parts
    }

    /// Shows `tab`'s pictures; Wallhaven is asked when first shown.
    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.wallpapers.tab != tab {
            let dir = if tab == Tab::Wallhaven { 1.0 } else { -1.0 };
            self.wallpapers.tab = tab;
            self.wallpapers.tab_enter.slide(dir, 24.0, 200, &self.look);
        }
        self.ask_wallhaven(false, cx);
        cx.notify();
    }

    /// Asks Wallhaven afresh when its tab shows and it has not answered for
    /// this screen: never asked, failed, `moved` to another screen or turned
    /// from portrait to landscape or back.
    fn ask_wallhaven(&mut self, moved: bool, cx: &mut Context<Self>) {
        let online = &self.wallpapers.online;
        if self.wallpapers.tab == Tab::Wallhaven
            && (moved
                || self.wallhaven_turned()
                || online.reading.is_none() && (online.asked.is_none() || online.failed.is_some()))
        {
            self.read_wallhaven(true, cx);
        }
    }

    /// Asks Wallhaven again when the screen turned since its pictures were
    /// asked for, so they keep its shape.
    pub(super) fn follow_turn(&mut self, cx: &mut Context<Self>) {
        if self.wallpapers.tab == Tab::Wallhaven && self.wallhaven_turned() {
            self.read_wallhaven(true, cx);
        }
    }

    fn wallhaven_turned(&self) -> bool {
        let online = &self.wallpapers.online;
        let (wide, high) = self.wallpaper_screen();
        online.asked.is_some() && online.landscape != (wide > high)
    }

    /// The wallpaper folder, named, then Denial's own wallpaper and the
    /// pictures in it.
    fn local_island(&self, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let shown = &self.wallpapers;
        let folder = wallpaper::folder().map(|folder| {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            match home
                .as_deref()
                .and_then(|home| folder.strip_prefix(home).ok())
            {
                Some(inside) => format!("~/{}", inside.display()),
                None => folder.display().to_string(),
            }
        });
        let tiles = shown.choices.iter().map(|choice| {
            let picked = shown.current.as_deref() == Some(choice.resource.as_str());
            let tile = self.wallpaper_tile(
                choice.resource.clone(),
                shown.thumbs.get(&choice.resource),
                &choice.name,
                picked,
                width,
            );
            if live && (!picked || shown.lock_screen) {
                let choice = choice.clone();
                self.tappable(tile, cx, move |this, _, cx| this.set_wallpaper(&choice, cx))
            } else {
                tile
            }
        });
        // Denial's own is always there; the folder's follow it.
        let empty = shown.reading.is_none() && shown.choices.len() <= 1;
        island(&self.look)
            .child(self.row(
                "wallpaper-folder",
                Some(Icon::Photos),
                "Wallpaper folder",
                Some(folder.unwrap_or_default().into()),
                (true, false),
            ))
            .child(self.separator(0.))
            .child(
                div()
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .children(rows(tiles.collect()))
                    .when(empty, |pictures| {
                        pictures.child(self.note_line("Pictures you put in this folder show here"))
                    }),
            )
    }

    fn wallpaper_preview(&self, available: f32) -> Div {
        let shown = &self.wallpapers;
        let placement = shown.placement;
        let (screen_w, screen_h) = match self.wallpaper_screen() {
            (w, h) if w > 0 && h > 0 => (w as f32, h as f32),
            _ => (270.0, 585.0),
        };
        let aspect = screen_w / screen_h;
        let width = available.min(if available > PREVIEW_WIDTH {
            260.0 * aspect
        } else {
            available
        });
        let height = width / aspect;
        let radius = px((self.look.group_radius() - PAD).max(6.0));
        let picture = shown
            .preview
            .as_ref()
            .filter(|(resource, ..)| shown.current.as_ref() == Some(resource))
            .map(|(_, file, size)| {
                let [left, top, w, h] = placement.frame((width, height), *size);
                img(file.clone())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Fill)
            });
        div().flex().justify_center().py(px(PAD)).child(
            div()
                .relative()
                .w(px(width))
                .h(px(height))
                .rounded(radius)
                .overflow_hidden()
                .bg(denial_look_gpui::control_fill(&self.look))
                .children(picture),
        )
    }

    pub(super) fn lock_screen_preview(&self) -> Div {
        let custom = self
            .kept("lockScreen.wallpaper")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty());
        let wallpaper = custom
            .or(self.wallpapers.current.as_deref())
            .unwrap_or(wallpaper::DENIAL);
        let picture = if wallpaper == wallpaper::DENIAL {
            wallpaper::denial_file()
        } else {
            wallpaper.strip_prefix("file:").map(PathBuf::from)
        };
        let value = |key, default: f64| {
            self.kept(key)
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(default) as f32
        };
        let dim = value("lockScreen.dimAmount", 0.24).clamp(0.0, 0.85);
        let blur = value("lockScreen.blurRadius", 8.0).clamp(0.0, 32.0);
        let scale = value("lockScreen.clockScale", 1.0).clamp(0.65, 1.4);
        let status = self
            .kept("lockScreen.showSystemStatus")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let military = self
            .kept("localization.twentyFourHourClock")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let style = self
            .kept("lockScreen.clockStyle")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("classic");
        let bright = solid(0xFFFFFF);
        let soft = denial_look_gpui::color(0xFFFFFF, 0.72);
        let semi = denial_look_gpui::color(0xFFFFFF, 0.55);
        let (hours, minutes, period) = if military {
            ("10", "39", None)
        } else {
            ("10", "39", Some("AM"))
        };

        let face = match style {
            "editorial" => {
                let big = (25.0 * scale).clamp(18.0, 32.0);
                let small = (10.0 * scale).clamp(8.5, 12.0);
                div()
                    .relative()
                    .h_full()
                    .px(px(18.))
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .pb(px(3.))
                            .text_size(px(small))
                            .text_color(soft)
                            .child("10 Thu")
                            .child(icon(Icon::Sun, px(small + 1.0), soft))
                            .child("- °C"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big))
                            .line_height(px(big * 0.94))
                            .text_color(soft)
                            .child(format!("{hours}:{minutes}"))
                            .children(period.map(|p| {
                                div()
                                    .pl(px(4.))
                                    .pt(px(3.))
                                    .text_size(px(small * 0.9))
                                    .text_color(semi)
                                    .child(p)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(5.))
                            .child(
                                div()
                                    .flex()
                                    .text_size(px(big))
                                    .line_height(px(big * 0.94))
                                    .child(div().text_color(soft).child("10"))
                                    .child(div().text_color(semi).child("/"))
                                    .child(div().text_color(soft).child("12")),
                            )
                            .child(
                                div()
                                    .pt(px(1.))
                                    .text_size(px(small))
                                    .text_color(semi)
                                    .child("THU"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(big))
                                    .line_height(px(big * 0.86))
                                    .text_color(soft)
                                    .child("-"),
                            )
                            .child(
                                div()
                                    .h(px(big * 0.86))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .pt(px(1.))
                                            .text_size(px(small * 1.1))
                                            .line_height(px(small * 1.1))
                                            .text_color(semi)
                                            .child("°C"),
                                    )
                                    .child(div().pl(px(4.)).child(icon(
                                        Icon::Sun,
                                        px(small * 1.15),
                                        soft,
                                    ))),
                            ),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .pt(px(4.))
                                .text_size(px(9.5))
                                .text_color(bright)
                                .child(say("Wi-Fi · 80%")),
                        )
                    })
            }
            "stacked" => {
                let big = (42.0 * scale).clamp(30.0, 52.0);
                div()
                    .relative()
                    .h_full()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(semi)
                            .child(say("Thursday, 10 December")),
                    )
                    .child(
                        div()
                            .text_size(px(big))
                            .line_height(px(big * 0.88))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(bright)
                            .child(hours),
                    )
                    .child(
                        div()
                            .text_size(px(big))
                            .line_height(px(big * 0.88))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(denial_look_gpui::color(0xFFFFFF, 0.9))
                            .child(minutes),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .pt(px(4.))
                                .text_size(px(10.))
                                .text_color(bright)
                                .child(say("Wi-Fi · 80%")),
                        )
                    })
            }
            "compact" => {
                let big = (38.0 * scale).clamp(28.0, 48.0);
                div()
                    .relative()
                    .h_full()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big))
                            .line_height(px(big))
                            .font_weight(gpui::FontWeight::LIGHT)
                            .child(div().text_color(bright).child(hours))
                            .child(div().text_color(semi).child(":"))
                            .child(div().text_color(bright).child(minutes))
                            .children(period.map(|p| {
                                div()
                                    .pl(px(4.))
                                    .pt(px(4.))
                                    .text_size(px(11.))
                                    .text_color(semi)
                                    .child(p)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(semi)
                            .child(say("Thursday, 10 December")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(10.5))
                            .text_color(semi)
                            .child(icon(Icon::Sun, px(11.), semi))
                            .child("- °C · Nowhere"),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .text_size(px(10.))
                                .text_color(bright)
                                .child(say("Wi-Fi · 80%")),
                        )
                    })
            }
            "mono" => {
                let big = (36.0 * scale).clamp(26.0, 46.0);
                div()
                    .relative()
                    .h_full()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .font_family("JetBrains Mono")
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big))
                            .line_height(px(big))
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(bright)
                                    .child(hours),
                            )
                            .child(div().text_color(semi).child(":"))
                            .child(div().text_color(bright).child(minutes)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(10.))
                            .text_color(semi)
                            .child("THU 10/12 ·")
                            .child(icon(Icon::Sun, px(10.5), semi))
                            .child("- °C · NOWHERE"),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .text_size(px(10.))
                                .text_color(bright)
                                .child(say("Wi-Fi · 80%")),
                        )
                    })
            }
            _ => div()
                .relative()
                .h_full()
                .p(px(18.))
                .text_color(bright)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .child(div().text_size(px(12.)).child(say("Thursday, 10 December")))
                .child(
                    div()
                        .text_size(px(44. * scale))
                        .line_height(px(44. * scale))
                        .font_weight(gpui::FontWeight::LIGHT)
                        .child(if military { "10:39" } else { "10:39 AM" }),
                )
                .when(status, |clock| {
                    clock.child(div().text_size(px(11.)).child(say("Wi-Fi · 80%")))
                }),
        };

        island(&self.look).child(
            div()
                .id("lock-preview")
                .role(gpui::Role::Image)
                .aria_label("Lock screen preview")
                .relative()
                .w_full()
                .h(px(188.))
                .rounded(px(self.look.group_radius()))
                .overflow_hidden()
                .bg(solid(self.look.palette.raised))
                .children(
                    picture.map(|file| img(file).absolute().inset_0().object_fit(ObjectFit::Cover)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .backdrop_blur(px(blur / 2.0))
                        .bg(denial_look_gpui::color(0, dim)),
                )
                .child(face),
        )
    }

    fn lock_wallpaper_island(&self, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let custom = self
            .kept("lockScreen.wallpaper")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.is_empty());
        let button = self.button(
            "use-desktop-wallpaper",
            if custom {
                "Use desktop wallpaper"
            } else {
                "Using desktop wallpaper"
            },
            Fill::Control,
            live && self.denial.document.is_some() && custom,
            cx,
            |this, _, cx| this.set_lock_wallpaper(None, cx),
        );
        island(&self.look)
            .child(self.wallpaper_preview(if width >= 600.0 { 360.0 } else { PREVIEW_WIDTH }))
            .child(div().p(px(PAD)).child(self.buttons([button])))
    }

    /// The desktop wallpaper and its placement controls share a row when
    /// the detail pane can fit the preview beside the controls.
    fn placement_island(&self, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let placement = self.wallpapers.placement;
        let wide = width >= 600.0;
        let preview_width = if wide {
            (width * 0.43).min(420.0)
        } else {
            PREVIEW_WIDTH
        };
        let preview = self.wallpaper_preview(preview_width);
        let along = |at: f32| format!("{:.0}%", (at + 1.0) * 50.0);
        let slide = |set: fn(&mut Placement, f32)| -> super::page::OnSlide {
            Rc::new(
                move |this: &mut Self, level, done, cx: &mut Context<Self>| {
                    set(&mut this.wallpapers.placement, level);
                    cx.notify();
                    if done {
                        this.place_wallpaper(cx);
                    }
                },
            )
        };
        let zoom = self.slider_row(
            "wallpaper.zoom",
            None,
            "Zoom",
            None,
            format!("{:.0}%", placement.zoom * 100.0).into(),
            (placement.zoom - 1.0) / (MAX_ZOOM - 1.0),
            live,
            (false, false),
            cx,
            slide(|placement, level| placement.zoom = 1.0 + level * (MAX_ZOOM - 1.0)),
        );
        let across = self.slider_row(
            "wallpaper.x",
            None,
            "Left and right",
            None,
            along(placement.x).into(),
            (placement.x + 1.0) / 2.0,
            live,
            (false, false),
            cx,
            slide(|placement, level| placement.x = level * 2.0 - 1.0),
        );
        let down = self.slider_row(
            "wallpaper.y",
            None,
            "Up and down",
            None,
            along(placement.y).into(),
            (placement.y + 1.0) / 2.0,
            live,
            (false, false),
            cx,
            slide(|placement, level| placement.y = level * 2.0 - 1.0),
        );
        let reset = self.button(
            "wallpaper-reset",
            "Reset",
            Fill::Control,
            live && placement != Placement::default(),
            cx,
            |this, _, cx| {
                this.wallpapers.placement = Placement::default();
                this.place_wallpaper(cx);
            },
        );
        let controls = div()
            .flex_1()
            .min_w_0()
            .when(wide, |controls| controls.max_w(px(470.0)))
            .child(zoom)
            .child(across)
            .child(down)
            .child(
                div()
                    .px(px(super::parts::ROW_PAD))
                    .pb(px(super::parts::ROW_PAD))
                    .child(self.buttons([reset])),
            );
        island(&self.look)
            .when(wide, |panel| {
                panel
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .p(px(PAD))
            })
            .child(preview)
            .child(controls)
    }

    /// Writes the placement the sliders have into the shell's file.
    fn place_wallpaper(&mut self, cx: &mut Context<Self>) {
        let placement = self.wallpapers.placement;
        let output = self.wallpapers.output.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let placed = cx
                .background_spawn(async move { wallpaper::place(placement, output.as_deref()) })
                .await;
            if let Err(error) = placed {
                let _ = this.update(cx, |view, cx| {
                    view.wallpapers.placement =
                        wallpaper::placement(view.wallpapers.output.as_deref());
                    view.note(
                        fill(
                            "Could not place the wallpaper: {why}",
                            &[("why", &error.to_string())],
                        ),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    /// Makes the preview's picture of the shown wallpaper, once the
    /// pictures are listed.
    fn read_preview(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.wallpapers.current.clone() else {
            return;
        };
        if self
            .wallpapers
            .preview
            .as_ref()
            .is_some_and(|(resource, ..)| *resource == current)
        {
            return;
        }
        let file = self
            .wallpapers
            .choices
            .iter()
            .find(|choice| choice.resource == current)
            .and_then(|choice| choice.file.clone())
            .or_else(|| current.strip_prefix("file:").map(PathBuf::from));
        let Some(file) = file else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let preview = cx
                .background_spawn(async move { wallpaper::preview(&file) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some((picture, size)) = preview
                    && view.wallpapers.current.as_ref() == Some(&current)
                {
                    view.wallpapers.preview = Some((current, picture, size));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// One picture in the screen's shape: its thumbnail, or its name until
    /// that comes; ringed in the accent when it is `picked`.
    fn wallpaper_tile(
        &self,
        id: String,
        thumb: Option<&PathBuf>,
        name: &str,
        picked: bool,
        width: f32,
    ) -> Stateful<Div> {
        let inner = width - 2.0 * INSET - 2.0 * PAD;
        let tile_width = (inner - (COLUMNS - 1) as f32 * GAP) / COLUMNS as f32;
        let tile_height = match self.wallpaper_screen() {
            (wide, high) if wide > 0 && high > 0 => tile_width * high as f32 / wide as f32,
            _ => tile_width * 585.0 / 270.0,
        };
        let radius = px((self.look.group_radius() - PAD).max(6.0));
        let picture: AnyElement = match thumb {
            Some(thumb) => img(thumb.clone())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(solid(self.look.palette.secondary))
                .child(SharedString::from(name.to_owned()))
                .into_any_element(),
        };
        div()
            .id(SharedString::from(id))
            .relative()
            .flex_none()
            .w(px(tile_width))
            .h(px(tile_height))
            .rounded(radius)
            .overflow_hidden()
            .bg(denial_look_gpui::control_fill(&self.look))
            .when(picked, |tile| {
                tile.border(px(3.)).border_color(solid(self.look.accent))
            })
            .child(picture)
    }

    /// Wallhaven's island: the field, what it found, and More, or why
    /// nothing came.
    fn wallhaven_island(&self, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let online = &self.wallpapers.online;
        let folder = wallpaper::folder();
        let field = div()
            .id("wallhaven-field")
            .flex()
            .child(self.field(
                icon(Icon::Search, px(ICON), solid(self.look.palette.secondary)),
                &self.wallhaven_field,
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.wallhaven_field.focus_handle(cx), cx);
            }));
        let tiles: Vec<Stateful<Div>> = online
            .found
            .iter()
            .map(|found| {
                let resource = folder
                    .as_ref()
                    .map(|folder| format!("file:{}", wallhaven::file_in(folder, found).display()));
                let picked = resource.is_some() && self.wallpapers.current == resource;
                let share = online
                    .downloading
                    .as_ref()
                    .filter(|(id, _)| *id == found.id)
                    .map(|(_, share)| *share);
                let tile = self
                    .wallpaper_tile(
                        format!("wallhaven:{}", found.id),
                        online.thumbs.get(&found.id),
                        "",
                        picked,
                        width,
                    )
                    .children(share.map(|share| {
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(denial_look_gpui::color(self.look.palette.canvas, 0.6))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("{:.0}%", share * 100.0))
                    }));
                if live && (!picked || self.wallpapers.lock_screen) && online.downloading.is_none()
                {
                    let found = found.clone();
                    self.tappable(tile, cx, move |this, window, cx| {
                        this.pick_wallhaven(found.clone(), window, cx)
                    })
                } else {
                    tile
                }
            })
            .collect();
        let reading = online.reading.is_some();
        let status: Option<Div> = match &online.failed {
            Some(why) => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .child(self.note_line(why.clone()))
                    .child(self.buttons([self.button(
                        "wallhaven-again",
                        "Try again",
                        Fill::Control,
                        live && !reading,
                        cx,
                        |this, _, cx| this.read_wallhaven(false, cx),
                    )])),
            ),
            None if online.found.is_empty() && reading => Some(self.note_line("Looking…")),
            None if online.found.is_empty() && online.asked.is_some() => {
                Some(self.note_line("Nothing found"))
            }
            None if online.more => Some(self.buttons([self.button(
                "wallhaven-more",
                if reading { "Looking…" } else { "More" },
                Fill::Control,
                live && !reading,
                cx,
                |this, _, cx| this.read_wallhaven(false, cx),
            )])),
            None => None,
        };
        island(&self.look)
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(field)
            .children(rows(tiles))
            .children(status)
    }

    /// A quiet line of text inside an island.
    fn note_line(&self, text: impl Into<SharedString>) -> Div {
        div()
            .py(px(8.))
            .flex()
            .justify_center()
            .text_color(solid(self.look.palette.secondary))
            .child(say(text))
    }

    /// Lists the pictures, then makes their thumbnails one by one, showing
    /// each as it comes; Wallhaven's first page comes meanwhile.
    /// `output` is the monitor they are for, None for the phone; Wallhaven
    /// is asked afresh when it changes, for that screen's size.
    pub(super) fn read_wallpapers(&mut self, output: Option<String>, cx: &mut Context<Self>) {
        let moved = self.wallpapers.output != output;
        self.wallpapers.lock_screen = false;
        self.wallpapers.current =
            wallpaper::current(output.as_deref()).or_else(|| Some(wallpaper::DENIAL.to_owned()));
        self.wallpapers.placement = wallpaper::placement(output.as_deref());
        self.wallpapers.output = output;
        self.ask_wallhaven(moved, cx);
        if self.wallpapers.reading.is_some() {
            return;
        }
        self.wallpapers.reading = Some(cx.spawn(async move |this, cx| {
            let choices = cx.background_spawn(async { wallpaper::choices() }).await;
            let wanted: Vec<Choice> = choices
                .iter()
                .filter(|choice| choice.file.is_some())
                .cloned()
                .collect();
            if this
                .update(cx, |view, cx| {
                    view.wallpapers.choices = choices;
                    view.read_preview(cx);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            for choice in wanted {
                let Some(file) = choice.file.clone() else {
                    continue;
                };
                let thumb = cx
                    .background_spawn(async move { wallpaper::thumbnail(&file) })
                    .await;
                let taken = this.update(cx, |view, cx| {
                    if let Some(thumb) = thumb {
                        view.wallpapers.thumbs.insert(choice.resource, thumb);
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |view, _| view.wallpapers.reading = None);
        }));
    }

    pub(super) fn follow_wallpaper_status(&mut self, cx: &mut Context<Self>) {
        self.wallpapers.status = None;
        self.wallpapers.status_task = None;
        if !matches!(self.screen, Screen::Wallpapers | Screen::MonitorWallpapers) {
            return;
        }
        let output = if self.screen == Screen::MonitorWallpapers {
            self.monitor.as_ref().map(|monitor| monitor.name.clone())
        } else {
            None
        };
        let link = self.denial.link.clone();
        self.wallpapers.status_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let status = link.wallpaper_status(output.as_deref()).await;
                if this
                    .update(cx, |view, cx| {
                        if view.wallpapers.status != status {
                            view.wallpapers.status = status;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }

    fn pick_wallpaper_target(&mut self, lock_screen: bool, cx: &mut Context<Self>) {
        if self.wallpapers.lock_screen != lock_screen {
            let dir = if lock_screen { 1.0 } else { -1.0 };
            self.wallpapers.lock_screen = lock_screen;
            self.wallpapers
                .target_enter
                .slide(dir, 24.0, 200, &self.look);
        }
        if lock_screen {
            self.read_lock_wallpaper(cx);
        } else {
            self.read_wallpapers(None, cx);
        }
        cx.notify();
    }

    pub(super) fn read_lock_wallpaper(&mut self, cx: &mut Context<Self>) {
        let custom = self
            .kept("lockScreen.wallpaper")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        self.wallpapers.placement = if custom.is_some() {
            Placement::default()
        } else {
            wallpaper::placement(None)
        };
        self.wallpapers.current = custom
            .or_else(|| wallpaper::current(None))
            .or_else(|| Some(wallpaper::DENIAL.to_owned()));
        self.read_preview(cx);
    }

    fn set_lock_wallpaper(&mut self, choice: Option<&Choice>, cx: &mut Context<Self>) {
        let resource = choice
            .map_or("", |choice| choice.resource.as_str())
            .to_owned();
        self.change(
            "Lock screen wallpaper",
            move |document| {
                crate::denial::put(
                    document,
                    "lockScreen.wallpaper",
                    serde_json::json!(resource),
                );
                crate::denial::put(
                    document,
                    "lockScreen.useSystemWallpaper",
                    serde_json::json!(true),
                );
            },
            cx,
        );
        self.read_lock_wallpaper(cx);
    }

    /// Asks Wallhaven for what the field holds: afresh from the first page
    /// when `fresh` or when the words changed, else the next page. A search
    /// running is dropped for it.
    fn read_wallhaven(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let text = self.wallhaven_field.read(cx).text().trim().to_owned();
        let online = &mut self.wallpapers.online;
        online.typing = None;
        if fresh || online.asked.as_deref() != Some(text.as_str()) {
            online.found.clear();
            online.pages = 0;
            online.more = false;
        }
        online.asked = Some(text.clone());
        online.failed = None;
        let page = online.pages + 1;
        let screen = self.wallpaper_screen();
        let online = &mut self.wallpapers.online;
        online.landscape = screen.0 > screen.1;
        cx.notify();
        online.reading = Some(cx.spawn(async move |this, cx| {
            let asked = text.clone();
            let read = cx
                .background_spawn(async move { wallhaven::search(&asked, page, screen) })
                .await;
            let found = match read {
                Ok(read) => {
                    let found = read.found.clone();
                    let taken = this.update(cx, |view, cx| {
                        let online = &mut view.wallpapers.online;
                        online.pages = page;
                        online.more = read.more;
                        online.found.extend(read.found);
                        cx.notify();
                    });
                    if taken.is_err() {
                        return;
                    }
                    found
                }
                Err(why) => {
                    let _ = this.update(cx, |view, cx| {
                        let online = &mut view.wallpapers.online;
                        online.failed = Some(why);
                        online.reading = None;
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.online.reading = None;
                view.fetch_thumbs(found, cx);
            });
        }));
    }

    /// Fetches the thumbnails of `found` a few at a time, showing each as
    /// it comes. Detached: a new search does not drop the ones under way.
    fn fetch_thumbs(&mut self, found: Vec<Found>, cx: &mut Context<Self>) {
        let wanted: Vec<Found> = found
            .into_iter()
            .filter(|found| !self.wallpapers.online.thumbs.contains_key(&found.id))
            .collect();
        cx.spawn(async move |this, cx| {
            for batch in wanted.chunks(FETCHING) {
                let fetches: Vec<_> = batch
                    .iter()
                    .cloned()
                    .map(|found| {
                        cx.background_spawn(async move {
                            let thumb = wallhaven::thumbnail(&found);
                            (found.id, thumb)
                        })
                    })
                    .collect();
                for fetch in fetches {
                    let (id, thumb) = fetch.await;
                    let taken = this.update(cx, |view, cx| match thumb {
                        Ok(thumb) => {
                            view.wallpapers.online.thumbs.insert(id, thumb);
                            cx.notify();
                        }
                        Err(why) => log::warn!("settings: Wallhaven thumbnail {id}: {why}"),
                    });
                    if taken.is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// The field changed: once typing rests, Wallhaven is asked for it.
    /// Each change starts the wait over.
    pub(super) fn typed_wallhaven(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let text = self.wallhaven_field.read(cx).text().trim().to_owned();
        let online = &mut self.wallpapers.online;
        if online.asked.is_none() || online.asked.as_deref() == Some(text.as_str()) {
            online.typing = None;
            return;
        }
        online.typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING).await;
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.online.typing = None;
                let text = view.wallhaven_field.read(cx).text().trim().to_owned();
                if view.wallpapers.online.asked.as_deref() != Some(text.as_str()) {
                    view.read_wallhaven(true, cx);
                }
            });
        }));
    }

    /// Enter in the field: asks at once, and the keyboard goes.
    pub(super) fn submit_wallhaven(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_wallhaven(true, cx);
        window.focus(&self.focus_handle, cx);
    }

    /// Downloads `found` into the wallpaper folder, then shows it.
    fn pick_wallhaven(&mut self, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = wallpaper::folder() else {
            return self.note("No wallpaper folder", cx);
        };
        window.focus(&self.focus_handle, cx);
        let screen = self.screen.clone();
        let lock_screen = self.wallpapers.lock_screen;
        let output = self.wallpapers.output.clone();
        self.wallpapers.online.downloading = Some((found.id.clone(), 0.0));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (shares, heard) = async_channel::unbounded::<f32>();
            let download = cx.background_spawn(async move {
                wallhaven::download(&found, &folder, move |share| {
                    let _ = shares.try_send(share);
                })
            });
            let mut shown = 0.0;
            while let Ok(share) = heard.recv().await {
                if share - shown < 0.01 && share < 1.0 {
                    continue;
                }
                shown = share;
                let taken = this.update(cx, |view, cx| {
                    if let Some((_, known)) = &mut view.wallpapers.online.downloading {
                        *known = share;
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
            }
            let file = download.await;
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.online.downloading = None;
                match file {
                    Ok(file) => {
                        let resource = format!("file:{}", file.display());
                        let choice = Choice {
                            name: wallpaper::name(&resource),
                            resource,
                            file: Some(file),
                        };
                        if view.screen == screen
                            && view.wallpapers.lock_screen == lock_screen
                            && view.wallpapers.output == output
                        {
                            view.set_wallpaper(&choice, cx);
                            if !view
                                .wallpapers
                                .choices
                                .iter()
                                .any(|saved| saved.resource == choice.resource)
                            {
                                view.wallpapers.choices.push(choice);
                            }
                            view.read_preview(cx);
                        }
                    }
                    Err(why) => view.note(
                        fill("Could not download the wallpaper: {why}", &[("why", &why)]),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows `choice` on the phone, and on every screen without its own,
    /// and gives the lock screen its depth; or on the monitor alone.
    fn set_wallpaper(&mut self, choice: &Choice, cx: &mut Context<Self>) {
        if self.wallpapers.lock_screen {
            self.set_lock_wallpaper(Some(choice), cx);
            return;
        }
        let choice = choice.clone();
        let output = self.wallpapers.output.clone();
        // The lock screen draws the home wallpaper, with depth, unless the
        // user told it otherwise.
        let depth = output.is_none()
            && self.denial.document.as_ref().is_none_or(|document| {
                crate::denial::at(document, "lockScreen.wallpaper")
                    .as_str()
                    .is_none_or(str::is_empty)
            })
            && wallpaper::depth_installed();
        self.wallpapers.current = Some(choice.resource.clone());
        self.wallpapers.placement = Placement::default();
        self.read_preview(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move {
                    wallpaper::set(&choice, output.as_deref())?;
                    if let (true, Some(file)) = (depth, choice.file.as_ref()) {
                        wallpaper::make_depth(file);
                    }
                    Ok::<_, std::io::Error>(())
                })
                .await;
            let _ = this.update(cx, |view, cx| match set {
                Ok(()) => view.note("Wallpaper set", cx),
                Err(error) => {
                    view.wallpapers.current = wallpaper::current(view.wallpapers.output.as_deref());
                    view.note(
                        fill(
                            "Could not set the wallpaper: {why}",
                            &[("why", &error.to_string())],
                        ),
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}
