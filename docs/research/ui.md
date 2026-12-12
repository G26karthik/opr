# UI toolkit decision (measured 2026-12-12)

**Recommendation: Slint 1.19.1 (winit backend, software renderer by default). Runner-up: egui/eframe 0.38 (glow).**
Same 420x300 window (3 source buttons, combo, 2 toggles, red Record button, status) built 5 ways in `scratchpad/uitoolkit`.
Release: `opt-level="s"`, fat LTO, cgu=1, panic=abort, strip, `+crt-static`, Rust 1.99.1 MSVC. Machine: Ryzen 9 8945HS, Radeon 780M, 125% scale, other agents loading CPU (35-87%).

## Measurements (Windows 11 26300)
Start = launcher's CreateProcess to first frame whose Record button pixels (229,57,53) are on screen (BitBlt poll, toolkit-neutral).
Warm = median of 12 (min-max). First = first launch after build (proxy for cold; true reboot-cold not measured). Idle = 5 s after first paint, n=2.

| | egui glow | egui wgpu (dx12*) | Slint software | Slint femtovg/GL | egui software** |
|---|---|---|---|---|---|
| exe MB (s / 3 / z) | 4.37 / 5.49 / 4.03 | 7.58 | 8.62 / 10.18 / 7.98 | 8.65 | 3.76 / 4.14 / - |
| start warm ms | 387 (377-432) | 1712 (1652-1916) | **176 (170-182)** | 678 (661-808) | 157 (150-165) |
| start first ms | 923 | 2766 | 187 | 1917 | 161 |
| private WS MB | 68.4 | 244 | **6.1** | 83.3 | 6.3 |
| working set / commit MB | 87 / 91 | 280 / 456 | 22 / 4.2 | 103 / 105 | 19 / 5.8 |
| minimised WS/commit | same | same | same | same | same |
| idle CPU, threads | 0.00%, 16 | 0.00%, 52 | 0.00%, 10 | 0.00%, 26 | 0.00%, 8 |
| crates (win target) | 141 | 182 | 321 | 332 | 73 |
| clean build, 5 at once (deps, then final crate + LTO) | 4m39 + 1m36 | 5m03 + 2m38 | 5m04 + 2m21 | 5m02 + 2m20 | 4m34 + 1m54 |
| clean build, one at a time (CPU 87-100% busy from other agents: inflated) | 5m36 | 13m22 | 11m19 | 14m33 | 11m53 |

\* Default eframe wgpu (all backends) **crashes at startup, 0xC0000005, here** (3/3, also without crt-static). Works only with one of `WGPU_BACKEND=dx12|vulkan|gl`, dx12+gl, vulkan+dx12; crashes with vulkan+gl. Cause not isolated. Rejected: 1.7 s start, 244 MB.
\** egui_software_backend 0.0.3 (Mar 2026, 3 releases, ~12k downloads) is pinned to egui 0.34 (eframe is 0.38), so it is a separate egui 0.34 build. Not eframe.
Minimised: RAM unchanged (no trim), CPU 0 except one wgpu sample (21%, n=1 of 3). Idle 0.00% means below psutil resolution over 5 s. GPU memory not measured.
Opt-level: s/3/z startup differences are inside noise (interleaved 9 rounds under load: glow 789/711/773 ms, Slint 277/256/294, egui-sw 291/270 for s/3/z). Use "s" or "z": smaller, no measured loss.
Where start time goes (in-process marks): glow main to GL-context-ready 245 ms, wgpu 1.56 s, Slint object created at +10 ms of 176 ms total.
Crate count = `cargo tree` unique lines for the Windows target incl. build and proc-macro deps (-1 for root).

