//! Every pick over every way the wallpapers can be, through the two
//! documents and back.

use super::*;

const PLACED: Placement = Placement {
    x: 0.5,
    y: -0.25,
    zoom: 2.0,
};

/// The files before a pick.
struct Before {
    state: Value,
    document: Value,
    video: Option<PathBuf>,
}

impl Before {
    /// Home shows `h`, moved and zoomed, and so does the lock screen, or
    /// `l` when it has its `own`.
    fn new(own: bool, video: Option<&str>) -> Self {
        let mut state = json!({"version": 5, "outputs": {"DP-1": "file:/monitor.jpg"}});
        state::put(
            &mut state,
            &Picture {
                resource: "file:/h.jpg".into(),
                placement: PLACED,
            },
            state::Screens::Phone,
        );
        let mut document = json!({"lockScreen": {"dimAmount": 0.3}, "other": 1});
        if own {
            document["lockScreen"]["wallpaper"] = json!("file:/l.jpg");
        }
        if let Some(on) = video {
            document["appearance"] = json!({"liveWallpaperOn": on, "fontFamily": "Inter"});
        }
        Before {
            state,
            document,
            video: video.map(|_| PathBuf::from("/v.mp4")),
        }
    }

    fn current(&self) -> Current {
        Current::of(&self.state, &self.document, self.video.clone())
    }

    /// The files after `pick`, read back.
    fn after(&self, pick: &Pick) -> Current {
        let before = self.current();
        let plan = plan(&before, pick);
        let mut state = self.state.clone();
        if let Some(home) = &plan.home {
            state::put(&mut state, home, state::Screens::Phone);
        }
        let mut document = self.document.clone();
        plan.put_lock(&mut document);
        plan.put_live_on(&mut document);
        // Nothing beside the wallpapers changes.
        assert_eq!(state["outputs"], json!({"DP-1": "file:/monitor.jpg"}));
        assert_eq!(document["lockScreen"]["dimAmount"], json!(0.3));
        assert_eq!(document["other"], json!(1));
        if self.video.is_some() {
            assert_eq!(document["appearance"]["fontFamily"], json!("Inter"));
        }
        let video = match &plan.player {
            Player::Keep => self.video.clone(),
            Player::Play(video) => Some(video.clone()),
            Player::Stop => None,
        };
        let after = Current::of(&state, &document, video);
        assert_eq!(after, plan.after(&before), "{pick:?}");
        after
    }
}

/// What a place shows: its picture's name, `*` when the video covers it.
fn shows(current: &Current) -> (String, String) {
    let named = |picture: &Picture, video: bool| {
        let file = picture.file().expect("a file");
        let name = file.file_stem().expect("a name").to_string_lossy();
        format!("{name}{}", if video { "*" } else { "" })
    };
    (
        named(&current.home, current.video_on_home()),
        named(current.lock_picture(), current.video_on_lock()),
    )
}

fn picture(places: Places) -> Pick {
    Pick::Picture("file:/p.jpg".into(), places)
}

fn video(name: &str, places: Places) -> Pick {
    Pick::Video {
        video: PathBuf::from(format!("/{name}.mp4")),
        still: format!("file:/still-{name}.png"),
        places,
    }
}

#[test]
fn every_pick_from_every_start() {
    use Places::{Both, Home, Lock};
    let follow = Pick::LockFollowsHome;
    // The start: the lock screen's own, the video; the pick; home, lock.
    let table: &[(bool, Option<&str>, Pick, &str, &str)] = &[
        // A picture, no video.
        (false, None, picture(Home), "p", "h"),
        (false, None, picture(Lock), "h", "p"),
        (false, None, picture(Both), "p", "p"),
        (true, None, picture(Home), "p", "l"),
        (true, None, picture(Lock), "h", "p"),
        (true, None, picture(Both), "p", "p"),
        (true, None, follow.clone(), "h", "h"),
        (false, None, follow.clone(), "h", "h"),
        // A picture over a video on both.
        (false, Some("both"), picture(Home), "p", "h*"),
        (false, Some("both"), picture(Lock), "h*", "p"),
        (false, Some("both"), picture(Both), "p", "p"),
        // A picture over a video on one of them.
        (true, Some("home"), picture(Home), "p", "l"),
        (true, Some("home"), picture(Lock), "h*", "p"),
        (true, Some("home"), picture(Both), "p", "p"),
        (true, Some("home"), follow.clone(), "h*", "h*"),
        (true, Some("lock"), picture(Home), "p", "l*"),
        (true, Some("lock"), picture(Lock), "h", "p"),
        (true, Some("lock"), picture(Both), "p", "p"),
        (true, Some("lock"), follow.clone(), "h", "h"),
        // A video over pictures.
        (false, None, video("w", Home), "still-w*", "h"),
        (false, None, video("w", Lock), "h", "still-w*"),
        (false, None, video("w", Both), "still-w*", "still-w*"),
        (true, None, video("w", Home), "still-w*", "l"),
        (true, None, video("w", Lock), "h", "still-w*"),
        (true, None, video("w", Both), "still-w*", "still-w*"),
        // Another video: only one plays, so the other place keeps the still.
        (false, Some("both"), video("w", Home), "still-w*", "h"),
        (false, Some("both"), video("w", Lock), "h", "still-w*"),
        (true, Some("home"), video("w", Lock), "h", "still-w*"),
        (true, Some("lock"), video("w", Home), "still-w*", "l"),
        (true, Some("lock"), video("w", Both), "still-w*", "still-w*"),
        // The same video: added to the other place, or kept to one.
        (true, Some("home"), video("v", Lock), "h*", "still-v*"),
        (true, Some("lock"), video("v", Home), "still-v*", "l*"),
        (false, Some("both"), video("v", Home), "still-v*", "h"),
        (false, Some("both"), video("v", Lock), "h", "still-v*"),
        (true, Some("home"), video("v", Home), "still-v*", "l"),
    ];
    for (own, playing, pick, home, lock) in table {
        let after = Before::new(*own, *playing).after(pick);
        assert_eq!(
            shows(&after),
            ((*home).to_owned(), (*lock).to_owned()),
            "own {own}, video {playing:?}, {pick:?}"
        );
    }
}

