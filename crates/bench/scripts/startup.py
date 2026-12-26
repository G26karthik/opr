"""Start-up and first-picture latency of opr.exe, stdlib + ctypes (Windows).

  python startup.py launch EXE_A EXE_B --runs 20 --out DIR   launch -> first window, launch -> UI answers, stalls
  python startup.py record EXE_A EXE_B --runs 15 --scenario warm|immediate --out DIR
                                                             Record command -> first picture, from a synthetic window
  python startup.py summary CSV...                           median and p90 per binary and column

"record" only ever captures the window of the "marker" child this script starts (a 640x360 titled popup that
draws a counter in the strip format of crates/bench/src/marker.rs). Before a run the script checks that this window
is the first one the application lists (the application picks the first of its Z-ordered list). Every output
file is decoded for the marker and deleted at once; a run whose frames carry no marker is reported and dropped.
Each row carries the binary's SHA-256, the git commit and a hash of the run configuration; the summary never averages across them.
Every run gets a fresh, empty OPR_CONFIG_DIR. Only processes this script started are stopped, by pid."""
import argparse
import csv
import ctypes
import json
import os
import shutil
import statistics
import subprocess
import sys
import threading
import time
from ctypes import wintypes as wt
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from common import file_sha256, git_rev, identity, script_version
from liveproc import require_test_devices

u32 = ctypes.WinDLL("user32", use_last_error=True)
k32 = ctypes.WinDLL("kernel32", use_last_error=True)
gdi = ctypes.WinDLL("gdi32")
dwm = ctypes.WinDLL("dwmapi")
LRESULT = ctypes.c_ssize_t
ENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
WNDPROC = ctypes.WINFUNCTYPE(LRESULT, wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM)
u32.EnumWindows.argtypes = [ENUMPROC, wt.LPARAM]
u32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
u32.IsWindowVisible.argtypes = [wt.HWND]
u32.GetWindowTextW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
u32.GetClassNameW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
u32.GetWindowLongPtrW.argtypes = [wt.HWND, ctypes.c_int]
u32.GetWindowLongPtrW.restype = ctypes.c_ssize_t
u32.GetWindowRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
u32.SendMessageTimeoutW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM, wt.UINT, wt.UINT, ctypes.POINTER(ctypes.c_size_t)]
u32.SendMessageTimeoutW.restype = LRESULT
u32.DefWindowProcW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.DefWindowProcW.restype = LRESULT
u32.CreateWindowExW.argtypes = [wt.DWORD, wt.LPCWSTR, wt.LPCWSTR, wt.DWORD, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                wt.HWND, wt.HMENU, wt.HINSTANCE, wt.LPVOID]
u32.CreateWindowExW.restype = wt.HWND
u32.GetDC.argtypes = [wt.HWND]
u32.GetDC.restype = wt.HDC
u32.FillRect.argtypes = [wt.HDC, ctypes.POINTER(wt.RECT), wt.HBRUSH]
u32.PeekMessageW.argtypes = [ctypes.POINTER(wt.MSG), wt.HWND, wt.UINT, wt.UINT, wt.UINT]
u32.DispatchMessageW.argtypes = [ctypes.POINTER(wt.MSG)]
u32.SetWindowPos.argtypes = [wt.HWND, wt.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wt.UINT]
u32.FindWindowExW.restype = wt.HWND
u32.FindWindowExW.argtypes = [wt.HWND, wt.HWND, wt.LPCWSTR, wt.LPCWSTR]
gdi.CreateSolidBrush.argtypes = [wt.DWORD]
gdi.CreateSolidBrush.restype = wt.HBRUSH
k32.GetModuleHandleW.restype = wt.HMODULE
u32.WaitForInputIdle.argtypes = [wt.HANDLE, wt.DWORD]
u32.WaitForInputIdle.restype = wt.DWORD

WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_NOACTIVATE = 0x80, 0x8, 0x08000000
CELL, CELLS = 16, 22
MARKER_W, MARKER_H, MARKER_TITLE = 640, 360, "opr startup marker"


def now():
    return time.perf_counter()


def all_windows():
    out = []
    def collect(hwnd, _):
        out.append(hwnd)
        return True
    u32.EnumWindows(ENUMPROC(collect), 0)
    return out


def pid_of(hwnd):
    p = wt.DWORD()
    u32.GetWindowThreadProcessId(hwnd, ctypes.byref(p))
    return p.value


def text_of(fn, hwnd):
    b = ctypes.create_unicode_buffer(512)
    fn(hwnd, b, 512)
    return b.value


def first_listed(own_pid):
    """The window the application lists first: its filter in crates/engine/src/platform/windows/sources.rs."""
    for h in all_windows():
        cloaked = ctypes.c_uint(0)
        dwm.DwmGetWindowAttribute(wt.HWND(h), 14, ctypes.byref(cloaked), 4)
        r = wt.RECT()
        u32.GetWindowRect(h, ctypes.byref(r))
        if (pid_of(h) == own_pid or cloaked.value or u32.GetWindowLongPtrW(h, -20) & WS_EX_TOOLWINDOW
                or not text_of(u32.GetWindowTextW, h) or text_of(u32.GetClassNameW, h) == "Progman"
                or not u32.IsWindowVisible(h) or r.right <= r.left or r.bottom <= r.top):
            continue
        return h


def hotkey_window(pid):
    h = None
    while h := u32.FindWindowExW(None, h, "global_hotkey_app", None):
        if pid_of(h) == pid:
            return h


def visible_window(pid):
    """The application's visible, titled window (not winit's 14 px event window that shows first)."""
    for h in all_windows():
        if u32.IsWindowVisible(h) and pid_of(h) == pid and text_of(u32.GetWindowTextW, h):
            return h


def ping(hwnd, timeout=3000):
    """One WM_NULL round trip in ms, or None when the window did not answer."""
    t = now()
    out = ctypes.c_size_t()
    ok = u32.SendMessageTimeoutW(hwnd, 0, 0, 0, 2, timeout, ctypes.byref(out))  # SMTO_ABORTIFHUNG
    return (now() - t) * 1000 if ok else None


def start(exe, cfg):
    require_test_devices(exe)
    cfg.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, OPR_CONFIG_DIR=str(cfg))
    t0 = now()
    proc = subprocess.Popen([str(exe)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return proc, t0


def kill(proc):
    subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], capture_output=True)  # only our own pid
    proc.wait()


def one_launch(exe, cfg):
    proc, t0 = start(exe, cfg)
    r = {"idle_ms": None, "idle_rc": None}
    def idle():
        r["idle_rc"] = u32.WaitForInputIdle(wt.HANDLE(int(proc._handle)), 15000)
        r["idle_ms"] = (now() - t0) * 1000
    threading.Thread(target=idle, daemon=True).start()
    visible = resp = hot = hwnd = None
    while now() - t0 < 15 and proc.poll() is None and (resp is None or hot is None):
        if hot is None and hotkey_window(proc.pid):
            hot = now()
        if hwnd is None:
            hwnd = visible_window(proc.pid)
            if hwnd:
                visible = now()
        if hwnd and ping(hwnd) is not None:
            resp = now()
    stalls = []  # round trips after the first answer: a UI thread busy with something long shows here
    end = now() + 1.5
    while hwnd and resp and now() < end:
        if (rt := ping(hwnd)) is not None:
            stalls.append(rt)
        time.sleep(0.002)
    row = {"visible_ms": (visible - t0) * 1000 if visible else None, "answer_ms": (resp - t0) * 1000 if resp else None,
           "hotkey_ms": (hot - t0) * 1000 if hot else None,
           "max_rt_after_ms": max(stalls) if stalls else None, "pings": len(stalls), "idle_ms": r["idle_ms"], "idle_rc": r["idle_rc"]}
    kill(proc)
    return row


