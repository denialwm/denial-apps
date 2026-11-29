//! The charging bypass: a row on the Power page opens its own screen, with
//! what it is doing and why, the master switch, "Bypass now", the levels as
//! sliders, and the apps that hold it. It is the charge limit of a phone
//! whose kernel can hold the charge, and takes the place of UPower's charge
//! limit there: where the kernel can hold, UPower's row is not shown.
//!
//! The service decides everything. This page tells it what the person
//! chose, shows what it reports, and disables the rest of the section
//! while the master switch is off, as the service refuses those changes.

use std::future::Future;
use std::rc::Rc;

use denial_look::words::{fill, tr};
use denial_look_gpui::{Icon, island};
use gpui::{AnyElement, Context, Div, SharedString, Stateful, prelude::*, px};

use super::page::{FAINT, OnSlide};
use super::parts::{Fill, ROW_GAP, ROW_PAD};
use super::system::APP_ICON;
use super::{Dialog, Layer, Screen, Settings};
use crate::apps;
use crate::bypass::{self, Chosen, Manual, Phase, State};

/// The margin the service accepts, in points.
const MARGINS: (u8, u8) = (1, 20);

/// The sliders of the section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Floor,
    Limit,
    Margin,
}

/// The charging bypass as Settings knows it.
#[derive(Default)]
pub(super) struct Bypass {
    /// None while the service is not on the bus.
    pub(super) state: Option<State>,
    /// Whether the service has been read, or found missing, once.
    pub(super) read: bool,
    /// Whether the kernel can hold the charge, read once at start.
    pub(super) capable: bool,
    /// What a slider under the finger shows, before the service is told.
    sliding: Option<(Level, u8)>,
    /// A change is on its way to the service.
    busy: bool,
}

impl Bypass {
    /// `capable`: whether the kernel can hold the charge.
    pub(super) fn new(capable: bool) -> Self {
        Self {
            capable,
            ..Self::default()
        }
    }
}

/// What the charge limit's place on the pages shows.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Control {
    /// The charging bypass.
    Bypass,
    /// The kernel can hold the charge and the service is not known yet:
    /// nothing, rather than UPower's row for a moment.
    Waiting,
    /// The kernel can hold the charge, and the service is not running.
    NotRunning,
    /// A phone that cannot hold the charge: UPower's charge limit.
    Upower,
}

/// UPower's charge limit is offered only where the phone cannot hold the
/// charge. Where it can, the bypass takes the place, and UPower's row stays
/// out when the service is slow, missing or stopped.
pub(super) fn control(capable: bool, read: bool, running: bool) -> Control {
    match (capable, running, read) {
        (false, false, _) => Control::Upower,
        (_, true, _) => Control::Bypass,
        (true, false, false) => Control::Waiting,
        (true, false, true) => Control::NotRunning,
    }
}

/// The rows of the section, top to bottom.
enum Row {
    Status,
    Master,
    Now,
    Reset,
    LimitSwitch,
    Slider(Level),
    App(Chosen),
    AddApp,
}

impl Settings {
    /// The charge limit's place on the pages: the bypass where the kernel
    /// can hold the charge, UPower's row where it cannot.
    pub(super) fn control(&self) -> Control {
        control(
            self.bypass.capable,
            self.bypass.read,
            self.bypass.state.is_some(),
        )
    }

    /// The Power page's "Charging" section: the row that opens the bypass,
    /// or nothing where the kernel cannot hold the charge.
    pub(super) fn bypass_entry(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        if !matches!(self.control(), Control::Bypass | Control::NotRunning) {
            return Vec::new();
        }
        let row = self
            .row(
                "bypass-entry",
                None,
                tr("Charging bypass"),
                Some(
                    tr("Runs the phone from the charger and keeps the battery out of it, so it stays cool and unworn while gaming.")
                        .into(),
                ),
                (true, true),
            )
            .child(self.chevron());
        let row = self.live(row, layer.live(), cx, |this, window, cx| {
            this.open(Screen::Bypass, window, cx)
        });
        vec![self.chip_row(tr("Charging")), island(&self.look).child(row)]
    }

