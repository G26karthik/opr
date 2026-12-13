#!/usr/bin/env python3
"""Drives the floating camera bubble of the engine example "bubble" with real mouse events on a Mac and checks it.

Usage: python3 packaging/macos/bubble.py <output dir>. Needs a release build of the example, cliclick, ffmpeg, Pillow,
numpy, scipy, and the permissions to record the screen and to post mouse events. The test camera is magenta with a cyan bar:
those colours are looked for in screenshots and in the recorded files. Every picture is kept: look at them.
"""
import os, queue, subprocess, sys, threading, time
import numpy as np
from PIL import Image
from scipy import ndimage

out = sys.argv[1]
exe = "target/release/examples/bubble"
os.makedirs(out, exist_ok=True)
failed = []
SCROLL = """ObjC.import('CoreGraphics');
ObjC.import('unistd');
function run(a) {
  const move = $.CGEventCreateMouseEvent(null, $.kCGEventMouseMoved, $.CGPointMake(+a[0], +a[1]), 0);
  $.CGEventPost($.kCGHIDEventTap, move);
  $.usleep(300000);
  for (let i = 0; i < Math.abs(+a[2]); i++) {
    $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateScrollWheelEvent(null, 1, 1, +a[2] > 0 ? 1 : -1));
    $.usleep(120000);
  }
}
"""
open(f"{out}/scroll.js", "w").write(SCROLL)


def run(*cmd):
    done = subprocess.run(cmd, capture_output=True, text=True)
    open(f"{out}/commands.txt", "a").write(f"{' '.join(cmd)} -> {done.returncode} {done.stdout.strip()} {done.stderr.strip()}\n")
    return done.stdout.strip()


def front():
    return run("osascript", "-e", 'tell application "System Events" to get name of first application process whose frontmost is true')


def verdict(name, ok, detail=""):
    line = f"{'ok     ' if ok else 'FAILED '} {name} {detail}"
    print(line, flush=True)
    open(f"{out}/bubble-summary.txt", "a").write(line + "\n")
    if not ok:
        failed.append(name)


class Example:
    def __init__(self, name, *flags):
        self.name = name
        self.lines, self.seen = queue.Queue(), []
        self.p = subprocess.Popen([exe, "--out", f"{out}/{name}.mp4", *flags], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=open(f"{out}/{name}.err", "w"), text=True, bufsize=1)
        threading.Thread(target=lambda: [self.lines.put(l.strip()) for l in self.p.stdout], daemon=True).start()

    def send(self, cmd):
        self.p.stdin.write(cmd + "\n")
        self.p.stdin.flush()

    def take(self, prefix, wait=10.0):
        """The next output line that starts with prefix, or None."""
        end = time.time() + wait
        while time.time() < end:
            try:
                line = self.lines.get(timeout=0.1)
            except queue.Empty:
                continue
            self.seen.append(line)
            if line.startswith(prefix):
                return line
        return None

    def layouts(self, settle=1.0):
        """The layouts reported since the last call, as (x, y, size)."""
        time.sleep(settle)
        found = []
        while True:
            try:
                line = self.lines.get_nowait()
            except queue.Empty:
                return found
            self.seen.append(line)
            if line.startswith("LAYOUT"):
                found.append(tuple(float(v) for v in line.split()[1:]))

    def panel(self):
        self.send("panel")
        windows = []
        main = None
        time.sleep(0.7)
        while not self.lines.empty():
            line = self.lines.get()
            self.seen.append(line)
            f = line.split()
            if f[:1] == ["PANEL"] and f[5] == "visible":
                windows.append(tuple(float(v) for v in f[1:5]))
            if f[:1] == ["MAIN"]:
                main = (float(f[1]), float(f[2]))
        return windows, main


BASE = None  # the pixels of the empty screen that have the camera's colours already (icons in the Dock)


def colours(path):
    a = np.asarray(Image.open(path).convert("RGB")).astype(int)
    r, g, b = a[..., 0], a[..., 1], a[..., 2]
    return ((r > 220) & (b > 220) & (g < 50)) | ((g > 220) & (b > 220) & (r < 50))


