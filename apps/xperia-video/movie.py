"""Xperia video client for Braun. Launch as the local desktop user only."""

import ctypes as c
import importlib.util
import json
import mmap
import os
import select
import signal
import socket
import struct
import subprocess as sp
import sys
import tempfile
import threading
import time
from contextlib import ExitStack, contextmanager, suppress
from pathlib import Path

HERE = Path(__file__).resolve().parent
P, I, S, D = c.c_void_p, c.c_int, c.c_char_p, c.c_double
CAMERAS = [
    ("1×", "imx888"),
    ("0.67×", "imx563"),
    ("3.54×", "imx650"),
    ("5.21×", "imx650-long"),
    ("Front", "imx663"),
]


def module(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def connect():
    db = module("bus")
    bus = db.Bus()
    reply = P()
    try:
        call = db.api(bus.lib, "call_method", I, P, S, S, S, S, P, P, S)
        db.checked(
            call(
                bus.bus,
                b"org.braun",
                b"/org/braun",
                b"org.braun.Camera1",
                b"Connect",
                None,
                c.byref(reply),
                b"",
            )
        )
        fd = I(-1)
        if db.api(bus.lib, "message_read", I, P, S, P)(reply, b"h", c.byref(fd)) != 1:
            raise RuntimeError("Missing camera connection")
        return socket.socket(fileno=os.dup(fd.value))
    finally:
        db.api(bus.lib, "message_unref", P, P)(reply)
        bus.close()


class Camera:
    def __init__(self, camera, factory=connect):
        self.sock = factory()
        self.sock.settimeout(0.4)
        self.shared = None
        self.deadline = time.monotonic() + 12
        try:
            self.sock.sendall(b"\x01" + camera.encode("ascii"))
        except BaseException:
            self.sock.close()
            raise

    def read(self):
        if time.monotonic() > self.deadline:
            raise TimeoutError("Camera stalled")
        if not select.select([self.sock], [], [], 0)[0]:
            return
        data, fds, flags, _ = socket.recv_fds(self.sock, 4096, 3)
        try:
            if not data or flags & (socket.MSG_CTRUNC | socket.MSG_TRUNC):
                raise RuntimeError("Disconnected")
            if data[0] == 1 and len(fds) == 1 and self.shared is None:
                _, _, _, self.lens, self.slots, self.size = struct.unpack(
                    "<BIIBII", data
                )
                n = self.slots * self.size
                if not 1 <= self.slots <= 32 or not 4 <= n <= min(
                    256 << 20, os.fstat(fds[0]).st_size
                ):
                    raise ValueError("Invalid preview pool")
                self.shared = mmap.mmap(fds[0], n, access=mmap.ACCESS_READ)
                return
            if data[0] != 2 or self.shared is None or fds:
                raise RuntimeError("Unexpected camera reply")
            _, slot, w, h, seq = struct.unpack("<BIIIQ", data)
            size = w * h * 4
            if not (
                slot < self.slots
                and 0 < w <= 4096
                and 0 < h <= 4096
                and size <= self.size
            ):
                raise ValueError("Invalid preview")
            offset = slot * self.size
            frame = self.shared[offset : offset + size]
            self.sock.sendall(struct.pack("<BI", 6, slot))
            self.deadline = time.monotonic() + 5
            return w, h, frame
        finally:
            for fd in fds:
                os.close(fd)

    def focus(self, x, y):
        if self.shared is not None and self.lens and 0 <= x <= 1 and 0 <= y <= 1:
            self.sock.sendall(struct.pack("<Bff", 3, x, y))

    def close(self):
        with suppress(OSError):
            self.sock.send(b"\x02")
        self.sock.close()
        if self.shared is not None:
            self.shared.close()


@contextmanager
def microphone(mic=None):
    mic = mic or module("mic_route")
    original = mic.card()
    prev = mic.value(original["active_profile"])
    target = mic.profile(original, 2)
    source = mic.pactl("get-default-source")
    if not source.startswith("alsa_input.platform-sound"):
        raise RuntimeError("Select the internal microphone first")
    if mic.pactl("list", "short", "source-outputs"):
        raise RuntimeError("Another recorder is active")
    try:
        if prev != target:
            mic.select(original, target)
        active = mic.pactl("get-default-source")
        if not active.startswith("alsa_input.platform-sound"):
            raise RuntimeError("Input changed")
        yield active
    finally:
        if prev != target:
            now = mic.card()
            if mic.value(now["active_profile"]) == target:
                mic.select(now, prev)


def command(w, h, fd, source, hw=True):
    # Even, aligned output, preserve aspect ratio without stretching.
    tw, th = (768, 1024) if w < h else (1024, 768)
    audio = (
        ["-f", "pulse", "-sample_rate", "48000", "-channels", "2", "-i", source]
        if source
        else ["-f", "lavfi", "-i", "sine=440:r=48000:d=2"]
    )
    if source is False:
        audio = ["-re", "-f", "lavfi", "-i", "sine=440:r=48000"]
    codec = (
        ["-c:v", "h264_v4l2m2m", "-b:v", "6000k"]
        if hw
        else ["-c:v", "libx264", "-preset", "ultrafast", "-crf", "18"]
    )
    filters = (
        f"scale={tw}:{th}:force_original_aspect_ratio=decrease:force_divisible_by=2,"
        f"pad={tw}:{th}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=nv12"
    )
    # Iris sends the sequence headers in a separate capture buffer. The
    # Annex B demuxer joins them to the first picture before MP4 muxing.
    common = ["ffmpeg", "-nostdin", "-v", "error"]
    video = common + [
        "-filter_threads",
        "2",
        "-f",
        "rawvideo",
        "-pixel_format",
        "bgra",
        "-video_size",
        f"{w}x{h}",
        "-framerate",
        "30",
        "-i",
        "pipe:0",
        "-vf",
        filters,
        *codec,
        "-bf",
        "0",
        "-g",
        "30",
        "-f",
        "h264",
        "pipe:1",
    ]
    mux = common + [
        "-fflags",
        "+genpts",
        "-probesize",
        "32768",
        "-analyzeduration",
        "1",
        "-framerate",
        "30",
        "-f",
        "h264",
        "-i",
        "pipe:0",
        *audio,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-b:a",
        "160k",
        "-shortest",
        "-movflags",
        "frag_keyframe+empty_moov+default_base_moof",
        "-f",
        "mp4",
        "-y",
        f"/proc/self/fd/{fd}",
    ]
    return video, mux


class Pipeline:
    def __init__(self, w, h, fd, source, hw=True):
        video, mux = command(w, h, fd, source, hw)
        self.video = sp.Popen(video, stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0)
        self.stdin = self.video.stdin
        try:
            self.mux = sp.Popen(mux, stdin=self.video.stdout, pass_fds=(fd,))
        except BaseException:
            self.video.kill()
            self.video.wait()
            self.stdin.close()
            raise
        finally:
            self.video.stdout.close()

    def kill(self):
        for proc in (self.video, self.mux):
            if proc.poll() is None:
                proc.kill()

    def wait(self, timeout=None):
        return self.video.wait(timeout) | self.mux.wait(timeout)

    @property
    def returncode(self):
        return self.video.returncode or self.mux.returncode


def verify(fd, full=False):
    args = [
        "ffprobe",
        "-v",
        "error",
        "-show_entries",
        "stream=codec_name,width,height,channels,duration,nb_read_frames",
        "-of",
        "json",
    ]
    path = f"/proc/self/fd/{fd}"
    if full:
        args.append("-count_frames")
    streams = json.loads(sp.check_output(args + [path], pass_fds=(fd,), timeout=12))[
        "streams"
    ]
    v, a = streams
    if v["codec_name"] != "h264" or a["codec_name"] != "aac" or a["channels"] != 2:
        raise ValueError("Missing audio or video")
    if full:
        print(
            "movie",
            v["width"],
            v["height"],
            "frames",
            v["nb_read_frames"],
            "AAC channels",
            a["channels"],
            "durations",
            v["duration"],
            a["duration"],
        )
        if (
            int(v["nb_read_frames"]) != 60
            or abs(float(v["duration"]) - float(a["duration"])) > 0.1
        ):
            raise ValueError("Duration mismatch")


def selftest(hw, live=False):
    w, h = 480, 640
    with os.fdopen(os.memfd_create("synthetic-video"), "wb") as f:
        fd = f.fileno()
        proc = Pipeline(w, h, fd, False if live else None, hw)
        try:
            with proc.stdin:
                start = time.monotonic()
                for i in range(60):
                    if live:
                        time.sleep(max(0, start + i / 30 - time.monotonic()))
                    data = memoryview(bytes([30 + i, 2 * i, 180 - i, 255]) * (w * h))
                    while data:
                        data = data[proc.stdin.write(data) :]
            if proc.wait(timeout=8):
                raise RuntimeError("Mux failed")
        finally:
            proc.kill()
            proc.wait()
        verify(fd, full=True)


class Clip:
    def __init__(self, frame):
        self.w, self.h, _ = frame
        folder = Path.home() / "Videos"
        folder.mkdir(mode=0o700, exist_ok=True)
        self.stack = ExitStack()
        try:
            src = self.stack.enter_context(microphone())
            name = time.strftime("Xperia-%Y%m%d-%H%M%S-")
            self.fd, part = tempfile.mkstemp(
                dir=folder, prefix=name, suffix=".mp4.part"
            )
            self.stack.callback(os.close, self.fd)
            self.part = Path(part)
            self.proc = Pipeline(self.w, self.h, self.fd, src)
            self.start = time.monotonic()
            self.count = 0
            self.latest = frame[2]
            self.stop = threading.Event()
            self.thread = threading.Thread(target=self.pump, daemon=True)
            self.thread.start()
        except BaseException:
            if hasattr(self, "proc"):
                self.proc.kill()
                self.proc.wait()
                self.proc.stdin.close()
            self.stack.close()
            raise

    def pump(self):
        try:
            with self.proc.stdin as pipe:
                while not self.stop.is_set():
                    delay = self.start + self.count / 30 - time.monotonic()
                    if delay < -1.5 or self.stop.wait(max(0, delay)):
                        break
                    chunk = memoryview(self.latest)
                    while chunk:
                        n = pipe.write(chunk)
                        if not n:
                            return
                        chunk = chunk[n:]
                    self.count += 1
        except OSError:
            pass

    def feed(self, frame):
        if not self.thread.is_alive() or frame[:2] != (self.w, self.h):
            raise RuntimeError("Encoder stopped or preview size changed")
        self.latest = frame[2]

    def close(self):
        with self.stack:
            self.stop.set()
            self.thread.join(1)
            try:
                self.proc.wait(timeout=5)
            except sp.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
            self.thread.join(1)
            if self.proc.returncode or not self.count:
                raise RuntimeError("Recording incomplete")
            verify(self.fd)
            os.fsync(self.fd)
            os.link(self.part, self.part.with_suffix(""))
            self.part.unlink()


def binding(lib, name, out, *args):
    fn = getattr(lib, name)
    fn.argtypes, fn.restype = args, out
    return fn


def desktop():
    if os.getuid() == 0 or os.getuid() != os.geteuid():
        raise RuntimeError("Run from the desktop")
    os.environ["GDK_BACKEND"] = "wayland"
    binding(c.CDLL("libglib-2.0.so.0"), "g_set_prgname", None, S)(
        b"org.denialwm.XperiaVideo"
    )
    gtk = c.CDLL("libgtk-3.so.0")
    cairo = c.CDLL("libcairo.so.2")

    def g(name, ret, *args):
        return binding(gtk, "gtk_" + name, ret, *args)

    def cr(name, *args):
        return binding(cairo, "cairo_" + name, None, P, *args)

    if not g("init_check", I, P, P)(None, None):
        raise RuntimeError("No desktop")
    win = g("window_new", P, I)(0)
    g("window_set_title", None, P, S)(win, b"Xperia Video")
    g("window_set_default_size", None, P, I, I)(win, 360, 640)
    box = g("box_new", P, I, I)
    root, controls = box(1, 5), box(0, 6)
    g("container_add", None, P, P)(win, root)
    pack = g("box_pack_start", None, P, P, I, I, I)
    view = g("drawing_area_new", P)()
    g("widget_add_events", None, P, I)(view, 1 << 8)
    info = g("label_new", P, S)(b"Xperia Video")
    pack(root, view, 1, 1, 0)
    pack(root, info, 0, 1, 3)
    pack(root, controls, 0, 1, 8)
    buttons = []
    for text in ("1×", "● REC", "Close"):
        btn = g("button_new_with_label", P, S)(text.encode())
        pack(controls, btn, 1, 1, 0)
        g("widget_set_size_request", None, P, I, I)(btn, -1, 58)
        buttons.append(btn)
    switch, record, leave = buttons
    label = g("button_set_label", None, P, S)
    status = g("label_set_text", None, P, S)
    enabled = g("widget_set_sensitive", None, P, I)
    queue = g("widget_queue_draw", None, P)
    width = g("widget_get_allocated_width", I, P)
    height = g("widget_get_allocated_height", I, P)
    iterate = g("main_iteration_do", I, I)
    pending = g("events_pending", I)
    surface = binding(cairo, "cairo_image_surface_create_for_data", P, P, I, I, I, I)
    destroy = cr("surface_destroy")
    paint, translate, scale = cr("paint"), cr("translate", D, D), cr("scale", D, D)
    draw_image, black = cr("set_source_surface", P, D, D), cr("set_source_rgb", D, D, D)
    coords = binding(gtk, "gdk_event_get_coords", I, P, P, P)
    camera = clip = frame = bounds = None
    lens = 0
    actions, callbacks = [], []

    def hook(widget, name, fn):
        # GTK event signals have widget, event, data. clicked has widget, data.
        args = (P, P) if name == "clicked" else (P, P, P)
        cb = c.CFUNCTYPE(I, *args)(fn)
        callbacks.append(cb)
        binding(gtk, "g_signal_connect_data", c.c_ulong, P, S, P, P, P, I)(
            widget, name.encode(), cb, None, None, 0
        )

    def draw(widget, ctx, _):
        nonlocal bounds
        black(ctx, 0, 0, 0)
        paint(ctx)
        if frame is not None:
            w, h, pixels = frame
            factor = min(width(widget) / w, height(widget) / h)
            if factor <= 0:
                return 1
            x, y = (width(widget) - factor * w) / 2, (height(widget) - factor * h) / 2
            bounds = x, y, w * factor, h * factor
            translate(ctx, x, y)
            scale(ctx, factor, factor)
            image = surface(c.c_char_p(pixels), 1, w, h, w * 4)
            draw_image(ctx, image, 0, 0)
            paint(ctx)
            black(ctx, 0, 0, 0)
            destroy(image)
        return 1

    def tap(widget, event, _):
        x, y = D(), D()
        if bounds and coords(event, c.byref(x), c.byref(y)):
            l, t, w, h = bounds
            actions.append(((x.value - l) / w, (y.value - t) / h))
        return 1

    def finish():
        nonlocal clip
        if clip:
            old, clip = clip, None
            old.close()
            label(record, "● REC".encode())
            enabled(switch, 1)
            status(info, b"Saved in Videos")

    def open_lens():
        nonlocal frame, camera, bounds
        if camera:
            camera.close()
        frame = bounds = None
        enabled(record, 0)
        status(info, b"Opening camera...")
        label(switch, CAMERAS[lens][0].encode())
        queue(view)
        camera = Camera(CAMERAS[lens][1])

    def quit_app(*_):
        actions.append("exit")
        return 1

    hook(view, "draw", draw)
    hook(view, "button-release-event", tap)
    hook(win, "delete-event", quit_app)
    hook(win, "focus-out-event", quit_app)
    hook(win, "unmap-event", quit_app)
    hook(leave, "clicked", quit_app)
    hook(switch, "clicked", lambda *_: actions.append("switch") or 1)
    hook(record, "clicked", lambda *_: actions.append("record") or 1)
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, quit_app)
    g("widget_show_all", None, P)(win)
    try:
        open_lens()
        while True:
            for _ in range(32):
                if not pending():
                    break
                iterate(0)
            if "exit" in actions:
                return
            while actions:
                op = actions.pop(0)
                if op == "switch" and not clip:
                    lens = (lens + 1) % len(CAMERAS)
                    open_lens()
                elif op == "record" and frame:
                    if clip:
                        finish()
                    else:
                        enabled(switch, 0)
                        label(record, "■ STOP".encode())
                        clip = Clip(frame)
                elif isinstance(op, tuple):
                    camera.focus(*op)
            new = camera.read()
            if new:
                if not frame:
                    status(info, b"Tap preview to focus")
                    enabled(record, 1)
                frame = new
                queue(view)
            if clip:
                clip.feed(frame)
                elapsed = int(time.monotonic() - clip.start)
                status(
                    info,
                    f"REC   {elapsed // 60:02}:{elapsed % 60:02}   Stereo".encode(),
                )
            time.sleep(0.005)
    finally:
        if camera:
            camera.close()
        finish()


if __name__ == "__main__":
    import resource

    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if sys.argv[1:] == ["--synthetic"]:
        selftest(True)
        selftest(True, live=True)
    elif not sys.argv[1:]:
        try:
            desktop()
        except (Exception, SystemExit):
            sp.run(
                [
                    "zenity",
                    "--error",
                    "--title=Xperia Video",
                    "--text=Recording unavailable. Close other camera or audio apps and select the internal microphone. Check Videos for unfinished clips.",
                ]
            )
            sys.exit(1)
