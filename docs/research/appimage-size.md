# AppImage size (x86_64)

Goal: below 5 MB without losing function or slowing start-up. **Not reached.** The one change made (512 KiB squashfs
blocks) gives 6,146,552 B. None of the combinations measured below got under 5,000,000 B (or 5 MiB, 5,242,880 B).

| Build | AppImage, B |
|---|---|
| v0.1.3 release | 9,292,280 |
| b0f204c release candidate | 6,453,752 |
| this change (same binary, repacked locally) | 6,146,552 |

## What is in it (b0f204c)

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

## Decision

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

## Next to try

- Nightly `-Z build-std` with `panic_immediate_abort` (drops std's backtrace symbolizer and panic formatting);
  needs rust-src, not installed here.
- A type-2 runtime built with xz support and without unused parts: 1M xz with BCJ is 5,409,272 B with today's
  runtime size, so a smaller binary would also be needed.
- Linking with lld and `--icf=all` while keeping the glibc 2.35 floor.
- A size profile for zbus/zvariant only, or vendoring Slint to drop image decoders, each measured on its own.
