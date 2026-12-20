# denial-apps

Native apps for Denial devices, and the libraries they share. Written in Rust
with GPUI.

Device services and per-device configuration are in
[Phonewave](https://github.com/denialwm/phonewave).

## Layout

| Path | Contents |
|---|---|
| `apps/<name>/` | One app per directory, with its own README and device build scripts. |
| `libraries/<name>/` | Our crates shared by the apps. |

Everything but Settings and the Polkit agent is one Cargo workspace. The root `Cargo.toml` carries
the release profile. Settings is a workspace of its own, with its own `Cargo.lock` and
the same profile in `apps/settings/Cargo.toml`, and the Polkit
agent is its second member: Denial builds both for every distribution from
this repository and gpui alone, and Camera and Clock need Phonewave beside them. Keep the two in step when the
profile changes.

## Apps

| Name | Purpose |
|---|---|
| [`vector5`](apps/vector5) | Vector5, a web browser for phones and computers, in beta: our own window over Mozilla's Firefox |
| [`phone`](apps/phone) | Phone: calls, messages and contacts, on Phonewave's dmail, and the notifier for new SMS |
| [`calculator`](apps/calculator) | Calculator with exact real and complex arithmetic, a scientific keypad and history; by coffeecode and Travis Geisinger |
| [`camera`](apps/camera) | Camera app: our own raw pipeline, burst photos, front and back cameras |
| [`clock`](apps/clock) | Desktop and mobile clock app: alarms (with `s2idle` hardware RTC wake), world clock, timers and stopwatch |
| [`clock-service`](apps/clock-service) | `denial-clockd` (session alarm/timer daemon) and `denial-clock-wake` (`CAP_WAKE_ALARM` system wake helper for `s2idle`) |
| [`files`](apps/files) | Denial's file manager for desktop and mobile: Places, Bookmarks, Storage, List and Grid views, thumbnails, previews, search, FreeDesktop Trash |
| [`gallery`](apps/gallery) | Photo and video gallery for desktop and phones: timeline, albums, favorites, basic editor and Denial wallpaper |
| [`settings`](apps/settings) | Denial's Settings and Welcome, on the desktop and the phones; Denial builds and packages it |
| [`polkit`](apps/polkit) | Denial's Polkit agent, its password and PIN dialog, and denial-portal's Access dialog; Denial builds and packages it |
| [`packages`](apps/packages) | Denial's package manager: search, install, update and remove the repositories' packages, apps named and drawn from AppStream |
| [`packages-service`](apps/packages-service) | `denial-packages`: pacman's repositories for Packages over D-Bus (search, plans, Polkit-gated changes) and the notifier for Denial's updates |
| [`sensors`](apps/sensors) | What the phone's sensors read, from Phonewave's steinerd: orientation, compass, level, gyroscope, ambient light, proximity |

## Libraries

| Name | Purpose |
|---|---|
| [`denial-clock`](libraries/denial-clock) | Alarm/timer data model, offline `/usr/share/zoneinfo` timezone reader, recurrence math, alarm tones (built in and from files) and D-Bus proxies |
| [`denial-contacts`](libraries/denial-contacts) | The contacts folder of vCard files, number matching as dmail does, inotify following |
| [`denial-look`](libraries/denial-look) | Denial's application look: dark and light palettes, floors, radii, motion timings, curves and springs, mobile layout tokens, live settings |
| [`denial-packages`](libraries/denial-packages) | What `denial-packages` says over D-Bus and its client proxy, for Packages and the notifier |
| [`denial-places`](libraries/denial-places) | Where files are, for Files and the file chooser: the user's folders, the mounted drives and the room on them, and paths as people read and type them |
| [`denial-wallpaper`](libraries/denial-wallpaper) | The wallpapers of the home and lock screens, pictures and videos, as Settings and Gallery set them: what a pick changes, as pure functions, and carrying it out |
| [`denial-look-gpui`](libraries/denial-look-gpui) | The mobile materials as GPUI elements: island, glass group, chip, the text field, shared icons, `motion`, `island_list`, the virtual list every screen scrolls with, and `scroll_bar`, for a list a mouse works |

### Motion

Animations are values a view keeps and draws from with the frame's
`Instant`, never per-frame state elsewhere. `denial-look` has the
timings (`motion::*`), the curves (`decelerate`, `ease_in`,
`ease_out_back`, `cubic_bezier`), the effects as functions (`motion::shake`,
`motion::pulse`) and `Spring`, the shell's damped springs
(`springs::GENTLE`, `SNAPPY`, `SETTLE`, `BOUNCY`, or
`SpringParams::ratio(k, ζ)` from Denial's `docs/LIQUID_MOTION.md`), made
with `Look::spring` so Denial's duration scale applies. A `Tween` or a
`Spring` finishes at once with reduced motion.

`denial_look_gpui::motion` adds what GPUI views share:

| Piece | For |
|---|---|
| `drive(window, running)` | End of `render`: the next frame only while something moves |
| `Presence` | Items of a row that pop in and shrink away at its end: password dots, chips |
| `Shake` | A refusal's sideways shake |
| `Pulse` | A wave along a row while something is awaited |
| `Blink`, `keep_blinking` | A text cursor's blink, two frames a second |

GPUI moves, fades and resizes elements; it scales only images and what a
canvas paints. Grow and shrink by painting; slide and fade elements. The
Polkit dialog's reply field (`apps/polkit/src/dialog/prompt.rs`) uses every
piece.

## Build

From an app's directory, `cargo run --release` on the host. Phones get the
apps as packages from Phonewave's `denial-apps` recipe:
`phonewave/tools/phone-install HOST denial-apps` from the workspace root tries
them on one. Settings and the Polkit agent come with the `denial` package instead; see
their READMEs. Output goes to `target/` here.

## Icons

Each app's launcher icon, `apps/<name>/org.denialwm.<Name>.png`, comes from
the [Yaru](https://github.com/ubuntu/yaru) icon theme (commit `7f18973e`),
whose icons are under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). They retain
that license. Phone (`org.denialwm.Calls.png`), Camera, Files, Phone's messages
(`packaging/org.denialwm.Messages.png`, on their notifications), Packages, Settings
and Sensors are Yaru's `calls-app`, `camera-app`, `filemanager-app`, `messaging-app`,
`packages-app`, `settings-app` and `system-monitor-app` from `icons/src/fullcolor/default/apps/` (and `accented/apps/` for `filemanager-app`). Each is the 256-unit drawing of its
source sheet, with the viewBox cropped to the drawing so it fills its square
as Android's icons do, rendered at 512 px with `rsvg-convert`. The two of
Phone are recolored: every hex color with HSL saturation of at least 0.25
(except Yaru's `#ff0000` guides) has its hue turned by +75° with lightness times
0.58 for messages (to green), and by +115° with lightness times 0.84 for
calls (to blue).

Vector5's is its own logo, `apps/vector5/icon.svg`, rendered the same way.

Calculator's icon is not from Yaru: coffeecode drew it in Yaru's style, and it
carries the app's license (see its README).

On the phone, an app's `.desktop` file goes in `~/.local/share/applications`
and its icon in `~/.local/share/icons/hicolor/512x512/apps`; the `Icon=` key
names it.

## License

The original denial-apps source code is licensed under
[GPL-3.0-or-later](LICENSE.md), like Denial. Bundled third-party components
retain their licenses and attribution notices. The Yaru icons are
[CC BY-SA 4.0](LICENSES/CC-BY-SA-4.0.txt), as described above. The shared
text input includes code adapted from Zed's GPUI example under
[Apache 2.0](LICENSES/Apache-2.0.txt), with attribution in
[libraries/denial-look-gpui/src/input.rs](libraries/denial-look-gpui/src/input.rs).

## Trademarks

Denial™ and the Denial logo are trademarks of Doctor Logix. The GPL covers
the source code, not the name, the logo or the wordmark that Settings shows.
The [Denial trademark policy](https://github.com/denialwm/denial/blob/main/TRADEMARKS.md)
explains how to use them; a modified build should carry its own branding.
