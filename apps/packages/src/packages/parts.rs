//! What every screen of Packages and its sheet draw with: buttons, the
//! tiles that stand for a package, rows, and how sizes and versions read.

use denial_look::mobile::TOUCH;
use denial_look::words::{fill, tr};
use denial_look::{Look, PRESSED_FILL, lerp_rgb, on, palette};
use denial_look_gpui::{Icon, color, control_fill, control_radius, icon, island, solid};
use denial_packages::{Change, OURS};
use gpui::{
    Context, Div, FontWeight, Hsla, ObjectFit, SharedString, Stateful, Window, div, img,
    prelude::*, px, relative,
};

use super::Packages;
use crate::store::short_version;

pub const ICON: f32 = 22.0;
/// A tile in a row.
pub const ROW_TILE: f32 = 40.0;
pub const ROW_PAD: f32 = 12.0;
pub const ROW_GAP: f32 = 12.0;
/// Where a row's text starts: the separator between rows starts there too.
pub const ROW_TEXT: f32 = ROW_PAD + ROW_TILE + ROW_GAP;

#[derive(Clone, Copy)]
pub enum Fill {
    Clear,
    Control,
    Accent,
    Destructive,
}

#[derive(Clone, Copy)]
pub enum Face {
    Icon(Icon),
    Label(&'static str),
    Both(Icon, &'static str),
}

fn fill_rgb(look: &Look, fill: Fill) -> Option<u32> {
    match fill {
        Fill::Clear | Fill::Control => None,
        Fill::Accent => Some(look.accent),
        Fill::Destructive => Some(palette::DESTRUCTIVE),
    }
}

/// A button: a touch high, its face on its fill. `action` runs on a tap
/// while it is `live`; otherwise it shows faded.
pub fn button<V: 'static>(
    look: &Look,
    id: impl Into<gpui::ElementId>,
    face: Face,
    fill: Fill,
    live: bool,
    cx: &mut Context<V>,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let foreground = look.palette.foreground;
    let ink = match fill_rgb(look, fill) {
        Some(rgb) if rgb == look.accent => look.on_accent,
        Some(rgb) => on(rgb),
        None => foreground,
    };
    let (glyph, label) = match face {
        Face::Icon(glyph) => (Some(glyph), None),
        Face::Label(label) => (None, Some(label)),
        Face::Both(glyph, label) => (Some(glyph), Some(label)),
    };
    let mut button = div()
        .id(id)
        .flex_none()
        .h(px(TOUCH))
        .min_w(px(TOUCH))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded(control_radius(look))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(solid(ink))
        .children(glyph.map(|glyph| icon(glyph, px(ICON), solid(ink))))
        .children(label);
    if label.is_some() {
        button = button.px(px(18.));
    }
    match (fill_rgb(look, fill), fill) {
        (Some(rgb), _) => button = button.bg(solid(rgb)),
        (None, Fill::Control) => button = button.bg(control_fill(look)),
        _ => {}
    }
    if !live {
        return button.opacity(0.45);
    }
    let pressed = match fill_rgb(look, fill) {
        Some(rgb) => solid(lerp_rgb(rgb, foreground, PRESSED_FILL)),
        None => color(foreground, PRESSED_FILL),
    };
    button
        .cursor_pointer()
        .active(move |s| s.bg(pressed))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            action(this, window, cx)
        }))
}

pub fn secondary(look: &Look) -> Hsla {
    solid(look.palette.secondary)
}

/// A pressable row's ground: its press fill, with the island's bottom
/// corners when it is the island's last row.
pub fn pressable(look: &Look, id: impl Into<gpui::ElementId>, last: bool) -> Stateful<Div> {
    let pressed = color(look.palette.foreground, PRESSED_FILL);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .px(px(ROW_PAD))
        .py(px(9.))
        .cursor_pointer()
        .active(move |s| s.bg(pressed))
        .when(last, |row| row.rounded_b(px(look.group_radius())))
}

/// The label over an island's first row.
pub fn group_label(look: &Look, label: impl Into<SharedString>) -> Div {
    div()
        .px(px(ROW_PAD + 2.))
        .pt(px(12.))
        .pb(px(2.))
        .text_size(px(15.))
        .font_weight(FontWeight::BOLD)
        .text_color(solid(look.palette.foreground))
        .child(label.into())
}

/// A row's two lines: the name, and under it a line in the secondary color.
pub fn two_lines(look: &Look, name: impl Into<SharedString>, line: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.into()),
        )
        .child(
            div()
                .truncate()
                .text_size(px(13.))
                .text_color(secondary(look))
                .child(line.into()),
        )
}

