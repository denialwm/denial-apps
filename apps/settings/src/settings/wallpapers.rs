//! The wallpaper screens. On a phone the first shows the home and the lock
//! screen side by side as they look; a tap on one opens it alone, to place
//! and zoom its picture or change it, and a picture picked under them asks
//! where it goes. On a desktop one screen switches between the desktop and
//! the lock screen, and the monitor beside a phone has one of its own.
//!
//! Under that, three tabs, three pictures to a row in the screen's shape,
//! what shows ringed in the accent: Local, Denial's own wallpaper and the
//! wallpaper folder's pictures; Videos, where `video-wallpaper` is installed
//! to play one; Wallhaven, Wallhaven's found as the shell's picker finds
//! them, with a field to search and More for the next page. One from there
//! is downloaded into the wallpaper folder first, its share received on it.
//!
//! What a pick changes, and changing it, is `denial-wallpaper`'s.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::mobile::CONTENT_EDGE;
use denial_look::words::fill;
use denial_look_gpui::{
    Icon, Item, Segment, color, control_fill, grid_row, grid_rows, icon, island, say, solid,
};
use denial_wallpaper::plan::{self, Pick};
use denial_wallpaper::{
    Current, MAX_ZOOM, Picture, Placement, Places, Want, Wanted, mobile, state, video,
};
use gpui::{
    AnyElement, Context, Div, Focusable, ObjectFit, PathPromptOptions, SharedString, Stateful,
    StyledImage, Task, Window, div, img, prelude::*, px,
};

use super::parts::{Fill, ICON, ROW_PAD};
use super::{Dialog, Layer, Screen, Settings};
use crate::catalog;
use crate::wallhaven::{self, Found};
use crate::wallpaper::{self, Choice};

/// Pictures to a row, and the space between them.
const COLUMNS: usize = 3;
const GAP: f32 = 8.0;
const PAD: f32 = 10.0;

/// How long typing rests before Wallhaven is asked.
const TYPING: Duration = Duration::from_millis(700);
/// Thumbnails fetched at once.
const FETCHING: usize = 4;
/// The previews' largest height: the two side by side, and one alone.
const PAIR_HEIGHT: f32 = 300.0;
const ALONE_HEIGHT: f32 = 320.0;

/// The tabs, with the videos' and without.
const TABS: &[&str] = &["Local", "Videos", "Wallhaven"];
const TABS_STILL: &[&str] = &["Local", "Wallhaven"];

/// Where the pictures offered come from: the screen's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::settings) enum Tab {
    #[default]
    Local,
    Videos,
    Wallhaven,
}

impl Tab {
    /// Its place among the tabs, `videos` being one of them.
    fn index(self, videos: bool) -> usize {
        match self {
            Tab::Local => 0,
            Tab::Videos => 1,
            Tab::Wallhaven => 1 + usize::from(videos),
        }
    }

    fn at(index: usize, videos: bool) -> Self {
        match index {
            0 => Tab::Local,
            1 if videos => Tab::Videos,
            _ => Tab::Wallhaven,
        }
    }
}

/// Which wallpaper a screen changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::settings) enum Target {
    /// A phone's home and lock screen: a pick is asked where it goes.
    Phone,
    /// A phone's home screen.
    Home,
    Desktop,
    Lock,
    /// The monitor beside a phone.
    Monitor,
}

impl Target {
    /// Where a pick goes; None to ask, or for a monitor.
    fn places(self) -> Option<Places> {
        match self {
            Target::Phone | Target::Monitor => None,
            Target::Home => Some(Places::Home),
            Target::Desktop => Some(Places::Desktop),
            Target::Lock => Some(Places::Lock),
        }
    }

    /// Whether a video can show there: a desktop's lock screen and a
    /// phone's monitor have none.
    fn takes_video(self, mobile: bool) -> bool {
        match self {
            Target::Phone | Target::Home | Target::Desktop => true,
            Target::Lock => mobile,
            Target::Monitor => false,
        }
    }
}

/// What the wallpaper screens say before the pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Head {
    /// The desktop or the lock screen, side by side.
    Switch,
    /// The home and the lock screen as they look.
    Previews,
    /// What is on screen instead of the wallpaper kept.
    Status,
    /// The displays that do not show the desktop's picture.
    Own,
    /// The picture where it sits, and what moves it.
    Placement,
    /// "Pause live wallpaper under apps".
    Pause,
    Tabs,
}

/// What a wallpaper screen holds, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Head(Head),
    /// The tab's own row: the folder, adding a file, or the search.
    Lead,
    /// A row of pictures.
    Tiles(usize),
    /// A line under the pictures.
    Tail,
}

/// The piece at `ix` of a screen with `heads`, `rows` rows of pictures and
/// a line under them when `tail`, and where it sits in the tab's island.
fn piece(ix: usize, heads: &[Head], rows: usize, tail: bool) -> Option<(Piece, Segment)> {
    let Some(at) = ix.checked_sub(heads.len()) else {
        return Some((Piece::Head(heads[ix]), Segment::ALONE));
    };
    let count = 1 + rows + usize::from(tail);
    let piece = match at {
        0 => Piece::Lead,
        at if at <= rows => Piece::Tiles(at - 1),
        at if at < count => Piece::Tail,
        _ => return None,
    };
    Some((piece, Segment::at(at, count)))
}

/// A small whole copy of a picture and its size, for the previews.
pub(in crate::settings) type Small = (PathBuf, (u32, u32));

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

/// The name a video's tile and thumbnail go by.
fn video_key(file: &Path) -> String {
    format!("video:{}", file.display())
}

