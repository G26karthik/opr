"""What a recorder costs before it records: size on disk, time until its first window is up, memory while it waits.
Run by .github/workflows/compare.yml on a hosted computer; nothing is recorded.

  python footprint.py out.csv "name=folder|exe|arguments" ...
"""
import csv, ctypes, statistics, subprocess, sys, time
from ctypes import wintypes as wt
from pathlib import Path

import liveproc as lp

LAUNCHES = 8
WAIT = 10.0  # seconds after the first window until its memory counts


def window_up(pids, seen=None):
    """Whether one of the processes shows a window of a size that somebody can use. `seen` collects what there is instead."""
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def look(hwnd, _):
        owner, rect, cloaked = wt.DWORD(), wt.RECT(), wt.DWORD()
        lp.u32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value in pids and lp.u32.IsWindowVisible(hwnd) and not lp.u32.IsIconic(hwnd):
            ctypes.windll.dwmapi.DwmGetWindowAttribute(hwnd, 14, ctypes.byref(cloaked), 4)
            lp.u32.GetWindowRect(hwnd, ctypes.byref(rect))
            if seen is not None:
                title = ctypes.create_unicode_buffer(200)
                lp.u32.GetWindowTextW(hwnd, title, 200)
                seen.append((title.value, rect.right - rect.left, rect.bottom - rect.top, cloaked.value))
            if not cloaked.value and rect.right - rect.left > 250 and rect.bottom - rect.top > 200:
                found.append(hwnd)
        return True

    lp.u32.EnumWindows(look, 0)
    return bool(found)


def launch(exe, args):
    began = time.perf_counter()
    proc = subprocess.Popen([exe, *args], cwd=Path(exe).parent, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        while not window_up(lp.tree(proc.pid)):
            if time.perf_counter() - began > 60:
                seen = []
                window_up(lp.tree(proc.pid), seen)
                raise TimeoutError(f"{exe}: no window after 60 s, status {proc.poll()}, windows {seen}")
            time.sleep(0.005)
        up = time.perf_counter() - began
        time.sleep(WAIT)
        pids = lp.tree(proc.pid)
        usage = [u for u in map(lp.process_usage, pids) if u]
        return up, sum(u[1] for u in usage) / 1e6, len(usage)
    finally:
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], capture_output=True)
        time.sleep(3)


def main():
    out, *apps = sys.argv[1:]
    with open(out, "w", newline="", encoding="utf-8") as f:
        rows = csv.writer(f)
        rows.writerow(["name", "launch", "first_window_s", "idle_private_mb", "processes", "disk_mb", "files"])
        apps = [(name, *rest.split("|")) for name, rest in (a.split("=", 1) for a in apps)]
        disk = {n: [p.stat().st_size for p in Path(folder).rglob("*") if p.is_file()] for n, folder, *_ in apps}
        for i in range(LAUNCHES):  # they take turns
            for name, folder, exe, args in list(apps):
                try:
                    up, mb, count = launch(str(Path(folder) / exe), args.split())
                except TimeoutError as e:
                    print(e, flush=True)
                    apps.remove((name, folder, exe, args))
                    continue
                rows.writerow([name, i + 1, round(up, 3), round(mb, 1), count, round(sum(disk[name]) / 1e6, 1), len(disk[name])])
                f.flush()
    data = list(csv.DictReader(open(out, encoding="utf-8")))
    for name, *_ in apps:
        mine = [r for r in data if r["name"] == name]
        warm = [float(r["first_window_s"]) for r in mine[1:]]
        print(f"{name}: disk {mine[0]['disk_mb']} MB in {mine[0]['files']} files; first start {mine[0]['first_window_s']} s, then median {statistics.median(warm):.2f} s "
              f"({min(warm):.2f} to {max(warm):.2f}); waiting {statistics.median(float(r['idle_private_mb']) for r in mine):.0f} MB in {mine[-1]['processes']} processes")


if __name__ == "__main__":
    main()
