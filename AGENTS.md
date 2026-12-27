# Working on OPR

For coding agents and for people. What OPR is and how it is built: [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Rules for contributions: [CONTRIBUTING.md](CONTRIBUTING.md).

## The one command

```sh
python tools/check.py             # before every push: what your change affects, in seconds to about two minutes
python tools/check.py --full      # before a release candidate or a large merge: everything this computer can tell
python tools/check.py --install   # once per checkout: the first one then runs before every push
```

It finds out from the changed files what to check (`--list` shows it), and GitHub Actions runs the same checks from the same file. A failure prints its reason; the whole
output is in `target/check/`.

## How work goes

1. Read the code your change touches, and its callers. Know which parts it affects: `python tools/check.py --list`.
2. Make the whole change, with a test that fails without it when it mends a fault.
3. Run the checks here and mend what they find, before anything is pushed. **GitHub Actions is not the place to find out whether code works.**
4. Group what belongs together into one commit. No series of "fix CI" commits: amend before the first push.
5. Push when it is ready to be judged on other systems. Wait for the run and read it.
6. When something fails there: read the log and download the recordings before touching code. A second run of the same commit is evidence, not a repair. A test that fails now and
   then is a fault, in the program more often than in the test, until its cause is known.
7. Only what this computer cannot show, such as another system or a missing graphics card, may take several pushes. Say so in the commit.

Never `[skip ci]`: what a change does not touch is left out already. Never `--no-verify` for a failure you have not understood.

## Tests

- Wait for what the program reports, never for a fixed time. Compare with the recording's own clock, not with the wall.
- Judge what a user gets: the decoded recording, the page that received the file, the unpacked download.
- Keep right and fast apart. A slow computer may drop pictures; it may not show a hidden camera or lose a recording.
- A failure explains itself: print what was seen beside what was expected.
- To try a slow computer: few processor threads and no graphics card (`FLAGS="--disable-gpu --disable-accelerated-video-encode"` for the extension).
- **Some engine tests open the real microphone, camera or screen.** `tools/check.py` leaves them out on a personal computer. Don't run `cargo test` for the engine by hand there.

## Never without the owner's word

Merging into `main`, tags, releases, the website, stores, spending money, changing branch protection or secrets. A published tag is never moved and a published file never replaced.
Commits carry the no-reply address of the repository and no line about the tool that helped to write them.

## Where things are checked

| Change in | Quick | With `--full` | On GitHub |
|---|---|---|---|
| `crates/`, `vendor/`, `Cargo.*` | format, clippy | tests, benchmark crate, licences | clippy and tests on Windows, macOS, Linux |
| `extension/` | syntax, rights against the store text, unit tests, package, two cases in a real browser | all browser cases | the same package in browsers on Windows, macOS, Linux |
| `site/` | builds, its links, its downloads | | the same |
| `packaging/`, `.github/`, scripts | parse, versions agree, actionlint, pinned actions | | the same |
| `*.md`, `docs/` | links | | the same |
| `tools/check.py`, `ci.yml`, or a file nobody knows | everything above | everything above | everything |
