//! The sheet that writes a kernel or a startup: what it writes and what it
//! risks before anything runs, the sign-in, the stages of phonewave-boot,
//! and the restart that starts it. Its own entity, as the change sheet is,
//! so the progress redraws the sheet alone (denial-apps AGENTS.md, rule 4).

use std::rc::Rc;

use denial_look::mobile::GESTURE_INSET;
use denial_look::words::{fill, tr};
use denial_look::{INSET, Look};
use denial_look_gpui::{Icon, control_fill, icon, solid};
use denial_packages::Packages1Proxy;
use gpui::{
    Context, Div, EventEmitter, FontWeight, Stateful, Task, Window, div, prelude::*, px, relative,
};

use super::device::{BOOT, Write};
use super::parts::{Face, Fill, ICON, button, secondary};
use super::sheet::{Closed, Motion};
use crate::service::{self, Event};

/// What the sheet writes, as the device page knew it when it was asked.
pub struct Order {
    /// "boot" or "init_boot".
    pub part: String,
    pub write: Write,
    /// The release as people read it, or the kept image's.
    pub title: String,
    /// The phone's bootloader writes boot images: the way back from an
    /// update that never starts.
    pub bootloader: bool,
}

enum State {
    Asking(Option<&'static str>),
    SigningIn,
    Running {
        stage: String,
        percent: u32,
    },
    /// Written; with what logind said when the restart it was asked for
    /// did not happen.
    Done(Option<String>),
    Failed(String),
    /// Asked logind to restart; the screen goes dark next.
    Restarting,
}

pub struct Flash {
    pub look: Rc<Look>,
    proxy: Packages1Proxy<'static>,
    order: Order,
    state: State,
    /// Another change runs.
    busy: bool,
    motion: Motion,
    _task: Task<()>,
}

impl EventEmitter<Closed> for Flash {}

impl Flash {
    pub fn new(look: Rc<Look>, proxy: Packages1Proxy<'static>, order: Order, busy: bool) -> Self {
        Flash {
            look,
            proxy,
            order,
            state: State::Asking(None),
            busy,
            motion: Motion::new(),
            _task: Task::ready(()),
        }
    }

    /// The write is ours and runs: the sheet stays until it ends.
    fn ours(&self) -> bool {
        matches!(
            self.state,
            State::SigningIn | State::Running { .. } | State::Restarting
        )
    }

    pub fn closable(&self) -> bool {
        !self.ours()
    }

    pub fn take(&mut self, event: &Event, cx: &mut Context<Self>) {
        match event {
            Event::Busy(busy) => {
                if self.busy == *busy {
                    return;
                }
                self.busy = *busy;
            }
            Event::Progress {
                stage,
                package,
                percent,
                ..
            } if self.ours() && *package == self.order.part => {
                self.state = State::Running {
                    stage: stage.clone(),
                    percent: *percent,
                };
            }
            Event::Finished { ok, text, changed }
                if self.ours() && changed.iter().all(|part| *part == self.order.part) =>
            {
                self.state = if *ok {
                    State::Done(None)
                } else {
                    State::Failed(text.clone())
                };
            }
            _ => return,
        }
        cx.notify();
    }

