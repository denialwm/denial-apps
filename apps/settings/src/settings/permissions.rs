//! Apps' answers to Denial's permissions in the portal permission store:
//! keyboard-shortcut inhibition on the Permissions page, location on the
//! Location page, remote control through the RemoteDesktop portal on the
//! Remote control page.
//!
//! An app can also be let back in without a question, to share the same
//! screens or to control the same devices. The portal frontend keeps that in
//! the store too, one entry for each token it gives an app, with what
//! denial-portal let the app do. Those are listed on the Permissions and the
//! Remote control page; back to "Ask" deletes them. An app that shares
//! screens because of one stops: the frontend stores it again when that share
//! ends, so denial-portal ends the share first.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use denial_look::words::tr;
use denial_look_gpui::{Icon, island, say};
use futures_lite::{FutureExt, StreamExt};
use gpui::{Context, Div, SharedString, Task, prelude::*};
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream};

use super::{Dialog, Layer, Settings};

const SERVICE: &str = "org.freedesktop.impl.portal.PermissionStore";
const PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const TABLE: &str = "denial";
const TIMEOUT: Duration = Duration::from_secs(3);
/// denial-portal, where it knows the running shares.
const PORTAL: &str = "org.freedesktop.impl.portal.desktop.denial";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_SHARES: &str = "dev.denial.ScreenShare";

/// A permission: its entry in the store and what the user calls it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    id: &'static str,
    title: &'static str,
}

const SHORTCUTS: Entry = Entry {
    id: "shortcuts-inhibit",
    title: "Keyboard shortcut access",
};
/// Written by denial-portal's GeoClue agent.
const LOCATION: Entry = Entry {
    id: "location",
    title: "Location access",
};
/// Written by denial-portal's RemoteDesktop portal.
const REMOTE_CONTROL: Entry = Entry {
    id: "remote-desktop",
    title: "Remote control",
};

/// What apps are let back in for without a question: its table in the store
/// and what the user calls it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Lasting {
    table: &'static str,
    title: &'static str,
}

const SCREENS: Lasting = Lasting {
    table: "screencast",
    title: "Screen sharing",
};
const DEVICES: Lasting = Lasting {
    table: "remote-desktop",
    title: "Remote control",
};

/// An app that is let back in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    /// Empty when the portal does not know which app it is.
    app: String,
    what: String,
    /// The store's entries that say so.
    tokens: Vec<String>,
}

/// What denial-portal let an app do, from the data it had the frontend keep:
/// `(suv)`, who wrote it, a version and what is allowed. Other backends'
/// data lets nobody in here.
fn what(data: OwnedValue) -> Option<String> {
    let (vendor, version, allowed) = <(String, u32, OwnedValue)>::try_from(inner(data)?).ok()?;
    if vendor != "Denial" || version != 1 {
        return None;
    }
    let allowed = inner(allowed)?;
    if let Ok(devices) = u32::try_from(&allowed) {
        return Some(
            tr(match devices {
                1 => "Keyboard",
                2 => "Mouse",
                _ => "Keyboard and mouse",
            })
            .to_owned(),
        );
    }
    let sources = Vec::<(String, String, String)>::try_from(allowed).ok()?;
    let names: Vec<String> = sources
        .into_iter()
        .map(|(kind, name, identity)| {
            // A display by its EDID's maker and model, before the serial
            // number, or else by its connector.
            let words: Vec<&str> = identity.split('/').take(2).collect();
            match kind.as_str() {
                "window" => tr("A window").to_owned(),
                _ if identity.is_empty() => name,
                _ => words.join(" "),
            }
        })
        .collect();
    Some(names.join(", "))
}

