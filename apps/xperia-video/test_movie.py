import ctypes as c
import os
import socket
import struct
import sys
import unittest
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import movie


class Device:
    name = "HiFi (Mic1, Speaker)"
    fail = False

    def card(self):
        return dict(active_profile=self.name)

    @staticmethod
    def value(name):
        return name

    @staticmethod
    def profile(item, n):
        return f"HiFi (Mic{n}, Speaker)"

    def select(self, item, name):
        self.name = name
        if self.fail:
            self.fail = False
            raise SystemExit("timeout")

    def pactl(self, *args):
        return "alsa_input.platform-sound" if len(args) == 1 else ""


class Tests(unittest.TestCase):
    def test_mic(self):
        dev = Device()
        with self.assertRaises(OSError):
            with movie.microphone(dev):
                self.assertIn("Mic2", dev.name)
                raise OSError()
        self.assertIn("Mic1", dev.name)
        with movie.microphone(dev):
            dev.name = "HiFi (Mic3, Speaker)"
        self.assertIn("Mic3", dev.name)
        dev.fail = True
        with self.assertRaises(SystemExit):
            with movie.microphone(dev):
                self.fail("route timed out")
        self.assertIn("Mic3", dev.name)

    def test_slot(self):
        host, server = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        with server, closing(movie.Camera("imx888", lambda: host)) as cam:
            self.assertEqual(server.recv(32), b"\1imx888")
            with os.fdopen(os.memfd_create("slot"), "wb", buffering=0) as pool:
                pool.write(bytes(range(32)))
                socket.send_fds(
                    server, [struct.pack("<BIIBII", 1, 2, 2, 1, 2, 16)], [pool.fileno()]
                )
                cam.read()
            server.send(struct.pack("<BIIIQ", 2, 1, 2, 2, 42))
            self.assertEqual(cam.read(), (2, 2, bytes(range(16, 32))))
            self.assertEqual(server.recv(8), struct.pack("<BI", 6, 1))
            cam.focus(0.25, 0.75)
            self.assertEqual(server.recv(12), struct.pack("<Bff", 3, 0.25, 0.75))
            server.send(struct.pack("<BIIIQ", 2, 2, 2, 2, 42))
            with self.assertRaises(ValueError):
                cam.read()

    def test_mux(self):
        movie.selftest(False)

    def test_symbols(self):
        for name in (
            "g_signal_connect_data",
            "gtk_main_iteration_do",
            "gdk_event_get_coords",
            "gtk_drawing_area_new",
            "gtk_widget_queue_draw",
        ):
            getattr(c.CDLL("libgtk-3.so.0"), name)


if __name__ == "__main__":
    unittest.main()
