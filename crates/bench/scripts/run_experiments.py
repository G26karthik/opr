#!/usr/bin/env python3
"""Reproduce the OPR compression experiments.

  python run_experiments.py rd      [--scenes a,b] [--set core|extra|all] [--workers 3]
  python run_experiments.py vfr     [--scenes ...]
  python run_experiments.py refine  [--scenes ...]
  python run_experiments.py gop     [--scenes ...]
  python run_experiments.py range   [--scenes ...]
  python run_experiments.py cpu     [--reps 3]
  python run_experiments.py chroma
  python run_experiments.py gen-refs

Needs: ffmpeg (with libx264, libvmaf, amf/nvenc/mf as available) and the release build of this crate
(OPR_BENCH_BIN, FFMPEG, OPR_BENCH_WORK env vars override paths; see common.py). Results append to ../results/*.csv
and finished job ids are skipped, so an interrupted run resumes.
"""
import argparse, csv, itertools, os, statistics, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import *

OUT = WORK / "out"
HW_PIX = "nv12"


def x264(preset, crfs, extra=()):
    return "yuv420p", [(f"crf{c}", ["-c:v", "libx264", "-preset", preset, "-crf", str(c), *extra]) for c in crfs]


def amf_cqp(extra, qps):
    return HW_PIX, [(f"qp{q}", ["-c:v", "h264_amf", "-rc", "cqp", "-qp_i", str(q), "-qp_p", str(q), "-qp_b", str(q), *extra]) for q in qps]


def amf_rate(rc, extra, ladder):
    return HW_PIX, [(f"{k}k", ["-c:v", "h264_amf", "-rc", rc, "-b:v", f"{k}k", "-maxrate", f"{2 * k}k", *extra]) for k in ladder]


def nv_cqp(extra, qps):
    return HW_PIX, [(f"qp{q}", ["-c:v", "h264_nvenc", "-rc", "constqp", "-qp", str(q), *extra]) for q in qps]


def nv_vbr_cq(extra, cqs):
    return HW_PIX, [(f"cq{q}", ["-c:v", "h264_nvenc", "-rc", "vbr", "-cq", str(q), "-b:v", "0", "-maxrate", "40M", *extra]) for q in cqs]


def nv_rate(rc, extra, ladder):
    return HW_PIX, [(f"{k}k", ["-c:v", "h264_nvenc", "-rc", rc, "-b:v", f"{k}k", "-maxrate", f"{k if rc == 'cbr' else 2 * k}k", *extra]) for k in ladder]


def mf(rc, extra, pts):
    if rc == "quality":
        return HW_PIX, [(f"q{q}", ["-c:v", "h264_mf", "-hw_encoding", "0", "-rate_control", "quality", "-quality", str(q), *extra]) for q in pts]
    return HW_PIX, [(f"{k}k", ["-c:v", "h264_mf", "-hw_encoding", "0", "-rate_control", rc, "-b:v", f"{k}k", *extra]) for k in pts]


def oh(usage, rc, pts, extra=None):
    out = []
    for p in pts:
        o = {"usage": usage, "rc": rc}
        if rc == "bitrate":
            o["kbps"] = str(p)
        else:
            o.update({"qp-min": str(p), "qp-max": str(p)})
        o.update(extra or {})
        out.append((f"{'qp' if rc != 'bitrate' else ''}{p}{'k' if rc == 'bitrate' else ''}", o))
    return "i420", out


def av1(kind, pts):
    if kind == "svt10":
        return "yuv420p", [(f"crf{c}", ["-c:v", "libsvtav1", "-preset", "10", "-crf", str(c), "-svtav1-params", "scm=1"]) for c in pts]
    if kind == "svt12":
        return "yuv420p", [(f"crf{c}", ["-c:v", "libsvtav1", "-preset", "12", "-crf", str(c), "-svtav1-params", "scm=1"]) for c in pts]
    if kind == "nvenc":
        return HW_PIX, [(f"qp{q}", ["-c:v", "av1_nvenc", "-rc", "constqp", "-qp", str(q), "-preset", "p5"]) for q in pts]
    return HW_PIX, [(f"qp{q}", ["-c:v", "av1_amf", "-rc", "cqp", "-qp_i", str(q), "-qp_p", str(q), "-usage", "transcoding", "-quality", "balanced"]) for q in pts]


