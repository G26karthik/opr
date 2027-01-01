"""Windows process measurements for live.py (stdlib + ctypes): input idle time, process trees,
CPU time / private memory / handles, and GPU engine utilisation through PDH."""
import ctypes
import os
import subprocess
import threading
import time
from ctypes import wintypes as wt
from pathlib import Path

k32 = ctypes.WinDLL("kernel32", use_last_error=True)
u32 = ctypes.WinDLL("user32")
psapi = ctypes.WinDLL("psapi")
pdh = ctypes.WinDLL("pdh")

k32.OpenProcess.restype = wt.HANDLE
k32.GetTickCount.restype = wt.DWORD
PROCESS_QUERY_LIMITED = 0x1000
TH32CS_SNAPPROCESS = 2


def idle_seconds():
    class LII(ctypes.Structure):
        _fields_ = [("cbSize", wt.UINT), ("dwTime", wt.DWORD)]
    info = LII(ctypes.sizeof(LII), 0)
    u32.GetLastInputInfo(ctypes.byref(info))
    return ((k32.GetTickCount() - info.dwTime) & 0xFFFFFFFF) / 1000.0


def on_ci():
    return os.environ.get("GITHUB_ACTIONS") == "true"


def require_test_devices(exe):
    """Ends the script before a build of the application starts that could reach this computer's camera, microphone,
    screen or other programs' windows. A build with the feature test-devices cannot (platform/guard.rs), and carries
    these words; a CI machine has nothing of anybody's. Returns the full path: start that file, so that a bare name is
    never looked up elsewhere and an installed OPR started instead of the file that was checked."""
    exe = Path(exe).resolve()
    if not on_ci() and b"opr-test-sources-only" not in exe.read_bytes():
        raise SystemExit(f"{exe} could open the real camera, microphone and windows: build it with --features test-devices")
    return exe


def require_leave():
    """Ends a script that records the real screen, unless this is nobody's computer or its owner asks for it."""
    if not on_ci() and os.environ.get("OPR_TEST_DEVICES") != "1":
        raise SystemExit("this records the real screen. Only the computer's owner runs it, with OPR_TEST_DEVICES=1")


def program_name(pid, exe):
    """The name the application gives the program of a window: the description in its file, else the file's name."""
    found = subprocess.run(["powershell", "-NoProfile", "-Command", f"(Get-Process -Id {pid}).MainModule.FileVersionInfo.FileDescription"],
                           capture_output=True, text=True).stdout.strip()
    return found or Path(exe).stem


def press_record(pid):
    """Sends the application the message of its record shortcut, Ctrl+Alt+R."""
    hotkey = 9 << 16 | 36  # the identifier global-hotkey gives it: the modifiers Ctrl and Alt, and KeyR
    u32.FindWindowExW.restype = wt.HWND
    u32.FindWindowExW.argtypes = [wt.HWND, wt.HWND, wt.LPCWSTR, wt.LPCWSTR]
    window, owner = None, wt.DWORD()
    while window := u32.FindWindowExW(None, window, "global_hotkey_app", None):
        u32.GetWindowThreadProcessId(wt.HWND(window), ctypes.byref(owner))
        if owner.value == pid:
            u32.PostMessageW(wt.HWND(window), 0x312, hotkey, ord("R") << 16 | 3)  # WM_HOTKEY
            return
    raise RuntimeError("the application has no shortcut window")


def monitor_interface(device=r"\\.\DISPLAY1"):
    """Device interface path of the monitor on a display: the id OBS wants for a Display Capture."""
    class DD(ctypes.Structure):
        _fields_ = [("cb", wt.DWORD), ("DeviceName", ctypes.c_wchar * 32), ("DeviceString", ctypes.c_wchar * 128),
                    ("StateFlags", wt.DWORD), ("DeviceID", ctypes.c_wchar * 128), ("DeviceKey", ctypes.c_wchar * 128)]
    dd = DD()
    dd.cb = ctypes.sizeof(DD)
    if not u32.EnumDisplayDevicesW(device, 0, ctypes.byref(dd), 1):  # 1 = EDD_GET_DEVICE_INTERFACE_NAME
        raise RuntimeError(f"no monitor on {device}")
    return dd.DeviceID


def process_table():
    """pid -> parent pid for every process."""
    class PE(ctypes.Structure):
        _fields_ = [("dwSize", wt.DWORD), ("cntUsage", wt.DWORD), ("th32ProcessID", wt.DWORD),
                    ("th32DefaultHeapID", ctypes.c_size_t), ("th32ModuleID", wt.DWORD), ("cntThreads", wt.DWORD),
                    ("th32ParentProcessID", wt.DWORD), ("pcPriClassBase", wt.LONG), ("dwFlags", wt.DWORD),
                    ("szExeFile", ctypes.c_wchar * 260)]
    k32.CreateToolhelp32Snapshot.restype = wt.HANDLE
    snap = k32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    table, entry = {}, PE()
    entry.dwSize = ctypes.sizeof(PE)
    ok = k32.Process32FirstW(snap, ctypes.byref(entry))
    while ok:
        table[entry.th32ProcessID] = entry.th32ParentProcessID
        ok = k32.Process32NextW(snap, ctypes.byref(entry))
    k32.CloseHandle(snap)
    return table


