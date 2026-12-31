# Draft upstream issue for Slint (not posted)

Prepared for the OPR owner to post, change or drop. Nothing here has been sent to the Slint project.

**Title:** Let applications turn off parley's `complex-scripts` (about 3 MB of segmentation data)

**Body:**

`i-slint-core` 1.19.1 depends on parley 0.12 with the `complex-scripts` feature always on
(`[target.'cfg(not(target_arch = "wasm32"))'.dependencies.parley]`, `features = ["bytemuck", "complex-scripts", ...]`).
That feature links ICU4X dictionaries and LSTM models for word breaking in Thai, Lao, Khmer and Burmese, and the
Chinese/Japanese dictionary. In our application (OPR, a desktop screen recorder built with Slint and the software
renderer) that data was about 3 MB of a 10.6 MB Windows executable.

Measured in OPR (one Windows 11 laptop, release build, same packaging): the Windows x64 zip went from 5.56 to
3.45 MiB with the feature off. We do this today with a `[patch.crates-io]` copy of parley 0.12.0 whose only change
is `complex-scripts = []` in its Cargo.toml.

What changes with the feature off (checked in OPR): Thai, Lao, Khmer and Burmese text wraps only at spaces;
Chinese and Japanese wrap between characters instead of between dictionary words, and word-by-word cursor movement
in Chinese and Japanese text fields is coarser. Korean, Indic scripts and Arabic wrap as before.

**Request:** a Cargo feature on `slint` (forwarded through `i-slint-core`), on by default, that controls
`parley/complex-scripts`, so size-sensitive applications can opt out without patching parley. A default-on feature
keeps today's behaviour for everyone else.

**Alternative:** if a feature is not wanted, documenting the size cost and the patch approach would also help.

Notes for the owner before posting:
- Check that the current Slint release still enables the feature unconditionally (it did in 1.19.1 and on master
  when last checked in docs/dev/BACKLOG.md section 1).
- The numbers above come from docs/dev/BACKLOG.md section 1 and CHANGELOG.md; re-measure if the build has changed.
