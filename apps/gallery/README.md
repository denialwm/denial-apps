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
- **Denial wallpaper**: set a photo as the wallpaper of the home screen, the
  lock screen or both from the viewer, and a video too where Phonewave's
  `video-wallpaper` is installed and can play it. Settings sets them the same
  way: both go through [`denial-wallpaper`](../../libraries/denial-wallpaper).
- **Videos**: play in the viewer, with sound, a scrubber and mute, and the same
  swipes and zoom as photos. A video opened from another app starts by itself;
  the bars go after three seconds, and hiding the window pauses it. See "How
  videos play".

## Keyboard shortcuts

| Key | Action |
|---|---|
| `Left` / `Right` | Previous / next item in viewer |
| `=` / `+` / `-` / `0` | Zoom in / out / reset in viewer, or adjust grid density on desktop |
| `Space` | Play or pause the video |
| `Shift+Left` / `Shift+Right` | Back / forward 5 seconds in the video |
| `m` | Mute or unmute videos |
| `f` | Toggle favorite in viewer |
| `i` | Toggle photo info panel |
| `e` | Open basic photo editor |
| `Delete` | Prompt to delete current item |
| `Ctrl+F` | Focus search field |
| `Escape` / `Back` | Close sheet, editor, viewer, search, album or window |

## How videos play

`src/video/` plays them, and GPUI draws nothing for a picture:

- `media.c` reads and decodes with FFmpeg, on the first decoder that opens:
  the phone's own (V4L2), the graphics card's (VA-API), the CPU's. When one
  makes no picture, or the compositor does not take its format, the next one
  starts over.
- `surface.rs` gives each picture to the compositor on a surface under
  Gallery's window, in the DMA-BUF the decoder wrote; only the CPU's decoder
  copies, into shared memory. The compositor is told the matrix, the range and
  whether it is HDR. The surface keeps the display on while a video plays.
- `player.rs` shows each picture at its time. The clock follows what
  `audio.c`, a PipeWire stream, says is heard right now.
- `gallery/playback.rs` is the viewer's side. It leaves the video's place in
  the window empty and paints only around it, so nothing may lie between, not
  even the grid. Our blur does not see the video either: bars over it are only
  tinted, and sheets are opaque. While the page is swiped or zoomed, the
  surface moves with the window's frames.
- `still.rs` makes thumbnails and the picture shown until a video plays.

Not there yet: subtitles, trimming, picture in picture, and X11.

## Running and building

The build needs FFmpeg, PipeWire and libdrm with their headers.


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
