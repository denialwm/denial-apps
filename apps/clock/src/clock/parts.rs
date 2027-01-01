//! Shared Islands UI primitives used across Clock screens.

use denial_look::mobile::{CONTENT_EDGE, TOUCH};
use denial_look::{HOVER_FILL, Look, PRESSED_FILL, floating, lerp, lerp_rgb, palette};
use denial_look_gpui::{Icon, color, control_fill, control_radius, icon, solid};
use gpui::{
    AnimationExt, AnyElement, ClickEvent, Context, Div, ElementId, FontWeight, Hsla,
    SpringAnimation, SpringConfig, Stateful, Window, div, prelude::*, px,
};

use crate::assets::{ClockIcon, clock_icon};
use crate::draw::Ink;

pub fn ink(look: &Look) -> Ink {
    Ink {
        foreground: solid(look.palette.foreground),
        secondary: solid(look.palette.secondary),
        control: control_fill(look),
        accent: solid(look.accent),
    }
}

pub fn secondary(look: &Look) -> Hsla {
    solid(look.palette.secondary)
}

/// The column beside a wide screen's list, `width` across, with its card. It
/// scrolls, since the card can be taller than what a phone turned on its side
/// leaves, and reaches past the column on both sides, so it clips no shadow.
pub fn side_column(
    id: &'static str,
    width: f32,
    top_pad: f32,
    bottom_pad: f32,
    card: Div,
) -> Stateful<Div> {
    const REACH: f32 = 2.0 * floating::SHADOW_BLUR;
    div()
        .id(id)
        .flex_none()
        .mx(px(-REACH))
        .px(px(REACH))
        .overflow_y_scroll()
        .child(
            div()
                .w(px(width))
                .pt(px(top_pad))
                .pb(px(bottom_pad))
                .pl(px(CONTENT_EDGE))
                .child(card),
        )
}

pub fn spring_config(look: &Look) -> Option<SpringConfig> {
    denial_look_gpui::motion::spring_control(look)
}

/// Applies pointer hover fill only in wide (desktop) mode; touchscreens avoid
/// sticky hover states.
pub fn hoverable(element: Stateful<Div>, look: &Look, wide: bool) -> Stateful<Div> {
    let hover = color(look.palette.foreground, HOVER_FILL);
    let pressed = color(look.palette.foreground, PRESSED_FILL);
    element
        .cursor_pointer()
        .when(wide, |el| el.hover(move |s| s.bg(hover)))
        .active(move |s| s.bg(pressed))
}

/// Spring-animated toggle switch matching Denial Settings.
pub fn toggle<V: 'static>(
    id: impl Into<ElementId>,
    look: &Look,
    on: bool,
    wide: bool,
    cx: &mut Context<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let (track_w, track_h, pad) = if wide {
        (44.0f32, 26.0f32, 3.0f32)
    } else {
        (50.0f32, 30.0f32, 3.0f32)
    };
    let knob = track_h - 2.0 * pad;
    let travel = track_w - track_h;
    let accent = look.accent;
    let on_accent = look.on_accent;
    let fg = look.palette.foreground;
    let control = control_fill(look);
    let target = if on { 1.0 } else { 0.0 };

    let draw_switch = move |t: f32| {
        let t = t.clamp(0.0, 1.0);
        let track_bg = if t <= 0.01 {
            control
        } else {
            let a = control.to_rgb();
            let b = solid(accent).to_rgb();
            gpui::Rgba {
                r: lerp(a.r, b.r, t),
                g: lerp(a.g, b.g, t),
                b: lerp(a.b, b.b, t),
                a: lerp(a.a, b.a, t),
            }
            .into()
        };
        let knob_rgb = lerp_rgb(fg, on_accent, t);
        div()
            .w(px(track_w))
            .h(px(track_h))
            .rounded_full()
            .bg(track_bg)
            .relative()
            .child(
                div()
                    .absolute()
                    .top(px(pad))
                    .left(px(pad + travel * t))
                    .size(px(knob))
                    .rounded_full()
                    .bg(solid(knob_rgb)),
            )
    };

    let inner: AnyElement = match spring_config(look) {
        None => draw_switch(target).into_any_element(),
        Some(spring) => div()
            .with_spring(
                (id.clone(), "spring"),
                SpringAnimation::new(spring).to(target),
                move |_, t: f32| draw_switch(t),
            )
            .into_any_element(),
    };

    div()
        .id(id)
        .flex_none()
        .min_w(px(TOUCH))
        .min_h(px(TOUCH))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            action(view, window, cx);
        }))
        .child(inner)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Control,
    Accent,
    Destructive,
    Clear,
}

