# Windows probe results (winprobe spike)
Measured 2026-12-12 on: Win11 26300, Ryzen 9 8945HS, Radeon 780M (drives 1920x1080@144, 125%), RTX 4060 Laptop (no outputs), HP Wide Vision HD cam. Crate: windows 0.101.0 (read from ~/.cargo/registry). Spike (throwaway, not in repo): scratchpad/winprobe, 14 bins. Other agents loaded the machine during runs: numbers are [median (min-max)] of repeats, quiet-run vs loaded-run ranges are both given; "unverified" = not tested. Never treat a single ratio as a limit; each is a target for the next experiment.

## Top gotchas (all reproduced)
1. NVIDIA H.264 MFT: ActivateObject/CoCreateInstance fail 0x8000FFFF on this hybrid laptop UNLESS the exe exports `NvOptimusEnablement=1` (Rust: static + link arg /EXPORT:NvOptimusEnablement,DATA). With it DXGI adapter order flips (NVIDIA = index 0): always pick adapters by VendorId/LUID, never index.
2. `IMFActivate::ActivateObject` twice returns the SAME MFT instance, so ICodecAPI state leaks between sessions (cost me a wrong first result set). Re-enumerate, or call ShutdownObject() after each session.
3. `ICodecAPI::IsModifiable` = E_NOTIMPL on all three encoders (useless). `IsSupported` returns S_FALSE for "no": windows-rs maps it to Ok(()) so call the vtable and compare the raw HRESULT == 0. GetValue is stale on NVIDIA (returns previous value): do not read back.
4. Set RateControlMode explicitly on AMD: with nothing set it ignored the 8 Mbps type bitrate (25.8 Mbps on my stress clip, QP floats 16-34).
5. SW MFT defaults to 1 B-frame: output pts are reordered/garbage (pts_ok=false), latency 260 ms@60 / 507 ms@30. Set AVEncMPVDefaultBPictureCount=0 AND CODECAPI_AVLowLatencyMode=true (22 ms median).
6. D3D11 VideoProcessor with no colour space set outputs FULL range (white=255, black=0; Y mean abs err 10.4 vs reference). Must call VideoProcessorSetStreamColorSpace1/SetOutputColorSpace1. VP input view creation fails 0x80070057 if the BGRA texture is SRV-only: bind SRV|RENDER_TARGET (WGC frames already ok).
7. WGC on a 144 Hz panel: default (and MinUpdateInterval=16.67 ms) delivers 48 fps (every 3rd vblank) for a 60/s source. Use MinUpdateInterval<=13.8 ms (63 fps measured) or 0 and decimate yourself.
8. WGC sends NOTHING when the source is static (own static window: 1 frame at start, 0 in 4 s): the engine must duplicate the last frame by timer.
9. Process must be PerMonitorAwareV2 (SetProcessDpiAwarenessContext) or DXGI reports 1536x864 for the 1080p@125% panel.
10. MF AAC encoder rejects float32 input (0xC00D36B4): feed s16.

