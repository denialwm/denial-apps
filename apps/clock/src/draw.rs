//! Vector horological drawings painted with GPUI `PathBuilder`:
//! - Minimalist analog clock face for the World Clock hero island
//! - Circular countdown progress ring for active Timers
//! - 60-second sweep dial for the Stopwatch
//! - Concentric breathing rings behind a ringing alarm

use std::f32::consts::{FRAC_PI_2, TAU};

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, point, px};

#[derive(Clone, Copy)]
pub struct Ink {
    pub foreground: Hsla,
    pub secondary: Hsla,
    pub control: Hsla,
    pub accent: Hsla,
}

fn polar(center: Point<Pixels>, angle_rad: f32, radius: f32) -> Point<Pixels> {
    let (sin, cos) = angle_rad.sin_cos();
    point(center.x + px(radius * cos), center.y + px(radius * sin))
}

fn circle(builder: &mut PathBuilder, center: Point<Pixels>, r: f32) {
    let radii = point(px(r), px(r));
    builder.move_to(point(center.x + px(r), center.y));
    builder.arc_to(
        radii,
        px(0.),
        false,
        true,
        point(center.x - px(r), center.y),
    );
    builder.arc_to(
        radii,
        px(0.),
        false,
        true,
        point(center.x + px(r), center.y),
    );
    builder.close();
}

/// Paints a circular arc clockwise from 12 o'clock covering `fraction` (0..=1).
fn arc_clockwise(builder: &mut PathBuilder, center: Point<Pixels>, radius: f32, fraction: f32) {
    let frac = fraction.clamp(0.0, 1.0);
    if frac <= 0.001 {
        return;
    }
    if frac >= 0.999 {
        circle(builder, center, radius);
        return;
    }
    let start_angle = -FRAC_PI_2;
    let end_angle = start_angle + frac * TAU;
    let radii = point(px(radius), px(radius));
    builder.move_to(polar(center, start_angle, radius));
    if frac > 0.5 {
        let mid_angle = start_angle + std::f32::consts::PI;
        builder.arc_to(radii, px(0.), false, true, polar(center, mid_angle, radius));
        builder.arc_to(radii, px(0.), false, true, polar(center, end_angle, radius));
    } else {
        builder.arc_to(radii, px(0.), false, true, polar(center, end_angle, radius));
    }
}

/// Minimalist horological analog clock face.
pub fn analog_clock(
    bounds: Bounds<Pixels>,
    hour: u8,
    minute: u8,
    second: u8,
    ink: Ink,
    window: &mut gpui::Window,
) {
    let center = bounds.center();
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    let radius = (side / 2.0 - 2.0).max(8.0);

    // Subtle recessed dial well.
    let mut face = PathBuilder::fill();
    circle(&mut face, center, radius);
    if let Ok(path) = face.build() {
        window.paint_path(path, ink.control);
    }

    // Crisp bezel ring.
    let mut bezel = PathBuilder::stroke(px((radius / 44.0).max(1.0)));
    circle(&mut bezel, center, radius);
    if let Ok(path) = bezel.build() {
        window.paint_path(path, ink.secondary.opacity(0.24));
    }

    // 60 minute ticks (subtle) and 12 hour markers (crisp).
    let mut minute_ticks = PathBuilder::stroke(px((radius / 55.0).max(1.0)));
    let mut hour_ticks = PathBuilder::stroke(px((radius / 26.0).max(1.8)));
    let mut cardinal_ticks = PathBuilder::stroke(px((radius / 20.0).max(2.4)));
    for i in 0..60 {
        let angle = (i as f32 / 60.0) * TAU - FRAC_PI_2;
        let outer = radius * 0.90;
        if i % 15 == 0 {
            cardinal_ticks.move_to(polar(center, angle, outer));
            cardinal_ticks.line_to(polar(center, angle, radius * 0.75));
        } else if i % 5 == 0 {
            hour_ticks.move_to(polar(center, angle, outer));
            hour_ticks.line_to(polar(center, angle, radius * 0.79));
        } else {
            minute_ticks.move_to(polar(center, angle, outer));
            minute_ticks.line_to(polar(center, angle, radius * 0.85));
        }
    }
    if let Ok(path) = minute_ticks.build() {
        window.paint_path(path, ink.secondary.opacity(0.28));
    }
    if let Ok(path) = hour_ticks.build() {
        window.paint_path(path, ink.foreground.opacity(0.70));
    }
    if let Ok(path) = cardinal_ticks.build() {
        window.paint_path(path, ink.foreground);
    }

    let sec_f = f32::from(second);
    let min_f = f32::from(minute) + sec_f / 60.0;
    let hour_f = f32::from(hour % 12) + min_f / 60.0;

    // Hour hand.
    let hour_angle = (hour_f / 12.0) * TAU - FRAC_PI_2;
    let mut hour_hand = PathBuilder::stroke(px((radius / 16.0).max(3.2)));
    hour_hand.move_to(polar(
        center,
        hour_angle + std::f32::consts::PI,
        radius * 0.12,
    ));
    hour_hand.line_to(polar(center, hour_angle, radius * 0.50));
    if let Ok(path) = hour_hand.build() {
        window.paint_path(path, ink.foreground);
    }

    // Minute hand.
    let min_angle = (min_f / 60.0) * TAU - FRAC_PI_2;
    let mut min_hand = PathBuilder::stroke(px((radius / 24.0).max(2.2)));
    min_hand.move_to(polar(
        center,
        min_angle + std::f32::consts::PI,
        radius * 0.14,
    ));
    min_hand.line_to(polar(center, min_angle, radius * 0.72));
    if let Ok(path) = min_hand.build() {
        window.paint_path(path, ink.foreground.opacity(0.92));
    }

    // Accent second hand with tail counterweight.
    let sec_angle = (sec_f / 60.0) * TAU - FRAC_PI_2;
    let mut sec_hand = PathBuilder::stroke(px((radius / 42.0).max(1.5)));
    sec_hand.move_to(polar(
        center,
        sec_angle + std::f32::consts::PI,
        radius * 0.20,
    ));
    sec_hand.line_to(polar(center, sec_angle, radius * 0.80));
    if let Ok(path) = sec_hand.build() {
        window.paint_path(path, ink.accent);
    }

    // Center cap.
    let mut hub = PathBuilder::fill();
    circle(&mut hub, center, (radius * 0.055).max(3.0));
    if let Ok(path) = hub.build() {
        window.paint_path(path, ink.accent);
    }
    let mut inner_hub = PathBuilder::fill();
    circle(&mut inner_hub, center, (radius * 0.025).max(1.5));
    if let Ok(path) = inner_hub.build() {
        window.paint_path(path, ink.foreground);
    }
}

