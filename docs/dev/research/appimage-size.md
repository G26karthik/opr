# AppImage size (x86_64)

Goal: below 5 MB without losing function or slowing start-up. **Not reached: about 6.21 MB with the shipped 128K blocks.** Two
changes were made: 512 KiB squashfs blocks (first attempt, **taken back**: 0.26 MB of download for 4.4 MB of memory
and about 20 ms at every start) and opt-level "z" for the Linux release except the crates that record or draw (second
attempt, below). The sizes below are with 512K blocks unless said.

**Since 2027-01-02 the "z" setting is gone** and Linux is built with "s" like Windows and macOS: with a 4K screen at 200%,
dragging the recording area took 58 ms a picture with "z" and 26 ms with "s", for 270 KB more AppImage (123 KB more .tar.xz).
Measured on a GitHub runner with `crates/bench/scripts/ui_latency.py`: `crates/bench/results/ui_latency_linux.csv`.

| Build | AppImage, B | .tar.xz, B | Binary, B |
|---|---|---|---|
| v0.1.3 release | 9,292,280 | - | 18,732,264 |
| b0f204c release candidate (CI) | 6,453,752 | 4,311,760 | 14,050,024 |
| v1 f952ed6, 512K blocks (local) | 6,158,840 | 4,329,680 | 14,114,904 |
| **the same with opt-level "z"** | **5,949,944** | **4,198,596** | **13,339,096** |

## First attempt: what is in it (b0f204c)

- Type-2 runtime: 944,632 B (static, already stripped; about 9 KB of it is empty signature sections).
- squashfs: 5,509,120 B (zstd 19, 128 KiB blocks). Holds `opr` 14,050,024 B, THIRD-PARTY-LICENSES.md 610,253 B, the
  Apache and MIT licences, the icon (9,224 B), AppRun, desktop entry and AppStream file.
- Below 5,000,000 B the squashfs would have to be at most 4,055,368 B. The whole .tar.xz is 4,311,760 B.

## Binary

Built as CI does (`cargo zigbuild`, glibc 2.35, fat LTO, one codegen unit, `panic = "abort"`, stripped).

- Sections: .text 10.8 MB, .rodata 1.1 MB, .eh_frame + header 1.05 MB, .rela.dyn 0.6 MB, .data.rel.ro 0.45 MB.
- Symbols by crate (`nm --size-sort`, unstripped; generic code counts for the crate in the symbol name; MB):
  i_slint_core 0.97, core 0.73, zbus 0.67, opr 0.61, zune_jpeg 0.60, tiny_skia 0.57, std 0.54, opr_engine 0.42,
  zvariant 0.38, winit 0.36, harfrust 0.32, skrifa 0.31, accesskit_unix 0.31; 11.0 MB of symbols in all.
- Duplicate crates exist (tiny-skia 0.11 through winit's window decorations and 0.12 through resvg; calloop,
  smithay-client-toolkit, hashbrown). Removing them needs upstream or vendored changes.
- PNG, JPEG and WebP decoders come with Slint's `std` and resvg as Slint enables it; there is no feature to turn
  off from this repository. Dropping accessibility or window decorations would lose function.
- zig's linker rejects `--icf` and RELR (`-z pack-relative-relocs`); RELR also needs glibc 2.36.
- `panic = "abort"` is already set.

## Options measured

Same b0f204c binary unless said. Start time: exec of the AppImage (real FUSE mount) to its window being viewable,
under Xvfb in WSL, warm page cache, median; other work was running (load 2.5 to 6), so differences under about
20 ms are noise. "-" means not timed. The table's times were taken on a virtual display shared with another process
(an Xvfb already held :99). The deciding three were repeated on a private one (`unshare -Urmn`, `Xvfb -nolock`,
about 19 runs each): **128K 510 ms, 512K 532 ms, 1M 566 ms.**

| Packaging / binary | AppImage, B | Start, ms |
|---|---|---|
| zstd 19, 128K (b0f204c) | 6,453,752 | 516 to 589 (three runs) |
| zstd 22, 128K | 6,449,656 | - |
| zstd 19, 256K | 6,281,720 | 519 (rc in same run: 516) |
| **zstd 19, 512K (chosen)** | **6,146,552** | 520 (rc 516); 545 against 531 for a local 128K repack |
| zstd 19 or 22, 1M | 6,027,768 | 554 (rc 516); 632 (rc 589) |
| gzip 9, 128K / 1M | 7,072,248 / 6,986,232 | 624 / - |
| xz, xz+x86 BCJ, lzma, 1M | 5,409,272 to 5,622,264 | runtime cannot mount them |
| 1M, opt-level "z" for the size crates | 5,687,800 | - |
| 1M, "z", `-C force-unwind-tables=no` | 5,687,800 (no effect) | - |
| 1M, "z", .eh_frame removed with objcopy | 5,290,488 | - (never run) |

