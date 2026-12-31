#!/usr/bin/env python3
"""Turn results/*.csv into the tables used in docs/dev/research/compression.md.

  python analyze.py rd | vfr | refine | gop | range | cpu | chroma | scenes
"""
import csv, math, statistics, sys
from collections import defaultdict
from pathlib import Path

RES = Path(__file__).resolve().parent.parent / "results"
NUM = ["kbps", "bytes", "ssim_all", "ssim_y", "vmaf", "vmaf_min", "psnr_y", "psnr_edge", "ssim_edge", "gms_edge", "psnr_uv_edge",
       "psnr_edge_w5", "ssim_edge_w5", "gms_edge_w5", "cpu_s", "rtime", "wall_s", "sys_load_pct", "gop", "threads", "enc_fps"]
QUAL = ["ssim_edge", "gms_edge", "vmaf"]


def load(name):
    rows = []
    for r in csv.DictReader(open(RES / name, newline="", encoding="utf-8")):
        if r.get("error"):
            continue
        for k in NUM:
            try:
                r[k] = float(r[k])
            except (KeyError, ValueError):
                r[k] = float("nan")
        rows.append(r)
    return rows


def interp(pts, target):
    """pts: [(quality, kbps)], log-linear in kbps over quality; None outside the measured range."""
    pts = sorted((q, k) for q, k in pts if q == q and k == k and k > 0)
    for (q0, k0), (q1, k1) in zip(pts, pts[1:]):
        if q0 <= target <= q1 and q1 > q0:
            t = (target - q0) / (q1 - q0)
            return math.exp(math.log(k0) + t * (math.log(k1) - math.log(k0)))
    return None


def gmean(v):
    v = [x for x in v if x and x > 0]
    return math.exp(sum(math.log(x) for x in v) / len(v)) if v else float("nan")


def fmt(x, p=2):
    return "-" if x is None or x != x else f"{x:.{p}f}"


def rd(anchor=("x264", "veryfast_t1"), tiers=("crf22", "crf26", "crf30")):
    rows = load("rd.csv")
    by = defaultdict(list)
    for r in rows:
        by[(r["scene"], r["encoder"], r["cfg"])].append(r)
    scenes = sorted({k[0] for k in by})
    cfgs = sorted({(k[1], k[2]) for k in by})
    # relative bitrate vs anchor at matched quality, per quality metric
    rel = {m: defaultdict(list) for m in QUAL}
    absk = defaultdict(dict)  # (enc,cfg) -> scene -> kbps at anchor crf26 quality (ssim_edge)
    for s in scenes:
        a = {r["point"]: r for r in by.get((s, *anchor), [])}
        for m in QUAL:
            for t in tiers:
                if t not in a or a[t][m] != a[t][m]:
                    continue
                tgt = a[t][m]
                for (enc, cfg) in cfgs:
                    pts = [(r[m], r["kbps"]) for r in by.get((s, enc, cfg), [])]
                    k = interp(pts, tgt)
                    if k:
                        rel[m][(enc, cfg)].append(k / a[t]["kbps"])
                        if m == "ssim_edge" and t == "crf26":
                            absk[(enc, cfg)][s] = k
    def rel_over(scs, m):
        out = {}
        for c in cfgs:
            vals = []
            for s in scs:
                a = {r["point"]: r for r in by.get((s, *anchor), [])}
                for t in tiers:
                    if t not in a or a[t][m] != a[t][m]:
                        continue
                    k = interp([(r[m], r["kbps"]) for r in by.get((s, *c), [])], a[t][m])
                    if k:
                        vals.append(k / a[t]["kbps"])
            if len(vals) >= 2 * len(scs):  # require (nearly) every scene x tier covered so rows stay comparable
                out[c] = gmean(vals)
        return out
    sets = [("S2 codetyping+browserscroll", ("codetyping", "browserscroll")), ("S4 staticdoc+codetyping+slides+browserscroll", ("staticdoc", "codetyping", "slides", "browserscroll")), ("V desktop+rapidmotion+webcamoverlay", ("desktop", "rapidmotion", "webcamoverlay"))]
    print("## Relative bitrate at matched quality vs x264 veryfast -threads 1 (geometric mean over scenes x 3 quality tiers; <1 = smaller file; '-' = not measured on all scenes of the set)\n")
    cols = [(n, m, rel_over(sc_, m)) for n, sc_ in sets for m in ("ssim_edge", "vmaf")]
    print("| encoder | config | " + " | ".join(f"{n.split()[0]} {m}" for n, m, _ in cols) + " |")
    print("|---|---|" + "---|" * len(cols))
    order = sorted(cfgs, key=lambda c: cols[0][2].get(c, cols[2][2].get(c, 9)))
    for c in order:
        print(f"| {c[0]} | {c[1]} | " + " | ".join(fmt(col[2].get(c)) for col in cols) + " |")
    print("\n## kbps needed to match x264 veryfast crf26 text quality (ssim_edge) per scene\n")
    print("| encoder | config | " + " | ".join(scenes) + " |")
    print("|---|---|" + "---|" * len(scenes))
    for c in order:
        print(f"| {c[0]} | {c[1]} | " + " | ".join(fmt(absk[c].get(s), 0) for s in scenes) + " |")
    # anchor absolute numbers
    print("\n## anchor (x264 veryfast, -threads 1) points\n")
    print("| scene | crf | kbps | ssim_edge | gms_edge | psnr_edge | vmaf | ssim_all |")
    print("|---|---|---|---|---|---|---|---|")
    for s in scenes:
        for r in sorted(by.get((s, *anchor), []), key=lambda r: r["kbps"]):
            print(f"| {s} | {r['point']} | {fmt(r['kbps'], 0)} | {fmt(r['ssim_edge'], 4)} | {fmt(r['gms_edge'], 4)} | {fmt(r['psnr_edge'], 1)} | {fmt(r['vmaf'], 1)} | {fmt(r['ssim_all'], 4)} |")


