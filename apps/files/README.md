# Files

Denial's file manager for desktop and mobile, written with GPUI in Denial's
Islands material system (`denial/docs/MOBILE_APP_MATERIALS.md`).

## Layout

Files adapts to the window width automatically, keeping navigation, selection,
search and clipboard state intact across resizes:

- **Wide windows (desktop and landscape tablets, 780 lp and wider)**:
  - Left sidebar on the frosted window backing with Places (Home, XDG user
    folders, Recent, Trash), Bookmarks, and mounted Storage volumes with live
    capacity bars.
  - Top glass toolbar with Back/Forward history, Parent folder, clickable
    breadcrumbs (or direct path entry with `Ctrl+L`), recursive search
    (`Ctrl+F`), List/Grid view toggle, Sort menu, New folder (`Ctrl+Shift+N`),
    Preview inspector toggle (`Space`), and Options menu.
  - Single-click selection (`Ctrl+Click` toggle, `Shift+Click` range),
    double-click open, right-click action menu, full keyboard navigation
    (arrows, `Enter`, `Backspace`/`Alt+Up`, `F2` rename, `Ctrl+C`/`X`/`V`,
    `Delete` trash, `Shift+Delete` permanent delete, `Ctrl+H` hidden files,
    `Ctrl+A` select all, `F5`/`Ctrl+R` refresh).
  - A scroll bar at the list's right, also in a narrow window with a mouse:
    drag it, or press beside it to go there.
  - Files dragged onto a folder or Trash move there; dragged out of the
    window, the app under the pointer takes them (`files/carried.rs`).
  - Toggleable right-hand Preview and Properties inspector showing decoded
    image previews, UTF-8 text/code previews, async recursive folder totals,
    permissions, and symlink targets.
- **Narrow windows (phones, under 780 lp)**:
  - Reaches under Denial's status bar and handles keyboard insets so input
    sheets ride cleanly above the on-screen keyboard.
  - Anchored bottom tab bar with sliding accent pill for **Browse** (Places,
    Bookmarks, Storage volumes), **Files** (active folder with scrollable
    breadcrumb chips), and **Recent**.
  - Single-tap navigation, long-press or row menu for actions, multi-select
    mode with floating action bar, and bottom modal sheets for preview,
    sorting, renaming, new folder/file, and destructive confirmations.

## File operations and performance

- Directory reads, recursive search, folder size totals, thumbnail decoding,
  text previews, FreeDesktop Trash (`~/.local/share/Trash`), copy/move (with
  cross-device fallback and collision-safe naming), and deletion all run off
  the main thread.
- A copy is called `NAME.part` until all of it is on the disk, then takes its
  name; one that fails or is cancelled is removed. A move to another drive
  deletes the original only after that. Copies keep the original's dates.
- The active directory is watched with Linux `inotify`, refreshing
  automatically when external apps write or remove files.
- List and Grid views use virtual GPUI lists (`denial_look_gpui::island_list`
  and `grid_row`). The main screens are wrapped in a `.cached(...)` view, and
  active file transfers run in their own `Transfer` entity so progress ticks
  never redraw the file list underneath.
- Copy and Cut put the files themselves on the clipboard, so another app
  pastes the files. Copy path puts their paths there as text.
- Extract here, on an archive (zip, 7z, rar, cpio, tar and its compressed
  forms), takes it out into a new folder beside it, named as the archive
  without its ending, with libarchive's `bsdtar` (`extract.rs`). An archive
  with a password, or one that cannot be read, says so and leaves no folder.
- Image thumbnails (PNG, JPEG, WebP, GIF, BMP, EXIF-oriented) are decoded once
  at up to 240 px on a dedicated worker thread and cached on disk in
  `~/.cache/denial-files/thumbnails`.
- Files open through `org.freedesktop.portal.OpenURI` (`OpenFile`), falling
  back to `gio open` and `xdg-open`.

## Running it

From this directory on the host: `cargo run --release`.

`files [PATH]` opens that folder (or its parent with the file selected),
reusing the running window over `org.denialwm.Files` unless `--new-window` is
passed.

Phones receive Files via Phonewave's `denial-apps` recipe
(`denial-app-files`).

The launcher icon is `icon.svg`; see "Icons" in the repository's README.
