# Publishing OPR: checks, codec terms and releases

Status since its publication: 1.2.1 (tag `v1.2.1`) is the latest stable release, with eight files: Windows zips, macOS disk images, Linux
AppImages and Linux `.tar.xz` archives. The stable ones before it are 1.2.0, 1.1.1, 1.1.0 and 1.0.0. Published before it, as pre-releases: v0.1.0 (Windows and macOS only) and v0.1.2 (the first
with Linux files; owner decision, section 4). Never published: v0.1.1 (draft deleted 2026-12-19, tag kept), v0.1.3 (stays an
unpublished draft) and 0.1.4 (skipped, no tag).

## Direction (owner, 2026-12-14)

- Make the repository public after a check of secrets, history, artifacts and licences.
- Publish an unsigned public beta with checksums.
- Withhold binaries whose codec terms are unclear.
- No purchases, no charges. Code signing and an Apple developer certificate stay undecided.

## 1. Secrets

Done for the working tree (2026-12-15): searched for API keys, tokens, passwords, private-key
headers and known token shapes (`ghp_`, `AKIA`, `sk-`, `BEGIN ... PRIVATE KEY`). No hits outside
prose ("Enter your password" in the README) and the OBS bench script's empty localhost password.

History scan done 2026-12-15: 136 commits across all refs, no matches for token/key patterns in
any revision, no sensitive filenames tracked, and no blob larger than 500 KB anywhere in history
(recordings and binaries were never committed). GitHub side checked 2026-12-15: zero Actions
secrets, no releases exist. Remaining: glance at stored workflow artifacts before going public.

## 2. Artifacts in the tree

`.gitignore` already excludes `/target`, `/dist`, `/bench-out`, recordings (`*.mp4`, `*.h264`,
`*.yuv`, `*.m4a`) and the generated `THIRD-PARTY-LICENSES.md`. Verified 2026-12-15: the history
scan above found no blob over 500 KB, so no recordings or binaries were ever committed.

## 3. Licences

- OPR itself: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE` in the root).
- Dependencies are policed by `deny.toml` (`cargo deny check`): permissive licences only, plus
  MPL-2.0 (option-ext, unmodified) and the Slint royalty-free licence, which requires the
  AboutSlint widget in the application. Unknown registries and git sources are denied.
- The release workflow generates `THIRD-PARTY-LICENSES.md` with cargo-about and bundles it in
  every download. That file is a build artifact, not committed.

## 4. Codec terms per binary (the withholding decision)

The engine uses only encoders it does not ship, except on Linux:

| Download | H.264 encoder | Ships codec code? | Beta? |
|---|---|---|---|
| Windows x64 / ARM64 | Media Foundation (OS); NVENC (system driver) as a fallback | No | Yes |
| macOS x64 / ARM64 | VideoToolbox (OS) | No | Yes |
| Linux x86_64 / ARM64 | VA-API or NVENC (system driver) when present; else OpenH264 loaded at run time (system library, or Cisco's binary downloaded by the user's choice) | No (no H.264 or AAC encoder in the binary) | Yes, from v0.1.2 |

Linux audio is Opus through the system libopus (no AAC encoder). Cisco's binary is downloaded by OPR only after the
user agrees, checked against a pinned SHA-256, and can be turned off in Settings; the notice "OpenH264 Video Codec
provided by Cisco Systems, Inc." and Cisco's licence text are shown there (verified terms:
docs/dev/research/codec-licensing.md section 6). Cisco's cover is for its own binary only, so the Linux download
no longer needs withholding for encoder code; what remains is the owner's view on the AVC patent notice for
the downloaded binary and the Opus-in-MP4 sharing caveat (README, docs/KNOWN-LIMITATIONS.md).

Pool terms, Cisco's binary conditions and the options (A–D) are in docs/dev/research/codec-licensing.md.

Linux binaries need glibc 2.35+ (Ubuntu 22.04, Debian 12) and the system's libpipewire-0.3,
libfontconfig1 and libasound2: docs/dev/research/linux-glibc.md.

## 5. Beta mechanics (already in place)

- `.github/workflows/release.yml`: a version tag builds all eight downloads, generates SHA256SUMS,
  and creates a **draft** release. Started by hand it builds files only and publishes nothing.
- Draft notes already state the builds are unsigned and point at SHA256SUMS. The README documents
  the Windows and macOS first-launch steps for unsigned builds.
- To publish: owner reviews the draft, then publishes by hand. Since v0.1.2 the workflow uploads the
  Linux AppImages with the other files.

## 6. Releasing and rolling back

1. Merge `dev` into `main` by pull request once CI is green on it.
2. Weaknesses that were accepted for an earlier release (`security-exceptions.toml`) are not accepted for this one: repair them, or the owner decides again. The checks below refuse otherwise.
   Set the version in `Cargo.toml`, add it to `CHANGELOG.md` and to `DESCRIBES` in `site/build.py`, and run `python tools/check.py --full` on it. On `main`,
   `python tools/check.py --release vX.Y.Z` says whether this commit may get the tag; the workflow asks the same before it builds anything. Tag it and push the tag.
   The release workflow runs CI again on the tag, builds eight downloads and opens a draft.
3. The release workflow has started each of the eight files on a hosted computer of its own kind, recorded with it and decoded the recording before
   it made the draft, and has compared the draft's files with SHA256SUMS. Look at the pictures it kept (`tried-*`): a green job alone is not proof.
   Compare the Windows program with the one that was tested by hand: two builds of the same source differ only in the time and number of the build.
   Started by hand with the number of an earlier run (`gh workflow run release.yml -f run=<number>`), the workflow tries that run's files again.
4. Put the release notes into the draft and prepare its website: `sh site/publish.sh --draft <day>` builds it into the branch `gh-pages-next`.
   Then `publish.yml` publishes both (Actions, Publish, Run workflow, with the tag), and compares what everybody gets with the draft. Without the tick it only rehearses: do that first.
   It works once per prepared website, so it can't publish again what was rolled back. "Draft" as the first word of the notes stops it.
   Publish a security advisory right after, not before. Then point the download links in `README.md` at the new files, and draw the buttons again with their sizes (`docs/dev/media.py`).

   Afterwards `python tools/check.py --live` compares the published files with their checksums and follows every link of the website.
   Which commit and which run made a file: `gh attestation verify <file> -R G26karthik/opr` (from the release after 1.2.0 on), and the summary of the release run.

5. The website alone, after a correction or a rollback: `sh site/publish.sh`. It makes the built pages the only commit
   of the branch `gh-pages`, which GitHub Pages serves. It is one commit on purpose: it holds the films, a few MB each build.

Rollback: turn the bad release back into a draft (`gh release edit vX.Y.Z --draft`), which hides it, make the previous one the
latest (`gh release edit vA.B.C --latest`) and publish the website again (step 5): it then gives out the previous one and says so. Keep the tag. Fix on `dev` and release the next patch
version. Never move or delete a published tag.

## 7. Remaining before public

1. Done 2026-12-15: history secrets scan and large-blob scan (sections 1–2).
2. Done 2026-12-17: owner decision on Linux codec distribution (section 4): publish from v0.1.2 (v0.1.1 stayed a draft; the draft was deleted 2026-12-19, its tag kept).
3. `cargo deny check` and a full CI run on the exact commit to be tagged.
4. GitHub repository settings: no secrets; `main` takes pull requests only, with the CI checks required; `dev` cannot be force-pushed or deleted; merged branches are deleted automatically.
5. The user-facing checklist and bug-report text: docs/USER-TESTS.md.
