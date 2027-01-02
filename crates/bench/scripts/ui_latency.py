#!/usr/bin/env python3
"""How long the interface takes to answer on Linux: input to changed screen, and the UI thread's processor time.

Runs the real application (built with `--features test-devices`) on an X server of its own (Xvfb with openbox) and
never on a real screen. Input goes in through XTest; the answer is the first XDamage of the screen. Builds named
with --bin take turns, so that a slower or faster moment of the computer reaches all of them.

    python3 ui_latency.py --bin z=/path/opr --bin s=/path/opr --rounds 8 --out ui.csv

The area selector needs a picture of the display, which a test-devices build refuses: to measure it, build with
`screenshot` in platform/test_devices.rs returning a made-up picture. Without that those lines are left out.
Needs Xvfb, openbox, xdotool, libXtst, libXdamage and libXcomposite; recording needs an H.264 library as for any user.
"""

import argparse, csv, ctypes, json, os, pathlib, select, shutil, signal, statistics, subprocess, sys, tempfile, time
from ctypes import c_char_p, c_int, c_long, c_short, c_uint, c_ulong, c_ushort, c_void_p

SCREEN = (1920, 1080)  # logical; the X screen is this times the scale


class Rect(ctypes.Structure):
    _fields_ = [("x", c_short), ("y", c_short), ("w", c_ushort), ("h", c_ushort)]


class DamageEvent(ctypes.Structure):
    _fields_ = [("type", c_int), ("serial", c_ulong), ("send_event", c_int), ("display", c_void_p),
                ("drawable", c_ulong), ("damage", c_ulong), ("level", c_int), ("more", c_int),
                ("timestamp", c_ulong), ("area", Rect), ("geometry", Rect)]


class ClassHint(ctypes.Structure):
    _fields_ = [("name", c_char_p), ("cls", c_char_p)]


