//! The Updates and Installed tabs, and the page of system updates.

use denial_look::INSET;
use denial_look::words::{fill, tr};
use denial_look_gpui::{Icon, Item, Segment, control_fill, icon, island};
use denial_packages::Found;
use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px};

use super::parts::{
    Face, Fill, ICON, ROW_TEXT, ROW_TILE, button, change_line, group_label, movement, pressable,
    secondary, size, trailing, two_lines,
};
use super::{Link, Packages, Page, UpdateItem, Updates};
use crate::store::{self, restart_after};

impl Packages {
    pub(super) fn updates_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(&self.lists.updates, bottom, cx, |this, ix, _, cx| {
            let Some(&item) = this.update_items.get(ix) else {
                return Item::None;
            };
            match item {
                UpdateItem::Summary => Item::apart(this.updates_summary(cx)),
                UpdateItem::Device => this.device_row(cx),
                UpdateItem::Denial(at) => {
                    let group = &this.groups.denial;
                    this.update_row(group[at], Segment::at(at, group.len()), at == 0, true, cx)
                }
                UpdateItem::App(at) => {
                    let group = &this.groups.apps;
                    this.update_row(group[at], Segment::at(at, group.len()), at == 0, false, cx)
                }
                UpdateItem::System => this.system_row(cx),
            }
        })
    }

    /// How many updates wait, how large they are, and Update all.
    fn updates_summary(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let (title, line, plan) = match &self.updates {
            _ if matches!(self.link, Link::Unavailable(_)) => {
                let text = match &self.link {
                    Link::Unavailable(text) => text.clone(),
                    _ => String::new(),
                };
                (tr("Packages cannot start").to_owned(), text, None)
            }
            Updates::Checking => (
                tr("Updates").to_owned(),
                tr("Checking for updates").to_owned(),
                None,
            ),
            Updates::Failed(text) => (tr("Updates").to_owned(), text.clone(), None),
            Updates::Ready(plan) if plan.changes.is_empty() => (
                tr("Up to date").to_owned(),
                if self.refreshing {
                    tr("Checking for updates").to_owned()
                } else {
                    tr("Every package is at its newest version").to_owned()
                },
                None,
            ),
            Updates::Ready(plan) => {
                let disk = if plan.size_change < 0 {
                    fill(
                        "{size} less on disk",
                        &[("size", &size(plan.size_change.unsigned_abs()))],
                    )
                } else {
                    fill(
                        "{size} more on disk",
                        &[("size", &size(plan.size_change as u64))],
                    )
                };
                (
                    fill(
                        "{count} updates",
                        &[("count", &plan.changes.len().to_string())],
                    ),
                    format!(
                        "{} · {disk}",
                        fill("{size} to download", &[("size", &size(plan.download))])
                    ),
                    Some(plan),
                )
            }
        };
        island(&look)
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(16.))
            .pt(px(16.))
            .pb(px(INSET + 4.))
            .child(
                div()
                    .text_size(px(26.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .child(div().text_color(secondary(&look)).child(line))
            .children(plan.map(|_| {
                div().pt(px(8.)).flex().flex_col().child(button(
                    &look,
                    "update-all",
                    Face::Label(tr("Update all")),
                    Fill::Accent,
                    !self.busy,
                    cx,
                    |this, _, cx| this.update_all(cx),
                ))
            }))
    }

    /// One update: the package's tile and name, its versions, and whether
    /// it needs a restart. Denial's own packages read by their name with a
    /// capital.
    fn update_row(
        &self,
        index: usize,
        segment: Segment,
        first: bool,
        ours: bool,
        cx: &mut Context<Self>,
    ) -> Item {
        let Updates::Ready(plan) = &self.updates else {
            return Item::None;
        };
        let Some(change) = plan.changes.get(index) else {
            return Item::None;
        };
        let look = self.look.clone();
        let name = if ours {
            store::ours_name(&self.catalog, &change.name)
        } else {
            store::name_of(&self.catalog, &change.name)
        };
        let label = if ours { "Denial" } else { "Apps" };
        let package = change.name.clone();
        let row = pressable(&look, ("update", index), segment.last)
            .on_click(cx.listener(move |this, _, _, cx| this.open(package.clone(), None, cx)))
            .child(self.tile(&change.name, ROW_TILE))
            .child(two_lines(&look, name, movement(change)))
            .children(restart_after(change).then(|| trailing(&look, tr("Restart after"))));
        Item::row(
            segment,
            Some(ROW_TEXT),
            div()
                .children(first.then(|| group_label(&look, tr(label))))
                .child(row),
        )
    }

    /// The updates of packages that are not apps, behind one row.
    fn system_row(&self, cx: &mut Context<Self>) -> Item {
        let look = self.look.clone();
        let count = self.groups.system.len();
        let row = pressable(&look, "system", true)
            .rounded_t(px(look.group_radius()))
            .on_click(cx.listener(|this, _, _, cx| this.show(Page::System, cx)))
            .child(
                div()
                    .flex_none()
                    .size(px(ROW_TILE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ROW_TILE * 0.24))
                    .bg(control_fill(&look))
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD)
                    .child(count.to_string()),
            )
            .child(two_lines(
                &look,
                tr("System packages"),
                tr("Libraries, drivers and tools"),
            ))
            .child(icon(Icon::Chevron, px(ICON), secondary(&look)));
        Item::row(Segment::ALONE, None, row)
    }

    /// Every system update on its own line.
    pub(super) fn system_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(&self.lists.system, bottom, cx, |this, ix, _, _| {
            let Updates::Ready(plan) = &this.updates else {
                return Item::None;
            };
            let group = &this.groups.system;
            let Some(change) = group.get(ix).and_then(|&index| plan.changes.get(index)) else {
                return Item::None;
            };
            let segment = Segment::at(ix, group.len());
            Item::row(
                segment,
                Some(16.),
                change_line(&this.look, change)
                    .px(px(16.))
                    .when(segment.first, |line| line.mt(px(8.)))
                    .when(segment.last, |line| line.mb(px(8.))),
            )
        })
    }

    pub(super) fn installed_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(&self.lists.installed, bottom, cx, |this, ix, _, cx| {
            let apps = this.installed_apps.len();
            let others = this.installed_others.len();
            if apps + others == 0 {
                return match &this.link {
                    Link::Unavailable(text) => {
                        this.notice_item(Icon::Alert, "Packages cannot start", text.clone())
                    }
                    _ => this.notice_item(
                        Icon::Apps,
                        "Installed",
                        tr("Reading the installed packages").to_owned(),
                    ),
                };
            }
            let (found, segment, label): (Found, Segment, &'static str) = if ix < apps {
                (
                    this.installed_apps[ix].clone(),
                    Segment::at(ix, apps),
                    "Apps",
                )
            } else {
                let at = ix - apps;
                let Some(found) = this.installed_others.get(at) else {
                    return Item::None;
                };
                let label = if apps == 0 {
                    "Installed packages"
                } else {
                    "Other packages"
                };
                (found.clone(), Segment::at(at, others), label)
            };
            let label = segment.first.then_some(label);
            this.package_row(("installed", ix), &found, segment, label, cx)
        })
    }
}
