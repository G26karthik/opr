#!/usr/bin/env python
"""Measures the smaller copies (opr_engine::mp4::shrink) on synthetic recordings: no screen, camera or microphone.

  python shrink.py OUT_DIR [CASE ...]     # cases: presenter motion still; needs ffmpeg and numpy

Needs, in CARGO_TARGET_DIR: the engine tests (cargo test -p opr-engine --no-run), the shrink example
(cargo build --release -p opr-engine --example shrink) and opr-bench (cargo build --release -p opr-bench).
Each source goes through the real scheduler and encoder (offline harness) with speech from Windows
text-to-speech. Scores compare what a viewer sees at 30 frames a second with the original scaled to the
copy's size; presenter text is scored left of the camera bubble.
"""
import ctypes, glob, json, os, re, subprocess, sys
from ctypes import wintypes
from pathlib import Path

HERE = Path(__file__).resolve().parent
TARGET = Path(os.environ["CARGO_TARGET_DIR"])
EXAMPLE = TARGET / "release" / "examples" / "shrink.exe"
BENCH = TARGET / "release" / "opr-bench.exe"
W, H, FPS = 1920, 1080, 30
BUBBLE = 384
CASES = {"presenter": 300, "motion": 300, "still": 1200}
SPEECH = ("This is a synthetic recording for measuring smaller copies. The quick brown fox jumps over the lazy dog. "
          "First we open the settings, then we choose the area to record, and finally we share the file. ") * 3


def run(*cmd, **kw):
    return subprocess.run([str(c) for c in cmd], check=True, capture_output=True, **kw)


def speech(out):
    wav = out / "speech.wav"
    if not wav.exists():
        script = ("Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
                  "$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, 'Sixteen', 'Stereo'); "
                  f"$s.SetOutputToWaveFile('{wav}', $f); $s.Speak('{SPEECH}'); $s.Dispose()")
        run("powershell", "-NoProfile", "-Command", script)
    return wav


def source(out, case, seconds):
    mp4 = out / f"{case}.mp4"
    if mp4.exists():
        return mp4
    prefix = out / case
    env = dict(os.environ, OPR_OFFLINE_OUT=str(prefix), OPR_OFFLINE_ENCODER=os.environ.get("ENCODER", "amd"),
               OPR_OFFLINE_QUALITY="automatic")
    if case == "presenter":
        env["PRESENTER"] = f"{W},{H},{FPS},{seconds},{BUBBLE}"
        env["OPR_OFFLINE_CAMERA"] = f"{W - BUBBLE - 32},{H - BUBBLE - 32},{BUBBLE},{BUBBLE}"
        gen = [sys.executable, HERE / "presenter.py", "gen"]
    else:
        gen = [BENCH, "gen", {"motion": "rapidmotion", "still": "codetyping"}[case], W, H, FPS, seconds, "--pix", "bgra"]
    exe = max(glob.glob(str(TARGET / "debug" / "deps" / "opr_engine-*.exe")), key=os.path.getmtime)
    pipe = subprocess.Popen([str(c) for c in gen], stdout=subprocess.PIPE, env=env)
    run(exe, "platform::windows::video::offline::offline", "--exact", "--ignored", stdin=pipe.stdout, env=env)
    pipe.stdout.close()
    assert pipe.wait() == 0
    run(EXAMPLE, "mux", f"{prefix}.h264", f"{prefix}.csv", speech(out), mp4, W, H)
    for tail in (".h264", ".pts", ".csv"):
        Path(f"{prefix}{tail}").unlink()
    return mp4


class Memory(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (n, ctypes.c_size_t) for n in ("peak_ws", "ws", "qp", "q", "qn", "n", "page", "peak_page", "private")]


