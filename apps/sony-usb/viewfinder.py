"""Local, on-demand Xperia viewfinder. Do not read a device until launched."""

import errno
import fcntl
import os
import resource
import runpy
import signal
import stat
import struct
import subprocess
import sys
import syslog
import time
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
uvc = runpy.run_path(str(HERE / "uvc_monitor.py"))
syslog.openlog("sony-usb")


def event(name, err=0):
    syslog.syslog(syslog.LOG_NOTICE, f"event={name} err={err}")


def message(text):
    try:
        subprocess.run(
            [
                "/usr/bin/zenity",
                "--info",
                "--title=USB camera monitor",
                "--text=" + text,
                "--timeout=8",
            ],
            timeout=10,
            **uvc["QUIET"],
        )
    except (OSError, subprocess.SubprocessError):
        pass
    return 1


def connected():
    for dev in uvc["USB"].glob("[0-9]*-*"):
        try:
            if ":" not in dev.name and (dev / "idVendor").read_text().strip() == "054c":
                return True
        except OSError:
            pass
    return False


MODES = (
    (3840, 2160, (30, 25, 15)),
    (1920, 1080, (60, 50, 30, 25)),
    (1280, 720, (30, 25)),
)
FORMATS = {
    "MJPG": "MJPEG",
    "NV12": "SEMIPLANAR",
    "YU12": "PLANAR",
    "YV12": "PLANAR",
    "NV21": "SEMIPLANAR",
}

# Linux arm64 single-plane V4L2 ABI. v4l2_format's union is 8-byte aligned.
G_FMT, S_FMT = 0xC0D05604, 0xC0D05605
G_PARM, S_PARM = 0xC0CC5615, 0xC0CC5616
PIX = struct.Struct("<I4xII4s188x")
PARM = struct.Struct("<I8xII184x")
CAPTURE = 1
TOLERANCE = Fraction(7, 100)


def current_mode(fd):
    _, w, h, code = PIX.unpack(fcntl.ioctl(fd, G_FMT, PIX.pack(CAPTURE, 0, 0, b"")))
    _, ticks, scale = PARM.unpack(fcntl.ioctl(fd, G_PARM, PARM.pack(CAPTURE, 0, 0)))
    return w, h, Fraction(scale, ticks) if ticks and scale else None, code


def candidates(fd, current=None):
    # Keep the active resolution and interval together. Never combine the
    # frame rate of one advertised pixel format with a different format.
    modes = []
    for w, h, targets in MODES:
        rates = {fmt: list(uvc["rates"](fd, fmt.encode(), w, h)) for fmt in FORMATS}
        for nominal in targets:
            for fmt, options in rates.items():
                for rate in options:
                    if abs(rate - nominal) <= TOLERANCE:
                        modes.append((w, h, rate.numerator, rate.denominator, fmt))
    if current:
        w, h, active, _ = current
        same_size = [m for m in modes if m[:2] == (w, h)]
        if same_size:
            if active:
                matching = [
                    m
                    for m in same_size
                    if abs(Fraction(m[2], m[3]) - active) <= TOLERANCE
                ]
                if matching:
                    return sorted(
                        matching, key=lambda m: abs(Fraction(m[2], m[3]) - active)
                    )
            return same_size
    return modes


def select_mode(fd):
    # S_FMT can reset the interval. Snapshot before any change and read
    # back both fields on this same descriptor before giving it to Wayland.
    try:
        current = current_mode(fd)
    except OSError as exc:
        # Some endpoints only expose a valid interval after S_FMT.
        if exc.errno != errno.EINVAL:
            raise
        current = None
    if current:
        event("INITIAL_H", current[1])
        if current[2]:
            event("INITIAL_FPS", round(current[2] * 1000))
    options = candidates(fd, current)
    if not options:
        return None
    w, h, n, d, _ = options[0]
    target = Fraction(n, d)
    event("REQUEST_H", h)
    event("REQUEST_FPS", round(target * 1000))
    for width, height, num, den, fmt in options:
        if (width, height) != (w, h) or abs(Fraction(num, den) - target) > TOLERANCE:
            continue
        code = fmt.encode()
        try:
            accepted = fcntl.ioctl(fd, S_FMT, PIX.pack(CAPTURE, w, h, code))
            if PIX.unpack(accepted)[1:] != (w, h, code):
                continue
            try:
                fcntl.ioctl(fd, S_PARM, PARM.pack(CAPTURE, den, num))
            except OSError as exc:
                # Fixed-rate endpoints can reject writes but still report the right rate.
                if exc.errno not in (errno.EINVAL, errno.ENOTTY):
                    raise
            aw, ah, actual, afmt = current_mode(fd)
        except OSError as exc:
            if exc.errno != errno.EINVAL:
                raise
            continue
        if (
            (aw, ah, afmt) == (w, h, code)
            and actual
            and abs(actual - target) <= TOLERANCE
        ):
            return w, h, actual.numerator, actual.denominator, fmt
    event("MODE_REJECTED", h)
    return None


