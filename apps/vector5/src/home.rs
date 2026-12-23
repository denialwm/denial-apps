//! The home's shortcuts, as large as they are used and as small as they are
//! in an empty tab's card, with every size of the zoom between the two.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use denial_look::mobile::CONTENT_EDGE;
use denial_look::motion as look_motion;
use denial_look::{Appearance, Look, PRESSED_FILL, lerp, lerp_rgb, springs, stagger};
use denial_look_gpui::{Icon, color, control_radius, icon, island, motion, say, solid};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, BoxShadow, Context, Div, FontWeight, Hsla, Image,
    ImageFormat, MouseButton, Pixels, Point, Window, canvas, div, img, point, prelude::*, px, size,
};

use crate::hover::{HOVER, follows, glows, over};
use crate::sites::{MOST, Site};
use crate::smooth::Smooth;

/// A shortcut's tile.
const TILE: f32 = 56.0;
const COLUMNS: u16 = 4;
/// The home's widest, for a window turned to landscape.
pub const COLUMN: f32 = 560.0;
/// A line of its small text.
const LINE: f32 = 19.0;
/// What is on a computer's home comes one after the other, within this.
pub const ARRIVES: u64 = 620;
const STEP: u64 = 28;
/// A tile there, its place, and how much it grows and rises under the pointer.
const DESK_TILE: f32 = 60.0;
const DESK_PLACE: f32 = 104.0;
const GROWS: f32 = 7.0;
const RISES: f32 = 4.0;

/// How many tiles there are: a shortcut's each, and one to add another.
pub fn places(sites: &[Site]) -> usize {
    sites.len() + usize::from(sites.len() < MOST)
}

/// The picture on a tile: the site's icon or the first letter of its name, or a
/// plus on the one that adds another. `largest` is the largest it gets.
fn picture(look: &Look, site: Option<&Site>, side: f32, largest: f32, radius: Pixels) -> Div {
    let foreground = look.palette.foreground;
    let tile = div()
        .flex_none()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius);
    let Some(site) = site else {
        return tile.bg(color(foreground, 0.09)).child(icon(
            Icon::Plus,
            px(side * 0.4),
            solid(look.palette.secondary),
        ));
    };
    if let Some(own) = &site.icon {
        let inner = if own.inset { side * 0.68 } else { side };
        return tile.bg(gpui::white()).child(Smooth {
            image: own.image.clone(),
            side: px(inner),
            largest: px(inner / side * largest),
            radius,
        });
    }
    let letter: String = site.name.chars().take(1).collect();
    tile.bg(color(foreground, 0.16))
        .text_size(px(side * 0.45))
        .line_height(px(side * 0.6))
        .font_weight(FontWeight::SEMIBOLD)
        .child(gpui::SharedString::from(letter.to_uppercase()))
}

/// The island of shortcuts at `scale`, its text as clear as `labels` says:
/// text keeps its size, since each size would be drawn anew, and leaves
/// instead. `tile` makes each tile what it is to a finger, the one after the
/// last being to add another.
pub fn shortcuts(
    look: &Look,
    sites: &[Site],
    scale: f32,
    labels: f32,
    mut tile: impl FnMut(Div, usize) -> AnyElement,
) -> Div {
    let at = |side: f32| px(side * scale);
    let radius = control_radius(look) * scale;
    let text = |words: gpui::SharedString| {
        div()
            .h(at(LINE))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_size(px(12.))
            .line_height(px(LINE))
            .when(labels > 0.0, |line| line.opacity(labels).child(words))
    };
    let tiles: Vec<_> = (0..places(sites))
        .map(|index| {
            let site = sites.get(index);
            let face = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(at(6.))
                .py(at(8.))
                .rounded(radius)
                .child(picture(look, site, TILE * scale, TILE, radius))
                .child(match site {
                    // A long name ends where its tile does.
                    Some(site) => div()
                        .w_full()
                        .px(at(2.))
                        .child(text(site.name.clone()).truncate().text_center().block()),
                    None => text(say("Add")).justify_center(),
                });
            tile(face, index)
        })
        .collect();
    island(look)
        .w_full()
        .rounded(px(look.group_radius() * scale))
        .p(at(16.))
        .pb(at(10.))
        .flex()
        .flex_col()
        .gap(at(8.))
        .child(
            text(say("Shortcuts").to_uppercase().into())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(look.accent_text)),
        )
        .child(div().grid().grid_cols(COLUMNS).gap(at(4.)).children(tiles))
}