impl Settings {
    /// Which wallpaper `screen` changes.
    fn wallpaper_target(&self, screen: &Screen) -> Target {
        match screen {
            Screen::MonitorWallpapers => Target::Monitor,
            Screen::PlaceWallpaper { lock: true } => Target::Lock,
            Screen::PlaceWallpaper { lock: false } => Target::Home,
            _ if mobile() => Target::Phone,
            _ if self.wallpapers.lock_screen => Target::Lock,
            _ => Target::Desktop,
        }
    }

    /// The picture `target` shows and where it sits; None for a monitor
    /// that has gone.
    pub(super) fn wallpaper_of(&self, target: Target) -> Option<&Picture> {
        let shown = &self.wallpapers;
        match target {
            Target::Phone | Target::Home | Target::Desktop => Some(&shown.now.home),
            Target::Lock => Some(shown.now.lock_picture()),
            Target::Monitor => shown.monitor.as_ref(),
        }
    }

    /// Whether the video shows on `target`.
    fn video_on(&self, target: Target) -> bool {
        let shown = &self.wallpapers;
        match target {
            Target::Phone => shown.now.video.is_some(),
            Target::Home | Target::Desktop => shown.now.video_on_home(),
            Target::Lock => mobile() && shown.now.video_on_lock(),
            Target::Monitor => false,
        }
    }

    /// The screen the wallpapers are for, in pixels, wide by high: what
    /// Wallhaven's are at least, and the previews' and pictures' shape.
    fn wallpaper_screen(&self) -> (u32, u32) {
        let known = match (&self.wallpapers.output, &self.monitor) {
            (Some(_), Some(monitor)) => monitor.size,
            _ => self.window_pixels,
        };
        match known {
            (wide, high) if wide > 0 && high > 0 => known,
            _ => (1080, 2340),
        }
    }

    /// Whether the Videos tab shows for `target`.
    fn offers_videos(&self, target: Target) -> bool {
        self.wallpapers.plays && target.takes_video(mobile())
    }

    /// The tab `target`'s screen shows: the one picked, where it has it.
    fn wallpaper_tab(&self, target: Target) -> Tab {
        match self.wallpapers.tab {
            Tab::Videos if !self.offers_videos(target) => Tab::Local,
            tab => tab,
        }
    }

    /// Whether another program's moving wallpaper is on screen.
    fn another_live(&self) -> bool {
        let shown = &self.wallpapers;
        shown.now.video.is_none() && shown.status.as_ref().is_some_and(|apps| !apps.is_empty())
    }

    /// What comes before the pictures.
    fn wallpaper_heads(&self, target: Target) -> Vec<Head> {
        let mut heads = match target {
            Target::Phone => vec![Head::Previews],
            Target::Home => vec![Head::Placement],
            Target::Lock if mobile() => vec![Head::Placement],
            Target::Lock => vec![Head::Switch, Head::Placement],
            Target::Desktop if self.wallpapers.own.is_empty() => {
                vec![Head::Switch, Head::Status, Head::Placement]
            }
            Target::Desktop => vec![Head::Switch, Head::Status, Head::Own, Head::Placement],
            Target::Monitor => vec![Head::Status, Head::Placement],
        };
        // A phone says it only of another program's, which hides what the
        // previews show.
        if target == Target::Phone && self.another_live() {
            heads.push(Head::Status);
        }
        // The switch is with the videos; without their tab it stands alone,
        // for another program's.
        let pause = matches!(target, Target::Phone | Target::Desktop);
        let videos = self.offers_videos(target);
        if pause && !videos {
            heads.push(Head::Pause);
        }
        heads.push(Head::Tabs);
        if pause && videos && self.wallpaper_tab(target) == Tab::Videos {
            heads.push(Head::Pause);
        }
        heads
    }

    /// How many pictures the tab has, and whether a line follows them.
    fn wallpaper_tiles(&self, tab: Tab) -> (usize, bool) {
        let shown = &self.wallpapers;
        match tab {
            // Denial's own is always there; the folder's follow it.
            Tab::Local => (
                shown.choices.len(),
                shown.reading.is_none() && shown.choices.len() <= 1,
            ),
            Tab::Videos => (
                shown.videos.len(),
                shown.videos.is_empty() && shown.videos_read,
            ),
            Tab::Wallhaven => {
                let online = &shown.online;
                let waits = online.reading.is_some() || online.asked.is_some();
                (
                    online.found.len(),
                    online.failed.is_some() || online.more || online.found.is_empty() && waits,
                )
            }
        }
    }

    /// How many items the wallpaper screen `screen` has.
    pub(super) fn wallpapers_len(&self, screen: &Screen) -> usize {
        let target = self.wallpaper_target(screen);
        let (tiles, tail) = self.wallpaper_tiles(self.wallpaper_tab(target));
        self.wallpaper_heads(target).len() + 1 + grid_rows(tiles, COLUMNS) + usize::from(tail)
    }