The "z" row with 128K blocks was 582 ms in one 9-run test (rc 588): no visible start-up change there.

## Decision (first attempt)

- 512 KiB blocks in `packaging/linux/build-appimage.sh`. The .tar.xz and release.yml are unchanged.
- opt-level "z" is not used: 340 KB, still far from the goal, and it would change the software renderer that draws
  the preview and timer while recording. That cost has not been measured.
- Removing unwind tables after linking is not used: unsupported surgery on a shipped binary.
- UPX or an AppRun that unpacks an xz binary: not used (writes to disk or memory on every start; even xz -9 of the
  unchanged binary, 4,280,160 B, plus the runtime is 5.2 MB).

## Risks and what was not checked

- 512K blocks: start-up measured between 6 ms faster and 22 ms (4%) slower than 128K across four runs; 256K
  (6,281,720 B) is the fallback if that matters. Each first touch reads and unpacks more. Cold-cache start on a slow disk was not measured (needs
  root to drop caches). Memory of the runtime's FUSE process was not measured.
- Packed with the local appimagetool (continuous build 296), not the pinned 1.9.1 CI uses; check the block size of
  the next CI artifact with `unsquashfs -s -o $(./X.AppImage --appimage-offset) X.AppImage`.
- aarch64: not measured. Same files and compressor, so a similar few-percent gain is expected.
- v0.1.3: size only; it was not rebuilt or timed.

## Second attempt (v1 f952ed6)

Built as the release workflow does (`cargo zigbuild`, glibc 2.35, Rust 1.99.1) in WSL; packaged with the local
appimagetool (continuous build 296) and the runtime of the b0f204c CI AppImage. AppImage sizes use 512K blocks
unless said. v0.1.3 and b0f204c are the published or CI files; their options were not rebuilt.

| Option (each against the row "v1") | Binary, B | AppImage 512K, B | AppImage 1M, B | Verdict |
|---|---|---|---|---|
| v1 | 14,114,904 | 6,158,840 | 6,027,768 | |
| `-C force-unwind-tables=no` | 14,114,904 | - | 6,027,768 | no effect |
| "z" for 63 crates: UI toolkit glue, D-Bus, settings, SVG parsing | 13,924,184 | 6,109,688 | 5,995,000 | small |
| "z" default; recording at 3, drawing at "s" | 13,349,592 | 5,954,040 | 5,831,160 | slows nothing drawn, but changes the webcam decoder |
| **the same with `image` at "s"** | **13,339,096** | **5,949,944** | **5,827,064** | **adopted** |
| the same with `opr` at "s" instead | 13,773,144 | 6,019,576 | 5,929,464 | rejected |

- Unwind tables: with fat LTO the flag changes nothing (.eh_frame 920,588 B both ways; a small test program had the
  same 402 FDEs with and without it, while without LTO it dropped 4 of 537). So a crash report loses nothing, and
  nothing is gained. `panic = "abort"` is unchanged.
- "z" adds unwind entries (less inlining): .eh_frame and its header grow from 1.06 to 1.35 MB.

Linker options, measured by re-running the link of the 63-crate "z" build (13,924,264 B with `rust-lld`):

| Option | Binary, B | Change in the 1M AppImage | Why not used |
|---|---|---|---|
| `--icf=safe` | 13,924,264 | none | rustc's objects carry no address-significance table |
| `--icf=all` | 13,774,504 | -61,440 | zig rejects `--icf`; needs our own linker call around zig's stubs; folded functions compare equal |
| `-O2` | 13,923,752 | not packed | 512 B; zig ignores it |
| `--gc-sections` | - | - | already on |
| `--hash-style=gnu` | 13,921,816 | not packed | 2 KB |
| `--pack-dyn-relocs=relr` | 13,318,256 | -40,960 | **crashes on glibc 2.35**: the file gets DT_RELR without requiring GLIBC_ABI_DT_RELR, so the release check of symbol versions would still pass |

Packaging:

- THIRD-PARTY-LICENSES.md: the template already prints each licence text once. Removing the whole file would save
  24,576 B, so there is nothing to gain.
