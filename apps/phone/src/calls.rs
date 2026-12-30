//! Phone's window: its state, what each action does, and how its screens are
//! stacked and animated. Calls are the modem's, through dmail's
//! `org.dmail.Voice1` (`crate::voice`); the one on screen is `Live`. The
//! conversations are `crate::messages`, a part this view holds and draws as
//! the Messages tab, and over a person's page. The other screens are drawn
//! in the modules below, all to Denial's mobile materials (Islands,
//! denial/docs/MOBILE_APP_MATERIALS.md).

mod call;
mod contacts;
mod editor;
mod keypad;
mod parts;
mod recents;

use denial_look::words::tr;
use futures_lite::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_contacts::sim::Sim;
use denial_contacts::{Contact, Contacts, Watch, dialable, same_number, vcard};
use denial_look::mobile::{
    GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP, KEYBOARD_GAP, ScrollAway, TAB_BAR, bottom_inset,
    content_bottom, content_top,
};
use denial_look::{INSET, Look, SettingsWatch, Tween, decelerate, motion};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::motion::Indicator;
use denial_look_gpui::{Icon, backing, solid};
use gpui::{
    AnyElement, App, AsyncApp, AsyncWindowContext, ClipboardItem, Context, Div, Entity,
    FocusHandle, Focusable, Font, FontFallbacks, KeyDownEvent, KeyboardInset, ListAlignment,
    ListState, SharedString, Stateful, Subscription, Task, WeakEntity, Window, actions, div,
    prelude::*, px,
};

use crate::calls::editor::{ContactEditor, KindTarget};
use crate::calls::keypad::{KeyFeedback, KeyId};
use crate::calls::parts::Fill;
use crate::data::{self, Call, Today, Written};
use crate::haptics::Haptics;
use crate::instance::Asked;
use crate::local::{Favourites, Flag, Tab};
use crate::messages::{Ask, Entrance, Messages, Shared, Stage, Talk};
use crate::people::People;
use crate::pieces::Pieces;
use crate::samples;
use crate::session;
use crate::sims::Sims;
use crate::stage::{Arrival, Keyboard, Layer, Motion, STILL};
use crate::voice::{CallAudio1Proxy, CallRow, LoggedCall, LoggedSlot, Voice1Proxy};

actions!(calls, [Back]);

/// Emoji the UI font lacks are drawn from this font first. Left to
/// cosmic-text, under GPUI, they come from its fixed fallback order, where
/// DejaVu Sans precedes it and draws the emoticons and hearts in monochrome.
const EMOJI_FONT: &str = "Noto Color Emoji";
/// A call that ended stays on screen this long.
const ENDED_FOR: Duration = Duration::from_millis(1200);
/// Recent calls shown on a contact.
const HISTORY: usize = 10;
/// Calls of dmail's log read, the newest.
const LOG: u32 = 1000;

/// Whom a detail screen is about.
#[derive(Clone, PartialEq)]
pub(crate) enum Who {
    /// A contact, by `People::key`.
    Contact(String),
    /// A number no contact has.
    Number(String),
}

#[derive(Clone, PartialEq)]
enum Screen {
    Recents,
    /// The conversations, or what was opened from them.
    Messages,
    Contacts,
    Keypad,
    /// The conversation with this peer, opened from another screen.
    Conversation(String),
    Person(Who),
    /// Creating a new contact or editing an existing one.
    Edit,
    /// Choosing an existing saved contact to add a number to.
    PickContact(String),
    /// The call, while there is one.
    Call,
}

impl Screen {
    /// One of the four screens the tab bar switches between.
    fn tab(&self) -> bool {
        self.tab_index().is_some()
    }

    /// Where it is in the tab bar, left to right.
    fn tab_index(&self) -> Option<usize> {
        match self {
            Screen::Recents => Some(0),
            Screen::Messages => Some(1),
            Screen::Contacts => Some(2),
            Screen::Keypad => Some(3),
            Screen::Conversation(_)
            | Screen::Person(_)
            | Screen::Edit
            | Screen::PickContact(_)
            | Screen::Call => None,
        }
    }

    /// Messages draws it.
    fn messages(&self) -> bool {
        matches!(self, Screen::Messages | Screen::Conversation(_))
    }

    /// A tab whose top is the search bar and the menu button here.
    fn own_tab(&self) -> bool {
        self.tab() && !self.messages()
    }

    /// Its top is a group with Back, drawn here.
    fn grouped(&self) -> bool {
        !self.tab() && !self.messages()
    }

    /// It has the search bar at the top.
    fn searchable(&self) -> bool {
        matches!(self, Screen::Recents | Screen::Contacts)
    }
}

/// What a long press lifted.
#[derive(Clone, PartialEq)]
enum Held {
    /// A call in the log, by id.
    Call(u64),
    /// A contact, by key.
    Contact(String),
}

/// Something that cannot be undone, asked about first.
#[derive(Clone, PartialEq)]
enum Confirm {
    DeleteCall(u64),
    DeleteContact {
        key: String,
        name: String,
        on_sim: bool,
    },
    /// Adding the contacts of a vCard file, this many.
    Import {
        file: PathBuf,
        count: usize,
    },
}

/// What sits over the screen and dims the rest of it.
#[derive(Clone, PartialEq)]
enum Overlay {
    /// Lifted, with its actions under it.
    Held(Held),
    /// The menu, under the top group.
    Menu,
    Confirm(Confirm),
    /// Bottom sheet to choose a phone or email label in the editor.
    PickKind(KindTarget),
}

/// Where a call is.
#[derive(Clone, Copy)]
enum Phase {
    /// Ringing: out, or here for a call coming in.
    Ringing,
    /// Talking since then.
    Connected(Instant),
    /// Over then, after this many seconds of talk; shown a moment, then
    /// closed.
    Ended(Instant, u64),
}

/// The call on screen. dmail moves it on: `follow` takes each change.
struct Live {
    id: u64,
    /// dmail's id for it; none while Dial has not answered yet.
    modem: Option<u8>,
    /// dmail has listed it. Dial's answer can come before the list does, so
    /// a call it placed is gone only once listed and then left out.
    listed: bool,
    /// Empty when the caller withheld it.
    number: String,
    /// The slot of the SIM it is on, 0 until known.
    slot: u8,
    incoming: bool,
    phase: Phase,
    muted: bool,
    /// On the loudspeaker.
    speaker: bool,
    /// On hold, as dmail lists it: Hold asks, and dmail's list moves it.
    held: bool,
    /// The in-call keypad shows in place of the controls.
    keypad: bool,
    /// What was sent with the in-call keypad.
    tones: String,
    /// Moves the call on and its clock with it; replaced on each change.
    _clock: Task<()>,
}

impl Live {
    /// Seconds talked so far.
    fn talked(&self, now: Instant) -> u64 {
        match self.phase {
            Phase::Ringing => 0,
            Phase::Connected(since) => now.saturating_duration_since(since).as_secs(),
            Phase::Ended(_, talked) => talked,
        }
    }

    fn ended(&self) -> bool {
        matches!(self.phase, Phase::Ended(..))
    }

    fn ringing_here(&self) -> bool {
        self.incoming && matches!(self.phase, Phase::Ringing)
    }

    /// How long until the call next changes on screen by itself: its clock
    /// turns a second, or its end has shown long enough. None while it
    /// rings: only dmail moves it on then.
    fn wake(&self, now: Instant) -> Option<Duration> {
        let at = match self.phase {
            Phase::Ringing => return None,
            Phase::Connected(since) => {
                let into = now.saturating_duration_since(since);
                now + Duration::from_secs(1) - Duration::from_nanos(into.subsec_nanos().into())
            }
            Phase::Ended(at, _) => at + ENDED_FOR,
        };
        Some(at.saturating_duration_since(now))
    }

    /// Takes dmail's row for this call, and the SIM of each call; whether the
    /// call ended.
    fn follow(&mut self, row: &CallRow, slots: &HashMap<u8, u8>) -> bool {
        let (id, _, _, state, connected) = row;
        self.modem = Some(*id);
        self.slot = slots.get(id).copied().unwrap_or(self.slot);
        self.listed = true;
        match state.as_str() {
            "active" | "held" => {
                if !matches!(self.phase, Phase::Connected(_)) {
                    // dmail tells when it connected in Unix time.
                    let ago = Duration::from_secs((data::now() - connected).max(0) as u64);
                    let since = Instant::now().checked_sub(ago).unwrap_or_else(Instant::now);
                    self.phase = Phase::Connected(since);
                }
                self.held = state == "held";
                false
            }
            "ending" => true,
            // dialing, alerting, incoming, waiting.
            _ => false,
        }
    }
}

/// An item of the contacts list, top to bottom.
#[derive(Clone, Copy)]
enum Entry {
    Favourites,
    Contact(usize),
}

