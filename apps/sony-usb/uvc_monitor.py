import errno
import fcntl
import os
import re
import struct
import subprocess
from fractions import Fraction
from pathlib import Path

USB = Path("/sys/bus/usb/devices")
DEV = Path("/dev")
# Linux arm64 <linux/videodev2.h>. These two ioctls only query metadata.
QUERYCAP = 0x80685600
ENUM_FRAMEINTERVALS = 0xC034564B
CAP_DEVICE = 0x80000000
CAP_META = 0x00800000
CAP_VIDEO = 0x00000001
CAP_STREAMING = 0x04000000
QUIET = dict(
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
)


class Message(Exception):
    """Only fixed, non-identifying messages can reach the desktop."""


def sony(interface):
    driver = interface / "driver"
    return (
        (interface.parent / "idVendor").read_bytes().strip().lower() == b"054c"
        and driver.is_symlink()
        and driver.resolve().name == "uvcvideo"
    )


def node_list():
    """Filter the USB parent first. Never probe internal or unrelated cameras."""
    for device in USB.iterdir():
        if not re.fullmatch(r"\d+-\d+(?:\.\d+)*", device.name):
            continue
        try:
            if (device / "idVendor").read_bytes().strip().lower() != b"054c":
                continue
            for interface in device.glob(device.name + ":*"):
                if not sony(interface):
                    continue
                for node in (interface / "video4linux").glob("video*"):
                    # uvc_driver.c registers video before associated metadata.
                    if (
                        re.fullmatch(r"video\d+", node.name)
                        and (node / "index").read_bytes().strip() == b"0"
                    ):
                        yield node
        except FileNotFoundError:
            continue  # hot unplug or probe in progress


def capture(fd):
    caps = fcntl.ioctl(fd, QUERYCAP, bytes(104))
    combined, device = struct.unpack_from("<II", caps, 84)
    # The combined caps may include both video and metadata. Require the
    # per-node flags advertised by the installed Linux uvcvideo driver.
    need = CAP_VIDEO | CAP_STREAMING
    return (
        caps[:16].split(b"\0", 1)[0] == b"uvcvideo"
        and bool(combined & CAP_DEVICE)
        and device & (need | CAP_META) == need
    )


def rates(fd, fourcc, width, height):
    # The UVC driver accepts direct lookups by FourCC and size. Only try
    # fixed monitor formats, without requesting samples or setting controls.
    for index in range(32):
        req = struct.pack("<I4sII36x", index, fourcc, width, height)
        try:
            reply = fcntl.ioctl(fd, ENUM_FRAMEINTERVALS, req)
        except OSError as error:
            if error.errno == errno.EINVAL:
                return
            raise
        kind, num, den = struct.unpack_from("<III", reply, 16)
        if kind != 1:  # Only explicitly reported discrete frame intervals.
            return
        if num and den:
            yield Fraction(den, num)


def unlocked():
    # Require an active local session owned by this process's user.
    def get(*args):
        return subprocess.check_output(
            ["/usr/bin/loginctl", *args, "--value"],
            stderr=subprocess.DEVNULL,
            timeout=1,
            text=True,
        ).strip()

    sid = get("show-seat", "seat0", "-p", "ActiveSession")
    if not re.fullmatch(r"[a-zA-Z0-9_-]+", sid):
        return False
    info = subprocess.check_output(
        [
            "/usr/bin/loginctl",
            "show-session",
            sid,
            "-p",
            "Active",
            "-p",
            "Remote",
            "-p",
            "LockedHint",
            "-p",
            "User",
        ],
        stderr=subprocess.DEVNULL,
        timeout=1,
        text=True,
    )
    return set(info.splitlines()) == {
        "Active=yes",
        "Remote=no",
        "LockedHint=no",
        f"User={os.getuid()}",
    }


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
