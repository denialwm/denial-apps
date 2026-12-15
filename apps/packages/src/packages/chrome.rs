//! What stays in place while the screens scroll under it: the top group
//! and the tab bar.

use denial_look::INSET;
use denial_look::floating;
use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::tr;
use denial_look_gpui::{
    Icon, color, control_fill, control_radius, glass_group, icon, island_fill, solid,
};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, relative};

use super::parts::{Face, Fill, ICON, button, secondary};
use super::{Back, Packages, Page, Tab, Updates};

const PILL_WIDTH: f32 = 56.0;
const PILL_HEIGHT: f32 = 28.0;
const PILL_TOP: f32 = 6.0;

const TABS: [(Tab, Icon, &str); 3] = [
    (Tab::Discover, Icon::Star, "Discover"),
    (Tab::Updates, Icon::Update, "Updates"),
    (Tab::Installed, Icon::Apps, "Installed"),
];

impl Packages {
    pub(super) fn top_group(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let row = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(4.));
        let title = |text: String| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let contents = match self.pages.last() {
            Some(page) => {
                let text = match page {
                    Page::Shelf(shelf) => self
                        .shelves
                        .get(*shelf)
                        .map(|shelf| tr(shelf.title).to_owned())
                        .unwrap_or_default(),
                    Page::System => tr("System packages").to_owned(),
                    Page::Package(_) => String::new(),
                };
                row.child(button(
                    &look,
                    "back",
                    Face::Icon(Icon::Back),
                    Fill::Clear,
                    true,
                    cx,
                    |this, window, cx| this.back(&Back, window, cx),
                ))
                .child(title(text))
            }
            None => match self.tab {
                Tab::Discover => row
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(TOUCH))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(11.))
                            .rounded(control_radius(&look))
                            .bg(control_fill(&look))
                            .child(icon(Icon::Search, px(ICON), secondary(&look)))
                            .child(div().flex_1().min_w_0().child(self.search.clone())),
                    )
                    .children((!self.query.is_empty()).then(|| {
                        button(
                            &look,
                            "clear",
                            Face::Icon(Icon::Close),
                            Fill::Clear,
                            true,
                            cx,
                            |this, _, cx| {
                                this.search.update(cx, |input, cx| input.clear(cx));
                            },
                        )
                    })),
                Tab::Updates => row
                    .pl(px(14.))
                    .child(title(tr("Updates").to_owned()))
                    .child(button(
                        &look,
                        "check",
                        Face::Icon(Icon::Retry),
                        Fill::Clear,
                        !self.refreshing && !self.busy && self.proxy().is_some(),
                        cx,
                        |this, _, cx| this.reload(true, cx),
                    )),
                Tab::Installed => row.pl(px(14.)).child(title(tr("Installed").to_owned())),
            },
        };
        div()
            .absolute()
            .top(px(INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(glass_group(&look).size_full().child(contents))
    }

    /// The anchored tab bar: the window's full width from the bottom edge
    /// up, the gesture zone under its tabs, the shown tab's icon on the
    /// accent pill, and how many updates wait on Updates.
    pub(super) fn tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let palette = &look.palette;
        let waiting = match &self.updates {
            Updates::Ready(plan) => plan.changes.len(),
            _ => 0,
        };
        let mut tabs = div().h(px(TAB_BAR)).flex();
        for (tab, glyph, label) in TABS {
            let selected = self.tab == tab;
            let (glyph_ink, label_ink) = if selected {
                (look.on_accent, palette.foreground)
            } else {
                (palette.secondary, palette.secondary)
            };
            let badge = (tab == Tab::Updates && waiting > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-4.))
                    .left(relative(0.5))
                    .ml(px(6.))
                    .px(px(5.))
                    .rounded_full()
                    .bg(solid(look.accent))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(solid(look.on_accent))
                    .child(if waiting > 99 {
                        "99+".to_owned()
                    } else {
                        waiting.to_string()
                    })
            });
            let mut pill = div()
                .relative()
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .child(icon(glyph, px(20.), solid(glyph_ink)))
                .children(badge);
            if selected {
                pill = pill.bg(solid(look.accent));
            }
            tabs = tabs.child(
                div()
                    .id(label)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(PILL_TOP))
                    .gap(px(2.))
                    .text_size(px(11.))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(solid(label_ink))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.switch(tab, cx)
                    }))
                    .child(pill)
                    .child(div().max_w_full().truncate().child(tr(label))),
            );
        }
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .backdrop_blur(px(floating::BACKDROP_BLUR))
            .bg(island_fill(&look))
            .border_t(px(floating::EDGE_WIDTH))
            .border_color(color(palette.foreground, palette.edge_alpha))
            .pb(px(GESTURE_INSET))
            .child(tabs)
    }
}
