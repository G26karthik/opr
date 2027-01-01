# Architecture and deletion audit (2026-12-23)

Read-only review of v1 (= release candidate b0f204c plus docs); nothing built or run. Load assumed: one person, recordings
up to hours, device changes during a recording.

## Must fix
1. A new recording forgets one that still needs repair: crates/app/src/app/record.rs overwrites the single crash marker.
   After a failed stop (the app promises a repair at the next start), a failed startup repair, or during a repair,
   recording again replaces and later clears the marker; the earlier file is never repaired.

## Should fix
2. A failed final write loses the reason and the file list (session.rs: previous.and(current)?): the camera file, the
   other parts and the earlier warning are dropped from the result.
3. Recovered audio devices still look lost (no unwarn after reopen); system audio, the audio encoder, video restart and
   the pointer log share one warning topic, so a later warning can hide "the audio encoder failed".
4. Linux and macOS allow two copies of the app, sharing settings and the marker (platform/portable.rs).
5. The screen and camera-file pacing loops in session.rs are near-copies that must change together.

## Nice to have
6. The camera noise filter (camera/denoise.rs, examples/denoise.rs) cannot be turned on in the app; kept until a real
   webcam is measured.
7. Two finished hardware probes (platform/windows/video/offline/ltr.rs, roi.rs; about 530 lines) duplicate what
   docs/dev/research records. (Removed since: see
   docs/dev/research/compression.md and git history at b0f204c.)
8. Recovery truncates at the first bad fragment (mp4/recover.rs): one damaged header mid-file deletes the rest.
9. settings.json (which holds the marker) is written and renamed without sync_all.
10. Most Windows unsafe blocks state no invariant (preview.rs, shell.rs, compose.rs, capture.rs, device.rs).

Verdict: the engine is sound (bounded queues, files never overwritten, failure paths tested); the app's crash-repair
bookkeeping is the weak point. Lean: about -900 lines possible (items 6 and 7).
Not checked: Linux and macOS platform code beyond cameras and single instance; Windows capture, compose and encode in
depth; most of camera.rs, soft.rs, color.rs, mp4/{trim,sps,boxes,av1}.rs; the Slint UI; packaging.
