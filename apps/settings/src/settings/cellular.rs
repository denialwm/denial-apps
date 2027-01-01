//! The Mobile network page: where the modem is and the network it is on,
//! the mobile data switch, the SIMs and what each is for, and the PIN
//! dialog's work;
//! then what dmail knows about the session and the network's refusals, and
//! the steps that bring a lost network back. What the user does goes to
//! dmail through `mobile::Link`; what changes comes back as a fresh
//! `mobile::State`.

use denial_look::words::{fill, tr};
use denial_look_gpui::say;
use std::rc::Rc;
use std::time::Duration;

use denial_look_gpui::{Icon, island};
use gpui::{Context, Div, SharedString, Stateful, Window, prelude::*, px};

use super::parts::{Fill, ROW_GAP, ROW_PAD, TILE};
use super::{Dialog, Layer, Settings};
use crate::mobile::{self, Data, Link, Modem, Refusal, Sim};
use crate::{about, catalog, clock, wifi};

/// How often the page reads the data link's traffic while it shows.
const TRAFFIC_EVERY: Duration = Duration::from_secs(2);

/// The ways back to a working network, smallest first: id, title, what it
/// does, what its row says while it runs, and what a failure note says.
struct Step {
    id: &'static str,
    title: &'static str,
    does: &'static str,
    doing: &'static str,
    failed: &'static str,
    run: fn(Link) -> futures_lite::future::Boxed<Result<(), Refusal>>,
}

const STEPS: [Step; 3] = [
    Step {
        id: "reconnect",
        title: "Reconnect mobile data",
        does: "Ends the data session and starts a new one",
        doing: "Reconnecting…",
        failed: "Could not reconnect: {why}",
        run: |link| Box::pin(async move { link.reconnect().await }),
    },
    Step {
        id: "restart-radio",
        title: "Restart the radio",
        does: "Calls and data stop for a few seconds while the phone registers again",
        doing: "Restarting the radio…",
        failed: "Could not restart the radio: {why}",
        run: |link| Box::pin(async move { link.restart_radio().await }),
    },
    Step {
        id: "restart-modem",
        title: "Start the modem over",
        does: "dmail sets the modem up again from the beginning",
        doing: "Starting the modem over…",
        failed: "Could not start the modem over: {why}",
        run: |link| Box::pin(async move { link.restart().await }),
    },
];

/// Where a row's separator starts: after its icon tile.
const SEPARATOR: f32 = ROW_PAD + TILE + ROW_GAP;

/// What dmail's SIM slots are called.
const SLOTS: [&str; 2] = ["SIM 1", "SIM 2"];

/// Preferred cellular network modes supported by dmail's `SetPreferredMode`.
const NETWORK_MODES: [(&str, &str); 3] =
    [("5g", "5G (Auto)"), ("4g", "4G"), ("4g-only", "4G only")];

/// What a SIM can be chosen for, while two are used: id, title, the slot
/// chosen, and how to choose another.
struct Purpose {
    id: &'static str,
    title: &'static str,
    slot: fn(&mut mobile::State) -> &mut u8,
    choose: fn(Link, u8) -> futures_lite::future::Boxed<Result<(), Refusal>>,
}

const MAIN: Purpose = Purpose {
    id: "sim-slot",
    title: "SIM for mobile data",
    slot: |state| &mut state.sim_slot,
    choose: |link, slot| Box::pin(async move { link.set_sim_slot(slot).await }),
};

const PURPOSES: [&Purpose; 3] = [
    &MAIN,
    &Purpose {
        id: "call-slot",
        title: "SIM for calls",
        slot: |state| &mut state.call_slot,
        choose: |link, slot| Box::pin(async move { link.set_call_slot(slot).await }),
    },
    &Purpose {
        id: "message-slot",
        title: "SIM for new conversations",
        slot: |state| &mut state.message_slot,
        choose: |link, slot| Box::pin(async move { link.set_message_slot(slot).await }),
    },
];

