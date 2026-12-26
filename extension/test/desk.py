"""Runs a command on a desktop of its own: its windows are never shown to the user, and it cannot see the user's windows.
python test/desk.py <output file> <command...>"""
import ctypes as c
import subprocess
import sys
from ctypes import wintypes as w

user, kernel = c.WinDLL("user32", use_last_error=True), c.WinDLL("kernel32", use_last_error=True)


class Startup(c.Structure):
    _fields_ = [("cb", w.DWORD), ("a", w.LPWSTR), ("desktop", w.LPWSTR), ("title", w.LPWSTR)]
    _fields_ += [(n, w.DWORD) for n in "x y xs ys xc yc fill flags".split()]
    _fields_ += [("show", w.WORD), ("cb2", w.WORD), ("b", c.c_void_p), ("i", w.HANDLE), ("o", w.HANDLE), ("e", w.HANDLE)]


class Process(c.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


user.CreateDesktopW.restype = w.HANDLE
user.CreateDesktopW.argtypes = [w.LPCWSTR, c.c_void_p, c.c_void_p, w.DWORD, w.DWORD, c.c_void_p]
if not user.CreateDesktopW("opr-v2-test", None, None, 0, 0x10000000, None):
    sys.exit(f"no desktop: {c.get_last_error()}")
start, made = Startup(), Process()
start.cb, start.desktop = c.sizeof(Startup), "opr-v2-test"
line = c.create_unicode_buffer(f'cmd.exe /c "{subprocess.list2cmdline(sys.argv[2:])} > {sys.argv[1]} 2>&1"')
if not kernel.CreateProcessW(None, line, None, None, False, 0x08000000, None, None, c.byref(start), c.byref(made)):
    sys.exit(f"no process: {c.get_last_error()}")
kernel.WaitForSingleObject(made.process, 240000)
print(open(sys.argv[1], encoding="utf8", errors="replace").read())
