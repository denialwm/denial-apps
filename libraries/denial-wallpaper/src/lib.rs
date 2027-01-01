//! Denial's wallpapers, as the apps change them: Settings and Gallery both
//! set one through [`set`], so what a pick means is said once.
//!
//! Three files hold them. The shell's own,
//! `$XDG_STATE_HOME/denial/wallpaper`, names the picture of the home screen
//! and of each monitor ([`state`]). Denial's settings document names the lock
//! screen's when it has one of its own (`lockScreen.wallpaper`,
//! `lockScreen.wallpaperPlacement`) and where a video shows
//! (`appearance.liveWallpaperOn`). `~/.config/denial/video-wallpaper.conf`
//! names the video Phonewave's `video-wallpaper` plays ([`video`]).
//!
//! [`plan`] works out what a pick changes in them, without touching any;
//! [`set`] carries it out.

mod apply;
mod control;
mod paths;
pub mod plan;
pub mod state;
pub mod units;
pub mod video;

use std::path::Path;

use serde_json::{Value, json};

pub use apply::{Want, Wanted, set, working};
pub use plan::{Current, Picture, Places};

/// Denial's own wallpaper, as the shell names it.
pub const DENIAL: &str =
    "asset:packages/denial_flutter_sdk/assets/wallpapers/trails-h-accent-9-dark.png";

/// The largest zoom the shell takes.
pub const MAX_ZOOM: f32 = 4.0;

/// Where a wallpaper sits on the screen, as the shell draws it: scaled to
/// cover the screen, enlarged `zoom` times about the point that `x` and `y`
/// name, each from the leading edge at -1 to the trailing edge at 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Placement {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        }
    }
}

impl Placement {
    /// The picture's place in a `width` by `height` screen when it is
    /// `picture` pixels: its left and top edges and its size.
    pub fn frame(&self, (width, height): (f32, f32), picture: (u32, u32)) -> [f32; 4] {
        let (w, h) = (picture.0.max(1) as f32, picture.1.max(1) as f32);
        let scale = f32::max(width / w, height / h) * self.zoom;
        let (shown_w, shown_h) = (w * scale, h * scale);
        [
            (width - shown_w) * (self.x + 1.0) / 2.0,
            (height - shown_h) * (self.y + 1.0) / 2.0,
            shown_w,
            shown_h,
        ]
    }

    /// The placement kept as `{"x", "y", "zoom"}`; what is missing or out of
    /// range is as an untouched picture has it.
    pub fn read(kept: &Value) -> Self {
        let rest = Placement::default();
        Placement {
            x: number(&kept["x"]).unwrap_or(rest.x).clamp(-1.0, 1.0),
            y: number(&kept["y"]).unwrap_or(rest.y).clamp(-1.0, 1.0),
            zoom: number(&kept["zoom"])
                .unwrap_or(rest.zoom)
                .clamp(1.0, MAX_ZOOM),
        }
    }

    pub fn kept(&self) -> Value {
        json!({"x": self.x, "y": self.y, "zoom": self.zoom})
    }
}

fn number(value: &Value) -> Option<f32> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .map(|number| number as f32)
}

/// How the shell names the picture in `file`.
pub fn resource(file: &Path) -> String {
    format!("file:{}", file.display())
}

/// Whether this is a phone or a tablet: Denial says so to what it starts.
/// Elsewhere the lock screen has no video, and home is called the desktop.
pub fn mobile() -> bool {
    std::env::var("DENIAL_SHELL_PROFILE").as_deref() == Ok("mobile")
}

/// What a wallpaper is called in a row: its file's name, a video's for the
/// still of one, or Denial.
pub fn name(resource: &str) -> String {
    let Some(path) = resource.strip_prefix("file:") else {
        return "Denial".to_owned();
    };
    let path = Path::new(path);
    if let Some(name) = video::still_name(path) {
        return name;
    }
    path.file_stem().map_or_else(
        || path.display().to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

/// Whether the program `name` is on `PATH`.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|folder| !folder.as_os_str().is_empty() && folder.join(name).is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_covers_then_zooms() {
        // A square on a 100 by 200 screen covers it 200 wide.
        let centred = Placement::default();
        assert_eq!(
            centred.frame((100.0, 200.0), (50, 50)),
            [-50.0, 0.0, 200.0, 200.0]
        );
        let left = Placement { x: -1.0, ..centred };
        assert_eq!(
            left.frame((100.0, 200.0), (50, 50)),
            [0.0, 0.0, 200.0, 200.0]
        );
        let zoomed = Placement {
            zoom: 2.0,
            y: 1.0,
            ..centred
        };
        assert_eq!(
            zoomed.frame((100.0, 200.0), (50, 50)),
            [-150.0, -200.0, 400.0, 400.0]
        );
    }

    #[test]
    fn a_kept_placement_is_read_within_its_bounds() {
        let placement = Placement {
            x: 0.5,
            y: -1.0,
            zoom: 2.0,
        };
        assert_eq!(Placement::read(&placement.kept()), placement);
        assert_eq!(Placement::read(&Value::Null), Placement::default());
        assert_eq!(
            Placement::read(&json!({"x": -7, "y": "left", "zoom": 90})),
            Placement {
                x: -1.0,
                y: 0.0,
                zoom: MAX_ZOOM
            }
        );
    }

    #[test]
    fn names_come_from_files() {
        assert_eq!(name("file:/home/a/Pictures/Wallpapers/dunes.jpg"), "dunes");
        assert_eq!(name(DENIAL), "Denial");
    }
}