- `mksquashfs -tailends`, `-no-exports -no-xattrs`, `-sort` and zstd level 22: no change in the file size.
- Block size, with the adopted settings (measured one build earlier, 4 KB larger):

| Blocks | AppImage, B | Resident memory of the runtime's FUSE process, MB (idle after start) |
|---|---|---|
| 128K | 6,212,088 | 11.3 |
| 256K | 6,068,728 | 13.5 |
| 512K (taken back; 128K ships) | 5,954,040 | 15.8 |
| 1M | 5,831,160 | 17.0 |

**The 512K blocks of the first attempt cost about 4.4 MB of memory while OPR runs**, for 0.26 MB of download. That
was not measured then. 1M stays unused for the same reason (1.2 MB more for 0.12 MB).

Start-up: AppImage started to window viewable on a private Xvfb, alternating, median ms. Load on the machine varied,
so differences under about 30 ms are noise.

| Run | v0.1.3 | b0f204c | v1 (512K) | "z" 512K | "z" 1M |
|---|---|---|---|---|---|
| 15 starts, `image` at "z" | 566 | 560 | 581 | 567 | 576 |
| 20 starts, `image` at "z" | - | 549 | 582 | 572 | 555 |
| 20 starts, adopted | 528 | 521 | 559 | 537 | - |

Drawing: `test-devices` builds (synthetic camera, 30 pictures a second in the home window), processor time of 20 s,
8 runs each, `image` still at "z":

| | camera moving, ms | idle, ms | start to viewable (bare binary), ms |
|---|---|---|---|
| v1 | 2,050 (1,770 to 2,220) | 20 | 264 |
| "z" | 1,805 (1,480 to 1,960) | 20 | 238 |

No slowdown visible. `cargo test --release -p opr` with "z": 71 passed; the 42 rendered pictures outside the recording
toolbar are byte-identical to a debug build's (the toolbar pictures differ between two runs of the same build).

Recording code. MJPEG webcam decoding, timed with a temporary hook in the release program (1280x720 synthetic JPEG,
1,000 pictures, 10 alternating runs): 4.19 ms a picture before, 4.27 ms after, single runs from 4.06 to 4.60, so no
difference seen. There is no Linux micro-benchmark for the rest, so compiled functions were compared instead. Against v1, `yuv` (colour conversion), `tiny-skia` and `pipewire` are instruction for instruction the
same; `pulseaudio` has the same function sizes; the webcam's main JPEG decode loop has 6,273 instructions against 6,344;
269 of 295 engine functions are identical (the others include start-up, recovery and portal set-up code); 72 of 112
`x11rb` functions differ, by inlining. H.264 and Opus encoders are system libraries.

**Trap:** generic code is compiled for whichever crate asks for it. With `image` at "z", the JPEG decoder that reads
MJPEG webcams was built differently (main loop 5,426 instructions against 6,344) although `zune-jpeg` is set to 3.
Check the hot functions, not only the profile table, after changing any opt-level. By the same effect the existing
`zune-jpeg = 3` override may not be what decides that decoder's code today; not checked.

Cargo.toml lists the drawing crates at "s", which is the default elsewhere: the Windows and macOS programs are built
from the same target settings as before (checked with the unit graph; only build-time host copies change). The
workflow sets `CARGO_PROFILE_RELEASE_OPT_LEVEL=z` for Linux only; a plain local `cargo build --release` does not.

### What the remaining 950 KB is made of

Runtime 944,632 B; licences and small files under 40 KB; the rest is the binary (13.3 MB, about 4.96 MB packed:
.text 9.8 MB, unwind tables 1.35 MB, .rodata 1.1 MB, relocations 0.6 MB). Not reachable from this repository's build
settings: std's backtrace and panic code (prebuilt), and the SVG and picture decoders Slint's winit backend turns on
(`usvg` 257 KB, `resvg` 87 KB, `image-webp` 76 KB, `ttf-parser` 68 KB of code; the Slint logo and window icon
need part of it).

Not checked: aarch64 (the same setting applies there, not built); start-up with a cold disk cache; recording on real
hardware with this build; CI's pinned appimagetool 1.9.1.

## Next to try

- Nightly `-Z build-std` with `panic_immediate_abort` (drops std's backtrace symbolizer and panic formatting);
  needs rust-src, not installed here.
- A type-2 runtime built with xz support and without unused parts.
- Vendoring `i-slint-core` to drop `resvg`'s text, raster-image and svgz features.
- An own linker step with `rust-lld --icf=all` around zig's glibc stubs (61 KB).
- Whether `image` at opt-level 3 makes the MJPEG webcam decoder faster.
