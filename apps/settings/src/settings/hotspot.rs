//! The Hotspot page: toggles a NetworkManager Wi-Fi access point and lets the
//! user configure its network name and passphrase.

use std::rc::Rc;

use denial_look::words::tr;
use denial_look_gpui::{Icon, island};
use gpui::{Context, Div, Focusable, SharedString, Window, div, prelude::*};

use super::{Dialog, Layer, Settings};
use crate::hotspot::{self, Band, HotspotConfig, HotspotState, ShareSource};

pub(super) struct Hotspot {
    pub(super) config: HotspotConfig,
    pub(super) state: HotspotState,
    pub(super) read: bool,
    pub(super) busy: bool,
    pub(super) password_shown: bool,
}

impl Default for Hotspot {
    fn default() -> Self {
        Self {
            config: HotspotConfig::load(),
            state: HotspotState::default(),
            read: false,
            busy: false,
            password_shown: false,
        }
    }
}

impl Settings {
    pub(super) fn read_hotspot(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async { hotspot::query() }).await;
            let _ = this.update(cx, |view, cx| {
                view.hotspot.state = state;
                view.hotspot.read = true;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn hotspot_summary(&self) -> Option<SharedString> {
        if !self.hotspot.read {
            return None;
        }
        if self.hotspot.state.active {
            let ssid = self
                .hotspot
                .state
                .ssid
                .as_deref()
                .unwrap_or(&self.hotspot.config.ssid);
            Some(format!("{} · {ssid}", tr("On")).into())
        } else {
            Some(tr("Off").into())
        }
    }

    pub(super) fn hotspot_page(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let live = layer.live() && !self.hotspot.busy;
        let active = self.hotspot.state.active;
        let detail: SharedString = if self.hotspot.busy {
            if active {
                tr("Turning off…").into()
            } else {
                tr("Starting hotspot…").into()
            }
        } else if active {
            let ssid = self
                .hotspot
                .state
                .ssid
                .as_deref()
                .unwrap_or(&self.hotspot.config.ssid);
            let band = self
                .hotspot
                .state
                .band
                .map(|b| format!(" · {}", b.label()))
                .unwrap_or_default();
            match self.hotspot.state.ip.as_deref() {
                Some(ip) => format!("{ssid}{band} · {ip}").into(),
                None => format!("{ssid}{band}").into(),
            }
        } else {
            tr("Share this phone's connection over Wi-Fi").into()
        };

        let toggle_row = self
            .row(
                "hotspot-toggle",
                Some(Icon::Hotspot),
                "Wi-Fi hotspot",
                Some(detail),
                (true, true),
            )
            .child(self.toggle(active));
        let toggle_row = self.live(toggle_row, live, cx, move |this, window, cx| {
            this.toggle_hotspot(!active, window, cx)
        });
        let lead = island(&self.look).child(toggle_row);

        let ssid_row = self
            .row(
                "hotspot-ssid",
                None,
                "Network name",
                None,
                (true, false),
            )
            .child(self.value(self.hotspot.config.ssid.clone()))
            .child(self.chevron());
        let ssid_row = self.live(ssid_row, live, cx, |this, window, cx| {
            let initial = this.hotspot.config.ssid.clone();
            this.output_field
                .update(cx, |field, cx| field.set_text(initial, cx));
            this.show(
                Dialog::TextEdit {
                    title: "Network name".into(),
                    detail: "1 to 32 characters.",
                    valid: Rc::new(hotspot::valid_ssid),
                    save: Rc::new(|this, ssid, cx| this.save_hotspot_ssid(ssid, cx)),
                },
                cx,
            );
            window.focus(&this.output_field.focus_handle(cx), cx);
        });

        let shown_password = if self.hotspot.password_shown {
            self.hotspot.config.password.clone()
        } else {
            "••••••••".to_owned()
        };
        let password_row = self
            .row(
                "hotspot-password",
                None,
                "Password",
                None,
                (false, false),
            )
            .child(self.value(shown_password))
            .child(self.chevron());
        let password_row = self.live(password_row, live, cx, |this, window, cx| {
            let initial = this.hotspot.config.password.clone();
            this.output_field
                .update(cx, |field, cx| field.set_text(initial, cx));
            this.show(
                Dialog::TextEdit {
                    title: "Hotspot password".into(),
                    detail: "WPA2 passphrase, 8 to 63 characters.",
                    valid: Rc::new(hotspot::valid_password),
                    save: Rc::new(|this, password, cx| this.save_hotspot_password(password, cx)),
                },
                cx,
            );
            window.focus(&this.output_field.focus_handle(cx), cx);
        });

        let share_row = self
            .row(
                "hotspot-share",
                None,
                "Share connection",
                None,
                (false, false),
            )
            .child(self.value(self.hotspot.config.share.label()))
            .child(self.chevron());
        let share_row = self.live(share_row, live, cx, |this, _, cx| {
            let options = ShareSource::ALL.iter().map(|s| s.label().into()).collect();
            let picked = this.hotspot.config.share.index();
            this.show(
                Dialog::Pick {
                    title: "Share connection".into(),
                    options,
                    picked,
                    pick: Rc::new(|this, ix, _, cx| {
                        this.save_hotspot_share(ShareSource::from_index(ix), cx);
                    }),
                },
                cx,
            );
        });

        let band_row = self
            .row(
                "hotspot-band",
                None,
                "AP band",
                None,
                (false, false),
            )
            .child(self.value(self.hotspot.config.band.label()))
            .child(self.chevron());
        let band_row = self.live(band_row, live, cx, |this, _, cx| {
            let options = Band::ALL.iter().map(|b| b.label().into()).collect();
            let picked = this.hotspot.config.band.index();
            this.show(
                Dialog::Pick {
                    title: "AP band".into(),
                    options,
                    picked,
                    pick: Rc::new(|this, ix, _, cx| {
                        this.save_hotspot_band(Band::from_index(ix), cx);
                    }),
                },
                cx,
            );
        });

        let reveal = self.hotspot.password_shown;
        let reveal_row = self
            .row(
                "hotspot-reveal",
                None,
                "Show password",
                None,
                (false, false),
            )
            .child(self.toggle(reveal));
        let reveal_row = self.live(reveal_row, layer.live(), cx, move |this, _, cx| {
            this.hotspot.password_shown = !reveal;
            cx.notify();
        });

        let regen_row = self.row(
            "hotspot-regen",
            None,
            "Generate new password",
            None,
            (false, true),
        );
        let regen_row = self.live(regen_row, live, cx, |this, _, cx| {
            this.save_hotspot_password(hotspot::generate_password(), cx)
        });

        let config_island = island(&self.look)
            .child(ssid_row)
            .child(self.separator(0.))
            .child(password_row)
            .child(self.separator(0.))
            .child(share_row)
            .child(self.separator(0.))
            .child(band_row)
            .child(self.separator(0.))
            .child(reveal_row)
            .child(self.separator(0.))
            .child(regen_row);

        vec![
            lead,
            div()
                .flex()
                .flex_col()
                .gap(gpui::px(denial_look::INSET))
                .child(self.chip_row("Network"))
                .child(config_island),
        ]
    }

    fn toggle_hotspot(&mut self, enable: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.hotspot.busy {
            return;
        }
        self.hotspot.busy = true;
        let config = self.hotspot.config.clone();
        let connection = self.hotspot.state.connection.clone();
        cx.notify();
        window.refresh();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if enable {
                        hotspot::start(&config)
                    } else {
                        hotspot::stop(connection.as_deref())
                    }
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.hotspot.busy = false;
                view.hotspot.read = true;
                match result {
                    Ok(state) => view.hotspot.state = state,
                    Err(error) => {
                        view.note(error, cx);
                        view.read_hotspot(cx);
                    }
                }
                cx.notify();
                window.refresh();
            });
        })
        .detach();
    }

    fn restart_hotspot_if_active(&mut self, cx: &mut Context<Self>) {
        if self.hotspot.busy || !self.hotspot.state.active {
            return;
        }
        self.hotspot.busy = true;
        let config = self.hotspot.config.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { hotspot::start(&config) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.hotspot.busy = false;
                view.hotspot.read = true;
                match result {
                    Ok(state) => view.hotspot.state = state,
                    Err(error) => {
                        view.note(error, cx);
                        view.read_hotspot(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_hotspot_ssid(&mut self, ssid: String, cx: &mut Context<Self>) {
        self.hotspot.config.ssid = ssid.trim().to_owned();
        self.persist_hotspot_config(cx);
    }

    fn save_hotspot_password(&mut self, password: String, cx: &mut Context<Self>) {
        self.hotspot.config.password = password;
        self.persist_hotspot_config(cx);
    }

    fn save_hotspot_band(&mut self, band: Band, cx: &mut Context<Self>) {
        if self.hotspot.config.band == band {
            return;
        }
        self.hotspot.config.band = band;
        self.persist_hotspot_config(cx);
    }

    fn save_hotspot_share(&mut self, share: ShareSource, cx: &mut Context<Self>) {
        if self.hotspot.config.share == share {
            return;
        }
        self.hotspot.config.share = share;
        self.persist_hotspot_config(cx);
    }

    fn persist_hotspot_config(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.hotspot.config.save() {
            self.note(error, cx);
            return;
        }
        if self.hotspot.state.active {
            // Re-apply immediately so the running AP picks up the new SSID,
            // password, or band without requiring a manual off/on cycle.
            self.restart_hotspot_if_active(cx);
            self.note("Updating hotspot…", cx);
        } else {
            self.note("Saved", cx);
        }
        cx.notify();
    }
}
