//! The tones to pick from: Denial's own, which are code in the
//! `denial-sounds` program, and the person's, files in their data folder. A
//! tone in Denial's settings is `denial:` and a name, a file's path, "none",
//! or nothing for the default; a file that has gone is the default too. A
//! file's tone is called after it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::denial;

/// Plays a file through PipeWire where [`DENIAL`] is not installed.
const PLAYER: &str = "pw-play";
/// Lists and plays Denial's tones, and files, each at its own volume whatever
/// the media volume is.
const DENIAL: &str = "/usr/bin/denial-sounds";
/// What one of Denial's tones starts with in its settings.
const PREFIX: &str = "denial:";
/// The files the players take, by extension.
const EXTENSIONS: [&str; 6] = ["wav", "flac", "ogg", "oga", "opus", "mp3"];

/// An alarm is never quieter than this.
const ALARM_LEAST: f64 = 0.15;

/// What a tone is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ringtone,
    Message,
    Notification,
    Alarm,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::Ringtone,
        Kind::Message,
        Kind::Notification,
        Kind::Alarm,
    ];

    /// The kind whose row on the Sound page has the key `key`.
    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// Its row's key.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Ringtone => "sound.ringtone",
            Kind::Message => "sound.messageTone",
            Kind::Notification => "sound.notificationTone",
            Kind::Alarm => "sound.alarmTone",
        }
    }

    /// Where Denial's settings keep it: the same words.
    pub fn path(self) -> &'static str {
        self.key()
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Ringtone => "Ringtone",
            Kind::Message => "Message sound",
            Kind::Notification => "Notification sound",
            Kind::Alarm => "Alarm sound",
        }
    }

    /// Its tones' folder among the person's, and what `denial-sounds` calls
    /// them.
    fn folder(self) -> &'static str {
        match self {
            Kind::Ringtone => "ringtones",
            Kind::Message | Kind::Notification => "notifications",
            Kind::Alarm => "alarms",
        }
    }

    /// Denial's tone it has by default.
    fn default_tone(self) -> Tone {
        Tone::Denial(
            match self {
                Kind::Ringtone => "Denial",
                Kind::Message => "Message",
                Kind::Notification => "Notification",
                Kind::Alarm => "Dawn",
            }
            .to_owned(),
        )
    }

    /// How long it plays at most when it is tried.
    pub fn longest(self) -> Duration {
        Duration::from_secs(match self {
            Kind::Ringtone | Kind::Alarm => 20,
            Kind::Message | Kind::Notification => 10,
        })
    }

    /// How loud it is, as Denial's settings have it.
    pub fn volume(self, document: &Value) -> f64 {
        let (path, start, least) = match self {
            Kind::Ringtone => ("sound.ringVolume", 0.8, 0.0),
            Kind::Message | Kind::Notification => ("sound.notificationVolume", 0.6, 0.0),
            Kind::Alarm => ("sound.alarmVolume", 0.8, ALARM_LEAST),
        };
        denial::at(document, path)
            .as_f64()
            .unwrap_or(start)
            .clamp(least, 1.0)
    }

    /// What `denial-sounds` calls a sound of this kind.
    fn role(self) -> &'static str {
        match self {
            Kind::Ringtone => "ringtone",
            Kind::Message | Kind::Notification => "notification",
            Kind::Alarm => "alarm",
        }
    }
}

/// Something that plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Tone {
    /// One of Denial's own, by name.
    Denial(String),
    File(PathBuf),
}

impl Tone {
    pub fn name(&self) -> String {
        match self {
            Tone::Denial(name) => name.clone(),
            Tone::File(file) => name(file),
        }
    }

    /// As Denial's settings keep it.
    pub fn kept(&self) -> String {
        match self {
            Tone::Denial(name) => format!("{PREFIX}{name}"),
            Tone::File(file) => file.to_string_lossy().into_owned(),
        }
    }
}

/// What is picked.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Picked {
    #[default]
    Default,
    None,
    Tone(Tone),
}

