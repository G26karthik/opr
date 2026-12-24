# Microphone noise suppression (2026-12-24)

Decision: **not added.** RNNoise (nnnoiseless 0.5.2, default features off) did not clear the bar set beforehand, at
10 dB SNR: at least 10 dB less noise, clean speech nearly untouched (SI-SDR within 1 dB), pumping no worse than a
high-pass filter. Nothing in the application changed.

## Method
`crates/bench/denoise` (filter only) and `crates/bench/scripts/noise.py` (signals and metrics):

    cargo build --release --manifest-path crates/bench/denoise/Cargo.toml
    python crates/bench/scripts/noise.py <dir with v0..v3.wav> <path to the denoise binary>

Speech: Windows text-to-speech, 48 kHz mono, v0/v1 = David at rates -1/2, v2/v3 = Zira, six lecture sentences with
900 ms pauses, -23 dBFS. Noises are generated. Outputs are compared after removing the measured delay (480 samples,
10 ms). Noise-only stretches are at least 150 ms from speech. "Gain std": standard deviation of output/input level
over 100 ms noise-only windows. "Floor std": the same for the output level alone, ignoring changes under -70 dBFS.
"Dry" mixes that share of the (high-passed) input back to limit suppression.

**Synthetic voices can mislead a neural filter**, in either direction. There is one language and two voices, and
nobody listened to the results. None of this is evidence about a real voice in a real room.

## Results at 10 dB SNR
Noise attenuation (dB) / floor std (dB); high-pass is a second-order 80 Hz Butterworth.

| noise | unprocessed | high-pass | RNNoise | +15 % dry | +30 % dry |
|---|---|---|---|---|---|
| white | 0 / 0.1 | 0.0 / 0.1 | 13.3 / 10.4 | 11.2 / 4.1 | 8.4 / 2.4 |
| pink | 0 / 1.2 | 2.9 / 0.2 | 31.9 / 3.1 | 17.4 / 1.1 | 12.0 / 0.7 |
| 50 Hz hum | 0 / 0.1 | 4.0 / 0.1 | 19.6 / 8.5 | 14.0 / 2.5 | 9.5 / 1.3 |
| 60 Hz hum | 0 / 0.1 | 3.1 / 0.1 | 44.4 / 0.0 | 16.1 / 0.2 | 10.2 / 0.1 |
| fan | 0 / 0.5 | 0.9 / 0.4 | 40.5 / 0.3 | 16.3 / 0.5 | 10.5 / 0.5 |
| key clicks | 0 / 18.3 | 0.0 / 18.3 | 9.4 / 13.8 | 8.1 / 14.9 | 6.4 / 16.1 |
| babble | 0 / 2.3 | 1.0 / 2.2 | 3.8 / 3.5 | 3.4 / 3.0 | 3.0 / 2.6 |
| music | 0 / 1.6 | 0.1 / 1.6 | 5.7 / 12.6 | 5.1 / 6.3 | 4.3 / 4.1 |
| mean | 0 / 3.0 | 1.5 / 2.9 | 21.1 / 6.5 | 11.5 / 4.1 | 8.0 / 3.5 |

Mean gain std: high-pass 0.2, RNNoise 8.3, +15 % dry 2.7, +30 % dry 1.7.

## All SNRs, mean over noises and both voices
SI-SDR improvement / noise attenuation / speech level change, dB.

| SNR | high-pass | RNNoise | +15 % dry |
|---|---|---|---|
| 20 | -12.7 / 1.5 / -1.5 | -6.7 / 21.1 / -0.6 | -6.6 / 12.0 / -0.6 |
| 10 | -4.5 / 1.5 / -1.5 | 1.5 / 21.1 / -0.8 | 1.3 / 11.5 / -0.7 |
| 5 | -2.1 / 1.5 / -1.5 | 4.2 / 20.9 / -1.0 | 3.8 / 11.1 / -1.0 |
| 0 | -0.9 / 1.5 / -1.5 | 5.7 / 19.3 / -1.7 | 5.1 / 11.0 / -1.5 |

SI-SDR counts phase shifts as error, and both filters shift phase at low frequencies, which makes every processed
result look worse at high SNR.

## Clean speech
| input | SI-SDR against the original | against the original after RNNoise's own high-pass | level change |
|---|---|---|---|
| 4 voices | 11.1 (high-pass: 4.9) | 32.1 | -0.5 |
| quiet, -43 dBFS | 12.2 | 33.0 | -0.4 |
| quiet, -55 dBFS | 12.2 | 32.3 | -0.4 |
| two voices at once | 9.8 (high-pass: 4.5) | 23.1 | -0.8 |

Speech over music at 0 dB: SI-SDR from -2.5 to -0.7 dB, speech level -1.2 to -1.7 dB.

The network itself changes a single clean voice little. Most of the change against the original comes from the fixed
high-pass nnnoiseless applies first, which is not switchable.

## Against the bar
- Noise: the mean passes (21 dB); key clicks, babble and music are under 10 dB.
- Clean speech: not within 1 dB of untouched against the original (11.1 dB SI-SDR); it is after its own high-pass.
- Pumping: fails (floor std 6.5 against 2.9 dB, gain std 8.3 against 0.2). A 15 % dry mix narrows it to 4.1 dB and
  still fails; 30 % fails the noise criterion too.

## Cost
- Binary: the release `opr.exe` with the filter called grew from 8,042,496 to 9,138,176 bytes (+1.07 MB, +14 %),
  with nnnoiseless and its FFT crates at opt-level 3. b0f204c is 8,027,648 bytes, v0.1.3 10,967,040. Neither has noise
  suppression to compare with.
- CPU: per 10 ms frame p50 70-150 us, p99 230-460 us over several runs on a shared, busy desktop (about 1 % of one core).
- Delay: 10 ms, which would have to be subtracted from the block timestamps.
- Not measured: memory, lip sync and CPU in an application session (nothing was added).

## Next, if wanted
1. Record real speech with real fan, keyboard and room noise (the owner's microphone) and rerun; listen.
2. Smooth the suppression gain over time, or only lower the background during pauses with a slow release, and measure
   pumping again.
3. A plain optional high-pass removes only 1.5 dB of this noise set, so it is not worth a setting.
