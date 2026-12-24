# Frame-accurate trimming, a target file size, and the camera bubble on Linux

Research of 2026-12-23 (sources read on the web; nothing measured yet). Each section ends with the next experiment.

## Frame-accurate trimming

Today a cut starts at the first key frame at or after the chosen time (`mp4/trim.rs`). Key frames are forced after
10 s of encoded frames on Automatic (5 s High, 20 s Compact) or 30 s of wall time, and unchanged frames are skipped,
so on a still screen the start can move by up to 30 s, not only a few seconds.

How others do it: LosslessCut's "smart cut" re-encodes from the cut to the next key frame and copies the rest
(src/renderer/src/smartcut.ts in mifi/lossless-cut; still marked experimental, issue 126). The smartcut project does
the same and gives the re-encoded head its own SPS id to avoid a clash (skeskinen/smartcut, video_cutter.py).

H.264 constraints: the copied tail must start at an IDR (check the NAL type, not only `stss`); same size, chroma
format and bit depth; no B-frames (trim.rs already refuses `ctts`); two adjacent IDRs need different
`idr_pic_id`. The main risk is the parameter sets: `avc1` keeps one SPS/PPS in `avcC`, and both streams will use
id 0. If a new encoder session on the same machine gives byte-identical SPS/PPS, the head can simply be joined;
otherwise fall back to today's cut (and say so), or write a second sample description (valid ISO BMFF, player support
unknown).

Privacy holds: the head is newly encoded from decoded pictures at and after the cut, so nothing before it is in the
file.

Decoders without new dependencies: Media Foundation's H.264 decoder on Windows (to level 5.1; above that, fall back),
VideoToolbox on macOS. Linux has none in OPR today (OpenH264's decoder is documented for Constrained Baseline only).
AV1: keep the key-frame cut.

**Next experiment:** encode two separate short streams per hardware encoder (AMD, NVIDIA, later Intel and Apple) with
the offline harness and compare their SPS/PPS bytes. Only if they match is the simple join worth building.

**Result (2026-12-23, offline harness, 640x360 at 30, Automatic, two sessions with different content):** AMD 780M H.264
gives byte-identical SPS and PPS in both sessions (`6764041e...03c8`, `68ee3c80`). NVIDIA could not be measured: its
encoder did not open (another process was probably using the GPU). Next: NVIDIA, then build the head re-encode for
Windows behind the existing Cut, falling back to today's cut when the parameter sets differ.

## A file under N MB

While recording the length is unknown, so no size can be promised; the live size can be shown. After recording:
HandBrake advises against size targets and uses two passes for average bitrate; ffmpeg4discord retries hardware
encodes until the result fits. A sane design: if the file fits, stop; offer a trim first if that would fit; copy the
audio; video budget about 0.97 x limit minus audio and index; re-encode at constant QP starting from
qp_old + 6 log2(size / budget) (the scheduler's own rule that 6 steps halve the rate), at most 3 tries, then a lower
resolution or rate; keep a result only if it really fits; never overwrite the original; refuse with the smallest
readable size when even 720p near QP 40 does not fit. The thresholds are guesses until calibrated on text-heavy clips.

**Next experiment:** the same decode path as smart cut is needed first; build that, then calibrate QP against size on
the benchmark scenes.

## The camera bubble on Linux

X11: a managed window with `_NET_WM_STATE_ABOVE` (EWMH) can float; winit's `set_window_level(AlwaysOnTop)` sets it.
X11 capture cannot exclude a window, so the bubble would be recorded too: the composited camera has to cover it
exactly, or compositing must be off. wlroots, KDE and COSMIC support wlr-layer-shell; GNOME's Mutter does not, and an
app cannot pin itself there (Firefox opens the window menu so the user can choose "Always on Top", bug 1536747).
Kooha has no webcam overlay (issue 393); GPU Screen Recorder composites the camera at a position given on the
command line.

**Next experiment:** on X11, float the bubble with `set_window_level` and check that the composited camera covers the
captured bubble with no visible edge (needs an X11 desktop with a window manager; Xvfb alone has none). On GNOME
Wayland, keep the composited camera and let the user move it from OPR's own window during the recording.

## zune-jpeg 0.5.15 -> 0.5.17 (dependabot PR #5), 2026-12-23

zune-jpeg decodes MJPEG webcam pictures on Linux; on every platform it is also linked through Slint's `image` and
`resvg` (one copy, `cargo tree -d` shows no duplicate). Measured in WSL (Ubuntu, x86_64) with a harness that decodes
to BGRA as linux/camera.rs does, 20 decodes of each valid picture and 3,000 mutants each (truncation, 1-8 bit flips,
64 zeroed bytes), catching panics. Pictures: two webcam-like MJPEG frames made with ffmpeg (`-c:v mjpeg -huffman 0`,
1280x720 4:2:2 and 640x480 4:2:0) from Windows' own wallpapers, and one 826 KB photograph.

| | 0.5.15 | 0.5.17 |
|---|---|---|
| 720p frame decode | 4.92 ms | 2.52 ms |
| 480p frame decode | 1.60 ms | 0.79 ms |
| Frame without Huffman tables (DHT) and without an AVI1 marker | fails: "No DC table for component Y" | decodes with the standard tables |
| Panics in 9,000 mutants | 0 | 0 |
| Linux x86_64 release `opr` | 13,652,328 B (xz -9e 4,149,248) | 14,031,720 B (xz -9e 4,274,552) |

Many UVC webcams send MJPEG frames without DHT; 0.5.15 only fills in the standard tables when the AVI1 marker is
present, so such a camera would show nothing on Linux. Taken for 0.1.4: +379 KB uncompressed, +125 KB compressed, for a
webcam class that works and half the decode time.
