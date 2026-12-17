# Codec licensing for OPR (H.264 + AAC in MP4)

Not legal advice. Research notes from public pages, checked 2026-12-17. Get a lawyer's opinion before relying on any of this.
Items marked (unverified) come from background knowledge, not a page fetched in this session.

## 1. H.264 / AVC (Via LA, formerly MPEG LA)
- Fee schedule (PC software products): units 1-100,000 per year free (one legal entity per affiliated group); 100,001-5,000,000 at $0.20; above 5,000,000 at $0.10; enterprise cap $9.75M per year. https://www.via-la.com/licensing-2/avc-h-264/
- The thresholds count units shipped, not price. A product given away free is still a unit; the free tier is a volume allowance, not a "free software" exemption. (Reading of the schedule, not a quote.)
- End users may use licensed encoders/decoders without remuneration for personal use. Same page. Internet video free to viewers is not charged (Wikipedia, citing the 2010 announcement): https://en.wikipedia.org/wiki/Advanced_Video_Coding
- Via LA announced a new streaming scheme in Feb 2026 for new licensees (same Wikipedia page). Not about encoders, but terms are in flux; re-check.
- Patent expiry: no single date. Wikipedia notes a US pool patent granted in 2016 that runs "at least until November 2030". The licensor's Attachment 1 patent list (linked from the Via LA page) gives per-country dates; I did not pull it. EU/US full expiry is therefore not before about 2030 on current evidence.
- Practical reading: an OSS project distributing its own H.264 encoder binary under 100,000 units per year per entity pays nothing only if it takes a licence (the free tier still needs a licence agreement) (unverified); without one, it is unlicensed but under the threshold. Ask counsel.

## 2. Cisco OpenH264 binary offer
- Cisco pays the Via LA royalties for binaries it builds and hosts, "at no cost to you", under conditions: https://www.openh264.org/BINARY_LICENSE.txt
  - the binary is separately downloaded to the end user's device (not bundled with third-party software before download);
  - the end user can enable, disable or re-enable it;
  - the text "OpenH264 Video Codec provided by Cisco Systems, Inc." is shown where users control it;
  - the licence text is reproduced in the app's EULA / licence info.
- Building OpenH264 from source (what OPR did on Linux before the change in section 6) is BSD for copyright, but the patent royalties are then the builder's problem; Cisco's cover applies only to its own binaries. https://en.wikipedia.org/wiki/Advanced_Video_Coding
- Rust crate `openh264`: features are `source` (default, compiles bundled source) and `libloading` ("You'll need to provide Cisco's prebuilt library"). https://docs.rs/crate/openh264/latest/features and https://github.com/ralfbiedert/openh264-rs/blob/master/README.md
- The crate does NOT download the library. OPR fetches it from ciscobinary.openh264.org itself (plain HTTP works; the file is bz2), checks it against a pinned SHA-256, stores it in the user's data dir, and loads it with `OpenH264API::from_blob_path` (it also checks the hash against its own list of Cisco releases). A settings switch satisfies "user can disable".
- Notice that this keeps the Cisco cover only if the app does not bundle the binary in the release artifact.

## 3. AAC-LC
- Via LA AAC programme: no free-unit allowance; fees from the first unit, tiered $0.98 (units 1-500,000) down to $0.10; multichannel counts 1.5; one-time fee $15,000 ($1,000 for small entities). No fees for distributing AAC bitstreams. https://www.via-la.com/licensing-2/aac/
- The page warns that open-source/shareware implementations "may require patent licenses". Same page.
- Expiry: Wikipedia says the last baseline AAC patent expires in 2028 and the last covering extensions in 2031 (not split by country). https://en.wikipedia.org/wiki/Advanced_Audio_Coding
- Implication: the pure-Rust chelys-aac encoder avoids code licensing (copyright) but not patents. OS-provided AAC encoders (Media Foundation, Apple AudioToolbox) are covered by the OS vendor on Windows/macOS. On Linux, no OS AAC encoder exists, so AAC is the bigger open exposure than H.264 for the Linux build.

