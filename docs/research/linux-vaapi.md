# Linux hardware H.264: VA-API first, NVENC second, OpenH264 last

Status: VA-API backend implemented 2026-12-15 in `crates/engine/src/platform/linux/vaapi.rs`,
following the design below except that no packed headers are written — the driver generates
SPS/PPS/slice headers from the parameter buffers, and `VaApi::new` encodes one blank frame and
refuses (falling back to OpenH264) unless the output is SPS+PPS+IDR. NVENC is the second backend.
Owner priority: this before the public beta's
Linux downloads (docs/PUBLISHING.md section 4). Target trait already exists:
`Nv12Encoder` in `crates/engine/src/video.rs` — `encode(&Nv12, pts, FrameHint{key, qp})`,
`finish`, `name`. The scheduler sets QP per frame and expects no B-frames, Annex B packets, SPS/PPS
in band on key frames (docs/ARCHITECTURE.md). Any backend that cannot do per-frame QP in CQP mode
does not fit; that rules out shelling out to ffmpeg.

## Order in `platform/linux/mod.rs::open_video`

Try VA-API, then NVENC, then OpenH264. A failed probe must cost milliseconds and no dialog:
attempt each only when its runtime library and device are present. `SoftwarePath::name` already
surfaces the encoder name for diagnostics, so no new plumbing.

## VA-API backend (`platform/linux/vaapi.rs`, new)

Load at run time; add no linked dependency. `libloading` 0.8.9 is already in Cargo.lock
(transitively), so adding it as a direct Linux dependency changes no resolved versions.

1. Open the DRM render node: first of `/dev/dri/renderD128`…`renderD135` that opens read-write.
   `vaGetDisplayDRM(fd)` from `libva-drm.so.2`, then `vaInitialize`. This is display-server
   neutral, so the same backend serves X11 and Wayland/portal capture.
2. Probe: `vaQueryConfigProfiles` must list `VAProfileH264High` (accept `ConstrainedBaseline`/
   `Baseline` only if High is absent — note it in `name()`), with `VAEntrypointEncSlice`, and
   `vaQueryConfigAttributes` must offer `VA_RT_FORMAT_YUV420` and rate control `VA_RC_CQP`.
   Anything else: drop the display and fall through.
3. Configure CQP: `vaCreateConfig` with `VAEncMiscParameterTypeRateControl` = `VA_RC_CQP`.
   Create NV12 surfaces (`VASurfaceAttrib` pixel format `VA_FOURCC_NV12`) at the output size,
   a context, and a coded buffer sized `w*h` (screen content at QP 16 can exceed smaller
   guesses; grow-and-retry on `VA_STATUS_ERROR_BUFFER_TOO_SMALL`-equivalents is not offered by
   VA, so start generous: max(4 MiB, w*h*2)).
4. Per frame: upload the `Nv12` picture with `vaDeriveImage`/`vaMapBuffer` when the surface is
   mappable, else `vaPutImage`-equivalent writes — measure on the test machine; map-and-copy
   rows (stride may exceed width). Build buffers fresh each frame:
   - `VAEncSequenceParameterBufferH264` (level, intra period = fps × GOP seconds matching the
     scheduler's key cadence; keys are also forced by hint),
   - `VAEncPictureParameterBufferH264` with `initial_qp = hint.qp`, frame number and
     picture-order counts in encode order (pts here is media time, not a counter),
   - `VAEncSliceParameterBufferH264` with `slice_qp_delta = 0`,
   - packed headers (`VAEncPackedHeaderSequence`/`Picture`/`Slice`) carrying SPS, PPS and the
     slice header. Write these with a small bit writer; reuse the field values OpenH264 emits
     (profile High, level from size/fps) so the MP4 writer and ffmpeg see the same shape stream.
     Drivers differ in whether they generate SPS/PPS themselves — packed headers are the
     portable path, and the existing OpenH264 test
     (`keys_carry_parameter_sets_and_every_frame_gets_its_quantiser`) is the model for proving it.
   - `vaBeginPicture` → `vaRenderPicture` → `vaEndPicture` → `vaSyncSurface` →
     `vaMapBuffer(coded)` → emit segments as one Annex B packet, key flag from the coded
     buffer's segment info / requested IDR. Force an IDR for `hint.key` through the picture
     parameter's picture-type/IDR fields for that frame.
5. `finish`: nothing is queued (one frame in flight), so it only destroys surfaces, context,
   config, display and closes the fd — in that order.

Constants and struct layouts must come from the system `va/va.h` and `va/va_enc_h264.h` at
coding time, not from memory: translate them mechanically and add a unit test that asserts
`size_of` of each buffer struct against the C header values on the build machine. The FFI surface
is the risk in this backend; the test is not optional.

## NVENC backend (second, only if VA-API leaves real machines out)

WSL exposes `libnvidia-encode`, so a probe may succeed there before any real NVIDIA Linux machine
is available. Same run-time loading pattern (`libnvidia-encode.so.1`, `NvEncodeAPICreateInstance`),
with the CUDA driver API (`libcuda.so.1`, also run-time loaded) for the device. Input: host-memory
buffers (`NvEncCreateInputBuffer` + lock + CPU copy of the NV12 picture). Required mode:
`NV_ENC_PARAMS_RC_CONSTQP`, with force-IDR plus SPS/PPS output on key hints
(`NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS`). Translate every struct and constant
from the SDK header at coding time and assert sizes in a unit test, as for VA-API.
Status: written (`nvenc.rs`), header pinned to nv-codec-headers n11.1.5.3. The struct sizes in its
test come from `sizeof` of a C program compiled against that header (print every struct with
`gcc -I<headers> sizes.c` and compare). Verified on WSL with an RTX 4060: 30 frames at 640x360
decode in ffmpeg (PSNR 38 to 50 dB against the input), SPS+PPS+IDR on keys, slice QPs follow the hints.

## Tests

- Unit: SPS/PPS bit-writer output decoded by ffmpeg's `trace_headers`, mirroring the OpenH264 QP
  test: hints at QP 26/40/16 and a forced key, assert packet count, key flags, SPS/PPS on keys,
  and slice QPs. Guarded by "VA device present", like other hardware tests are guarded by tools.
- Live: extend the existing Linux recording test pattern (window changing at known ticks) to run
  through VA-API when present and assert decoded colours and packet times.
- WSL first (Mesa d3d12 VA driver is present; encoding untested), then the Ubuntu 24.04 VM, then
  any real machine. Record the encoder `name()` string in test output so CI logs show which
  backend ran.

## Fallback contract

Any error during probe → next backend, silently (this is normal on VMs without a GPU). Any error
mid-recording → propagate like OpenH264 errors do today; do not switch encoders mid-file.
