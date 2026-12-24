"""Shared helpers for the OPR compression experiments (stdlib only)."""
import csv, hashlib, json, os, re, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
RESULTS = HERE.parent / "results"
FFMPEG = os.environ.get("FFMPEG", r"C:\ffmpeg\bin\ffmpeg.exe")
BIN = os.environ.get("OPR_BENCH_BIN", str(HERE.parent / "target" / "release" / "opr-bench.exe"))
WORK = Path(os.environ.get("OPR_BENCH_WORK", HERE.parents[2] / "bench-out" / "encoders"))
W, H, FPS, SECS = 1920, 1080, 30, 20
SCENES = ["staticdoc", "codetyping", "slides", "browserscroll", "desktop", "rapidmotion", "webcamoverlay"]
COLOR = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]
_lock = threading.Lock()


def file_sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def script_version(*paths):
    """One hash of the scripts (and tools) that produce a row."""
    return hashlib.sha256("".join(map(file_sha256, paths)).encode()).hexdigest()


def git_rev():
    """Commit of this repository now (the benchmark code, not necessarily what built the binary)."""
    git = lambda *a: subprocess.run(["git", "-C", str(HERE), *a], capture_output=True, text=True).stdout.strip()
    return git("rev-parse", "HEAD") + ("-dirty" if git("status", "--porcelain", "--untracked-files=no") else "")


def identity(binary_sha256, version, rev, config):
    """The columns that say what produced a row. Rows whose "identity" differs are never resumed, merged or averaged."""
    digest = lambda o: hashlib.sha256(json.dumps(o, sort_keys=True).encode()).hexdigest()
    row = dict(recorder_sha256=binary_sha256, recorder_version=version, opr_commit=rev, config_sha256=digest(config))
    return dict(row, identity=digest(row))


def ref_path(scene, rng="limited", w=W, h=H, fps=FPS, secs=SECS):
    return WORK / "ref" / f"{scene}_{w}x{h}_{fps}_{secs}_{rng}.nv12"


def ensure_ref(scene, rng="limited"):
    p = ref_path(scene, rng)
    if p.exists() and p.stat().st_size == W * H * 3 // 2 * FPS * SECS:
        return p
    p.parent.mkdir(parents=True, exist_ok=True)
    with open(p, "wb") as f:
        subprocess.run([BIN, "gen", scene, str(W), str(H), str(FPS), str(SECS), "--pix", "nv12", "--range", rng, "--threads", "1"], stdout=f, check=True)
    return p


def run(cmd, **kw):
    return subprocess.run([str(c) for c in cmd], capture_output=True, text=True, errors="replace", **kw)


