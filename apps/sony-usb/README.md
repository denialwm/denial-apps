# Sony USB Viewfinder

Use a Denial device as a local monitor for a Sony camera in USB Streaming
mode. This standalone Wayland prototype uses V4L2. It does not record audio
or video. [Xperia Video](../xperia-video/) records from internal cameras.

Connect one camera directly or through a USB 3 hub, select USB Streaming
on the camera and launch the viewer from an unlocked local session. Tap
the centre to turn the preview by 90° or tap the top to exit. Closing the
window, disconnecting the camera or locking the session stops playback.
On the Xperia 1 V keep system auto-rotation off due to a separate freeze.

| α6700 output | Preview | Earlier Xperia 1 V test |
| --- | --- | --- |
| 720p30 | 1280×720 | Moving preview and frame counters |
| 1080p30 | 1920×1080 | User confirmed preview |
| 1080p60 | 1920×1080 | User confirmed preview |
| 4K15 | 1920×1080 | User confirmed preview |
| 4K30 | 1920×1080 | Moving preview and frame counters through a USB 3 hub |

These are input modes. Panel frame rate was not measured for every mode.
The viewer accepts fractional equivalents, prefers the driver's current
mode and checks the negotiated format and interval. It does not query
Sony's private menu. Reopen after changing modes. The player receives
the already-checked capture descriptor and uses up to three decoder
workers. No hotplug launcher or permission changes are installed.

## Build

Install Python 3, Wayland client headers, wayland-scanner, wayland-protocols,
libjpeg-turbo (TurboJPEG), a C compiler and GNU Make 4.3+. The launcher
uses systemd-logind and Zenity for errors. From this directory run

```sh
make check
make
make install DESTDIR="$PWD/stage"
```

For a phone build use a separate build folder and an AArch64 toolchain
with the target Wayland and TurboJPEG libraries. The scanner runs on the host.

```sh
make BUILD=build/arm64 CC=aarch64-linux-gnu-gcc CPPFLAGS="--sysroot=$SYSROOT" install DESTDIR="$PWD/stage"
```

Copy the staged tree into the target root. The C player and its headers
are GPL-2.0-only (see LICENSE). The Python launcher and tests use the
repository license. The programs communicate over an inherited descriptor.