impl Settings {
    /// The Mobile network page's islands, top to bottom: the network and
    /// the data switch, the SIM, and the network's details.
    pub(super) fn mobile_page(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let mobile = &self.mobile;
        if !mobile.read {
            return Vec::new();
        }
        if mobile.link.is_none() {
            return vec![self.missing(
                Icon::Network,
                "Mobile network is not available",
                "dmail, the modem service, does not run on this phone",
            )];
        }
        let live = layer.live();
        let state = &mobile.state;
        let (title, detail): (SharedString, Option<SharedString>) = match state.modem {
            Modem::Off | Modem::Disabled => ("The modem is off".into(), None),
            Modem::Starting => ("Starting the modem…".into(), None),
            Modem::Failed => (
                "The modem stopped".into(),
                Some("dmail could not keep it running".into()),
            ),
            Modem::NoSim => (
                "No SIM card".into(),
                Some(
                    fill(
                        "Nothing in {slot}",
                        &[("slot", &say(slot_name(state.sim_slot)))],
                    )
                    .into(),
                ),
            ),
            Modem::Locked if state.pin_retries == 0 => (
                "The SIM is blocked".into(),
                Some("It needs its PUK, which the phone cannot take yet".into()),
            ),
            Modem::Locked => (
                "The SIM is locked".into(),
                Some(tries(state.pin_retries).into()),
            ),
            Modem::Searching => ("Looking for a network…".into(), None),
            Modem::Registered => (
                state.operator.clone().into(),
                Some(network_line(&state.technology, state.signal, state.roaming).into()),
            ),
        };
        let locked = state.modem == Modem::Locked && state.pin_retries > 0;
        let unlock = locked.then(|| self.unlock_button("unlock", state.sim_slot, live, cx));
        let status = self.row("network", Some(Icon::Network), title, detail, (true, false));

        let enabled = state.data_enabled;
        let waiting = state.retry_at - clock::seconds_now();
        let data_detail: Option<SharedString> = match (enabled, state.data) {
            (false, _) => None,
            (true, Data::Connected) => Some(tr("Connected").into()),
            (true, Data::Connecting) if state.retry_at > 0 => Some(
                fill(
                    "Trying again in {seconds} s",
                    &[("seconds", &waiting.max(0).to_string())],
                )
                .into(),
            ),
            (true, Data::Connecting) if state.modem == Modem::Registered && !state.attached => {
                Some(tr("Waiting for the network to allow data").into())
            }
            (true, Data::Connecting) => Some(tr("Connecting…").into()),
            (true, Data::Failed) if state.modem == Modem::Failed => {
                Some(tr("The modem stopped").into())
            }
            (true, Data::Failed) => {
                Some(tr("The network turned data down. Restart the radio to ask again").into())
            }
            (true, Data::Off) => Some(tr("When the phone is on a network").into()),
        };
        let data = self.row(
            "data",
            Some(Icon::Sim),
            "Mobile data",
            data_detail,
            (false, true),
        );
        let data = self.live(
            data.child(self.toggle(enabled)),
            live,
            cx,
            move |this, _, cx| this.set_mobile_data(!enabled, cx),
        );
        let mut parts = vec![
            island(&self.look)
                .child(status)
                .children(unlock)
                .child(self.separator(SEPARATOR))
                .child(data),
        ];

        match state.sims.len() {
            // A dmail that runs one SIM and does not say which there are.
            0 => {
                parts.push(self.chip_row("SIM"));
                let slot = state.sim_slot;
                parts.push(island(&self.look).child(self.purpose_row(
                    &MAIN,
                    slot,
                    "SIM used",
                    (true, true),
                    live,
                    cx,
                )));
            }
            // One SIM is what everything above is about.
            1 => {}
            _ => {
                parts.push(self.chip_row("SIM cards"));
                parts.push(self.sims_island(live, cx));
                if state.sims.iter().all(Sim::used) {
                    let slots = [state.sim_slot, state.call_slot, state.message_slot];
                    let rows = PURPOSES.into_iter().zip(slots);
                    parts.push(self.rows_island(rows, SEPARATOR, |(purpose, slot), ends| {
                        self.purpose_row(purpose, slot, purpose.title, ends, live, cx)
                    }));
                }
            }
        }
        if !state.preferred_mode.is_empty() {
            let mode_index = preferred_mode_index(&state.preferred_mode);
            let mode_row = self
                .row(
                    "preferred-network",
                    Some(Icon::Network),
                    "Preferred network",
                    Some("Which networks the phone may use".into()),
                    (true, true),
                )
                .child(self.value(say(NETWORK_MODES[mode_index].1).to_string()))
                .child(self.chevron());
            parts.push(island(&self.look).child(self.live(
                mode_row,
                live,
                cx,
                move |this, _, cx| {
                    this.show(
                        Dialog::Pick {
                            title: "Preferred network".into(),
                            options: NETWORK_MODES
                                .iter()
                                .map(|&(_, label)| label.into())
                                .collect(),
                            picked: mode_index,
                            pick: Rc::new(|this, option, _, cx| {
                                if let Some(&(value, _)) = NETWORK_MODES.get(option) {
                                    this.pick_preferred_mode(value, cx);
                                }
                            }),
                        },
                        cx,
                    )
                },
            )));
        }

        let mut network: Vec<Info> = Vec::new();
        if state.modem == Modem::Registered {
            if let Some(technology) = mobile::technology(&state.technology) {
                network.push(Info::Value("Network type", technology));
            }
            network.push(Info::Value(
                "Signal",
                format!("{} · {}%", say(wifi::quality(state.signal)), state.signal),
            ));
            network.push(Info::Value(
                "Roaming",
                tr(if state.roaming { "Yes" } else { "No" }).to_owned(),
            ));
            let volte = match state.ims.as_str() {
                "registered" => Some("Working"),
                "registering" => Some("Starting…"),
                "off" => Some("Off"),
                _ => None,
            };
            if let Some(volte) = volte {
                network.push(Info::Value("VoLTE", tr(volte).to_owned()));
            }
            network.push(Info::Value(
                "Packet service",
                tr(if state.attached {
                    "Attached"
                } else {
                    "Not attached"
                })
                .to_owned(),
            ));
        }
        if state.last_reject.1 > 0 {
            network.push(Info::Detail(
                "Last refusal",
                format!(
                    "{} · {}",
                    self.when(state.last_reject.1),
                    state.last_reject.0
                ),
            ));
        }
        if !network.is_empty() {
            parts.push(self.chip_row("Network"));
            parts.push(self.info_island(network));
        }

        let mut session: Vec<Info> = Vec::new();
        if state.data == Data::Connected {
            session.push(Info::Value("APN", state.apn.clone()));
            session.push(Info::Value("Address", state.address.clone()));
            if !state.dns.is_empty() {
                session.push(Info::Value("DNS", state.dns.join(", ")));
            }
            if state.mtu > 0 {
                session.push(Info::Value("MTU", state.mtu.to_string()));
            }
            session.push(Info::Value("Data link", state.interface.clone()));
            if state.since > 0 {
                let up = (clock::seconds_now() - state.since).max(0) as u64;
                session.push(Info::Value(
                    "Connected for",
                    about::up_time(Duration::from_secs(up)),
                ));
            }
            if let Some((received, sent)) = mobile.traffic {
                session.push(Info::Value(
                    "Received and sent",
                    format!("{} · {}", about::bytes(received), about::bytes(sent)),
                ));
            }
        } else if enabled && !state.apn.is_empty() {
            session.push(Info::Value("APN", state.apn.clone()));
        }
        if enabled {
            session.push(Info::Value(
                "Drops since dmail started",
                state.drops.to_string(),
            ));
        }
        if state.last_failure.1 > 0 {
            session.push(Info::Detail(
                "Last drop",
                format!(
                    "{} · {}",
                    self.when(state.last_failure.1),
                    state.last_failure.0
                ),
            ));
        }
        if !session.is_empty() {
            parts.push(self.chip_row("Mobile data"));
            parts.push(self.info_island(session));
        }

        parts.push(self.chip_row("If the network goes away"));
        parts.push(self.recovery_island(live, cx));
        parts
    }