def append_csv(path, row, fields):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with _lock:
        new = not path.exists()
        with open(path, "a", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
            if new:
                w.writeheader()
            w.writerow(row)


def done_ids(path):
    if not Path(path).exists():
        return set()
    with open(path, newline="", encoding="utf-8") as f:
        return {r["id"] for r in csv.DictReader(f)}


def parse_bench(text):
    m = re.findall(r"bench: utime=([\d.]+)s stime=([\d.]+)s rtime=([\d.]+)s", text)
    if not m:
        return {}
    u, s, r = map(float, m[-1])
    return {"utime": u, "stime": s, "rtime": r, "cpu_s": round(u + s, 3)}


def sys_load():
    """Total CPU load percent right now (Windows typeperf); NaN if unavailable."""
    try:
        o = subprocess.run(["typeperf", r"\Processor(_Total)\% Processor Time", "-sc", "1"], capture_output=True, text=True, timeout=10).stdout
        return float(o.splitlines()[2].split(",")[1].strip('"'))
    except Exception:
        return float("nan")


def encode_ffmpeg(job, out, mask=None):
    """Encode ref -> out with ffmpeg. job: dict(scene, args, pix, gop, vf, threads, range)."""
    ref = ensure_ref(job["scene"], job.get("range", "limited"))
    # -color_range before -i declares the raw NV12 input range, so ffmpeg does not convert it again for the encoder
    cmd = [FFMPEG, "-hide_banner", "-y", "-benchmark", "-f", "rawvideo", "-pix_fmt", "nv12", "-color_range", "pc" if job.get("range") == "full" else "tv", "-s", f"{W}x{H}", "-r", str(FPS), "-i", ref]
    if job.get("vf"):
        cmd += ["-vf", job["vf"]]
    if job.get("vfr"):
        cmd += ["-fps_mode", "vfr"]
    cmd += ["-an", "-pix_fmt", job.get("pix", "yuv420p")]
    if job.get("threads"):
        cmd += ["-threads", str(job["threads"])]
    cmd += ["-g", str(job.get("gop", 150))] if job.get("gop", 150) else []
    cmd += COLOR + ["-color_range", "pc" if job.get("range") == "full" else "tv"]
    cmd += list(job["args"]) + [out]
    if mask:
        cmd = [BIN, "affinity", mask] + cmd
    t0 = time.time()
    r = run(cmd, cwd=job.get("cwd"))
    res = parse_bench(r.stderr + r.stdout)
    res["wall_s"] = round(time.time() - t0, 3)
    res["rc"] = r.returncode
    if r.returncode != 0 or not Path(out).exists():
        res["error"] = (r.stderr + r.stdout)[-400:].replace("\n", " | ")
    return res


def encode_oh264(job, out, mask=None):
    ref = ensure_ref(job["scene"], job.get("range", "limited"))
    h264 = str(out) + ".h264"
    cmd = [BIN, "oh264", job["scene"], W, H, FPS, SECS, "--ref", ref, "--out", h264]
    for k, v in job["oh"].items():
        cmd += ["--" + k, v]
    if mask:
        cmd = [BIN, "affinity", mask] + cmd
    r = run(cmd)
    res = {"rc": r.returncode}
    try:
        j = json.loads([l for l in r.stdout.splitlines() if l.startswith("{")][-1])
        res.update({"utime": "", "cpu_s": j["cpu_s_enc"], "rtime": j["enc_wall_s"], "enc_fps": j["enc_fps"], "wall_s": j["wall_s_total"]})
    except Exception:
        res["error"] = (r.stderr + r.stdout)[-400:].replace("\n", " | ")
        return res
    # -r (not -framerate): with -framerate the openh264 VUI timing info makes the mp4 timeline wrong
    r2 = run([FFMPEG, "-hide_banner", "-y", "-f", "h264", "-r", str(FPS), "-i", h264, "-c", "copy", out])
    os.remove(h264)
    if r2.returncode != 0:
        res["error"] = r2.stderr[-300:]
    return res


def decode_metric(job, mp4, per_frame=None):
    """Decode mp4 as CFR NV12 and compare with the regenerated reference using the text metric."""
    rng = job.get("range", "limited")
    # full-range streams must be read back without range conversion, else the NV12 comparison is shifted
    vf = f"fps={FPS}" + (",scale=in_range=full:out_range=full" if rng == "full" else "")
    dec = subprocess.Popen([FFMPEG, "-v", "error", "-i", str(mp4), "-vf", vf, "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "nv12", "-"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    cmd = [BIN, "metric", job["scene"], W, H, FPS, SECS, "--range", rng]
    if per_frame:
        Path(per_frame).parent.mkdir(parents=True, exist_ok=True)
        cmd += ["--per-frame", per_frame]
    met = subprocess.run([str(c) for c in cmd], stdin=dec.stdout, capture_output=True, text=True)
    dec.stdout.close()
    dec.wait()
    try:
        return json.loads(met.stdout.strip().splitlines()[-1])
    except Exception:
        return {"metric_error": (met.stderr + met.stdout)[-200:]}


def ffmpeg_quality(job, mp4, sub=5, threads=4):
    """SSIM (all frames) and VMAF (every sub-th frame) through one ffmpeg graph."""
    ref = ensure_ref(job["scene"], job.get("range", "limited"))
    ssim_f = str(WORK / "tmp" / (Path(mp4).stem + ".ssim.log"))
    vmaf_f = str(WORK / "tmp" / (Path(mp4).stem + ".vmaf.json"))
    Path(ssim_f).parent.mkdir(parents=True, exist_ok=True)
    esc = lambda p: p.replace("\\", "/").replace(":", "\\\\:")
    fc = (f"[0:v]fps={FPS},format=yuv420p,split=2[d1][d2];[1:v]format=yuv420p,split=2[r1][r2];"
          f"[d1][r1]ssim=stats_file={esc(ssim_f)}[s];"
          f"[d2][r2]libvmaf=model=version=vmaf_v0.6.1:n_threads={threads}:n_subsample={sub}:log_fmt=json:log_path={esc(vmaf_f)}[v]")
    cmd = [FFMPEG, "-hide_banner", "-y", "-i", mp4, "-f", "rawvideo", "-pix_fmt", "nv12", "-s", f"{W}x{H}", "-r", str(FPS), "-i", ref,
           "-filter_complex", fc, "-map", "[s]", "-f", "null", "-", "-map", "[v]", "-f", "null", "-"]
    r = run(cmd)
    out = {}
    m = re.search(r"SSIM Y:([\d.]+) \([\d.inf]+\) U:([\d.]+) \([\d.inf]+\) V:([\d.]+) \([\d.inf]+\) All:([\d.]+)", r.stderr)
    if m:
        out["ssim_y"], out["ssim_all"] = float(m.group(1)), float(m.group(4))
    try:
        j = json.load(open(vmaf_f))
        out["vmaf"] = round(j["pooled_metrics"]["vmaf"]["mean"], 3)
        out["vmaf_min"] = round(j["pooled_metrics"]["vmaf"]["min"], 3)
        os.remove(vmaf_f)
    except (OSError, ValueError, KeyError):
        out["quality_error"] = r.stderr[-300:].replace("\n", " | ")
    for f in (ssim_f, vmaf_f):
        try:
            os.remove(f)
        except OSError:
            pass
    return out


def measure(job, out_dir, csv_path, fields, mask=None, quality=True, keep=False):
    """Encode + measure one job; append to csv. Idempotent via job id."""
    out = Path(out_dir) / (job["id"] + ".mp4")
    out.parent.mkdir(parents=True, exist_ok=True)
    row = {k: job.get(k, "") for k in ("id", "exp", "scene", "encoder", "cfg", "point", "gop", "threads", "range")}
    row["vfr"] = int(bool(job.get("vfr")))
    row["sys_load_pct"] = round(sys_load(), 1)
    res = encode_oh264(job, out, mask) if "oh" in job else encode_ffmpeg(job, out, mask)
    row.update(res)
    if "error" in res or not out.exists():
        append_csv(csv_path, row, fields)
        return row
    row["bytes"] = out.stat().st_size
    row["kbps"] = round(row["bytes"] * 8 / SECS / 1000, 1)
    if quality:
        pf = job.get("per_frame")
        with ThreadPoolExecutor(2) as ex:  # text metric and SSIM/VMAF decode in parallel
            a = ex.submit(decode_metric, job, out, pf)
            b = ex.submit(ffmpeg_quality, job, out)
            row.update(a.result())
            row.update(b.result())
    append_csv(csv_path, row, fields)
    if not keep:
        try:
            out.unlink()
        except OSError:
            pass
    return row


FIELDS = ["id", "exp", "scene", "encoder", "cfg", "point", "gop", "threads", "range", "vfr", "bytes", "kbps",
          "ssim_all", "ssim_y", "vmaf", "vmaf_min", "psnr_y", "psnr_edge", "ssim_edge", "gms_edge", "psnr_uv_edge",
          "psnr_edge_w5", "ssim_edge_w5", "gms_edge_w5", "edge_frac", "frames", "expected",
          "cpu_s", "utime", "stime", "rtime", "wall_s", "enc_fps", "sys_load_pct", "rc", "error", "metric_error", "quality_error"]
