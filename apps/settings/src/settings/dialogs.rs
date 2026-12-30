//! Dialogs as sheets on the window's bottom edge, rising in over the dimmed
//! screen, what they show riding on the keyboard while it is up: picking one option, confirming what
//! cannot be undone, and the passwords and names Wi-Fi asks for.

use denial_look::words::{fill, tr};

use denial_look::mobile::TOUCH;
use denial_look::{INSET, motion};
use denial_look_gpui::input::{TextInput, press_anywhere};
use denial_look_gpui::{Icon, color, control_radius, modal_sheet, say, solid};
use gpui::{
    Context, Div, Entity, Focusable, FontWeight, ObjectFit, SharedString, Stateful, Window, div,
    img, prelude::*, px,
};

use super::bound::PinRequest;
use super::parts::{Fill, ROW_GAP};
use super::system::APP_ICON;
use super::{Dialog, Settings};
use crate::bluetooth::Ask;
use crate::denial;
use crate::lock;
use crate::wifi::{self, Security};

/// A SIM PIN: 4 to 8 digits.
fn pin(typed: &str) -> bool {
    (4..=8).contains(&typed.len()) && typed.bytes().all(|b| b.is_ascii_digit())
}

/// The shortest password each kind of network takes.
fn shortest(security: Security) -> usize {
    match security {
        Security::Wep => 5,
        _ => 8,
    }
}