/// Tactile button with text label.
#[allow(clippy::too_many_arguments)]
pub fn text_button<V: 'static>(
    id: impl Into<ElementId>,
    look: &Look,
    label: impl Into<gpui::SharedString>,
    tone: ButtonTone,
    enabled: bool,
    wide: bool,
    cx: &mut Context<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let (bg, fg) = match tone {
        ButtonTone::Control => (control_fill(look), solid(look.palette.foreground)),
        ButtonTone::Accent => (solid(look.accent), solid(look.on_accent)),
        ButtonTone::Destructive => (solid(palette::DESTRUCTIVE), solid(0xFFFFFF)),
        ButtonTone::Clear => (color(0x000000, 0.0), solid(look.palette.foreground)),
    };
    let h = if wide { 38.0 } else { TOUCH };
    let mut btn = div()
        .id(id)
        .flex_none()
        .h(px(h))
        .px(px(16.))
        .rounded(control_radius(look))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .when(!enabled, |el| el.opacity(0.4))
        .child(label.into());

    if enabled {
        let pressed = color(look.palette.foreground, PRESSED_FILL);
        btn = btn
            .cursor_pointer()
            .when(
                wide && matches!(tone, ButtonTone::Control | ButtonTone::Clear),
                |el| {
                    let hover = color(look.palette.foreground, HOVER_FILL);
                    el.hover(move |s| s.bg(hover))
                },
            )
            .active(move |s| {
                if matches!(tone, ButtonTone::Control | ButtonTone::Clear) {
                    s.bg(pressed)
                } else {
                    s.opacity(0.84)
                }
            })
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                action(view, window, cx);
            }));
    }
    btn
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Std(Icon),
    Clock(ClockIcon),
}

pub fn render_glyph(glyph: Glyph, size: f32, col: Hsla) -> AnyElement {
    match glyph {
        Glyph::Std(i) => icon(i, px(size), col).into_any_element(),
        Glyph::Clock(i) => clock_icon(i, px(size), col).into_any_element(),
    }
}

/// Square / round icon button sized for comfortable touch targets.
#[allow(clippy::too_many_arguments)]
pub fn icon_button<V: 'static>(
    id: impl Into<ElementId>,
    look: &Look,
    glyph: Glyph,
    tone: ButtonTone,
    round: bool,
    wide: bool,
    cx: &mut Context<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let size = if wide { 40.0 } else { TOUCH };
    let (bg, fg) = match tone {
        ButtonTone::Control => (control_fill(look), solid(look.palette.foreground)),
        ButtonTone::Accent => (solid(look.accent), solid(look.on_accent)),
        ButtonTone::Destructive => (solid(palette::DESTRUCTIVE), solid(0xFFFFFF)),
        ButtonTone::Clear => (color(0x000000, 0.0), solid(look.palette.foreground)),
    };
    let btn = div()
        .id(id)
        .flex_none()
        .size(px(size))
        .when(round, |el| el.rounded_full())
        .when(!round, |el| el.rounded(control_radius(look)))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(render_glyph(glyph, 20.0, fg));

    let pressed = color(look.palette.foreground, PRESSED_FILL);
    btn.cursor_pointer()
        .when(
            wide && matches!(tone, ButtonTone::Control | ButtonTone::Clear),
            |el| {
                let hover = color(look.palette.foreground, HOVER_FILL);
                el.hover(move |s| s.bg(hover))
            },
        )
        .active(move |s| {
            if matches!(tone, ButtonTone::Control | ButtonTone::Clear) {
                s.bg(pressed)
            } else {
                s.opacity(0.84)
            }
        })
        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            action(view, window, cx);
        }))
}