def base_kbps(scene):
    """bitrate of x264 veryfast crf26 on this scene (ladder anchor for rate-controlled modes)."""
    p = RESULTS / "rd.csv"
    if p.exists():
        for r in csv.DictReader(open(p, newline="")):
            if r["scene"] == scene and r["encoder"] == "x264" and r["cfg"] == "veryfast" and r["point"] == "crf26" and r.get("kbps"):
                return float(r["kbps"])
    return 1500.0


def ladder(scene, mult=(0.5, 1, 2, 4)):
    b = base_kbps(scene)
    return [min(30000, max(100, int(round(b * m / 50.0) * 50))) for m in mult]


CRF5 = [18, 22, 26, 30, 34]
QP5 = [20, 24, 28, 32, 36, 40]
QP4 = [22, 27, 32, 37]


def rd_configs(scene, which):
    L = ladder(scene)
    core = {
        ("x264", "veryfast"): x264("veryfast", CRF5),
        ("x264", "medium"): x264("medium", CRF5),
        # x264 frame threading (default on many cores) cripples vertical motion search: same CRF, ~2x bitrate on scrolling. _t1 = -threads 1
        ("x264", "veryfast_t1"): x264("veryfast", CRF5),
        ("x264", "medium_t1"): x264("medium", CRF5),
        ("amf", "cqp_bal"): amf_cqp(["-usage", "transcoding", "-quality", "balanced"], QP5),
        ("amf", "vbr_peak"): amf_rate("vbr_peak", ["-usage", "transcoding", "-quality", "balanced"], L),
        ("nvenc", "cqp_p5"): nv_cqp(["-preset", "p5", "-tune", "hq"], QP5),
        ("nvenc", "vbr_cq_p5"): nv_vbr_cq(["-preset", "p5", "-tune", "hq"], [24, 28, 32, 36]),
        ("mf", "quality"): mf("quality", [], [25, 45, 65, 85]),
        ("oh264", "screen_q"): oh("screen", "quality", QP5),
        ("oh264", "camera_q"): oh("camera", "quality", QP5),
    }
    extra = {
        ("x264", "ultrafast"): x264("ultrafast", CRF5),
        ("x264", "medium_still"): x264("medium", CRF5[:4], ["-tune", "stillimage"]),
        ("amf", "cqp_qual"): amf_cqp(["-usage", "high_quality", "-quality", "quality"], QP4),
        ("amf", "cqp_ll"): amf_cqp(["-usage", "lowlatency", "-quality", "speed"], QP4),
        ("amf", "cbr"): amf_rate("cbr", ["-usage", "transcoding", "-quality", "balanced"], L),
        ("amf", "qvbr"): amf_rate("qvbr", ["-usage", "transcoding", "-quality", "balanced", "-qvbr_quality_level", "28"], L[:3]),
        ("nvenc", "cqp_p1"): nv_cqp(["-preset", "p1", "-tune", "ll"], QP4),
        ("nvenc", "cqp_p7"): nv_cqp(["-preset", "p7", "-tune", "hq"], QP4),
        ("nvenc", "vbr_cq_p5_saq"): nv_vbr_cq(["-preset", "p5", "-tune", "hq", "-spatial-aq", "1"], [24, 28, 32, 36]),
        ("mf", "quality_remote"): mf("quality", ["-scenario", "display_remoting"], [25, 45, 65, 85]),
        ("mf", "cbr"): mf("cbr", [], L),
        ("oh264", "screen_nonrt_q"): oh("screen-nonrt", "quality", QP4),
        ("oh264", "screen_br"): oh("screen", "bitrate", L),
        ("svtav1", "p10"): av1("svt10", [26, 32, 38, 44, 52, 60]),
        ("svtav1", "p12"): av1("svt12", [26, 32, 38, 44, 52, 60]),
        ("av1_nvenc", "cqp_p5"): av1("nvenc", [80, 110, 140, 170]),
        ("av1_amf", "cqp_bal"): av1("amf", [80, 110, 140, 170]),
    }
    lite = {  # reduced set for the video-like scenes (bitrate / cap evidence rather than text quality)
        ("x264", "medium"): x264("medium", [22, 26, 30, 34]),
        ("amf", "cqp_bal"): amf_cqp(["-usage", "transcoding", "-quality", "balanced"], [24, 28, 32, 36]),
        ("nvenc", "cqp_p5"): nv_cqp(["-preset", "p5", "-tune", "hq"], [24, 28, 32, 36]),
        ("mf", "quality"): mf("quality", [], [25, 45, 65, 85]),
        ("oh264", "screen_q"): oh("screen", "quality", [24, 28, 32, 36]),
    }
    extra2 = {k: v for k, v in extra.items() if k not in {("amf", "qvbr"), ("amf", "cbr"), ("nvenc", "vbr_cq_p5_saq"), ("mf", "cbr"), ("oh264", "screen_nonrt_q"), ("oh264", "screen_br")}}
    prio = {k: core[k] for k in (("x264", "veryfast_t1"), ("amf", "cqp_bal"), ("nvenc", "cqp_p5"), ("oh264", "screen_q"))}  # anchor + QP40 points
    d = {"core": core, "extra": extra, "lite": lite, "extra2": extra2, "prio": prio}.get(which) or {**core, **extra}
    return d