impl Settings {
    /// The dialog as a sheet on the window's bottom edge, rising in. It
    /// runs on under the gesture zone and the keyboard, and what it shows
    /// stays `inset` above the edge: on the gesture zone, or on the keys.
    pub(super) fn dialog_sheet(
        &self,
        dialog: &Dialog,
        appear: f32,
        inset: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        modal_sheet(&self.look)
            .id("dialog-sheet")
            .relative()
            .top(px(motion::BOTTOM_TRAVEL * (1.0 - appear)))
            .opacity(appear)
            // What it shows stays where it was on a card a gutter in.
            .px(px(INSET))
            .pb(px(inset))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.dialog_island(dialog, cx))
    }

    /// What a dialog shows.
    fn dialog_island(&self, dialog: &Dialog, cx: &mut Context<Self>) -> Stateful<Div> {
        let island = div().id("dialog").flex().flex_col();
        match dialog {
            Dialog::Pick {
                title,
                options,
                picked,
                ..
            } => {
                let rows = options.iter().enumerate().map(|(ix, option)| {
                    let row = div()
                        .id(ix)
                        .h(px(TOUCH))
                        .flex()
                        .items_center()
                        .gap(px(ROW_GAP))
                        .px(px(12.))
                        .rounded(control_radius(&self.look))
                        .child(self.radio(ix == *picked))
                        .child(say(option.clone()));
                    self.pressable(row, cx, move |this, window, cx| this.pick(ix, window, cx))
                });
                island
                    .p(px(6.))
                    .child(
                        self.dialog_title(title.clone())
                            .px(px(12.))
                            .pt(px(12.))
                            .pb(px(8.)),
                    )
                    .child(
                        div()
                            .cull_offscreen()
                            .id("pick-options")
                            .max_h(px(
                                (self.window_pixels.1 as f32 / self.scale * 0.6).min(420.0)
                            ))
                            .overflow_y_scroll()
                            .children(rows),
                    )
            }
            Dialog::PickApp { title, apps, .. } => {
                let rows = apps.iter().enumerate().map(|(ix, (name, icon))| {
                    let picture = match icon {
                        Some(path) => img(path.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => self.tile(Icon::Apps, APP_ICON).into_any_element(),
                    };
                    let row = div()
                        .id(ix)
                        .flex()
                        .items_center()
                        .gap(px(ROW_GAP))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(control_radius(&self.look))
                        .child(div().flex_none().size(px(APP_ICON)).child(picture))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()));
                    self.pressable(row, cx, move |this, window, cx| this.pick(ix, window, cx))
                });
                island
                    .p(px(6.))
                    .child(
                        self.dialog_title(title.clone())
                            .px(px(12.))
                            .pt(px(12.))
                            .pb(px(8.)),
                    )
                    .child(
                        div()
                            .cull_offscreen()
                            .id("pick-apps")
                            .max_h(px(
                                (self.window_pixels.1 as f32 / self.scale * 0.6).min(420.0)
                            ))
                            .overflow_y_scroll()
                            .children(rows),
                    )
            }
            Dialog::Confirm {
                title,
                consequence,
                action,
                ..
            } => self
                .form(island)
                .child(self.dialog_title(title.clone()))
                .child(self.said(consequence.clone(), false))
                .child(self.answers(action, Fill::Destructive, true, cx)),
            Dialog::Password { network, error } => {
                let typed = self.password.read(cx).text().chars().count();
                let said: SharedString = match error {
                    Some(error) => (*error).into(),
                    None => format!(
                        "{} · {}",
                        say(network.security.label()),
                        say("Enter the password")
                    )
                    .into(),
                };
                self.form(island)
                    .child(self.dialog_title(network.name.clone()))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.password, true, cx))
                    .child(self.answers(
                        "Join",
                        Fill::Accent,
                        typed >= shortest(network.security),
                        cx,
                    ))
            }
            Dialog::Pin { slot, error } => {
                let state = &self.mobile.state;
                let tries = super::cellular::tries(state.tries(*slot));
                let title = match state.sims.len() {
                    2.. => fill(
                        "Unlock {slot}",
                        &[("slot", &say(super::cellular::slot_name(*slot)))],
                    ),
                    _ => tr("Unlock the SIM").to_owned(),
                };
                let said: SharedString = match error {
                    Some(error) => format!("{} · {tries}", say(*error)).into(),
                    None => tries.into(),
                };
                let ready = pin(self.pin.read(cx).text());
                self.form(island)
                    .child(self.dialog_title(title))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.pin, true, cx))
                    .child(self.answers("Unlock", Fill::Accent, ready, cx))
            }
            Dialog::Pairing { name, request } => {
                let (said, code, ready, action) = self.pairing_dialog(name, request, cx);
                let typed = matches!(request.ask, Ask::PinCode | Ask::Passkey);
                let answers = match action {
                    Some(action) => self.answers(action, Fill::Accent, ready, cx),
                    None => self
                        .buttons([self.button(
                            "cancel",
                            "Cancel",
                            Fill::Control,
                            true,
                            cx,
                            |this, window, cx| this.dismiss(window, cx),
                        )])
                        .pt(px(9.)),
                };
                self.form(island)
                    .child(self.dialog_title(fill("Pair with {name}", &[("name", name)])))
                    .child(self.said(said, false))
                    .children(code)
                    .when(typed, |form| {
                        form.child(self.dialog_field(&self.code_field, false, cx))
                    })
                    .child(answers)
            }
            Dialog::Keep { value, back, .. } => self
                .form(island)
                .child(self.dialog_title(fill("Keep {rate}?", &[("rate", value.as_ref())])))
                .child(self.said(
                    fill(
                        "Goes back to {rate} in {count} seconds",
                        &[
                            ("rate", back.as_ref()),
                            ("count", &denial::KEEP.as_secs().to_string()),
                        ],
                    ),
                    false,
                ))
                .child(self.answers("Keep", Fill::Accent, true, cx)),
            Dialog::LockPin { error, fingers } => {
                let ready = !self.password.read(cx).text().is_empty() && self.new_pin_typed(cx);
                let said = error.unwrap_or(if *fingers {
                    "Fingerprints need a PIN. Your account password, then 6 digits twice"
                } else {
                    "Your account password, then 6 digits twice"
                });
                self.form(island)
                    .child(self.dialog_title("Set a PIN"))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.password, true, cx))
                    .child(self.dialog_field(&self.new_pin, false, cx))
                    .child(self.dialog_field(&self.pin_again, false, cx))
                    .child(self.answers("Set", Fill::Accent, ready && !self.lock.busy, cx))
            }
            Dialog::ChangePin { error } => {
                let ready =
                    lock::may_be_pin(self.current_pin.read(cx).text()) && self.new_pin_typed(cx);
                let said = error.unwrap_or("The PIN set now, then 6 new digits twice");
                self.form(island)
                    .child(self.dialog_title("Change the PIN"))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.current_pin, true, cx))
                    .child(self.dialog_field(&self.new_pin, false, cx))
                    .child(self.dialog_field(&self.pin_again, false, cx))
                    .child(self.answers("Change", Fill::Accent, ready && !self.lock.busy, cx))
            }
            Dialog::CheckPin { error } => {
                let ready = lock::may_be_pin(self.current_pin.read(cx).text());
                let said = error.unwrap_or("Fingerprints change only after the PIN");
                self.form(island)
                    .child(self.dialog_title("Enter the PIN"))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.current_pin, true, cx))
                    .child(self.answers("Next", Fill::Accent, ready && !self.lock.busy, cx))
            }
            Dialog::ClearPin { error } => {
                let ready = !self.password.read(cx).text().is_empty();
                let fingers = self
                    .fingers
                    .enrolled
                    .as_ref()
                    .is_some_and(|fingers| !fingers.is_empty());
                let said = error.unwrap_or(if fingers {
                    "Your account password. Fingerprints stop unlocking until a PIN is set"
                } else {
                    "Your account password; the lock screen then asks for it"
                });
                self.form(island)
                    .child(self.dialog_title("Use the password"))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.password, true, cx))
                    .child(self.answers("Remove PIN", Fill::Accent, ready && !self.lock.busy, cx))
            }
            Dialog::ProfilePhoto { image } => self
                .form(island)
                .child(self.dialog_title("Preview profile photo"))
                .child(gpui::img(image.clone()).size(px(112.)).rounded_full())
                .child(self.answers("Save", Fill::Accent, true, cx)),
            Dialog::TextEdit {
                title,
                detail,
                valid,
                ..
            } => self
                .form(island)
                .child(self.dialog_title(title.clone()))
                .children((!detail.is_empty()).then(|| self.said(*detail, false)))
                .child(self.dialog_field(&self.output_field, false, cx))
                .child(self.answers(
                    "Save",
                    Fill::Accent,
                    valid(self.output_field.read(cx).text()),
                    cx,
                )),
            Dialog::Color { title, none, .. } => self
                .form(island)
                .child(self.dialog_title(title.clone()))
                .child(self.color_controls(none, cx))
                .child(self.answers("Save", Fill::Accent, true, cx)),
            Dialog::RecordShortcut { .. } => self
                .form(island)
                .child(self.dialog_title("Press the shortcut"))
                .child(self.said(
                    "Press the keys together, or Super alone. The wheel and extra mouse buttons work too. Escape cancels.",
                    false,
                ))
                .child(self.answers("Type instead", Fill::Accent, true, cx)),
            Dialog::OutputPosition { name } => self
                .form(island)
                .child(self.dialog_title("Display position"))
                .child(self.said("Enter X and Y, separated by a comma.", false))
                .child(self.dialog_field(&self.output_field, false, cx))
                .child(self.answers(
                    "Set",
                    Fill::Accent,
                    self.output_position(name, cx).is_some(),
                    cx,
                )),
            Dialog::OutputScale { .. } => self
                .form(island)
                .child(self.dialog_title("Custom scale"))
                .child(self.said("Enter a percentage from 25 to 800.", false))
                .child(self.dialog_field(&self.output_field, false, cx))
                .child(self.answers(
                    "Set",
                    Fill::Accent,
                    self.custom_output_scale(cx).is_some(),
                    cx,
                )),
            Dialog::Rename => {
                let named = !self.name_field.read(cx).text().trim().is_empty();
                self.form(island)
                    .child(self.dialog_title("Phone name"))
                    .child(self.said("What nearby devices see", false))
                    .child(self.dialog_field(&self.name_field, false, cx))
                    .child(self.answers("Rename", Fill::Accent, named, cx))
            }
            Dialog::Clock { date, error } => {
                let typed = !self.clock_field.read(cx).text().trim().is_empty();
                let said = match (error, date) {
                    (Some(error), _) => *error,
                    (None, true) => "Year, month and day: 2026-10-22",
                    (None, false) => "Hours and minutes: 17:45",
                };
                self.form(island)
                    .child(self.dialog_title(if *date { "Date" } else { "Time" }))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.clock_field, false, cx))
                    .child(self.answers("Set", Fill::Accent, typed, cx))
            }
            Dialog::WeatherCity => {
                let typed = !self.city_field.read(cx).text().trim().is_empty();
                self.form(island)
                    .child(self.dialog_title("City"))
                    .child(self.said("Enter a city name, such as Rome or Tokyo", false))
                    .child(self.dialog_field(&self.city_field, false, cx))
                    .child(self.answers("Set", Fill::Accent, typed, cx))
            }
            Dialog::PushServer => {
                let typed = !self.push_server_field.read(cx).text().trim().is_empty();
                self.form(island)
                    .child(self.dialog_title("Server URL"))
                    .child(self.said("For example, https://ntfy.sh", false))
                    .child(self.dialog_field(&self.push_server_field, false, cx))
                    .child(self.answers("Save", Fill::Accent, typed, cx))
            }
            Dialog::PushAuth => {
                let has_existing = self.push.as_ref().is_some_and(|p| p.has_auth_token);
                let typed = !self.push_auth_field.read(cx).text().trim().is_empty();
                let form = self
                    .form(island)
                    .child(self.dialog_title("Access token"))
                    .child(self.said("Bearer token or user:password for private ntfy servers", false))
                    .child(self.dialog_field(&self.push_auth_field, true, cx));
                if has_existing {
                    form.child(self.buttons([
                        self.button(
                            "clear-token",
                            "Clear",
                            Fill::Danger,
                            true,
                            cx,
                            |this, window, cx| this.clear_push_auth(window, cx),
                        ),
                        self.button(
                            "answer",
                            "Save",
                            Fill::Accent,
                            typed,
                            cx,
                            |this, window, cx| this.set_push_auth(window, cx),
                        ),
                    ]))
                } else {
                    form.child(self.answers("Save", Fill::Accent, typed, cx))
                }
            }
            Dialog::Finger { finger } => {
                let named = !self.finger_field.read(cx).text().trim().is_empty();
                let form = self
                    .form(island)
                    .child(self.dialog_title(if finger.is_some() {
                        "Fingerprint"
                    } else {
                        "Add a fingerprint"
                    }))
                    .child(self.said("A name to tell it from the others", false))
                    .child(self.dialog_field(&self.finger_field, false, cx));
                match finger.clone() {
                    None => form.child(self.answers("Next", Fill::Accent, named, cx)),
                    Some(finger) => form.child(
                        self.buttons([
                            self.button(
                                "remove",
                                "Remove",
                                Fill::Danger,
                                true,
                                cx,
                                move |this, window, cx| {
                                    this.dismiss(window, cx);
                                    this.ask_remove_finger(finger.clone(), cx);
                                },
                            ),
                            self.button(
                                "answer",
                                "Rename",
                                Fill::Accent,
                                named,
                                cx,
                                |this, window, cx| this.submit_dialog(window, cx),
                            ),
                        ])
                        .pt(px(9.)),
                    ),
                }
            }
            Dialog::Addressing { address, wrong, .. } => {
                let typed = [&self.address_field, &self.gateway_field, &self.dns_field]
                    .into_iter()
                    // Without an address only the DNS servers are asked for.
                    .skip(if *address { 0 } else { 2 })
                    .all(|field| !field.read(cx).text().trim().is_empty());
                let (title, said) = if *address {
                    (
                        "Fixed IP address",
                        "An address no other device on this network uses",
                    )
                } else {
                    ("DNS servers", "IP addresses, separated by commas")
                };
                self.form(island)
                    .child(self.dialog_title(title))
                    .child(self.said(said, false))
                    .when(*address, |form| {
                        form.child(self.named_field(
                            "IP address",
                            &self.address_field,
                            wrong.address,
                        ))
                        .child(self.named_field(
                            "Gateway",
                            &self.gateway_field,
                            wrong.gateway,
                        ))
                    })
                    .child(self.named_field("DNS", &self.dns_field, wrong.dns))
                    .child(self.answers("Save", Fill::Accent, typed, cx))
            }
            Dialog::Hidden { error } => {
                let named = !self.hidden_name.read(cx).text().trim().is_empty();
                let typed = self.password.read(cx).text().chars().count();
                let said = error.unwrap_or("Leave the password empty for an open network");
                self.form(island)
                    .child(self.dialog_title("Add a hidden network"))
                    .child(self.said(said, error.is_some()))
                    .child(self.dialog_field(&self.hidden_name, false, cx))
                    .child(self.dialog_field(&self.password, true, cx))
                    .child(self.answers(
                        "Join",
                        Fill::Accent,
                        named && (typed == 0 || typed >= shortest(Security::Personal)),
                        cx,
                    ))
            }
        }
    }

    /// A dialog of text, fields and answers.
    fn form(&self, island: Stateful<Div>) -> Stateful<Div> {
        island.gap(px(7.)).px(px(20.)).pt(px(21.)).pb(px(16.))
    }

    fn dialog_title(&self, title: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(say(title))
    }

    /// What a dialog says under its title; in the error colour when it says
    /// what went wrong.
    fn said(&self, said: impl Into<SharedString>, wrong: bool) -> Div {
        let ink = if wrong {
            self.look.palette.error
        } else {
            self.look.palette.secondary
        };
        div().text_color(solid(ink)).child(say(said))
    }

    /// A text field in a dialog. A secret one ends in a button that shows
    /// what is typed, or hides it again.
    fn dialog_field(&self, input: &Entity<TextInput>, secret: bool, cx: &mut Context<Self>) -> Div {
        let reveal = secret.then(|| {
            let label = if self.revealed { "Hide" } else { "Show" };
            let button = div()
                .id("reveal")
                .flex_none()
                .h(px(TOUCH))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(control_radius(&self.look))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(self.look.accent_text))
                // A press on it is not one on the field around it.
                .block_mouse_except_scroll()
                .child(say(label));
            let input = input.clone();
            self.pressable(button, cx, move |this, _, cx| {
                this.revealed = !this.revealed;
                let revealed = this.revealed;
                input.update(cx, |input, cx| input.set_secret(!revealed, cx));
                cx.notify();
            })
        });
        press_anywhere(div(), input)
            .mt(px(9.))
            .h(px(TOUCH))
            .flex()
            .items_center()
            .pl(px(14.))
            .pr(px(if secret { 0. } else { 14. }))
            .rounded(control_radius(&self.look))
            .bg(color(
                self.look.palette.foreground,
                denial_look::CONTROL_FILL,
            ))
            .child(div().flex_1().min_w_0().child(input.clone()))
            .children(reveal)
    }

    /// A text field in a dialog of several, its name before what is typed,
    /// and under it what is `wrong` with that.
    fn named_field(
        &self,
        name: &'static str,
        input: &Entity<TextInput>,
        wrong: Option<&'static str>,
    ) -> Div {
        let field = press_anywhere(div(), input)
            .h(px(TOUCH))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(14.))
            .rounded(control_radius(&self.look))
            .bg(color(
                self.look.palette.foreground,
                denial_look::CONTROL_FILL,
            ))
            .child(
                div()
                    .flex_none()
                    // As wide as the longest, so what is typed lines up.
                    .min_w(px(80.))
                    .text_color(solid(self.look.palette.secondary))
                    .child(say(name)),
            )
            .child(div().flex_1().min_w_0().child(input.clone()));
        div()
            .mt(px(9.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(field)
            .children(wrong.map(|wrong| self.said(wrong, true).px(px(14.)).text_size(px(14.))))
    }

    /// Cancel, and the button that does what the dialog is for.
    fn answers(
        &self,
        action: &'static str,
        fill: Fill,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        self.buttons([
            self.button(
                "cancel",
                "Cancel",
                Fill::Control,
                true,
                cx,
                |this, window, cx| this.dismiss(window, cx),
            ),
            self.button("answer", action, fill, ready, cx, |this, window, cx| {
                this.submit_dialog(window, cx)
            }),
        ])
        .pt(px(9.))
    }

    /// A radio mark: a ring, filled at its centre when `on`.
    pub(super) fn radio(&self, on: bool) -> Div {
        let ink = if on {
            self.look.accent
        } else {
            self.look.palette.secondary
        };
        div()
            .flex_none()
            .size(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border(px(2.))
            .border_color(solid(ink))
            .when(on, |radio| {
                radio.child(div().size(px(10.)).rounded_full().bg(solid(ink)))
            })
    }

    /// Picks option `option` of the pick dialog, which closes.
    fn pick(&mut self, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Pick { pick, .. } | Dialog::PickApp { pick, .. }) =
            self.dialog.active().cloned()
        {
            self.close_dialog();
            window.focus(&self.focus_handle, cx);
            pick(self, option, window, cx);
            cx.notify();
        }
    }

    /// The dialog's own button, or Enter in its field: does what the dialog
    /// is for, once what it asks for is there.
    pub(super) fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.active().cloned() else {
            return;
        };
        let password = self.password.read(cx).text().to_owned();
        match dialog {
            Dialog::ProfilePhoto { image } => {
                self.dismiss(window, cx);
                self.save_profile(super::profile::Edit::Photo(image), cx);
            }
            Dialog::TextEdit { valid, save, .. } => {
                let text = self.output_field.read(cx).text().to_owned();
                if valid(&text) {
                    self.dismiss(window, cx);
                    save(self, text, cx);
                }
            }
            Dialog::Color { save, .. } => {
                let picked = self.picked_color();
                self.dismiss(window, cx);
                save(self, picked, cx);
            }
            Dialog::RecordShortcut { existing, .. } => {
                self.type_shortcut_chord(existing, window, cx)
            }
            Dialog::OutputPosition { name } => self.set_output_position(&name, window, cx),
            Dialog::OutputScale { name } => self.set_custom_output_scale(&name, window, cx),
            Dialog::Pick { .. } | Dialog::PickApp { .. } => {}
            Dialog::Confirm { confirm, .. } => {
                self.dismiss(window, cx);
                confirm(self, window, cx);
            }
            Dialog::Password { network, .. } => {
                if password.chars().count() >= shortest(network.security) {
                    self.join(network, Some(password), window, cx);
                }
            }
            Dialog::Pin { slot, .. } => {
                let typed = self.pin.read(cx).text().to_owned();
                if pin(&typed) {
                    self.unlock(slot, typed, window, cx);
                }
            }
            Dialog::Pairing { .. } => {
                let typed = self.code_field.read(cx).text().trim().to_owned();
                self.answer_pairing(Some(typed), window, cx);
            }
            Dialog::Keep { token, .. } => self.answer_keep(token, true, window, cx),
            Dialog::LockPin { fingers, .. } => {
                if password.is_empty() {
                    return;
                }
                match self.new_pin(cx) {
                    Ok(Some(pin)) => self.send_pin(
                        PinRequest::Set {
                            password,
                            pin,
                            fingers,
                        },
                        window,
                        cx,
                    ),
                    Ok(None) => {}
                    Err(differ) => self.ask_lock_pin(Some(differ), fingers, window, cx),
                }
            }
            Dialog::ChangePin { .. } => {
                let current = self.current_pin.read(cx).text().to_owned();
                if !lock::may_be_pin(&current) {
                    return;
                }
                match self.new_pin(cx) {
                    Ok(Some(pin)) => self.send_pin(PinRequest::Change { current, pin }, window, cx),
                    Ok(None) => {}
                    Err(differ) => self.ask_change_pin(Some(differ), window, cx),
                }
            }
            Dialog::CheckPin { .. } => {
                let pin = self.current_pin.read(cx).text().to_owned();
                if lock::may_be_pin(&pin) {
                    self.open_session(pin, window, cx);
                }
            }
            Dialog::ClearPin { .. } => {
                if !password.is_empty() {
                    self.send_pin(PinRequest::Clear { password }, window, cx);
                }
            }
            Dialog::Rename => {
                let name = self.name_field.read(cx).text().trim().to_owned();
                if !name.is_empty() {
                    self.rename(name, window, cx);
                }
            }
            Dialog::Clock { date, .. } => self.set_clock(date, window, cx),
            Dialog::WeatherCity => self.set_weather_city(window, cx),
            Dialog::PushServer => self.set_push_server(window, cx),
            Dialog::PushAuth => self.set_push_auth(window, cx),
            Dialog::Finger { finger } => {
                let name = self.finger_field.read(cx).text().trim().to_owned();
                if !name.is_empty() {
                    self.dismiss(window, cx);
                    self.name_finger(finger, name, cx);
                }
            }
            Dialog::Addressing { id, address, .. } => {
                self.submit_addressing(id, address, window, cx)
            }
            Dialog::Hidden { .. } => {
                let name = self.hidden_name.read(cx).text().trim().to_owned();
                let typed = password.chars().count();
                if !name.is_empty() && (typed == 0 || typed >= shortest(Security::Personal)) {
                    let password = (typed > 0).then_some(password);
                    self.join_hidden(name, password, window, cx);
                }
            }
        }
    }

    /// Asks for `network`'s password, saying `error` when asked again.
    pub(super) fn ask_password(
        &mut self,
        network: wifi::Network,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_secrets(cx);
        self.show(Dialog::Password { network, error }, cx);
        window.focus(&self.password.focus_handle(cx), cx);
    }

    /// Asks for the PIN of the SIM in `slot`, saying `error` when asked
    /// again.
    pub(super) fn ask_pin(
        &mut self,
        slot: u8,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_secrets(cx);
        self.show(Dialog::Pin { slot, error }, cx);
        window.focus(&self.pin.focus_handle(cx), cx);
    }

    /// Asks for a hidden network's name and password; after a failure,
    /// keeps the name and says `error`.
    pub(super) fn ask_hidden(
        &mut self,
        error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_secrets(cx);
        if error.is_none() {
            self.hidden_name.update(cx, |input, cx| input.clear(cx));
        }
        self.show(Dialog::Hidden { error }, cx);
        window.focus(&self.hidden_name.focus_handle(cx), cx);
    }

    /// Both new PIN fields hold 6 digits.
    fn new_pin_typed(&self, cx: &Context<Self>) -> bool {
        lock::valid_pin(self.new_pin.read(cx).text())
            && lock::valid_pin(self.pin_again.read(cx).text())
    }

    /// The new PIN once typed the same twice; None while it is not typed
    /// yet, and why it is asked again when the two differ.
    fn new_pin(&self, cx: &Context<Self>) -> Result<Option<String>, &'static str> {
        let (pin, again) = (self.new_pin.read(cx).text(), self.pin_again.read(cx).text());
        if !self.new_pin_typed(cx) {
            Ok(None)
        } else if pin != again {
            Err("The two new PINs differ")
        } else {
            Ok(Some(pin.to_owned()))
        }
    }

    /// Empties the password and PIN fields and hides what they hold.
    pub(super) fn clear_secrets(&mut self, cx: &mut Context<Self>) {
        self.revealed = false;
        for field in [
            &self.password,
            &self.pin,
            &self.current_pin,
            &self.new_pin,
            &self.pin_again,
            &self.push_auth_field,
        ] {
            field.update(cx, |input, cx| {
                input.clear(cx);
                input.set_secret(true, cx);
            });
        }
    }
}
