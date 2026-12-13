# Benchmarks

Measured on 13 December 2026 on one Windows laptop. They say nothing about other graphics cards, macOS or
Linux. All 158 runs are in [live_raw.csv](../crates/bench/results/live_raw.csv); every median with its range is
in [live.md](../crates/bench/results/live.md).

## Method

`opr-bench play` shows an animated scene on the whole display. Every picture carries a machine-readable
number. A recorder records the display, and the analysis decodes the file, finds the number in each frame and
compares the frame with the exact picture that was shown. Each scene was recorded three times for 15 seconds at
1920x1080 and 30 frames per second, only while nobody used the computer. The recorders took turns, in a different
order in every round.

- **Computer:** Windows 11 build 26300, Ryzen 9 8945HS, Radeon 780M (drives the display), RTX 4060 Laptop, 32 GB.
- **OPR:** the application (commit `124cb30`; later commits did not touch Windows) with its toolbar on the screen, started and stopped with its
  shortcut, screen and system sound, hardware encoder, at each of its three quality settings. Automatic is the default.
- **OPR software:** the same engine without a window, on the processor alone with the Windows software encoder.
- **OBS quality:** OBS Studio 33.0.3, minimised, screen and system sound, hardware H.264 at constant quality (CQP 24), the
  setting we chose as a fair high-quality opponent. **OBS open:** the same with its window open.
  **OBS default:** OBS as it is after installation, 6000 kbit/s.
- **ffmpeg:** `ddagrab` and `h264_amf` at CQP 24, without sound.

No other screen recorder was measured; see [competitors](research/competitors.md) for what they say about themselves.

## File size and sharpness

Average bit rate in kbit/s with sound; lower is smaller. Below it the sharpness of edges and text (SSIM on edge
areas, weighted by the time each picture is on the screen; 1 is identical to the screen). OBS open is within 7% of OBS quality in size and
0.0001 in sharpness.

| Scene | OPR Automatic | OPR High | OPR Compact | OPR software | OBS quality | OBS default | ffmpeg |
|---|---|---|---|---|---|---|---|
| Still document | 51<br>0.9974 | 51<br>0.9974 | 43<br>0.9876 | 50<br>0.9974 | 124<br>0.9974 | 6012<br>0.9997 | 143<br>0.9973 |
| Typing code | 66<br>0.9936 | 68<br>0.9936 | 47<br>0.9737 | 65<br>0.9940 | 157<br>0.9935 | 6012<br>0.9993 | 166<br>0.9921 |
| Slides | 257<br>0.9936 | 297<br>0.9940 | 147<br>0.9823 | 264<br>0.9936 | 326<br>0.9948 | 6012<br>0.9995 | 330<br>0.9930 |
| Scrolling a page | 1469<br>0.9956 | 1795<br>0.9967 | 931<br>0.9866 | 843<br>0.9945 | 2080<br>0.9964 | 6012<br>0.9995 | 2113<br>0.9963 |
| Desktop work | 158<br>0.9971 | 213<br>0.9971 | 127<br>0.9860 | 184<br>0.9967 | 285<br>0.9969 | 6011<br>0.9997 | 282<br>0.9963 |
| Fast motion | 2116<br>0.9697 | 3810<br>0.9753 | 1653<br>0.9586 | 2718<br>0.9657 | 3670<br>0.9745 | 6114<br>0.9732 | 3947<br>0.9418 |

- **OPR Automatic**, the default, writes files 44% smaller than OBS quality on average (geometric mean). Text is as
  sharp in a still document, while typing and in desktop work. It is slightly softer on slides (0.9936 against 0.9948), in
  scrolling (0.9956 against 0.9964) and in fast motion (0.9697 against 0.9745), where it gives up sharpness on purpose while much changes.
- **OPR High** is 31% smaller at about the sharpness of OBS quality: at most 0.0008 below it (slides), 0.0008 above it in fast
  motion, where its file is 4% larger.
