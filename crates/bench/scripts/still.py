#!/usr/bin/env python3
"""What recording costs on Linux while little happens: python still.py <raw.csv> <rounds> <name>=<session program> ...

Runs the engine's example `session` from two or more builds in turn, on an X server of its own (Xvfb, 1080p), without sound or camera:
processor time, how often its threads wake, and memory. Screens: "still" (nothing is drawn) and "moving" (1400 x 800 at 30 a second).
For the Linux job of compare.yml. Needs Xvfb, ffplay, ffprobe and Cisco's OpenH264 in OPR_DATA_DIR.
"""
import csv, os, re, statistics, subprocess, sys, tempfile, time
from pathlib import Path

out, rounds, builds = Path(sys.argv[1]), int(sys.argv[2]), dict(a.split("=", 1) for a in sys.argv[3:])
COLUMNS = "build,screen,round,cpu_pct,xvfb_pct,wakes_s,rss_mb,pss_mb,peak_mb,frames,bytes".split(",")
SETTLE, SECONDS = 3, 10
TICKS = os.sysconf("SC_CLK_TCK")
MOVING = "ffplay -v error -an -noborder -left 100 -top 100 -f lavfi testsrc2=size=1400x800:rate=30".split()


def cpu(pid):
    """Seconds of processor time so far."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / TICKS


def wakes(pid):
    found = [re.search(r"^voluntary_ctxt_switches:\s+(\d+)", p.read_text(), re.M) for p in Path(f"/proc/{pid}/task").glob("*/status")]
    return sum(int(m[1]) for m in found)


def megabytes(file, key):
    return round(int(re.search(rf"^{key}:\s+(\d+)", Path(file).read_text(), re.M)[1]) / 1024, 1)


def measure(program, screen, env, server):
    drawing = subprocess.Popen(MOVING, env=env, stdin=subprocess.DEVNULL) if screen == "moving" else None
    time.sleep(1.5)
    with tempfile.TemporaryDirectory() as folder:
        video = Path(folder) / "out.mp4"
        recorder = subprocess.Popen([program, "--software", "--out", video], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            recorder.stdin.write("go\n")
            recorder.stdin.flush()
            if not any("STARTED" in line for line in iter(recorder.stdout.readline, "")):
                sys.exit(f"{program} did not start")
            pid = recorder.pid
            time.sleep(SETTLE)
            before = time.monotonic(), cpu(pid), cpu(server), wakes(pid)
            time.sleep(SECONDS)
            after = time.monotonic(), cpu(pid), cpu(server), wakes(pid)
            took, ours, theirs, woken = (b - a for a, b in zip(before, after))
            memory = [megabytes(f"/proc/{pid}/smaps_rollup", k) for k in ("Rss", "Pss")] + [megabytes(f"/proc/{pid}/status", "VmHWM")]
            recorder.communicate("stop\n", timeout=30)
        finally:
            recorder.kill()
            if drawing:
                drawing.kill()
                drawing.wait()
        count = "ffprobe -v error -count_frames -select_streams v -show_entries stream=nb_read_frames -of csv=p=0".split()
        frames = int(subprocess.check_output([*count, video], text=True))
        return [round(100 * ours / took, 2), round(100 * theirs / took, 2), round(woken / took), *memory, frames, video.stat().st_size]


def main():
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "PIPEWIRE_REMOTE")}
    env |= {"XDG_SESSION_TYPE": "x11", "PULSE_SERVER": "unix:/nonexistent", "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent", "SDL_AUDIODRIVER": "dummy"}
    read, write = os.pipe()
    server = subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "1920x1080x24", "-noreset", "-nolisten", "tcp"], pass_fds=[write])
    os.close(write)
    try:
        env["DISPLAY"] = ":" + os.fdopen(read).readline().strip()  # the number and the line end come as two writes
        rows = []
        with open(out, "w", newline="") as raw:
            table = csv.writer(raw)
            table.writerow(COLUMNS)
            for turn in range(rounds):
                for screen in ("still", "moving"):
                    for name in list(builds)[:: 1 if turn % 2 == 0 else -1]:
                        rows.append([name, screen, turn, *measure(builds[name], screen, env, server.pid)])
                        table.writerow(rows[-1])
                        raw.flush()
    finally:
        server.kill()
    print("Medians\n" + "  ".join(COLUMNS))
    for screen in ("still", "moving"):
        for name in builds:
            mine = [r[3:] for r in rows if r[:2] == [name, screen]]
            print(name, screen, len(mine), *(statistics.median(c) for c in zip(*mine)), sep="  ")


main()
