"""The presenter workload benchmark: runs crates/engine/examples/presenter.rs scenario by scenario, measures the
files and writes crates/bench/results/workload.csv and workload.md. Windows, stdlib only, ffmpeg and ffprobe.

python workload.py [--only NAME,...] [--fps N] [--keep]   (the 10-minute run is --only long)
python workload.py --compare   1080p30/60, hardware and software, code and motion, and the harness alone

The harness binary is built from this tree first, and a dirty tree is refused (--allow-dirty records it as such).
Every painted picture carries a counter; what became of each is read back from the file (`classify`).
"""
import argparse, array, csv, math, os, re, statistics, subprocess, sys, time
from pathlib import Path

from common import FFMPEG, HERE, RESULTS, file_sha256, run
from startup import CELL, CELLS, decode_word

REPO = HERE.parents[2]
WORK = REPO / "bench-out" / "presenter"
FFPROBE = str(Path(FFMPEG).with_name("ffprobe.exe"))
SEED = 1
# name: (scene, seconds, webcam, microphone, extra arguments)
SCENARIOS = {
    "code": ("code", 30, "normal", True, []),
    "slides": ("slides", 34, "normal", True, []),
    "compile-switch": ("log", 30, "normal", True, []),
    # Full-picture motion is painted through a swap chain: of GDI paints, capture only sees about 80 %.
    "scroll-video": ("motion", 30, "normal", True, ["--flip"]),
    "video30": ("video30", 20, "normal", True, ["--flip"]),
    "video60": ("video60", 20, "normal", True, ["--flip"]),
    "lowlight": ("code", 30, "lowlight", True, []),
    "screen-only": ("code", 30, None, False, []),
    "mic+system": ("code", 30, "normal", True, ["--system"]),
    "software": ("code", 30, "normal", True, ["--software"]),
    "4k": ("code", 30, "normal", True, ["--size", "3840x2160"]),
    "long": ("long", 600, "normal", True, []),
}
SPEECH = (
    "Today we are going to walk through this program line by line. First we read the input, then we check every "
    "value before we use it. Notice how the loop keeps a running total, and prints the result at the end. If "
    "something goes wrong, the error says exactly what happened, so you can fix it quickly."
)
RATE, WINDOW = 48000, 96  # audio: 2 ms analysis windows


def speech_wav():
    path = WORK / "speech.wav"
    if not path.exists():
        WORK.mkdir(parents=True, exist_ok=True)
        ps = (
            "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Speech;"
            "$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;"
            "$f=New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000,'Sixteen','Mono');"
            f"$s.SetOutputToWaveFile('{path}',$f); $s.Speak('{SPEECH}'); $s.Dispose()"
        )
        subprocess.run(["powershell", "-NoProfile", "-Command", ps], check=True)
    return path


def beep_onsets(samples):
    """Times at which a 7 kHz tone of amplitude above 0.2 begins."""
    k = 2 * math.cos(2 * math.pi * 7000 / RATE)
    onsets, last = [], -1.0
    for at in range(0, len(samples) - WINDOW + 1, WINDOW):
        a = b = 0.0
        for x in samples[at : at + WINDOW]:
            a, b = x + k * a - b, a
        if 2 * math.sqrt(max(a * a + b * b - k * a * b, 0)) / WINDOW > 0.2:
            t = at / RATE
            if t - last > 1:
                onsets.append(t)
            last = t
    return onsets


def flash_onsets(frames):
    """Times at which the marker turns bright, from (time, mean luma) per frame."""
    return [t for (_, before), (t, y) in zip(frames, frames[1:]) if y > 150 >= before]


def offsets(video, audio):
    """Picture time minus sound time of each marker, in ms."""
    near = [(v, min(audio, key=lambda a: abs(a - v))) for v in video if audio]
    return [(v - a) * 1000 for v, a in near if abs(v - a) < 0.5]