- **OPR Compact** is 60% smaller and visibly softer.
- OBS as installed is the sharpest in five of six scenes and needs 3 to 118 times the space of OPR Automatic.

Most of the gain on quiet scenes comes from not storing pictures in which nothing changed. OPR still writes four or five
unchanged ones per second, because its toolbar draws the time on the recorded display; they cost next to nothing.

## Load on the computer

The range of the medians of the six scenes. 100% is one of 16 processor threads. The three OPR settings hardly differ; this is Automatic.

| | OPR | OPR software | OBS quality | OBS open | OBS default | ffmpeg |
|---|---|---|---|---|---|---|
| Processor, % of one thread | 4 to 7 | 12 to 140 | 21 to 27 | 25 to 30 | 17 to 22 | 46 to 63 |
| Memory, MB (peak, private) | 111 to 120 | 163 to 167 | 283 to 286 | 331 to 338 | 501 to 508 | 145 to 155 |
| Finishing the file, s | 0.02 to 0.04 | 0.03 to 0.04 | 0.12 to 0.15 | 0.12 to 0.15 | 0.59 to 0.61 | 0.11 to 0.36 |
| Pictures missing, desktop work (of about 246) | 11 | 16 | 52 | 17 | 21 | 2 |
| Pictures missing, fast motion (of about 446) | 21 | 43 | 65 | 25 | 122 | 13 |

ffmpeg copies every picture through main memory here, which costs it processor time. It missed the fewest pictures.

## Sound and picture

A flash and a beep once per second for one minute, twice. Offset of the sound against the picture:

| | Run 1, median | Run 2, median | 5th to 95th percentile | File, kbit/s |
|---|---|---|---|---|
| OPR Automatic | +1.2 ms | +2.1 ms | -17 to 11 ms | 64 |
| OPR software | -7.2 ms | -5.3 ms | -20 to 31 ms | 115 |
| OBS quality | -21.5 ms | -26.1 ms | -28 to 7 ms | 207 |
| OBS open | +22.2 ms | -25.5 ms | -22 to 24 ms | 208 |
| OBS default | +18.8 ms | +30.7 ms | 6 to 29 ms | 6169 |

OBS stores its sound at a constant 160 kbit/s; OPR writes almost nothing while it is silent.

## The start

From the command until the first picture in the file: OPR 0.17 s (median; the first recording after the program has
started takes longer), OBS 0.07 s. OBS captures before it is asked to record. Before this version OPR took 0.3 to 0.6 s.

## A slow computer without a graphics card

Emulated: the same laptop with the recorder limited to one processor thread and the software encoder, fast motion. OPR recorded
29 pictures per second, 22 before it learned to change to a cheaper encoder setting; that setting makes the file 19 to 121%
larger and applies only when the processor cannot keep up. A real old computer was not measured.

## Where OPR loses

- Slides, scrolling and fast motion: Automatic is slightly softer than OBS quality, see above.
- Starting takes 0.1 s longer than in OBS.
- The software path loses pictures under fast motion (43 of 446) and uses more than one whole thread there.
- ffmpeg catches more of the pictures than OPR does.

## Not measured

Intel graphics, NVIDIA as the recording card in this comparison, 60 frames per second, 4K, battery use, long
recordings of the competitors, and any recorder on macOS. On Linux there is only a check that recording keeps up:
see [PROGRESS](PROGRESS.md).

## Run it again

It takes over the screen for about 75 minutes and pauses whenever you touch the computer.

```text
set CARGO_TARGET_DIR=C:\build\opr
cargo build --release -p opr -p opr-engine --bin opr --example session
cd crates\bench
cargo build --release
cd scripts
python live.py run --recorders app,app-high,app-compact,opr-sw,obs-default,obs-quality,obs-quality-open,ffmpeg --seconds 15 --reps 3 --avsync 2 --budget-min 120
python live.py report
```

`live.py` explains where it expects the portable OBS. The encoder comparison that led to the settings is in
[compression.md](research/compression.md).
