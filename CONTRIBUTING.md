# Contributing

Thanks for helping. Bug reports with a recording's settings and your system are as useful as code.

## Branches

- `main` is what releases are cut from. It changes only by pull request from `dev`.
- `dev` is where work lands. Open pull requests against `dev`.
- Branches for a single change are deleted when their pull request merges.

## Before you push

```sh
python tools/check.py --install   # once: runs the checks below before every push from this checkout
python tools/check.py             # what your change affects, in seconds to about two minutes
python tools/check.py --full      # everything your computer can tell, with the tests
```

GitHub runs the same checks, on Windows, macOS and Linux. The table in [AGENTS.md](AGENTS.md) says what is checked where. Needed: Python 3.11, and for the part you change Rust or
Node 22 with Chrome and ffmpeg. The tests need Xvfb on Linux; those that open a real microphone, camera or screen run only on GitHub, or with `OPR_TEST_DEVICES=1`. Everywhere else the engine refuses them (`crates/engine/src/platform/guard.rs`).

The Rust version is pinned in `rust-toolchain.toml`; rustup installs it on first build.
Building needs the platform packages listed in [docs/BUILDING.md](docs/BUILDING.md) (Linux: PipeWire, ALSA, fontconfig headers).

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
- `docs/`: for users and contributors ([map](docs/README.md)); work logs, design and research notes are in `docs/dev/`.

## Releases

See [docs/PUBLISHING.md](docs/PUBLISHING.md). A version tag builds every download into a draft release;
a maintainer publishes it by hand.
