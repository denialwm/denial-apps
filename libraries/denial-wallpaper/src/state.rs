//! The shell's wallpaper file, `$XDG_STATE_HOME/denial/wallpaper`: JSON
//! naming the picture for every screen, and for each monitor with one of its
//! own. The shell watches it and shows a change at once.

use serde_json::{Value, json};

use crate::plan::Picture;
use crate::{DENIAL, Placement, number, paths};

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

/// Shows `picture` on every screen without one of its own, or on the monitor
/// named `output` alone; monitors keep theirs. The file keeps its version
/// and its dimming.
pub fn put(state: &mut Value, picture: &Picture, output: Option<&str>) {
    match output {
        Some(name) => entry(state, "outputs", name, json!(picture.resource)),
        None => {
            state["all"] = json!(picture.resource);
            forget_built_in(state, "outputs");
        }
    }
    put_placement(state, picture.placement, output);
}

fn put_placement(state: &mut Value, placement: Placement, output: Option<&str>) {
    if let Some(name) = output {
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
    forget_built_in(state, "outputAlignments");
    forget_built_in(state, "outputZooms");
}

/// Shows `resource` on the monitor named `output` alone, placed afresh.
pub fn set_monitor(resource: &str, output: &str) -> std::io::Result<()> {
    let _turn = crate::apply::turn();
    let mut state = read();
    let picture = Picture::new(resource);
    put(&mut state, &picture, Some(output));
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
    put_placement(&mut state, placement, output);
    write(&state)
}

/// Sets `name`'s entry in the map at `key`, making the map when missing.
fn entry(state: &mut Value, key: &str, name: &str, value: Value) {
    if !state[key].is_object() {
        state[key] = json!({});
    }
    state[key][name] = value;
}

/// Drops the built-in screens' entries from the map at `key`: the device's
/// own picture and placement are the ones for every screen.
fn forget_built_in(state: &mut Value, key: &str) {
    if let Some(map) = state[key].as_object_mut() {
        map.retain(|name, _| !internal(name));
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
        put(&mut state, &Picture::new("file:/new.jpg"), None);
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
        put(&mut state, &own, Some("DP-1"));
        assert_eq!(picture(&state, Some("DP-1")), own);
        assert_eq!(picture(&state, None), Picture::new("file:/new.jpg"));
        assert_eq!(
            resources(&state).collect::<Vec<_>>(),
            ["file:/new.jpg", "file:/monitor.jpg"]
        );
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