## A. H.264 encoder MFTs (1080p NV12 D3D11 textures, 300 frames, synthetic dense scrolling-text clip: harsher than real desktops)
| | AMD `AMDh264Encoder` | NVIDIA `NVIDIA H.264 Encoder MFT` | Microsoft `H264 Encoder MFT` |
|---|---|---|---|
| enum | HW flag, listed twice (same CLSID ADC9BC80-...), LUID filter returns it for every AMD adapter | HW, CLSID 60F44560-... | SYNCMFT, CLSID 6CA50344-... |
| model | async, D3D11-aware, MFT-provided out samples | same | sync, not D3D-aware, caller out buffer (3.9 MB) |
| input types | NV12, ARGB32 | 420O, NV12, ARGB32 | IYUV, YV12, NV12, YUY2 |
| RC modes (SetValue) | 0 CBR; 1,2 same VBR bytes; 3 Quality; 4-10 accepted silently (4,5,6 give the same bytes as 3; 7-10 untested) | 0 CBR; 1,2,4,5,6 same VBR bytes; 3 Quality | 0-3 only (4+ rejected 0x80070057) |
| AVEncCommonQuality (Quality mode, bytes/300f) | q10 5.9 MB, 30 9.6, 50 13.5, 70 16.8, 90 21.6, 100 23.8 | 5.2, 7.7, 10.3, 13.1, 20.7, 24.1 | 7.7, 10.1, 13.2, 16.6, 20.9, 22.5 (maps to QP 41,36,30,24,19,16, visible in qp attr) |
| CQP = RC Quality(3) + AVEncVideoEncodeQP=N | all slices exactly QP N (ffmpeg trace_headers: N=18,42 checked) | same (18,42 checked) | works (qp attr + trace QP18); error 0x80070057 if RC!=3 |
| QP ignored when | RC 0/1/2 (QP floats 23-47) | RC 0/2 (QP 30-50) | n/a |
| per-frame QP: ICodecAPI SetValue(AVEncVideoEncodeQP, u64) before each ProcessInput | frame-exact (I20 P40 P20 P40... checked) in RC 3 and unset-RC; ignored in RC 0/2 | same | only partly (116/120 slices QP20, B-frame default on); unverified with B=0 |
| MFSampleExtension_VideoEncodeQP on input sample | ignored (echoed on output only) | ignored | ignored |
| AVEncVideoEncodeFrameQP | name does not exist in windows 0.101; AVEncVideoEncodeFrameTypeQP is supported (IsSupported) but effect untested | same | same |
| ForceKeyFrame / GOPSize | works (IDR at 0,100 with GOP=0; GOP=60 -> 0,60..); default GOP 30 | works (IDR at 100); default GOP 60 | works |
| B frames / LowLatency / AdaptiveMode / AVScenarioInfo | B count 0..16 accepted (default already no B); LowLatency, AdaptiveMode, Scenario(1,3) accepted, bytes unchanged (+0.006%) | B, LowLatency, AdaptiveMode unsupported (0x80070057); Scenario=DisplayRemoting accepted: -3.4% bytes (an earlier ProcessInput 0xC00D6D76 was a shared-instance artifact, not reproducible) | B default 1; AVEncCommonLowLatency unsupported, AVLowLatencyMode works; Scenario/AdaptiveMode no effect |
| DirtyRects/ROI | AVEncVideoDirtyRectEnabled unsupported; ROIEnabled IsSupported yes (not exercised: unverified) | same | DirtyRectEnabled yes (not exercised: unverified) |
| irregular pts (120 frames, gaps 7 ms-2.5 s) | pts+duration exact | exact | exact only with B=0 |
| paced 60 fps latency ms (5 runs) | quiet 6.4 (5.9-6.5) p95 7.8; loaded 11.6 (8.8-12.5) | quiet 6.7 single run; 10.4 (7.1-10.9); loaded 13.6 (12.2-14.1) | 260 (257-267) default |
| flood throughput fps | quiet 607 (589-611); loaded 293 (274-342) | 330 single run; 203 (196-214); loaded 85 (67-120) | 92 (76-117) loaded; 230-380 quiet (6-9 cores) |
| process CPU at 60 fps paced | 11.6-13.7% of a core | 4.1-4.7% | 173% core (10.8% of machine) |
| unchanged-frame P size (CBR/VBR/Quality) | 82 / 80 / 102 B median | 291 / 323 / 92 B | 356 / 20 / 19 B |
| bitrate honesty (8 Mbps CBR on stress clip) | 12.7 Mbps | 10.6 Mbps | 19.3 Mbps |
| H.264 VUI written | yes: bt709/tv when input type carries MF_MT_YUV_MATRIX=1 (BT709; value 2 = BT601!), PRIMARIES=2, TRANSFER=5, RANGE=2 | none (unknown) | none: write MP4 colr(nclx 1,1,1, limited) yourself |
All streams decode with 0 ffmpeg errors (High profile, 1080p, no B-frames when B=0). Output is Annex B; MFT sets MFSampleExtension_CleanPoint on IDR.
```
MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, HARDWARE|SORTANDFILTER, None, out{Video,H264}, attrs{MFT_ENUM_ADAPTER_LUID = 8-byte LUID blob}) -> IMFActivate
t = act.ActivateObject::<IMFTransform>(); t.GetAttributes().SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK,1)   // async MFTs only
mgr = MFCreateDXGIDeviceManager(); mgr.ResetDevice(dev, token); t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr_raw_ptr)  // dev = same adapter
api = t.cast::<ICodecAPI>(); api.SetValue(CODECAPI_AVEncCommonRateControlMode,u32)  // before types; VARIANT::from(u32 / u64 / bool)
t.SetOutputType(0, H264 {SIZE,FRAME_RATE,AVG_BITRATE,INTERLACE=2,MPEG2_PROFILE=100,PAR 1:1}); t.SetInputType(0, NV12 {same + NOMINAL_RANGE=2, YUV_MATRIX=1, PRIMARIES=2, TRANSFER=5})
ProcessMessage(NOTIFY_BEGIN_STREAMING); ProcessMessage(NOTIFY_START_OF_STREAM)
sample = MFCreateSample + AddBuffer(MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false) with SetCurrentLength(w*h*3/2)); SetSampleTime/Duration (100 ns)
loop IMFMediaEventGenerator::GetEvent: METransformNeedInput -> ProcessInput; METransformHaveOutput -> ProcessOutput(MFT-provided sample); end: ProcessMessage(COMMAND_DRAIN) until METransformDrainComplete
```
NV12 texture bind flags 0 and RENDER_TARGET both accepted by AMD and NVIDIA. Sync SW MFT: ProcessInput then ProcessOutput until MF_E_TRANSFORM_NEED_MORE_INPUT.

