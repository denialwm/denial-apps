//! Messages: Phone's conversations. Its state, its line to dmail, what each
//! action does, and how its screens are stacked and animated. It has no
//! window of its own: Calls, Phone's root view, holds it, gives it the look,
//! the contacts and the call log, and draws its layers as those of the
//! Messages tab and of a conversation opened from somebody's page. The
//! screens are drawn in the modules below, all to Denial's mobile materials
//! (Islands, denial/docs/MOBILE_APP_MATERIALS.md).

mod list;
mod parts;
mod settings;
mod thread;

use denial_look::words::{fill, tr};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ::phone::dmail::{
    BlockedRow, ConversationPartRow, ConversationRow, FoundRow, MessageRow, Messages1Proxy,
    Modem1Proxy,
};
use denial_contacts::{dialable, same_number};
use denial_look::mobile::{
    COMPOSER_HEIGHT, GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP, KEYBOARD_GAP, ScrollAway, TAB_BAR,
    bottom_inset, content_bottom, content_top,
};
use denial_look::{INSET, Look, motion};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::motion::{Notice as NoticeMotion, Overlay as OverlayMotion};
use denial_look_gpui::{Icon, glass_group};
use futures_lite::{Stream, StreamExt};
use gpui::{
    AnyElement, App, AsyncApp, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, Image, ImageSource, ListAlignment, ListOffset, ListState, SharedString, Stateful,
    Subscription, Task, WeakEntity, Window, canvas, div, prelude::*, px,
};

use crate::conversations::{self, Conversation, Message};
use crate::data::{self, Call, Written};
use crate::detect::Kind;
use crate::local::{Drafts, Peers};
use crate::people::People;
use crate::pieces::Pieces;
use crate::sims::{Sims, Sims1Proxy};
use crate::stage::{Arrival, Keyboard, Layer, Motion};

/// Messages read at a time: the newest when a thread opens, then older ones
/// as it scrolls up.
const PAGE: u32 = 60;
/// Newest messages reread after a send or a received message.
const TAIL: u32 = 20;
/// Older messages load once one of a thread's first this many shows.
const OLDER_MARGIN: usize = 8;
/// Search hits asked of dmail at a time.
const HITS: u32 = 50;
/// Messages of the blocked folder read at a time.
const BLOCKED_PAGE: u32 = 100;
/// Lines the composer grows to before it scrolls.
const COMPOSER_LINES: usize = 6;
const NOT_RUNNING: &str = "The modem service is not running";

#[derive(Clone, PartialEq)]
enum Screen {
    /// The conversations; with text in the search field, what it finds.
    List,
    Archived,
    /// Picking who a new conversation goes to.
    Compose,
    /// The conversation with this peer.
    Thread(String),
    Settings,
    /// Messages from blocked senders.
    Blocked,
}

/// What Messages asks of Phone, which holds it.
pub(crate) enum Ask {
    /// Call this number.
    Dial(String),
    /// Show the page of whom this number reaches.
    Person(String),
    /// Add this number to the contacts.
    AddContact(String),
    /// Show the samples, or take them away.
    Samples(bool),
    /// Back, from a conversation Phone opened over another screen.
    Back,
}

/// What Messages shows as it comes on screen.
pub(crate) enum Entrance {
    /// What it showed last, before any conversation Phone opened over it.
    Resume,
    /// The conversations.
    List,
    /// The conversation with this peer, over what it showed.
    Visit(String),
    /// The conversation with this peer, the list under it.
    Show(String),
}

/// What Phone lays Messages out in, for a frame.
pub(crate) struct Stage {
    pub status_top: f32,
    pub keyboard: Keyboard,
    /// The bar of a call going on is on the gesture zone.
    pub call_bar: bool,
    /// Where Messages' islands and its bottom zone are while Phone shows
    /// another screen in its place.
    pub leaving: Option<(Motion, Motion)>,
}

/// What Phone shares with Messages.
pub(crate) struct Shared {
    pub look: Rc<Look>,
    pub people: Rc<People>,
    pub log: Rc<Vec<Call>>,
    pub focus_handle: FocusHandle,
    pub samples: bool,
}

/// A conversation as somebody's page shows it.
pub(crate) struct Talk {
    pub peer: String,
    pub preview: String,
    pub written: Written,
    pub unread: bool,
}

/// Messages of a conversation, newest first, and the SIM of each by its id.
type Page = (Vec<MessageRow>, HashMap<u64, u8>);

/// An item of the open thread, top to bottom: a message of its conversation
/// or a call with its peer, by id and by its place among those.
#[derive(Clone, Copy)]
struct Line {
    call: bool,
    id: u64,
    ix: usize,
}

/// The app's line to dmail, which keeps the messages.
enum Link {
    Connecting,
    Ready(Messages1Proxy<'static>),
    /// Why dmail cannot be reached.
    Unavailable(&'static str),
}

enum Event {
    /// dmail started (true) or went away.
    Owner(bool),
    Modem(String),
    Reports(bool),
    Received(String),
    Changed(u64, String),
    Read(String),
    Deleted(String),
    Archived(String, bool),
    BlockedChanged,
}

/// What a long press lifted.
#[derive(Clone, PartialEq)]
enum Held {
    /// A message in a thread or in the blocked folder.
    Message(u64),
    Conversation(String),
}

/// Something that cannot be undone, asked about first.
#[derive(Clone, PartialEq)]
enum Confirm {
    DeleteMessage(u64),
    DeleteConversation(String),
    Block(String),
}

/// What sits over the screen and dims the rest of it.
#[derive(Clone, PartialEq)]
enum Overlay {
    /// Lifted, with its actions under it.
    Held(Held),
    /// The list's menu, under the top group.
    Menu,
    Confirm(Confirm),
    /// A message's picture, by message id and index, over the whole screen.
    Picture(u64, u32),
}

/// Someone a new conversation can go to.
struct Candidate {
    /// The number or sender name the conversation goes to.
    peer: String,
    /// The contact's name, else the peer.
    title: String,
    /// The conversation's last message, or which of the contact's numbers.
    detail: String,
    /// A number typed in, which no conversation or contact has yet.
    typed: bool,
}

/// An item of the search results, top to bottom.
enum Found {
    Chip(String),
    /// One of dmail's hits.
    Hit(usize),
    /// A conversation whose name or number matches.
    Conversation(usize),
}

pub(crate) struct Messages {
    look: Rc<Look>,
    /// Phone's own: what holds the focus while no field does.
    focus_handle: FocusHandle,
    /// Conversations dmail has no message in yet, then dmail's, newest first.
    conversations: Vec<Conversation>,
    link: Link,
    /// dmail's modem state; sending needs `registered`.
    modem: String,
    /// The SIMs to choose from.
    sims: Rc<Sims>,
    /// Whether dmail asks for delivery reports.
    delivery_reports: bool,
    /// The numbers and sender names dmail blocks.
    blocked: Vec<String>,
    /// The blocked folder, newest first: read for the settings screens.
    blocked_messages: Vec<(BlockedRow, Written)>,
    /// The contacts, for names and photos.
    people: Rc<People>,
    /// The call log, newest first.
    log: Rc<Vec<Call>>,
    /// Pictures that came with messages, by message id and index, read
    /// from dmail as their conversations load.
    pictures: HashMap<(u64, u32), Picture>,
    search: Entity<TextInput>,
    /// The search text dmail was last asked about.
    query: String,
    /// dmail's hits, newest first, and the text they were found for.
    hits: (String, Vec<(FoundRow, Written)>),
    /// The number a new conversation goes to.
    recipient: Entity<TextInput>,
    composer: Entity<TextInput>,
    drafts: Drafts,
    pins: Peers,
    /// Conversations marked unread here; dmail cannot mark them.
    marked: Peers,
    /// The made-up conversations of `samples` are shown.
    samples: bool,
    /// The list's top group holds the search field.
    searching: bool,
    /// The top group leaves as the conversations scroll on, and comes back
    /// as they scroll back.
    top_away: ScrollAway,
    /// The status bar's height over the window, where Messages lays itself
    /// out under it.
    status_top: f32,
    overlay: OverlayMotion<Overlay>,
    /// A short note above the bottom zone, until its task hides it.
    notice: NoticeMotion<SharedString>,
    notice_seq: u64,
    _notice_timer: Task<()>,
    screen: Screen,
    /// What was shown before a conversation Phone opened over another
    /// screen, while that one is up.
    home: Option<Screen>,
    /// It is on screen and the session is unlocked: an open thread is read.
    reading: bool,
    arrival: Arrival<Screen>,
    call_bar: bool,
    leaving: Option<(Motion, Motion)>,
    /// The on-screen keyboard, which the composer rides on.
    keyboard: Keyboard,
    /// How tall the thread's composer was last drawn, lp, for the thread to
    /// end above it.
    composer_height: Rc<Cell<f32>>,
    rows: ListState,
    archive: ListState,
    found: ListState,
    candidates: ListState,
    /// The blocked folder's messages.
    blocked_list: ListState,
    /// The open thread, one item per line of `timeline`, kept at the bottom
    /// like a chat.
    thread_list: ListState,
    timeline: Vec<Line>,
    /// What each list's items are, as of the last frame: indices into
    /// `conversations` for `rows` and `archive`.
    shown: Vec<usize>,
    archived_shown: Vec<usize>,
    found_items: Vec<Found>,
    candidate_items: Vec<Candidate>,
    _follow: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Ask> for Messages {}

impl Pieces for Messages {
    fn look(&self) -> &Look {
        &self.look
    }

    fn people(&self) -> &People {
        &self.people
    }

    fn dim(&self, now: Instant) -> f32 {
        self.overlay.progress(now)
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.overlay.is_open() {
            self.overlay.close_with(motion::OUT, &self.look);
            cx.notify();
        }
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.back(window, cx) {
            cx.emit(Ask::Back);
        }
    }
}

impl Messages {
    /// Messages on its list, reaching for dmail.
    pub fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Shared {
            look,
            people,
            log,
            focus_handle,
            samples,
        } = shared;
        let search = cx.new(|cx| TextInput::new(tr("Search"), &look, 1, cx));
        let recipient = cx.new(|cx| TextInput::new(tr("Name or phone number"), &look, 1, cx));
        let composer = cx.new(|cx| TextInput::new(tr("Message"), &look, COMPOSER_LINES, cx));
        let subscriptions = vec![
            cx.observe(&search, |this, _, cx| this.find(cx)),
            cx.observe(&recipient, |this, _, cx| {
                this.candidates.reset(0);
                cx.notify()
            }),
            cx.observe(&composer, |_, _, cx| cx.notify()),
            cx.subscribe_in(&recipient, window, |this, _, _: &Submitted, window, cx| {
                this.pick_first(window, cx)
            }),
            cx.subscribe(&composer, |this, _, _: &Submitted, cx| this.send(cx)),
            cx.on_app_quit(|this, cx| {
                this.keep_draft(cx);
                async {}
            }),
            cx.on_release(|this, cx| this.keep_draft(cx)),
        ];
        let thread_list = ListState::new(0, ListAlignment::Bottom, px(600.));
        let view = cx.weak_entity();
        thread_list.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.start < OLDER_MARGIN {
                let _ = view.update(cx, |this, cx| this.load_older(cx));
            }
        });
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
        Self {
            look,
            focus_handle,
            conversations: with_samples(Vec::new(), samples),
            link: Link::Connecting,
            modem: String::new(),
            sims: Rc::default(),
            delivery_reports: false,
            blocked: Vec::new(),
            blocked_messages: Vec::new(),
            people,
            log,
            pictures: HashMap::new(),
            search,
            query: String::new(),
            hits: Default::default(),
            recipient,
            composer,
            drafts: Drafts::load(),
            pins: Peers::load("pins"),
            marked: Peers::load("unread"),
            samples,
            searching: false,
            top_away: ScrollAway::default(),
            status_top: 0.0,
            overlay: OverlayMotion::default(),
            notice: NoticeMotion::default(),
            notice_seq: 0,
            _notice_timer: Task::ready(()),
            screen: Screen::List,
            home: None,
            reading: false,
            arrival,
            call_bar: false,
            leaving: None,
            keyboard,
            composer_height: Rc::new(Cell::new(COMPOSER_HEIGHT)),
            rows: ListState::new(0, ListAlignment::Top, px(600.)),
            archive: ListState::new(0, ListAlignment::Top, px(600.)),
            found: ListState::new(0, ListAlignment::Bottom, px(600.)),
            candidates: ListState::new(0, ListAlignment::Bottom, px(600.)),
            blocked_list: ListState::new(0, ListAlignment::Top, px(600.)),
            thread_list,
            timeline: Vec::new(),
            shown: Vec::new(),
            archived_shown: Vec::new(),
            found_items: Vec::new(),
            candidate_items: Vec::new(),
            _follow: cx.spawn(async move |this, cx| Self::follow(this, cx).await),
            _subscriptions: subscriptions,
        }
    }

