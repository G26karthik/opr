"""A whole presenter session in the real application, without the user's screen or devices, and checks of the file.

  python app_presenter.py OUTDIR [--exe EXE] [--keep]

EXE must be built with --features test-devices (built here into CARGO_TARGET_DIR when not given): the camera and
microphone are synthetic. Only the window this script makes is recorded (the settings name it by program and title,
and the app asks rather than record another). The application is driven with messages to its own windows: the
record, pause and camera shortcuts, and mouse messages to the camera bubble. Its windows are kept to one pixel of
the display. Needs numpy and ffmpeg with libvmaf."""
import argparse
import ctypes
import json
import math
import os
import shutil
import subprocess
import sys
import threading
import time
import wave
from ctypes import wintypes as wt
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parent))
import startup as su
from liveproc import press_record, process_usage, require_test_devices

u32, k32, gdi, dwm = su.u32, su.k32, su.gdi, su.dwm
ROOT = Path(__file__).resolve().parents[3]
FFMPEG, FFPROBE = str(su.ffmpeg_dir() / "ffmpeg.exe"), str(su.ffmpeg_dir() / "ffprobe.exe")
W, H, TITLE = 1920, 1080, "opr presenter marker"
CW, CH, RATE, FPS = 1280, 720, 48000, 30
for f, args, res in ((gdi.CreateCompatibleDC, [wt.HDC], wt.HDC), (gdi.SelectObject, [wt.HDC, wt.HANDLE], wt.HANDLE),
                     (gdi.BitBlt, [wt.HDC] + [ctypes.c_int] * 4 + [wt.HDC, ctypes.c_int, ctypes.c_int, wt.DWORD], wt.BOOL),
                     (gdi.CreateDIBSection, [wt.HDC, ctypes.c_void_p, wt.UINT, ctypes.c_void_p, wt.HANDLE, wt.DWORD], wt.HBITMAP),
                     (gdi.CreateFontW, [ctypes.c_int] * 5 + [wt.DWORD] * 8 + [wt.LPCWSTR], wt.HFONT),
                     (gdi.TextOutW, [wt.HDC, ctypes.c_int, ctypes.c_int, wt.LPCWSTR, ctypes.c_int], wt.BOOL),
                     (gdi.SetTextColor, [wt.HDC, wt.DWORD], wt.DWORD), (gdi.SetBkMode, [wt.HDC, ctypes.c_int], ctypes.c_int),
                     (u32.PostMessageW, [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM], wt.BOOL),
                     (u32.SetWindowLongPtrW, [wt.HWND, ctypes.c_int, ctypes.c_ssize_t], ctypes.c_ssize_t),
                     (u32.SetLayeredWindowAttributes, [wt.HWND, wt.DWORD, ctypes.c_ubyte, wt.DWORD], wt.BOOL)):
    f.argtypes, f.restype = args, res


def corner():
    """The last pixel of the display: a window there has one pixel on it."""
    return u32.GetSystemMetrics(0) - 1, u32.GetSystemMetrics(1) - 1