## B. Capture (AMD device, 1080p)
- WGC monitor, window, CreateFreeThreaded pool all work. IsBorderRequired=false and IsCursorCaptureEnabled set OK from an unpackaged exe. Cursor on vs off: 703/2304 px differ in a 48x48 patch around the cursor (cursor is drawn into frames when on).
- MinUpdateInterval on 144 Hz, 60/s source (monitor, 4 s): default 47 fps, 16.67 ms 48, 33.3 ms 28.5, 13.8 ms 63, 8 ms 77, 0 109 (includes other desktop activity). Frame interval from SystemRelativeTime is a multiple of 6.94 ms.
- DirtyRegionMode(1, ReportAndRender): true rects (60,60,640,360)+small ones, ~2 rects/frame; mode 0 (ReportOnly) returned (0,0,1920,1080) on every sampled frame (so useless as a dirty hint here).
- CPU, capture only 1080p ~40-48 fps (release): 0.6-2.5% of one core (<=0.16% of machine); + one GPU CopyResource per frame 1.6-3.3% of a core.
- WARP device: WGC monitor + window capture work (48 fps, non-black frames). D3D11CreateDevice(WARP) FAILS with VIDEO_SUPPORT (0x887A0004): create with BGRA_SUPPORT only; no D3D11 VideoProcessor there.
- DXGI Desktop Duplication (fallback): needs a device on the adapter that owns the output (AMD): WARP and NVIDIA devices both fail DuplicateOutput 0x80070057. Texture B8G8R8A8. First AcquireNextFrame returned LastPresentTime=0 and an all-zero texture: skip those. No 48 fps cap: 68 frames/s with a 60/s animator, dirty rects exact (60,60,700,420), 1.2 rects/frame, 0 move rects. Pointer is out-of-band (778 pointer updates, shape in 6 frames per 8 s; cursor-in-pixels not tested). CPU 4.7% of a core with a copy per frame (debug build). Static-desktop WAIT_TIMEOUT: unverified (desktop never idle).
- WDA_EXCLUDEFROMCAPTURE on a topmost WS_EX_LAYERED window filled by UpdateLayeredWindow (magenta 300x200): before, magenta pixels in region 50400/50400 in WGC monitor, WGC window capture, and DXGI DD; after, WGC monitor 0/50400, WGC window capture delivers 0 frames, DD 0/50400 (shows desktop). Both hide it.
```
factory::<GraphicsCaptureItem,IGraphicsCaptureItemInterop>().CreateForMonitor(hmon) | CreateForWindow(hwnd)
d3d = CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast::<IDirect3DDevice>()
pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, B8G8R8A8UIntNormalized, 3, item.Size()?); s = pool.CreateCaptureSession(&item)
s.SetIsBorderRequired(false); s.SetIsCursorCaptureEnabled(true); s.SetMinUpdateInterval(TimeSpan{duration: 0}); s.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode(1))
pool.FrameArrived(&TypedEventHandler::new(|p,_| { while let Ok(f)=p.TryGetNextFrame(){ tex = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface::<ID3D11Texture2D>() } })); s.StartCapture()
```

