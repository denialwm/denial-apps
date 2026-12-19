import errno
import runpy
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path
from unittest.mock import patch

here = Path(__file__).resolve().parent
viewer = runpy.run_path(str(here / "viewfinder.py"))


class Selection(unittest.TestCase):
    def pick(self, supported):
        def rates(fd, fmt, w, h):
            return supported.get(
                (fmt, w, h), supported.get((w, h), []) if fmt == b"MJPG" else []
            )

        with patch.dict(viewer["uvc"], rates=rates):
            return next(iter(viewer["candidates"](19)), None)

    def test_modes(self):
        for w, h, r in [
            (3840, 2160, 30),
            (3840, 2160, 15),
            (1920, 1080, 60),
            (1920, 1080, 30),
            (1280, 720, 30),
        ]:
            for fmt in viewer["FORMATS"]:
                fps = Fraction(r * 1000, 1001)
                self.assertEqual(
                    self.pick({(fmt.encode(), w, h): [fps]}),
                    (w, h, fps.numerator, fps.denominator, fmt),
                )

    def test_fallback(self):
        self.assertEqual(
            self.pick({(1920, 1080): [25, 60]}), (1920, 1080, 60, 1, "MJPG")
        )
        self.assertIsNone(self.pick({(1280, 720): [5], (3840, 2160): [60]}))

    def test_priority(self):
        modes = {
            (1920, 1080): [60],
            (1280, 720): [25, 30],
            (3840, 2160): [15],
            (b"NV12", 3840, 2160): [30],
        }
        self.assertEqual(self.pick(modes), (3840, 2160, 30, 1, "NV12"))
        modes[(3840, 2160)] = [15, 30]
        self.assertEqual(self.pick(modes), (3840, 2160, 30, 1, "MJPG"))

    def test_usb(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.dict(viewer["uvc"], USB=Path(tmp)),
        ):
            node = Path(tmp) / "1-1"
            node.mkdir()
            self.assertFalse(viewer["connected"]())
            (node / "idVendor").write_text("0bda")
            self.assertFalse(viewer["connected"]())
            (node / "idVendor").write_text("054c")
            self.assertTrue(viewer["connected"]())


class Negotiation(unittest.TestCase):
    def setUp(self):
        self.modes = {
            (b"MJPG", 3840, 2160): [30, 15],
            (b"MJPG", 1920, 1080): [60, 30],
            (b"MJPG", 1280, 720): [30],
        }
        self.reject = set()
        self.forced = None
        self.fixed = False
        self.writes = []
        self.active = (1920, 1080, 30, b"MJPG")
        self.pix = viewer["PIX"]
        self.parm = viewer["PARM"]

    def ioctl(self, fd, op, data):
        self.assertEqual(fd, 19)
        w, h, rate, fmt = self.active
        if op == viewer["G_FMT"]:
            return self.pix.pack(1, w, h, fmt)
        if op == viewer["G_PARM"]:
            return self.parm.pack(1, rate.denominator, rate.numerator)
        if op == viewer["S_FMT"]:
            _, w, h, fmt = self.pix.unpack(data)
            self.writes.append((w, h, fmt))
            if fmt in self.reject:
                raise OSError(errno.EINVAL, "unsupported format")
            # Model a driver resetting the interval on format change.
            self.active = (w, h, self.modes[fmt, w, h][0], fmt)
            return data
        self.assertEqual(op, viewer["S_PARM"])
        if self.fixed:
            raise OSError(errno.EINVAL, "read only")
        _, ticks, scale = self.parm.unpack(data)
        self.active = (w, h, self.forced or Fraction(scale, ticks), fmt)
        return data

    def choose(self):
        def rates(fd, fmt, w, h):
            return self.modes.get((fmt, w, h), [])

        with (
            patch.dict(viewer["uvc"], rates=rates),
            patch.object(viewer["fcntl"], "ioctl", side_effect=self.ioctl),
            patch.object(viewer["syslog"], "syslog"),
        ):
            return viewer["select_mode"](19)

    def test_all_five_modes_advertised(self):
        for (code, w, h), rates in self.modes.items():
            for r in rates:
                with self.subTest(w=w, h=h, r=r):
                    self.active = w, h, r, code
                    self.assertEqual(self.choose(), (w, h, r, 1, "MJPG"))

    def test_fractional_rate(self):
        for w, h, r in [(3840, 2160, 15), (1920, 1080, 30), (1920, 1080, 60)]:
            rate = Fraction(r * 1000, 1001)
            self.modes[b"MJPG", w, h] = [rate]
            self.active = w, h, r, b"MJPG"
            self.assertEqual(
                self.choose(), (w, h, rate.numerator, rate.denominator, "MJPG")
            )

    def test_current_not_advertised(self):
        self.modes = {(b"MJPG", 1280, 720): [30]}
        self.assertEqual(self.choose(), (1280, 720, 30, 1, "MJPG"))

    def test_retry_same_rate(self):
        self.reject = {b"MJPG"}
        self.modes[b"NV12", 1920, 1080] = [30]
        self.assertEqual(self.choose(), (1920, 1080, 30, 1, "NV12"))
        self.assertEqual(self.writes, [(1920, 1080, b"MJPG"), (1920, 1080, b"NV12")])

    def test_no_silent_rate_change(self):
        self.forced = 60
        self.modes[b"NV12", 1920, 1080] = [60]
        self.assertIsNone(self.choose())
        self.assertEqual(self.writes, [(1920, 1080, b"MJPG")])

    def test_read_only_rate(self):
        self.fixed = True
        self.assertIsNone(self.choose())
        self.modes[b"MJPG", 1920, 1080] = [30]
        self.assertEqual(self.choose(), (1920, 1080, 30, 1, "MJPG"))


if __name__ == "__main__":
    unittest.main()