def classify(paints, frames, fps, samples):
    """What became of every painted picture, judged from the file alone.

    paints: (counter, media time) of each painted picture, pauses left out; frames: (pts, counter or None) of the
    output; samples: (media time, the engine's dropped counter). Times in seconds.
    """
    step = 1 / fps
    at = dict(paints)
    first, previous, repeats, backwards, unreadable = {}, None, 0, 0, 0
    after = {n: t for (n, _), (_, t) in zip(paints, paints[1:])}  # when the next picture replaced n
    for pts, n in frames:
        if n not in at:
            unreadable += n is None  # else painted outside the recording (before it, or while paused)
            continue
        if previous is not None and at[n] < at[previous]:
            backwards += 1
        # The same picture again although a newer one had been on screen for a whole output interval.
        elif n == previous and after.get(n, math.inf) <= pts - step:
            repeats += 1
        else:
            previous = n
        first.setdefault(n, pts)
    shown = sorted(first, key=at.get)
    lost = {"missed_cadence": 0, "lost_pressure": 0, "lost_unexplained": 0}
    tail = before = 0
    for i, (n, t) in enumerate(paints):
        if n in first:
            continue
        while before < len(shown) and at[shown[before]] < t:
            before += 1
        if before == len(shown):
            tail += 1
            continue
        hold = after[n] - t
        # A source faster than the output cannot show every picture, as long as its neighbours are close.
        if hold < 0.75 * step and before and first[shown[before]] - first[shown[before - 1]] <= 1.5 * step:
            lost["missed_cadence"] += 1
            continue
        start = next((d for s, d in reversed(samples) if s <= t), 0)
        end = next((d for s, d in samples if s >= after[n] + 0.1), samples[-1][1] if samples else 0)
        lost["lost_pressure" if end > start else "lost_unexplained"] += 1
    errors = sorted((first[n] - at[n]) * 1000 for n in shown)
    # Spacing of new pictures against the source's own, which the output rate bounds from below.
    uneven = sorted(
        abs(first[b] - first[a] - max(after[a] - at[a], step)) * 1000 for a, b in zip(shown, shown[1:]) if a in after
    )
    # How far the time between two new pictures in the file is from the time between their paints: the unevenness
    # of the motion itself, whatever the output rate (judder compares with a regular output instead).
    motion = sorted(abs(first[b] - first[a] - (at[b] - at[a])) * 1000 for a, b in zip(shown, shown[1:]))
    times = [t for _, t in paints] + [pts for pts, _ in frames]
    origin = min(times, default=0)
    used = {int((t - origin) / step) for t in times}
    p95 = lambda v: round(v[int(0.95 * (len(v) - 1))], 1) if v else 0
    return dict(
        lost,
        source_pictures=len(paints),
        shown_pictures=len(shown),
        lost_tail=tail,
        stale_repeats=repeats,
        backwards=backwards,
        unreadable=unreadable,
        idle_slots=int((max(times, default=0) - origin) / step) + 1 - len(used),
        pts_err_median_ms=round(statistics.median(errors), 1) if errors else 0,
        pts_err_p95_ms=p95(errors),
        judder=sum(u > step * 500 for u in uneven),
        judder_p95_ms=p95(uneven),
        motion_err_p95_ms=p95(motion),
        motion_errors=sum(u > 8 for u in motion),
    )


def read_log(path):
    """(paints, dropped samples) in media time from the harness's log: `p,counter,us` and `s,us,media_us,dropped,paused`."""
    paints, samples = [], []
    for line in path.read_text().splitlines():
        kind, *v = line.split(",")
        if kind == "p":
            paints.append([int(x) for x in v[:2]])  # the third is the time the picture was drawn for
        else:
            samples.append([int(x) for x in v])
    # Media time is harness time less an offset, which a pause makes larger; the media clock stands still in it.
    running = [(t, t - media, d) for t, media, d, paused in samples if media and not paused]
    frozen = next((media for _, media, _, paused in samples if paused), math.inf)
    first, last = (running[0][1], running[-1][1]) if running else (0, 0)
    media = [
        (n, (t - offset) / 1e6)
        for n, t in paints
        for offset in [first if t - first <= frozen else last]
        if running and t >= offset and (offset == first or t - offset >= frozen)
    ]
    return media, [((t - o) / 1e6, d) for t, o, d in running]


def markers(path):
    """(pts, counter or None) of every frame of a recording."""
    pts = run([FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "csv=p=0", path])
    times = [float(line.split(",")[0]) for line in pts.stdout.split() if line[0].isdigit()]
    width = CELL * CELLS
    raw = subprocess.run(
        [FFMPEG, "-v", "error", "-i", str(path), "-map", "0:v:0", "-vf", f"crop={width}:{CELL}:0:0",
         "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-"],
        capture_output=True, check=True,
    ).stdout
    size = width * CELL
    if len(raw) != len(times) * size:
        raise RuntimeError(f"{len(times)} timestamps but {len(raw) / size} frames in {path}")
    return [(t, decode_word(raw[i * size : (i + 1) * size], width)) for i, t in enumerate(times)]


