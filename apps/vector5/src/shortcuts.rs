//! What the person does with the home's shortcuts (`sites`): adds, changes,
//! removes and moves them. A click with the right button, or a finger that
//! rests on one, brings its menu up; a pointer drags one to another place.

use std::time::Duration;

use denial_look_gpui::{Icon, say};
use gpui::{AppContext as _, Context, Pixels, Point, SharedString, Task, Window};

use crate::browser::Browser;
use crate::engine::{Answer, Ask, Choice, Field};
use crate::notice::Act;
use crate::sites::{self, MOST, Site, SiteIcon};
use crate::windows::Windows;

const SAVE_AFTER: Duration = Duration::from_millis(400);

const EDIT: i64 = 1;
const BEFORE: i64 = 2;
const AFTER: i64 = 3;
const REMOVE: i64 = 4;

/// A question of ours, not Firefox's. Its number is below zero.
#[derive(Clone)]
pub enum Own {
    /// The menu of the shortcut with this key.
    Menu(u64),
    /// What one is, or a new one.
    Edit(Option<u64>),
    /// The menu of a custom search engine.
    EngineMenu(SharedString),
    /// A custom search engine: `Some(was)` edits it, `None` adds one.
    EditEngine(Option<SharedString>),
}

impl Browser {
    /// Asks something ourselves, at `at` if it is a menu.
    pub(crate) fn ask_own(
        &mut self,
        own: Own,
        at: Option<Point<Pixels>>,
        mut ask: Ask,
        cx: &mut Context<Self>,
    ) {
        self.own_asks += 1;
        ask.id = -self.own_asks;
        self.asks.retain(|other| other.id > 0);
        self.own = Some(own);
        self.own_at = at;
        self.asks.push(ask);
        cx.notify();
    }

    fn shortcut(&self, key: u64) -> Option<usize> {
        self.sites.iter().position(|site| site.key == key)
    }

