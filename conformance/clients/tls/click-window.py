"""Deliver one real X11 mouse click to a named trusted fixture window."""
import argparse
import ctypes as c
import re
import subprocess


def main():
    p = argparse.ArgumentParser()
    p.add_argument("window", type=lambda value: int(value, 0))
    args = p.parse_args()
    size = subprocess.check_output(["xwininfo", "-id", hex(args.window)], text=True)
    width = int(re.search(r"\bWidth:\s*(\d+)", size)[1])
    height = int(re.search(r"\bHeight:\s*(\d+)", size)[1])

    x = c.CDLL("libX11.so.6")
    xtst = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.argtypes = [c.c_char_p]
    x.XOpenDisplay.restype = c.c_void_p
    x.XSetInputFocus.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_ulong]
    x.XWarpPointer.argtypes = [
        c.c_void_p, c.c_ulong, c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint, c.c_int, c.c_int,
    ]
    x.XSync.argtypes = [c.c_void_p, c.c_int]
    x.XCloseDisplay.argtypes = [c.c_void_p]
    xtst.XTestFakeButtonEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
    display = x.XOpenDisplay(None)
    if not display:
        raise SystemExit("Cannot open the isolated fixture DISPLAY")
    try:
        x.XSetInputFocus(display, args.window, 2, 0)
        x.XWarpPointer(display, 0, args.window, 0, 0, 0, 0, width // 2, height // 2)
        x.XSync(display, 0)
        assert xtst.XTestFakeButtonEvent(display, 1, 1, 0)
        assert xtst.XTestFakeButtonEvent(display, 1, 0, 0)
        x.XSync(display, 0)
    finally:
        x.XCloseDisplay(display)


if __name__ == "__main__":
    main()
