//! Root `Clock` GPUI view: manages daemon connectivity (`org.denialwm.Clock1`),
//! live theme & 24h format sync (`SettingsWatch`), lock-screen state, adaptive
//! wide (desktop) vs narrow (mobile) chrome, and tab switching.

mod alarms;
mod parts;
mod ringing;
mod stopwatch;
mod timers;
mod tones;
mod world;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_clock::dbus::{Clock1Proxy, load_state, state_path};
use denial_clock::model::{AlarmTone, ClockSnapshot, WorldCity};
use denial_clock::schedule::{
    now_epoch_ms, now_epoch_secs, read_alarm_tone, read_twenty_four_hour_clock,
    read_vibration_strength,
};
use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, TAB_BAR, content_bottom, content_top};
use denial_look::words::tr;
use denial_look::{
    HOVER_FILL, INSET, Look, PRESSED_FILL, SettingsWatch, Tween, decelerate, floating, lerp_rgb,
    motion,
};
use denial_look_gpui::motion::{ContentEnter, Indicator, Launch, Overlay, Reveal};
use denial_look_gpui::{
    Icon, backing, bar_fill, color, gesture_zone, glass_group, island, list_state, shadow, solid,
    under_status_bar,
};
use futures_lite::StreamExt;
use gpui::{
    App, AsyncApp, Context, Div, Entity, FocusHandle, Focusable, Font, FontWeight, KeyboardInset,
    ListState, Stateful, Subscription, Task, WeakEntity, Window, actions, div, prelude::*, px,
};

use alarms::{AlarmEditor, AlarmRow};
use parts::{Glyph, render_glyph};
use ringing::{RingingEvent, RingingView};
use stopwatch::StopwatchView;
use timers::{TimerEvent, TimersView};
use tones::{ToneEvent, TonePicker};
use world::{WorldClockView, WorldEvent};

use crate::assets::ClockIcon;
use crate::haptics::Haptics;
use crate::session;

actions!(
    clock,
    [
        Back,
        NewItem,
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        SpaceAction,
        EnterAction
    ]
);

/// Breakpoint (in app logical pixels) where Clock switches from mobile tab bar
/// to desktop two-pane navigation.
const WIDE_BREAKPOINT: f32 = 780.0;
const SIDEBAR_WIDTH: f32 = 232.0;
const CONTENT_MAX_WIDTH: f32 = 760.0;
const PILL_WIDTH: f32 = 62.0;
const PILL_HEIGHT: f32 = 32.0;
const TAB_ICON_SIZE: f32 = 24.0;
const TAB_GESTURE_PAD: f32 = 16.0;
const PILL_TOP: f32 = 20.0;
const FAB_CLEARANCE: f32 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Alarms,
    World,
    Timers,
    Stopwatch,
}

