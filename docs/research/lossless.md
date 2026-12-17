# Lossless recording: not offered

Question: can OPR offer a "Lossless" quality that every Windows, macOS or Linux backend can honour, detectable at run time, in a few lines?

Answer: no. "Maximum" is therefore a fixed low quantiser (16), not lossless, and the app never calls it lossless.

## What each encoder gives

| Backend | Lossless H.264 possible? | Why |
|---|---|---|
| Windows Media Foundation H.264 encoder (hardware and software) | Not with this API | The MFT takes NV12 (4:2:0) and exposes `CODECAPI_AVEncVideoEncodeQP` and `AVEncCommonQuality`. Nothing here selects the High 4:4:4 Predictive profile or the transform bypass at qp 0. The quality-scale fallback is flat below 16 (see `windows/video`). |
| macOS VideoToolbox | Not for H.264 | The quality key is a 0 to 1 scale with no lossless setting for H.264 (this was not tried on hardware). |
| Linux VA-API | Not found | Our setup uses the Constrained Baseline/Main/High profiles in 4:2:0; no 4:4:4 profile is requested. |
| Linux NVENC | Only with 4:4:4 | NVIDIA documents lossless as 4:4:4 (High 4:4:4 Predictive), which needs a different input format and a player that decodes it. Not detected or tried. |
| OpenH264 (software fallback) | No | It has no lossless mode. |

Also, 4:2:0 chroma subsampling already loses colour detail on sharp coloured text before the quantiser has any effect, so even qp 0 on these paths would not be a true copy of the screen.

## What would have to be true

A lossless option would need one of: a 4:4:4 capable encoder path with a profile check at run time (NVENC on Linux, or an x264-type library), plus a player test, because many players and browsers cannot play High 4:4:4 Predictive. That is more than a few lines on one backend, and it would still not be available on the others, so the option would appear on some computers only.

Not tried: lossless codecs other than H.264 (FFV1, HuffYUV) in MP4, and measuring file sizes. Next experiment if wanted: an NVENC 4:4:4 lossless probe in the Linux backend, behind a run-time check, with a playback test in VLC, mpv and a browser.