/// The home as it looks where `place` puts it: `page` is its place at full
/// size, below the bar, `gap` over its first island, and it is drawn as much smaller as `place` is
/// narrower.
pub fn small(
    look: Rc<Look>,
    sites: Rc<[Site]>,
    page: gpui::Size<Pixels>,
    gap: f32,
    labels: f32,
    place: impl FnOnce(Bounds<Pixels>) -> Bounds<Pixels> + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let place = place(bounds);
            let scale = place.size.width / page.width;
            let across = (f32::from(page.width) - 2.0 * CONTENT_EDGE).min(COLUMN) * scale;
            let mut home = div()
                .w(px(across))
                .child(shortcuts(&look, &sites, scale, labels, |tile, _| {
                    tile.into_any_element()
                }))
                .into_any_element();
            let left = (place.size.width - px(across)) / 2.;
            let top = px(gap * scale);
            home.prepaint_as_root(
                place.origin + point(left, top),
                size(
                    AvailableSpace::Definite(px(across)),
                    AvailableSpace::MinContent,
                ),
                window,
                cx,
            );
            home
        },
        |_, mut home, window, cx| home.paint(window, cx),
    )
}

/// When the thing at `index` on a computer's home starts to come, and how long
/// it takes.
pub fn arrival(index: usize) -> (u64, u64) {
    (stagger(0, STEP, index), look_motion::LAUNCH)
}

