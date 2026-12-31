# Product vision and interface design

## Vision (source of truth for product decisions)
Download. Record. Share. A screen recorder anyone can use in seconds, that makes small files people can open anywhere.

Requirements, in priority order when they conflict:
1. **No strings.** No account, subscription, watermark, telemetry or required internet. Works offline after download.
2. **Simple defaults.** Opening the app and pressing record gives a good, shareable recording with no settings touched.
3. **Plays everywhere.** H.264 in MP4 with AAC audio where the platform can encode it; text stays readable at small sizes.
4. **Runs on cheap and fast computers.** Hardware encoding is chosen automatically; software encoding is the fallback, never a failure.
5. **Windows, macOS and Linux.** Each uses the platform's own capture and encoder; no bundled multimedia framework.
6. **Camera that is easy to place and style.** Drag, resize and reshape during recording; new shapes and filters plug into the camera compositor.
7. **Small download, few runtime dependencies,** compact code a single maintainer can keep correct.
8. **Recordings survive crashes.** A killed app leaves a playable file.
9. **Honest numbers.** Every published claim names the machine and the measurement; limits are listed in [KNOWN-LIMITATIONS.md](../KNOWN-LIMITATIONS.md).

Codec licensing can override 3 on Linux: see PUBLISHING.md.

## Roadmap
- **V1: the desktop recorder.** Lightweight, reliable, private. Released as 1.0.0.
- **V1.x: easier to use, and maintained.** 1.1.0 brought the usability improvements. With it the features of V1 are complete: what follows
  answers people who use it, security problems and defects that can be reproduced.
- **V2: a browser extension** beside Loom and similar recorders. One journey: pick a tab, window or screen, switch on camera and
  microphone, record, stop, look at it, then share or download it by an explicit choice. The rules above still hold: no
  account, cloud storage or upload is taken for granted. It is not another round of desktop optimisation, a video editor or a set of AI features.
- **V3: Android, or a Mac application of its own.** Which comes first is decided later.

## Interface

### Idea: a camera app for your screen
Everyone already knows how to use a phone camera: a picture of what you will get, and one big button below it. OPR uses
that layout instead of a settings form. The same two parts, **stage** and **controls**, carry every state of the product,
so there is one layout to learn:

```text
 ready                                     recording (floating)            saved
+--------------------------------------+  +---------------------------+   +--------------------------------------+
| [Screen] Window  Area     folder gear|  | 12:30  || mic cam  ( # )  |   | Saved                     folder gear|
| +----------------------------------+ |  +---------------------------+   | +----------------------------------+ |
| |  miniature of the real source    | |                                  | |  miniature, play button on it    | |
| |                             (o)  | |                                  | |                                  | |
| +----------------------------------+ |                                  | +----------------------------------+ |
| Built-in display v       1920 x 1080 |                                  | Recording 2026-12-13 14.05    edit   |
|                                      |                                  | 12 min 30 s, 184 MB                  |
| [Camera v] [Mic v]                   |                                  |  (copy) (show) (rename) (delete)     |
| [Sound] [Quality: Auto v]            |                                  | [ New recording ]                    |
+--------------------------------------+                                  +--------------------------------------+
```

- **Stage.** A still miniature of the chosen display, window or area, taken when the window is activated or the
  choice changes. The camera bubble sits on it at its true place and size: drag it, scroll to resize, click it to
  open its choices (shapes, size, border, shadow, mirror) directly below the stage. They take the place of the source and the
  devices until "Done", so that the window fits a small laptop's screen. The bubble shows the live camera.
  Clicking a picture is not something people try, so "Customize camera" stands below the stage while the camera is on
  and opens the same choices, and a hint says once what the bubble can do.
- **Window picker.** A page of cards in place of a list: a picture of the window, its icon, its title and program; the chosen
  one is outlined and ticked. A click chooses and leads back to the stage, which shows the window large. Recording starts with Record only.