/// Circular progress ring for a countdown timer (`remaining_fraction` in 0..=1).
pub fn timer_ring(
    bounds: Bounds<Pixels>,
    remaining_fraction: f32,
    running: bool,
    ink: Ink,
    window: &mut gpui::Window,
) {
    let center = bounds.center();
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    let stroke = (side / 16.0).clamp(4.0, 9.0);
    let radius = (side / 2.0 - stroke).max(8.0);

    let mut track = PathBuilder::stroke(px(stroke));
    circle(&mut track, center, radius);
    if let Ok(path) = track.build() {
        window.paint_path(path, ink.control);
    }

    let frac = remaining_fraction.clamp(0.0, 1.0);
    if frac > 0.002 {
        let mut progress = PathBuilder::stroke(px(stroke));
        arc_clockwise(&mut progress, center, radius, frac);
        if let Ok(path) = progress.build() {
            let color = if running {
                ink.accent
            } else {
                ink.secondary.opacity(0.65)
            };
            window.paint_path(path, color);
        }
        // Bright tip dot at the leading edge of the arc.
        let tip_angle = -FRAC_PI_2 + frac * TAU;
        let mut tip = PathBuilder::fill();
        circle(&mut tip, polar(center, tip_angle, radius), stroke * 0.65);
        if let Ok(path) = tip.build() {
            window.paint_path(path, if running { ink.accent } else { ink.secondary });
        }
    }
}

/// Precision 60-second sweep ring for the stopwatch.
pub fn stopwatch_dial(
    bounds: Bounds<Pixels>,
    elapsed_ms: u64,
    running: bool,
    ink: Ink,
    window: &mut gpui::Window,
) {
    let center = bounds.center();
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    let radius = (side / 2.0 - 4.0).max(12.0);
    let frac = ((elapsed_ms % 60_000) as f32) / 60_000.0;

    let mut track = PathBuilder::stroke(px(3.0));
    circle(&mut track, center, radius - 4.0);
    if let Ok(path) = track.build() {
        window.paint_path(path, ink.control);
    }

    let mut ticks = PathBuilder::stroke(px(1.5));
    for i in 0..60 {
        let angle = (i as f32 / 60.0) * TAU - FRAC_PI_2;
        let len = if i % 5 == 0 { 8.0 } else { 4.0 };
        ticks.move_to(polar(center, angle, radius - 10.0));
        ticks.line_to(polar(center, angle, radius - 10.0 - len));
    }
    if let Ok(path) = ticks.build() {
        window.paint_path(path, ink.secondary.opacity(0.32));
    }

    if elapsed_ms > 0 {
        let mut sweep = PathBuilder::stroke(px(3.5));
        arc_clockwise(&mut sweep, center, radius - 4.0, frac);
        if let Ok(path) = sweep.build() {
            window.paint_path(
                path,
                if running {
                    ink.accent
                } else {
                    ink.accent.opacity(0.55)
                },
            );
        }
        let tip_angle = -FRAC_PI_2 + frac * TAU;
        let mut tip = PathBuilder::fill();
        circle(&mut tip, polar(center, tip_angle, radius - 4.0), 5.0);
        if let Ok(path) = tip.build() {
            window.paint_path(path, ink.accent);
        }
    }
}

/// Breathing concentric rings behind the full-screen ringing alarm view.
pub fn ringing_waves(bounds: Bounds<Pixels>, phase: f32, ink: Ink, window: &mut gpui::Window) {
    let center = bounds.center();
    let max_r = f32::from(bounds.size.width.min(bounds.size.height)) * 0.46;
    for i in 0..3 {
        let p = (phase + i as f32 / 3.0).fract();
        let r = max_r * (0.28 + 0.72 * p);
        let alpha = (1.0 - p) * (1.0 - p) * 0.32;
        let mut ring = PathBuilder::stroke(px(2.5));
        circle(&mut ring, center, r);
        if let Ok(path) = ring.build() {
            window.paint_path(path, ink.accent.opacity(alpha));
        }
    }
}
