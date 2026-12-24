//! What stays in place while the screens scroll under it: the top group
//! and the tab bar. Between screens the top group stays and cross-fades
//! what it holds; the tab bar's accent pill slides from tab to tab, and the
//! bar slides down past the window's edge for a page over the tabs.

use std::time::Instant;

use denial_look::floating;
use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, TOUCH};
use denial_look::words::tr;
use denial_look::{INSET, lerp_rgb, motion};
use denial_look_gpui::input::press_anywhere;
use denial_look_gpui::{
    Icon, bar_fill, color, control_fill, control_radius, glass_group, icon, solid,
};
use gpui::{Context, Div, FontWeight, Transformation, div, prelude::*, px, radians, relative};

use super::parts::{Face, Fill, ICON, button, secondary};
use super::{Back, How, Packages, Page, Shown, Tab, Updates};

const PILL_WIDTH: f32 = 62.0;
const PILL_HEIGHT: f32 = 32.0;
const TAB_ICON_SIZE: f32 = 24.0;
const TAB_GESTURE_PAD: f32 = 16.0;
const PILL_TOP: f32 = 20.0;

const TABS: [(Tab, Icon, &str); 3] = [
    (Tab::Discover, Icon::Star, "Discover"),
    (Tab::Updates, Icon::Update, "Updates"),
    (Tab::Installed, Icon::Apps, "Installed"),
];

impl Packages {
    pub(super) fn top_group(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let layer = |id: &'static str, contents: Div, opacity: f32| {
            div()
                .id(id)
                .absolute()
                .inset_0()
                .opacity(opacity)
                .child(contents)
        };
        let mut group = glass_group(&look).size_full().relative();
        if let Some(moving) = &self.moving {
            let out = moving.clock.segment(0, motion::GROUP_OUT).progress(now);
            let come = moving
                .clock
                .segment(motion::GROUP_IN_DELAY, motion::GROUP_IN)
                .progress(now);
            group = group
                .child(layer(
                    "group-leaving",
                    self.group_contents(&moving.leaving, now, cx),
                    1.0 - out,
                ))
                .child(layer(
                    "group-shown",
                    self.group_contents(&self.shown(), now, cx),
                    come,
                ));
        } else {
            group = group.child(layer(
                "group-shown",
                self.group_contents(&self.shown(), now, cx),
                1.0,
            ));
        }
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .opacity(self.launch.group(now))
            .child(group)
    }

    /// What the top group holds for `shown`.
    fn group_contents(&self, shown: &Shown, now: Instant, cx: &mut Context<Self>) -> Div {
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
        match shown {
            Shown::Page(page) => {
                let text = match page {
                    Page::Shelf(shelf) => self
                        .shelves
                        .get(*shelf)
                        .map(|shelf| tr(shelf.title).to_owned())
                        .unwrap_or_default(),
                    Page::System => tr("System packages").to_owned(),
                    Page::Device => self.boot.model.clone(),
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
            Shown::Tab(tab) => match tab {
                Tab::Discover => row
                    .child(
                        press_anywhere(div(), &self.search)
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
                Tab::Updates => {
                    let check_btn = if self.refreshing {
                        let angle = if look.reduced_motion() {
                            0.0
                        } else {
                            let secs = self.refresh_since.map_or(0.0, |since| {
                                now.saturating_duration_since(since).as_secs_f32()
                            });
                            std::f32::consts::TAU * (secs / 0.85).fract()
                        };
                        div()
                            .id("check")
                            .flex_none()
                            .size(px(TOUCH))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                icon(Icon::Retry, px(ICON), secondary(&look))
                                    .with_transformation(Transformation::rotate(radians(angle))),
                            )
                    } else {
                        button(
                            &look,
                            "check",
                            Face::Icon(Icon::Retry),
                            Fill::Clear,
                            !self.busy && self.proxy().is_some(),
                            cx,
                            |this, _, cx| this.reload(true, cx),
                        )
                    };
                    row.pl(px(14.))
                        .child(title(tr("Updates").to_owned()))
                        .child(check_btn)
                }
                Tab::Installed => row.pl(px(14.)).child(title(tr("Installed").to_owned())),
            },
        }
    }

    /// The anchored tab bar: the window's full width from the bottom edge
    /// up, the gesture zone under its tabs, the shown tab's icon on the
    /// accent pill, and how many updates wait on Updates.
    pub(super) fn tab_bar(&self, width: f32, now: Instant, cx: &mut Context<Self>) -> Option<Div> {
        let look = self.look.clone();
        let palette = &look.palette;
        let on_tabs = matches!(self.shown(), Shown::Tab(_));
        // How far down past the window's edge the bar is, 0 to 1, and
        // where the spring-driven pill is, in tabs from the left.
        let down = match &self.moving {
            Some(moving) => {
                let t = moving.done(now);
                let tab_left = matches!(moving.leaving, Shown::Tab(_));
                match moving.how {
                    How::Tabs { .. } => 0.0,
                    _ if on_tabs && !tab_left => 1.0 - t,
                    _ if !on_tabs && tab_left => t,
                    _ => if on_tabs { 0.0 } else { 1.0 },
                }
            }
            None => if on_tabs { 0.0 } else { 1.0 },
        };
        let pill = self.tab_indicator.value();
        if down >= 1.0 {
            return None;
        }
        let waiting = self.boot_waiting
            + match &self.updates {
                Updates::Ready(plan) => plan.changes.len(),
                _ => 0,
            };
        let cell = width / TABS.len() as f32;
        let tab_area = TAB_BAR + GESTURE_INSET - TAB_GESTURE_PAD;
        let mut tabs = div().relative().h(px(tab_area)).flex().child(
            div()
                .absolute()
                .top(px(PILL_TOP))
                .left(px(pill * cell + (cell - PILL_WIDTH) / 2.0))
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .rounded_full()
                .bg(solid(look.accent)),
        );
        for (index, (tab, glyph, label)) in TABS.into_iter().enumerate() {
            let selected = self.tab == tab;
            // The icon and label take the active ink as the pill glides over them.
            let under = (1.0 - (pill - index as f32).abs()).clamp(0.0, 1.0);
            let glyph_ink = lerp_rgb(palette.secondary, look.on_accent, under);
            let label_ink = lerp_rgb(palette.secondary, palette.foreground, under);
            let badge = (tab == Tab::Updates && waiting > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-4.))
                    .left(relative(0.5))
                    .ml(px(8.))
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
            let pill = div()
                .relative()
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .child(icon(glyph, px(TAB_ICON_SIZE), solid(glyph_ink)))
                .children(badge);
            tabs = tabs.child(
                div()
                    .id(label)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(PILL_TOP))
                    .gap(px(3.))
                    .text_size(px(11.))
                    .line_height(px(14.))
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
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-(TAB_BAR + GESTURE_INSET) * down))
                .opacity(self.launch.group(now))
                .occlude()
                .backdrop_blur(px(floating::BACKDROP_BLUR))
                .bg(bar_fill(&look))
                .border_t(px(floating::EDGE_WIDTH))
                .border_color(color(palette.foreground, palette.edge_alpha))
                .pb(px(TAB_GESTURE_PAD))
                .child(tabs),
        )
    }
}