def camera_box(path):
    """Bounding box (x0, y0, x1, y1) in pixels of the test camera's colours in a picture, the picture's size and the
    number of such pixels; the box is None if there are none."""
    global BASE
    mask = colours(path)
    if BASE is None:
        BASE = np.zeros_like(mask)
        for dy in range(-2, 3):
            for dx in range(-2, 3):
                BASE |= np.roll(mask, (dy, dx), (0, 1))
        BASE = BASE if os.path.basename(path).startswith("before") else None
    elif BASE.shape == mask.shape:
        mask &= ~BASE
    # The box of the largest blob (the two colours touch through blended pixels, hence the dilation): a few stray pixels
    # of icons that the video coding changed must not widen it.
    labels, count = ndimage.label(ndimage.binary_dilation(mask, iterations=3))
    sizes = ndimage.sum(mask, labels, range(1, count + 1))
    ys, xs = np.nonzero(mask & (labels == 1 + int(np.argmax(sizes)))) if count else ([], [])
    box = (xs.min(), ys.min(), xs.max() + 1, ys.max() + 1) if len(xs) >= 200 else None
    return box, mask.shape[1], mask.shape[0], int(mask.sum())


def shot(name):
    path = f"{out}/{name}.png"
    run("screencapture", "-x", path)
    return path


def centre_size(box, w, h):
    x0, y0, x1, y1 = box
    return ((x0 + x1) / 2 / w, (y0 + y1) / 2 / h, (y1 - y0) / h)


def near(got, want, tol=0.015):
    return got is not None and all(abs(g - w) <= tol for g, w in zip(got, want))


def on_screen(name, want, label):
    box, w, h, n = camera_box(shot(name))
    got = centre_size(box, w, h) if box else None
    verdict(label, near(got, want), f"want {tuple(round(v, 3) for v in want)} got {tuple(round(v, 3) for v in got) if got else None}")
    return box, w, h


def points(box, w, scale):
    x0, y0, x1, y1 = (v / scale for v in box)
    return (x0 + x1) / 2, (y0 + y1) / 2, x0, y0