## C. GPU pipeline (WGC BGRA -> NV12 on the AMD device -> AMD MFT, zero readback)
- NV12 texture (bind RENDER_TARGET) planes via CreateRenderTargetView(R8_UNORM = Y, R8G8_UNORM = UV) work on the 780M. Shader: fullscreen triangle, Y pass at 1920x1080, UV pass at 960x540 averaging 2x2 (centre siting), BT.709 limited from gamma-encoded RGB.
- Correctness vs ffmpeg swscale (in_range=full, out=tv, bt709, accurate_rnd) on bars/ramps/gradients/text: flat patches exact (white 235,128,128; red 63,102,240; blue 32,240,118; black 16,128,128). Shader: Y max err 1 (mean 0.031), UV mean 0.114 (max 14 at colour edges: siting), 1.14% of UV samples >2. VP with ColorSpace1(RGB_FULL_G22_NONE_P709 -> YCBCR_STUDIO_G22_LEFT_P709): Y max 1 (mean 0.006), UV mean 0.135. Shader vs VP: Y max 1, UV max 1. VP with no colour space: full range, wrong. My legacy-struct VP variant was also wrong (bit layout probably mine: unverified).
- Conversion cost, 600 frames x5 rounds, GPU-synced: shader 345-370 us/frame (2.7-2.9k fps); VP 243-316 us (3.1-4.1k fps).
- End to end (WGC -> convert -> AMD MFT CBR 12 Mbps, B=0, 8-slot NV12 ring, 10 s), process CPU includes my 300 us polling loops (upper bound): quiet run VP 55 fps in/out (source-limited), 18% of a core (1.1% machine), capture->encoded latency 8.2 ms median (p95 14.1, max 38); shader 64 fps, 20%. Loaded run: VP 37 fps 24%, shader 18.5 fps 14%. Ceiling with a static BGRA source, convert+encode back-to-back: VP 437 fps quiet / 188 loaded; shader 367 / 150; 0 drops, streams decode clean (550-4367 frames).
```
vdev=dev.cast::<ID3D11VideoDevice>(); en=vdev.CreateVideoProcessorEnumerator(&desc{1080p,progressive}); vp=vdev.CreateVideoProcessor(&en,0)
c1=ctx.cast::<ID3D11VideoContext1>(); c1.VideoProcessorSetStreamColorSpace1(&vp,0,DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709); c1.VideoProcessorSetOutputColorSpace1(&vp,DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709)
iv=vdev.CreateVideoProcessorInputView(src,&en,&{ViewDimension:TEXTURE2D}); ov=...OutputView(nv12_tex); vctx.VideoProcessorBlt(&vp,&ov,0,&[stream{Enable,pInputSurface}])  // cache views per texture
```

## D. CPU pipeline
- Staging readback 1080p (median/p95 per frame, 300 frames): BGRA 8.3 MB naive CopyResource+Map+memcpy 9.9 ms (p95 23.7) => ~100 fps max single thread; 3-deep ring 10.4 ms (no gain). NV12 3.1 MB (after GPU convert): 1.7 ms naive, 0.88 ms ring (p95 17). So convert on GPU first, then read NV12. Naive scalar Rust BGRA->NV12 (release, 1 thread, no SIMD): 13.2 ms/frame.
- MS SW MFT, NV12 system memory, 1080p30 paced, 150 frames, CBR 8M target: default 88% of a core (5.5% of 16 threads), latency 507 ms median, 10.9 Mbps. B=0 alone: 23.5 Mbps, 533 ms. B=0 + AVLowLatencyMode: 114% core (7.1%), latency 22 ms median (p95 43), 11.0 Mbps, 30 fps held. Add NumWorkerThreads=1: 61% core but only 19 fps (not real time); threads 2: 120%/28 fps, 4: 101%, 8: 106% (default latency 99-261 ms).
- AVEncCommonQualityVsSpeed: 0 and 20 identical bytes to default; 50 126% core, 80 187%, 100 261% and drops to 24 fps. MF_MT_MPEG2_PROFILE 66/77/100 gave identical payload (6-byte diff): profile knob effect unverified. SW needs ~7-9 cores at 230-380 fps unpaced (quiet).

## E. AAC encoder (CLSID 93AF0C51-2275-45D2-A35B-F2BA21CAED00, CoCreateInstance)
- Working: output type Audio/AAC {48000 Hz, 16 bit, 2 ch, AVG_BYTES_PER_SECOND 12000/16000/20000/24000 (=96/128/160/192 kbps; 20000 and 24000, 12000 measured), AAC_PAYLOAD_TYPE=0 (raw), PROFILE_LEVEL=0x29}, then input PCM s16 same rate/channels (float32 rejected; 44.1k and mono also work). Set output type FIRST.
- MF_MT_USER_DATA of GetOutputCurrentType = 12-byte HEAACWAVEINFO + AudioSpecificConfig: 48k stereo 11 90, 44.1k stereo 12 10, 48k mono 11 88. Packets: 1 per 1024 frames, timestamps 0, 213333, 426666 (100 ns), cbSize 1536, ~427 B at 160 kbps.
- Priming: first packet appears after the 3rd input chunk (3072 frames = 64 ms pipeline latency); N chunks in => N packets after DRAIN (188 in, 188 out). Click test (impulse at sample 24000, ADTS-wrapped, decoded by ffmpeg): decoded peak at 24000 => 0 samples extra delay, no edit list needed for this decoder; players that assume iTunes-style 2112-sample priming are unverified.
```
t=CoCreateInstance(CLSID_AACMFTEncoder); t.SetOutputType(0,&aac_type); t.SetInputType(0,&pcm16_type); asc=GetOutputCurrentType(0).GetBlob(MF_MT_USER_DATA)[12..]
BEGIN_STREAMING, START_OF_STREAM; per 1024-frame chunk: ProcessInput(sample with times) then ProcessOutput (caller buffer >=1536) until NEED_MORE_INPUT; end: COMMAND_DRAIN + same loop
```

