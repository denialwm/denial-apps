//! Android's screens: the page with the switch, how Android runs, and its
//! apps; and one app, which opens, stops, clears and uninstalls there.
//! Everything goes through droidloomd (`crate::droidloom`), whose calls
//! block, so they run in the background. While a screen shows, or the home
//! screen with Android's line, the page reads how Android runs every two
//! seconds, and Droidloom's unit with it; when the unit failed, its last
//! words in the journal say why.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::words::{fill, tr};
use denial_look_gpui::{Icon, island, solid};
use gpui::{
    ClipboardItem, Context, Div, FontWeight, ObjectFit, SharedString, Stateful, StyledImage, Task,
    div, img, prelude::*, px,
};

use super::page::FAINT;
use super::parts::{Fill, ROW_GAP, ROW_PAD};
use super::system::APP_ICON;
use super::{Dialog, Layer, Screen, Settings};
use crate::apps::{self, App};
use crate::catalog::Section;
use crate::droidloom::{
    self, Action, Cell, Density, Details, GamesDriver, GoogleRegistration, Isolation, Stats, Unit,
    UnitState,
};
use crate::{about, clock};

/// How often the page reads how Android runs.
const READ_EVERY: Duration = Duration::from_secs(2);
/// How often to check again while waiting for Google Play services to check in.
const GOOGLE_ID_RETRY: Duration = Duration::from_secs(10);

/// The sizes Android apps can be drawn at, as shares of the default density.
pub(super) const SIZES: [&str; 4] = ["Small", "Default", "Large", "Larger"];
pub(super) const SIZE_SCALES: [f32; 4] = [0.85, 1.0, 1.15, 1.3];

/// Android's density for the default size, per unit of the scale Denial
/// gives windows: 460 dpi at scale 2, which matches a stock Android phone
/// side by side. Android's own 160 drew its apps smaller than Denial's.
/// Droidloom draws apps at it until a size is picked.
pub(super) const DEFAULT_DPI: f32 = 230.0;

/// The OpenGL drivers games can start with, in the order `DRIVERS` names
/// them.
const DRIVERS: [&str; 2] = ["ANGLE", "Mesa"];
const GAMES_DRIVERS: [GamesDriver; 2] = [GamesDriver::Angle, GamesDriver::Mesa];

/// Android's density at the size `option` of `SIZES`.
fn size_dpi(scale: f32, option: usize) -> Option<u32> {
    let share = SIZE_SCALES.get(option)?;
    Some((DEFAULT_DPI * scale * share).round() as u32)
}

/// Android as Settings knows it.
#[derive(Default)]
pub(super) struct Android {
    /// How it runs; None while it does not.
    stats: Option<Stats>,
    /// Why it ended, while it does not run.
    ended: Option<String>,
    /// Droidloom's unit; None while the service manager does not answer.
    unit: Option<UnitState>,
    /// Why the unit failed, for the failure it describes.
    failure: Option<(UnitState, Option<String>)>,
    /// Read once at least since a screen opened.
    read: bool,
    /// The share of the whole processor it used since the last reading.
    cpu: Option<f32>,
    last_cpu: Option<(Instant, u64)>,
    release: Option<String>,
    /// The Android apps in the launcher.
    apps: Vec<App>,
    /// What Android said about each app, by package, or why it did not.
    details: HashMap<String, Result<Details, String>>,
    /// The app being acted on, and what its screen says meanwhile.
    busy: Option<(String, &'static str)>,
    /// Android is being restarted from here.
    restarting: bool,
    /// The display's density, read once Android is ready while its page
    /// shows; None until then.
    density: Option<Density>,
    reading_density: bool,
    /// The driver games start with, read like the density.
    games: Option<GamesDriver>,
    reading_games: bool,
    /// Read when the page opens and when Android gets ready; None where
    /// Droidloom has no such choice.
    isolation: Option<Isolation>,
    /// Waiting for the password, or for Droidloom's setup.
    isolating: bool,
    /// Whether Android apps get this device's contacts, read like the
    /// isolation.
    contacts: Option<bool>,
    choosing_contacts: bool,
    /// Google Play uncertified-device registration state, read once Android is
    /// ready while its page shows.
    google_id: GoogleRegistration,
    reading_google_id: bool,
    google_checked_at: Option<Instant>,
    /// The registration ID was copied from this screen; keeps the next-step
    /// hint visible after returning from the browser.
    google_copied: bool,
    /// Clearing Google Play Store and Play services storage before restarting.
    clearing_google_play: bool,
    reading: Option<Task<()>>,
}

impl Screen {
    fn shows_android(&self) -> bool {
        self.is_page("android") || matches!(self, Screen::AndroidApp { .. })
    }