class X:
    def __init__(self, name):
        def lib(so, **signatures):
            handle = ctypes.CDLL(so)
            for function, (result, *arguments) in signatures.items():
                f = getattr(handle, function)
                f.restype, f.argtypes = result, arguments
            return handle

        self.x = lib("libX11.so.6", XOpenDisplay=(c_void_p, c_char_p), XDefaultRootWindow=(c_ulong, c_void_p),
                     XPending=(c_int, c_void_p), XNextEvent=(c_int, c_void_p, c_void_p),
                     XConnectionNumber=(c_int, c_void_p), XFlush=(c_int, c_void_p), XSync=(c_int, c_void_p, c_int),
                     XCreateSimpleWindow=(c_ulong, c_void_p, c_ulong, c_int, c_int, c_uint, c_uint, c_uint, c_ulong, c_ulong),
                     XSetClassHint=(c_int, c_void_p, c_ulong, c_void_p), XStoreName=(c_int, c_void_p, c_ulong, c_char_p),
                     XMapWindow=(c_int, c_void_p, c_ulong), XLowerWindow=(c_int, c_void_p, c_ulong),
                     XTranslateCoordinates=(c_int, c_void_p, c_ulong, c_ulong, c_int, c_int, c_void_p, c_void_p, c_void_p),
                     XInternAtom=(c_ulong, c_void_p, c_char_p, c_int),
                     XSetSelectionOwner=(c_int, c_void_p, c_ulong, c_ulong, c_ulong),
                     XStringToKeysym=(c_ulong, c_char_p), XKeysymToKeycode=(ctypes.c_ubyte, c_void_p, c_ulong))
        self.t = lib("libXtst.so.6", XTestFakeMotionEvent=(c_int, c_void_p, c_int, c_int, c_int, c_ulong),
                     XTestFakeButtonEvent=(c_int, c_void_p, c_uint, c_int, c_ulong),
                     XTestFakeKeyEvent=(c_int, c_void_p, c_uint, c_int, c_ulong))
        d = lib("libXdamage.so.1", XDamageQueryExtension=(c_int, c_void_p, c_void_p, c_void_p),
                XDamageCreate=(c_ulong, c_void_p, c_ulong, c_int))
        self.name = name
        self.d = self.x.XOpenDisplay(name.encode())
        assert self.d, f"no X server at {name}"
        base, error = c_int(), c_int()
        assert d.XDamageQueryExtension(self.d, ctypes.byref(base), ctypes.byref(error)), "no DAMAGE extension"
        self.damage_event = base.value
        self.root = self.x.XDefaultRootWindow(self.d)
        d.XDamageCreate(self.d, self.root, 0)  # every rectangle drawn
        self.fd = self.x.XConnectionNumber(self.d)
        self.event = ctypes.create_string_buffer(192)

    def composite(self):
        """Makes this the compositing manager, as every current desktop has one: without it the window picker has
        no pictures of windows."""
        c = ctypes.CDLL("libXcomposite.so.1")
        c.XCompositeRedirectSubwindows.argtypes = [c_void_p, c_ulong, c_int]
        c.XCompositeRedirectSubwindows(self.d, self.root, 0)  # automatic: the server still paints the screen
        owner = self.x.XCreateSimpleWindow(self.d, self.root, 0, 0, 1, 1, 0, 0, 0)
        self.x.XSetSelectionOwner(self.d, self.x.XInternAtom(self.d, b"_NET_WM_CM_S0", 0), owner, 0)
        self.x.XSync(self.d, 0)

    def damage(self, timeout):
        """The rectangles drawn since the last call, waiting at most `timeout` seconds for the first."""
        if not self.x.XPending(self.d):
            select.select([self.fd], [], [], max(timeout, 0))
        out = []
        while self.x.XPending(self.d):
            self.x.XNextEvent(self.d, self.event)
            e = DamageEvent.from_buffer(self.event)
            if e.type == self.damage_event:
                out.append((e.area.x, e.area.y, e.area.w, e.area.h))
        return out

    def quiet(self, still=0.4, limit=10):
        end, last = time.monotonic() + limit, time.monotonic()
        while (now := time.monotonic()) - last < still and now < end:
            if self.damage(still - (now - last)):
                last = time.monotonic()

    def move(self, x, y):
        self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0)
        self.x.XFlush(self.d)

    def button(self, down):
        self.t.XTestFakeButtonEvent(self.d, 1, down, 0)
        self.x.XFlush(self.d)

    def key(self, name):
        code = self.x.XKeysymToKeycode(self.d, self.x.XStringToKeysym(name.encode()))
        for down in (1, 0):
            self.t.XTestFakeKeyEvent(self.d, code, down, 0)
        self.x.XFlush(self.d)

    def window(self, title, app):
        """A window of this script's, of a class the test build may picture and record (platform/guard.rs)."""
        w = self.x.XCreateSimpleWindow(self.d, self.root, 40, 40, 800, 500, 0, 0, 0x336699)
        self.x.XSetClassHint(self.d, w, ctypes.byref(ClassHint(app.encode(), app.encode())))
        self.x.XStoreName(self.d, w, title.encode())
        self.x.XMapWindow(self.d, w)
        self.x.XSync(self.d, 0)


def geometry(x, title, limit=20):
    """Position and size of the visible window with this title."""
    end = time.monotonic() + limit
    while time.monotonic() < end:
        found = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", f"^{title}$"], capture_output=True, text=True,
                               env=dict(os.environ, DISPLAY=x.name)).stdout.split()
        if found:
            out = subprocess.run(["xdotool", "getwindowgeometry", "--shell", found[-1]], capture_output=True, text=True,
                                 env=dict(os.environ, DISPLAY=x.name)).stdout
            g = dict(line.split("=") for line in out.split())
            # xdotool's X and Y are wrong under a window manager that frames windows: ask the server.
            left, top, child = c_int(), c_int(), c_ulong()
            x.x.XTranslateCoordinates(x.d, int(found[-1]), x.root, 0, 0, ctypes.byref(left), ctypes.byref(top),
                                      ctypes.byref(child))
            return left.value, top.value, int(g["WIDTH"]), int(g["HEIGHT"])
        time.sleep(0.05)
    raise RuntimeError(f"no window '{title}'")