def main_check():
    run("osascript", "-e", 'tell application "Finder" to activate')  # an earlier test may have left no program in front
    focus = front()
    verdict("a program is in front before", bool(focus), focus)
    e = Example("bubble")
    e.send("go")
    verdict("recording started", e.take("STARTED", 30) is not None)
    time.sleep(2)
    box, w, h, n = camera_box(shot("before"))
    verdict("no camera colours on the screen before the bubble opens", box is None, f"{n} pixels")
    e.send("open")
    verdict("bubble opened", e.take("OPENED") is not None, " ".join(l for l in e.seen if "FAILED" in l))
    e.send("visible")
    time.sleep(1.5)
    windows, main = e.panel()
    verdict("one bubble window is visible", len(windows) == 1 and main is not None, f"{windows} main display {main}")
    box, w, h = on_screen("opened", (0.89, 0.81, 0.28), "the bubble is where the layout says")
    if not box:
        return e, (0.89, 0.81, 0.28)
    scale = w / main[0]
    cx, cy, x0, y0 = points(box, w, scale)
    if windows:
        px, py, pw, ph = windows[0]
        # AppKit counts points up from the bottom of the main display, the picture down from its top.
        verdict("the window agrees with the picture", abs(px - x0) < 2 and abs(main[1] - py - ph - y0) < 2 and abs(pw - (box[2] - box[0]) / scale) < 2, f"window {windows[0]} picture {box} scale {scale}")

    # Drag it by (-300, -200) points.
    run("cliclick", "-w", "40", f"dd:{cx:.0f},{cy:.0f}", f"dm:{cx - 100:.0f},{cy - 60:.0f}", f"dm:{cx - 300:.0f},{cy - 200:.0f}", f"du:{cx - 300:.0f},{cy - 200:.0f}")
    got = e.layouts()
    want = (0.89 - 300 / main[0], 0.81 - 200 / main[1], 0.28)
    verdict("a drag reports a layout", bool(got), f"{len(got)} reports, last {got[-1] if got else None}")
    last = got[-1] if got else want
    verdict("the reported layout is where the mouse went", near(last, want), f"want {tuple(round(v, 3) for v in want)}")
    box, w, h = on_screen("dragged", last, "the bubble follows the drag")
    cx, cy, x0, y0 = points(box, w, scale)
    verdict("the program in front is the same after the drag", front() == focus, front())

    # A wheel turn over it.
    run("osascript", "-l", "JavaScript", f"{out}/scroll.js", f"{cx:.0f}", f"{cy:.0f}", "3")
    got = e.layouts()
    verdict("the wheel resizes", bool(got) and got[-1][2] > 0.28 * 1.1, f"sizes {[round(g[2], 3) for g in got]}")
    last = got[-1] if got else last
    box, w, h = on_screen("scrolled", last, "the bubble has the new size")
    cx, cy, x0, y0 = points(box, w, scale)
    run("osascript", "-l", "JavaScript", f"{out}/scroll.js", f"{cx:.0f}", f"{cy:.0f}", "-3")
    got = e.layouts()
    verdict("the wheel the other way shrinks", bool(got) and got[-1][2] < last[2], f"sizes {[round(g[2], 3) for g in got]}")
    last = got[-1] if got else last
    box, w, h = on_screen("scrolled-back", last, "the bubble has the smaller size")
    cx, cy, x0, y0 = points(box, w, scale)

    # A press on a corner of the window, outside the ellipse, must go to what lies below.
    run("cliclick", "-w", "40", f"dd:{x0 + 3:.0f},{y0 + 3:.0f}", f"dm:{x0 - 60:.0f},{y0 - 60:.0f}", f"du:{x0 - 60:.0f},{y0 - 60:.0f}")
    verdict("a press outside the shape goes through", not e.layouts(), "no layout reported")
    still = camera_box(shot("corner"))[0]
    verdict("and the bubble did not move", still is not None and near(centre_size(still, w, h), last))

    # A double click enlarges, another restores.
    run("cliclick", "-w", "100", f"dc:{cx:.0f},{cy:.0f}")
    got = e.layouts()
    verdict("a double click enlarges", bool(got) and abs(got[-1][2] - 0.6) < 1e-3, f"{got}")
    box, w, h = on_screen("large", got[-1] if got else last, "the large bubble is drawn")
    run("cliclick", "-w", "100", f"dc:{(box[0] + box[2]) / 2 / scale:.0f},{(box[1] + box[3]) / 2 / scale:.0f}")
    got2 = e.layouts()
    verdict("another double click restores", bool(got2) and abs(got2[-1][2] - last[2]) < 1e-3, f"{got2}")
    last = got2[-1] if got2 else last

    # Closing it from another thread, as the application does, and opening it again.
    e.send("close")
    time.sleep(1.5)
    verdict("closing removes the bubble", camera_box(shot("closed"))[0] is None)
    e.send("open")
    e.send("visible")
    time.sleep(1.5)
    on_screen("reopened", (0.89, 0.81, 0.28), "the bubble opens again where its layout is")

    # A layout from the application (the settings) is adopted and not reported back.
    e.send("set 0.2 0.3 0.15")
    verdict("a layout from the application is not reported back", not e.layouts(1.5))
    box, w, h = on_screen("set", (0.2, 0.3, 0.15), "the bubble takes the application's layout")
    cx, cy, x0, y0 = points(box, w, scale)

    # The last change is a mouse change, so that the recording has it as well.
    run("cliclick", "-w", "40", f"dd:{cx:.0f},{cy:.0f}", f"dm:{cx + 200:.0f},{cy + 100:.0f}", f"dm:{cx + 400:.0f},{cy + 150:.0f}", f"du:{cx + 400:.0f},{cy + 150:.0f}")
    got = e.layouts()
    final = got[-1] if got else last
    box, w, h = on_screen("final", final, "the bubble is at the final layout")
    verdict("the program in front is the same at the end", front() == focus, front())
    time.sleep(2)
    return e, final