/// An item of the search results, top to bottom.
#[derive(Clone)]
enum Found {
    /// The typed number, which no contact has.
    Dial(String),
    /// A contact whose name or number matches.
    Contact(usize),
    /// Why nothing is listed.
    Chip(&'static str),
}

/// What a person's page holds of the log and the conversations, worked out
/// when one of them changes.
#[derive(Default)]
struct Page {
    /// Their newest calls, as places in the log.
    history: Vec<usize>,
    talks: Vec<Talk>,
}

pub struct Calls {
    look: Rc<Look>,
    /// The user's font, with colour emoji first among its fallbacks.
    font: Font,
    focus_handle: FocusHandle,
    /// The contacts folder, and what is in it with the SIM's contacts and
    /// the samples.
    folder: Option<PathBuf>,
    people: Rc<People>,
    /// The conversations.
    messages: Entity<Messages>,
    page: Page,
    /// The tab to open on next time.
    tab: Tab,
    /// The SIM's phone book, once dmail was asked.
    sim: Option<Sim>,
    /// The SIMs to choose from.
    sims: Rc<Sims>,
    /// The slot picked on the keypad for the next call.
    keypad_slot: Option<u8>,
    /// The contacts on the SIM; none without one that holds any.
    sim_contacts: Option<Vec<Contact>>,
    /// The call log, newest first: dmail's, with the samples while they are
    /// shown.
    log: Rc<Vec<Call>>,
    /// What the times shown were written for.
    today: Today,
    /// The id of the next call on screen.
    next_id: u64,
    favourites: Favourites,
    /// The sample contacts and calls are shown.
    samples_shown: Flag,
    /// The search bar's field, at the top of Recents and Contacts.
    search: Entity<TextInput>,
    /// The search field on the PickContact screen.
    picker_search: Entity<TextInput>,
    /// Active state of the New / Edit contact screen.
    editor: Option<ContactEditor>,
    /// Droidloom is installed, which can give Android apps the contacts.
    android: bool,
    /// The search bar and the menu button leave as Recents or Contacts
    /// scroll on, and come back as they scroll back.
    top_away: ScrollAway,
    /// The status bar's height over the window, where Phone lays itself out
    /// under it.
    status_top: f32,
    /// The number on the keypad.
    typed: String,
    /// The number called last, which Call brings back on an empty keypad.
    last_dialled: Option<String>,
    /// Tactile press animations for dialer and in-call keypad keys.
    key_feedback: KeyFeedback,
    /// Optional hapticd client, running over a persistent system D-Bus task.
    haptics: Haptics,
    live: Option<Live>,
    /// The session is locked. Phone then shows over the lock screen only
    /// for a call, and draws nothing but the call.
    locked: bool,
    /// It was started over the lock screen, for a call: it leaves with it.
    for_call: bool,
    /// dmail's Voice1, while dmail is reachable.
    voice: Option<Voice1Proxy<'static>>,
    /// dmail's calls as last told, and the SIM slot of each by its id.
    rows: Vec<CallRow>,
    call_slots: HashMap<u8, u8>,
    /// dmail's id of the call last taken off the screen, while dmail still
    /// lists it.
    gone: Option<u8>,
    overlay: Option<(Overlay, Tween)>,
    /// A short note above the bottom zone, until its task hides it.
    notice: Option<(SharedString, Tween, Task<()>)>,
    screen: Screen,
    /// The screens under the shown one, which Back returns to; the tabs have
    /// none.
    trail: Vec<Screen>,
    arrival: Arrival<Screen>,
    /// The tab bar's pill, on its way to the shown tab.
    tab_indicator: Indicator,
    /// The on-screen keyboard, which the window is laid out around.
    keyboard: Keyboard,
    recents: ListState,
    contacts: ListState,
    found: ListState,
    picker_list: ListState,
    /// What the contacts list, search results, and contact picker hold, as of
    /// the last frame.
    entries: Vec<Entry>,
    found_items: Vec<Found>,
    picker_items: Vec<usize>,
    _contacts: Task<()>,
    _sim: Task<()>,
    _sims: Task<()>,
    _settings: Task<()>,
    _haptics: Task<()>,
    _voice: Task<()>,
    _lock: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Calls {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Pieces for Calls {
    fn look(&self) -> &Look {
        &self.look
    }

    fn people(&self) -> &People {
        &self.people
    }

    fn dim(&self, now: Instant) -> f32 {
        self.overlay
            .as_ref()
            .map_or(0.0, |(_, lift)| lift.segment(0, motion::DIM).progress(now))
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.overlay.take().is_some() {
            cx.notify();
        }
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.back(&Back, window, cx);
    }
}

impl Calls {
    /// Opens on what was `asked` for, else on the tab shown last. `locked`
    /// says whether the session is, before its first frame.
    pub fn new(asked: Asked, locked: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Rc::new(Look::load());
        let search = cx.new(|cx| TextInput::new(tr("Search contacts and numbers"), &look, 1, cx));
        let picker_search = cx.new(|cx| TextInput::new(tr("Search contacts"), &look, 1, cx));
        let mut subscriptions = vec![
            cx.observe(&search, |this, _, cx| {
                this.found.reset(0);
                cx.notify()
            }),
            cx.observe(&picker_search, |this, _, cx| {
                this.picker_list.reset(0);
                cx.notify()
            }),
        ];
        // Denial stops lifting the window for the keyboard and reports it
        // instead; elsewhere the window stays as it is.
        if window.handle_keyboard_inset() {
            subscriptions.push(cx.observe_keyboard_inset(window, |this, window, cx| {
                this.keyboard_moved(window.keyboard_inset(), window, cx)
            }));
        }
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        subscriptions.extend(insets);
        let today = Today::now();
        let samples_shown = Flag::load("samples-shown");
        let shown = samples_shown.on();
        let folder = Contacts::folder();
        let people = Rc::new(People::read(folder.as_deref(), shown));
        let log = Rc::new(if shown {
            samples::calls(data::now())
        } else {
            Vec::new()
        });
        let tab = Tab::load();
        let (screen, typed) = match &asked {
            Asked::Nothing => (recents::tab_named(tab.name()), String::new()),
            Asked::Keypad(number) => (Screen::Keypad, keypad::keyable(number)),
            Asked::Messages | Asked::Conversation(_) => (Screen::Messages, String::new()),
            Asked::Cards(_) => (Screen::Contacts, String::new()),
        };
        let focus_handle = cx.focus_handle();
        let messages = cx.new(|cx| {
            let shared = Shared {
                look: look.clone(),
                people: people.clone(),
                log: log.clone(),
                focus_handle: focus_handle.clone(),
                samples: shown,
            };
            Messages::new(shared, window, cx)
        });
        subscriptions.push(cx.observe(&messages, |this, _, cx| {
            this.turn_page(cx);
            cx.notify()
        }));
        subscriptions.push(cx.subscribe_in(&messages, window, Self::asked));
        if screen == Screen::Messages {
            messages.update(cx, |messages, cx| {
                if let Asked::Conversation(peer) = &asked {
                    let peer = messages.peer_of(peer);
                    messages.open_peer(peer, window, cx);
                }
                messages.set_reading(!locked, cx);
            });
        }
        let font = Self::font(&look, cx);
        let (haptics, haptics_driver) = Haptics::start(look.vibration_strength);
        let _haptics = cx.background_spawn(haptics_driver);
        let arrival = Arrival {
            clock: look.tween(0),
            launch: true,
            back: false,
            leaving: None,
            slide: None,
            call_bar: false,
        };
        let keyboard = Keyboard {
            from: 0.0,
            to: 0.0,
            motion: look.tween(0),
        };
        let mut calls = Self {
            tab_indicator: Indicator::new(screen.tab_index().unwrap_or(0), &look),
            look,
            font,
            focus_handle,
            _contacts: match folder.clone() {
                Some(folder) => {
                    cx.spawn(async move |this, cx| Self::follow_contacts(this, folder, cx).await)
                }
                None => Task::ready(()),
            },
            folder,
            people,
            messages,
            page: Page::default(),
            tab,
            sim: None,
            sims: Rc::default(),
            keypad_slot: None,
            sim_contacts: None,
            log,
            today,
            next_id: 0,
            favourites: Favourites::load(samples::FAVOURITES),
            samples_shown,
            search,
            picker_search,
            editor: None,
            android: Path::new("/usr/bin/droidloomctl").exists(),
            top_away: ScrollAway::default(),
            status_top,
            typed,
            last_dialled: None,
            key_feedback: KeyFeedback::default(),
            haptics,
            live: None,
            locked,
            for_call: locked,
            voice: None,
            rows: Vec::new(),
            call_slots: HashMap::new(),
            gone: None,
            overlay: None,
            notice: None,
            screen,
            trail: Vec::new(),
            arrival,
            keyboard,
            recents: ListState::new(0, ListAlignment::Top, px(600.)),
            contacts: ListState::new(0, ListAlignment::Top, px(600.)),
            found: ListState::new(0, ListAlignment::Top, px(600.)),
            picker_list: ListState::new(0, ListAlignment::Top, px(600.)),
            entries: Vec::new(),
            found_items: Vec::new(),
            picker_items: Vec::new(),
            _sim: cx.spawn(async move |this, cx| {
                if let Err(error) = Self::follow_sim(&this, cx).await {
                    eprintln!("phone: following the SIM's contacts: {error}");
                }
            }),
            _sims: cx.spawn(async move |this, cx| {
                if let Err(error) = Self::follow_sims(&this, cx).await {
                    eprintln!("phone: following the SIMs: {error}");
                }
            }),
            _settings: cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            _haptics,
            _voice: cx.spawn_in(window, async move |this, cx| {
                Self::follow_voice(this, cx).await
            }),
            _lock: cx.spawn_in(window, async move |this, cx| {
                if let Err(error) = Self::follow_lock(&this, cx).await {
                    eprintln!("phone: following the lock: {error}");
                }
            }),
            _subscriptions: subscriptions,
        };
        if let Asked::Cards(file) = asked {
            calls.show_cards(file.into(), window, cx);
        }
        calls
    }

    /// The user's font, with colour emoji first among its fallbacks.
    fn font(look: &Look, cx: &App) -> Font {
        Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![EMOJI_FONT.into()])),
            ..gpui::font(look.font_family(&cx.text_system().all_font_names()))
        }
    }

