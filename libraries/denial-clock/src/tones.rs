//! The alarm tones there are as files: those Denial installs and the
//! person's own.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::model::AlarmTone;

/// Denial's own alarms, from the denial-sounds package.
pub const INSTALLED: &str = "/usr/share/sounds/denial/alarms";

/// What a tone file may be called.
const EXTENSIONS: [&str; 6] = ["wav", "flac", "ogg", "oga", "opus", "mp3"];

/// The person's own alarms: `$XDG_DATA_HOME/sounds/denial/alarms`.
pub fn own_folder() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .map(|dir| dir.join("sounds/denial/alarms"))
}

/// The tones in `folder` by name, none if it is not there. Reads the folder.
pub fn in_folder(folder: &Path) -> Vec<AlarmTone> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut tones: Vec<AlarmTone> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_tone(path) && path.is_file())
        .filter_map(|path| path.to_str().map(AlarmTone::from_id))
        .collect();
    tones.sort_by_cached_key(|tone| (tone.label().to_lowercase(), tone.id().to_owned()));
    tones
}

fn is_tone(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

/// Copies the sound file `from` into `folder` and returns its tone. An error
/// if it is not a sound an alarm can ring with. Reads and writes files.
pub fn add(from: &Path, folder: &Path) -> io::Result<AlarmTone> {
    let refused = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
    if !is_tone(from) {
        return Err(refused("not a sound file".into()));
    }
    crate::audio::check(from).map_err(refused)?;
    let not_text = || refused("a name that is not text".into());
    let name = from
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(not_text)?;
    let extension = from
        .extension()
        .and_then(|extension| extension.to_str())
        .ok_or_else(not_text)?;
    std::fs::create_dir_all(folder)?;
    for number in 1.. {
        let to = folder.join(match number {
            1 => format!("{name}.{extension}"),
            _ => format!("{name} {number}.{extension}"),
        });
        if to.exists() {
            if same(from, &to)? {
                return to.to_str().map(AlarmTone::from_id).ok_or_else(not_text);
            }
            continue;
        }
        // Beside its place first, so a copy cut short is never a tone.
        let part = folder.join(format!(".{name}.{}.part", std::process::id()));
        let copied = std::fs::copy(from, &part)
            .and_then(|_| File::open(&part)?.sync_all())
            .and_then(|()| std::fs::rename(&part, &to));
        if let Err(error) = copied {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        return to.to_str().map(AlarmTone::from_id).ok_or_else(not_text);
    }
    unreachable!("the numbers do not end")
}

/// Whether two files hold the same.
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    use std::io::Read;
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (
        io::BufReader::new(File::open(a)?).bytes(),
        io::BufReader::new(File::open(b)?).bytes(),
    );
    loop {
        match (a.next().transpose()?, b.next().transpose()?) {
            (None, None) => return Ok(true),
            (x, y) if x != y => return Ok(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test alone, gone with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("denial-clock-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../phonewave/services/audio/tone-decoder/tests/tones")
            .join(name)
    }

    #[test]
    fn lists_sound_files_by_name() {
        let folder = Folder::new("list");
        for name in ["zebra.ogg", "Apple.WAV", "birds.mp3", "notes.txt", ".part"] {
            std::fs::write(folder.0.join(name), b"").unwrap();
        }
        std::fs::create_dir(folder.0.join("folder.wav")).unwrap();
        let tones = in_folder(&folder.0);
        let names: Vec<&str> = tones.iter().map(|tone| tone.label()).collect();
        assert_eq!(names, ["Apple", "birds", "zebra"]);
        assert!(in_folder(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn adds_a_file_once_and_never_over_another() {
        let folder = Folder::new("add");
        let own = folder.0.join("alarms");
        let first = add(&sample("sine.ogg"), &own).unwrap();
        assert_eq!(first.id(), own.join("sine.ogg").to_str().unwrap());
        assert_eq!(add(&sample("sine.ogg"), &own).unwrap(), first);

        let other = folder.0.join("sine.ogg");
        std::fs::copy(sample("sine.mp3"), &other).unwrap();
        let second = add(&other, &own).unwrap();
        assert_eq!(second.label(), "sine 2");
        assert_eq!(in_folder(&own), [first, second]);
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 2);
    }

    #[test]
    fn refuses_what_cannot_ring() {
        let folder = Folder::new("refuse");
        let own = folder.0.join("alarms");
        let broken = folder.0.join("broken.mp3");
        std::fs::write(&broken, b"no sound").unwrap();
        for path in [broken.as_path(), Path::new("/etc/hostname"), &folder.0] {
            assert!(add(path, &own).is_err());
        }
        assert!(!own.exists());
    }
}
