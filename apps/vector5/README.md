# Vector5

A web browser for phones and computers: our own window over Firefox's engine.

**This is a beta.** Expect bugs, and keep nothing in it that you have nowhere
else. Until 2026-12-22 it was called Browser: the package `vector5` replaces
`denial-app-browser`, and its first start moves `~/.local/share/denial-browser`
to `~/.local/share/vector5`.

- **Home**: a search bar and the shortcuts. It is ours, drawn with GPUI to
  Islands (denial/docs/MOBILE_APP_MATERIALS.md), and shows at once while
  Firefox starts behind it.
- **Shortcuts** (`src/shortcuts.rs`): up to 16 sites. The last tile adds one. A
  right click, or a finger that rests on one, brings up a menu to edit or
  remove it, which can be undone. A pointer drags one to another place; a
  finger moves it from that menu. They are kept in `shortcuts.json`
  (`src/sites.rs`) from the first change on. A new one gets the icon its
  website has for a phone's home screen, or else its largest other one
  (`sendSiteIcon` in `firefox/content/suggest.js`), and the first letter of
  its name until then.
- **Page**: the address in the same bar, and Firefox's page from there down
  to the window's edge. A tap on the address goes back to the search field
  with the address in it, selected, so typing replaces it. On a phone the bar
  goes up out of sight as the page is scrolled on, which gets its room, and
  comes back as it is scrolled back or another page loads.
- **Tabs**: a card each with a picture of its page, from the button with
  their number. The page shrinks into its card and grows out of it. A new
  tab is empty and shows the home; what a page opens in a new tab or window
  gets a tab. All but the empty ones are kept in
  `~/.local/share/vector5/tabs.json` while the browser is closed, those of
  each window that was open to the end in a window of their own,
  their pictures in `previews/` beside it, and one of the last time loads
  when it is first shown. When one is closed or comes back the others move to
  their new places.
- **Menu**: a sheet of frosted glass from the three dots, that a finger drags
  down again: the page's name, a star, share, back, forward, reload or stop,
  find in page, new tab, private tab, the lists below, settings, desktop site
  and the tab that was closed last. In a wide window it is a menu under the
  button.
- **Websites as apps** (`src/web_app.rs`, `src/app_view.rs`): "Add to home" in
  the menu ("Add to apps" on a computer) gives the website an icon of its own
  beside the other apps, after asking what it is to be called. It opens in a
  window of its own with nothing over the page, at one size, signed in as the
  browser is. Once the page is on another website, or in a window the website
  opened, such as one to sign in, a slim bar says where it is, goes back and
  opens it in the browser. A link that asks for a new tab on another website
  opens in the browser. Holding the icon removes it.
- **Lists**: bookmarks, history, downloads, passwords and extensions, each
  with a search. uBlock Origin is there from the first start on: Firefox gets it
  from Mozilla once (`firefox/policies.json`), and it can be turned off or
  removed. Extension popups (action, page action and popup windows) open as a
  floating popup over the active page instead of a new tab (`firefox/content/ext-popup.js`).
- **Zoom**: Ctrl with +, - and 0, or with the wheel. Each website keeps its own
  (`firefox/content/zoom.js`), and the settings say how large all the others
  are. The address says a website's own, and a click on that brings the usual
  one back.
- **Picture-in-Picture**: on computers, videos can pop out into a floating
  player window from Firefox's hover toggle, the video right-click menu, the
  address bar button or Ctrl+Shift+]. Tabs with an active player show a badge in
  the tab strip and stay alive in the background.
- **A website's rights** (`firefox/content/site.js`): the sign before the
  address, or "Website" in a phone's menu, says how the page is connected and
  who vouches for it, and shows what the website may do: where you are, the
  camera, the microphone, the screen, notifications, sound by itself, windows
  of its own. Each can be changed there, and what it keeps on the device
  deleted.
- **Screen sharing**: a page that asks for the screen is named in a question,
  and then the system asks what of it to share. It is asked each time. While a
  page gets the screen, the camera or the microphone, its tab and the address
  say so, and a click there takes them back.
- **Questions**: a dropdown's options, a page's dialogs, sign-ins,
  permissions, dates, colors, files and what a held link offers come up on a
  sheet over the page.
