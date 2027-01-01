//! Battery usage history recorded by Phonewave's `battery-statsd`.
//!
//! Reads closed hourly buckets from `/var/lib/battery-stats/hours.jsonl` and
//! open buckets from `/run/battery-stats/open.json`, both world-readable, and
//! checks `battery-statsd.service` on the system bus. Everything is read and
//! aggregated off the UI thread so rendering only reads precomputed summaries.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use zbus::Connection;

use crate::clock;

pub const STATE_DIR: &str = "/var/lib/battery-stats";
pub const RUN_DIR: &str = "/run/battery-stats";
const HOURS_FILE: &str = "hours.jsonl";
const OPEN_FILE: &str = "open.json";
const UNIT: &str = "battery-statsd.service";

/// Qualcomm sleep stats that only count while the whole device sleeps.
const SYSTEM_SLEEP: [(&str, &str); 3] = [("aosd", "Whole chip"), ("cxsd", "CX"), ("ddr", "DDR")];

fn not_a_subsystem(name: &str) -> bool {
    matches!(name, "apss" | "dcp") || name.ends_with("_island")
}

/// What the device was doing, matching `battery-stats`'s JSON encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    ScreenOn,
    ScreenOff,
    Asleep,
    Charging,
}

impl State {
    pub const ALL: [State; 4] = [
        State::ScreenOn,
        State::ScreenOff,
        State::Asleep,
        State::Charging,
    ];

    pub fn label(self) -> &'static str {
        match self {
            State::ScreenOn => "Screen on",
            State::ScreenOff => "Screen off",
            State::Asleep => "Asleep",
            State::Charging => "Charging",
        }
    }
}

