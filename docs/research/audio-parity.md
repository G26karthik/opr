# Microphone noise suppression, echo reduction and platform parity (2026-12-23)

Read-only research on v1 (= b0f204c plus docs); nothing was built or measured. Code facts carry file references;
published facts carry sources; the rest is marked as a guess.

## Noise suppression
- Today: no microphone noise suppression, gain control or gate. The only audio processing is Windows Communications
  mode when echo reduction is on (platform/windows/audio.rs); what the driver adds there is outside OPR's control.
- Best candidate: RNNoise through the pure-Rust nnnoiseless crate (BSD-3-Clause; use default-features = false to avoid
  its command-line dependencies). RNNoise: 22 bands, an 85 kB model, about 10 ms look-ahead, aimed at less listener
  fatigue rather than intelligibility (https://jmvalin.ca/demo/rnnoise/). Third-party figures (unverified): about 28 us
  per 10 ms frame, about 20 ms total delay, intelligibility down with background speech. Binary growth: a guess of
  100-500 KB, mostly the FFT code.
- Alternatives: WebRTC's audio processing (C++ build with meson and ninja, also gives AEC/AGC); Windows Voice Capture
  DSP (verify its sample-rate limit); macOS voice processing (reported to duck other audio, bad for a recorder);
  PipeWire's echo-cancel module (the user's system must load it); high-pass filter (rumble and some hum only); noise
  gate (pumping); DeepFilterNet (too large for the download budget).
- Integration: mono 48 kHz, 480-sample frames, i16-range samples; downmix and duplicate for OPR's stereo microphone;
  subtract the algorithm delay from block timestamps; wrap the microphone input once for all platforms.
- First experiment (offline): speech from local Windows text-to-speech plus generated noise (white, pink, 50/60 Hz hum
  with harmonics, key clicks, babble, music) at 20/10/5/0 dB SNR, plus clean, quiet, two voices and speech over music;
  baselines unprocessed and high-pass; metrics after delay alignment: SI-SDR improvement, noise-only attenuation, speech
  level change, gain variation in noise; listen to the worst cases. Proposed bar: at 10 dB SNR, at least 10 dB less
  noise with clean speech nearly untouched. Synthetic voices can mislead a neural filter: confirm on real speech.

## Echo reduction
- Off by default (crates/app/src/settings.rs). On Windows it sets the Communications category without the raw flag and
  points the echo reference at the default output where the OS exposes it (Windows 11 22H2 or later); the reference does
  not follow a later output change; if opening fails OPR reopens without it, silently. It does not use OPR's own
  system-sound loopback. Linux and macOS ignore the setting. Echo removal has never been measured.
- Recommendation: keep it off by default until measured. Headsets have little echo; voice processing can thin a voice
  (guess); the effect varies by driver and OPR cannot show whether it applied; Windows lowers other sounds by 80 % by
  default during communication sessions (https://learn.microsoft.com/en-us/windows/win32/coreaudio/stream-attenuation),
  which, if OPR's capture triggers it, would make recorded system sound quieter (unconfirmed; test first).
- To decide: record with it off and on, separate tracks, on speakers, a wired headset and Bluetooth; measure echo
  attenuation on the microphone and level changes on the system track (needs the owner's devices).

## Parity (from code)
| Feature | Windows | macOS | Linux X11 | Linux Wayland |
|---|---|---|---|---|
| Screen, window, area | yes | same | same | system picker, no area |
| Floating camera bubble | yes | same | missing | missing |
| OPR's windows kept out of the video | yes | same | missing | missing |
| Echo reduction | yes | missing | missing | missing |
| Click zoom | GPU path only | missing | missing | missing |
| Pointer log | yes | same | same | no data |
| Instant replay | yes | same | same | missing |
| AV1 | opt-in | missing | missing | missing |
| Audio codec | AAC | AAC | Opus | Opus |
| Global shortcuts | 4 | same | same | opt-in, 3 |
| Single instance | yes | none | none | none |
| Pause after sleep | yes | likely missing | likely missing | likely missing |
| Save on system quit | windows close first | hook | no hook (recovery repairs) | same |

Fixed on v1 since (2026-12-23): sleep is measured with a clock that includes it on Linux (CLOCK_BOOTTIME) and macOS
(CLOCK_MONOTONIC_RAW), and a lock file keeps a second copy out on Linux and macOS (it says so on stderr only).

Top gaps by harm, as found: (1) sleep on macOS and Linux - Linux CLOCK_MONOTONIC excludes suspend and macOS
mach_absolute_time does not advance in sleep, so Timeline's clock-jump detection likely never fires and a recording
resumes after wake without a pause or warning (inferred; present since before 0.1.3); (2) on Linux OPR's own windows can
be recorded and Wayland has no shortcuts unless turned on; (3) Opus on Linux, which some upload sites do not list;
(4) no echo or noise processing on macOS and Linux; (5) Linux without a hardware encoder needs the OpenH264 download;
(6) no single instance on Linux and macOS; (7) zoom, bubble, replay and AV1.
