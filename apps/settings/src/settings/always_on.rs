//! The always-on display's screen, from the Display page and from Lock
//! screen and security: whether the locked phone keeps something on its dark
//! panel, and what: the wallpaper with the clock, the clock alone, or an app
//! that draws it, one whose desktop entry names its user unit
//! (`X-Denial-AlwaysOn`). The app picked runs; the one before it stops, and
//! starts with no session any more.

use denial_look::words::fill;
use denial_look_gpui::{island, say, solid};
use denial_wallpaper::units;
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*, px};
use serde_json::{Value, json};

use super::parts::ROW_PAD;
use super::{Layer, Settings};
use crate::apps::{self, AlwaysOn};
use crate::catalog;
use crate::denial;

const CONTENT: &str = "lockScreen.alwaysOnContent";
const APP: &str = "lockScreen.alwaysOnApp";

/// What the dark screen shows.
#[derive(Clone, Debug, PartialEq)]
enum Shows {
    Wallpaper,
    Clock,
    /// An app, by its desktop entry's id without `.desktop`.
    App(String),
}

impl Shows {
    /// What `document` has picked; None when nothing is.
    fn of(document: &Value) -> Option<Self> {
        match denial::at(document, CONTENT).as_str()? {
            "wallpaper" => Some(Shows::Wallpaper),
            "clock" => Some(Shows::Clock),
            "app" => {
                let app = denial::at(document, APP).as_str().unwrap_or_default();
                Some(Shows::App(app.to_owned()))
            }
            _ => None,
        }
    }

    fn put(&self, document: &mut Value) {
        let (content, app) = match self {
            Shows::Wallpaper => ("wallpaper", ""),
            Shows::Clock => ("clock", ""),
            Shows::App(app) => ("app", app.as_str()),
        };
        denial::put(document, APP, json!(app));
        denial::put(document, CONTENT, json!(content));
    }
}

/// The units a pick starts and stops, as `apps` name them. Only the app
/// picked `before` can run for the dark screen; with nothing picked before,
/// any of them can.
fn units_of(
    apps: &[AlwaysOn],
    before: Option<&Shows>,
    pick: &Shows,
) -> (Option<String>, Vec<String>) {
    let unit = |shows: &Shows| match shows {
        Shows::App(id) => apps
            .iter()
            .find(|app| app.id() == id)
            .map(|app| app.unit.clone()),
        _ => None,
    };
    let start = unit(pick);
    let mut stop: Vec<String> = match before {
        Some(before) => unit(before).into_iter().collect(),
        None => apps.iter().map(|app| app.unit.clone()).collect(),
    };
    stop.retain(|unit| Some(unit) != start.as_ref());
    (start, stop)
}

/// The always-on display as Settings knows it.
#[derive(Default)]
pub(in crate::settings) struct State {
    /// The apps that can draw it, by name.
    apps: Vec<AlwaysOn>,
    /// The names of those that run: what shows while nothing is picked.
    running: Vec<String>,
    /// A pick is on its way to the units.
    busy: bool,
}