impl Tab {
    const ALL: [(Tab, Glyph, &'static str); 4] = [
        (Tab::Alarms, Glyph::Clock(ClockIcon::Alarm), "Alarms"),
        (Tab::World, Glyph::Clock(ClockIcon::Globe), "World"),
        (Tab::Timers, Glyph::Std(Icon::Timer), "Timers"),
        (
            Tab::Stopwatch,
            Glyph::Clock(ClockIcon::Stopwatch),
            "Stopwatch",
        ),
    ];

    const fn index(self) -> usize {
        match self {
            Tab::Alarms => 0,
            Tab::World => 1,
            Tab::Timers => 2,
            Tab::Stopwatch => 3,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Tab::Alarms => "Alarms",
            Tab::World => "World Clock",
            Tab::Timers => "Timers",
            Tab::Stopwatch => "Stopwatch",
        }
    }
}

struct TabSlide {
    tween: Tween,
    leaving: Tab,
    from: usize,
    to: usize,
}

pub struct Clock {
    pub(super) look: Rc<Look>,
    font: Font,
    focus_handle: FocusHandle,
    pub(super) wide: bool,
    pub(super) twenty_four: bool,
    status_top: f32,
    /// What the wide layout leaves to Denial's gestures at the bottom.
    gesture_zone: f32,
    keyboard_height: f32,
    locked: bool,
    opened_for_ringing: bool,
    haptics: Haptics,
    proxy: Option<Clock1Proxy<'static>>,
    pub(super) snapshot: ClockSnapshot,
    pub(super) tab: Tab,
    tab_slide: Option<TabSlide>,
    tab_indicator: Indicator,
    tab_enter: ContentEnter,
    pub(super) launch: Launch,
    fab_reveal: Reveal,
    last_fab_tab: Tab,
    // Alarms tab state.
    alarm_rows: Vec<AlarmRow>,
    next_alarm_headline: String,
    next_alarm_detail: String,
    alarm_list: ListState,
    editor: Overlay<AlarmEditor>,
    /// The tone a new alarm starts with, from Denial's settings.
    new_tone: AlarmTone,
    /// Over the editor.
    tones: Entity<TonePicker>,
    // Dedicated fast-ticking sub-entities (AGENTS.md Rule 4).
    world: Entity<WorldClockView>,
    timers: Entity<TimersView>,
    stopwatch: Entity<StopwatchView>,
    ringing_view: Entity<RingingView>,
    // Tasks & subscriptions.
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Focusable for Clock {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Clock {
    pub fn new(ringing_arg: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = Rc::new(Look::load());
        let twenty_four = read_twenty_four_hour_clock();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let (haptics, haptics_fut) = Haptics::start(read_vibration_strength());
        cx.background_spawn(haptics_fut).detach();

        // Load initial persisted state immediately so first paint has zero blank flicker.
        let disk = load_state(&state_path());
        let initial_snapshot = ClockSnapshot {
            alarms: disk.alarms,
            timers: disk.timers,
            ringing: Vec::new(),
            cities: disk.cities,
            s2idle_wake_available: false,
            next_wake_epoch: 0,
            next_alarm_id: None,
            next_alarm_epoch: 0,
        };

        let world = cx.new(|cx| {
            let mut v = WorldClockView::new(look.clone(), twenty_four, haptics.clone(), cx);
            v.set_cities(initial_snapshot.cities.clone(), cx);
            v
        });
        let timers = cx.new(|cx| {
            let mut v = TimersView::new(look.clone(), twenty_four, haptics.clone(), cx);
            v.set_timers(initial_snapshot.timers.clone(), cx);
            v
        });
        let stopwatch = cx.new(|_| StopwatchView::new(look.clone(), haptics.clone()));
        let ringing_view = cx.new(|_| RingingView::new(look.clone(), twenty_four));
        let tones = cx.new(|_| TonePicker::new(look.clone(), haptics.clone()));

        let mut subs = Vec::new();
        let (status_top, status_sub) = under_status_bar(window, cx, |view| &mut view.status_top);
        if let Some(sub) = status_sub {
            subs.push(sub);
        }
        if window.handle_keyboard_inset() {
            subs.push(cx.observe_keyboard_inset(window, |view, window, cx| {
                let inset: KeyboardInset = window.keyboard_inset();
                let h = f32::from(inset.height);
                if (view.keyboard_height - h).abs() > 0.5 {
                    view.keyboard_height = h;
                    cx.notify();
                }
            }));
        }

        subs.push(
            cx.subscribe(&world, |this, _, event: &WorldEvent, cx| match event {
                WorldEvent::CitiesChanged(cities) => this.save_cities(cities.clone(), cx),
                WorldEvent::PickerChanged => {
                    this.sync_fab(cx);
                    cx.notify();
                }
            }),
        );
        subs.push(
            cx.subscribe(&timers, |this, _, event: &TimerEvent, cx| match event {
                TimerEvent::Start {
                    label,
                    duration_ms,
                    tone,
                    vibrate,
                } => this.start_timer(label.clone(), *duration_ms, tone.clone(), *vibrate, cx),
                TimerEvent::Pause(id) => this.call_timer("pause", id.clone(), cx),
                TimerEvent::Resume(id) => this.call_timer("resume", id.clone(), cx),
                TimerEvent::Reset(id) => this.call_timer("reset", id.clone(), cx),
                TimerEvent::AddMinute(id) => this.call_timer("add_minute", id.clone(), cx),
                TimerEvent::Delete(id) => this.call_timer("delete", id.clone(), cx),
            }),
        );
        subs.push(
            cx.subscribe(&tones, |this, _, event: &ToneEvent, cx| match event {
                ToneEvent::Chosen(tone) => this.set_editor_tone(tone.clone(), cx),
                ToneEvent::Preview(tone) => this.play_preview(tone.clone(), cx),
                ToneEvent::StopPreview => this.stop_preview(cx),
            }),
        );
        subs.push(cx.subscribe(
            &ringing_view,
            |this, _, event: &RingingEvent, cx| match event {
                RingingEvent::Snooze(id) => this.snooze_alert(id.clone(), cx),
                RingingEvent::AddMinute(id) => this.call_timer("add_minute", id.clone(), cx),
                RingingEvent::Dismiss(id) => this.dismiss_alert(id.clone(), cx),
                RingingEvent::DismissAll => this.dismiss_all(cx),
            },
        ));

        let tasks = vec![
            cx.spawn(async move |this, cx| Self::follow_settings(this, cx).await),
            cx.spawn(async move |this, cx| Self::follow_daemon(this, cx).await),
            cx.spawn(async move |this, cx| Self::follow_session_lock(this, cx).await),
            cx.spawn(async move |this, cx| Self::minute_countdown_refresh(this, cx).await),
        ];

        let tab_indicator = Indicator::new(Tab::Alarms.index(), &look);
        let launch = Launch::start(&look, 8);
        let mut clock = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            wide: false,
            twenty_four,
            status_top,
            gesture_zone: 0.0,
            keyboard_height: 0.0,
            locked: false,
            opened_for_ringing: ringing_arg,
            haptics,
            proxy: None,
            snapshot: initial_snapshot,
            tab: Tab::Alarms,
            tab_slide: None,
            tab_indicator,
            tab_enter: ContentEnter::default(),
            launch,
            fab_reveal: Reveal::shown(),
            last_fab_tab: Tab::Alarms,
            alarm_rows: Vec::new(),
            next_alarm_headline: String::new(),
            next_alarm_detail: String::new(),
            alarm_list: list_state(2),
            editor: Overlay::default(),
            new_tone: read_alarm_tone(),
            tones,
            world,
            timers,
            stopwatch,
            ringing_view,
            _subs: subs,
            _tasks: tasks,
        };
        clock.restock_alarms();
        clock
    }

    pub fn focus_ringing(&mut self, ringing: bool, cx: &mut Context<Self>) {
        if ringing {
            self.opened_for_ringing = true;
            self.tab = Tab::Alarms;
            self.tab_indicator.jump(Tab::Alarms.index());
            self.sync_fab(cx);
            cx.notify();
        }
    }

    async fn follow_settings(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let mut watch = match SettingsWatch::new() {
            Ok(watch) => watch,
            Err(_) => return,
        };
        loop {
            if watch.changed().await.is_err() {
                return;
            }
            let (look, twenty_four, vibration_strength, new_tone) = cx
                .background_spawn(async {
                    (
                        Look::load(),
                        read_twenty_four_hour_clock(),
                        read_vibration_strength(),
                        read_alarm_tone(),
                    )
                })
                .await;
            let ok = this.update(cx, |view, cx| {
                view.font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
                view.haptics.set_strength(vibration_strength);
                view.twenty_four = twenty_four;
                view.new_tone = new_tone;
                let look = Rc::new(look);
                view.tab_indicator.restyle(&look, Instant::now());
                view.look = look.clone();
                if let Some(ed) = view.editor.shown() {
                    ed.label_input
                        .update(cx, |input, cx| input.restyle(&look, cx));
                }
                view.tones
                    .update(cx, |tones, cx| tones.restyle(look.clone(), cx));
                view.world
                    .update(cx, |w, cx| w.restyle(look.clone(), twenty_four, cx));
                view.timers
                    .update(cx, |t, cx| t.restyle(look.clone(), twenty_four, cx));
                view.stopwatch.update(cx, |s, cx| {
                    s.look = look.clone();
                    cx.notify();
                });
                view.ringing_view.update(cx, |r, cx| {
                    r.look = look.clone();
                    r.twenty_four = twenty_four;
                    cx.notify();
                });
                view.restock_alarms();
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
        }
    }

    /// Refreshes the "in Xh Ym" countdown labels on the Alarms tab once per minute.
    async fn minute_countdown_refresh(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        loop {
            let now_ms = now_epoch_ms();
            let wait_ms = (60_000 - now_ms.rem_euclid(60_000)).clamp(500, 60_000) as u64;
            cx.background_executor()
                .timer(Duration::from_millis(wait_ms))
                .await;
            let ok = this.update(cx, |view, cx| {
                if !view.snapshot.alarms.is_empty() {
                    view.restock_alarms();
                    cx.notify();
                }
            });
            if ok.is_err() {
                return;
            }
        }
    }

    async fn follow_session_lock(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        let Ok(sys) = zbus::Connection::system().await else {
            return;
        };
        let Ok(session) = session::graphical(&sys).await else {
            return;
        };
        let initial = session.locked_hint().await.unwrap_or(false);
        let _ = this.update(cx, |view, cx| {
            view.set_locked(initial, cx);
        });
        let mut stream = session.receive_locked_hint_changed().await;
        while let Some(change) = stream.next().await {
            if let Ok(locked) = change.get().await {
                let ok = this.update(cx, |view, cx| {
                    view.set_locked(locked, cx);
                });
                if ok.is_err() {
                    return;
                }
            }
        }
    }

    fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.locked != locked {
            self.locked = locked;
            self.ringing_view.update(cx, |r, cx| {
                r.locked = locked;
                cx.notify();
            });
            cx.notify();
        }
    }

    async fn follow_daemon(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        loop {
            let connected = cx
                .background_spawn(async { connect_or_spawn_daemon().await })
                .await;
            let Some(proxy) = connected else {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                continue;
            };
            if let Ok(json) = proxy.get_state().await
                && let Ok(snap) = serde_json::from_str::<ClockSnapshot>(&json)
            {
                let p = proxy.clone();
                if this
                    .update(cx, |view, cx| {
                        view.proxy = Some(p);
                        view.apply_snapshot(snap, cx);
                    })
                    .is_err()
                {
                    return;
                }
            } else {
                let p = proxy.clone();
                if this
                    .update(cx, |view, _| {
                        view.proxy = Some(p);
                    })
                    .is_err()
                {
                    return;
                }
            }

            let Ok(mut stream) = proxy.receive_state_changed().await else {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                continue;
            };
            while let Some(sig) = stream.next().await {
                if let Ok(args) = sig.args()
                    && let Ok(snap) = serde_json::from_str::<ClockSnapshot>(args.snapshot_json())
                    && this
                        .update(cx, |view, cx| {
                            view.apply_snapshot(snap, cx);
                        })
                        .is_err()
                {
                    return;
                }
            }
            cx.background_executor().timer(Duration::from_secs(1)).await;
        }
    }

    fn apply_snapshot(&mut self, snapshot: ClockSnapshot, cx: &mut Context<Self>) {
        let was_ringing = !self.snapshot.ringing.is_empty();
        let now_ringing = !snapshot.ringing.is_empty();
        self.snapshot = snapshot;
        self.restock_alarms();
        let cities = self.snapshot.cities.clone();
        let timers = self.snapshot.timers.clone();
        let ringing = self.snapshot.ringing.clone();
        self.world.update(cx, |w, cx| w.set_cities(cities, cx));
        self.timers.update(cx, |t, cx| t.set_timers(timers, cx));
        self.ringing_view
            .update(cx, |r, cx| r.set_alerts(ringing, cx));
        // If Clock was launched solely to show a ringing alarm over the lock
        // screen and the alarm was dismissed/snoozed while locked, exit cleanly.
        if was_ringing && !now_ringing && self.locked && self.opened_for_ringing {
            cx.quit();
            return;
        }
        cx.notify();
    }

    // --- Tab navigation & actions ---

    fn sync_fab(&mut self, cx: &Context<Self>) {
        let wants = matches!(self.tab, Tab::Alarms | Tab::World)
            && !self.editor.is_open()
            && !self.world.read(cx).is_picker_open();
        if matches!(self.tab, Tab::Alarms | Tab::World) {
            self.last_fab_tab = self.tab;
        }
        self.fab_reveal.set(wants, &self.look);
    }

    fn switch_tab(&mut self, next: Tab, cx: &mut Context<Self>) {
        if self.tab == next || self.is_ringing() {
            return;
        }
        self.haptics.tick();
        let leaving = self.tab;
        let from = leaving.index();
        let to = next.index();
        self.tab = next;
        let now = Instant::now();
        self.tab_indicator.set(to, now);
        self.tab_slide = Some(TabSlide {
            tween: self.look.tween(motion::SLIDE),
            leaving,
            from,
            to,
        });
        let dir = if to > from { 1.0 } else { -1.0 };
        self.tab_enter
            .start(0.0, dir * motion::IN_RISE, 0.15, motion::IN, &self.look);
        self.sync_fab(cx);
        cx.notify();
    }

    pub fn is_ringing(&self) -> bool {
        !self.snapshot.ringing.is_empty()
    }

    fn handle_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ringing() {
            // Over the lock screen Back does nothing; unlocked desktop Escape dismisses.
            if !self.locked
                && self.wide
                && let Some(first) = self.snapshot.ringing.first()
            {
                self.dismiss_alert(first.id.clone(), cx);
            }
            return;
        }
        if self.tones.read(cx).is_open() {
            self.tones.update(cx, |tones, cx| tones.close(cx));
            return;
        }
        if self.editor.is_open() {
            self.close_editor(cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.world.read(cx).is_picker_open() {
            self.world.update(cx, |w, cx| w.close_picker(cx));
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.tab != Tab::Alarms && !self.wide {
            self.switch_tab(Tab::Alarms, cx);
            return;
        }
        window.remove_window();
    }

    fn handle_new_item(&mut self, _: &NewItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ringing() {
            return;
        }
        match self.tab {
            Tab::Alarms => self.open_new_alarm(window, cx),
            Tab::World => self.world.update(cx, |w, cx| w.open_picker(window, cx)),
            _ => {}
        }
    }

    fn handle_space(&mut self, _: &SpaceAction, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ringing() {
            if let Some(alert) = self.snapshot.ringing.first() {
                self.snooze_alert(alert.id.clone(), cx);
            }
            return;
        }
        if self.editor.is_open() || self.world.read(cx).is_picker_open() {
            return;
        }
        if self.tab == Tab::Stopwatch {
            self.stopwatch.update(cx, |s, cx| s.toggle_run(cx));
        }
    }

    fn handle_enter(&mut self, _: &EnterAction, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_ringing() {
            if let Some(alert) = self.snapshot.ringing.first() {
                self.dismiss_alert(alert.id.clone(), cx);
            }
            return;
        }
        if self.tones.read(cx).is_open() {
            self.tones.update(cx, |tones, cx| tones.close(cx));
        } else if self.editor.is_open() {
            self.save_editor(cx);
        }
    }

    // --- Alarm editor & daemon RPC helpers ---

    pub(super) fn open_new_alarm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.haptics.click();
        let editor = AlarmEditor::new_blank(self.new_tone.clone(), &self.look, cx);
        self.editor.open(editor, &self.look);
        self.sync_fab(cx);
        cx.notify();
    }

    pub(super) fn open_edit_alarm(
        &mut self,
        id: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(alarm) = self.snapshot.alarms.iter().find(|a| a.id == id).cloned() {
            self.haptics.tick();
            let editor = AlarmEditor::from_alarm(&alarm, &self.look, cx);
            self.editor.open(editor, &self.look);
            self.sync_fab(cx);
            cx.notify();
        }
    }

    pub(super) fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.editor.is_open() {
            self.editor.close(&self.look);
            self.sync_fab(cx);
            cx.notify();
        }
    }

    pub(super) fn adjust_editor_hour(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.hour = (ed.hour as i32 + delta).rem_euclid(24) as u8;
            cx.notify();
        }
    }

    pub(super) fn adjust_editor_minute(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            let total = ed.minute as i32 + delta;
            ed.minute = total.rem_euclid(60) as u8;
            if total >= 60 {
                ed.hour = (ed.hour + 1) % 24;
            } else if total < 0 {
                ed.hour = (ed.hour + 23) % 24;
            }
            cx.notify();
        }
    }

