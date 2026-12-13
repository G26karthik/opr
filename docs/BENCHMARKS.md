# Benchmarks

Measured on 13 December 2026 on one Windows laptop. They say nothing about other graphics cards, macOS or
Linux. All 118 runs are in [live_raw.csv](../crates/bench/results/live_raw.csv); every median with its range is
in [live.md](../crates/bench/results/live.md).

## Method

`opr-bench play` shows an animated scene on the whole display. Every picture carries a machine-readable
number. A recorder records the display, and the analysis decodes the file, finds the number in each frame and
compares the frame with the exact picture that was shown. Each scene was recorded three times for 15 seconds at
1920x1080 and 30 frames per second, only while nobody used the computer. Runs that overlapped with other work of ours were deleted and
repeated. The recorders took turns, except OPR High, which was measured afterwards on the same day.

- **Computer:** Windows 11 build 26300, Ryzen 9 8945HS, Radeon 780M (drives the display), RTX 4060 Laptop, 32 GB.
- **OPR Automatic, OPR High:** the engine with system sound, hardware encoder. **OPR software:** the same on the
  processor alone, with the Windows software encoder.
- **OBS quality:** OBS Studio 33.0.3, hardware H.264 at constant quality (CQP 24), the setting we chose as a fair
  high-quality opponent. **OBS default:** OBS as it is after installation, 6000 kbit/s.
- **ffmpeg:** `ddagrab` and `h264_amf` at CQP 24, without sound.

The OPR runs used the recording engine without its window (commit `b2dcc7c`). OBS ran minimised, with its
interface. No other screen recorder was measured; see [competitors](research/competitors.md) for what they say
about themselves.

## File size and sharpness

Average bit rate in kbit/s; lower is smaller. Below it the sharpness of edges and text (SSIM on edge
areas, 1 is identical to the screen).

| Scene | OPR Automatic | OPR High | OPR software | OBS quality | OBS default | ffmpeg |
|---|---|---|---|---|---|---|
| Still document | 41<br>0.9946 | 47<br>0.9974 | 44<br>0.9947 | 124<br>0.9974 | 6012<br>0.9997 | 142<br>0.9973 |
| Typing code | 50<br>0.9859 | 60<br>0.9936 | 56<br>0.9868 | 157<br>0.9935 | 6012<br>0.9993 | 165<br>0.9921 |
| Slides | 197<br>0.9858 | 291<br>0.9912 | 205<br>0.9856 | 330<br>0.9948 | 6012<br>0.9995 | 332<br>0.9932 |
| Scrolling a page | 1268<br>0.9924 | 1796<br>0.9959 | 728<br>0.9913 | 2058<br>0.9964 | 6012<br>0.9995 | 2021<br>0.9963 |
| Desktop work | 125<br>0.9937 | 212<br>0.9971 | 163<br>0.9932 | 280<br>0.9969 | 6012<br>0.9997 | 282<br>0.9963 |
| Fast motion | 2106<br>0.9695 | 3837<br>0.9753 | 2694<br>0.9658 | 3739<br>0.9745 | 6073<br>0.9732 | 4018<br>0.9417 |

- **At similar quality** (OPR High against OBS quality) the files of OPR are 34% smaller on average (geometric
  mean). Five scenes are within 0.001 in sharpness. On slides OPR is softer (0.9912 against 0.9948), so that
  saving is not at equal quality. On fast motion OPR is 3% larger and slightly sharper.
- **OPR Automatic**, the default, is 54% smaller than OBS quality, and measurably softer in every scene.
- OBS as installed is the sharpest in five of six scenes and needs 3 to 147 times the space of OPR Automatic.

Most of the gain on quiet scenes comes from not storing frames in which nothing changed.

## Load on the computer

The range of the medians of the six scenes. 100% is one of 16 processor threads.

| | OPR Automatic | OPR High | OPR software | OBS quality | OBS default | ffmpeg |
|---|---|---|---|---|---|---|
| Processor, % of one core | 4 to 7 | 2 to 7 | 10 to 121 | 22 to 28 | 20 to 26 | 56 to 81 |
| Memory, MB (peak, private) | 102 to 112 | 102 to 105 | 161 to 165 | 280 to 283 | 498 to 505 | 144 to 155 |
| Finishing the file, s | 0.04 to 0.06 | 0.03 to 0.05 | 0.05 to 0.06 | 0.14 to 0.15 | 0.60 to 0.62 | 0.12 to 0.35 |
| Pictures missing, desktop work (of about 245) | 6 | 7 | 19 | 67 | 62 | 3 |
| Pictures missing, fast motion (of about 445) | 9 | 13 | 38 | 54 | 88 | 4 |

ffmpeg copies every picture through main memory here, which costs it processor time. It missed the fewest pictures.

## Sound and picture

A flash and a beep once per second for one minute, twice. Offset of the sound against the picture:

| | Median | 5th to 95th percentile | Drift per minute |
|---|---|---|---|
| OPR Automatic | +3.7 ms | -4.3 to 12.0 ms | -0.8 ms |
| OPR software | -8.6 ms | -15.7 to 19.9 ms | 2.1 ms |

The beeps were not found in the OBS files, so OBS has **no** result here. We do not know whether OBS or our setup
is the reason.

## Where OPR loses

- The flash scene: OPR Automatic wrote 172 kbit/s, OBS quality 51, at about the same sharpness. Of the 172, 30 are video and 128 are the sound track, which OBS does not have in that file ([compression.md](research/compression.md), section 8.5); the sound track should have been mostly silence, and why it is not was not found.
- Starting: the first picture arrives 0.3 to 0.6 s after the command, in OBS after 0.1 s (OBS already captures before).
- The software path loses pictures under fast motion (38 of 443) and uses more than one whole thread there.

## Not measured

Intel graphics, NVIDIA as the recording card in this comparison, 60 frames per second, 4K, battery use, long
recordings of the competitors, and any recorder on macOS. On Linux there is only a check that recording keeps up:
see [PROGRESS](PROGRESS.md).

## Run it again

It takes over the screen for about 50 minutes and pauses whenever you touch the computer.

```text
set CARGO_TARGET_DIR=C:\build\opr
cargo build --release -p opr-bench -p opr-engine --bins --example session
cd crates\bench\scripts
python live.py run --seconds 15 --reps 3 --avsync 2 --budget-min 120
python live.py report
```

`live.py` explains where it expects the portable OBS. The encoder comparison that led to the settings is in
[compression.md](research/compression.md).