/// A one-line note at a row's end, as a chip without its glass.
pub fn trailing(look: &Look, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(9.))
        .py(px(3.))
        .rounded_full()
        .bg(control_fill(look))
        .text_size(px(12.))
        .text_color(solid(look.palette.foreground))
        .child(text.into())
}

/// A state that has the screen to itself: its icon, title and line.
pub fn notice(
    look: &Look,
    glyph: Icon,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    island(look)
        .flex()
        .flex_col()
        .items_start()
        .gap(px(9.))
        .px(px(21.))
        .pt(px(24.))
        .pb(px(20.))
        .child(
            div()
                .size(px(46.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(control_radius(look))
                .bg(control_fill(look))
                .child(icon(glyph, px(ICON), solid(look.palette.foreground))),
        )
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(div().text_color(secondary(look)).child(body.into()))
}

/// One change of a plan on one line: the package and how it moves.
pub fn change_line(look: &Look, change: &Change) -> Div {
    let movement = match (change.old.is_empty(), change.new.is_empty()) {
        (true, _) => fill("new {version}", &[("version", &change.new)]),
        (_, true) => fill("removed {version}", &[("version", &change.old)]),
        _ => format!("{} → {}", change.old, change.new),
    };
    let removed = change.new.is_empty();
    div()
        .h(px(CHANGE_LINE))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.5))
                .truncate()
                .text_color(solid(if removed {
                    look.palette.error
                } else {
                    look.palette.foreground
                }))
                .child(change.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(secondary(look))
                .child(movement),
        )
}

/// The height of a [`change_line`].
pub const CHANGE_LINE: f32 = 24.0;

/// How an upgrade moves a package, as people read versions.
pub fn movement(change: &Change) -> String {
    format!(
        "{} → {}",
        short_version(&change.old),
        short_version(&change.new)
    )
}

/// Bytes as people read them.
pub fn size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let bytes = bytes as f64;
    if bytes >= 1_000.0 * MB {
        format!("{:.1} GB", bytes / (1_000.0 * MB))
    } else if bytes >= 10.0 * MB {
        format!("{:.0} MB", bytes / MB)
    } else if bytes >= 0.1 * MB {
        format!("{:.1} MB", bytes / MB)
    } else {
        format!(
            "{:.0} kB",
            (bytes / 1_000.0).max(if bytes > 0.0 { 1.0 } else { 0.0 })
        )
    }
}

pub fn size_change(bytes: i64) -> String {
    if bytes < 0 {
        format!("-{}", size(bytes.unsigned_abs()))
    } else {
        format!("+{}", size(bytes as u64))
    }
}

/// What the stage of a running change is called.
pub fn stage_line(stage: &str, package: &str) -> String {
    match stage {
        "refresh" => tr("Checking the repositories").to_owned(),
        "download" if package.is_empty() => tr("Downloading").to_owned(),
        "download" => fill("Downloading {package}", &[("package", package)]),
        "install" => fill("Installing {package}", &[("package", package)]),
        "remove" => fill("Removing {package}", &[("package", package)]),
        "hooks" => tr("Finishing").to_owned(),
        "done" => tr("Done").to_owned(),
        _ => tr("Working").to_owned(),
    }
}

impl Packages {
    /// What stands for `package`: its app's icon; an app without one, its
    /// initial on its own color; Denial's packages on light; any other
    /// package, its initial on the control fill.
    pub(super) fn tile(&self, package: &str, side: f32) -> Div {
        let look = &self.look;
        let radius = px(side * 0.24);
        let frame = div().flex_none().size(px(side));
        let app = self.catalog.app(package);
        let drawn =
            app.and_then(|app| app.icon.clone())
                .and_then(|icon| match self.icons.get(&icon) {
                    Some(drawn) => drawn.clone(),
                    None => {
                        self.wanted.borrow_mut().push(icon);
                        None
                    }
                });
        if let Some(path) = drawn {
            return frame.child(
                img(path)
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Contain),
            );
        }
        let name = app.map(|app| app.name.as_str()).unwrap_or(package);
        let initial: String = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        let ours = self.ours.contains(package);
        let (ground, ink) = if app.is_some() {
            let rgb = palette::avatar(package);
            (solid(rgb), solid(on(rgb)))
        } else if ours {
            (
                solid(look.palette.foreground),
                solid(on(look.palette.foreground)),
            )
        } else {
            (control_fill(look), secondary(look))
        };
        frame
            .rounded(radius)
            .flex()
            .items_center()
            .justify_center()
            .bg(ground)
            .text_size(px(side * 0.42))
            .font_weight(FontWeight::BOLD)
            .text_color(ink)
            .child(initial)
    }
}

/// Whether `repo` is one of Denial's own repositories.
pub fn ours(repo: &str) -> bool {
    OURS.contains(&repo)
}
