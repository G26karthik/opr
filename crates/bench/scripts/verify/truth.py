"""Ground truth for workload.py classify(): an H.264 MP4 with planted defects, read back by the real markers() and
read_log() and by indep.py, an independent marker reader. python truth.py crates/bench/scripts (needs ffmpeg with
libx264). Prints "mismatch: {}" when the classifier reports exactly what was planted."""
import subprocess, sys, tempfile
from pathlib import Path
HERE = Path(__file__).resolve().parent
sys.path[:0] = [sys.argv[1], str(HERE)]
import workload, indep

W, H = 384, 64
def picture(n):
    img = bytearray(W * H)
    if n is not None:
        check = (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF
        word = 0b10 << 20 | n << 4 | check
        for i in range(22):
            if word >> (21 - i) & 1:
                for y in range(16):
                    img[y * W + i * 16 : y * W + i * 16 + 16] = b"\xff" * 16
    return b"P5\n%d %d\n255\n" % (W, H) + bytes(img)

slots = {k: k for k in range(600)}            # output slot -> picture shown
for k in (100, 200, 201, 202, 300, 351):      # never encoded
    del slots[k]
slots[150], slots[250] = 149, 249             # an early repeat: the next picture was on screen only 5 ms
slots[352] = 350                              # a stale repeat: 351 was on screen a whole interval
slots[500] = 498                              # backwards
slots[550] = None                             # damaged marker
times = {k: k / 60 + 0.005 + (0.012 if 450 <= k < 460 else 0) for k in slots}

d = Path(tempfile.mkdtemp(prefix="opr-truth-"))
order = sorted(slots)
lines = ["ffconcat version 1.0"]
for i, k in enumerate(order):
    (d / f"{k}.pgm").write_bytes(picture(slots[k]))
    nxt = times[order[i + 1]] if i + 1 < len(order) else times[k] + 1 / 60
    lines += [f"file {k}.pgm", "option framerate 1000000", f"duration {nxt - times[k]:.6f}"]
(d / "list.txt").write_text("\n".join(lines))
out = d / "truth.mp4"
subprocess.run(["ffmpeg", "-v", "error", "-safe", "0", "-f", "concat", "-i", str(d / "list.txt"), "-fps_mode", "passthrough",
                "-enc_time_base", "1/90000", "-video_track_timescale", "90000", "-c:v", "libx264", "-crf", "18", "-pix_fmt", "yuv420p",
                "-output_ts_offset", "%.6f" % times[0], str(out)], check=True)
offset = 1_000_000
log = [f"s,{offset + t * 100_000},{t * 100_000},0,0" for t in range(1, 101)]
log += [f"p,{n},{offset + round(n / 60 * 1e6)}" for n in range(600)]
(d / "log.csv").write_text("\n".join(log))

paints, samples = workload.read_log(d / "log.csv")
frames = workload.markers(out)
pts_off = max(abs(a[0] - times[k]) for a, k in zip(frames, order)) * 1000
r = workload.classify(paints, frames, 60, samples)
want = dict(source_pictures=600, shown_pictures=589, lost_unexplained=11, lost_pressure=0, missed_cadence=0, lost_tail=0,
            stale_repeats=1, backwards=1, unreadable=1, judder=10, pts_err_median_ms=5.0)
got = {k: r[k] for k in want}
print("max pts error of the file, ms:", round(pts_off, 3))
print("classify:", r)
print("indep   :", indep.counts(indep.read(str(out))))
# Timestamps are kept in 1/90000 s, so a time may differ by a fraction of a millisecond.
close = lambda k: abs(want[k] - got[k]) <= 0.2 if isinstance(want[k], float) else want[k] == got[k]
print("mismatch:", {k: (want[k], got[k]) for k in want if not close(k)})