def tiers(anchor=("x264", "veryfast_t1"), text_scenes=("staticdoc", "codetyping", "slides", "browserscroll", "desktop"), min_n=4):
    """Per encoder config: the numeric setting (QP / CRF / quality value) that reaches the same text quality as the
    x264 veryfast -threads 1 crf30 / crf26 / crf22 anchor points (Compact / Auto / High), median over text scenes (ssim_edge)."""
    import re
    rows = load("rd.csv")
    by = defaultdict(list)
    for r in rows:
        m = re.search(r"(-?\d+)(k?)$", r["point"])
        if not m or m.group(2) == "k":
            continue
        r["param"] = float(m.group(1))
        by[(r["scene"], r["encoder"], r["cfg"])].append(r)
    tn = {"Compact": "crf30", "Auto": "crf26", "High": "crf22"}
    cfgs = sorted({(k[1], k[2]) for k in by})
    print("## Setting that matches the x264 veryfast text quality tiers (median over text scenes; [min..max]); ssim_edge matching\n")
    print("| encoder | config | Compact (=crf30) | Auto (=crf26) | High (=crf22) | n scenes |")
    print("|---|---|---|---|---|---|")
    out = {}
    for (enc, cfg) in cfgs:
        cells = []
        n = 0
        for t, pt in tn.items():
            vals = []
            for s in text_scenes:
                a = {r["point"]: r for r in by.get((s, *anchor), [])}
                if pt not in a:
                    continue
                pts = sorted((r["ssim_edge"], r["param"]) for r in by.get((s, enc, cfg), []) if r["ssim_edge"] == r["ssim_edge"])
                v = None
                for (q0, p0), (q1, p1) in zip(pts, pts[1:]):
                    if q0 <= a[pt]["ssim_edge"] <= q1 and q1 > q0:
                        v = p0 + (a[pt]["ssim_edge"] - q0) / (q1 - q0) * (p1 - p0)
                if v is not None:
                    vals.append(v)
            n = max(n, len(vals))
            cells.append(f"{statistics.median(vals):.1f} [{min(vals):.0f}..{max(vals):.0f}]" if len(vals) >= 2 else "-")
        if n >= 2:
            print(f"| {enc} | {cfg} | " + " | ".join(cells) + f" | {n} |")


