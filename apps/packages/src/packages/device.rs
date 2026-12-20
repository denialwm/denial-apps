//! The phone's own section: its kernel and its startup (the init_boot, the
//! early userspace every phone shares), which Phonewave's phonewave-boot
//! writes through the service. A row of the Updates tab opens its page:
//! what the phone runs, the update, what is kept to go back to, the older
//! releases, and how to install from the bootloader on a phone whose
//! running system cannot write them. Nothing is written without the sheet
//! asking first (`flash.rs`).

use denial_look::words::{fill, tr};
use denial_look::{INSET, Look};
use denial_look_gpui::{Icon, Item, Segment, control_fill, control_radius, icon, island, solid};
use denial_packages::{BootPart, BootRelease};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};

use super::parts::{
    Face, Fill, ICON, ROW_TILE, button, group_label, pressable, secondary, size, trailing,
    two_lines,
};
use super::{DeviceItem, Packages, Page};

pub const BOOT: &str = "boot";

/// What the sheet writes: a release of the list, or the kept image back.
#[derive(Clone, PartialEq, Eq)]
pub enum Write {
    Release(String),
    Back,
}

/// A release as people read it: Linux and its version for a kernel, the
/// day for a startup.
pub fn release_title(part: &str, release: &BootRelease) -> String {
    if part == BOOT {
        fill(
            "Linux {version}",
            &[("version", short_kernel(&release.version))],
        )
    } else {
        fill("Startup of {date}", &[("date", &release.date)])
    }
}

/// 7.3.7 of 7.3.7-devices578-nx809j.
pub fn short_kernel(release: &str) -> &str {
    release.split('-').next().unwrap_or(release)
}

/// boot-578 reads as build 578.
fn build(id: &str) -> String {
    fill(
        "Build {id}",
        &[("id", id.strip_prefix("boot-").unwrap_or(id))],
    )
}

pub fn part_name(part: &str) -> &'static str {
    if part == BOOT { "Kernel" } else { "Startup" }
}

impl Packages {
    /// Whether the phone has a device section: phonewave-boot answered.
    pub(super) fn has_device(&self) -> bool {
        !self.boot.device.is_empty()
    }

    /// The Updates tab's row for the phone, under the summary.
    pub(super) fn device_row(&self, cx: &mut Context<Self>) -> Item {
        let look = self.look.clone();
        let row = pressable(&look, "device", true)
            .on_click(cx.listener(|this, _, _, cx| this.show(Page::Device, cx)))
            .child(phone_tile(&look, ROW_TILE))
            .child(two_lines(
                &look,
                self.boot.model.clone(),
                self.device_line.clone(),
            ))
            .children((self.boot_waiting > 0).then(|| trailing(&look, tr("Update"))))
            .child(icon(Icon::Chevron, px(ICON), secondary(&look)));
        Item::row(
            Segment::ALONE,
            None,
            div().child(group_label(&look, tr("This phone"))).child(row),
        )
    }