    /// Item `ix` of the wallpaper screen `screen`, in a column `width` wide.
    pub(super) fn wallpapers_item(
        &self,
        screen: &Screen,
        ix: usize,
        width: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Item {
        let target = self.wallpaper_target(screen);
        let tab = self.wallpaper_tab(target);
        let heads = self.wallpaper_heads(target);
        let (tiles, tail) = self.wallpaper_tiles(tab);
        let Some((piece, segment)) = piece(ix, &heads, grid_rows(tiles, COLUMNS), tail) else {
            return Item::None;
        };
        let now = Instant::now();
        let (target_enter, tab_enter) = (&self.wallpapers.target_enter, &self.wallpapers.tab_enter);
        let switched = |item: Item| item.moved(target_enter.offset(now), target_enter.opacity(now));
        let turned = |item: Item| item.moved(tab_enter.offset(now), tab_enter.opacity(now));
        match piece {
            Piece::Head(head) => {
                let item = Item::apart(self.wallpaper_head(head, target, width, live, cx));
                match head {
                    Head::Status | Head::Own | Head::Placement => switched(item),
                    Head::Pause if tab == Tab::Videos => turned(item),
                    _ => item,
                }
            }
            Piece::Lead => {
                let row = match tab {
                    Tab::Local => self.folder_row(),
                    Tab::Videos => self.add_video_row(target, live, cx).into_any_element(),
                    Tab::Wallhaven => self.wallhaven_search(cx),
                };
                turned(Item::row(segment, None, row))
            }
            Piece::Tiles(row) => {
                let high = self.tile_height(width);
                let cells: Vec<AnyElement> = (row * COLUMNS..tiles.min((row + 1) * COLUMNS))
                    .map(|ix| match tab {
                        Tab::Local => self.picture_tile(ix, target, high, live, cx),
                        Tab::Videos => self.video_tile(ix, target, high, live, cx),
                        Tab::Wallhaven => self.wallhaven_tile(ix, target, high, live, cx),
                    })
                    .map(IntoElement::into_any_element)
                    .collect();
                // The hairline parts the first row from the row over it.
                let line = (row == 0 && tab != Tab::Wallhaven).then_some(0.0);
                let tiles = grid_row(COLUMNS, GAP, cells)
                    .px(px(PAD))
                    .pt(px(if row == 0 { PAD } else { GAP }))
                    .when(segment.last, |tiles| tiles.pb(px(PAD)));
                turned(Item::row(segment, line, tiles))
            }
            Piece::Tail => {
                let tail = match tab {
                    Tab::Local => self.note_line("Pictures you put in this folder show here"),
                    Tab::Videos => {
                        self.note_line("Videos in the wallpaper folder and in Videos show here")
                    }
                    Tab::Wallhaven => self.wallhaven_tail(live, cx),
                };
                turned(Item::row(segment, None, div().p(px(PAD)).child(tail)))
            }
        }
    }

    /// How high a picture is in the screen's shape, three to a row.
    pub(super) fn tile_height(&self, width: f32) -> f32 {
        let inner = width - 2.0 * (CONTENT_EDGE + PAD) - (COLUMNS - 1) as f32 * GAP;
        let (wide, high) = self.wallpaper_screen();
        inner / COLUMNS as f32 * high as f32 / wide as f32
    }

    /// Whether a pick is still on its way: the next waits for it.
    fn wallpaper_busy(&self) -> bool {
        self.wallpapers.online.downloading.is_some() || self.wallpapers.busy.is_some()
    }

    fn wallpaper_head(
        &self,
        head: Head,
        target: Target,
        width: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match head {
            Head::Switch => self
                .segmented(
                    &["Desktop", "Lock screen"],
                    usize::from(self.wallpapers.lock_screen),
                    live && !self.wallpaper_busy(),
                    cx,
                    Rc::new(|this, option, _, cx| this.pick_wallpaper_target(option == 1, cx)),
                )
                .into_any_element(),
            Head::Previews => self.previews_island(width, live, cx).into_any_element(),
            Head::Status => self.notice_row(self.wallpaper_status()).into_any_element(),
            Head::Own => self
                .notice_row(fill(
                    "{displays}: own wallpaper until you pick one here",
                    &[("displays", &self.wallpapers.own.join(", "))],
                ))
                .into_any_element(),
            Head::Placement => self.placement(target, width, live, cx).into_any_element(),
            Head::Pause => {
                let layer = if live { Layer::Shown } else { Layer::Leaving };
                let rows = catalog::find("style.pauseWallpaper")
                    .map(|item| self.setting(item, true, true, layer, cx));
                island(&self.look).children(rows).into_any_element()
            }
            Head::Tabs => {
                let videos = self.offers_videos(target);
                let tabs = self.segmented(
                    if videos { TABS } else { TABS_STILL },
                    self.wallpaper_tab(target).index(videos),
                    live,
                    cx,
                    Rc::new(move |this, option, _, cx| this.show_tab(Tab::at(option, videos), cx)),
                );
                div().pt(px(6.)).child(tabs).into_any_element()
            }
        }
    }

    /// What is on screen, as Denial says: the picture kept, or a program's.
    fn wallpaper_status(&self) -> SharedString {
        let Some(apps) = &self.wallpapers.status else {
            return "Wallpaper status unavailable".into();
        };
        if apps.is_empty() {
            return "Saved wallpaper".into();
        }
        let names: Vec<&str> = apps
            .iter()
            .map(String::as_str)
            .filter(|app| !app.is_empty())
            .collect();
        if names.is_empty() {
            return "Live / app-managed wallpaper active".into();
        }
        fill(
            "Live / app-managed wallpaper: {apps}",
            &[("apps", &names.join(", "))],
        )
        .into()
    }

    /// Shows `tab`'s pictures; Wallhaven is asked when first shown.
    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let old = self.wallpapers.tab;
        if old != tab {
            let later = tab.index(true) > old.index(true);
            self.wallpapers.tab = tab;
            self.wallpapers
                .tab_enter
                .slide(if later { 1.0 } else { -1.0 }, 24.0, 200, &self.look);
        }
        self.read_videos(cx);
        self.ask_wallhaven(false, cx);
        cx.notify();
    }

