#!/usr/bin/env python
"""Offline policy benchmark: no screen, no recorder, same engine.

A scene (opr-bench gen, with the frame marker the live player draws) goes through the engine's real
Scheduler on a virtual clock and its real Windows encoder (ignored test `offline` in
crates/engine/src/platform/windows/video/offline.rs). The stream is decoded with ffmpeg, and
`opr-bench metric --pts` compares what a viewer sees (every frame stays until the next one) with the
exact picture. One row per scene and setting goes to the CSV.

  python offline.py run --scenes all --encoder amd --quality automatic [--setting name] [--env OPR_X=1 ...]
  python offline.py table [csv]          # kbit/s and SSIM-edge, rest only, worst 5 %, per scene and setting

  --encoder amd|nvidia|soft   hardware encoder of that vendor's adapter, or the Microsoft software encoder
  --env KEY=VALUE             handed to the test; the scheduler knobs of the experiments
                              (OPR_OFFLINE_CHEAPER=1 opens a hardware encoder without its effort setting)

Needs the engine tests built (CARGO_TARGET_DIR=... cargo test -p opr-engine --no-run) and opr-bench
(cargo build --release in crates/bench). Everything runs below normal priority, one job at a time.
Stdlib only. Each row carries the binary's SHA-256, the git commit and a configuration hash; a CSV is not resumed across them.
"""
import argparse, csv, glob, math, os, re, statistics, subprocess, sys, time
from pathlib import Path

from common import file_sha256, git_rev, identity, script_version

HERE = Path(__file__).resolve().parent
TARGET = Path(os.environ["CARGO_TARGET_DIR"])
BENCH = TARGET / "release" / "opr-bench.exe"
FFMPEG = os.environ.get("FFMPEG", r"C:\ffmpeg\bin\ffmpeg.exe")
WORK = Path(os.environ.get("OFFLINE_WORK", HERE.parents[2] / "bench-out" / "offline"))
SCENES = ["staticdoc", "codetyping", "slides", "browserscroll", "desktop", "rapidmotion", "webcamoverlay", "avsync"]
# OFFLINE_SIZE=2560x1440 OFFLINE_FPS=60 OFFLINE_SECONDS=10 for other geometries (handed to the test as OPR_OFFLINE_SIZE/FPS)
W, H = map(int, os.environ.get("OFFLINE_SIZE", "1920x1080").split("x"))
FPS, SECONDS = int(os.environ.get("OFFLINE_FPS", 30)), int(os.environ.get("OFFLINE_SECONDS", 20))
BELOW_NORMAL = 0x4000
REST_MS = 500  # a picture counts as at rest when it has not changed for at least this long (ms)
FIELDS = ["scene", "encoder", "quality", "setting", "kbps", "frames", "keys", "ssim", "ssim_rest", "ssim_w5", "ssim_coded",
          "psnr", "psnr_rest", "psnr_w5", "rest_share", "mean_qp", "max_frame_kb", "ms_frame", "seconds", "error", "recorder_sha256", "recorder_version", "opr_commit", "config_sha256", "identity"]


def engine_test():
    if os.environ.get("OFFLINE_EXE"):
        return os.environ["OFFLINE_EXE"]
    exes = glob.glob(str(TARGET / "debug" / "deps" / "opr_engine-*.exe"))
    return max(exes, key=os.path.getmtime)


