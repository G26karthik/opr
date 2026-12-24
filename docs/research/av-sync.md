# Camera capture times and audio-video sync

2026-12-23/24. Windows 11 laptop, synthetic camera and microphone (feature `test-devices`). No real webcam was used.

## Clocks

Everything is on `platform::now()`, in nanoseconds: QueryPerformanceCounter (Windows), CLOCK_MONOTONIC (Linux), the Core
Media host clock (macOS). `timeline.rs` turns it into media time and leaves pauses out.

| Stream | Windows | Linux | macOS |
|---|---|---|---|
| Screen | the video loop's clock at the tick; WGC's `SystemRelativeTime` is not read | the tick | the tick |
| Microphone, system sound | WASAPI QPC position, smoothed (`block_start`) | arrival minus the block length, smoothed | the sample's presentation time |
| Camera, before | none: the newest picture at the tick | none | none |
| Camera, now | `MFSampleExtension_DeviceTimestamp` (documented as QPC, 100 ns), else the sample time | V4L2 buffer time, only if flagged monotonic | the sample's presentation time on the host clock |

A camera stamp is used only if it is not after the arrival, at most 1 s before it, and after the last stamp used;
otherwise the arrival time stands in (`video::capture_time`). The Media Foundation sample time usually counts from the
start of streaming, which these rules reject.

## What uses the capture time

- **Separate camera file:** frames are written at their capture time, plus the sound's delay (below). A picture
  taken before the recording's clock began is written at 0.
- **Bubble in the recording:** unchanged. A frame composed at time T can only hold pictures taken before T, so "the
  buffered picture captured closest to T" is always the newest one. Buffering camera pictures changes nothing.

## Lip sync

`app_presenter.py`: beep in the microphone track minus flash in the picture, ms. Negative: the picture is late.
L is the simulated camera latency (`OPR_TEST_CAMERA_LATENCY_MS`). Baseline is b0f204c plus docs, built here; its test
camera cannot simulate latency, so it appears at L = 0 only. v0.1.3 has no test devices and cannot run this.

Bubble (14 flashes per run):

| L | build or rule | start | end | median |
|---|---|---|---|---|
| 0 | baseline, run 1 / 2 | -27.1 / -34.4 | -27.5 / -35.5 | -26.8 / -34.4 |
| 0 | new, run 1 / 2 | -23.4 / -17.6 | -27.3 / -18.8 | -25.6 / -18.8 |
| 50 | new | -72.4 | -68.5 | -68.5 |
| 150 | new | -187.1 | -187.7 | -187.7 |
| 150 | candidate: microphone stamped 150 ms later (not adopted) | -19.0 | -20.3 | -19.3 |

The bubble code is the same in baseline and new; the spread at L = 0 is the phase between camera and video frames.
The bubble lags by L plus 17 to 38 ms.

Camera file (flash in `.camera.mp4` against the beep in the recording, 13 to 15 flashes):

| L | build or rule | start | end | median |
|---|---|---|---|---|
| 0 | baseline | -17.2 | -7.1 | -16.1 (range -30 to -4) |
| 0 | new | 0.0 | 0.0 | 0.0 |
| 150 | new code with arrival stamps (the old rule) | -159.6 | -162.5 | -160.1 |
| 150 | new | 0.0 | 0.0 | 0.0 (worst 2.4) |

The synthetic camera stamps exactly. A real camera's error is whatever its driver's stamp is off by.

## One delay for all sound (adopted 2026-12-24)

The bubble cannot be moved earlier (above), so all sound is written `s` later, one value for the whole recording
(`sound_delay` in `session.rs`). Nothing is queued but the sound itself, a few kilobytes, and nothing jumps.

- A face in the bubble lags its sound by `face` = camera delay + about 17 ms (half a 30 per second frame). The
  screen's lateness does not add to it: the camera picture is not captured with the screen.
- The screen lags by `d`, taken as 20 ms on Windows and 0 where it was never measured.
- ITU-R BT.1359: sound ahead of the picture is noticed from 45 ms, behind it from 125 ms. So
  `s = (125 * face + 45 * d) / 170`, at most `d + 100` ms.
- Without a camera in the picture, `s = d`.

| case | decision |
|---|---|
| camera delay | median of (arrival - capture time) over its last 31 pictures (`Camera::delay`), read once at the start; the preview has run the camera by then |
| no usable capture time (delay under 5 ms), delay over 500 ms, or fewer than 5 pictures | `s = d` |
| camera hidden at the start, or in a file of its own | `s = d`; the camera file is written `s` later too, so it still lines up with the sound |
| camera hidden or shown during the recording | `s` stays: no jump. The camera can not be added during a recording |
| pause, resume, restarted video | sound is shifted on the media timeline, so nothing is cut or doubled |
| end | the sound captured up to the stop is written, and the last picture is held `s` longer |
| start | the first `s` of the file have no sound; nothing said after the start is lost |
| cuts, instant replay | work on the written file, so the delay comes with them. A replay's last quarter second has no sound, as before |
| the sound's own latency | not measured or corrected. Windows stamps are capture times; Linux stamps are arrival based and may already be late, which would add to `s` |