    /// Has the wallpaper screen open on the videos' tab, where there is one.
    pub(super) fn show_videos(&mut self) {
        self.wallpapers.tab = Tab::Videos;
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

    /// Whether a phone's lock screen shows just what home does.
    pub(super) fn lock_same_as_home(&self) -> bool {
        let now = &self.wallpapers.now;
        now.lock.is_none() && now.video_on_home() == now.video_on_lock()
    }

    /// The home and the lock screen side by side; a tap opens one alone.
    fn previews_island(&self, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let room = (width - 2.0 * (CONTENT_EDGE + PAD) - ROW_PAD) / 2.0;
        let places = [
            (Target::Home, "wallpaper-home", "Home screen"),
            (Target::Lock, "wallpaper-lock", "Lock screen"),
        ];
        island(&self.look)
            .flex()
            .justify_center()
            .gap(px(ROW_PAD))
            .p(px(PAD))
            .children(places.map(|(target, id, title)| {
                let lock = target == Target::Lock;
                let holds = if lock && self.lock_same_as_home() {
                    "Same as home"
                } else if self.video_on(target) {
                    "Video"
                } else {
                    "Picture"
                };
                let place = div()
                    .id(id)
                    .role(gpui::Role::Button)
                    .aria_label(say(title))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(self.tile_radius()))
                    .child(self.wallpaper_preview(target, room, PAIR_HEIGHT))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(say(title)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(solid(self.look.palette.secondary))
                            .child(say(holds)),
                    );
                self.live(place, live, cx, move |this, window, cx| {
                    this.open(Screen::PlaceWallpaper { lock }, window, cx)
                })
            }))
    }

    /// The corner of a picture inside an island.
    fn tile_radius(&self) -> f32 {
        (self.look.group_radius() - PAD).max(6.0)
    }

