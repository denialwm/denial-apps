//! What a pick changes, worked out over the shell's file, Denial's settings
//! document and the video playing, and touching none of them.
//!
//! What the person picks for one place never changes the other, unless it
//! cannot be otherwise: one video plays at a time, so a place whose video is
//! replaced keeps the still of it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::{DENIAL, Placement, state};

/// A wallpaper's picture and where it sits.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The picture as the shell names it: `file:` or `asset:` and a path.
    pub resource: String,
    pub placement: Placement,
}

impl Picture {
    /// `resource`, placed as a new picture is.
    pub fn new(resource: impl Into<String>) -> Self {
        Picture {
            resource: resource.into(),
            placement: Placement::default(),
        }
    }

    /// The picture's file, when it is not one of the shell's own.
    pub fn file(&self) -> Option<&Path> {
        self.resource.strip_prefix("file:").map(Path::new)
    }
}

/// Where a wallpaper goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Places {
    /// The home screen; the lock screen keeps what it has.
    Home,
    /// The lock screen; the home screen keeps what it has.
    Lock,
    /// Both, the lock screen following home from then on.
    Both,
    /// The desktop, as a desktop's Settings sets it: a lock screen that
    /// follows it goes on following. A desktop's lock screen shows no video.
    Desktop,
}

/// Where the video shows, `appearance.liveWallpaperOn`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LiveOn {
    #[default]
    Both,
    Home,
    Lock,
}

impl LiveOn {
    pub fn of(document: &Value) -> Self {
        match document["appearance"]["liveWallpaperOn"].as_str() {
            Some("home") => LiveOn::Home,
            Some("lock") => LiveOn::Lock,
            _ => LiveOn::Both,
        }
    }

    fn word(self) -> &'static str {
        match self {
            LiveOn::Both => "both",
            LiveOn::Home => "home",
            LiveOn::Lock => "lock",
        }
    }

    pub fn home(self) -> bool {
        self != LiveOn::Lock
    }

    pub fn lock(self) -> bool {
        self != LiveOn::Home
    }
}

/// The wallpapers as they are.
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub home: Picture,
    /// The lock screen's own; None while it follows home.
    pub lock: Option<Picture>,
    /// The video that plays.
    pub video: Option<PathBuf>,
    pub live_on: LiveOn,
}

impl Current {
    pub fn of(state: &Value, document: &Value, video: Option<PathBuf>) -> Self {
        let lock = &document["lockScreen"];
        Current {
            home: state::picture(state, None),
            lock: lock["wallpaper"]
                .as_str()
                .filter(|resource| !resource.is_empty())
                .map(|resource| Picture {
                    resource: resource.to_owned(),
                    placement: Placement::read(&lock["wallpaperPlacement"]),
                }),
            video,
            live_on: LiveOn::of(document),
        }
    }

    /// The picture the lock screen has, its own or home's.
    pub fn lock_picture(&self) -> &Picture {
        self.lock.as_ref().unwrap_or(&self.home)
    }

    /// Whether the video shows on the home screen.
    pub fn video_on_home(&self) -> bool {
        self.video.is_some() && self.live_on.home()
    }

    /// Whether the video shows on the lock screen.
    pub fn video_on_lock(&self) -> bool {
        self.video.is_some() && self.live_on.lock()
    }
}

/// What was picked.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// A picture, as the shell names it, for some places.
    Picture(String, Places),
    /// A video and the picture of it, for some places.
    Video {
        video: PathBuf,
        still: String,
        places: Places,
    },
    /// The lock screen shows what home does again.
    LockFollowsHome,
}

/// What happens to the player.
#[derive(Clone, Debug, PartialEq)]
pub enum Player {
    Keep,
    Play(PathBuf),
    Stop,
}

/// What happens to the lock screen's own picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Lock {
    Keep,
    Own(Picture),
    FollowHome,
}

/// What a pick changes; what it leaves alone is not in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub home: Option<Picture>,
    pub lock: Lock,
    pub player: Player,
    /// Where the video shows from now on, when that changes. With a player
    /// that stops it is back to its start, so that another program's
    /// moving wallpaper is not kept off a screen by a video long gone.
    pub live_on: Option<LiveOn>,
}

