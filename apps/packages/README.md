# Packages

Denial's package manager, written with GPUI: it finds, installs, updates and
removes the packages of pacman's repositories. Everything it reads and
changes goes through the `denial-packages` service
([`packages-service`](../packages-service)); Packages itself runs as the
user and never touches pacman.

It is drawn to Denial's mobile materials, Islands
(denial/docs/MOBILE_APP_MATERIALS.md).

Three tabs, a store's:

- **Discover**: the search field in the top glass group; the pick of the
  week on the app's own color; the updates waiting, in one line with
  Update all; Featured, apps by other makers that Denial chose; Essentials;
  and shelves of apps by what they are for (Create, Watch and
  listen, Play, Talk, Work, Code, Tools), each with See all.
- **Updates**: how many, the download and the change on disk, Update all;
  the phone, behind one row; Denial's own packages, the apps, and the
  system packages behind one row.
- **Installed**: the installed apps, then every other package installed on
  its own.

Over the tabs:

- **Search**: apps first, as the AppStream catalog names them (their name,
  keywords and summary), then every package whose name or description
  holds the words.
- **A package**: its icon, name and summary over Install, Update or
  Remove; its download or size on disk, license and repository; what the
  catalog says about it; its version, what it needs, website and packager.
- **The change**: a sheet at the bottom shows every package the change
  adds, updates or removes, the download and the size on disk, before
  anything runs. Apply asks for the password through Polkit, then shows
  the stage, the package and how far it is. The change runs in the service:
  closing Packages does not stop it. When the repositories moved since the
  plan, the service changes nothing and Packages shows the new plan.

- **The phone**: on a phone with Phonewave's `phonewave-boot`, its model,
  the Linux it runs and the day it was built, its slot, and per partition
  (the kernel, and the startup: the init_boot every phone shares) the
  release it holds, the update, the image kept to go back to and the older
  releases of Denial's signed list. Nothing is written as a side effect:
  a sheet says what the update risks and the way back, asks for the
  password (Polkit's `org.denialwm.packages.flash`), shows the stages, and
  offers to restart. An update stays once Denial has run a minute on it;
  one that does not start Denial three times is put back by the phone,
  and the page says so. A phone whose running system cannot write its boot
  images (`running = false` in its Phonewave `device.toml`) gets the
  fastboot command instead. `src/packages/device.rs` and `flash.rs`;
  phonewave-boot's README says how the list and the trial work.

The pick of the week and the shelves' first apps are chosen in
`src/store.rs`; a pick the repositories lack passes to the next. Featured is
the list in `/usr/share/denial-packages/featured`, from Phonewave's
`denial-featured` package, which also brings those apps' catalog entries and
icons; an app shows once a repository has it.

An install is always the whole upgrade with the package (`pacman -Syu
NAME`), and an update is always every update: Arch does not support partial
upgrades, so the sheet lists everything that moves.

## Icons and names

Apps come from the distribution's AppStream catalog, the
`archlinux-appstream-data` package (`/usr/share/swcatalog`). It is optional:
without it every package still shows, by its package name, on a tile with
its initial. What Packages keeps of the catalog is cached in
`~/.cache/denial-packages/catalog.json` and read again when a catalog file
changes. Chinese names and descriptions are taken when the catalog has
them, and an app's branding color colors its pick of the week.

## Performance

Discover, a fixed set of islands, scrolls in a view that culls what is
far off screen and replays the last frame moved while only the scroll
moves; every other screen is a virtual list
(`denial_look_gpui::island_list`). What a screen shows is worked out when
the data changes, never while drawing, and the sheet is its own entity, so
a change's progress redraws only the sheet. On the Edge 70 (2026-12-15),
slow drags on Discover drew every frame at 120 Hz (none of about 1,000
missed); the installed list and a shelf's grid scroll at 3.9 to 4.2 ms of
CPU a frame, missing about one frame in ten during a slow drag.

## Running it

`packages` opens one window; a second start raises it
(`org.denialwm.Packages` on the session bus). Back and Escape close the
sheet, then the page, then the search, then go back to Discover, then
close the window.

`packages NAME` opens on that package's page, or turns the running window
to it (`OpenPackage` on the same name). Settings' screen for one app sends
an app that pacman installed there to be removed.

`DENIAL_PACKAGES_BUS=session` talks to `denial-packages --session` instead of
the system service, for developing: it searches and plans as the user and
never changes anything.

The icon is Yaru's `packages-app`; see "Icons" in the repository's README.