def cpu_ms(pid):
    """Processor time of the main thread, which lays out and draws."""
    return int(pathlib.Path(f"/proc/{pid}/task/{pid}/schedstat").read_text().split()[0]) / 1e6


def answer(x, pid, action, accept=lambda r: True, still=0.3, limit=5.0):
    """(ms to the first accepted drawing, ms to the last one before `still` seconds without, UI thread ms)."""
    x.damage(0)
    c0, t0 = cpu_ms(pid), time.monotonic()
    action()
    first = last = None
    while True:
        now = time.monotonic()
        if last is not None and now - last >= still or now - t0 >= limit:
            break
        rects = x.damage(0.02 if first is None else still)
        if any(map(accept, rects)):
            last = time.monotonic()
            first = first or last
    if first is None:
        return None
    return (first - t0) * 1000, (last - t0) * 1000, cpu_ms(pid) - c0


def inside(region):
    ax, ay, aw, ah = region
    return lambda r: r[0] < ax + aw and ax < r[0] + r[2] and r[1] < ay + ah and ay < r[1] + r[3]


class Run:
    def __init__(self, x, exe, scale, settings, record):
        patience = 3 if settings["camera_on"] else 30  # camera pictures never stop
        self.x, self.s, self.record = x, scale, record
        self.dir = pathlib.Path(tempfile.mkdtemp(prefix="opr-ui-"))
        (self.dir / "settings.json").write_text(json.dumps(dict(settings, folder=str(self.dir / "out"))))
        env = dict(os.environ, DISPLAY=x.name, OPR_CONFIG_DIR=str(self.dir), SLINT_SCALE_FACTOR=str(scale))
        env.pop("WAYLAND_DISPLAY", None)
        x.move(SCREEN[0] * scale - 5, SCREEN[1] * scale - 5)
        x.quiet()
        log = (self.dir / "log").open("w")
        x.damage(0)
        t0 = time.monotonic()
        self.p = subprocess.Popen([exe], env=env, stdout=subprocess.DEVNULL, stderr=log)
        first = last = None
        while time.monotonic() - t0 < patience and (last is None or time.monotonic() - last < 0.8):
            if x.damage(0.05):
                last = time.monotonic()
                first = first or last
        if last is None:
            raise RuntimeError("no window: " + (self.dir / "log").read_text())
        record("window opens", (first - t0) * 1000, (last - t0) * 1000, cpu_ms(self.p.pid))
        self.main = geometry(x, "OPR")

    def close(self):
        self.p.send_signal(signal.SIGTERM)
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        shutil.rmtree(self.dir, ignore_errors=True)

    def at(self, lx, ly, window=None):
        """Screen pixels of a point given in the window's logical pixels."""
        wx, wy = (window or self.main)[:2]
        return wx + lx * self.s, wy + ly * self.s

    def measure(self, name, action, **kw):
        got = answer(self.x, self.p.pid, action, **kw)
        if got is None:
            print(f"  no answer: {name}", file=sys.stderr)
        elif name:
            self.record(name, *got)
        return got

    def click(self, name, point, **kw):
        """Time from the release of a click; the pointer is there and its hover drawn before."""
        self.x.move(*point)
        self.x.quiet(0.25, 2)

        def press():
            self.x.button(1)
            self.x.button(0)
        return self.measure(name, press, **kw)

    def hover(self, name, point, away, times=10, **kw):
        self.x.move(*away)
        self.x.quiet(0.25, 2)
        for i in range(times * 2):
            self.measure(name, lambda: self.x.move(*(away if i % 2 else point)), still=0.15, **kw)