/// What `pick` changes in `current`.
pub fn plan(current: &Current, pick: &Pick) -> Plan {
    let (picture, video, places) = match pick {
        Pick::LockFollowsHome => return follow_home(current),
        Pick::Picture(resource, places) => (Picture::new(resource.clone()), None, *places),
        Pick::Video {
            video,
            still,
            places,
        } => (Picture::new(still.clone()), Some(video), *places),
    };
    let home = (places != Places::Lock).then(|| picture.clone());
    let lock = match places {
        Places::Lock => Lock::Own(picture),
        Places::Both if current.lock.is_some() => Lock::FollowHome,
        // Home moves on and the lock screen stays: what it followed becomes
        // its own, placed as it was.
        Places::Home if current.lock.is_none() => Lock::Own(current.home.clone()),
        Places::Home | Places::Both | Places::Desktop => Lock::Keep,
    };
    let (was_home, was_lock) = (current.video_on_home(), current.video_on_lock());
    // The place not picked keeps its video: always when a picture is picked
    // for the other, and with a video when it is the same one. The same
    // video picked for one of the two places it shows in stays in that one.
    let same = video.is_some() && current.video.as_ref() == video;
    let (on_home, on_lock) = match (places, video.is_some()) {
        (Places::Both, video) | (Places::Desktop, video) => (video, video),
        (Places::Home, false) => (false, was_lock),
        (Places::Lock, false) => (was_home, false),
        (Places::Home, true) => (true, was_lock && same && !was_home),
        (Places::Lock, true) => (was_home && same && !was_lock, true),
    };
    let player = match video {
        Some(video) => Player::Play(video.clone()),
        None => keep_or_stop(current, on_home || on_lock),
    };
    Plan {
        home,
        lock,
        live_on: live_on(current, &player, on_home, on_lock),
        player,
    }
}

fn follow_home(current: &Current) -> Plan {
    let on_home = current.video_on_home();
    let player = keep_or_stop(current, on_home);
    Plan {
        home: None,
        lock: if current.lock.is_some() {
            Lock::FollowHome
        } else {
            Lock::Keep
        },
        live_on: live_on(current, &player, on_home, on_home),
        player,
    }
}

fn keep_or_stop(current: &Current, shows: bool) -> Player {
    if current.video.is_some() && !shows {
        Player::Stop
    } else {
        Player::Keep
    }
}

fn live_on(current: &Current, player: &Player, home: bool, lock: bool) -> Option<LiveOn> {
    let next = match (player, home, lock) {
        // Nothing of ours plays: another program's wallpaper shows where it
        // did.
        (Player::Keep, false, false) => return None,
        (_, true, false) => LiveOn::Home,
        (_, false, true) => LiveOn::Lock,
        (_, true, true) | (_, false, false) => LiveOn::Both,
    };
    (next != current.live_on).then_some(next)
}

impl Plan {
    /// Whether Denial's settings document changes.
    pub fn changes_document(&self) -> bool {
        self.lock != Lock::Keep || self.live_on.is_some()
    }

    /// Puts the lock screen's picture in the document.
    pub fn put_lock(&self, document: &mut Value) {
        let own = match &self.lock {
            Lock::Keep => return,
            Lock::Own(picture) => Some(picture),
            Lock::FollowHome => None,
        };
        let lock = object(document, "lockScreen");
        lock.insert("useSystemWallpaper".into(), json!(true));
        lock.insert(
            "wallpaper".into(),
            json!(own.map_or("", |picture| picture.resource.as_str())),
        );
        match own.map(|picture| picture.placement) {
            Some(placement) if placement != Placement::default() => {
                lock.insert("wallpaperPlacement".into(), placement.kept());
            }
            _ => {
                lock.remove("wallpaperPlacement");
            }
        }
    }

    /// Puts where the video shows in the document.
    pub fn put_live_on(&self, document: &mut Value) {
        if let Some(live_on) = self.live_on {
            object(document, "appearance").insert("liveWallpaperOn".into(), json!(live_on.word()));
        }
    }

    /// The wallpapers once this is done to `current`.
    pub fn after(&self, current: &Current) -> Current {
        Current {
            home: self.home.clone().unwrap_or_else(|| current.home.clone()),
            lock: match &self.lock {
                Lock::Keep => current.lock.clone(),
                Lock::Own(picture) => Some(picture.clone()),
                Lock::FollowHome => None,
            },
            video: match &self.player {
                Player::Keep => current.video.clone(),
                Player::Play(video) => Some(video.clone()),
                Player::Stop => None,
            },
            live_on: self.live_on.unwrap_or(current.live_on),
        }
    }
}

fn object<'a>(document: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    if !document.is_object() {
        *document = json!({});
    }
    let inside = &mut document[key];
    if !inside.is_object() {
        *inside = json!({});
    }
    inside.as_object_mut().expect("it was just made one")
}

/// The picture the lock screen's depth is to be cut from, when it changes
/// between `before` and `after` with home's picture. For one of the lock
/// screen's own the shell makes the mask, as it hears of the setting.
pub fn depth(before: &Current, after: &Current) -> Option<PathBuf> {
    (after.lock.is_none() && before.lock.is_none() && after.home.resource != before.home.resource)
        .then(|| after.home.file().map(Path::to_path_buf))
        .flatten()
}

/// Every picture in use: the shell's, for each screen, and the lock
/// screen's.
pub(crate) fn used<'a>(state: &'a Value, document: &'a Value) -> impl Iterator<Item = &'a str> {
    state::resources(state).chain(document["lockScreen"]["wallpaper"].as_str())
}

impl Default for Current {
    fn default() -> Self {
        Current {
            home: Picture::new(DENIAL),
            lock: None,
            video: None,
            live_on: LiveOn::Both,
        }
    }
}

#[cfg(test)]
mod tests;