def decode_word(luma, width, y0=0):
    """The counter of a marker strip in 8-bit luma, or None when the guard or the check bits are wrong."""
    bits = 0
    for k in range(CELLS):
        s = 0
        for dy in range(4, 12):
            row = (y0 + dy) * width + k * CELL + 4
            s += sum(luma[row:row + 8])
        bits = bits << 1 | (s / 64 >= 126)
    n, check = bits >> 4 & 0xFFFF, bits & 0xF
    if bits >> 20 != 0b10 or check != (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF:
        return None
    return n


def marker_child(log):
    """A 640x360 topmost titled popup that paints a new counter after every compositor pass."""
    class WC(ctypes.Structure):
        _fields_ = [("style", wt.UINT), ("proc", WNDPROC), ("cb", ctypes.c_int), ("wnd", ctypes.c_int), ("inst", wt.HINSTANCE),
                    ("icon", wt.HICON), ("cursor", wt.HANDLE), ("bg", wt.HBRUSH), ("menu", wt.LPCWSTR), ("name", wt.LPCWSTR)]
    u32.SetProcessDPIAware()  # else the capture is scaled by the display scale and the cells are not 16 px
    keep = WNDPROC(lambda h, m, w, l: 1 if m == 0x14 else u32.DefWindowProcW(h, m, w, l))  # WM_ERASEBKGND: nothing
    wc = WC(0, keep, 0, 0, k32.GetModuleHandleW(None), None, None, None, None, "opr_startup_marker")
    u32.RegisterClassW(ctypes.byref(wc))
    hwnd = u32.CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE, "opr_startup_marker", MARKER_TITLE, 0x80000000 | 0x10000000,
                               80, 80, MARKER_W, MARKER_H, None, None, wc.inst, None)  # WS_POPUP | WS_VISIBLE
    white, black, grey = gdi.CreateSolidBrush(0xFFFFFF), gdi.CreateSolidBrush(0), gdi.CreateSolidBrush(0x606060)
    dc = u32.GetDC(hwnd)
    fill = lambda x, y, w, h, b: u32.FillRect(dc, ctypes.byref(wt.RECT(x, y, x + w, y + h)), b)
    fill(0, 0, MARKER_W, MARKER_H, grey)
    msg, n = wt.MSG(), 0
    with open(log, "w", buffering=1) as f:
        while True:
            while u32.PeekMessageW(ctypes.byref(msg), None, 0, 0, 1):
                u32.DispatchMessageW(ctypes.byref(msg))
            n = n % 0xFFFF + 1
            word = 0b10 << 20 | n << 4 | (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF
            for k in range(CELLS):
                fill(k * CELL, 0, CELL, CELL, white if word >> (CELLS - 1 - k) & 1 else black)
            f.write(f"{n} {time.perf_counter_ns()}\n")
            if n == 1:
                print("ready", flush=True)
            if n % 20 == 0:  # stay the first window of the application's list
                u32.SetWindowPos(hwnd, wt.HWND(-1), 0, 0, 0, 0, 0x1 | 0x2 | 0x10)  # NOSIZE | NOMOVE | NOACTIVATE
            dwm.DwmFlush()


def ffmpeg_dir():
    return Path(os.environ.get("FFMPEG", r"C:\ffmpeg\bin\ffmpeg.exe")).parent


def first_marker(mp4):
    """[(frame index, pts seconds, counter or None)] for the frames of a recording."""
    d = ffmpeg_dir()
    pts = subprocess.run([str(d / "ffprobe.exe"), "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time",
                          "-of", "csv=p=0", str(mp4)], capture_output=True, text=True).stdout.split()
    raw = subprocess.run([str(d / "ffmpeg.exe"), "-v", "error", "-i", str(mp4), "-vf", f"crop={CELLS * CELL}:{CELL}:0:0",
                          "-f", "rawvideo", "-pix_fmt", "gray", "-"], capture_output=True).stdout
    size = CELLS * CELL * CELL
    return [(i, float(pts[i]) if i < len(pts) else None, decode_word(raw[i * size:(i + 1) * size], CELLS * CELL))
            for i in range(len(raw) // size)]


def active_of(settings):
    try:
        return json.loads(settings.read_text()).get("active")
    except (OSError, ValueError):  # caught mid-write
        return "unreadable"


def one_record(exe, run, immediate):
    from liveproc import press_record
    cfg, out = run / "cfg", run / "out"
    out.mkdir(parents=True)
    cfg.mkdir()
    (cfg / "settings.json").write_text(json.dumps({
        "source": "Window", "countdown": False, "cursor": False, "camera_on": False, "microphone_on": False,
        "system_audio": False, "fps": 30, "folder": str(out)}))
    log = run / "marker.log"
    marker = subprocess.Popen([sys.executable, __file__, "marker", str(log)], stdout=subprocess.PIPE, text=True)
    proc = None
    try:
        if marker.stdout.readline().strip() != "ready":
            return {"error": "marker window did not start"}
        mh = next((h for h in all_windows() if pid_of(h) == marker.pid and u32.IsWindowVisible(h)), None)
        proc, t0 = start(exe, cfg)
        visible = hot = None
        while now() - t0 < 20 and not (hot and visible):
            hot = hot or (now() if hotkey_window(proc.pid) else None)
            if visible is None and visible_window(proc.pid):
                visible = now()
        if not (hot and visible):
            return {"error": "no window or shortcut window"}
        if not immediate:
            time.sleep(4)  # idle: the device lists and the AV1 probe are long done
        if mh is None or first_listed(proc.pid) != mh:
            return {"error": "the marker is not the first listed window: nothing recorded"}
        t_cmd, presses = now(), 1
        press_record(proc.pid)
        t_file = t_data = None
        while now() - t_cmd < 12:
            files = sorted(out.glob("*.mp4"), key=lambda p: p.stat().st_mtime)
            if files and t_file is None:
                t_file = now()
            if files and files[-1].stat().st_size > 1000:
                t_data = now()
                break
            if t_file is None and presses == 1 and now() - t_cmd > 1.5:  # the window list was not there yet
                if first_listed(proc.pid) != mh:
                    return {"error": "the marker is not the first listed window: nothing recorded"}
                presses += 1
                press_record(proc.pid)
            time.sleep(0.002)
        if t_data is None:
            return {"error": "no recording started", "presses": presses}
        time.sleep(2.0)
        press_record(proc.pid)
        deadline = now() + 15
        while now() < deadline:  # finished: the marker for a crash repair is gone
            if active_of(cfg / "settings.json") is None and now() - t_data > 2.5:
                break
            time.sleep(0.05)
        files = sorted(out.glob("*.mp4"), key=lambda p: p.stat().st_mtime)
        if not files:
            return {"error": "no output file"}
        frames = first_marker(files[-1])
        paints = {}
        for line in log.read_text().splitlines():
            n, ns = line.split()
            paints.setdefault(int(n), int(ns))
        decoded = [(i, p, n) for i, p, n in frames if n is not None and n in paints]
        if not decoded:
            return {"error": "no marker in the frames: not the synthetic window", "frames": len(frames)}
        i, p, n = decoded[0]
        t_paint = paints[n] / 1e9
        starts = sorted(paints[m] / 1e9 - q for _, q, m in decoded if q is not None)
        return {"error": "", "presses": presses, "visible_ms": (visible - t0) * 1000, "hotkey_ms": (hot - t0) * 1000,
                "cmd_after_launch_ms": (t_cmd - t0) * 1000, "cmd_to_file_ms": (t_file - t_cmd) * 1000,
                "cmd_to_data_ms": (t_data - t_cmd) * 1000, "cmd_to_first_picture_ms": (t_paint - t_cmd) * 1000,
                "launch_to_first_picture_ms": (t_paint - t0) * 1000,
                "cmd_to_pts0_ms": (statistics.median(starts) - t_cmd) * 1000, "first_decodable_frame": i,
                "first_pts_s": p, "frames": len(frames), "decodable": len(decoded)}
    finally:
        if proc:
            kill(proc)
        marker.kill()
        marker.wait()
        shutil.rmtree(run, ignore_errors=True)  # the recording is never kept


def pct(xs, q):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, round(q * (len(xs) - 1)))]


def selftest():
    rows = [dict(exe="release/opr.exe", identity=i, recorder_sha256=i * 8, visible_ms=v) for i, v in (("a", 1), ("b", 3), ("a", 1))]
    got = {k: len(v) for k, v in by_build(rows).items()}
    assert sorted(got.values()) == [1, 2] and all("bin " in k for k in got), got  # two builds at the same path stay apart
    assert list(by_build([{"exe": "old/opr.exe"}])) == ["old/opr.exe"]
    print("selftest ok")


def by_build(rows):
    """Rows per binary and run identity, labelled: two builds at the same path are never averaged."""
    groups = {}
    for r in rows:
        tag = f" [bin {r['recorder_sha256'][:12]}, run {r['identity'][:8]}]" if r.get("identity") else ""
        groups.setdefault(r["exe"] + tag, []).append(r)
    return groups


def summary(path):
    rows = list(csv.DictReader(open(path)))
    print(f"{path}: {len(rows)} rows")
    for build, mine in sorted(by_build(rows).items()):
        print(f"  {build}: {len(mine)} runs, {sum(bool(r.get('error')) for r in mine)} failed")
        for col in mine[0]:
            if not col.endswith(("_ms", "_s")) and col != "presses":
                continue
            xs = [float(r[col]) for r in mine if r[col] not in ("", "None")]
            if xs:
                print(f"    {col:28} n={len(xs):2} median={statistics.median(xs):8.1f} p90={pct(xs, .9):8.1f} min={min(xs):8.1f} max={max(xs):8.1f}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["launch", "record", "summary", "marker", "selftest"])
    ap.add_argument("args", nargs="*")
    ap.add_argument("--runs", type=int, default=15)
    ap.add_argument("--scenario", default="warm")
    ap.add_argument("--out", default=".")
    a = ap.parse_args()
    if a.mode == "selftest":
        return selftest()
    if a.mode == "marker":
        return marker_child(a.args[0])
    if a.mode == "summary":
        return [summary(p) for p in a.args]
    exes = [Path(p) for p in a.args]
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    name = "launch" if a.mode == "launch" else a.scenario
    config = dict(mode=name, runs=a.runs, script=script_version(__file__, Path(__file__).parent / "liveproc.py"))
    rev = git_rev()
    idents = {exe: identity(file_sha256(exe), "", rev, config) for exe in exes}  # a CSV is written whole, never resumed
    rows = []
    for i in range(a.runs):
        for exe in (exes if i % 2 == 0 else exes[::-1]):  # alternate who goes first
            run = out / "runs" / f"{name}-{exe.parent.name}-{i}"
            shutil.rmtree(run, ignore_errors=True)
            row = one_launch(exe, run / "cfg") if a.mode == "launch" else one_record(exe, run, a.scenario == "immediate")
            if a.mode == "launch":
                shutil.rmtree(run, ignore_errors=True)
            rows.append({"exe": f"{exe.parent.name}/{exe.name}", "run": i, **row, **idents[exe]})
            print(rows[-1], flush=True)
            time.sleep(1.0)
    keys = list(dict.fromkeys(k for r in rows for k in r))
    path = out / f"{name}.csv"
    with open(path, "w", newline="") as f:
        w = csv.DictWriter(f, keys)
        w.writeheader()
        w.writerows(rows)
    summary(path)


if __name__ == "__main__":
    main()
