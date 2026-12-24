//! Carrying a pick out. The writes go in an order that leaves the wallpapers
//! whole wherever it stops:
//!
//! 1. A video's still is made: until it is there, nothing changes.
//! 2. The pictures. The lock screen's comes first when home alone moves on,
//!    so that it never shows home's new one; when both change, home's comes
//!    first, and the lock screen then follows it.
//! 3. The video's configuration, then the player: after the pictures, so a
//!    video never plays over a screen whose picture is another's. A video
//!    that stops loses its configuration before its player stops: it does
//!    not come back with the next session.
//! 4. Where the video shows. It goes with the lock screen's picture when a
//!    video plays on, and after the player when it stops: put back to both
//!    sooner, the video would show for a moment where it did not.
//! 5. The lock screen's depth, and the stills no screen has any more.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::plan::{self, Current, Lock, Pick, Places, Player};
use crate::{control, on_path, paths, state, units, video};

/// How long the shell takes to read its file again, before the lock screen
/// is told to follow it and its depth is cut from it.
const SHELL_READS: Duration = Duration::from_millis(300);

/// What to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// A picture, as the shell names it.
    Picture(String),
    /// A video that [`video::check`] takes.
    Video(PathBuf),
}

/// What to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Wanted {
    Show(Want, Places),
    /// The lock screen shows what home does again.
    LockFollowsHome,
}

static WORKING: AtomicUsize = AtomicUsize::new(0);
static TURN: Mutex<()> = Mutex::new(());

/// Whether a wallpaper is being set: the program stays until it is.
pub fn working() -> bool {
    WORKING.load(Ordering::Acquire) > 0
}

struct Working;

impl Working {
    fn new() -> Self {
        WORKING.fetch_add(1, Ordering::AcqRel);
        Working
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// This program's turn at the files, and among the programs that set
/// wallpapers.
pub(crate) struct Turn {
    _among_programs: Option<File>,
    _here: MutexGuard<'static, ()>,
    _working: Working,
}

pub(crate) fn turn() -> Turn {
    let _working = Working::new();
    let _here = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let _among_programs = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|folder| Path::new(&folder).join("denial-wallpaper.lock"))
        .and_then(|path| File::create(path).ok())
        .filter(|file| file.lock().is_ok());
    Turn {
        _among_programs,
        _here,
        _working,
    }
}

/// Does what is wanted, whole, one pick after another; what went wrong when
/// it could not. It blocks, for a second or two with a video: call it off
/// the main thread, and let the program end only when [`working`] says no.
pub fn set(wanted: Wanted) -> Result<(), String> {
    let _turn = turn();
    let shell = state::read();
    let playing = video::playing();
    let (document, silent) = match control::document() {
        Ok(document) => (document, None),
        Err(why) => (json!({}), Some(why)),
    };
    let before = Current::of(&shell, &document, playing);
    let pick = match wanted {
        Wanted::LockFollowsHome => Pick::LockFollowsHome,
        Wanted::Show(Want::Picture(resource), places) => Pick::Picture(resource, places),
        Wanted::Show(Want::Video(file), places) => {
            let folder = paths::stills().ok_or("No home folder")?;
            let still = video::still_file(&folder, &file);
            if !still.is_file() {
                video::still(&file, &still, None)?;
            }
            Pick::Video {
                still: crate::resource(&still),
                video: file,
                places,
            }
        }
    };
    let plan = plan::plan(&before, &pick);
    // Without Denial's settings nobody knows what the lock screen has:
    // only what leaves them alone can be done.
    let knows_lock = !matches!(
        pick,
        Pick::Picture(_, Places::Desktop)
            | Pick::Video {
                places: Places::Desktop,
                ..
            }
    );
    if let Some(why) = silent
        .as_ref()
        .filter(|_| knows_lock || plan.changes_document())
    {
        return Err(why.clone());
    }
    let after = plan.after(&before);
    let stops = plan.player == Player::Stop;
    let follows = plan.lock == Lock::FollowHome;
    let show_home = || match &plan.home {
        Some(home) => {
            let mut shell = shell.clone();
            state::put(&mut shell, home, None);
            state::write(&shell).map_err(|error| error.to_string())
        }
        None => Ok(()),
    };
    let write_document = |edit: &dyn Fn(&mut Value)| {
        let mut changed = document.clone();
        edit(&mut changed);
        if changed == document {
            return Ok(());
        }
        control::edit(edit)
    };
    let pictures = |document: &mut Value| {
        plan.put_lock(document);
        if !stops {
            plan.put_live_on(document);
        }
    };
    if follows {
        show_home()?;
        if plan.home.is_some() {
            std::thread::sleep(SHELL_READS);
        }
        write_document(&pictures)?;
    } else {
        write_document(&pictures)?;
        show_home()?;
    }
    if let Player::Play(file) = &plan.player {
        play(file, before.video.as_ref() == Some(file))?;
    } else if stops {
        let config = paths::video_config().ok_or("No home folder")?;
        video::remove(&config).map_err(|error| error.to_string())?;
        if units::running(video::UNIT) {
            units::stop(video::UNIT)?;
        }
        write_document(&|document| plan.put_live_on(document))?;
    }
    if let Some(picture) = plan::depth(&before, &after)
        && on_path("wallpaper-depth")
    {
        cut(&picture);
    }
    forget_stills();
    Ok(())
}

fn play(file: &Path, already: bool) -> Result<(), String> {
    let config = paths::video_config().ok_or("No home folder")?;
    video::write(&config, file).map_err(|error| error.to_string())?;
    if already && units::running(video::UNIT) {
        return Ok(());
    }
    units::restart(video::UNIT)
}

/// Removes the stills no screen has, as the files say now.
fn forget_stills() {
    let (Some(folder), Ok(document)) = (paths::stills(), control::document()) else {
        return;
    };
    let shell = state::read();
    video::forget_stills(&folder, plan::used(&shell, &document));
}

/// Starts cutting the lock screen's depth out of `file`, at the lowest
/// priority; it runs on after this program ends.
fn cut(file: &Path) {
    let started = Command::new("nice")
        .args(["-n", "19", "wallpaper-depth", "mask"])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(error) => eprintln!("wallpaper: starting wallpaper-depth: {error}"),
    }
}