    /// Shows whether Android runs: its screens, and its line on the home
    /// screen.
    fn follows_android(&self) -> bool {
        self.shows_android() || *self == Screen::Home
    }
}

impl Settings {
    /// Reads Android's apps when its page opens, an app's details when its
    /// screen does, and how Android runs while either shows.
    pub(super) fn follow_android(&mut self, cx: &mut Context<Self>) {
        if !self.screen.follows_android() || !droidloom::installed() {
            self.android.reading = None;
            self.android.read = false;
            return;
        }
        if self.screen.follows_android() {
            self.installed.droidloom = droidloom::starts();
        }
        if self.screen.is_page("android") {
            self.android.release = droidloom::release();
            self.android.density = None;
            self.android.games = None;
            self.android.google_checked_at = None;
            self.android.google_copied = false;
            self.read_isolation(cx);
            self.read_contacts(cx);
            self.read_android_apps(cx);
            if self.android.stats.as_ref().is_some_and(|stats| stats.ready)
                && !self.android.reading_google_id
            {
                self.read_google_id(cx);
            }
        }
        if let Screen::AndroidApp { package } = &self.screen {
            let package = package.to_string();
            // Opened from outside (`settings android-app:<package>`), before
            // the Android page read the apps.
            if self.android.apps.is_empty() {
                self.read_android_apps(cx);
            }
            self.read_details(package, cx);
        }
        if self.android.reading.is_some() {
            return;
        }
        self.android.reading = Some(cx.spawn(async move |this, cx| {
            loop {
                let unit = cx.background_spawn(droidloom::unit()).await.ok();
                let cell = cx.background_spawn(async { droidloom::cell() }).await;
                if this
                    .update(cx, |view, cx| view.take_reading(unit, cell, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(READ_EVERY).await;
            }
        }));
    }

    fn take_reading(&mut self, unit: Option<UnitState>, cell: Cell, cx: &mut Context<Self>) {
        let (stats, ended) = match cell {
            Cell::Running(stats) => (Some(stats), None),
            Cell::Stopped(why) => (None, why),
            Cell::Absent => (None, None),
        };
        let android = &mut self.android;
        android.ended = ended;
        android.unit = unit;
        if let Some(state) = unit.filter(|state| state.unit == Unit::Failed)
            && android
                .failure
                .as_ref()
                .is_none_or(|(known, _)| *known != state)
        {
            android.failure = Some((state, None));
            cx.spawn(async move |this, cx| {
                let why = cx
                    .background_spawn(async move { droidloom::failure(state) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if let Some((known, said)) = &mut view.android.failure
                        && *known == state
                    {
                        *said = why;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let now = Instant::now();
        let used = stats.as_ref().and_then(|stats| stats.cpu_usec);
        android.cpu = match (android.last_cpu, used) {
            (Some((then, before)), Some(used)) if used >= before => {
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
                let wall = now.duration_since(then).as_micros() as f32 * cores as f32;
                (wall > 0.0).then(|| (used - before) as f32 / wall)
            }
            _ => None,
        };
        android.last_cpu = used.map(|used| (now, used));
        if stats.as_ref().is_some_and(|stats| stats.ready)
            || unit.is_some_and(|state| state.unit == Unit::Failed)
        {
            android.restarting = false;
        }
        let was_ready = android.stats.as_ref().is_some_and(|stats| stats.ready);
        android.stats = stats;
        android.read = true;
        let ready = android.stats.as_ref().is_some_and(|stats| stats.ready);
        if !ready {
            android.density = None;
            android.games = None;
            android.google_id = GoogleRegistration::NotApplicable;
            android.google_checked_at = None;
            android.google_copied = false;
        } else if self.screen.is_page("android") {
            if !was_ready {
                self.read_isolation(cx);
                self.read_contacts(cx);
            }
            let android = &self.android;
            if android.density.is_none() && !android.reading_density {
                self.read_density(cx);
            }
            if self.android.games.is_none() && !self.android.reading_games {
                self.read_games_driver(cx);
            }
            let check_google_id = !self.android.reading_google_id
                && match self.android.google_checked_at {
                    None => true,
                    Some(checked) => {
                        self.android.google_id == GoogleRegistration::Waiting
                            && checked.elapsed() >= GOOGLE_ID_RETRY
                    }
                };
            if check_google_id {
                self.read_google_id(cx);
            }
        }
        cx.notify();
    }

    fn read_google_id(&mut self, cx: &mut Context<Self>) {
        self.android.reading_google_id = true;
        if self.android.google_id == GoogleRegistration::Waiting {
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async { droidloom::google_id() }).await;
            let _ = this.update(cx, |view, cx| {
                view.android.reading_google_id = false;
                if !view.android.stats.as_ref().is_some_and(|stats| stats.ready) {
                    return;
                }
                view.android.google_checked_at = Some(Instant::now());
                let changed = view.android.google_id != state
                    || view.android.google_id == GoogleRegistration::Waiting;
                if !matches!(state, GoogleRegistration::Ready(_)) {
                    view.android.google_copied = false;
                }
                view.android.google_id = state;
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn read_games_driver(&mut self, cx: &mut Context<Self>) {
        self.android.reading_games = true;
        cx.spawn(async move |this, cx| {
            let driver = cx
                .background_spawn(async { droidloom::games_driver() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.reading_games = false;
                view.android.games = driver.ok();
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts games on the driver picked from `DRIVERS`.
    fn pick_games_driver(&mut self, option: usize, cx: &mut Context<Self>) {
        let (Some(before), Some(&driver)) = (self.android.games, GAMES_DRIVERS.get(option)) else {
            return;
        };
        self.android.games = Some(driver);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move { droidloom::set_games_driver(driver) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Err(why) = set {
                    view.android.games = Some(before);
                    view.note(fill("Android said: {why}", &[("why", &why)]), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_isolation(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let isolation = cx.background_spawn(async { droidloom::isolation() }).await;
            let _ = this.update(cx, |view, cx| {
                if !view.android.isolating && view.android.isolation != isolation {
                    view.android.isolation = isolation;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Isolates Android or stops that, then offers the restart it takes.
    fn isolate_android(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(before) = self.android.isolation else {
            return;
        };
        self.android.isolating = true;
        self.android.isolation = Some(Isolation { on, ..before });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (set, now) = cx
                .background_spawn(
                    async move { (droidloom::set_isolation(on), droidloom::isolation()) },
                )
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.isolating = false;
                let now = now.unwrap_or(before);
                view.android.isolation = Some(now);
                match set {
                    Err(why) => view.note(
                        fill("Could not change the isolation: {why}", &[("why", &why)]),
                        cx,
                    ),
                    Ok(()) if now.pending && view.android.stats.is_some() => {
                        view.ask_restart_android(cx)
                    }
                    Ok(()) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_contacts(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let contacts = cx.background_spawn(async { droidloom::contacts() }).await;
            let _ = this.update(cx, |view, cx| {
                if !view.android.choosing_contacts && view.android.contacts != contacts {
                    view.android.contacts = contacts;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Gives Android apps this device's contacts or stops that, then offers
    /// the restart it takes.
    fn share_contacts(&mut self, on: bool, cx: &mut Context<Self>) {
        self.android.choosing_contacts = true;
        self.android.contacts = Some(on);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (set, now) = cx
                .background_spawn(
                    async move { (droidloom::set_contacts(on), droidloom::contacts()) },
                )
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.choosing_contacts = false;
                view.android.contacts = Some(now.unwrap_or(!on));
                match set {
                    Err(why) => view.note(
                        fill("Could not change the contacts: {why}", &[("why", &why)]),
                        cx,
                    ),
                    Ok(()) if view.android.stats.is_some() => view.ask_restart_android(cx),
                    Ok(()) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_density(&mut self, cx: &mut Context<Self>) {
        self.android.reading_density = true;
        cx.spawn(async move |this, cx| {
            let density = cx.background_spawn(async { droidloom::density() }).await;
            let _ = this.update(cx, |view, cx| {
                view.android.reading_density = false;
                view.android.density = density.ok();
                cx.notify();
            });
        })
        .detach();
    }

    /// Draws Android apps at the size picked from `SIZES`.
    fn pick_android_size(&mut self, option: usize, cx: &mut Context<Self>) {
        let (Some(density), Some(dpi)) =
            (self.android.density, size_dpi(self.screen_scale, option))
        else {
            return;
        };
        let before = (density.dpi, self.densities.every);
        // Screens of another scale, such as a monitor, take the same size
        // in their own units.
        let per_scale = DEFAULT_DPI * SIZE_SCALES[option];
        self.android.density = Some(Density { dpi, ..density });
        self.densities.every = Some(per_scale);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx
                .background_spawn(async move {
                    droidloom::set_density(dpi)?;
                    droidloom::set_densities(None, Some(per_scale))
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Err(why) = set {
                    if let Some(density) = &mut view.android.density {
                        density.dpi = before.0;
                    }
                    view.densities.every = before.1;
                    view.note(fill("Android said: {why}", &[("why", &why)]), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_android_apps(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let apps = cx.background_spawn(async { apps::read() }).await;
            let _ = this.update(cx, |view, cx| {
                view.android.apps = apps
                    .into_iter()
                    .filter(|app| app.android.is_some())
                    .collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn read_details(&mut self, package: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let asked = package.clone();
            let details = cx
                .background_spawn(async move { droidloom::details(&asked) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.details.insert(package, details);
                cx.notify();
            });
        })
        .detach();
    }

    /// Droidloom failed to start or stopped on an error.
    fn android_failed(&self) -> bool {
        let android = &self.android;
        !android.restarting
            && (android.unit.is_some_and(|state| state.unit == Unit::Failed)
                || android.ended.is_some())
    }

    /// Why Android does not run, when it failed and the reason is known.
    fn android_failure(&self) -> Option<&str> {
        if !self.android_failed() {
            return None;
        }
        let android = &self.android;
        android.ended.as_deref().or_else(|| {
            android
                .failure
                .as_ref()
                .filter(|(state, _)| Some(*state) == android.unit)
                .and_then(|(_, said)| said.as_deref())
        })
    }

    /// What Android does now, in a few words.
    fn android_state(&self) -> &'static str {
        let android = &self.android;
        let unit = android.unit.map(|state| state.unit);
        match &android.stats {
            _ if android.restarting => "Restarting…",
            _ if self.android_failed() => "Failed",
            Some(stats) if stats.ready => "Ready",
            Some(_) => "Starting…",
            None if unit == Some(Unit::Starting) => "Starting…",
            None if unit == Some(Unit::Stopping) => "Stopping…",
            None if self.installed.droidloom => "Stopped",
            None => "Off",
        }
    }

    /// The Android page: the switch, how Android runs and its apps.
    pub(super) fn android_page(
        &self,
        sections: &'static [Section],
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        if !droidloom::installed() {
            return vec![island(&self.look).child(self.row(
                "android-missing",
                Some(Icon::Android),
                "Droidloom is not installed",
                Some("Android apps run through Droidloom; install it to run them".into()),
                (true, true),
            ))];
        }
        let mut parts = self.page(sections, layer, cx);
        if !self.android.read {
            return parts;
        }
        let android = &self.android;
        let live = layer.live();
        let running = android.stats.is_some();
        if running || self.installed.droidloom {
            let version = android
                .stats
                .as_ref()
                .and_then(|stats| stats.android.clone())
                .map_or_else(
                    || tr("Android").to_owned(),
                    |version| fill("Android {version}", &[("version", &version)]),
                );
            let restart = self.button(
                "restart-android",
                if running { "Restart" } else { "Start" },
                Fill::Control,
                live && !android.restarting && !android.clearing_google_play,
                cx,
                move |this, _, cx| {
                    if running {
                        this.ask_restart_android(cx)
                    } else {
                        this.restart_android(cx)
                    }
                },
            );
            let failure = self.android_failure().map(|why| {
                div()
                    .px(px(ROW_PAD))
                    .pb(px(ROW_GAP))
                    .text_color(solid(self.look.palette.secondary))
                    .child(SharedString::from(why.to_owned()))
            });
            parts.push(
                island(&self.look)
                    .child(self.row(
                        "android-state",
                        Some(Icon::Android),
                        version,
                        Some(tr(self.android_state()).into()),
                        (true, false),
                    ))
                    .children(failure)
                    .child(
                        div()
                            .px(px(ROW_PAD))
                            .pb(px(ROW_PAD))
                            .child(self.buttons([restart])),
                    ),
            );
        }
        {
            // The size Droidloom gives every screen; faint until Android
            // tells its density.
            let per_scale = self.densities.every.unwrap_or(DEFAULT_DPI);
            let dpi = android
                .density
                .map(|_| (per_scale * self.screen_scale).round() as u32);
            let picked = SIZE_SCALES
                .iter()
                .position(|share| dpi.is_some() && (DEFAULT_DPI * share - per_scale).abs() < 0.5)
                .unwrap_or(SIZES.len());
            parts.push(self.chip_row("Display"));
            parts.push(
                island(&self.look).child(
                    self.options_row(
                        "android.size",
                        "Display size",
                        dpi.map(|dpi| fill("{dpi} dpi", &[("dpi", &dpi.to_string())]).into()),
                        &SIZES,
                        picked,
                        live && dpi.is_some(),
                        (true, true),
                        cx,
                        Rc::new(|this, option, _, cx| this.pick_android_size(option, cx)),
                    )
                    .child(
                        div()
                            .text_color(solid(self.look.palette.secondary))
                            .child(tr("Open Android apps may restart to take the new size")),
                    )
                    .when(dpi.is_none(), |row| row.opacity(FAINT)),
                ),
            );
        }
        {
            // Faint until Droidloom tells the driver.
            let games = android.games;
            let picked = games
                .and_then(|games| GAMES_DRIVERS.iter().position(|driver| *driver == games))
                .unwrap_or(DRIVERS.len());
            parts.push(self.chip_row("Games"));
            parts.push(
                island(&self.look).child(
                    self.options_row(
                        "android.games-driver",
                        "Graphics driver",
                        None,
                        &DRIVERS,
                        picked,
                        live && games.is_some(),
                        (true, true),
                        cx,
                        Rc::new(|this, option, _, cx| this.pick_games_driver(option, cx)),
                    )
                    .child(
                        div()
                            .text_color(solid(self.look.palette.secondary))
                            .child(tr("Open games take the new driver when they start again")),
                    )
                    .when(games.is_none(), |row| row.opacity(FAINT)),
                ),
            );
        }
        if let Some(on) = android.contacts {
            parts.push(self.chip_row("Contacts"));
            parts.push(self.contacts_island(on, live, cx));
        }
        if let Some(isolation) = android.isolation {
            parts.push(self.chip_row("Security"));
            parts.push(self.isolation_island(isolation, live, cx));
        }
        if android.stats.as_ref().is_some_and(|stats| stats.ready)
            && !matches!(android.google_id, GoogleRegistration::NotApplicable)
        {
            parts.push(self.chip_row("Google Play"));
            parts.push(self.google_certification_island(live, cx));
        }
        if let Some(stats) = &android.stats {
            let mut rows: Vec<(&str, String)> = vec![("Running for", about::up_time(stats.up))];
            if let Some(ready_in) = stats.ready_in {
                rows.push((
                    "Started in",
                    fill(
                        "{seconds} s",
                        &[("seconds", &format!("{:.1}", ready_in.as_secs_f32()))],
                    ),
                ));
            }
            if let Some(memory) = stats.memory {
                rows.push(("Memory", about::bytes(memory)));
            }
            if let Some(swap) = stats.swap.filter(|swap| *swap > 0) {
                rows.push(("Swapped out", about::bytes(swap)));
            }
            if let Some(cpu) = android.cpu {
                rows.push(("Processor", format!("{:.0}%", cpu * 100.0)));
            }
            let counts = [
                ("Processes", stats.processes),
                ("App processes", stats.app_processes),
                ("Threads", stats.threads),
            ];
            rows.extend(
                counts
                    .into_iter()
                    .filter_map(|(title, count)| Some((title, count?.to_string()))),
            );
            parts.push(self.chip_row("Now"));
            parts.push(self.value_rows(rows));

            // What apps learn about the phone, and what runs them.
            let mut rows: Vec<(&str, String)> = Vec::new();
            if let Some(model) = &stats.model {
                rows.push(("Model", model.clone()));
            }
            if let Some(name) = &stats.name {
                rows.push(("Device name", name.clone()));
            }
            if let Some(release) = &android.release {
                rows.push(("Droidloom", release.clone()));
            }
            if !rows.is_empty() {
                parts.push(self.chip_row("Shown to apps"));
                parts.push(self.value_rows(rows));
            }
        }
        if android.apps.is_empty() {
            return parts;
        }
        parts.push(self.chip_row("Apps"));
        parts.push(self.rows_island(
            android.apps.iter(),
            ROW_PAD + APP_ICON + ROW_GAP,
            |app, ends| {
                let package: SharedString = app
                    .android
                    .as_ref()
                    .map(|android| android.package.clone())
                    .unwrap_or_default()
                    .into();
                let row = self.app_row(app, ends).child(self.chevron());
                self.live(row, live, cx, move |this, window, cx| {
                    let package = package.clone();
                    this.open(Screen::AndroidApp { package }, window, cx)
                })
            },
        ));
        parts
    }

    fn isolation_island(
        &self,
        Isolation { on, pending }: Isolation,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let detail = if pending && self.android.stats.is_some() && !self.android.isolating {
            "Takes effect when Android restarts"
        } else {
            "Android's root becomes an ordinary user of this device"
        };
        let row = self
            .row(
                "android-isolation",
                None,
                tr("Isolate Android"),
                Some(tr(detail).into()),
                (true, false),
            )
            .child(self.toggle(on));
        let live = live && !self.android.isolating;
        island(&self.look)
            .child(self.live(row, live, cx, move |this, _, cx| {
                this.isolate_android(!on, cx)
            }))
            .child(
                div()
                    .px(px(ROW_PAD))
                    .pb(px(ROW_PAD))
                    .text_color(solid(self.look.palette.secondary))
                    .child(tr(
                        "Newer and less tested, so it is off unless you turn it on",
                    )),
            )
    }

    fn contacts_island(&self, on: bool, live: bool, cx: &mut Context<Self>) -> Div {
        let row = self
            .row(
                "android-contacts",
                None,
                tr("Use this device's contacts"),
                Some(tr("Android apps read them instead of Android's own").into()),
                (true, false),
            )
            .child(self.toggle(on));
        let live = live && !self.android.choosing_contacts;
        island(&self.look)
            .child(self.live(row, live, cx, move |this, _, cx| {
                this.share_contacts(!on, cx)
            }))
            .child(
                div()
                    .px(px(ROW_PAD))
                    .pb(px(ROW_PAD))
                    .text_color(solid(self.look.palette.secondary))
                    .child(tr(
                        "An app still asks for your contacts first. Those hidden from Android apps in Phone stay out.",
                    )),
            )
    }

    fn google_certification_island(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let android = &self.android;
        let busy = android.restarting || android.clearing_google_play;
        let active = live && !busy;
        match &android.google_id {
            GoogleRegistration::Ready(id) => {
                let detail = if android.clearing_google_play {
                    "Clearing Google Play and restarting…"
                } else if android.restarting {
                    "Restarting…"
                } else if android.google_copied {
                    "ID copied. Paste it on Google's page, wait a few minutes, then tap Clear Play & restart."
                } else {
                    "If Google Play says this device is not certified, register it with Google, wait a few minutes, then clear Play and restart."
                };
                let id = id.clone();
                let copy_open = self.button(
                    "android-google-copy",
                    "Copy ID & open Google",
                    Fill::Accent,
                    active,
                    cx,
                    move |this, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                        this.android.google_copied = true;
                        this.note(tr("ID copied"), cx);
                        cx.open_url(droidloom::GOOGLE_UNCERTIFIED_URL);
                    },
                );
                let clear_restart = self.button(
                    "android-google-clear",
                    "Clear Play & restart",
                    Fill::Control,
                    active,
                    cx,
                    |this, _, cx| this.ask_clear_google_play(cx),
                );
                let side_by_side =
                    self.wide && (self.window_pixels.0 as f32 / self.scale) >= 920.0;
                let actions = if side_by_side {
                    self.buttons([copy_open, clear_restart])
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(self.buttons([copy_open]))
                        .child(self.buttons([clear_restart]))
                };
                island(&self.look)
                    .child(self.row(
                        "android-google-cert",
                        None,
                        tr("Google Play certification"),
                        Some(tr(detail).into()),
                        (true, false),
                    ))
                    .child(div().px(px(ROW_PAD)).pb(px(ROW_PAD)).child(actions))
            }
            GoogleRegistration::Waiting => {
                let check = self.button(
                    "android-google-check",
                    if android.reading_google_id {
                        "Checking…"
                    } else {
                        "Check again"
                    },
                    Fill::Control,
                    active && !android.reading_google_id,
                    cx,
                    |this, _, cx| this.read_google_id(cx),
                );
                island(&self.look)
                    .child(self.row(
                        "android-google-cert",
                        None,
                        tr("Google Play certification"),
                        Some(
                            tr("Google has not assigned an ID yet. Open Play Store with an internet connection and wait a moment.")
                                .into(),
                        ),
                        (true, false),
                    ))
                    .child(
                        div()
                            .px(px(ROW_PAD))
                            .pb(px(ROW_PAD))
                            .child(self.buttons([check])),
                    )
            }
            GoogleRegistration::NotApplicable => island(&self.look),
        }
    }

    /// Titled rows, each with its value.
    fn value_rows(&self, rows: Vec<(&'static str, String)>) -> Div {
        self.rows_island(rows.into_iter(), 0., |(title, value), ends| {
            self.row(title, None, tr(title), None, ends)
                .child(self.value(value))
        })
    }

    /// Android's line under its title on the home screen.
    pub(super) fn android_summary(&self) -> SharedString {
        let summary = match (
            droidloom::installed(),
            self.installed.droidloom,
            self.android_failed(),
        ) {
            (false, _, _) => "Droidloom is not installed",
            (true, false, _) => "Off",
            (true, true, false) => "On",
            (true, true, true) => "On – failed",
        };
        summary.into()
    }

    /// The app with `package`, while the launcher lists it.
    pub(super) fn android_app(&self, package: &str) -> Option<&App> {
        self.android.apps.iter().find(|app| {
            app.android
                .as_ref()
                .is_some_and(|android| android.package == package)
        })
    }

    /// One Android app: open or stop it, its storage, what it is, and
    /// uninstalling it.
    pub(super) fn android_app_screen(
        &self,
        package: &SharedString,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let Some(app) = self.android_app(package) else {
            return vec![self.notice_row("This app is no longer installed")];
        };
        let android = &self.android;
        let ready = android.stats.as_ref().is_some_and(|stats| stats.ready);
        let busy = android
            .busy
            .as_ref()
            .filter(|(busy, _)| busy == package.as_ref())
            .map(|(_, doing)| *doing);
        let live = layer.live() && ready && android.busy.is_none();
        let details = android.details.get(package.as_ref());
        let status: SharedString = match (busy, details) {
            (Some(doing), _) => tr(doing).into(),
            (None, Some(Ok(details))) if !details.version.is_empty() => {
                fill("Version {version}", &[("version", &details.version)]).into()
            }
            (None, Some(Ok(_))) => SharedString::default(),
            (None, Some(Err(why))) => why.clone().into(),
            (None, None) if ready => tr("Reading…").into(),
            (None, None) => tr("Android does not run").into(),
        };
        let open = {
            let app = app.clone();
            self.button(
                "open",
                "Open",
                Fill::Accent,
                live,
                cx,
                move |this, _, cx| this.open_android_app(app.clone(), cx),
            )
        };
        let stop = self.app_button(
            package,
            "stop",
            "Stop",
            Fill::Control,
            live,
            cx,
            |this, package, cx| this.android_action(package, Action::Stop, "Stopping…", cx),
        );
        let picture = match &app.icon {
            Some(path) => img(path.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => self.tile(Icon::Android, 56.).into_any_element(),
        };
        let hero = island(&self.look)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .p(px(ROW_PAD))
            .pt(px(22.))
            .child(div().size(px(56.)).child(picture))
            .child(
                div()
                    .pt(px(6.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(app.name.clone()),
            )
            .child(
                div()
                    .text_color(solid(self.look.palette.secondary))
                    .child(status),
            )
            .child(self.buttons([open, stop]).w_full().pt(px(12.)));
        let mut parts = vec![hero];

        let Some(Ok(details)) = details else {
            return parts;
        };
        if let Some(background) = details.background {
            parts.push(self.background_row(
                package,
                background,
                details.background_fixed,
                live,
                cx,
            ));
        }
        let sizes = [
            ("App", details.app_bytes),
            ("Data", details.data_bytes),
            ("Cache", details.cache_bytes),
        ];
        let clear_cache = self.app_button(
            package,
            "clear-cache",
            "Clear cache",
            Fill::Control,
            live && details.cache_bytes > 0,
            cx,
            |this, package, cx| this.android_action(package, Action::ClearCache, "Clearing…", cx),
        );
        let clear_data = self.app_button(
            package,
            "clear-data",
            "Clear storage",
            Fill::Danger,
            live,
            cx,
            |this, package, cx| this.ask_clear_android_app(package, cx),
        );
        parts.push(self.chip_row("Storage"));
        parts.push(
            island(&self.look)
                .children(sizes.into_iter().enumerate().map(|(ix, (title, bytes))| {
                    div()
                        .when(ix > 0, |row| row.child(self.separator(0.)))
                        .child(
                            self.row(title, None, tr(title), None, (ix == 0, false))
                                .child(self.value(about::bytes(bytes))),
                        )
                }))
                .child(
                    div()
                        .px(px(ROW_PAD))
                        .pb(px(ROW_PAD))
                        .child(self.buttons([clear_cache, clear_data])),
                ),
        );

        let mut about_rows: Vec<(&str, String)> = Vec::new();
        if !details.version.is_empty() {
            about_rows.push(("Version", details.version.clone()));
        }
        if details.installed_ms > 0 {
            about_rows.push(("Installed", clock::day_of(details.installed_ms)));
        }
        if details.updated_ms > details.installed_ms {
            about_rows.push(("Updated", clock::day_of(details.updated_ms)));
        }
        about_rows.push(("Package", package.to_string()));
        parts.push(self.chip_row("About"));
        parts.push(
            self.rows_island(about_rows.into_iter(), 0., |(title, value), ends| {
                self.row(title, None, tr(title), None, ends)
                    .child(self.value(value))
            }),
        );

        let more = self
            .row(
                "android-settings",
                Some(Icon::Settings),
                "Permissions and notifications",
                Some(tr("In Android's settings").into()),
                (true, true),
            )
            .child(self.chevron());
        let package_owned = package.to_string();
        parts.push(
            island(&self.look).child(self.live(more, live, cx, move |this, _, cx| {
                this.android_action(package_owned.clone(), Action::Settings, "Opening…", cx)
            })),
        );

        if !details.system {
            let uninstall = self.app_button(
                package,
                "uninstall",
                "Uninstall",
                Fill::Danger,
                live,
                cx,
                |this, package, cx| this.ask_uninstall_android_app(package, cx),
            );
            parts.push(
                island(&self.look)
                    .p(px(ROW_PAD))
                    .child(self.buttons([uninstall])),
            );
        }
        parts
    }

    /// Whether the app may run while it is not on screen: Android's
    /// "Allow background usage". Apps Android keeps running show it faint.
    fn background_row(
        &self,
        package: &SharedString,
        on: bool,
        fixed: bool,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let detail = match (fixed, on) {
            (true, _) => "Android keeps it running",
            (false, true) => "It may work while it is not on screen",
            (false, false) => "Only while it is on screen",
        };
        let row = self
            .row(
                "android-background",
                None,
                tr("Run in the background"),
                Some(tr(detail).into()),
                (true, true),
            )
            .child(self.toggle(on));
        if fixed {
            return island(&self.look).child(row.opacity(FAINT));
        }
        let package = package.to_string();
        island(&self.look).child(self.live(row, live, cx, move |this, _, cx| {
            let action = if on {
                Action::RestrictBackground
            } else {
                Action::AllowBackground
            };
            this.android_action(package.clone(), action, "Changing…", cx)
        }))
    }

    /// A button on an app's screen that acts on its package.
    #[allow(clippy::too_many_arguments)]
    fn app_button(
        &self,
        package: &SharedString,
        id: &'static str,
        label: &'static str,
        fill: Fill,
        live: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let package = package.to_string();
        self.button(id, label, fill, live, cx, move |this, _, cx| {
            action(this, package.clone(), cx)
        })
    }

    fn open_android_app(&mut self, app: App, cx: &mut Context<Self>) {
        let Some(android) = app.android.clone() else {
            return;
        };
        self.android.busy = Some((android.package.clone(), "Opening…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { droidloom::open(&android) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.busy = None;
                if let Err(why) = opened {
                    view.note(
                        fill(
                            "Could not open {name}: {why}",
                            &[("name", &app.name), ("why", &why)],
                        ),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Does `action` to `package`, its screen saying `doing` meanwhile, then
    /// reads it again; after an uninstall, goes back to the page.
    fn android_action(
        &mut self,
        package: String,
        action: Action,
        doing: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.android.busy = Some((package.clone(), doing));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let asked = package.clone();
            let done = cx
                .background_spawn(async move { droidloom::act(&asked, action) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.android.busy = None;
                match done {
                    Err(why) => view.note(fill("Android said: {why}", &[("why", &why)]), cx),
                    Ok(()) if action == Action::Uninstall => {
                        view.android.details.remove(&package);
                        view.android.apps.retain(|app| {
                            app.android
                                .as_ref()
                                .is_none_or(|android| android.package != package)
                        });
                        view.note(tr("Uninstalled"), cx);
                    }
                    Ok(()) => {
                        if matches!(
                            action,
                            Action::ClearCache
                                | Action::ClearData
                                | Action::AllowBackground
                                | Action::RestrictBackground
                        ) {
                            view.read_details(package.clone(), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_uninstall_android_app(&mut self, package: String, cx: &mut Context<Self>) {
        let name = self
            .android_app(&package)
            .map_or_else(|| package.clone(), |app| app.name.clone());
        self.show(
            Dialog::Confirm {
                title: fill("Uninstall {name}?", &[("name", &name)]).into(),
                consequence: "The app and everything it keeps go.".into(),
                action: "Uninstall",
                confirm: Rc::new(move |this, window, cx| {
                    let back = Self::parent(&this.screen);
                    this.open_at(back, true, window, cx);
                    this.android_action(package.clone(), Action::Uninstall, "Uninstalling…", cx)
                }),
            },
            cx,
        );
    }

    fn ask_clear_android_app(&mut self, package: String, cx: &mut Context<Self>) {
        let name = self
            .android_app(&package)
            .map_or_else(|| package.clone(), |app| app.name.clone());
        self.show(
            Dialog::Confirm {
                title: fill("Clear the storage of {name}?", &[("name", &name)]).into(),
                consequence: "Its files, accounts and settings go, as if just installed.".into(),
                action: "Clear",
                confirm: Rc::new(move |this, _, cx| {
                    this.android_action(package.clone(), Action::ClearData, "Clearing…", cx)
                }),
            },
            cx,
        );
    }

    fn ask_clear_google_play(&mut self, cx: &mut Context<Self>) {
        self.show(
            Dialog::Confirm {
                title: "Clear Google Play and restart?".into(),
                consequence: "Clears only Google Play Store and Google Play services data, then restarts Android. Your other Android apps and their data stay.".into(),
                action: "Clear",
                confirm: Rc::new(|this, _, cx| this.clear_google_play_and_restart(cx)),
            },
            cx,
        );
    }

    fn clear_google_play_and_restart(&mut self, cx: &mut Context<Self>) {
        self.android.clearing_google_play = true;
        self.android.google_copied = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let cleared = cx
                .background_spawn(async { droidloom::clear_google_play_data() })
                .await;
            let outcome = match cleared {
                Ok(()) => {
                    let _ = this.update(cx, |view, cx| {
                        view.android.clearing_google_play = false;
                        view.android.restarting = true;
                        cx.notify();
                    });
                    droidloom::restart().await.map_err(|why| (true, why))
                }
                Err(why) => Err((false, why)),
            };
            let _ = this.update(cx, |view, cx| {
                view.android.clearing_google_play = false;
                if let Err((restarting, why)) = outcome {
                    if restarting {
                        view.android.restarting = false;
                        view.note(
                            fill("Could not restart Android: {why}", &[("why", &why)]),
                            cx,
                        );
                    } else {
                        view.note(fill("Android said: {why}", &[("why", &why)]), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_restart_android(&mut self, cx: &mut Context<Self>) {
        self.show(
            Dialog::Confirm {
                title: "Restart Android?".into(),
                consequence: "Android apps close, and open again on a tap.".into(),
                action: "Restart",
                confirm: Rc::new(|this, _, cx| this.restart_android(cx)),
            },
            cx,
        );
    }

    fn restart_android(&mut self, cx: &mut Context<Self>) {
        self.android.restarting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let restarted = droidloom::restart().await;
            let _ = this.update(cx, |view, cx| {
                if let Err(why) = restarted {
                    view.android.restarting = false;
                    view.note(
                        tr("Could not restart Android: {why}").replace("{why}", &why),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
}
