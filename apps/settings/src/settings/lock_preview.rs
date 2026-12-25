//! The lock screen in small: its picture where it sits, dimmed and blurred,
//! and the clock in its style, as the shell draws them.

use denial_look_gpui::{Icon, color, control_fill, icon, island, say, solid};
use gpui::{Div, ObjectFit, StyledImage, div, img, prelude::*, px, relative};

use super::Settings;
use super::wallpapers::Target;

impl Settings {
    fn lock_number(&self, key: &str, default: f64) -> f32 {
        self.kept(key)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(default) as f32
    }

    /// The veil the lock screen draws over its picture; its blur as a screen
    /// `fit` times the size has it.
    pub(super) fn lock_veil(&self, fit: f32) -> Div {
        let dim = self
            .lock_number("lockScreen.dimAmount", 0.24)
            .clamp(0.0, 0.85);
        let blur = self
            .lock_number("lockScreen.blurRadius", 8.0)
            .clamp(0.0, 32.0);
        div()
            .absolute()
            .inset_0()
            .when(blur > 0.0, |veil| veil.backdrop_blur(px(blur * fit)))
            .bg(color(0, dim))
    }

    /// The clock in its style, in the middle of what holds it, `fit` times
    /// its size in a banner.
    pub(super) fn lock_face(&self, fit: f32) -> Div {
        let scale = self
            .lock_number("lockScreen.clockScale", 1.0)
            .clamp(0.65, 1.4);
        let status = ["lockScreen.showSystemStatus", "lockScreen.showClockBattery"]
            .into_iter()
            .all(|key| {
                self.kept(key)
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true)
            });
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

        match style {
            "editorial" => {
                let big = (25.0 * scale).clamp(18.0, 32.0);
                let small = (10.0 * scale).clamp(8.5, 12.0);
                div()
                    .relative()
                    .h_full()
                    .px(px(18. * fit))
                    .py(px(14. * fit))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(2. * fit))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5. * fit))
                            .pb(px(3. * fit))
                            .text_size(px(small * fit))
                            .text_color(soft)
                            .child("10 Thu")
                            .child(icon(Icon::Sun, px((small + 1.0) * fit), soft))
                            .child("- °C"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big * fit))
                            .line_height(px(big * 0.94 * fit))
                            .text_color(soft)
                            .child(format!("{hours}:{minutes}"))
                            .children(period.map(|p| {
                                div()
                                    .pl(px(4. * fit))
                                    .pt(px(3. * fit))
                                    .text_size(px(small * 0.9 * fit))
                                    .text_color(semi)
                                    .child(p)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(5. * fit))
                            .child(
                                div()
                                    .flex()
                                    .text_size(px(big * fit))
                                    .line_height(px(big * 0.94 * fit))
                                    .child(div().text_color(soft).child("10"))
                                    .child(div().text_color(semi).child("/"))
                                    .child(div().text_color(soft).child("12")),
                            )
                            .child(
                                div()
                                    .pt(px(1. * fit))
                                    .text_size(px(small * fit))
                                    .text_color(semi)
                                    .child("THU"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3. * fit))
                            .child(
                                div()
                                    .text_size(px(big * fit))
                                    .line_height(px(big * 0.86 * fit))
                                    .text_color(soft)
                                    .child("-"),
                            )
                            .child(
                                div()
                                    .h(px(big * 0.86 * fit))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .pt(px(1. * fit))
                                            .text_size(px(small * 1.1 * fit))
                                            .line_height(px(small * 1.1 * fit))
                                            .text_color(semi)
                                            .child("°C"),
                                    )
                                    .child(div().pl(px(4. * fit)).child(icon(
                                        Icon::Sun,
                                        px(small * 1.15 * fit),
                                        soft,
                                    ))),
                            ),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .pt(px(4. * fit))
                                .text_size(px(9.5 * fit))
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
                    .p(px(14. * fit))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2. * fit))
                    .child(
                        div()
                            .text_size(px(11. * fit))
                            .text_color(semi)
                            .child(say("Thursday, 10 December")),
                    )
                    .child(
                        div()
                            .text_size(px(big * fit))
                            .line_height(px(big * 0.88 * fit))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(bright)
                            .child(hours),
                    )
                    .child(
                        div()
                            .text_size(px(big * fit))
                            .line_height(px(big * 0.88 * fit))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(denial_look_gpui::color(0xFFFFFF, 0.9))
                            .child(minutes),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .pt(px(4. * fit))
                                .text_size(px(10. * fit))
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
                    .p(px(16. * fit))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4. * fit))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big * fit))
                            .line_height(px(big * fit))
                            .font_weight(gpui::FontWeight::LIGHT)
                            .child(div().text_color(bright).child(hours))
                            .child(div().text_color(semi).child(":"))
                            .child(div().text_color(bright).child(minutes))
                            .children(period.map(|p| {
                                div()
                                    .pl(px(4. * fit))
                                    .pt(px(4. * fit))
                                    .text_size(px(11. * fit))
                                    .text_color(semi)
                                    .child(p)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12. * fit))
                            .text_color(semi)
                            .child(say("Thursday, 10 December")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4. * fit))
                            .text_size(px(10.5 * fit))
                            .text_color(semi)
                            .child(icon(Icon::Sun, px(11. * fit), semi))
                            .child("- °C · Nowhere"),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .text_size(px(10. * fit))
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
                    .p(px(16. * fit))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(5. * fit))
                    .font_family("JetBrains Mono")
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .text_size(px(big * fit))
                            .line_height(px(big * fit))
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
                            .gap(px(4. * fit))
                            .text_size(px(10. * fit))
                            .text_color(semi)
                            .child("THU 10/12 ·")
                            .child(icon(Icon::Sun, px(10.5 * fit), semi))
                            .child("- °C · NOWHERE"),
                    )
                    .when(status, |clock| {
                        clock.child(
                            div()
                                .text_size(px(10. * fit))
                                .text_color(bright)
                                .child(say("Wi-Fi · 80%")),
                        )
                    })
            }
            _ => div()
                .relative()
                .h_full()
                .p(px(18. * fit))
                .text_color(bright)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(5. * fit))
                .child(
                    div()
                        .text_size(px(12. * fit))
                        .child(say("Thursday, 10 December")),
                )
                .child(
                    div()
                        .text_size(px(44. * scale * fit))
                        .line_height(px(44. * scale * fit))
                        .font_weight(gpui::FontWeight::LIGHT)
                        .child(if military { "10:39" } else { "10:39 AM" }),
                )
                .when(status, |clock| {
                    clock.child(div().text_size(px(11. * fit)).child(say("Wi-Fi · 80%")))
                }),
        }
    }

    /// The lock screen as a banner over its settings.
    pub(super) fn lock_screen_preview(&self) -> Div {
        let picture = self
            .wallpaper_of(Target::Lock)
            .map(|picture| &picture.resource)
            .and_then(|resource| self.wallpapers.previews.get(resource))
            .map(|(file, _)| {
                img(file.clone())
                    .absolute()
                    .inset_0()
                    .object_fit(ObjectFit::Cover)
            });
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
                .bg(control_fill(&self.look))
                .children(picture)
                .child(self.lock_veil(0.5))
                .child(self.lock_face(1.0)),
        )
    }

    /// The lock screen's clock on a small screen, `fit` times its size:
    /// over the middle, where the shell has it.
    pub(super) fn lock_face_over(&self, fit: f32) -> Div {
        div()
            .absolute()
            .top(relative(0.08))
            .left_0()
            .right_0()
            .h(relative(0.42))
            .child(self.lock_face(fit))
    }
}
