# Interface design

## Idea: a camera app for your screen
Everyone already knows how to use a phone camera: a picture of what you will get, and a round shutter
button below it. OPR uses that layout instead of a settings form. The same two parts, **stage** and **dock**,
carry every state of the product, so there is one layout to learn:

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
|  [cam]  [mic]   (( O ))  [snd] [qual]|                                  |  [Copy file] [Show]  (( O ))  [Delete]|
|  Camera v Mic v  Record  Sound Auto v|                                  |                      New             |
+--------------------------------------+                                  +--------------------------------------+
```

- **Stage.** A still miniature of the chosen display, window or area, taken when the window is activated or the
  choice changes. The camera bubble sits on it at its true place and size: drag it, scroll to resize, click it to
  open the shape strip (shapes, border, custom, frame) directly below the stage. This replaces size sliders and
  corner buttons. The bubble shows the live camera.
- **Dock.** Icon button = on/off. The label under it with a small chevron opens the choice of device. The active
  microphone button fills from the bottom with the live level. The shutter is the only red and only round thing.
- **Shutter.** 60 px red disc inside a ring. When recording starts the disc becomes a rounded square (stop). The
  countdown number appears inside the ring. This is the one deliberate animation (160 ms); everything else
  changes instantly or within 100 ms as the answer to an action.

## Colour
Spruce-tinted neutrals. Red is the complement of green, so the shutter is the loudest element without being large.
"On" is shown by inverting the tone, never by a coloured outline. No blue accent, no gradients, no card shadows.

| Token | Light | Dark | Use |
|---|---|---|---|
| ground | #E8EDEA | #141B18 | window |
| surface | #F7FAF8 | #1F2824 | resting buttons, menus, fields |
| hover | #DCE4DF | #2A352F | hover and pressed |
| ink | #17211D | #E8EFEB | text, icons |
| ink-soft | #52615A | #9FB0A7 | secondary text; contrast on ground at least 4.5:1 |
| line | ink at 12% | ink at 14% | the few separators there are |
| on | #21443A | #CBE2D6 | selected tab, active toggle |
| on-ink | #F2F8F5 | #14201A | content on it |
| record | #D93A3E | #E8504F | shutter, recording dot, destructive text. Nothing else |
| notice | #7A5200 on #F3E6C8 | #F0C36A on #3A3222 | warnings |

## Type
Instrument Sans (SIL OFL), bundled as two subset static weights, 500 and 650; other scripts fall back to the system
font. Sizes 12 (dock labels), 14 (everything), 20 (page titles, timer). Figures are tabular wherever they change.
Sentence case. No all-caps labels, no middle dots between facts, no arrows in buttons.

## Form
- 8 px grid, 20 px window margin, window 440 px wide. Space groups things; boxes only where something can be pressed.
- Radii follow meaning: stage 12, buttons 14 (a "squircle" feel at 48 px), menus 12, shutter and bubble round.
- Icons: one set, 1.75 px stroke on a 24 px grid, drawn for this product, off = same glyph with a slash.
- Settings are plain rows (label left, control right, one line of help only where the label is not enough) in one
  scrolling page with four headings; a choice of two or three is a segmented control, not radio cards.

## Floor
Keyboard and screen reader reach everything (dragging the bubble has arrow-key and corner alternatives); visible focus
ring in ink; contrast 4.5:1 for text, 3:1 for controls; 100-200% scaling; light, dark and Windows high contrast;
recording state never by colour alone (shape and text change too).