/// Vector5's own mark, or a private tab's.
pub fn mark(look: &Look, private: bool) -> Div {
    thread_local! {
        static ICON: Arc<Image> = Arc::new(Image::from_bytes(
            ImageFormat::PNG,
            include_bytes!("../org.denialwm.Vector5.png").to_vec(),
        ));
    }
    let picture = if private {
        icon(Icon::Private, px(64.), solid(look.accent_text)).into_any_element()
    } else {
        img(ICON.with(Arc::clone)).size(px(76.)).into_any_element()
    };
    let name = if private {
        say("Private tab")
    } else {
        "Vector5".into()
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .child(picture)
        .child(
            div()
                .text_size(px(25.))
                .line_height(px(32.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
}

/// What a menu or a list over a page is filled with, a little lighter than
/// black so that its edge and what the pointer is on stand out.
pub fn sheet_fill(look: &Look) -> Hsla {
    let palette = &look.palette;
    match look.appearance {
        Appearance::Dark => color(lerp_rgb(palette.canvas, look.accent_text, 0.05), 0.98),
        Appearance::Light => color(palette.raised, 0.98),
    }
}

/// Between two tiles on a computer's home.
const DESK_GAP: f32 = 6.0;
const DESK_HIGH: f32 = DESK_PLACE + 14.0;
/// The most of them side by side.
const DESK_COLUMNS: usize = 9;

/// Where the tiles are on a computer's home: in rows, each in the middle.
#[derive(Clone, Copy)]
pub struct Grid {
    columns: usize,
    count: usize,
}

impl Grid {
    /// `count` tiles where there is room `across`.
    pub fn new(count: usize, across: f32) -> Self {
        let fit = ((across + DESK_GAP) / (DESK_PLACE + DESK_GAP)) as usize;
        // Rows of about the same length, not a full one over a single tile.
        let rows = count.div_ceil(fit.clamp(1, DESK_COLUMNS));
        Self {
            columns: count.div_ceil(rows.max(1)).max(1),
            count,
        }
    }

    pub fn width(&self) -> f32 {
        self.columns as f32 * (DESK_PLACE + DESK_GAP)
    }

    pub fn height(&self) -> f32 {
        self.count.div_ceil(self.columns) as f32 * (DESK_HIGH + DESK_GAP)
    }

    /// How far the first of a row is from the left.
    fn start(&self, row: usize) -> f32 {
        let in_row = self
            .count
            .saturating_sub(row * self.columns)
            .min(self.columns);
        (self.columns - in_row) as f32 / 2.0 * (DESK_PLACE + DESK_GAP)
    }

    /// Where a tile is.
    fn place(&self, index: usize) -> (f32, f32) {
        let (row, column) = (index / self.columns, index % self.columns);
        (
            self.start(row) + column as f32 * (DESK_PLACE + DESK_GAP) + DESK_GAP / 2.0,
            row as f32 * (DESK_HIGH + DESK_GAP),
        )
    }

    /// The tile whose place a point is in, or the nearest of its row.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let rows = self.count.div_ceil(self.columns);
        let row = ((y / (DESK_HIGH + DESK_GAP)).max(0.0) as usize).min(rows.saturating_sub(1));
        let column = ((x - self.start(row)) / (DESK_PLACE + DESK_GAP)).max(0.0) as usize;
        (row * self.columns + column.min(self.columns - 1)).min(self.count.saturating_sub(1))
    }
}

/// The shortcut that is dragged, by its key.
pub struct Dragged(pub u64);

/// What the pointer has of it.
struct Ghost {
    look: Rc<Look>,
    site: Site,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let side = DESK_TILE + GROWS;
        div()
            .w(px(DESK_PLACE))
            .h(px(DESK_PLACE - 18.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                picture(
                    &self.look,
                    Some(&self.site),
                    side,
                    side,
                    desk_radius(&self.look, side),
                )
                .shadow(tile_shadow(1.0)),
            )
    }
}

fn desk_radius(look: &Look, side: f32) -> Pixels {
    px(f32::from(control_radius(look)).max(side * 0.24))
}

fn tile_shadow(at: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(0x000000, lerp(0.16, 0.38, at)),
        offset: point(px(0.), px(lerp(2.0, 8.0, at))),
        blur_radius: px(lerp(6.0, 20.0, at)),
        spread_radius: px(0.),
        inset: false,
    }]
}

type Does = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// A shortcut on a computer's home, or what adds one: it rises and grows under
/// the pointer, and slides to its place when that is another.
#[derive(IntoElement)]
pub struct DeskTile {
    pub look: Rc<Look>,
    /// None: it adds one.
    pub site: Option<Site>,
    pub index: usize,
    pub grid: Grid,
    /// How far it is there: it comes from below.
    pub come: f32,
    /// The pointer has it.
    pub held: bool,
    pub opens: Does,
    /// Brings its menu up.
    pub asks: Does,
}

impl RenderOnce for DeskTile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = &self.look;
        let site = self.site.as_ref();
        let key = site.map_or(0, |site| site.key);
        window.with_id(("site", key), |window| {
            let (state, at) = over(look, window, cx);
            let (x, y) = self.grid.place(self.index);
            let slides = window.use_keyed_state("place", cx, |_, _| {
                [x, y].map(|to| look.spring(springs::SNAPPY, to))
            });
            let ([left, top], moving) = slides.update(cx, |slides, _| {
                let now = Instant::now();
                let at = [(0, x), (1, y)].map(|(axis, to)| {
                    if slides[axis].target() != to {
                        slides[axis].set_target(to, now);
                    }
                    slides[axis].advance(now)
                });
                (at, slides.iter().any(|slide| !slide.at_rest()))
            });
            motion::drive(window, moving);
            let foreground = look.palette.foreground;
            let side = DESK_TILE + GROWS * at;
            let face = picture(look, site, side, DESK_TILE + GROWS, desk_radius(look, side))
                .when(site.is_some(), |face| face.shadow(tile_shadow(at)));
            // A name stands on the bare backing, which in light lets a dark
            // wallpaper through: the secondary color is lost on that.
            let text = match look.appearance {
                Appearance::Dark => lerp_rgb(look.palette.secondary, foreground, at),
                Appearance::Light => foreground,
            };
            let (opens, asks) = (self.opens, self.asks);
            let menu = site.map(|_| {
                let asks = asks.clone();
                div()
                    .id("menu")
                    .absolute()
                    .top(px(2.))
                    .right(px(1.))
                    .w(px(17.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .opacity(at)
                    .map(|button| glows(button, look))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        asks(window.mouse_position(), window, cx)
                    })
                    .child(icon(Icon::MoreVertical, px(15.), solid(foreground)))
            });
            let name = site.map_or_else(|| say("Add shortcut"), |site| site.name.clone());
            let tile = div()
                .id(("site", key))
                .absolute()
                .left(px(left))
                .top(px(top + (1.0 - self.come) * look_motion::LAUNCH_RISE))
                .opacity(self.come * if self.held { 0.25 } else { 1.0 })
                .w(px(DESK_PLACE))
                .h(px(DESK_HIGH))
                .flex()
                .flex_col()
                .items_center()
                .rounded(control_radius(look))
                .bg(color(foreground, HOVER * 0.7 * at))
                .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
                .cursor_pointer()
                // The address keeps the keyboard while one is dragged.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |event, window, cx| opens(event.position(), window, cx))
                .child(
                    // The picture grows in a place that does not.
                    div()
                        .h(px(DESK_PLACE - 18.0))
                        .flex()
                        .items_center()
                        .relative()
                        .top(px(-RISES * at))
                        .child(face),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(6.))
                        .text_center()
                        .truncate()
                        .text_size(px(13.))
                        .line_height(px(LINE))
                        .text_color(solid(text))
                        .child(name),
                )
                .children(menu)
                .when_some(self.site.clone(), |tile, site| {
                    let look = self.look.clone();
                    tile.on_aux_click(move |event, window, cx| {
                        if event.is_right_click() {
                            asks(event.position(), window, cx);
                        }
                    })
                    .on_drag(Dragged(site.key), move |_, _, _, cx| {
                        let (look, site) = (look.clone(), site.clone());
                        cx.new(|_| Ghost { look, site })
                    })
                });
            follows(tile, state)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_is_found_where_it_is() {
        // Six, and five in the middle of the second row.
        let grid = Grid::new(11, 1200.0);
        assert_eq!(grid.columns, 6);
        for index in 0..11 {
            let (x, y) = grid.place(index);
            assert_eq!(grid.at(x + 50.0, y + 50.0), index);
        }
        assert_eq!(grid.at(-500.0, -500.0), 0);
        assert_eq!(grid.at(5000.0, 5000.0), 10);
        assert_eq!(Grid::new(3, 10.0).at(20.0, 5000.0), 2);
    }
}
