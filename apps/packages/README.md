# Packages

Denial's package manager, written with GPUI: it finds, installs, updates and
removes the packages of pacman's repositories. Everything it reads and
changes goes through the `denial-packages` service
([`packages-service`](../packages-service)); Packages itself runs as the
user and never touches pacman.

It is drawn to Denial's mobile materials, Islands
(denial/docs/MOBILE_APP_MATERIALS.md).

- **Home**: the search field in the top glass group; the updates island,
  with how many packages would change, the download, the first five changes
  and Update all; the installed apps, and the other installed packages
  behind one tap.
- **Search**: apps first, as the AppStream catalog names them (their name,
  keywords and summary), then every package whose name or description
  holds the words.
- **A package**: its icon, name and summary, Install, Update or Remove,
  the catalog's description, and its facts: version, package, sizes,
  license, website, what it needs, packager.
- **The change**: a sheet at the bottom shows every package the change
  adds, updates or removes, the download and the size on disk, before
  anything runs. Apply asks for the password through Polkit, then shows
  the stage, the package and how far it is. The change runs in the service:
  closing Packages does not stop it. When the repositories moved since the
  plan, the service changes nothing and Packages shows the new plan.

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
them.

## Running it

`packages` opens one window; a second start raises it
(`org.denialwm.Packages` on the session bus). Back and Escape close the
sheet, then the package, then the search, then the window.

`DENIAL_PACKAGES_BUS=session` talks to `denial-packages --session` instead of
the system service, for developing: it searches and plans as the user and
never changes anything.

The icon is Yaru's `packages-app`; see "Icons" in the repository's README.
