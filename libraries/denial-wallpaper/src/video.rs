//! A video as wallpaper. Phonewave's `video-wallpaper` plays it: it says
//! whether the device can (`check`), takes a picture of it (`still`), and its
//! user unit plays the one `~/.config/denial/video-wallpaper.conf` names, a
//! line of `video = PATH`. An `output = CONNECTOR` line there is the person's
//! own, and any other: they are kept. No file, no video.

use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{on_path, paths};

const PROGRAM: &str = "video-wallpaper";
pub(crate) const UNIT: &str = "video-wallpaper.service";

/// The files the player takes, by extension.
pub fn is_video(file: &Path) -> bool {
    file.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["mp4", "m4v", "mov"]
                .iter()
                .any(|video| extension.eq_ignore_ascii_case(video))
        })
}

/// Whether a video can be the wallpaper here.
pub fn installed() -> bool {
    on_path(PROGRAM)
}

/// Whether this device can play `video`, or the player's sentence why not.
/// Blocks.
pub fn check(video: &Path) -> Result<(), String> {
    run(Command::new(PROGRAM).arg("check").arg(video))
}

/// Writes the first frame of `video` to `to`, a PNG, at most `longest`
/// pixels long when given; the player writes it beside `to` and renames it.
/// Blocks.
pub fn still(video: &Path, to: &Path, longest: Option<u32>) -> Result<(), String> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    let mut command = Command::new(PROGRAM);
    command.arg("still").arg(video).arg(to);
    if let Some(longest) = longest {
        command.arg(longest.to_string());
    }
    run(&mut command)?;
    if to.is_file() {
        Ok(())
    } else {
        Err("The video has no picture".to_owned())
    }
}

/// Runs the player's `command`; what it said last when it fails.
fn run(command: &mut Command) -> Result<(), String> {
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| line.strip_prefix("video-wallpaper: ").unwrap_or(line))
        .unwrap_or("This video cannot be a wallpaper")
        .to_owned())
}

/// The video that plays, as the configuration says; none without the player.
pub fn playing() -> Option<PathBuf> {
    if !installed() {
        return None;
    }
    let text = std::fs::read_to_string(paths::video_config()?).ok()?;
    video_of(&text)
}

/// The value of `text`'s first line for `wanted`, as the player reads it.
fn value<'a>(text: &'a str, wanted: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == wanted)
        .map(|(_, value)| value.trim().trim_matches('"'))
}

fn video_of(text: &str) -> Option<PathBuf> {
    value(text, "video")
        .filter(|video| !video.is_empty())
        .map(PathBuf::from)
}

/// `text` naming `video`, its other lines as they were.
fn with_video(text: &str, video: &str) -> String {
    let named = format!("video = {video}");
    let is_video = |line: &str| {
        line.split_once('=')
            .is_some_and(|(key, _)| key.trim() == "video")
    };
    let mut placed = false;
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if !is_video(line) {
            lines.push(line);
        } else if !placed {
            lines.push(&named);
            placed = true;
        }
    }
    if !placed {
        lines.insert(0, &named);
    }
    lines.join("\n") + "\n"
}

/// `text` without its video; None when nothing else is in it.
fn without_video(text: &str) -> Option<String> {
    let rest: Vec<&str> = text
        .lines()
        .filter(|line| {
            line.split_once('=')
                .is_none_or(|(key, _)| key.trim() != "video")
        })
        .collect();
    rest.iter()
        .any(|line| !line.trim().is_empty())
        .then(|| rest.join("\n") + "\n")
}

/// Where the person's own lines wait while no video plays.
fn resting(config: &Path) -> PathBuf {
    config.with_extension("conf.off")
}

/// Names `video` in the configuration.
pub(crate) fn write(config: &Path, video: &Path) -> std::io::Result<()> {
    let named = video
        .to_str()
        .filter(|name| !name.contains(['\n', '\r']))
        .ok_or_else(|| {
            std::io::Error::new(
                ErrorKind::InvalidInput,
                "The file's name cannot be written down",
            )
        })?;
    let resting = resting(config);
    let text = std::fs::read_to_string(config)
        .or_else(|_| std::fs::read_to_string(&resting))
        .unwrap_or_default();
    paths::write_whole(config, with_video(&text, named).as_bytes())?;
    gone(&resting)
}