- **Chips.** 44 px pills, icon and label. A toggle chip is on when filled bone. Camera and Mic have a separate chevron pill
  for the device menu; Quality is a chip with a chevron that opens its menu. The active microphone chip fills from the
  bottom with the live level.
- **Record bar.** A full-width 56 px red pill: white disc, "Record", the shortcut as a chip inside it. The floating bar
  keeps the round **shutter**: a 60 px red disc inside a ring that becomes a rounded square (stop) while recording; the
  countdown number appears inside the ring. That is the one deliberate animation (160 ms); everything else changes
  instantly or within 100 ms as the answer to an action.

## Colour
Darkroom: graphite neutrals, bone ink and one tally red. Red belongs to recording alone, so the record bar is the loudest
thing without hiding the stage. "On" is shown by inverting the tone (a bone fill), never by a coloured outline. No blue accent, no gradients, no card shadows.

| Token | Light | Dark | Use |
|---|---|---|---|
| ground | #E8EBF0 | #14171C | window |
| surface | #F7F8FA | #1C2027 | resting chips, menus, fields |
| hover | #D8DDE5 | #29303A | hover and pressed |
| ink | #15181D | #EFEBE3 | text, icons |
| ink-soft | #4C525C | #A1A7B2 | secondary text; contrast on ground at least 4.5:1 |
| line | ink at 12% | ink at 14% | the few separators there are |
| on | #15181D | #E8E3D8 | selected tab, active chip, New recording |
| on-ink | #F2EFE8 | #15181D | content on it |
| record | #D32A30 | #D92D32 | record bar, recording dot. White text on it |
| record-ink | #B3262B | #F26B6B | red text and outlines on the ground (destructive text) |
| notice | #7A5200 on #F3E6C8 | #F0C36A on #3A3222 | warnings |

## Type
Instrument Sans (SIL OFL), bundled as two subset static weights, 500 and 650; other scripts fall back to the system
font. Sizes 12 (result labels), 13 (chips), 14 (everything), 17 (record bar), 18 (settings headings), 22 (page titles, timer). Figures are tabular wherever they change.
Sentence case. No all-caps labels, no middle dots between facts, no arrows in buttons.

## Form
- 8 px grid, 20 px window margin, window 440 px wide. Space groups things; boxes only where something can be pressed.
- Radii follow meaning: everything you press is a pill (radius half its height: tabs, chips, the record bar, icon buttons, fields, the source picker); the stage keeps a crisp 6 px corner, like a monitor; menus 16.
- Viewfinder marks: four corner brackets in the margin around the stage, the one memorable element. They are decoration and hidden from screen readers.
- Icons: one set, 1.75 px stroke on a 24 px grid, drawn for this product, off = same glyph with a slash.
- Settings are plain rows (label left, control right, one line of help only where the label is not enough) in one
  scrolling page with four headings; a choice of two or three is a segmented control, not radio cards.

## Floor
Keyboard and screen reader reach everything (dragging the bubble has arrow-key and corner alternatives); visible focus
ring in ink; contrast 4.5:1 for text, 3:1 for controls; 100-200% scaling; light, dark and Windows high contrast;
recording state never by colour alone (shape and text change too).

