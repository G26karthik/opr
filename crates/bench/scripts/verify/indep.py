"""Second marker reader, written apart from workload.py: packet timestamps, full gray frames, one pixel block at
each cell centre. python -I indep.py FILE.mp4 [LOG.csv]"""
import collections, json, subprocess, sys
import numpy as np

def probe(path, *a):
    return subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", *a, "-of", "json", path], capture_output=True, check=True, text=True).stdout

def read(path):
    s = json.loads(probe(path, "-show_entries", "stream=width,height"))["streams"][0]
    w, h = s["width"], s["height"]
    pts = sorted(float(p["pts_time"]) for p in json.loads(probe(path, "-show_entries", "packet=pts_time"))["packets"])
    p = subprocess.Popen(["ffmpeg", "-v", "error", "-i", path, "-map", "0:v:0", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-"], stdout=subprocess.PIPE)
    out = []
    while len(buf := p.stdout.read(w * h)) == w * h:
        img = np.frombuffer(buf, np.uint8).reshape(h, w)
        bits = [int(img[6:10, i * 16 + 6 : i * 16 + 10].mean() > 127) for i in range(22)]
        word = int("".join(map(str, bits)), 2)
        n, c = (word >> 4) & 0xFFFF, word & 15
        ok = bits[:2] == [1, 0] and c == (n ^ (n >> 4) ^ (n >> 8) ^ (n >> 12) ^ 10) & 15
        out.append(n if ok else None)
    assert p.wait() == 0 and len(out) == len(pts), (len(out), len(pts))
    return list(zip(pts, out))

def counts(frames):
    ns = [n for _, n in frames if n is not None]
    seen = set(ns)
    return dict(frames=len(frames), unreadable=len(frames) - len(ns), distinct=len(seen),
                duplicates=sum(a == b for a, b in zip(ns, ns[1:])), backwards=sum(b < a for a, b in zip(ns, ns[1:])),
                missing_numbers=(max(seen) - min(seen) + 1 - len(seen)) if seen else 0, first=min(seen, default=0), last=max(seen, default=0))

def steps(frames):
    """How many source pictures the output advances from frame to frame: {advance: count}. Even motion is one value."""
    ns = [n for _, n in frames if n is not None]
    return dict(sorted(collections.Counter(b - a for a, b in zip(ns, ns[1:])).items()))

if __name__ == "__main__":
    frames = read(sys.argv[1])
    print(counts(frames), "steps", steps(frames))
