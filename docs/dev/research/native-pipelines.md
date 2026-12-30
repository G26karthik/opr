# Native zero-copy pipelines, per platform

Research note, 2026-12-18, branch next-engine. No code was changed and nothing was built or run for this note.
Read the code, then the reference projects named below. "Unverified" means I did not see the header, page or
measurement; check it before coding. Measured numbers are quoted from the linked notes, not repeated here:

- [windows.md](windows.md): WGC, D3D11 conversion, MFT numbers (sections B to D).
- [macos-linux.md](macos-linux.md): macOS open questions (section 5), Linux CPU numbers.
- [linux-vaapi.md](linux-vaapi.md): the VA-API and NVENC backends and their tests.

Limits that frame every step (from [DESIGN.md](../DESIGN.md) and [ARCHITECTURE.md](../../ARCHITECTURE.md)): no bundled
multimedia framework (no FFmpeg, GStreamer or libobs), small download, cheap PCs, no paid licence, the hardware
encoder is picked automatically and the software fallback is never a failure. So the reference projects below are
read for the technique, not used as dependencies. Every step keeps the CPU path it replaces as the fallback.

## 1. Summary and ranking

Ranked by expected saving per unit of work. Savings are expectations, not measurements, unless a number is quoted.

| # | Step | Platform | Expected saving | Effort | Needs hardware |
|---|------|----------|-----------------|--------|----------------|
| 1 | Wake the video thread from the capture callback; event wait in the Windows encoder | all | up to one poll (step/8: 4.2 ms at 30 fps, 2.1 ms at 60) of latency; fewer idle wakeups. Measured 2026-12-18: POLLS=1 against 8 at 60 fps, no CPU gain beyond run-to-run noise (PROGRESS.md) | small | no for the wake; yes to measure |
| 2 | Compose from the WGC pool surface, drop the per-frame copy | Windows | the copy measured at 1.6 to 3.3% of a core ([windows.md](windows.md) B) | medium | yes (Windows GPU) |
| 3 | Ask PipeWire for damage, convert and copy only changed rows | Linux Wayland | skips most of the BGRA copy and conversion on mostly static desktops | small to medium | partly |
| 4 | Ask ScreenCaptureKit for NV12, skip the CPU conversion | macOS | removes one full-frame conversion, halves the copied bytes (3.1 MB against 8.3 MB at 1080p) | medium | yes (Mac) |
| 5 | Hand the IOSurface-backed buffer to VideoToolbox when there are no layers | macOS | removes all three CPU passes in the common case | medium to large | yes (Mac) |
| 6 | DMA-BUF from PipeWire into VA-API, convert on the GPU | Linux Wayland | removes the copy, the conversion and the upload: the biggest Linux CPU saving | large | yes (GPU, compositor) |
| 7 | Same into NVENC through CUDA | Linux NVIDIA | as 6, for NVIDIA | large | yes |

Not worth it now: D3D12 video encode, Vulkan Video, kmsgrab, DXGI Desktop Duplication in the main path (section 8).

## 2. Windows

### 2.1 Today (code)

