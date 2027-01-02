#!/usr/bin/env python
"""Live recorder benchmark: real recorders record the same real screen content.

For every repetition, scene and recorder: start `opr-bench play` (borderless topmost window with a
frame marker, avsync adds a beep), start the recorder, sample its processes, stop it, then analyse
the file against the player's log. Raw rows go to results/live_raw.csv, the tables to results/live.md.

  python live.py run  --recorders opr,opr-sw,obs-default,obs-quality,ffmpeg --scenes all --reps 3 --seconds 30
  python live.py report            # rebuild results/live.md from results/live_raw.csv
  python live.py plan ...          # screen time the run would need, nothing is shown
  python live.py selftest          # offline check of the picture accounting (needs CARGO_TARGET_DIR set, to anything)
  python live.py account           # redo the picture accounting of the runs in the work folder from their frames.json

LIVE_AFFINITY=<hex mask> runs the recorder on those logical processors only (a weak computer).
Every row carries the recorder binary's SHA-256, its version (OBS), the git commit and a hash of the configuration; a results
file that holds another identity for a recorder is neither resumed nor added to, and the report keeps identities apart.

Stdlib only. The screen is the owner's: nothing runs while there was input in the last 3 minutes, a
run stops when input arrives, files whose first frame has no marker are deleted (their measurements are kept), and the total screen
time is capped (the account is kept in the work directory).
"""
import argparse, bisect, csv, itertools, json, math, os, platform, queue, shutil, statistics, subprocess, sys, threading, time
from array import array
from pathlib import Path

import liveproc as lp
from common import file_sha256, git_rev, identity, script_version
from live_obs import Obs

HERE = Path(__file__).resolve().parent
RESULTS = Path(os.environ.get("LIVE_RESULTS", HERE.parent / "results"))
TARGET = Path(os.environ["CARGO_TARGET_DIR"]) / "release"  # both crates/bench and the engine's session example are built there
BENCH, SESSION = TARGET / "opr-bench.exe", TARGET / "examples" / "session.exe"
FFMPEG = os.environ.get("FFMPEG", r"C:\ffmpeg\bin\ffmpeg.exe")
FFPROBE = str(Path(FFMPEG).with_name("ffprobe.exe"))
SCRATCH = Path(os.environ.get("LIVE_WORK", HERE.parents[2] / "bench-out" / "live"))  # holds obs/, the portable OBS Studio
W, H = 1920, 1080
SCENES = ["staticdoc", "codetyping", "slides", "browserscroll", "desktop", "rapidmotion"]
LOW_PRIORITY = 0x4000  # BELOW_NORMAL_PRIORITY_CLASS: the analysis must not disturb the next recording
MIN_IDLE = 180.0
LEAD_OUT = 20  # seconds the scene runs after the nominal recording, for slow starters

# ---------------------------------------------------------------- screen account

LEDGER = SCRATCH / "live_screen_time.json"


def screen_spent():
    return json.loads(LEDGER.read_text())["seconds"] if LEDGER.exists() else 0.0


def screen_add(seconds):
    LEDGER.parent.mkdir(parents=True, exist_ok=True)
    LEDGER.write_text(json.dumps({"seconds": round(screen_spent() + seconds, 1)}))


# ---------------------------------------------------------------- processes

class Lines:
    """Lines of a child's stdout with their arrival time, readable with a timeout."""

    def __init__(self, stream):
        self.q = queue.Queue()
        threading.Thread(target=lambda: [self.q.put((time.perf_counter(), l.rstrip())) for l in stream] or self.q.put(None), daemon=True).start()
        self.seen = []

    def wait(self, prefix, timeout):
        end = time.perf_counter() + timeout
        while (left := end - time.perf_counter()) > 0:
            try:
                item = self.q.get(timeout=left)
            except queue.Empty:
                break
            if item is None:
                return None
            self.seen.append(item)
            if item[1].startswith(prefix):
                return item
        return None


