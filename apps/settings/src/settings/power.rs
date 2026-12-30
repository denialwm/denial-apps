//! The Battery page: the level and what the battery is doing, then how worn
//! it is. UPower supplies the battery readings and charge-limit controls.
//! Bypass charging is Denial's: Settings keeps its switches, its apps and
//! its floor in Denial's document (`charging.*`), and Denial holds the
//! charge through the battery's driver.

use denial_look::words::{fill, tr};
use std::time::Duration;

use std::rc::Rc;

use denial_look_gpui::{Icon, island};
use gpui::{Context, Div, ObjectFit, SharedString, Stateful, img, prelude::*, px};
use serde_json::{Value, json};

use super::parts::{CARD_INSET, ROW_GAP, ROW_PAD, TILE};
use super::{Dialog, Layer, Screen, Settings};
use crate::apps::App;
use crate::battery::{self, Battery, Charge};
use crate::denial;

/// How often the open Battery page reads the battery and its charger.
const READ_AGAIN: Duration = Duration::from_secs(2);

/// Bypass charging now, until the charger is pulled, in Denial's document.
const BYPASS: &str = "charging.bypass";
/// Bypass charging while one of the apps is on screen.
const BYPASS_FOR_APPS: &str = "charging.bypassForApps";
/// The apps it waits for, by the app id their windows carry.
const BYPASS_APPS: &str = "charging.bypassApps";
/// Also while another session has the screen, as a game on its own display.
const BYPASS_OTHER_SESSIONS: &str = "charging.bypassOtherSessions";
/// Below it, in percent, a held battery charges; Denial's default is 20.
const BYPASS_FLOOR: &str = "charging.bypassFloor";
/// Points it charges above the floor before it holds again; 10 by default.
const BYPASS_MARGIN: &str = "charging.bypassMargin";
const FLOORS: [u64; 7] = [10, 15, 20, 25, 30, 40, 50];
const MARGINS: [u64; 5] = [5, 10, 15, 20, 30];

impl Settings {
    /// The Battery page's islands, top to bottom: the level, then the
    /// battery's details.
    pub(super) fn battery_page(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let power = &self.power;
        if !power.read {
            return Vec::new();
        }
        let Some(state) = &power.state else {
            return vec![self.missing(
                Icon::Battery,
                "Battery is not available",
                "UPower, which reads the battery, does not run on this phone",
            )];
        };
        let Some(battery) = &state.battery else {
            let mut parts = self.charging_link(true, layer, cx);
            parts.extend(self.battery_stats_islands(layer, cx));
            if !parts.is_empty() {
                return parts;
            }
            return vec![self.missing(
                Icon::Battery,
                "No battery",
                "This device runs on its charger",
            )];
        };
        let level = self.row(
            "level",
            Some(Icon::Battery),
            percent(battery.level),
            Some(doing(battery, state.plugged).into()),
            (true, true),
        );
        let mut parts = vec![island(&self.look).child(level)];

        let mut details: Vec<(&str, String)> = Vec::new();
        if let Some(health) = battery.health {
            details.push(("Health", percent(health)));
        }
        if let Some(cycles) = battery.cycles {
            details.push(("Charge cycles", cycles.to_string()));
        }
        if let Some(celsius) = battery.temperature {
            details.push(("Temperature", format!("{celsius:.1} °C")));
        }
        let now = &power.readings;
        if let Some(volts) = now.volts {
            details.push(("Voltage", format!("{volts:.2} V")));
        }
        let flow = now.amps.and_then(|amps| flow(amps, battery.charge));
        if let (Some(flow), Some(amps)) = (flow, now.amps) {
            let title = match flow {
                Flow::In => "Current into the battery",
                Flow::Out => "Current out of the battery",
            };
            details.push((title, format!("{:.0} mA", amps.abs() * 1000.0)));
        }
        let watts = now.watts.unwrap_or(battery.power);
        if watts > 0.0 {
            let title = match battery.charge {
                Charge::Charging if flow != Some(Flow::Out) => "Charging at",
                _ => "Using",
            };
            details.push((title, format!("{watts:.2} W")));
        }
        if let Some(charger) = &now.charger {
            details.push(("Charger", agreed(charger)));
        }
        if !details.is_empty() {
            parts.push(self.chip_row("Battery"));
            parts.push(
                self.rows_island(details.into_iter(), 0., |(title, value), ends| {
                    self.row(title, None, title, None, ends)
                        .child(self.value(value))
                }),
            );
        }
        parts.extend(self.charging_link(true, layer, cx));
        parts.extend(self.battery_stats_islands(layer, cx));
        parts
    }