def mk_job(exp, scene, enc, cfg, pt, pix_or_pts, gop=150, **kw):
    pix, args = pix_or_pts
    j = dict(id=f"{exp}__{scene}__{enc}_{cfg}__{pt}", exp=exp, scene=scene, encoder=enc, cfg=cfg, point=pt, gop=gop, pix=pix)
    j.update(kw)
    if isinstance(args, dict):
        j["oh"] = args
        j["oh"]["gop"] = str(gop)
    else:
        j["args"] = args
    return j


def rd_jobs(scenes, which):
    jobs = []
    for s in scenes:
        for (enc, cfg), (pix, pts) in rd_configs(s, which).items():
            for pt, args in pts:
                jobs.append(mk_job("rd", s, enc, cfg, pt, (pix, args), **({"threads": 1} if cfg.endswith("_t1") else {})))
    return jobs


def run_jobs(jobs, csv_name, workers, quality=True, **kw):
    path = RESULTS / csv_name
    done = done_ids(path)
    todo = [j for j in jobs if j["id"] not in done]
    print(f"{csv_name}: {len(todo)} to run, {len(jobs) - len(todo)} done", flush=True)
    n = [0]

    def one(j):
        r = measure(j, OUT, path, FIELDS, quality=quality, **kw)
        n[0] += 1
        print(f"[{n[0]}/{len(todo)}] {j['id']} kbps={r.get('kbps')} vmaf={r.get('vmaf')} ssim_e={r.get('ssim_edge')} {r.get('error', '')[:120]}", flush=True)

    with ThreadPoolExecutor(workers) as ex:
        list(ex.map(one, todo))


def vfr_jobs(scenes):
    jobs = []
    vf = "mpdecimate=hi=0:lo=0:frac=0"
    cfgs = {
        ("x264", "veryfast"): x264("veryfast", [22, 28, 34]),
        ("amf", "cqp_bal"): amf_cqp(["-usage", "transcoding", "-quality", "balanced"], [24, 32]),
        ("nvenc", "cqp_p5"): nv_cqp(["-preset", "p5", "-tune", "hq"], [24, 32]),
        ("mf", "quality"): mf("quality", [], [40, 80]),
    }
    for s in scenes:
        L = ladder(s)[1:3]
        cfgs2 = dict(cfgs)
        cfgs2[("amf", "vbr_peak")] = amf_rate("vbr_peak", ["-usage", "transcoding", "-quality", "balanced"], L)
        cfgs2[("amf", "cbr")] = amf_rate("cbr", ["-usage", "transcoding", "-quality", "balanced"], L)
        cfgs2[("nvenc", "vbr_cq_p5")] = nv_vbr_cq(["-preset", "p5", "-tune", "hq"], [26, 34])
        cfgs2[("nvenc", "cbr_p5")] = nv_rate("cbr", ["-preset", "p5", "-tune", "hq"], L)
        for (enc, cfg), (pix, pts) in cfgs2.items():
            for pt, args in pts:
                for mode in ("cfr", "vfr"):
                    jobs.append(mk_job("vfr", s, enc, cfg, f"{pt}_{mode}", (pix, args), vf=vf if mode == "vfr" else None, vfr=(mode == "vfr")))
    return jobs