def pictures(path, row):
    """The frame accounting columns of one recording."""
    fps = int(row["requested_fps"])
    paints, samples = read_log(Path(f"{path}.log.csv"))
    frames = markers(path)
    out = classify(paints, frames, fps, samples)
    seconds = row["duration_s"]
    out.update(
        stream_frames=len(frames),
        stream_fps=round(len(frames) / seconds, 2),
        source_fps=round(len(paints) / seconds, 2),
        effective_fps=round(out["shown_pictures"] / seconds, 2),
    )
    return out


def source_commit():
    """The commit the binary is built from, with "-dirty" when the tree differs from it (result files aside)."""
    git = lambda *a: subprocess.run(["git", "-C", str(REPO), *a], capture_output=True, text=True, check=True).stdout.strip()
    dirty = git("status", "--porcelain", "-uall", "--", ".", ":(exclude)crates/bench/results")
    return git("rev-parse", "HEAD") + ("-dirty" if dirty else "")


def self_test():
    tone = [0.6 * math.sin(2 * math.pi * 7000 * n / RATE) for n in range(RATE // 5)]
    other = [0.6 * math.sin(2 * math.pi * 440 * n / RATE) for n in range(RATE)]
    found = beep_onsets(other + tone + other * 2 + tone)
    assert len(found) == 2 and abs(found[0] - 1) < 0.003 and abs(found[1] - 3.2) < 0.003, found
    flashes = flash_onsets([(0, 16), (1.04, 235), (1.2, 16), (3.24, 235)])
    assert [round(o) for o in offsets(flashes, found)] == [40, 40]
    test_classify()
    test_read_log()


def test_read_log():
    """A 2 s pause: paints on either side of it keep their place to the microsecond, those inside it are left out."""
    lines = ["s,1100000,100000,0,0", "s,2000000,1000000,0,1", "s,4000000,1000000,0,1", "s,4100000,1100000,0,0"]
    lines += [f"p,{n},{t}" for n, t in enumerate([1500000, 1999999, 2000001, 3999999, 4000001, 4500000])]

    class Log:
        read_text = staticmethod(lambda: "\n".join(lines))

    paints = read_log(Log)[0]
    assert [n for n, _ in paints] == [0, 1, 4, 5] and [round(t, 3) for _, t in paints] == [0.5, 1.0, 1.0, 1.5], paints


def test_classify():
    """30 fps output of a 60 and a 30 paints/s source with one planted defect of each kind."""
    step = 1 / 30
    fast = [(n, n / 60) for n in range(60)]  # every other paint cannot fit: cadence
    good = [(n / 60 + 0.01, n) for n in range(0, 60, 2)]
    r = classify(fast, good, 30, [])
    assert (r["missed_cadence"], r["lost_pressure"], r["lost_unexplained"], r["stale_repeats"], r["judder"]) == (29, 0, 0, 0, 0), r
    assert 9 < r["pts_err_median_ms"] < 11, r
    assert r["motion_errors"] == 0, r
    # The output takes pictures 0, 2, 5, 7 of a 60 paints/s source at regular times: the motion is uneven although
    # the output is not. Timed as painted, it is even.
    some = [0, 2, 6, 8]
    regular = classify(fast[:9], [(i / 30, n) for i, n in enumerate(some)], 30, [])
    timed = classify(fast[:9], [(n / 60, n) for n in some], 30, [])
    assert (regular["motion_errors"], timed["motion_errors"]) == (1, 0), (regular, timed)
    assert timed["judder"] > regular["judder"], (regular, timed)
    paints = [(n, n * step) for n in range(30)] + [(30, 2.0)]  # then one second without a change
    frames = [(p + 0.01, n) for n, p in paints]
    r = classify(paints, frames, 30, [])
    assert r["idle_slots"] >= 28 and r["lost_unexplained"] == 0 and r["stale_repeats"] == 0, r
    # 60 paints/s into 30 fps where the output takes pictures 0, 3, 4, 7, ... and every fourth paint is 2 ms late:
    # no output interval is empty, so the pictures passed over are cadence, although their neighbours were painted
    # 52 ms apart.
    paints = [(n, n / 60 + (0.002 if n % 4 == 3 else 0)) for n in range(60)]
    r = classify(paints, [(k * step + 0.06, 2 * k + k % 2) for k in range(30)], 30, [])
    assert (r["lost_unexplained"], r["missed_cadence"], r["lost_tail"]) == (0, 30, 0), r
    paints = [(n, n * step) for n in range(30)] + [(30, 2.0)]
    frames = [(p + 0.01, n) for n, p in paints]
    bad = [f for f in frames if f[1] not in (5, 20)]
    bad += [(12 * step + 0.02, 10), (12.5 * step, None), (21 * step + 0.005, 19)]  # backwards, damaged, stale
    r = classify(paints, sorted(bad, key=lambda f: f[0]), 30, [(19 * step, 0), (21 * step, 1)])
    assert (r["lost_unexplained"], r["lost_pressure"]) == (1, 1), r
    assert r["stale_repeats"] == 1 and r["backwards"] == 1 and r["unreadable"] == 1 and r["judder"] >= 2, r


def media(path, audible):
    """What ffprobe and a full decode say about a recording."""
    probe = run([FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time", "-of", "csv=p=0", path])
    pts = sorted(float(line.split(",")[0]) for line in probe.stdout.split() if line[0].isdigit())
    # A fine time base: the null muxer's default rounds two close pictures of a variable rate file onto one.
    decode = run([FFMPEG, "-v", "error", "-xerror", "-i", path, "-fps_mode", "passthrough", "-enc_time_base", "1/90000", "-f", "null", "-"])
    duration = run([FFPROBE, "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path]).stdout.strip()
    size = run([FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x", path])
    ok = probe.returncode == 0 and decode.returncode == 0 and not decode.stderr.strip() and bool(pts)
    bytes_ = path.stat().st_size
    row = dict(
        playback="ok" if ok else "FAILED " + (decode.stderr or probe.stderr)[:120],
        output_size=size.stdout.strip(),
        duration_s=float(duration or 0),
        bytes=bytes_,
        kbit_s=round(bytes_ * 8 / float(duration) / 1000) if duration else 0,
        max_pts_gap_ms=round(max((b - a for a, b in zip(pts, pts[1:])), default=0) * 1000),
    )
    if audible:
        crop = "crop=iw*48/1920:ih*48/1080:iw*24/1920:ih*24/1080,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-"
        text = run([FFMPEG, "-v", "error", "-i", path, "-map", "0:v:0", "-vf", crop, "-fps_mode", "passthrough", "-f", "null", "-"]).stdout
        frames = [(float(t), float(y)) for t, y in re.findall(r"pts_time:(\S+)\s*\n.*YAVG=(\S+)", text)]
        pcm = subprocess.run(
            [FFMPEG, "-v", "error", "-i", str(path), "-map", "0:a:0", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"],
            capture_output=True, check=True,
        ).stdout
        off = offsets(flash_onsets(frames), beep_onsets(array.array("f", pcm)))
        if off:
            row.update(
                av_markers=len(off),
                av_start_ms=round(statistics.median(off[:3])),
                av_end_ms=round(statistics.median(off[-3:])),
                av_min_max_ms=f"{min(off):.0f}..{max(off):.0f}",
            )
    return row


def command(exe, name, seconds, out, fps=30, more=()):
    scene, default_seconds, camera, microphone, extra = SCENARIOS[name]
    cmd = [exe, "--scene", scene, "--seconds", seconds or default_seconds, "--seed", SEED, "--out", out, "--fps", fps, *extra, *more]
    cmd += ["--camera", camera] if camera else []
    cmd += ["--speech", speech_wav()] if microphone else []
    return [str(c) for c in cmd]


def record(exe, name, fps=30, seconds=None, more=()):
    out = WORK / f"{name}.mp4"
    out.unlink(missing_ok=True)
    seconds = seconds or SCENARIOS[name][1]
    done = run(command(exe, name, seconds, out, fps, more), timeout=seconds + 180)
    result = [line for line in done.stdout.splitlines() if line.startswith("RESULT\t")]
    if done.returncode or not result:
        return dict(requested_fps=fps, playback="FAILED run: " + (done.stderr.strip() or done.stdout.strip())[-300:]), out
    row = dict(field.split("=", 1) for field in result[0].split("\t")[1:])
    for column, field in (("cpu_percent_of_one_core", "cpu_seconds"), ("cpu_total_percent", "cpu_total_seconds")):
        if field in row:
            row[column] = round(float(row[field]) / seconds * 100, 1)
    if "--no-record" not in more:
        row.update(media(out, SCENARIOS[name][3]))
        if row["playback"] == "ok":
            row.update(pictures(out, row))
        Path(f"{out}.log.csv").unlink(missing_ok=True)
    return row, out


def crash(exe):
    """Kills a recording after 10 s, recovers the file with the engine and checks that it plays."""
    out = WORK / "crash.mp4"
    out.unlink(missing_ok=True)
    child = subprocess.Popen(command(exe, "code", 60, out), stdout=subprocess.PIPE, text=True)
    try:
        if child.stdout.readline().strip() != "STARTED":
            return dict(playback="FAILED: the recording did not start"), out
        time.sleep(10)
    finally:
        child.kill()
        child.wait()
    recovered = run([exe, "--recover", out])
    if "recovered=true" not in recovered.stdout:
        return dict(playback="FAILED recovery: " + (recovered.stdout + recovered.stderr)[-200:]), out
    row = media(out, True)
    row["requested_fps"] = 30
    row["warning"] = "killed 10 s after the first frame, then mp4::recover"
    return row, out


COLUMNS = ["scenario", "requested_fps", "encoder", "output_size", "quality", "duration_s", "source_fps", "effective_fps",
           "stream_frames", "kbit_s", "dropped", "lost_pressure", "lost_unexplained", "stale_repeats", "judder",
           "pts_err_median_ms", "max_pts_gap_ms", "cpu_percent_of_one_core", "private_median_mb", "private_peak_mb",
           "ws_peak_mb", "dxgi_peak_mb", "first_frame_ms", "stop_ms", "av_start_ms", "av_end_ms", "playback"]
NOTES = [
    "Engine-only synthetic, this laptop (Windows 11, Ryzen with AMD 780M, RTX 4060). Not the packaged app,",
    "no real screen, camera or microphone. Written by `crates/bench/scripts/workload.py`; every column is in the CSV.",
    "CPU excludes the threads that draw the screen and the camera (`cpu_total_percent` includes them); memory includes",
    "their buffers. DXGI is this process's video memory allocation (local and shared), not the GPU's load.",
    "source_fps: pictures painted per second; effective_fps: painted pictures found in the file per second.",
    "lost_*: painted, not superseded within the output interval, and not in the file (pressure: the engine's dropped",
    "counter rose then). dropped: the engine's own estimate from encode time. Unchanged pictures are not encoded.",
]


def write_csv(path, rows, first):
    fields = list(dict.fromkeys([*first, *(k for r in rows for k in r)]))
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fields)
        w.writeheader()
        w.writerows(rows)


def table(columns, rows):
    cells = lambda r: [str(r.get(c, "") if r.get(c, "") != "" else "-").replace("|", "/") for c in columns]
    return ["| " + " | ".join(columns) + " |", "|" + "---|" * len(columns), *("| " + " | ".join(cells(r)) + " |" for r in rows)]


def write_results(rows):
    RESULTS.mkdir(exist_ok=True)
    write_csv(RESULTS / "workload.csv", rows, ["scenario", "label", "opr_commit", "binary_sha256", "seed", *COLUMNS])
    build = [dict(r, build=f"{r['opr_commit'][:9]}{'-dirty' if 'dirty' in r['opr_commit'] else ''} {r['binary_sha256'][:8]}") for r in rows]
    notes = list(NOTES)
    if any(r.get("commit_note") for r in rows):
        notes += ["", "Rows of build 28ec0589f were recorded at 60 fps (requested), before the frame columns existed. 28ec058 was a",
                  "temporary worktree commit; its presenter.rs and workload.py are those of dev 217d67f. Their CPU figure did",
                  "not exclude the thread that draws the screen, only the camera's."]
    text = ["# Presenter workload", "", *notes, "", *table([*COLUMNS, "build"], build)]
    (RESULTS / "workload.md").write_text("\n".join(text) + "\n", encoding="utf-8")


COMPARED = ["source_fps", "effective_fps", "stream_frames", "kbit_s", "dropped", "lost_pressure", "lost_unexplained",
            "missed_cadence", "stale_repeats", "judder", "pts_err_median_ms", "pts_err_p95_ms", "cpu_percent_of_one_core",
            "cpu_total_percent", "private_median_mb", "ws_median_mb", "dxgi_peak_mb"]
CELL_KEYS = ["scene", "requested_fps", "side", "encoder", "output_size", "quality", "runs"]


def summarize(rows):
    """One line per cell: the median of its runs."""
    cells = {}
    for r in rows:
        cells.setdefault((r["scene"], r["requested_fps"], r["side"]), []).append(r)
    out = []
    for runs in cells.values():
        line = {k: runs[0].get(k, "") for k in CELL_KEYS}
        line["runs"] = len(runs)
        for c in COMPARED:
            values = [float(r[c]) for r in runs if r.get(c, "") != ""]
            line[c] = round(statistics.median(values), 2) if values else ""
        out.append(line)
    return out


def compare(exe, built, runs, seconds):
    rows = []
    for n in range(runs):
        for name in ("code", "scroll-video"):
            sides = [("harness alone", 30, ["--no-record"])]
            sides += [(side, fps, extra) for fps in (30, 60) for side, extra in (("hardware", []), ("software", ["--software"]))]
            for side, fps, more in sides:
                row, out = record(exe, name, fps, seconds, more)
                row = dict(row, scene=SCENARIOS[name][0], requested_fps=fps, side=side, run=n + 1, seed=SEED, **built)
                rows.append(row)
                write_csv(RESULTS / "compare.csv", rows, [*CELL_KEYS[:-1], "run", "opr_commit", "binary_sha256", *COMPARED])
                print({k: row.get(k) for k in ["scene", "side", "requested_fps", *COMPARED, "playback"]}, flush=True)
                if row.get("playback", "ok") == "ok":
                    out.unlink(missing_ok=True)
    text = [
        "# Frame rate, encoder and harness overhead", "", *NOTES,
        f"Medians of {runs} runs of {seconds} s. Motion scrolls at 60 paints/s for 15 s, then plays 30 paints/s.",
        "'harness alone' draws, makes the camera pictures and reads the fake audio with no Recorder.",
        f"Build {built['opr_commit']}, binary {built['binary_sha256'][:16]}.", "",
        *table([*CELL_KEYS, *COMPARED], summarize(rows)),
    ]
    (RESULTS / "compare.md").write_text("\n".join(text) + "\n", encoding="utf-8")


def main():
    self_test()
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--only", default=",".join([n for n in SCENARIOS if n != "long"] + ["crash"]))
    ap.add_argument("--fps", type=int, default=30)
    ap.add_argument("--compare", action="store_true")
    ap.add_argument("--allow-dirty", action="store_true", help="measure an uncommitted tree; rows say -dirty")
    ap.add_argument("--keep", action="store_true", help="keep the recordings")
    args = ap.parse_args()
    names = args.only.split(",")
    if unknown := [n for n in names if n not in SCENARIOS and n != "crash"]:
        sys.exit(f"unknown scenarios: {unknown}")
    rev = source_commit()
    if rev.endswith("-dirty") and not args.allow_dirty:
        sys.exit("the tree differs from HEAD: commit first, or --allow-dirty")
    subprocess.run(["cargo", "build", "--release", "-p", "opr-engine", "--example", "presenter"], cwd=REPO, check=True)
    exe = target / "release" / "examples" / "presenter.exe"
    built = dict(opr_commit=rev, binary_sha256=file_sha256(exe))
    if args.compare:
        return compare(exe, built, 3, 20)
    path = RESULTS / "workload.csv"
    rows = list(csv.DictReader(open(path, encoding="utf-8"))) if path.exists() else []
    failed = []
    for name in names:
        print(name, flush=True)
        row, out = crash(exe) if name == "crash" else record(exe, name, args.fps)
        encoder = row.get("encoder") or ("same as code" if name == "crash" else "unknown")
        label = f"engine-only synthetic, this laptop, encoder {encoder}"
        row = dict(row, scenario=name, label=label, seed=SEED, **built)
        same = lambda r: r["scenario"] == name and str(r["requested_fps"]) == str(row["requested_fps"])
        rows = [r for r in rows if not same(r)] + [row]
        rows.sort(key=lambda r: ([*SCENARIOS, "crash"].index(r["scenario"]), int(r["requested_fps"])))
        write_results(rows)
        print({k: row.get(k) for k in COLUMNS[1:]}, flush=True)
        if row["playback"] != "ok":
            failed.append(name)
        elif not args.keep:
            out.unlink(missing_ok=True)
    if failed:
        sys.exit(f"failed: {', '.join(failed)}")  # the row is written; a run that did not record must not pass


if __name__ == "__main__":
    main()
