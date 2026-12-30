# denial-packages

pacman's repositories for Denial's Packages app: search, details, what a
change would do, and the change itself, through libalpm (the `alpm`
crate). One program:

| Started as | What it is |
|---|---|
| `denial-packages` | The system service `org.denialwm.Packages1`, as root. D-Bus starts it; it leaves after ten idle minutes |
| `denial-packages --session` | The same service on the session bus, as the user, for developing the app. It searches and plans, and never changes anything |
| `denial-packages --notifier` | The user's notifier, started with the graphical session |

## What it never does

- **A partial upgrade.** Search, details and plans read a copy of the
  databases in the service's folder (`/var/lib/denial-packages`): its
  `local` is a link to the system's installed packages, its `sync` a copy
  the service refreshes when asked. The system's databases move only with a
  change, and every install is `pacman -Syu NAMES`.
- **Anything it did not show.** A change is prepared again on the system's
  databases after their refresh; when it would add, upgrade or remove
  anything else than the plan the user approved, it stops with nothing
  touched, and the app plans again.
- **Stop halfway.** The change runs in the service, so it ends whoever
  closes; a stop asked for meanwhile waits for its end. logind's block on
  sleep and shutdown is held until then.
- **Ask without Polkit.** Reading needs no permission. A change needs
  `org.denialwm.packages.change` (`auth_admin`, every time): Denial's
  Polkit agent asks for the password, through Polkit's own PAM stack.
  Writing a boot image needs `org.denialwm.packages.flash`, the same way.
- **Write a boot partition on its own.** Kernel and init_boot updates
  come only when the person asks for one, never with a package change: see
  "The phone's boot images".
- **Take a key from a key server.** Keys come with the keyring packages.

A conflict removes the package in the way, as `pacman -S` offers to: the
plan shows that removal before anything runs. Replacements are taken,
packages are never skipped past a dependency, and an install leaves what is
installed as it is (`--needed`). A removal is `pacman -Rs`.

pacman.conf counts as it does for pacman, `CacheServer` included: Droidloom's
packages are only on one. Two lines do not: downloads never go through
`XferCommand`, and a removal does not ask about `HoldPkg`.

When a change fails, Finished names what could not be downloaded or what is
in the way, Message carries libalpm's own errors, and the journal has both.

## D-Bus

`org.denialwm.Packages1` at `/org/denialwm/Packages1`, on the system bus.

| Method | |
|---|---|
| `Refresh()` | Downloads the repositories' databases into the copy; at most once a minute |
| `Search(s query) → a(sssss)` | Name, version, installed version, repository, description; an exact name first |
| `Lookup(as names) → a(sssss)` | These packages, as Search finds them: what Packages found by an app's name or keywords in the AppStream catalog |
| `Installed() → a(sssss)` | The packages installed on their own |
| `Owner(s path) → s` | The installed package that owns the file at `path`, empty when none does: Settings asks it of an app's desktop entry |
| `Details(s name) → ((sssss)sasasttxsb)` | Plus URL, licenses, dependencies, download, installed size, build date, packager, installed on its own |
| `Plan(s kind, as names) → (a(sssst)tx)` | What `upgrade`, `install` or `remove` would do: each change (name, repository, old, new, download; `old` empty for an addition, `new` for a removal), the download, the installed size's change |
| `Apply(s kind, as names, (a(sssst)tx) approved)` | Runs it, once Polkit allows it |
| `BootStatus() → Boot` | The phone's boot images (below); an empty device where phonewave-boot is not installed |
| `BootCheck() → Boot` | The same, after downloading Denial's signed list of boot images |
| `BootFlash(s part, s release)` | Writes a release of the list to the running slot's `boot` or `init_boot`, once Polkit allows it |
| `BootRestore(s part)` | Writes back the image the last update of `part` replaced, once Polkit allows it |

Apply answers once Polkit allowed it and the change has begun, so a caller
gives it as long as the dialog may stay open (five minutes) and stays
connected until then: Polkit asks about the caller.

| Signal | |
|---|---|
| `Progress(s stage, s package, u percent, u current, u total)` | `refresh`, `download`, `install`, `remove`, `hooks`, `done`; `current` of `total` counts packages or hooks. A boot image's stages are `download`, `verify`, `save`, `write` and `check`, with the partition as `package` |
| `Message(s text)` | A scriptlet's output, a warning, a `.pacnew` kept |
| `Finished(b ok, s text, as changed)` | The end: why it failed, or the packages it changed |

Property `Busy` (b): a change is running, of packages or of a boot image.

## The phone's boot images

On a phone, Phonewave's `phonewave-boot` (its README) writes kernel and
init_boot updates from the list Denial signs on packages.denialwm.org; the
service runs it for Packages' device section, as root. `Boot` is
`phonewave-boot status --json`:

| Field | |
|---|---|
| `device`, `model`, `slot` | The codename, its name, the running slot |
| `kernel`, `built` | The running kernel's release and the day it was built |
| `writes` | `running` (writable from the running system), `bootloader` (only from the bootloader's fastboot), or empty before the phone is in a list |
| `bootloader` | The bootloader's fastboot writes boot images: the way back from a kernel that never starts |
| `checked` | When the list the phone holds was signed |
| `trial`, `trial_release` | The update that has not proved itself yet |
| `restored`, `restored_release`, `restore_failed` | The update that did not start three times, which the phone put back by itself |
| `parts` | For `boot` and, where the phone has one, `init_boot`: the installed release, the one kept to go back to, the newer one, and every release of the list (id, day, version, note, download) |

## The notifier

Five minutes after login and then once a day it has the service refresh
and plan the upgrade. A package of `[denial]`, `[denial-phone]` or
`[droidloom]` with a version it has not announced yet makes one
notification; the versions announced are in
`~/.local/state/denial-packages/announced`. After a change, and at that
daily look, a running `deniald` whose program was replaced on disk makes
"Restart Denial to finish the update", once for that Denial. On a phone
with phonewave-boot it also checks the list of boot images, and says once
of each kernel or init_boot release that it is there, and once when the
phone put an update back by itself; those are in the same file. Tapping a
notification opens Packages when it is installed. A change that fails while
Packages is closed makes a notification with the reason.

## Types

The method and signal types, the constants (`NAME`, `PATH`, `OURS`,
`CHANGED`) and the client proxy `Packages1Proxy` are in
[`libraries/denial-packages`](../../libraries/denial-packages), shared by
the service, the notifier and Packages.

## Files

`packaging/`: `denial-packages.service` (system), the D-Bus activation and
policy files, the Polkit action, and `denial-packages-notifier.service`
(user, graphical session). The binary is `/usr/lib/denial-apps/denial-packages`.

## Building

The `alpm` crate goes without its `checkver` feature, which runs libalpm at
build time. It also links libalpm into its build script, so a cross build
keeps the host's pkg-config on the host:
`HOST_PKG_CONFIG_SYSROOT_DIR=/` and
`HOST_PKG_CONFIG_LIBDIR=/usr/lib/pkgconfig:/usr/share/pkgconfig` beside
Phonewave's `image/cross.sh`.

`--session` keeps its copy in `~/.cache/denial-packages`. Its Refresh
checks the databases' signatures as the user, which fails where the
keyring answers only root (gpg's keyboxd): search and plans still work on
the databases it copied from the system.
