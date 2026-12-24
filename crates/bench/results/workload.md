# Presenter workload

Engine-only synthetic, this laptop (Windows 11, Ryzen with AMD 780M, RTX 4060). Not the packaged app,
no real screen, camera or microphone. Written by `crates/bench/scripts/workload.py`; every column is in the CSV.
CPU excludes the threads that draw the screen and the camera (`cpu_total_percent` includes them); memory includes
their buffers. DXGI is this process's video memory allocation (local and shared), not the GPU's load.
source_fps: pictures painted per second; effective_fps: painted pictures found in the file per second.
lost_*: painted, not superseded within the output interval, and not in the file (pressure: the engine's dropped
counter rose then). dropped: the engine's own estimate from encode time. Unchanged pictures are not encoded.

Rows of build 28ec0589f were recorded at 60 fps (requested), before the frame columns existed. 28ec058 was a
temporary worktree commit; its presenter.rs and workload.py are those of dev 217d67f. Their CPU figure did
not exclude the thread that draws the screen, only the camera's.

| scenario | requested_fps | encoder | output_size | quality | duration_s | source_fps | effective_fps | stream_frames | kbit_s | dropped | lost_pressure | lost_unexplained | stale_repeats | judder | pts_err_median_ms | max_pts_gap_ms | cpu_percent_of_one_core | private_median_mb | private_peak_mb | ws_peak_mb | dxgi_peak_mb | first_frame_ms | stop_ms | av_start_ms | av_end_ms | playback | build |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| code | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 28.0128 | - | - | 1118 | 239 | 0 | - | - | - | - | - | 216 | 23.3 | 130 | 144 | 158 | 265 | 435 | 19 | 39 | 40 | ok | 28ec0589f 2901439d |
| slides | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 32.004521 | - | - | 882 | 160 | 1 | - | - | - | - | - | 1002 | 18.1 | 130 | 144 | 158 | 235 | 409 | 154 | 39 | 24 | ok | 28ec0589f 2901439d |
| compile-switch | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 27.999822 | - | - | 822 | 587 | 0 | - | - | - | - | - | 257 | 23.7 | 130 | 130 | 149 | 235 | 403 | 13 | 29 | 25 | ok | 28ec0589f 2901439d |
| scroll-video | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 28.017917 | - | - | 1581 | 2158 | 0 | - | - | - | - | - | 66 | 55.4 | 131 | 131 | 150 | 295 | 410 | 10 | 40 | 44 | ok | 28ec0589f 2901439d |
| lowlight | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 27.999125 | - | - | 1113 | 220 | 0 | - | - | - | - | - | 202 | 22.6 | 131 | 131 | 149 | 265 | 471 | 13 | 39 | 43 | ok | 28ec0589f 2901439d |
| screen-only | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 27.992089 | - | - | 370 | 47 | 0 | - | - | - | - | - | 287 | 8.6 | 101 | 106 | 119 | 253 | 374 | 4 | - | - | ok | 28ec0589f 2901439d |
| mic+system | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 28.012422 | - | - | 1117 | 290 | 0 | - | - | - | - | - | 221 | 20.3 | 132 | 144 | 156 | 265 | 425 | 6 | 33 | 40 | ok | 28ec0589f 2901439d |
| software | 60 | WGC, CPU, H264 Encoder MFT | 1920x1080 | Automatic | 28.01175 | - | - | 1111 | 455 | 21 | - | - | - | - | - | 214 | 90.9 | 191 | 194 | 170 | 0 | 200 | 8 | 40 | 38 | ok | 28ec0589f 2901439d |
| 4k | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 3840x2160 | Automatic | 28.025625 | - | - | 1104 | 395 | 3 | - | - | - | - | - | 217 | 45.2 | 348 | 356 | 373 | 901 | 649 | 13 | 53 | 50 | ok | 28ec0589f 2901439d |
| long | 60 | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | Automatic | 598.009979 | - | - | 23656 | 819 | 0 | - | - | - | - | - | 1002 | 20.9 | 132 | 144 | 156 | 265 | 331 | 7 | 37 | 34 | ok | 28ec0589f 2901439d |
| crash | 60 | - | 1920x1080 | - | 9.910244 | - | - | - | 256 | - | - | - | - | - | - | 38 | - | - | - | - | - | - | - | 31 | 31 | ok | 28ec0589f 2901439d |