class Player:
    def __init__(self, scene, seconds, fps, log):
        self.began = time.perf_counter()
        self.proc = subprocess.Popen([BENCH, "play", scene, "--seconds", str(seconds), "--fps", str(fps), "--log", str(log)],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        ready = Lines(self.proc.stdout).wait("READY", 30)
        if not ready:
            self.close()
            if lp.idle_seconds() < MIN_IDLE:
                raise InputAbort("input from the owner")
            raise RuntimeError("player did not start")
        self.ready = ready[0]

    def close(self):
        """Stops the player and returns the exit status it had, if it had ended by itself."""
        status = self.proc.poll()
        if status is None:
            self.proc.terminate()
            self.proc.wait()
        screen_add(time.perf_counter() - self.began)
        return status


class InputAbort(Exception):
    pass


WAITED = [0.0]  # seconds spent waiting for the owner to stop using the machine
MAX_WAIT = 8 * 3600.0
RESUME_IDLE = 300.0


def check_idle():
    """Returns when the owner has been away for MIN_IDLE s; after input, waits for RESUME_IDLE s of quiet."""
    if lp.idle_seconds() >= MIN_IDLE:
        return
    print("owner input: pausing", flush=True)
    while lp.idle_seconds() < RESUME_IDLE:
        if WAITED[0] > MAX_WAIT:
            raise SystemExit("stopped: waited 8 hours for the owner; run the same command again to continue")
        time.sleep(10)
        WAITED[0] += 10


# ---------------------------------------------------------------- recorders

class Opr:
    """The engine's session::Recorder with screen and system audio (crates/engine/examples/session.rs)."""

    audio = True

    def __init__(self, software, quality="automatic"):
        self.software, self.quality = software, quality
        self.settings = f"session example, Quality::{quality.capitalize()}, " + ("CPU path (Microsoft software H.264)" if software else "hardware path (Media Foundation)") + ", system audio, cursor off"

    def command(self, out, fps):
        return [SESSION, "--display", r"\\.\DISPLAY1", "--fps", str(fps), "--quality", self.quality, "--out", out] + (["--software"] if self.software else [])

    def launch(self, out, fps):
        self.proc = subprocess.Popen(self.command(out, fps), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if mask := os.environ.get("LIVE_AFFINITY"):  # a weak computer: the recorder gets these logical processors only (hex)
            lp.ctypes.windll.kernel32.SetProcessAffinityMask(lp.ctypes.c_void_p(int(self.proc._handle)), lp.ctypes.c_size_t(int(mask, 16)))
        self.lines = Lines(self.proc.stdout)

    def go(self, sampler):
        sampler.root = self.proc.pid
        self.proc.stdin.write("go\n")
        self.proc.stdin.flush()
        if not self.lines.wait("STARTED", 40):
            raise RuntimeError("OPR did not start: " + " | ".join(l for _, l in self.lines.seen))

    def stop(self):
        self.proc.stdin.write("stop\n")
        self.proc.stdin.flush()
        self.proc.wait(timeout=120)
        return self.proc.returncode == 0

    def file(self):
        return None

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()


class OprApp:
    """The application as people use it: its own window, hidden while it records, and the toolbar on the screen.
    The shortcut arrives as the message Windows sends for it, because real key presses would count as owner input."""

    audio = True
    records_the_player = True  # its window has to be there when the application starts

    def __init__(self, quality, exe=TARGET / "opr.exe"):
        self.quality, self.exe = quality, Path(exe)
        self.settings = f"the application (opr.exe) with its toolbar on screen, {quality}, system audio, cursor off, countdown off"

    def launch(self, out, fps):
        exe = lp.require_test_devices(self.exe)
        self.dir = Path(out).parent / "opr"
        self.dir.mkdir()
        self.config = self.dir / "settings.json"
        # A build with test-devices records no display: the player's window, which covers it, is recorded instead.
        self.config.write_text(json.dumps({"source": "Window", "window": {"app": BENCH.stem, "title": "opr-bench play"},
                                           "countdown": False, "cursor": False, "quality": self.quality, "fps": fps, "folder": str(self.dir)}))
        self.proc = subprocess.Popen([exe], env=os.environ | {"OPR_CONFIG_DIR": str(self.dir)})
        time.sleep(4)
        if self.proc.poll() is not None:
            raise RuntimeError("opr.exe ended at once: is OPR already open?")

    def wait(self, ready, seconds, what):
        end = time.perf_counter() + seconds
        while not ready():
            if time.perf_counter() > end:
                raise RuntimeError(f"OPR did not {what}")
            time.sleep(0.01)

    def file(self):
        return next(iter(self.dir.glob("*.mp4")), None)

    def active(self):
        try:
            return json.loads(self.config.read_text())["active"]
        except (OSError, ValueError, KeyError):
            return True  # being replaced at this moment

    def go(self, sampler):
        sampler.root = self.proc.pid
        lp.press_record(self.proc.pid)
        self.wait(lambda: (f := self.file()) and f.stat().st_size > 1000, 40, "start")

    def stop(self):
        lp.press_record(self.proc.pid)
        self.wait(lambda: self.active() is None, 60, "finish the file")
        return True

    def close(self):
        if getattr(self, "proc", None) and self.proc.poll() is None:
            subprocess.run(["taskkill", "/PID", str(self.proc.pid)], capture_output=True)  # WM_CLOSE
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()


class Ffmpeg:
    """ddagrab + h264_amf, video only: ffmpeg has no loopback capture, so there is no audio to sync."""

    audio = False
    QP = 24

    def __init__(self):
        self.settings = f"ffmpeg ddagrab (AMD adapter 0, cursor off) -> hwdownload -> nv12 -> h264_amf cqp qp {self.QP}, GOP 5 s"

    def launch(self, out, fps):
        self.out, self.fps = Path(out), fps

    def go(self, sampler):
        out, fps = self.out, self.fps
        cmd = [FFMPEG, "-hide_banner", "-y", "-init_hw_device", "d3d11va=d:0", "-filter_complex",
               f"ddagrab=output_idx=0:framerate={fps}:draw_mouse=0,hwdownload,format=bgra,format=nv12",
               "-c:v", "h264_amf", "-rc", "cqp", "-qp_i", str(self.QP), "-qp_p", str(self.QP), "-g", str(5 * fps), str(out)]
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        sampler.root = self.proc.pid
        end = time.perf_counter() + 30
        while time.perf_counter() < end:
            if self.out.exists() and self.out.stat().st_size > 1000:
                return
            time.sleep(0.01)
        raise RuntimeError("ffmpeg wrote nothing")

    def stop(self):
        self.proc.stdin.write(b"q")
        self.proc.stdin.flush()
        self.proc.wait(timeout=120)
        return self.proc.returncode == 0

    def file(self):
        return None

    def close(self):
        if getattr(self, "proc", None) and self.proc.poll() is None:
            self.proc.kill()


def make_recorder(name):
    return {"opr": lambda: Opr(False), "opr-sw": lambda: Opr(True), "opr-high": lambda: Opr(False, "high"), "ffmpeg": Ffmpeg,
            "obs-default": lambda: Obs("default", SCRATCH), "obs-quality": lambda: Obs("quality", SCRATCH),
            "obs-x264": lambda: Obs("x264", SCRATCH), "app-old": lambda: OprApp("Automatic", os.environ["LIVE_OLD_OPR"]),
            "obs-quality-open": lambda: Obs("quality", SCRATCH, tray=False),
            "app": lambda: OprApp("Automatic"), "app-high": lambda: OprApp("High"), "app-compact": lambda: OprApp("Compact")}[name]()


# ---------------------------------------------------------------- analysis

def run_out(cmd, **kw):
    return subprocess.run([str(c) for c in cmd], capture_output=True, text=True, errors="replace", **kw)


def pct(values, p):
    v = sorted(values)
    return v[min(len(v) - 1, max(0, round((len(v) - 1) * p)))] if v else math.nan


def probe(path):
    j = json.loads(run_out([FFPROBE, "-v", "error", "-of", "json", "-show_streams", "-show_format", path]).stdout or "{}")
    streams = {s["codec_type"]: s for s in j.get("streams", [])}
    pts = run_out([FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "csv=p=0", path]).stdout
    return streams, j.get("format", {}), sorted(float(x.split(",")[0]) for x in pts.split() if x[0] != "," and x[0] != "N")


def decode_quality(path, scene, fps, threads):
    dec = subprocess.Popen([FFMPEG, "-v", "error", "-i", str(path), "-map", "0:v:0", "-fps_mode", "passthrough", "-threads", "2",
                            "-f", "rawvideo", "-pix_fmt", "nv12", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, creationflags=LOW_PRIORITY)
    an = subprocess.run([str(c) for c in (BENCH, "analyze", scene, W, H, fps, "--threads", threads)], stdin=dec.stdout,
                        capture_output=True, text=True, creationflags=LOW_PRIORITY)
    dec.stdout.close()
    dec.wait()
    rows = list(csv.DictReader(an.stdout.splitlines()))
    return [{k: float(v) if v else math.nan for k, v in r.items()} for r in rows]


def audio_onsets(path, start, rate=48000, hop=48):
    """Times (s, container clock) at which a beep starts: the first sample above 30 % of the loudest."""
    pcm = subprocess.run([FFMPEG, "-v", "error", "-i", str(path), "-map", "0:a:0", "-ac", "1", "-ar", str(rate), "-f", "f32le", "-"],
                         capture_output=True, creationflags=LOW_PRIORITY).stdout
    s = array("f")
    s.frombytes(pcm[: len(pcm) // 4 * 4])
    peaks = [max(max(s[i:i + hop]), -min(s[i:i + hop])) for i in range(0, len(s), hop)]
    if not peaks or max(peaks) < 1e-3:
        return []
    thr, onsets, last = 0.3 * max(peaks), [], -10**9
    for i, p in enumerate(peaks):
        if p >= thr and i - last > 500:
            j = next(j for j in range(i * hop, (i + 1) * hop) if abs(s[j]) >= thr)
            onsets.append(start + j / rate)
        if p >= thr:
            last = i
    return onsets


def read_log(path):
    log = {"frame": {}, "beep": {}}
    for line in Path(path).read_text().splitlines():
        kind, *rest = line.split(",")
        if kind == "frame":
            log["frame"].setdefault(int(rest[0]), int(rest[1]) / 1e9)
        elif kind == "beep":
            log["beep"][int(rest[0])] = int(rest[1]) / 1e9
        elif kind in ("origin", "late"):
            log[kind] = int(rest[0]) / (1e9 if kind == "origin" else 1)
        elif kind == "audible":
            log[kind] = [int(rest[0]) / 1e9, int(rest[1]) / 1e9]
    return log


def slope(xs, ys):
    mx, my = statistics.fmean(xs), statistics.fmean(ys)
    d = sum((x - mx) ** 2 for x in xs)
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / d if d else 0.0


def frame_accounting(marks, shown, t_cmd, t_stop):
    """Pictures the recording should hold against those it holds. marks: marker of each decoded frame in order (negative =
    unreadable); shown: marker -> time first shown, on the clock of t_cmd and t_stop. The window runs from the picture on screen
    at t_cmd (else the first one after) to the last one shown by t_stop.
    frames_missing*, gap_max and gaps_multi count every absent picture. An absent picture that an unreadable frame at that place
    in the file may hold counts in frames_unreadable; frames_lost_head/_tail and gaps_lost_multi count only the others.
    Timing: the first recorded picture came between start_delay_s and start_delay_max_s after the command; start_picture_age_s is
    how long it had been on screen by then (the age of the source picture, not latency). end_loss_s runs from the first picture
    missing at the end to the stop command (0 when the last one is in); end_picture_age_s is how long the last picture had been
    on screen at the stop (a still screen, not a loss)."""
    order = sorted(shown)
    before = [m for m in order if shown[m] <= t_cmd]
    start = before[-1] if before else next((m for m in order if shown[m] > t_cmd), None)
    end = max((m for m in order if shown[m] <= t_stop), default=None)
    expected = [m for m in order if start is not None and end is not None and start <= m <= end]
    good = [m for m in marks if m >= 0]
    distinct = set(good)
    got = [m in distinct for m in expected]
    hit = [i for i, g in enumerate(got) if g]
    readable = [i for i, m in enumerate(marks) if m >= 0]
    runs = [len(list(g)) for h, g in itertools.groupby(got) if not h]
    # Unreadable frames between two known markers may hold the pictures missing between them: the first ones after the
    # earlier marker, or before the first known marker the last ones before it.
    missing = [m for m, g in zip(expected, got) if not g]
    known = [(i, m) for i, m in enumerate(marks) if m in shown]
    explained = set()
    edges = [(-1, -math.inf)] + known + [(len(marks), math.inf)] if known else []
    for (i, a), (j, b) in zip(edges, edges[1:]):
        u = j - i - 1
        if u and a < b:
            gap = [m for m in missing[bisect.bisect_right(missing, a):bisect.bisect_left(missing, b)] if m not in explained]
            explained.update(gap[-u:] if i < 0 else gap[:u])
    acc = [g or m in explained for m, g in zip(expected, got)]
    ai = [i for i, g in enumerate(acc) if g]
    first = expected[ai[0]] if ai else None
    nxt = order[order.index(first) + 1] if ai and first != order[-1] else None
    seq = [m for _, m in known]
    return dict(frames_expected=len(expected), frames_present=len(hit), frames_missing=len(got) - len(hit),
                frames_missing_single=sum(r == 1 for r in runs),  # mostly the player and recorder sampling each other
                frames_missing_head=hit[0] if hit else len(got), frames_missing_tail=len(got) - 1 - hit[-1] if hit else 0,
                gap_max=max(runs, default=0), gaps_multi=sum(r >= 2 for r in runs),
                frames_unreadable=len(explained), frames_lost_head=ai[0] if ai else len(acc),
                frames_lost_tail=len(acc) - 1 - ai[-1] if ai else 0,
                gaps_lost_multi=sum(len(list(g)) >= 2 for h, g in itertools.groupby(acc) if not h),
                frames_duplicated=len(good) - len(distinct), marker_unknown=len(distinct - set(shown)),
                frames_backwards=sum(m < top for m, top in zip(seq[1:], itertools.accumulate(seq, max))),  # stale pictures
                marker_invalid_head=readable[0] if readable else len(marks), marker_invalid_tail=len(marks) - 1 - readable[-1] if readable else 0,
                marker_invalid=len(marks) - len(good),
                frames_before_start=sum(start is not None and m in shown and m < start for m in distinct),
                frames_after_stop=sum(m in shown and shown[m] > t_stop for m in distinct),
                start_delay_s=round(max(0.0, shown[first] - t_cmd), 3) if ai else "",
                start_delay_max_s=round(shown[nxt] - t_cmd, 3) if nxt is not None else "",
                start_picture_age_s=round(max(0.0, t_cmd - shown[first]), 3) if ai else "",
                end_loss_s=(round(t_stop - shown[expected[ai[-1] + 1]], 3) if ai[-1] + 1 < len(acc) else 0.0) if ai else "",
                end_picture_age_s=round(t_stop - shown[end], 3) if expected else "")


def defects(row):
    """Named picture defects of one analysed run, ';'-joined; empty when clean. A missing picture that an unreadable frame may
    hold is an invalid_marker, not a missing one."""
    n = lambda k: float(row.get(k) or 0)
    mid = n("frames_missing") - n("frames_unreadable") - n("frames_lost_head") - n("frames_lost_tail")
    named = [("missing_head", n("frames_lost_head")), ("missing_tail", n("frames_lost_tail")), ("missing_mid", mid), ("gap>=2", n("gaps_lost_multi")),
             ("invalid_marker", n("marker_invalid") + n("marker_unknown")), ("backwards", n("frames_backwards")),
             ("before_start", n("frames_before_start")),  # pictures after the stop command are normal: stopping takes time
             ("first_frame_unmarked", n("first_frame_unmarked"))]
    return ";".join(k for k, v in named if v > 0)


def analyse(path, scene, fps, log, t_cmd, t_stop, quality_threads, raw=None):
    """One row of measurements for a finished recording (first_frame_unmarked=1 when its first frame shows no marker).
    raw: where to keep the per-frame markers and times, so the accounting can be redone without the recording."""
    streams, fmt, pts = probe(str(path))
    v = streams.get("video", {})
    row = {"bytes": int(fmt.get("size", 0)), "duration_s": float(fmt.get("duration", 0)), "video_frames": len(pts),
           "kbps": round(int(fmt.get("size", 0)) * 8 / max(float(fmt.get("duration", 1)), 1e-9) / 1000, 1),
           "width": v.get("width"), "height": v.get("height")}
    if (v.get("width"), v.get("height")) != (W, H) or not pts:
        row["error"] = f"video {v.get('width')}x{v.get('height')}, {len(pts)} frames"
        return row
    frames = decode_quality(path, scene, fps, quality_threads)
    if len(frames) != len(pts):
        row["error"] = f"decoded {len(frames)} frames, container lists {len(pts)}"
        return row
    marks = [int(f["marker"]) for f in frames]
    row["first_frame_unmarked"] = int(marks[0] < 0)
    good = [(t, m) for t, m in zip(pts, marks) if m >= 0]
    shown = log["frame"]
    if raw:
        raw.write_text(json.dumps(dict(t_cmd=t_cmd, t_stop=t_stop, pts=pts, marks=marks, shown=sorted(shown.items()))))
    row.update(frame_accounting(marks, shown, t_cmd, t_stop))
    ivals = [(b - a) * 1000 for a, b in zip(pts, pts[1:])]
    row.update(ival_sd_ms=round(statistics.pstdev(ivals), 2) if ivals else "", ival_p99_ms=round(pct(ivals, 0.99), 2) if ivals else "",
               ival_max_ms=round(max(ivals), 1) if ivals else "")
    # Video clock against the real one: pts minus the time the picture was shown, per picture. Its
    # scatter around its median is the timestamp jitter, its slope the drift.
    seen, lag = set(), []
    for t, m in good:
        if m in shown and m not in seen:
            seen.add(m)
            lag.append((shown[m], (t - shown[m]) * 1000))
    if len(lag) > 2:
        ms = [d for _, d in lag]
        mid = statistics.median(ms)
        row.update(pts_jitter_p95_ms=round(pct([abs(d - mid) for d in ms], 0.95), 2),
                   pts_drift_ms_per_min=round(slope([s for s, _ in lag], ms) * 60, 2))
    for key, name in (("psnr_edge", "psnr_edge"), ("ssim_edge", "ssim_edge"), ("gms_edge", "gms_edge")):
        vals = [f[key] for f in frames if f["marker"] >= 0 and not math.isnan(f[key])]
        if vals:
            row[name] = round(statistics.fmean(vals), 4)
            row[name + "_w5"] = round(statistics.fmean(sorted(vals)[: max(1, len(vals) // 20)]), 4)
    # The same, as a viewer sees it: a picture counts for as long as it stays on screen. Recorders that skip
    # unchanged pictures show every transitional picture once and the one that stays for seconds also once.
    dur = [b - a for a, b in zip(pts, pts[1:])] + [statistics.median(b - a for a, b in zip(pts, pts[1:]))]
    for key in ("ssim_edge", "psnr_edge"):
        timed = [(d, f[key]) for d, f in zip(dur, frames) if f["marker"] >= 0 and not math.isnan(f[key])]
        if timed:
            row[key + "_t"] = round(sum(d * v for d, v in timed) / sum(d for d, _ in timed), 4)
    # Bytes of each track, because a file with sound is mostly sound when the picture is quiet.
    for kind, name in (("v", "video"), ("a", "audio")):
        sizes = run_out([FFPROBE, "-v", "error", "-select_streams", f"{kind}:0", "-show_entries", "packet=size", "-of", "csv=p=0", path]).stdout.split()
        if sizes:
            row[name + "_kbps"] = round(sum(int(s.split(",")[0]) for s in sizes) * 8 / max(float(fmt.get("duration", 1)), 1e-9) / 1000, 1)
    if scene == "avsync" and "audio" in streams:
        row.update(av_stats(path, streams["audio"], pts, marks, fps, log))
    return row


def av_stats(path, audio, pts, marks, fps, log):
    onsets = audio_onsets(path, float(audio.get("start_time", 0)))
    first_pts = {}
    for t, m in zip(pts, marks):
        first_pts.setdefault(m, t)
    offsets = []  # (video flash time, audio late by ms relative to what the player really did)
    for k, beep in log["beep"].items():
        flash = first_pts.get(k * fps)
        if flash is None or k * fps not in log["frame"]:
            continue
        near = [a for a in onsets if abs(a - flash) < 0.5]
        if near:
            heard = min(near, key=lambda a: abs(a - flash))
            truth = beep - log["frame"][k * fps]  # beep leaves the speaker this long after the flash frame was composed
            offsets.append((flash, ((heard - flash) - truth) * 1000))
    out = {"av_beeps": len(onsets), "av_pairs": len(offsets)}
    if len(offsets) >= 3:
        ys = [o for _, o in offsets]
        out.update(av_med_ms=round(statistics.median(ys), 1), av_p5_ms=round(pct(ys, 0.05), 1), av_p95_ms=round(pct(ys, 0.95), 1),
                   av_drift_ms_per_min=round(slope([t for t, _ in offsets], ys) * 60, 2))
    return out


# ---------------------------------------------------------------- one run

FIELDS = ["id", "time", "recorder", "scene", "rep", "seconds", "fps", "status", "bytes", "duration_s", "kbps", "video_frames", "frames_expected",
          "frames_present", "frames_missing", "frames_duplicated", "marker_invalid", "marker_unknown", "ival_sd_ms", "ival_p99_ms", "ival_max_ms",
          "pts_jitter_p95_ms", "pts_drift_ms_per_min", "psnr_edge", "psnr_edge_w5", "ssim_edge", "ssim_edge_w5", "gms_edge", "gms_edge_w5",
          "cpu_core_pct", "cpu_s", "private_mb_peak", "private_mb_per_min", "handles_max", "handles_growth", "gpu_pct", "finalise_s", "start_delay_s",
          "av_beeps", "av_pairs", "av_med_ms", "av_p5_ms", "av_p95_ms", "av_drift_ms_per_min", "player_late", "audible_spread_ms", "error",
          "ssim_edge_t", "psnr_edge_t", "video_kbps", "audio_kbps", "frames_missing_head", "frames_missing_tail", "gap_max", "gaps_multi",
          "marker_invalid_head", "marker_invalid_tail", "frames_before_start", "frames_after_stop", "end_loss_s", "first_frame_unmarked", "defects",
          "opr_commit", "recorder_bin", "recorder_sha256", "frames_unreadable", "frames_lost_head", "frames_lost_tail", "gaps_lost_multi",
          "frames_backwards", "start_delay_max_s", "start_picture_age_s", "end_picture_age_s",
          "frames_missing_single", "recorder_version", "config_sha256", "identity"]


def check_header():
    """The results file, which must have today's columns: rows are never appended misaligned and the file is never rewritten."""
    path = RESULTS / "live_raw.csv"
    if path.exists():
        with open(path, newline="", encoding="utf-8") as f:
            if next(csv.reader(f), []) != FIELDS:
                raise RuntimeError(f"{path} has other columns than this script writes: set LIVE_RESULTS to a new folder")
    return path


def append_row(row):
    RESULTS.mkdir(parents=True, exist_ok=True)
    path = check_header()
    new = not path.exists()
    with open(path, "a", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=FIELDS, extrasaction="ignore")
        if new:
            w.writeheader()
        w.writerow(row)


def provenance(rec, config):
    """What produces this recorder's rows: the executable it launches (hashed again each time: a rebuild must show), its
    version (OBS), the repository commit and the run configuration."""
    version = ""
    if isinstance(rec, Obs):
        exe = rec.root / "bin" / "64bit" / "obs64.exe"
        version = run_out(["powershell", "-NoProfile", "-Command", f"(Get-Item '{exe}').VersionInfo.ProductVersion"]).stdout.strip()
    else:
        exe = {Opr: SESSION, Ffmpeg: Path(FFMPEG)}.get(type(rec)) or rec.exe
    scripts = script_version(*(HERE / f for f in ("live.py", "live_obs.py", "liveproc.py", "common.py")), BENCH)
    env = {k: v for k, v in os.environ.items() if k.startswith(("OPR_", "LIVE_AFFINITY"))}
    config = dict(config, resolution=f"{W}x{H}", recorder=rec.settings, env=env, script=scripts)
    return dict(identity(file_sha256(exe), version, git_rev(), config), recorder_bin=str(exe))


def raw_rows():
    path = check_header()
    if not path.exists():
        return []
    with open(path, newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


def check_identity(rows, row):
    """A results file holds one build and configuration per recorder; anything else is neither resumed nor merged."""
    if any(r["recorder"] == row["recorder"] and r.get("identity") != row["identity"] for r in rows):
        raise SystemExit(f"{row['recorder']}: {RESULTS / 'live_raw.csv'} holds runs of another binary, commit or configuration: "
                         "set LIVE_RESULTS to a new folder")


def run_status(row, player_exit):
    """ok, or error with the reason in row["error"]. player_exit: the player's status if it had ended by itself."""
    if player_exit not in (None, 0):
        row["error"] = row.get("error") or f"player ended with status {player_exit}"
    if row.get("scene") == "avsync" and int(row.get("av_pairs") or 0) < 3:
        row["error"] = row.get("error") or "avsync: fewer than 3 flash-and-beep pairs"
    return "error" if row.get("error") else "ok"


def usage_stats(rows, t0, t1):
    """CPU, memory, handle and GPU figures of the sampled processes between two clock readings."""
    inside = [r for r in rows if t0 <= r[0] <= t1]
    if len(inside) < 2:
        return {}
    (a, b) = inside[0], inside[-1]
    gpu = {}
    for r in inside[1:]:
        for e, p in r[4].items():
            gpu[e] = gpu.get(e, 0) + p / (len(inside) - 1)
    top = sorted(gpu.items(), key=lambda kv: -kv[1])[:3]
    return {"cpu_s": round(b[1] - a[1], 2), "cpu_core_pct": round((b[1] - a[1]) / (b[0] - a[0]) * 100, 1),
            "private_mb_peak": round(max(r[2] for r in inside) / 2**20, 1),
            "private_mb_per_min": round(slope([r[0] for r in inside], [r[2] / 2**20 for r in inside]) * 60, 2), "handles_max": max(r[3] for r in inside),
            "handles_growth": b[3] - next(r[3] for r in inside if r[3]), "gpu_pct": ";".join(f"{e.split('_', 2)[-1]}={p:.1f}" for e, p in top if p >= 0.05)}


def run_once(recorder, scene, rep, seconds, fps, work, keep, config):
    check_idle()
    rec = make_recorder(recorder)
    prov = provenance(rec, config)
    check_identity(raw_rows(), dict(prov, recorder=recorder))
    rid = f"{recorder}_{scene}_{fps}_r{rep}_{prov['identity'][:8]}"
    out_dir = work / rid
    shutil.rmtree(out_dir, ignore_errors=True)
    out_dir.mkdir(parents=True)
    out = out_dir / "rec.mp4"
    row = {"id": rid, "time": time.strftime("%Y-%m-%d %H:%M:%S"), "recorder": recorder, "scene": scene, "rep": rep, "seconds": seconds, "fps": fps, **prov}
    sampler = player = None
    try:
        late = getattr(rec, "records_the_player", False)
        if not late:
            rec.launch(str(out), fps)  # may take seconds (OBS) and shows nothing
        player = Player(scene, seconds + LEAD_OUT + (6 if late else 0), fps, out_dir / "play.csv")
        if late:
            rec.launch(str(out), fps)
        ready = player.ready
        sampler = lp.Sampler()
        sampler.start()
        t_cmd = time.perf_counter()
        rec.go(sampler)
        time.sleep(max(0.0, seconds - (time.perf_counter() - t_cmd)))
        t_stop = time.perf_counter()
        sampler.sample()
        ok = rec.stop()
        t_done = time.perf_counter()
        row["finalise_s"] = round(t_done - t_stop, 3)
        status = player.close()
        player = None
        if status == 3:
            raise InputAbort("input from the owner")
        rows = sampler.finish()
        sampler = None
        row.update(usage_stats(rows, t_cmd, t_stop))
        file = rec.file() or out
        log = read_log(out_dir / "play.csv")
        row["player_late"] = log.get("late", 0)
        row["audible_spread_ms"] = round(log["audible"][1] * 1000, 2) if "audible" in log else ""
        if abs(log["origin"] - ready) > 1:
            row["error"] = "player clock is not the benchmark clock"
        if not ok or not Path(file).exists():
            row["status"], row["error"] = "recorder failed", row.get("error", "no file")
        else:
            result = analyse(file, scene, fps, log, t_cmd, t_stop, 2, out_dir / "frames.json")
            row.update(result)
            row["status"] = run_status(row, status)
            row["defects"] = defects(row)
            unmarked = result.get("first_frame_unmarked") and not os.environ.get("LIVE_KEEP_BAD")  # the file may show private desktop content
            if (unmarked or not keep) and Path(file).exists():
                Path(file).unlink()
    finally:
        if player:
            player.close()
        if sampler:
            sampler.finish()
        rec.close()
    append_row(row)
    return row



# ---------------------------------------------------------------- report

def med_range(values, digits=1):
    v = [float(x) for x in values if x not in ("", None) and not math.isnan(float(x))]
    if not v:
        return "-"
    f = lambda x: f"{x:.{digits}f}"
    return f(statistics.median(v)) + (f" [{f(min(v))}..{f(max(v))}]" if len(v) > 1 and min(v) != max(v) else "")


def env_info():
    ps = lambda c: run_out(["powershell", "-NoProfile", "-Command", c]).stdout.strip()
    obs = ps(r"(Get-Item '%s').VersionInfo.ProductVersion" % (SCRATCH / "obs" / "bin" / "64bit" / "obs64.exe"))
    return "\n".join([
        "- CPU: " + ps("(Get-CimInstance Win32_Processor).Name") + ", " + ps("(Get-CimInstance Win32_Processor).NumberOfLogicalProcessors") + " threads",
        "- RAM: " + ps("[math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB,1)") + " GB",
        "- GPUs and drivers: " + ps("(Get-CimInstance Win32_VideoController | % { $_.Name + ' ' + $_.DriverVersion }) -join '; '"),
        "- OS: " + ps("(Get-CimInstance Win32_OperatingSystem | % { $_.Caption + ' ' + $_.Version })") + ", power plan " + ps("(powercfg /getactivescheme) -replace '.*\\(|\\)',''"),
        f"- Display: {W}x{H} physical pixels (the player is per-monitor DPI aware)",
        "- ffmpeg: " + run_out([FFMPEG, "-version"]).stdout.splitlines()[0],
        f"- OBS Studio: {obs} (portable zip from the official GitHub release)",
        "- OPR commit when this report was written: " + run_out(["git", "-C", str(HERE), "rev-parse", "--short", "HEAD"]).stdout.strip(),
        "- Python: " + platform.python_version()])


def label(r):
    """The recorder's name with what tells its build and configuration apart; rows from before identities keep the plain name."""
    parts = [f"{name} {r[k][:n]}" for name, k, n in (("rev", "opr_commit", 7), ("bin", "recorder_sha256", 12), ("cfg", "config_sha256", 8)) if r.get(k)]
    return r["recorder"] + (f" [{', '.join(parts)}]" if parts else "")


def report():
    rows = list(csv.DictReader(open(RESULTS / "live_raw.csv", newline="", encoding="utf-8")))
    names, builds = {}, {}
    for r in rows:  # grouped and labelled by build from here on: two builds are never averaged
        names[label(r)] = r["recorder"]
        if r.get("recorder_sha256"):
            builds[label(r)] = f"binary sha256 {r['recorder_sha256']}, version {r.get('recorder_version') or '-'}, commit {r.get('opr_commit')}, config sha256 {r.get('config_sha256') or '-'}"
        r["recorder"] = label(r)
    ok = [r for r in rows if r["status"] == "ok"]
    recs = [r for r in dict.fromkeys(r["recorder"] for r in rows)]
    md = ["# Live recorder benchmark\n", "## Environment\n", env_info(), "",
          f"Runs: {len(ok)} ok of {len(rows)}; ok means the run finished and was analysed, not that it was free of missing pictures (see the defect table). Cells are median [min..max] over repetitions. CPU is in percent of one core "
          "(1600 = the whole 16-thread machine), over the recorder's process tree only, from start command to stop command.\n",
          "## Recorder settings\n"] + [f"- {r}: {make_recorder(names[r]).settings}" for r in recs] + [""]
    if builds:
        md += ["## Builds\n"] + [f"- {k}: {v}" for k, v in builds.items()] + [""]
    cols = [("size MB", lambda r: float(r["bytes"]) / 1e6, 2), ("kbps", lambda r: r.get("kbps", ""), 0), ("present/missing/dup", None, 0),
            ("ival sd ms", lambda r: r.get("ival_sd_ms", ""), 2), ("pts jitter ms", lambda r: r.get("pts_jitter_p95_ms", ""), 1), ("pts drift ms/min", lambda r: r.get("pts_drift_ms_per_min", ""), 1),
            ("ssim edge", lambda r: r.get("ssim_edge", ""), 4), ("by time", lambda r: r.get("ssim_edge_t", ""), 4), ("psnr edge", lambda r: r.get("psnr_edge", ""), 1), ("CPU %", lambda r: r.get("cpu_core_pct", ""), 1),
            ("private MB", lambda r: r.get("private_mb_peak", ""), 0), ("MB/min", lambda r: r.get("private_mb_per_min", ""), 1), ("handles", lambda r: r.get("handles_max", ""), 0), ("GPU %", None, 0),
            ("final s", lambda r: r.get("finalise_s", ""), 2), ("start s", lambda r: r.get("start_delay_s", ""), 2)]
    for scene in dict.fromkeys(r["scene"] for r in ok):
        md += [f"### {scene}\n", "| recorder | " + " | ".join(c[0] for c in cols) + " |", "|" + "---|" * (len(cols) + 1)]
        for rec in recs:
            g = [r for r in ok if r["scene"] == scene and r["recorder"] == rec]
            if not g:
                continue
            cells = []
            for name, f, d in cols:
                if name.startswith("present"):
                    cells.append("/".join(med_range([r[k] for r in g], 0) for k in ("frames_present", "frames_missing", "frames_duplicated")))
                elif name == "GPU %":
                    cells.append("; ".join(dict.fromkeys(x for r in g for x in r["gpu_pct"].split(";") if x))[:60] or "-")
                else:
                    cells.append(med_range([f(r) for r in g if f(r) not in ("", None)], d))
            md.append(f"| {rec} (n={len(g)}) | " + " | ".join(cells) + " |")
        md.append("")
    av = [r for r in ok if r["scene"] == "avsync" and r["av_pairs"]]
    if av:
        md += ["### Audio/video offset (avsync scene)\n", "Positive: the beep is late against the flash, relative to what the player did (beep at the speaker "
               "minus flash frame composed). One value per second of recording.\n", "| recorder | median ms | p5 ms | p95 ms | drift ms/min | pairs |", "|---|---|---|---|---|---|"]
        for rec in recs:
            g = [r for r in av if r["recorder"] == rec]
            if g:
                md.append(f"| {rec} (n={len(g)}) | " + " | ".join(med_range([r[k] for r in g], 1) for k in ("av_med_ms", "av_p5_ms", "av_p95_ms", "av_drift_ms_per_min")) + " | " + med_range([r["av_pairs"] for r in g], 0) + " |")
        md.append("")
    defect_cols = [("missing", "frames_missing", 1), ("single misses (sampling)", "frames_missing_single", 1), ("unreadable marker", "marker_invalid", 1),
                   ("unknown marker", "marker_unknown", 1), ("repeated", "frames_duplicated", 1), ("out of order", "frames_backwards", 1),
                   ("before start", "frames_before_start", 1), ("gap>=2", "gap_max", 2), ("interval > 100 ms", "ival_max_ms", 100.5), ("player late", "player_late", 1)]
    md += ["### Picture defects\n", "Runs = rows, ok = finished and analysed. Each other cell: ok runs with that defect / ok runs that have the column, and the "
           "largest value in one run. A single missed picture is mostly the recorder and the player (30 fps on a 144 Hz display) sampling each other; "
           "2 or more in a row is a stall. A recorder that skips unchanged pictures has long intervals on a still screen.\n",
           "| recorder | scene | runs | ok | " + " | ".join(c[0] for c in defect_cols) + " |", "|" + "---|" * (len(defect_cols) + 4)]
    for rec in recs:
        for scene in [None] + list(dict.fromkeys(r["scene"] for r in rows if r["recorder"] == rec)):
            g = [r for r in rows if r["recorder"] == rec and scene in (None, r["scene"])]
            cells = []
            for _, k, lim in defect_cols:
                v = [float(r[k]) for r in g if r["status"] == "ok" and r.get(k) not in ("", None)]
                cells.append(f"{sum(x >= lim for x in v)}/{len(v)}, worst {max(v):.0f}" if v else "-")
            md.append(f"| {rec} | {scene or 'all'} | {len(g)} | {sum(r['status'] == 'ok' for r in g)} | " + " | ".join(cells) + " |")
    md.append("")
    bad = [r for r in rows if r["status"] != "ok"]
    if bad:
        md += ["### Failed runs\n"] + [f"- {r['id']}: {r['status']} {r['error']}" for r in bad]
    (RESULTS / "live.md").write_text("\n".join(md) + "\n", encoding="utf-8")


# ---------------------------------------------------------------- main

def selftest():
    shown = {i: i * 0.1 for i in range(14)}  # markers 0..13; at t_cmd 0.25 picture 2 is up, the last one by t_stop 1.05 is 10: window 2..10
    acc = lambda marks: frame_accounting(marks, shown, 0.25, 1.05)
    pick = lambda marks, *keys: {k: v for k, v in acc(marks).items() if k in keys}
    full = list(range(2, 11))
    clean = acc(full)
    assert (clean["frames_expected"], clean["frames_present"], clean["frames_missing"], clean["gap_max"]) == (9, 9, 0, 0), clean
    # picture 2 was up 0.05 s before the command: the recording started 0..0.05 s after it; that age is no delay, and no loss at the end
    assert pick(full, "start_delay_s", "start_delay_max_s", "start_picture_age_s", "end_loss_s", "end_picture_age_s") == dict(
        start_delay_s=0, start_delay_max_s=0.05, start_picture_age_s=0.05, end_loss_s=0, end_picture_age_s=0.05)
    assert pick([2, 3, 4, 5, 5, 7, 8, 9, 10], "frames_missing", "gap_max", "gaps_multi", "frames_duplicated", "frames_missing_head", "frames_missing_tail") == dict(
        frames_missing=1, gap_max=1, gaps_multi=0, frames_duplicated=1, frames_missing_head=0, frames_missing_tail=0)
    assert pick([2, 3, 4, 8, 9, 10], "frames_missing", "gap_max", "gaps_multi", "frames_missing_head") == dict(frames_missing=3, gap_max=3, gaps_multi=1, frames_missing_head=0)
    assert pick(list(range(4, 11)), "frames_missing", "frames_missing_head", "gap_max", "start_delay_s", "start_delay_max_s", "start_picture_age_s") == dict(
        frames_missing=2, frames_missing_head=2, gap_max=2, start_delay_s=0.15, start_delay_max_s=0.25, start_picture_age_s=0)
    assert pick(list(range(2, 9)), "frames_missing", "frames_missing_tail", "gap_max", "end_loss_s", "end_picture_age_s") == dict(
        frames_missing=2, frames_missing_tail=2, gap_max=2, end_loss_s=0.15, end_picture_age_s=0.05)
    assert pick([-1] + full, "frames_missing", "marker_invalid", "marker_invalid_head", "marker_invalid_tail") == dict(frames_missing=0, marker_invalid=1, marker_invalid_head=1, marker_invalid_tail=0)
    assert pick([0, 1] + full + [11, 12], "frames_missing", "frames_before_start", "frames_after_stop") == dict(frames_missing=0, frames_before_start=2, frames_after_stop=2)
    none = acc([-1, -1])
    assert (none["frames_missing"], none["frames_present"], none["frames_missing_head"], none["marker_invalid"], none["marker_invalid_head"], none["start_delay_s"], none["frames_unreadable"]) == (9, 0, 9, 2, 2, "", 0), none
    d = lambda marks: defects(acc(marks))
    assert d(full) == "" and d([2, 3, 4, 8, 9, 10]) == "missing_mid;gap>=2" and d(list(range(4, 11))) == "missing_head;gap>=2"
    # an unreadable or misread frame where a picture is missing is a bad marker, not a lost picture; a real gap stays one
    assert pick([2, 3, -1, 5, 6, 7, 8, 9, 10], "frames_missing", "frames_unreadable") == dict(frames_missing=1, frames_unreadable=1)
    assert d([2, 3, -1, 5, 6, 7, 8, 9, 10]) == "invalid_marker" and d([2, 3, 99, 5, 6, 7, 8, 9, 10]) == "invalid_marker"
    assert d([2, 3, -1, 7, 8, 9, 10]) == "missing_mid;gap>=2;invalid_marker" and d([2, 3, -1, 4, 8, 9, 10]) == "missing_mid;gap>=2;invalid_marker"
    assert pick(full[:7] + [-1, -1], "frames_unreadable", "end_loss_s") == dict(frames_unreadable=2, end_loss_s=0) and d([-1, 3] + full[2:]) == "invalid_marker"
    # a stale picture after a newer one is a defect; a repeated one is not
    assert pick([2, 3, 4, 3, 5, 6, 7, 8, 9, 10], "frames_backwards", "frames_missing") == dict(frames_backwards=1, frames_missing=0)
    assert d([2, 3, 4, 3, 5, 6, 7, 8, 9, 10]) == "backwards" and d([2, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10]) == ""
    # a still screen: picture 3 stays up until long after the stop; held for 3.7 s, nothing lost, nothing late
    still = frame_accounting([2] * 3 + [3] * 100, {0: 0.0, 1: 0.1, 2: 0.2, 3: 0.3, 4: 5.0}, 0.25, 4.0)
    assert (still["frames_missing"], still["end_loss_s"], still["end_picture_age_s"], still["start_delay_s"], still["start_delay_max_s"], defects(still)) == (0, 0, 3.7, 0, 0.05, ""), still
    assert acc([2, 3, 4, 6, 7, 10])["frames_missing_single"] == 1 and clean["frames_missing_single"] == 0
    selftest_identity()
    selftest_report()
    print("selftest ok")


def selftest_identity():
    cfg = dict(seconds=15, avsync_seconds=60, fps=30, resolution="1920x1080", scenes=["slides"], recorder="Automatic", affinity="", script="s1")
    ident = lambda sha="a" * 64, version="", rev="abc1234", **kw: identity(sha, version, rev, cfg | kw)
    base = ident()
    assert base["recorder_sha256"] == "a" * 64 and base == ident() and len(base["config_sha256"]) == 64
    changed = [ident("b" * 64), ident(version="33.0.4"), ident(rev="abc1234-dirty")] + [
        ident(**{k: v}) for k, v in dict(seconds=30, avsync_seconds=30, fps=60, resolution="3840x2160", scenes=["desktop"],
                                         recorder="High", affinity="1", script="s2").items()]
    assert len({i["identity"] for i in [base] + changed}) == len(changed) + 1, "something does not change the identity"
    row = dict(base, recorder="app")
    check_identity([row, dict(changed[0], recorder="ffmpeg")], row)  # its own rows and another recorder's: fine
    for old in [dict(changed[0], recorder="app"), {"recorder": "app"}]:  # another build; a row from before identities
        try:
            check_identity([old], row)
            raise AssertionError(f"mixed with {old}")
        except SystemExit:
            pass
    assert label(row) != label(dict(changed[0], recorder="app")) and label(row).startswith("app [") and label({"recorder": "app"}) == "app"
    assert label({"recorder": "app", "opr_commit": "c1", "recorder_sha256": "a" * 16}) != label({"recorder": "app", "opr_commit": "c1", "recorder_sha256": "b" * 16})
    assert run_status({}, None) == "ok" and run_status({}, 0) == "ok"
    assert run_status({"error": "player clock is not the benchmark clock"}, None) == "error"
    assert run_status({}, 1) == "error"
    assert run_status({"scene": "avsync", "av_pairs": 0}, None) == "error" and run_status({"scene": "avsync", "av_pairs": 60}, None) == "ok"


def selftest_report():
    """Two builds of one recorder stay two lines, each defect has its own column."""
    global RESULTS, env_info
    import tempfile
    real = RESULTS, env_info
    with tempfile.TemporaryDirectory() as tmp:
        RESULTS, env_info = Path(tmp), lambda: "-"
        try:
            for sha, kbps in (("a" * 64, 100), ("b" * 64, 300)):
                append_row(dict(identity(sha, "", "abc1234", {}), id=sha[:8], recorder="app", scene="slides", status="ok", bytes=1, kbps=kbps,
                                frames_present=9, frames_missing=0, frames_duplicated=0, gpu_pct=""))
            report()
            text = (RESULTS / "live.md").read_text(encoding="utf-8")
        finally:
            RESULTS, env_info = real
    assert "| 100 |" in text and "| 300 |" in text and "| 200 " not in text and "bin " + "b" * 12 in text and "single misses (sampling)" in text, text


def account():
    """Redo the picture accounting of every run in the work folder from its frames.json (written by analyse)."""
    for f in sorted((SCRATCH / "work").glob("*/frames.json")):
        d = json.loads(f.read_text())
        row = frame_accounting(d["marks"], dict(d["shown"]), d["t_cmd"], d["t_stop"])
        row["first_frame_unmarked"] = int(d["marks"][0] < 0)
        print(f.parent.name, defects(row) or "clean", {k: row[k] for k in ("frames_missing", "frames_unreadable", "start_delay_s", "start_delay_max_s", "end_loss_s", "end_picture_age_s")})


def plan(a):
    names = a.recorders.split(",")
    scenes = SCENES if a.scenes == "all" else a.scenes.split(",")
    per = a.seconds + 3  # the player is up from just before the start until the file is finished
    total = len(names) * len(scenes) * a.reps * per
    return names, scenes, total


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["run", "plan", "report", "selftest", "account"])
    ap.add_argument("--recorders", default="app,app-high,opr-sw,obs-default,obs-quality,obs-quality-open,ffmpeg")
    ap.add_argument("--scenes", default="all", help="comma list or 'all' (the six content scenes; avsync is separate)")
    ap.add_argument("--avsync", type=int, default=0, help="repetitions of the 60 s avsync scene per recorder")
    ap.add_argument("--avsync-seconds", type=int, default=60)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--rep-start", type=int, default=1, help="number of the first repetition (to add repetitions later)")
    ap.add_argument("--seconds", type=int, default=30)
    ap.add_argument("--fps", type=int, default=30, choices=[30, 60])
    ap.add_argument("--budget-min", type=float, default=45.0)
    ap.add_argument("--keep", action="store_true", help="keep the recordings")
    a = ap.parse_args()
    if a.cmd == "selftest":
        return selftest()
    if a.cmd == "account":
        return account()
    if a.cmd == "report":
        return report()
    names, scenes, total = plan(a)
    total += a.avsync * len([n for n in names if make_recorder(n).audio]) * (a.avsync_seconds + 3)
    left = a.budget_min * 60 - screen_spent()
    print(f"planned screen time {total / 60:.1f} min, account has {left / 60:.1f} min left of {a.budget_min:.0f}")
    if a.cmd == "plan":
        return
    lp.require_leave()
    if total > left:
        raise SystemExit("not enough screen time: reduce --reps, --seconds or --recorders")
    work = SCRATCH / "work"
    config = dict(seconds=a.seconds, avsync_seconds=a.avsync_seconds, fps=a.fps, scenes=sorted(scenes))
    rows = raw_rows()  # runs that are in it are not repeated, so a stopped benchmark continues
    idents = {n: provenance(make_recorder(n), config)["identity"] for n in names}
    for n in names:  # refuse before any screen time
        check_identity(rows, {"recorder": n, "identity": idents[n]})
    done = {r["id"] for r in rows}
    for n in range(max(a.reps, a.avsync)):
        rep = a.rep_start + n
        todo = [(s, a.seconds) for s in scenes if n < a.reps] + ([("avsync", a.avsync_seconds)] if n < a.avsync else [])
        for scene, secs in todo:
            turn = n % len(names)  # the order rotates, so that a slow drift of the machine hits every recorder alike
            for name in names[turn:] + names[:turn]:
                if scene == "avsync" and not make_recorder(name).audio:
                    continue
                if f"{name}_{scene}_{a.fps}_r{rep}_{idents[name][:8]}" in done:
                    continue
                r = None
                while r is None:
                    try:
                        r = run_once(name, scene, rep, secs, a.fps, work, a.keep, config)
                    except InputAbort as e:
                        print(f"{name} {scene} r{rep}: repeated later, {e}", flush=True)
                print(r["id"], r["status"], {k: r.get(k) for k in ("kbps", "frames_missing", "gap_max", "defects", "frames_duplicated", "ssim_edge", "cpu_core_pct", "finalise_s", "start_delay_s", "av_med_ms", "error")}, flush=True)
    report()


if __name__ == "__main__":
    main()