## 4. Alternative: AV1 + Opus in MP4
- AV1 patent licence: AOMedia Patent License 1.0, royalty-free, irrevocable, with defensive termination. https://aomedia.org/license/patent-license/
- Third-party claims exist: Sisvel formed an AV1 pool (2019/2020); EU antitrust probe closed May 2023 with no action. https://en.wikipedia.org/wiki/AV1 So "royalty-free" is not "no one asserts".
- Opus is royalty-free (IETF RFC 6716, licences from Xiph/Broadcom/Microsoft) (unverified). Opus in MP4 is standardised, but player support is weaker than AAC (unverified).
- Hardware AV1 encode: AMD RDNA 3+, NVIDIA RTX 40+, Intel Arc / Xe2+. Apple: decode only (A17 Pro, M3+), no encode listed. https://en.wikipedia.org/wiki/AV1 So no hardware path on macOS or older GPUs.
- Software speed: rav1e has speeds 0-10 "exhaustive to near real-time", no real-time numbers published. https://github.com/xiph/rav1e/blob/master/README.md SVT-AV1 real-time presets on cheap CPUs: not verified (its GitLab docs page was archived). Needs a benchmark on target machines before committing.
- Playback: browsers Firefox 67+ / Chrome 70+ (Wikipedia). Windows: AV1 Video Extension built in since 11 22H2; older needs Store add-on. macOS: hardware decode only on M3/A17 Pro and later; QuickTime support not confirmed. WhatsApp/Discord: not verified (Discord help page returned 403). Assume that H.264/AAC MP4 plays everywhere and AV1/Opus does not.

