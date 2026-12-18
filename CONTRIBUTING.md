# Contributing

Thanks for helping. Bug reports with a recording's settings and your system are as useful as code.

## Branches

- `main` is what releases are cut from. It changes only by pull request from `dev`.
- `dev` is where work lands. Open pull requests against `dev`.
- Branches for a single change are deleted when their pull request merges.

## Before you push

```sh
git config core.hooksPath .githooks   # once: runs fmt and clippy before every push
cargo test --workspace                 # the suite CI runs; Linux needs Xvfb for the X11 tests
```

The Rust version is pinned in `rust-toolchain.toml`; rustup installs it on first build.
Building needs the platform packages listed in the README (Linux: PipeWire, ALSA, fontconfig headers).

## What a good change looks like

- One change per pull request, with a test that fails without it when it fixes a bug.
- No new dependency for something a few lines or the platform already does. `cargo deny check`
  must pass (licences and advisories, `deny.toml`).
- Numbers in docs or the README come from a measurement you can name: machine, build, scene.
  Say when something was measured in a virtual machine or simulated.
- Code comments say why, not what.

## Layout

- `crates/engine`: capture, encoding, MP4 writing, per platform under `src/platform`.
- `crates/app`: the Slint interface (`ui/*.slint`) and the glue to the engine.
- `crates/bench`: measurement tools, outside the workspace with its own lock file.
- `docs/`: architecture, benchmarks, design and research notes.

## Releases

See [docs/PUBLISHING.md](docs/PUBLISHING.md). A version tag builds every download into a draft release;
a maintainer publishes it by hand.