    /// Comes on screen, or stays as Phone shows it for something else:
    /// `arrival` is how, and `reading` whether the session is unlocked.
    pub fn enter(
        &mut self,
        entrance: Entrance,
        arrival: Arrival<()>,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_draft(cx);
        self.overlay.dismiss_now();
        self.arrival = Arrival {
            clock: arrival.clock,
            launch: false,
            back: arrival.back,
            leaving: None,
            slide: arrival.slide,
            call_bar: arrival.call_bar,
        };
        let before = self.reading;
        self.reading = reading;
        let screen = match entrance {
            Entrance::Resume => self.home.take(),
            Entrance::List => {
                self.home = None;
                (self.screen != Screen::List).then_some(Screen::List)
            }
            Entrance::Visit(peer) => {
                let shown = self.screen.clone();
                self.home.get_or_insert(shown);
                Some(Screen::Thread(peer))
            }
            Entrance::Show(peer) => {
                self.home = None;
                Some(Screen::Thread(peer))
            }
        };
        match screen {
            Some(screen) => {
                self.screen = screen.clone();
                self.settle(screen, None, window, cx);
            }
            None => {
                self.reading = before;
                self.set_reading(reading, cx);
            }
        }
        cx.notify();
    }

    /// Goes off screen: Phone shows another in its place.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.overlay.dismiss_now();
        self.reading = false;
        if self.searching {
            self.searching = false;
            self.search.update(cx, |search, cx| search.clear(cx));
        }
        cx.notify();
    }

    /// Whether the open thread is before the user's eyes. Once it is again,
    /// what came meanwhile is read.
    pub fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        if self.reading == reading {
            return;
        }
        self.reading = reading;
        if !reading {
            return;
        }
        if let Screen::Thread(peer) = self.screen.clone() {
            self.read_thread(&peer, cx);
            if !self.is_sample(&peer) {
                self.refresh(&peer, cx);
            }
        }
    }

    /// The conversations are shown, which the tab bar is under.
    pub fn at_list(&self) -> bool {
        self.screen == Screen::List
    }

    /// How much of the tab bar is up while Messages is on screen by itself:
    /// it drops away as a screen opens over the conversations.
    pub fn tabs_up(&self, now: Instant) -> f32 {
        let gone = self.arrival.gone(now);
        let from_list = self.arrival.leaving == Some(Screen::List);
        match (self.at_list(), gone) {
            (true, Some(_)) => self.arrival.bottom(now).opacity,
            (true, None) => 1.0,
            (false, Some(gone)) if from_list => 1.0 - gone,
            (false, _) => 0.0,
        }
    }

    pub fn take_look(&mut self, look: Rc<Look>, cx: &mut Context<Self>) {
        for input in [&self.search, &self.recipient, &self.composer] {
            input.update(cx, |input, cx| input.restyle(&look, cx));
        }
        self.look = look;
        cx.notify();
    }

    pub fn take_people(&mut self, people: Rc<People>, cx: &mut Context<Self>) {
        self.people = people;
        cx.notify();
    }

    pub fn take_log(&mut self, log: Rc<Vec<Call>>, cx: &mut Context<Self>) {
        self.log = log;
        self.retime();
        cx.notify();
    }

    /// Writes the times shown again: the day, the clock's format or the
    /// language is another. `log` is Phone's, with its own written already.
    pub fn rewrite_times(&mut self, log: Rc<Vec<Call>>) {
        self.log = log;
        for conversation in &mut self.conversations {
            conversation.last_written = Written::new(conversation.last_time);
            for message in &mut conversation.messages {
                message.written = Written::new(message.time);
            }
        }
        for (hit, written) in &mut self.hits.1 {
            *written = Written::new(hit.4);
        }
        for (row, written) in &mut self.blocked_messages {
            *written = Written::new(row.3);
        }
    }

    /// The conversation `number` belongs in: one there is, else the number as
    /// dmail takes it.
    pub fn peer_of(&self, number: &str) -> String {
        self.conversations
            .iter()
            .find(|c| c.peer == number || same_number(&c.peer, number))
            .map(|c| c.peer.clone())
            .or_else(|| dialable(number))
            .unwrap_or_else(|| number.to_owned())
    }

    /// The conversations whose peer is `with` somebody, newest first.
    pub fn talks(&self, with: impl Fn(&str) -> bool) -> Vec<Talk> {
        self.conversations
            .iter()
            .filter(|c| with(&c.peer))
            .map(|c| Talk {
                peer: c.peer.clone(),
                preview: self.preview(c),
                written: c.last_written.clone(),
                unread: self.unread(c),
            })
            .collect()
    }

    /// Lays the open thread's messages and the calls with its peer out by
    /// time, and tells its list what changed. Calls from before the oldest
    /// message read wait until the messages around them are.
    fn retime(&mut self) {
        let Some(index) = self.open_thread() else {
            return;
        };
        let conversation = &self.conversations[index];
        let messages = &conversation.messages;
        let from = match messages.first() {
            _ if conversation.complete => i64::MIN,
            Some(oldest) => oldest.time,
            None => i64::MAX,
        };
        let peer = &conversation.peer;
        let calls: Vec<usize> = if dialable(peer).is_some() {
            (0..self.log.len())
                .rev()
                .filter(|&ix| {
                    let call = &self.log[ix];
                    call.time >= from && same_number(&call.number, peer)
                })
                .collect()
        } else {
            Vec::new()
        };
        let lines = lay_out(messages, &self.log, calls);
        let old = std::mem::replace(&mut self.timeline, lines);
        if self.thread_list.item_count() != old.len() {
            return self.thread_list.reset(self.timeline.len());
        }
        let (gone, come) = change(&old, &self.timeline);
        if !gone.is_empty() || come > 0 {
            self.thread_list.splice(gone, come);
        }
    }

    /// Follows dmail for as long as the window lives, across its restarts.
    async fn follow(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        if let Err(error) = Self::follow_dmail(&this, cx).await {
            eprintln!("phone: dmail: {error}");
        }
        let _ = this.update(cx, |view, cx| {
            view.link = Link::Unavailable(NOT_RUNNING);
            cx.notify();
        });
    }

    /// Reaches dmail afresh, after it could not be reached.
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        self._follow = cx.spawn(async move |this, cx| Self::follow(this, cx).await);
        cx.notify();
    }

    async fn follow_dmail(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> gpui::Result<()> {
        let bus = zbus::Connection::system().await?;
        let dmail = Messages1Proxy::new(&bus).await?;
        let modem = Modem1Proxy::new(&bus).await?;
        let events = Self::events(&dmail, &modem).await?;
        let mut events = pin!(events);
        Self::reload(this, &dmail, &modem, cx).await?;
        while let Some(event) = events.next().await {
            match event {
                Event::Owner(true) => Self::reload(this, &dmail, &modem, cx).await?,
                event => this.update(cx, |view, cx| view.take(event, cx))?,
            }
        }
        Ok(())
    }

    /// Everything dmail tells, as one stream.
    async fn events(
        dmail: &Messages1Proxy<'static>,
        modem: &Modem1Proxy<'static>,
    ) -> zbus::Result<impl Stream<Item = Event>> {
        let owners = dmail
            .inner()
            .receive_owner_changed()
            .await?
            .map(|owner| Event::Owner(owner.is_some()));
        let states = modem
            .receive_state_changed()
            .await
            .then(|change| async move { Event::Modem(change.get().await.unwrap_or_default()) });
        let reports = dmail
            .receive_delivery_reports_changed()
            .await
            .then(|change| async move { Event::Reports(change.get().await.unwrap_or_default()) });
        let received = dmail
            .receive_message_received()
            .await?
            .filter_map(|signal| Some(Event::Received(signal.args().ok()?.peer().clone())));
        let changed = dmail.receive_message_changed().await?.filter_map(|signal| {
            let args = signal.args().ok()?;
            Some(Event::Changed(*args.id(), args.state().clone()))
        });
        let read = dmail
            .receive_conversation_read()
            .await?
            .filter_map(|signal| Some(Event::Read(signal.args().ok()?.peer().clone())));
        let deleted = dmail
            .receive_conversation_deleted()
            .await?
            .filter_map(|signal| Some(Event::Deleted(signal.args().ok()?.peer().clone())));
        let archived = dmail
            .receive_conversation_archived()
            .await?
            .filter_map(|signal| {
                let args = signal.args().ok()?;
                Some(Event::Archived(args.peer().clone(), *args.archived()))
            });
        let blocked = dmail
            .receive_blocked_changed()
            .await?
            .map(|_| Event::BlockedChanged);
        Ok(owners
            .or(states)
            .or(reports)
            .or(received)
            .or(changed)
            .or(read)
            .or(deleted)
            .or(archived)
            .or(blocked))
    }

    fn take(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            // follow_dmail reloads everything instead.
            Event::Owner(true) => {}
            Event::Owner(false) => self.link = Link::Unavailable(NOT_RUNNING),
            Event::Modem(state) => self.modem = state,
            Event::Reports(enabled) => self.delivery_reports = enabled,
            Event::Received(peer) => self.received(&peer, cx),
            Event::Changed(id, state) => self.changed(id, state, cx),
            Event::Read(peer) => {
                if let Some(index) = self.conversation(&peer) {
                    self.conversations[index].unread = 0;
                }
                self.marked.set(&peer, false);
            }
            Event::Deleted(peer) => {
                if let Some(index) = self.conversation(&peer) {
                    self.conversations[index].messages.clear();
                    self.retime();
                }
                self.refresh_lists(cx);
            }
            Event::Archived(peer, archived) => {
                if let Some(index) = self.conversation(&peer) {
                    self.conversations[index].archived = archived;
                }
                self.refresh_lists(cx);
            }
            Event::BlockedChanged => self.reread_blocked(cx),
        }
        cx.notify();
    }

    /// Reads the conversations, the block list and the modem's state afresh:
    /// at start and whenever dmail comes back.
    async fn reload(
        this: &WeakEntity<Self>,
        dmail: &Messages1Proxy<'static>,
        modem: &Modem1Proxy<'static>,
        cx: &mut AsyncApp,
    ) -> gpui::Result<()> {
        let read = async {
            zbus::Result::Ok((
                conversations(dmail).await?,
                dmail.list_blocked().await?,
                modem.state().await?,
                dmail.delivery_reports().await?,
            ))
        };
        let read = read.await;
        this.update(cx, |view, cx| {
            match read {
                Ok((rows, blocked, state, reports)) => {
                    view.link = Link::Ready(dmail.clone());
                    view.modem = state;
                    view.delivery_reports = reports;
                    view.blocked = blocked;
                    view.merge(rows);
                    if let Screen::Thread(peer) = view.screen.clone() {
                        view.sync_thread(&peer, None, cx);
                    }
                    if matches!(view.screen, Screen::Settings | Screen::Blocked) {
                        view.read_blocked_messages(cx);
                    }
                }
                Err(error) => {
                    eprintln!("phone: dmail: {error}");
                    view.link = Link::Unavailable(unavailable(&error));
                }
            }
            cx.notify();
        })
    }

    fn conversation(&self, peer: &str) -> Option<usize> {
        self.conversations.iter().position(|c| c.peer == peer)
    }

    /// The conversation the thread screen is for.
    fn open_thread(&self) -> Option<usize> {
        match &self.screen {
            Screen::Thread(peer) => self.conversation(peer),
            _ => None,
        }
    }

    fn message(&self, id: u64) -> Option<&Message> {
        self.conversations
            .iter()
            .flat_map(|c| &c.messages)
            .find(|m| m.id == id)
    }

    /// The text of a message in a thread or in the blocked folder.
    fn message_text(&self, id: u64) -> Option<String> {
        self.message(id).map(|m| m.text.clone()).or_else(|| {
            self.blocked_messages
                .iter()
                .find(|(row, _)| row.0 == id)
                .map(|(row, _)| row.2.clone())
        })
    }

    fn is_blocked(&self, peer: &str) -> bool {
        self.blocked.iter().any(|number| same_number(number, peer))
    }

    /// Unread in dmail, or marked unread here.
    fn unread(&self, conversation: &Conversation) -> bool {
        conversation.unread > 0 || self.marked.contains(&conversation.peer)
    }

    /// Takes dmail's lists, keeping what is loaded or animating for each peer.
    /// Conversations dmail has no message in stay while open or drafted.
    fn merge(&mut self, rows: Vec<(ConversationRow, bool)>) {
        let mut old = std::mem::take(&mut self.conversations);
        let fresh: Vec<Conversation> = rows
            .into_iter()
            .map(|(row, archived)| {
                let mut fresh = Conversation::from_row(row, archived);
                if let Some(i) = old.iter().position(|c| c.peer == fresh.peer) {
                    let kept = old.swap_remove(i);
                    fresh.messages = kept.messages;
                    fresh.read_fade = kept.read_fade;
                    fresh.complete = kept.complete;
                    fresh.loading = kept.loading;
                    fresh.send_slot = kept.send_slot;
                    fresh.picked_slot = kept.picked_slot;
                }
                // Read here, whatever dmail had when it listed.
                if self.reading
                    && matches!(&self.screen, Screen::Thread(peer) if *peer == fresh.peer)
                {
                    fresh.unread = 0;
                }
                fresh
            })
            .collect();
        for conversation in old.iter_mut().filter(|c| !c.sample) {
            conversation.local = true;
            conversation.archived = false;
        }
        old.extend(fresh);
        // dmail lists newest first; the samples and the conversations being
        // written fall into place by time.
        old.sort_by_key(|c| std::cmp::Reverse(c.last_time));
        self.conversations = old;
        self.prune();
    }

    /// Shows the sample conversations or takes them away.
    pub fn show_samples(&mut self, on: bool, cx: &mut Context<Self>) {
        self.samples = on;
        let conversations = std::mem::take(&mut self.conversations);
        self.conversations = with_samples(conversations, on);
        cx.notify();
    }

    /// Drops conversations dmail has no message in, unless open or drafted.
    fn prune(&mut self) {
        let (screen, drafts) = (&self.screen, &self.drafts);
        self.conversations.retain(|c| {
            !c.local
                || c.sample
                || drafts.get(&c.peer).is_some()
                || matches!(screen, Screen::Thread(peer) if *peer == c.peer)
        });
    }

    fn received(&mut self, peer: &str, cx: &mut Context<Self>) {
        if self.reading && matches!(&self.screen, Screen::Thread(open) if open == peer) {
            self.mark_read(peer, cx);
        }
        self.refresh(peer, cx);
    }

    fn changed(&mut self, id: u64, state: String, cx: &mut Context<Self>) {
        let message = self
            .conversations
            .iter_mut()
            .flat_map(|c| c.messages.iter_mut())
            .find(|m| m.id == id);
        match message {
            Some(message) => message.settle(state),
            // A send whose answer has not come back yet: rereading its thread
            // settles it.
            None => {
                if let Screen::Thread(peer) = self.screen.clone() {
                    self.refresh(&peer, cx);
                }
            }
        }
    }

    fn dmail(&self) -> Option<Messages1Proxy<'static>> {
        match &self.link {
            Link::Ready(dmail) => Some(dmail.clone()),
            _ => None,
        }
    }

    fn is_sample(&self, peer: &str) -> bool {
        self.conversation(peer)
            .is_some_and(|index| self.conversations[index].sample)
    }

    /// Why a message to `peer` would fail now, if it would, with its icon. A
    /// sample's messages go nowhere, so they never fail.
    fn cannot_send_to(&self, peer: &str) -> Option<(Icon, &'static str)> {
        if self.is_sample(peer) {
            return None;
        }
        let chosen = self.sim_for(peer).and_then(|slot| self.sims.state(slot));
        self.cannot_send(chosen.unwrap_or(&self.modem))
    }

    /// The slot of the SIM the next message to `peer` goes out on, while
    /// there are two to choose from: the one picked for it, else dmail's.
    fn sim_for(&self, peer: &str) -> Option<u8> {
        if !self.sims.choice() || self.is_sample(peer) {
            return None;
        }
        let conversation = self.conversation(peer).map(|ix| &self.conversations[ix]);
        let known = conversation.map(|c| [c.picked_slot.unwrap_or(0), c.send_slot]);
        let mut known = known.into_iter().flatten();
        let used = known.find(|&slot| self.sims.state(slot).is_some());
        Some(used.unwrap_or(self.sims.message))
    }

    /// Sends the next message to `peer` on the other SIM.
    fn swap_sim(&mut self, peer: &str, cx: &mut Context<Self>) {
        let (Some(slot), Some(index)) = (self.sim_for(peer), self.conversation(peer)) else {
            return;
        };
        self.conversations[index].picked_slot = Some(self.sims.other(slot));
        cx.notify();
    }

    /// A message to `peer` went out on `slot`: dmail keeps to that SIM.
    fn sent_on(&mut self, peer: &str, slot: Option<u8>) {
        if let (Some(slot), Some(index)) = (slot, self.conversation(peer)) {
            let conversation = &mut self.conversations[index];
            conversation.send_slot = slot;
            conversation.picked_slot = None;
        }
    }

    /// Takes the SIMs as they are now.
    pub fn take_sims(&mut self, sims: Rc<Sims>, cx: &mut Context<Self>) {
        self.sims = sims;
        // dmail may send the open conversation's next message on another one.
        if let Screen::Thread(peer) = &self.screen {
            self.refresh(peer, cx);
        }
        cx.notify();
    }

    /// Adds `text` to a sample conversation as sent, without dmail.
    fn add_sample_message(&mut self, peer: &str, text: String) {
        let Some(index) = self.conversation(peer) else {
            return;
        };
        let mut message = Message::from_row((
            crate::sample_messages::next_id(),
            true,
            text,
            data::now(),
            "sent".into(),
        ));
        message.appear = Some(self.look.tween(motion::NEW_MESSAGE));
        let conversation = &mut self.conversations[index];
        conversation.last_text.clone_from(&message.text);
        conversation.last_time = message.time;
        conversation.last_written = message.written.clone();
        conversation.last_outgoing = true;
        conversation.messages.push(message);
        self.retime();
    }

    /// Why a message would fail now on a SIM in `state`, if it would, with
    /// its icon.
    fn cannot_send(&self, state: &str) -> Option<(Icon, &'static str)> {
        match (&self.link, state) {
            (Link::Connecting, _) => Some((Icon::Network, tr("Connecting to the modem service"))),
            (Link::Unavailable(reason), _) => Some((Icon::Alert, tr(reason))),
            (Link::Ready(_), "registered") => None,
            (_, "no-sim") => Some((Icon::Sim, tr("No SIM card"))),
            (_, "locked") => Some((Icon::Lock, tr("The SIM is locked"))),
            (_, "failed") => Some((Icon::Alert, tr("The modem is not working"))),
            _ => Some((Icon::Network, tr("No mobile network"))),
        }
    }

    /// Runs `call` on dmail in the background; a failure is logged as
    /// `doing` and shown as `note`.
    fn call<F>(
        &self,
        doing: &'static str,
        note: &'static str,
        cx: &mut Context<Self>,
        call: impl FnOnce(Messages1Proxy<'static>) -> F + 'static,
    ) where
        F: Future<Output = zbus::Result<()>> + 'static,
    {
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Err(error) = call(dmail).await {
                eprintln!("phone: {doing}: {error}");
                let _ = this.update(cx, |view, cx| view.note(note, cx));
            }
        })
        .detach();
    }

    fn mark_read(&self, peer: &str, cx: &mut Context<Self>) {
        let peer = peer.to_owned();
        self.call(
            "marking read",
            tr("Not marked read"),
            cx,
            async move |dmail| dmail.mark_read(&peer).await,
        );
    }

    /// Reads a thread's newest page from dmail, and older pages until it
    /// holds the message `at`.
    fn load(&self, peer: &str, at: Option<u64>, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        let peer = peer.to_owned();
        cx.spawn(async move |this, cx| {
            let mut rows: Vec<MessageRow> = Vec::new();
            let mut slots = HashMap::new();
            let read = loop {
                let before = rows.last().map_or(0, |oldest| oldest.3 + 1);
                match page(&dmail, &peer, before, PAGE).await {
                    Ok((page, on)) => {
                        slots.extend(on);
                        let full = page.len() == PAGE as usize;
                        let fresh: Vec<MessageRow> = page
                            .into_iter()
                            .filter(|r| rows.iter().all(|m| m.0 != r.0))
                            .collect();
                        rows.extend(fresh);
                        let found = at.is_none_or(|id| rows.iter().any(|m| m.0 == id));
                        if found || !full {
                            break Ok(full);
                        }
                    }
                    Err(error) => break Err(error),
                }
            };
            let parts = attachment_rows(&dmail, &peer).await;
            let send_slot = dmail.send_slot(&peer).await.unwrap_or(0);
            let _ = this.update(cx, |view, cx| {
                let full = match read {
                    Ok(full) => full,
                    Err(error) => return eprintln!("phone: reading {peer}: {error}"),
                };
                let Some(index) = view.conversation(&peer) else {
                    return;
                };
                view.take_attachments(index, parts, cx);
                let open = view.open_thread() == Some(index);
                let conversation = &mut view.conversations[index];
                conversation.complete = !full;
                conversation.send_slot = send_slot;
                // dmail lists newest first.
                let messages = rows.into_iter().rev().map(Message::from_row);
                conversation.messages = messages.map(|m| m.on(&slots)).collect();
                if open {
                    view.timeline.clear();
                    view.thread_list.reset(0);
                    view.retime();
                    let item_ix = at.and_then(|id| {
                        let found = |line: &Line| !line.call && line.id == id;
                        view.timeline.iter().position(found)
                    });
                    if let Some(item_ix) = item_ix {
                        view.thread_list.scroll_to(ListOffset {
                            item_ix,
                            offset_in_item: px(0.),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the page before the open thread's oldest message.
    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(dmail), Some(index)) = (self.dmail(), self.open_thread()) else {
            return;
        };
        let conversation = &mut self.conversations[index];
        let Some(oldest) = conversation.messages.first() else {
            return;
        };
        if conversation.complete || conversation.loading {
            return;
        }
        // dmail pages by second, older than `before`: asking for the oldest
        // second again, and dropping what is here, misses none sharing it.
        let before = oldest.time + 1;
        let peer = conversation.peer.clone();
        conversation.loading = true;
        cx.spawn(async move |this, cx| {
            let rows = page(&dmail, &peer, before, PAGE).await;
            let _ = this.update(cx, |view, cx| view.take_older(&peer, rows, cx));
        })
        .detach();
    }

    fn take_older(&mut self, peer: &str, rows: zbus::Result<Page>, cx: &mut Context<Self>) {
        let Some(index) = self.conversation(peer) else {
            return;
        };
        let conversation = &mut self.conversations[index];
        conversation.loading = false;
        let (rows, slots) = match rows {
            Ok(page) => page,
            Err(error) => return eprintln!("phone: reading {peer}: {error}"),
        };
        let full = rows.len() == PAGE as usize;
        let older: Vec<Message> = rows
            .into_iter()
            .rev()
            .filter(|row| conversation.messages.iter().all(|m| m.id != row.0))
            .map(|row| Message::from_row(row).on(&slots))
            .collect();
        conversation.complete = !full || older.is_empty();
        conversation.messages.splice(0..0, older);
        self.retime();
        cx.notify();
    }

    /// Rereads the conversation lists: after one was archived, deleted or
    /// unblocked.
    fn refresh_lists(&self, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let rows = conversations(&dmail).await;
            let _ = this.update(cx, |view, cx| match rows {
                Ok(rows) => {
                    view.merge(rows);
                    cx.notify();
                }
                Err(error) => eprintln!("phone: reading conversations: {error}"),
            });
        })
        .detach();
    }

    /// Rereads the conversation lists and the newest messages with `peer`:
    /// after a send, a delete or a received message.
    fn refresh(&self, peer: &str, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        let peer = peer.to_owned();
        cx.spawn(async move |this, cx| {
            let read = async {
                zbus::Result::Ok((
                    conversations(&dmail).await?,
                    page(&dmail, &peer, 0, TAIL).await?,
                ))
            };
            let read = read.await;
            let parts = attachment_rows(&dmail, &peer).await;
            let send_slot = dmail.send_slot(&peer).await.unwrap_or(0);
            let _ = this.update(cx, |view, cx| match read {
                Ok((rows, newest)) => {
                    view.merge(rows);
                    view.take_newest(&peer, newest);
                    if let Some(index) = view.conversation(&peer) {
                        view.conversations[index].send_slot = send_slot;
                        view.take_attachments(index, parts, cx);
                    }
                    cx.notify();
                }
                Err(error) => eprintln!("phone: reading {peer}: {error}"),
            });
        })
        .detach();
    }

    /// Takes a conversation's attachments and starts reading the pictures
    /// not read yet.
    fn take_attachments(
        &mut self,
        index: usize,
        rows: Vec<ConversationPartRow>,
        cx: &mut Context<Self>,
    ) {
        let attachments = conversations::attachments(rows);
        let wanted: Vec<(u64, u32)> = attachments
            .iter()
            .flat_map(|(id, parts)| {
                parts
                    .iter()
                    .filter(|part| part.picture())
                    .map(move |part| (*id, part.index))
            })
            .filter(|key| !self.pictures.contains_key(key))
            .collect();
        self.conversations[index].attachments = attachments;
        let Some(dmail) = self.dmail() else {
            return;
        };
        for key in wanted {
            self.pictures.insert(key, Picture::Loading);
            let dmail = dmail.clone();
            cx.spawn(async move |this, cx| {
                let picture = match dmail.open_part(key.0, key.1).await {
                    Ok(fd) => {
                        let fd = std::os::fd::OwnedFd::from(fd);
                        let image = cx.background_spawn(async move { read_picture(fd) }).await;
                        match image {
                            Some(image) => Picture::Ready(ImageSource::Image(Arc::new(image))),
                            None => Picture::Failed,
                        }
                    }
                    Err(error) => {
                        eprintln!("phone: opening a picture: {error}");
                        Picture::Failed
                    }
                };
                let _ = this.update(cx, |view, cx| {
                    view.pictures.insert(key, picture);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Brings dmail's newest messages with `peer` into its thread: states
    /// settle and new messages animate in. A thread not read yet gets them
    /// when it opens.
    fn take_newest(&mut self, peer: &str, (rows, slots): Page) {
        let Some(index) = self.conversation(peer) else {
            return;
        };
        let open = self.open_thread() == Some(index);
        let appear = self.look.tween(motion::NEW_MESSAGE);
        let conversation = &mut self.conversations[index];
        if conversation.messages.is_empty() && !open {
            return;
        }
        for row in rows.into_iter().rev() {
            if let Some(message) = conversation.messages.iter_mut().find(|m| m.id == row.0) {
                message.settle(row.4);
                continue;
            }
            let mut message = Message::from_row(row).on(&slots);
            message.appear = Some(appear);
            // The network's time stamps can be older than messages shown.
            let at = conversation
                .messages
                .partition_point(|m| (m.time, m.id) < (message.time, message.id));
            conversation.messages.insert(at, message);
        }
        self.retime();
    }

    /// Removes a message dmail deleted, from its thread or the blocked folder.
    fn forget(&mut self, id: u64) {
        self.blocked_messages.retain(|(row, _)| row.0 != id);
        denial_look_gpui::keep_count(&self.blocked_list, self.blocked_messages.len());
        for conversation in &mut self.conversations {
            conversation.messages.retain(|m| m.id != id);
        }
        self.retime();
    }

    /// Asks dmail what the search field's text finds; hits for older text
    /// are dropped when they arrive.
    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_owned();
        if query == self.query {
            return;
        }
        self.query.clone_from(&query);
        self.found.reset(0);
        cx.notify();
        if query.is_empty() {
            self.hits = Default::default();
            return;
        }
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let hits = dmail.search(&query, HITS).await;
            let _ = this.update(cx, |view, cx| {
                if view.search.read(cx).text().trim() != query {
                    return;
                }
                match hits {
                    Ok(hits) => {
                        let written = |hit: FoundRow| {
                            let written = Written::new(hit.4);
                            (hit, written)
                        };
                        view.hits = (query, hits.into_iter().map(written).collect())
                    }
                    Err(error) => eprintln!("phone: searching: {error}"),
                }
                view.found.reset(0);
                cx.notify();
            });
        })
        .detach();
    }

    fn reread_blocked(&mut self, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let blocked = dmail.list_blocked().await;
            let _ = this.update(cx, |view, cx| {
                match blocked {
                    Ok(blocked) => view.blocked = blocked,
                    Err(error) => eprintln!("phone: reading the block list: {error}"),
                }
                // Unblocking brings a sender's messages back to its
                // conversation.
                view.refresh_lists(cx);
                if matches!(view.screen, Screen::Settings | Screen::Blocked) {
                    view.read_blocked_messages(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the newest page of the blocked folder.
    fn read_blocked_messages(&self, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let rows = dmail.list_blocked_messages(0, BLOCKED_PAGE).await;
            let _ = this.update(cx, |view, cx| match rows {
                Ok(rows) => {
                    let written = |row: BlockedRow| {
                        let written = Written::new(row.3);
                        (row, written)
                    };
                    view.blocked_list.reset(rows.len());
                    view.blocked_messages = rows.into_iter().map(written).collect();
                    cx.notify();
                }
                Err(error) => eprintln!("phone: reading blocked messages: {error}"),
            });
        })
        .detach();
    }

    /// Keeps the composer's text as the open thread's draft.
    fn keep_draft(&mut self, cx: &App) {
        if let Screen::Thread(peer) = &self.screen {
            self.drafts.set(peer, self.composer.read(cx).text());
        }
    }

    fn open(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at(screen, None, false, window, cx);
    }

    /// Shows the conversation with `peer` when asked from outside, by a
    /// notification or by `phone --message`, while Messages is on screen.
    pub fn open_peer(&mut self, peer: String, window: &mut Window, cx: &mut Context<Self>) {
        self.home = None;
        self.open(Screen::Thread(peer), window, cx);
    }

    /// Switches to `screen`: the shown one leaves as the new one arrives, in
    /// reverse when going `back`. A thread opened from a search hit shows the
    /// message `at`.
    fn open_at(
        &mut self,
        screen: Screen,
        at: Option<u64>,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if screen == self.screen {
            return;
        }
        self.keep_draft(cx);
        self.overlay.dismiss_now();
        let leaving = std::mem::replace(&mut self.screen, screen.clone());
        // One thread to another shares the thread's list: it changes at once.
        let threads = matches!((&leaving, &screen), (Screen::Thread(_), Screen::Thread(_)));
        self.arrival = Arrival {
            clock: self.look.tween(0),
            launch: false,
            back,
            leaving: (!threads).then_some(leaving),
            slide: None,
            call_bar: self.call_bar,
        };
        self.settle(screen, at, window, cx);
        cx.notify();
    }

    /// Readies `screen`, the one shown now: a thread's draft and its messages,
    /// up to the message `at`, or a list's rows, and where the focus goes.
    fn settle(
        &mut self,
        screen: Screen,
        at: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.top_away = ScrollAway::shown(self.scrolled(&screen).unwrap_or(0.0));
        match screen {
            Screen::Thread(peer) => {
                if self.conversation(&peer).is_none() {
                    self.conversations
                        .insert(0, Conversation::new(peer.clone()));
                }
                self.marked.set(&peer, false);
                let draft = self.drafts.get(&peer).unwrap_or_default().to_owned();
                self.composer
                    .update(cx, |composer, cx| composer.set_text(draft, cx));
                self.timeline.clear();
                self.thread_list.reset(0);
                self.retime();
                self.sync_thread(&peer, at, cx);
            }
            Screen::Compose => {
                self.recipient
                    .update(cx, |recipient, cx| recipient.clear(cx));
                window.focus(&self.recipient.focus_handle(cx), cx);
            }
            Screen::Settings | Screen::Blocked => {
                self.read_blocked_messages(cx);
                window.focus(&self.focus_handle, cx);
            }
            // Leaving a thread closes the on-screen keyboard.
            Screen::List | Screen::Archived => window.focus(&self.focus_handle, cx),
        }
        self.prune();
    }

    /// Marks the open thread read, while it is before the user's eyes, and
    /// reads it from dmail: its newest page, or back to the message `at`.
    fn sync_thread(&mut self, peer: &str, at: Option<u64>, cx: &mut Context<Self>) {
        let Some(index) = self.conversation(peer) else {
            return;
        };
        // A sample has all its messages and nothing to tell dmail.
        let sample = self.conversations[index].sample;
        if self.dmail().is_none() && !sample {
            return;
        }
        if self.reading {
            self.read_thread(peer, cx);
        }
        if !sample {
            self.load(peer, at, cx);
        }
    }

    /// Marks the conversation with `peer` read, its count fading.
    fn read_thread(&mut self, peer: &str, cx: &mut Context<Self>) {
        let Some(index) = self.conversation(peer) else {
            return;
        };
        let unread = self.conversations[index].unread;
        if unread == 0 {
            return;
        }
        let fade = self.look.tween(motion::READ);
        let conversation = &mut self.conversations[index];
        conversation.unread = 0;
        conversation.read_fade = Some((fade, unread));
        if !conversation.sample {
            self.mark_read(peer, cx);
        }
    }

    /// The screen Back goes to.
    fn parent(&self) -> Screen {
        match &self.screen {
            Screen::Thread(_)
                if self
                    .open_thread()
                    .is_some_and(|i| self.conversations[i].archived) =>
            {
                Screen::Archived
            }
            Screen::Blocked => Screen::Settings,
            _ => Screen::List,
        }
    }

    /// Undoes the innermost state, and says whether there was one: an overlay
    /// closes; then search ends and its field clears; then the screen pops.
    /// On the list, and on a conversation Phone opened over another screen,
    /// what is under it is Phone's. Drafts stay.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.overlay.is_open() {
            self.dismiss(cx);
        } else if self.home.is_some() {
            return false;
        } else if self.screen == Screen::List {
            if !self.searching {
                return false;
            }
            self.searching = false;
            self.search.update(cx, |search, cx| search.clear(cx));
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            let parent = self.parent();
            self.open_at(parent, None, true, window, cx);
        }
        true
    }

    /// Who a new conversation can go to, best first: the typed number when it
    /// is new, conversations, then contacts' numbers without one, matching
    /// what is typed by name or number.
    fn find_candidates(&self, cx: &App) -> Vec<Candidate> {
        let typed = self.recipient.read(cx).text().trim();
        let number = dialable(typed);
        let lower = typed.to_lowercase();
        let matches = |name: &str, peer: &str| match &number {
            Some(number) => {
                same_number(peer, number) || peer.contains(number.trim_start_matches('+'))
            }
            None => name.to_lowercase().contains(&lower) || peer.to_lowercase().contains(&lower),
        };
        let mut candidates: Vec<Candidate> = self
            .conversations
            .iter()
            .filter(|c| matches(self.people.name(&c.peer), &c.peer))
            .map(|c| Candidate {
                peer: c.peer.clone(),
                title: self.people.name(&c.peer).to_owned(),
                detail: c.last_text.clone(),
                typed: false,
            })
            .collect();
        for (index, contact) in self.people.all().iter().enumerate() {
            for phone in &contact.phones {
                let Some(peer) = dialable(&phone.number) else {
                    continue;
                };
                // A number with a conversation is listed with it.
                let talked = self.conversations.iter().any(|c| {
                    self.people.find(&c.peer) == Some(index) && same_number(&c.peer, &peer)
                });
                if talked || !matches(&contact.name, &peer) {
                    continue;
                }
                candidates.push(Candidate {
                    peer,
                    title: contact.name.clone(),
                    detail: format!("{} · {}", tr(phone.kind.label()), phone.number),
                    typed: false,
                });
            }
        }
        if let Some(number) = number
            && !candidates.iter().any(|c| same_number(&c.peer, &number))
        {
            candidates.insert(
                0,
                Candidate {
                    title: fill("Send to {number}", &[("number", &number)]),
                    peer: number,
                    detail: tr("New conversation").to_string(),
                    typed: true,
                },
            );
        }
        candidates
    }

    fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(candidate) = self.find_candidates(cx).into_iter().next() {
            self.start(candidate.peer, window, cx);
        }
    }

    /// Opens the thread with `peer` from New conversation, ready to type.
    fn start(&mut self, peer: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Screen::Thread(peer), window, cx);
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Screen::Thread(peer) = self.screen.clone() else {
            return;
        };
        let text = self.composer.read(cx).text().trim().to_owned();
        if text.is_empty()
            || self.cannot_send_to(&peer).is_some()
            || !conversations::replyable(&peer)
        {
            return;
        }
        if self.is_sample(&peer) {
            self.composer.update(cx, |composer, cx| composer.clear(cx));
            self.drafts.set(&peer, "");
            self.thread_list.scroll_to_end();
            return self.add_sample_message(&peer, text);
        }
        let Some(dmail) = self.dmail() else {
            return;
        };
        self.composer.update(cx, |composer, cx| composer.clear(cx));
        self.drafts.set(&peer, "");
        self.thread_list.scroll_to_end();
        let slot = self.sim_for(&peer);
        cx.spawn(async move |this, cx| {
            let sent = send_on(&dmail, slot, &peer, &text).await;
            let _ = this.update(cx, |view, cx| match sent {
                // MessageChanged settles its state.
                Ok(_) => {
                    view.sent_on(&peer, slot);
                    view.refresh(&peer, cx)
                }
                Err(error) => view.unsent(&peer, text, error, cx),
            });
        })
        .detach();
    }

    /// dmail refused a message: it goes back into the composer, unless
    /// something new was typed there.
    fn unsent(&mut self, peer: &str, text: String, error: zbus::Error, cx: &mut Context<Self>) {
        eprintln!("phone: sending: {error}");
        let open = matches!(&self.screen, Screen::Thread(open) if open == peer);
        if open && self.composer.read(cx).text().is_empty() {
            self.composer
                .update(cx, |composer, cx| composer.set_text(text, cx));
        }
        self.note(tr("Not sent"), cx);
    }

    /// Sends a failed or undelivered message again, as a new one in place of
    /// it.
    fn retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Screen::Thread(peer) = self.screen.clone() else {
            return;
        };
        if let Some((_, reason)) = self.cannot_send_to(&peer) {
            return self.note(reason, cx);
        }
        let Some(text) = self.message_text(id) else {
            return;
        };
        if self.is_sample(&peer) {
            self.forget(id);
            return self.add_sample_message(&peer, text);
        }
        let Some(dmail) = self.dmail() else {
            return;
        };
        let slot = self.sim_for(&peer);
        cx.spawn(async move |this, cx| {
            let sent = match send_on(&dmail, slot, &peer, &text).await {
                Ok(_) => dmail.delete(id).await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |view, cx| {
                match sent {
                    Ok(()) => {
                        view.sent_on(&peer, slot);
                        view.forget(id)
                    }
                    Err(error) => {
                        eprintln!("phone: sending again: {error}");
                        view.note(tr("Not sent"), cx);
                    }
                }
                view.refresh(&peer, cx);
            });
        })
        .detach();
    }

    fn delete_message(&mut self, id: u64, cx: &mut Context<Self>) {
        if crate::sample_messages::is_sample_id(id) {
            return self.forget(id);
        }
        let Some(dmail) = self.dmail() else {
            return;
        };
        let peer = self
            .conversations
            .iter()
            .find(|c| c.messages.iter().any(|m| m.id == id))
            .map(|c| c.peer.clone());
        cx.spawn(async move |this, cx| {
            let deleted = dmail.delete(id).await;
            let _ = this.update(cx, |view, cx| {
                match deleted {
                    Ok(()) => view.forget(id),
                    Err(error) => {
                        eprintln!("phone: deleting: {error}");
                        view.note(tr("Not deleted"), cx);
                    }
                }
                if let Some(peer) = peer {
                    view.refresh(&peer, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Deletes the conversation with `peer` in dmail, and its draft and marks
    /// here. A conversation dmail has no message in only loses those; asking
    /// dmail could reach another one with the same number.
    fn delete_conversation(&mut self, peer: String, cx: &mut Context<Self>) {
        self.drafts.set(&peer, "");
        self.pins.set(&peer, false);
        self.marked.set(&peer, false);
        let Some(index) = self.conversation(&peer) else {
            return;
        };
        if self.conversations.remove(index).local {
            return;
        }
        // ConversationDeleted rereads the lists.
        self.call("deleting", tr("Not deleted"), cx, async move |dmail| {
            dmail.delete_conversation(&peer).await
        });
    }

    fn set_archived(&mut self, peer: String, archived: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.conversation(&peer) {
            self.conversations[index].archived = archived;
        }
        self.note(
            if archived {
                tr("Archived")
            } else {
                tr("Back in Messages")
            },
            cx,
        );
        self.call("archiving", tr("Not changed"), cx, async move |dmail| {
            dmail.set_archived(&peer, archived).await
        });
    }

    fn block(&mut self, peer: String, blocked: bool, cx: &mut Context<Self>) {
        self.note(
            if blocked {
                tr("Blocked")
            } else {
                tr("Unblocked")
            },
            cx,
        );
        self.call("blocking", tr("Not changed"), cx, async move |dmail| {
            if blocked {
                dmail.block(&peer).await
            } else {
                dmail.unblock(&peer).await
            }
        });
    }

    /// Unread conversations are marked read; read ones marked unread, here.
    fn toggle_unread(&mut self, peer: String, cx: &mut Context<Self>) {
        let Some(index) = self.conversation(&peer) else {
            return;
        };
        if !self.unread(&self.conversations[index]) {
            return self.marked.set(&peer, true);
        }
        self.marked.set(&peer, false);
        if self.conversations[index].unread > 0 {
            self.conversations[index].unread = 0;
            self.mark_read(&peer, cx);
        }
    }

    fn set_delivery_reports(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.call(
            "setting delivery reports",
            tr("Not changed"),
            cx,
            async move |dmail| dmail.set_delivery_reports(enabled).await,
        );
    }

    /// New conversations go out on the SIM in `slot`.
    fn set_message_slot(&mut self, slot: u8, cx: &mut Context<Self>) {
        let Some(dmail) = self.dmail() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let set = async {
                let sims = Sims1Proxy::new(dmail.inner().connection()).await?;
                sims.set_message_slot(slot).await
            };
            if let Err(error) = set.await {
                eprintln!("phone: choosing SIM {slot}: {error}");
                let _ = this.update(cx, |view, cx| view.note(tr("Not changed"), cx));
            }
        })
        .detach();
    }

    /// Lifts `held`, or drops it when it is lifted already.
    fn hold(&mut self, held: Held, cx: &mut Context<Self>) {
        let overlay = Overlay::Held(held);
        if self.overlay.active() == Some(&overlay) {
            self.overlay.close_with(motion::OUT, &self.look);
        } else {
            self.overlay.open_with(overlay, motion::DIM, &self.look);
        }
        cx.notify();
    }

    fn show(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        self.overlay.open_with(overlay, motion::DIM, &self.look);
        cx.notify();
    }

    fn confirmed(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        self.overlay.close_with(motion::OUT, &self.look);
        match confirm {
            Confirm::DeleteMessage(id) => self.delete_message(id, cx),
            Confirm::DeleteConversation(peer) => self.delete_conversation(peer, cx),
            Confirm::Block(peer) => self.block(peer, true, cx),
        }
        cx.notify();
    }

    /// A tap on a message: on a link, number or code in it, or anywhere on a
    /// failed one to send it again. Over a long press, it drops the press.
    fn tap_message(&mut self, id: u64, at: Option<usize>, cx: &mut Context<Self>) {
        if self.overlay.is_open() {
            return self.dismiss(cx);
        }
        let Some(message) = self.message(id) else {
            return;
        };
        let kind = at
            .and_then(|at| message.spans.iter().find(|span| span.range.contains(&at)))
            .map(|span| span.kind.clone());
        match kind {
            Some(Kind::Link(url) | Kind::Mail(url)) => cx.open_url(&url),
            Some(Kind::Phone(number)) => cx.emit(Ask::Person(number)),
            Some(Kind::Code(code)) => self.copy(code, tr("Code copied"), cx),
            None if message.failed() => self.retry(id, cx),
            None => {}
        }
    }

    fn copy(&mut self, text: String, note: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.note(note, cx);
    }

    /// Shows `note` on a chip above the bottom zone for a moment.
    pub fn note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        self.notice.show(note.into(), &self.look);
        self._notice_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(motion::NOTICE))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.notice_seq == seq {
                    view.notice.dismiss(&view.look);
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    fn animating(&self, now: Instant) -> bool {
        self.arrival.running(now)
            || self.overlay.running(now)
            || self.notice.running(now)
            || self.conversations.iter().any(|conversation| {
                conversation
                    .read_fade
                    .is_some_and(|(fade, _)| fade.running(now))
                    || conversation
                        .messages
                        .iter()
                        .rev()
                        .take(2)
                        .any(|message| message.appear.is_some_and(|appear| appear.running(now)))
            })
    }

    /// Item `index` of a screen's content: where it is while the screen comes
    /// or goes, and dimmed behind an overlay unless it is what the overlay is
    /// about.
    fn item_motion(&self, layer: Layer, index: usize, lifted: bool, now: Instant) -> Motion {
        let motion = match layer {
            Layer::Shown => self.arrival.item(index, now),
            Layer::Leaving => self
                .leaving
                .map_or_else(|| self.arrival.leaving_item(now), |(item, _)| item),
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

    /// One screen: its content between the groups, and its bottom zone.
    fn layer(
        &self,
        screen: &Screen,
        layer: Layer,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match screen {
            Screen::List if self.searching && !self.search.read(cx).text().trim().is_empty() => {
                self.found_list(layer, cx)
            }
            Screen::List => self.conversation_list(false, layer, now, cx),
            Screen::Archived => self.conversation_list(true, layer, now, cx),
            Screen::Compose => self.candidate_list(layer, cx),
            Screen::Thread(peer) => match self.conversation(peer) {
                Some(index) => self.thread(index, layer, now, cx),
                None => div().into_any_element(),
            },
            Screen::Settings => self.settings(layer, now, cx),
            Screen::Blocked => self.blocked_folder(layer, now, cx),
        };
        let bottom = match layer {
            Layer::Shown => self.arrival.bottom(now),
            Layer::Leaving => self
                .leaving
                .map_or_else(|| self.arrival.leaving_bottom(now), |(_, zone)| zone),
        };
        let mut layer_div = div()
            .id(match layer {
                Layer::Shown => "shown",
                Layer::Leaving => "leaving",
            })
            .absolute()
            .inset_0()
            // The content scrolls from the window's top edge to its lower
            // one, under the status bar, the groups, the gesture zone and
            // the keyboard.
            .child(content)
            .child(self.bottom_zone(screen, layer, bottom, now, cx));
        if layer.live() {
            layer_div = layer_div.on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)));
        }
        layer_div.into_any_element()
    }

    /// Everything above the gesture zone or the on-screen keyboard at the
    /// bottom: the thread's composer, the chips over it, and a confirmation
    /// in its place. The composer is the one thing that rides on the
    /// keyboard; the thread goes on under it and the keys.
    fn bottom_zone(
        &self,
        screen: &Screen,
        layer: Layer,
        motion: Motion,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let confirming = layer.live() && matches!(self.overlay.shown(), Some(Overlay::Confirm(_)));
        let content = match confirming {
            true => None,
            false => match screen {
                Screen::Thread(peer) => self
                    .conversation(peer)
                    .map(|index| self.composer_zone(index, layer, cx)),
                Screen::List
                | Screen::Compose
                | Screen::Archived
                | Screen::Settings
                | Screen::Blocked => None,
            },
        };
        let notice = self.notice.value().filter(|_| layer.live()).map(|note| {
            let p = self.notice.progress(now);
            let dy = self.notice.offset(now);
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(gpui::relative(1.))
                .pb(px((INSET - dy).max(0.0)))
                .flex()
                .justify_center()
                .opacity(p)
                .child(denial_look_gpui::chip(&self.look).child(note.clone()))
        });
        // The composer's height, measured as it is drawn, for the thread's
        // last bubble to clear it.
        let measured = matches!(screen, Screen::Thread(_)) && layer.live() && !confirming;
        let content = content.map(|content| {
            let height = self.composer_height.clone();
            div().relative().child(content).when(measured, |zone| {
                zone.child(
                    canvas(
                        move |bounds, window, _| {
                            let drawn = f32::from(bounds.size.height);
                            if height.replace(drawn) != drawn {
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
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

    /// The bars that stay on the gesture zone under `screen`, lp: the tab bar
    /// under the conversations, and the bar of a call going on.
    fn fixed_zone(&self, screen: &Screen) -> f32 {
        match (*screen == Screen::List, self.call_bar) {
            (true, true) => TAB_BAR + INSET + GROUP_HEIGHT,
            (true, false) => TAB_BAR,
            (false, true) => GROUP_HEIGHT,
            (false, false) => 0.0,
        }
    }

    /// Where `screen`'s bottom zone sits, lp above the window's lower edge:
    /// on its bars, or on the gesture zone or the keyboard.
    fn zone_inset(&self, screen: &Screen, now: Instant) -> f32 {
        let fixed = self.fixed_zone(screen);
        let bars = if fixed > 0.0 { fixed + INSET } else { 0.0 };
        (GESTURE_INSET + bars).max(self.keyboard.height(now) + KEYBOARD_GAP)
    }

    /// Padding under the last island of `screen`'s list: clear of its bars,
    /// or of the keyboard while it is up.
    fn list_bottom(&self, screen: &Screen, now: Instant) -> f32 {
        content_bottom(self.keyboard.height(now), self.fixed_zone(screen), 0.0)
    }

    /// A confirmation, over everything.
    fn confirm_sheet(&self, now: Instant, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Some(Overlay::Confirm(confirm)) = self.overlay.shown() else {
            return None;
        };
        Some(self.confirm_layer(
            self.overlay.progress(now),
            bottom_inset(self.keyboard.height(now)),
            self.overlay.is_open(),
            self.dialog(confirm, cx),
            cx,
        ))
    }

    /// Padding under the thread's last bubble: clear of the composer, which
    /// rides on the keyboard.
    fn thread_bottom(&self, now: Instant) -> f32 {
        let thread = self.zone_inset(&self.screen, now);
        thread + self.composer_height.get() + INSET
    }

    /// How far `screen`'s conversations are scrolled, lp, on the lists.
    fn scrolled(&self, screen: &Screen) -> Option<f32> {
        let list = match screen {
            Screen::List => &self.rows,
            Screen::Archived => &self.archive,
            _ => return None,
        };
        Some(-f32::from(list.scroll_px_offset_for_scrollbar().y))
    }

    /// Moves the top group with the list's scroll. It stays while searching.
    fn follow_scroll(&mut self) {
        match self.scrolled(&self.screen) {
            Some(offset) if !self.searching => {
                self.top_away
                    .follow(offset, self.status_top + INSET + GROUP_HEIGHT);
            }
            offset => self.top_away = ScrollAway::shown(offset.unwrap_or(0.0)),
        }
    }

    /// The top group: the shown screen's contents over the leaving one's, or
    /// the shown one's alone while Phone's own screens change. `shift` is how
    /// far it is moved sideways between tabs, and `opacity` its own.
    pub fn top_group(
        &self,
        layer: Layer,
        shift: f32,
        opacity: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let leaving = self
            .arrival
            .leaving
            .as_ref()
            .zip(self.arrival.gone(now))
            .filter(|_| layer.live())
            .map(|(screen, gone)| {
                let out = self
                    .arrival
                    .clock
                    .segment(0, motion::GROUP_OUT)
                    .progress(now)
                    .max(gone);
                div()
                    .id("leaving-messages-top")
                    .absolute()
                    .inset_0()
                    .opacity(1.0 - out)
                    .child(self.top_contents(screen, Layer::Leaving, cx))
            });
        let contents = match self.arrival.leaving {
            Some(_) => self.arrival.group(now),
            None => 1.0,
        };
        div()
            .absolute()
            .top(px(self.status_top + INSET - self.top_away.away()))
            .left(px(INSET + shift))
            .right(px(INSET - shift))
            .h(px(GROUP_HEIGHT))
            .opacity(opacity)
            .child(
                glass_group(&self.look)
                    .size_full()
                    .relative()
                    .children(leaving)
                    .child(
                        div()
                            .id("messages-top")
                            .absolute()
                            .inset_0()
                            .opacity(contents)
                            .child(self.top_contents(&self.screen, layer, cx)),
                    ),
            )
    }

    /// What the top group holds on `screen`.
    fn top_contents(&self, screen: &Screen, layer: Layer, cx: &mut Context<Self>) -> Div {
        match screen {
            Screen::List => self.list_top(layer, cx),
            Screen::Archived => self.titled_top(tr("Archived"), layer, cx),
            Screen::Compose => self.compose_top(layer, cx),
            Screen::Thread(peer) => match self.conversation(peer) {
                Some(index) => self.thread_top(index, layer, cx),
                None => self.titled_top("", layer, cx),
            },
            Screen::Settings => self.titled_top(tr("Settings"), layer, cx),
            Screen::Blocked => self.titled_top(tr("Blocked messages"), layer, cx),
        }
    }

    /// Readies the frame Phone is about to draw Messages in; whether
    /// something in it moves on.
    pub fn prepare(&mut self, stage: Stage, now: Instant, cx: &mut Context<Self>) -> bool {
        self.status_top = stage.status_top;
        self.keyboard = stage.keyboard;
        self.call_bar = stage.call_bar;
        self.leaving = stage.leaving;
        self.overlay.tick(now);
        self.notice.tick(now);
        self.take_items(cx);
        self.follow_scroll();
        self.animating(now)
    }

    /// Its screens for the frame: the shown one, over the one it leaves for
    /// it, or the shown one alone as it leaves for another of Phone's.
    pub fn screens(&self, layer: Layer, now: Instant, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let leaving = self
            .arrival
            .leaving
            .as_ref()
            .filter(|_| layer.live() && self.arrival.gone(now).is_some())
            .map(|screen| self.layer(screen, Layer::Leaving, now, cx));
        let shown = self.layer(&self.screen, layer, now, cx);
        leaving.into_iter().chain([shown]).collect()
    }

    /// What Messages puts over everything, the tab bar included.
    pub fn overlays(&self, now: Instant, cx: &mut Context<Self>) -> Vec<AnyElement> {
        [
            self.menu(now, cx).map(IntoElement::into_any_element),
            self.confirm_sheet(now, cx)
                .map(IntoElement::into_any_element),
            self.viewer(now, cx).map(IntoElement::into_any_element),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Takes what each list shows for this frame.
    fn take_items(&mut self, cx: &mut Context<Self>) {
        let drawn = |screen: Screen| {
            self.screen == screen || self.arrival.leaving.as_ref() == Some(&screen)
        };
        let (listed, archived) = (drawn(Screen::List), drawn(Screen::Archived));
        let (searching, composing) = (listed && self.searching, drawn(Screen::Compose));
        if listed {
            self.shown = self.rows_for(false);
        }
        if archived {
            self.archived_shown = self.rows_for(true);
        }
        self.found_items = if searching {
            self.find_items(cx)
        } else {
            Vec::new()
        };
        self.candidate_items = if composing {
            self.find_candidates(cx)
        } else {
            Vec::new()
        };
        for (state, count) in [
            (&self.rows, self.shown.len()),
            (&self.archive, self.archived_shown.len()),
            (&self.found, self.found_items.len()),
            (&self.candidates, self.candidate_items.len().max(1)),
        ] {
            if state.item_count() != count {
                state.splice(0..state.item_count(), count);
            }
        }
    }
}

/// dmail's conversations, the archived ones marked.
async fn conversations(
    dmail: &Messages1Proxy<'static>,
) -> zbus::Result<Vec<(ConversationRow, bool)>> {
    let inbox = dmail.list_conversations().await?;
    let archived = dmail.list_archived_conversations().await?;
    Ok(inbox
        .into_iter()
        .map(|row| (row, false))
        .chain(archived.into_iter().map(|row| (row, true)))
        .collect())
}

/// What the list says when dmail cannot be reached.
fn unavailable(error: &zbus::Error) -> &'static str {
    match error {
        zbus::Error::MethodError(name, ..) if name.as_str().ends_with(".AccessDenied") => {
            tr("Phone may not use the modem service")
        }
        _ => NOT_RUNNING,
    }
}

/// A thread's lines, oldest first: its `messages`, and between them the
/// `calls` of `log` with its peer, given oldest first by their place there. A
/// call follows the messages of its second.
fn lay_out(messages: &[Message], log: &[Call], calls: Vec<usize>) -> Vec<Line> {
    let mut lines = Vec::with_capacity(messages.len() + calls.len());
    let mut calls = calls.into_iter().peekable();
    let call = |ix: usize| Line {
        call: true,
        id: log[ix].id,
        ix,
    };
    for (ix, message) in messages.iter().enumerate() {
        while let Some(before) = calls.next_if(|&at| log[at].time < message.time) {
            lines.push(call(before));
        }
        lines.push(Line {
            call: false,
            id: message.id,
            ix,
        });
    }
    lines.extend(calls.map(call));
    lines
}

/// The lines of `old` that are gone in `new`, and how many came in their
/// place: what differs between their common start and end.
fn change(old: &[Line], new: &[Line]) -> (Range<usize>, usize) {
    let same = |(a, b): &(&Line, &Line)| a.call == b.call && a.id == b.id;
    let head = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(same)
        .count();
    (head..head + old.len() - tail, new.len() - tail)
}

/// `conversations` with the samples added, or with them taken out. A sample
/// takes the place of a conversation being written to its number.
fn with_samples(mut conversations: Vec<Conversation>, on: bool) -> Vec<Conversation> {
    conversations.retain(|c| !c.sample);
    if on {
        let samples = crate::sample_messages::conversations(data::now());
        conversations.retain(|c| !c.local || samples.iter().all(|s| s.peer != c.peer));
        conversations.extend(samples);
        conversations.sort_by_key(|c| std::cmp::Reverse(c.last_time));
    }
    conversations
}

/// A picture that came with a message, as far as it is read.
pub(crate) enum Picture {
    Loading,
    Ready(ImageSource),
    /// Unreadable, or in a format the app cannot show.
    Failed,
}

/// No picture in an MMS is near this: carriers cap messages near 1 MB.
const PICTURE_MAX: u64 = 16 << 20;

/// Reads a picture dmail opened; its format comes from its first bytes.
fn read_picture(fd: std::os::fd::OwnedFd) -> Option<Image> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let read = std::fs::File::from(fd)
        .take(PICTURE_MAX)
        .read_to_end(&mut bytes);
    read.ok()?;
    Some(Image::from_bytes(crate::people::format(&bytes)?, bytes))
}

/// A conversation's attachments; none from a dmail without them.
async fn page(
    dmail: &Messages1Proxy<'_>,
    peer: &str,
    before: i64,
    limit: u32,
) -> zbus::Result<Page> {
    let rows = dmail.list_messages(peer, before, limit).await?;
    let slots = dmail.list_message_slots(peer, before, limit).await;
    Ok((rows, slots.unwrap_or_default().into_iter().collect()))
}

/// Sends on the SIM in `slot`, or where dmail does when there is no choice.
async fn send_on(
    dmail: &Messages1Proxy<'_>,
    slot: Option<u8>,
    peer: &str,
    text: &str,
) -> zbus::Result<u64> {
    match slot {
        Some(slot) => dmail.send_from(slot, peer, text).await,
        None => dmail.send(peer, text).await,
    }
}

async fn attachment_rows(dmail: &Messages1Proxy<'_>, peer: &str) -> Vec<ConversationPartRow> {
    dmail
        .list_conversation_parts(peer)
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Direction;

    fn message(id: u64, time: i64) -> Message {
        Message::from_row((id, false, "text".into(), time, "received".into()))
    }

    fn call(id: u64, time: i64) -> Call {
        Call {
            id,
            number: "+447700900123".into(),
            direction: Direction::Incoming,
            time,
            written: Written::new(time),
            talked: 60,
            slot: 0,
            sample: false,
        }
    }

    fn ids(lines: &[Line]) -> Vec<(bool, u64)> {
        lines.iter().map(|line| (line.call, line.id)).collect()
    }

    /// Calls sit between the messages by time, whatever ids the two share.
    #[test]
    fn calls_come_between_messages() {
        let messages = [message(1, 100), message(2, 200), message(3, 300)];
        // The log is newest first.
        let log = [call(3, 400), call(2, 200), call(1, 50)];
        let lines = lay_out(&messages, &log, vec![2, 1, 0]);
        let expected = [
            (true, 1),
            (false, 1),
            (false, 2),
            (true, 2),
            (false, 3),
            (true, 3),
        ];
        assert_eq!(ids(&lines), expected);
        assert!(
            lines
                .iter()
                .filter(|line| line.call)
                .all(|line| log[line.ix].id == line.id)
        );
    }

    /// Only what changed is told to the list, so it keeps its place.
    #[test]
    fn only_what_changed_moves() {
        let lines = |ids: &[u64]| -> Vec<Line> {
            let line = |(ix, &id)| Line {
                call: false,
                id,
                ix,
            };
            ids.iter().enumerate().map(line).collect()
        };
        let old = lines(&[3, 4, 5]);
        assert_eq!(change(&old, &old), (3..3, 0));
        assert_eq!(change(&old, &lines(&[1, 2, 3, 4, 5])), (0..0, 2));
        assert_eq!(change(&old, &lines(&[3, 4, 5, 6])), (3..3, 1));
        assert_eq!(change(&old, &lines(&[3, 5])), (1..2, 0));
        assert_eq!(change(&old, &[]), (0..3, 0));
        assert_eq!(change(&lines(&[7, 7]), &lines(&[7, 7, 7])), (2..2, 1));
    }
}
