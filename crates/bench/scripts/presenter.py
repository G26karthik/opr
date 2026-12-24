#!/usr/bin/env python
"""A synthetic presenter recording through the offline harness: mostly still text with scroll bursts, and a noisy,
slowly moving camera bubble. Measures what each part of the picture got. No screen, no camera. Needs numpy.

  python presenter.py OUT_DIR ENCODER NAME [--exe opr_engine-*.exe] [--env K=V ...]     # encode and measure
  python presenter.py gen [--nv12]                                                      # frames on stdout

ENCODER is amd, nvidia (Windows offline harness, --exe optional) or nvenc (--exe is the Linux test binary, run in WSL).
PRESENTER=W,H,FPS,SECONDS,BUBBLE (default 1920,1080,30,60,384) sizes the clip.
CONTENT=head (default, synthetic), photo or lowlight picks the camera picture. The last two show photographs
(PHOTOS, os.pathsep separated, default: two Windows wallpapers; each gets an equal part of the clip) as a 720p webcam
would: a 4:3 view, its centre square scaled into the bubble, slow sway and zoom, sensor noise. They are prepared once
per bubble size and length in OUT_DIR/*.npy. The camera VMAF is over the square inscribed in the bubble.
"""
import glob, json, os, subprocess, sys, re
import numpy as np

W, H, FPS, SECONDS, BUBBLE = map(int, os.environ.get("PRESENTER", "1920,1080,30,60,384").split(","))
NOISE = float(os.environ.get("NOISE", "3"))  # standard deviation in grey levels, webcam-like after denoising
X, Y = W - BUBBLE - 32, H - BUBBLE - 32  # bottom right, like the app's default
CONTENT = os.environ.get("CONTENT", "head")
PHOTOS = os.environ.get("PHOTOS", os.pathsep.join(["C:/Windows/Web/Wallpaper/ThemeC/img29.jpg",
                                                   "C:/Windows/Web/Screen/img102.jpg"])).split(os.pathsep)
# brightness, noise (grey levels at camera size), pixels it is correlated over, colour blotches
LIGHT = {"photo": (1.0, 3.0, 2, 0.0), "lowlight": (0.35, 9.0, 3, 4.0)}