#[test]
fn the_lock_screen_keeps_its_place_as_home_moves_on() {
    let before = Before::new(false, None);
    let after = before.after(&picture(Places::Home));
    assert_eq!(after.home, Picture::new("file:/p.jpg"));
    assert_eq!(after.lock, Some(before.current().home));
    assert_eq!(after.lock_picture().placement, PLACED);
    // Following again, it has home's place and none of its own.
    let back = plan(&after, &Pick::LockFollowsHome);
    let mut document = json!({"lockScreen": {"wallpaper": "x", "wallpaperPlacement": {}}});
    back.put_lock(&mut document);
    assert_eq!(
        document["lockScreen"],
        json!({
            "wallpaper": "",
            "wallpaperPlacement": {"x": 0.0, "y": 0.0, "zoom": 1.0},
            "useSystemWallpaper": true,
        })
    );
}

#[test]
fn the_player_stops_only_when_nothing_shows_it() {
    let player = |own, playing, pick| plan(&Before::new(own, playing).current(), &pick).player;
    assert_eq!(
        player(false, Some("both"), picture(Places::Home)),
        Player::Keep
    );
    assert_eq!(
        player(false, Some("both"), picture(Places::Both)),
        Player::Stop
    );
    assert_eq!(
        player(true, Some("home"), picture(Places::Home)),
        Player::Stop
    );
    assert_eq!(
        player(true, Some("lock"), Pick::LockFollowsHome),
        Player::Stop
    );
    assert_eq!(player(true, None, picture(Places::Both)), Player::Keep);
    assert_eq!(
        player(true, None, video("w", Places::Lock)),
        Player::Play("/w.mp4".into())
    );
}

#[test]
fn where_the_video_shows_is_written_only_when_it_changes() {
    let live_on = |own, playing, pick| plan(&Before::new(own, playing).current(), &pick).live_on;
    assert_eq!(
        live_on(false, Some("both"), picture(Places::Lock)),
        Some(LiveOn::Home)
    );
    // Stopped: back to both, for whatever else moves there.
    assert_eq!(
        live_on(true, Some("home"), picture(Places::Home)),
        Some(LiveOn::Both)
    );
    assert_eq!(live_on(false, None, picture(Places::Home)), None);
    assert_eq!(live_on(false, None, video("w", Places::Both)), None);
    assert_eq!(
        live_on(false, None, video("w", Places::Lock)),
        Some(LiveOn::Lock)
    );
}

#[test]
fn a_desktop_goes_on_as_it_did() {
    // A lock screen that follows the desktop follows it; its own it keeps.
    let after = Before::new(false, None).after(&picture(Places::Desktop));
    assert_eq!(
        (after.lock, after.home.resource),
        (None, "file:/p.jpg".into())
    );
    let after = Before::new(true, None).after(&picture(Places::Desktop));
    assert_eq!(after.lock, Some(Picture::new("file:/l.jpg")));
    // A video shows whatever place an earlier one had.
    let after = Before::new(true, Some("lock")).after(&video("w", Places::Desktop));
    assert!(after.video_on_home());
    assert_eq!(after.home.resource, "file:/still-w.png");
    let after = Before::new(false, Some("both")).after(&picture(Places::Desktop));
    assert_eq!(after.video, None);
    // Nothing for Denial to change: it works while Denial does not answer.
    let plan = plan(
        &Before::new(false, None).current(),
        &picture(Places::Desktop),
    );
    assert!(!plan.changes_document());
}

#[test]
fn depth_is_cut_from_the_lock_screens_picture() {
    let cut = |own, pick: Pick| {
        let before = Before::new(own, None);
        depth(&before.current(), &before.after(&pick))
    };
    // Home's own picture gets no mask when the lock screen shows another.
    assert_eq!(cut(false, picture(Places::Home)), None);
    assert_eq!(cut(true, picture(Places::Home)), None);
    assert_eq!(cut(true, picture(Places::Desktop)), None);
    // It follows home: home's is cut.
    assert_eq!(
        cut(false, picture(Places::Both)),
        Some(PathBuf::from("/p.jpg"))
    );
    assert_eq!(
        cut(false, picture(Places::Desktop)),
        Some(PathBuf::from("/p.jpg"))
    );
    // A change of `lockScreen.wallpaper` is the shell's to cut.
    assert_eq!(cut(true, picture(Places::Both)), None);
    assert_eq!(cut(false, picture(Places::Lock)), None);
}

#[test]
fn a_document_without_its_parts_gets_them() {
    let plan = plan(&Current::default(), &video("w", Places::Lock));
    let mut document = json!({});
    plan.put_lock(&mut document);
    plan.put_live_on(&mut document);
    assert_eq!(
        document,
        json!({
            "lockScreen": {
                "useSystemWallpaper": true,
                "wallpaper": "file:/still-w.png",
                "wallpaperPlacement": {"x": 0.0, "y": 0.0, "zoom": 1.0},
            },
            "appearance": {"liveWallpaperOn": "lock"},
        })
    );
}