## 5. What others do
- Firefox downloads OpenH264 from Cisco at run time (Gecko Media Plugin), user-disableable (unverified; Mozilla wiki blocked the fetch).
- OBS: official Linux builds are Flatpak and Ubuntu (https://github.com/obsproject/obs-studio/wiki/Install-Instructions). Codec specifics not verified here. OBS uses x264 (GPL), NVENC/VA-API and FFmpeg's native AAC; it ships no patent licence and leaves patent compliance to users (unverified).
- Flatpak/Freedesktop runtimes offer an OpenH264 extension fed from Cisco's binary (unverified). Fedora ships Cisco's binary via a separate repo (unverified).
- FFmpeg's legal page: patent compliance is the user's responsibility. (Per Wikipedia AAC page.) Fedora enabled FFmpeg's native AAC in Jan 2023 (same page).
- Kdenlive, GNOME/KDE recorders: not checked; they generally use system GStreamer/FFmpeg and so push licensing to the distro (unverified).

## Options for the owner
| Option | Cost / risk | Effort | Compat |
|---|---|---|---|
| A. Keep source-built OpenH264 + chelys-aac on Linux | Unlicensed patent exposure for AAC (no free tier) and H.264 (below 100k units, no Cisco cover); most OSS ships this | none | best |
| B. Linux: runtime-download Cisco OpenH264 (libloading) + user toggle; hardware encoders from system | H.264 covered by Cisco; AAC still open | medium (downloader, UI, notice) | best |
| B2. As B, but Linux audio without an AAC encoder of our own (system libopus, loaded at run time) | removes the AAC exposure from OPR's binary | medium | good (Opus in MP4: weaker than AAC for sharing) |
| C. Linux default AV1 + Opus (MP4 or WebM) | royalty-free, AOM licence; Sisvel claims exist | high (speed on cheap CPUs unproven) | weaker (older Mac, social uploads unverified) |
| D. Take a Via LA licence | free tier for H.264 volume; AAC $1,000 + per-unit | paperwork | n/a |

Suggested path (judgement, not measured): B now, keep Windows/macOS on OS encoders, and ask counsel about AAC on Linux; benchmark AV1 as an optional output.

## 6. What the Linux build ships now (B2, implemented 2026-12-17)
- No H.264 or AAC encoder is compiled into the binary. `openh264` uses `libloading`; `chelys-aac` is gone.
- Video order: VA-API, NVENC (both from the system driver), then OpenH264 loaded at run time. Library: a system `libopenh264.so.8` if its version matches, else Cisco's v2.7.0 download (`libopenh264-2.7.0-linux64.8.so.bz2`, arm64 `libopenh264-2.7.0-linux-arm64.8.so.bz2`) that OPR fetches only after the user presses Download, over plain HTTP, with the bz2 and the unpacked file both checked against pinned SHA-256 values. It is stored in `~/.local/share/opr` and a marker file there turns it off (Settings, "Use the downloaded encoder"). The binary is separate from OPR and not combined with other software.
- Verified conditions of Cisco's licence (https://www.openh264.org/BINARY_LICENSE.txt, read 2026-12-17): separate download to the end user's device; the user can control it; where users control it the text "OpenH264 Video Codec provided by Cisco Systems, Inc." is displayed; all of the licence text is reproduced where licensing information is shown (Settings, and `crates/engine/src/platform/BINARY_LICENSE.txt`). Cisco pays royalties only for its own binary. The licence also carries the AVC/H.264 Patent Portfolio notice (personal, non-commercial use by a consumer; other use may need a licence from Via LA), so a distro `libopenh264` (built from source) gets no Cisco cover; OPR uses it only when asked to by the system, never ships it.
- No encoder found: the start fails with a clear message and the app offers the download (no file is written).
- Audio: Opus through the system `libopus.so.0` loaded at run time, 20 ms packets in an `Opus` sample entry with a `dOps` box. Without libopus the recording has video only and says so. Opus is royalty-free (RFC 6716); the sharing caveat in section 4 stands (WhatsApp and some upload sites are doubtful; mainstream players and browsers play it).
- Measured 2026-12-17 on files OPR wrote (H.264 + Opus MP4, 1280x720, 8.6 s; and 4 s clips): Windows 11 Media Foundation decodes both streams (8.61 s of audio, 183 frames); Edge plays it to the end (duration 8.596 s, 73 799 audio bytes decoded, 183 frames, no error); macOS 26.7 AVFoundation (GitHub runner) reads the Opus track to PCM (1.54 MB, 4.01 s) and the video; ffmpeg/ffprobe agree. Not measured: Firefox (not installed), Safari/QuickTime playback (the runner has no audio device; the control AAC file behaved the same), macOS and Windows older than the ones above, and every upload site (X, LinkedIn, WhatsApp, Slack, Discord, Teams need accounts or are not reachable by a script). Published guidance read: YouTube's help page lists "AAC-LC or Opus"; Microsoft's Microsoft 365 playback page lists Opus but does not say Opus in MP4; X, LinkedIn and WhatsApp guides (third-party, no official page reachable) name only H.264 + AAC; Slack and Discord have no official page we could read.
- Optional system AAC (libavcodec or GStreamer loaded at run time) is not implemented: no player or site failed in the tests, so there is no measured gain to set against the licensing question (AAC has no free Via LA tier; a distro's libavcodec carries no OPR-side cover) and the extra code. Revisit if a real upload target is shown to reject Opus in MP4; the plan then is `avcodec_open2` with an options dictionary on the `aac` encoder, used only when the library is present, Opus otherwise.
- Distros: Ubuntu 22.04 and 24.04 package `libopenh264` as soname 7 (2.4.1), which OPR does not use (it needs .8, version 2.6 or newer), so there it offers Cisco's download; Debian 13 and Fedora package soname 8 and are used directly (tested with Debian's 2.6.0 build).
- Not covered: the AVC patent notice for what users record and distribute is theirs; the owner's decision on option D (a Via LA licence) is unchanged.
