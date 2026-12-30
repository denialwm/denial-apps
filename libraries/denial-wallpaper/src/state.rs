//! The shell's wallpaper file, `$XDG_STATE_HOME/denial/wallpaper`: JSON
//! naming the picture for every screen, and for each monitor with one of its
//! own. The shell watches it and shows a change at once.

use serde_json::{Value, json};

use crate::plan::Picture;
use crate::{DENIAL, Placement, mobile, number, paths};

/// The screens a picture or a placement is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screens<'a> {
    /// Every display of a desktop, as "All displays" is in the shell's
    /// picker: none keeps a picture of its own.
    All,
    /// A phone's own screen. A monitor beside it is set apart from it, and
    /// keeps the picture it has of its own.
    Phone,
    /// The monitor of this name alone.
    Monitor(&'a str),
}

impl Screens<'_> {
    /// The screens home or the desktop is on here.
    pub(crate) fn home() -> Self {
        if mobile() {
            Screens::Phone
        } else {
            Screens::All
        }
    }
}

/// Whether `name` is the device's own panel, as Denial tells its outputs
/// apart: the panels of phones and laptops.
pub fn internal(name: &str) -> bool {
    ["DSI-", "eDP-", "LVDS-"]
        .iter()
        .any(|panel| name.starts_with(panel))
}

/// The shell's file; an empty one's when there is none.
pub fn read() -> Value {
    paths::state_file()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"version": 5}))
}

pub(crate) fn write(state: &Value) -> std::io::Result<()> {
    let path = paths::state_file().ok_or(std::io::ErrorKind::NotFound)?;
    paths::write_whole(&path, &serde_json::to_vec(state)?)
}

/// What the phone or the desktop shows, or the monitor named `output`, and
/// where it sits. The shell's picker can give the device's own panel an entry
/// of its own, which is then what it shows.
pub fn picture(state: &Value, output: Option<&str>) -> Picture {
    let own = |key: &str| match output {
        Some(name) => &state[key][name],
        None => state[key]
            .as_object()
            .and_then(|map| map.iter().find(|(name, _)| internal(name)))
            .map_or(&Value::Null, |(_, own)| own),
    };
    let at = |axis: &str, whole: &str| {
        number(&own("outputAlignments")[axis])
            .or_else(|| number(&state[whole]))
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0)
    };
    Picture {
        resource: own("outputs")
            .as_str()
            .or_else(|| state["all"].as_str())
            .unwrap_or(DENIAL)
            .to_owned(),
        placement: Placement {
            x: at("x", "alignmentX"),
            y: at("y", "alignmentY"),
            zoom: number(own("outputZooms"))
                .or_else(|| number(&state["zoom"]))
                .unwrap_or(1.0)
                .clamp(1.0, crate::MAX_ZOOM),
        },
    }
}

/// Every picture the file names.
pub(crate) fn resources(state: &Value) -> impl Iterator<Item = &str> {
    state["all"].as_str().into_iter().chain(
        state["outputs"]
            .as_object()
            .into_iter()
            .flat_map(|outputs| outputs.values())
            .filter_map(Value::as_str),
    )
}

/// The displays that show a picture of their own instead of the one for
/// every display, by name.
pub fn own(state: &Value) -> impl Iterator<Item = &str> {
    state["outputs"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, picture)| picture.is_string() && **picture != state["all"])
        .map(|(name, _)| name.as_str())
}

/// Shows `picture` on `screens`. The file keeps its version and its dimming.
pub fn put(state: &mut Value, picture: &Picture, screens: Screens) {
    match screens {
        Screens::Monitor(name) => entry(state, "outputs", name, json!(picture.resource)),
        _ => {
            state["all"] = json!(picture.resource);
            // A built-in screen's picture is the one for every screen.
            keep(state, "outputs", |name| {
                screens == Screens::Phone && !internal(name)
            });
        }
    }
    put_placement(state, picture.placement, screens);
}

fn put_placement(state: &mut Value, placement: Placement, screens: Screens) {
    if let Screens::Monitor(name) = screens {
        entry(
            state,
            "outputAlignments",
            name,
            json!({"x": placement.x, "y": placement.y}),
        );
        entry(state, "outputZooms", name, json!(placement.zoom));
        return;
    }
    // The anchors older shells read, as the shell names them.
    let anchor = |at: f32, names: [&'static str; 3]| match at {
        at if at < -0.5 => names[0],
        at if at > 0.5 => names[2],
        _ => names[1],
    };
    state["alignmentX"] = json!(placement.x);
    state["alignmentY"] = json!(placement.y);
    state["horizontalAlignment"] = json!(anchor(placement.x, ["left", "center", "right"]));
    state["verticalAlignment"] = json!(anchor(placement.y, ["top", "center", "bottom"]));
    state["zoom"] = json!(placement.zoom);
    // On a desktop a place of its own is kept only with a picture of its
    // own, which is not the one that moves.
    let own: Vec<String> = own(state).map(str::to_owned).collect();
    for key in ["outputAlignments", "outputZooms"] {
        keep(state, key, |name| {
            !internal(name) && (screens == Screens::Phone || own.iter().any(|own| own == name))
        });
    }
}

/// Shows `resource` on the monitor named `output` alone, placed afresh.
pub fn set_monitor(resource: &str, output: &str) -> std::io::Result<()> {
    let _turn = crate::apply::turn();
    let mut state = read();
    let picture = Picture::new(resource);
    put(&mut state, &picture, Screens::Monitor(output));
    write(&state)
}

