//! The home's suggestions, as large as they are used and as small as they are
//! in an empty tab's card, with every size of the zoom between the two.

use std::rc::Rc;
use std::sync::Arc;

use denial_look::mobile::CONTENT_EDGE;
use denial_look::{Look, mobile::ISLAND_GAP};
use denial_look_gpui::{control_radius, island, say, solid};
use gpui::{
    AnyElement, AvailableSpace, Bounds, Div, FontWeight, Image, ImageFormat, Pixels, canvas, div,
    img, point, prelude::*, px, size,
};

/// A suggestion's tile.
const TILE: f32 = 56.0;
const COLUMNS: u16 = 4;
/// The home's widest, for a window turned to landscape.
pub const COLUMN: f32 = 560.0;
/// A line of its small text.
const LINE: f32 = 19.0;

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
/// size, below the bar, and it is drawn as much smaller as `place` is
/// narrower.
pub fn small(
    look: Rc<Look>,
    sites: Rc<[Site]>,
    page: gpui::Size<Pixels>,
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
            let top = px((ISLAND_GAP - denial_look::INSET) * scale);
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