def pages(run):
    x, at = run.x, run.at
    away = (SCREEN[0] * run.s - 5, SCREEN[1] * run.s - 5)
    run.hover("hover a button", at(*AT["record"]), away)
    for _ in range(4):
        run.click("open settings", at(*AT["gear"]))
        run.click("back to home", at(*AT["back"]))
    for _ in range(4):
        run.click("open window picker", at(*AT["chooser"]))
        run.hover("hover a picker card", at(*AT["card"]), at(*AT["beside"]), times=3)
        x.key("Escape")
        x.quiet(0.5, 5)

    # The area selector: a window over the whole display.
    for _ in range(2):
        opened = run.click("open area selector", at(*AT["area_tab"]), still=1.0, limit=8)
        try:
            geometry(x, "OPR area", limit=3)
        except RuntimeError:
            break  # a test-devices build without made-up screen pictures
        s = run.s
        x.move(300 * s, 300 * s)
        x.quiet()
        x.button(1)
        x.quiet()
        for i in range(1, 31):
            run.measure("drag the crop area", lambda: x.move((300 + 25 * i) * s, (300 + 14 * i) * s), still=0.1)
        x.button(0)
        x.quiet()
        x.key("Escape")
        x.quiet(0.8, 8)
        run.main = geometry(x, "OPR")
        run.click("", at(*AT["window_tab"]))
        x.quiet(1.0, 5)

    # Record the script's window: the countdown, then the recording bar.
    # The first drawing of the toolbar, wherever the window manager first puts it: nothing else is drawn 76 high.
    run.click("start countdown", at(*AT["record"]), accept=lambda r: r[3] == 76 * run.s, still=0.1)
    time.sleep(5)  # the window manager may first put the toolbar elsewhere
    bar = geometry(x, "OPR recording controls")
    pause = at(*AT["pause"], window=bar)
    around = (pause[0] - 20 * run.s, pause[1] - 20 * run.s, 40 * run.s, 40 * run.s)
    run.hover("hover the recording bar", pause, away, accept=inside(around))
    # While paused the word "Paused" is shown, and the buttons stand 56 further right.
    for i in range(8):
        px, py = pause[0] + 56 * run.s * (i % 2), pause[1]
        run.click("pause or resume", (px, py), still=0.1,
                  accept=inside((px - 20 * run.s, py - 20 * run.s, 40 * run.s, 40 * run.s)))
        time.sleep(0.2)
    x.move(*at(*AT["stop"], window=bar))
    x.button(1)
    x.button(0)
    time.sleep(2)  # the file is written; the result page may go on drawing


def bubble(run):
    """Dragging the camera: its picture is redrawn 30 times a second, so the answer is the first drawing further on."""
    x, s = run.x, run.s
    wx, wy, ww, _ = run.main
    stage = (wx, wy + 60 * s, ww, 245 * s)
    time.sleep(2)

    def box():
        """The bubble as the camera's pictures redraw it."""
        x.damage(0)
        seen, end = [], time.monotonic() + 0.4
        while time.monotonic() < end:
            seen += [r for r in x.damage(0.05) if inside(stage)(r) and r[2] < 300 * s]
        if not seen:
            raise RuntimeError("the camera bubble is not redrawn")
        return (min(r[0] for r in seen), min(r[1] for r in seen),
                max(r[0] + r[2] for r in seen), max(r[1] + r[3] for r in seen))

    left, top, right, bottom = box()
    cx, cy = (left + right) // 2, (top + bottom) // 2
    x.move(cx, cy)
    x.quiet(0.05, 0.3)
    x.button(1)
    step, px = 30 * s, cx
    for turn in range(4):
        direction = -1 if turn % 2 == 0 else 1
        for _ in range(5):
            left, _, right, _ = box()
            px += direction * step
            moved = (lambda r, l=left: inside(stage)(r) and r[0] < l - step / 2) if direction < 0 else \
                (lambda r, e=right: inside(stage)(r) and r[0] + r[2] > e + step / 2)
            run.measure("drag the camera", lambda: x.move(px, cy), accept=moved, still=0, limit=2)
    x.button(0)


