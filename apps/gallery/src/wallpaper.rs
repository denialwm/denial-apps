//! Setting a photo as Denial's wallpaper: writes `$XDG_STATE_HOME/denial/wallpaper`
//! in the exact format Denial's shell and Settings watch, and triggers
//! `wallpaper-depth` in the background when installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn state_file() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })
        .map(|dir| dir.join("denial/wallpaper"))
}

/// Built-in panel names (phone and laptop screens) that follow `"all"`
/// rather than keeping an external monitor override, matching Settings.
fn is_built_in_output(name: &str) -> bool {
    name.starts_with("DSI-")
        || name.starts_with("eDP-")
        || name.starts_with("LVDS-")
        || name.eq_ignore_ascii_case("Built-in")
}

/// Sets `photo` as Denial's wallpaper across the default display(s), keeping
/// existing version, dimming and external-monitor overrides intact.
pub fn set_as_wallpaper(photo: &Path) -> std::io::Result<()> {
    let canonical = std::fs::canonicalize(photo).unwrap_or_else(|_| photo.to_path_buf());
    let path = state_file().ok_or(std::io::ErrorKind::NotFound)?;
    set_in_state_file(&path, &canonical)?;
    if depth_installed() {
        make_depth(&canonical);
    }
    Ok(())
}

fn set_in_state_file(state_path: &Path, photo: &Path) -> std::io::Result<()> {
    let mut state = std::fs::read(state_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "version": 5 }));

    state["all"] = json!(format!("file:{}", photo.display()));
    for key in ["outputs", "outputAlignments", "outputZooms"] {
        if let Some(map) = state[key].as_object_mut() {
            map.retain(|name, _| !is_built_in_output(name));
        }
    }
    state["alignmentX"] = json!(0.0);
    state["alignmentY"] = json!(0.0);
    state["horizontalAlignment"] = json!("center");
    state["verticalAlignment"] = json!("center");
    state["zoom"] = json!(1.0);

    if let Some(folder) = state_path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = state_path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(&state)?)?;
    std::fs::rename(&temporary, state_path)
}

fn depth_installed() -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join("wallpaper-depth").is_file())
    })
}

fn make_depth(file: &Path) {
    let started = Command::new("nice")
        .args(["-n", "19", "wallpaper-depth", "mask"])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("gallery: starting wallpaper-depth: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_wallpaper_state_preserving_external_monitors() {
        let dir = std::env::temp_dir().join(format!("denial-gallery-wp-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let state_path = dir.join("wallpaper");
        std::fs::write(
            &state_path,
            serde_json::to_vec(&json!({
                "version": 5,
                "dim": 0.2,
                "outputs": { "DSI-1": "file:/old.jpg", "DP-1": "file:/desk.jpg" },
                "outputAlignments": { "DSI-1": {"x": 0.5, "y": 0.0}, "DP-1": {"x": -0.5, "y": 0.0} }
            }))
            .unwrap(),
        )
        .unwrap();

        set_in_state_file(&state_path, Path::new("/home/user/Pictures/sunset.jpg")).unwrap();
        let saved: Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(saved["all"], json!("file:/home/user/Pictures/sunset.jpg"));
        assert_eq!(saved["dim"], json!(0.2));
        assert_eq!(saved["outputs"], json!({ "DP-1": "file:/desk.jpg" }));
        assert_eq!(
            saved["outputAlignments"],
            json!({ "DP-1": {"x": -0.5, "y": 0.0} })
        );
        assert_eq!(saved["zoom"], json!(1.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