def vfr():
    rows = load("vfr.csv")
    d = defaultdict(dict)
    for r in rows:
        base, mode = r["point"].rsplit("_", 1)
        d[(r["scene"], r["encoder"], r["cfg"], base)][mode] = r
    agg = defaultdict(list)
    for (s, enc, cfg, base), m in d.items():
        if "cfr" in m and "vfr" in m:
            c, v = m["cfr"], m["vfr"]
            agg[(enc, cfg)].append((s, v["kbps"] / c["kbps"], v["ssim_edge"] - c["ssim_edge"], v["vmaf"] - c["vmaf"]))
    print("## VFR (skip unchanged frames) vs CFR 30 fps: bitrate ratio and quality change, per encoder/config (median over scenes x points)\n")
    print("| encoder | config | n | kbps vfr/cfr median | min..max | d ssim_edge median | d vmaf median |")
    print("|---|---|---|---|---|---|---|")
    for k, v in sorted(agg.items()):
        r = [x[1] for x in v]
        print(f"| {k[0]} | {k[1]} | {len(v)} | {fmt(statistics.median(r))} | {fmt(min(r))}..{fmt(max(r))} | {fmt(statistics.median(x[2] for x in v), 4)} | {fmt(statistics.median(x[3] for x in v), 2)} |")
    print("\nper scene (x264 / nvenc cqp / amf cqp), kbps cfr -> vfr\n")
    for (s, enc, cfg, base), m in sorted(d.items()):
        if "cfr" in m and "vfr" in m and cfg in ("veryfast", "cqp_p5", "cqp_bal"):
            print(f"{s:14s} {enc:6s} {cfg:9s} {base:8s} {m['cfr']['kbps']:8.0f} -> {m['vfr']['kbps']:8.0f}  ssim_e {m['cfr']['ssim_edge']:.4f} -> {m['vfr']['ssim_edge']:.4f}  vmaf {m['cfr']['vmaf']:.1f} -> {m['vfr']['vmaf']:.1f}")


def refine(name="refine.csv"):
    rows = load(name)
    by = defaultdict(list)
    for r in rows:
        by[r["scene"]].append(r)
    print("## Static refinement vs constant QP (x264 veryfast, zones, aq off, B-frames off, GOP 150): bitrate saving at equal quality\n")
    print("quality = time-weighted mean over all 600 output frames; saving = 1 - kbps / kbps of constant-QP curve at the same quality\n")
    print("| scene | strategy | kbps | ssim_edge | save@ssim_edge | save@gms_edge | save@vmaf | save@psnr_edge | worst5% ssim_edge: strat vs const-same-kbps |")
    print("|---|---|---|---|---|---|---|---|---|")
    summ = defaultdict(list)
    for s, rr in sorted(by.items()):
        base = [r for r in rr if r["cfg"].endswith("_const")]
        for r in sorted([r for r in rr if r["cfg"].endswith("_refine")], key=lambda r: r["point"]):
            sv = {}
            for m in ["ssim_edge", "gms_edge", "vmaf", "psnr_edge"]:
                k = interp([(b[m], b["kbps"]) for b in base], r[m])
                sv[m] = 1 - r["kbps"] / k if k else None
            w5 = interp([(b["kbps"], b["ssim_edge_w5"]) for b in base], r["kbps"])
            print(f"| {s} | {r['point']} | {fmt(r['kbps'], 0)} | {fmt(r['ssim_edge'], 4)} | " + " | ".join("-" if sv[m] is None else f"{100 * sv[m]:+.0f}%" for m in ["ssim_edge", "gms_edge", "vmaf", "psnr_edge"]) + f" | {fmt(r['ssim_edge_w5'], 3)} vs {fmt(w5, 3)} |")
            for m in sv:
                if sv[m] is not None:
                    summ[(r["point"], m)].append(sv[m])
    print("\nmedian saving per strategy over scenes (positive = refinement smaller at equal quality)\n")
    pts = sorted({k[0] for k in summ})
    print("| strategy | n | ssim_edge | gms_edge | vmaf | psnr_edge |")
    print("|---|---|---|---|---|---|")
    for p in pts:
        print(f"| {p} | {len(summ.get((p, 'ssim_edge'), []))} | " + " | ".join("-" if not summ.get((p, m)) else f"{100 * statistics.median(summ[(p, m)]):+.0f}%" for m in ["ssim_edge", "gms_edge", "vmaf", "psnr_edge"]) + " |")