def measured(*cmd):
    """Runs a program; its output and its peak working set and commit in MB (not the GPU's memory)."""
    p = subprocess.Popen([str(c) for c in cmd], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        text = p.communicate(timeout=1800)[0].strip()
    except subprocess.TimeoutExpired:
        p.kill()
        text = "stopped after 30 minutes: " + p.communicate()[0].strip()
    m = Memory()
    m.cb = ctypes.sizeof(m)
    ctypes.WinDLL("psapi").GetProcessMemoryInfo(wintypes.HANDLE(int(p._handle)), ctypes.byref(m), m.cb)
    return p.returncode, text, m.peak_ws / 1e6, m.peak_page / 1e6


def probe(file):
    out = run("ffprobe", "-v", "error", "-count_packets", "-show_entries",
              "stream=codec_type,width,height,nb_read_packets,duration,bit_rate", "-of", "json", file).stdout
    streams = {s["codec_type"]: s for s in json.loads(out)["streams"]}
    return streams["video"], streams["audio"]


def score(original, copy, size, case):
    w, h = size
    crop = f",crop={int(w * 0.76) // 2 * 2}:{h}:0:0" if case == "presenter" else ""
    graph = (f"[0:v]fps={FPS},scale={w}:{h}:flags=area{crop},split[a][b];"
             f"[1:v]fps={FPS}{crop},split[c][d];[c][a]ssim;[d][b]psnr")
    err = subprocess.run(["ffmpeg", "-v", "info", "-nostats", "-i", str(original), "-i", str(copy), "-lavfi", graph,
                          "-an", "-f", "null", "-"], capture_output=True, text=True, check=True).stderr
    return (float(re.search(r"SSIM .*All:([\d.]+)", err)[1]), float(re.search(r"PSNR .*average:([\d.]+)", err)[1]))


def sound(original, copy):
    """SNR of the copy's decoded sound against the original's, in dB, and the delay between them in samples."""
    import numpy as np
    pcm = lambda f: np.frombuffer(run("ffmpeg", "-v", "error", "-i", f, "-map", "0:a:0", "-ac", "1", "-f", "f32le", "-").stdout,
                                  np.float32)
    a, b = pcm(original), pcm(copy)
    n = min(len(a), len(b))
    head = slice(0, min(n, 48000 * 20))
    size = 2 * (head.stop - head.start)
    corr = np.fft.irfft(np.fft.rfft(b[head], size) * np.conj(np.fft.rfft(a[head], size)), size)
    lag = int(np.argmax(corr))
    lag = lag - size if lag > size // 2 else lag
    noise = float(np.mean((a[:n] - b[:n]) ** 2))
    snr = 10 * np.log10(float(np.mean(a[:n] ** 2)) / noise) if noise else float("inf")
    return snr, lag, (len(b) - len(a)) / 48000


def main():
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for case in sys.argv[2:] or CASES:
        src = source(out, case, int(os.environ.get("SECONDS", CASES[case])))
        video, audio = probe(src)
        print(f"{case}: original {src.stat().st_size / 1e6:.1f} MB, {float(video['duration']):.0f} s, "
              f"{video['nb_read_packets']} frames, audio {int(audio['bit_rate']) // 1000} kbit/s", flush=True)
        for mb in (10, 25, 50):
            if mb * 1_000_000 >= src.stat().st_size:
                print(f"  {mb} MB: not offered (the recording is smaller)", flush=True)
                continue
            copy = out / f"{case}-{mb}.mp4"
            copy.unlink(missing_ok=True)
            code, text, ws, commit = measured(EXAMPLE, src, copy, mb)
            if code:
                print(f"  {mb} MB: {text}", flush=True)
                continue
            v, a = probe(copy)
            ssim, psnr = score(src, copy, (v["width"], v["height"]), case)
            snr, lag, longer = sound(src, copy)
            print(f"  {mb} MB: {copy.stat().st_size / 1e6:.2f} MB, {v['width']}x{v['height']}, {v['nb_read_packets']} frames, "
                  f"{float(v['duration']):.2f} s, SSIM {ssim:.4f}, PSNR {psnr:.1f} dB, audio {int(a['bit_rate']) // 1000} kbit/s "
                  f"SNR {snr:.0f} dB lag {lag} length {longer:+.3f} s, peak {ws:.0f} MB (commit {commit:.0f}) | {text}", flush=True)
            if not os.environ.get("KEEP"):
                copy.unlink()


if __name__ == "__main__":
    main()