def page(reference):
    """The recorded window: a static page of text with a changing marker strip. Its picture is saved as BGRA."""
    class WC(ctypes.Structure):
        _fields_ = [("style", wt.UINT), ("proc", su.WNDPROC), ("cb", ctypes.c_int), ("wnd", ctypes.c_int), ("inst", wt.HINSTANCE),
                    ("icon", wt.HICON), ("cursor", wt.HANDLE), ("bg", wt.HBRUSH), ("menu", wt.LPCWSTR), ("name", wt.LPCWSTR)]
    u32.SetProcessDPIAware()
    keep = su.WNDPROC(lambda h, m, w, l: 1 if m == 0x14 else u32.DefWindowProcW(h, m, w, l))
    wc = WC(0, keep, 0, 0, k32.GetModuleHandleW(None), None, None, None, None, "opr_presenter_marker")
    u32.RegisterClassW(ctypes.byref(wc))
    x, y = corner()
    # Topmost keeps it composed; alpha 1/255 and click-through keep it unseen.
    hwnd = u32.CreateWindowExW(su.WS_EX_TOPMOST | su.WS_EX_NOACTIVATE | 0x80000 | 0x20, "opr_presenter_marker", TITLE,
                               0x80000000 | 0x10000000, x, y, W, H, None, None, wc.inst, None)
    u32.SetLayeredWindowAttributes(hwnd, 0, 1, 2)
    header = (ctypes.c_uint32 * 11)(40, W, 0x100000000 - H, 1 | 32 << 16)
    bits = ctypes.c_void_p()
    dib = gdi.CreateDIBSection(None, header, 0, ctypes.byref(bits), None, 0)
    mem = gdi.CreateCompatibleDC(None)
    gdi.SelectObject(mem, dib)
    brush = {c: gdi.CreateSolidBrush(c) for c in (0xF8F8F8, 0x302020, 0xFFFFFF, 0x000000)}
    fill = lambda dc, x, y, w, h, c: u32.FillRect(dc, ctypes.byref(wt.RECT(x, y, x + w, y + h)), brush[c])
    fill(mem, 0, 0, W, H, 0xF8F8F8)
    fill(mem, 960, 30, 960, H - 30, 0x302020)
    gdi.SetBkMode(mem, 1)
    text = "fn record(frame: &Frame) -> Result<(), Error> { 0O 1lI 8B 5S rn m ;:., } The quick brown fox jumps over it. "
    y = 40
    for i, size in enumerate([11, 12, 13, 14, 16, 18, 22, 28] * 5):
        if y + size + 6 > H:
            break
        # Antialiased, not ClearType: the same grey edges everywhere.
        font = gdi.CreateFontW(-size, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, "Consolas" if i % 2 else "Segoe UI")
        gdi.SelectObject(mem, font)
        for column, colour in ((16, 0x202020), (976, 0xD8E8E0)):
            gdi.SetTextColor(mem, colour)
            line = f"{size}px  {text[i * 7 % 40:]}{text}"[:int(900 / (size * 0.52))]
            gdi.TextOutW(mem, column, y, line, len(line))
        y += size + 9
    gdi.GdiFlush()
    Path(reference).write_bytes(ctypes.string_at(bits, W * H * 4))
    dc = u32.GetDC(hwnd)
    msg, n = wt.MSG(), 0
    ticks, rate = ctypes.c_longlong(), ctypes.c_longlong()
    k32.QueryPerformanceFrequency(ctypes.byref(rate))
    while True:
        while u32.PeekMessageW(ctypes.byref(msg), None, 0, 0, 1):
            u32.DispatchMessageW(ctypes.byref(msg))
        if n % 30 == 0:
            gdi.BitBlt(dc, 0, 30, W, H - 30, mem, 0, 30, 0x00CC0020)
            u32.SetWindowPos(hwnd, wt.HWND(-1), 0, 0, 0, 0, 0x1 | 0x2 | 0x10)
        # The strip holds the host clock's time of this painting, in ms since its last full 2 s, when the app's
        # synthetic microphone beeps: with it, the age of a recorded picture can be read against the sound.
        k32.QueryPerformanceCounter(ctypes.byref(ticks))
        ms = ticks.value * 1000 // rate.value % 2000
        for k in range(16):
            fill(dc, k * 16, 0, 16, 16, 0xFFFFFF if ms >> k & 1 else 0x000000)
        n += 1
        if n == 2:
            print("ready", flush=True)
        dwm.DwmFlush()


def make_sounds(out):
    speech, system = out / "speech.wav", out / "system.wav"
    script = ("Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer;"
              "$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, 'Sixteen', 'Mono');"
              f"$s.SetOutputToWaveFile('{speech}', $f);"
              "$s.Speak('Welcome. In this short tutorial I will show how the recorder works. First we choose the window, "
              "then we move the camera where it does not cover the text. Pause whenever you need to think.'); $s.Dispose()")
    subprocess.run(["powershell", "-NoProfile", "-Command", script], check=True)
    with wave.open(str(system), "wb") as w:
        w.setparams((1, 2, RATE, 0, "NONE", ""))
        t = np.arange(RATE) / RATE
        w.writeframes((np.sin(2 * np.pi * 220 * t) * 1000).astype("<i2").tobytes())
    return speech, system


def windows_of(pid):
    return [h for h in su.all_windows() if su.pid_of(h) == pid and u32.IsWindowVisible(h)]


def rect_of(h):
    r = wt.RECT()
    u32.GetWindowRect(h, ctypes.byref(r))
    return r.left, r.top, r.right - r.left, r.bottom - r.top


def keep_aside(pid, stop):
    """Moves every window of the application but the bubble, which follows the recorded window, to the last pixel."""
    x, y = corner()
    while not stop.is_set():
        for h in windows_of(pid):
            if su.text_of(u32.GetClassNameW, h) == "OprCameraBubble" or rect_of(h)[:2] == (x, y) or rect_of(h)[0] <= -30000:
                continue
            style = u32.GetWindowLongPtrW(h, -20)
            if not style & 0x80000:
                u32.SetWindowLongPtrW(h, -20, style | 0x80000 | 0x20)
                u32.SetLayeredWindowAttributes(h, 0, 1, 2)
            u32.SetWindowPos(h, None, x, y, 0, 0, 0x1 | 0x4 | 0x10 | 0x4000)
        time.sleep(0.003)


