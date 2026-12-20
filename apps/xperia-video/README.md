# Xperia Video

A standalone GTK 3 recorder for the internal cameras of the Xperia 1 V.
For preview from an external Sony camera see [Sony USB Viewfinder](../sony-usb/).
This prototype requires the camera IDs and UCM profiles in
[Phonewave #85](https://github.com/denialwm/phonewave/pull/85).

Select the lens before recording, tap the preview to focus, then tap REC
and STOP. The app selects the internal Mic2 profile during recording and
restores the prior profile on exit if it still owns the change. It refuses
a busy microphone. It records the Braun preview at a nominal 30 fps in a
768×1024 or 1024×768 frame, using Iris H.264 and 48 kHz stereo AAC.
Clips appear in `~/Videos` after verification. A failed recording may leave
a private `.mp4.part` there.

Run `make check` on Linux with Python 3, GTK 3 and FFmpeg with libx264.
Tests use a simulated Braun socket, mock audio routing and synthetic frames.
Stage the scripts and desktop entry with `make install DESTDIR="$PWD/stage"`
and include that tree in the phone root. Runtime also needs libsystemd,
Cairo, pactl, PipeWire Pulse, Zenity, ffprobe and FFmpeg with PulseAudio
and h264_v4l2m2m support. Physical recordings and sync still need testing.