## F. Webcam (HP Wide Vision HD Camera, only device)
- MFEnumDeviceSources(VIDCAP) -> ActivateObject::<IMFMediaSource> -> MFCreateSourceReaderFromMediaSource. Native types (3 total): NV12 only: 1280x720@30, 640x360@30, 640x480@30. No YUY2/MJPG, no 1080p (ENABLE_VIDEO_PROCESSING cannot make 1080p: 0xC00D5212).
- Time to first frame (activate + reader + SetCurrentMediaType(native) + first sample), 5 runs each: 720p 453 ms (378-474); 640x480 383 ms (381-453); with ENABLE_VIDEO_PROCESSING requesting NV12 720p: 394 ms (372-419, n=3). Sustained 15.1 fps (not 30) in the room's light; luma mean 53 (720p, stats only; no image stored). Sync ReadSample only; async callback reader: unverified. Source Shutdown() + ShutdownObject() released the camera.

## G. Encoder effort at a fixed QP (measured 2026-12-13)
Setup: `opr-bench gen codetyping|browserscroll|slides 1920 1080 30 10 --pix nv12` (300 frames) through the same MFT code as the recorder: QP 26 on every frame, one key frame, no B-frames, NV12 textures (AMD, NVIDIA) or memory (Microsoft), a fresh process per run. Bytes are the whole stream. Quality is the decoded stream against the regenerated reference (`opr-bench metric`): luma PSNR and edge-SSIM. Load: 600 frames paced at 60 fps (browserscroll, content looped), 3 runs, median; GPU engine load from the Windows GPU Engine counters of the process.

| encoder, setting | codetyping | browserscroll | slides | 1080p60 load (default -> setting) |
|---|---|---|---|---|
| AMD, QualityVsSpeed >= 60 (66) | -4.1 % | -11.0 % | -0.3 % | VCN 9.8 -> 16.8 %, latency 16.8 ms unchanged |
| NVIDIA, QualityVsSpeed 100 | -5.0 % | -10.1 % | -5.8 % | NVENC 26.5 -> 56 %, latency 16.6 ms unchanged |
| Microsoft, QualityVsSpeed 40 to 66 (50) | -1.2 % | -62 % | -2.2 % | CPU 162 -> 192 % of a core, latency 5.2 -> 6.2 ms |

