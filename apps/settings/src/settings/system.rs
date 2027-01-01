//! The system's pages: Date and time with its time zones and the country
//! the Wi-Fi rules follow, Storage, the apps
//! installed and whether Android apps run, and the language. Each reads
//! what it shows when it opens; the clock again every second while it
//! shows.

use std::rc::Rc;
use std::time::Duration;

use denial_look::words::{fill, tr};
use denial_look_gpui::{Icon, icon, solid};
use gpui::{
    Context, Div, Focusable, ObjectFit, SharedString, Stateful, StyledImage, Window, div, img,
    prelude::*, px,
};
use serde_json::{Value, json};

use super::parts::{ICON, ROW_GAP, ROW_PAD};
use super::{Dialog, Layer, Screen, Settings};
use crate::catalog::{self, Item, Section};
use crate::countries::COUNTRIES;
use crate::{about, apps, clock, country, denial, droidloom, language};

/// An app's icon in the installed apps.
pub(super) const APP_ICON: f32 = 36.0;

impl Settings {
    /// Reads the clock every second while Date and time or the time zones
    /// show: the rows say the time, and the network may change it.
    pub(super) fn follow_clock(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("time") && self.screen != Screen::Zones {
            self.reading_clock = None;
            return;
        }
        if self.reading_clock.is_some() {
            return;
        }
        self.reading_clock = Some(cx.spawn(async move |this, cx| {
            loop {
                let state = clock::read().await;
                let weather = crate::weather::read().await;
                let taken = this.update(cx, |view, cx| {
                    view.clock = state;
                    view.weather = weather;
                    cx.notify();
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    /// Reads UnifiedPush state while Notifications or Registered apps shows.
    pub(super) fn follow_push(&mut self, cx: &mut Context<Self>) {
        if !self.screen.is_page("notifications") && self.screen != Screen::PushApps {
            self.reading_push = None;
            return;
        }
        if self.reading_push.is_some() {
            return;
        }
        self.reading_push = Some(cx.spawn(async move |this, cx| {
            loop {
                let status = crate::push::read().await;
                let taken = this.update(cx, |view, cx| {
                    if view.push != status {
                        view.push = status;
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }

    fn refresh_push(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let status = crate::push::read().await;
            let _ = this.update(cx, |view, cx| {
                if view.push != status {
                    view.push = status;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads how full the storage is at once, and counts the home folder
    /// meanwhile.
    pub(super) fn read_storage(&mut self, cx: &mut Context<Self>) {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
        self.storage.used = about::storage(&home);
        if self.storage.counting.is_some() {
            return;
        }
        self.storage.counting = Some(cx.spawn(async move |this, cx| {
            let home = cx.background_spawn(async { about::home_used() }).await;
            let _ = this.update(cx, |view, cx| {
                view.storage.home = home;
                view.storage.counting = None;
                cx.notify();
            });
        }));
    }

    /// Reads the apps.
    pub(super) fn read_apps(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let apps = cx.background_spawn(async { apps::read() }).await;
            let _ = this.update(cx, |view, cx| {
                view.installed.apps = apps;
                view.follow_slots(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether a toggle Settings works out itself is on.
    pub(super) fn own_on(&self, item: &Item) -> bool {
        match item.key {
            "time.auto" => self.clock.as_ref().is_some_and(|clock| clock.network),
            "android.run" => self.installed.droidloom,
            "notifications.pushEnabled" => self.push.as_ref().is_some_and(|push| push.enabled),
            _ => false,
        }
    }

    pub(super) fn own_flip(&mut self, item: &'static Item, cx: &mut Context<Self>) {
        match item.key {
            "notifications.pushEnabled" => {
                let Some(state) = self.push.as_mut() else {
                    return self.note(tr("No push service installed"), cx);
                };
                let next = !state.enabled;
                state.enabled = next;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = crate::push::set_enabled(next).await;
                    let latest = crate::push::read().await;
                    let _ = this.update(cx, |view, cx| {
                        view.push = latest;
                        if let Err(err) = res {
                            view.note(
                                fill(
                                    tr("Could not update push notifications: {why}"),
                                    &[("why", &err)],
                                ),
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            "time.auto" => {
                let Some(state) = self.clock.as_mut() else {
                    return self.note(tr("The clock does not answer"), cx);
                };
                if !state.network && !state.can_network {
                    return self.note(tr("The phone has no service to set the time"), cx);
                }
                state.network = !state.network;
                let on = state.network;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    if let Err(said) = clock::set_network(on).await {
                        let _ = this.update(cx, |view, cx| {
                            view.note(
                                tr("Could not change the clock: {why}").replace("{why}", &said),
                                cx,
                            )
                        });
                    }
                })
                .detach();
            }
            "android.run" => {
                if !droidloom::installed() {
                    return self.note(tr("Droidloom is not installed"), cx);
                }
                let on = !self.installed.droidloom;
                self.installed.droidloom = on;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let set = cx.background_spawn(droidloom::set(on)).await;
                    let _ = this.update(cx, |view, cx| {
                        view.installed.droidloom = droidloom::starts();
                        if let Err(said) = set {
                            view.note(
                                tr("Could not change Android apps: {why}").replace("{why}", &said),
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    pub(super) fn language_picked(&self) -> usize {
        let kept = self.kept("localization.locale").and_then(Value::as_str);
        language::LANGUAGES
            .iter()
            .position(|language| Some(language.denial) == kept)
            .map_or(0, |index| index + 1)
    }

    pub(super) fn use_system_language(&mut self, reset: bool, cx: &mut Context<Self>) {
        self.change(
            "Language",
            move |document| {
                let current = denial::at(document, "localization.locale").as_str();
                let previous = language::LANGUAGES
                    .iter()
                    .find(|language| Some(language.denial) == current);
                if let Some(variables) = document
                    .get_mut("applicationEnvironment")
                    .and_then(|environment| environment.get_mut("default"))
                    .and_then(Value::as_object_mut)
                    && previous.is_some_and(|language| {
                        variables.get("LANG").and_then(Value::as_str) == Some(language.locale)
                    })
                {
                    variables.remove("LANG");
                }
                denial::put(document, "localization.locale", json!("system"));
                if reset {
                    denial::put(document, "localization.twentyFourHourClock", json!(true));
                    denial::put(document, "osk.predictionLanguages", json!(["en"]));
                    denial::put(document, "osk.activePredictionLanguage", json!(null));
                    denial::put(document, "osk.autocorrect", json!(true));
                    denial::put(document, "osk.autoCapitals", json!(true));
                    denial::put(document, "osk.keyPopup", json!(true));
                    denial::put(document, "osk.resizeApps", json!(false));
                    denial::put(document, "osk.split", json!(true));
                    denial::put(document, "osk.height", json!(1.0));
                }
            },
            cx,
        );
    }

    /// Changes the language of Denial, of the apps it starts and of the
    /// system. Settings changes with Denial's settings document.
    pub(super) fn set_language(&mut self, option: usize, cx: &mut Context<Self>) {
        let Some(index) = option.checked_sub(1) else {
            self.use_system_language(false, cx);
            return;
        };
        let Some(language) = language::LANGUAGES.get(index) else {
            return;
        };
        let (word, locale) = (language.denial, language.locale);
        self.change(
            "Language",
            move |document| {
                denial::put(document, "localization.locale", json!(word));
                denial::put(
                    document,
                    "applicationEnvironment.default.LANG",
                    json!(locale),
                );
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Err(said) = language::set_system(locale).await {
                let _ = this.update(cx, |view, cx| {
                    view.note(
                        tr("Could not change the system's language: {why}").replace("{why}", &said),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// What a row Settings works out itself shows under its title.
    pub(super) fn own_shown(&self, item: &Item) -> Option<SharedString> {
        let now = clock::now();
        let twenty_four = self.on(catalog::find("time.24")?);
        match item.key {
            "time.zone" => Some(match &self.clock {
                Some(state) => tr_city(&state.zone).into(),
                None => tr("Reading…").into(),
            }),
            "time.date" => Some(clock::date_text(&now).into()),
            "time.time" => Some(clock::time_text(&now, twenty_four).into()),
            "time.country" => Some(match self.country {
                Some(code) => country::name(code).into(),
                None => tr("Not set").into(),
            }),
            "time.weatherCountry" => {
                let code = self
                    .kept("weather.country")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                Some(match code {
                    Some(code) => {
                        let name = country::name(code);
                        if name.is_empty() {
                            code.to_owned().into()
                        } else {
                            name.into()
                        }
                    }
                    None => tr("Not set").into(),
                })
            }
            "time.weatherCity" => {
                let city = self
                    .kept("weather.city")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                Some(match city {
                    Some(city) => city.to_owned().into(),
                    None => tr("Not set").into(),
                })
            }
            "time.weatherStatus" => {
                let fahrenheit = self
                    .kept("localization.temperatureUnit")
                    .and_then(Value::as_str)
                    == Some("fahrenheit");
                Some(crate::weather::format_status(self.weather.as_ref(), fahrenheit).into())
            }
            "notifications.pushServer" => Some(match self.push.as_ref() {
                Some(state) if !state.server_url.is_empty() => state.server_url.clone().into(),
                _ => crate::push::DEFAULT_NTFY_URL.into(),
            }),
            "notifications.pushAuth" => Some(
                if self.push.as_ref().is_some_and(|state| state.has_auth_token) {
                    tr("Set").into()
                } else {
                    tr("None").into()
                },
            ),
            "notifications.pushApps" => {
                Some(crate::push::format_apps_count(self.push.as_ref()).into())
            }
            "notifications.pushStatus" => {
                Some(crate::push::format_status(self.push.as_ref()).into())
            }
            "language.layout" => {
                let names: Vec<_> =
                    language::selected_keyboard_layouts(self.kept("keyboard.layouts"))
                        .iter()
                        .map(|(layout, variant)| language::keyboard_layout_name(layout, variant))
                        .collect();
                Some(names.join(", ").into())
            }
            "language.suggestions" => {
                let selected =
                    language::selected_prediction_languages(self.kept("osk.predictionLanguages"));
                Some(if selected.is_empty() {
                    tr("Off").into()
                } else {
                    selected
                        .iter()
                        .map(|code| language::prediction_language_name(code))
                        .collect::<Vec<_>>()
                        .join(", ")
                        .into()
                })
            }
            _ => None,
        }
    }

    /// Opens the time zones, or asks for the date or the time.
    pub(super) fn own_open(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        match item.key {
            "time.zone" if self.clock.is_some() => self.open(Screen::Zones, window, cx),
            "time.zone" => self.note(tr("The clock does not answer"), cx),
            "time.country" => {
                self.country_field.update(cx, |input, cx| input.clear(cx));
                self.open(Screen::Countries, window, cx);
            }
            "time.weatherCountry" => {
                self.country_field.update(cx, |input, cx| input.clear(cx));
                self.open(Screen::WeatherCountries, window, cx);
            }
            "time.weatherCity" => self.ask_weather_city(window, cx),
            "notifications.pushServer" => self.ask_push_server(window, cx),
            "notifications.pushAuth" => self.ask_push_auth(window, cx),
            "notifications.pushApps" => self.open(Screen::PushApps, window, cx),
            "time.date" => self.ask_clock(true, None, window, cx),
            "time.time" => self.ask_clock(false, None, window, cx),
            "language.layout" => {
                self.layout_field.update(cx, |input, cx| input.clear(cx));
                self.open(Screen::KeyboardLayouts, window, cx);
            }
            "language.suggestions" => {
                self.prediction_languages = language::prediction_languages();
                self.open(Screen::SuggestionLanguages, window, cx);
            }
            "style.lockLayout" => self.edit_lock_screen(cx),
            _ => {}
        }
    }

    /// The shell draws the lock screen over this app to edit it.
    fn edit_lock_screen(&mut self, cx: &mut Context<Self>) {
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            if link.edit_lock_screen().await.is_err() {
                let _ = this.update(cx, |view, cx| {
                    view.note(tr("Denial could not open the editor"), cx)
                });
            }
        })
        .detach();
    }

    /// Asks for the date, or the time, saying `error` when asked again.
    pub(super) fn ask_clock(
        &mut self,
        date: bool,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if error.is_none() {
            let now = clock::now();
            let typed = if date {
                clock::date_text(&now)
            } else {
                clock::time_text(&now, true)
            };
            self.clock_field
                .update(cx, |input, cx| input.set_text(typed, cx));
        }
        self.show(Dialog::Clock { date, error }, cx);
        window.focus(&self.clock_field.focus_handle(cx), cx);
    }

    /// Sets the clock to what the dialog's field says.
    pub(super) fn set_clock(&mut self, date: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.clock_field.read(cx).text().to_owned();
        let seconds = if date {
            clock::with_date(&typed)
        } else {
            clock::with_time(&typed)
        };
        let Some(seconds) = seconds else {
            let error = if date { "Not a date" } else { "Not a time" };
            return self.ask_clock(date, Some(error), window, cx);
        };
        self.dismiss(window, cx);
        cx.spawn(async move |this, cx| {
            let set = clock::set_time(seconds).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(said) = set {
                    view.note(
                        tr("Could not change the clock: {why}").replace("{why}", &said),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The time zones to pick from, the phone's marked; one not among them
    /// comes first.
    pub(super) fn zones_screen(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(state) = &self.clock else {
            return Vec::new();
        };
        let current = state.zone.clone();
        let mut zones: Vec<&str> = Vec::new();
        if !clock::ZONES.iter().any(|(_, zone)| *zone == current) {
            zones.push(&current);
        }
        zones.extend(clock::ZONES.iter().map(|(_, zone)| *zone));
        let rows = zones.into_iter().map(|zone| zone.to_owned());
        vec![
            self.rows_island(rows.collect::<Vec<_>>().into_iter(), 0., |zone, ends| {
                let picked = zone == current;
                let row = self
                    .row(
                        SharedString::from(zone.clone()),
                        None,
                        tr_city(&zone),
                        Some(zone.clone().into()),
                        ends,
                    )
                    .child(self.radio(picked));
                self.live(row, layer.live() && !picked, cx, move |this, window, cx| {
                    this.pick_zone(zone.clone(), window, cx)
                })
            }),
        ]
    }

    fn pick_zone(&mut self, zone: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.clock.as_mut() {
            state.zone = zone.clone();
        }
        let back = Self::parent(&self.screen);
        self.open_at(back, true, window, cx);
        // A phone with no country takes the time zone's for its Wi-Fi.
        let country = match self.country {
            None if country::available() => country::for_zone(&zone),
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let set = clock::set_zone(&zone).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(said) = set {
                    view.note(
                        tr("Could not change the time zone: {why}").replace("{why}", &said),
                        cx,
                    );
                } else if let Some(code) = country {
                    view.set_country(code, cx);
                }
            });
        })
        .detach();
    }

    /// The countries to pick from, the search field over them: the one set
    /// first, else the time zone's.
    pub(super) fn countries_screen(
        &self,
        weather: bool,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let typed = self.country_field.read(cx).text().to_owned();
        let current = if weather {
            let kept = self
                .kept("weather.country")
                .and_then(Value::as_str)
                .map(str::trim);
            kept.and_then(|code| {
                COUNTRIES
                    .iter()
                    .find(|(each, _, _)| each.eq_ignore_ascii_case(code))
                    .map(|(each, _, _)| *each)
            })
        } else {
            self.country
        };
        let first = current.or_else(|| {
            self.clock
                .as_ref()
                .and_then(|state| country::for_zone(&state.zone))
        });
        let mut codes: Vec<&'static str> = first.into_iter().collect();
        codes.extend(
            COUNTRIES
                .iter()
                .map(|(code, _, _)| *code)
                .filter(|code| Some(*code) != first),
        );
        codes.retain(|code| country::matches(code, &typed));
        let field = div()
            .id("country-field")
            .flex()
            .child(self.field(
                icon(Icon::Search, px(ICON), solid(self.look.palette.secondary)),
                &self.country_field,
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.country_field.focus_handle(cx), cx);
            }));
        let mut parts = vec![div().child(field)];
        if !codes.is_empty() {
            parts.push(self.rows_island(codes.into_iter(), 0., |code, ends| {
                let picked = current == Some(code);
                let row = self
                    .row(code, None, country::name(code), None, ends)
                    .child(self.radio(picked));
                self.live(row, layer.live() && !picked, cx, move |this, window, cx| {
                    let back = Self::parent(&this.screen);
                    this.open_at(back, true, window, cx);
                    if weather {
                        this.set_weather_country(code, cx);
                    } else {
                        this.set_country(code, cx);
                    }
                })
            }));
        }
        parts
    }

    pub(super) fn set_weather_country(&mut self, code: &'static str, cx: &mut Context<Self>) {
        self.change(
            "Country",
            move |document| {
                denial::put(document, "weather.country", json!(code));
            },
            cx,
        );
    }

    pub(super) fn ask_weather_city(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .kept("weather.city")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.city_field
            .update(cx, |input, cx| input.set_text(current, cx));
        self.show(Dialog::WeatherCity, cx);
        window.focus(&self.city_field.focus_handle(cx), cx);
    }

    pub(super) fn set_weather_city(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let city = self.city_field.read(cx).text().trim().to_owned();
        self.dismiss(window, cx);
        self.change(
            "City",
            move |document| {
                denial::put(document, "weather.city", json!(city));
            },
            cx,
        );
    }

    pub(super) fn set_push_backend(&mut self, option: usize, cx: &mut Context<Self>) {
        let backend = if option == 1 { "ntfy" } else { "autopush" };
        if let Some(state) = self.push.as_mut() {
            state.backend = backend.to_owned();
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let res = crate::push::set_backend(backend).await;
            let latest = crate::push::read().await;
            let _ = this.update(cx, |view, cx| {
                view.push = latest;
                if let Err(err) = res {
                    view.note(
                        fill(tr("Could not switch push provider: {why}"), &[("why", &err)]),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ask_push_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .push
            .as_ref()
            .filter(|p| p.backend == "ntfy" && !p.server_url.is_empty())
            .map(|p| p.server_url.clone())
            .unwrap_or_else(|| crate::push::DEFAULT_NTFY_URL.to_owned());
        self.push_server_field
            .update(cx, |input, cx| input.set_text(current, cx));
        self.show(Dialog::PushServer, cx);
        window.focus(&self.push_server_field.focus_handle(cx), cx);
    }

    pub(super) fn set_push_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.push_server_field.read(cx).text().trim().to_owned();
        if url.is_empty() {
            return;
        }
        self.dismiss(window, cx);
        cx.spawn(async move |this, cx| {
            let res = crate::push::set_server_url(&url).await;
            let latest = crate::push::read().await;
            let _ = this.update(cx, |view, cx| {
                view.push = latest;
                if let Err(err) = res {
                    view.note(
                        fill(tr("Could not save server URL: {why}"), &[("why", &err)]),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ask_push_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_secrets(cx);
        self.show(Dialog::PushAuth, cx);
        window.focus(&self.push_auth_field.focus_handle(cx), cx);
    }

    pub(super) fn set_push_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.push_auth_field.read(cx).text().trim().to_owned();
        if token.is_empty() {
            return;
        }
        self.dismiss(window, cx);
        cx.spawn(async move |this, cx| {
            let res = crate::push::set_auth_token(Some(&token)).await;
            let latest = crate::push::read().await;
            let _ = this.update(cx, |view, cx| {
                view.push = latest;
                if let Err(err) = res {
                    view.note(
                        fill(tr("Could not save access token: {why}"), &[("why", &err)]),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn clear_push_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(window, cx);
        cx.spawn(async move |this, cx| {
            let res = crate::push::set_auth_token(None).await;
            let latest = crate::push::read().await;
            let _ = this.update(cx, |view, cx| {
                view.push = latest;
                if let Err(err) = res {
                    view.note(
                        fill(tr("Could not clear access token: {why}"), &[("why", &err)]),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn push_apps_screen(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(status) = self.push.as_ref() else {
            return vec![self.notice_row(tr("No push service installed"))];
        };
        if status.registrations.is_empty() {
            return vec![self.notice_row(tr("No apps have registered for push notifications yet"))];
        }
        let regs = status.registrations.clone();
        vec![self.rows_island(regs.into_iter(), 0., |reg, ends| {
            let title = reg.title().to_owned();
            let subtitle = SharedString::from(reg.subtitle());
            let token = reg.token.clone();
            let row = self
                .row(
                    SharedString::from(format!("push-app-{}", reg.token)),
                    None,
                    title.clone(),
                    Some(subtitle),
                    ends,
                )
                .child(self.value(tr("Revoke")));
            self.live(row, layer.live(), cx, move |this, _, cx| {
                let token = token.clone();
                let label = title.clone();
                this.show(
                    Dialog::Confirm {
                        title: fill(tr("Revoke {app}?"), &[("app", &label)]).into(),
                        consequence: tr(
                            "This app will stop receiving background UnifiedPush notifications until it registers again.",
                        )
                        .into(),
                        action: "Revoke",
                        confirm: Rc::new(move |this, _, cx| {
                            this.revoke_push_app(token.clone(), cx);
                        }),
                    },
                    cx,
                );
            })
        })]
    }

    fn revoke_push_app(&mut self, token: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = crate::push::revoke(&token).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.note(
                        fill(tr("Could not revoke app: {why}"), &[("why", &err)]),
                        cx,
                    );
                }
                view.refresh_push(cx);
            });
        })
        .detach();
    }

    /// Available on-screen keyboard word suggestion languages, toggled on or
    /// off independently.
    pub(super) fn suggestion_languages_screen(
        &self,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let selected =
            language::selected_prediction_languages(self.kept("osk.predictionLanguages"));
        let mut codes = self.prediction_languages.clone();
        for code in &selected {
            if !codes.contains(code) {
                codes.push(code.clone());
            }
        }
        vec![self.rows_island(codes.into_iter(), 0., |code, ends| {
            let enabled = selected.contains(&code);
            let name = language::prediction_language_name(&code).to_owned();
            let subtitle = (name != code).then(|| SharedString::from(code.to_uppercase()));
            let row = self
                .row(
                    SharedString::from(format!("suggestion-lang-{code}")),
                    None,
                    name,
                    subtitle,
                    ends,
                )
                .child(self.toggle(enabled));
            self.live(row, layer.live(), cx, move |this, _, cx| {
                this.toggle_prediction_language(&code, cx);
            })
        })]
    }

    fn toggle_prediction_language(&mut self, code: &str, cx: &mut Context<Self>) {
        let mut next =
            language::selected_prediction_languages(self.kept("osk.predictionLanguages"));
        if let Some(pos) = next.iter().position(|existing| existing == code) {
            next.remove(pos);
        } else {
            if next.len() >= language::MAX_PREDICTION_LANGUAGES {
                return self.note(tr("Up to 8 suggestion languages can be active at once"), cx);
            }
            next.push(code.to_owned());
        }
        self.change(
            "Suggestion languages",
            move |document| {
                denial::put(document, "osk.predictionLanguages", json!(next));
                let active = denial::at(document, "osk.activePredictionLanguage")
                    .as_str()
                    .map(str::to_ascii_lowercase);
                if next.len() <= 1 || active.is_some_and(|code| !next.contains(&code)) {
                    denial::put(document, "osk.activePredictionLanguage", json!(null));
                }
            },
            cx,
        );
    }

    /// Searchable list of keyboard layouts, turned on or off independently,
    /// for both the on-screen keyboard and physical keyboards. Those the
    /// list does not know, set by hand, come first.
    pub(super) fn keyboard_layouts_screen(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let typed = self.layout_field.read(cx).text().to_owned();
        let selected = language::selected_keyboard_layouts(self.kept("keyboard.layouts"));
        let known = |layout: &str, variant: &str| {
            language::KEYBOARD_LAYOUTS
                .iter()
                .any(|choice| choice.layout == layout && choice.variant == variant)
        };
        let mut choices: Vec<(String, String, Option<SharedString>)> = Vec::new();
        if typed.trim().is_empty() {
            choices.extend(
                selected
                    .iter()
                    .filter(|(layout, variant)| !known(layout, variant))
                    .map(|(layout, variant)| (layout.clone(), variant.clone(), None)),
            );
        }
        choices.extend(
            language::KEYBOARD_LAYOUTS
                .iter()
                .filter(|choice| language::keyboard_layout_matches(choice, &typed))
                .map(|choice| {
                    (
                        choice.layout.to_owned(),
                        choice.variant.to_owned(),
                        Some(choice.detail.into()),
                    )
                }),
        );
        let field = div()
            .id("layout-field")
            .flex()
            .child(self.field(
                icon(Icon::Search, px(ICON), solid(self.look.palette.secondary)),
                &self.layout_field,
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.layout_field.focus_handle(cx), cx);
            }));
        let mut parts = vec![div().child(field)];
        if !choices.is_empty() {
            parts.push(self.rows_island(
                choices.into_iter(),
                0.,
                |(layout, variant, detail), ends| {
                    let on = selected
                        .iter()
                        .any(|entry| entry.0 == layout && entry.1 == variant);
                    let row = self
                        .row(
                            SharedString::from(format!("kbd-layout-{layout}-{variant}")),
                            None,
                            language::keyboard_layout_name(&layout, &variant),
                            detail,
                            ends,
                        )
                        .child(self.toggle(on));
                    self.live(row, layer.live(), cx, move |this, _, cx| {
                        this.set_keyboard_layout(layout.clone(), variant.clone(), !on, cx);
                    })
                },
            ));
        }
        parts
    }

    fn set_keyboard_layout(
        &mut self,
        layout: String,
        variant: String,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if self.input.busy {
            return;
        }
        self.input.busy = true;
        let link = self.denial.link.clone();
        cx.spawn(async move |this, cx| {
            let applied = async {
                let mut snapshot = link.keyboard().await.map_err(|error| {
                    tr("Could not change the keyboard layout: {why}").replace("{why}", &error.0)
                })?;
                language::set_keyboard_layout(&mut snapshot.settings, &layout, &variant, on)
                    .map_err(|why| tr(why).to_owned())?;
                link.set_keyboard(snapshot.revision, &snapshot.settings)
                    .await
                    .map_err(|error| {
                        tr("Could not change the keyboard layout: {why}").replace("{why}", &error.0)
                    })
            }
            .await;
            let _ = this.update(cx, |view, cx| {
                view.input.busy = false;
                match applied {
                    Ok(snapshot) => view.input.take_keyboard(snapshot, cx),
                    Err(why) => view.note(why, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sets the country the Wi-Fi rules follow.
    fn set_country(&mut self, code: &'static str, cx: &mut Context<Self>) {
        let before = self.country.replace(code);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = cx.background_spawn(async move { country::set(code) }).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(said) = set {
                    view.country = before;
                    view.note(
                        tr("Could not change the country: {why}").replace("{why}", &said),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// How full the storage is, then what fills it: the home folder, and
    /// the system, everything else.
    pub(super) fn storage_page(&self) -> Vec<Div> {
        let Some((used, all)) = self.storage.used else {
            return Vec::new();
        };
        let home = self.storage.home;
        let rows = [
            (Icon::Person, "Your files", "The home folder", home),
            (
                Icon::Settings,
                "System",
                "Everything else",
                home.map(|home| used.saturating_sub(home)),
            ),
        ];
        vec![
            self.storage_island(used, all),
            self.chip_row(tr("What uses it")),
            self.rows_island(
                rows.into_iter(),
                0.,
                |(glyph, title, detail, size), ends| {
                    let size = size.map_or_else(|| tr("Counting…").to_owned(), about::bytes);
                    self.row(title, Some(glyph), tr(title), Some(tr(detail).into()), ends)
                        .child(self.value(size))
                },
            ),
        ]
    }

    /// Storage's line on the home screen.
    pub(super) fn storage_summary(&self) -> Option<SharedString> {
        let (used, all) = self.storage.used.or(self.about.facts.as_ref()?.storage)?;
        Some(
            tr("{used} used of {all}")
                .replace("{used}", &about::bytes(used))
                .replace("{all}", &about::bytes(all))
                .into(),
        )
    }

    /// The Apps page: its settings, then the apps installed.
    pub(super) fn apps_page(
        &self,
        sections: &'static [Section],
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut parts = self.page(sections, layer, cx);
        let installed = &self.installed.apps;
        if !installed.is_empty() {
            parts.push(self.chip_row(tr("Installed apps")));
            parts.push(self.rows_island(
                installed.iter(),
                ROW_PAD + APP_ICON + ROW_GAP,
                |app, ends| {
                    // An app opens its own screen: Android's for an Android
                    // app.
                    let screen = match &app.android {
                        Some(android) => Screen::AndroidApp {
                            package: android.package.clone().into(),
                        },
                        None => Screen::App {
                            id: app.id.clone().into(),
                        },
                    };
                    let row = self.app_row(app, ends).child(self.chevron());
                    self.live(row, layer.live(), cx, move |this, window, cx| {
                        this.open(screen.clone(), window, cx)
                    })
                },
            ));
        }
        parts
    }

    pub(super) fn app_row(&self, app: &apps::App, (first, last): (bool, bool)) -> Stateful<Div> {
        let radius = px(self.look.group_radius());
        let picture = match &app.icon {
            Some(path) => img(path.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => self.tile(Icon::Apps, APP_ICON).into_any_element(),
        };
        div()
            .id(SharedString::from(app.id.clone()))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD))
            .py(px(10.))
            .when(first, |row| row.rounded_t(radius))
            .when(last, |row| row.rounded_b(radius))
            .child(div().flex_none().size(px(APP_ICON)).child(picture))
            .child(div().flex_1().min_w_0().truncate().child(app.name.clone()))
    }
}

/// A zone's city in the app's language.
fn tr_city(zone: &str) -> String {
    match clock::ZONES.iter().find(|(_, each)| *each == zone) {
        Some((city, _)) => tr(city).to_owned(),
        None => clock::city(zone),
    }
}