## Research takeaways
Read 2026-12-12; only what a page states is listed, pixel values of the products themselves were not published.
- macOS screenshot bar: six icon-only tools in one panel, one options menu for everything else, one text button (Capture or Record) ([Apple](https://support.apple.com/guide/mac-help/take-screenshots-or-screen-recordings-mh26782/mac)). OPR copies the idea: icons for modes, one menu per choice, one primary control.
- Snipping Tool on Windows 11: select, press Start, 3 second countdown, record, stop ([Microsoft](https://www.microsoft.com/en-us/windows/learning-center/how-to-record-screen-windows-11)). OPR keeps the same order and shows the countdown inside the shutter ring.
- CleanShot X moved to a movable recorder bar with an audio indicator in 4.6 ([changelog](https://cleanshot.com/changelog)); hence the floating bar is draggable and the microphone button shows its level.
- Screen Studio keeps two setup tabs and one start/stop shortcut, and offers camera layouts that change while recording ([site](https://www.screen.studio/)); OPR keeps the camera bubble movable during the recording.
- Linear rebuilt its themes from three variables (base, accent, contrast) and cut visual noise ([Linear](https://linear.app/now/how-we-redesigned-the-linear-ui)); the OPR palette is the same idea: ground, ink and one tone for "on".
- Raycast (third-party summary, unverified against the product): 8 px spacing base, radii 4 to 9999, no shadows, selected row one shade lighter ([summary](https://github.com/VoltAgent/awesome-design-md/blob/main/design-md/raycast/DESIGN.md)). Same restraint here: no shadows, hover is one step.
- iOS and Android camera apps, Apple HIG and Material target sizes: not verified from a source; minimum targets used here are 40 px (header), 44 to 52 px (dock), checked on screen at 100 to 200 %.
- Slint 1.19: custom fonts are registered with `import "x.ttf"`, weights are numeric 100 to 900 ([fonts](https://docs.slint.dev/latest/docs/slint/guide/development/fonts/)); a window-activated callback exists only through the winit accessor (`WindowEvent::Focused`, feature `unstable-winit-030`); `element.ensure-visible()` scrolls a Flickable to a focused control; a PopupWindow is clipped to its window and cannot be conditional itself; the software renderer has no rotation, scaling or layer opacity ([renderers](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backends_and_renderers/)). The design avoids all of those.

Competitor capabilities, gaps and a ranked list of what to build next: [research/competitors.md](research/competitors.md) (2026-12-18). It carries an evidence label on every cell; where docs were silent the cell says "?", not "no".

## Decisions made while building
- The stage shows the camera inside the application; the floating bubble (`Preview`) exists only from the countdown to the end of a recording, because then the application window is hidden.
- The 3 s countdown number sits in the shutter ring of the floating bar, not in the main window, which is already hidden.
- Timer digits sit in fixed-width cells, because Slint cannot switch on tabular figures.
- The chips are two rows of two (Camera and Mic with a separate chevron pill, then Sound and Quality): four icon-and-label chips with chevrons did not fit 400 px without cutting the labels to "Ca...". The shortcut hint sits inside the red bar, as a chip.
- In the countdown the shutter ring holds the red number only; the red disc would hide it.
- The result page has Copy file, Show, Rename, Cut, Delete in a row of round icon cells, then a full-width bone "New recording" bar, so that the red record bar is never repeated for a calm action. Play lives on the stage only. Copy file's label reads "Copied" for two seconds after the click.
- The shape strip groups the fixed shapes, then the shapes of your own (draw, import an SVG, import a PNG frame), then the border. `</>` read as code, so the SVG import uses an arrow into a tray.
- The shutter (floating bar only) keeps 4 px of ground between disc and ring at every size, the disc shrinks to 92% while pressed, and its focus ring sits 4 px outside the ring in the "on" tone, so that it cannot be mistaken for the ring.
- The microphone level is a band that rises inside the filled button (lighter at the top edge), so that the button reads as "on" at silence.
- Measured contrast (Darkroom): `ink-soft` is 5.5 to 7.4:1 on ground, surface and hover in both schemes; white on the record bar is 4.8:1 (dark) and 5.1:1 (light); `record` on the ground is 3.7:1 dark, a graphic only, so text and outlines in red use `record-ink` (5.4:1 and better).
- The save folder is shown as its last two names (`Videos\OPR`); the full path is the accessible value.
- The toolbar's tool-window style is applied again at every status poll, because winit rewrites the window style when its flags change (seen: the style was lost within a second of the first show).
- Slint's `Text` is black unless told otherwise, so every text names its colour from `Theme`.