def finish(e, name, last, hidden):
    e.send("stop")
    files = e.take("FILES", 40)
    verdict(f"{name}: the file is written", files is not None, files)
    if not files:
        return
    path = files.split(" ", 1)[1].split(";")[0]
    frames = f"{out}/{name}-frames"
    os.makedirs(frames, exist_ok=True)
    run("ffmpeg", "-v", "error", "-i", path, "-vf", "fps=1", "-y", f"{frames}/%02d.png")
    pictures = sorted(os.listdir(frames))
    verdict(f"{name}: frames extracted", len(pictures) >= 3, f"{len(pictures)} frames")
    if hidden:
        seen = [camera_box(f"{frames}/{p}")[3] for p in pictures]
        verdict(f"{name}: the window of the bubble is not in the recording", max(seen, default=1) < 200, f"camera-coloured pixels per second {seen}")
        open(f"{out}/{name}-frames/seen.txt", "w").write(str(seen))
    else:
        box, w, h, n = camera_box(f"{frames}/{pictures[-2]}")
        got = centre_size(box, w, h) if box else None
        verdict(f"{name}: the recording has the camera at the final layout", near(got, last), f"want {tuple(round(v, 3) for v in last)} got {got}")
        if box:
            ratio = n / ((box[2] - box[0]) * (box[3] - box[1]) * 3.14159 / 4)
            verdict(f"{name}: the camera is there once", 0.85 < ratio < 1.15, f"{n} pixels, {ratio:.2f} of one ellipse")


def cpu_seconds(pid):
    seconds = 0.0
    for part in run("ps", "-o", "cputime=", "-p", str(pid)).split(":"):
        seconds = seconds * 60 + float(part or 0)
    return seconds


def leak(name, order):
    """Records with the camera not drawn while the bubble is on the screen: whatever of the camera is in the file is the window.
    The processor time of the program during eight seconds of that is reported too."""
    e = Example(name, "--hidden")
    for command in order:
        e.send(command)
        e.take({"go": "STARTED", "open": "OPENED", "window": "WINDOW"}[command], 30)
        time.sleep(1)
    before = cpu_seconds(e.p.pid)
    time.sleep(8)
    verdict(f"{name}: processor time", True, f"{(cpu_seconds(e.p.pid) - before) / 8 * 100:.0f} % of one core")
    windows, _ = e.panel()
    verdict(f"{name}: the bubble is shown", len(windows) == ("open" in order) + ("window" in order), f"{windows}")
    finish(e, name, None, True)


def fullscreen():
    """Whether the bubble stays above a full-screen application. This depends on the runner's desktop, so it only informs."""
    e = Example("fullscreen")
    e.send("go")
    e.take("STARTED", 30)
    e.send("open")
    e.take("OPENED")
    e.send("visible")
    open("/tmp/opr-fullscreen.txt", "w").write("text")
    run("open", "-a", "TextEdit", "/tmp/opr-fullscreen.txt")
    time.sleep(4)
    run("osascript", "-e", 'tell application "System Events" to keystroke "f" using {control down, command down}')
    time.sleep(5)
    box = camera_box(shot("fullscreen"))[0]
    line = f"info    full screen: the bubble is {'above' if box else 'not above'} a full-screen TextEdit, in front is {front()}"
    print(line, flush=True)
    open(f"{out}/bubble-summary.txt", "a").write(line + "\n")
    run("osascript", "-e", 'tell application "TextEdit" to quit saving no')
    e.send("stop")
    e.take("FILES", 40)


# One recording that draws the camera, driven with the mouse; one that does not, so that only the window can show.
try:
    e, final = main_check()
    finish(e, "bubble", final, False)
except Exception as ex:
    verdict("the check ran through", False, repr(ex))
# The bubble opens after the recording starts, in a program with no other window and with one, and before it starts.
for name, order in [
    ("plain", ["go"]),
    ("after", ["go", "open"]),
    ("after-with-window", ["window", "go", "open"]),
    ("before", ["open", "go"]),
]:
    try:
        leak(name, order)
    except Exception as ex:
        verdict(f"{name}: the check ran through", False, repr(ex))
try:
    fullscreen()
except Exception as ex:
    print(f"info    full screen: not checked: {ex!r}", flush=True)
print("FAILED: " + ", ".join(failed) if failed else "all passed")
sys.exit(1 if failed else 0)