def refine_jobs(scenes):
    jobs = []
    x264p = "aq-mode=0:mbtree=0:bframes=0:keyint=150:min-keyint=150"
    for s in scenes:
        def plan(name, qm, qr, hold, area=0.0):
            p = WORK / "plans" / f"{s}_{name}.zones"
            p.parent.mkdir(parents=True, exist_ok=True)
            if not p.exists():
                subprocess.run([BIN, "plan", s, str(W), str(H), str(FPS), str(SECS), "--qp-motion", str(qm), "--qp-refine", str(qr), "--hold-ms", str(hold), "--min-area", str(area), "--zones", "--out", str(p)], check=True, capture_output=True)
            return p.read_text().strip()
        for q in (20, 24, 28, 32, 36, 40):
            p = plan(f"const{q}", q, q, 200)
            jobs.append(mk_job("refine", s, "x264", "veryfast_const", f"qp{q}", ("yuv420p", ["-c:v", "libx264", "-preset", "veryfast", "-x264-params", f"zones={p}:{x264p}"]), gop=0, per_frame=str(WORK / "pf" / f"refine_{s}_const{q}.csv")))
        for qm, qr, hold in [(32, 20, 200), (32, 24, 200), (36, 20, 200), (36, 24, 200), (40, 22, 200), (40, 26, 200), (36, 24, 100), (36, 24, 400), (40, 24, 600), (44, 24, 200)]:
            name = f"m{qm}_r{qr}_h{hold}"
            p = plan(name, qm, qr, hold)
            jobs.append(mk_job("refine", s, "x264", "veryfast_refine", name, ("yuv420p", ["-c:v", "libx264", "-preset", "veryfast", "-x264-params", f"zones={p}:{x264p}"]), gop=0, per_frame=str(WORK / "pf" / f"refine_{s}_{name}.csv")))
        # area-aware: only frames with >= 15% / 50% of the screen dirty count as motion (local edits keep the base QP)
        for area in (0.15, 0.5):
            for qm, qr, hold in [(32, 24, 200), (36, 24, 200), (40, 26, 200)]:
                name = f"a{int(area * 100)}_m{qm}_r{qr}_h{hold}"
                p = plan(name, qm, qr, hold, area)
                jobs.append(mk_job("refine", s, "x264", "veryfast_refine", name, ("yuv420p", ["-c:v", "libx264", "-preset", "veryfast", "-x264-params", f"zones={p}:{x264p}"]), gop=0, per_frame=str(WORK / "pf" / f"refine_{s}_{name}.csv")))
    return jobs