| Stage | What happens | Thread |
|-------|--------------|--------|
| Capture | WGC \`Direct3D11CaptureFramePool::CreateFreeThreaded\`, 4 buffers (one is held), BGRA, \`SetMinUpdateInterval\` = frame/10, cursor on, border off ([capture.rs](../../../crates/engine/src/platform/windows/video/capture.rs)). \`FrameArrived\` is **not** used: \`Capture::update\` calls \`TryGetNextFrame\`, drains to the newest frame | video |
| Copy 1 (GPU) | none when the pool surface can be sampled (BGRA, SHADER_RESOURCE): the newest frame is held open and the shaders read it at the crop offset. Otherwise \`CopySubresourceRegion\` of the crop box into the recorder's own \`Screen.tex\` | video |
| Convert | HLSL, two passes (luma, chroma) into an NV12 texture with one render target per plane. Unscaled and no layers: straight from \`Screen.tex\`; otherwise \`CopyResource\` into a scene texture first (copy 2, GPU), layers blended premultiplied ([compose.rs](../../../crates/engine/src/platform/windows/video/compose.rs), shaders.hlsl) | video |
| Encode | MFT picked by \`MFTEnum2\` with the adapter LUID; NV12 texture goes in through \`MFCreateDXGISurfaceBuffer\` and \`MFT_MESSAGE_SET_D3D_MANAGER\`; 4 NV12 slots; per-frame QP by \`CODECAPI_AVEncVideoEncodeQP\`, else \`CODECAPI_AVEncCommonQuality\`; async events drained with \`MF_EVENT_FLAG_NO_WAIT\` ([encode.rs](../../../crates/engine/src/platform/windows/video/encode.rs)) | video; the encoder's own threads |
| Wait | \`wait_until\` sleeps \`POLL\` = 300 us in a loop (encode.rs line 43 and 377), stall limit 10 s | video |
| Output | Annex B packets over a bounded channel to the file writer | \`opr-writer\` |

Pixels never visit the CPU on the GPU path. Fallback when the GPU path fails to open or fails its test encode
(QP 16 and QP 40 must give different sizes): WGC into a staging texture, \`Map(D3D11_MAP_READ)\`, CPU conversion,
Microsoft software MFT, in [cpu.rs](../../../crates/engine/src/platform/windows/video/cpu.rs), output capped at 1080.

### 2.2 What the references do

| Project | Technique | Source |
|---------|-----------|--------|
| OBS | WGC pool of **2** buffers, \`FrameArrived\` handler calls \`TryGetNextFrame\`, copies at once with \`CopySubresourceRegion\` (or \`CopyResource\`) into its own texture; \`MinUpdateInterval\` set to half a frame | [winrt-capture.cpp](https://raw.githubusercontent.com/obsproject/obs-studio/master/libobs-winrt/winrt-capture.cpp) |
| OBS NVENC | encoder session on the D3D11 device (\`NV_ENC_DEVICE_TYPE_DIRECTX\`) when the texture path works, CUDA soft path otherwise | [nvenc.c](https://raw.githubusercontent.com/obsproject/obs-studio/master/plugins/obs-nvenc/nvenc.c) |
| OBS AMF | \`InitDX11\`, shared handle with \`IDXGIKeyedMutex\`, \`CopyResource\`, \`CreateSurfaceFromDX11Native\`, \`SubmitInput\` / \`QueryOutput\` | texture-amf.cpp in obs-ffmpeg (page not re-fetched; read earlier) |
| WebRTC / Chromium | WGC polled with \`TryGetNextFrame\` in \`ProcessFrame\`, copied into a **staging** texture and read back to the CPU for software encoders | [wgc_capture_session.cc](https://raw.githubusercontent.com/webrtc-sdk/webrtc/m125_release/modules/desktop_capture/win/wgc_capture_session.cc) (mirror of the Chromium file) |
| RustDesk | \`Frame::Texture\` carries a GPU texture without CPU copy when the \`vram\` feature is on; adapter matched by LUID; encoders come from the \`hwcodec\` crate | libs/scrap/src/common/mod.rs and vram.rs (vendor backends not read) |

OPR already has the OBS shape (WGC, D3D11 device on the display's adapter, texture into a hardware encoder). What
OBS has and OPR lacks: the \`FrameArrived\` wake. OBS copies out of the pool at once too, so copy 1 is common practice; removing it is an
optimisation, not a gap.

### 2.3 D3D12 video encode: is it worth it?

\`ID3D12VideoEncodeCommandList2::EncodeFrame\` needs Windows build 22000 (Windows 11 21H2) per
[the doc](https://learn.microsoft.com/en-us/windows/win32/api/d3d12video/nn-d3d12video-id3d12videoencodecommandlist2);
codec support is queried with \`ID3D12VideoDevice::CheckFeatureSupport(D3D12_FEATURE_VIDEO_ENCODER_CODEC, ...)\`, also
build 22000. Which drivers implement H.264 there: **unverified**. It would add a D3D12 device, queue, fences,
resource sharing with the D3D11 composer (or a D3D12 composer), and a new FFI layer, drop Windows 10, and lose the
vendor tuning the MFT exposes through ICodecAPI. The measured MFT cost is 4.1 to 4.7% of a core on NVIDIA and 11.6 to
13.7% on AMD at 60 fps ([windows.md](windows.md)), and part of that is the encoder hardware's driver work that D3D12
would not remove. Assessment: not worth it now. What would change it: a machine where \`CheckFeatureSupport\` says
supported and a prototype beats the MFT on CPU or on bitrate at equal QP. Cheap first test: run only
\`CheckFeatureSupport\` on the machines we have and log the answer.

### 2.4 Event-driven or ticks

| | |
|---|---|
| OS gives | \`Direct3D11CaptureFramePool.FrameArrived\` per new frame. WGC sends nothing on a static source ([windows.md](windows.md) B). Spike code with \`FrameArrived\` and \`TryGetNextFrame\` is in windows.md B. |
| OPR uses | A timer: \`opr-video\` sleeps \`step / POLLS\` (session.rs line 33, 564), then polls \`TryGetNextFrame\` |
| Frame rate cap | \`MinUpdateInterval\` is set to frame/10. The note in windows.md measured 47 fps by default on a 60/s source; OBS uses half a frame |

### 2.5 Automatic selection

Today: resolve the source, open the capture item and the D3D11 device on the display's adapter in parallel;
then \`Encoder::open\` (hardware MFT on that LUID) plus \`test()\`; any failure other than \`SourceClosed\` or
\`PermissionDenied\` falls to the CPU path with the reason kept in \`because\`. This is sound. Possible additions,
each a probe that must pass before use:

1. D3D12 \`CheckFeatureSupport\`: log only (2.3).
2. If one day Desktop Duplication is added as a capture fallback: it must run on the adapter that owns the output
   (windows.md B: WARP and the wrong GPU both fail \`DuplicateOutput\`), and the first \`AcquireNextFrame\` can return
   an all-zero texture with \`LastPresentTime = 0\`.

## 3. Linux

### 3.1 Today (code)

| Stage | What happens | Thread |
|-------|--------------|--------|
| Capture (Wayland) | [portal.rs](../../../crates/engine/src/platform/linux/portal.rs): ashpd screencast, then a PipeWire stream with \`AUTOCONNECT \| MAP_BUFFERS\`. \`EnumFormat\` lists only BGRx and BGRA with **no modifier**, so compositors fall back to shared memory. No damage meta is requested | PipeWire thread |
| Copy 1 (CPU) | \`process\` callback: \`dequeue_buffer\`, read \`MetaVideoCrop\`, \`copy_rows\` the cropped BGRA into \`Mutex<Latest>.bgra\` | PipeWire thread |
| Capture (X11) | [x11/capture.rs](../../../crates/engine/src/platform/linux/x11/capture.rs): XShm over a memfd, XDamage with \`ReportLevel::NON_EMPTY\` (many rectangles collapse to their bounding box), cursor blended in | capture thread |
| Convert (CPU) | \`SoftwarePath\` ([soft.rs](../../../crates/engine/src/soft.rs)): \`Canvas.set_screen\` converts BGRA to NV12 with AVX2, dirty rectangles only (X11); full frame on Wayland because \`dirty\` is empty; up to 4 threads only above 6 Mpx unscaled | video |
| Compose (CPU) | restore stale areas from \`clean\` to \`comp\`, blend sprite layers | video |
| Encode | \`VaApi\` ([vaapi.rs](../../../crates/engine/src/platform/linux/vaapi.rs)): \`upload()\` (line 459) uses \`vaCreateImage\`, \`vaMapBuffer\`, \`vaPutImage\` = CPU copy of NV12 into the surface; then \`vaBeginPicture\` to \`vaSyncSurface\`. Or NVENC with host-memory input buffers (\`nvEncLockInputBuffer\`). Or OpenH264 | video |

So Wayland costs: one full BGRA copy, one full conversion, one full upload. CPU measured with OpenH264 in
[macos-linux.md](macos-linux.md): scrolling 1080p30 about 104% of a core (not sustained), static about 5.6%.
No measurement exists of the capture, convert and upload steps alone with VA-API: **measure that first** (step 3
and 6 both need it as a baseline).

### 3.2 What the references do

| Project | Technique | Source |
|---------|-----------|--------|
| wl-screenrec | Compositor writes the frame **into a VA-API surface exported as DMA-BUF**: \`queue_frame_capture\` builds a \`wl_buffer\` from the DMA-BUF planes (\`ZwpLinuxDmabufV1\`) and calls \`queue_copy\`; \`map_drm\` uses \`av_hwframe_map\` with \`DRM_PRIME\`; conversion BGRA to NV12 is \`scale_vaapi\` (an FFmpeg VA-API video-processing filter) | [README](https://raw.githubusercontent.com/russelltg/wl-screenrec/master/README.md), [main.rs](https://raw.githubusercontent.com/russelltg/wl-screenrec/master/src/main.rs), [filter.rs](https://raw.githubusercontent.com/russelltg/wl-screenrec/master/src/filter.rs). Needs \`wlr-screencopy\` or \`ext-image-copy-capture\`, so wlroots-style compositors, **not** the portal |
| FFmpeg kmsgrab | Grabs a DRM plane; needs DRM master or \`CAP_SYS_ADMIN\`. Documented chain: \`-f kmsgrab ... -vf 'hwmap=derive_device=vaapi,scale_vaapi=w=1920:h=1080:format=nv12' -c:v h264_vaapi\` | [ffmpeg-devices](https://ffmpeg.org/ffmpeg-devices.html#kmsgrab) (the \`hwmap\` page itself did not load: unverified) |
| GPU Screen Recorder | NvFBC on X11 NVIDIA; KMS capture through a small privileged helper \`gsr-kms-server\`; portal for Wayland; NVENC/CUDA or VA-API; capture and encode must be on the same GPU; \`h264_vulkan\` is labelled experimental | [project page](https://git.dec05eba.com/gpu-screen-recorder/about/) (zero-copy not stated there) |
| PipeWire | DMA-BUF negotiation is documented: two \`EnumFormat\` objects per format, first with \`SPA_FORMAT_VIDEO_modifier\` flagged \`MANDATORY \| DONT_FIXATE\`, second without; in \`param_changed\` set \`SPA_PARAM_BUFFERS_dataType\` to \`1 << SPA_DATA_DmaBuf\` or to MemFd/MemPtr; consumers check the buffer type on dequeue | [dma-buf.dox](https://raw.githubusercontent.com/PipeWire/pipewire/master/doc/dox/internals/dma-buf.dox) |
| PipeWire meta | \`SPA_META_VideoCrop\`, \`SPA_META_VideoDamage\` (array of \`spa_meta_region\`, ends at an invalid entry), \`SPA_META_Cursor\` | [meta.h](https://raw.githubusercontent.com/PipeWire/pipewire/master/spa/include/spa/buffer/meta.h). Whether mutter, KWin and wlroots fill the damage meta: **unverified** |
| libva | \`VADRMPRIMESurfaceDescriptor\` (fourcc, size, \`objects[4]\` with fd and modifier, \`layers[4]\` with plane offsets and pitches); import with \`VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2\` | [va_drmcommon.h](https://raw.githubusercontent.com/intel/libva/master/va/va_drmcommon.h) |
| FFmpeg | import: \`vaapi_map_from_drm\` (PRIME_2 when libva is new enough and the modifier is valid, else PRIME); export: \`vaExportSurfaceHandle\`, falling back to \`vaDeriveImage\` + \`vaAcquireBufferHandle\` | [hwcontext_vaapi.c](https://raw.githubusercontent.com/ffmpeg/ffmpeg/master/libavutil/hwcontext_vaapi.c) |
| RustDesk | **Not** zero-copy on Wayland: GStreamer \`pipewiresrc\` to \`appsink\` in CPU memory; its DMA-BUF retry mmaps the buffer (\`DMA_BUF_IOCTL_SYNC\`), still a CPU read | libs/scrap/src/wayland/pipewire.rs |

Reading: wl-screenrec's zero-copy depends on compositor protocols that the portal does not give. The portal route is
PipeWire with DMA-BUF buffers, and that is what the PipeWire document describes. No reference project I read does
portal plus PipeWire DMA-BUF plus VA-API in Rust without FFmpeg; treat step 6 as new work.

### 3.3 Event-driven or ticks

| | |
|---|---|
| PipeWire | \`process\` callback per dequeued buffer; optional damage meta. OPR has the callback (it copies there) but the video thread still polls \`latest()\` |
| X11 | XDamage events (used for dirty rectangles) and XShm. Same polling by the video thread |
| Static screen | PipeWire may send nothing or repeat frames: unverified per compositor. The scheduler already holds a static screen to about one small frame per second ([macos-linux.md](macos-linux.md) 5.6% CPU) |

### 3.4 Automatic selection

Today ([mod.rs](../../../crates/engine/src/platform/linux/mod.rs)): capture is portal on Wayland (\`XDG_SESSION_TYPE\`,
else \`WAYLAND_DISPLAY\`), X11 otherwise. Encoder order when software was not requested: VA-API
(run-time \`libva.so.2\`, \`libva-drm.so.2\`; probe = High profile, \`VAEntrypointEncSlice\`, CQP, and one blank key
frame that must carry SPS, PPS and IDR) then NVENC (\`libnvidia-encode.so.1\`, \`libcuda.so.1\`) then OpenH264 capped
at 1080. Reasons for each miss are joined into \`because\`. See [linux-vaapi.md](linux-vaapi.md). Keep this order.

For step 6, add a second probe after VA-API opens, in this order, each failure meaning "use the shared-memory path":

1. The display supports \`VAEntrypointVideoProc\` (declared in \`va/va_vpp.h\`: **header not read here, unverified**),
   and the video-processing config accepts a BGRx surface in and NV12 out.
2. \`vaQuerySurfaceAttributes\` lists \`VASurfaceAttribMemoryType\` with \`VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2\`.
3. Self-test with no compositor: create a BGRA surface, fill a known picture, \`vaExportSurfaceHandle\` it, import
   it back through PRIME_2, convert, read NV12 and compare. This catches broken drivers before a user does, the way
   the blank key frame test does today.
4. At run time: only if the first PipeWire buffers arrive as \`SPA_DATA_DmaBuf\`. Otherwise stay on shared memory.

## 4. macOS

### 4.1 Today (code)

| Stage | What happens | Thread |
|-------|--------------|--------|
| Capture | ScreenCaptureKit, **BGRA** (\`kCVPixelFormatType_32BGRA\`), sRGB, \`minimumFrameInterval\` = 1/fps, \`queueDepth\` 4 ([screen.rs](../../../crates/engine/src/platform/macos/screen.rs), [sck.rs](../../../crates/engine/src/platform/macos/sck.rs)) | SCK dispatch queue \`opr.screen\` |
| Copy 1 (CPU) | \`store()\`: skips Idle, Blank, Suspended, Stopped; locks the pixel buffer read-only and \`extend_from_slice\`s the **whole** BGRA frame into a \`Vec\` under a mutex (screen.rs line 285 to 309), so the surface returns to SCK at once | SCK queue |
| Convert (CPU) | \`dirty\` is always empty (the unit on Retina is unmeasured, [macos-linux.md](macos-linux.md) 5.1), so \`SoftwarePath\` converts the full frame to NV12 each time. \`Canvas::set_screen\` accepts BGRA only (soft.rs line 105) | video |
| Copy 3 (CPU) | \`VideoToolbox::buffer_of\` ([encoder.rs](../../../crates/engine/src/platform/macos/encoder.rs) line 197) takes a buffer from the session's \`CVPixelBufferPool\`, locks it and row-copies the NV12 in | video |
| Encode | \`VTCompressionSession\`, hardware requested unless software, \`420YpCbCr8BiPlanarVideoRange\` source, \`RealTime\`, no reordering, \`MaxFrameDelayCount 0\`; per-frame \`BaseFrameQP\` where \`SupportsBaseFrameQP\`, else mapped to \`Quality\`; 3 frames in flight; output on VT callback threads | VT threads |

Three full-frame CPU passes per new frame (copy, convert, copy). No IOSurface is handed on.

### 4.2 What the references do

| Project | Technique | Source |
|---------|-----------|--------|
| rec-rs (macOS only) | SCK frames are IOSurface-backed \`CVPixelBuffer\`s, "never copied"; webcam composed with CoreImage on Metal; scaling with Metal Performance Shaders; encode through AVAssetWriter or VideoToolbox. These are README claims, not checked by me | [README](https://github.com/michaelshimeles/rec-rs) |
| WebRTC | reads the SCK dirty-rect attachment and never uses its coordinates ([macos-linux.md](macos-linux.md) 5.1) | screen_capturer_sck.mm (cited there) |

Apple's own pages did not render for the fetch tool, so these are **unverified** here and must be read before coding:
\`SCStreamConfiguration.pixelFormat\` accepting \`420v\`; \`SCStreamFrameInfo\` keys (\`dirtyRects\`, \`contentRect\`,
\`scaleFactor\`); \`VTCompressionSessionEncodeFrame\` taking an IOSurface-backed buffer without a copy;
\`CVMetalTextureCache\` and \`kCVPixelBufferMetalCompatibilityKey\` for Metal access. [macos-linux.md](macos-linux.md)
reports NV12 \`420YpCbCr8BiPlanarVideoRange\` as measured on a real Mac, but the code asks SCK for BGRA, so check
which capture formats that note actually exercised before relying on it.

### 4.3 Metal for conversion or composition

Today layers are blended on the CPU in NV12 sprites ([soft/blend](../../../crates/engine/src/soft/)). A Metal path would
mirror the Windows composer: wrap the IOSurface in a Metal texture, convert and blend in one render pass, write NV12
into a pool buffer that VideoToolbox reads. It is the macOS counterpart of the Windows GPU path and is the largest
macOS step, with a new shader language and a Metal FFI binding. Only worth it if steps 4 and 5 leave measurable CPU on
a real Mac. Baseline needed: CPU of the current chain at 1080p60 and at Retina size, which no note has yet.

### 4.4 Event-driven or ticks

SCK delivers samples to the output handler as the screen changes; \`Idle\` frames mark no change (the Idle claim is
**unverified**, [macos-linux.md](macos-linux.md) 5.2 asks to confirm it). OPR's handler already stores the latest
frame on arrival; the video thread then polls the slot on its tick. Same fix as Windows: notify the video thread.

### 4.5 Automatic selection

Hardware VideoToolbox unless \`software\`; it reads back \`UsingHardwareAcceleratedVideoEncoder\` and
\`SupportsBaseFrameQP\`. A hosted Intel Mac had no hardware encoder in its virtual machine
([macos-linux.md](macos-linux.md) 1.7), so the software encoder path is live. A probe like the Windows \`test()\`
(two frames at different QPs, sizes must differ) would catch an encoder that ignores QP; hardware offering no
per-frame QP is already known from the hosted M2 Pro.

## 5. Vulkan Video

\`VK_KHR_video_encode_h264\` is ratified (extension 39, revision 14, 2023-12-05, depends on
\`VK_KHR_video_encode_queue\`;
[registry page](https://docs.vulkan.org/refpages/latest/refpages/source/VK_KHR_video_encode_h264.html)). Driver
support today, from what I could read:

| Driver | Status |
|--------|--------|
| Mesa RADV | \`RADV_EXPERIMENTAL=video_encode\` is documented for GFX6 to 9 ([envvars](https://docs.mesa3d.org/envvars.html)); 25.2 notes list VCN5 encode, AV1 encode, multiple slices. Default state of H.264 encode on newer chips: **unverified** |
| Mesa ANV (Intel) | encode not mentioned in the notes I read (decode only) |
| NVIDIA | **unverified** |
| GPU Screen Recorder | offers \`h264_vulkan\` as experimental |

For OPR it needs a Vulkan loader, a large FFI surface (instance, queues, video session, DPB images, rate-control
structures), and gives what VA-API and NVENC already give on the same hardware. Its one advantage is a single API
across vendors and an easy DMA-BUF import (\`VK_EXT_external_memory_dma_buf\`, not read here). Not now. Revisit when
RADV and ANV enable it by default and OPR's VA-API backend shows driver bugs we cannot work around. Test then: probe
\`vkGetPhysicalDeviceQueueFamilyProperties2\` for \`VK_QUEUE_VIDEO_ENCODE_BIT_KHR\` (unverified name, check the spec).

## 6. Event-driven capture against fixed ticks

\`VideoLoop::run\` ([session.rs](../../../crates/engine/src/session.rs) lines 543 to 612) loops: sleep \`step / 8\`;
\`path.update()\` (adopt the newest picture); camera and layout; \`scheduler.tick\`; if a frame is due, \`path.encode\`;
then wait at least \`scheduler.rest(pts) - busy\`. There is no raw-frame queue: capture writes a latest-picture slot and
the video thread polls it. \`first_picture\` polls every 2 ms while opening.

What event-driven would and would not change:

- Gain: a new picture waits at most one poll (step/8) before it is adopted, and the thread wakes 8 times per frame
  even on a static screen. A wake from the callback removes both. The scheduler's idle handling is untouched.
- Not gained: the scheduler decides *when* to encode (it may send up to half a step early, one small repeat per second
  on a static screen). A callback must therefore only **wake** the loop, never encode from the callback thread, and the
  timer must stay as the upper bound for the static case.
- Design (one shared change): replace \`thread::sleep(wait)\` with a \`Condvar::wait_timeout\` (or \`park_timeout\`)
  on a small \`Wake\` held by the capture and cloned into its callback; \`VideoPath\` gets no new method if \`Wake\`
  is passed at open time. Fakes in the tests can call \`wake()\` directly.

| Platform | Hook | Cost |
|----------|------|------|
| Windows | \`FrameArrived\` on the pool (free-threaded, so the handler runs on a pool thread: it must only call \`wake()\`); keep \`TryGetNextFrame\` on the video thread | small |
| macOS | the \`store()\` callback already runs per sample | trivial |
| Linux Wayland | the PipeWire \`process\` callback | trivial |
| Linux X11 | the XDamage event loop | trivial |

Windows encoder wait (encode.rs line 377): replace the 300 us sleep loop by waiting on the MFT's event queue.
\`IMFMediaEventGenerator::GetEvent\` blocks when called without \`MF_EVENT_FLAG_NO_WAIT\`; the existing \`pump\` uses the
no-wait flag. A bounded blocking \`GetEvent\` (or \`BeginGetEvent\` with a callback) is documented but I did not read
the page for its timeout behaviour: **unverified**. [windows.md](windows.md) C states its own 300 us polling loops
make the 18% figure an upper bound, so the saving here is real but unmeasured.

## 7. Step plan

Each step: files, APIs, risk, test. Every step keeps the CPU path it sits next to.

### Step 1: wake instead of poll (all platforms)

- Files: session.rs (\`VideoLoop::run\`, \`first_picture\`), \`CpuCapture\` and the GPU captures in
  [video.rs](../../../crates/engine/src/video.rs), each platform's capture callback, encode.rs \`wait_until\`.
- APIs: \`std::sync::Condvar::wait_timeout\`; Windows \`Direct3D11CaptureFramePool::FrameArrived\` (the page was not
  fetched; the OBS source and the windows.md spike show the call); \`IMFMediaEventGenerator::GetEvent\`
  ([Learn](https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nn-mfobjects-imfmediaeventgenerator), unverified).
- Risks: lost wake-ups (use a counter checked under the lock); \`FrameArrived\` firing while the pool is being
  recreated on a size change; a wake storm at 144 Hz sources (the loop must still honour \`rest\`, so a wake only
  re-runs \`update()\`).
- Test without hardware: a fake capture that calls \`wake()\` at known times against a paused clock, asserting the
  encode happens within one \`update\` of the wake and that a silent capture still ticks. Needs real hardware: the
  latency gain (capture to packet), measured with the bench in crates/bench.

### Step 2: skip the Screen copy on Windows

- Files: capture.rs (\`update\`, \`Screen\`), compose.rs (\`draw_scene\`, source rectangle in the shader), shaders.hlsl.
- Idea: keep the \`Direct3D11CaptureFrame\` alive until the composer has submitted its draw, sample its surface with
  a source rectangle instead of copying the crop box, then drop the frame. Saves the copy measured at 1.6 to 3.3% of a
  core ([windows.md](windows.md) B).
- Unverified: that the pool surface can be bound as a shader resource on every driver (OBS and Chromium both copy
  first); holding a frame leaves 2 of the 3 buffers to the pool.
- Risk: pool starvation drops captured frames; a crop box needs UV offsets; the copy also isolates the encoder from
  the pool's re-use timing. Keep the copy as the fallback behind the same probe style as the encoder test (compose
  one frame and compare against the copy path).
- Test: the shader's rectangle maths in a unit test; the rest needs a Windows GPU.

### Step 3: PipeWire damage on Linux

- Files: portal.rs (the \`param_changed\` / \`update_params\` buffer params, \`process\`), \`CpuCapture\` frame dirty list,
  [soft.rs](../../../crates/engine/src/soft.rs) (already takes \`dirty\`).
- APIs: \`SPA_META_VideoDamage\` (struct \`spa_meta_region\`; the meta needs a \`SPA_PARAM_META\` entry with
  \`SPA_PARAM_META_type\` and \`SPA_PARAM_META_size\`: parameter names **unverified**, read
  spa/param/buffers.h before coding). Read the array until the first invalid region.
- Effect: the BGRA copy and the NV12 conversion shrink to the changed rows. This needs the previous picture kept
  between frames (today the front and back vectors swap whole).
- Risks: compositors that never fill the damage meta (then the array is empty or full-frame: treat "no regions" as
  "everything changed", which the \`FrameView.dirty\` contract already says); wrong regions leave stale pixels, the
  worst failure in this table. A guard: every N seconds treat the frame as fully dirty.
- Test without hardware: region parsing and merging as pure functions; a fake stream that feeds damage arrays,
  checking the output against a full conversion. Needs real hardware: which compositors fill it.

### Step 4: ask SCK for NV12 (macOS)

- Files: screen.rs (\`setPixelFormat\`, \`store\`), [soft.rs](../../../crates/engine/src/soft.rs) (\`set_screen\` accepts
  \`PixelFormat::Nv12\` screens: today it rejects them at line 105), encoder.rs unchanged.
- API: \`SCStreamConfiguration.pixelFormat\` with \`kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange\` (**unverified**
  on Apple's page; see 4.2). Needs the range and matrix to match BT.709 limited, or colours shift: check
  [macos-linux.md](macos-linux.md) 5.5 and 5.6 on a real Mac.
- Gain: no conversion, 3.1 MB copied instead of 8.3 MB at 1080p. Layers still blend on the NV12 canvas as today.
- Risk: SCK scaling and colour management differ per format; dirty rectangles remain unused. Keep BGRA as the
  fallback if SCK rejects the format or the first frame fails a sanity compare.
- Test: \`set_screen\` with an NV12 frame on any host (no hardware). SCK itself needs a Mac.

### Step 5: IOSurface straight to VideoToolbox (macOS)

- Files: screen.rs and encoder.rs; a new \`VideoPath\` variant, or \`SoftwarePath\` bypass, used only when there are
  no layers and the output size equals the capture size.
- API: pass the SCK \`CVPixelBuffer\` to \`VTCompressionSessionEncodeFrame\` (unverified that an unmodified SCK buffer is
  accepted without a copy; the session's \`sourceImageBufferAttributes\` matter).
- Risk: holding SCK's surface starves its queue (depth 4, VT 3 in flight); the camera or a cursor overlay forces the
  CPU path, so the common recording with a webcam gets no gain. Test: needs a Mac.

### Step 6: DMA-BUF into VA-API (Linux Wayland)

- Files: portal.rs (format pods, \`SPA_PARAM_BUFFERS_dataType\`, dequeue DmaBuf), vaapi.rs (surface import, VPP
  context, conversion), a new GPU-frame variant next to \`CpuCapture\` in video.rs, \`open_video\` probes (3.4).
- APIs: PipeWire doc above; libva \`vaCreateSurfaces\` with \`VASurfaceAttribExternalBuffers\` /
  \`VASurfaceAttribMemoryType\` = \`VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2\` and \`VADRMPRIMESurfaceDescriptor\`
  ([va_drmcommon.h](https://raw.githubusercontent.com/intel/libva/master/va/va_drmcommon.h)); conversion with a
  video-processing context (\`VAProfileNone\`, \`VAEntrypointVideoProc\`, \`VAProcPipelineParameterBuffer\`: **unverified**,
  read va_vpp.h). Per \`linux-vaapi.md\`, constants and struct sizes are checked against the system header in a
  unit test; this step adds more structs and must do the same.
- Layers: the camera sprite and cursor are composited on the CPU today. On the zero-copy path they would need a GPU
  blend (VPP can blend a second input: unverified) or the path must fall back to the CPU one whenever a layer is on.
  Simplest first release: zero-copy only when no layers; the camera on switches back to shared memory.
- Risks: modifiers the VA driver cannot import; tiled buffers cannot be read by the CPU, so a failed import has no
  second chance on that stream (renegotiate without modifier); capture and encode GPU must match (GPU Screen Recorder
  says so); sync (explicit sync metadata from PipeWire); per-frame QP and scheduler hints must still reach
  \`vaapi.rs\` unchanged.
- Test without hardware: pod building (fixed byte layout against the PipeWire docs), the probe order and the
  fallback choice with fakes, struct-size asserts. Needs real hardware: all of the import, the VPP and the self-test
  in 3.4; an Intel and an AMD machine at least.

### Step 7: DMA-BUF into NVENC (Linux NVIDIA, later)

NVENC today takes host memory. A GPU path means importing the DMA-BUF into CUDA (external memory) and registering
it with \`nvEncRegisterResource\`; I did not read the NVENC or CUDA headers, so every name here is **unverified**.
Do it only after step 6 shows the PipeWire side works, and only if NVIDIA Wayland users are a real share.

## 8. Rejected for now

| Idea | Why not now | What would reopen it |
|------|-------------|----------------------|
| D3D12 video encode | Windows 11 only, driver support unverified, new device and FFI | a \`CheckFeatureSupport\` log from real machines plus a CPU or quality win in a prototype |
| Vulkan Video encode | experimental on RADV (older chips) and unclear elsewhere; large FFI | default-on in Mesa, bugs in VA-API we cannot work around |
| kmsgrab | needs DRM master or \`CAP_SYS_ADMIN\`; a desktop app should not ask for root | none: portal is the permission model |
| DXGI Desktop Duplication as main Windows capture | measured only (windows.md B); WGC already works without readback | a Windows version where WGC is missing |
| GStreamer or FFmpeg for hwmap | breaks the no-framework rule | none |

## 9. What this note did not check

- Nothing was built or run. No CPU or latency number here is new; the baselines for steps 3 to 6 are missing and
  should be measured first (Linux: capture plus convert plus upload with VA-API; macOS: the whole chain at 1080p60).
- Apple developer pages, the \`hwmap\` page, va_vpp.h, spa/param/buffers.h, the NVENC and CUDA headers, and the
  \`FrameArrived\` / \`IMFMediaEventGenerator\` pages were not read; the entries that depend on them are marked.
- Which compositors and drivers fill damage or accept DMA-BUF modifiers is unknown without real machines.
