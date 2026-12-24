//! A video as wallpaper. Phonewave's `video-wallpaper` plays it: its `still`
//! takes a picture of a video this device can play and refuses any other, and
//! its user unit plays the one `~/.config/denial/video-wallpaper.conf` names,
//! a line of `video = "PATH"`. An `output = CONNECTOR` line there is the
//! person's own, and any other: they are kept. No file, no video.
//!
//! Each `still` opens the video decoder, which wakes a phone's video
//! hardware: only the video that was picked is asked for one.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use denial_look::words::{Language, language};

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

/// The picture of `video`, its first frame, taken when it is not there yet;
/// or the player's sentence, in the app's language, why this device cannot
/// play it. It blocks, for up to twelve seconds.
pub fn still(video: &Path) -> Result<PathBuf, String> {
    // Refused now, before the video's picture is anyone's wallpaper.
    if !can_be_written(video) {
        return Err(UNWRITABLE.to_owned());
    }
    let folder = paths::stills().ok_or("No home folder")?;
    let still = still_file(&folder, video);
    if video.is_file() && still.is_file() {
        return Ok(still);
    }
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let output = Command::new(PROGRAM)
        .arg("still")
        .arg(video)
        .arg(&still)
        .env(
            "LC_ALL",
            match language() {
                Language::Chinese => "zh_CN.UTF-8",
                Language::English => "C.UTF-8",
            },
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() && still.is_file() {
        return Ok(still);
    }
    Err(String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("This video cannot be a wallpaper")
        .to_owned())
}

/// A picture of `video` that is there already: its still, else Gallery's
/// thumbnail.
pub fn picture(video: &Path) -> Option<PathBuf> {
    let still = paths::stills().map(|folder| still_file(&folder, video));
    [still, gallery_thumbnail(video)]
        .into_iter()
        .flatten()
        .find(|picture| picture.is_file())
}

/// Where Gallery keeps the thumbnail of the photo or video `file`, as the
/// file is now.
pub fn gallery_thumbnail(file: &Path) -> Option<PathBuf> {
    std::fs::metadata(file).ok()?;
    Some(paths::gallery_thumbnails()?.join(format!("{:016x}.jpg", mark(file))))
}

/// A number for `file` as it is now: another once it changes.
fn mark(file: &Path) -> u64 {
    let metadata = std::fs::metadata(file).ok();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut hasher);
    if let Some(metadata) = metadata {
        (metadata.len(), metadata.modified().ok()).hash(&mut hasher);
    }
    hasher.finish()
}

/// The video that plays, as the configuration says; none without the player.
pub fn playing() -> Option<PathBuf> {
    if !installed() {
        return None;
    }
    let text = std::fs::read(paths::video_config()?).ok()?;
    video_of(&text)
}

/// The key of a line of the configuration, and its value: what lies between
/// the blanks around it, or between one pair of quotes, as it is.
fn entry(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let equals = line.iter().position(|byte| *byte == b'=')?;
    let value = line[equals + 1..].trim_ascii();
    let value = value
        .strip_prefix(b"\"")
        .and_then(|value| value.strip_suffix(b"\""))
        .unwrap_or(value);
    Some((line[..equals].trim_ascii(), value))
}

fn names_video(line: &[u8]) -> bool {
    entry(line).is_some_and(|(key, _)| key == b"video")
}

/// The lines of `text`, the end of its last one being no line.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    text.split(|byte| *byte == b'\n')
        .filter(move |_| !text.is_empty())
}

fn video_of(text: &[u8]) -> Option<PathBuf> {
    let (_, video) = lines(text).find(|line| names_video(line)).and_then(entry)?;
    (!video.is_empty()).then(|| OsString::from_vec(video.to_vec()).into())
}