    /// `target`'s screen in small, at most `width` by `height`: its picture
    /// where it sits, the clock over the lock screen's, and a mark on a
    /// video, which covers the screen wherever its still was placed.
    fn wallpaper_preview(&self, target: Target, width: f32, height: f32) -> Div {
        let (wide, high) = self.wallpaper_screen();
        let aspect = wide as f32 / high as f32;
        let width = width.min(height * aspect).max(1.0);
        let height = width / aspect;
        let video = self.video_on(target);
        let picture = self.wallpaper_of(target).and_then(|picture| {
            let (file, size) = self.wallpapers.previews.get(&picture.resource)?;
            let placement = if video {
                Placement::default()
            } else {
                picture.placement
            };
            let [left, top, w, h] = placement.frame((width, height), *size);
            Some(
                img(file.clone())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Fill),
            )
        });
        // Against the screen's own size in lp, which its blur is for.
        let fit = width * self.scale / wide as f32;
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .rounded(px(self.tile_radius()))
            .overflow_hidden()
            .bg(control_fill(&self.look))
            .children(picture)
            .when(target == Target::Lock, |screen| {
                screen
                    .child(self.lock_veil(fit))
                    .child(self.lock_face_over((width / 200.0).min(1.0)))
            })
            .when(video, |screen| {
                screen.child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .bottom(px(6.))
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(color(0, 0.55))
                        .child(icon(Icon::Video, px(16.), solid(0xFFFFFF))),
                )
            })
    }

    /// The wallpaper where it sits and what places it: beside it when the
    /// column fits both, else under it. The sliders are not there for a
    /// phone's video, which fills the screen, nor for a lock screen that
    /// shows home's.
    fn placement(&self, target: Target, width: f32, live: bool, cx: &mut Context<Self>) -> Div {
        let desktop = matches!(target, Target::Desktop | Target::Monitor);
        let follows = target == Target::Lock && self.wallpapers.now.lock.is_none();
        let placed = !follows && (desktop || !self.video_on(target));
        let wide = width >= 600.0;
        let (room, tallest) = match (wide, placed) {
            (true, true) => ((width * 0.43).min(420.0), 260.0),
            (true, false) => (360.0, 260.0),
            (false, _) if mobile() && target != Target::Monitor => (width * 0.6, ALONE_HEIGHT),
            (false, _) => (150.0, f32::MAX),
        };
        let preview = div()
            .flex()
            .justify_center()
            .py(px(PAD))
            .child(self.wallpaper_preview(target, room, tallest));
        let buttons = self.placement_buttons(target, placed, live, cx);
        let mut controls = div()
            .flex_1()
            .min_w_0()
            .when(wide && placed, |controls| controls.max_w(px(470.0)));
        if placed {
            controls = controls.children(self.placement_sliders(target, live, cx));
        } else if self.video_on(target) {
            controls = controls.child(self.note_line("A video fills the screen"));
        }
        let controls = controls.when(!buttons.is_empty(), |controls| {
            controls.child(
                div()
                    .px(px(ROW_PAD))
                    .pb(px(ROW_PAD))
                    .child(self.buttons(buttons)),
            )
        });
        let panel = island(&self.look)
            .when(wide && placed, |panel| {
                panel
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .p(px(PAD))
            })
            .child(preview)
            .child(controls);
        if !desktop {
            return panel;
        }
        let status = &self.wallpapers.status;
        let label = if status.as_ref().is_some_and(|apps| !apps.is_empty()) {
            "Fallback wallpaper placement"
        } else {
            "Placement"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(denial_look::INSET))
            .child(self.chip_row(label))
            .child(panel)
    }

    fn placement_sliders(
        &self,
        target: Target,
        live: bool,
        cx: &mut Context<Self>,
    ) -> [Stateful<Div>; 3] {
        let placement = self
            .wallpaper_of(target)
            .map(|picture| picture.placement)
            .unwrap_or_default();
        let along = |at: f32| format!("{:.0}%", (at + 1.0) * 50.0);
        let mut row = |key: &'static str,
                       title: &'static str,
                       shown: String,
                       level: f32,
                       set: fn(&mut Placement, f32)| {
            self.slider_row(
                key,
                None,
                title,
                None,
                shown.into(),
                level,
                live,
                (false, false),
                cx,
                Rc::new(move |this, level, done, cx| {
                    if let Some(placement) = this.placement_mut(target) {
                        set(placement, level.clamp(0.0, 1.0));
                    }
                    cx.notify();
                    if done {
                        this.place_wallpaper(target, cx);
                    }
                }),
            )
        };
        [
            row(
                "wallpaper.zoom",
                "Zoom",
                format!("{:.0}%", placement.zoom * 100.0),
                (placement.zoom - 1.0) / (MAX_ZOOM - 1.0),
                |placement, level| placement.zoom = 1.0 + level * (MAX_ZOOM - 1.0),
            ),
            row(
                "wallpaper.x",
                "Left and right",
                along(placement.x),
                (placement.x + 1.0) / 2.0,
                |placement, level| placement.x = level * 2.0 - 1.0,
            ),
            row(
                "wallpaper.y",
                "Up and down",
                along(placement.y),
                (placement.y + 1.0) / 2.0,
                |placement, level| placement.y = level * 2.0 - 1.0,
            ),
        ]
    }

    /// Reset, for a picture that is `placed`, and for the lock screen the way
    /// back to showing home's.
    fn placement_buttons(
        &self,
        target: Target,
        placed: bool,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let mut buttons = Vec::new();
        if placed {
            let moved = self
                .wallpaper_of(target)
                .is_some_and(|picture| picture.placement != Placement::default());
            buttons.push(self.button(
                "wallpaper-reset",
                "Reset",
                Fill::Control,
                live && moved,
                cx,
                move |this, _, cx| {
                    if let Some(placement) = this.placement_mut(target) {
                        *placement = Placement::default();
                    }
                    this.place_wallpaper(target, cx);
                },
            ));
        }
        if target == Target::Lock {
            let (own, said) = if mobile() {
                let own = !self.lock_same_as_home();
                (
                    own,
                    if own {
                        "Same as home"
                    } else {
                        "Showing the same as home"
                    },
                )
            } else {
                let own = self.wallpapers.now.lock.is_some();
                let said = if own {
                    "Use desktop wallpaper"
                } else {
                    "Using desktop wallpaper"
                };
                (own, said)
            };
            buttons.push(self.button(
                "wallpaper-follow",
                said,
                Fill::Control,
                live && own && self.denial.document.is_some() && !self.wallpaper_busy(),
                cx,
                |this, _, cx| this.set_wallpaper(Wanted::LockFollowsHome, cx),
            ));
        }
        buttons
    }

    /// The placement a slider of `target` moves; None while the lock screen
    /// shows home's.
    fn placement_mut(&mut self, target: Target) -> Option<&mut Placement> {
        let shown = &mut self.wallpapers;
        let picture = match target {
            Target::Phone | Target::Home | Target::Desktop => Some(&mut shown.now.home),
            Target::Lock => shown.now.lock.as_mut(),
            Target::Monitor => shown.monitor.as_mut(),
        };
        picture.map(|picture| &mut picture.placement)
    }

    /// Keeps the placement the sliders have: the lock screen's own in
    /// Denial's settings, the others in the shell's file.
    fn place_wallpaper(&mut self, target: Target, cx: &mut Context<Self>) {
        cx.notify();
        let Some(placement) = self.placement_mut(target).copied() else {
            return;
        };
        if target == Target::Lock {
            return self.change(
                "Lock screen wallpaper",
                move |document| {
                    let kept = placement.kept();
                    crate::denial::put(document, "lockScreen.wallpaperPlacement", kept)
                },
                cx,
            );
        }
        let output = self.wallpapers.output.clone();
        cx.spawn(async move |this, cx| {
            let placed = cx
                .background_spawn(async move { state::place(placement, output.as_deref()) })
                .await;
            if let Err(error) = placed {
                let _ = this.update(cx, |view, cx| {
                    view.read_current();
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

    /// Reads what shows where, from the shell's file, Denial's settings and
    /// the player's. Not under a finger that places a picture, nor while one
    /// is being set, whose outcome shows already.
    pub(super) fn read_current(&mut self) {
        if self.sliding.is_some() || self.wallpapers.setting > 0 {
            return;
        }
        let shell = state::read();
        let nothing = serde_json::Value::Null;
        let document = self.denial.document.as_ref().unwrap_or(&nothing);
        self.wallpapers.now = Current::of(&shell, document, video::playing());
        self.wallpapers.monitor = self
            .monitor
            .as_ref()
            .map(|monitor| state::picture(&shell, Some(&monitor.name)));
        self.wallpapers.own = own(&shell);
    }

    /// Makes the previews' small copies of the pictures that show, and
    /// forgets the others'.
    pub(super) fn read_previews(&mut self, cx: &mut Context<Self>) {
        let wanted = self.wallpapers.resources();
        let previews = &mut self.wallpapers.previews;
        previews.retain(|resource, _| wanted.contains(resource));
        for resource in wanted {
            if self.wallpapers.previews.contains_key(&resource) {
                continue;
            }
            let Some(file) = wallpaper::file(&resource) else {
                continue;
            };
            cx.spawn(async move |this, cx| {
                let preview = cx
                    .background_spawn(async move { wallpaper::preview(&file) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    let shown = &mut view.wallpapers;
                    if let Some(preview) = preview
                        && shown.resources().contains(&resource)
                    {
                        shown.previews.insert(resource, preview);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Denial's settings changed: the wallpapers may have.
    pub(super) fn follow_lock_wallpaper(&mut self, cx: &mut Context<Self>) {
        if matches!(self.screen, Screen::AlwaysOn { .. }) {
            self.read_current();
        }
        if self.screen.shows_wallpapers() || self.screen.is_page("style") {
            self.read_current();
            self.read_previews(cx);
        }
    }

    /// The wallpaper folder, named.
    fn folder_row(&self) -> AnyElement {
        self.row(
            "wallpaper-folder",
            Some(Icon::Photos),
            "Wallpaper folder",
            Some(self.wallpapers.folder.clone()),
            (true, false),
        )
        .into_any_element()
    }

    /// One picture in the screen's shape, `high` lp: its thumbnail, or its
    /// name until that comes; ringed in the accent when it is `picked`, and
    /// dimmed under what is being `done` with it.
    fn wallpaper_tile(
        &self,
        id: String,
        thumb: Option<&PathBuf>,
        name: SharedString,
        picked: bool,
        high: f32,
        done: Option<SharedString>,
    ) -> Stateful<Div> {
        let picture: AnyElement = match thumb {
            Some(thumb) => img(thumb.clone())
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size_full()
                .p(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(solid(self.look.palette.secondary))
                .child(name)
                .into_any_element(),
        };
        div()
            .id(SharedString::from(id))
            .relative()
            .w_full()
            .h(px(high))
            .rounded(px(self.tile_radius()))
            .overflow_hidden()
            .bg(control_fill(&self.look))
            .when(picked, |tile| {
                tile.border(px(3.)).border_color(solid(self.look.accent))
            })
            .child(picture)
            .children(done.map(|done| {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color(self.look.palette.canvas, 0.6))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(done)
            }))
    }

    /// Whether `target` shows the picture `resource`, on any of its places.
    fn shows(&self, target: Target, resource: &str) -> bool {
        let shows = |target| {
            self.wallpaper_of(target)
                .is_some_and(|picture| picture.resource == resource)
        };
        shows(target) || target == Target::Phone && shows(Target::Lock)
    }

    /// `tile`, picked by a tap; one that shows already only where the tap
    /// asks for a place, or where a display shows another.
    fn tile_tap(
        &self,
        tile: Stateful<Div>,
        target: Target,
        picked: bool,
        live: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let again = match target {
            Target::Phone => true,
            Target::Desktop => !self.wallpapers.own.is_empty(),
            _ => false,
        };
        if live && !self.wallpaper_busy() && (!picked || again) {
            self.tappable(tile, cx, pick)
        } else {
            tile
        }
    }

    fn picture_tile(
        &self,
        ix: usize,
        target: Target,
        high: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let choice = &self.wallpapers.choices[ix];
        let resource = choice.resource.clone();
        // The lock screen that follows home shows the picture, but not as
        // its own: a tap makes it that.
        let follows = target == Target::Lock && self.wallpapers.now.lock.is_none();
        let picked = self.shows(target, &resource);
        let tile = self.wallpaper_tile(
            resource.clone(),
            self.wallpapers.thumbs.get(&resource),
            choice.name.clone().into(),
            picked,
            high,
            None,
        );
        self.tile_tap(
            tile,
            target,
            picked && !follows,
            live,
            cx,
            move |this, _, cx| this.pick_picture(resource.clone(), target, cx),
        )
    }

    fn video_tile(
        &self,
        ix: usize,
        target: Target,
        high: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let file = &self.wallpapers.videos[ix];
        let key = video_key(file);
        let picked = self.video_on(target) && self.wallpapers.now.video.as_ref() == Some(file);
        let name = file
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let done = self
            .wallpapers
            .busy
            .as_ref()
            .filter(|(busy, _)| busy == file)
            .map(|(_, done)| say(*done));
        let thumb = self.wallpapers.thumbs.get(&key);
        let tile = self.wallpaper_tile(key, thumb, name.into(), picked, high, done);
        let file = file.clone();
        self.tile_tap(tile, target, picked, live, cx, move |this, _, cx| {
            this.pick_video(file.clone(), target, cx)
        })
    }

    /// The row that takes a video from anywhere.
    fn add_video_row(&self, target: Target, live: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = self.row(
            "wallpaper-add-video",
            Some(Icon::Plus),
            "Add a file",
            Some("MP4, M4V or MOV".into()),
            (true, false),
        );
        self.live(
            row,
            live && !self.wallpaper_busy(),
            cx,
            move |this, _, cx| {
                this.choose_file("Choose a video", cx, move |this, file, cx| {
                    if video::is_video(&file) {
                        this.pick_video(file, target, cx)
                    } else {
                        this.note("Choose an MP4, M4V or MOV video", cx)
                    }
                })
            },
        )
    }

    /// Has the person choose one file, and hands it to `then`.
    pub(super) fn choose_file(
        &mut self,
        prompt: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(say(prompt)),
        });
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update(cx, |view, cx| match chosen {
                Ok(Ok(Some(files))) => {
                    if let Some(file) = files.into_iter().next() {
                        then(view, file, cx)
                    }
                }
                Ok(Ok(None)) => {}
                _ => view.note("Could not open the file picker", cx),
            });
        })
        .detach();
    }

    /// Wallhaven's search field.
    fn wallhaven_search(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("wallhaven-field")
            .flex()
            .px(px(PAD))
            .pt(px(PAD))
            .child(self.field(
                icon(Icon::Search, px(ICON), solid(self.look.palette.secondary)),
                &self.wallhaven_field,
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.wallhaven_field.focus_handle(cx), cx);
            }))
            .into_any_element()
    }

    fn wallhaven_tile(
        &self,
        ix: usize,
        target: Target,
        high: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let online = &self.wallpapers.online;
        let found = &online.found[ix];
        let picked = wallpaper::folder().is_some_and(|folder| {
            let file = wallhaven::file_in(&folder, found);
            self.shows(target, &wallpaper::resource(&file))
        });
        let share = online
            .downloading
            .as_ref()
            .filter(|(id, _)| *id == found.id)
            .map(|(_, share)| format!("{:.0}%", share * 100.0).into());
        let tile = self.wallpaper_tile(
            format!("wallhaven:{}", found.id),
            online.thumbs.get(&found.id),
            SharedString::default(),
            picked,
            high,
            share,
        );
        let found = found.clone();
        self.tile_tap(tile, target, picked, live, cx, move |this, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.pick_wallhaven(found.clone(), target, cx)
        })
    }

    /// Under Wallhaven's pictures: More, or why none came.
    fn wallhaven_tail(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let online = &self.wallpapers.online;
        let reading = online.reading.is_some();
        if let Some(why) = &online.failed {
            return div()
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
                )]));
        }
        if online.found.is_empty() {
            return self.note_line(if reading {
                "Looking…"
            } else {
                "Nothing found"
            });
        }
        self.buttons([self.button(
            "wallhaven-more",
            if reading { "Looking…" } else { "More" },
            Fill::Control,
            live && !reading,
            cx,
            |this, _, cx| this.read_wallhaven(false, cx),
        )])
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
        self.wallpapers.output = output;
        self.wallpapers.plays = video::installed();
        self.wallpapers.folder = folder_name();
        self.read_current();
        self.read_previews(cx);
        self.ask_wallhaven(moved, cx);
        if self.wallpapers.reading.is_some() {
            return;
        }
        self.wallpapers.reading = Some(cx.spawn(async move |this, cx| {
            let choices = cx.background_spawn(async { wallpaper::choices() }).await;
            let listed = this.update(cx, |view, cx| {
                let shown = &mut view.wallpapers;
                let wanted: Vec<Choice> = choices
                    .iter()
                    .filter(|choice| !shown.thumbs.contains_key(&choice.resource))
                    .cloned()
                    .collect();
                if shown.choices != choices {
                    shown.choices = choices;
                    cx.notify();
                }
                wanted
            });
            let Ok(wanted) = listed else {
                return;
            };
            for choice in wanted {
                let Some(file) = choice.file else {
                    continue;
                };
                let thumb = cx
                    .background_spawn(async move { wallpaper::thumbnail(&file) })
                    .await;
                if this
                    .update(cx, |view, cx| view.take_thumb(choice.resource, thumb, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.reading = None;
                cx.notify();
            });
        }));
    }

    fn take_thumb(&mut self, of: String, thumb: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(thumb) = thumb {
            self.wallpapers.thumbs.insert(of, thumb);
            cx.notify();
        }
    }

    /// Lists the videos while their tab shows, with the pictures there are
    /// of them; it stops with the screen. The player is not asked for more:
    /// each still wakes the video decoder.
    pub(super) fn read_videos(&mut self, cx: &mut Context<Self>) {
        let target = self.wallpaper_target(&self.screen);
        if !self.screen.shows_wallpapers() || self.wallpaper_tab(target) != Tab::Videos {
            self.wallpapers.reading_videos = None;
            return;
        }
        if self.wallpapers.reading_videos.is_some() {
            return;
        }
        let playing = self.wallpapers.now.video.clone();
        self.wallpapers.reading_videos = Some(cx.spawn(async move |this, cx| {
            let videos = cx
                .background_spawn(async move { wallpaper::videos(playing.as_deref()) })
                .await;
            let listed = this.update(cx, |view, cx| {
                let shown = &mut view.wallpapers;
                let wanted: Vec<PathBuf> = videos
                    .iter()
                    .filter(|file| !shown.thumbs.contains_key(&video_key(file)))
                    .cloned()
                    .collect();
                if shown.videos != videos || !shown.videos_read {
                    shown.videos = videos;
                    shown.videos_read = true;
                    cx.notify();
                }
                wanted
            });
            let Ok(wanted) = listed else {
                return;
            };
            for file in wanted {
                let key = video_key(&file);
                let thumb = cx
                    .background_spawn(async move { wallpaper::video_thumbnail(&file) })
                    .await;
                if this
                    .update(cx, |view, cx| view.take_thumb(key, thumb, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |view, _| view.wallpapers.reading_videos = None);
        }));
    }

    pub(super) fn follow_wallpaper_status(&mut self, cx: &mut Context<Self>) {
        self.wallpapers.status = None;
        self.wallpapers.status_task = None;
        if !self.screen.shows_wallpapers() {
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
        self.read_current();
        self.read_previews(cx);
        self.read_videos(cx);
        cx.notify();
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

    /// Asks where a wallpaper goes, then does `then` with the answer.
    fn ask_places(
        &mut self,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, Places, &mut Context<Self>) + 'static,
    ) {
        const PLACES: [Places; 3] = [Places::Home, Places::Lock, Places::Both];
        self.show(
            Dialog::Pick {
                title: "Set as wallpaper".into(),
                options: vec!["Home screen".into(), "Lock screen".into(), "Both".into()],
                picked: PLACES.len(),
                pick: Rc::new(move |this, ix, _, cx| then(this, PLACES[ix], cx)),
            },
            cx,
        );
    }

    fn pick_picture(&mut self, resource: String, target: Target, cx: &mut Context<Self>) {
        if target == Target::Monitor {
            return self.set_monitor_wallpaper(resource, cx);
        }
        if let Some(places) = target.places() {
            return self.set_wallpaper(Wanted::Show(Want::Picture(resource), places), cx);
        }
        self.ask_places(cx, move |this, places, cx| {
            this.set_wallpaper(Wanted::Show(Want::Picture(resource.clone()), places), cx)
        });
    }

    /// Takes `file`'s still, which says whether the player can play it, then
    /// sets it or asks where it goes.
    fn pick_video(&mut self, file: PathBuf, target: Target, cx: &mut Context<Self>) {
        self.wallpapers.busy = Some((file.clone(), "Checking…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let taken = file.clone();
            let still = cx
                .background_spawn(async move { video::still(&taken) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.busy = None;
                cx.notify();
                if let Err(why) = still {
                    return view.note(say(why), cx);
                }
                view.read_videos(cx);
                if let Some(places) = target.places() {
                    return view.set_wallpaper(Wanted::Show(Want::Video(file), places), cx);
                }
                // Asked on the screen it was picked on, and no other.
                if view.screen == Screen::Wallpapers {
                    view.ask_places(cx, move |this, places, cx| {
                        this.set_wallpaper(Wanted::Show(Want::Video(file.clone()), places), cx)
                    });
                }
            });
        })
        .detach();
    }

    /// Asks where `found` goes where that is to be asked, then downloads it
    /// into the wallpaper folder and shows it there.
    fn pick_wallhaven(&mut self, found: Found, target: Target, cx: &mut Context<Self>) {
        if target == Target::Phone {
            return self.ask_places(cx, move |this, places, cx| {
                this.download_wallhaven(found.clone(), Some(places), cx)
            });
        }
        self.download_wallhaven(found, target.places(), cx)
    }

    /// Downloads `found`, then shows it on `places`, or on the monitor.
    fn download_wallhaven(&mut self, found: Found, places: Option<Places>, cx: &mut Context<Self>) {
        let Some(folder) = wallpaper::folder() else {
            return self.note("No wallpaper folder", cx);
        };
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
                cx.notify();
                match file {
                    Ok(file) => view.take_download(file, places, cx),
                    Err(why) => view.note(
                        fill("Could not download the wallpaper: {why}", &[("why", &why)]),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn take_download(&mut self, file: PathBuf, places: Option<Places>, cx: &mut Context<Self>) {
        let resource = wallpaper::resource(&file);
        let choices = &mut self.wallpapers.choices;
        if !choices.iter().any(|choice| choice.resource == resource) {
            choices.push(Choice {
                name: wallpaper::name(&resource),
                resource: resource.clone(),
                file: Some(file),
            });
        }
        match places {
            Some(places) => self.set_wallpaper(Wanted::Show(Want::Picture(resource), places), cx),
            None => self.set_monitor_wallpaper(resource, cx),
        }
    }

    /// Shows a picture on the monitor beside the phone alone.
    fn set_monitor_wallpaper(&mut self, resource: String, cx: &mut Context<Self>) {
        let Some(output) = self.monitor.as_ref().map(|monitor| monitor.name.clone()) else {
            return;
        };
        self.wallpapers.monitor = Some(Picture::new(resource.clone()));
        self.read_previews(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move { state::set_monitor(&resource, &output) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.wallpaper_set(set.map_err(|error| error.to_string()), cx)
            });
        })
        .detach();
    }

    /// Does what is wanted, off the main thread. A picture shows in the
    /// previews at once; a video once its still is made.
    pub(super) fn set_wallpaper(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let pick = match &wanted {
            Wanted::LockFollowsHome => Some(Pick::LockFollowsHome),
            Wanted::Show(Want::Picture(resource), places) => {
                Some(Pick::Picture(resource.clone(), *places))
            }
            Wanted::Show(Want::Video(file), _) => {
                self.wallpapers.busy = Some((file.clone(), "Setting…"));
                None
            }
        };
        if let Some(pick) = pick {
            let now = &self.wallpapers.now;
            self.wallpapers.now = plan::plan(now, &pick).after(now);
            self.read_previews(cx);
        }
        self.wallpapers.setting += 1;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move { denial_wallpaper::set(wanted) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.wallpapers.busy = None;
                view.wallpapers.setting -= 1;
                let set = set.map(|now| {
                    // Else the next pick's outcome is on its way.
                    if view.wallpapers.setting == 0 {
                        view.wallpapers.now = now;
                        view.wallpapers.own = own(&state::read());
                    }
                });
                view.wallpaper_set(set, cx)
            });
        })
        .detach();
    }

    fn wallpaper_set(&mut self, set: Result<(), String>, cx: &mut Context<Self>) {
        let said = match set {
            Ok(()) => "Wallpaper set".to_owned(),
            Err(why) => {
                self.read_current();
                fill("Could not set the wallpaper: {why}", &[("why", &say(why))])
            }
        };
        self.read_previews(cx);
        self.note(said, cx);
    }
}

impl super::Wallpapers {
    /// The pictures that show, on every screen.
    fn resources(&self) -> Vec<String> {
        [
            Some(&self.now.home),
            self.now.lock.as_ref(),
            self.monitor.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|picture| picture.resource.clone())
        .collect()
    }
}

/// The displays that show a picture of their own, as the shell's file says.
fn own(shell: &serde_json::Value) -> Vec<String> {
    state::own(shell).map(str::to_owned).collect()
}

/// The wallpaper folder, the home folder in it as `~`.
fn folder_name() -> SharedString {
    let Some(folder) = wallpaper::folder() else {
        return SharedString::default();
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let inside = home
        .as_deref()
        .and_then(|home| folder.strip_prefix(home).ok());
    match inside {
        Some(inside) => format!("~/{}", inside.display()),
        None => folder.display().to_string(),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screens_pieces_come_in_order() {
        let heads = [Head::Previews, Head::Tabs];
        let at = |ix| piece(ix, &heads, 2, true);
        assert_eq!(at(0), Some((Piece::Head(Head::Previews), Segment::ALONE)));
        assert_eq!(at(2), Some((Piece::Lead, Segment::at(0, 4))));
        assert_eq!(at(4), Some((Piece::Tiles(1), Segment::at(2, 4))));
        assert_eq!(at(5), Some((Piece::Tail, Segment::at(3, 4))));
        assert_eq!(at(6), None);
        // With nothing under the pictures the last row ends the island.
        assert_eq!(
            piece(3, &heads, 1, false),
            Some((Piece::Tiles(0), Segment::at(1, 2)))
        );
    }

    #[test]
    fn tabs_keep_their_places() {
        for videos in [true, false] {
            let tabs = if videos { TABS } else { TABS_STILL };
            for index in 0..tabs.len() {
                assert_eq!(Tab::at(index, videos).index(videos), index);
            }
        }
    }

    #[test]
    fn only_a_phones_lock_screen_takes_a_video() {
        assert!(Target::Lock.takes_video(true));
        assert!(!Target::Lock.takes_video(false));
        assert!(Target::Desktop.takes_video(false));
        assert!(!Target::Monitor.takes_video(true));
    }
}