def created(pid):
    """Creation time of a process in FILETIME ticks, or None when it cannot be opened."""
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED, False, pid)
    if not h:
        return None
    try:
        t = [wt.FILETIME() for _ in range(4)]
        return t[0].dwHighDateTime << 32 | t[0].dwLowDateTime if k32.GetProcessTimes(h, *[ctypes.byref(x) for x in t]) else None
    finally:
        k32.CloseHandle(h)


def tree(root):
    """The process and all its descendants."""
    table = process_table()
    pids, grew = {root}, True
    born = {}
    def child(pid, parent):  # Windows reuses ids: an orphan whose dead parent's id went to the root is not its child
        for p in (pid, parent):
            if p not in born:
                born[p] = created(p)
        return born[pid] is not None and born[parent] is not None and born[pid] >= born[parent]
    while grew:
        grew = False
        for pid, parent in table.items():
            if parent in pids and pid not in pids and child(pid, parent):
                pids.add(pid)
                grew = True
    return pids & set(table) | {root}


def process_usage(pid):
    """(cpu seconds, private bytes, handles) or None when the process is gone."""
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED, False, pid)
    if not h:
        return None
    try:
        t = [wt.FILETIME() for _ in range(4)]
        if not k32.GetProcessTimes(h, *[ctypes.byref(x) for x in t]):
            return None
        ticks = lambda f: (f.dwHighDateTime << 32 | f.dwLowDateTime) / 1e7
        class PMC(ctypes.Structure):
            _fields_ = [("cb", wt.DWORD), ("PageFaultCount", wt.DWORD)] + [(n, ctypes.c_size_t) for n in (
                "PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
                "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage", "PrivateUsage")]
        m = PMC()
        m.cb = ctypes.sizeof(PMC)
        psapi.GetProcessMemoryInfo(h, ctypes.byref(m), m.cb)
        handles = wt.DWORD()
        k32.GetProcessHandleCount(h, ctypes.byref(handles))
        return ticks(t[2]) + ticks(t[3]), m.PrivateUsage, handles.value
    finally:
        k32.CloseHandle(h)


class GpuCounter:
    """\\GPU Engine(*)\\Utilization Percentage: one value per process and engine instance."""

    class _Value(ctypes.Structure):
        _fields_ = [("status", wt.DWORD), ("value", ctypes.c_double)]

    class _Item(ctypes.Structure):
        _fields_ = [("name", wt.LPWSTR), ("status", wt.DWORD), ("value", ctypes.c_double)]

    def __init__(self):
        self.query = ctypes.c_void_p()
        self.counter = ctypes.c_void_p()
        assert pdh.PdhOpenQueryW(None, 0, ctypes.byref(self.query)) == 0
        # A computer without a graphics chip has no such counter.
        self.there = pdh.PdhAddEnglishCounterW(self.query, r"\GPU Engine(*)\Utilization Percentage", 0, ctypes.byref(self.counter)) == 0
        pdh.PdhCollectQueryData(self.query)

    def read(self):
        """[(pid, 'luid_engine-type', percent)] since the previous call."""
        if not self.there:
            return []
        pdh.PdhCollectQueryData(self.query)
        size, count = wt.DWORD(0), wt.DWORD(0)
        pdh.PdhGetFormattedCounterArrayW(self.counter, 0x200, ctypes.byref(size), ctypes.byref(count), None)  # PDH_FMT_DOUBLE
        if not size.value:
            return []
        buf = ctypes.create_string_buffer(size.value)
        if pdh.PdhGetFormattedCounterArrayW(self.counter, 0x200, ctypes.byref(size), ctypes.byref(count), buf) != 0:
            return []
        out = []
        for item in (self._Item * count.value).from_buffer(buf):
            parts = item.name.split("_")  # pid_N_luid_0xH_0xL_phys_P_eng_E_engtype_NAME
            try:
                out.append((int(parts[1]), parts[3] + parts[4] + "_" + "_".join(parts[parts.index("engtype") + 1:]), item.value))
            except (ValueError, IndexError):
                pass
        return out


class Sampler(threading.Thread):
    """Once a second: CPU time, private memory and handles of a process tree, and its GPU engines."""

    def __init__(self):
        super().__init__(daemon=True)
        self.root, self.stop_flag, self.lock = None, threading.Event(), threading.Lock()
        self.cpu = {}  # pid -> latest cpu seconds; exited children keep their last value
        self.rows = []  # (time, total cpu, private bytes, handles, {engine: percent})
        self.gpu = GpuCounter()

    def run(self):
        while not self.stop_flag.is_set():
            self.sample()
            self.stop_flag.wait(1.0)
        self.sample()

    def sample(self):
        with self.lock:
            self._sample()

    def _sample(self):
        pids = tree(self.root) if self.root else set()
        private = handles = 0
        for pid in pids:
            u = process_usage(pid)
            if u:
                self.cpu[pid] = max(self.cpu.get(pid, 0), u[0])
                private += u[1]
                handles += u[2]
        engines = {}
        for pid, engine, percent in self.gpu.read():
            if pid in pids:
                engines[engine] = engines.get(engine, 0) + percent
        self.rows.append((time.perf_counter(), sum(self.cpu.values()), private, handles, engines))

    def finish(self):
        self.stop_flag.set()
        self.join()
        return self.rows