impl Settings {
    /// Reads the apps that can draw the always-on display, and which run.
    pub(super) fn read_always_on(&mut self, cx: &mut Context<Self>) {
        if !crate::lock::always_on_display() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (apps, running) = cx
                .background_spawn(async {
                    let apps = apps::always_on();
                    let running: Vec<String> = apps
                        .iter()
                        .filter(|app| units::running(&app.unit))
                        .map(|app| app.app.name.clone())
                        .collect();
                    (apps, running)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let state = &mut view.always_on;
                if state.apps != apps || state.running != running {
                    state.apps = apps;
                    state.running = running;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn always_on_picked(&self) -> Option<Shows> {
        self.denial.document.as_ref().and_then(Shows::of)
    }

    /// What the row that leads here says.
    pub(super) fn always_on_shown(&self) -> SharedString {
        if catalog::find("display.aod").is_some_and(|item| !self.on(item)) {
            return "Off".into();
        }
        match self.always_on_picked() {
            Some(Shows::Wallpaper) => "Clock and wallpaper".into(),
            Some(Shows::Clock) => "Clock".into(),
            Some(Shows::App(id)) => self
                .always_on
                .apps
                .iter()
                .find(|app| app.id() == id)
                .map_or(id.into(), |app| app.app.name.clone().into()),
            None => "On".into(),
        }
    }

    /// The screen's islands: the switch (with the brightness slider while on
    /// and supported, or the fingerprint switch while off), and what shows
    /// while it is on.
    pub(super) fn always_on_screen(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let switches: Vec<_> = [
            "display.aod",
            "display.alwaysOnBrightness",
            "display.fingerprintDark",
        ]
        .into_iter()
        .filter_map(catalog::find)
        .filter(|item| self.applies(item))
        .collect();
        let count = switches.len();
        let rows = switches
            .iter()
            .enumerate()
            .fold(island(&self.look), |island, (ix, item)| {
                island
                    .when(ix > 0, |island| island.child(self.separator(0.)))
                    .child(self.setting(item, ix == 0, ix + 1 == count, layer, cx))
            });
        let mut parts = vec![rows];
        if !catalog::find("display.aod").is_some_and(|item| self.on(item)) {
            return parts;
        }
        let picked = self.always_on_picked();
        let live = layer.live() && !self.always_on.busy;
        let state = &self.always_on;
        let last = state.apps.len() + 1;
        let choice = |row: Stateful<Div>, shows: Shows, cx: &mut Context<Self>| {
            let on = picked.as_ref() == Some(&shows);
            let row = row.child(self.radio(on));
            self.live(row, live && !on, cx, move |this, _, cx| {
                this.pick_always_on(shows.clone(), cx)
            })
        };
        let wallpaper = self.row(
            "always-on-wallpaper",
            None,
            "Clock and wallpaper",
            Some("The lock screen's picture, its subject cut out of the dark".into()),
            (true, false),
        );
        let clock = self.row(
            "always-on-clock",
            None,
            "Clock",
            Some("The time and date on black".into()),
            (false, last == 1),
        );
        let mut rows = island(&self.look)
            .child(choice(wallpaper, Shows::Wallpaper, cx))
            .child(self.separator(0.))
            .child(choice(clock, Shows::Clock, cx));
        for (ix, app) in state.apps.iter().enumerate() {
            let row = self.app_row(&app.app, (false, ix + 2 == last));
            rows = rows.child(self.separator(0.)).child(choice(
                row,
                Shows::App(app.id().to_owned()),
                cx,
            ));
        }
        parts.push(self.chip_row("What it shows"));
        parts.push(rows);
        if let Some(note) = self.always_on_note(picked.as_ref()) {
            parts.push(
                island(&self.look).child(
                    div()
                        .px(px(ROW_PAD))
                        .py(px(12.))
                        .text_color(solid(self.look.palette.secondary))
                        .child(note),
                ),
            );
        }
        parts
    }

    /// What a selection cannot say: what shows while nothing is picked, and
    /// that the app picked has gone.
    fn always_on_note(&self, picked: Option<&Shows>) -> Option<SharedString> {
        let state = &self.always_on;
        match picked {
            None if !state.running.is_empty() => Some(
                fill(
                    "Nothing is picked: now {apps} draws it",
                    &[("apps", &state.running.join(", "))],
                )
                .into(),
            ),
            None if self.wallpapers.now.video_on_lock() => Some(say(
                "Nothing is picked: now it is the clock on black, because the lock screen has a video",
            )),
            None => Some(say(
                "Nothing is picked: now it is the wallpaper with the clock",
            )),
            Some(Shows::App(id)) if !state.apps.iter().any(|app| app.id() == id) => Some(say(
                "The app picked is not installed: the clock shows on black",
            )),
            _ => None,
        }
    }

    /// Has the dark screen show `pick`, starts its app and stops the ones it
    /// takes the place of.
    fn pick_always_on(&mut self, pick: Shows, cx: &mut Context<Self>) {
        if self.denial.document.is_none() {
            return self.note("Denial does not answer", cx);
        }
        let before = self.always_on_picked();
        let (start, stop) = units_of(&self.always_on.apps, before.as_ref(), &pick);
        self.change("Always-on display", move |document| pick.put(document), cx);
        if start.is_none() && stop.is_empty() {
            return;
        }
        self.always_on.busy = true;
        cx.spawn(async move |this, cx| {
            let changed = cx
                .background_spawn(async move { units::change(start.as_deref(), &stop) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.always_on.busy = false;
                if let Err(why) = changed {
                    view.note(
                        fill("Could not change the app: {why}", &[("why", &why)]),
                        cx,
                    );
                }
                view.read_always_on(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> AlwaysOn {
        AlwaysOn {
            app: apps::App {
                id: format!("{id}.desktop"),
                name: id.to_owned(),
                startup_wm_class: None,
                desktop_file: Default::default(),
                icon: None,
                android: None,
                over_lock: false,
            },
            unit: format!("{id}.service"),
        }
    }

    #[test]
    fn a_pick_stops_only_what_it_takes_the_place_of() {
        let apps = [app("pet"), app("art")];
        let pet = Shows::App("pet".into());
        let art = Shows::App("art".into());
        let units = |before: Option<&Shows>, pick: &Shows| {
            let (start, stop) = units_of(&apps, before, pick);
            (start.unwrap_or_default(), stop.join(" "))
        };
        let is = |start: &str, stop: &str| (start.to_owned(), stop.to_owned());
        assert_eq!(units(Some(&pet), &art), is("art.service", "pet.service"));
        assert_eq!(units(Some(&pet), &Shows::Clock), is("", "pet.service"));
        assert_eq!(units(Some(&Shows::Clock), &pet), is("pet.service", ""));
        assert_eq!(units(Some(&pet), &pet), is("pet.service", ""));
        // Nothing was picked: whatever ran stops.
        assert_eq!(units(None, &pet), is("pet.service", "art.service"));
        assert_eq!(
            units(None, &Shows::Wallpaper),
            is("", "pet.service art.service")
        );
        // One that is no longer installed has no unit to stop.
        let gone = Shows::App("gone".into());
        assert_eq!(units(Some(&gone), &Shows::Clock), is("", ""));
    }

    #[test]
    fn a_pick_is_read_back_and_a_missing_one_is_none() {
        for shows in [
            Shows::Wallpaper,
            Shows::Clock,
            Shows::App("org.example.Pet".into()),
        ] {
            let mut document = json!({"lockScreen": {"alwaysOnApp": "old"}});
            shows.put(&mut document);
            assert_eq!(Shows::of(&document), Some(shows));
        }
        assert_eq!(Shows::of(&json!({})), None);
        assert_eq!(
            Shows::of(&json!({"lockScreen": {"alwaysOnContent": "?"}})),
            None
        );
    }
}
