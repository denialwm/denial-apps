# Gallery

Native photo and video gallery for Denial, written in Rust with GPUI and
Denial's Islands materials (`denial/docs/MOBILE_APP_MATERIALS.md`).

Works on both wide desktop windows and phones:

- **Desktop (800 lp and wider)**: two-pane layout on the window's frost, with a
  persistent left sidebar (search, Photos, Favorites, Videos and albums with
  cover thumbnails) beside an adaptive multi-column timeline grid with density
  and sort controls. Opening an item launches a full-screen viewer with mouse
  wheel zoom, trackpad pinch zoom, mouse drag panning, hoverable edge arrows,
  keyboard shortcuts and a side Info panel.
- **Mobile (under 800 lp)**: floating top glass group, anchored bottom tab bar
  (Photos, Albums, Favorites) with sliding accent pill, edge-to-edge 3- or
  4-column timeline grid, touch swipe navigation, double-tap zoom, free
  touch-drag panning with fling deceleration, and frosted bottom sheets.

## Features

- **Timeline, Albums, Favorites and Search**: scans XDG Pictures and Videos
  (plus any photo or folder opened from the command line or file manager),
  groups photos by capture date (EXIF DateTimeOriginal, filename timestamp or
  mtime), caches the index in `~/.cache/denial-gallery/index-v1.json`, and
  watches folders live with `inotify`.
- **Fast image pipeline**: virtualized lists (`gpui::list`), a cached browse
  layer under overlays, EXIF orientation handling, animated GIF playback,
  priority off-thread decoding (full-resolution zoomed photo first, then viewer
  neighbors, then visible grid thumbnails LIFO), disk thumbnail caching in
  `~/.cache/denial-gallery/thumbnails`, and bounded GPU texture eviction.
- **Basic photo editor**: rotate 90 degrees left or right, flip horizontally or
  vertically, interactive freeform or aspect-locked crop (mouse and touch), save
  as a copy or replace the original, plus an **External editor** button inside
  the editor to open the photo in any installed image editor (GIMP, Krita,
  Darktable, etc.) or the system default handler.
- **Denial wallpaper**: set any photo as Denial's wallpaper directly from the
  viewer (`$XDG_STATE_HOME/denial/wallpaper`), kicking off `wallpaper-depth` in
  the background when installed.
- **Lightweight videos**: video files appear in the timeline, Videos view and
  albums with a play badge; thumbnails are extracted when `ffmpegthumbnailer`
  or `ffmpeg` is available on `PATH`, and tapping Play opens the video in the
  system's default player without adding heavy library dependencies.

## Keyboard shortcuts

| Key | Action |
|---|---|
| `Left` / `Right` | Previous / next item in viewer |
| `=` / `+` / `-` / `0` | Zoom in / out / reset in viewer, or adjust grid density on desktop |
| `f` | Toggle favorite in viewer |
| `i` | Toggle photo info panel |
| `e` | Open basic photo editor |
| `Delete` | Prompt to delete current item |
| `Ctrl+F` | Focus search field |
| `Escape` / `Back` | Close sheet, editor, viewer, search, album or window |

## Running and building

```bash
cargo run --release -p gallery
gallery /path/to/photo.jpg
gallery /path/to/folder
```

Gallery holds `org.denialwm.Gallery` on the session bus; starting it again with
or without a path raises the running window and opens the path there.

For phones, Phonewave's `denial-apps` recipe builds `denial-app-gallery`:

```bash
phonewave/tools/phone-install HOST denial-apps
```
