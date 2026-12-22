//! Gallery's own 24-unit stroked icons alongside `denial_look_gpui::Assets`.
//! Keeps the gallery self-contained while staying in the exact visual
//! vocabulary of the shared icon set.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Pixels, Result, SharedString, Svg, prelude::*, svg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    HeartFilled,
    Crop,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
    Play,
    Pause,
    SoundOff,
    Video,
    External,
    Wallpaper,
    Sort,
    Check,
    ZoomIn,
    ZoomOut,
}

const ALL: [Glyph; 16] = [
    Glyph::HeartFilled,
    Glyph::Crop,
    Glyph::RotateLeft,
    Glyph::RotateRight,
    Glyph::FlipHorizontal,
    Glyph::FlipVertical,
    Glyph::Play,
    Glyph::Pause,
    Glyph::SoundOff,
    Glyph::Video,
    Glyph::External,
    Glyph::Wallpaper,
    Glyph::Sort,
    Glyph::Check,
    Glyph::ZoomIn,
    Glyph::ZoomOut,
];

impl Glyph {
    fn name(self) -> &'static str {
        match self {
            Glyph::HeartFilled => "heart-filled",
            Glyph::Crop => "crop",
            Glyph::RotateLeft => "rotate-left",
            Glyph::RotateRight => "rotate-right",
            Glyph::FlipHorizontal => "flip-horizontal",
            Glyph::FlipVertical => "flip-vertical",
            Glyph::Play => "play",
            Glyph::Pause => "pause",
            Glyph::SoundOff => "sound-off",
            Glyph::Video => "video",
            Glyph::External => "external",
            Glyph::Wallpaper => "wallpaper",
            Glyph::Sort => "sort",
            Glyph::Check => "check",
            Glyph::ZoomIn => "zoom-in",
            Glyph::ZoomOut => "zoom-out",
        }
    }

    fn shapes(self) -> &'static str {
        match self {
            Glyph::HeartFilled => {
                r#"<path fill="black" d="M12 20s-7.5-4.6-7.5-10.2A4.3 4.3 0 0112 7a4.3 4.3 0 017.5 2.8C19.5 15.4 12 20 12 20z"/>"#
            }
            Glyph::Crop => {
                r#"<path d="M6.5 3v13.5A1 1 0 007.5 17.5H21M3 6.5h13.5a1 1 0 011 1V21"/>"#
            }
            Glyph::RotateLeft => {
                r#"<path d="M4.5 12a7.5 7.5 0 102.2-5.3L4.5 9M4.5 4.5V9H9"/>"#
            }
            Glyph::RotateRight => {
                r#"<path d="M19.5 12a7.5 7.5 0 11-2.2-5.3L19.5 9M19.5 4.5V9H15"/>"#
            }
            Glyph::FlipHorizontal => {
                r#"<path d="M12 3.5v17M8.5 7.5L4 17.5h4.5zM15.5 7.5L20 17.5h-4.5z"/>"#
            }
            Glyph::FlipVertical => {
                r#"<path d="M3.5 12h17M7.5 8.5L17.5 4v4.5zM7.5 15.5L17.5 20v-4.5z"/>"#
            }
            Glyph::Play => r#"<path fill="black" d="M7.5 5.5l11 6.5-11 6.5z"/>"#,
            Glyph::Pause => {
                r#"<path fill="black" d="M7.5 6h2.5v12H7.5zM14 6h2.5v12H14z"/>"#
            }
            Glyph::SoundOff => r#"<path d="M4 9h4l5-4v14l-5-4H4zM17 9.5l5 5M22 9.5l-5 5"/>"#,
            Glyph::Video => {
                r#"<rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10l5-3v10l-5-3"/>"#
            }
            Glyph::External => {
                r#"<path d="M14 4.5h5.5V10M11 13l8.5-8.5M18 13.5V18a1.5 1.5 0 01-1.5 1.5H6A1.5 1.5 0 014.5 18V7.5A1.5 1.5 0 016 6h4.5"/>"#
            }
            Glyph::Wallpaper => {
                r#"<rect x="3" y="4.5" width="18" height="15" rx="2"/><circle cx="8.5" cy="9.5" r="1.5"/><path d="M4.5 17.5l4.5-4.5 3 3 3.5-4 4 5.5"/>"#
            }
            Glyph::Sort => r#"<path d="M4 7h16M7 12h10M10 17h4"/>"#,
            Glyph::Check => r#"<path d="M5 12.5l4.5 4.5L19.5 7"/>"#,
            Glyph::ZoomIn => {
                r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5M11 8v6M8 11h6"/>"#
            }
            Glyph::ZoomOut => {
                r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5M8 11h6"/>"#
            }
        }
    }

    fn path(self) -> String {
        format!("gallery-icons/{}.svg", self.name())
    }
}

pub fn glyph(glyph: Glyph, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(glyph.path())
        .flex_none()
        .size(size)
        .text_color(color)
}

/// Serves both `denial_look_gpui::Assets` (`icons/`) and gallery's own icons
/// (`gallery-icons/`).
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path
            .strip_prefix("gallery-icons/")
            .and_then(|file| file.strip_suffix(".svg"))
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
        let mut out = denial_look_gpui::Assets.list(path)?;
        out.extend(
            ALL.iter()
                .map(|icon| SharedString::from(icon.path()))
                .filter(|icon_path| icon_path.starts_with(path)),
        );
        Ok(out)
    }
}
