# clock-service

Background services for Denial's Clock app (`apps/clock`):

- `denial-clockd`: user session D-Bus service (`org.denialwm.Clock1`) owning
  alarm/timer persistence, scheduling, synthesized audio playback, `hapticd`
  vibration, display wake, and `org.freedesktop.Notifications` alerts.
- `denial-clock-wake`: minimal hardened system D-Bus service
  (`org.denialwm.ClockWake1`) holding `CAP_WAKE_ALARM` to arm
  `CLOCK_REALTIME_ALARM` timers that wake mobile devices from `s2idle`, and
  holding a `systemd-logind` `sleep` block inhibitor across RTC wake handoff
  and active ringing.

Packaging files for systemd and D-Bus live under `packaging/` and are installed
by Phonewave's `denial-app-clock` split package in
`phonewave/image/recipes/denial-apps/PKGBUILD`.