    /// Rereads the contacts whenever their folder changes.
    async fn follow_contacts(this: WeakEntity<Self>, folder: PathBuf, cx: &mut AsyncApp) {
        let mut watch = match Watch::new(&folder) {
            Ok(watch) => watch,
            Err(error) => return eprintln!("phone: following {}: {error}", folder.display()),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("phone: following {}: {error}", folder.display());
            }
            let taken = this.update(cx, |view, cx| view.reread_people(cx));
            if taken.is_err() {
                return;
            }
        }
    }

    /// Follows the SIM's contacts, across SIMs and dmail's restarts.
    async fn follow_sim(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> gpui::Result<()> {
        let sim = Sim::connect().await?;
        let mut changes = sim.changes().await?;
        loop {
            let contacts = sim.read().await;
            this.update(cx, |view, cx| {
                view.sim = Some(sim.clone());
                if view.sim_contacts != contacts {
                    view.sim_contacts = contacts;
                    view.reread_people(cx);
                }
            })?;
            if changes.next().await.is_none() {
                return Ok(());
            }
        }
    }

    /// Follows which SIMs there are to choose from.
    async fn follow_sims(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> gpui::Result<()> {
        let mut changes = pin!(Sims::follow().await?);
        while let Some(sims) = changes.next().await {
            this.update(cx, |view, cx| view.take_sims(sims, cx))?;
        }
        Ok(())
    }

    fn take_sims(&mut self, sims: Sims, cx: &mut Context<Self>) {
        if *self.sims == sims {
            return;
        }
        self.sims = Rc::new(sims);
        // The one picked may have gone.
        self.keypad_slot = None;
        let sims = self.sims.clone();
        self.messages
            .update(cx, |messages, cx| messages.take_sims(sims, cx));
        cx.notify();
    }

    /// Takes Denial's look afresh whenever its settings change.
    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(error) => return eprintln!("phone: following Denial's settings: {error}"),
        };
        loop {
            if let Err(error) = watch.changed().await {
                return eprintln!("phone: following Denial's settings: {error}");
            }
            let look = cx.background_spawn(async { Look::load() }).await;
            let taken = this.update(cx, |view, cx| {
                view.font = Self::font(&look, cx);
                view.search
                    .update(cx, |search, cx| search.restyle(&look, cx));
                view.picker_search
                    .update(cx, |search, cx| search.restyle(&look, cx));
                if let Some(editor) = &view.editor {
                    editor.restyle(&look, cx);
                }
                view.haptics.set_strength(look.vibration_strength);
                view.tab_indicator.restyle(&look, Instant::now());
                view.look = Rc::new(look);
                let look = view.look.clone();
                view.messages
                    .update(cx, |messages, cx| messages.take_look(look, cx));
                cx.notify();
            });
            if taken.is_err() {
                return;
            }
        }
    }

    /// Follows dmail's calls for as long as the window lives, across its
    /// restarts.
    async fn follow_voice(this: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        if let Err(error) = Self::follow_dmail(&this, cx).await {
            eprintln!("phone: dmail: {error}");
        }
        let _ = this.update_in(cx, |view, window, cx| {
            view.take_calls(None, Vec::new(), HashMap::new(), window, cx)
        });
    }

    async fn follow_dmail(
        this: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> gpui::Result<()> {
        let bus = zbus::Connection::system().await?;
        let voice = Voice1Proxy::new(&bus).await?;
        // Each change reads the calls and the log afresh: dmail coming back
        // has its own.
        let owners = voice.inner().receive_owner_changed().await?.map(|_| ());
        let changes = voice.receive_calls_changed().await.map(|_| ());
        let logged = voice.receive_call_logged().await?.map(|_| ());
        let deleted = voice.receive_call_log_deleted().await?.map(|_| ());
        let mut events = pin!(owners.or(changes).or(logged).or(deleted));
        loop {
            let read = async {
                let rows = voice.inner().get_property::<Vec<CallRow>>("Calls").await?;
                let slots = voice.inner().get_property("CallSlots").await;
                let log = voice.list_call_log(0, LOG).await?;
                let log_slots = voice.list_call_log_slots(0, LOG).await;
                zbus::Result::Ok((
                    (rows, slots.unwrap_or_default()),
                    (log, log_slots.unwrap_or_default()),
                ))
            };
            let read = read.await;
            this.update_in(cx, |view, window, cx| match read {
                Ok(((rows, slots), (log, log_slots))) => {
                    view.take_log(log, log_slots, cx);
                    view.take_calls(Some(&voice), rows, slots, window, cx)
                }
                Err(_) => view.take_calls(None, Vec::new(), HashMap::new(), window, cx),
            })?;
            if events.next().await.is_none() {
                return Ok(());
            }
        }
    }

    /// Follows whether the session is locked.
    async fn follow_lock(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext) -> gpui::Result<()> {
        let bus = zbus::Connection::system().await?;
        let session = session::graphical(&bus).await?;
        let mut changes = session.receive_locked_hint_changed().await;
        loop {
            let locked = session.locked_hint().await?;
            this.update_in(cx, |view, window, cx| view.set_locked(locked, window, cx))?;
            if changes.next().await.is_none() {
                return Ok(());
            }
        }
    }

    /// Over the lock screen only a call shows, so a call going on comes back
    /// on screen as the session locks, and nothing stays open over it.
    fn set_locked(&mut self, locked: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked == locked {
            return;
        }
        self.locked = locked;
        if locked {
            self.overlay = None;
            if self.live.is_some() {
                self.open(Screen::Call, window, cx);
            }
        } else {
            self.for_call = false;
        }
        let reading = !locked && self.screen.messages();
        self.messages
            .update(cx, |messages, cx| messages.set_reading(reading, cx));
        cx.notify();
    }

    /// Does what Messages asked for.
    fn asked(
        &mut self,
        _: &Entity<Messages>,
        ask: &Ask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ask {
            Ask::Dial(number) => self.dial(number.clone(), window, cx),
            Ask::Person(number) => {
                let who = self.who(number);
                self.visit(Screen::Person(who), window, cx);
            }
            Ask::AddContact(number) => self.new_contact(Some(number.clone()), window, cx),
            Ask::Samples(shown) => self.show_samples(*shown, cx),
            Ask::Back => self.back(&Back, window, cx),
        }
    }

    /// Takes dmail's call log, keeping the samples.
    fn take_log(
        &mut self,
        logged: Vec<LoggedCall>,
        slots: Vec<LoggedSlot>,
        cx: &mut Context<Self>,
    ) {
        let slots: HashMap<u64, u8> = slots.into_iter().collect();
        let slot = |id| slots.get(&id).copied().unwrap_or(0);
        let samples = self.log.iter().filter(|call| call.sample).cloned();
        let logged = logged.into_iter().map(|row| {
            let slot = slot(row.0);
            data::logged(row, slot)
        });
        let log = samples.chain(logged).collect();
        self.set_log(log, cx);
    }

    /// Shows `log`, here and in the conversations.
    fn set_log(&mut self, mut log: Vec<Call>, cx: &mut Context<Self>) {
        log.sort_by_key(|call| std::cmp::Reverse(call.time));
        self.log = Rc::new(log);
        self.recents.reset(0);
        let log = self.log.clone();
        self.messages
            .update(cx, |messages, cx| messages.take_log(log, cx));
        self.turn_page(cx);
    }

    /// Writes the times shown again once the day, the clock's format or the
    /// language is another.
    fn follow_today(&mut self, cx: &mut Context<Self>) {
        let today = Today::now();
        if self.today == today {
            return;
        }
        self.today = today;
        for call in Rc::make_mut(&mut self.log) {
            call.written = Written::new(call.time);
        }
        let log = self.log.clone();
        self.messages
            .update(cx, |messages, _| messages.rewrite_times(log));
        self.turn_page(cx);
    }

    /// Works out what the person's page on screen holds.
    fn turn_page(&mut self, cx: &App) {
        let Screen::Person(who) = &self.screen else {
            return;
        };
        let contact = self.contact_of(who);
        let with = |number: &str| match who {
            Who::Contact(_) => contact.is_some() && self.people.find(number) == contact,
            Who::Number(own) => same_number(number, own),
        };
        let history = (0..self.log.len())
            .filter(|&ix| with(&self.log[ix].number))
            .take(HISTORY)
            .collect();
        let talks = self.messages.read(cx).talks(with);
        self.page = Page { history, talks };
    }

    /// Takes dmail's calls: the one on screen follows its row, and a call
    /// shown nowhere yet, coming in or going on from before Phone started,
    /// comes on screen. `voice` is none while dmail is unreachable.
    fn take_calls(
        &mut self,
        voice: Option<&Voice1Proxy<'static>>,
        rows: Vec<CallRow>,
        slots: HashMap<u8, u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.voice = voice.cloned();
        self.rows = rows;
        self.call_slots = slots;
        self.follow_rows(window, cx);
        cx.notify();
    }

    fn follow_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            if live.ended() {
                // Its row may stay a moment after a hangup here; any other
                // call waits until it is off the screen.
                return;
            }
            let row = match live.modem {
                Some(id) => self.rows.iter().find(|row| row.0 == id),
                // Dialled, and its id not back yet: the call going out to its
                // number.
                None => self
                    .rows
                    .iter()
                    .find(|row| row.2 == "out" && same_number(&row.1, &live.number)),
            };
            let was_ringing = matches!(live.phase, Phase::Ringing);
            let ended = match row {
                Some(row) => live.follow(row, &self.call_slots),
                None => live.listed,
            };
            if ended {
                self.finish(cx);
                self.restart_clock(window, cx);
            } else if was_ringing && !matches!(live.phase, Phase::Ringing) {
                self.restart_clock(window, cx);
            }
            return;
        }
        if self
            .gone
            .is_some_and(|gone| !self.rows.iter().any(|row| row.0 == gone))
        {
            self.gone = None;
        }
        let shown = |row: &&CallRow| row.3 != "ending" && Some(row.0) != self.gone;
        let Some(row) = self.rows.iter().find(shown).cloned() else {
            return;
        };
        let (id, number, direction, ..) = &row;
        self.ring(number.clone(), direction == "in", Some(*id), window, cx);
        if let Some(live) = self.live.as_mut() {
            live.follow(&row, &self.call_slots);
        }
        self.restart_clock(window, cx);
        window.activate_window();
    }

    /// Replaces the contacts snapshot with `contacts`, as read from the
    /// folder, and the SIM's, and resets list scroll measurements.
    pub(super) fn take_contacts(&mut self, mut contacts: Contacts, cx: &mut Context<Self>) {
        contacts.extend(self.sim_contacts.iter().flatten().cloned());
        self.people = Rc::new(People::new(contacts));
        let people = self.people.clone();
        self.messages
            .update(cx, |messages, cx| messages.take_people(people, cx));
        self.turn_page(cx);
        for list in [
            &self.recents,
            &self.contacts,
            &self.found,
            &self.picker_list,
        ] {
            list.reset(0);
        }
    }

    /// Reads the contacts again off the main thread, with or without the samples.
    fn reread_people(&mut self, cx: &mut Context<Self>) {
        let folder = self.folder.clone();
        let samples = self.samples_shown.on();
        cx.spawn(async move |this, cx| {
            let contacts = cx
                .background_spawn(async move { People::load_contacts(folder.as_deref(), samples) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.samples_shown.on() == samples {
                    view.take_contacts(contacts, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Shows the sample contacts, calls and conversations, or takes them away.
    fn show_samples(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.samples_shown.set(shown);
        let kept = self.log.iter().filter(|call| !call.sample).cloned();
        let samples = shown.then(|| samples::calls(data::now()));
        let log = kept.chain(samples.into_iter().flatten()).collect();
        self.set_log(log, cx);
        self.messages
            .update(cx, |messages, cx| messages.show_samples(shown, cx));
        self.reread_people(cx);
    }

    /// Whom `number` reaches: their contact, else the number itself.
    fn who(&self, number: &str) -> Who {
        match self.people.find(number) {
            Some(index) => Who::Contact(self.people.key(index).to_owned()),
            None => Who::Number(number.to_owned()),
        }
    }

    /// The contact a detail screen is about, if it is a contact's.
    fn contact_of(&self, who: &Who) -> Option<usize> {
        match who {
            Who::Contact(key) => self.people.by_key(key),
            Who::Number(_) => None,
        }
    }

    /// The number to call or message `who` on: a contact's first.
    fn number_of(&self, who: &Who) -> Option<String> {
        match who {
            Who::Contact(_) => {
                let contact = &self.people.all()[self.contact_of(who)?];
                contact.phones.first().map(|phone| phone.number.clone())
            }
            Who::Number(number) => Some(number.clone()),
        }
    }

    fn take_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Places a call to `number` on the SIM for calls.
    fn dial(&mut self, number: String, window: &mut Window, cx: &mut Context<Self>) {
        self.dial_on(number, None, window, cx);
    }

    /// Places a call to `number` on the SIM in `slot`, or on the one for
    /// calls. One call at a time: while one runs, its screen shows instead.
    fn dial_on(
        &mut self,
        number: String,
        slot: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.live.as_ref().is_some_and(|live| !live.ended()) {
            return self.open(Screen::Call, window, cx);
        }
        let Some(digits) = dialable(&number) else {
            return self.note(tr("Not a phone number"), cx);
        };
        let Some(voice) = self.voice.clone() else {
            return self.note(tr("The modem service is not running"), cx);
        };
        self.overlay = None;
        self.last_dialled = Some(number.clone());
        self.ring(number, false, None, window, cx);
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.slot = slot.unwrap_or(self.sims.call);
        let id = live.id;
        cx.spawn_in(window, async move |this, cx| {
            let dialled = match slot {
                Some(slot) => voice.dial_from(slot, &digits).await,
                None => voice.dial(&digits).await,
            };
            this.update_in(cx, |view, window, cx| view.dialled(id, dialled, window, cx))
        })
        .detach();
    }

    /// dmail answered Dial for call `id`.
    fn dialled(
        &mut self,
        id: u64,
        dialled: zbus::Result<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = self.live.as_mut().filter(|live| live.id == id);
        match dialled {
            Ok(modem) => match live {
                Some(live) if !live.ended() => {
                    live.modem = Some(modem);
                    // The list may have changed before the id came back.
                    self.follow_rows(window, cx);
                }
                // Ended here before dmail had placed it.
                _ => self.send_hangup(modem, cx),
            },
            Err(error) => {
                eprintln!("phone: dialling: {error}");
                if let Some(live) = live.filter(|live| !live.ended()) {
                    live.phase = Phase::Ended(Instant::now(), 0);
                    self.restart_clock(window, cx);
                    self.note(tr("The call could not be placed"), cx);
                }
            }
        }
    }

    /// Asks dmail to end call `modem`.
    fn send_hangup(&self, modem: u8, cx: &mut Context<Self>) {
        let Some(voice) = self.voice.clone() else {
            return;
        };
        cx.spawn(async move |_, _| {
            if let Err(error) = voice.hangup(modem).await {
                eprintln!("phone: hanging up: {error}");
            }
        })
        .detach();
    }

    /// Starts a call with `number` ringing, and shows it.
    fn ring(
        &mut self,
        number: String,
        incoming: bool,
        modem: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.take_id();
        // Opened first: the screen it leaves had no call going on behind it.
        self.open(Screen::Call, window, cx);
        self.live = Some(Live {
            id,
            modem,
            listed: false,
            number,
            slot: 0,
            incoming,
            phase: Phase::Ringing,
            muted: false,
            speaker: false,
            held: false,
            keypad: false,
            tones: String::new(),
            _clock: Task::ready(()),
        });
    }

    /// Runs the clock of the call on screen afresh, after its phase changed.
    fn restart_clock(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(id) = self.live.as_ref().map(|live| live.id) {
            let clock = self.clock(id, window, cx);
            if let Some(live) = self.live.as_mut() {
                live._clock = clock;
            }
        }
    }

    /// Moves call `id` on whenever it next changes, for as long as it is the
    /// one on screen.
    fn clock(&self, id: u64, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
            loop {
                let wake = this.update_in(cx, |view, window, cx| view.advance(id, window, cx));
                let Ok(Some(wake)) = wake else {
                    return;
                };
                cx.background_executor().timer(wake).await;
            }
        })
    }

    /// Where call `id` should be by now; how long until it next changes,
    /// none once it is gone.
    fn advance(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        let now = Instant::now();
        let live = self.live.as_mut().filter(|live| live.id == id)?;
        if let Phase::Ended(at, _) = live.phase
            && now >= at + ENDED_FOR
        {
            self.close_call(window, cx);
            return None;
        }
        cx.notify();
        self.live.as_ref().and_then(|live| live.wake(now))
    }

    /// Answers the call ringing here; dmail tells when it connects.
    fn answer(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref().filter(|live| live.ringing_here()) else {
            return;
        };
        let (Some(voice), Some(modem)) = (self.voice.clone(), live.modem) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Err(error) = voice.answer(modem).await {
                eprintln!("phone: answering: {error}");
                this.update(cx, |view, cx| {
                    view.note(tr("The call could not be answered"), cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Ends the call, or turns down the one ringing here.
    fn hang_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref().filter(|live| !live.ended()) else {
            return;
        };
        if let Some(modem) = live.modem {
            self.send_hangup(modem, cx);
        }
        self.finish(cx);
        self.restart_clock(window, cx);
    }

    /// Turns the microphone off or back on, through callaudio.
    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut().filter(|live| !live.ended()) else {
            return;
        };
        live.muted = !live.muted;
        let (id, muted) = (live.id, live.muted);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = async {
                let bus = zbus::Connection::session().await?;
                CallAudio1Proxy::new(&bus).await?.set_muted(muted).await
            };
            if let Err(error) = set.await {
                eprintln!("phone: muting: {error}");
                this.update(cx, |view, cx| {
                    if let Some(live) = view.live.as_mut().filter(|live| live.id == id) {
                        live.muted = !muted;
                    }
                    view.note(tr("The microphone could not be muted"), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Moves the call to the loudspeaker or back to the earpiece, through
    /// callaudio.
    fn toggle_speaker(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut().filter(|live| !live.ended()) else {
            return;
        };
        live.speaker = !live.speaker;
        let (id, speaker) = (live.id, live.speaker);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let set = async {
                let bus = zbus::Connection::session().await?;
                CallAudio1Proxy::new(&bus).await?.set_speaker(speaker).await
            };
            if let Err(error) = set.await {
                eprintln!("phone: speaker: {error}");
                this.update(cx, |view, cx| {
                    if let Some(live) = view.live.as_mut().filter(|live| live.id == id) {
                        live.speaker = !speaker;
                    }
                    view.note(tr("The call could not switch speakers"), cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Puts the call on hold or takes it off, through dmail. The button
    /// follows dmail's list, which shows the call held once the network
    /// has done it.
    fn toggle_hold(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref().filter(|live| !live.ended()) else {
            return;
        };
        let (Some(modem), Some(voice)) = (live.modem, self.voice.clone()) else {
            return;
        };
        let held = live.held;
        cx.spawn(async move |this, cx| {
            let done = if held {
                voice.resume(modem).await
            } else {
                voice.hold(modem).await
            };
            if let Err(error) = done {
                eprintln!("phone: hold: {error}");
                let note = if held {
                    tr("The call could not be taken off hold")
                } else {
                    tr("The call could not be put on hold")
                };
                this.update(cx, |view, cx| view.note(note, cx)).ok();
            }
        })
        .detach();
    }

    /// The call is over: it shows that it ended until its clock closes it.
    /// dmail logs it.
    fn finish(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(live) = self.live.as_mut().filter(|live| !live.ended()) else {
            return;
        };
        let talked = live.talked(now);
        live.phase = Phase::Ended(now, talked);
        live.keypad = false;
        cx.notify();
    }

    /// Takes the ended call off the screen.
    fn close_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.gone = self.live.take().and_then(|live| live.modem);
        self.trail.retain(|screen| *screen != Screen::Call);
        if self.screen == Screen::Call {
            self.go_back(window, cx);
        }
        // A call that waited behind it comes on screen. Started over the lock
        // screen for it, with none left, Phone leaves.
        self.follow_rows(window, cx);
        if self.locked && self.for_call && self.live.is_none() {
            window.remove_window();
        }
        cx.notify();
    }

    /// Opens the conversation with `number`.
    fn message(&mut self, number: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        if number.is_empty() {
            return self.note(tr("Not a phone number"), cx);
        }
        let peer = self.messages.read(cx).peer_of(number);
        self.visit(Screen::Conversation(peer), window, cx);
    }

    /// Opens `screen`, or goes back to it when it is right under the shown
    /// one: a person's page and their conversation lead to each other.
    fn visit(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if self.trail.last() == Some(&screen) {
            self.go_back(window, cx);
        } else {
            self.open(screen, window, cx);
        }
    }

    fn copy(&mut self, text: String, note: &'static str, cx: &mut Context<Self>) {
        self.overlay = None;
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.note(note, cx);
    }

    /// Copies a contact's details, to paste wherever they go.
    fn share(&mut self, index: usize, cx: &mut Context<Self>) {
        let contact = &self.people.all()[index];
        let mut text = contact.name.clone();
        if let Some(org) = &contact.organization {
            text.push_str(&format!("\n{org}"));
        }
        for phone in &contact.phones {
            text.push_str(&format!("\n{}: {}", tr(phone.kind.label()), phone.number));
        }
        for email in &contact.emails {
            text.push_str(&format!("\n{}: {}", tr(email.kind.label()), email.address));
        }
        if let Some(birthday) = &contact.birthday {
            text.push_str(&format!(
                "\n{}: {}",
                tr("Birthday"),
                data::birthday(birthday)
            ));
        }
        if let Some(note) = &contact.note {
            text.push_str(&format!("\n{note}"));
        }
        self.copy(text, tr("Contact copied"), cx);
    }

    fn toggle_favourite(&mut self, key: String, cx: &mut Context<Self>) {
        self.overlay = None;
        let favourite = self.favourites.contains(&key);
        self.favourites.set(&key, !favourite);
        self.contacts.reset(0);
        cx.notify();
    }

    fn delete_call(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.log.iter().position(|call| call.id == id) else {
            return;
        };
        if !self.log[index].sample {
            let Some(voice) = self.voice.clone() else {
                return self.note(tr("The modem service is not running"), cx);
            };
            cx.spawn(async move |this, cx| {
                if let Err(error) = voice.delete_logged_call(id).await {
                    eprintln!("phone: deleting a logged call: {error}");
                    this.update(cx, |view, cx| view.note(tr("Not deleted"), cx))
                        .ok();
                }
            })
            .detach();
        }
        let mut log = self.log.to_vec();
        log.remove(index);
        self.set_log(log, cx);
        self.note(tr("Deleted"), cx);
    }

    fn open(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        let leaving = self.screen.clone();
        if screen == leaving {
            return;
        }
        if screen.tab() {
            self.trail.clear();
            self.tab.set(recents::tab_name(&screen));
        } else {
            self.trail.push(leaving);
        }
        self.switch(screen, false, window, cx);
    }

    /// Back to the screen under the shown one; a call that is over is
    /// skipped.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut parent = self.trail.pop().unwrap_or(Screen::Recents);
        while parent == Screen::Call && self.live.is_none() {
            parent = self.trail.pop().unwrap_or(Screen::Recents);
        }
        self.switch(parent, true, window, cx);
    }

    /// Switches to `screen`: the shown one leaves as the new one arrives, in
    /// reverse when going `back`.
    fn switch(&mut self, screen: Screen, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let entrance = match &screen {
            Screen::Conversation(peer) => Entrance::Visit(peer.clone()),
            _ if back => Entrance::Resume,
            _ => Entrance::List,
        };
        self.switch_as(screen, entrance, back, window, cx);
    }

    /// [`Self::switch`], with what Messages shows when `screen` is its.
    fn switch_as(
        &mut self,
        screen: Screen,
        entrance: Entrance,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = None;
        self.search.update(cx, |search, cx| search.clear(cx));
        self.picker_search.update(cx, |search, cx| search.clear(cx));
        let slide = match (self.screen.tab_index(), screen.tab_index()) {
            // A conversation has no tab bar under it, and slides with none.
            _ if self.screen.messages() && !self.messages.read(cx).at_list() => None,
            (Some(from), Some(to)) => Some(if to > from { 1.0 } else { -1.0 }),
            _ => None,
        };
        let leaving = std::mem::replace(&mut self.screen, screen);
        if let Some(tab) = self.screen.tab_index() {
            if leaving.tab() {
                self.tab_indicator.set(tab, Instant::now());
            } else {
                self.tab_indicator.jump(tab);
            }
        }
        self.top_away = ScrollAway::shown(self.scrolled(&self.screen).unwrap_or(0.0));
        let clock = self.look.tween(0);
        let call_bar = self.call_behind(&leaving);
        // Leaving search closes the on-screen keyboard.
        window.focus(&self.focus_handle, cx);
        let (enters, leaves) = (self.screen.messages(), leaving.messages());
        let reading = !self.locked;
        self.messages.update(cx, |messages, cx| {
            if enters {
                let arrival = Arrival {
                    clock,
                    launch: false,
                    back,
                    leaving: None,
                    slide,
                    call_bar,
                };
                messages.enter(entrance, arrival, reading, window, cx);
            } else if leaves {
                messages.leave(cx);
            }
        });
        self.arrival = Arrival {
            clock,
            launch: false,
            back,
            call_bar,
            leaving: Some(leaving),
            slide,
        };
        self.turn_page(cx);
        cx.notify();
    }

    /// Does what was asked from outside, by another start of Phone or by a
    /// notification.
    pub fn show_asked(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        match asked {
            Asked::Nothing => {}
            Asked::Keypad(number) => self.show_number(number, window, cx),
            Asked::Messages => self.open(Screen::Messages, window, cx),
            Asked::Conversation(peer) => self.show_conversation(&peer, window, cx),
            Asked::Cards(file) => self.show_cards(file.into(), window, cx),
        }
    }

    /// Shows the contact of a vCard file, or a new one with what the card
    /// says when it is not in the contacts. Asks whether to import the
    /// contacts of a file with several.
    fn show_cards(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let read = file.clone();
            let cards = cx.background_spawn(async move { Contacts::read_file(&read) });
            let cards = cards.await.unwrap_or_else(|error| {
                eprintln!("phone: reading {}: {error}", file.display());
                Vec::new()
            });
            let _ = this.update_in(cx, |view, window, cx| {
                match <[_; 1]>::try_from(cards) {
                    Ok([card]) => match view.contact_on(&card) {
                        Some(key) => {
                            view.overlay = None;
                            view.open(Screen::Person(Who::Contact(key)), window, cx);
                        }
                        None => view.new_from_card(card, window, cx),
                    },
                    Err(cards) if cards.is_empty() => {
                        view.note(tr("Could not read the contact"), cx)
                    }
                    Err(cards) => {
                        view.open(Screen::Contacts, window, cx);
                        let count = cards.len();
                        view.show(Overlay::Confirm(Confirm::Import { file, count }), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The contact a raw vCard block is the card of, by key.
    fn contact_on(&self, card: &[String]) -> Option<String> {
        let card = vcard::parse_block(card)?;
        let index = self.people.all().iter().position(|contact| {
            if card.uid.is_some() {
                contact.uid == card.uid
            } else {
                contact.name == card.name && contact.phones == card.phones
            }
        })?;
        Some(self.people.key(index).to_owned())
    }

    /// Shows the conversation with `peer`, the conversations under it.
    fn show_conversation(&mut self, peer: &str, window: &mut Window, cx: &mut Context<Self>) {
        let peer = self.messages.read(cx).peer_of(peer);
        self.trail.clear();
        self.overlay = None;
        if self.screen.messages() {
            self.screen = Screen::Messages;
            self.tab_indicator.jump(1);
            return self
                .messages
                .update(cx, |messages, cx| messages.open_peer(peer, window, cx));
        }
        self.switch_as(Screen::Messages, Entrance::Show(peer), false, window, cx);
    }

    /// Shows `number` on the keypad, as asked from outside by `phone
    /// <number>` while Phone runs.
    fn show_number(&mut self, number: String, window: &mut Window, cx: &mut Context<Self>) {
        self.typed = keypad::keyable(&number);
        self.open(Screen::Keypad, window, cx);
    }

    /// What the search bar holds, when it holds anything.
    fn searched(&self, cx: &App) -> bool {
        !self.search.read(cx).text().trim().is_empty()
    }

    /// Clears the search bar and lets go of it, which puts the keyboard
    /// away.
    fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.clear(cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Clears the contact picker's search field and unfocuses it.
    pub(super) fn end_picker_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_search.update(cx, |search, cx| search.clear(cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Denial's Back gesture, Escape and the top group's back button: undoes
    /// the innermost state. An overlay closes; then the search bar clears and
    /// lets go; then the screen pops; on a tab, the window closes. A call
    /// goes on behind the screens it goes back to.
    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        // Over the lock screen only the call shows.
        if self.locked {
            return;
        }
        let typing = self.search.focus_handle(cx).is_focused(window);
        let typing_picker = self.picker_search.focus_handle(cx).is_focused(window);
        let picker_searched = !self.picker_search.read(cx).text().trim().is_empty();
        if self.overlay.is_some() {
            self.dismiss(cx);
        } else if self.screen.searchable() && (typing || self.searched(cx)) {
            self.end_search(window, cx);
        } else if matches!(self.screen, Screen::PickContact(_))
            && (typing_picker || picker_searched)
        {
            self.end_picker_search(window, cx);
        } else if self.screen.messages()
            && self
                .messages
                .update(cx, |messages, cx| messages.back(window, cx))
        {
            // It had something of its own to undo.
        } else if self.screen.tab() {
            window.remove_window();
        } else {
            self.go_back(window, cx);
        }
    }

    /// Digits typed on a hardware keyboard go to the keypad, or out as tones
    /// during a call.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if self.overlay.is_some() || keystroke.modifiers.control || keystroke.modifiers.alt {
            return;
        }
        if self.locked && self.screen != Screen::Call {
            return;
        }
        let typed = keystroke.key_char.as_deref().and_then(keypad::key);
        match (&self.screen, keystroke.key.as_str()) {
            (Screen::Keypad, "backspace") => {
                self.key_feedback.tap(KeyId::Backspace, Instant::now());
                self.erase(false, cx);
            }
            (Screen::Keypad, "enter") => {
                self.key_feedback.tap(KeyId::Call, Instant::now());
                self.dial_typed(window, cx);
            }
            (Screen::Keypad, _) if let Some(key) = typed => self.keyboard_key(key, cx),
            (Screen::Call, _) if let Some(key) = typed.filter(|&key| key != '+') => {
                self.key_feedback.tap(KeyId::Tone(key), Instant::now());
                self.tone(key, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn show(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        self.overlay = Some((overlay, self.look.tween(0)));
        cx.notify();
    }

    /// Lifts `held`, or drops it when it is lifted already.
    fn hold(&mut self, held: Held, cx: &mut Context<Self>) {
        let overlay = Overlay::Held(held);
        self.overlay = match &self.overlay {
            Some((shown, _)) if *shown == overlay => None,
            _ => Some((overlay, self.look.tween(0))),
        };
        cx.notify();
    }

    fn confirmed(&mut self, confirm: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        match confirm {
            Confirm::DeleteCall(id) => self.delete_call(id, cx),
            Confirm::DeleteContact { key, .. } => self.delete_contact(key, window, cx),
            Confirm::Import { file, .. } => self.import_files(vec![file], cx),
        }
        cx.notify();
    }

    /// Shows `note` on a chip above the bottom zone for a moment.
    fn note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        if self.screen.messages() {
            let note = note.into();
            return self
                .messages
                .update(cx, |messages, cx| messages.note(note, cx));
        }
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(motion::NOTICE))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.notice = None;
                cx.notify();
            });
        });
        self.notice = Some((note.into(), self.look.tween(motion::CHIP_FADE), hide));
        cx.notify();
    }

    /// Follows the keyboard to its new height, over the shell's motion there.
    fn keyboard_moved(
        &mut self,
        inset: KeyboardInset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The user put the keyboard away, by dragging it down or with Back:
        // the field it typed into lets go of the focus, so a tap brings it back.
        if inset.height == px(0.) && self.keyboard.to > 0.0 {
            window.focus(&self.focus_handle, cx);
        }
        self.keyboard = Keyboard {
            from: self.keyboard.height(Instant::now()),
            to: f32::from(inset.height),
            motion: self.look.tween(inset.duration.as_millis() as u64),
        };
        cx.notify();
    }

    fn animating(&self, now: Instant) -> bool {
        let tweens = [
            self.overlay
                .as_ref()
                .map(|(_, lift)| lift.segment(0, motion::DIM)),
            self.notice.as_ref().map(|(_, fade, _)| *fade),
            Some(self.keyboard.motion),
        ];
        self.arrival.running(now)
            || self.tab_indicator.running()
            || self.key_feedback.running(now, self.look.duration_scale)
            || tweens.iter().flatten().any(|tween| tween.running(now))
    }

    /// Item `index` of a screen's content: where it is while the screen comes
    /// or goes, and dimmed behind an overlay unless it is what the overlay is
    /// about.
    fn item_motion(&self, layer: Layer, index: usize, lifted: bool, now: Instant) -> Motion {
        let motion = match layer {
            Layer::Shown => self.arrival.item(index, now),
            Layer::Leaving => self.arrival.leaving_item(now),
        };
        let dim = if lifted || !layer.live() {
            1.0
        } else {
            denial_look::lerp(1.0, motion::DIM_ALPHA, self.dim(now))
        };
        Motion {
            opacity: motion.opacity * dim,
            ..motion
        }
    }

    /// The bars that stay on the gesture zone under `screen`'s content, lp
    /// from their lower edge to their top: the tab bar, and the bar of a call
    /// going on behind; 0 when there are none.
    fn fixed_zone(&self, screen: &Screen) -> f32 {
        match (screen.tab(), self.call_behind(screen)) {
            (true, true) => TAB_BAR + INSET + GROUP_HEIGHT,
            (true, false) => TAB_BAR,
            (false, true) => GROUP_HEIGHT,
            (false, false) => 0.0,
        }
    }

    /// How far `screen`'s list is scrolled, lp, when it has the search bar.
    fn scrolled(&self, screen: &Screen) -> Option<f32> {
        let list = match screen {
            Screen::Recents => &self.recents,
            Screen::Contacts => &self.contacts,
            _ => return None,
        };
        Some(-f32::from(list.scroll_px_offset_for_scrollbar().y))
    }

    /// Moves the search bar with the shown list's scroll. It stays while
    /// the search is in use.
    fn follow_scroll(&mut self, window: &Window, cx: &App) {
        let offset = self.scrolled(&self.screen);
        let searching = self.searched(cx) || self.search.focus_handle(cx).is_focused(window);
        match offset {
            Some(offset) if !searching => {
                self.top_away
                    .follow(offset, self.status_top + INSET + GROUP_HEIGHT);
            }
            offset => self.top_away = ScrollAway::shown(offset.unwrap_or(0.0)),
        }
    }

    /// Over a screen's first island: the status bar, the top group and the
    /// gap under it. Screens reach the window's top, so what scrolls passes
    /// under the top group and the status bar.
    pub(super) fn screen_top(&self) -> f32 {
        self.status_top + INSET + content_top()
    }

    /// Over a list's first item, whose island keeps `ISLAND_GAP` over
    /// itself: the rest of [`Self::screen_top`].
    pub(super) fn first_item_top(&self) -> f32 {
        self.screen_top() - ISLAND_GAP
    }

    /// Padding under the last island of `screen`'s scrolling content: clear
    /// of its bars and of the keyboard.
    fn bottom_padding(&self, screen: &Screen, now: Instant) -> f32 {
        content_bottom(self.keyboard.height(now), self.fixed_zone(screen), 0.0)
    }

    /// Where `screen`'s bottom zone sits, lp above the window's lower edge:
    /// on its bars, or on the gesture zone or the keyboard.
    fn zone_inset(&self, screen: &Screen, now: Instant) -> f32 {
        let fixed = self.fixed_zone(screen);
        let bars = if fixed > 0.0 { fixed + INSET } else { 0.0 };
        (GESTURE_INSET + bars).max(self.keyboard.height(now) + KEYBOARD_GAP)
    }

    /// One screen: its content, which scrolls from the window's top edge to
    /// its lower one, under the status bar, the top group, the bars and the
    /// keyboard, and its bottom zone. Between tabs it slides sideways as a whole.
    fn layer(
        &self,
        screen: &Screen,
        layer: Layer,
        viewport: (f32, f32),
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, _) = viewport;
        let id = match layer {
            Layer::Shown => "shown",
            Layer::Leaving => "leaving",
        };
        let left = px(self.arrival.shift(layer, width, now));
        if screen.messages() {
            let screens = self
                .messages
                .update(cx, |messages, cx| messages.screens(layer, now, cx));
            return div()
                .id(id)
                .absolute()
                .top_0()
                .bottom_0()
                .left(left)
                .w_full()
                .children(screens)
                .into_any_element();
        }
        let content = match screen {
            Screen::Recents | Screen::Contacts if self.searched(cx) && layer.live() => {
                self.found_list(screen, layer, cx)
            }
            Screen::Recents => self.recents_list(layer, now, cx),
            Screen::Contacts => self.contacts_list(layer, now, cx),
            Screen::Keypad | Screen::Messages | Screen::Conversation(_) => div().into_any_element(),
            Screen::Person(who) => self.person(who, layer, now, cx),
            Screen::Edit => self.edit_screen(layer, now, cx),
            Screen::PickContact(number) => self.pick_contact_list(number, layer, now, cx),
            Screen::Call => self.call_screen(layer, now),
        };
        let bottom = match layer {
            Layer::Shown => self.arrival.bottom(now),
            Layer::Leaving => self.arrival.leaving_bottom(now),
        };
        let mut layer_div = div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .left(left)
            .w_full()
            .child(content)
            .child(self.bottom_zone(screen, layer, viewport, bottom, now, cx));
        if layer.live() {
            layer_div = layer_div.on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)));
        }
        layer_div.into_any_element()
    }

    /// What sits on the bars at the bottom, or on the gesture zone: the
    /// keypad and its Call, the in-call controls, the notice chip over them,
    /// and a confirmation in their place. Only text fields ride on the
    /// keyboard, and none is down here, so it stays under the keys.
    fn bottom_zone(
        &self,
        screen: &Screen,
        layer: Layer,
        viewport: (f32, f32),
        motion: Motion,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let confirming = layer.live() && matches!(self.overlay, Some((Overlay::Confirm(_), _)));
        let content = match screen {
            _ if confirming => None,
            Screen::Keypad => Some(self.keypad(layer, viewport, now, cx).into_any_element()),
            Screen::Call => self.call_controls(layer, viewport.0, now, cx),
            _ => None,
        };
        let notice = self
            .notice
            .as_ref()
            .filter(|_| layer.live())
            .map(|(note, fade, _)| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(gpui::relative(1.))
                    .pb(px(INSET))
                    .flex()
                    .justify_center()
                    .opacity(fade.progress(now))
                    .child(denial_look_gpui::chip(&self.look).child(note.clone()))
            });
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-motion.offset))
            .px(px(INSET))
            .pb(px(self.zone_inset(screen, now)))
            .opacity(motion.opacity)
            .children(notice)
            .children(content)
    }

    /// A confirmation, over everything.
    fn confirm_sheet(&self, now: Instant, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Some((Overlay::Confirm(confirm), lift)) = &self.overlay else {
            return None;
        };
        Some(self.confirm_layer(
            decelerate(lift.segment(0, motion::DIM).progress(now)),
            bottom_inset(self.keyboard.height(now)),
            true,
            self.dialog(confirm, cx),
            cx,
        ))
    }

    /// The bars on the gesture zone: the tab bar on the tabs, and over it, or
    /// alone elsewhere, the bar of a call going on behind. Between tabs they
    /// stay; to and from other screens they drop away and rise in.
    fn bars(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let leaving = self
            .arrival
            .leaving
            .as_ref()
            .filter(|_| self.arrival.gone(now).is_some());
        let gone = self.arrival.gone(now).unwrap_or(1.0);
        // A conversation opened from the list has no tab bar under it.
        let at_list = self.messages.read(cx).at_list();
        let barred = |screen: &Screen| screen.tab() && (*screen != Screen::Messages || at_list);
        let shown_tab = barred(&self.screen);
        let leaving_tab = leaving.is_some_and(barred);
        // The tab bar, and how much of it is up: it slides up from under the
        // window's edge, stays, or slides back down. The call bar sits on
        // what is up of it.
        let (tabs, up) = match (shown_tab, leaving_tab) {
            _ if self.screen == Screen::Messages && leaving.is_none() => {
                let layer = if shown_tab {
                    Layer::Shown
                } else {
                    Layer::Leaving
                };
                let up = self.messages.read(cx).tabs_up(now);
                ((up > 0.0).then_some((&self.screen, layer)), up)
            }
            (true, false) if leaving.is_some() => (
                Some((&self.screen, Layer::Shown)),
                self.arrival.bottom(now).opacity,
            ),
            (true, _) => (Some((&self.screen, Layer::Shown)), 1.0),
            (false, true) => (leaving.map(|screen| (screen, Layer::Leaving)), 1.0 - gone),
            (false, false) => (None, 0.0),
        };
        let height = GESTURE_INSET + TAB_BAR;
        let tab_bar = tabs.map(|(screen, layer)| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-(1.0 - up) * height))
                .child(self.tab_bar(screen, layer, cx))
        });
        // The call bar, while a call goes on behind the shown screen or the
        // leaving one.
        let call_bar = self
            .live
            .as_ref()
            .filter(|live| !live.ended())
            .and_then(|_| {
                let motion = match (self.screen == Screen::Call, leaving == Some(&Screen::Call)) {
                    (false, true) => self.arrival.bottom(now),
                    (false, false) => STILL,
                    (true, false) if leaving.is_some() && self.arrival.call_bar => {
                        self.arrival.leaving_bottom(now)
                    }
                    (true, _) => return None,
                };
                let layer = if self.screen == Screen::Call {
                    Layer::Leaving
                } else {
                    Layer::Shown
                };
                let lift = up * (TAB_BAR + INSET);
                Some(
                    div()
                        .absolute()
                        .left(px(INSET))
                        .right(px(INSET))
                        .bottom(px(GESTURE_INSET + lift - motion.offset))
                        .opacity(motion.opacity)
                        .children(self.call_bar(layer, now, cx)),
                )
            });
        div()
            .absolute()
            .inset_0()
            .children(tab_bar)
            .children(call_bar)
    }

    /// A call is going on behind `screen`, and its bar shows there.
    fn call_behind(&self, screen: &Screen) -> bool {
        *screen != Screen::Call && self.live.as_ref().is_some_and(|live| !live.ended())
    }

    /// The top of the window: on the tabs the search bar, where they have
    /// it, and the round menu button; on other screens the top group. The
    /// search bar stays between Recents and Contacts and slides with its
    /// screen to and from the keypad; the rest cross-fades.
    fn top_area(&self, width: f32, now: Instant, cx: &mut Context<Self>) -> Div {
        let leaving = self
            .arrival
            .leaving
            .as_ref()
            .filter(|_| self.arrival.gone(now).is_some());
        let out = self.arrival.gone(now).map_or(1.0, |gone| {
            let out = self
                .arrival
                .clock
                .segment(0, motion::GROUP_OUT)
                .progress(now);
            1.0 - out.max(gone)
        });
        let shown_in = self.arrival.group(now);
        let mut area = div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT));
        // The tabs' search bars and menu button.
        let tabs = [
            Some((&self.screen, Layer::Shown)),
            leaving.map(|screen| (screen, Layer::Leaving)),
        ];
        let tabs: Vec<_> = tabs
            .into_iter()
            .flatten()
            .filter(|(s, _)| s.own_tab())
            .collect();
        let sliding = leaving.is_some() && self.arrival.slide.is_some();
        if let Some(&(_, first_layer)) = tabs.first() {
            let opacity = match first_layer {
                _ if sliding => 1.0,
                Layer::Shown => shown_in,
                Layer::Leaving => out,
            };
            // Beside Messages, which has a top group of its own, all of it
            // slides with its screen.
            let whole = sliding && tabs.len() == 1;
            let row_shift = if whole {
                self.arrival.shift(first_layer, width, now)
            } else {
                0.0
            };
            let both = tabs.len() == 2 && tabs.iter().all(|(s, _)| s.searchable());
            let mut bars = div().relative().flex_1().min_w_0().h_full();
            for &(screen, layer) in &tabs {
                if !screen.searchable() || (both && layer == Layer::Leaving) {
                    continue;
                }
                let shift = if both || whole {
                    0.0
                } else {
                    self.arrival.shift(layer, width, now)
                };
                bars = bars.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(shift))
                        .w_full()
                        .flex()
                        .child(self.search_bar(layer, cx)),
                );
            }
            let live = self.screen.own_tab();
            let add_progress = match (
                self.screen == Screen::Contacts,
                leaving == Some(&Screen::Contacts),
                self.arrival.slide.is_some() && !whole,
            ) {
                (true, _, true) => self.arrival.gone(now).unwrap_or(1.0),
                (true, _, false) => 1.0,
                (false, true, true) => 1.0 - self.arrival.gone(now).unwrap_or(1.0),
                (false, true, false) => 1.0,
                (false, false, _) => 0.0,
            };
            let add_slot = (add_progress > 0.0).then(|| {
                let btn = self.round(
                    "add-contact",
                    Icon::Plus,
                    Fill::Accent,
                    GROUP_HEIGHT,
                    live && self.screen == Screen::Contacts,
                    cx,
                    |this, window, cx| this.new_contact(None, window, cx),
                );
                div()
                    .flex_none()
                    .w(px(GROUP_HEIGHT * add_progress))
                    .h(px(GROUP_HEIGHT))
                    .ml(px(INSET * add_progress))
                    .opacity(add_progress)
                    .when(add_progress < 1.0, |slot| slot.overflow_hidden())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(btn)
            });
            area = area.child(
                div()
                    .absolute()
                    .left(px(row_shift))
                    .right(px(-row_shift))
                    .top(px(-self.top_away.away()))
                    .bottom(px(self.top_away.away()))
                    .flex()
                    .opacity(opacity)
                    .child(bars)
                    .children(add_slot)
                    .child(
                        div()
                            .flex_none()
                            .ml(px(INSET))
                            .child(self.menu_button(live, cx)),
                    ),
            );
        }
        // The top group of a screen under another.
        let grouped = [
            leaving
                .filter(|screen| screen.grouped())
                .map(|screen| (screen, Layer::Leaving)),
            self.screen
                .grouped()
                .then_some((&self.screen, Layer::Shown)),
        ];
        let grouped: Vec<_> = grouped.into_iter().flatten().collect();
        if !grouped.is_empty() {
            let opacity = match grouped.as_slice() {
                [_, _] => 1.0,
                [(_, Layer::Shown)] => shown_in,
                _ => out,
            };
            let mut group = denial_look_gpui::glass_group(&self.look)
                .size_full()
                .relative()
                .opacity(opacity);
            let both = grouped.len() == 2;
            for (screen, layer) in grouped {
                let contents = match layer {
                    _ if !both => 1.0,
                    Layer::Shown => shown_in,
                    Layer::Leaving => out,
                };
                group = group.child(
                    div()
                        .id(match layer {
                            Layer::Shown => "shown-top",
                            Layer::Leaving => "leaving-top",
                        })
                        .absolute()
                        .inset_0()
                        .opacity(contents)
                        .child(self.top_contents(screen, layer, cx)),
                );
            }
            area = area.child(group);
        }
        area
    }

    /// Messages' top group, while Messages is on screen or leaves it.
    fn messages_top(&self, width: f32, now: Instant, cx: &mut Context<Self>) -> Option<Div> {
        let gone = self.arrival.gone(now);
        let leaving = self.arrival.leaving.as_ref().filter(|_| gone.is_some());
        let sliding = leaving.is_some() && self.arrival.slide.is_some();
        let (layer, fade) = if self.screen.messages() {
            (Layer::Shown, self.arrival.group(now))
        } else if leaving.is_some_and(Screen::messages) {
            (Layer::Leaving, 1.0 - gone.unwrap_or(1.0))
        } else {
            return None;
        };
        let opacity = if sliding { 1.0 } else { fade };
        let shift = self.arrival.shift(layer, width, now);
        Some(self.messages.update(cx, |messages, cx| {
            messages.top_group(layer, shift, opacity, now, cx)
        }))
    }

    /// What the top group holds on a screen under another.
    fn top_contents(&self, screen: &Screen, layer: Layer, cx: &mut Context<Self>) -> Div {
        match screen {
            Screen::Person(who) => self.person_top(who, layer, cx),
            Screen::Edit => self.edit_top(layer, cx),
            Screen::PickContact(_) => self.pick_contact_top(layer, cx),
            Screen::Call => self.titled_top(tr("Phone call"), layer, cx),
            Screen::Recents
            | Screen::Messages
            | Screen::Contacts
            | Screen::Keypad
            | Screen::Conversation(_) => self.top_row(),
        }
    }

    /// Takes what each list shows for this frame.
    fn take_items(&mut self, cx: &mut Context<Self>) {
        let contacts = self.screen == Screen::Contacts
            || self.arrival.leaving.as_ref() == Some(&Screen::Contacts);
        if contacts {
            self.entries = self.contact_entries();
        }
        self.found_items = if self.searched(cx) {
            self.find_items(cx)
        } else {
            Vec::new()
        };
        self.picker_items = if matches!(self.screen, Screen::PickContact(_)) {
            self.pick_contact_items(cx)
        } else {
            Vec::new()
        };
        for (state, count) in [
            (&self.recents, self.log.len()),
            (&self.contacts, self.entries.len()),
            (&self.found, self.found_items.len()),
            (&self.picker_list, self.picker_items.len()),
        ] {
            if state.item_count() != count {
                state.splice(0..state.item_count(), count);
            }
        }
    }
}

impl Render for Calls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.key_feedback.prune(now, self.look.duration_scale);
        self.tab_indicator.advance(now);
        let size = window.viewport_size();
        let viewport = (f32::from(size.width), f32::from(size.height));
        let root = div()
            .size_full()
            .relative()
            .key_context("Calls")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .on_key_down(cx.listener(Self::key_down))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground));
        // Denial shows this window over its lock screen for a call: nothing
        // else may be in it, not even a screen on its way out.
        if self.locked {
            if self.animating(now) {
                window.request_animation_frame();
            }
            let call = self
                .live
                .is_some()
                .then(|| self.layer(&Screen::Call, Layer::Shown, viewport, now, cx));
            return root.children(call);
        }
        self.follow_today(cx);
        let leaving = self
            .arrival
            .leaving
            .clone()
            .filter(|_| self.arrival.gone(now).is_some());
        let mut moving = self.animating(now);
        if self.screen.messages() || leaving.as_ref().is_some_and(Screen::messages) {
            let stage = Stage {
                status_top: self.status_top,
                keyboard: self.keyboard,
                call_bar: self.live.as_ref().is_some_and(|live| !live.ended()),
                leaving: (!self.screen.messages()).then(|| {
                    let arrival = &self.arrival;
                    (arrival.leaving_item(now), arrival.leaving_bottom(now))
                }),
            };
            moving |= self
                .messages
                .update(cx, |messages, cx| messages.prepare(stage, now, cx));
        }
        if moving {
            window.request_animation_frame();
        }
        self.take_items(cx);
        self.follow_scroll(window, cx);
        let leaving = leaving.map(|screen| self.layer(&screen, Layer::Leaving, viewport, now, cx));
        let shown = self.layer(&self.screen.clone(), Layer::Shown, viewport, now, cx);
        let over = if self.screen.messages() {
            self.messages
                .update(cx, |messages, cx| messages.overlays(now, cx))
        } else {
            Vec::new()
        };
        root.children(leaving)
            .child(shown)
            .child(self.bars(now, cx))
            .child(self.top_area(viewport.0, now, cx))
            .children(self.messages_top(viewport.0, now, cx))
            .children(self.menu(now, cx))
            .children(self.confirm_sheet(now, cx))
            .children(self.kind_picker_sheet(now, cx))
            .children(over)
    }
}
