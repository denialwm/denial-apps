//! "Extract here": an archive's contents into a new folder beside it, named
//! as the archive without its extension. libarchive's `bsdtar` reads them
//! all; pacman needs libarchive, so every Denial phone and Arch desktop has
//! it. It refuses paths that lead out of the folder by itself.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use denial_look::words::{fill, tr};

use crate::ops::Reporter;

/// How often the progress moves, and a cancel is seen.
const STEP: Duration = Duration::from_millis(60);
/// What `bsdtar` said that may be an error, the latest of them.
const KEPT: usize = 32;

/// What an archive's name ends with. The double ones come first, so all of
/// `.tar.gz` goes.
const ENDINGS: [&str; 16] = [
    ".tar.gz",
    ".tar.bz2",
    ".tar.xz",
    ".tar.zst",
    ".tar.lz4",
    ".tar.lzma",
    ".tgz",
    ".tbz2",
    ".tbz",
    ".txz",
    ".tzst",
    ".tar",
    ".zip",
    ".7z",
    ".rar",
    ".cpio",
];

/// The name of the folder the archive `file_name` extracts into; None for
/// what is not an archive.
pub fn folder_name(file_name: &str) -> Option<&str> {
    ENDINGS.iter().find_map(|ending| {
        let at = file_name.len().checked_sub(ending.len())?;
        let name = file_name.get(..at)?;
        let named = !name.trim_matches('.').is_empty();
        (named && file_name[at..].eq_ignore_ascii_case(ending)).then_some(name)
    })
}

/// Whether `path` names an archive that extracts.
pub fn is_archive(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| folder_name(name).is_some())
}

/// Makes the folder `name` in `parent`, or `name (1)` and on when it is
/// taken. A folder's name has no extension, so the number goes at its end.
fn new_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let mut folder = parent.join(name);
    for n in 1u32.. {
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                folder = parent.join(format!("{name} ({n})"));
            }
            made => return made.map(|()| folder),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// What `bsdtar` says while it works.
#[derive(Default)]
struct Said {
    /// The file it is at.
    current: String,
    locked: bool,
    /// Lines that may name an error.
    errors: Vec<String>,
}

impl Said {
    /// Takes a line of `bsdtar -xv`: `x NAME`, `x NAME: ERROR` or
    /// `bsdtar: ERROR`.
    fn hear(&mut self, line: &str) {
        let error = if let Some(entry) = line.strip_prefix("x ") {
            self.current = Path::new(entry)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !entry.contains(": ") {
                return;
            }
            entry
        } else {
            let line = line.strip_prefix("bsdtar: ").unwrap_or(line);
            // The last line of a failed run, and a note that is no error.
            if line.starts_with("Error exit delayed") || line.starts_with("Removing leading") {
                return;
            }
            line
        };
        self.locked |= error.contains(": Incorrect passphrase");
        let error = error.split(": Unknown error").next().unwrap_or(error);
        if self.errors.len() == KEPT {
            self.errors.remove(0);
        }
        self.errors.push(error.to_owned());
    }

    /// Why a run failed, in words for the person.
    fn why(&self) -> Option<String> {
        const LOCKED: [&str; 5] = [
            "Encrypted file is unsupported",
            "Decryption is unsupported",
            "Crypto codec not supported",
            "encryption support unavailable",
            "encrypted data is not currently supported",
        ];
        let last = self.errors.last()?;
        if self.locked || LOCKED.iter().any(|words| last.contains(words)) {
            return Some(tr("The archive has a password").to_owned());
        }
        if last.contains("Unrecognized archive format") {
            return Some(tr("Not a readable archive").to_owned());
        }
        Some(last.clone())
    }
}

/// Stops `bsdtar` when the extraction ends early.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn listen(stderr: ChildStderr, said: Arc<Mutex<Said>>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut lines = BufReader::new(stderr);
        let mut line = Vec::new();
        while lines
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            said.lock()
                .unwrap()
                .hear(String::from_utf8_lossy(&line).trim_end());
            line.clear();
        }
    })
}

