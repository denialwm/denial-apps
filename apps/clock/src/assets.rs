//! Composite GPUI `AssetSource` serving `denial_look_gpui::Assets` plus a few
//! Clock-specific 24-unit stroked SVG icons.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Pixels, Result, SharedString, Svg, prelude::*, svg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockIcon {
    Alarm,
    Globe,
    Stopwatch,
    Play,
    Lap,
}

const ALL: [ClockIcon; 5] = [
    ClockIcon::Alarm,
    ClockIcon::Globe,
    ClockIcon::Stopwatch,
    ClockIcon::Play,
    ClockIcon::Lap,
];

impl ClockIcon {
    fn name(self) -> &'static str {
        match self {
            ClockIcon::Alarm => "alarm",
            ClockIcon::Globe => "globe",
            ClockIcon::Stopwatch => "stopwatch",
            ClockIcon::Play => "play",
            ClockIcon::Lap => "lap",
        }
    }

    fn shapes(self) -> &'static str {
        match self {
            ClockIcon::Alarm => {
                r#"<circle cx="12" cy="13" r="7.5"/><path d="M12 9.5V13l2.5 1.8M5 4.5L3 6.5M19 4.5l2 2M6.5 19.5L5 21M17.5 19.5L19 21"/>"#
            }
            ClockIcon::Globe => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/>"#
            }
            ClockIcon::Stopwatch => {
                r#"<circle cx="12" cy="13.5" r="7.5"/><path d="M9.5 2.5h5M12 2.5V6M12 13.5l3-3M17.5 7.5l1.5-1.5"/>"#
            }
            ClockIcon::Play => r#"<path d="M7 5.5v13l11-6.5z"/>"#,
            ClockIcon::Lap => r#"<path d="M6 4v16M6 5h10l-2 4.5 2 4.5H6"/>"#,
        }
    }

    fn path(self) -> String {
        format!("clock-icons/{}.svg", self.name())
    }
}

pub fn clock_icon(glyph: ClockIcon, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(glyph.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

pub struct ClockAssets;

impl AssetSource for ClockAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path
            .strip_prefix("clock-icons/")
            .and_then(|f| f.strip_suffix(".svg"))
        {
            return Ok(ALL.iter().find(|icon| icon.name() == name).map(|icon| {
                Cow::Owned(
                    format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
                        icon.shapes()
                    )
                    .into_bytes(),
                )
            }));
        }
        denial_look_gpui::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = denial_look_gpui::Assets.list(path)?;
        items.extend(
            ALL.iter()
                .map(|icon| SharedString::from(icon.path()))
                .filter(|icon_path| icon_path.starts_with(path)),
        );
        Ok(items)
    }
}