def hotkey(pid, key):
    """The message of Ctrl+Alt+key, as global-hotkey gets it."""
    codes = {"C": 21, "P": 34, "R": 36}  # positions in keyboard_types::Code
    h = su.hotkey_window(pid)
    u32.PostMessageW(h, 0x312, 9 << 16 | codes[key], ord(key) << 16 | 3)


def bubble_of(pid):
    return next((h for h in windows_of(pid) if su.text_of(u32.GetClassNameW, h) == "OprCameraBubble"), None)


def saved_layout(cfg):
    for _ in range(20):
        try:
            return json.loads((cfg / "settings.json").read_text())["layout"]
        except (OSError, ValueError, KeyError):
            time.sleep(0.05)


def geometry(layout):
    """Where the layout puts the bubble in the 1920x1080 picture."""
    h = layout["size"] * H
    w = h * layout["aspect"]
    cx, cy = layout["center"]
    return [round(cx * W - w / 2), round(cy * H - h / 2), round(w), round(h)]


def lparam(x, y):
    return (y & 0xFFFF) << 16 | (x & 0xFFFF)


def drag(pid, centre):
    """Drags the bubble's centre to `centre` (fractions of the recorded window). Returns where its window went."""
    h = bubble_of(pid)
    left, top, w, ht = rect_of(h)
    ox, oy = corner()  # the recorded window's top left
    want = (round(ox + centre[0] * W - w / 2), round(oy + centre[1] * H - ht / 2))
    grab = (w // 2, ht // 2)
    to = (grab[0] + want[0] - left, grab[1] + want[1] - top)
    u32.PostMessageW(h, 0x201, 1, lparam(*grab))
    u32.PostMessageW(h, 0x200, 1, lparam(*to))
    u32.PostMessageW(h, 0x202, 0, lparam(*to))
    time.sleep(0.5)
    got = rect_of(h)
    return {"asked_centre": centre, "window_error_px": [got[0] - want[0], got[1] - want[1]]}


def session(exe, out):
    cfg, rec, ref = out / "cfg", out / "rec", out / "page.bgra"
    cfg.mkdir(parents=True)
    rec.mkdir()
    speech, system = make_sounds(out)
    child = subprocess.Popen([sys.executable, __file__, "--page", str(ref)], stdout=subprocess.PIPE, text=True)
    proc, stop, samples, events = None, threading.Event(), [], []
    try:
        assert child.stdout.readline().strip() == "ready", "no page window"
        app_name = subprocess.run(["powershell", "-NoProfile", "-Command",
                                   f"(Get-Process -Id {child.pid}).MainModule.FileVersionInfo.FileDescription"],
                                  capture_output=True, text=True).stdout.strip() or Path(sys.executable).stem
        layout = {"visible": True, "center": [0.75, 0.7], "size": 0.3, "aspect": CW / CH, "shape": {"Rect": {"radius": 0.0}},
                  "zoom": 1.0, "pan": [0.0, 0.0], "mirror": False, "border": None, "frame": None}
        (cfg / "settings.json").write_text(json.dumps({
            "source": "Window", "window": {"app": app_name, "title": TITLE}, "countdown": False, "cursor": False,
            "camera_on": True, "camera": "opr-test-camera", "microphone_on": True, "microphone": "opr-test-microphone",
            "system_audio": True, "separate_audio": True, "fps": FPS, "folder": str(rec), "layout": layout}))
        env = dict(os.environ, OPR_CONFIG_DIR=str(cfg), OPR_TEST_MICROPHONE_WAV=str(speech), OPR_TEST_SYSTEM_WAV=str(system))
        require_test_devices(exe)
        proc = subprocess.Popen([str(exe)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        threading.Thread(target=keep_aside, args=(proc.pid, stop), daemon=True).start()
        t0, phase = time.perf_counter(), ["launch"]

        def sample():
            while not stop.is_set():
                u = process_usage(proc.pid)
                if u:
                    samples.append((time.perf_counter() - t0, phase[0], u[0], u[1]))
                time.sleep(0.2)
        threading.Thread(target=sample, daemon=True).start()
        while time.perf_counter() - t0 < 20 and not (su.hotkey_window(proc.pid) and windows_of(proc.pid)):
            time.sleep(0.05)
        time.sleep(5)
        phase[0] = "idle"
        time.sleep(2)
        press_record(proc.pid)
        t = time.perf_counter()
        while time.perf_counter() - t < 10 and not any(p.stat().st_size > 1000 for p in rec.glob("*.mp4")):
            time.sleep(0.01)
        assert any(rec.glob("*.mp4")), "the recording did not start"
        start, phase[0] = time.perf_counter(), "recording"

        def at(seconds, what, **extra):
            time.sleep(max(0, start + seconds - time.perf_counter()))
            events.append({"t": time.perf_counter() - start, "what": what, **extra})
            return events[-1]

        def settled(event):
            time.sleep(0.5)
            event["layout"] = saved_layout(cfg)
            h = bubble_of(proc.pid)
            event["window"] = rect_of(h) if h else None

        assert bubble_of(proc.pid), "no camera bubble"
        settled(at(1, "start"))
        e = at(5, "move 1")
        e.update(drag(proc.pid, (0.25, 0.3)))
        settled(e)
        e = at(9, "resize")
        h = bubble_of(proc.pid)
        for _ in range(2):
            u32.PostMessageW(h, 0x20A, 120 << 16, lparam(10, 10))
        settled(e)
        at(13, "pause")
        hotkey(proc.pid, "P")
        at(16, "resume")
        hotkey(proc.pid, "P")
        at(19, "hide")
        hotkey(proc.pid, "C")
        at(23, "show")
        hotkey(proc.pid, "C")
        e = at(27, "move 2")
        e.update(drag(proc.pid, (0.7, 0.55)))
        settled(e)
        at(34, "stop")
        press_record(proc.pid)
        phase[0] = "stop"
        t = time.perf_counter()
        while time.perf_counter() - t < 20 and su.active_of(cfg / "settings.json") is not None:
            time.sleep(0.02)
        stop_ms = (time.perf_counter() - t) * 1000
        time.sleep(3)
        files = list(rec.glob("*.mp4"))
        return files, events, samples, stop_ms
    finally:
        stop.set()
        if proc:
            su.kill(proc)
        child.kill()
        child.wait()


def ffmpeg(*args, data=None):
    r = subprocess.run([FFMPEG, "-v", "error", *map(str, args)], input=data, capture_output=True)
    if r.returncode:
        raise RuntimeError(r.stderr.decode(errors="replace")[-500:])
    return r.stdout


def frames_of(path):
    """The pictures as (luma, u, v), untouched."""
    p = subprocess.Popen([FFMPEG, "-v", "error", "-i", str(path), "-map", "0:v:0", "-fps_mode", "passthrough", "-enc_time_base", "1/90000",
                          "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"], stdout=subprocess.PIPE)
    size = W * H * 3 // 2
    while len(b := p.stdout.read(size)) == size:
        a = np.frombuffer(b, np.uint8)
        yield (a[:W * H].reshape(H, W), a[W * H:W * H * 5 // 4].reshape(H // 2, W // 2),
               a[W * H * 5 // 4:].reshape(H // 2, W // 2))
    p.wait()


def psnr(a, b):
    mse = np.mean((a.astype(np.float64) - b) ** 2)
    return 99.0 if mse == 0 else 10 * math.log10(255 ** 2 / mse)


def ssim(a, b, mask):
    """Mean SSIM of the 8x8 blocks wholly inside `mask`."""
    def blocks(x):
        return x[:H // 8 * 8, :W // 8 * 8].reshape(H // 8, 8, W // 8, 8).swapaxes(1, 2).astype(np.float64)
    x, y, m = blocks(a), blocks(b), blocks(mask).min((2, 3)) > 0
    mx, my = x.mean((2, 3)), y.mean((2, 3))
    vx, vy = x.var((2, 3)), y.var((2, 3))
    cov = (x * y).mean((2, 3)) - mx * my
    s = (2 * mx * my + 6.5025) * (2 * cov + 58.5225) / ((mx ** 2 + my ** 2 + 6.5025) * (vx + vy + 58.5225))
    return float(s[m].mean())


def sample_point(box, sx, sy):
    """Where the source camera's point (sx, sy) lies in the picture."""
    x, y, w, h = box
    return x + int((sx + 0.5) * w / CW), y + int((sy + 0.5) * h / CH)


def rgb_at(frame, x, y, r=4):
    luma, u, v = frame
    l = (float(luma[y - r:y + r, x - r:x + r].mean()) - 16) * 255 / 219
    cb = (float(u[(y - r) // 2:(y + r) // 2, (x - r) // 2:(x + r) // 2].mean()) - 128) * 255 / 224
    cr = (float(v[(y - r) // 2:(y + r) // 2, (x - r) // 2:(x + r) // 2].mean()) - 128) * 255 / 224
    return np.clip([l + 1.5748 * cr, l - 0.1873 * cb - 0.4681 * cr, l + 1.8556 * cb], 0, 255)


def analyse_video(path, ref_file, events):
    ref = np.fromfile(ref_file, np.uint8).reshape(H, W, 4).astype(np.float64)
    ref = np.round(16 + 219 / 255 * (ref[..., 2] * 0.2126 + ref[..., 1] * 0.7152 + ref[..., 0] * 0.0722)).astype(np.uint8)
    pts = [float(x.strip(",")) for x in subprocess.run(
        [FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "csv=p=0", str(path)],
        capture_output=True, text=True, check=True).stdout.split()]
    layouts = [geometry(e["layout"]) for e in events if "layout" in e]
    rows, text, colours, crops = [], [], [], []
    for i, frame in enumerate(frames_of(path)):
        luma = frame[0]
        diff = np.abs(luma.astype(np.int16) - ref) > 24
        diff[:32] = False
        paint = sum(1 << k for k in range(16) if luma[8, 16 * k + 8] > 126)
        row = {"pts": pts[i], "box": None, "n": None, "paint": paint}
        if (diff.sum(0) > 100).any() and (diff.sum(1) > 100).any():
            # 100: the bubble is hundreds of pixels each way; a noisy coded picture differs in scattered ones.
            xs, ys = np.where(diff.sum(0) > 100)[0], np.where(diff.sum(1) > 100)[0]
            seen = [int(xs[0]), int(ys[0]), int(xs[-1] - xs[0] + 1), int(ys[-1] - ys[0] + 1)]
            row["box"] = seen
            box = min(layouts, key=lambda g: sum(abs(a - b) for a, b in zip(g, seen)))
            if max(abs(a - b) for a, b in zip(box, seen)) <= 6:
                row["layout"] = box
                bits = [int(luma[sample_point(box, 460 + 24 * b, 656)[::-1]] > 126) for b in range(16)]
                row["n"] = int("".join(map(str, bits)), 2)
                row["flash"] = bool(luma[sample_point(box, 912, 96)[::-1]] > 126)
                if i % 15 == 0:
                    colours.append([rgb_at(frame, *sample_point(box, 304 + 48 * k + 24, 72)) for k in range(7)])
                    crops.append(i)
        mask = np.ones((H, W), np.uint8)
        mask[:32] = 0
        if row["box"]:
            x, y, w, h = row["box"]
            mask[max(0, y - 8):y + h + 8, max(0, x - 8):x + w + 8] = 0
        keep = mask > 0
        text.append((psnr(luma[keep], ref[keep]), ssim(luma, ref, mask) if i % 30 == 0 else None))
        rows.append(row)
    return rows, text, colours, crops


def camera_quality(path, rows, crops, out):
    """PSNR of bubble pictures against the camera's own, and VMAF over the longest run with one layout."""
    runs, run = [], []
    for i, r in enumerate(rows):
        if r.get("layout") and (not run or r["layout"] == rows[run[0]]["layout"]):
            run.append(i)
        else:
            runs.append(run)
            run = [i] if r.get("layout") else []
    best = max(runs + [run], key=len)[5:95]
    wanted = sorted(set(crops) | set(best))
    dump = out / "camera.nv12"
    env = dict(os.environ, OPR_TEST_DUMP=str(dump), OPR_TEST_FRAMES=",".join(str(rows[i]["n"]) for i in wanted))
    subprocess.run(["cargo", "test", "-q", "-j", "2", "-p", "opr-engine", "--features", "test-devices", "--lib",
                    "dump_pictures", "--", "--ignored"], cwd=ROOT, env=env, check=True, stdout=subprocess.DEVNULL)
    source = np.memmap(dump, np.uint8, "r").reshape(len(wanted), CW * CH * 3 // 2)
    got, want = {}, {}
    for i, frame in enumerate(frames_of(path)):
        if i in wanted:
            x, y, w, h = rows[i]["layout"]
            w, h, x, y = w & ~1, h & ~1, x & ~1, y & ~1
            got[i] = b"".join(p[y // d:(y + h) // d, x // d:(x + w) // d].tobytes() for p, d in zip(frame, (1, 2, 2)))
            want[i] = ffmpeg("-f", "rawvideo", "-pix_fmt", "nv12", "-s", f"{CW}x{CH}", "-i", "-", "-vf",
                             f"scale={w}:{h}:flags=area:in_color_matrix=bt709:out_color_matrix=bt709:in_range=tv:out_range=tv",
                             "-f", "rawvideo", "-pix_fmt", "yuv420p", "-", data=source[wanted.index(i)].tobytes())
    luma = lambda b: np.frombuffer(b, np.uint8)[:len(b) * 2 // 3]
    values = [psnr(luma(got[i]), luma(want[i])) for i in crops if i in got]
    w, h = rows[best[0]]["layout"][2] & ~1, rows[best[0]]["layout"][3] & ~1
    (out / "got.yuv").write_bytes(b"".join(got[i] for i in best))
    (out / "want.yuv").write_bytes(b"".join(want[i] for i in best))
    raw = ["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", f"{w}x{h}", "-r", FPS, "-i"]
    log = subprocess.run([FFMPEG, "-v", "info", *map(str, raw), str(out / "got.yuv"), *map(str, raw), str(out / "want.yuv"),
                          "-lavfi", "libvmaf", "-f", "null", "-"], capture_output=True, text=True).stderr
    vmaf = next((float(x.split()[-1]) for x in log.splitlines() if "VMAF score" in x), None)
    numbers = [r["n"] for r in rows if r.get("n") is not None]
    del source
    for f in ("camera.nv12", "got.yuv", "want.yuv"):
        (out / f).unlink()
    return {"psnr_y_db_median": float(np.median(values)), "psnr_y_db_min": min(values), "vmaf": vmaf, "vmaf_frames": len(best),
            "bubble_size": [w, h],
            "pictures_repeated": sum(a == b for a, b in zip(numbers, numbers[1:])),
            "pictures_skipped": sum(b - a - 1 for a, b in zip(numbers, numbers[1:]) if 1 < b - a < 10), "pairs": len(numbers) - 1}


def track(path, index):
    return np.frombuffer(ffmpeg("-i", path, "-map", f"0:a:{index}", "-ac", "1", "-ar", RATE, "-f", "f32le", "-"), "<f4")


def correlate(x, ref):
    """Where `ref` fits `x` best (offset into `x`), by FFT."""
    n = 1 << (len(x) + len(ref)).bit_length()
    c = np.fft.irfft(np.fft.rfft(x, n) * np.conj(np.fft.rfft(ref, n)), n)[:len(x) - len(ref) + 1]
    return c


def beeps_of(audio):
    """Start times of the 50 ms 1 kHz beeps: a matched filter, both phases."""
    t = np.arange(2400) / RATE
    power = sum(correlate(audio, f(2 * np.pi * 1000 * t)) ** 2 for f in (np.sin, np.cos))
    level = np.sqrt(power) / 1200  # the beep's amplitude where it fits
    out, i = [], 0
    while i < len(level):
        if level[i] > 0.2:
            peak = i + int(np.argmax(level[i:i + 2400]))
            out.append(peak)
            i = peak + RATE
        else:
            i += 1
    return [p / RATE for p in out]


def analyse_audio(mic, speech, beeps):
    with wave.open(str(speech)) as w:
        s = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype(np.float64) / 32768 * 0.5
    loop = np.concatenate([s, s[:RATE * 3]])
    snr = []
    for start in range(RATE, len(mic) - RATE * 3, RATE * 3):
        piece = mic[start:start + RATE * 2].astype(np.float64)
        # Where in the speech loop this piece comes from, then the best gain; the beeps are left out.
        keep = np.ones(len(piece), bool)
        for b in beeps:
            a = int(b * RATE) - start
            keep[max(0, a - 2400):max(0, a + 4800)] = False
        lag = int(np.argmax(correlate(loop, piece * keep)))
        ref = loop[lag:lag + len(piece)][keep]
        got = piece[keep]
        if np.sum(ref ** 2) < 1:
            continue
        gain = np.dot(got, ref) / np.dot(ref, ref)
        snr.append(10 * math.log10(np.sum((gain * ref) ** 2) / np.sum((got - gain * ref) ** 2)))
    return snr


def lip_sync(rows, beeps):
    """Beep time minus flash time, for every flash seen from its first picture."""
    out = []
    for before, r in zip(rows, rows[1:]):
        if r.get("flash") and before.get("flash") is False:
            flash = r["pts"] - (r["n"] % 60) / FPS
            near = min(beeps, key=lambda b: abs(b - flash), default=None)
            if near is not None and abs(near - flash) < 0.5:
                out.append((round(r["pts"], 2), round((near - flash) * 1000, 1), r["n"] % 60))
    return out


def screen_sync(rows, beeps):
    """Beep minus screen, ms, per recorded picture: where sound made when the picture was painted lies in the file,
    minus where the picture lies. Negative: the picture is late."""
    out = []
    for r in rows:
        near = min(beeps, key=lambda b: abs(b - r["pts"]), default=None)
        if near is not None and r["paint"] < 2000:
            out.append((r["pts"], ((near + r["paint"] / 1000 - r["pts"] + 1) % 2 - 1) * 1000))
    return out


def media_foundation(path):
    """Decodes every picture and sound with Windows Media Foundation's source reader; returns the counts."""
    class Guid(ctypes.Structure):
        _fields_ = [("a", ctypes.c_uint32), ("b", ctypes.c_uint16), ("c", ctypes.c_uint16), ("d", ctypes.c_ubyte * 8)]

    def guid(first, tail="0000-0010-8000-00aa00389b71"):
        a, b, c, *d = [first, *tail.split("-")]
        return Guid(a, int(b, 16), int(c, 16), (ctypes.c_ubyte * 8)(*bytes.fromhex("".join(d))))

    def method(obj, index, *types):
        table = ctypes.cast(obj, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
        f = ctypes.WINFUNCTYPE(ctypes.HRESULT, ctypes.c_void_p, *types)(table[index])
        return lambda *a: f(obj, *a)

    mf, rw = ctypes.WinDLL("mfplat"), ctypes.WinDLL("mfreadwrite")
    ctypes.WinDLL("ole32").CoInitializeEx(None, 0)
    mf.MFStartup.argtypes = [wt.DWORD, wt.DWORD]
    assert mf.MFStartup(0x20070, 0) == 0
    reader = ctypes.c_void_p()
    rw.MFCreateSourceReaderFromURL.argtypes = [wt.LPCWSTR, ctypes.c_void_p, ctypes.c_void_p]
    rw.MFCreateSourceReaderFromURL.restype = ctypes.HRESULT
    rw.MFCreateSourceReaderFromURL(str(path), None, ctypes.byref(reader))
    major = Guid(0x48eba18e, 0xf8c9, 0x4687, (ctypes.c_ubyte * 8)(*bytes.fromhex("bf110a74c9f96a8f")))
    subtype = Guid(0xf7e34c9a, 0x42e8, 0x4714, (ctypes.c_ubyte * 8)(*bytes.fromhex("b74bcb29d72c35e5")))
    counts = {}
    # FIRST_VIDEO_STREAM to NV12, FIRST_AUDIO_STREAM to PCM.
    for name, stream, kind, out in (("video_frames", 0xFFFFFFFC, 0x73646976, 0x3231564E), ("audio_samples", 0xFFFFFFFD, 0x73647561, 1)):
        media = ctypes.c_void_p()
        mf.MFCreateMediaType(ctypes.byref(media))
        for key, value in ((major, guid(kind)), (subtype, guid(out))):
            method(media, 24, ctypes.c_void_p, ctypes.c_void_p)(ctypes.byref(key), ctypes.byref(value))
        method(reader, 7, wt.DWORD, ctypes.c_void_p, ctypes.c_void_p)(stream, None, media)
        count, flags = 0, wt.DWORD()
        while True:
            actual, stamp, sample = wt.DWORD(), ctypes.c_longlong(), ctypes.c_void_p()
            method(reader, 9, wt.DWORD, wt.DWORD, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p)(
                stream, 0, ctypes.byref(actual), ctypes.byref(flags), ctypes.byref(stamp), ctypes.byref(sample))
            if sample:
                count += 1
                method(sample, 2)()
            if flags.value & 3:  # error or end of stream
                break
        counts[name] = count
        if flags.value & 1:
            counts[name + "_error"] = True
    return counts


def main(a):
    out = Path(a.out).resolve()
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    exe = a.exe
    if not exe:
        subprocess.run(["cargo", "build", "--release", "-j", "2", "-p", "opr", "--features", "test-devices"], cwd=ROOT, check=True)
        exe = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / "opr.exe"
    u32.SetProcessDPIAware()
    files, events, samples, stop_ms = session(Path(exe).resolve(), out)
    assert len(files) == 1, files
    video = files[0]
    res = {"label": "packaged-equivalent build with test devices (feature test-devices), synthetic content, this laptop",
           "stop_to_saved_ms": round(stop_ms), "events": events}
    probe = json.loads(subprocess.run([FFPROBE, "-v", "error", "-show_format", "-show_streams", "-of", "json", str(video)],
                                      capture_output=True, text=True, check=True).stdout)
    res["duration_s"], res["bytes"] = float(probe["format"]["duration"]), int(probe["format"]["size"])
    res["kbit_s"] = round(res["bytes"] * 8 / res["duration_s"] / 1000)
    res["streams"] = [{k: s.get(k) for k in ("codec_name", "profile", "width", "height", "avg_frame_rate", "nb_frames",
                                             "bit_rate", "duration", "color_space", "color_range", "channels", "tags")}
                      for s in probe["streams"]]
    full = subprocess.run([FFMPEG, "-v", "error", "-i", str(video), "-map", "0", "-f", "null", "-"], capture_output=True, text=True)
    res["ffmpeg_decode_errors"] = full.stderr[-400:] or "none"
    res["media_foundation"] = media_foundation(video)

    rows, text, colours, crops = analyse_video(video, out / "page.bgra", events)
    res["frames"] = len(rows)
    gaps = [b["pts"] - a["pts"] for a, b in zip(rows, rows[1:])]
    res["max_frame_gap_ms"] = round(max(gaps) * 1000)
    res["frame_pairs_under_20ms"] = [[round(rows[i]["pts"], 3), round(g * 1000, 1)] for i, g in enumerate(gaps) if g < 0.02]
    quality = [t[1] for t in text if t[1] is not None]
    res["text"] = {"psnr_y_db_min": min(t[0] for t in text), "psnr_y_db_median": float(np.median([t[0] for t in text])),
                   "ssim_min": min(quality), "ssim_median": float(np.median(quality)), "frames": len(text)}
    ideal = np.array([[191, 191, 191], [191, 191, 0], [0, 191, 191], [0, 191, 0], [191, 0, 191], [191, 0, 0], [0, 0, 191]])
    mean = np.mean(colours, axis=0)
    res["colour_bars"] = {"mean_rgb_error": float(np.abs(mean - ideal).mean()), "max_channel_error": float(np.abs(mean - ideal).max()),
                          "measured": np.round(mean).astype(int).tolist(), "frames": len(colours)}
    # Runs of one bubble position, as the file shows them.
    runs = []
    for r in rows:
        state = "hidden" if r["box"] is None else r.get("layout") or "unmatched"
        if runs and runs[-1][0] == state:
            runs[-1][2], runs[-1][3] = r["pts"], runs[-1][3] + 1
        else:
            runs.append([state, r["pts"], r["pts"], 1])
    res["bubble_in_file"] = [{"box_xywh": s, "from_s": round(b, 2), "to_s": round(c, 2), "frames": n} for s, b, c, n in runs]
    res["seen_box_error_px_max"] = max(max(abs(x - y) for x, y in zip(r["box"], r["layout"])) for r in rows if r.get("layout"))
    res["camera"] = camera_quality(video, rows, crops, out)

    names = [(s.get("tags") or {}).get("handler_name", "") for s in probe["streams"] if s["codec_type"] == "audio"]
    index = next((i for i, n in enumerate(names) if "icrophone" in n), 1)
    mic = track(video, index)
    beeps = beeps_of(mic)
    snr = analyse_audio(mic, out / "speech.wav", beeps)
    res["audio"] = {"tracks": names, "microphone_track": index, "snr_db_median": float(np.median(snr)), "snr_db_min": min(snr),
                    "pieces": len(snr), "beeps": len(beeps)}
    sync = lip_sync(rows, beeps)
    res["lip_sync_ms_beep_minus_flash"] = {"each(pts, ms, frames into flash)": sync, "start": sync[0][1] if sync else None,
                                          "end": sync[-1][1] if sync else None}
    screen = screen_sync(rows, beeps)
    median = lambda rows: round(float(np.median([ms for _, ms in rows])), 1) if rows else None
    res["screen_sync_ms_beep_minus_paint"] = {
        "median": median(screen), "start": median([x for x in screen if x[0] < 6]),
        "end": median([x for x in screen if x[0] > screen[-1][0] - 6])}
    for phase in ("idle", "recording", "stop"):
        s = [x for x in samples if x[1] == phase]
        if len(s) > 1:
            res[f"app_{phase}"] = {"private_mb_max": round(max(x[3] for x in s) / 2 ** 20, 1),
                                   "cpu_percent_of_one_core": round(100 * (s[-1][2] - s[0][2]) / (s[-1][0] - s[0][0]), 1)}
    (out / "result.json").write_text(json.dumps(res, indent=1))
    brief = {k: v for k, v in res.items() if k not in ("events", "bubble_in_file")}
    brief["bubble_runs"] = [r for r in res["bubble_in_file"] if r["frames"] > 2]
    brief["moves"] = [{k: e.get(k) for k in ("what", "window_error_px", "window")} for e in events if "layout" in e]
    print(json.dumps(brief))
    if not a.keep:
        shutil.rmtree(out / "rec")
        (out / "page.bgra").unlink()


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--page":
        page(sys.argv[2])
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--exe")
    ap.add_argument("--keep", action="store_true")
    main(ap.parse_args())
