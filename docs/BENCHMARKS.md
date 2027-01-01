# Benchmarks

Measured on 13 December 2026 on one Windows laptop (the commit under Method, before 0.1.2; a development build from before 0.1.3 is compared with v0.1.2 [below](#the-development-version-against-v012)), and [on 25 December](#without-a-graphics-chip-against-obs-25-december-2026) with 1.2.0 on hosted computers without a graphics chip. They say nothing about other graphics cards, macOS or
Linux. All 158 runs of 13 December are in [live_raw.csv](../crates/bench/results/live_raw.csv); every median with its range is
in [live.md](../crates/bench/results/live.md).

## Before the first recording

What a recorder costs before it records, on one hosted Windows computer of GitHub (four threads, no graphics chip, camera or microphone), 25 December 2026. Eight starts each,
taking turns; the time is the median of starts two to eight until a window was up, the memory (private) what the program holds ten seconds after that. OBS Studio and ShareX as their
portable packages, Cap as its installer leaves it. All starts: [footprint.csv](../crates/bench/results/footprint.csv), made by [footprint.py](../crates/bench/scripts/footprint.py)
in [compare.yml](../.github/workflows/compare.yml) (run 51796682478).

| | OPR 1.2.0 | OBS Studio 33.0.3 | ShareX 22.5.0 | Cap 0.7.1 |
|---|---|---|---|---|
| Download, Windows x64 | **4.1 MB** | 193.8 MB | 168.2 MB | 148.1 MB |
| On the disk | **9.4 MB**, 4 files | 617 MB, 2,298 files | 542 MB, 852 files | 440 MB, 147 files |
| First start | **0.07 s** | 3.9 s | 1.1 s | 0.17 s |
| Later starts | **0.07 s** | 0.30 s | 0.91 s | 0.11 s |
| Memory, waiting | **6 MB** | 113 MB | 99 MB | 183 MB |

The first window counts, whatever it shows: nobody looked, and on a fresh installation it may be a welcome page. With a camera preview or a microphone level on the screen every one of them needs more. Not measured: Loom (its terms
forbid publishing measurements of the free plan), Camtasia (the same for its trial), ShareX's recordings (its new recorder wants a hardware encoder, which this computer has not).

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

No other screen recorder was measured; see [competitors](dev/research/competitors.md) for what they say about themselves.

## File size and sharpness

Average bit rate in kbit/s with a sound track in which nothing plays (speech would add 96 to 128 kbit/s to OPR's files); lower is smaller. Below it the sharpness of edges and text (SSIM on edge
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

- **OPR Automatic**, the default, writes files 21% (slides) to 59% (still document) smaller than OBS quality. Over the
  six scenes it is 39% smaller by total bytes (every scene ran equally long, so busy scenes count most) or 44% by the
  geometric mean of the six ratios (every scene counts alike); neither is the one true figure. Text is as
  sharp in a still document, while typing and in desktop work. It is slightly softer on slides (0.9936 against 0.9948), in
  scrolling (0.9956 against 0.9964) and in fast motion (0.9697 against 0.9745), where it gives up sharpness on purpose while much changes. So these are not sizes at equal quality.
- **OPR High** has about the sharpness of OBS quality: at most 0.0008 below it (slides), 0.0008 above it in fast motion.
  It is 7% smaller by total bytes and 31% by geometric mean: 59% smaller on a still document, 4% larger in fast motion.
- **OPR Compact** is 56% (total bytes) to 60% (geometric mean) smaller and visibly softer.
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

Read the missing pictures with care. The analysis counted only pictures between the first and the last one found in the
file, so pictures lost at the very start or end were not counted. In fast motion nearly every missing picture came with a
repeated one (OPR: 19 to 24 missing and 19 to 22 repeated per run), which points to a 30 fps recording sampling a 30 fps
animation on a 144 Hz display, where pictures stay up unevenly, more than to pictures being dropped. The benchmark script
on the development branch now also counts the start, the end and the length of each gap; these figures have not been
measured again with it.

## Sound and picture

A flash and a beep once per second for one minute, twice. Offset of the sound against the picture:

| | Run 1, median | Run 2, median | 5th to 95th percentile | File, kbit/s |
|---|---|---|---|---|
| OPR Automatic | +1.2 ms | +2.1 ms | -17 to 11 ms | 64 |
| OPR software | -7.2 ms | -5.3 ms | -20 to 31 ms | 115 |
| OBS quality | -21.5 ms | -26.1 ms | -28 to 7 ms | 207 |
| OBS open | +22.2 ms | -25.5 ms | -22 to 24 ms | 208 |
| OBS default | +18.8 ms | +30.7 ms | 6 to 29 ms | 6169 |

This is system sound, not a microphone. Later engine-only runs of the same scene (18 December 2026) read about 6 or about
16 ms per run, from the Windows loopback timestamps ([PROGRESS](dev/PROGRESS.md)); those raw files are not committed.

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

## The development version against v0.1.2

Measured on 19 December 2026 on the same laptop. The development branch `dev` (commit `8ec6c7f`, a build from before 0.1.3, not released) against
the v0.1.2 release, both as the engine's `session` example without the toolbar, so the missing pictures are not comparable
with the tables above. Synthetic scenes from `opr-bench play`, recorded from the real display (physical capture), three
runs of 15 seconds at 1920x1080 and 30 frames per second each. A heavy program of another project ran at the same time,
so processor numbers are higher than on an idle computer and compare only with each other. One run (software, fast motion,
`dev`) is left out: the process tree of the measurement caught an unrelated process through a reused process id
(fixed in `liveproc.py`, `a55e535`). The per-run rows of this section and the next two were not committed; only these
medians are in the repository.

Recording the display. Bit rate in kbit/s, processor in % of one thread, median of three runs, `dev` / v0.1.2:

| Scene | Hardware kbit/s | Hardware processor | Software kbit/s | Software processor |
|---|---|---|---|---|
| Still document | 47 / 47 | 2.9 / 2.5 | 49 / 50 | 5.3 / 8.1 |
| Typing code | 59 / 59 | 2.7 / 3.0 | 65 / 65 | 15.6 / 15.2 |
| Slides | 258 / 258 | 2.5 / 2.4 | 278 / 278 | 14.2 / 11.1 |
| Scrolling a page | 1467 / 1469 | 3.4 / 3.4 | 458 / 522 | 24.2 / 24.6 |
| Desktop work | 158 / 157 | 4.9 / 3.6 | 184 / 185 | 38.5 / 44.6 |
| Fast motion | 2165 / 2181 | 6.4 / 5.5 | 2709 / 2727 | 151.7 / 136.4 |

- Sharpness of edges is the same to four decimals in every scene. No picture was missing in any run of either version.
- Memory (peak, private): hardware 145 to 148 MB against 116 to 118 MB; software 163 to 166 MB in both. Of the 30 MB,
  about 21 MB are the long-term references (measured with them switched off) and about 5 MB were textures created with
  initial data; `5e8af37` fills them by a copy from one texture and brings `dev` to 142 MB (desktop, 10 s, three runs,
  v0.1.2 116 MB). The rest is not explained yet.
- Start, command to first picture: hardware 0.17 s in both (desktop work); software 0.14 s against 0.37 s, but the
  three v0.1.2 runs ranged from 0.14 to 0.37 s, so this is not a proven gain. Finishing the file: 0.02 to 0.05 s in both.

The encoder alone, on the same pictures (offline, `cargo test offline`, synthetic; "camera" is a moving camera picture
drawn over the screen, not a real camera). Bit rate in kbit/s at 1920x1080, `dev` / v0.1.2, sharpness equal unless noted:

| Scene | AMD hardware | Software |
|---|---|---|
| Still document | 25.9 / 25.9 | 28.9 / 28.9 |
| Typing code | 42.6 / 39.5 | 45.4 / 45.5 |
| Slides | 187.0 / 187.3 | 204.1 / 204.1 |
| Scrolling a page | 1437 / 1440 | 514 / 515 |
| Desktop work | 160.9 / 163.3 | 191.4 / 191.5 |
| Fast motion | 2114 / 2133 | 2665 / 2687 |
| Camera over the screen | 2609 / 2609 | 2791 / 2791 |
| Flash and beep | 41.0 / 32.0 | 85.6 / 82.2 |

- Flash and beep +28 % on AMD: `dev` places the colour samples where H.264 expects them by default (`20939f8`, a
  correctness fix). The decoded brightness is identical; only colour differs. Unchanged with long-term references off.
- Typing code +8 % on AMD at equal sharpness: the cost of long-term references (39.4 with them off). They are kept because
  they cut switching between two slides by 26 % (AMD) and 56 % (NVIDIA), see [compression.md](dev/research/compression.md) section 10.
- At 3840x2160 (`dev` only; v0.1.2 cannot encode this size offline), AMD / software: still document 54 / 60, desktop work
  347 / 440, fast motion 7854 / 10101, camera over the screen 10215 / 10637 kbit/s. Encoder time per picture 4.7 to
  17.0 ms (AMD) and 15.4 to 19.6 ms (software, under the other program's load); at 1080p 2.3 to 6.8 and 4.9 to 7.4 ms.
- 60 frames per second on AMD (Radeon 780M, 1280x720, the engine's frame-rate test, a synthetic scene, debug build): with
  the encoder's low-latency mode, as in v0.1.2 and in `dev` before `7ac3f9c`, the test held 60 on an idle computer but
  fell to 32.8 under heavy load, and to 39.2 and 38.8 in 2 of 9 runs with all 16 threads busy, because the encoder then
  returned one picture every 23 to 27 ms. Without it, 60 held in 9 of 9 such runs, and the offline sizes above moved by
  at most +0.7 %. Its cost is in the next section.
- Since 21 December 2026 AMD keeps low-latency mode for H.264 at 30 frames per second or less up to 2880x1800, and drops
  it at 60, above that size and for AV1. Release build, 1080p, 16 busy threads on a shared machine: at 30 with it, 30
  held in 11 of 11 runs and the video engine was busy 7.2 to 9.8 % against 16.1 to 22.4 % without it; at 60 with it,
  1 of 6 runs fell to 31.9, without it 6 of 6 held 59.7 to 60.1. Details: [windows.md](dev/research/windows.md).

## Without a graphics chip, against OBS (25 December 2026)

A hosted Windows computer of GitHub (four threads of an AMD EPYC 9V45, 16 GB, no graphics chip, camera or microphone), started with the
label `compare` on a pull request ([compare.yml](../.github/workflows/compare.yml)). Each scene three times for 20 seconds at 1920x1080 and 30
frames per second, 48 runs, all valid: [hosted_raw.csv](../crates/bench/results/hosted_raw.csv). Everybody encodes on the processor: OPR with the
Windows encoder at Automatic, OBS Studio 33.0.3 with x264 at CRF 23 veryfast, and OBS as installed (6000 kbit/s). Medians; sharpness as above.

| Scene | OPR, kbit/s | OBS x264, kbit/s | OPR, sharpness | OBS x264, sharpness | OPR, CPU | OBS x264, CPU |
|---|---|---|---|---|---|---|
| Still document | 45 | 119 | 0.9974 | 0.9971 | 13 % | 215 % |
| Typing code | 58 | 131 | 0.9940 | 0.9948 | 18 % | 215 % |
| Scrolling a page | 507 | 1130 | 0.9954 | 0.9895 | 23 % | 230 % |
| Desktop work | 187 | 246 | 0.9968 | 0.9963 | 26 % | 224 % |

- OPR's files are 51 % smaller by total bytes, as sharp or sharper in three scenes and slightly softer while typing. OBS as installed is the
  sharpest (0.998 to 1.000) and writes 12 to 133 times as much.
- Processor time is in percent of one thread, of 400. **Do not carry this gap over to a normal computer.** OBS draws its picture with the graphics
  chip; here the processor has to pretend to be one. With a graphics chip the figures were 4 to 7 % against 21 to 27 % (above).
- Memory: 166 to 169 MB against 430 MB.
- Pictures missing on this slow computer, scrolling and desktop work: OPR 9 of 143 and 26 of 313, OBS 28 of 144 and 52 of 313.
- Not covered: other settings of either program, sound, 60 frames per second, any computer with a hardware encoder.

The same comparison on a second, slower hosted computer ([hosted_raw_2.csv](../crates/bench/results/hosted_raw_2.csv)): files 43 % smaller, sharpness
within 0.001 of OBS or better, processor 23 to 42 % against 345 to 359 %, memory 166 to 172 MB against 430 MB.

**1.2.0 against 1.1.0** (a build from before its last two fixes: a very short pause, and the levelling of the voice). In the runs above 1.1.0 seemed to need 5 % of a thread less on still scenes, but it always ran after OPR and the
new version after OBS. Taking turns alone, eight times on three scenes ([hosted_pair_raw.csv](../crates/bench/results/hosted_pair_raw.csv)), they are
the same: processor 19, 27 and 44 % against 20, 29 and 43 %, memory 167 to 169 MB for both, file sizes within 0.5 %. On the laptop of this page, five
alternating runs of the engine alone gave the same answer with the hardware encoder at 30 and 60 frames per second and with the software one.

## 60 frames per second, `dev` against v0.1.2

Measured on 20 December 2026, same laptop and method as the section above, at 60 frames per second: `dev` (`795dbc6`)
against v0.1.2, Automatic quality on the hardware path, three runs of 15 seconds per scene, the other project's program
running again. The reports name `795dbc6` for both; the v0.1.2 runs used binaries built from its tag. Pictures are the
scene's distinct pictures present / missing / repeated; "video engine" is the time the GPU's video encoder was busy.
Medians, `dev` / v0.1.2:

| Scene | kbit/s | Pictures | Processor, % of one thread | Memory MB | Video engine % |
|---|---|---|---|---|---|
| Still document | 46 / 46 | 29/0/0 in both | 4.8 / 2.4 | 148 / 123 | 0.9 / 0.5 |
| Typing code | 59 / 59 | 87/0/0 in both | 5.0 / 3.4 | 149 / 117 | 3.6 / 1.5 |
| Slides | 347 / 347 | 52/0/13 in both | 3.5 / 3.0 | 146 / 116 | 2.7 / 1.2 |
| Scrolling a page | 786 / 790 | 194/0/10 in both | 5.4 / 3.1 | 148 / 117 | 9.6 / 3.9 |
| Desktop work | 212 / 208 | 466/4/4 in both | 8.5 / 6.7 | 147 / 118 | 20.1 / 7.8 |
| Fast motion | 3422 / 3461 | 885/6/3 / 887/4/0 | 14.0 / 12.2 | 149 / 117 | 39.3 / 15.3 |

- Sharpness of edges is the same in every scene. Start 0.17 s against 0.15 to 0.16 s; finishing 0.04 to 0.06 s in both.
- High quality, fast motion / desktop work: 6405 / 6489 and 267 / 264 kbit/s, processor 13.2 / 10.3 and 9.4 / 6.0,
  video engine 39.1 / 15.5 and 20.7 / 7.8, sharpness equal. In fast motion `dev` missed 12 of 900 pictures in the
  median run against 4; in the interleaved runs below it missed 3 to 4, the same as with low-latency mode on.
- Where the extra cost comes from: `dev` with and without `7ac3f9c`, interleaved (two rounds of two runs, fast motion,
  desktop work and still document at 30, fast motion at high quality at 60). Bit rate, pictures and sharpness were
  identical. Without low-latency mode the processor rose by 1.5 to 3 % of one thread (fast motion 8.5 to 9.1 against
  5.8 to 7.2 at 30, 13.8 to 14.8 against 11.2 to 12.1 at 60), memory by about 7 MB (148 to 150 against 140 to 143) and
  video engine time 2.5 times (fast motion 20 against 7.7 % at 30, 39 against 15.5 % at 60). So most of the processor
  gap and all of the video engine gap to v0.1.2 are this setting, kept for the frame rate under load above; about
  21 MB of the memory are the long-term references. Battery use was not measured.

## Not measured

OPR 1.2.0 against OBS on a computer with a graphics chip (the laptop's figures are from before 0.1.2), Intel graphics, NVIDIA as the recording card in this comparison, 60 frames per second for the other recorders, 4K, battery use, long
recordings of the competitors, and any recorder on macOS. On Linux there is only a check that recording keeps up:
see [PROGRESS](dev/PROGRESS.md).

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
[compression.md](dev/research/compression.md).