impl Picked {
    /// The tone `document` has for `kind`.
    pub fn of(document: &Value, kind: Kind) -> Self {
        match denial::at(document, kind.path()).as_str() {
            None | Some("") => Picked::Default,
            Some("none") => Picked::None,
            Some(file) if Path::new(file).is_file() => Picked::Tone(Tone::File(file.into())),
            Some(kept) => match kept.strip_prefix(PREFIX) {
                Some(name) => Picked::Tone(Tone::Denial(name.to_owned())),
                None => Picked::Default,
            },
        }
    }

    /// As Denial's settings keep it.
    pub fn kept(&self) -> String {
        match self {
            Picked::Default => String::new(),
            Picked::None => "none".to_owned(),
            Picked::Tone(tone) => tone.kept(),
        }
    }
}

/// What the default of `kind` is here.
#[derive(Clone, Debug, PartialEq)]
pub enum Standard {
    /// Denial's tone.
    Tone(Tone),
    /// Without `denial-sounds`, the tone inside the program that rings.
    BuiltIn,
    Silent,
}

/// The default of `kind`, on a `phone` or a desktop: a desktop's
/// notifications make no sound until one is picked.
pub fn standard(kind: Kind, phone: bool) -> Standard {
    let notifies = matches!(kind, Kind::Message | Kind::Notification);
    if notifies && !phone {
        Standard::Silent
    } else if Path::new(DENIAL).is_file() {
        Standard::Tone(kind.default_tone())
    } else if notifies {
        Standard::Silent
    } else {
        Standard::BuiltIn
    }
}