    /// Each SIM in the phone with the switch that uses it or not, and what
    /// unlocks one that waits for its PIN, but for the main one, which the
    /// page's top has.
    fn sims_island(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let state = &self.mobile.state;
        let count = state.sims.len();
        let mut sims = island(&self.look);
        for (ix, sim) in state.sims.iter().enumerate() {
            let (slot, used) = (sim.slot, sim.used());
            let locked =
                sim.modem == Modem::Locked && sim.pin_retries > 0 && slot != state.sim_slot;
            let row = self
                .row(
                    ("sim", usize::from(slot)),
                    Some(Icon::Sim),
                    slot_name(slot),
                    Some(sim_line(sim).into()),
                    (ix == 0, ix + 1 == count && !locked),
                )
                .child(self.toggle(used));
            sims = sims
                .when(ix > 0, |island| island.child(self.separator(SEPARATOR)))
                .child(self.live(row, live, cx, move |this, _, cx| {
                    this.set_sim_used(slot, !used, cx)
                }))
                .children(locked.then(|| self.unlock_button("unlock-other", slot, live, cx)));
        }
        sims
    }

    /// Asks for the PIN of the SIM in `slot`, under the row that says it is
    /// locked.
    fn unlock_button(&self, id: &'static str, slot: u8, live: bool, cx: &mut Context<Self>) -> Div {
        let ask = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.ask_pin(slot, None, window, cx)
        };
        let unlock = self.button(id, "Unlock", Fill::Accent, live, cx, ask);
        self.buttons([unlock]).px(px(ROW_PAD)).pb(px(ROW_PAD))
    }

    /// The SIM something goes over, by name; opens the choice.
    fn purpose_row(
        &self,
        purpose: &'static Purpose,
        slot: u8,
        title: &'static str,
        ends: (bool, bool),
        live: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let row = self
            .row(purpose.id, Some(Icon::Sim), title, None, ends)
            .child(self.value(slot_name(slot)))
            .child(self.chevron());
        self.live(row, live, cx, move |this, _, cx| {
            this.show(
                Dialog::Pick {
                    title: title.into(),
                    options: SLOTS.iter().map(|&slot| slot.into()).collect(),
                    picked: usize::from(slot.clamp(1, 2) - 1),
                    pick: Rc::new(move |this, option, _, cx| {
                        this.choose_sim(purpose, option as u8 + 1, cx)
                    }),
                },
                cx,
            )
        })
    }

    /// The recovery steps, one row each; while one runs, none can start.
    fn recovery_island(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let state = &self.mobile.state;
        let busy = self.mobile.busy;
        self.rows_island(STEPS.iter(), 0., |step, ends| {
            let possible = match step.id {
                "reconnect" => state.data_enabled && state.modem != Modem::Failed,
                "restart-radio" => !matches!(state.modem, Modem::Failed | Modem::Starting),
                _ => true,
            };
            let detail = match busy {
                Some(doing) if doing == step.doing => tr(doing),
                _ => tr(step.does),
            };
            let row = self.row(step.id, None, step.title, Some(detail.into()), ends);
            if !possible || busy.is_some() {
                return row.opacity(0.5);
            }
            self.live(row, live, cx, move |this, _, cx| this.recover(step, cx))
        })
    }

    /// Runs one recovery step; dmail's answer ends it, a refusal says why.
    fn recover(&mut self, step: &'static Step, cx: &mut Context<Self>) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        self.mobile.busy = Some(step.doing);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = (step.run)(link).await;
            let _ = this.update(cx, |view, cx| {
                view.mobile.busy = None;
                if let Err(refusal) = done {
                    view.note(fill(step.failed, &[("why", &say(said(&refusal)))]), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rows of what dmail reports: a value at the end, or a longer line
    /// under the title.
    pub(super) fn info_island(&self, rows: Vec<Info>) -> Div {
        self.rows_island(rows.into_iter(), 0., |info, ends| match info {
            Info::Value(title, value) => self
                .row(title, None, title, None, ends)
                .child(self.value(value)),
            Info::Detail(title, detail) => self.row(title, None, title, Some(detail.into()), ends),
        })
    }

    /// When something happened: the time today, the date and time before.
    pub(super) fn when(&self, unix: i64) -> String {
        let twenty_four = catalog::find("time.24").is_some_and(|item| self.on(item));
        let then = clock::local(unix as libc::time_t);
        let time = clock::time_text(&then, twenty_four);
        if clock::date_text(&then) == clock::date_text(&clock::now()) {
            time
        } else {
            format!("{} {time}", clock::date_text(&then))
        }
    }

    /// Reads the data link's traffic every two seconds while the page
    /// shows, which also moves its times on.
    pub(super) fn follow_traffic(&mut self, cx: &mut Context<Self>) {
        if !self.screen.shows_mobile() {
            self.reading_mobile = None;
            return;
        }
        if self.reading_mobile.is_some() {
            return;
        }
        self.reading_mobile = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TRAFFIC_EVERY).await;
                let taken = this.update(cx, |view, cx| {
                    let mobile = &mut view.mobile;
                    mobile.traffic = mobile::traffic(&mobile.state.interface);
                    cx.notify();
                });
                if taken.is_err() {
                    return;
                }
            }
        }));
    }

    /// Mobile network's line under its title on the home screen.
    pub(super) fn mobile_summary(&self) -> Option<SharedString> {
        let mobile = &self.mobile;
        let state = &mobile.state;
        if !mobile.read {
            return None;
        }
        if mobile.link.is_none() {
            return Some("Not available".into());
        }
        Some(match state.modem {
            Modem::Off | Modem::Starting | Modem::Disabled => "Starting…".into(),
            Modem::Failed => "The modem stopped".into(),
            Modem::NoSim => "No SIM card".into(),
            Modem::Locked => "SIM locked".into(),
            Modem::Searching => "Looking for a network…".into(),
            Modem::Registered => match mobile::technology(&state.technology) {
                Some(technology) => format!("{} · {}", state.operator, say(technology)).into(),
                None => state.operator.clone().into(),
            },
        })
    }

    /// Turns mobile data on or off; the switch moves at once, and back if
    /// dmail says no.
    fn set_mobile_data(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        self.mobile.state.data_enabled = on;
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(refusal) = link.set_data(on).await {
                let _ = this.update(cx, |view, cx| {
                    view.mobile.state.data_enabled = !on;
                    let failed = if on {
                        "Could not turn mobile data on: {why}"
                    } else {
                        "Could not turn mobile data off: {why}"
                    };
                    view.note(fill(failed, &[("why", &say(said(&refusal)))]), cx);
                });
            }
        })
        .detach();
    }

    /// Takes the SIM in `slot` for `purpose`; back to the one before if dmail
    /// says no.
    fn choose_sim(&mut self, purpose: &'static Purpose, slot: u8, cx: &mut Context<Self>) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        let chosen = (purpose.slot)(&mut self.mobile.state);
        if *chosen == slot {
            return;
        }
        let before = std::mem::replace(chosen, slot);
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(refusal) = (purpose.choose)(link, slot).await {
                let _ = this.update(cx, |view, cx| {
                    *(purpose.slot)(&mut view.mobile.state) = before;
                    view.sim_refused(&refusal, cx);
                });
            }
        })
        .detach();
    }

    /// Without VoLTE a call needs 2G or 3G: 4G only asks first then.
    fn pick_preferred_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        if mode != "4g-only" || self.mobile.state.ims == "registered" {
            return self.set_preferred_mode(mode, cx);
        }
        self.show(
            Dialog::Confirm {
                title: "Use 4G only?".into(),
                consequence: "VoLTE is not working on this phone now. On 4G only \
                              it cannot make or receive calls."
                    .into(),
                action: "Use 4G only",
                confirm: Rc::new(move |this, _, cx| this.set_preferred_mode(mode, cx)),
            },
            cx,
        );
    }

    fn set_preferred_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        if self.mobile.state.preferred_mode == mode {
            return;
        }
        let before = self.mobile.state.preferred_mode.clone();
        self.mobile.state.preferred_mode = mode.into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(refusal) = link.set_preferred_mode(mode).await {
                let _ = this.update(cx, |view, cx| {
                    view.mobile.state.preferred_mode = before;
                    view.note(
                        fill(
                            "Could not change the network mode: {why}",
                            &[("why", &say(said(&refusal)))],
                        ),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    /// Uses the SIM in `slot` or not; the switch moves at once, and back if
    /// dmail says no.
    fn set_sim_used(&mut self, slot: u8, used: bool, cx: &mut Context<Self>) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        let show = move |state: &mut mobile::State, modem: Modem| {
            let sim = state.sims.iter_mut().find(|sim| sim.slot == slot);
            sim.map(|sim| std::mem::replace(&mut sim.modem, modem))
        };
        let now = if used {
            Modem::Starting
        } else {
            Modem::Disabled
        };
        let Some(before) = show(&mut self.mobile.state, now) else {
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(refusal) = link.set_sim_used(slot, used).await {
                let _ = this.update(cx, |view, cx| {
                    show(&mut view.mobile.state, before);
                    view.sim_refused(&refusal, cx);
                });
            }
        })
        .detach();
    }

    fn sim_refused(&mut self, refusal: &Refusal, cx: &mut Context<Self>) {
        let why = say(said(refusal));
        self.note(
            fill("Could not change the SIM: {why}", &[("why", &why)]),
            cx,
        );
    }

    /// Unlocks the SIM in `slot` with `pin`. A wrong PIN asks again, with the
    /// tries left.
    pub(super) fn unlock(
        &mut self,
        slot: u8,
        pin: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.mobile.link.clone() else {
            return;
        };
        let other = (slot != self.mobile.state.sim_slot).then_some(slot);
        self.dismiss(window, cx);
        self._unlocking = cx.spawn_in(window, async move |this, cx| {
            let unlocked = link.unlock(other, pin).await;
            let _ = this.update_in(cx, |view, window, cx| match unlocked {
                Ok(()) => {}
                Err(Refusal::WrongPin) => view.ask_pin(slot, Some("Wrong PIN"), window, cx),
                Err(refusal) => view.note(
                    fill("Could not unlock: {why}", &[("why", &say(said(&refusal)))]),
                    cx,
                ),
            });
        });
    }
}

/// One row of what dmail reports.
pub(super) enum Info {
    Value(&'static str, String),
    Detail(&'static str, String),
}

/// What a refusal says in a note.
fn said(refusal: &Refusal) -> &str {
    match refusal {
        Refusal::WrongPin => "wrong PIN",
        Refusal::Other(said) => said,
    }
}

pub(super) fn slot_name(slot: u8) -> &'static str {
    SLOTS[usize::from(slot.clamp(1, 2) - 1)]
}

fn preferred_mode_index(mode: &str) -> usize {
    NETWORK_MODES
        .iter()
        .position(|&(value, _)| value == mode)
        .unwrap_or(0)
}

/// PIN tries left, as said under the lock.
pub(super) fn tries(left: u32) -> String {
    match left {
        1 => tr("1 try left before the SIM blocks").to_owned(),
        left => fill("{count} tries left", &[("count", &left.to_string())]),
    }
}

/// Where a SIM is, as its row says it: its network, or why it has none, and
/// its number.
fn sim_line(sim: &Sim) -> String {
    let mut line: Vec<String> = Vec::new();
    match sim.modem {
        Modem::Disabled => line.push(tr("Off").to_owned()),
        Modem::NoSim => line.push(tr("No SIM card").to_owned()),
        Modem::Locked if sim.pin_retries == 0 => line.push(tr("The SIM is blocked").to_owned()),
        Modem::Locked => {
            line.push(tr("SIM locked").to_owned());
            line.push(tries(sim.pin_retries));
        }
        Modem::Searching => line.push(tr("Looking for a network…").to_owned()),
        Modem::Registered => {
            line.push(sim.operator.clone());
            line.push(network_line(&sim.technology, sim.signal, sim.roaming));
        }
        Modem::Off | Modem::Starting => line.push(tr("Starting…").to_owned()),
        Modem::Failed => line.push(tr("The modem stopped").to_owned()),
    }
    line.push(sim.number.clone());
    line.retain(|part| !part.is_empty());
    line.join(" · ")
}

/// The network's type, signal and roaming, as one line.
fn network_line(technology: &str, signal: u8, roaming: bool) -> String {
    let mut line: Vec<String> = Vec::new();
    line.extend(mobile::technology(technology));
    line.push(say(wifi::quality(signal)).to_string());
    if roaming {
        line.push(tr("Roaming").to_owned());
    }
    line.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_mode_maps_dmail_values() {
        assert_eq!(preferred_mode_index("5g"), 0);
        assert_eq!(preferred_mode_index("4g"), 1);
        assert_eq!(preferred_mode_index("4g-only"), 2);
        assert_eq!(preferred_mode_index("unknown"), 0);
    }

    #[test]
    fn a_sim_says_where_it_is() {
        let sim = |modem| Sim {
            slot: 2,
            modem,
            technology: "4g".into(),
            signal: 80,
            operator: "Example".into(),
            pin_retries: 3,
            ..Sim::default()
        };
        let line = sim_line(&sim(Modem::Registered));
        assert!(line.starts_with("Example · 4G · "), "{line}");
        assert_eq!(sim_line(&sim(Modem::Disabled)), "Off");
        assert_eq!(sim_line(&sim(Modem::Locked)), "SIM locked · 3 tries left");
        let numbered = Sim {
            number: "+447700900123".into(),
            ..sim(Modem::Searching)
        };
        assert_eq!(
            sim_line(&numbered),
            "Looking for a network… · +447700900123"
        );
    }
}