def gop():
    rows = load("gop.csv")
    d = defaultdict(dict)
    for r in rows:
        base, g = r["point"].rsplit("_g", 1)
        d[(r["scene"], r["encoder"], r["cfg"], base)][int(g)] = r
    agg = defaultdict(lambda: defaultdict(list))
    for k, m in d.items():
        if 150 in m:
            for g, r in m.items():
                agg[(k[1], k[2])][g].append((r["kbps"] / m[150]["kbps"], r["ssim_edge"] - m[150]["ssim_edge"], r["vmaf"] - m[150]["vmaf"]))
    print("## GOP length: bitrate relative to GOP 150 (5 s) at the same encoder setting (median over scenes)\n")
    print("| encoder | config | GOP 2 s (60) | 5 s (150) | 10 s (300) | 20 s (600) | d ssim_edge 60/600 | d vmaf 60/600 |")
    print("|---|---|---|---|---|---|---|---|")
    for k, v in sorted(agg.items()):
        med = lambda g, i=0: statistics.median(x[i] for x in v[g]) if v.get(g) else None
        print(f"| {k[0]} | {k[1]} | " + " | ".join(fmt(med(g)) for g in (60, 150, 300, 600)) + f" | {fmt(med(60, 1), 4)}/{fmt(med(600, 1), 4)} | {fmt(med(60, 2), 2)}/{fmt(med(600, 2), 2)} |")
    print("\nper scene, x264 veryfast crf26 and nvenc cqp p5 qp28: kbps by GOP (60/150/300/600)\n")
    for k, m in sorted(d.items()):
        if k[2] in ("veryfast", "cqp_p5"):
            print(f"{k[0]:14s} {k[1]:6s} {k[2]:9s} " + " ".join(f"{m[g]['kbps']:8.0f}" for g in sorted(m)))


def range_():
    rows = load("range.csv")
    d = defaultdict(dict)
    for r in rows:
        base, rg = r["point"].rsplit("_", 1)
        d[(r["scene"], r["encoder"], r["cfg"], base)][rg] = r
    print("## Limited (16-235) vs full (0-255) range, same encoder settings (metrics vs same-range reference)\n")
    print("| scene | encoder | point | kbps lim | kbps full | ratio | ssim_edge lim | full | psnr_edge lim | full | vmaf lim | full |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for k, m in sorted(d.items()):
        if "limited" in m and "full" in m:
            a, b = m["limited"], m["full"]
            print(f"| {k[0]} | {k[1]} {k[2]} | {k[3]} | {fmt(a['kbps'], 0)} | {fmt(b['kbps'], 0)} | {fmt(b['kbps'] / a['kbps'])} | {fmt(a['ssim_edge'], 4)} | {fmt(b['ssim_edge'], 4)} | {fmt(a['psnr_edge'], 1)} | {fmt(b['psnr_edge'], 1)} | {fmt(a['vmaf'], 1)} | {fmt(b['vmaf'], 1)} |")


def cpu():
    rows = load("cpu.csv")
    d = defaultdict(list)
    for r in rows:
        d[(r["scene"], r["encoder"], r["cfg"], int(r["threads"]))].append(r)
    print("## Software encoder cost at 1080p30 (600 frames), median of reps [min..max]; fps = 600 / encoder wall time\n")
    print("| scene | encoder | config | threads (affinity) | cpu-s | fps | kbps | load% at start | reps |")
    print("|---|---|---|---|---|---|---|---|---|")
    for k, v in sorted(d.items()):
        cs = [r["cpu_s"] for r in v if r["cpu_s"] == r["cpu_s"]]
        fp = [600 / r["rtime"] for r in v if r["rtime"] == r["rtime"] and r["rtime"] > 0]
        if not cs:
            continue
        print(f"| {k[0]} | {k[1]} | {k[2]} | {k[3]} | {statistics.median(cs):.1f} [{min(cs):.1f}..{max(cs):.1f}] | {statistics.median(fp):.0f} [{min(fp):.0f}..{max(fp):.0f}] | {fmt(statistics.median(r['kbps'] for r in v), 0)} | {fmt(statistics.median(r['sys_load_pct'] for r in v), 0)} | {len(v)} |")


def chroma():
    rows = list(csv.DictReader(open(RES / "chroma.csv", newline="")))
    print("## RGB error from range / chroma subsampling, no codec (3 frames per scene; edge = text-edge pixels; coloured edge = edge pixels with saturation >= 64)\n")
    print("| scene | variant | PSNR all | PSNR edge | PSNR coloured edge | mean abs err coloured edge | % coloured-edge px with any channel err > 16 |")
    print("|---|---|---|---|---|---|---|")
    for r in rows:
        print(f"| {r['scene']} | {r['variant']} | {r['psnr_all']} | {r['psnr_edge']} | {r['psnr_coloredge']} | {r['mae_coloredge']} | {100 * float(r['bad_coloredge']):.1f}% |")


if __name__ == "__main__":
    {"rd": rd, "vfr": vfr, "refine": refine, "tiers": tiers, "refine_oh": lambda: refine("refine_oh.csv"), "gop": gop, "range": range_, "cpu": cpu, "chroma": chroma}[sys.argv[1]]()