    /// Writes it: Polkit asks for the password first.
    fn write(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Asking(_)) {
            return;
        }
        let proxy = self.proxy.clone();
        let part = self.order.part.clone();
        let write = self.order.write.clone();
        self.state = State::SigningIn;
        self._task = cx.spawn(async move |this, cx| {
            let started = match &write {
                Write::Release(release) => service::boot_flash(&proxy, &part, release).await,
                Write::Back => service::boot_restore(&proxy, &part).await,
            };
            let _ = this.update(cx, |flash, cx| {
                match started {
                    Ok(()) => {
                        if matches!(flash.state, State::SigningIn) {
                            flash.state = State::Running {
                                stage: if matches!(write, Write::Back) {
                                    "write".into()
                                } else {
                                    "download".into()
                                },
                                percent: 0,
                            };
                        }
                    }
                    Err(error) if service::refused(&error) => {
                        flash.state = State::Asking(Some("Not signed in. Nothing changed."));
                    }
                    Err(error) => flash.state = State::Failed(service::said(&error)),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.state = State::Restarting;
        self._task = cx.spawn(async move |this, cx| {
            if let Err(error) = service::restart().await {
                let _ = this.update(cx, |flash, cx| {
                    flash.state = State::Done(Some(fill(
                        "The phone did not restart: {error}",
                        &[("error", &service::said(&error))],
                    )));
                    cx.notify();
                });
            }
        });
        cx.notify();
    }

    /// Slides the sheet away; `Closed` follows once it is gone.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.motion.close(&self.look) {
            cx.emit(Closed);
        } else {
            cx.notify();
        }
    }

    /// What writing it risks, and the way back, before anything runs.
    fn risks(&self) -> Vec<&'static str> {
        let order = &self.order;
        let mut lines = Vec::new();
        if order.write == Write::Back {
            lines.push(if order.part == BOOT {
                "The phone goes back to the kernel it had before the last update, with the next restart."
            } else {
                "The phone goes back to the startup it had before the last update, with the next restart."
            });
            return lines;
        }
        lines.push(if order.part == BOOT {
            "The new kernel starts with the next restart. The one the phone runs now is kept, and Packages can put it back."
        } else {
            "The startup runs before everything else: the boot animation, the rescue and the start of the system. The one the phone runs now is kept."
        });
        lines.push(
            "If it does not start Denial three times in a row, the phone puts the kept one back by itself.",
        );
        lines.push(if order.bootloader {
            "If it does not start at all, the bootloader's fastboot brings the phone back."
        } else {
            "This phone's bootloader cannot write boot images: if the update does not start at all, only EDL brings the phone back. Keep a computer with the stock images at hand."
        });
        lines
    }
}

/// What a stage of phonewave-boot is called.
fn stage_line(stage: &str) -> &'static str {
    match stage {
        "download" => tr("Downloading"),
        "verify" => tr("Checking the download"),
        "save" => tr("Keeping the current version"),
        "write" => tr("Writing the image"),
        "check" => tr("Reading it back"),
        _ => tr("Working"),
    }
}

impl Render for Flash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look.clone();
        let closable = self.closable();
        let order = &self.order;
        let heading = match order.write {
            Write::Back if order.part == BOOT => tr("Put back the previous kernel").to_owned(),
            Write::Back => tr("Put back the previous startup").to_owned(),
            Write::Release(_) => order.title.clone(),
        };
        let mut body = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(18.))
            .pt(px(18.))
            .pb(px(14. + GESTURE_INSET))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(heading),
            );
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        let text = |line: String| div().text_color(secondary(&look)).child(line);
        match &self.state {
            State::Asking(_) | State::SigningIn => {
                let note = match &self.state {
                    State::Asking(note) => *note,
                    _ => None,
                };
                body = body
                    .children(
                        note.map(|note| {
                            div().text_color(solid(look.palette.error)).child(tr(note))
                        }),
                    )
                    .children(
                        self.risks()
                            .into_iter()
                            .map(|line| text(tr(line).to_owned())),
                    );
                if matches!(self.state, State::SigningIn) {
                    body = body.child(text(tr("Waiting for your password").to_owned()));
                } else {
                    let label = match order.write {
                        Write::Back => tr("Go back"),
                        Write::Release(_) => tr("Install"),
                    };
                    buttons.push(button(
                        &look,
                        "write",
                        Face::Label(label),
                        Fill::Accent,
                        !self.busy,
                        cx,
                        |flash, _, cx| flash.write(cx),
                    ));
                }
            }
            State::Running { stage, percent } => {
                body = body
                    .child(div().truncate().child(stage_line(stage)))
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(control_fill(&look))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((*percent).min(100) as f32 / 100.0))
                                    .rounded_full()
                                    .bg(solid(look.accent)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(secondary(&look))
                            .child(tr("Keep the phone on until it is written")),
                    );
            }
            State::Done(restart) => {
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(
                                Icon::Delivered,
                                px(ICON),
                                solid(look.palette.foreground),
                            ))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Written"))),
                    )
                    .child(text(
                        tr("It starts with the next restart. Packages shows here whether it stayed.")
                            .to_owned(),
                    ))
                    .children(restart.clone().map(|error| {
                        div().text_color(solid(look.palette.error)).child(error)
                    }));
                buttons.push(button(
                    &look,
                    "restart",
                    Face::Label(tr("Restart now")),
                    Fill::Accent,
                    true,
                    cx,
                    |flash, _, cx| flash.restart(cx),
                ));
            }
            State::Failed(error) => {
                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon(Icon::Alert, px(ICON), solid(look.palette.error)))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(
                                match order.write {
                                    Write::Back => tr("Going back failed"),
                                    Write::Release(_) => tr("The update failed"),
                                },
                            )),
                    )
                    .child(text(error.clone()));
            }
            State::Restarting => {
                body = body.child(text(tr("Restarting").to_owned()));
            }
        }
        if closable {
            let label = match self.state {
                State::Done(_) => tr("Later"),
                State::Failed(_) => tr("Close"),
                _ => tr("Cancel"),
            };
            buttons.insert(
                0,
                button(
                    &look,
                    "close",
                    Face::Label(label),
                    Fill::Control,
                    true,
                    cx,
                    |flash, _, cx| flash.close(cx),
                ),
            );
        }
        if !buttons.is_empty() {
            body = body.child(
                div()
                    .pt(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(INSET))
                    .children(buttons),
            );
        }
        self.motion
            .frame(&look, body, true, closable, window, cx, |flash, cx| {
                flash.close(cx)
            })
    }
}