    pub(super) fn device_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(&self.lists.device, bottom, cx, |this, ix, _, cx| {
            let Some(&item) = this.device_items.get(ix) else {
                return Item::None;
            };
            match item {
                DeviceItem::Head => Item::apart(this.device_head()),
                DeviceItem::Notice => match this.device_notice() {
                    Some(notice) => Item::apart(notice),
                    None => Item::None,
                },
                DeviceItem::Part(at) => match this.boot.parts.get(at) {
                    Some(part) => Item::apart(this.part_island(part, cx)),
                    None => Item::None,
                },
                DeviceItem::Bootloader => Item::apart(this.bootloader_island()),
            }
        })
    }

    /// The phone: its name, the kernel it runs, and the list's state.
    fn device_head(&self) -> Div {
        let look = self.look.clone();
        let boot = &self.boot;
        let mut lines = vec![fill(
            "Linux {version} · built {date}",
            &[
                ("version", short_kernel(&boot.kernel)),
                ("date", &boot.built),
            ],
        )];
        let slot = boot.slot.trim_start_matches('_');
        lines.push(if slot.is_empty() {
            boot.device.clone()
        } else {
            fill(
                "{device} · slot {slot}",
                &[("device", &boot.device), ("slot", slot)],
            )
        });
        let status = if self.boot_checking {
            Some(tr("Checking for updates").to_owned())
        } else if let Some(error) = &self.boot_error {
            Some(error.clone())
        } else if boot.writes.is_empty() {
            Some(tr("Denial publishes no kernel for this phone yet").to_owned())
        } else {
            None
        };
        island(&look)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .px(px(16.))
            .pt(px(20.))
            .pb(px(18.))
            .child(phone_tile(&look, 72.))
            .child(
                div()
                    .pt(px(8.))
                    .text_size(px(22.))
                    .font_weight(FontWeight::BOLD)
                    .child(boot.model.clone()),
            )
            .children(lines.into_iter().map(|line| {
                div()
                    .text_size(px(14.))
                    .text_color(secondary(&look))
                    .child(line)
            }))
            .children(status.map(|status| {
                div()
                    .pt(px(6.))
                    .text_size(px(14.))
                    .text_color(secondary(&look))
                    .child(status)
            }))
    }

    /// An update on trial, or one the phone put back by itself.
    fn device_notice(&self) -> Option<Div> {
        let boot = &self.boot;
        let look = self.look.clone();
        let (glyph, title, body): (Icon, &str, &str) = if boot.restore_failed {
            (
                Icon::Alert,
                "The update did not start",
                "It did not start Denial three times, and nothing was kept to go back to. Install an older release below.",
            )
        } else if !boot.restored.is_empty() {
            (
                Icon::Alert,
                "The update was put back",
                if boot.restored == BOOT {
                    "The kernel update did not start Denial three times, so the phone went back to the kernel it had before."
                } else {
                    "The startup update did not start Denial three times, so the phone went back to the startup it had before."
                },
            )
        } else if !boot.trial.is_empty() {
            (
                Icon::Info,
                "Not kept yet",
                "The update stays once Denial has run on it for a minute after a restart. If it does not start Denial three times, the phone goes back by itself.",
            )
        } else {
            return None;
        };
        Some(
            island(&look)
                .flex()
                .items_start()
                .gap(px(12.))
                .px(px(16.))
                .py(px(14.))
                .child(icon(glyph, px(ICON), solid(look.palette.foreground)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(secondary(&look))
                                .child(tr(body)),
                        ),
                ),
        )
    }

    /// One partition: what it holds, its update, what is kept to go back
    /// to and the other releases, each with what writes it.
    fn part_island(&self, part: &BootPart, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let boot = &self.boot;
        let writable = boot.writes == "running" && !self.busy && self.proxy().is_some();
        let fresh = writable && boot.trial.is_empty();
        let mut rows: Vec<Div> = Vec::new();

        let installed = part.release(&part.installed);
        let (title, line) = match installed {
            Some(release) => (
                release_title(&part.name, release),
                format!(
                    "{} · {} · {}",
                    tr("Installed"),
                    build_or_day(&part.name, release),
                    release.date
                ),
            ),
            None if part.name == BOOT => (
                fill(
                    "Linux {version}",
                    &[("version", short_kernel(&boot.kernel))],
                ),
                format!("{} · {}", tr("Installed"), tr("Not a published build")),
            ),
            None => (
                tr("Startup").to_owned(),
                format!("{} · {}", tr("Installed"), tr("Not a published build")),
            ),
        };
        rows.push(release_row(&look, title, line, None, None));

        if let Some(release) = part.release(&part.update) {
            let name = part.name.clone();
            let id = release.id.clone();
            rows.push(release_row(
                &look,
                release_title(&part.name, release),
                format!(
                    "{} · {} · {}",
                    tr("New"),
                    release.date,
                    size(release.download)
                ),
                (!release.note.is_empty()).then(|| release.note.clone()),
                (boot.writes == "running").then(|| {
                    button(
                        &look,
                        SharedString::from(format!("update-{name}")),
                        Face::Label(tr("Update")),
                        Fill::Accent,
                        fresh,
                        cx,
                        move |this, _, cx| this.ask_flash(&name, Write::Release(id.clone()), cx),
                    )
                }),
            ));
        }

        if part.kept {
            let name = part.name.clone();
            let line = part
                .release(&part.previous)
                .map(|release| format!("{} · {}", release_title(&part.name, release), release.date))
                .unwrap_or_else(|| tr("An earlier build").to_owned());
            rows.push(release_row(
                &look,
                tr("Previous version").to_owned(),
                line,
                None,
                (boot.writes == "running").then(|| {
                    button(
                        &look,
                        SharedString::from(format!("back-{name}")),
                        Face::Label(tr("Go back")),
                        Fill::Control,
                        writable,
                        cx,
                        move |this, _, cx| this.ask_flash(&name, Write::Back, cx),
                    )
                }),
            ));
        }

        let others: Vec<&BootRelease> = part
            .releases
            .iter()
            .filter(|release| release.id != part.installed && release.id != part.update)
            .collect();
        if !others.is_empty() {
            rows.push(
                div()
                    .px(px(16.))
                    .pt(px(10.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(secondary(&look))
                    .child(tr("Other releases")),
            );
        }
        for release in others {
            let name = part.name.clone();
            let id = release.id.clone();
            rows.push(release_row(
                &look,
                release_title(&part.name, release),
                format!(
                    "{} · {} · {}",
                    build_or_day(&part.name, release),
                    release.date,
                    size(release.download)
                ),
                (!release.note.is_empty()).then(|| release.note.clone()),
                (boot.writes == "running").then(|| {
                    button(
                        &look,
                        SharedString::from(format!("install-{name}-{id}")),
                        Face::Label(tr("Install")),
                        Fill::Control,
                        fresh,
                        cx,
                        move |this, _, cx| this.ask_flash(&name, Write::Release(id.clone()), cx),
                    )
                }),
            ));
        }

        let about = if part.name == BOOT {
            "What runs the hardware: drivers, firmware and the kernel's own settings"
        } else {
            "The boot animation, the rescue and what starts the system"
        };
        island(&look)
            .flex()
            .flex_col()
            .pb(px(8.))
            .child(group_label(&look, tr(part_name(&part.name))))
            .child(
                div()
                    .px(px(16.))
                    .pb(px(4.))
                    .text_size(px(13.))
                    .text_color(secondary(&look))
                    .child(tr(about)),
            )
            .children(rows)
    }

    /// How to write a kernel on a phone whose running system cannot.
    fn bootloader_island(&self) -> Div {
        let look = self.look.clone();
        let boot = &self.boot;
        let command = format!("fastboot flash boot{} boot.img", boot.slot);
        island(&look)
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(16.))
            .py(px(14.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Install from the bootloader")),
            )
            .child(div().text_size(px(14.)).text_color(secondary(&look)).child(fill(
                "This phone takes a new kernel only from its bootloader. Download the boot image from packages.denialwm.org/images/boot/{device}, start the phone in its bootloader, and on a computer run:",
                &[("device", &boot.device)],
            )))
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(control_radius(&look))
                    .bg(control_fill(&look))
                    .font_family("monospace")
                    .text_size(px(14.))
                    .child(command),
            )
    }

    /// The device page's items and the Updates tab's row, worked out when
    /// the status changes.
    pub(super) fn restock_device(&mut self) {
        let mut items = vec![DeviceItem::Head];
        let boot = &self.boot;
        let updates: Vec<&BootPart> = boot.updates().collect();
        self.boot_waiting = updates.len();
        self.device_line = if !boot.restored.is_empty() {
            tr("The last update was put back").to_owned()
        } else if !boot.trial.is_empty() {
            tr("Kept once Denial runs after a restart").to_owned()
        } else if updates.len() > 1 {
            tr("Kernel and startup updates").to_owned()
        } else if let Some(part) = updates.first() {
            match part.release(&part.update) {
                Some(release) if part.name == BOOT => fill(
                    "{release} is ready",
                    &[("release", &release_title(BOOT, release))],
                ),
                _ => tr("A startup update is ready").to_owned(),
            }
        } else {
            fill(
                "Linux {version}",
                &[("version", short_kernel(&boot.kernel))],
            )
        };
        if !boot.trial.is_empty() || !boot.restored.is_empty() {
            items.push(DeviceItem::Notice);
        }
        items.extend((0..boot.parts.len()).map(DeviceItem::Part));
        if boot.writes == "bootloader" {
            items.push(DeviceItem::Bootloader);
        }
        denial_look_gpui::keep_count(&self.lists.device, items.len());
        self.device_items = items;
    }
}

/// A kernel's build; nothing more for a startup, which its day names.
fn build_or_day(part: &str, release: &BootRelease) -> String {
    if part == BOOT {
        build(&release.id)
    } else {
        release.version.clone()
    }
}

fn phone_tile(look: &Look, side: f32) -> Div {
    div()
        .flex_none()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(side * 0.24))
        .bg(control_fill(look))
        .child(icon(
            Icon::Device,
            px(ICON * side / ROW_TILE).min(px(36.)),
            solid(look.palette.foreground),
        ))
}

/// A release on one row: its title, its line, a note under them, and what
/// writes it at the end.
fn release_row(
    look: &Look,
    title: String,
    line: String,
    note: Option<String>,
    action: Option<gpui::Stateful<Div>>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(INSET))
        .px(px(16.))
        .py(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(secondary(look))
                        .child(line),
                )
                .children(note.map(|note| {
                    div()
                        .text_size(px(13.))
                        .text_color(secondary(look))
                        .child(note)
                })),
        )
        .children(action)
}
