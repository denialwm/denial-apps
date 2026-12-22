# Browser

A web browser for phones: our own window over Firefox's engine.

- **Home**: a search bar and the suggestions. It is ours, drawn with GPUI to
  Islands (denial/docs/MOBILE_APP_MATERIALS.md), and shows at once while
  Firefox starts behind it.
- **Page**: the address in the same bar, and Firefox's page from there down
  to the window's edge. A tap on the address goes back to the search field
  with the address in it, selected, so typing replaces it.
- **Tabs**: a card each with a picture of its page, from the button with
  their number. The page shrinks into its card and grows out of it. A new
  tab is empty and shows the home; what a page opens in a new tab or window
  gets a tab. All but the empty ones are kept in
  `~/.local/share/denial-browser/tabs.json` while the browser is closed,
  their pictures in `previews/` beside it, and one of the last time loads
  when it is first shown.
- **Menu**: back, forward, reload or stop, new tab and settings, from the
  three dots.
- **Settings**: the search engine, strict tracking protection, only secure
  pages, and clearing the browsing data. Firefox keeps them; the screen asks
  it and shows what it answers.
- **Search history**: off until it is turned on in the settings. While it is
  on, `searches.json` keeps what was looked up, never the addresses, and the
  newest that go with what is typed show under the suggestions while the
  search has the keyboard. Turning it off deletes the file.
- **Selecting**: a finger that rests on a word selects it, in a page or in
  the address. Denial sees the primary selection and shows its own pill over
  it: copy, and in a field also cut, paste and select all.
- Back goes to the page before, then to the tab that opened this one, then
  to the tab's home, then closes the window. Forward goes back from the home
  to the page.

## How it works

Firefox is stock but for one directory of its own, `browser/denial/`, and a
line in each of two lists that names it: `firefox --denial SOCKET` opens a
window that is only web pages, one shown at a time, and takes "load this" and says "I am at this
address" over the socket (`src/engine.rs` here,
`browser/denial/content/window.js` there). Without the flag it is an ordinary
Firefox. `browser/denial/denial.js` holds its settings: Firefox for Android's
user agent at this Firefox's version, pages laid out for a phone, and Firefox
for Android's touch scrolling.

`src/page.rs` is the display Firefox connects to. It passes what Firefox asks
for on to Denial over GPUI's own connection, object for object, so buffers,
touches, keys and text input go straight through and nothing is copied. Only
Firefox's window is answered there: it becomes a subsurface of ours, under
the bar. That surface lies over ours, so the page is hidden while the home,
the tabs or the settings show, and the menu is a popup window (`src/menu.rs`).
The zoom to and from a card (`src/hero.rs`) moves a picture of the page that
Firefox draws as the finger comes down on the tabs button (`src/preview.rs`);
the page and its picture change places under each other, a frame apart, so
nothing blinks. Where Firefox waits for an answer of Denial's,
such as which GPU to draw with, the answer goes on before Firefox's sync is
answered: without that it draws on the CPU.

The keyboard comes up for a finger on a field, never for a tab being shown
again: showing a tab takes the focus out of its page.

As the window closes the display stays until Firefox has written its profile
down and left (`Browser::close`), since Firefox crashes without one. A browser
opened in that moment waits for it.

Not there yet: menus such as a `<select>`'s, permission questions,
downloads, history and bookmarks.

## Build

Firefox is built from its release tag with `firefox.patch` applied, for
`aarch64-linux-gnu` with `./mach build && ./mach package`. The app builds as
the others do. `packaging/PKGBUILD` makes one package of the two:

```sh
cd packaging
_browser=TARGET/aarch64-unknown-linux-gnu/release/browser \
  _firefox=OBJDIR/dist/firefox CARCH=aarch64 makepkg --nodeps
```

Firefox keeps its compiled scripts in the profile
(`~/.local/share/denial-browser/profile/startupCache`) until its build ID
changes, which `./mach build faster` does not do: empty that folder when
trying a change to `browser/denial/`, and never make a package of such a
build, or an update keeps running the scripts of the version before.

The suggestions' icons in `sites/` are those Firefox carries for its own top
sites (`browser/components/topsites/content/tippytop`); they are their
owners' trademarks.