def refine_oh_jobs(scenes):
    """Same experiment through the openh264 crate (per-frame QP via SetOption in RC-off mode; in RC quality mode later QP-range changes are ignored), the BSD-licensed software path."""
    jobs = []
    for s in scenes:
        def plan(name, qm, qr, hold, area=0.0):
            p = WORK / "plans" / f"{s}_{name}.txt"
            p.parent.mkdir(parents=True, exist_ok=True)
            if not p.exists():
                subprocess.run([BIN, "plan", s, str(W), str(H), str(FPS), str(SECS), "--qp-motion", str(qm), "--qp-refine", str(qr), "--hold-ms", str(hold), "--min-area", str(area), "--out", str(p)], check=True, capture_output=True)
            return str(p)
        for q in (24, 28, 32, 36, 40):
            jobs.append(mk_job("refine_oh", s, "oh264", "screen_const", f"qp{q}", ("i420", {"usage": "screen", "rc": "off", "plan": plan(f"oh_const{q}", q, q, 200)}), gop=150, per_frame=str(WORK / "pf" / f"refineoh_{s}_const{q}.csv")))
        for qm, qr, hold, area in [(32, 24, 200, 0.0), (36, 24, 200, 0.0), (40, 26, 200, 0.0), (36, 24, 200, 0.15), (40, 26, 200, 0.15), (36, 24, 200, 0.5)]:
            name = f"{'a%d_' % int(area * 100) if area else ''}m{qm}_r{qr}_h{hold}"
            jobs.append(mk_job("refine_oh", s, "oh264", "screen_refine", name, ("i420", {"usage": "screen", "rc": "off", "plan": plan("oh_" + name, qm, qr, hold, area)}), gop=150, per_frame=str(WORK / "pf" / f"refineoh_{s}_{name}.csv")))
    return jobs


def gop_jobs(scenes):
    jobs = []
    for s in scenes:
        for g in (60, 150, 300, 600):
            for (enc, cfg), (pix, pts) in {
                ("x264", "veryfast"): x264("veryfast", [26]),
                ("x264", "medium"): x264("medium", [26]),
                ("nvenc", "cqp_p5"): nv_cqp(["-preset", "p5", "-tune", "hq"], [28]),
                ("amf", "cqp_bal"): amf_cqp(["-usage", "transcoding", "-quality", "balanced"], [28]),
                ("nvenc", "vbr_cq_p5"): nv_vbr_cq(["-preset", "p5", "-tune", "hq"], [30]),
            }.items():
                for pt, args in pts:
                    jobs.append(mk_job("gop", s, enc, cfg, f"{pt}_g{g}", (pix, args), gop=g))
    return jobs


def range_jobs(scenes):
    jobs = []
    for s in scenes:
        for rng in ("limited", "full"):
            for (enc, cfg), (pix, pts) in {("x264", "veryfast"): x264("veryfast", [22, 28]), ("nvenc", "cqp_p5"): nv_cqp(["-preset", "p5", "-tune", "hq"], [24, 30])}.items():
                for pt, args in pts:
                    jobs.append(mk_job("range", s, enc, cfg, f"{pt}_{rng}", (pix, args), range=rng))
    return jobs


def cpu_run(scene, enc, cfg, threads, mask, args_or_oh, rep):
    j = dict(id=f"cpu__{scene}__{enc}_{cfg}__t{threads}__r{rep}", exp="cpu", scene=scene, encoder=enc, cfg=cfg, point=f"r{rep}", threads=threads, gop=150, pix="yuv420p")
    if isinstance(args_or_oh, dict):
        j["oh"] = dict(args_or_oh, threads=str(threads), gop="150")
    else:
        j["args"] = args_or_oh
    return j


