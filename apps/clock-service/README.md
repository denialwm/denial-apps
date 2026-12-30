# clock-service

Background services for Denial's Clock app (`apps/clock`):

- `denial-clockd`: user session D-Bus service (`org.denialwm.Clock1`) owning
  alarm/timer persistence, scheduling, alarm tones, `hapticd` vibration,
  display wake, and `org.freedesktop.Notifications` alerts.
- `denial-clock-wake`: minimal hardened system D-Bus service
  (`org.denialwm.ClockWake1`) holding `CAP_WAKE_ALARM` to arm
  `CLOCK_REALTIME_ALARM` timers that wake mobile devices from `s2idle`, and
  holding a `systemd-logind` `sleep` block inhibitor across RTC wake handoff
  and active ringing.

Its `NextAlarm` property (`x`) is when the next alarm rings, snoozed ones
included, in Unix seconds, and 0 without one. `PropertiesChanged` tells when it
moves. Denial's home screen clocks show it.

An alarm's `tone` is a string: the id of a built-in tone (`dawn`, `bells`,
`chime`, `classic`, `horizon`, `pulse`), `none`, or a sound file's absolute
path; anything else is `dawn`. The built-in tones are code, from Phonewave's
`services/audio/sounds`. A file that is gone, damaged or not ready within a second rings
as `dawn` too. Files are decoded by Phonewave's
`services/audio/tone-decoder`, which keeps their first minute and loops it.
`denial-clockd` feeds the sound to Phonewave's `denial-sounds`, which plays it
at `sound.alarmVolume` whatever the media volume is, else to `pw-play`,
`paplay` or `aplay`, which play it under the media volume (`src/playback.rs`).
A player that fails or ends while the alarm rings is replaced by the next,
after 0.25 seconds at first and at most 5, until the alarm is answered.

Packaging files for systemd and D-Bus live under `packaging/` and are installed
by Phonewave's `denial-app-clock` split package in
`phonewave/image/recipes/denial-apps/PKGBUILD`.