def prepare(path):
    """Writes every bubble picture of a photo clip (BGR) to `path`."""
    rng = np.random.default_rng(2)
    gain, sigma, span, chroma = LIGHT[CONTENT]
    # Area resampling of the 720x720 camera square to the bubble, one axis.
    edges = np.arange(BUBBLE + 1) * 720 / BUBBLE
    cells = np.arange(720)
    area = np.clip(np.minimum(edges[1:, None], cells + 1) - np.maximum(edges[:-1, None], cells), 0, None)
    area = (area * BUBBLE / 720).astype(np.float32)
    photos = [np.frombuffer(subprocess.run(
        ["ffmpeg", "-v", "error", "-i", p, "-vf", "scale=1152:864:force_original_aspect_ratio=increase,crop=1152:864",
         "-pix_fmt", "bgr24", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout, np.uint8)
        .reshape(864, 1152, 3).astype(np.float32) for p in PHOTOS]
    out = np.lib.format.open_memmap(path + ".part", "w+", np.uint8, (SECONDS * FPS, BUBBLE, BUBBLE, 3))
    for i in range(len(out)):
        t = i / FPS
        photo = photos[i * len(photos) // len(out)]
        side = 720 * (1 + 0.04 * np.sin(t * 0.35))
        cx = 576 + 30 * np.sin(t * 1.3) + 6 * np.sin(t * 3.1)
        cy = 432 + 15 * np.sin(t * 0.9)
        at = (np.arange(720, dtype=np.float32) + 0.5) / 720 - 0.5
        x, y = cx + at * side, cy + at * side
        x0, y0 = x.astype(int), y.astype(int)
        fx, fy = (x - x0).astype(np.float32)[None, :, None], (y - y0).astype(np.float32)[:, None, None]
        rows = photo[y0] * (1 - fy) + photo[y0 + 1] * fy
        cam = (rows[:, x0] * (1 - fx) + rows[:, x0 + 1] * fx) * gain
        white = rng.standard_normal((720, 720), dtype=np.float32)
        noise = sum(np.roll(white, (a, b), (0, 1)) for a in range(span) for b in range(span)) * (sigma / span)
        cam += noise[:, :, None]
        if chroma:
            blotch = rng.standard_normal((90, 90, 3), dtype=np.float32) * chroma
            cam += blotch.repeat(8, 0).repeat(8, 1)
        cam = np.clip(cam, 0, 255)
        for c in range(3):
            out[i, :, :, c] = np.clip(area @ cam[:, :, c] @ area.T + 0.5, 0, 255)
    out.flush()
    del out
    os.replace(path + ".part", path)


def frames():
    """Yields BGRA pictures. The screen scrolls for 3 s every 15 s; otherwise a line is typed for 3 s and it rests."""
    rng = np.random.default_rng(1)
    glyphs = (rng.random((64, 12, 8)) < 0.35)
    glyphs[:, :2] = glyphs[:, -2:] = glyphs[:, :, :1] = False
    page = np.full((H * 4, W), 245, np.uint8)
    for row in range(20, H * 4 - 20, 22):
        end = int(rng.integers(W // 4, W - 40))
        for col in range(40, end, 9):
            if rng.random() > 0.15:
                page[row:row + 12, col:col + 8][glyphs[rng.integers(64)]] = 30
    yy, xx = np.mgrid[0:BUBBLE, 0:BUBBLE].astype(np.float32) / BUBBLE - 0.5
    disc = xx * xx + yy * yy < 0.25
    photo = None if CONTENT == "head" else np.load(os.environ["PRESENTER_CACHE"], mmap_mode="r")
    scroll, typed = 0, 0
    screen = page[:H].copy()
    for i in range(SECONDS * FPS):
        t = i / FPS
        phase = t % 15
        if 8 <= phase < 11:  # scroll
            scroll = (scroll + 1200 // FPS) % (H * 3)
            screen = page[scroll:scroll + H].copy()
            typed = 0
        elif 3 <= phase < 6 and i % max(1, FPS // 8) == 0:  # typing
            x = 40 + 9 * typed
            screen[H // 2:H // 2 + 12, x:x + 8][glyphs[typed % 64]] = 30
            typed += 1
        out = (screen * np.uint32(0x01010101)).view(np.uint8).reshape(H, W, 4)
        if photo is not None:
            out[Y:Y + BUBBLE, X:X + BUBBLE, :3][disc] = photo[i][disc]
            out[:, :, 3] = 255
            yield out
            continue
        # A head on a textured wall, swaying slowly; the noise is correlated over pixels and new every frame.
        dx, dy = 0.04 * np.sin(t * 1.3), 0.02 * np.sin(t * 0.9)
        u, v = xx - dx, yy - dy
        head = np.clip(1.5 - 10 * np.sqrt((u / 0.8) ** 2 + v * v) + 1, 0, 1)
        wall = 70 + 25 * np.sin(xx * 40) * np.sin(yy * 23)
        skin = 165 - 60 * (u * u + v * v) + 18 * np.sin(u * 90) * np.sin(v * 70)
        eyes = ((np.abs(np.abs(u) - 0.07) < 0.025) & (np.abs(v + 0.04) < 0.012)) | ((np.abs(u) < 0.06) & (np.abs(v - 0.11) < 0.008 + 0.008 * np.sin(t * 9)))
        lum = wall * (1 - head) + skin * head - 100 * eyes
        noise = rng.standard_normal((BUBBLE, BUBBLE), dtype=np.float32)
        noise = (noise + np.roll(noise, 1, 0) + np.roll(noise, 1, 1) + np.roll(noise, (1, 1), (0, 1))) / 2 * NOISE
        lum = np.clip(lum + noise, 0, 255)
        tint = np.stack([lum * 0.85, lum * 0.93, lum, lum], axis=2).astype(np.uint8)
        region = out[Y:Y + BUBBLE, X:X + BUBBLE]
        region[disc] = tint[disc]
        out[:, :, 3] = 255
        yield out


def luma(p):
    """BT.709 limited range, as integers. The screen is grey; only the bubble needs all three channels."""
    y = (16 + (p[:, :, 0].astype(np.uint16) * 220 >> 8)).astype(np.int16)
    b, g, r = (p[Y:Y + BUBBLE, X:X + BUBBLE, c].astype(np.uint16) for c in range(3))
    y[Y:Y + BUBBLE, X:X + BUBBLE] = 16 + ((16 * b + 157 * g + 47 * r) >> 8)
    return y


def nv12(p):
    uv = np.full((H // 2, W // 2, 2), 128, np.uint8)
    b, g, r = (p[Y:Y + BUBBLE:2, X:X + BUBBLE:2, c].astype(np.int32) for c in range(3))
    uv[Y // 2:(Y + BUBBLE) // 2, X // 2:(X + BUBBLE) // 2, 0] = 128 + ((-26 * r - 87 * g + 112 * b) >> 8)
    uv[Y // 2:(Y + BUBBLE) // 2, X // 2:(X + BUBBLE) // 2, 1] = 128 + ((112 * r - 102 * g - 10 * b) >> 8)
    return luma(p).astype(np.uint8).tobytes() + uv.tobytes()


def psnr(mse):
    return 10 * np.log10(255 * 255 / np.maximum(mse, 1e-9))


def qps(prefix):
    """The quantiser of each coded frame's macroblocks, read from the decoded stream."""
    log = subprocess.Popen(["ffmpeg", "-v", "debug", "-threads", "1", "-debug", "qp", "-f", "h264", "-i", prefix + ".h264",
                            "-f", "null", "-"], stderr=subprocess.PIPE, text=True, errors="replace")
    cols, rows, frame = (W + 15) // 16, (H + 15) // 16, None
    for line in log.stderr:
        if "New frame, type" in line:
            if frame is not None and len(frame) == rows:
                yield np.array(frame)
            frame = []
        elif frame is not None and (m := re.match(r"\[h264 @ \w+\] +\d+ (\d{%d})\s*$" % (2 * cols), line)):
            frame.append([int(m[1][k:k + 2]) for k in range(0, 2 * cols, 2)])
    if frame is not None and len(frame) == rows:
        yield np.array(frame)


def measure(prefix):
    rows = [list(map(int, l.split(","))) for l in open(prefix + ".csv").read().split()[1:]]
    shown = {round(r[0] * FPS / 1e9): r for r in rows}
    dec = subprocess.Popen(["ffmpeg", "-v", "error", "-f", "h264", "-i", prefix + ".h264", "-fps_mode", "passthrough",
                            "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"], stdout=subprocess.PIPE)
    yy, xx = np.mgrid[0:BUBBLE, 0:BUBBLE].astype(np.float32) / BUBBLE - 0.5
    disc = xx * xx + yy * yy < 0.2304  # inside the rim
    cam, scr, got = [], [], None
    side = int(BUBBLE * 0.7) // 2 * 2
    ox, oy = X + (BUBBLE - side) // 2, Y + (BUBBLE - side) // 2
    grey = bytes([128]) * (side * side // 2)
    crops = [open(prefix + ".ref.yuv", "wb"), open(prefix + ".dec.yuv", "wb")]
    for i, source in enumerate(frames()):
        if i in shown:
            raw = dec.stdout.read(W * H * 3 // 2)
            got = np.frombuffer(raw[:W * H], np.uint8).reshape(H, W).astype(np.int16)
        y = luma(source)
        for f, picture in zip(crops, (y, got)):
            f.write(picture[oy:oy + side, ox:ox + side].astype(np.uint8).tobytes() + grey)
        d = (y - got).astype(np.int32) ** 2
        cam.append(psnr(d[Y:Y + BUBBLE, X:X + BUBBLE][disc].mean()))
        scr.append(psnr((d.sum(dtype=np.int64) - d[Y:Y + BUBBLE, X:X + BUBBLE].sum(dtype=np.int64)) / (W * H - BUBBLE ** 2)))
    cam, scr = np.array(cam), np.array(scr)
    for f in crops:
        f.close()
    raw = ["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", f"{side}x{side}", "-i"]
    name = os.path.basename(prefix)
    subprocess.run(["ffmpeg", "-v", "error", *raw, name + ".dec.yuv", *raw, name + ".ref.yuv", "-lavfi",
                    f"libvmaf=n_threads=4:log_fmt=json:log_path={name}.vmaf.json", "-f", "null", "-"],
                   check=True, cwd=os.path.dirname(os.path.abspath(prefix)))
    for f in crops:
        os.remove(f.name)
    with open(prefix + ".vmaf.json") as f:
        vmaf = np.array([frame["metrics"]["vmaf"] for frame in json.load(f)["frames"]])
    os.remove(prefix + ".vmaf.json")
    # The macroblocks in the middle of the bubble: skipped ones inherit a neighbour's number, so these are all moving.
    middle = (slice((Y + BUBBLE // 4) // 16, (Y + 3 * BUBBLE // 4) // 16), slice((X + BUBBLE // 4) // 16, (X + 3 * BUBBLE // 4) // 16))
    # The first pictures ffmpeg decodes while probing are printed twice.
    camera_qp = np.array([q[middle].mean() for q in qps(prefix)][-len(rows):])
    total = sum(r[1] for r in rows)
    pts = [r[0] for r in rows]
    gaps = np.diff(pts) / 1e6
    return {"bytes": total, "vmaf": round(float(vmaf.mean()), 2), "vmaf_p5": round(float(np.percentile(vmaf, 5)), 2),
            "screen_psnr": round(float(scr.mean()), 2), "screen_min": round(float(scr.min()), 2),
            "camera_psnr": round(float(cam.mean()), 2), "camera_std": round(float(cam.std()), 3),
            "camera_step": round(float(np.abs(np.diff(cam)).max()), 2), "frames": len(rows),
            "camera_qp": round(float(camera_qp.mean()), 2), "camera_qp_min": round(float(camera_qp.min()), 1),
            "camera_qp_max": round(float(camera_qp.max()), 1),
            "max_gap_ms": round(float(gaps.max()), 1), "mean_qp": round(float(np.mean([r[3] for r in rows])), 2)}


def wsl(path):
    return "/mnt/" + path[0].lower() + path[2:].replace("\\", "/")


def run(out, encoder, name, exe, env):
    os.makedirs(out, exist_ok=True)
    if CONTENT != "head":
        cache = os.path.abspath(os.path.join(out, f"{CONTENT}-{BUBBLE}-{FPS}x{SECONDS}.npy"))
        if not os.path.exists(cache):
            prepare(cache)
        os.environ["PRESENTER_CACHE"] = cache
    prefix = os.path.join(out, f"{encoder}-{name}")
    penv = dict(os.environ, OPR_OFFLINE_OUT=prefix, OPR_OFFLINE_ENCODER=encoder, OPR_OFFLINE_QUALITY="automatic",
                OPR_OFFLINE_SIZE=f"{W}x{H}", OPR_OFFLINE_FPS=str(FPS), OPR_OFFLINE_CAMERA=f"{X},{Y},{BUBBLE},{BUBBLE}", **env)
    gen = subprocess.Popen([sys.executable, __file__, "gen"] + ["--nv12"] * (encoder == "nvenc"),
                           stdout=subprocess.PIPE, creationflags=0x4000)
    if encoder == "nvenc":  # Linux NVENC in WSL; --exe is the Linux test binary
        penv["OPR_OFFLINE_OUT"] = wsl(os.path.abspath(prefix))
        passed = {k: v for k, v in penv.items() if k.startswith("OPR_OFFLINE") or k in env}
        command = ["wsl", "-e", "env", *[f"{k}={v}" for k, v in passed.items()], exe, "--ignored", "--exact",
                   "platform::linux::nvenc::tests::presenter", "--nocapture"]
    else:
        command = [exe, "--ignored", "--exact", "platform::windows::video::offline::offline", "--nocapture"]
    test = subprocess.run(command, stdin=gen.stdout, env=penv, capture_output=True, text=True, creationflags=0x4000)
    gen.stdout.close()
    gen.wait()
    if test.returncode:
        sys.exit(test.stdout[-1500:] + test.stderr[-1500:])
    row = measure(prefix)
    row["ms_frame"] = float(re.search(r"([\d.]+) ms per frame", test.stdout)[1])
    row["encoder"] = re.search(r"([^\n]*?): \d+ frames", test.stdout)[1].split("presenter ")[-1].split("offline ")[-1]
    return row


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[0] == "gen":
        for f in frames():
            sys.stdout.buffer.write(nv12(f) if "--nv12" in a else f.tobytes())
        sys.exit()
    exe = None
    if "--exe" in a:
        i = a.index("--exe")
        exe = a[i + 1]
        del a[i:i + 2]
    exe = exe or max(glob.glob(os.environ["CARGO_TARGET_DIR"] + "/debug/deps/opr_engine-*.exe"), key=os.path.getmtime)
    out, encoder, name = a[:3]
    print(name, run(out, encoder, name, exe, dict(e.split("=", 1) for e in a[3:] if e != "--env")))
