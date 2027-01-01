import ctypes as c

P, S, I, U, Z = c.c_void_p, c.c_char_p, c.c_int, c.c_uint32, c.c_uint64


def api(lib, name, restype, *args):
    call = getattr(lib, "sd_bus_" + name)
    call.argtypes = args
    call.restype = restype
    return call


def checked(rc):
    if rc < 0:
        raise OSError(-rc, "D-Bus operation failed")
    return rc


class Bus:
    def __init__(self):
        self.lib = c.CDLL("libsystemd.so.0")
        self.bus = P()
        checked(api(self.lib, "open_system", I, c.POINTER(P))(c.byref(self.bus)))
        checked(api(self.lib, "set_method_call_timeout", I, P, Z)(self.bus, 4000000))

    def close(self):
        api(self.lib, "flush_close_unref", P, P)(self.bus)
