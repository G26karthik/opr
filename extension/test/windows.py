"""The windows of the desktop this runs on, and pictures of them: python test/windows.py [folder]"""
import ctypes as c
import struct
import sys
import zlib
from ctypes import wintypes as w

user, gdi = c.WinDLL("user32"), c.WinDLL("gdi32")
for f in (user.GetWindowDC, gdi.CreateCompatibleDC, gdi.CreateCompatibleBitmap, gdi.SelectObject):
    f.restype = c.c_void_p
gdi.CreateCompatibleDC.argtypes = [c.c_void_p]
gdi.CreateCompatibleBitmap.argtypes = [c.c_void_p, c.c_int, c.c_int]
gdi.SelectObject.argtypes = [c.c_void_p, c.c_void_p]
gdi.GetDIBits.argtypes = [c.c_void_p, c.c_void_p, w.UINT, w.UINT, c.c_void_p, c.c_void_p, w.UINT]
user.PrintWindow.argtypes = [w.HWND, c.c_void_p, w.UINT]
found = []


@c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
def each(h, _):
    if user.IsWindowVisible(h):
        title, kind, r = c.create_unicode_buffer(200), c.create_unicode_buffer(200), w.RECT()
        user.GetWindowTextW(h, title, 200)
        user.GetClassNameW(h, kind, 200)
        user.GetWindowRect(h, c.byref(r))
        found.append((h, title.value, kind.value, r.right - r.left, r.bottom - r.top))
    return True


user.EnumWindows(each, 0)
for n, (h, title, kind, wide, high) in enumerate(found):
    print(n, repr(title), kind, wide, "x", high)
    if len(sys.argv) > 1 and wide > 50 and high > 50:
        screen = user.GetWindowDC(h)
        memory, bitmap = gdi.CreateCompatibleDC(screen), gdi.CreateCompatibleBitmap(screen, wide, high)
        gdi.SelectObject(memory, bitmap)
        user.PrintWindow(h, memory, 2)
        head = struct.pack("<IiiHHIIiiII", 40, wide, -high, 1, 32, 0, 0, 0, 0, 0, 0)
        data = c.create_string_buffer(wide * high * 4)
        gdi.GetDIBits(memory, bitmap, 0, high, data, c.create_string_buffer(head, 40), 0)
        b = data.raw
        rows = b"".join(b"\0" + bytes(x for i in range(y * wide * 4, (y + 1) * wide * 4, 4) for x in (b[i + 2], b[i + 1], b[i])) for y in range(high))
        chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
        png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", wide, high, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b"")
        open(f"{sys.argv[1]}/window-{n}.png", "wb").write(png)