/// A value out of the variants around it.
fn inner(value: OwnedValue) -> Option<OwnedValue> {
    match Value::from(value) {
        Value::Value(value) => OwnedValue::try_from(*value).ok(),
        value => OwnedValue::try_from(value).ok(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Ask,
    Allow,
    Deny,
}

impl Answer {
    const ALL: [Self; 3] = [Self::Ask, Self::Allow, Self::Deny];

    fn from_store(value: Option<&String>) -> Self {
        match value.map(String::as_str) {
            Some("yes") => Self::Allow,
            Some("no") => Self::Deny,
            _ => Self::Ask,
        }
    }

    fn stored(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Allow => "yes",
            Self::Deny => "no",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask",
            Self::Allow => "Allow",
            Self::Deny => "Deny",
        }
    }
}

#[derive(Default)]
pub(super) struct Permissions {
    /// The permission the page shows, while it shows one.
    entry: Option<Entry>,
    answers: Option<BTreeMap<String, Answer>>,
    kept: Vec<Kept>,
    unavailable: bool,
    following: Option<Task<()>>,
    saving: HashSet<String>,
}

async fn lookup(bus: &Connection, id: &str) -> zbus::Result<BTreeMap<String, Answer>> {
    let reply = bus
        .call_method(Some(SERVICE), PATH, Some(SERVICE), "Lookup", &(TABLE, id))
        .await;
    match reply {
        Ok(reply) => {
            let (values, _): (HashMap<String, Vec<String>>, OwnedValue) =
                reply.body().deserialize()?;
            Ok(values
                .into_iter()
                .map(|(app, values)| (app, Answer::from_store(values.first())))
                .collect())
        }
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.portal.Error.NotFound" =>
        {
            Ok(BTreeMap::new())
        }
        Err(error) => Err(error),
    }
}

/// The apps that are let back in, each once for the same thing.
async fn lookup_kept(bus: &Connection, table: &str) -> zbus::Result<Vec<Kept>> {
    let tokens: Vec<String> = bus
        .call_method(Some(SERVICE), PATH, Some(SERVICE), "List", &table)
        .await?
        .body()
        .deserialize()?;
    let mut kept = BTreeMap::<(String, String), Vec<String>>::new();
    for token in tokens {
        // It may be gone since: an app that comes back gets another token.
        let Ok(reply) = bus
            .call_method(
                Some(SERVICE),
                PATH,
                Some(SERVICE),
                "Lookup",
                &(table, &token),
            )
            .await
        else {
            continue;
        };
        let (apps, data): (HashMap<String, Vec<String>>, OwnedValue) =
            reply.body().deserialize()?;
        if let (Some(app), Some(what)) = (apps.into_keys().next(), what(data)) {
            kept.entry((app, what)).or_default().push(token);
        }
    }
    Ok(kept
        .into_iter()
        .map(|((app, what), tokens)| Kept { app, what, tokens })
        .collect())
}

async fn with_timeout<T>(operation: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    operation
        .or(async {
            async_io::Timer::after(TIMEOUT).await;
            Err(zbus::Error::Failure("Permission store timed out".into()))
        })
        .await
}

async fn store_updates() -> zbus::Result<(Connection, MessageStream)> {
    let bus = Connection::session().await?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SERVICE)?
        .interface(SERVICE)?
        .path(PATH)?
        .member("Changed")?
        .build();
    let changes = MessageStream::for_match_rule(rule, &bus, Some(32)).await?;
    Ok((bus, changes))
}

/// Ends the shares that go on because of `tokens`, and waits until the
/// frontend has stored the token of each again.
async fn end_shares(tokens: &[String]) -> zbus::Result<()> {
    let (bus, mut changes) = store_updates().await?;
    let mut ended: u32 = bus
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some(PORTAL_SHARES),
            "End",
            &tokens,
        )
        .await?
        .body()
        .deserialize()?;
    while ended > 0
        && let Some(change) = changes.next().await
    {
        let change = change?;
        let (table, token, deleted, _, _): (
            String,
            String,
            bool,
            OwnedValue,
            HashMap<String, Vec<String>>,
        ) = change.body().deserialize()?;
        if table == SCREENS.table && !deleted && tokens.contains(&token) {
            ended -= 1;
        }
    }
    Ok(())
}

