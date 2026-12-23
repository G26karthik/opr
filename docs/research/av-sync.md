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

- **Separate camera file:** frames are written at their capture time. A picture taken before the recording's clock
  began is written at 0.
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

## Why the bubble is not compensated

| Candidate | Effect |
|---|---|
| Nearest buffered picture | none (above) |
| Delay the camera | makes it later |
| Delay the microphone by the measured latency | fixes the voice (table), but everything the microphone hears, such as key and mouse clicks, then lands L after the screen |
| Shift all sound | as above, and system sound no longer matches the screen |
| Delay the screen picture (and system sound stays) | would fix both; needs a queue of screen pictures: at L = 150 about 5 pictures of 3.1 MB at 1080p30, 9 of 5.5 MB at 1440p60, on each capture path |

None was adopted: the cheap one that helps lips moves microphone-heard clicks off the screen. The last row is the
next thing to try if a real webcam's latency proves large; it was not built or measured. For scale, ITU-R BT.1359
puts detectability at sound 45 ms early or 125 ms late. A late bubble is "sound early", the sensitive direction.

## Memory and CPU

Peak private memory and CPU (percent of one core) while recording, same runs. Other jobs were loading the machine, so
differences of this size are noise.

| Run pair | baseline | new |
|---|---|---|
| 1 | 155.3 MB, 51.6 % | 155.5 MB, 48.1 % |
| 2 | 137.0 MB, 42.5 % | 136.9 MB, 43.3 % |

## What a real webcam must show

1. `cargo test --release -p opr-engine --lib -- --ignored a_real_camera --nocapture` prints each picture's age on
   arrival. Expected: a steady plausible latency (tens of ms or more). Ages of 0 to 2 ms mean the stamp was unusable
   and arrival times are in use.
2. Clap in front of the camera while recording with the separate camera file on. In that file the hands should meet
   within about a frame of the sound in the recording.
3. Clap again with the bubble. The offset there is the camera's latency plus up to 40 ms; if it is over about 90 ms,
   the screen-delay option above is worth building.

Unverified: how real Windows drivers fill the device time and whether it survives the MJPEG decoder; which real Linux
drivers flag monotonic stamps; whether a driver stamps at exposure or on completion; macOS and Linux with a camera.
