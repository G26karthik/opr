# Publishing OPR: checks, codec terms and the public beta

Status on 2026-12-15: working-tree checks done by reading and searching the tree. History and
artifact checks still need a shell (commands below). Nothing is published, and nothing may be
published, without the owner's approval (docs/PROGRESS.md).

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
| Windows x64 / ARM64 | Media Foundation (OS) | No | Yes |
| macOS x64 / ARM64 | VideoToolbox (OS) | No | Yes |
| Linux x86_64 / ARM64 | VA-API or NVENC (system driver) when present; else OpenH264, built from source into the binary | Yes (BSD-2-Clause code; H.264 patent pool terms for distributing an encoder are the open question) | Withhold until decided |

OpenH264's BSD licence covers the code, not the AVC patent licences. Cisco's binary-module
arrangement covers Cisco's own binaries, not a from-source build. Options, in order of preference:

1. Linux hardware encoding first: done 2026-12-17 (VA-API, then NVENC, both loaded at run time from the
   system driver). The bundled OpenH264 remains the fallback, so the binary still ships an encoder.
2. A Linux build without bundled OpenH264 that loads Cisco's published library at run time when
   the user has it, and otherwise records no video encoder (unusable) — only if option 1 leaves
   too many machines out.
3. Distribute the from-source OpenH264 build only after a deliberate patent decision by the owner.

AAC on Linux is chelys-aac (pure Rust, MIT). The same patent question formally applies to AAC
encoders; every OS build uses the OS AAC encoder except Linux. Note it in the same decision.

Pool terms, Cisco's binary conditions and the options (A–D) are in docs/research/codec-licensing.md.

Linux binaries need glibc 2.35+ (Ubuntu 22.04, Debian 12) and the system's libpipewire-0.3,
libfontconfig1 and libasound2: docs/research/linux-glibc.md.

## 5. Beta mechanics (already in place)

- `.github/workflows/release.yml`: a version tag builds all six downloads, generates SHA256SUMS,
  and creates a **draft** release. Started by hand it builds files only and publishes nothing.
- Draft notes already state the builds are unsigned and point at SHA256SUMS. The README documents
  the Windows and macOS first-launch steps for unsigned builds.
- To publish the beta: owner reviews the draft, removes any withheld Linux files (section 4),
  then publishes by hand. No workflow change needed for the first beta; if Linux files must be
  excluded routinely, drop them from the draft by hand rather than editing the workflow.

## 6. Remaining before public

1. Done 2026-12-15: history secrets scan and large-blob scan (sections 1–2).
2. Owner decision on Linux codec distribution (section 4).
3. `cargo deny check` and a full CI run on the exact commit to be tagged.
4. GitHub repository settings: no secrets, branch protection unchanged, draft release reviewed.
5. The user-facing checklist and bug-report text: docs/USER-TESTS.md.