    pub(super) fn set_editor_pm(&mut self, pm: bool, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            let h12 = ed.hour % 12;
            ed.hour = if pm { h12 + 12 } else { h12 };
            cx.notify();
        }
    }

    pub(super) fn toggle_editor_day(&mut self, day: u8, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.days ^= 1 << day;
            cx.notify();
        }
    }

    pub(super) fn set_editor_days(&mut self, mask: u8, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.days = mask & 0x7F;
            cx.notify();
        }
    }

    pub(super) fn open_tones(&mut self, cx: &mut Context<Self>) {
        if let Some(tone) = self.editor.active().map(|ed| ed.tone.clone()) {
            self.haptics.tick();
            self.tones.update(cx, |tones, cx| tones.open(tone, cx));
        }
    }

    fn set_editor_tone(&mut self, tone: AlarmTone, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut()
            && ed.tone != tone
        {
            ed.tone = tone;
            cx.notify();
        }
    }

    pub(super) fn set_editor_snooze(&mut self, mins: u8, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.snooze_minutes = mins;
            cx.notify();
        }
    }

    pub(super) fn toggle_editor_vibrate(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.vibrate = !ed.vibrate;
            cx.notify();
        }
    }

    pub(super) fn toggle_editor_gradual(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.editor.active_mut() {
            self.haptics.tick();
            ed.gradual_volume = !ed.gradual_volume;
            cx.notify();
        }
    }

    pub(super) fn save_editor(&mut self, cx: &mut Context<Self>) {
        let Some(alarm) = self.editor.active().map(|ed| ed.to_alarm(cx)) else {
            return;
        };
        self.editor.close(&self.look);
        self.haptics.click();
        self.sync_fab(cx);
        // Optimistic update if daemon not yet connected.
        if self.proxy.is_none() {
            let mut local_alarm = alarm.clone();
            if local_alarm.id.is_empty() {
                local_alarm.id = format!("local-{}", now_epoch_secs());
            }
            if let Some(existing) = self
                .snapshot
                .alarms
                .iter_mut()
                .find(|a| a.id == local_alarm.id)
            {
                *existing = local_alarm;
            } else {
                self.snapshot.alarms.push(local_alarm);
            }
            self.restock_alarms();
        }
        cx.notify();
        let Some(proxy) = self.proxy.clone() else {
            return;
        };
        if let Ok(json) = serde_json::to_string(&alarm) {
            cx.background_spawn(async move {
                let _ = proxy.upsert_alarm(&json).await;
            })
            .detach();
        }
    }

    pub(super) fn delete_editing_alarm(&mut self, cx: &mut Context<Self>) {
        let Some(editing_id) = self.editor.active().map(|ed| ed.editing_id.clone()) else {
            return;
        };
        self.editor.close(&self.look);
        self.haptics.click();
        self.sync_fab(cx);
        if let Some(id) = editing_id {
            if let Some(proxy) = self.proxy.clone() {
                cx.background_spawn(async move {
                    let _ = proxy.delete_alarm(&id).await;
                })
                .detach();
            } else {
                self.snapshot.alarms.retain(|a| a.id != id);
                self.restock_alarms();
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_alarm(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        self.haptics.tick();
        if let Some(a) = self.snapshot.alarms.iter_mut().find(|a| a.id == id) {
            a.enabled = enabled;
            if !enabled {
                a.snoozed_until = None;
            }
            self.restock_alarms();
            cx.notify();
        }
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.set_alarm_enabled(&id, enabled).await;
            })
            .detach();
        }
    }

    pub(super) fn snooze_alert(&mut self, id: String, cx: &mut Context<Self>) {
        self.haptics.click();
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.snooze(&id).await;
            })
            .detach();
        }
    }

    pub(super) fn dismiss_alert(&mut self, id: String, cx: &mut Context<Self>) {
        self.haptics.click();
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.dismiss(&id).await;
            })
            .detach();
        }
    }

    fn dismiss_all(&mut self, cx: &mut Context<Self>) {
        self.haptics.click();
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.dismiss_all().await;
            })
            .detach();
        }
    }

    fn start_timer(
        &mut self,
        label: String,
        duration_ms: u64,
        tone: AlarmTone,
        vibrate: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy
                    .start_timer(&label, duration_ms, tone.id(), vibrate)
                    .await;
            })
            .detach();
        }
    }

    fn call_timer(&mut self, method: &'static str, id: String, cx: &mut Context<Self>) {
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = match method {
                    "pause" => proxy.pause_timer(&id).await,
                    "resume" => proxy.resume_timer(&id).await,
                    "reset" => proxy.reset_timer(&id).await,
                    "add_minute" => proxy.add_timer_minute(&id).await,
                    "delete" => proxy.delete_timer(&id).await,
                    _ => Ok(()),
                };
            })
            .detach();
        }
    }

    fn save_cities(&mut self, cities: Vec<WorldCity>, cx: &mut Context<Self>) {
        self.snapshot.cities = cities.clone();
        if let Some(proxy) = self.proxy.clone()
            && let Ok(json) = serde_json::to_string(&cities)
        {
            cx.background_spawn(async move {
                let _ = proxy.set_cities(&json).await;
            })
            .detach();
        }
    }

    fn play_preview(&self, tone: AlarmTone, cx: &mut Context<Self>) {
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.preview_tone(tone.id()).await;
            })
            .detach();
        }
    }

    fn stop_preview(&self, cx: &mut Context<Self>) {
        if let Some(proxy) = self.proxy.clone() {
            cx.background_spawn(async move {
                let _ = proxy.stop_preview().await;
            })
            .detach();
        }
    }

    // --- Chrome (mobile top group + tab bar, desktop sidebar) ---

    fn top_group(&self, now: Instant) -> Div {
        let look = self.look.clone();
        let launch_alpha = self.launch.group(now);
        let title_layer = |id: &'static str, title: &'static str, shift_x: f32, opacity: f32| {
            div()
                .id(id)
                .absolute()
                .inset_0()
                .px(px(16.))
                .left(px(shift_x))
                .opacity(opacity)
                .flex()
                .items_center()
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(solid(look.palette.foreground))
                        .child(tr(title)),
                )
        };
        let mut group = glass_group(&look).size_full().relative().overflow_hidden();
        if let Some(slide) = &self.tab_slide {
            let side = if slide.to > slide.from { 1.0 } else { -1.0 };
            let out = slide.tween.segment(0, motion::GROUP_OUT).progress(now);
            let come = decelerate(
                slide
                    .tween
                    .segment(motion::GROUP_IN_DELAY, motion::GROUP_IN)
                    .progress(now),
            );
            group = group
                .child(title_layer(
                    "top-leaving",
                    slide.leaving.title(),
                    -side * 12.0 * out,
                    1.0 - out,
                ))
                .child(title_layer(
                    "top-shown",
                    self.tab.title(),
                    side * 12.0 * (1.0 - come),
                    come,
                ));
        } else {
            group = group.child(title_layer(
                "top-shown",
                self.tab.title(),
                0.0,
                launch_alpha,
            ));
        }
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(group)
    }

    fn fab(&self, now: Instant, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.fab_reveal.visible(now) {
            return None;
        }
        let progress = self.fab_reveal.progress(now);
        let live = self.fab_reveal.is_shown();
        let tab = match self.tab {
            Tab::Alarms | Tab::World => self.tab,
            Tab::Timers | Tab::Stopwatch => self.last_fab_tab,
        };
        let (id, label) = match tab {
            Tab::Alarms => ("fab-new-alarm", tr("New alarm")),
            Tab::World => ("fab-add-city", tr("Add city")),
            Tab::Timers | Tab::Stopwatch => return None,
        };
        let look = self.look.clone();
        let accent = look.accent;
        let fg = look.palette.foreground;
        let hover_bg = solid(lerp_rgb(accent, fg, HOVER_FILL));
        let pressed_bg = solid(lerp_rgb(accent, fg, PRESSED_FILL));
        let on_accent = solid(look.on_accent);
        let travel = 20.0 * (1.0 - progress);

        let btn = div()
            .id(id)
            .absolute()
            .occlude()
            .rounded_full()
            .bg(solid(accent))
            .shadow(shadow(&look))
            .opacity(progress)
            .flex()
            .items_center()
            .justify_center()
            .when(live, |el| {
                el.cursor_pointer()
                    .when(self.wide, |el| el.hover(move |s| s.bg(hover_bg)))
                    .active(move |s| s.bg(pressed_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match tab {
                            Tab::Alarms => this.open_new_alarm(window, cx),
                            Tab::World => this.world.update(cx, |w, cx| w.open_picker(window, cx)),
                            Tab::Timers | Tab::Stopwatch => {}
                        }
                    }))
            });

        if self.wide {
            Some(
                btn.right(px(24.))
                    .bottom(px(24. + self.gesture_zone - travel))
                    .h(px(52.))
                    .pl(px(18.))
                    .pr(px(22.))
                    .gap(px(10.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(on_accent)
                    .child(render_glyph(Glyph::Std(Icon::Plus), 20.0, on_accent))
                    .child(label),
            )
        } else {
            Some(
                btn.right(px(16.))
                    .bottom(px(TAB_BAR + GESTURE_INSET + 16. - travel))
                    .size(px(56.))
                    .child(render_glyph(Glyph::Std(Icon::Plus), 24.0, on_accent)),
            )
        }
    }

    fn mobile_tab_bar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let look = self.look.clone();
        let palette = &look.palette;
        let pill_pos = self.tab_indicator.value();
        let cell = (width / Tab::ALL.len() as f32).max(1.0);
        let running_timers = self.snapshot.timers.iter().filter(|t| t.running).count();
        let tab_area = TAB_BAR + GESTURE_INSET - TAB_GESTURE_PAD;

        let mut tabs = div().relative().h(px(tab_area)).flex().child(
            div()
                .absolute()
                .top(px(PILL_TOP))
                .left(px(pill_pos * cell + (cell - PILL_WIDTH) / 2.0))
                .w(px(PILL_WIDTH))
                .h(px(PILL_HEIGHT))
                .rounded_full()
                .bg(solid(look.accent)),
        );

        for (index, (tab, glyph, label)) in Tab::ALL.into_iter().enumerate() {
            let selected = self.tab == tab;
            let under = (1.0 - (pill_pos - index as f32).abs()).clamp(0.0, 1.0);
            let glyph_ink = lerp_rgb(palette.secondary, look.on_accent, under);
            let label_ink = lerp_rgb(palette.secondary, palette.foreground, under);
            let badge = (tab == Tab::Timers && running_timers > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(8.))
                    .size(px(8.))
                    .rounded_full()
                    .bg(solid(look.accent))
            });
            tabs = tabs.child(
                div()
                    .id(("tab", index))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(PILL_TOP))
                    .gap(px(3.))
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(solid(label_ink))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.switch_tab(tab, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .w(px(PILL_WIDTH))
                            .h(px(PILL_HEIGHT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(render_glyph(glyph, TAB_ICON_SIZE, solid(glyph_ink)))
                            .children(badge),
                    )
                    .child(div().max_w_full().truncate().child(tr(label))),
            );
        }

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .backdrop_blur(px(floating::BACKDROP_BLUR))
            .bg(bar_fill(&look))
            .border_t(px(floating::EDGE_WIDTH))
            .border_color(color(palette.foreground, palette.edge_alpha))
            .pb(px(TAB_GESTURE_PAD))
            .child(tabs)
    }

    fn desktop_sidebar(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        const ROW_H: f32 = 44.0;
        const ROW_GAP: f32 = 4.0;
        const PAD: f32 = 6.0;
        let look = self.look.clone();
        let enabled_alarms = self.snapshot.alarms.iter().filter(|a| a.enabled).count();
        let running_timers = self.snapshot.timers.iter().filter(|t| t.running).count();
        let pill_pos = self.tab_indicator.value();
        let launch_alpha = self.launch.group(now);

        let pill = div()
            .absolute()
            .left(px(PAD))
            .right(px(PAD))
            .top(px(PAD + pill_pos * (ROW_H + ROW_GAP)))
            .h(px(ROW_H))
            .rounded(denial_look_gpui::control_radius(&look))
            .bg(solid(look.accent));

        let mut nav = island(&look)
            .relative()
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .child(pill);
        for (idx, (tab, glyph, label)) in Tab::ALL.into_iter().enumerate() {
            let selected = self.tab == tab;
            let under = (1.0 - (pill_pos - idx as f32).abs()).clamp(0.0, 1.0);
            let hover = color(look.palette.foreground, HOVER_FILL);
            let glyph_ink = lerp_rgb(look.palette.secondary, look.on_accent, under);
            let label_ink = lerp_rgb(look.palette.foreground, look.on_accent, under);
            let badge_ink = lerp_rgb(look.palette.secondary, look.on_accent, under);
            let badge_count = match tab {
                Tab::Alarms if enabled_alarms > 0 => Some(enabled_alarms),
                Tab::Timers if running_timers > 0 => Some(running_timers),
                _ => None,
            };
            nav = nav.child(
                div()
                    .id(("nav", idx))
                    .relative()
                    .h(px(ROW_H))
                    .px(px(12.))
                    .rounded(denial_look_gpui::control_radius(&look))
                    .when(!selected, |el| el.hover(move |s| s.bg(hover)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.switch_tab(tab, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(render_glyph(glyph, 19.0, solid(glyph_ink)))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(solid(label_ink))
                                    .child(tr(label)),
                            ),
                    )
                    .children(badge_count.map(|n| {
                        div()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(if under > 0.5 {
                                solid(look.on_accent).opacity(0.22)
                            } else {
                                denial_look_gpui::control_fill(&look)
                            })
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(solid(badge_ink))
                            .child(n.to_string())
                    })),
            );
        }

        div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .pt(px(self.status_top + 16.))
            .px(px(12.))
            .pb(px(12.))
            .opacity(launch_alpha)
            .flex()
            .flex_col()
            .child(nav)
    }

    fn tab_content(
        &self,
        tab: Tab,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match tab {
            Tab::Alarms => self.alarms_screen(top_pad, bottom_pad, now, cx),
            Tab::World => self.world.clone().into_any_element(),
            Tab::Timers => self.timers.clone().into_any_element(),
            Tab::Stopwatch => self.stopwatch.clone().into_any_element(),
        }
    }

    fn mobile_tabs_stage(
        &self,
        width: f32,
        top_pad: f32,
        bottom_pad: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let pane = |id: &'static str, tab: Tab, shift_x: f32, cx: &mut Context<Self>| {
            div()
                .id(id)
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(shift_x))
                .w(px(width))
                .child(self.tab_content(tab, top_pad, bottom_pad, now, cx))
        };
        let mut stage = div().size_full().relative().overflow_hidden();
        if let Some(slide) = &self.tab_slide {
            let t = decelerate(slide.tween.progress(now));
            let side = if slide.to > slide.from { 1.0 } else { -1.0 };
            stage = stage
                .child(pane("tab-leaving", slide.leaving, -side * t * width, cx))
                .child(pane("tab-shown", self.tab, side * (1.0 - t) * width, cx));
        } else {
            stage = stage.child(pane("tab-shown", self.tab, 0.0, cx));
        }
        stage
    }
}

