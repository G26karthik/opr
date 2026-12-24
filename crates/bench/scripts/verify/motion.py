"""Ground truth for the motion measure when a 60 a second source is recorded at 30 fps: planted sequences read by the
real classify() and by indep.steps(), which sees only the pictures' numbers. python motion.py crates/bench/scripts
Prints "mismatch: {}" when both report exactly what was planted."""
import sys
from pathlib import Path
sys.path[:0] = [sys.argv[1], str(Path(__file__).resolve().parent)]
import workload, indep

paints = [(n, n / 60) for n in range(400)]
def run(shown, jitter=lambda k: 0.0, paint_jitter=lambda n: 0.0):
    """Output frame k shows shown[k] at k/30 s: (motion_errors, steps other than 2 pictures, pts error median ms)."""
    frames = [(k / 30 + 0.04 + jitter(k), n) for k, n in enumerate(shown)]
    r = workload.classify([(n, t + paint_jitter(n)) for n, t in paints], frames, 30, [])
    return r["motion_errors"], sum(v for s, v in indep.steps(frames).items() if s != 2), r["pts_err_median_ms"]

even = [2 * k for k in range(150)]
cases = {
    "every second picture": (run(even), (0, 0, 40.0)),
    # The 144 Hz composition grid moves a picture by up to 7 ms; that is not uneven motion.
    "paint times on a 144 Hz grid": (run(even, paint_jitter=lambda n: -(n / 60 % (1 / 144)))[:2], (0, 0)),
    # One picture later for good: one short step, then even again, 17 ms later on the screen.
    "one phase slip": (run(even[:10] + [n - 1 for n in even[10:]])[:2], (1, 1)),
    # The sampling instant flips between two source pictures: 3, 1, 3, 1, nothing lost, nothing even.
    "alternating phase": (run([2 * k + k % 2 for k in range(150)])[:2], (149, 149)),
    # A freeze and a jump: motion_errors does not see it (stale_repeats does), the steps 0 and 4 do.
    "a repeat": (run(even[:10] + [18] + even[11:])[:2], (0, 2)),
    # Right pictures shown at wrong times: the viewer sees it, the numbers alone do not.
    "output times 10 ms off, every other frame": (run(even, jitter=lambda k: 0.01 * (k % 2))[:2], (149, 0)),
}
for name, (got, want) in cases.items():
    print(f"{name:45} got {got}")
print("mismatch:", {k: (want, got) for k, (got, want) in cases.items() if got != want})
