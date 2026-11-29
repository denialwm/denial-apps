//! The Battery page: the level and what the battery is doing, then how worn
//! it is. UPower supplies the battery readings and charge-limit controls.
//! Bypass charging is Denial's: Settings keeps the switch and its apps in
//! Denial's document (`charging.bypass`, `charging.bypassApps`), and Denial
//! holds the charge through the battery's driver.

use denial_look::words::{fill, tr};
use std::time::Duration;

use std::rc::Rc;

use denial_look_gpui::{Icon, island};
use gpui::{Context, Div, ObjectFit, SharedString, Stateful, img, prelude::*, px};
use serde_json::{Value, json};

use super::parts::{ROW_GAP, ROW_PAD};
use super::system::APP_ICON;
use super::{Dialog, Layer, Settings};
use crate::apps::App;
use crate::battery::{self, Battery, Charge};
use crate::denial;

/// Bypass charging, on or off, in Denial's document.
const BYPASS: &str = "charging.bypass";
/// The apps bypass charging waits for, by the app id their windows carry.
const BYPASS_APPS: &str = "charging.bypassApps";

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
            if !state.charge_limits.is_empty() || state.can_hold {
                return self.charge_limit_parts(layer, cx);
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
        if battery.power > 0.0 {
            let title = match battery.charge {
                Charge::Charging => "Charging at",
                _ => "Using",
            };
            details.push((title, format!("{:.2} W", battery.power)));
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
        parts.extend(self.charge_limit_parts(layer, cx));
        parts
    }

    /// The charge limits UPower offers, then bypass charging where the
    /// battery's driver offers it.
    pub(super) fn charge_limit_parts(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(state) = self
            .power
            .state
            .as_ref()
            .filter(|state| !state.charge_limits.is_empty() || state.can_hold)
        else {
            return Vec::new();
        };
        let mut parts = vec![self.chip_row("Charging limits")];
        if !state.charge_limits.is_empty() {
            parts.push(self.charge_limit_group(state, layer, cx));
        }
        if state.can_hold {
            parts.push(self.bypass_group(layer, cx));
        }
        parts
    }

    fn charge_limit_group(
        &self,
        state: &battery::State,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Div {
        self.rows_island(state.charge_limits.iter(), 0., |limit, ends| {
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
            let title = if state.charge_limits.len() == 1 || limit.name.is_empty() {
                tr("Limit battery charging").to_owned()
            } else {
                fill("Limit charging for {battery}", &[("battery", &limit.name)])
            };
            let row = self
                .row(
                    SharedString::from(format!("charge-limit:{}", limit.path)),
                    Some(Icon::Battery),
                    title,
                    Some(detail.into()),
                    ends,
                )
                .child(self.toggle(limit.enabled));
            let path = limit.path.clone();
            let enabled = !limit.enabled;
            self.live(
                row,
                layer.live() && !self.power.changing_limits.contains(&path),
                cx,
                move |this, _, cx| this.set_charge_limit(path.clone(), enabled, cx),
            )
        })
    }

    /// Bypass charging: its switch, the apps it waits for, and a row to add
    /// one. Each line says when the bypass ends: with no app, when the
    /// charger is pulled; with apps, never by itself.
    fn bypass_group(&self, layer: Layer, cx: &mut Context<Self>) -> Div {
        let on = self.bypass();
        let apps = self.bypass_apps();
        let live = layer.live() && self.denial.document.is_some();
        let detail = match (on, apps.is_empty()) {
            (false, _) => tr("Run from the charger and leave the battery as it is."),
            (true, true) => tr("On until you unplug the charger."),
            (true, false) => tr("On while one of these apps is on screen."),
        };
        let switch = self
            .row(
                "bypass",
                Some(Icon::Battery),
                tr("Bypass charging"),
                Some(detail.into()),
                (true, false),
            )
            .child(self.toggle(on));
        let switch = self.live(switch, live, cx, move |this, _, cx| {
            this.change(
                "Bypass charging",
                move |document| denial::put(document, BYPASS, json!(!on)),
                cx,
            )
        });

        let add = self
            .row(
                "bypass-add",
                Some(Icon::Plus),
                tr("Add an app"),
                Some(tr("Then the bypass stays on when you unplug.").into()),
                (false, true),
            )
            .child(self.chevron());
        let add = self.live(add, live, cx, |this, _, cx| this.pick_bypass_app(cx));

        let indent = ROW_PAD + APP_ICON + ROW_GAP;
        let mut group = island(&self.look).child(switch);
        for id in apps {
            let found = self
                .installed
                .apps
                .iter()
                .find(|app| app_id(app).eq_ignore_ascii_case(&id));
            group = group
                .child(self.separator(indent))
                .child(self.bypass_app_row(id, found, live, cx));
        }
        group.child(self.separator(0.)).child(add)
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
            None => self.tile(Icon::Apps, APP_ICON).into_any_element(),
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
            .child(gpui::div().flex_none().size(px(APP_ICON)).child(picture))
            .child(gpui::div().flex_1().min_w_0().truncate().child(name))
            .child(self.compact_icon(
                format!("bypass-remove:{id}"),
                Icon::Close,
                live,
                cx,
                move |this, _, cx| this.remove_bypass_app(&removed, cx),
            ))
    }

    /// Whether bypass charging is on.
    fn bypass(&self) -> bool {
        self.kept(BYPASS).and_then(Value::as_bool).unwrap_or(false)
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
fn app_id(app: &App) -> String {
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
}
