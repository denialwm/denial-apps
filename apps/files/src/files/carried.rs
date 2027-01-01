//! Files dragged out of the window, into another app. The window system
//! carries them from the start of the drag (`Window::start_file_drag`): over
//! this window its moves still come here, for a folder or Trash to take them,
//! and anywhere else the app under the pointer does. This window's chip ends
//! at its edge, so past it the pointer has a picture of the chip.

use std::collections::HashSet;
use std::path::Path;

use denial_look::{Look, floating};
use denial_look_gpui::Icon;
use gpui::{
    App, Context, DevicePixels, DragImage, FileDragPaths, FileDropEvent, SvgSize, SvgTextFont,
    Window, canvas, point, prelude::*, px, size,
};

use super::{Files, PointerDrag};

/// The chip: its height, the room at its sides, its icon, and the widest its
/// name gets.
const HEIGHT: f32 = 38.0;
const PAD: f32 = 13.0;
const GLYPH: f32 = 16.0;
const GAP: f32 = 8.0;
const NAME: f32 = 180.0;
const TEXT: f32 = 13.0;
/// Where the chip is from the pointer, right and down, as in the window.
pub(super) const AWAY: f32 = 14.0;
/// The chip's tint: there is no blur behind it out there.
const TINT: f32 = 0.95;

/// `text` inside an SVG.
fn escaped(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).fold(
        String::with_capacity(text.len()),
        |mut xml, c| {
            match c {
                '&' => xml.push_str("&amp;"),
                '<' => xml.push_str("&lt;"),
                '>' => xml.push_str("&gt;"),
                '"' => xml.push_str("&quot;"),
                c => xml.push(c),
            }
            xml
        },
    )
}

/// The longest start of `name` that fits, by `width`, with an ellipsis when
/// it is not all of it.
fn fitting(name: &str, width: impl Fn(&str) -> Option<f32>) -> Option<(String, f32)> {
    let whole = width(name)?;
    if whole <= NAME {
        return Some((name.to_owned(), whole));
    }
    let ends: Vec<usize> = name.char_indices().map(|(at, _)| at).collect();
    let cut = |chars: usize| format!("{}…", name[..ends[chars]].trim_end());
    let (mut fits, mut over) = (0, ends.len());
    while fits + 1 < over {
        let middle = usize::midpoint(fits, over);
        if width(&cut(middle))? <= NAME {
            fits = middle;
        } else {
            over = middle;
        }
    }
    let text = cut(fits);
    let across = width(&text)?;
    Some((text, across))
}

/// The chip of a drag as a picture.
fn picture(
    glyph: Icon,
    label: &str,
    look: &Look,
    family: &str,
    scale: f32,
    cx: &App,
) -> Option<DragImage> {
    let svgs = cx.svg_renderer();
    let font = SvgTextFont {
        family,
        size: TEXT,
        weight: "600",
        style: "normal",
    };
    let (name, across) = fitting(label, |text| svgs.measure_text_width(text, &font).ok())?;
    let name_x = PAD + GLYPH + GAP;
    let width = (name_x + across + PAD).ceil();
    let line = floating::EDGE_WIDTH;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{HEIGHT}">
<rect x="{half}" y="{half}" width="{inner_width}" height="{inner_height}" rx="{radius}" fill="#{fill:06x}" fill-opacity="{TINT}" stroke="#{ink:06x}" stroke-opacity="{edge}" stroke-width="{line}"/>
{glyph}
<text xml:space="preserve" x="{name_x}" y="{baseline}" font-family="{family}" font-size="{TEXT}" font-weight="600" fill="#{ink:06x}">{name}</text>
</svg>"##,
        half = line / 2.0,
        inner_width = width - line,
        inner_height = HEIGHT - line,
        radius = look.group_radius().min(HEIGHT / 2.0),
        fill = look.palette.raised,
        ink = look.palette.foreground,
        edge = look.palette.edge_alpha,
        glyph = glyph.in_svg(PAD, (HEIGHT - GLYPH) / 2.0, GLYPH, look.accent_text),
        baseline = HEIGHT / 2.0 + TEXT * 0.36,
        family = escaped(family),
        name = escaped(&name),
    );
    let pixels = |side: f32| DevicePixels((side * scale).ceil() as i32);
    let image = svgs
        .parse_svg(svg.as_bytes())
        .and_then(|svg| {
            let sides = size(pixels(width), pixels(HEIGHT));
            svgs.render_parsed(&svg, SvgSize::Size(sides))
        })
        .inspect_err(|error| eprintln!("files: the picture of a drag: {error}"))
        .ok()?;
    Some(DragImage {
        image,
        size: size(px(width), px(HEIGHT)),
        grip: point(px(-AWAY), px(-AWAY)),
    })
}

impl Files {
    /// Hands the drag that just began to the window system. Where it takes
    /// none, the drag goes on inside the window alone.
    pub(super) fn carry(&self, window: &Window) {
        let Some(PointerDrag::Move(drag)) = &self.drag else {
            return;
        };
        let folders: HashSet<&Path> = self
            .active_entries()
            .iter()
            .filter(|entry| entry.is_dir)
            .map(|entry| entry.path.as_path())
            .collect();
        // In the order the list shows them.
        let files = drag
            .paths
            .iter()
            .map(|path| (path.clone(), folders.contains(path.as_path())));
        window.start_file_drag(&FileDragPaths::new(files));
    }

    /// The pointer left the window with files.
    fn carry_out(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(PointerDrag::Move(drag)) = &mut self.drag else {
            return;
        };
        if !drag.active || drag.outside {
            return;
        }
        drag.outside = true;
        drag.hover = None;
        window.set_item_drag_image(picture(
            drag.glyph,
            &drag.label,
            &self.look,
            &self.font.family,
            window.scale_factor(),
            cx,
        ));
        cx.notify();
    }

    /// The pointer is over the window again, whose own chip follows it.
    pub(super) fn carry_in(&mut self, window: &Window) {
        if let Some(PointerDrag::Move(drag)) = &mut self.drag
            && std::mem::take(&mut drag.outside)
        {
            window.set_item_drag_image(None);
        }
    }

    /// Follows the drag past the window's edge, and to its end there.
    pub(super) fn watch_carried(cx: &Context<Self>) -> impl IntoElement + use<> {
        let files = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &FileDropEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let _ = files.update(cx, |files, cx| match event {
                        FileDropEvent::Exited => files.carry_out(window, cx),
                        // A drop in the window came before this, as the
                        // button's release.
                        FileDropEvent::Ended if files.drag.take().is_some() => cx.notify(),
                        _ => {}
                    });
                });
            },
        )
        .absolute()
        .size_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_cut_to_fit() {
        // Ten wide for each letter.
        let width = |text: &str| Some(text.chars().count() as f32 * 10.0);
        assert_eq!(
            fitting("short.txt", width),
            Some(("short.txt".into(), 90.0))
        );
        let (name, across) = fitting("ñandú, a name that goes on and on.txt", width).unwrap();
        assert_eq!(name, "ñandú, a name tha…");
        assert_eq!(across, 180.0);
    }

    #[test]
    fn names_are_text_in_the_picture() {
        assert_eq!(escaped("a<b> & \"c\"\n"), "a&lt;b&gt; &amp; &quot;c&quot;");
    }
}