def launch(node):
    info = node.stat()
    number = (node / "dev").read_text().strip()
    fd = os.open(
        uvc["DEV"] / node.name, os.O_RDWR | os.O_CLOEXEC | os.O_NONBLOCK | os.O_NOFOLLOW
    )
    try:
        f = os.fstat(fd)
        if (
            not stat.S_ISCHR(f.st_mode)
            or number != f"{os.major(f.st_rdev)}:{os.minor(f.st_rdev)}"
            or not os.path.samestat(node.stat(), info)
            or not uvc["sony"](node.parents[1])
            or not uvc["capture"](fd)
        ):
            event("NOT_VIDEO")
            return message("No Sony UVC video endpoint found.")
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        speed = (node.parents[2] / "speed").read_text().strip()
        event("USB", int(speed) if speed in ("12", "480", "5000", "10000") else 0)
        mode = select_mode(fd)
        if not mode:
            event("NO_MODE")
            return message(
                "USB stream negotiation failed. Check the selected output mode and use a USB 3 port for HD or 4K."
            )
        if not uvc["unlocked"]() or not os.path.samestat(node.stat(), info):
            event("LOCKED")
            return 1
        event(FORMATS[mode[-1]], mode[1])
        env = dict(os.environ)
        cmd = [str(HERE / "uvc-view"), str(fd), *map(str, mode)]
        player = subprocess.Popen(cmd, pass_fds=(fd,), env=env, **uvc["QUIET"])
        try:
            tick = time.monotonic()
            while player.poll() is None:
                if not os.path.samestat(node.stat(), info):
                    event("UNPLUG")
                    return 0
                if time.monotonic() >= tick:
                    if not uvc["unlocked"]():
                        event("SCREEN_LOCK")
                        return 0
                    tick = time.monotonic() + 1
                time.sleep(0.15)
            event("RESULT", player.returncode)
            if player.returncode and node.exists():
                raise uvc["Message"]("player")
        except uvc["Message"]:
            event("PLAYER", player.returncode)
            return message(
                "Stream stopped. Reconnect the camera in USB Streaming mode."
            )
        except FileNotFoundError:
            event("UNPLUG")
            return 0
        finally:
            uvc["stop"](player)
        return 0
    finally:
        os.close(fd)


def main():
    if sys.argv[1:] or os.getuid() < 1000 or os.geteuid() != os.getuid():
        return 2
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    event("LAUNCH")
    if not os.environ.get("WAYLAND_DISPLAY") or not os.environ.get("XDG_RUNTIME_DIR"):
        event("SESSION")
        return 1
    if not uvc["unlocked"]():
        event("LOCKED")
        return 1
    if len(sys.argv) == 1:
        for _ in range(24):
            if connected():
                break
            time.sleep(0.2)
    if not connected():
        return message(
            "Connect a Sony camera in USB Streaming mode and reopen the viewer."
        )
    for _ in range(36):
        nodes = list(uvc["node_list"]())
        if len(nodes) > 1:
            event("MULTIPLE")
            return message("Connect only one Sony camera.")
        if nodes and os.access(uvc["DEV"] / nodes[0].name, os.R_OK | os.W_OK):
            return launch(nodes[0])
        time.sleep(0.2)
    if nodes:
        event("ACCESS")
        return message("The active session cannot access this USB camera.")
    event("NO_NODE")
    return message("Select USB Streaming on the connected Sony camera.")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except BlockingIOError:
        event("BUSY")
        sys.exit(message("Camera in use."))
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        event("OPEN", getattr(exc, "errno", 0) or 0)
        sys.exit(message("Could not open USB video. Reconnect the camera."))
