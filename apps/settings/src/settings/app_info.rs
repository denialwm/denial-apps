//! One app that is not Android's: what it is, where it came from, its
//! desktop entry, and uninstalling it where its installer can. Opened from
//! Installed apps, or from outside as `settings app:<desktop id>`, which the
//! shell's App info asks for. An Android app's id opens its Android screen
//! instead.
//!
//! Who removes an app depends on where its entry came from:
//! - pacman, for an entry in a system folder: Packages opens on the package
//!   that owns it (Packages' service says which), shows what goes with it
//!   and asks for the password. Once Packages' service says the package
//!   went, the user's own copy of its entry, if they keep one, goes to the
//!   trash.
//! - Flatpak, for an entry it exported: `flatpak uninstall`.
//! - An AppImage the user's own entry runs: the AppImage and the entry go
//!   to the trash, where a file manager can put them back.
//!
//! Anything else has no Uninstall.

use std::path::PathBuf;
use std::rc::Rc;

use denial_look::words::{fill, tr};
use denial_look_gpui::{Icon, island, solid};
use futures_lite::StreamExt;
use gpui::{
    Context, Div, FontWeight, ObjectFit, SharedString, StyledImage, Task, div, img, prelude::*, px,
};

use super::page::FAINT;
use super::parts::{Fill, ROW_PAD};
use super::{Dialog, Layer, Screen, Settings};
use crate::about;
use crate::apps::{self, Entry, Origin};
use denial_packages::{Details, Packages1Proxy};

/// The package an app's system entry belongs to, as Packages' service says.
#[derive(Clone, Debug, Default)]
enum Package {
    /// Not asked yet, or asking.
    #[default]
    Asking,
    Owned(Box<Details>),
    /// No package owns the entry.
    None,
    /// Packages' service is not there to ask.
    Unknown,
}

#[derive(Default)]
pub(super) struct AppInfo {
    /// The id of the app read last, and what was read: None while reading,
    /// Some(None) when it is gone.
    read: Option<(String, Option<Entry>)>,
    package: Package,
    /// The program Packages' entry runs; None without Packages.
    packages: Option<String>,
    /// What is being done to it, said under its name.
    busy: Option<&'static str>,
    /// Waiting for Packages to remove the package with this name.
    waiting: Option<(String, Task<()>)>,
    /// What the screen shows, worked out when a reading arrives.
    shown: Shown,
}

