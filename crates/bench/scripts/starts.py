"""How long a recording takes to start: python crates/bench/scripts/starts.py <out folder> <trials> name=<opr.exe> ...

The first recording a computer makes is the slow one, so compare.yml asks many new computers, each with another version first.

Only on a hosted Windows computer: it presses the shortcut and records the screen. The versions take turns. Each trial starts a
fresh copy of the program, as after an unpack, and records about 4 s. `late` is the time between the two presses less the
length of the recording: how long after the first press nothing was recorded. A build that knows OPR_TRACE_START also says
when each step of its start was done. `stall` is the longest the computer kept this script waiting during the trial.
"""
import csv, ctypes, importlib, json, os, re, shutil, struct, subprocess, sys, threading, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[3] / "packaging"))
release = importlib.import_module("try")


def now():
    """Seconds on the clock OPR stamps with."""
    ticks, frequency = ctypes.c_int64(), ctypes.c_int64()
    ctypes.windll.kernel32.QueryPerformanceCounter(ctypes.byref(ticks))
    ctypes.windll.kernel32.QueryPerformanceFrequency(ctypes.byref(frequency))
    return ticks.value / frequency.value


def length(mp4):
    """The length of a recording in seconds, from its movie header."""
    data = mp4.read_bytes()
    at = data.rindex(b"mvhd") + 4  # the last one: the first is of the file as it stands while recording
    long = data[at] == 1
    scale, duration = struct.unpack_from(">IQ" if long else ">II", data, at + (20 if long else 12))
    return duration / scale


def heartbeat(longest):
    last = now()
    while True:
        time.sleep(0.01)
        longest[0], last = max(longest[0], now() - last), now()


def trial(program, work):
    (work / "videos").mkdir(parents=True)
    shutil.copy(program, work / "opr.exe")
    (work / "settings.json").write_text(json.dumps({"countdown": False, "folder": str(work / "videos")}))
    env = os.environ | {"OPR_CONFIG_DIR": str(work), "OPR_DATA_DIR": str(work / "data"), "OPR_TRACE_START": "1"}
    stall = [0.0]
    with open(work / "log.txt", "w") as log:
        running = subprocess.Popen([work / "opr.exe"], env=env, stdout=log, stderr=log)
        try:
            time.sleep(6)
            threading.Thread(target=heartbeat, args=(stall,), daemon=True).start()
            pressed = now()
            release.press()
            time.sleep(6)
            stopped = now()
            release.press()
            time.sleep(4)
            assert running.poll() is None, f"the program ended with {running.returncode}"
        finally:
            running.terminate()
            running.wait()
    files = list((work / "videos").glob("*.mp4"))
    assert len(files) == 1, f"{len(files)} recordings"
    row = {"late": stopped - pressed - length(files[0]), "stall": stall[0]}
    for step, at in re.findall(r"^start: (.+) at (\d+) ms$", (work / "log.txt").read_text(errors="replace"), re.M):
        row.setdefault(step, int(at) / 1000 - pressed)
    return row


def main():
    assert os.environ.get("GITHUB_ACTIONS") == "true", "only for a hosted computer: this takes over the keyboard and the screen"
    out, trials = Path(sys.argv[1]).resolve(), int(sys.argv[2])
    programs = [arg.split("=", 1) for arg in sys.argv[3:]]
    out.mkdir(parents=True, exist_ok=True)
    moving = subprocess.Popen([sys.executable, "-c", release.MOVING])
    rows = []
    try:
        time.sleep(3)
        for i in range(trials):
            for name, program in programs:
                try:
                    row = trial(Path(program), out / "work" / f"{name}-{i}")
                except (AssertionError, ValueError) as failed:
                    row = {"failed": str(failed)}
                rows.append({"version": name, "trial": i} | row)
                print(" ".join(f"{k}={v:.2f}" if isinstance(v, float) else f"{k}={v}" for k, v in rows[-1].items()), flush=True)
    finally:
        moving.kill()
    columns = list(dict.fromkeys(k for row in rows for k in row))
    with open(out / "starts.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.DictWriter(file, columns)
        writer.writeheader()
        writer.writerows({k: round(v, 3) if isinstance(v, float) else v for k, v in row.items()} for row in rows)
    for name, _ in programs:
        late = sorted(r["late"] for r in rows if r["version"] == name and "late" in r)
        if late:
            print(f"{name}: {len(late)} of {trials} recorded; late median {late[len(late) // 2]:.2f} s, "
                  f"worst {late[-1]:.2f} s, over 1 s in {sum(x > 1 for x in late)}")


if __name__ == "__main__":
    main()