The screen's capture time (WGC `SystemRelativeTime`, ScreenCaptureKit's display time, the PipeWire header's
presentation time; X11 has none) is not used to estimate `d`: with a camera, `d` enters `s` at 45/170, so 20 ms of
error move it 5 ms, and a measured value would miss the time from painting to composition anyway.

### Measured

`app_presenter.py`'s session, 34 s with moving, resizing, pause and hiding the camera, software-made camera delay
L (`OPR_TEST_CAMERA_LATENCY_MS`). ms, negative: the picture is late. Median of 3 runs for the whole recording, and in
brackets for its first and last 6 s. "Screen" is read from a clock the recorded window paints into each picture.
Before: `9b52056`. Runs interleaved.

| L | face before | face after | screen before | screen after |
|---|---|---|---|---|
| 0 | -25 (-16, -27) | -7 (-6, -8) | -30 (-29, -34) | -9 (-9, -10) |
| 50 | -72 (-69, -73) | -20 (-19, -13) | -29 (-29, -31) | +23 (+24, +22) |
| 100 | -122 (-122, -120) | -23 (-22, -23) | -29 (-29, -31) | +59 (+60, +58) |
| 150 | -162 (-160, -165) | -63 (-61, -63) | -32 (-29, -39) | +91 (+90, +89) |
| 250 | -268 (-273, -267) | -143 (-157, -142) | -31 (-32, -31) | +88 (+91, +88) |

- `b0f204c` (`opr-test-devices.exe`, L = 0 only; it can not simulate delay): face -13 (-10, -13). Its synthetic
  clock is not aligned with the window's, so its screen can not be read; its sound code is `9b52056`'s. `v0.1.3`
  has no test devices.
- Camera file against the sound, L = 0 and 150: 0 ms before and after. Screen against the sound in those runs: -23
  before, -3 after.
- Sound tracks of the mix and the microphone agree within 2 ms; video and sound have the same length.
- The face improves at every delay; the screen's sound stays under 125 ms.
- What is worse: with a delayed camera in the picture, screen sounds (clicks, a video's sound, keys heard by the
  microphone) now come after the screen, up to about 90 ms where they came 30 ms early. BT.1359 was measured with
  television pictures; sharp clicks may be noticed sooner. That was not tested.
- At L = 150 and 250 the face is still noticeably late: `s` stops at 120 ms. Single runs at one L differ by up to
  25 ms with the phase between camera and video frames.
- The screen was measured about 30 ms late, not the 20 assumed. With a camera, 10 ms more would move `s` by 3 ms
  (by 10 ms at the bound).

## Memory and CPU

Peak private memory while recording, medians per L: 136.6 to 138.1 MB before, 136.1 to 137.4 MB after. CPU (percent of
one core): 51 to 55 before, 54 to 56 after in the runs of the table; six further pairs in alternating order gave
after minus before from -6.7 to +5.1 (mean +0.7), with the sound thread at 3.1 to 4.4 % both ways. No difference was
measured beyond the machine's scatter.

## What a real webcam must show

1. `cargo test --release -p opr-engine --lib -- --ignored a_real_camera --nocapture` prints each picture's age on
   arrival. Expected: a steady plausible latency (tens of ms or more). Ages of 0 to 2 ms mean the stamp was unusable
   and arrival times are in use.
2. Clap in front of the camera while recording with the separate camera file on. In that file the hands should meet
   within about a frame of the sound in the recording.
3. Clap again with the bubble, the camera shown from the start. The hands should meet close to the sound: with a
   camera delay up to about 100 ms within about 40 ms, hands first or sound first. Note the camera delay step 1 shows.
   If the sound is clearly first, the delay is over about 140 ms or was not used.
4. In the same recording, click a window's button: the click should not be noticeably after the screen reacts.
   With no camera, or with the camera file, screen and sound should meet.
5. A webcam whose driver gives no capture time (step 1 shows 0 to 2 ms) gets no camera correction: its bubble is as
   late as before, and its camera file too.

Unverified: how real Windows drivers fill the device time and whether it survives the MJPEG decoder; which real Linux
drivers flag monotonic stamps; whether a driver stamps at exposure or on completion; macOS and Linux with a camera.