- **Private tabs**: a tab whose history, cookies and searches go with it.
- **Links**: other apps' open here once it is the default browser, and links
  for other apps go to them.
- **Settings**: the search engine (including custom search engines with `%s`),
  strict tracking protection, only secure pages, and clearing the browsing
  data. Firefox keeps them; the screen asks it and shows what it answers.
- **Typing an address**: what goes with it shows under it, and nothing before
  something is typed. First the visited websites whose name starts with it, up
  to four, the most visited first (`firefox/content/suggest.js`). Each opens
  the website's first page: the pages further in are for the history's list.
  Then up to three bookmarks with every typed word in their title or address,
  each with a star, and up to two past searches. The arrow keys go through them and Enter opens
  the one they are on. Each but a bookmark has a button that forgets it,
  which for a website takes all of its pages out of the history and asks first.
  In a wide window they are on frosted glass.
- **Search history**: off until it is turned on in the settings. While it is
  on, `searches.json` keeps what was looked up, never the addresses. Turning
  it off deletes the file.
- **Closed tabs** (`src/closed.rs`): Ctrl+Shift+T brings the last twenty back
  one after another, also those of a window that closed, until the browser
  closes. Private ones never. Whoever does not want that turns it off in the
  settings, which forgets them.
- **Selecting**: a finger that rests on a word selects it, in a page or in
  the address. Denial sees the primary selection and shows its own pill over
  it: copy, and in a field also cut, paste and select all.
- Back goes to the page before, then to the tab that opened this one, then
  to the tab's home, then closes the window. Forward goes back from the home
  to the page.

## In a wide window

From 760 by 600 up (`src/wide.rs`) the tabs are a strip over the address, the
address is changed over its page, a dropdown or a right click is a menu at
the pointer, and other questions are a dialog in the middle. Firefox's own
keys work: Ctrl+T, Ctrl+L, Ctrl+Tab, Ctrl+1 to 9, Ctrl+Shift+T, Ctrl+F and so
on.

The strip (`src/strip.rs`) is where each tab is and where it is going: tabs
grow in and shrink out, are dragged to another place, scroll under the wheel
once they are as narrow as they get, and keep their width while the pointer
closes one after another. The tab on screen and the row of the address are
one lit shape, and it slides to the next tab. A tab has its site's icon, which
Firefox finds (`setIcon` in `firefox/content/gbrowser.js`) and `src/smooth.rs`
makes as small as it is drawn, and a line under the header moves while a page
loads.

A tab dragged out of the strip (`src/carried.rs`) becomes a drag of the
system's, whose picture of the tab and its page Firefox draws. Over the strip of
any of the browser's windows it is a tab there, and let go anywhere else it gets
a window of its own, as from **Move to new window** under the right button. Its
page goes along as it is, with what was typed and where Back leads
(`firefox/content/move.js`). The window that has the page keeps the tab while
the pointer has it, and so hears of the page. A window whose only tab goes to
another closes; let go elsewhere, the tab stays. Where there is no other window,
the only tab takes its window along. Closing it closes the window.

On a computer nothing is made for a finger (`Browser::desk`): there is no
button for the overview of the tabs, downloads have one instead, and what can
be clicked lights up under the pointer (`src/hover.rs`). A tablet is as wide
but keeps the button and the size of its controls.

The button for the downloads shows the newest ones under it, and the one for the
extensions those that are on. A click on one opens it, and **Show all** goes to
the list. A right click on a tab offers to duplicate it, with the pages to go
back to, to move it to a new window and to close it. The settings and the lists
are tabs on a computer (`Browser::open_screen`): the window's tab that has one
comes up, or an empty tab gets it, or a new one. The screen is that tab's home,
so Back from a page opened out of the history leads to the history. Such tabs
are not kept for the next time. On a phone and in a web app the screens come
over the page, with a button back.

Pages are told of a phone, by Firefox for Android's user agent and a
phone's layout, only on a device whose device tree says it is a phone or a
tablet, whatever the window's size.

## How it works

Firefox is Mozilla's own release, not compiled here and with no code of it
changed. `firefox/assemble` puts our files into it, in a second:

- `content/`: our window, `chrome://denial/content/window.xhtml`, which
  Firefox opens with its `--chrome` flag. It is only web pages, one shown at a
  time, takes "load this" and says "I am at this address" over a socket
  (`src/engine.rs` is the other end). It uses Firefox's internal scripts, so a
  new Firefox can break it: `firefox/check` starts one without a screen and
  has the window do a few things.
- `denial.js`: settings, such as Firefox for Android's touch scrolling, and
  `denial-video.js` for phones: videos in H.264, HEVC, VP9 and AV1 go to the
  phone's own decoder (V4L2), through the system's FFmpeg.
- `policies.json`: no updates, telemetry or studies of its own.

Mozilla's names and its crash reporter and updater go out.

A website that is an app is two files in `~/.local/share/vector5/web-apps/`, its
name and start and its icon, and a desktop entry in
`~/.local/share/applications/` that runs `vector5 --app=ID`; its action runs
`vector5 --remove-app=ID`. Its name, start and icon are what its web manifest
says, or else its title, the page and the icon it has for a phone's home screen
(`firefox/content/webapp.js`). Its page is told that it is an app
(`display-mode: standalone`) and that fingers do not zoom. One that is not made
for a phone still zooms: it is too small to read otherwise.

Every window is the same process over the same Firefox (`src/windows.rs`), so
they share the sign-ins. Each has a window of Firefox's with a socket of its own,
whose name is the title that `src/page.rs` knows it by. What Firefox has only one
of for all of them, `firefox/content/DenialHooks.sys.mjs` passes on to the window
the page is in. Firefox leaves with the last window. A link from another program
opens in the window that was used last.

`src/page.rs` is the display Firefox connects to. It passes what Firefox asks
for on to Denial over GPUI's own connection, object for object, so buffers,
touches, keys and text input go straight through and nothing is copied. Only
Firefox's window is answered there: it becomes a subsurface of ours, under
the bar. That surface lies over ours, so the page is hidden while the home,
the tabs or the settings show. A sheet (`src/sheet.rs`) or the menu
(`src/tray.rs`, and `src/menu.rs` in a wide window) has the page lie under our
window instead, and no blur of ours reaches another surface. A phone's sheet
has a small blurred picture of the page for its frost, painted right over what
it is of. In a wide window Firefox blurs the page itself under each menu and
dialog (`Browser::glass`, `firefox/content/glass.js`), so a video goes on moving
behind them. A right click beside an open menu closes it, and goes on to what is
there (`Browser::click_under`).

The zoom to and from a card (`src/hero.rs`) moves a picture of the page that
Firefox draws as the finger comes down on the tabs button (`src/preview.rs`);
the page and its picture change places under each other, a frame apart, so
nothing blinks. The settings and the lists push such a picture out the same way
as they come in from the side (`src/slide.rs`).

A phone's page says once a drag which way it is scrolled
(`firefox/content/DenialChild.sys.mjs`). For the bar to go, the page first gets
the bar's height more, below the window's edge, and once Firefox drew that the
page and the bar move up together in our own frames; the way back is the
reverse. So a page is laid out once each way, and never while it moves.

Where Firefox waits for an answer of Denial's,
such as which GPU to draw with, the answer goes on before Firefox's sync is
answered: without that it draws on the CPU.

The keyboard comes up for a finger on a field, never for a tab being shown
again: showing a tab takes the focus out of its page.

As the last window closes the display stays until Firefox has written its profile
down and left (`Windows::closed`), since Firefox crashes without one. A browser
opened in that moment waits for it.

Not there yet: DRM videos on phones, and sync with other devices.

## Build

The phones' package is Phonewave's `vector5` recipe
(`image/pack vector5`). For this computer:

```sh
cd packaging && makepkg -si
```

Both download the Firefox that `firefox/RELEASE` names. `firefox/update`
moves it to Mozilla's newest after assembling and checking it, and the
`update-firefox` workflow runs that every six hours: a fix of the same major
version is committed and published by itself, a new major version gets an
issue, to be tried on a phone first.

To try a change to `firefox/`, unpack a release beside the built program and
assemble it: the browser runs the `firefox/firefox` next to it.

The first shortcuts' icons in `sites/` are those Firefox carries for its own top
sites (`browser/components/topsites/content/tippytop`); they are their
owners' trademarks.