/// Time span shown in the Battery usage section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    Day,
    Week,
    Month,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Day, Range::Week, Range::Month];
    pub const LABELS: [&'static str; 3] = ["24 hours", "7 days", "31 days"];

    pub fn index(self) -> usize {
        match self {
            Range::Day => 0,
            Range::Week => 1,
            Range::Month => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Range::Day)
    }

    pub fn label(self) -> &'static str {
        Self::LABELS[self.index()]
    }

    fn slot_count_and_seconds(self) -> (usize, i64) {
        match self {
            Range::Day => (24, 3600),
            Range::Week => (28, 6 * 3600),
            Range::Month => (31, 86400),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Cluster {
    pub cpus: u32,
    pub busy: f64,
    #[serde(default)]
    pub at: BTreeMap<u32, f64>,
    #[serde(default)]
    pub model_j: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct OnTime {
    pub active: f64,
    pub total: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Wake {
    #[serde(default)]
    pub events: u64,
    #[serde(default)]
    pub wakeups: u64,
    #[serde(default)]
    pub active: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Bytes {
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub cpu: BTreeMap<String, Cluster>,
    #[serde(default)]
    pub on: BTreeMap<String, OnTime>,
    #[serde(default)]
    pub ddr: BTreeMap<u32, f64>,
    #[serde(default)]
    pub sleep: BTreeMap<String, f64>,
    #[serde(default)]
    pub wakeups: BTreeMap<String, Wake>,
    #[serde(default)]
    pub net: BTreeMap<String, Bytes>,
}

impl Usage {
    fn add(&mut self, other: &Usage) {
        for (name, c) in &other.cpu {
            let mine = self.cpu.entry(name.clone()).or_default();
            mine.cpus = c.cpus;
            mine.busy += c.busy;
            for (mhz, s) in &c.at {
                *mine.at.entry(*mhz).or_insert(0.0) += s;
            }
            if let Some(j) = c.model_j {
                *mine.model_j.get_or_insert(0.0) += j;
            }
        }
        for (name, t) in &other.on {
            let mine = self.on.entry(name.clone()).or_default();
            mine.active += t.active;
            mine.total += t.total;
        }
        for (mhz, s) in &other.ddr {
            *self.ddr.entry(*mhz).or_insert(0.0) += s;
        }
        for (name, s) in &other.sleep {
            *self.sleep.entry(name.clone()).or_insert(0.0) += s;
        }
        for (name, w) in &other.wakeups {
            let mine = self.wakeups.entry(name.clone()).or_default();
            mine.events += w.events;
            mine.wakeups += w.wakeups;
            mine.active += w.active;
        }
        for (name, b) in &other.net {
            let mine = self.net.entry(name.clone()).or_default();
            mine.rx += b.rx;
            mine.tx += b.tx;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Bucket {
    pub hour: i64,
    pub state: State,
    pub build: String,
    pub seconds: f64,
    pub wh: f64,
    #[serde(default)]
    pub gauge_wh: f64,
    #[serde(default)]
    pub brightness: f64,
    #[serde(default)]
    pub level: Option<[f64; 2]>,
    #[serde(default)]
    pub usage: Usage,
}

impl Bucket {
    fn empty(hour: i64, state: State) -> Self {
        Self {
            hour,
            state,
            build: String::new(),
            seconds: 0.0,
            wh: 0.0,
            gauge_wh: 0.0,
            brightness: 0.0,
            level: None,
            usage: Usage::default(),
        }
    }

    fn add(&mut self, other: &Bucket) {
        self.seconds += other.seconds;
        self.wh += other.wh;
        self.gauge_wh += other.gauge_wh;
        self.brightness += other.brightness;
        self.level = match (self.level, other.level) {
            (Some([a, _]), Some([_, b])) => Some([a, b]),
            (a, b) => a.or(b),
        };
        self.usage.add(&other.usage);
    }

    fn watts(&self) -> f64 {
        if self.seconds > 0.0 {
            self.wh * 3600.0 / self.seconds
        } else {
            0.0
        }
    }
}

/// Complete, precomputed snapshot held by Settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// True when `battery-statsd` is running or its data files exist.
    pub available: bool,
    /// True while `battery-statsd.service` is active on systemd.
    pub running: bool,
    pub ranges: [RangeReport; 3],
    /// All builds across the full retained book (up to 31 days), newest first.
    pub builds: Vec<BuildRow>,
}

impl Snapshot {
    pub fn range(&self, range: Range) -> &RangeReport {
        &self.ranges[range.index()]
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RangeReport {
    pub has_data: bool,
    pub used_wh: f64,
    pub charged_wh: f64,
    pub gauge_wh: f64,
    pub level: Option<(f64, f64)>,
    pub build_count: usize,
    pub latest_build: Option<String>,
    pub chart: Chart,
    pub states: Vec<StateSummary>,
    pub hardware: Vec<HardwareReport>,
    pub hours: Vec<HourRow>,
}

impl RangeReport {
    pub fn hardware_for(&self, state: State) -> Option<&HardwareReport> {
        self.hardware.iter().find(|report| report.state == state)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chart {
    pub slots: Vec<ChartSlot>,
    pub axis_labels: Vec<String>,
    pub has_level: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartSlot {
    pub start_unix: i64,
    pub label: String,
    pub has_data: bool,
    pub level: Option<(f64, f64)>,
    pub used_wh: f64,
    pub charged_wh: f64,
    pub screen_on_s: f64,
    pub screen_on_w: f64,
    pub screen_off_s: f64,
    pub screen_off_w: f64,
    pub asleep_s: f64,
    pub asleep_w: f64,
    pub charging_s: f64,
    /// Share of the slot spent with the screen on, 0..=1.
    pub active_fraction: f32,
    /// Dominant charging interval in this slot.
    pub charging: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateSummary {
    pub state: State,
    pub seconds: f64,
    /// Positive Wh drained, or Wh into battery for `State::Charging`.
    pub wh: f64,
    /// Share of total discharge energy (0 for Charging).
    pub share: f32,
    pub watts: f64,
    /// Mean brightness fraction 0..=1 for `State::ScreenOn`.
    pub brightness: Option<f64>,
    /// Whole-chip deep sleep fraction 0..=1 (`aosd`) for `State::Asleep`.
    pub deep_sleep: Option<f64>,
    pub has_hardware: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HardwareReport {
    pub state: State,
    pub seconds: f64,
    pub wh: f64,
    pub watts: f64,
    pub brightness: Option<f64>,
    pub cpu: Vec<CpuRow>,
    pub cpu_model_w: Option<f64>,
    pub powered: Vec<PercentRow>,
    pub ddr: Option<DdrStats>,
    /// Subsystem sleep (awake states) or system sleep (asleep state).
    pub sleep_is_system: bool,
    pub sleep: Vec<PercentRow>,
    /// Total wakeups while asleep.
    pub total_wakeups: Option<u64>,
    /// Top wakeup sources (count) for asleep.
    pub wakeups: Vec<(String, u64)>,
    /// Top wakelock holders (seconds active) for screen off.
    pub held_by: Vec<(String, f64)>,
    pub network: Vec<NetRow>,
}

impl HardwareReport {
    pub fn is_empty(&self) -> bool {
        self.brightness.is_none()
            && self.cpu.is_empty()
            && self.powered.is_empty()
            && self.ddr.is_none()
            && self.sleep.is_empty()
            && self.total_wakeups.is_none()
            && self.held_by.is_empty()
            && self.network.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CpuRow {
    pub name: String,
    pub busy_fraction: f32,
    pub mean_ghz: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PercentRow {
    pub name: String,
    pub fraction: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DdrStats {
    pub lowest_mhz: u32,
    pub lowest_fraction: f32,
    pub peak: Option<(u32, f32)>,
    pub mean_ghz: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetRow {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HourRow {
    pub hour: i64,
    pub day_label: String,
    pub time_label: String,
    pub level: Option<(f64, f64)>,
    pub screen_on: Option<(f64, f64)>,
    pub screen_off: Option<(f64, f64)>,
    pub asleep: Option<(f64, f64)>,
    pub charging: Option<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildRow {
    pub build: String,
    pub first_unix: i64,
    pub first_label: String,
    pub latest: bool,
    pub screen_on: Option<(f64, f64)>,
    pub screen_off: Option<(f64, f64)>,
    pub asleep: Option<(f64, f64)>,
}

/// Caches parsed `hours.jsonl` between polls so 10-second refreshes only
/// re-read the small `/run/battery-stats/open.json` file.
#[derive(Default)]
pub struct Reader {
    hours_stamp: Option<(Option<SystemTime>, u64)>,
    closed: Vec<Bucket>,
}

impl Reader {
    /// Checks `battery-statsd` availability and reads the latest snapshot.
    pub async fn read(&mut self, twenty_four: bool) -> Snapshot {
        let running = service_running().await;
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.read_from(
            Path::new(STATE_DIR),
            Path::new(RUN_DIR),
            running,
            now_unix,
            twenty_four,
        )
    }

    pub fn read_from(
        &mut self,
        state_dir: &Path,
        run_dir: &Path,
        running: bool,
        now_unix: i64,
        twenty_four: bool,
    ) -> Snapshot {
        let hours_path = state_dir.join(HOURS_FILE);
        let open_path = run_dir.join(OPEN_FILE);
        let hours_meta = fs::metadata(&hours_path).ok();
        let open_exists = open_path.exists();
        let available = running || hours_meta.is_some() || open_exists;
        if !available {
            self.hours_stamp = None;
            self.closed.clear();
            return Snapshot::default();
        }
        match hours_meta {
            Some(meta) => {
                let stamp = (meta.modified().ok(), meta.len());
                if self.hours_stamp != Some(stamp) {
                    self.closed = load_jsonl(&hours_path);
                    self.hours_stamp = Some(stamp);
                }
            }
            None => {
                self.hours_stamp = None;
                self.closed.clear();
            }
        }
        let open = load_open(&open_path);
        let mut all = Vec::with_capacity(self.closed.len() + open.len());
        all.extend(self.closed.iter().cloned());
        all.extend(open);
        build_snapshot(&all, running, now_unix, twenty_four)
    }
}

async fn service_running() -> bool {
    let Ok(bus) = Connection::system().await else {
        return false;
    };
    let Ok(reply) = bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnit",
            &(UNIT,),
        )
        .await
    else {
        return false;
    };
    let Ok(path) = reply.body().deserialize::<zbus::zvariant::OwnedObjectPath>() else {
        return false;
    };
    let Ok(builder) = zbus::proxy::Builder::<zbus::Proxy>::new(&bus)
        .destination("org.freedesktop.systemd1")
        .and_then(|b| b.path(path))
        .and_then(|b| b.interface("org.freedesktop.systemd1.Unit"))
    else {
        return false;
    };
    let Ok(unit) = builder
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
    else {
        return false;
    };
    let Ok(active) = unit.get_property::<String>("ActiveState").await else {
        return false;
    };
    matches!(
        active.as_str(),
        "active" | "activating" | "reloading" | "refreshing"
    )
}

fn load_jsonl(path: &Path) -> Vec<Bucket> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Bucket>(line).ok())
        .collect()
}

fn load_open(path: &Path) -> Vec<Bucket> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Bucket>>(&bytes).ok())
        .unwrap_or_default()
}

fn hour_of(unix: i64) -> i64 {
    unix.div_euclid(3600) * 3600
}

pub fn build_snapshot(
    buckets: &[Bucket],
    running: bool,
    now_unix: i64,
    twenty_four: bool,
) -> Snapshot {
    let current_hour = hour_of(now_unix);
    let ranges = [
        build_range(buckets, Range::Day, current_hour, twenty_four),
        build_range(buckets, Range::Week, current_hour, twenty_four),
        build_range(buckets, Range::Month, current_hour, twenty_four),
    ];
    let builds = build_builds(buckets, twenty_four);
    Snapshot {
        available: true,
        running,
        ranges,
        builds,
    }
}

fn build_range(
    buckets: &[Bucket],
    range: Range,
    current_hour: i64,
    twenty_four: bool,
) -> RangeReport {
    let (slot_count, slot_secs) = range.slot_count_and_seconds();
    let end_unix = current_hour + 3600;
    let since_unix = end_unix - slot_count as i64 * slot_secs;

    let slice: Vec<&Bucket> = buckets
        .iter()
        .filter(|b| b.hour >= since_unix && b.hour < end_unix)
        .collect();
    if slice.is_empty() {
        return RangeReport {
            chart: build_chart(&[], range, since_unix, slot_count, slot_secs, twenty_four),
            ..Default::default()
        };
    }

    let states_map = by_state(slice.iter().copied());
    let used_wh: f64 = states_map
        .iter()
        .filter(|(s, _)| **s != State::Charging)
        .map(|(_, b)| b.wh.max(0.0))
        .sum();
    let charged_wh: f64 = states_map
        .get(&State::Charging)
        .map_or(0.0, |b| -b.wh);
    let gauge_wh: f64 = states_map
        .iter()
        .filter(|(s, _)| **s != State::Charging)
        .map(|(_, b)| b.gauge_wh)
        .sum();

    let mut builds: Vec<&str> = slice.iter().map(|b| b.build.as_str()).collect();
    builds.sort_unstable();
    builds.dedup();
    let latest_build = slice
        .iter()
        .max_by_key(|b| b.hour)
        .map(|b| b.build.clone());

    let mut states = Vec::new();
    let mut hardware = Vec::new();
    for state in State::ALL {
        let Some(bucket) = states_map.get(&state) else {
            continue;
        };
        if bucket.seconds < 1.0 {
            continue;
        }
        let hw = build_hardware(state, bucket);
        let has_hardware = !hw.is_empty();
        let (wh, share) = if state == State::Charging {
            (-bucket.wh, 0.0)
        } else {
            let w = bucket.wh.max(0.0);
            let s = if used_wh > 0.0 {
                (w / used_wh).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            (w, s)
        };
        let brightness = (state == State::ScreenOn && bucket.seconds > 0.0)
            .then(|| (bucket.brightness / bucket.seconds).clamp(0.0, 1.0));
        let deep_sleep = (state == State::Asleep && bucket.seconds > 0.0)
            .then(|| {
                bucket
                    .usage
                    .sleep
                    .get("aosd")
                    .map(|s| (*s / bucket.seconds).clamp(0.0, 1.0))
            })
            .flatten();
        states.push(StateSummary {
            state,
            seconds: bucket.seconds,
            wh,
            share,
            watts: if state == State::Charging {
                (-bucket.wh) * 3600.0 / bucket.seconds
            } else {
                bucket.watts().max(0.0)
            },
            brightness,
            deep_sleep,
            has_hardware,
        });
        if has_hardware {
            hardware.push(hw);
        }
    }

    RangeReport {
        has_data: true,
        used_wh,
        charged_wh,
        gauge_wh,
        level: chronological_levels(&slice),
        build_count: builds.len(),
        latest_build,
        chart: build_chart(&slice, range, since_unix, slot_count, slot_secs, twenty_four),
        states,
        hardware,
        hours: build_hours(&slice, current_hour, twenty_four),
    }
}

fn by_state<'a>(buckets: impl IntoIterator<Item = &'a Bucket>) -> BTreeMap<State, Bucket> {
    let mut map: BTreeMap<State, Bucket> = BTreeMap::new();
    for b in buckets {
        map.entry(b.state)
            .or_insert_with(|| Bucket::empty(b.hour, b.state))
            .add(b);
    }
    map
}

/// First level at the earliest hour and last level at the latest hour,
/// keeping file order within an hour.
fn chronological_levels(buckets: &[&Bucket]) -> Option<(f64, f64)> {
    let min_hour = buckets
        .iter()
        .filter(|b| b.level.is_some())
        .map(|b| b.hour)
        .min()?;
    let max_hour = buckets
        .iter()
        .filter(|b| b.level.is_some())
        .map(|b| b.hour)
        .max()?;
    let first = buckets
        .iter()
        .find(|b| b.hour == min_hour && b.level.is_some())?
        .level?[0];
    let last = buckets
        .iter()
        .rev()
        .find(|b| b.hour == max_hour && b.level.is_some())?
        .level?[1];
    Some((first, last))
}

fn build_chart(
    slice: &[&Bucket],
    range: Range,
    since_unix: i64,
    slot_count: usize,
    slot_secs: i64,
    twenty_four: bool,
) -> Chart {
    let mut grouped: Vec<Vec<&Bucket>> = vec![Vec::new(); slot_count];
    for &b in slice {
        let idx = ((b.hour - since_unix) / slot_secs) as usize;
        if let Some(slot) = grouped.get_mut(idx) {
            slot.push(b);
        }
    }

    let mut has_level = false;
    let slots: Vec<ChartSlot> = grouped
        .into_iter()
        .enumerate()
        .map(|(idx, list)| {
            let start_unix = since_unix + idx as i64 * slot_secs;
            let label = slot_label(range, start_unix, slot_secs, twenty_four);
            if list.is_empty() {
                return ChartSlot {
                    start_unix,
                    label,
                    has_data: false,
                    level: None,
                    used_wh: 0.0,
                    charged_wh: 0.0,
                    screen_on_s: 0.0,
                    screen_on_w: 0.0,
                    screen_off_s: 0.0,
                    screen_off_w: 0.0,
                    asleep_s: 0.0,
                    asleep_w: 0.0,
                    charging_s: 0.0,
                    active_fraction: 0.0,
                    charging: false,
                };
            }
            let level = chronological_levels(&list);
            if level.is_some() {
                has_level = true;
            }
            let states = by_state(list.iter().copied());
            let used_wh: f64 = states
                .iter()
                .filter(|(s, _)| **s != State::Charging)
                .map(|(_, b)| b.wh.max(0.0))
                .sum();
            let charged_wh = states.get(&State::Charging).map_or(0.0, |b| -b.wh);
            let get_sw = |s: State| {
                states
                    .get(&s)
                    .map_or((0.0, 0.0), |b| (b.seconds, b.watts().max(0.0)))
            };
            let (screen_on_s, screen_on_w) = get_sw(State::ScreenOn);
            let (screen_off_s, screen_off_w) = get_sw(State::ScreenOff);
            let (asleep_s, asleep_w) = get_sw(State::Asleep);
            let charging_s = states.get(&State::Charging).map_or(0.0, |b| b.seconds);
            let total_s = screen_on_s + screen_off_s + asleep_s + charging_s;
            let active_fraction = (screen_on_s / slot_secs as f64).clamp(0.0, 1.0) as f32;
            let charging = charged_wh > 0.05 || (total_s > 0.0 && charging_s / total_s > 0.4);
            ChartSlot {
                start_unix,
                label,
                has_data: true,
                level,
                used_wh,
                charged_wh,
                screen_on_s,
                screen_on_w,
                screen_off_s,
                screen_off_w,
                asleep_s,
                asleep_w,
                charging_s,
                active_fraction,
                charging,
            }
        })
        .collect();

    let ticks: [usize; 5] = match range {
        Range::Day => [0, 6, 12, 18, 23],
        Range::Week => [0, 7, 14, 21, 27],
        Range::Month => [0, 8, 15, 23, 30],
    };
    let axis_labels = ticks
        .iter()
        .enumerate()
        .map(|(ix, &slot_idx)| {
            if ix == ticks.len() - 1 {
                return match range {
                    Range::Day => "Now".to_owned(),
                    Range::Week | Range::Month => "Today".to_owned(),
                };
            }
            let unix = since_unix + slot_idx as i64 * slot_secs;
            axis_label(range, unix, twenty_four)
        })
        .collect();

    Chart {
        slots,
        axis_labels,
        has_level,
    }
}

fn build_hardware(state: State, b: &Bucket) -> HardwareReport {
    let u = &b.usage;
    let awake = state != State::Asleep;
    let brightness = (state == State::ScreenOn && b.seconds > 0.0)
        .then(|| (b.brightness / b.seconds).clamp(0.0, 1.0));

    let mut cpu = Vec::new();
    let mut model_total = 0.0;
    let mut modelled = false;
    if awake {
        for (name, c) in &u.cpu {
            let at_total: f64 = c.at.values().sum();
            let mean_mhz = if at_total > 0.0 {
                c.at.iter().map(|(mhz, s)| *mhz as f64 * s).sum::<f64>() / at_total
            } else {
                0.0
            };
            let denom = c.cpus as f64 * b.seconds;
            let busy_fraction = if denom > 0.0 {
                (c.busy / denom).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            cpu.push(CpuRow {
                name: name.clone(),
                busy_fraction,
                mean_ghz: mean_mhz / 1000.0,
            });
            if let Some(j) = c.model_j {
                model_total += j;
                modelled = true;
            }
        }
    }
    let cpu_model_w = (modelled && b.seconds > 0.0).then(|| model_total / b.seconds);

    let mut powered = Vec::new();
    if awake {
        for (name, t) in &u.on {
            if t.total > 0.0 {
                powered.push(PercentRow {
                    name: device_label(name),
                    fraction: (t.active / t.total).clamp(0.0, 1.0) as f32,
                });
            }
        }
    }

    let ddr_total: f64 = u.ddr.values().sum();
    let ddr = (ddr_total > 0.0).then(|| {
        let (&lowest_mhz, &lowest_s) = u.ddr.iter().next().unwrap();
        let peak = if u.ddr.len() > 1 {
            u.ddr
                .iter()
                .next_back()
                .map(|(&mhz, &s)| (mhz, (s / ddr_total).clamp(0.0, 1.0) as f32))
        } else {
            None
        };
        let mean_mhz = u.ddr.iter().map(|(mhz, s)| *mhz as f64 * s).sum::<f64>() / ddr_total;
        DdrStats {
            lowest_mhz,
            lowest_fraction: (lowest_s / ddr_total).clamp(0.0, 1.0) as f32,
            peak,
            mean_ghz: mean_mhz / 1000.0,
        }
    });

    let mut sleep = Vec::new();
    if !u.sleep.is_empty() && b.seconds > 0.0 {
        if awake {
            for (name, s) in &u.sleep {
                if !SYSTEM_SLEEP.iter().any(|(n, _)| n == name) && !not_a_subsystem(name) {
                    sleep.push(PercentRow {
                        name: name.to_uppercase(),
                        fraction: (*s / b.seconds).clamp(0.0, 1.0) as f32,
                    });
                }
            }
        } else {
            for (name, label) in SYSTEM_SLEEP {
                if let Some(&s) = u.sleep.get(name) {
                    sleep.push(PercentRow {
                        name: label.to_owned(),
                        fraction: (s / b.seconds).clamp(0.0, 1.0) as f32,
                    });
                }
            }
        }
    }

    let mut total_wakeups = None;
    let mut wakeups = Vec::new();
    if state == State::Asleep {
        let total: u64 = u.wakeups.values().map(|w| w.wakeups).sum();
        total_wakeups = Some(total);
        let mut top: Vec<(String, u64)> = u
            .wakeups
            .iter()
            .filter(|(_, w)| w.wakeups > 0)
            .map(|(n, w)| (n.clone(), w.wakeups))
            .collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(6);
        wakeups = top;
    }

    let mut held_by = Vec::new();
    if state == State::ScreenOff {
        let mut top: Vec<(String, f64)> = u
            .wakeups
            .iter()
            .filter(|(_, w)| w.active >= 1.0)
            .map(|(n, w)| (n.clone(), w.active))
            .collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(6);
        held_by = top;
    }

    let mut network: Vec<NetRow> = u
        .net
        .iter()
        .filter(|(_, bytes)| (bytes.rx + bytes.tx) as f64 / (1024.0 * 1024.0) >= 0.05)
        .map(|(name, bytes)| NetRow {
            name: name.clone(),
            rx: bytes.rx,
            tx: bytes.tx,
        })
        .collect();
    network.sort_by_key(|b| std::cmp::Reverse(b.rx + b.tx));

    HardwareReport {
        state,
        seconds: b.seconds,
        wh: if state == State::Charging {
            -b.wh
        } else {
            b.wh.max(0.0)
        },
        watts: if state == State::Charging {
            if b.seconds > 0.0 {
                (-b.wh) * 3600.0 / b.seconds
            } else {
                0.0
            }
        } else {
            b.watts().max(0.0)
        },
        brightness,
        cpu,
        cpu_model_w,
        powered,
        ddr,
        sleep_is_system: !awake,
        sleep,
        total_wakeups,
        wakeups,
        held_by,
        network,
    }
}

fn build_hours(slice: &[&Bucket], current_hour: i64, twenty_four: bool) -> Vec<HourRow> {
    let mut by_hour: BTreeMap<i64, Vec<&Bucket>> = BTreeMap::new();
    for &b in slice {
        by_hour.entry(b.hour).or_default().push(b);
    }
    let today = day_key(current_hour);
    let yesterday = day_key(current_hour - 86400);
    by_hour
        .into_iter()
        .rev()
        .map(|(hour, list)| {
            let states = by_state(list.iter().copied());
            let drain = |s: State| {
                states
                    .get(&s)
                    .filter(|b| b.seconds >= 1.0)
                    .map(|b| (b.seconds, b.watts().max(0.0)))
            };
            let charging = states
                .get(&State::Charging)
                .filter(|b| b.seconds >= 1.0)
                .map(|b| (b.seconds, -b.wh));
            let key = day_key(hour);
            let day_label = if key == today {
                "Today".to_owned()
            } else if key == yesterday {
                "Yesterday".to_owned()
            } else {
                format_day_heading(hour)
            };
            HourRow {
                hour,
                day_label,
                time_label: format_clock_hour(hour, twenty_four),
                level: chronological_levels(&list),
                screen_on: drain(State::ScreenOn),
                screen_off: drain(State::ScreenOff),
                asleep: drain(State::Asleep),
                charging,
            }
        })
        .collect()
}

fn build_builds(buckets: &[Bucket], twenty_four: bool) -> Vec<BuildRow> {
    let latest_build = buckets
        .iter()
        .max_by_key(|b| b.hour)
        .map(|b| b.build.as_str());
    let mut first_seen: BTreeMap<&str, i64> = BTreeMap::new();
    for b in buckets {
        first_seen
            .entry(b.build.as_str())
            .and_modify(|h| *h = (*h).min(b.hour))
            .or_insert(b.hour);
    }
    let mut rows: Vec<BuildRow> = first_seen
        .into_iter()
        .map(|(build, first_unix)| {
            let states = by_state(buckets.iter().filter(|b| b.build == build));
            let cell = |s: State| {
                states
                    .get(&s)
                    .filter(|b| b.seconds >= 1.0)
                    .map(|b| (b.watts().max(0.0), b.seconds))
            };
            BuildRow {
                build: build.to_owned(),
                first_unix,
                first_label: format_short_datetime(first_unix, twenty_four),
                latest: latest_build == Some(build),
                screen_on: cell(State::ScreenOn),
                screen_off: cell(State::ScreenOff),
                asleep: cell(State::Asleep),
            }
        })
        .collect();
    // Newest build first so the currently running build stands at the top.
    rows.sort_by(|a, b| {
        b.latest
            .cmp(&a.latest)
            .then_with(|| b.first_unix.cmp(&a.first_unix))
            .then_with(|| b.build.cmp(&a.build))
    });
    rows
}

fn device_label(name: &str) -> String {
    match name {
        "display" => "Display".to_owned(),
        "gpu" => "GPU".to_owned(),
        "ufs" => "Storage (UFS)".to_owned(),
        "wifi" => "Wi-Fi".to_owned(),
        other => other.to_owned(),
    }
}

/// Compact duration like "3h 29m", "45m", "30s".
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        let h = s / 3600;
        let m = (s % 3600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m:02}m")
        }
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// Formats bytes transferred on a network interface.
pub fn bytes(total: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = total as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else {
        format!("{:.1} MB", b / MIB)
    }
}

fn day_key(unix: i64) -> (i32, i32, i32) {
    let tm = clock::local(unix as libc::time_t);
    (tm.tm_year, tm.tm_mon, tm.tm_mday)
}

fn strftime_local(unix: i64, format: &str) -> String {
    let tm = clock::local(unix as libc::time_t);
    let Ok(fmt) = std::ffi::CString::new(format) else {
        return String::new();
    };
    let mut out = [0u8; 64];
    // SAFETY: `tm` is initialized by `clock::local`, `fmt` is NUL-terminated,
    // and `out.len()` bounds what `strftime` writes.
    let n = unsafe { libc::strftime(out.as_mut_ptr().cast(), out.len(), fmt.as_ptr(), &tm) };
    String::from_utf8_lossy(&out[..n]).into_owned()
}

fn format_clock_hour(unix: i64, twenty_four: bool) -> String {
    let tm = clock::local(unix as libc::time_t);
    clock::time_text(&tm, twenty_four)
}

fn format_day_heading(unix: i64) -> String {
    strftime_local(unix, "%a %b %e")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_short_datetime(unix: i64, twenty_four: bool) -> String {
    let date = strftime_local(unix, "%b %e")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!("{date}, {}", format_clock_hour(unix, twenty_four))
}

fn axis_label(range: Range, unix: i64, twenty_four: bool) -> String {
    match range {
        Range::Day => {
            if twenty_four {
                strftime_local(unix, "%H:%M")
            } else {
                let tm = clock::local(unix as libc::time_t);
                let hour = match tm.tm_hour % 12 {
                    0 => 12,
                    h => h,
                };
                let half = if tm.tm_hour < 12 { "AM" } else { "PM" };
                format!("{hour} {half}")
            }
        }
        Range::Week => strftime_local(unix, "%a"),
        Range::Month => strftime_local(unix, "%b %e")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn slot_label(range: Range, start_unix: i64, slot_secs: i64, twenty_four: bool) -> String {
    match range {
        Range::Day => format!(
            "{} {}",
            strftime_local(start_unix, "%a"),
            format_clock_hour(start_unix, twenty_four)
        ),
        Range::Week => format!(
            "{} {} - {}",
            strftime_local(start_unix, "%a"),
            format_clock_hour(start_unix, twenty_four),
            format_clock_hour(start_unix + slot_secs, twenty_four),
        ),
        Range::Month => format_day_heading(start_unix),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bucket(hour: i64, state: State, build: &str, seconds: f64, wh: f64) -> Bucket {
        let mut b = Bucket::empty(hour, state);
        b.build = build.to_owned();
        b.seconds = seconds;
        b.wh = wh;
        b.gauge_wh = wh;
        b
    }

    #[test]
    fn unavailable_when_neither_service_nor_files_exist() {
        let dir = std::env::temp_dir().join(format!(
            "settings-battery-stats-empty-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut reader = Reader::default();
        let snap = reader.read_from(&dir, &dir, false, 1_800_000_000, true);
        assert!(!snap.available);
        assert!(!snap.running);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_real_jsonl_and_open_and_aggregates() {
        let dir = std::env::temp_dir().join(format!(
            "settings-battery-stats-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let h0 = 1_798_621_200i64; // aligned to 3600
        let h1 = h0 + 3600;
        let line1 = format!(
            r#"{{"hour":{h0},"state":"screen-on","build":"7.4.0-b1","seconds":1800.0,"wh":1.2,"gauge_wh":1.15,"brightness":900.0,"level":[80.0,74.0],"usage":{{"cpu":{{"cpu0-5":{{"cpus":6,"busy":360.0,"at":{{"1000":1800.0}},"model_j":180.0}}}},"on":{{"display":{{"active":1700.0,"total":1800.0}}}},"ddr":{{"547":900.0,"4780":900.0}},"sleep":{{"adsp":900.0,"apss":100.0}},"net":{{"wlp1s0":{{"rx":2097152,"tx":1048576}}}}}}}}"#
        );
        let line2 = format!(
            r#"{{"hour":{h0},"state":"asleep","build":"7.4.0-b1","seconds":1800.0,"wh":0.1,"gauge_wh":0.1,"brightness":0.0,"level":[74.0,73.0],"usage":{{"sleep":{{"aosd":1620.0,"cxsd":1620.0,"ddr":1620.0}},"wakeups":{{"rtc":{{"events":2,"wakeups":2,"active":0.5}}}}}}}}"#
        );
        // Include a torn line to ensure resilience.
        fs::write(dir.join(HOURS_FILE), format!("{line1}\n{{\"hour\":\n{line2}\n")).unwrap();

        let open = format!(
            r#"[{{"hour":{h1},"state":"charging","build":"7.4.0-b2","seconds":1200.0,"wh":-4.5,"gauge_wh":-4.5,"brightness":0.0,"level":[73.0,90.0],"usage":{{}}}}]"#
        );
        fs::write(dir.join(OPEN_FILE), open).unwrap();

        let mut reader = Reader::default();
        let snap = reader.read_from(&dir, &dir, true, h1 + 600, true);
        assert!(snap.available);
        assert!(snap.running);

        let day = snap.range(Range::Day);
        assert!(day.has_data);
        assert!((day.used_wh - 1.3).abs() < 1e-6);
        assert!((day.charged_wh - 4.5).abs() < 1e-6);
        assert_eq!(day.level, Some((80.0, 90.0)));
        assert_eq!(day.build_count, 2);
        assert_eq!(day.latest_build.as_deref(), Some("7.4.0-b2"));
        assert_eq!(day.chart.slots.len(), 24);
        assert!(day.chart.has_level);
        assert_eq!(day.hours.len(), 2);
        assert_eq!(day.hours[0].hour, h1);
        assert_eq!(day.hours[1].hour, h0);

        let on = day.states.iter().find(|s| s.state == State::ScreenOn).unwrap();
        assert!((on.brightness.unwrap() - 0.5).abs() < 1e-6);
        assert!((on.share - (1.2 / 1.3) as f32).abs() < 1e-4);

        let asleep = day.states.iter().find(|s| s.state == State::Asleep).unwrap();
        assert!((asleep.deep_sleep.unwrap() - 0.9).abs() < 1e-6);

        let hw_on = day.hardware_for(State::ScreenOn).unwrap();
        assert_eq!(hw_on.cpu.len(), 1);
        assert!((hw_on.cpu_model_w.unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(hw_on.powered[0].name, "Display");
        // apss filtered out, only ADSP remains
        assert_eq!(hw_on.sleep.len(), 1);
        assert_eq!(hw_on.sleep[0].name, "ADSP");
        assert_eq!(hw_on.network.len(), 1);

        let hw_asleep = day.hardware_for(State::Asleep).unwrap();
        assert!(hw_asleep.sleep_is_system);
        assert_eq!(hw_asleep.sleep.len(), 3);
        assert_eq!(hw_asleep.total_wakeups, Some(2));
        assert_eq!(hw_asleep.wakeups, vec![("rtc".to_owned(), 2)]);

        // Newest build first
        assert_eq!(snap.builds.len(), 2);
        assert_eq!(snap.builds[0].build, "7.4.0-b2");
        assert!(snap.builds[0].latest);
        assert_eq!(snap.builds[1].build, "7.4.0-b1");

        // Second read uses hours.jsonl cache and produces identical snapshot.
        let snap2 = reader.read_from(&dir, &dir, true, h1 + 600, true);
        assert_eq!(snap, snap2);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn durations_and_bytes_format_cleanly() {
        assert_eq!(duration(35.0), "35s");
        assert_eq!(duration(600.0), "10m");
        assert_eq!(duration(3600.0), "1h");
        assert_eq!(duration(3.0 * 3600.0 + 9.0 * 60.0), "3h 09m");
        assert_eq!(bytes(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn range_buckets_filter_by_window() {
        let now = 1_800_000_000i64;
        let current = hour_of(now);
        let b_recent = sample_bucket(current - 3600, State::ScreenOn, "b1", 600.0, 0.5);
        let b_old = sample_bucket(current - 10 * 86400, State::ScreenOn, "b0", 600.0, 0.8);
        let snap = build_snapshot(&[b_old, b_recent], true, now, true);
        assert!((snap.range(Range::Day).used_wh - 0.5).abs() < 1e-6);
        assert!((snap.range(Range::Week).used_wh - 0.5).abs() < 1e-6);
        assert!((snap.range(Range::Month).used_wh - 1.3).abs() < 1e-6);
        assert_eq!(snap.builds.len(), 2);
    }
}
