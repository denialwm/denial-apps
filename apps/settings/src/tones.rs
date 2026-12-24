//! The tones to pick from: Denial's own, from the `denial-sounds` package,
//! and the person's, in their data folder. A tone in Denial's settings is a
//! file's path, "none", or nothing for the default; a file that has gone is
//! the default too. A tone is called after its file.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::denial;

/// Plays a file through PipeWire.
const PLAYER: &str = "pw-play";
/// Denial's tones, a folder for each kind.
const DENIAL: &str = "/usr/share/sounds/denial";
/// The files the players take, by extension.
const EXTENSIONS: [&str; 6] = ["wav", "flac", "ogg", "oga", "opus", "mp3"];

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

    fn folder(self) -> &'static str {
        match self {
            Kind::Ringtone => "ringtones",
            Kind::Message | Kind::Notification => "notifications",
            Kind::Alarm => "alarms",
        }
    }

    /// Denial's own tone for it.
    fn default_file(self) -> PathBuf {
        Path::new(DENIAL).join(match self {
            Kind::Ringtone => "ringtones/Denial.wav",
            Kind::Message => "notifications/Message.wav",
            Kind::Notification => "notifications/Notification.wav",
            Kind::Alarm => "alarms/Dawn.wav",
        })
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
        let (path, start) = match self {
            Kind::Ringtone => ("sound.ringVolume", 0.8),
            Kind::Message | Kind::Notification => ("sound.notificationVolume", 0.6),
            Kind::Alarm => return 1.0,
        };
        denial::at(document, path)
            .as_f64()
            .unwrap_or(start)
            .clamp(0.0, 1.0)
    }
}

/// What is picked.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Picked {
    #[default]
    Default,
    None,
    File(PathBuf),
}

impl Picked {
    /// The tone `document` has for `kind`.
    pub fn of(document: &Value, kind: Kind) -> Self {
        match denial::at(document, kind.path()).as_str() {
            None | Some("") => Picked::Default,
            Some("none") => Picked::None,
            Some(file) if Path::new(file).is_file() => Picked::File(file.into()),
            Some(_) => Picked::Default,
        }
    }

    /// As Denial's settings keep it.
    pub fn kept(&self) -> String {
        match self {
            Picked::Default => String::new(),
            Picked::None => "none".to_owned(),
            Picked::File(file) => file.to_string_lossy().into_owned(),
        }
    }
}

/// What the default of `kind` is here.
#[derive(Clone, Debug, PartialEq)]
pub enum Standard {
    /// Denial's tone.
    Tone(PathBuf),
    /// Without the package, the tone inside the program that rings.
    BuiltIn,
    Silent,
}

/// The default of `kind`, on a `phone` or a desktop: a desktop's
/// notifications make no sound until one is picked.
pub fn standard(kind: Kind, phone: bool) -> Standard {
    let notifies = matches!(kind, Kind::Message | Kind::Notification);
    let file = kind.default_file();
    if notifies && !phone {
        Standard::Silent
    } else if file.is_file() {
        Standard::Tone(file)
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

/// The tones of `kind`: Denial's, then the person's, each by name.
pub fn list(kind: Kind) -> (Vec<PathBuf>, Vec<PathBuf>) {
    (
        list_in(&Path::new(DENIAL).join(kind.folder())),
        own_folder(kind)
            .map(|folder| list_in(&folder))
            .unwrap_or_default(),
    )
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
    let theirs = Path::new(DENIAL).join(kind.folder());
    if file.parent() == Some(&folder) || file.parent() == Some(&theirs) {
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

/// A tone being tried. It stops, and its player is reaped, when this goes.
pub struct Sound(Child);

impl Sound {
    pub fn play(file: &Path, volume: f64) -> std::io::Result<Self> {
        Command::new(PLAYER)
            .arg(format!("--volume={volume:.3}"))
            .arg("--")
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Sound)
    }

    /// Whether it has ended by itself.
    pub fn ended(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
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
        for picked in [Picked::Default, Picked::None, Picked::File(file.clone())] {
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
        assert!(remove(&Kind::Alarm.default_file()).is_err());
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