# Where things are, in logical pixels of their window (the window is 440 wide and does not resize).
AT = {"record": (220, 517), "gear": (397, 42), "window_tab": (159, 42), "back": (42, 42), "card": (119, 352), "beside": (12, 300), "pause": (175, 38), "stop": (227, 38), "area_tab": (245, 42), "chooser": (174, 341)}

WINDOWS = [("opr_test_%d" % i, "Test window %d" % i) for i in range(6)]
BASE = {"countdown": True, "camera_on": False, "microphone_on": False, "system_audio": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bin", action="append", required=True, metavar="NAME=PATH")
    parser.add_argument("--rounds", type=int, default=6)
    parser.add_argument("--scale", default="1,2")
    parser.add_argument("--out", default="ui_latency.csv")
    args = parser.parse_args()
    builds = [b.split("=", 1) for b in args.bin]
    rows = []
    table = open(args.out, "w", newline="")
    out = csv.writer(table)
    out.writerow(["scale", "round", "build", "interaction", "first_ms", "settled_ms", "ui_cpu_ms"])
    for scale in map(int, args.scale.split(",")):
        number = 90 + scale
        name = f":{number}"
        servers = [subprocess.Popen(["Xvfb", name, "-screen", "0", f"{SCREEN[0] * scale}x{SCREEN[1] * scale}x24",
                                     "-nolisten", "tcp"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
        try:
            time.sleep(1)
            assert servers[0].poll() is None, f"Xvfb could not start on {name}"
            servers.append(subprocess.Popen(["openbox"], env=dict(os.environ, DISPLAY=name),
                                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            time.sleep(1)
            x = X(name)
            x.composite()
            for app, title in WINDOWS:
                x.window(title, app)
            x.quiet(1, 5)
            for turn in range(args.rounds):
                for build, exe in builds[turn % len(builds):] + builds[:turn % len(builds)]:
                    def record(interaction, first, settled, cpu, build=build):
                        rows.append((scale, turn, build, interaction, round(first, 2), round(settled, 2), round(cpu, 2)))
                        out.writerow(rows[-1])
                        table.flush()  # a run that stops half way keeps what it measured
                    window = {"app": WINDOWS[0][0], "title": WINDOWS[0][1]}
                    for settings, what in ((dict(BASE, source="Window", window=window), pages),
                                           (dict(BASE, source="Screen", camera_on=True), bubble)):
                        run = Run(x, exe, scale, settings, record if what is pages else lambda i, *v, record=record:
                                  None if i == "window opens" else record(i, *v))
                        try:
                            what(run)
                        finally:
                            run.close()
                    print(f"scale {scale}, round {turn}, {build}: done", flush=True)
        finally:
            for server in reversed(servers):
                server.terminate()
                server.wait()
    table.close()
    summary(rows, [b for b, _ in builds])


def summary(rows, builds):
    print("\nmedians: first drawing ms / last drawing ms / UI thread ms (samples)")
    for scale, interaction in dict.fromkeys((r[0], r[3]) for r in rows):
        print(f"scale {scale}, {interaction}")
        for build in builds:
            mine = [r for r in rows if (r[0], r[2], r[3]) == (scale, build, interaction)]
            if mine:
                first, settled, cpu = (statistics.median(r[i] for r in mine) for i in (4, 5, 6))
                p95 = sorted(r[4] for r in mine)[int(0.95 * (len(mine) - 1))]
                print(f"  {build:6} {first:8.1f} {settled:8.1f} {cpu:8.1f}  p95 first {p95:7.1f}  ({len(mine)})")


if __name__ == "__main__":
    main()
