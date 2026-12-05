"""Click designated controls within the isolated official Admin fixture window."""
import ctypes as c
import re
import subprocess
import sys
import time

wid = int(sys.argv[1], 0)
locations = list(map(int, sys.argv[2:]))
assert len(locations) == 6
size = subprocess.check_output(["xwininfo", "-id", hex(wid)], text=True)
width = int(re.search(r"\bWidth:\s*(\d+)", size)[1])
height = int(re.search(r"\bHeight:\s*(\d+)", size)[1])
assert all(0 <= x < width and 0 <= y < height for x, y in zip(locations[0::2], locations[1::2]))

x = c.CDLL("libX11.so.6")
xtst = c.CDLL("libXtst.so.6")
x.XOpenDisplay.argtypes = [c.c_char_p]
x.XOpenDisplay.restype = c.c_void_p
x.XSetInputFocus.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_ulong]
x.XWarpPointer.argtypes = [c.c_void_p, c.c_ulong, c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint, c.c_int, c.c_int]
x.XSync.argtypes = [c.c_void_p, c.c_int]
x.XCloseDisplay.argtypes = [c.c_void_p]
xtst.XTestFakeButtonEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
d = x.XOpenDisplay(None)
if not d:
    raise SystemExit("Cannot open the isolated official Admin display")
try:
    x.XSetInputFocus(d, wid, 2, 0)
    for pos_x, pos_y in zip(locations[0::2], locations[1::2]):
        x.XWarpPointer(d, 0, wid, 0, 0, 0, 0, pos_x, pos_y)
        x.XSync(d, 0)
        assert xtst.XTestFakeButtonEvent(d, 1, 1, 0)
        assert xtst.XTestFakeButtonEvent(d, 1, 0, 0)
        x.XSync(d, 0)
        time.sleep(.35)
finally:
    x.XCloseDisplay(d)