/// `text` naming `video`, its other lines as they were.
fn with_video(text: &[u8], video: &Path) -> Vec<u8> {
    let named = [b"video = \"", video.as_os_str().as_bytes(), b"\""].concat();
    let at = lines(text).position(names_video).unwrap_or(0);
    let mut kept: Vec<&[u8]> = lines(text).filter(|line| !names_video(line)).collect();
    kept.insert(at.min(kept.len()), &named);
    ended(&kept)
}

/// `text` without its video; None when nothing else is in it.
fn without_video(text: &[u8]) -> Option<Vec<u8>> {
    let rest: Vec<&[u8]> = lines(text).filter(|line| !names_video(line)).collect();
    rest.iter()
        .any(|line| !line.trim_ascii().is_empty())
        .then(|| ended(&rest))
}

fn ended(lines: &[&[u8]]) -> Vec<u8> {
    let mut text = lines.join(&b'\n');
    text.push(b'\n');
    text
}

const UNWRITABLE: &str = "The file's name has a line break in it";

/// Whether the configuration can name `video`: a line holds all but a break.
fn can_be_written(video: &Path) -> bool {
    !video.as_os_str().as_bytes().contains(&b'\n')
}

/// Where the person's own lines wait while no video plays.
fn resting(config: &Path) -> PathBuf {
    config.with_extension("conf.off")
}

/// Names `video` in the configuration.
pub(crate) fn write(config: &Path, video: &Path) -> std::io::Result<()> {
    if !can_be_written(video) {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, UNWRITABLE));
    }
    let resting = resting(config);
    let text = std::fs::read(config)
        .or_else(|_| std::fs::read(&resting))
        .unwrap_or_default();
    paths::write_whole(config, &with_video(&text, video))?;
    gone(&resting)
}

/// Takes the configuration away, putting the person's own lines by for the
/// next video.
pub(crate) fn remove(config: &Path) -> std::io::Result<()> {
    if let Some(rest) = std::fs::read(config)
        .ok()
        .and_then(|text| without_video(&text))
    {
        paths::write_whole(&resting(config), &rest)?;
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
    let name: String = video
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    folder.join(format!("{name}-{:0MARK$x}.png", mark(video)))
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
    use std::ffi::OsStr;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("denial-wallpaper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn named(text: &str, video: &str) -> String {
        String::from_utf8(with_video(text.as_bytes(), Path::new(video))).unwrap()
    }

    #[test]
    fn the_persons_own_lines_stay() {
        let mine = "# the big one\noutput = DP-4\nvideo = /old.mp4\n";
        assert_eq!(
            named(mine, "/new one.mp4"),
            "# the big one\noutput = DP-4\nvideo = \"/new one.mp4\"\n"
        );
        assert_eq!(named("", "/a.mp4"), "video = \"/a.mp4\"\n");
        assert_eq!(
            named("output=DP-4", "/a.mp4"),
            "video = \"/a.mp4\"\noutput=DP-4\n"
        );
        assert_eq!(
            without_video(mine.as_bytes()).as_deref(),
            Some("# the big one\noutput = DP-4\n".as_bytes())
        );
        assert_eq!(without_video(b"video = /a.mp4\n"), None);
    }

    #[test]
    fn any_path_is_read_back_as_it_was_written() {
        let paths: [&[u8]; 5] = [
            b"/home/a b/#1 100% = \"best\" \\n.mp4",
            "/home/视频/我的 假期.mov".as_bytes(),
            b"/quoted\"",
            b"/ends in a blank ",
            b"/not utf-8 \xff\xfe.mp4",
        ];
        for path in paths {
            let path = Path::new(OsStr::from_bytes(path));
            assert_eq!(video_of(&with_video(b"", path)).as_deref(), Some(path));
        }
        // By hand, without the quotes.
        assert_eq!(video_of(b"video = /a b.mp4\n"), Some("/a b.mp4".into()));
        assert_eq!(video_of(b"video =\n"), None);
        assert_eq!(video_of(b""), None);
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
        assert_eq!(text, "video = \"/b.mp4\"\noutput = DP-4\n");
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
