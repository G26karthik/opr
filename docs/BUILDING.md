<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Building, packaging and tests

One `cargo build` makes the program; the rest of this page is for release files, tests and the two patched dependencies.

**On this page:** [Requirements](#requirements) · [Release files](#release-files) · [Tests](#tests) · [The patched parley](#the-patched-parley) · [The stand-in for resvg](#the-stand-in-for-resvg)

## Requirements

You need Rust 1.95 or later (`rustup`, edition 2024; the toolchain is pinned in `rust-toolchain.toml`).

| System | Also needed |
|---|---|
| Windows | the Visual Studio C++ build tools (MSVC) |
| macOS | the Xcode command line tools |
| Linux (Ubuntu 24.04; the PipeWire headers of 22.04 are too old) | `sudo apt-get install pkg-config clang libclang-dev libpipewire-0.3-dev libspa-0.2-dev libfontconfig1-dev libasound2-dev` |

```text
cargo build --release -p opr
```

The program is `target/release/opr` (`opr.exe` on Windows). Build outside OneDrive or another synced folder: sync
clients slow the build down.

On macOS make the bundle (below) and start that: the bare program records other programs without a bundle as silence.

## Release files

- Windows: `pwsh packaging/windows/make-zip.ps1 -Binary target\release\opr.exe -Version 1.2.0 -Arch x64 -OutDir dist`
- macOS: `sh packaging/macos/bundle.sh target/release/opr 1.2.0 arm64 dist`
- Linux: `APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage sh packaging/linux/build-appimage.sh target/release/opr 1.2.0 x86_64 dist`

The Linux AppImage explains which libraries it leaves to the system. Releases themselves: [Publishing](PUBLISHING.md).

## Tests

```text
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

On Linux, run the tests under a virtual X server: `xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace` (not in WSL as it is: WSLg
keeps `/tmp/.X11-unix` read-only, so the X11 tests fail to connect). Tests that decode a recording need `ffmpeg`. Some tests need
a live PipeWire source or a tone to play; they are skipped unless their environment variable is set (see the
test code). The GitHub workflows in `.github/workflows` run these checks on Windows, macOS and Linux.

## The patched parley

`vendor/parley` is crates.io parley with one line changed: its `complex-scripts` feature is empty, which leaves out
about 3 MB of Thai, Lao, Khmer and Burmese word-break data that Slint asks for (the cost: those scripts wrap only at
spaces; see the workspace `Cargo.toml`). Its tests are left out. CI fails if anything else differs from crates.io.
On each Slint or parley upgrade:

1. Look for `complex-scripts` in the new `i-slint-core` and `parley` manifests. If Slint can turn it off, delete
   `vendor/parley` and the `[patch.crates-io]` entry.
2. Otherwise copy the parley version `i-slint-core` now needs from `~/.cargo/registry/src/*/parley-<version>`,
   delete `src/tests`, `.cargo-ok`, `.cargo_vcs_info.json`, `Cargo.lock` and `Cargo.toml.orig`, and change only
   `complex-scripts = ["parley_engine/complex-scripts"]` to `complex-scripts = []` (keep the comment above it).
3. Run `cargo update -p parley`, `cargo deny check`, regenerate the licence list and compare the release program
   size with a stock build (about 3 MB smaller). `cargo tree -e features -i parley_engine` must not show
   `complex-scripts`.

## The stand-in for resvg

`vendor/resvg` is not a copy. Slint 1.19 links resvg 0.49 with a text shaper, a font database and decoders for JPEG, GIF and WebP, to
draw pictures inside SVG. OPR embeds three plain SVG pictures, so this crate offers the calls Slint makes and passes them to the
resvg 0.51 that draws the camera shapes (about 490 KB less in `opr.exe`). SVG `<text>` and `<image>` are not drawn.
When Slint moves to another resvg, cargo warns that the patch is not used: raise the version in `vendor/resvg/Cargo.toml` and write
down what Slint calls now, or delete the folder and its line in `[patch.crates-io]`. `cargo tree -i fontdb` must find nothing.

## Licences

To check licences and advisories, install `cargo-deny` and run `cargo deny check` (policy in `deny.toml`).
To regenerate the third-party licence list, install `cargo-about` 0.9.3 (with `--features cli`) and run
`cargo about generate -c packaging/about.toml -o THIRD-PARTY-LICENSES.md packaging/third-party.hbs`.