def reference_encode(scene, qp, prefix):
    """The comparison encoder: every picture at constant quality through ffmpeg's AMD encoder, as a recorder
    without frame skipping does. Writes the same files as the engine's test."""
    gen = subprocess.Popen([str(BENCH), "gen", scene, str(W), str(H), str(FPS), str(SECONDS), "--pix", "bgra", "--marker"],
                           stdout=subprocess.PIPE, creationflags=BELOW_NORMAL)
    enc = subprocess.run([FFMPEG, "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-",
                          "-vf", "scale=out_color_matrix=bt709:out_range=tv,format=nv12", "-c:v", "h264_amf", "-quality", "quality",
                          "-rc", "cqp", "-qp_i", str(qp), "-qp_p", str(qp), "-bf", "0", "-g", "250", "-f", "h264", f"{prefix}.h264"],
                         stdin=gen.stdout, capture_output=True, text=True, creationflags=BELOW_NORMAL)
    gen.stdout.close()
    gen.wait()
    if enc.returncode:
        return enc.stderr[-400:].replace("\n", " ")
    probe = subprocess.run([FFMPEG.replace("ffmpeg.exe", "ffprobe.exe"), "-v", "error", "-show_entries", "packet=size,flags", "-of", "csv=p=0",
                            f"{prefix}.h264"], capture_output=True, text=True).stdout.split()
    packets = [p.split(",") for p in probe]
    Path(f"{prefix}.pts").write_text("\n".join(str(i * 1_000_000_000 // FPS) for i in range(len(packets))))
    Path(f"{prefix}.csv").write_text("pts,bytes,key,qp\n" + "\n".join(f"{i},{p[0]},{int('K' in p[1])},{qp}" for i, p in enumerate(packets)) + "\n")


def run_one(scene, encoder, quality, setting, env, out):
    out.parent.mkdir(parents=True, exist_ok=True)
    prefix = out.with_suffix("")
    if encoder == "ffmpeg-amf":  # the quality argument is the quantiser
        if failure := reference_encode(scene, int(quality), prefix):
            return {"error": failure}
        return measure(scene, prefix)
    penv = dict(os.environ, OPR_OFFLINE_OUT=str(prefix), OPR_OFFLINE_ENCODER=encoder, OPR_OFFLINE_QUALITY=quality,
                OPR_OFFLINE_SIZE=f"{W}x{H}", OPR_OFFLINE_FPS=str(FPS), **env)
    gen = subprocess.Popen([str(BENCH), "gen", scene, str(W), str(H), str(FPS), str(SECONDS), "--pix", "bgra", "--marker"],
                           stdout=subprocess.PIPE, creationflags=BELOW_NORMAL)
    test = subprocess.run([engine_test(), "--ignored", "--exact", "platform::windows::video::offline::offline", "--nocapture"],
                          stdin=gen.stdout, env=penv, capture_output=True, text=True, creationflags=BELOW_NORMAL)
    gen.stdout.close()
    gen.wait()
    if test.returncode:
        return {"error": (test.stdout + test.stderr)[-400:].replace("\n", " ")}
    row = measure(scene, prefix)
    if m := re.search(r"([\d.]+) ms per frame", test.stdout):  # encode and finish, fed flat out
        row["ms_frame"] = m.group(1)
    return row


def measure(scene, prefix):
    dec = subprocess.Popen([FFMPEG, "-v", "error", "-f", "h264", "-i", f"{prefix}.h264", "-fps_mode", "passthrough", "-pix_fmt", "nv12",
                            "-f", "rawvideo", "-"], stdout=subprocess.PIPE, creationflags=BELOW_NORMAL)
    metric = subprocess.run([str(BENCH), "metric", scene, str(W), str(H), str(FPS), str(SECONDS), "--marker", "--pts", f"{prefix}.pts",
                             "--per-frame", f"{prefix}.ticks.csv"], stdin=dec.stdout, capture_output=True, text=True,
                            creationflags=BELOW_NORMAL)
    dec.stdout.close()
    dec.wait()
    if metric.returncode:
        return {"error": metric.stderr[-400:].replace("\n", " ")}
    return summarise(prefix)


def mean(v):
    v = [x for x in v if not math.isnan(x)]
    return statistics.fmean(v) if v else math.nan


def summarise(prefix):
    packets = list(csv.DictReader(open(f"{prefix}.csv")))
    ticks = list(csv.DictReader(open(f"{prefix}.ticks.csv")))
    col = lambda name, rows=ticks: [float(r[name]) for r in rows]
    rest = [r for r in ticks if float(r["since_ms"]) >= REST_MS]
    coded = [r for i, r in enumerate(ticks) if i == 0 or r["shown"] != ticks[i - 1]["shown"]]
    worst = lambda name: mean(sorted(x for x in col(name) if not math.isnan(x))[: max(1, len(ticks) // 20)])
    sizes = [int(p["bytes"]) for p in packets]
    return {"kbps": round(sum(sizes) * 8 / len(ticks) * FPS / 1000, 1), "frames": len(packets), "keys": sum(p["key"] == "1" for p in packets),
            "ssim": round(mean(col("ssim_edge")), 5), "ssim_rest": round(mean(col("ssim_edge", rest)), 5) if rest else "",
            "ssim_w5": round(worst("ssim_edge"), 5), "ssim_coded": round(mean(col("ssim_edge", coded)), 5),
            "psnr": round(mean(col("psnr_edge")), 3), "psnr_rest": round(mean(col("psnr_edge", rest)), 3) if rest else "",
            "psnr_w5": round(worst("psnr_edge"), 3), "rest_share": round(len(rest) / len(ticks), 3),
            "mean_qp": round(statistics.fmean(int(p["qp"]) for p in packets), 1), "max_frame_kb": round(max(sizes) / 1000, 1)}


def provenance(encoder, quality, setting, env):
    """The encoding binary (the engine's test, or ffmpeg for the comparison encoder), the commit and the configuration."""
    exe = FFMPEG if encoder == "ffmpeg-amf" else engine_test()
    env = {**{k: v for k, v in os.environ.items() if k.startswith("OPR_")}, **env}
    config = dict(encoder=encoder, quality=quality, setting=setting, env=env, resolution=f"{W}x{H}", fps=FPS, seconds=SECONDS,
                  scenes=SCENES, script=script_version(__file__, HERE / "common.py", BENCH))
    return identity(file_sha256(exe), "", git_rev(), config)


def key(r):
    return r["encoder"], r["quality"], r["setting"]


def check_identity(rows, row):
    """Rows of one setting come from one binary, commit and configuration; anything else is neither resumed nor added."""
    if any(key(r) == key(row) and r.get("identity") != row["identity"] for r in rows):
        raise SystemExit(f"{' '.join(key(row))}: the CSV holds rows of another binary, commit or configuration: use another --csv or --setting")


def label(r):
    return " ".join(key(r)) + (f" [{r['identity'][:8]}]" if r.get("identity") else "")


def selftest():
    row = dict(identity("a" * 64, "", "r1", {"setting": "-"}), encoder="amd", quality="automatic", setting="-", scene="slides")
    check_identity([row, dict(row, setting="x", identity="other")], row)
    for old in (dict(row, identity=identity("b" * 64, "", "r1", {})["identity"]), {k: row[k] for k in ("encoder", "quality", "setting")}):
        try:
            check_identity([old], row)
            raise AssertionError(f"mixed with {old}")
        except SystemExit:
            pass
    assert label(row) != label(dict(row, identity="b" * 64))
    print("selftest ok")


def run(a):
    scenes = SCENES if a.scenes == "all" else a.scenes.split(",")
    env = dict(kv.split("=", 1) for kv in a.env)
    setting = a.setting or "-"
    rows, new = [], not Path(a.csv).exists()
    if not new:
        with open(a.csv, newline="") as f:
            reader = csv.DictReader(f)
            if reader.fieldnames != FIELDS:
                raise SystemExit(f"{a.csv} has other columns than this script writes: use another --csv")
            rows = list(reader)
    prov = provenance(a.encoder, a.quality, setting, env)
    check_identity(rows, dict(prov, encoder=a.encoder, quality=a.quality, setting=setting))
    done = {(r["scene"], r["encoder"], r["quality"], r["setting"]) for r in rows if not r["error"]}
    for scene in scenes:
        if (scene, a.encoder, a.quality, setting) in done and not a.force:
            continue
        start = time.time()
        row = run_one(scene, a.encoder, a.quality, setting, env, WORK / "runs" / f"{scene}-{a.encoder}-{a.quality}-{setting}.h264")
        row.update(scene=scene, encoder=a.encoder, quality=a.quality, setting=setting, seconds=round(time.time() - start, 1), **prov)
        with open(a.csv, "a", newline="") as f:
            w = csv.DictWriter(f, FIELDS, restval="")
            if new:
                w.writeheader()
                new = False
            w.writerow(row)
        print({k: row.get(k, "") for k in ("scene", "setting", "kbps", "ssim", "ssim_rest", "ssim_w5", "ms_frame", "error")}, flush=True)


def table(a):
    rows = list(csv.DictReader(open(a.csv)))
    for key in ("kbps", "ssim", "ssim_rest", "ssim_w5"):
        print(f"\n{key}")
        settings = sorted({label(r) for r in rows})
        scenes = [s for s in SCENES if any(r["scene"] == s for r in rows)]
        print("setting".ljust(36), *[s[:9].rjust(9) for s in scenes])
        for st in settings:
            cells = []
            for s in scenes:
                m = [r for r in rows if r["scene"] == s and label(r) == st]
                cells.append((m[-1][key] if m and not m[-1]["error"] else "").rjust(9))
            print(st.ljust(36), *cells)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--scenes", default="all")
    r.add_argument("--encoder", default="amd")
    r.add_argument("--quality", default="automatic")
    r.add_argument("--setting")
    r.add_argument("--env", action="append", default=[])
    r.add_argument("--csv", default=str(WORK / "offline.csv"))
    r.add_argument("--force", action="store_true")
    t = sub.add_parser("table")
    t.add_argument("csv", nargs="?", default=str(WORK / "offline.csv"))
    sub.add_parser("selftest")
    a = p.parse_args()
    {"run": run, "table": table, "selftest": lambda _: selftest()}[a.cmd](a)
