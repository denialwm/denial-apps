//! A package's page: its icon, name and summary over what can be done with
//! it, three facts, what the catalog says about it, and the rest of its
//! details.

use denial_look::words::{fill, tr};
use denial_look::{INSET, Look};
use denial_look_gpui::{Icon, Item, island, solid};
use denial_packages::Kind;
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px, relative};

use super::parts::{Face, Fill, button, secondary, size};
use super::{Packages, PageDetails, PageItem, Updates};

const PAGE_TILE: f32 = 96.0;

impl Packages {
    pub(super) fn page_list(&self, bottom: f32, cx: &mut Context<Self>) -> AnyElement {
        self.screen_list(&self.lists.page, bottom, cx, |this, ix, _, cx| {
            let Some(&item) = this.page_items.get(ix) else {
                return Item::None;
            };
            match item {
                PageItem::Head => Item::apart(this.page_head(cx)),
                PageItem::Facts => match this.page_facts() {
                    Some(facts) => Item::apart(facts),
                    None => Item::None,
                },
                PageItem::About => Item::apart(this.page_about(cx)),
                PageItem::Rows => Item::apart(this.page_rows()),
            }
        })
    }

    /// The icon, name and summary, centered, over Install, Update or Remove.
    fn page_head(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let Some(found) = self.opened.clone() else {
            return div();
        };
        let app = self.catalog.app(&found.name);
        let name = app
            .map(|app| app.name.clone())
            .unwrap_or_else(|| found.name.clone());
        let summary = app
            .map(|app| app.summary.clone())
            .filter(|summary| !summary.is_empty())
            .unwrap_or_else(|| found.description.clone());
        let live = !self.busy && self.proxy().is_some();
        let waiting = match &self.updates {
            Updates::Ready(plan) => plan.changes.len(),
            _ => 0,
        };
        let installed = !found.installed.is_empty();
        let mut actions = div().w_full().pt(px(12.)).flex().gap(px(INSET));
        let mut note: Option<String> = None;
        match &self.reading {
            PageDetails::Waiting => {
                note = Some(tr("Reading the package").to_owned());
            }
            PageDetails::Missing if !installed => {
                note = Some(tr("No repository has this package").to_owned());
            }
            _ => {
                if self.upgradable.contains(&found.name) {
                    actions = actions.child(
                        button(
                            &look,
                            "update",
                            Face::Both(Icon::Update, tr("Update")),
                            Fill::Accent,
                            live,
                            cx,
                            |this, _, cx| this.update_all(cx),
                        )
                        .flex_1(),
                    );
                } else if !installed {
                    let names = vec![found.name.clone()];
                    let title = fill("Install {name}", &[("name", &name)]);
                    actions = actions.child(
                        button(
                            &look,
                            "install",
                            Face::Label(tr("Install")),
                            Fill::Accent,
                            live,
                            cx,
                            move |this, _, cx| {
                                this.ask(Kind::Install, names.clone(), title.clone(), None, cx)
                            },
                        )
                        .flex_1(),
                    );
                    if waiting > 0 {
                        note = Some(fill(
                            "Installs with the {count} waiting updates",
                            &[("count", &waiting.to_string())],
                        ));
                    }
                }
                if installed {
                    let names = vec![found.name.clone()];
                    let title = fill("Remove {name}", &[("name", &name)]);
                    actions = actions.child(
                        button(
                            &look,
                            "remove",
                            Face::Both(Icon::Delete, tr("Remove")),
                            Fill::Control,
                            live,
                            cx,
                            move |this, _, cx| {
                                this.ask(Kind::Remove, names.clone(), title.clone(), None, cx)
                            },
                        )
                        .flex_1(),
                    );
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .px(px(14.))
            .pt(px(14.))
            .pb(px(4.))
            .child(self.tile(&found.name, PAGE_TILE))
            .child(
                div()
                    .pt(px(10.))
                    .text_size(px(28.))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.15))
                    .text_center()
                    .child(name),
            )
            .child(
                div()
                    .text_center()
                    .text_color(secondary(&look))
                    .child(summary),
            )
            .child(actions)
            .children(note.map(|note| {
                div()
                    .pt(px(4.))
                    .text_size(px(12.))
                    .text_color(secondary(&look))
                    .text_center()
                    .child(note)
            }))
    }

    /// Three facts side by side: the download, or the size on disk once
    /// installed; the license; the repository.
    fn page_facts(&self) -> Option<Div> {
        let PageDetails::Read(details) = &self.reading else {
            return None;
        };
        let look = self.look.clone();
        let installed = !details.found.installed.is_empty();
        let (bytes, what) = if installed || details.download == 0 {
            (details.installed_size, tr("On disk"))
        } else {
            (details.download, tr("Download"))
        };
        let license = details
            .licenses
            .first()
            .cloned()
            .unwrap_or_else(|| "-".into());
        let repo = if details.found.repo.is_empty() {
            tr("Local").to_owned()
        } else {
            details.found.repo.clone()
        };
        let fact = |value: String, label: &'static str| {
            island(&look)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(1.))
                .px(px(8.))
                .py(px(10.))
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .font_weight(FontWeight::BOLD)
                        .child(value),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(secondary(&look))
                        .child(label),
                )
        };
        Some(
            div()
                .flex()
                .gap(px(INSET))
                .child(fact(size(bytes), what))
                .child(fact(license, tr("License")))
                .child(fact(repo, tr("Repository"))),
        )
    }

    /// What the catalog says, its first paragraph until More.
    fn page_about(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let Some(found) = &self.opened else {
            return div();
        };
        let paragraphs: Vec<String> = match self.catalog.app(&found.name) {
            Some(app) if !app.description.is_empty() => app.description.clone(),
            _ => vec![found.description.clone()],
        };
        let more = paragraphs.len() > 1 || paragraphs.first().is_some_and(|p| p.len() > 180);
        let open = self.about_open || !more;
        let shown = if open { paragraphs.len() } else { 1 };
        island(&look)
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(16.))
            .py(px(14.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::BOLD)
                    .child(tr("About")),
            )
            .children(paragraphs.into_iter().take(shown).map(|paragraph| {
                div()
                    .text_color(secondary(&look))
                    .when(!open, |text| text.line_clamp(4))
                    .child(paragraph)
            }))
            .children(more.then(|| {
                div()
                    .id("about-more")
                    .self_start()
                    .py(px(4.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(solid(look.accent_text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.about_open = !this.about_open;
                        cx.notify()
                    }))
                    .child(if self.about_open {
                        tr("Less")
                    } else {
                        tr("More")
                    })
            }))
    }

    /// The rest of the details, a row each.
    fn page_rows(&self) -> Div {
        let look = self.look.clone();
        let Some(found) = &self.opened else {
            return div();
        };
        let mut rows: Vec<(&'static str, String)> = Vec::new();
        if !found.version.is_empty() {
            rows.push(("Version", found.version.clone()));
        }
        if !found.installed.is_empty() && found.installed != found.version {
            rows.push(("Installed version", found.installed.clone()));
        }
        rows.push(("Package", found.name.clone()));
        if let PageDetails::Read(details) = &self.reading {
            if !details.depends.is_empty() {
                rows.push((
                    "Needs",
                    fill(
                        "{count} packages",
                        &[("count", &details.depends.len().to_string())],
                    ),
                ));
            }
            let homepage = self
                .catalog
                .app(&found.name)
                .map(|app| app.homepage.clone())
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| details.url.clone());
            if !homepage.is_empty() {
                rows.push(("Website", homepage));
            }
            if !details.packager.is_empty() {
                rows.push(("Packager", details.packager.clone()));
            }
        }
        let count = rows.len();
        island(&look)
            .flex()
            .flex_col()
            .px(px(16.))
            .py(px(4.))
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(ix, (label, value))| fact_row(&look, tr(label), value, ix + 1 == count)),
            )
    }
}

/// A detail: its name, and its value on the right.
fn fact_row(look: &Look, label: &'static str, value: String, last: bool) -> Div {
    let separator = denial_look_gpui::color(look.palette.separator, look.palette.separator_alpha);
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .py(px(10.))
        .when(!last, |row| row.border_b(px(1.)).border_color(separator))
        .child(div().flex_none().child(SharedString::from(label)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .text_color(secondary(look))
                .child(value),
        )
}
