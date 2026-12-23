"""The presenter workload benchmark: runs crates/engine/examples/presenter.rs scenario by scenario, measures the
files and writes crates/bench/results/workload.csv and workload.md. Windows, stdlib only, ffmpeg and ffprobe.

Build first: cargo build --release -p opr-engine --example presenter
Then: python workload.py [--only NAME,...] [--exe PATH] [--keep]   (the 10-minute run is --only long)
"""
import argparse, array, csv, math, re, statistics, subprocess, sys, time
from pathlib import Path

from common import FFMPEG, HERE, RESULTS, file_sha256, git_rev, run

REPO = HERE.parents[2]
WORK = REPO / "bench-out" / "presenter"
FFPROBE = str(Path(FFMPEG).with_name("ffprobe.exe"))
SEED = 1
# name: (scene, seconds, webcam, microphone, extra arguments)
SCENARIOS = {
    "code": ("code", 30, "normal", True, []),
    "slides": ("slides", 34, "normal", True, []),
    "compile-switch": ("log", 30, "normal", True, []),
    "scroll-video": ("motion", 30, "normal", True, []),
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


def self_test():
    tone = [0.6 * math.sin(2 * math.pi * 7000 * n / RATE) for n in range(RATE // 5)]
    other = [0.6 * math.sin(2 * math.pi * 440 * n / RATE) for n in range(RATE)]
    found = beep_onsets(other + tone + other * 2 + tone)
    assert len(found) == 2 and abs(found[0] - 1) < 0.003 and abs(found[1] - 3.2) < 0.003, found
    flashes = flash_onsets([(0, 16), (1.04, 235), (1.2, 16), (3.24, 235)])
    assert [round(o) for o in offsets(flashes, found)] == [40, 40]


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


def command(exe, name, seconds, out):
    scene, default_seconds, camera, microphone, extra = SCENARIOS[name]
    cmd = [exe, "--scene", scene, "--seconds", seconds or default_seconds, "--seed", SEED, "--out", out, *extra]
    cmd += ["--camera", camera] if camera else []
    cmd += ["--speech", speech_wav()] if microphone else []
    return [str(c) for c in cmd]


def record(exe, name):
    out = WORK / f"{name}.mp4"
    out.unlink(missing_ok=True)
    done = run(command(exe, name, None, out), timeout=SCENARIOS[name][1] + 180)
    result = [line for line in done.stdout.splitlines() if line.startswith("RESULT\t")]
    if done.returncode or not result:
        return dict(playback="FAILED run: " + (done.stderr.strip() or done.stdout.strip())[-300:]), out
    row = dict(field.split("=", 1) for field in result[0].split("\t")[1:])
    row["cpu_percent_of_one_core"] = round(float(row["cpu_seconds"]) / SCENARIOS[name][1] * 100, 1)
    row.update(media(out, SCENARIOS[name][3]))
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
    row["warning"] = "killed 10 s after the first frame, then mp4::recover"
    return row, out


COLUMNS = ["scenario", "encoder", "output_size", "duration_s", "kbit_s", "frames", "dropped", "max_pts_gap_ms",
           "cpu_percent_of_one_core", "private_median_mb", "private_peak_mb", "ws_peak_mb", "gpu_peak_mb",
           "first_frame_ms", "stop_ms", "av_start_ms", "av_end_ms", "playback"]


def write_results(rows):
    RESULTS.mkdir(exist_ok=True)
    fields = list(dict.fromkeys(["scenario", "label", "opr_commit", "binary_sha256", "seed", *COLUMNS, *(k for r in rows for k in r)]))
    with open(RESULTS / "workload.csv", "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fields)
        w.writeheader()
        w.writerows(rows)
    lines = [
        "# Presenter workload",
        "",
        "Engine-only synthetic, this laptop (Windows 11, Ryzen with AMD 780M, RTX 4060). Not the packaged app,",
        "no real screen, camera or microphone. Written by `crates/bench/scripts/workload.py`; all columns are in `workload.csv`.",
        "CPU excludes the threads that draw the screen and the camera; memory includes their buffers. Unchanged",
        "pictures are not encoded, so frame counts and pts gaps follow the content. A/V: picture minus sound.",
        "",
        "| " + " | ".join(COLUMNS) + " | build |",
        "|" + "---|" * (len(COLUMNS) + 1),
    ]
    for r in rows:
        cells = [str(r.get(c, "") or "-").replace("|", "/") for c in COLUMNS]
        lines.append("| " + " | ".join(cells) + f" | {r['opr_commit'][:9]} {r['binary_sha256'][:8]} |")
    (RESULTS / "workload.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    self_test()
    default_exe = REPO / "target" / "release" / "examples" / "presenter.exe"
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--only", default=",".join([n for n in SCENARIOS if n != "long"] + ["crash"]))
    ap.add_argument("--exe", type=Path, default=default_exe)
    ap.add_argument("--keep", action="store_true", help="keep the recordings")
    args = ap.parse_args()
    names = args.only.split(",")
    if unknown := [n for n in names if n not in SCENARIOS and n != "crash"]:
        sys.exit(f"unknown scenarios: {unknown}")
    path = RESULTS / "workload.csv"
    rows = list(csv.DictReader(open(path, encoding="utf-8"))) if path.exists() else []
    rev, sha = git_rev(), file_sha256(args.exe)
    for name in names:
        print(name, flush=True)
        row, out = crash(args.exe) if name == "crash" else record(args.exe, name)
        encoder = row.get("encoder") or ("same as code" if name == "crash" else "unknown")
        label = f"engine-only synthetic, this laptop, encoder {encoder}"
        row = dict(row, scenario=name, label=label, opr_commit=rev, binary_sha256=sha, seed=SEED)
        rows = [r for r in rows if r["scenario"] != name] + [row]
        rows.sort(key=lambda r: [*SCENARIOS, "crash"].index(r["scenario"]))
        write_results(rows)
        print({k: row.get(k) for k in COLUMNS[1:]}, flush=True)
        if not args.keep and row["playback"] == "ok":
            out.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