- **Quality did not fall**, it rose or stayed equal in all nine cases: edge-SSIM within +0.0000 to +0.0009 and luma PSNR within -0.03 to +0.55 dB (Microsoft scrolling: edge-SSIM 0.99314 -> 0.99407, PSNR 43.16 -> 43.71 dB). All three hold 60.0 to 60.1 fps paced; flooded they reach 145 to 175 fps (AMD), 170 to 230 fps (NVIDIA) and about 135 fps (Microsoft).
- **Value bands** (browserscroll bytes): AMD identical for 0 to 50, then identical 60 to 100. NVIDIA 0 is +37 % (worse), 33 default, 50 -2 %, 60 to 90 -4.7 %, 100 -10.1 %. Microsoft: 0 to 33 default, 40 to 66 -62 %, 75 to 90 -55 %, 100 -53 % but its stream decodes with edge-SSIM 0.3 (not usable; reason not investigated). NVIDIA 66 and 100 cost the same NVENC load, so 100 is taken.
- **Adopted** in `encode.rs`: AMD 66, NVIDIA 100, Microsoft 50; the hardware values at any size (see the 1440p and 2160p table below), the Microsoft one only while width x height x fps <= 1920 x 1080 x 60; other vendors (Intel) keep their default. Decoded quality of the adopted defaults was verified again on all nine encoder/scene pairs. AMD's saving is mostly on scrolling; across the three scenes it averages 5 %.
- **No byte effect or not accepted** (AMD / NVIDIA / Microsoft): AVEncAdaptiveMode 0, 1, 2 (rejected by NVIDIA; no change elsewhere); AVEncVideoMaxNumRefFrame 1, 2, 4, 16 (AMD none, NVIDIA within +-2.6 %, Microsoft none; 16 is rejected by Microsoft); AVEncCommonLowLatency (AMD accepts, bytes identical, latency identical when paced; NVIDIA and Microsoft reject it); AVEncVideoContentType and CODECAPI_VideoEncoderDisplayContentType (AMD and NVIDIA reject; Microsoft content type 1 is -4.8 % on scrolling but +0.3 % on typing, not adopted).
- **Scenario** (AVScenarioInfo): AMD no change for 1, 3, 6; NVIDIA display remoting (1) +11 % and with feather blend (6) +18 % bytes on scrolling, archive (3) none; Microsoft 6 gives 7x the bytes (not decoded), 1 and 3 none. Quality of the NVIDIA scenario streams was not measured.
- **AVLowLatencyMode off** on the Microsoft encoder: 62 to 68 ms latency (frame reordering) and the bytes go +19 % (scrolling) or -33 % (typing): inconsistent, keep it on.
- **AVLowLatencyMode on AMD** (AMDh264Encoder, Radeon 780M, 2026-12-20): with it on and every thread busy, the encoder returns about one frame per 23-27 ms once it has warmed up, so all four input textures stay busy and a 720p60 recording falls to 32.8 frames a second (80 of 81 ticks skipped as "still encoding"). quality.rs frame-rate test (debug build): idle, on held 60 in 4 of 4 runs and off in 3 of 3; with 16 busy threads, on fell to 39.2 and 38.8 in 2 of 9 runs, off held 60 in 9 of 9. With it off the wait for a free texture is 0.1 ms. Live at 1080p (release build, physical capture, synthetic scenes, two interleaved rounds at 30 and 60 fps) bytes, pictures and sharpness are identical either way; off costs 1.5-3 % of one thread, about 7 MB and 2.5 times the busy time of the Video Codec engine (fast motion: 20 % against 8 % at 30 fps, 39 % against 16 % at 60). Whether that busy time costs battery was not measured. Release build A/B (2026-12-21, 1080p native capture, Automatic quality, 8 s runs, shared busy machine plus 16 busy threads): at 30 fps on held 30 in 11 of 11 runs (lowest 29.87) with the Video Codec engine 7.2-9.8 % busy against 16.1-22.4 % off; at 60 fps on fell to 31.87 in 1 of 6 runs, off held 59.74-60.12 in 6 of 6. Encoder alone (offline test, release build, busy machine, frames fed flat out, ms per frame on / off): 720p 2.45 / 2.23, 1080p 4.02 / 3.44, 1440p 6.32 / 5.60, 2560x1600 6.3-7.6, 3440x1440 7.7-8.4, 2880x1800 6.7-8.3 (one run 22.0), 2160p 11.6-19.2 / 13.1-14.7; bytes identical. AV1 alone: 1080p 5.5-6.3 / 6.9, 2160p 26.3 / 25.2; at 2880x1800 the AMD AV1 encoder did not answer its start test either way (the product then opens H.264 on the same chip). So on AMD it is set only for H.264 at 30 fps or less up to 2880x1800 pixels; at 60 fps, above that size and for AV1 (not measured live) it stays off. Next to try: battery drain on and off; 4K live.
- **1440p60, 2160p30, 2160p60** (measured 2026-12-19, physical AMD Radeon 780M and NVIDIA RTX 4060 Laptop, synthetic scenes, Automatic quality, 8 s clips; the offline MFT test, debug build, frames fed flat out; `ms` is the wall time of encode + finish per frame, so it also holds the driver's wait; the NVIDIA runs used a test exe exporting `NvOptimusEnablement`). Effort set vs the encoder default, bytes (kbit/s) and ms per frame:

| size, encoder | browserscroll | rapidmotion | codetyping |
|---|---|---|---|
| 1440p60 AMD | 1810 vs 2094 (-13.6 %), 7.4 vs 5.3 ms | 6052 vs 6244 (-3.1 %) | 97.5 vs 99.0 (-1.5 %) |
| 2160p30 AMD | 3491 vs 3743 (-6.7 %), 13.5 vs 11.2 ms | 8259 vs 8501 (-2.8 %) | 155.0 vs 156.9 (-1.2 %) |
| 2160p60 AMD | 4718 vs 5203 (-9.3 %), 9.6 vs 9.2 ms | 13512 vs 14030 (-3.7 %) | 155.0 vs 156.9 (-1.2 %), 16.4 vs 15.4 ms |
| 1440p60 NVIDIA | 594 vs 622 (-4.6 %), 1.0 vs 1.1 ms | 5068 vs 5105 (-0.7 %) | 100.8 vs 99.8 (+1.0 %) |
| 2160p30 NVIDIA | 2187 vs 2378 (-8.0 %), 2.8 vs 4.2 ms | 7190 vs 7295 (-1.4 %) | 153.7 vs 154.7 (-0.6 %) |
| 2160p60 NVIDIA | 1047 vs 1130 (-7.3 %), 2.1 vs 3.1 ms | 11513 vs 11625 (-1.0 %) | 153.8 vs 154.8 (-0.6 %) |

  Edge-SSIM of the decoded stream was higher with effort in all 18 cases (+0.00002 to +0.0024). Effort stayed inside the frame interval everywhere NVIDIA ran (at most 2.8 ms of 16.7 or 33.3). AMD stayed inside it too, but at 2160p60 static content takes 15 to 16 ms per frame with or without effort (16.7 ms interval): the 4K60 limit there is the encoder, not the effort. One run per cell, so differences of 1 to 2 % are inside the noise.
- Not measured: Intel, other drivers, B-frames (the contract forbids them), content other than the three scenes. Per-frame QP kept working with every adopted setting (the quantiser tests still pass).

## H. Start delay and the CPU-only path (measured 2026-12-13)
Same computer as above (Ryzen 9 8945HS, Radeon 780M, 1920x1080), process at below-normal priority while the owner's other work and other jobs ran, so absolute times vary by up to 1.5x between runs; pairs below were run back to back.

**Start delay.** `Recorder::start` returns when the clock has started and the first picture is waiting; timed with temporary prints in a loop of 10 starts in one process (screen and system sound, no countdown), median and range of starts 2 to 10, the first start of the process apart:

| | before | after |
|---|---|---|
| hardware path, first start | 829 ms | 644 ms |
| hardware path, later | 575 ms (545-672) | 384 ms (337-499) |
| software path, first start | 516 ms | 428 ms |
| software path, later | 422 ms (383-461) | 252 ms (233-284) |

Where the 575 ms went (hardware, later starts): system sound 33 ms, AAC 10, the capture item made twice (about 130 ms each: `GraphicsCaptureSession::IsSupported` 50 ms, `CreateForMonitor` 70 ms), D3D11 device on the Radeon 80, encoder list 36, `CoCreateInstance` of the MFT 54 to 63, its settings 41, its test frame 34, capture pool and start 25, compositor 26. The audio and the video thread ran one after the other, as did every step of opening the video. Changed: the capture item is made once and the Direct3D device is made while it is made; the encoder (with its test frame) opens while the capture and the compositor open; the video opens while the sound opens, and the clock starts only when both are ready. What is left is the encoder chain (about 185 ms), which now decides the time. Not done: listing the encoders and creating the MFT need only the adapter's id, so they could start before the device exists (about 90 ms), and `IsSupported` could be skipped when making the item works (50 ms); both need a larger change in `encode.rs` and in the error messages. One more effect of overlapping: when the headset fails, the screen has been opened for a moment and is closed again, so the capture indicator can flash.

**Where the time goes on the CPU path** (1080p30, scenes from `opr-bench gen`, QP 26, 120 frames unpaced, the real `SoftMft` with `Canvas`; times per frame):

| stage | all 16 threads | 2 threads of one core | 2 cores | note |
|---|---|---|---|---|
| BGRA to NV12, 1080p to 1080p | 0.78 ms | 0.71 | 0.59 | AVX2 |
| 1440p to 1080p | 5.8 ms | 12.8 | 7.9 | scaling |
| 4K to 1080p | 6.5 ms | 14.1 | 8.5 | scaling |
| capture on WARP: frame copy, `Map` | 4.3 ms (live) | 5.2 (live) | 4.7 (live) | `Map` waits for the copy; 2.6 to 3 ms in later runs |
| encoder, effort 50 (now), rapid motion | 8-10 ms | 20-34 ms | 24-28 | |
| encoder, effort 50, scrolling | 6 ms | 10-18 | 11 | |
| encoder, effort 50, typing | 4-5 ms | 8-12 | 8 | |

The core is a fast one (Zen 4 with its second thread), so "2 threads of one core" is a much better computer than what the question is about; there was no slower processor to measure. The encoder is 85 to 95 % of the time at 1:1 size; the conversion matters only when the screen is scaled down (1440p, 4K), where it is a third of the frame budget on that one core. Processor time per frame, all stages, rapid motion: 31 to 38 ms at effort 50 and 18 to 23 ms at the default effort (scrolling 15 to 20 and typing 12 to 17 ms at effort 50). Setting `CODECAPI_AVEncNumWorkerThreads` (exists, accepted) to 1, 2 or 4 was never faster than the default (rapid motion on 2 cores: default 25 ms per frame, 2 threads 27, 4 threads 34, 1 thread 50) but it changes the bytes by -5 to -17 % (decoded quality not measured, reason not investigated). Memory: peak working set 108 MB and peak commit 160 MB in the offline runs, peak private 165 MB in every live run from 15 to 30 frames per second.

**Effort.** At QP 26, `AVEncCommonQualityVsSpeed` has two bands on this encoder: 0 to 33 give identical bytes and time, 50 and 66 give identical bytes and time (the same as section G). Effort 50 against 0, edge-SSIM / bytes / time per frame on one core with two threads (two back-to-back repetitions) and on one thread:

| scene | edge-SSIM 0 / 50 | bytes 0 to 50 | 2 threads, 0 to 50 | 1 thread, 0 to 50 |
|---|---|---|---|---|
| rapid motion | 0.9700 / 0.9715 | 1927619 to 1623436 (-16 %) | 12.7 to 20.5-21.2 ms | 17-19 to 31-35 ms |
| scrolling | 0.9933 / 0.9940 | 714718 to 323261 (-55 %) | 9.3-9.6 to 11.2-11.9 ms | 10.5-12.4 to 14.7-16.1 ms |
| typing | 0.9903 / 0.9910 | 79646 to 79547 (0 %) | 7.9-8.2 to 9.7-9.8 ms | 8.5-8.8 to 11.0-11.8 ms |

So the effort that makes files smaller costs 20 to 80 % more time per frame, most on fast motion, and gives the same or slightly better quality. The effort cannot be changed while an encoder runs (set on a running encoder, with and without a key frame: bytes and time unchanged).

**Where 1080p30 stops being real time** (live, `opr-bench play rapidmotion`, the recorder pinned with `LIVE_AFFINITY`, 20 s, 30 fps wanted, software path, effort 50):

| recorder on | pictures recorded | encoder per frame | pictures with a wrong or missing marker |
|---|---|---|---|
| all threads | 593 of 593 | 8.5 ms | 70 to 103 of 593 (the hardware path: 19) |
| 2 threads of one core | 594 of 596 (a run 20 minutes earlier, under heavier load: 417) | 22 ms | 24 to 42 |
| 1 thread | 448 of 593 (22 fps) | 35 ms | 175 |

The last column is the frame-marker count of `live.py` (a 30 Hz player seen by a 30 Hz recorder), not lost frames of the recorder: with all threads it is 70 to 103 although the recorder made 593 pictures at an even 33.4 ms (95th percentile 41 ms). Real time stops at about 1.2 of these cores for rapid motion with effort 50 (31 to 38 ms of processor time per frame at 30 fps, plus 4 to 6 ms for capture and conversion), at about 0.8 with the default effort, and at 0.6 to 0.8 for scrolling and typing. Slower machines scale linearly; no weaker processor was available, so the speed at which 1080p30 fails on a real old computer was not measured.

**Degrading.** At 1 thread the recorder kept an even pace (intervals 43.8 ms median, 52 at the 95th percentile, 65 at the maximum), the file was complete and its duration matched the scene (the slow-encoder test in `session.rs` also checks sound and duration); the live tool's private memory peak was the same 165 MB as at 30 fps and growth was 133 to 143 MB/min in every run, which is start-up and the same at all speeds; a run longer than 20 s was not made, so slow growth is not excluded.

**Change made.** `SoftMft` times its encode calls and, when the mean over one second of frames is more than three quarters of the frame interval, replaces the encoder once by one without the extra effort (new MFT, about 75 ms once; it starts with a key frame; SPS and PPS are byte-identical). Live, same machine and scene, effort 50 against the change: 1 thread 448 pictures (22 fps, 175 markers wrong) to 587 (29 fps, 50 wrong); 2 threads of one core 594 to 597 or 589 (that machine kept up either way, the switch fired in one of two runs and cut the encoder from 22 to 13.5 ms and the processor use from 127 % to 90 % of a core); 2 cores 487 (an hour earlier, heavier load) to 595. Cost where it fires: at a fixed QP the files are 19 % (rapid motion) to 121 % (scrolling) larger; in the live recording the bitrate rose 8 % (2700 to 2927 kbit/s, rapid motion), because the scheduler adapts the quantiser. It never fires on this machine with all threads (8.5 ms per frame). 2026-12-23: the limit is now half of the interval (docs/dev/research/cpu-only.md).

**Dirty regions** were not implemented. The conversion is 0.6 to 0.8 ms at 1:1, so there is nothing to save there; for a scaled screen (6 to 14 ms) the changed area is 92 % of the picture when scrolling, 100 % in fast motion and 3 % when typing (measured on the generated scenes), so the heavy scenes gain nothing. Mode 1 (`ReportAndRender`) reports true rectangles, but then the pool texture may hold only the changed parts (not checked), and the rectangles of every frame the loop skips would have to be merged. Not measured: Intel and NVIDIA CPUs without AVX2, the capture on WARP of a 1440p or 4K screen, power.

## Not verified
ROI rectangles / dirty-rect sample attributes actually fed to encoders; AVEncVideoEncodeFrameTypeQP effect; AMD/NVIDIA B-frames or HEVC; DD static-desktop timeout and cursor pixels; HDR/advanced-colour desktops (DD format would be FP16/R10G10B10A2); AAC at other bitrates' delay; iTunes-style players vs 0-delay result.
