# Camera

Camera app for Denial phones, written with GPUI. The cameras are braun's,
Phonewave's camera service (phonewave/services/camera/braun): it finds
them, streams them, runs exposure, white balance and focus, renders the
preview and develops the photos. The app opens the camera picked (the
main back camera first), shows braun's previews, and names and keeps the
photos.

It keeps to Denial's mobile materials
(denial/docs/MOBILE_APP_MATERIALS.md) as an opaque window: a camera is judged
on its picture, so it is always dark, on black, whatever the appearance, with
raised islands for its controls and glass only over its own picture. The
preview is centred in the camera's upright aspect. Above it, a pill holds the
timer (off, 3 s, 10 s; the shutter shows a stop while it counts) and the
rule-of-thirds grid. On the preview, the lenses facing that way, by the
main camera's zoom each shows: the way's own camera at 1x and 2x, where 2x
crops the middle of the frame in the preview, its metering and the photo,
and each other camera the device places against the main one in braun's
calibration, such as an ultrawide at .6. Under it: the last photo, with a
turning arc while photos develop, the shutter and the camera switch, which
opens the other way's own camera.
A dedicated macro camera has a Macro button.
A tap on the preview focuses there, on a camera that can focus.

The gallery (`src/camera/gallery.rs`, `src/library.rs`) shows the photos one
by one: swipe between them, tap to hide the bars, double tap to zoom in
around the tap (2.5x, from the whole photo decoded for it) and out again;
a zoomed photo pans freely and keeps going after a fling. Its bars and
panels are smoke over the backdrop blur. The top bar has the day,
time and place, the bottom bar All photos, Info (date, size, file, and the
exposure when the raw notes are kept) and Delete, with a confirmation. The
JPEG and its thumbnail go; a kept raw stays. All photos is a grid by day.
Thumbnails are cached in `~/.cache/denial-camera/thumbnails`; photos are
decoded screen-sized on a thread of their own, the shown one and its
neighbours only. The camera is closed while the gallery is open.

## Over the lock screen

`X-Denial-LockScreen=camera` in the desktop entry lets Denial show Camera
over the phone's lock screen without the PIN. In return Camera follows
logind's `LockedHint` (`src/session.rs`): while the phone is locked the last
photo and the gallery hold only the photos taken since (`src/roll.rs`). It
starts that way, before the first frame, and stays that way when the hint
cannot be read. When the phone locks under it, every image it holds goes and
it returns to the camera screen; an unlock brings all the photos back, and a
gallery the lock closed opens where it was. Nothing in Camera leads to
another app; keep it so while the phone is locked.

Denial starts a Camera of its own for each lock. Only the newest stays: it
takes the session bus name `org.denialwm.Camera`, and the one that loses it
quits once its photos are developed.

## When the window is hidden

While Denial suspends the window (minimized, or not in front), the camera is
closed, and it opens again when the window is shown.

## Photos

Photos are JPEGs at the sensor's full output in
`~/Pictures/Camera/IMG_<date>_<time>.jpg`. braun writes each into
`<name>.jpg.partial`, which the app renames once braun says it is whole.
The arc on the last photo turns while photos develop.

## Raw frames for tuning

Enable "Save raw burst (tuning)" in Camera settings to keep the full captured
sensor burst and metadata beside each photo in `~/Pictures/Camera/raw/`:
`<photo name>.raw` (concatenated raw frames as the sensor sends them) and
`<photo name>.txt` with the sensor, camera ID, size, stride, Bayer order, black
and clip levels, rotation, pipeline, burst group layout, exposure, white
balance gains, colour temperature, and matrix. Turn the toggle off to stop.

## Build

On the host, `cargo run --release` builds it; it opens a camera where braun
runs.

For the phones, Phonewave's `denial-apps` recipe packages every app, built
against the Arch Linux ARM sysroot; from the workspace root,
`phonewave/tools/phone-install HOST denial-apps` installs them on one. The
package puts the binary in `/usr/lib/denial-apps/`. It runs next to braun.

Both write to `target/` at the denial-apps root.
