# Clock

Desktop and mobile clock application for Denial, written in Rust with GPUI.

It follows Denial's Islands materials (`denial/docs/MOBILE_APP_MATERIALS.md`)
and adapts automatically between a phone layout (floating top glass group and
anchored bottom tab bar with sliding accent pill) and a wide desktop layout
(sidebar navigation beside a centered content pane, with keyboard shortcuts).

## Features

- **Alarms**: one-shot and repeating weekday alarms, customizable label,
  tone, snooze duration, vibration (`hapticd`), and gradual volume fade-in.
  Shows the next upcoming alarm countdown and whether hardware `s2idle` wake is
  armed.
- **Alarm tones**: the built-in Dawn, Chime, Bells, Pulse and Classic, the
  files in `/usr/share/sounds/denial/alarms` (Phonewave's denial-sounds), the
  person's own in `$XDG_DATA_HOME/sounds/denial/alarms`, or none. A tap in the
  picker chooses a tone and plays six seconds of it; "Add a sound file" opens
  the system's file picker and copies a WAV, FLAC, Ogg, Opus or MP3 file to
  the person's own. A new alarm starts with Denial's `sound.alarmTone`.
- **World Clock**: live analog clock face (`canvas`) and digital time with local
  timezone, plus a searchable world city list computed offline from
  `/usr/share/zoneinfo` TZif data (accurate DST transitions without mutating
  process `TZ`).
- **Timers**: multiple simultaneous countdown timers with circular progress
  rings, quick presets, pause/resume, +1 min, and reset. Timers run in
  `denial-clockd` so they survive closing the window and wake the device from
  `s2idle`.
- **Stopwatch**: centisecond precision with a 60-second sweep dial and a virtual
  lap list marking the fastest and slowest splits.
- **Ringing screen**: full-screen Snooze and Dismiss view with breathing rings;
  on Denial mobile, shows above the lock screen while an alarm rings so you can
  snooze or dismiss without unlocking.

## How s2idle alarms work

Clock splits UI from scheduling so alarms still ring when the window is closed
or the device is suspended in `s2idle`:

1. `denial-clockd` (in [`apps/clock-service`](../clock-service)) runs in the
   user's graphical session (`org.denialwm.Clock1`), persists state in
   `$XDG_STATE_HOME/denial/clock/state.json`, monitors `CLOCK_REALTIME` jumps
   and `timedated` timezone changes, plays alarm tones (`pw-play` / `paplay` /
   `aplay`), drives `hapticd`, wakes the display via
   `org.freedesktop.ScreenSaver`, and posts urgent notifications.
2. `denial-clock-wake` runs as a minimal system D-Bus service
   (`org.denialwm.ClockWake1`) with `CAP_WAKE_ALARM`. It arms a Linux
   `CLOCK_REALTIME_ALARM` timerfd 2 seconds before the soonest alarm or running
   timer. When the system enters `s2idle`, the kernel's `alarmtimer` subsystem
   programs the hardware PMIC RTC alarm automatically (working cleanly with
   Qualcomm `rtc-offset` as well as MediaTek RTCs). Upon wake,
   `denial-clock-wake` immediately holds a `systemd-logind` `sleep` block
   inhibitor during handoff and while ringing so the device cannot re-suspend
   before the alarm is answered.

On desktop systems where `denial-clock-wake` is not installed, Clock still runs
fully with `denial-clockd` (auto-spawned beside the binary if not already on
the session bus) and reports "While awake" on the Alarms banner.

## Keyboard shortcuts (desktop)

- `1` / `2` / `3` / `4`: switch between Alarms, World Clock, Timers, Stopwatch
- `Ctrl+N`: new alarm (Alarms) or add city (World Clock)
- `Space`: start/pause Stopwatch, or Snooze while ringing
- `Enter`: Save in Alarm Editor, or Dismiss while ringing
- `Escape` / `Back`: close modal, return to Alarms (mobile), or close window

## Build

On the host:

```sh
cargo build --release -p clock -p clock-service
./target/release/clock
```

For phones, Phonewave's `denial-apps` recipe packages `denial-app-clock`:

```sh
phonewave/tools/phone-install HOST denial-apps
```