## Checks on the top candidates (Slint software, egui glow, plus egui-sw where cheap)
- **No GL.** eframe glow with `HardwareAcceleration::Off` panics: "failed to find a matching configuration for creating glutin config" (eframe-0.38.0 glow_integration.rs:1266). egui_glow also errors "requires opengl 2.0+" on old GL (field reports, e.g. therealaleph/MasterHttpRelayVPN-RUST#426). Real GDI-generic OpenGL 1.1 not reproduced (no VM; Win11 Home has no Sandbox/Hyper-V): **unverified**. GL builds import opengl32.dll statically (a corrupt copy beside the exe kills them, 0xC000012F); Slint-sw and egui-sw ignore it and start normally (254/265 ms). Slint source tries femtovg then software if both are compiled in (`try_create_window_with_fallback_renderer`), fallback not exercised. Slint renderer can be forced with `SLINT_BACKEND=winit-software`.
- **Second window** (borderless, transparent, always-on-top, 300x160 over the main window): works in both. Screenshot shows alpha-blended rounded shape, `WS_EX_TOPMOST` set. egui: `ViewportBuilder::with_decorations(false).with_transparent(true).with_always_on_top()` + `clear_color` zero; a faint outline around the overlay was visible. Slint: `no-frame`, `always-on-top`, `background: transparent`; clean edges.
- **Raw HWND / SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE=0x11)**: works on main and overlay windows in both (read back 0x11 from another process; windows vanish from BitBlt capture). egui: root window via `eframe::Frame: HasWindowHandle`; extra viewports expose no handle, I found it by `FindWindowW(title)` (hack). Slint: `window().window_handle()` per window (feature `raw-window-handle-06`), clean.
- **High DPI** (125%): both per-monitor-aware via winit; outer 543x422 = 420x300 logical + frame, sharp text. Mixed-DPI multi-monitor: **unverified** (one display).
- **Accessibility** (UIA tree dumped with `uiautomation`): egui (AccessKit, default feature) exposes Buttons, ComboBox, labels; my painted toggles unnamed. Slint exposes Buttons, ComboBox, Switches with names; my custom Record rectangle was only Text (needs `accessible-role: button`). egui-sw: empty tree (accesskit not enabled in that crate set; untested if it can be).
- **Text/theme.** Slint renders with system fonts (looks like Segoe UI, real bold) and ships Fluent dark widgets (Win11 look) out of the box. egui `default_fonts` are Ubuntu-Light/Hack, no bold (`strong()` only recolours) unless fonts are loaded; looks like a dev tool until styled; full control via Visuals/Style, I needed ~10 lines for a switch. Slint theming = DSL properties; only `fluent-dark` tried.
- **tray-icon 0.28.0 + global-hotkey 0.11.0** work on both event loops (created inside eframe's creator closure / before `run`). Ctrl+Alt+F9 injected with keybd_event: Pressed and Released handlers fired. Tray: synthetic click message posted to tray-icon's window fired `TrayIconEvent::Click` (real shell click not simulated; icon sat in overflow). Size cost +45.6 KB (egui 4,374,528 to 4,420,096) and +42.0 KB (Slint 8,621,056 to 8,663,040). Slint 1.19 also has a built-in `SystemTrayIcon` (feature `system-tray`), untested. On Linux global-hotkey is X11-only (its README); tray-icon needs GTK3 appindicator or the ksni D-Bus backend.

## Licence
- egui/eframe: MIT OR Apache-2.0. Slint: `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`.
- Royalty-free 2.0 s.2: "You may distribute the Software as part of an Application, modified or unmodified, provided that You do either of the following: (a) Display the AboutSlint widget in an "About" screen or dialog that is accessible from the top level menu of the Application. In the absence of such a screen or dialog, display the widget in the "Splash Screen" of the Application. (b) Display the Slint attribution badge on a public webpage, preferably where the binaries of your Application can be downloaded from, in such a way that it can be easily found by any visitor to that page."
- s.3: not permitted to distribute Slint alone; no use "within Embedded Systems"; "The License does not permit the distribution of Application that exposes the APIs, in part or in total, of the Software."; do not remove licence notices.
- To comply (OPR, MIT/Apache, downloadable binaries): ship (a) or (b) for every binary release, keep Slint notices in the third-party licence file, do not expose Slint types through a plugin/scripting API, desktop only. Slint FAQ: own source files can stay MIT/Apache; the alternative is GPLv3 for the whole binary (distros can take that route).
- Forks (my reading, not legal advice): the grant is from SixtyFPS to whoever distributes, not via OPR's licence, so nothing is "inherited" through MIT/Apache, but any fork shipping binaries with Slint must do (a) or (b) itself or ship under GPLv3. Source-only forks owe nothing. Cost to OPR: one About line or one badge, plus a non-OSI term in the binary.

## macOS / Linux (not tested, docs and reports only)
- Slint: winit backend covers macOS, X11, Wayland (docs.slint.dev backend_winit). GNOME Wayland (no server-side decorations) shows winit's sctk-adwaita frame; Slint PR #13982 fixed a no-frame fullscreen case and its author could not test macOS.
- egui: eframe default renderer became wgpu in 0.34 and glow now needs `default-features=false` (egui#7761 opener, not a maintainer statement). glow on macOS uses OpenGL, deprecated since 10.14 but still shipped. Wayland uses winit CSD as well.

## Decision
1. **Slint-software**: best measured UI cost with a real native look (176 ms, 6 MB private, 0% idle, no GL/GPU dependency, so it cannot fight capture/encode for the GPU, works with no GPU), clean per-window HWND. Costs: 2x binary, 321 crates, DSL + build step, attribution licence.
2. **Runner-up egui/eframe glow**: permissive licence, 141 crates, 4.4 MB, mature; but 387 ms, 68 MB private, needs GL 2.0+ (panics without), wgpu default crashes here, extra-window HWND hack, dev-tool look.
3. Watch egui_software_backend (fastest, smallest) if it tracks egui 0.38+; a vendored fork for egui 0.37 exists (`hdrshot-egui-backend`).