/// Places what the phone or the desktop shows, or the monitor named
/// `output`.
pub fn place(placement: Placement, output: Option<&str>) -> std::io::Result<()> {
    let _turn = crate::apply::turn();
    let mut state = read();
    if state["all"].is_null() {
        state["all"] = json!(DENIAL);
    }
    let screens = output.map_or_else(Screens::home, Screens::Monitor);
    put_placement(&mut state, placement, screens);
    write(&state)
}

/// Sets `name`'s entry in the map at `key`, making the map when missing.
fn entry(state: &mut Value, key: &str, name: &str, value: Value) {
    if !state[key].is_object() {
        state[key] = json!({});
    }
    state[key][name] = value;
}

/// Keeps in the map at `key` only the screens `kept` says to.
fn keep(state: &mut Value, key: &str, kept: impl Fn(&str) -> bool) {
    if let Some(map) = state.get_mut(key).and_then(Value::as_object_mut) {
        map.retain(|name, _| kept(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_keeps_the_monitors_own() {
        let mut state = json!({
            "all": "a",
            "darkness": 0.2,
            "outputs": {"DSI-1": "b", "DP-1": "c"},
            "outputAlignments": {"DSI-1": {"x": 1, "y": 0}, "DP-1": {"x": -1, "y": 0}},
        });
        put(&mut state, &Picture::new("file:/new.jpg"), Screens::Phone);
        assert_eq!(state["all"], json!("file:/new.jpg"));
        assert_eq!(state["darkness"], json!(0.2));
        assert_eq!(state["outputs"], json!({"DP-1": "c"}));
        assert_eq!(
            state["outputAlignments"],
            json!({"DP-1": {"x": -1, "y": 0}})
        );
        let own = Picture {
            resource: "file:/monitor.jpg".into(),
            placement: Placement {
                x: 0.5,
                y: 0.0,
                zoom: 2.0,
            },
        };
        put(&mut state, &own, Screens::Monitor("DP-1"));
        assert_eq!(picture(&state, Some("DP-1")), own);
        assert_eq!(picture(&state, None), Picture::new("file:/new.jpg"));
        assert_eq!(
            resources(&state).collect::<Vec<_>>(),
            ["file:/new.jpg", "file:/monitor.jpg"]
        );
    }

    /// denialwm/denial-apps#39: a display with an entry of its own never
    /// showed what was picked for all.
    #[test]
    fn a_desktops_picture_is_every_displays() {
        let mut state = json!({
            "version": 5,
            "all": "file:/old.png",
            "darkness": 0.2,
            "outputs": {"HDMI-A-1": "file:/old_4x.png", "eDP-1": "file:/panel.png"},
            "outputAlignments": {"HDMI-A-1": {"x": 1, "y": 0}},
            "outputZooms": {"HDMI-A-1": 2.0},
            "outputDarkness": {"HDMI-A-1": 0.5},
        });
        assert_eq!(own(&state).collect::<Vec<_>>(), ["HDMI-A-1", "eDP-1"]);
        let new = Picture::new("file:/new.png");
        put(&mut state, &new, Screens::All);
        assert_eq!(own(&state).count(), 0);
        for output in [None, Some("HDMI-A-1"), Some("eDP-1")] {
            assert_eq!(picture(&state, output), new);
        }
        // Dimming is not the picture's: it stays.
        assert_eq!(state["darkness"], json!(0.2));
        assert_eq!(state["outputDarkness"], json!({"HDMI-A-1": 0.5}));
    }

    #[test]
    fn moving_a_desktops_picture_moves_it_wherever_it_shows() {
        let mut state = json!({
            "all": "file:/a.png",
            "outputs": {"DP-1": "file:/a.png", "DP-2": "file:/own.png"},
            "outputAlignments": {"DP-1": {"x": 1, "y": 0}, "DP-2": {"x": -1, "y": 0}, "DP-3": {"x": 1, "y": 1}},
            "outputZooms": {"DP-2": 3.0, "DP-3": 2.0},
        });
        let moved = Placement {
            x: 0.5,
            y: -0.5,
            zoom: 1.5,
        };
        put_placement(&mut state, moved, Screens::All);
        for output in ["DP-1", "DP-3"] {
            assert_eq!(picture(&state, Some(output)).placement, moved);
        }
        // Another picture stays where it was put.
        let other = picture(&state, Some("DP-2"));
        assert_eq!(other.resource, "file:/own.png");
        assert_eq!((other.placement.x, other.placement.zoom), (-1.0, 3.0));
    }

    #[test]
    fn the_panels_own_entry_is_what_it_shows() {
        let state = json!({
            "all": "a", "zoom": 1.5,
            "outputs": {"DP-1": "c", "DSI-1": "b"},
            "outputZooms": {"DSI-1": 3.0},
        });
        let shown = picture(&state, None);
        assert_eq!((shown.resource.as_str(), shown.placement.zoom), ("b", 3.0));
    }

    #[test]
    fn a_file_that_says_nothing_shows_denials_own() {
        assert_eq!(picture(&json!({"version": 5}), None), Picture::new(DENIAL));
    }

    #[test]
    fn a_place_out_of_range_is_brought_back() {
        let state = json!({"all": "a", "alignmentX": -4, "zoom": 0.2});
        let placement = picture(&state, None).placement;
        assert_eq!((placement.x, placement.zoom), (-1.0, 1.0));
    }
}
