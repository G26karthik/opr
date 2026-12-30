# Frame rate, encoder and harness overhead

Engine-only synthetic, this laptop (Windows 11, Ryzen with AMD 780M, RTX 4060). Not the packaged app,
no real screen, camera or microphone. Written by `crates/bench/scripts/workload.py`; every column is in the CSV.
CPU excludes the threads that draw the screen and the camera (`cpu_total_percent` includes them); memory includes
their buffers. DXGI is this process's video memory allocation (local and shared), not the GPU's load.
source_fps: pictures painted per second; effective_fps: painted pictures found in the file per second.
lost_*: painted, not superseded within the output interval, and not in the file (pressure: the engine's dropped
counter rose then). dropped: the engine's own estimate from encode time. Unchanged pictures are not encoded.
Medians of 3 runs of 20 s. Motion scrolls at 60 paints/s for 15 s, then plays 30 paints/s.
'harness alone' draws, makes the camera pictures and reads the fake audio with no Recorder.
Build f9ca8c232c92d95961928c35c06a3f0b712debaf, binary 424ba1e2e900189c.

**The motion rows below are superseded** (both rates): their GDI source did not deliver 60 pictures a second, and
their lost counts at 30 fps predate a classifier fix. See docs/dev/research/frame-delivery.md.

| scene | requested_fps | side | encoder | output_size | quality | runs | source_fps | effective_fps | stream_frames | kbit_s | dropped | lost_pressure | lost_unexplained | missed_cadence | stale_repeats | judder | pts_err_median_ms | pts_err_p95_ms | cpu_percent_of_one_core | cpu_total_percent | private_median_mb | ws_median_mb | dxgi_peak_mb |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| code | 30 | harness alone | - | - | - | 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | 15.8 | 30.0 | 41.0 | 0.0 |
| code | 30 | hardware | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 3 | 13.23 | 13.0 | 507.0 | 276.0 | 0.0 | 0.0 | 3.0 | 0.0 | 0.0 | 70.0 | 34.5 | 52.0 | 13.7 | 30.9 | 126.0 | 139.0 | 276.0 |
| code | 30 | software | WGC, CPU, H264 Encoder MFT | 1920x1080 | Automatic | 3 | 13.27 | 13.15 | 507.0 | 465.0 | 0.0 | 0.0 | 3.0 | 0.0 | 0.0 | 53.0 | 36.3 | 55.7 | 54.9 | 71.8 | 191.0 | 166.0 | 0.0 |
| code | 60 | hardware | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 3 | 13.21 | 13.16 | 724.0 | 295.0 | 0.0 | 0.0 | 1.0 | 0.0 | 2.0 | 3.0 | 19.1 | 22.0 | 16.2 | 31.1 | 130.0 | 147.0 | 265.0 |
| code | 60 | software | WGC, CPU, H264 Encoder MFT | 1920x1080 | Automatic | 3 | 13.33 | 13.32 | 713.0 | 498.0 | 1.0 | 0.0 | 1.0 | 0.0 | 3.0 | 18.0 | 21.0 | 28.8 | 83.9 | 96.8 | 191.0 | 159.0 | 0.0 |
| motion | 30 | harness alone | - | - | - | 3 | - | - | - | - | - | - | - | - | - | - | - | - | - | 33.5 | 30.0 | 41.0 | 0.0 |
| motion | 30 | hardware | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 3 | 53.4 | 29.18 | 541.0 | 1124.0 | 0.0 | 0.0 | 83.0 | 354.0 | 0.0 | 13.0 | 32.7 | 44.6 | 14.5 | 50.9 | 125.0 | 141.0 | 276.0 |
| motion | 30 | software | WGC, CPU, H264 Encoder MFT | 1920x1080 | Automatic | 3 | 53.92 | 29.21 | 536.0 | 1694.0 | 0.0 | 0.0 | 119.0 | 319.0 | 2.0 | 9.0 | 41.8 | 53.4 | 107.8 | 143.5 | 192.0 | 175.0 | 0.0 |
| motion | 60 | hardware | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 3 | 53.67 | 50.2 | 1081.0 | 1972.0 | 0.0 | 0.0 | 61.0 | 0.0 | 39.0 | 57.0 | 21.6 | 30.5 | 18.9 | 54.0 | 134.0 | 146.0 | 295.0 |
| motion | 60 | software | WGC, CPU, H264 Encoder MFT | 1920x1080 | Automatic | 3 | 53.9 | 42.57 | 984.0 | 2090.0 | 13.0 | 5.0 | 198.0 | 0.0 | 110.0 | 173.0 | 33.2 | 41.2 | 164.5 | 201.9 | 192.0 | 175.0 | 0.0 |
