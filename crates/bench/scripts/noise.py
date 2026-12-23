"""Offline test of the microphone noise suppression. All sound is synthetic (local text-to-speech, generated noise).

usage: python noise.py <dir with v0.wav..v3.wav (48 kHz mono)> <filter command ...>
The filter command gets two raw mono f32le files (input, output) and prints "frames p50_us p99_us".
"""
import os, subprocess, sys, tempfile, wave
import numpy as np

R = 48000
folder, command = sys.argv[1], sys.argv[2:]
rng = np.random.default_rng(1)
db = lambda p: 10 * np.log10(p + 1e-20)
power = lambda x: float(np.mean(np.square(x, dtype=np.float64)))


def load(i):
    with wave.open(os.path.join(folder, f"v{i}.wav")) as w:
        return np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(float) / 32768


def frames(x, n=480):
    return x[: len(x) // n * n].reshape(-1, n)


def active(x):
    e = db(np.mean(frames(x) ** 2, axis=1))
    return e > e.max() - 30


def speech(x, level=-23.0):
    x = np.concatenate([np.zeros(2 * R), x])
    return x * 10 ** ((level - db(power(frames(x)[active(x)]))) / 20)


def shaped(n, gain):
    s = np.fft.rfft(rng.standard_normal(n))
    f = np.fft.rfftfreq(n, 1 / R)
    return np.fft.irfft(s * gain(np.maximum(f, 1)), n)


def hum(n, base):
    t = np.arange(n) / R
    return sum(np.sin(2 * np.pi * base * k * t + k) / k for k in range(1, 16)) + 0.002 * rng.standard_normal(n)


def keys(n):
    x = 0.001 * rng.standard_normal(n)
    at = 0
    while at < n - R:
        length = 700
        x[at : at + length] += rng.standard_normal(length) * np.exp(-np.arange(length) / 120) * rng.uniform(0.3, 1)
        at += int(rng.uniform(0.08, 0.35) * R)
    return x


def babble(n):
    x = np.zeros(n)
    for k in range(8):
        v = load(k % 4)
        x += np.resize(np.roll(v, int(rng.integers(len(v)))), n) / np.sqrt(power(v))
    return x


def music(n):
    t = np.arange(n) / R
    beat = (t * 2) % 1
    chords = [(220, 277.2, 329.6), (196, 246.9, 293.7), (174.6, 220, 261.6), (164.8, 207.7, 246.9)]
    which = (t // 2).astype(int) % 4
    x = np.zeros(n)
    for c, notes in enumerate(chords):
        x += (which == c) * sum(np.sin(2 * np.pi * f * h * t) / h**1.5 for f in notes for h in range(1, 6))
    x *= 0.6 + 0.4 * np.exp(-4 * beat)
    return x + 3 * np.exp(-30 * beat) * rng.standard_normal(n)


NOISES = {
    "white": lambda n: rng.standard_normal(n),
    "pink": lambda n: shaped(n, lambda f: f**-0.5),
    "hum50": lambda n: hum(n, 50),
    "hum60": lambda n: hum(n, 60),
    "fan": lambda n: shaped(n, lambda f: 1 / (1 + (f / 500) ** 1.3)) + 0.02 * hum(n, 137),
    "keys": keys,
    "babble": babble,
    "music": music,
}


def own_highpass(x):
    """The fixed high-pass nnnoiseless applies before the network (util.rs BIQUAD_HP)."""
    m = len(x) + 9600
    z = np.exp(-2j * np.pi * np.arange(m // 2 + 1) / m)
    return np.fft.irfft(np.fft.rfft(x, m) * (1 - 2 * z + z**2) / (1 - 1.99599 * z + 0.996 * z**2), m)[: len(x)]


def magnitude_snr(est, ref):
    """Like SDR but on 20 ms short-time magnitudes, so phase shifts do not count."""
    spec = lambda x: np.abs(np.fft.rfft(np.lib.stride_tricks.sliding_window_view(x, 960)[::480] * np.hanning(960)))
    a, b = spec(est), spec(ref)
    return db(power(b)) - db(power(a - b))


def highpass(x, hz=80):
    w = 2 * np.pi * hz / R
    a, c = np.sin(w) / np.sqrt(2), np.cos(w)
    b0, b1, b2, a0, a1, a2 = (1 + c) / 2, -(1 + c), (1 + c) / 2, 1 + a, -2 * c, 1 - a
    h = np.zeros(9600)
    for i in range(len(h)):
        v = (b0 if i == 0 else b1 if i == 1 else b2 if i == 2 else 0) / a0
        v -= (a1 * h[i - 1] if i > 0 else 0) / a0 + (a2 * h[i - 2] if i > 1 else 0) / a0
        h[i] = v
    m = len(x) + len(h)
    return np.fft.irfft(np.fft.rfft(x, m) * np.fft.rfft(h, m), m)[: len(x)]


times, cache = [], {}


def filtered(x):
    key = hash(x.tobytes())
    if key not in cache:
        cache[key] = run_filter(x)
    return cache[key]


def run_filter(x):
    with tempfile.TemporaryDirectory() as d:
        a, b = os.path.join(d, "in"), os.path.join(d, "out")
        x.astype("<f4").tofile(a)
        n, p50, p99 = subprocess.check_output([*command, a, b], text=True).split()
        times.append((float(p50), float(p99)))
        return np.fromfile(b, "<f4").astype(float)


def delay_of(x, y):
    m = len(x) + len(y)
    c = np.fft.irfft(np.fft.rfft(y, m) * np.conj(np.fft.rfft(x, m)), m)
    lag = int(np.argmax(c[: R // 5]))
    return lag


def sisdr(est, ref):
    t = np.dot(est, ref) / np.dot(ref, ref) * ref
    return db(power(t)) - db(power(est - t))


def measure(clean, noisy, out, delay):
    out = out[delay:]
    n = min(len(out), len(clean)) // 480 * 480
    clean, noisy, out = clean[:n], noisy[:n], out[:n]
    act = active(clean)
    e = db(np.mean(frames(clean) ** 2, axis=1))
    loud = e > e.max() - 50
    quiet = ~(np.convolve(loud, np.ones(31), "same") > 0)  # 150 ms away from any speech
    quiet[:50] = False  # the filter starts up in the first half second
    a, c = frames(out)[act].ravel(), frames(clean)[act].ravel()
    r = dict(sisdr=sisdr(out[R // 2 :], clean[R // 2 :]), level=20 * np.log10(abs(np.dot(a, c) / np.dot(c, c)) + 1e-9))
    r["mag"] = magnitude_snr(out[R // 2 :], clean[R // 2 :])
    ref = own_highpass(clean)
    r["own"] = sisdr(out[R // 2 :], ref[R // 2 :])
    r["gain"] = sisdr(out[R // 2 :], clean[R // 2 :]) - sisdr(noisy[R // 2 :], clean[R // 2 :])
    q = np.repeat(quiet, 480)
    r["atten"] = db(power(noisy[q])) - db(power(out[q]))
    ten = lambda x: db(np.mean(frames(x[q], 4800) ** 2, axis=1))
    r["pump_gain"] = float(np.std(ten(out) - ten(noisy)))
    r["pump_floor"] = float(np.std(np.maximum(ten(out), -70)))  # changes under -70 dBFS are not counted
    return r


voices = {"david": speech(load(0)), "zira": speech(load(2))}
probe = voices["david"]
delay = delay_of(probe, filtered(probe))
print(f"delay {delay} samples = {delay / R * 1000:.2f} ms")
methods = {"raw": lambda x: (x, 0), "highpass": lambda x: (highpass(x), 0), "rnnoise": lambda x: (filtered(x), delay)}
for dry in (0.15, 0.3):  # part of the untouched input mixed back: less suppression, less pumping
    methods[f"rnnoise+{int(dry * 100)}% dry"] = lambda x, dry=dry: (
        (1 - dry) * filtered(x) + dry * np.concatenate([np.zeros(delay), own_highpass(x)])[: len(x) // 480 * 480],
        delay,
    )


def run(clean, noisy):
    got = {}
    for m, f in methods.items():
        out, d = f(noisy)
        got[m] = measure(clean, noisy, out, d)
    return got


def row(name, cases, keys):
    for m in methods:
        print(f"| {name} | {m} | " + " | ".join(f"{np.mean([c[m][k] for c in cases]):.1f}" for k in keys) + " |")


KEYS = ["gain", "atten", "level", "pump_gain", "pump_floor"]
matrix = {}
for noise, make in NOISES.items():
    for voice, clean in voices.items():
        n = make(len(clean))
        n /= np.sqrt(power(n))
        for snr in (20, 10, 5, 0):
            noisy = clean + n * 10 ** ((-23 - snr) / 20)
            matrix[noise, voice, snr] = run(clean, noisy)
print("\n| set | method | SI-SDRi dB | noise atten dB | speech level dB | gain std dB | floor std dB |")
print("|---|---|---|---|---|---|---|")
for snr in (20, 10, 5, 0):
    row(f"all noises {snr} dB", [v for k, v in matrix.items() if k[2] == snr], KEYS)
for noise in NOISES:
    row(f"{noise} 10 dB", [v for k, v in matrix.items() if k[0] == noise and k[2] == 10], KEYS)

print("\n| set | method | SI-SDR dB | SI-SDR vs high-passed clean dB | magnitude SNR dB | speech level dB |")
print("|---|---|---|---|---|---|")
row("clean, 4 voices", [run(speech(load(i)), speech(load(i))) for i in range(4)], ["sisdr", "own", "mag", "level"])
for level in (-43, -55):
    q = speech(load(0), level)
    row(f"quiet clean {level} dBFS", [run(q, q)], ["sisdr", "own", "mag", "level"])
a, b = speech(load(0)), speech(load(3))
two = a[: min(len(a), len(b))] + b[: min(len(a), len(b))]
row("two voices, clean", [run(two, two)], ["sisdr", "own", "mag", "level"])
for name in ("david", "zira"):
    c = voices[name]
    m = music(len(c))
    row(f"speech over music 0 dB ({name})", [run(c, c + m / np.sqrt(power(m)) * 10 ** (-23 / 20))], ["sisdr", "own", "mag", "level"])
print(f"\nfilter time per 10 ms frame: p50 {np.median([t[0] for t in times]):.1f} us, p99 {np.median([t[1] for t in times]):.1f} us")