    pub(crate) fn ask_shortcut(&mut self, key: u64, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(index) = self.shortcut(key) else {
            return;
        };
        let choice = |label: &'static str, value, icon| Choice {
            label: label.into(),
            value,
            icon: Some(icon),
            ..Choice::default()
        };
        let mut options = vec![choice("Edit", EDIT, Icon::New)];
        // A pointer drags it.
        if !self.desk() {
            if index > 0 {
                options.push(choice("Move back", BEFORE, Icon::Back));
            }
            if index + 1 < self.sites.len() {
                options.push(choice("Move forward", AFTER, Icon::Chevron));
            }
        }
        options.push(choice("Remove", REMOVE, Icon::Delete));
        let ask = Ask {
            options,
            ..Ask::default()
        };
        self.ask_own(Own::Menu(key), Some(at), ask, cx);
    }

    pub(crate) fn edit_shortcut(&mut self, key: Option<u64>, cx: &mut Context<Self>) {
        let site = key.and_then(|key| Some(&self.sites[self.shortcut(key)?]));
        let (title, name, url) = match site {
            Some(site) => ("Edit shortcut", site.name.to_string(), site.url.to_string()),
            None => ("Add shortcut", String::new(), String::new()),
        };
        self.ask_shortcut_fields(key, title, "", url, name, cx);
    }

    fn ask_shortcut_fields(
        &mut self,
        key: Option<u64>,
        title: &'static str,
        text: &'static str,
        url: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let field = |label: &'static str, value| Field {
            label: label.into(),
            value,
            secret: false,
        };
        let ask = Ask {
            title: title.into(),
            text: text.into(),
            fields: vec![field("Address", url), field("Name", name)],
            buttons: vec![Some("Save".into()), None],
            ..Ask::default()
        };
        self.ask_own(Own::Edit(key), None, ask, cx);
    }

    /// A question of ours is answered.
    pub(crate) fn own_answered(
        &mut self,
        answer: Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.own.take() {
            Some(Own::Menu(key)) => {
                let Some(index) = self.shortcut(key) else {
                    return;
                };
                match answer.option {
                    Some(EDIT) => self.edit_shortcut(Some(key), cx),
                    Some(BEFORE) => self.move_shortcut(key, index.saturating_sub(1), cx),
                    Some(AFTER) => self.move_shortcut(key, index + 1, cx),
                    Some(REMOVE) => self.remove_shortcut(index, window, cx),
                    _ => {}
                }
            }
            Some(Own::Edit(key)) if answer.button == Some(0) => {
                let [typed, name] = &answer.fields[..] else {
                    return;
                };
                let name = name.trim();
                match sites::address(typed) {
                    Some(url) => self.put_shortcut(key, name, url, cx),
                    None => {
                        let title = if key.is_some() {
                            "Edit shortcut"
                        } else {
                            "Add shortcut"
                        };
                        let wrong = "This is not the address of a website";
                        self.ask_shortcut_fields(key, title, wrong, typed.clone(), name.into(), cx);
                    }
                }
            }
            Some(Own::EngineMenu(name)) => self.engine_menu_answered(name, answer, cx),
            Some(Own::EditEngine(was)) if answer.button == Some(0) => {
                self.edit_engine_answered(was, answer, cx);
            }
            _ => {}
        }
    }

    fn put_shortcut(&mut self, key: Option<u64>, name: &str, url: String, cx: &mut Context<Self>) {
        let mut sites = self.sites.to_vec();
        let mut site = Site::new(name, url);
        match key {
            Some(key) => {
                let Some(old) = sites.iter_mut().find(|site| site.key == key) else {
                    return;
                };
                if old.url == site.url {
                    site.icon = old.icon.take();
                }
                site.key = key;
                *old = site.clone();
            }
            None if sites.len() < MOST => sites.push(site.clone()),
            None => return,
        }
        if site.icon.is_none()
            && let Some(engine) = &self.engine
        {
            engine.site_icon(&site.url);
        }
        self.set_shortcuts(sites, cx);
    }

    fn remove_shortcut(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut sites = self.sites.to_vec();
        self.removed = Some((index, sites.remove(index)));
        self.set_shortcuts(sites, cx);
        let undo = (SharedString::from("Undo"), Act::Shortcut);
        self.say_notice(say("Shortcut removed"), Some(undo), window, cx);
    }

    /// Brings back the one that was removed last.
    pub(crate) fn restore_shortcut(&mut self, cx: &mut Context<Self>) {
        if let Some((index, site)) = self.removed.take() {
            let mut sites = self.sites.to_vec();
            sites.insert(index.min(sites.len()), site);
            self.set_shortcuts(sites, cx);
        }
    }

    pub(crate) fn move_shortcut(&mut self, key: u64, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.shortcut(key) else {
            return;
        };
        let to = to.min(self.sites.len() - 1);
        if from != to {
            let mut sites = self.sites.to_vec();
            let site = sites.remove(from);
            sites.insert(to, site);
            self.set_shortcuts(sites, cx);
        }
    }

    /// Takes the icon that was found for the shortcuts at `url`.
    pub(crate) fn take_site_icon(
        &mut self,
        is: impl Fn(&Site) -> bool,
        icon: SiteIcon,
        cx: &mut Context<Self>,
    ) {
        if self
            .sites
            .iter()
            .any(|site| site.icon.is_none() && is(site))
        {
            let mut sites = self.sites.to_vec();
            for site in &mut sites {
                if site.icon.is_none() && is(site) {
                    site.icon = Some(icon.clone());
                }
            }
            self.set_shortcuts(sites, cx);
        }
    }

    fn set_shortcuts(&mut self, sites: Vec<Site>, cx: &mut Context<Self>) {
        self.sites = sites.into();
        let sites = self.sites.clone();
        Windows::share(cx, move |other, cx| {
            other.sites = sites.clone();
            cx.notify();
        });
        self.saving_sites = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let saved = this.update(cx, |view, _| {
                view.saving_sites.take().map(|saving| {
                    // This is that task: it goes on.
                    saving.detach();
                    sites::saved(&view.sites)
                })
            });
            if let Ok(Some(text)) = saved {
                cx.background_spawn(async move { sites::save(&text) }).await;
            }
        }));
        cx.notify();
    }

    /// Writes them down now if they are still to be, as the browser closes.
    pub(crate) fn save_shortcuts_now(&mut self) {
        if self.saving_sites.take().is_some() {
            sites::save(&sites::saved(&self.sites));
        }
    }
}

/// The write of the shortcuts that is to come.
pub type Saving = Option<Task<()>>;