/// A tone's name: its file's, without the extension.
pub fn name(file: &Path) -> String {
    file.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether the players take `file`, by its extension.
pub fn is_tone(file: &Path) -> bool {
    file.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// The tones of `kind`: Denial's as it lists them, then the person's by name.
/// Runs a program and reads a folder.
pub fn list(kind: Kind) -> (Vec<Tone>, Vec<Tone>) {
    let theirs = Command::new(DENIAL)
        .args(["list", kind.folder()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|listed| {
            String::from_utf8_lossy(&listed.stdout)
                .lines()
                .map(|name| Tone::Denial(name.to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let own = own_folder(kind)
        .map(|folder| list_in(&folder))
        .unwrap_or_default();
    (theirs, own.into_iter().map(Tone::File).collect())
}

fn list_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| !hidden(file) && is_tone(file) && file.is_file())
        .collect();
    files.sort_by_cached_key(|file| (name(file).to_lowercase(), file.clone()));
    files
}

fn hidden(file: &Path) -> bool {
    file.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

/// Where the person's tones of `kind` are kept.
fn own_folder(kind: Kind) -> Option<PathBuf> {
    Some(
        crate::apps::data_home()?
            .join("sounds/denial")
            .join(kind.folder()),
    )
}

/// Takes `file` among the person's tones of `kind`, and says where it is
/// then. One that is a tone of that kind already stays where it is.
pub fn add(kind: Kind, file: &Path) -> std::io::Result<PathBuf> {
    let folder = own_folder(kind).ok_or(std::io::ErrorKind::NotFound)?;
    if file.parent() == Some(&folder) {
        return Ok(file.to_owned());
    }
    copy_into(&folder, file)
}

/// Copies `file` into `folder` under its own name, or with a number after
/// it when another file has that. The copy gets its name once it is whole.
fn copy_into(folder: &Path, file: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let part = folder.join(format!(".{}.part", std::process::id()));
    let copied = std::fs::copy(file, &part).and_then(|_| {
        let extension = file.extension().unwrap_or_default().to_string_lossy();
        let name = name(file);
        for number in 1.. {
            let called = match number {
                1 => format!("{name}.{extension}"),
                number => format!("{name} {number}.{extension}"),
            };
            let to = folder.join(called);
            // A link fails where a rename would replace what is there.
            match std::fs::hard_link(&part, &to) {
                Ok(()) => return Ok(to),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        unreachable!("some number is free")
    });
    let _ = std::fs::remove_file(&part);
    copied
}

/// Removes a tone of the person's own.
pub fn remove(file: &Path) -> std::io::Result<()> {
    let own = Kind::ALL
        .into_iter()
        .filter_map(own_folder)
        .any(|folder| file.parent() == Some(&folder));
    if !own {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    std::fs::remove_file(file)
}

/// A tone being tried. It stops when this goes.
pub struct Sound(Option<Child>);

impl Sound {
    /// Plays `tone` as loud as when it rings: `volume` is what Denial's
    /// settings have for `kind` now.
    pub fn play(tone: &Tone, kind: Kind, volume: f64) -> std::io::Result<Self> {
        let named = match tone {
            Tone::Denial(name) => name.as_ref(),
            Tone::File(file) => file.as_os_str(),
        };
        let mut player = if Path::new(DENIAL).is_file() {
            let mut player = Command::new(DENIAL);
            player.args(["play", kind.role()]).arg(named);
            player
        } else {
            let mut player = Command::new(PLAYER);
            player
                .arg(named)
                // A linear amplitude, which is a volume's cube. Read with
                // the locale's decimal separator.
                .arg(format!("--volume={:.4}", volume.powi(3)))
                .env("LC_ALL", "C");
            player
        };
        player
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|player| Sound(Some(player)))
    }

    /// Whether it has ended by itself.
    pub fn ended(&mut self) -> bool {
        (self.0.as_mut()).is_none_or(|player| !matches!(player.try_wait(), Ok(None)))
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let Some(mut player) = self.0.take() else {
            return;
        };
        if !matches!(player.try_wait(), Ok(None)) {
            return;
        }
        // Not killed: it may have raised the output, and puts it back first.
        // SAFETY: the child is not collected yet, so the number is its own.
        unsafe { libc::kill(player.id() as libc::pid_t, libc::SIGTERM) };
        // Not waited for here, where the page is drawn.
        let _ = std::thread::Builder::new()
            .name("tone-ends".into())
            .spawn(move || player.wait());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("settings-tones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_copy_keeps_its_name_and_replaces_nothing() {
        let root = folder("copy");
        let from = root.join("Morning run.MP3");
        std::fs::write(&from, "new").unwrap();
        let own = root.join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("Morning run.MP3"), "old").unwrap();
        assert_eq!(
            copy_into(&own, &from).unwrap(),
            own.join("Morning run 2.MP3")
        );
        assert_eq!(
            copy_into(&own, &from).unwrap(),
            own.join("Morning run 3.MP3")
        );
        assert_eq!(
            std::fs::read_to_string(own.join("Morning run.MP3")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 3);
        assert!(copy_into(&own, &root.join("gone.wav")).is_err());
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_lists_its_tones_by_name() {
        let root = folder("list");
        for file in ["bell.ogg", "Aria.wav", ".5.part", ".x.wav", "notes.txt"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::create_dir_all(root.join("folder.wav")).unwrap();
        let names: Vec<String> = list_in(&root).iter().map(|file| name(file)).collect();
        assert_eq!(names, ["Aria", "bell"]);
        assert!(list_in(&root.join("gone")).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn what_is_picked_is_read_as_it_is_kept() {
        let root = folder("picked");
        let file = root.join("a.wav");
        std::fs::write(&file, "").unwrap();
        for picked in [
            Picked::Default,
            Picked::None,
            Picked::Tone(Tone::File(file.clone())),
            Picked::Tone(Tone::Denial("Night Train".into())),
        ] {
            let document = json!({"sound": {"ringtone": picked.kept()}});
            assert_eq!(Picked::of(&document, Kind::Ringtone), picked);
        }
        std::fs::remove_dir_all(root).unwrap();
        // The file has gone.
        let document = json!({"sound": {"ringtone": file.to_str()}});
        assert_eq!(Picked::of(&document, Kind::Ringtone), Picked::Default);
        assert_eq!(Picked::of(&Value::Null, Kind::Alarm), Picked::Default);
    }

    #[test]
    fn only_a_persons_own_tone_is_removed() {
        assert!(remove(Path::new("/tmp/x.wav")).is_err());
        assert!(is_tone(Path::new("a.OPUS")) && !is_tone(Path::new("a.m4a")));
    }

    #[test]
    fn a_desktop_notifies_in_silence() {
        assert_eq!(standard(Kind::Notification, false), Standard::Silent);
        assert_eq!(standard(Kind::Message, false), Standard::Silent);
        assert_ne!(standard(Kind::Alarm, false), Standard::Silent);
    }
}