    /// Reads the battery and its charger from the kernel every two seconds
    /// while the Battery page is open; stops when leaving.
    pub(super) fn follow_battery(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("battery") {
            self.power.reading = None;
            return;
        }
        if self.power.reading.is_some() {
            return;
        }
        self.power.reading = Some(cx.spawn(async move |this, cx| {
            loop {
                let supply = this.update(cx, |view, _| {
                    let state = view.power.state.as_ref()?;
                    state.battery.as_ref()?.supply.clone()
                });
                let Ok(supply) = supply else {
                    return;
                };
                let readings = cx
                    .background_spawn(async move { battery::readings(supply.as_deref()) })
                    .await;
                let taken = this.update(cx, |view, cx| {
                    if view.power.readings != readings {
                        view.power.readings = readings;
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(READ_AGAIN).await;
            }
        }));
    }

    /// The row that opens Battery and charging, saying how things stand:
    /// on Power with the level, on Battery, which shows the level itself,
    /// only where the battery can be limited or held.
    pub(super) fn charging_link(
        &self,
        from_battery: bool,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let Some(state) = &self.power.state else {
            return Vec::new();
        };
        let controls = !state.charge_limits.is_empty() || state.can_hold;
        if !controls && (from_battery || state.battery.is_none()) {
            return Vec::new();
        }
        let mut said: Vec<String> = Vec::new();
        if !from_battery && let Some(battery) = &state.battery {
            said.push(percent(battery.level));
        }
        if let Some(end) = state
            .charge_limits
            .iter()
            .find(|limit| limit.enabled)
            .and_then(|limit| limit.end)
        {
            said.push(fill("Stops at {end}%", &[("end", &end.to_string())]));
        }
        if state.can_hold {
            if self.flag(BYPASS) {
                said.push(tr("Bypass on").to_owned());
            } else if self.flag(BYPASS_FOR_APPS) {
                said.push(tr("Bypass for apps").to_owned());
            }
        }
        let title = if from_battery {
            "Charging options"
        } else {
            "Battery and charging"
        };
        let row = self
            .row(
                "charging",
                Some(Icon::Battery),
                tr(title),
                (!said.is_empty()).then(|| said.join(" · ").into()),
                (true, true),
            )
            .child(self.chevron());
        let row = self.live(row, layer.live(), cx, move |this, window, cx| {
            this.open(Screen::Charging { from_battery }, window, cx)
        });
        vec![island(&self.look).child(row)]
    }

    /// Battery and charging: the level when opened from Power, then a card
    /// for each thing the battery can do: stop at a limit, run from the
    /// charger, and how far a held battery may drain.
    pub(super) fn charging_screen(
        &self,
        from_battery: bool,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let Some(state) = self.power.state.as_ref().filter(|_| self.power.read) else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        if !from_battery && let Some(battery) = &state.battery {
            parts.push(island(&self.look).child(self.row(
                "level",
                Some(Icon::Battery),
                percent(battery.level),
                Some(doing(battery, state.plugged).into()),
                (true, true),
            )));
        }
        if !state.charge_limits.is_empty() {
            parts.push(self.charge_limit_card(state, layer, cx));
        }
        if state.can_hold {
            parts.push(self.bypass_card(layer, cx));
            if self.flag(BYPASS) || self.flag(BYPASS_FOR_APPS) {
                parts.push(self.floor_card(layer, cx));
            }
        }
        if parts.is_empty() {
            parts.push(self.missing(
                Icon::Battery,
                "Nothing to set",
                "This battery offers no charge limit and no bypass",
            ));
        }
        parts
    }

    /// The charge limits UPower offers, under their heading.
    fn charge_limit_card(
        &self,
        state: &battery::State,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = state.charge_limits.len();
        let mut card = self.labelled("Charge limit");
        for (ix, limit) in state.charge_limits.iter().enumerate() {
            let detail = match (limit.start, limit.end, limit.firmware_optimized) {
                (Some(start), Some(end), _) => fill(
                    "Resume charging below {start}% and stop at {end}%.",
                    &[("start", &start.to_string()), ("end", &end.to_string())],
                ),
                (_, Some(end), _) => fill("Stop charging at {end}%.", &[("end", &end.to_string())]),
                (Some(start), _, _) => fill(
                    "Resume charging below {start}%.",
                    &[("start", &start.to_string())],
                ),
                (_, _, true) => tr("Firmware chooses the charging pattern.").to_owned(),
                _ => tr("Limit the full charge level to reduce battery wear.").to_owned(),
            };
            let title = if count == 1 || limit.name.is_empty() {
                tr("Limit battery charging").to_owned()
            } else {
                fill("Limit charging for {battery}", &[("battery", &limit.name)])
            };
            let row = self
                .row(
                    SharedString::from(format!("charge-limit:{}", limit.path)),
                    None,
                    title,
                    Some(detail.into()),
                    (false, ix + 1 == count),
                )
                .child(self.toggle(limit.enabled));
            let path = limit.path.clone();
            let enabled = !limit.enabled;
            if ix > 0 {
                card = card.child(self.separator(ROW_PAD));
            }
            card = card.child(self.live(
                row,
                layer.live() && !self.power.changing_limits.contains(&path),
                cx,
                move |this, _, cx| this.set_charge_limit(path.clone(), enabled, cx),
            ));
        }
        card
    }

    /// Bypass charging: what it is, then its two switches, now and for
    /// apps; under the second, set into the card, what it waits for.
    fn bypass_card(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let now = self.flag(BYPASS);
        let for_apps = self.flag(BYPASS_FOR_APPS);
        let live = layer.live() && self.denial.document.is_some();

        let now_row = self
            .row(
                "bypass",
                None,
                tr("Now"),
                Some(tr("Until you unplug the charger.").into()),
                (false, false),
            )
            .child(self.toggle(now));
        let now_row = self.live(now_row, live, cx, move |this, _, cx| {
            this.change(
                "Bypass charging",
                move |document| denial::put(document, BYPASS, json!(!now)),
                cx,
            )
        });
        let apps_row = self
            .row(
                "bypass-for-apps",
                None,
                tr("For apps"),
                Some(tr("While one of them is on screen, also after you unplug.").into()),
                (false, !for_apps),
            )
            .child(self.toggle(for_apps));
        let apps_row = self.live(apps_row, live, cx, move |this, _, cx| {
            this.change(
                "Bypass charging",
                move |document| denial::put(document, BYPASS_FOR_APPS, json!(!for_apps)),
                cx,
            )
        });

        let card = self
            .labelled("Bypass charging")
            .child(
                self.explanation("The charger runs the phone, and the battery keeps its charge."),
            )
            .child(now_row)
            .child(self.separator(ROW_PAD))
            .child(apps_row);
        if for_apps {
            card.child(self.bypass_apps_panel(live, cx))
        } else {
            card
        }
    }

    /// What bypass for apps waits for, in a panel set into its card:
    /// another session, the apps, and a row to add one.
    fn bypass_apps_panel(&self, live: bool, cx: &mut Context<Self>) -> Div {
        self.nested.set(true);
        let sessions = self.flag(BYPASS_OTHER_SESSIONS);
        let session = self
            .row(
                "bypass-other-sessions",
                Some(Icon::Gamepad),
                tr("Another session"),
                Some(tr("A game started on a display of its own").into()),
                (true, false),
            )
            .child(self.toggle(sessions));
        let session = self.live(session, live, cx, move |this, _, cx| {
            this.change(
                "Bypass charging",
                move |document| denial::put(document, BYPASS_OTHER_SESSIONS, json!(!sessions)),
                cx,
            )
        });
        let add = self
            .row(
                "bypass-add",
                Some(Icon::Plus),
                tr("Add an app"),
                None,
                (false, true),
            )
            .child(self.chevron());
        let add = self.live(add, live, cx, |this, _, cx| this.pick_bypass_app(cx));

        let indent = ROW_PAD + TILE + ROW_GAP;
        let mut panel = self
            .panel()
            .mx(px(CARD_INSET))
            .mb(px(CARD_INSET))
            .child(session);
        for id in self.bypass_apps() {
            let found = self
                .installed
                .apps
                .iter()
                .find(|app| app_id(app).eq_ignore_ascii_case(&id));
            panel = panel
                .child(self.separator(indent))
                .child(self.bypass_app_row(id, found, live, cx));
        }
        let panel = panel.child(self.separator(indent)).child(add);
        self.nested.set(false);
        panel
    }

    /// How far a held battery may drain, and how far it then charges.
    fn floor_card(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let live = layer.live() && self.denial.document.is_some();
        let floor = self.number(BYPASS_FLOOR, 20);
        let margin = self.number(BYPASS_MARGIN, 10);
        let floor_row = self
            .row(
                "bypass-floor",
                None,
                tr("Charge again below"),
                None,
                (false, false),
            )
            .child(self.value(format!("{floor}%")))
            .child(self.chevron());
        let floor_row = self.live(floor_row, live, cx, move |this, _, cx| {
            this.pick_number("Charge again below", BYPASS_FLOOR, &FLOORS, floor, cx)
        });
        let margin_row = self
            .row(
                "bypass-margin",
                None,
                tr("Charge up by"),
                None,
                (false, true),
            )
            .child(self.value(format!("{margin}%")))
            .child(self.chevron());
        let margin_row = self.live(margin_row, live, cx, move |this, _, cx| {
            this.pick_number("Charge up by", BYPASS_MARGIN, &MARGINS, margin, cx)
        });
        self.labelled("While bypassed")
            .child(self.explanation(
                "A game can draw more than the charger gives. Then the battery charges a little and holds again.",
            ))
            .child(floor_row)
            .child(self.separator(ROW_PAD))
            .child(margin_row)
    }

    /// A line under a card's heading that says what the card is for.
    fn explanation(&self, text: &'static str) -> Div {
        gpui::div()
            .px(px(ROW_PAD))
            .pb(px(4.))
            .text_size(px(13.))
            .text_color(denial_look_gpui::solid(self.look.palette.secondary))
            .child(denial_look_gpui::say(text))
    }

    /// Picks one of `options`, in percent, for `key`.
    fn pick_number(
        &mut self,
        title: &'static str,
        key: &'static str,
        options: &'static [u64],
        current: u64,
        cx: &mut Context<Self>,
    ) {
        self.show(
            Dialog::Pick {
                title: title.into(),
                options: options.iter().map(|n| format!("{n}%").into()).collect(),
                picked: options
                    .iter()
                    .position(|&n| n == current)
                    .unwrap_or(options.len()),
                pick: Rc::new(move |this, index, _, cx| {
                    if let Some(&n) = options.get(index) {
                        this.change(
                            "Bypass charging",
                            move |document| denial::put(document, key, json!(n)),
                            cx,
                        );
                    }
                }),
            },
            cx,
        );
    }

    /// One app bypass charging waits for, with a button that takes it off.
    fn bypass_app_row(
        &self,
        id: String,
        found: Option<&App>,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let picture = match found.and_then(|app| app.icon.clone()) {
            Some(path) => img(path)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => self.tile(Icon::Apps, TILE).into_any_element(),
        };
        let name: SharedString = found
            .map_or_else(|| id.clone(), |app| app.name.clone())
            .into();
        let removed = id.clone();
        gpui::div()
            .id(SharedString::from(format!("bypass-app:{id}")))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD))
            .py(px(10.))
            .child(gpui::div().flex_none().size(px(TILE)).child(picture))
            .child(gpui::div().flex_1().min_w_0().truncate().child(name))
            .child(self.compact_icon(
                format!("bypass-remove:{id}"),
                Icon::Close,
                live,
                cx,
                move |this, _, cx| this.remove_bypass_app(&removed, cx),
            ))
    }

    /// A switch of bypass charging, as kept; off when missing.
    fn flag(&self, key: &str) -> bool {
        self.kept(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// A number of bypass charging, as kept, or Denial's default.
    fn number(&self, key: &str, default: u64) -> u64 {
        self.kept(key).and_then(Value::as_u64).unwrap_or(default)
    }

    /// The apps bypass charging waits for, as kept.
    fn bypass_apps(&self) -> Vec<String> {
        self.kept(BYPASS_APPS)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// Offers the installed apps not yet in the list.
    fn pick_bypass_app(&mut self, cx: &mut Context<Self>) {
        let kept = self.bypass_apps();
        let mut offered: Vec<(SharedString, Option<std::path::PathBuf>, String)> = self
            .installed
            .apps
            .iter()
            .map(|app| (app.name.clone().into(), app.icon.clone(), app_id(app)))
            .filter(|(_, _, id)| !kept.iter().any(|kept| kept.eq_ignore_ascii_case(id)))
            .collect();
        if offered.is_empty() {
            return self.note("No other apps to add", cx);
        }
        offered.sort_by_cached_key(|(name, _, _)| name.to_lowercase());
        self.show(
            Dialog::PickApp {
                title: "Add an app".into(),
                apps: offered
                    .iter()
                    .map(|(name, icon, _)| (name.clone(), icon.clone()))
                    .collect(),
                pick: Rc::new(move |this, index, _, cx| {
                    if let Some((_, _, id)) = offered.get(index) {
                        let id = id.clone();
                        this.edit_bypass_apps(cx, move |apps| {
                            if !apps.iter().any(|app| app.eq_ignore_ascii_case(&id)) {
                                apps.push(id.clone());
                            }
                        });
                    }
                }),
            },
            cx,
        );
    }

    fn remove_bypass_app(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.edit_bypass_apps(cx, move |apps| {
            apps.retain(|app| !app.eq_ignore_ascii_case(&id))
        });
    }

    /// Changes the list on Denial's latest document, so a change made
    /// elsewhere meanwhile is kept.
    fn edit_bypass_apps(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl Fn(&mut Vec<String>) + 'static,
    ) {
        self.change(
            "Bypass charging",
            move |document| {
                let mut apps: Vec<String> = denial::at(document, BYPASS_APPS)
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                edit(&mut apps);
                denial::put(document, BYPASS_APPS, json!(apps));
            },
            cx,
        );
    }

    fn set_charge_limit(
        &mut self,
        path: zbus::zvariant::OwnedObjectPath,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.power.changing_limits.insert(path.clone()) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = battery::set_charge_limit(&path, enabled).await;
            let _ = this.update(cx, |view, cx| {
                view.power.changing_limits.remove(&path);
                match result {
                    Ok(()) => {
                        if let Some(limit) = view.power.state.as_mut().and_then(|state| {
                            state
                                .charge_limits
                                .iter_mut()
                                .find(|limit| limit.path == path)
                        }) {
                            limit.enabled = enabled;
                        }
                        cx.notify();
                    }
                    Err(error) => {
                        eprintln!("settings: setting charge limit: {error}");
                        view.note("Could not change the battery charge limit", cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Battery's line under its title on the home screen.
    pub(super) fn battery_summary(&self) -> Option<SharedString> {
        let power = &self.power;
        if !power.read {
            return None;
        }
        let Some(state) = &power.state else {
            return Some("Not available".into());
        };
        let Some(battery) = &state.battery else {
            return Some("No battery".into());
        };
        Some(
            format!(
                "{} · {}",
                percent(battery.level),
                doing(battery, state.plugged)
            )
            .into(),
        )
    }
}

/// The app id an app's windows carry: its window class when the desktop
/// entry names one (an Android app's package), else the entry's id.
pub(super) fn app_id(app: &App) -> String {
    app.startup_wm_class.clone().unwrap_or_else(|| {
        app.id
            .strip_suffix(".desktop")
            .unwrap_or(&app.id)
            .to_owned()
    })
}

fn percent(level: f64) -> String {
    format!("{}%", level.round())
}

/// What the battery is doing, and for how long, as one line.
fn doing(battery: &Battery, plugged: bool) -> String {
    match (battery.charge, battery.until) {
        (Charge::Charging, Some(until)) => {
            fill("Charging · full in {time}", &[("time", &lasting(until))])
        }
        (Charge::Charging, None) => tr("Charging").to_owned(),
        (Charge::Full, _) if plugged => tr("Fully charged").to_owned(),
        (Charge::Held, _) => tr("Plugged in, not charging").to_owned(),
        (_, Some(until)) => fill("About {time} left", &[("time", &lasting(until))]),
        (_, None) if plugged => tr("Plugged in").to_owned(),
        (_, None) => tr("On battery").to_owned(),
    }
}

/// Which way a battery's current goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Flow {
    In,
    Out,
}

/// Which way `amps` go. The kernel's are negative as they leave the battery,
/// but some drivers never say so: a battery that drains is enough. None at
/// all in one that charges or drains is a driver that does not know them.
fn flow(amps: f64, charge: Charge) -> Option<Flow> {
    match charge {
        Charge::Charging | Charge::Draining if amps == 0.0 => None,
        Charge::Draining => Some(Flow::Out),
        _ if amps < 0.0 => Some(Flow::Out),
        _ => Some(Flow::In),
    }
}

/// What a charger agreed to, as one is labelled: "USB PD, 9 V, 2.22 A".
fn agreed(charger: &battery::Charger) -> String {
    // To two places, and no zeros at the end.
    let short = |value: f64| (value * 100.0).round() / 100.0;
    [
        charger.kind.map(|kind| tr(kind).to_owned()),
        charger.volts.map(|volts| format!("{} V", short(volts))),
        charger.amps.map(|amps| format!("{} A", short(amps))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// `time` as people say it: "40 min", "2 h 15 min", "23 h", "3 days".
fn lasting(time: Duration) -> String {
    let minutes = (time.as_secs() + 30) / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    match hours {
        0 => fill("{minutes} min", &[("minutes", &minutes.to_string())]),
        1..10 if minutes > 0 => fill(
            "{hours} h {minutes} min",
            &[
                ("hours", &hours.to_string()),
                ("minutes", &minutes.to_string()),
            ],
        ),
        1..48 => fill("{hours} h", &[("hours", &hours.to_string())]),
        _ => fill("{days} days", &[("days", &((hours + 12) / 24).to_string())]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long() {
        let minutes = |minutes: u64| lasting(Duration::from_secs(minutes * 60));
        assert_eq!(minutes(40), "40 min");
        assert_eq!(minutes(135), "2 h 15 min");
        assert_eq!(minutes(120), "2 h");
        assert_eq!(minutes(23 * 60 + 31), "23 h");
        assert_eq!(minutes(72 * 60), "3 days");
    }

    #[test]
    fn says_which_way_the_current_goes() {
        use Charge::{Charging, Draining, Full, Held};
        assert_eq!(flow(1.34, Charging), Some(Flow::In));
        // A charger too weak for what the device draws.
        assert_eq!(flow(-0.3, Charging), Some(Flow::Out));
        // With the kernel's sign and without.
        assert_eq!(flow(-0.8, Draining), Some(Flow::Out));
        assert_eq!(flow(0.8, Draining), Some(Flow::Out));
        // A battery left as it is has none; one in use must have some.
        assert_eq!(flow(0.0, Held), Some(Flow::In));
        assert_eq!(flow(0.0, Full), Some(Flow::In));
        assert_eq!(flow(0.0, Charging), None);
        assert_eq!(flow(0.0, Draining), None);
    }

    #[test]
    fn a_charger_reads_as_it_is_labelled() {
        let charger = |kind, volts, amps| agreed(&battery::Charger { kind, volts, amps });
        assert_eq!(
            charger(Some("USB PD"), Some(9.0), Some(2.22)),
            "USB PD, 9 V, 2.22 A"
        );
        assert_eq!(
            charger(Some("USB port"), Some(4.987), None),
            "USB port, 4.99 V"
        );
        assert_eq!(charger(None, None, Some(0.5)), "0.5 A");
    }
}