    /// The charging bypass's own screen.
    pub(super) fn bypass_screen(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        match self.control() {
            Control::Bypass => self.bypass_parts(layer, cx),
            Control::NotRunning => vec![self.bypass_missing()],
            Control::Waiting | Control::Upower => Vec::new(),
        }
    }

    /// A row that starts with an app's icon, `picture`.
    fn app_line(
        &self,
        id: impl Into<gpui::ElementId>,
        picture: AnyElement,
        title: impl Into<SharedString>,
        detail: Option<SharedString>,
        (first, last): (bool, bool),
    ) -> Stateful<Div> {
        let radius = self.row_radius();
        gpui::div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD))
            .py(px(10.))
            .when(first, |row| row.rounded_t(radius))
            .when(last, |row| row.rounded_b(radius))
            .child(picture)
            .child(self.text_column(title, detail))
    }

    /// The icon of a desktop entry that has `windows` among its ids, or of
    /// the one with this `name` when none does. An app added by hand has no
    /// entry, and no icon.
    fn icon_of_entry(&self, windows: &[String], name: &str) -> Option<std::path::PathBuf> {
        let installed = &self.installed.apps;
        let by_id = |app: &&apps::App| {
            let id = app.id.strip_suffix(".desktop").unwrap_or(&app.id);
            windows.iter().any(|window| {
                window.eq_ignore_ascii_case(id)
                    || app
                        .startup_wm_class
                        .as_deref()
                        .is_some_and(|class| window.eq_ignore_ascii_case(class))
            })
        };
        installed
            .iter()
            .find(by_id)
            .or_else(|| installed.iter().find(|app| app.name == name))
            .and_then(|app| app.icon.clone())
    }

    fn icon_of(&self, app: &Chosen) -> Option<std::path::PathBuf> {
        self.icon_of_entry(&app.windows, &app.name)
    }

    /// A note in the bypass's place when its service is not running.
    pub(super) fn bypass_missing(&self) -> Div {
        self.missing(
            Icon::Battery,
            tr("Charging bypass is not running"),
            tr("Its service, charge-bypassd, is stopped."),
        )
    }

    /// The section's chips and islands.
    pub(super) fn bypass_parts(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(state) = &self.bypass.state else {
            return Vec::new();
        };
        let live = layer.live() && !self.bypass.busy;

        let status = [Row::Status];
        let mut control = vec![Row::Master, Row::Now];
        // Switching "Bypass now" off returns to automatic; only the pin that
        // never holds, set from elsewhere, needs this button.
        if state.manual == Manual::Off {
            control.push(Row::Reset);
        }
        let levels = [
            Row::LimitSwitch,
            Row::Slider(Level::Limit),
            Row::Slider(Level::Floor),
            Row::Slider(Level::Margin),
        ];
        let mut apps: Vec<Row> = state.apps.iter().cloned().map(Row::App).collect();
        apps.push(Row::AddApp);

        // The apps' rows start with an icon, which their hairlines follow.
        let under_icon = ROW_PAD + APP_ICON + ROW_GAP;
        let mut parts = Vec::new();
        for (chip, rows, indent) in [
            ("Bypass controls", &control[..], 0.),
            ("Bypass status", &status[..], 0.),
            ("Bypass levels", &levels[..], 0.),
            ("Bypass apps", &apps[..], under_icon),
        ] {
            parts.push(self.chip_row(tr(chip)));
            parts.push(self.rows_island(rows.iter(), indent, |row, ends| {
                self.bypass_row(row, ends, live, state, cx)
            }));
        }
        parts
    }

    fn bypass_row(
        &self,
        row: &Row,
        ends: (bool, bool),
        live: bool,
        state: &State,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Everything but the master switch waits for it, as the service
        // refuses it.
        let usable = live && state.master;
        let dim = !state.master;
        match row {
            Row::Status => self
                .row(
                    "bypass-status",
                    Some(Icon::Info),
                    tr("Status"),
                    Some(status(state).into()),
                    ends,
                )
                .child(self.value(headline(state))),
            Row::Master => {
                let on = state.master;
                let row = self
                    .row(
                        "bypass-master",
                        None,
                        tr("Charging bypass"),
                        Some(
                            tr("Runs the phone from the charger and keeps the battery out of it, so it stays cool and unworn while gaming.")
                                .into(),
                        ),
                        ends,
                    )
                    .child(self.toggle(on));
                self.live(row, live, cx, move |this, _, cx| {
                    this.change_bypass(
                        "turning the charging bypass on or off",
                        bypass::set_master(!on),
                        move |state| state.master = !on,
                        cx,
                    )
                })
            }
            Row::Now => {
                // A switch that only a tap flips: it does not follow the
                // apps or the charge limit, which the status line reports.
                let on = state.manual == Manual::On;
                let row = self
                    .row(
                        "bypass-now",
                        None,
                        tr("Bypass now"),
                        Some(
                            tr("Holds the charge until you switch it off or unplug the charger.")
                                .into(),
                        ),
                        ends,
                    )
                    .child(self.toggle(on))
                    .when(dim, |row| row.opacity(FAINT));
                self.live(row, usable && state.plugged, cx, move |this, _, cx| {
                    if on {
                        this.change_bypass(
                            "switching the charging bypass",
                            bypass::reset(),
                            |state| state.manual = Manual::Automatic,
                            cx,
                        )
                    } else {
                        this.change_bypass(
                            "switching the charging bypass",
                            bypass::set_manual(true),
                            |state| state.manual = Manual::On,
                            cx,
                        )
                    }
                })
            }
            Row::Reset => {
                let button = self.button(
                    "bypass-reset",
                    tr("Reset to automatic"),
                    Fill::Control,
                    usable,
                    cx,
                    |this, _, cx| {
                        this.change_bypass(
                            "resetting the charging bypass",
                            bypass::reset(),
                            |state| state.manual = Manual::Automatic,
                            cx,
                        )
                    },
                );
                gpui::div()
                    .id("bypass-reset-row")
                    .px(px(ROW_PAD))
                    .py(px(12.))
                    .child(self.buttons([button]))
            }
            Row::LimitSwitch => {
                let on = state.limit_enabled;
                let row = self
                    .row(
                        "bypass-limit",
                        None,
                        tr("Charge limit"),
                        Some(
                            tr("Stops charging at a level and runs from the charger, whatever is open.")
                                .into(),
                        ),
                        ends,
                    )
                    .child(self.toggle(on))
                    .when(dim, |row| row.opacity(FAINT));
                self.live(row, usable, cx, move |this, _, cx| {
                    this.change_bypass(
                        "turning the charge limit on or off",
                        bypass::set_limit_enabled(!on),
                        move |state| state.limit_enabled = !on,
                        cx,
                    )
                })
            }
            Row::Slider(level) => self.bypass_slider(*level, ends, usable, state, cx),
            Row::App(app) => {
                let open = state.open.contains(&app.name);
                let row = self
                    .app_line(
                        SharedString::from(format!("bypass-app:{}", app.name)),
                        self.app_picture(self.icon_of(app).as_ref()),
                        app.name.clone(),
                        open.then(|| tr("Open now").into()),
                        ends,
                    )
                    .when(dim, |row| row.opacity(FAINT));
                let name = app.name.clone();
                self.live(row, live, cx, move |this, _, cx| {
                    this.stop_watching(name.clone(), cx)
                })
            }
            Row::AddApp => {
                let row = self
                    .app_line(
                        "bypass-add",
                        self.tile(Icon::Plus, APP_ICON).into_any_element(),
                        tr("Add an app"),
                        Some(tr("The bypass holds while it is open.").into()),
                        ends,
                    )
                    .when(dim, |row| row.opacity(FAINT));
                self.live(row, usable, cx, |this, _, cx| this.choose_app(cx))
            }
        }
    }

    fn bypass_slider(
        &self,
        level: Level,
        ends: (bool, bool),
        live: bool,
        state: &State,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (key, title, detail, current, (lowest, highest), unit) = match level {
            Level::Floor => (
                "bypass-floor",
                "Lowest level to bypass at",
                "Below it the battery charges again, even with an app open.",
                state.floor,
                (state.lowest(), 100),
                "{value}%",
            ),
            Level::Limit => (
                "bypass-limit-level",
                "Charge limit level",
                "The level that the charge limit holds the battery at.",
                state.limit,
                (state.lowest(), 100),
                "{value}%",
            ),
            Level::Margin => (
                "bypass-margin",
                "Margin",
                "How far below a level the bypass lasts before the battery charges again.",
                state.margin,
                MARGINS,
                "{value} points",
            ),
        };
        let value = match self.bypass.sliding {
            Some((sliding, value)) if sliding == level => value,
            _ => current,
        };
        let slide: OnSlide = Rc::new(move |this, at, done, cx| {
            let value = value_at(at, lowest, highest);
            this.bypass.sliding = Some((level, value));
            cx.notify();
            if done {
                this.set_level(level, value, cx);
            }
        });
        self.slider_row(
            key,
            None,
            tr(title),
            Some(tr(detail).into()),
            fill(unit, &[("value", &value.to_string())]).into(),
            level_of(value, lowest, highest),
            live,
            ends,
            cx,
            slide,
        )
        .when(!state.master, |row| row.opacity(FAINT))
    }

    /// Tells the service the new value of a slider.
    fn set_level(&mut self, level: Level, value: u8, cx: &mut Context<Self>) {
        match level {
            Level::Floor => self.change_bypass(
                "setting the bypass floor",
                bypass::set_floor(value),
                move |state| state.floor = value,
                cx,
            ),
            Level::Limit => self.change_bypass(
                "setting the charge limit",
                bypass::set_limit(value),
                move |state| state.limit = value,
                cx,
            ),
            Level::Margin => self.change_bypass(
                "setting the bypass margin",
                bypass::set_margin(value),
                move |state| state.margin = value,
                cx,
            ),
        }
    }

    /// Sends a change to the service. `apply` makes it on what is shown at
    /// once, and the service's own report follows it.
    fn change_bypass(
        &mut self,
        what: &'static str,
        call: impl Future<Output = zbus::Result<()>> + 'static,
        apply: impl FnOnce(&mut State) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.bypass.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |view, cx| {
                view.bypass.busy = false;
                view.bypass.sliding = None;
                match result {
                    Ok(()) => {
                        if let Some(state) = view.bypass.state.as_mut() {
                            apply(state);
                        }
                    }
                    Err(error) => {
                        eprintln!("settings: {what}: {error}");
                        view.note("Could not change the charging bypass", cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks before an app stops holding the bypass.
    fn stop_watching(&mut self, name: String, cx: &mut Context<Self>) {
        let app = name.clone();
        self.show(
            Dialog::Confirm {
                title: fill("Remove {app}?", &[("app", &name)]).into(),
                consequence: tr("The bypass will no longer hold while it is open.").into(),
                action: "Remove",
                confirm: Rc::new(move |this, _, cx| {
                    let app = app.clone();
                    let gone = app.clone();
                    this.change_bypass(
                        "removing a bypass app",
                        async move { bypass::remove_app(&app).await },
                        move |state| state.apps.retain(|app| app.name != gone),
                        cx,
                    )
                }),
            },
            cx,
        );
    }

    /// Lists the apps that can be chosen, and chooses the one picked.
    fn choose_app(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let launchers = bypass::launchers().await;
            let _ = this.update(cx, |view, cx| {
                if view.dialog.is_some() {
                    return;
                }
                let chosen = view
                    .bypass
                    .state
                    .as_ref()
                    .map(|state| state.apps.iter().map(|app| app.name.clone()).collect())
                    .unwrap_or_else(Vec::<String>::new);
                let launchers: Vec<(String, String)> = match launchers {
                    Ok(launchers) => launchers
                        .into_iter()
                        .filter(|(_, name)| !chosen.contains(name))
                        .collect(),
                    Err(error) => {
                        eprintln!("settings: listing the apps for the bypass: {error}");
                        view.note("Could not list the apps", cx);
                        return;
                    }
                };
                if launchers.is_empty() {
                    view.note("No more apps to add", cx);
                    return;
                }
                let options = launchers
                    .iter()
                    .map(|(id, name)| {
                        let icon = view.icon_of_entry(std::slice::from_ref(id), name);
                        (name.clone().into(), icon)
                    })
                    .collect();
                view.show(
                    Dialog::PickApp {
                        title: tr("Add an app").into(),
                        options,
                        pick: Rc::new(move |this, index, _, cx| {
                            let Some((id, name)) = launchers.get(index).cloned() else {
                                return;
                            };
                            let added = id.clone();
                            this.change_bypass(
                                "choosing a bypass app",
                                async move { bypass::add_launcher(&id).await },
                                move |state| {
                                    state.apps.push(Chosen {
                                        name,
                                        windows: vec![added],
                                    })
                                },
                                cx,
                            )
                        }),
                    },
                    cx,
                );
            });
        })
        .detach();
    }
}

/// What the bypass is doing, in a word.
fn headline(state: &State) -> SharedString {
    if !state.master {
        return tr("Off").into();
    }
    match (state.manual, state.phase) {
        (Manual::Off, _) => tr("Off").into(),
        (_, Phase::On) => tr("Holding the charge").into(),
        (_, Phase::WaitingFloor(_) | Phase::WaitingLimit(_)) => tr("Waiting").into(),
        (_, Phase::Off) => tr("Not holding").into(),
    }
}

/// What the bypass is doing, in a line.
fn status(state: &State) -> String {
    let level = |level: u8| level.to_string();
    if !state.master {
        return tr("Turn the charging bypass on to use it.").to_owned();
    }
    if !state.plugged {
        return tr("Connect a charger to use it.").to_owned();
    }
    match (state.manual, state.phase) {
        (Manual::Off, _) => tr("Off until you reset it or unplug the charger.").to_owned(),
        (_, Phase::WaitingFloor(waiting)) => fill(
            "Waiting for the battery to reach {level}%.",
            &[("level", &level(waiting))],
        ),
        (_, Phase::WaitingLimit(waiting)) => fill(
            "Waiting for the battery to reach the charge limit, {level}%.",
            &[("level", &level(waiting))],
        ),
        (Manual::On, _) => tr("On until you turn it off or unplug the charger.").to_owned(),
        (Manual::Automatic, Phase::On) if !state.open.is_empty() => fill(
            "On while {apps} is open.",
            &[("apps", &state.open.join(", "))],
        ),
        (Manual::Automatic, Phase::On) => fill(
            "On at the charge limit, {level}%.",
            &[("level", &level(state.limit))],
        ),
        (Manual::Automatic, _) if !state.apps.is_empty() => {
            tr("Off. It turns on while a chosen app is open.").to_owned()
        }
        (Manual::Automatic, _) => tr("Off.").to_owned(),
    }
}

/// A slider's level, 0 to 1, for `value` on the scale `lowest` to `highest`.
fn level_of(value: u8, lowest: u8, highest: u8) -> f32 {
    if highest <= lowest {
        return 0.0;
    }
    f32::from(value.clamp(lowest, highest) - lowest) / f32::from(highest - lowest)
}

/// The value at a slider's `level`, 0 to 1, on the scale `lowest` to
/// `highest`.
fn value_at(level: f32, lowest: u8, highest: u8) -> u8 {
    let span = f32::from(highest.saturating_sub(lowest));
    lowest.saturating_add((level.clamp(0.0, 1.0) * span).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            master: true,
            floor: 25,
            limit_enabled: false,
            limit: 80,
            margin: 5,
            manual: Manual::Automatic,
            phase: Phase::Off,
            plugged: true,
            level: 60,
            open: Vec::new(),
            apps: Vec::new(),
            backstop: 15,
        }
    }

    #[test]
    fn upower_is_offered_only_where_the_kernel_cannot_hold_the_charge() {
        // A phone that cannot: UPower, whatever the service says.
        assert_eq!(control(false, false, false), Control::Upower);
        assert_eq!(control(false, true, false), Control::Upower);
        // A phone that can: never UPower.
        assert_eq!(control(true, false, false), Control::Waiting);
        assert_eq!(control(true, true, false), Control::NotRunning);
        assert_eq!(control(true, true, true), Control::Bypass);
        assert_eq!(control(true, false, true), Control::Bypass);
        // A service on the bus without the capability is still the bypass.
        assert_eq!(control(false, true, true), Control::Bypass);
    }

    #[test]
    fn a_slider_maps_its_ends_and_rounds_between() {
        assert_eq!(value_at(0.0, 20, 100), 20);
        assert_eq!(value_at(1.0, 20, 100), 100);
        assert_eq!(value_at(0.5, 20, 100), 60);
        assert_eq!(value_at(0.51, 20, 100), 61);
        assert_eq!(value_at(-1.0, 20, 100), 20);
        assert_eq!(value_at(2.0, 20, 100), 100);
        assert_eq!(value_at(0.5, 1, 20), 11);
    }

    #[test]
    fn a_value_maps_to_a_level_and_back() {
        for value in 20..=100 {
            assert_eq!(value_at(level_of(value, 20, 100), 20, 100), value);
        }
        for value in 1..=20 {
            assert_eq!(value_at(level_of(value, 1, 20), 1, 20), value);
        }
        assert_eq!(level_of(10, 20, 100), 0.0);
        assert_eq!(level_of(100, 20, 100), 1.0);
    }

    #[test]
    fn a_scale_without_room_stays_at_its_start() {
        assert_eq!(level_of(100, 100, 100), 0.0);
        assert_eq!(value_at(0.7, 100, 100), 100);
        assert_eq!(level_of(50, 100, 90), 0.0);
    }

    #[test]
    fn the_headline_says_whether_the_charge_is_held() {
        let mut state = state();
        assert_eq!(headline(&state), "Not holding");
        state.phase = Phase::WaitingFloor(25);
        assert_eq!(headline(&state), "Waiting");
        state.phase = Phase::On;
        assert_eq!(headline(&state), "Holding the charge");
        state.manual = Manual::Off;
        assert_eq!(headline(&state), "Off");
        state.manual = Manual::Automatic;
        state.master = false;
        assert_eq!(headline(&state), "Off");
        assert_eq!(status(&state), "Turn the charging bypass on to use it.");
    }

    #[test]
    fn the_status_says_what_the_bypass_waits_for_or_why_it_holds() {
        let mut state = state();
        state.plugged = false;
        assert_eq!(status(&state), "Connect a charger to use it.");

        state.plugged = true;
        assert_eq!(status(&state), "Off.");
        state.apps = vec![Chosen {
            name: "Steam".into(),
            windows: Vec::new(),
        }];
        assert_eq!(
            status(&state),
            "Off. It turns on while a chosen app is open."
        );

        state.phase = Phase::WaitingFloor(25);
        assert_eq!(status(&state), "Waiting for the battery to reach 25%.");
        state.phase = Phase::WaitingLimit(80);
        assert_eq!(
            status(&state),
            "Waiting for the battery to reach the charge limit, 80%."
        );

        state.phase = Phase::On;
        state.open = vec!["Steam".into(), "Firefox".into()];
        assert_eq!(status(&state), "On while Steam, Firefox is open.");
        state.open.clear();
        assert_eq!(status(&state), "On at the charge limit, 80%.");

        state.manual = Manual::On;
        assert_eq!(
            status(&state),
            "On until you turn it off or unplug the charger."
        );
        state.manual = Manual::Off;
        assert_eq!(
            status(&state),
            "Off until you reset it or unplug the charger."
        );
    }
}