/// Takes the configuration away, putting the person's own lines by for the
/// next video.
pub(crate) fn remove(config: &Path) -> std::io::Result<()> {
    if let Some(rest) = std::fs::read_to_string(config)
        .ok()
        .and_then(|text| without_video(&text))
    {
        paths::write_whole(&resting(config), rest.as_bytes())?;
    }
    gone(config)
}

/// Removes `file`; one that is not there is as good.
pub(crate) fn gone(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The digits in a still's name that tell two videos with one name apart.
const MARK: usize = 16;

/// The still of `video` in `folder`: the video's name and, for the file as
/// it is now, a mark.
pub(crate) fn still_file(folder: &Path, video: &Path) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let metadata = std::fs::metadata(video).ok();
    (
        video,
        metadata.as_ref().map(std::fs::Metadata::len),
        metadata.and_then(|metadata| metadata.modified().ok()),
    )
        .hash(&mut hasher);
    let name: String = video
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    folder.join(format!("{name}-{:0MARK$x}.png", hasher.finish()))
}

/// The video's name in the name of its still; None for another picture.
pub(crate) fn still_name(file: &Path) -> Option<String> {
    if file.parent() != paths::stills().as_deref() {
        return None;
    }
    let stem = file.file_stem()?.to_str()?;
    let (name, mark) = stem.rsplit_once('-')?;
    (mark.len() == MARK && !name.is_empty()).then(|| name.to_owned())
}

/// Removes the stills in `folder` that are none of `used`, resources as the
/// shell names them.
pub(crate) fn forget_stills<'a>(folder: &Path, used: impl Iterator<Item = &'a str>) {
    let used: Vec<&Path> = used
        .filter_map(|resource| resource.strip_prefix("file:"))
        .map(Path::new)
        .collect();
    let Ok(files) = std::fs::read_dir(folder) else {
        return;
    };
    for file in files.flatten().map(|entry| entry.path()) {
        if file.extension().is_some_and(|extension| extension == "png")
            && !used.contains(&file.as_path())
            && let Err(error) = gone(&file)
        {
            eprintln!("wallpaper: removing {}: {error}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("denial-wallpaper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_persons_own_lines_stay() {
        let mine = "# the big one\noutput = DP-4\nvideo = /old.mp4\n";
        assert_eq!(
            with_video(mine, "/new one.mp4"),
            "# the big one\noutput = DP-4\nvideo = /new one.mp4\n"
        );
        assert_eq!(with_video("", "/a.mp4"), "video = /a.mp4\n");
        assert_eq!(
            with_video("output=DP-4", "/a.mp4"),
            "video = /a.mp4\noutput=DP-4\n"
        );
        assert_eq!(
            without_video(mine).as_deref(),
            Some("# the big one\noutput = DP-4\n")
        );
        assert_eq!(without_video("video = /a.mp4\n"), None);
        assert_eq!(video_of("video = \"/a b.mp4\"\n"), Some("/a b.mp4".into()));
        assert_eq!(video_of("video =\n"), None);
    }

    #[test]
    fn a_stopped_video_leaves_no_file_and_the_output_for_the_next() {
        let folder = folder("config");
        let config = folder.join("video-wallpaper.conf");
        std::fs::write(&config, "video = /a.mp4\noutput = DP-4\n").unwrap();
        remove(&config).unwrap();
        assert!(!config.exists());
        write(&config, Path::new("/b.mp4")).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert_eq!(text, "video = /b.mp4\noutput = DP-4\n");
        assert!(!resting(&config).exists());
        // With no line of the person's nothing is put by.
        std::fs::write(&config, "video = /a.mp4\n").unwrap();
        remove(&config).unwrap();
        remove(&config).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        assert!(write(&config, Path::new("/two\nlines.mp4")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_our_own_unused_stills_go() {
        let folder = folder("stills");
        for name in ["a-0.png", "b-0.png", "notes.txt"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        let used = crate::resource(&folder.join("b-0.png"));
        forget_stills(&folder, ["asset:x", used.as_str()].into_iter());
        let mut left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["b-0.png", "notes.txt"]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_still_is_called_after_its_video() {
        let stills = paths::stills().unwrap();
        let still = still_file(&stills, Path::new("/v/rain-on glass.mp4"));
        assert_eq!(still_name(&still).as_deref(), Some("rain-on glass"));
        assert_eq!(crate::name(&crate::resource(&still)), "rain-on glass");
        assert_eq!(still_name(Path::new("/p/rain-0123456789abcdef.png")), None);
        assert!(is_video(Path::new("a.MP4")) && !is_video(Path::new("a.mkv")));
    }
}
