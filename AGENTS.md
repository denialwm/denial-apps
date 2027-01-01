# denial-apps: rules for agents

Read `README.md` first: layout, workspaces, icons, licenses. Mobile screens
follow Islands, `denial/docs/MOBILE_APP_MATERIALS.md`, with the pieces in
`libraries/denial-look` and `libraries/denial-look-gpui`.

## Performance

Every app, every screen. A phone at 120 Hz has 8.3 ms per frame, and the
CPU runs out first, not the GPU. Measured on the Edge 70 (2026-12-15):
Packages scrolling about 110 rows in a plain scrolling `div` spent 6.4 ms
of CPU per frame, 5.5 ms of it in GPUI laying out and painting rows nobody
could see. Its GPU took 0.7 ms per frame, and the glass blur 0.18 ms of
that.

1. **Lists are virtual.** Anything that can grow past one screen goes
   through GPUI's `list` (rows of any height) or `uniform_list` (one height),
   by way of `denial_look_gpui::island_list`. `overflow_y_scroll` over a
   `Vec` of rows is never allowed. A scrolling `div` is only for a screen
   whose content is bounded, such as a form or a page with a fixed set of
   islands, and it takes `.cull_offscreen()` and `.replay_scroll(...)`, as
   Settings does: while only the scroll moves, our GPUI shows the last
   frame moved instead of laying out and painting again. `list` has no
   replay and lays out what is near the screen on every frame, so a
   bounded screen with many elements scrolls better as a replaying `div`:
   Packages' Discover, seven shelves of twelve tiles, missed a quarter of
   its frames during a slow drag as a `list` and none as a replaying
   `div`.
   A row that scrolls sideways inside a vertical scroll, such as a shelf,
   takes `.restrict_scroll_to_axis()`, and so does the scroll around it.
   GPUI gives a swipe to every scroller under the finger: without it on the
   row, a vertical swipe over the row scrolls the row sideways and the
   screen stalls; without it on the screen, a sideways swipe on the row
   moves the screen up and down too. The row takes `.replay_scroll(...)`
   as well: inside a replaying screen it then moves sideways in the last
   frame on its own. Without it, each sideways step drew the whole of
   Discover again, and a slow drag missed half its frames; with it, none.
2. **Render builds, it never computes.** `render()` and the functions it
   calls never sort, filter, parse, read files, call D-Bus or format a whole
   list. Work out what a screen shows when its data changes, keep it in the
   view, and let render only read it.
3. **Notify only on a change.** Compare before assigning, and call
   `cx.notify()` only when something shown changed. Request animation frames
   only while something moves (`denial_look_gpui::motion::drive`).
4. **State that changes often gets its own entity.** Progress, a clock or a
   decoded image in the main view rebuilds the whole window on each change.
   As its own entity it rebuilds only itself. A part that rarely changes, such
   as a tab bar, can be its own entity drawn with `.cached(...)`. GPUI draws
   the window's root view on every frame, so the screens under anything that
   animates over them (a sheet, a dialog, a top bar that fades) are a view of
   their own drawn `.cached(...)`, notified when the app's data changes.
   Packages drew Discover again under each frame of its sheet: 7 ms of CPU a
   frame on the Edge 70 and 60 fps; as a cached view, 120.
5. **Slow work runs off the main thread.** Decoding images, reading
   catalogs and files, and D-Bus calls run in `cx.background_spawn` or as
   async tasks, and their results come back with a notify. A frame never
   waits for them.
6. **Images are decoded once.** Decode an image at about twice the size it
   is drawn, never full size for a thumbnail. Keep decoded results in memory,
   or on disk under `~/.cache/<app>` when decoding is slow. GPUI does not
   read every format; Packages turns AppStream's JPEG XL icons into PNGs.
7. **Text stays stable.** Shaped text is cached by its string. Don't
   reformat text every frame, such as a counting time, unless it is on
   screen and changed.
8. **Blur and shadows are not the problem.** Use them as Islands says. Look
   for the cost in what is laid out before you remove a material.
9. **Measure before and after.** `phonewave/tools/phone-scroll-bench HOST
   PROCESS` swipes the screen and reports CPU and GPU time per frame. A
   change that is meant to make an app faster comes with its numbers.

## Dialogs and sheets

Anything that comes up over a screen, a dialog, a sheet or a picker, is a
`denial_look_gpui::modal_island` on a `modal_layer`, never a plain `island`
over the screen. A plain island is smoke glass: the screen reads through
it, and GPUI gives a drag to every scroller under the finger, so scrolling
its list also scrolls the screen under it. `modal_island` is over the blur
and takes every touch over it; `modal_layer` dims the window and takes the
touches around it.

## Checking an app off screen

`tools/app-check [--phone] APP [STEP...]` builds an app, opens it in a sealed
session, taps, scrolls and types as told, and prints the path of one picture
with every shot. `tools/app-check --help` lists the steps. It takes 7 seconds
after the build and nothing appears on the desktop. There is no Denial, phone
or system service in there: pages that need one say so, unless `--path`
brings a stand-in program or `--denial` a stand-in Denial. A mouse drag is not a finger's: use `scroll`.

## Building and trying on a phone

Each app's README says how it is built for the phones. Phonewave's
`image/recipes/denial-apps` packages the apps; Settings and the Polkit agent
are built by Denial instead.