impl Settings {
    pub(super) fn follow_permissions(&mut self, cx: &mut Context<Self>) {
        let (entry, lasting) = if self.screen.is_page("permissions") {
            (Some(SHORTCUTS), Some(SCREENS))
        } else if self.screen.is_page("location") {
            (Some(LOCATION), None)
        } else if self.screen.is_page("remote-control") {
            (Some(REMOTE_CONTROL), Some(DEVICES))
        } else {
            (None, None)
        };
        if entry != self.permissions.entry {
            self.permissions = Permissions {
                entry,
                ..Permissions::default()
            };
        }
        let Some(Entry { id, .. }) = entry else {
            return;
        };
        if self.permissions.following.is_some() {
            return;
        }
        self.permissions.following = Some(cx.spawn(async move |this, cx| {
            loop {
                if let Ok((bus, mut changes)) = with_timeout(store_updates()).await {
                    let read = async || {
                        let kept = match lasting {
                            Some(lasting) => lookup_kept(&bus, lasting.table).await?,
                            None => Vec::new(),
                        };
                        Ok((lookup(&bus, id).await?, kept))
                    };
                    while let Ok((answers, kept)) = with_timeout(read()).await {
                        if this
                            .update(cx, |view, cx| {
                                view.permissions.answers = Some(answers);
                                view.permissions.kept = kept;
                                view.permissions.unavailable = false;
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        if !matches!(changes.next().await, Some(Ok(_))) {
                            break;
                        }
                    }
                }
                if this
                    .update(cx, |view, cx| {
                        view.permissions.unavailable = true;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                async_io::Timer::after(TIMEOUT).await;
            }
        }));
    }

    pub(super) fn permissions_page(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let mut parts = vec![self.chip_row("Keyboard shortcut access")];
        let description = "Allowed apps can receive keys Denial uses for its shortcuts, such as Super, while focused.";
        let label = self.permission_status().unwrap_or("Keyboard shortcuts");
        parts.push(island(&self.look).child(self.row(
            "permissions-status",
            Some(Icon::Shield),
            label,
            Some(say(description)),
            (true, true),
        )));
        parts.extend(self.permission_answers(layer, cx));
        parts.push(self.chip_row(SCREENS.title));
        let description = "An app can ask to share the same screens again. Apps that no longer have to ask are listed here.";
        parts.push(island(&self.look).child(self.row(
            "screen-sharing-status",
            Some(Icon::Display),
            match &self.permissions {
                state if state.unavailable => "Permission store unavailable",
                state if state.answers.is_none() => "Loading permissions…",
                state if state.kept.is_empty() => "Every app asks first",
                _ => "Shared without asking",
            },
            Some(say(description)),
            (true, true),
        )));
        parts.extend(self.kept_apps(SCREENS, layer, cx));
        parts
    }

    /// The apps that asked to control the keyboard and pointer through the
    /// RemoteDesktop portal, under the automation switch.
    pub(super) fn remote_control_apps(&self, layer: Layer, cx: &mut Context<Self>) -> Vec<Div> {
        let mut parts = vec![self.chip_row("Apps")];
        let description = "Denial asks the first time an app wants to control the keyboard and pointer. Apps that asked are listed here.";
        let kept = self.kept_apps(DEVICES, layer, cx);
        match self.permission_status() {
            Some(status) if kept.is_none() => parts.push(island(&self.look).child(self.row(
                "remote-control-apps",
                Some(Icon::Shield),
                status,
                Some(say(description)),
                (true, true),
            ))),
            _ => {
                parts.extend(self.permission_answers(layer, cx));
                parts.extend(kept);
            }
        }
        parts
    }

    /// The apps that are let back in without a question, each opening the
    /// choice to be asked again.
    fn kept_apps(&self, lasting: Lasting, layer: Layer, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.permissions;
        let mut apps: Vec<_> = state
            .kept
            .iter()
            .map(|kept| {
                let name = match kept.app.as_str() {
                    "" => tr("Unknown app"),
                    app => self.permission_app(app),
                };
                (kept, name)
            })
            .collect();
        apps.sort_by_cached_key(|(_, name)| name.to_lowercase());
        (!apps.is_empty()).then(|| {
            self.rows_island(apps.into_iter(), 0., |(kept, name), ends| {
                let row = self
                    .row(
                        SharedString::from(format!("kept:{}:{}", kept.app, kept.what)),
                        None,
                        name.to_owned(),
                        Some(kept.what.clone().into()),
                        ends,
                    )
                    .child(self.value(say(Answer::Allow.label())))
                    .child(self.chevron());
                let live = layer.live()
                    && !state.unavailable
                    && !kept.tokens.iter().any(|token| state.saving.contains(token));
                let tokens = kept.tokens.clone();
                self.live(row, live, cx, move |this, _, cx| {
                    const CHOICES: [Answer; 2] = [Answer::Ask, Answer::Allow];
                    let tokens = tokens.clone();
                    this.show(
                        Dialog::Pick {
                            title: lasting.title.into(),
                            options: CHOICES.map(|choice| choice.label().into()).into(),
                            picked: 1,
                            pick: Rc::new(move |this, choice, _, cx| {
                                if CHOICES.get(choice) == Some(&Answer::Ask) {
                                    this.ask_again(lasting, tokens.clone(), cx);
                                }
                            }),
                        },
                        cx,
                    );
                })
            })
        })
    }

    /// Deletes what lets an app back in, so that it has to ask, and ends what
    /// it shares because of that.
    fn ask_again(&mut self, lasting: Lasting, tokens: Vec<String>, cx: &mut Context<Self>) {
        if self.permissions.unavailable {
            return;
        }
        self.permissions.saving.extend(tokens.iter().cloned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            if lasting == SCREENS
                && let Err(error) = with_timeout(end_shares(&tokens)).await
            {
                eprintln!("settings: ending a screen share: {error}");
            }
            let result = with_timeout(async {
                let bus = Connection::session().await?;
                for token in &tokens {
                    bus.call_method(
                        Some(SERVICE),
                        PATH,
                        Some(SERVICE),
                        "Delete",
                        &(lasting.table, token),
                    )
                    .await?;
                }
                Ok(())
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                for token in &tokens {
                    view.permissions.saving.remove(token);
                }
                if let Err(error) = result {
                    eprintln!("settings: deleting a lasting permission: {error}");
                    view.note("Could not save the permission", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The name of the installed app `id`, or `id` itself.
    fn permission_app<'a>(&'a self, id: &'a str) -> &'a str {
        let app = self.installed.apps.iter().find(|app| {
            app.id
                .strip_suffix(".desktop")
                .unwrap_or(&app.id)
                .eq_ignore_ascii_case(id)
                || app
                    .startup_wm_class
                    .as_ref()
                    .is_some_and(|class| class.eq_ignore_ascii_case(id))
        });
        app.map_or(id, |app| app.name.as_str())
    }

    /// What there is instead of answers to list: none yet, or no store.
    pub(super) fn permission_status(&self) -> Option<&'static str> {
        let state = &self.permissions;
        match &state.answers {
            _ if state.unavailable => Some("Permission store unavailable"),
            None => Some("Loading permissions…"),
            Some(answers) if answers.is_empty() => Some("No app has asked yet"),
            Some(_) => None,
        }
    }

    /// The apps that have an answer, each opening a choice of answers.
    pub(super) fn permission_answers(&self, layer: Layer, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.permissions;
        let answers = state
            .answers
            .as_ref()
            .filter(|answers| !answers.is_empty())?;
        let mut apps: Vec<_> = answers
            .iter()
            .map(|(id, answer)| (id, *answer, self.permission_app(id)))
            .collect();
        apps.sort_by_cached_key(|(id, _, name)| (name.to_lowercase(), *id));
        Some(
            self.rows_island(apps.into_iter(), 0., |(id, answer, name), ends| {
                let row = self
                    .row(
                        SharedString::from(format!("permission:{id}")),
                        None,
                        name.to_owned(),
                        (name != id).then(|| id.clone().into()),
                        ends,
                    )
                    .child(self.value(say(answer.label())))
                    .child(self.chevron());
                let live = layer.live() && !state.unavailable && !state.saving.contains(id);
                let id = id.clone();
                self.live(row, live, cx, move |this, _, cx| {
                    this.choose_permission(id.clone(), answer, cx)
                })
            }),
        )
    }

    fn choose_permission(&mut self, app: String, answer: Answer, cx: &mut Context<Self>) {
        let Some(entry) = self.permissions.entry else {
            return;
        };
        self.show(
            Dialog::Pick {
                title: entry.title.into(),
                options: Answer::ALL.map(|choice| choice.label().into()).into(),
                picked: Answer::ALL
                    .iter()
                    .position(|choice| *choice == answer)
                    .unwrap_or(0),
                pick: Rc::new(move |this, choice, _, cx| {
                    if let Some(&choice) = Answer::ALL.get(choice)
                        && choice != answer
                    {
                        this.save_permission(entry, app.clone(), choice, cx);
                    }
                }),
            },
            cx,
        );
    }

    fn save_permission(
        &mut self,
        entry: Entry,
        app: String,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        if self.permissions.entry != Some(entry)
            || self.permissions.unavailable
            || !self.permissions.saving.insert(app.clone())
        {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = with_timeout(async {
                let bus = Connection::session().await?;
                bus.call_method(
                    Some(SERVICE),
                    PATH,
                    Some(SERVICE),
                    "SetPermission",
                    &(
                        TABLE,
                        true,
                        entry.id,
                        app.as_str(),
                        [answer.stored()].as_slice(),
                    ),
                )
                .await
                .map(drop)
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                view.permissions.saving.remove(&app);
                if let Err(error) = result {
                    eprintln!("settings: saving permission: {error}");
                    view.note("Could not save the permission", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use zbus::zvariant::{Value, serialized::Context, to_bytes};

    use super::*;

    /// `data` as the store sends it.
    fn sent(data: Value<'_>) -> OwnedValue {
        let context = Context::new_dbus(zbus::zvariant::LE, 0);
        let bytes = to_bytes(context, &data).unwrap();
        bytes.deserialize::<OwnedValue>().unwrap().0
    }

    #[test]
    fn what_an_app_is_let_back_in_for() {
        let screens = vec![
            ("screen", "DP-1", "AOC/Q27G3XMN/123"),
            ("screen", "DSI-1", ""),
        ];
        let data = |allowed: Value<'static>| sent(Value::from(("Denial", 1u32, allowed)));
        assert_eq!(
            what(data(Value::from(screens))).as_deref(),
            Some("AOC Q27G3XMN, DSI-1")
        );
        assert_eq!(
            what(data(Value::from(vec![("window", "a1b2c3", "")]))).as_deref(),
            Some("A window")
        );
        assert_eq!(
            what(data(Value::from(3u32))).as_deref(),
            Some("Keyboard and mouse")
        );
        assert_eq!(what(data(Value::from(1u32))).as_deref(), Some("Keyboard"));
        // Another desktop's.
        let other = Value::from(("wlroots", 1u32, Value::from(3u32)));
        assert_eq!(what(sent(other)), None);
    }
}