#[derive(Default)]
struct Shown {
    /// The About island's rows: a title and its value.
    about: Vec<(&'static str, SharedString)>,
    /// The entry's file, and the system entry it hides.
    files: Vec<SharedString>,
    /// The entry's lines.
    lines: Vec<SharedString>,
}

impl Shown {
    fn of(entry: &Entry, package: &Package) -> Self {
        let mut about: Vec<(&'static str, String)> = vec![("Installed by", source(entry, package))];
        match (&entry.origin, package) {
            (_, Package::Owned(details)) => {
                about.push(("Package", details.found.name.clone()));
                let version = match details.found.installed.is_empty() {
                    true => &details.found.version,
                    false => &details.found.installed,
                };
                about.push(("Version", version.clone()));
                if !details.found.repo.is_empty() {
                    about.push(("Repository", details.found.repo.clone()));
                }
                about.push(("Size", about::bytes(details.installed_size)));
            }
            (Origin::Flatpak { id, .. }, _) => about.push(("Flatpak", id.clone())),
            (Origin::AppImage { file, bytes }, _) => {
                about.push(("File", file.display().to_string()));
                about.push(("Size", about::bytes(*bytes)));
            }
            _ => {}
        }
        if !entry.exec.is_empty() {
            about.push(("Runs", entry.exec.clone()));
        }
        if !entry.shortcuts.is_empty() {
            about.push(("Shortcuts", entry.shortcuts.join(", ")));
        }
        let mut files = vec![entry.app.desktop_file.display().to_string().into()];
        if let Some(hidden) = &entry.hides {
            files.push(fill("Hides {file}", &[("file", &hidden.display().to_string())]).into());
        }
        Shown {
            about: about
                .into_iter()
                .map(|(title, value)| (title, value.into()))
                .collect(),
            files,
            lines: entry
                .text
                .lines()
                .map(|line| line.to_owned().into())
                .collect(),
        }
    }
}

impl Settings {
    /// Reads the shown app's entry, and asks Packages' service which package
    /// installed it.
    pub(super) fn follow_app_info(&mut self, cx: &mut Context<Self>) {
        let Screen::App { id } = &self.screen else {
            return;
        };
        let id = id.to_string();
        self.app_info.read = None;
        self.app_info.package = Package::Asking;
        cx.spawn(async move |this, cx| {
            let asked = id.clone();
            let (entry, packages) = cx
                .background_spawn(
                    async move { (apps::read_entry(&asked), apps::packages_program()) },
                )
                .await;
            let system_file = entry
                .as_ref()
                .and_then(|entry| entry.system_file())
                .map(|file| file.to_string_lossy().into_owned());
            let shown = this.update(cx, |view, cx| {
                if view.screen
                    != (Screen::App {
                        id: id.clone().into(),
                    })
                {
                    return false;
                }
                view.app_info.read = Some((id.clone(), entry));
                view.app_info.packages = packages;
                view.restock_app_info();
                cx.notify();
                true
            });
            if !shown.unwrap_or(false) {
                return;
            }
            let package = match system_file {
                Some(file) => owner(&file).await,
                None => Package::None,
            };
            let _ = this.update(cx, |view, cx| {
                if view.screen == (Screen::App { id: id.into() }) {
                    view.app_info.package = package;
                    view.restock_app_info();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn restock_app_info(&mut self) {
        let info = &mut self.app_info;
        info.shown = match &info.read {
            Some((_, Some(entry))) => Shown::of(entry, &info.package),
            _ => Shown::default(),
        };
    }

    /// The name the top group shows for the app.
    pub(super) fn app_title(&self, id: &str) -> SharedString {
        match &self.app_info.read {
            Some((read, Some(entry))) if read == id => entry.app.name.clone().into(),
            _ => SharedString::default(),
        }
    }

    pub(super) fn app_screen(
        &self,
        id: &SharedString,
        layer: Layer,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let entry = match &self.app_info.read {
            Some((read, Some(entry))) if read == id.as_ref() => entry,
            Some((read, None)) if read == id.as_ref() => {
                return vec![self.notice_row("This app is no longer installed")];
            }
            _ => return Vec::new(),
        };
        let live = layer.live() && self.app_info.busy.is_none();
        let mut parts = vec![self.app_hero(entry)];

        let shown = &self.app_info.shown;
        parts.push(self.chip_row("About"));
        parts.push(
            self.rows_island(shown.about.iter(), 0., |(title, value), ends| {
                self.row(*title, None, tr(title), None, ends)
                    .child(self.value(value.clone()))
            }),
        );

        parts.push(self.chip_row("Desktop entry"));
        parts.push(
            island(&self.look)
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(ROW_PAD))
                .children(shown.files.iter().map(|file| {
                    div()
                        .text_color(solid(self.look.palette.secondary))
                        .child(file.clone())
                }))
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .children(shown.lines.iter().map(|line| div().child(line.clone()))),
                ),
        );

        if let Some(uninstall) = self.app_uninstall(entry, live, cx) {
            parts.push(uninstall);
        }
        parts
    }

    fn app_hero(&self, entry: &Entry) -> Div {
        let picture = match &entry.app.icon {
            Some(path) => img(path.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => self.tile(Icon::Apps, 56.).into_any_element(),
        };
        let under: Option<SharedString> = match self.app_info.busy {
            Some(doing) => Some(tr(doing).into()),
            None => entry.comment.clone().map(Into::into),
        };
        island(&self.look)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .p(px(ROW_PAD))
            .pt(px(22.))
            .child(div().size(px(56.)).child(picture))
            .child(
                div()
                    .pt(px(6.))
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.app.name.clone()),
            )
            .children(under.map(|under| {
                div()
                    .text_center()
                    .text_color(solid(self.look.palette.secondary))
                    .child(under)
            }))
    }

    /// Uninstall, as the app's installer does it; None where nobody can.
    fn app_uninstall(&self, entry: &Entry, live: bool, cx: &mut Context<Self>) -> Option<Div> {
        let name = entry.app.name.clone();
        match (&entry.origin, &self.app_info.package) {
            (_, Package::Owned(details)) => {
                let package = details.found.name.clone();
                let user_copy = entry.hides.as_ref().map(|_| entry.app.desktop_file.clone());
                let waiting = self
                    .app_info
                    .waiting
                    .as_ref()
                    .is_some_and(|(waiting, _)| *waiting == package);
                let packages = self.app_info.packages.clone();
                let detail = match (&packages, waiting) {
                    (None, _) => "Packages is not installed",
                    (Some(_), true) => "Waiting for Packages",
                    (Some(_), false) => "In Packages",
                };
                let row = self
                    .row(
                        "app-uninstall",
                        None,
                        tr("Uninstall"),
                        Some(tr(detail).into()),
                        (true, true),
                    )
                    .child(self.chevron());
                let Some(program) = packages else {
                    return Some(island(&self.look).child(row.opacity(FAINT)));
                };
                Some(
                    island(&self.look).child(self.live(row, live, cx, move |this, _, cx| {
                        this.uninstall_in_packages(&program, package.clone(), user_copy.clone(), cx)
                    })),
                )
            }
            (Origin::Flatpak { id, user }, _) => {
                let (id, user) = (id.clone(), *user);
                let button = self.button(
                    "app-uninstall",
                    "Uninstall",
                    Fill::Danger,
                    live,
                    cx,
                    move |this, _, cx| {
                        let (id, name) = (id.clone(), name.clone());
                        this.show(
                            Dialog::Confirm {
                                title: fill("Uninstall {name}?", &[("name", &name)]).into(),
                                consequence: tr(
                                    "Flatpak removes the app. What it keeps in ~/.var/app stays.",
                                )
                                .into(),
                                action: "Uninstall",
                                confirm: Rc::new(move |this, window, cx| {
                                    let id = id.clone();
                                    let back = Self::parent(&this.screen);
                                    this.open_at(back, true, window, cx);
                                    this.app_uninstall_done(
                                        cx.background_spawn(
                                            async move { flatpak_uninstall(&id, user) },
                                        ),
                                        cx,
                                    )
                                }),
                            },
                            cx,
                        )
                    },
                );
                Some(
                    island(&self.look)
                        .p(px(ROW_PAD))
                        .child(self.buttons([button])),
                )
            }
            (Origin::AppImage { file, .. }, _) => {
                let files = [file.clone(), entry.app.desktop_file.clone()];
                let button = self.button(
                    "app-uninstall",
                    "Uninstall",
                    Fill::Danger,
                    live,
                    cx,
                    move |this, _, cx| {
                        let (files, name) = (files.clone(), name.clone());
                        this.show(
                            Dialog::Confirm {
                                title: fill("Uninstall {name}?", &[("name", &name)]).into(),
                                consequence: tr("Its AppImage and its entry go to the trash, where you can restore them.").into(),
                                action: "Uninstall",
                                confirm: Rc::new(move |this, window, cx| {
                                    let files = files.clone();
                                    let back = Self::parent(&this.screen);
                                    this.open_at(back, true, window, cx);
                                    this.app_uninstall_done(
                                        cx.background_spawn(async move { trash_all(&files) }),
                                        cx,
                                    )
                                }),
                            },
                            cx,
                        )
                    },
                );
                Some(
                    island(&self.look)
                        .p(px(ROW_PAD))
                        .child(self.buttons([button])),
                )
            }
            _ => None,
        }
    }

    /// Keeps other actions away until `work` ends, then says it is done,
    /// or why it failed.
    fn app_uninstall_done(&mut self, work: Task<Result<(), String>>, cx: &mut Context<Self>) {
        self.app_info.busy = Some("Uninstalling…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |view, cx| view.app_uninstalled(done, cx));
        })
        .detach();
    }

    fn app_uninstalled(&mut self, done: Result<(), String>, cx: &mut Context<Self>) {
        self.app_info.busy = None;
        self.app_info.waiting = None;
        match done {
            Ok(()) => {
                self.note(tr("Uninstalled"), cx);
                self.read_apps(cx);
                // Still on its screen, as after Packages: it says the app
                // is gone.
                self.app_info.read = None;
                self.follow_app_info(cx);
            }
            Err(why) => self.note(fill("Could not uninstall: {why}", &[("why", &why)]), cx),
        }
        cx.notify();
    }

    /// Opens Packages on `package`, and waits for its service to say the
    /// package went; then the user's own copy of the entry, if any, goes to
    /// the trash too.
    fn uninstall_in_packages(
        &mut self,
        program: &str,
        package: String,
        user_copy: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = start(program, &package) {
            return self.note(
                fill("Could not open Packages: {why}", &[("why", &error)]),
                cx,
            );
        }
        let name = package.clone();
        let waiting = cx.spawn(async move |this, cx| {
            if !removed(&name).await {
                return;
            }
            let done = match user_copy {
                Some(copy) => cx.background_spawn(async move { apps::trash(&copy) }).await,
                None => Ok(()),
            };
            let _ = this.update(cx, |view, cx| view.app_uninstalled(done, cx));
        });
        self.app_info.waiting = Some((package, waiting));
        cx.notify();
    }
}

/// Who put the app there, in the About island.
fn source(entry: &Entry, package: &Package) -> String {
    match (&entry.origin, package) {
        (Origin::Flatpak { user: true, .. }, _) => tr("Flatpak, for you").to_owned(),
        (Origin::Flatpak { user: false, .. }, _) => tr("Flatpak, for everyone").to_owned(),
        (Origin::AppImage { .. }, _) => tr("An AppImage, by your own entry").to_owned(),
        (Origin::Droidloom, _) => tr("Droidloom").to_owned(),
        (_, Package::Owned(_)) => "pacman".to_owned(),
        (_, Package::Asking) => tr("Reading…").to_owned(),
        (Origin::System, Package::None) => tr("No package").to_owned(),
        (Origin::System, Package::Unknown) | (Origin::Own, Package::Unknown) => {
            tr("A system app").to_owned()
        }
        (Origin::Own, Package::None) => tr("Your own entry").to_owned(),
    }
}

/// The package that owns `file`, as Packages' service says.
async fn owner(file: &str) -> Package {
    let asked = async {
        let bus = zbus::Connection::system().await?;
        let packages = Packages1Proxy::new(&bus).await?;
        let name = packages.owner(file).await?;
        if name.is_empty() {
            return Ok::<_, zbus::Error>(Package::None);
        }
        Ok(Package::Owned(Box::new(packages.details(&name).await?)))
    };
    asked.await.unwrap_or_else(|error| {
        log::info!("packages: owner of {file}: {error}");
        Package::Unknown
    })
}

/// Waits until Packages' service has removed `package`: true once a change
/// ends with it gone, false when the service cannot be asked.
async fn removed(package: &str) -> bool {
    let listened = async {
        let bus = zbus::Connection::system().await?;
        let packages = Packages1Proxy::new(&bus).await?;
        let mut finished = packages.receive_finished().await?;
        while let Some(signal) = finished.next().await {
            let Ok(args) = signal.args() else {
                continue;
            };
            if args.ok && args.changed.iter().any(|changed| changed == package) {
                // A change that lists the package may have installed it;
                // gone means the installed list no longer has it.
                let still = packages
                    .lookup(&[package])
                    .await?
                    .iter()
                    .any(|found| found.name == package && !found.installed.is_empty());
                if !still {
                    return Ok::<_, zbus::Error>(true);
                }
            }
        }
        Ok(false)
    };
    listened.await.unwrap_or_else(|error| {
        log::info!("packages: waiting for {package}: {error}");
        false
    })
}

/// Starts `program` on `package`, and reaps it once it ends.
fn start(program: &str, package: &str) -> Result<(), String> {
    let mut child = std::process::Command::new(program)
        .arg(package)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn flatpak_uninstall(id: &str, user: bool) -> Result<(), String> {
    let output = std::process::Command::new("flatpak")
        .arg("uninstall")
        .arg("-y")
        .arg(if user { "--user" } else { "--system" })
        .arg(id)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("flatpak: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said
        .lines()
        .last()
        .unwrap_or("flatpak failed")
        .trim()
        .to_owned())
}

fn trash_all(files: &[PathBuf]) -> Result<(), String> {
    files.iter().try_for_each(|file| apps::trash(file))
}
