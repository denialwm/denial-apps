//! A camera flash or torch on the LED class: `/sys/class/leds/*:flash*`
//! first, then `*:torch*`. The window only asks whether one is there; the
//! camera thread turns it on for torch and for the burst, and off when the
//! photo is in, the front camera is open, or the window goes away.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

const LEDS: &str = "/sys/class/leds";

/// A writable flash or torch LED, if the device has one.
pub struct Led {
    brightness: PathBuf,
    strobe: Option<PathBuf>,
    max: u32,
    /// We turned it on; Drop then turns it off, and leaves a torch the
    /// user had on from elsewhere alone if we never did.
    lit: bool,
}

impl Led {
    /// The first writable `*:flash*` LED, or a `*:torch*` if there is no
    /// flash.
    pub fn discover() -> Option<Self> {
        Self::discover_in(Path::new(LEDS))
    }

    fn discover_in(leds: &Path) -> Option<Self> {
        let entries = fs::read_dir(leds).ok()?;
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        pick(&names, leds, is_flash).or_else(|| pick(&names, leds, is_torch))
    }

    /// Torch while previewing, and the light on the burst: the LED class
    /// brightness, which stays on until `off`. A hardware strobe's timeout
    /// can end before braun's burst is in.
    pub fn on(&mut self) {
        if write(&self.brightness, self.max.max(1)) {
            self.lit = true;
        }
    }

    /// Turns the LED off, and a strobe if this LED has one.
    pub fn off(&mut self) {
        if let Some(strobe) = &self.strobe {
            let _ = write(strobe, 0);
        }
        if write(&self.brightness, 0) {
            self.lit = false;
        }
    }
}

impl Drop for Led {
    fn drop(&mut self) {
        if self.lit {
            self.off();
        }
    }
}

fn pick(names: &[String], leds: &Path, want: fn(&str) -> bool) -> Option<Led> {
    names.iter().find_map(|name| {
        if !want(function(name)) {
            return None;
        }
        open(leds.join(name))
    })
}

fn open(root: PathBuf) -> Option<Led> {
    let brightness = root.join("brightness");
    if !writable(&brightness) {
        return None;
    }
    let max = fs::read_to_string(root.join("max_brightness"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .filter(|&max: &u32| max > 0)
        .unwrap_or(1);
    let strobe = {
        let path = root.join("flash_strobe");
        (path.exists() && root.join("flash_brightness").exists()).then_some(path)
    };
    Some(Led {
        brightness,
        strobe,
        max,
        lit: false,
    })
}

fn function(name: &str) -> &str {
    name.split_once(':').map(|(_, function)| function).unwrap_or(name)
}

fn is_flash(function: &str) -> bool {
    function == "flash" || function.starts_with("flash-") || function.starts_with("flash_")
}

fn is_torch(function: &str) -> bool {
    function == "torch" || function.starts_with("torch-") || function.starts_with("torch_")
}

fn writable(path: &Path) -> bool {
    OpenOptions::new().write(true).open(path).is_ok()
}

fn write(path: &Path, value: u32) -> bool {
    fs::write(path, format!("{value}\n")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn tree(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("camera-led-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn led(root: &Path, name: &str, max: &str, mode: u32) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("max_brightness"), max).unwrap();
        fs::write(dir.join("brightness"), "0").unwrap();
        fs::set_permissions(dir.join("brightness"), fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn prefers_a_writable_flash_over_a_torch() {
        let root = tree("prefer");
        led(&root, "white:torch", "255", 0o644);
        led(&root, "white:flash", "255", 0o644);
        led(&root, "rgb:logo", "255", 0o644);
        let found = Led::discover_in(&root).unwrap();
        assert!(found.brightness.ends_with("white:flash/brightness"));
        assert!(found.strobe.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_a_torch_when_the_flash_is_not_writable() {
        let root = tree("torch");
        led(&root, "white:flash", "255", 0o444);
        led(&root, "yellow:torch", "128", 0o644);
        let found = Led::discover_in(&root).unwrap();
        assert!(found.brightness.ends_with("yellow:torch/brightness"));
        assert_eq!(found.max, 128);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hides_when_nothing_is_writable() {
        let root = tree("none");
        led(&root, "white:flash", "255", 0o444);
        assert!(Led::discover_in(&root).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn notes_a_strobe_and_turns_the_led_off() {
        let root = tree("strobe");
        led(&root, "white:flash", "255", 0o644);
        fs::write(root.join("white:flash/flash_strobe"), "0").unwrap();
        fs::write(root.join("white:flash/flash_brightness"), "0").unwrap();
        fs::set_permissions(
            root.join("white:flash/flash_strobe"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let mut found = Led::discover_in(&root).unwrap();
        assert!(found.strobe.is_some());
        found.on();
        assert_eq!(
            fs::read_to_string(root.join("white:flash/brightness")).unwrap().trim(),
            "255"
        );
        found.off();
        assert_eq!(
            fs::read_to_string(root.join("white:flash/brightness")).unwrap().trim(),
            "0"
        );
        assert_eq!(
            fs::read_to_string(root.join("white:flash/flash_strobe")).unwrap().trim(),
            "0"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn drop_leaves_a_torch_we_did_not_light() {
        let root = tree("drop");
        led(&root, "white:flash", "255", 0o644);
        fs::write(root.join("white:flash/brightness"), "40").unwrap();
        {
            let found = Led::discover_in(&root).unwrap();
            assert!(!found.lit);
        }
        assert_eq!(fs::read_to_string(root.join("white:flash/brightness")).unwrap(), "40");
        let _ = fs::remove_dir_all(&root);
    }
}