/// Extracts `archive` into a new folder beside it, and returns the folder.
/// A cancelled or empty-handed extraction leaves nothing behind; one that
/// failed on the way keeps what came out, in `kept`.
pub(crate) fn extract(
    archive: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
    kept: &mut Vec<PathBuf>,
) -> Result<PathBuf, String> {
    let invalid = || tr("Not a readable archive").to_owned();
    let name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(folder_name)
        .ok_or_else(invalid)?;
    let parent = archive.parent().ok_or_else(invalid)?;
    let mut file = File::open(archive).map_err(|error| error.to_string())?;
    let meta = file.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err(invalid());
    }
    let size = meta.len();
    let before = reporter.state.done_bytes;

    // The archive is `bsdtar`'s standard input and shares its position with
    // `file`, which so says how far it is. It would ask a terminal for a
    // password, or read it from the archive: it gets one that fits nothing.
    // Its messages are read, so they stay in English.
    let input = file.try_clone().map_err(|error| error.to_string())?;
    let folder = new_folder(parent, name).map_err(|error| error.to_string())?;
    let started = Command::new("bsdtar")
        .args(["--passphrase", "-", "-xvf", "-", "-C"])
        .arg(&folder)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut running = match started {
        Ok(child) => Running(child),
        Err(error) => {
            let _ = fs::remove_dir(&folder);
            return Err(if error.kind() == io::ErrorKind::NotFound {
                tr("Extracting needs bsdtar, from the package libarchive").to_owned()
            } else {
                error.to_string()
            });
        }
    };
    let said = Arc::new(Mutex::new(Said::default()));
    let listener = running
        .0
        .stderr
        .take()
        .map(|stderr| listen(stderr, said.clone()));

    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            drop(running);
            let _ = fs::remove_dir_all(&folder);
            return Err(tr("Cancelled").to_owned());
        }
        match running.0.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(error) => break Err(error),
        }
        let (current, locked) = {
            let said = said.lock().unwrap();
            (said.current.clone(), said.locked)
        };
        if locked {
            drop(running);
            let _ = fs::remove_dir_all(&folder);
            return Err(tr("The archive has a password").to_owned());
        }
        // Before the first file it reads the archive's index, at its end.
        if !current.is_empty() {
            let at = file.stream_position().unwrap_or(0).min(size);
            reporter.state.done_bytes = before + at;
            reporter.tick(&current, false);
        }
        thread::sleep(STEP);
    };
    if let Some(listener) = listener {
        let _ = listener.join();
    }
    reporter.state.done_bytes = before + size;
    if matches!(&status, Ok(status) if status.success()) {
        return Ok(folder);
    }

    let said = said.lock().unwrap();
    let why = said.why().unwrap_or_else(|| match status {
        Ok(_) => invalid(),
        Err(error) => error.to_string(),
    });
    // Nothing came out: an empty folder goes, and one with a password's
    // unreadable files.
    if said.locked {
        let _ = fs::remove_dir_all(&folder);
    } else if fs::remove_dir(&folder).is_err() {
        kept.push(folder);
        return Err(fill(
            "Some files did not come out: {error}",
            &[("error", &why)],
        ));
    }
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{TransferKind, TransferOutcome, run_transfer};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("denial-extract-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(folder.join("in/deep er")).unwrap();
            fs::write(folder.join("in/a.txt"), b"hello").unwrap();
            fs::write(folder.join("in/deep er/ñandú: b.txt"), b"there").unwrap();
            std::os::unix::fs::symlink("a.txt", folder.join("in/link")).unwrap();
            Self(folder)
        }

        /// The archive `name` with what is in `in/`.
        fn pack(&self, name: &str) -> PathBuf {
            let archive = self.0.join(name);
            let status = Command::new("bsdtar")
                .args(["-a", "-cf"])
                .arg(&archive)
                .args(["-C"])
                .arg(self.0.join("in"))
                .args(["a.txt", "deep er", "link"])
                .env("LC_ALL", "C.UTF-8")
                .status()
                .unwrap();
            assert!(status.success());
            archive
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run(archives: Vec<PathBuf>, cancelled: bool) -> TransferOutcome {
        let (tx, _rx) = async_channel::unbounded();
        run_transfer(
            TransferKind::Extract,
            archives,
            None,
            Arc::new(AtomicBool::new(cancelled)),
            tx,
        )
    }

    #[test]
    fn folders_are_named_as_their_archive() {
        assert_eq!(folder_name("Photos.zip"), Some("Photos"));
        assert_eq!(folder_name("v1.2 final.ZIP"), Some("v1.2 final"));
        assert_eq!(folder_name("linux-7.4.tar.xz"), Some("linux-7.4"));
        assert_eq!(folder_name("site.tgz"), Some("site"));
        assert_eq!(folder_name(".zip"), None);
        assert_eq!(folder_name("...zip"), None);
        assert_eq!(folder_name("notes.txt"), None);
        assert_eq!(folder_name("notes.txt.gz"), None);
        assert_eq!(folder_name("ñ"), None);
    }

    #[test]
    fn archives_come_out_beside_themselves() {
        let scratch = Scratch::new("plain");
        for (archive, folder) in [
            ("My files.v2.zip", "My files.v2"),
            ("tarred.tar.gz", "tarred"),
            ("seven.7z", "seven"),
        ] {
            let outcome = run(vec![scratch.pack(archive)], false);
            assert!(outcome.ok, "{archive}: {}", outcome.summary);
            let folder = scratch.0.join(folder);
            assert_eq!(outcome.created, [folder.clone()]);
            assert_eq!(fs::read(folder.join("a.txt")).unwrap(), b"hello");
            assert_eq!(
                fs::read(folder.join("deep er/ñandú: b.txt")).unwrap(),
                b"there"
            );
            assert_eq!(
                fs::read_link(folder.join("link")).unwrap(),
                Path::new("a.txt")
            );
        }
        // A second time goes beside the first, and nothing is written over.
        let again = run(vec![scratch.0.join("My files.v2.zip")], false);
        assert_eq!(again.created, [scratch.0.join("My files.v2 (1)")]);
    }

    #[test]
    fn what_does_not_come_out_leaves_no_folder() {
        let scratch = Scratch::new("bad");
        fs::write(scratch.0.join("text.zip"), b"this is no archive at all").unwrap();
        let before = scratch.names();
        let outcome = run(vec![scratch.0.join("text.zip")], false);
        assert!(!outcome.ok);
        assert!(
            outcome.summary.contains("Not a readable archive"),
            "{}",
            outcome.summary
        );
        assert_eq!(scratch.names(), before);

        let good = scratch.pack("good.zip");
        let before = scratch.names();
        let outcome = run(vec![good], true);
        assert!(outcome.cancelled);
        assert_eq!(scratch.names(), before);
    }

    #[test]
    fn a_password_is_told_apart() {
        let scratch = Scratch::new("locked");
        let archive = scratch.0.join("locked.zip");
        let status = Command::new("bsdtar")
            .args(["--options", "zip:encryption=aes256", "--passphrase", "x"])
            .args(["-a", "-cf"])
            .arg(&archive)
            .arg("-C")
            .arg(scratch.0.join("in"))
            .arg("a.txt")
            .status()
            .unwrap();
        assert!(status.success());
        let before = scratch.names();
        let outcome = run(vec![archive], false);
        assert!(!outcome.ok);
        assert!(
            outcome.summary.contains("The archive has a password"),
            "{}",
            outcome.summary
        );
        assert_eq!(scratch.names(), before);
    }

    #[test]
    fn what_came_out_of_a_cut_archive_stays() {
        let scratch = Scratch::new("cut");
        // Noise, so the cut falls inside it and not in the archive's end.
        let mut noise = vec![0u8; 400_000];
        io::Read::read_exact(&mut File::open("/dev/urandom").unwrap(), &mut noise).unwrap();
        fs::write(scratch.0.join("in/deep er/noise"), &noise).unwrap();
        let archive = scratch.pack("cut.tar");
        let whole = fs::read(&archive).unwrap();
        fs::write(&archive, &whole[..whole.len() / 2]).unwrap();
        let outcome = run(vec![archive], false);
        assert!(!outcome.ok && !outcome.cancelled);
        assert_eq!(outcome.created, [scratch.0.join("cut")]);
        assert_eq!(fs::read(scratch.0.join("cut/a.txt")).unwrap(), b"hello");
    }
}
