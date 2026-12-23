//! The home's suggestions, as large as they are used and as small as they are
//! in an empty tab's card, with every size of the zoom between the two.

use std::rc::Rc;
use std::sync::Arc;

use denial_look::mobile::CONTENT_EDGE;
use denial_look::{Appearance, Look, PRESSED_FILL, lerp, lerp_rgb, motion, stagger};
use denial_look_gpui::{Icon, color, control_radius, icon, island, say, solid};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, BoxShadow, ClickEvent, Div, FontWeight, Hsla, Image,
    ImageFormat, Pixels, Window, canvas, div, img, point, prelude::*, px, size,
};

use crate::hover::{HOVER, follows, over};

/// A suggestion's tile.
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

pub struct Site {
    pub name: &'static str,
    pub url: &'static str,
    pub icon: Arc<Image>,
    /// The icon is a shape of its own, not a whole tile.
    pub inset: bool,
}

impl Site {
    /// Whether a tab at `host` is at this site.
    pub fn is_at(&self, host: &str) -> bool {
        fn own(host: &str) -> &str {
            let host = host.strip_prefix("m.").unwrap_or(host);
            host.strip_prefix("www.").unwrap_or(host)
        }
        let site = self
            .url
            .strip_prefix("https://")
            .unwrap_or(self.url)
            .trim_end_matches('/');
        own(host) == own(site)
    }
}

pub fn sites() -> Rc<[Site]> {
    macro_rules! site {
        ($name:literal, $url:literal, $file:literal, $inset:literal) => {
            Site {
                name: $name,
                url: $url,
                icon: Arc::new(Image::from_bytes(
                    ImageFormat::PNG,
                    include_bytes!(concat!("../sites/", $file, ".png")).to_vec(),
                )),
                inset: $inset,
            }
        };
    }
    Rc::new([
        site!("Google", "https://www.google.com/", "google", false),
        site!("YouTube", "https://m.youtube.com/", "youtube", false),
        site!(
            "Wikipedia",
            "https://www.wikipedia.org/",
            "wikipedia",
            false
        ),
        site!("Reddit", "https://www.reddit.com/", "reddit", true),
        site!("DuckDuckGo", "https://duckduckgo.com/", "duckduckgo", true),
        site!("Amazon", "https://www.amazon.com/", "amazon", false),
        site!("Facebook", "https://m.facebook.com/", "facebook", true),
        site!("eBay", "https://www.ebay.com/", "ebay", false),
    ])
}

/// The island of suggestions at `scale`, its text as clear as `labels` says:
/// text keeps its size, since each size would be drawn anew, and leaves
/// instead. `tile` makes each tile what it is to a finger.
pub fn suggestions(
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
    let tiles: Vec<_> = sites
        .iter()
        .enumerate()
        .map(|(index, site)| {
            let side = if site.inset { TILE - 18.0 } else { TILE };
            let face = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(at(6.))
                .py(at(8.))
                .rounded(radius)
                .child(
                    div()
                        .size(at(TILE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(radius)
                        .bg(gpui::white())
                        .child(img(site.icon.clone()).size(at(side)).rounded(radius)),
                )
                .child(text(site.name.into()).justify_center());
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
            text(say("Suggestions").to_uppercase().into())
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
                .child(suggestions(&look, &sites, scale, labels, |tile, _| {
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
    (stagger(0, STEP, index), motion::LAUNCH)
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

type Opens = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A suggestion on a computer's home: it rises and grows under the pointer.
#[derive(IntoElement)]
pub struct DeskTile {
    look: Rc<Look>,
    sites: Rc<[Site]>,
    index: usize,
    /// How far it is there: it comes from below.
    come: f32,
    opens: Option<Opens>,
}

impl DeskTile {
    pub fn new(look: Rc<Look>, sites: Rc<[Site]>, index: usize, come: f32) -> Self {
        Self {
            look,
            sites,
            index,
            come,
            opens: None,
        }
    }

    pub fn on_click(
        mut self,
        opens: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.opens = Some(Box::new(opens));
        self
    }
}

impl RenderOnce for DeskTile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = &self.look;
        let site = &self.sites[self.index];
        window.with_id(("site", self.index), |window| {
            let (state, at) = over(look, window, cx);
            let foreground = look.palette.foreground;
            let side = DESK_TILE + GROWS * at;
            let inner = if site.inset { side * 0.68 } else { side };
            let radius = px(f32::from(control_radius(look)).max(side * 0.24));
            let picture = div()
                .size(px(side))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .bg(gpui::white())
                .shadow(vec![BoxShadow {
                    color: color(0x000000, lerp(0.16, 0.38, at)),
                    offset: point(px(0.), px(lerp(2.0, 8.0, at))),
                    blur_radius: px(lerp(6.0, 20.0, at)),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .child(img(site.icon.clone()).size(px(inner)).rounded(radius));
            // A name stands on the bare backing, which in light lets a dark
            // wallpaper through: the secondary color is lost on that.
            let text = match look.appearance {
                Appearance::Dark => lerp_rgb(look.palette.secondary, foreground, at),
                Appearance::Light => foreground,
            };
            let tile = div()
                .id(("site", self.index))
                .relative()
                .top(px((1.0 - self.come) * motion::LAUNCH_RISE))
                .opacity(self.come)
                .w(px(DESK_PLACE))
                .h(px(DESK_PLACE + 14.0))
                .flex()
                .flex_col()
                .items_center()
                .rounded(control_radius(look))
                .bg(color(foreground, HOVER * 0.7 * at))
                .active(move |style| style.bg(color(foreground, PRESSED_FILL)))
                .cursor_pointer()
                .child(
                    // The picture grows in a place that does not.
                    div()
                        .h(px(DESK_PLACE - 18.0))
                        .flex()
                        .items_center()
                        .relative()
                        .top(px(-RISES * at))
                        .child(picture),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(LINE))
                        .text_color(solid(text))
                        .child(site.name),
                )
                .when_some(self.opens, |tile, opens| tile.on_click(opens));
            follows(tile, state)
        })
    }
}
