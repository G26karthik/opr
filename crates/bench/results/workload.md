# Presenter workload

Engine-only synthetic, this laptop (Windows 11, Ryzen with AMD 780M, RTX 4060). Not the packaged app,
no real screen, camera or microphone. Written by `crates/bench/scripts/workload.py`; all columns are in `workload.csv`.
CPU excludes the threads that draw the screen and the camera; memory includes their buffers. Unchanged
pictures are not encoded, so frame counts and pts gaps follow the content. A/V: picture minus sound.

| scenario | encoder | output_size | duration_s | kbit_s | frames | dropped | max_pts_gap_ms | cpu_percent_of_one_core | private_median_mb | private_peak_mb | ws_peak_mb | gpu_peak_mb | first_frame_ms | stop_ms | av_start_ms | av_end_ms | playback | build |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| code | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 28.0128 | 239 | 1118 | 0 | 216 | 23.3 | 130 | 144 | 158 | 265 | 435 | 19 | 39 | 40 | ok | 28ec0589f 2901439d |
| slides | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 32.004521 | 160 | 882 | 1 | 1002 | 18.1 | 130 | 144 | 158 | 235 | 409 | 154 | 39 | 24 | ok | 28ec0589f 2901439d |
| compile-switch | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 27.999822 | 587 | 822 | 0 | 257 | 23.7 | 130 | 130 | 149 | 235 | 403 | 13 | 29 | 25 | ok | 28ec0589f 2901439d |
| scroll-video | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 28.017917 | 2158 | 1581 | 0 | 66 | 55.4 | 131 | 131 | 150 | 295 | 410 | 10 | 40 | 44 | ok | 28ec0589f 2901439d |
| lowlight | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 27.999125 | 220 | 1113 | 0 | 202 | 22.6 | 131 | 131 | 149 | 265 | 471 | 13 | 39 | 43 | ok | 28ec0589f 2901439d |
| screen-only | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 27.992089 | 47 | 370 | 0 | 287 | 8.6 | 101 | 106 | 119 | 253 | 374 | 4 | - | - | ok | 28ec0589f 2901439d |
| mic+system | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 28.012422 | 290 | 1117 | 0 | 221 | 20.3 | 132 | 144 | 156 | 265 | 425 | 6 | 33 | 40 | ok | 28ec0589f 2901439d |
| software | WGC, CPU, H264 Encoder MFT | 1920x1080 | 28.01175 | 455 | 1111 | 21 | 214 | 90.9 | 191 | 194 | 170 | 0 | 200 | 8 | 40 | 38 | ok | 28ec0589f 2901439d |
| 4k | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 3840x2160 | 28.025625 | 395 | 1104 | 3 | 217 | 45.2 | 348 | 356 | 373 | 901 | 649 | 13 | 53 | 50 | ok | 28ec0589f 2901439d |
| long | WGC, AMD Radeon(TM) Graphics, AMDh264Encoder | 1920x1080 | 598.009979 | 819 | 23656 | 0 | 1002 | 20.9 | 132 | 144 | 156 | 265 | 331 | 7 | 37 | 34 | ok | 28ec0589f 2901439d |
| crash | - | 1920x1080 | 9.910244 | 256 | - | - | 38 | - | - | - | - | - | - | - | 31 | 31 | ok | 28ec0589f 2901439d |