def cpu(reps, scenes):
    path = RESULTS / "cpu.csv"
    done = done_ids(path)
    cases = []
    for s in scenes:
        for t, mask in ((2, "0x5"), (4, "0x55")):  # logical CPUs 0,2 / 0,2,4,6 = distinct physical cores (SMT pairs 0-1, 2-3, ...)
            for preset in ("ultrafast", "superfast", "veryfast", "faster", "medium"):
                cases.append((s, "x264", preset, t, mask, ["-c:v", "libx264", "-preset", preset, "-crf", "26"]))
            for name, o in (("screen_rt_med", {"usage": "screen", "rc": "quality", "qp-min": "26", "qp-max": "26", "complexity": "medium"}),
                            ("screen_rt_low", {"usage": "screen", "rc": "quality", "qp-min": "26", "qp-max": "26", "complexity": "low"}),
                            ("camera_rt_med", {"usage": "camera", "rc": "quality", "qp-min": "26", "qp-max": "26", "complexity": "medium"})):
                cases.append((s, "oh264", name, t, mask, o))
            cases.append((s, "mf", "quality65_sw", t, mask, ["-c:v", "h264_mf", "-hw_encoding", "0", "-rate_control", "quality", "-quality", "65"]))
            cases.append((s, "svtav1", "p12", t, mask, ["-c:v", "libsvtav1", "-preset", "12", "-crf", "35", "-svtav1-params", "scm=1"]))
    for rep in range(reps):
        for (s, enc, cfg, t, mask, a) in cases:
            j = cpu_run(s, enc, cfg, t, mask, a, rep)
            if j["id"] in done:
                continue
            if enc == "oh264":
                j["oh"]["threads"] = str(t)
            elif enc == "x264":
                j["args"] = a
            # CPU runs: no quality metrics except bitrate; encoder pinned to mask CPUs
            r = measure(j, OUT, path, FIELDS, mask=mask, quality=False)
            print(f"cpu {s} {enc} {cfg} t={t} rep={rep} cpu_s={r.get('cpu_s')} rtime={r.get('rtime')} kbps={r.get('kbps')} load={r.get('sys_load_pct')}", flush=True)


def chroma(scenes):
    path = RESULTS / "chroma.csv"
    if path.exists():
        path.unlink()
    for s in scenes:
        r = run([BIN, "chroma", s, W, H, "--frames", "60,200,400"])
        for line in r.stdout.strip().splitlines():
            f = line.split(",")
            d = dict(kv.split("=") for kv in f[2:])
            append_csv(path, dict(scene=f[0], variant=f[1], **d), ["scene", "variant", "psnr_all", "psnr_edge", "mae_edge", "bad_edge", "psnr_coloredge", "mae_coloredge", "bad_coloredge"])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("exp")
    ap.add_argument("--scenes", default=",".join(SCENES))
    ap.add_argument("--set", default="core")
    ap.add_argument("--workers", type=int, default=3)
    ap.add_argument("--reps", type=int, default=3)
    a = ap.parse_args()
    scenes = a.scenes.split(",")
    for s in scenes:
        ensure_ref(s)
    if a.exp == "gen-refs":
        return
    if a.exp == "rd":
        # x264 veryfast first: its bitrates anchor the rate-controlled ladders
        first = [j for j in rd_jobs(scenes, "core") if j["encoder"] == "x264" and j["cfg"] == "veryfast"]
        run_jobs(first, "rd.csv", a.workers)
        run_jobs(rd_jobs(scenes, a.set), "rd.csv", a.workers)
    elif a.exp == "vfr":
        run_jobs([j for j in vfr_jobs(scenes)], "vfr.csv", a.workers)
    elif a.exp == "refine":
        run_jobs(refine_jobs(scenes), "refine.csv", a.workers)
    elif a.exp == "refine_t1":
        keep = {f"qp{q}" for q in (20, 24, 28, 32, 36, 40)} | {"m36_r24_h200", "m32_r24_h200", "m40_r26_h200", "a15_m36_r24_h200", "a15_m40_r26_h200"}
        jobs = [j for j in refine_jobs(scenes) if j["point"] in keep]
        for j in jobs:
            j["threads"] = 1
            j["cfg"] = j["cfg"].replace("veryfast", "veryfast_t1")
            j["id"] = j["id"].replace("refine__", "refine_t1__").replace("x264_veryfast", "x264_veryfast_t1")
        run_jobs(jobs, "refine_t1.csv", a.workers)
    elif a.exp == "refine_oh":
        run_jobs(refine_oh_jobs(scenes), "refine_oh.csv", a.workers)
    elif a.exp == "gop":
        run_jobs(gop_jobs(scenes), "gop.csv", a.workers)
    elif a.exp == "range":
        ensure_ref(scenes[0], "full")
        for s in scenes:
            ensure_ref(s, "full")
        run_jobs(range_jobs(scenes), "range.csv", a.workers)
    elif a.exp == "cpu":
        cpu(a.reps, scenes)
    elif a.exp == "chroma":
        chroma(scenes)


if __name__ == "__main__":
    main()