impl Render for Clock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let wide = width >= WIDE_BREAKPOINT;
        if self.wide != wide {
            self.wide = wide;
        }
        self.gesture_zone = gesture_zone(window);

        // Advance active motion states and request frames only while moving.
        self.tab_indicator.advance(now);
        self.tab_enter.tick(now);
        self.fab_reveal.tick(now);
        self.editor.tick(now);
        let sliding = self
            .tab_slide
            .as_ref()
            .is_some_and(|slide| slide.tween.running(now));
        if !sliding {
            self.tab_slide = None;
        }
        let animating = sliding
            || self.tab_indicator.running()
            || self.tab_enter.running(now)
            || self.launch.running(now)
            || self.fab_reveal.running(now)
            || self.editor.running(now);
        denial_look_gpui::motion::drive(window, animating);

        let top_pad = if self.wide {
            self.status_top + 16.0
        } else {
            self.status_top + INSET + content_top()
        };
        let bottom_pad = if self.wide {
            self.gesture_zone + 16.0
        } else {
            content_bottom(self.keyboard_height, TAB_BAR, 0.0)
        };
        let fab_bottom_pad = if self.wide {
            self.gesture_zone + 92.0
        } else {
            content_bottom(self.keyboard_height, TAB_BAR + FAB_CLEARANCE, 0.0)
        };

        // Keep sub-entities synchronized with current geometry without unnecessary notifies.
        let wide_flag = self.wide;
        let status_top = self.status_top;
        self.world.update(cx, |w, _| {
            w.wide = wide_flag;
            w.top_pad = top_pad;
            w.bottom_pad = fab_bottom_pad;
        });
        self.timers.update(cx, |t, _| {
            t.wide = wide_flag;
            t.top_pad = top_pad;
            t.bottom_pad = bottom_pad;
        });
        self.stopwatch.update(cx, |s, _| {
            s.wide = wide_flag;
            s.top_pad = top_pad;
            s.bottom_pad = bottom_pad;
        });
        self.tones.update(cx, |tones, _| tones.wide = wide_flag);
        self.ringing_view.update(cx, |r, _| {
            r.status_top = status_top;
        });

        let root = div()
            .size_full()
            .relative()
            .key_context("Clock")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::handle_back))
            .on_action(cx.listener(Self::handle_new_item))
            .on_action(cx.listener(Self::handle_space))
            .on_action(cx.listener(Self::handle_enter))
            .on_action(cx.listener(|this, _: &Tab1, _, cx| this.switch_tab(Tab::Alarms, cx)))
            .on_action(cx.listener(|this, _: &Tab2, _, cx| this.switch_tab(Tab::World, cx)))
            .on_action(cx.listener(|this, _: &Tab3, _, cx| this.switch_tab(Tab::Timers, cx)))
            .on_action(cx.listener(|this, _: &Tab4, _, cx| this.switch_tab(Tab::Stopwatch, cx)))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground));

        // Active ringing alert takes over the whole window (and over lock screen on mobile).
        if self.is_ringing() {
            return root.child(self.ringing_view.clone());
        }

        if self.wide {
            let (dx, dy) = self.tab_enter.offset(now);
            let opacity = self.tab_enter.opacity(now);
            let content = self.tab_content(self.tab, top_pad, fab_bottom_pad, now, cx);
            return root
                .child(
                    div()
                        .size_full()
                        .flex()
                        .child(self.desktop_sidebar(now, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(px(CONTENT_MAX_WIDTH))
                                        .h_full()
                                        .relative()
                                        .left(px(dx))
                                        .top(px(dy))
                                        .opacity(opacity)
                                        .child(content),
                                ),
                        ),
                )
                .children(self.fab(now, cx))
                .children(self.alarm_editor_overlay(now, cx))
                .child(self.tones.clone());
        }

        // Mobile narrow layout: side-by-side sliding tabs under top glass group and tab bar.
        let stage = self.mobile_tabs_stage(width, top_pad, fab_bottom_pad, now, cx);
        root.child(stage)
            .child(self.top_group(now))
            .child(self.mobile_tab_bar(width, cx))
            .children(self.fab(now, cx))
            .children(self.alarm_editor_overlay(now, cx))
            .child(self.tones.clone())
    }
}

/// Connects to `org.denialwm.Clock1` on the session bus. When running directly
/// from a developer build on desktop without the systemd user unit installed,
/// spawns a sibling `denial-clockd` automatically and connects to it.
async fn connect_or_spawn_daemon() -> Option<Clock1Proxy<'static>> {
    let bus = zbus::Connection::session().await.ok()?;
    let proxy = Clock1Proxy::new(&bus).await.ok()?;
    if proxy.get_state().await.is_ok() {
        return Some(proxy);
    }
    spawn_sibling_daemon();
    for _ in 0..20 {
        async_io::Timer::after(Duration::from_millis(100)).await;
        if proxy.get_state().await.is_ok() {
            return Some(proxy);
        }
    }
    None
}

fn spawn_sibling_daemon() {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("denial-clockd")))
        .filter(|p| p.exists());
    let installed = PathBuf::from("/usr/lib/denial-apps/denial-clockd");
    let program = if let Some(p) = sibling {
        p
    } else if installed.exists() {
        installed
    } else {
        PathBuf::from("denial-clockd")
    };
    let _ = Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}
