"""Draws the SVGs in docs/media, with the text as outlines so that they look the same everywhere.

python docs/dev/media.py <folder with cond-bold.ttf and semi.ttf (Instrument Sans, condensed bold and semibold)>
Needs fontTools and Pillow. The download sizes and the measured numbers are written here: change them with a release.
"""
import base64, io, sys
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from PIL import Image

FONTS = Path(sys.argv[1])
BIG, TXT = TTFont(FONTS / "cond-bold.ttf"), TTFont(FONTS / "semi.ttf")
INK, BONE, RED = "#111318", "#F2ECDF", "#E0302A"


def width(font, s, size, track=0):
    cmap, hm = font.getBestCmap(), font["hmtx"]
    return sum(hm[cmap[ord(c)]][0] * size / 1000 + track * size for c in s) - track * size


def text(s, x, y, size, fill, font=TXT, track=0, anchor="start"):
    cmap, hm, glyphs = font.getBestCmap(), font["hmtx"], font.getGlyphSet()
    x -= width(font, s, size, track) * {"start": 0, "middle": .5, "end": 1}[anchor]
    k, out = size / 1000, []
    for c in s:
        g = cmap[ord(c)]
        pen = SVGPathPen(glyphs, lambda v: f"{v:.0f}")
        glyphs[g].draw(pen)
        if pen.getCommands():
            out.append(f'<path transform="matrix({k:.4g} 0 0 {-k:.4g} {x:.1f} {y})" d="{pen.getCommands()}"/>')
        x += hm[g][0] * k + track * size
    return f'<g fill="{fill}">{"".join(out)}</g>'


def corners(x, y, w, h, arm, stroke, colour, r=None):
    r = r if r is not None else arm * .4
    d = (f"M{x} {y+arm}V{y+r}Q{x} {y} {x+r} {y}H{x+arm}M{x+w-arm} {y}H{x+w-r}Q{x+w} {y} {x+w} {y+r}V{y+arm}"
         f"M{x+w} {y+h-arm}V{y+h-r}Q{x+w} {y+h} {x+w-r} {y+h}H{x+w-arm}M{x+arm} {y+h}H{x+r}Q{x} {y+h} {x} {y+h-r}V{y+h-arm}")
    return f'<path d="{d}" fill="none" stroke="{colour}" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/>'


def svg(name, w, h, title, body):
    Path(MEDIA, name).write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="{title}">'
                                 f'<title>{title}</title>{body}</svg>\n', encoding="utf-8", newline="\n")


MEDIA = Path(__file__).resolve().parents[1] / "media"


def wrap(font, s, size, room):
    lines = [""]
    for word in s.split():
        longer = (lines[-1] + " " + word).strip()
        if lines[-1] and width(font, longer, size) > room:
            lines.append(word)
        else:
            lines[-1] = longer
    return lines


def picture(href, x, y, w, h, colour, gap=18, arm=44, stroke=9):
    """A piece of a real app window inside the four corners."""
    return rounded(href, x, y, w, h, 10) + corners(x - gap, y - gap, w + 2 * gap, h + 2 * gap, arm, stroke, colour)


def rounded(href, x, y, w, h, r):
    """The picture with the corners the app itself gives that part, so that nothing square sticks out."""
    cut = f"r{x}-{y}"
    return (f'<clipPath id="{cut}"><rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}"/></clipPath>'
            f'<image x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="none" href="{href}" clip-path="url(#{cut})"/>')


def shot(name, crop, w):
    """A real app window as a data: URI, so the SVG needs no second file."""
    im = Image.open(MEDIA / "ui" / name).crop(crop)
    out = io.BytesIO()
    im.resize((w, round(w * im.height / im.width)), Image.LANCZOS).convert("RGB").quantize(192).save(out, "PNG", optimize=True)
    return "data:image/png;base64," + base64.b64encode(out.getvalue()).decode()


APP = shot("1.2-camera.png", (0, 0, 660, 866), 520)
STAGE, RECORD = shot("1.2-camera.png", (31, 121, 629, 457), 560), shot("1.2-camera.png", (30, 758, 630, 842), 560)  # for phones
# file, the part of it that matters, headline, one line
FEATURES = [("1.2-windows.png", (20, 174, 623, 690), "Record one window and leave the rest out.", "Whatever pops up in front of it stays out of the video; or take the whole screen, or draw an area."),
            ("1.2-camera.png", (14, 105, 646, 610), "Put your face in a corner, or don't.", "Circle, square or a shape you draw: drag it, resize it, hide it."),
            ("1.2-cut.png", (14, 484, 646, 838), "Cut off the fumbling at the start.", "Drag two handles, and the cut lands on the exact frame.")]
FEATURES = [(shot(name, crop, 560), (crop[3] - crop[1]) / (crop[2] - crop[0]), head, line) for name, crop, head, line in FEATURES]
SAID = " ".join(f"{head} {line}" for _, _, head, line in FEATURES)
for name, box in (("windows", (20, 174, 623, 690)), ("camera", (14, 105, 646, 610)), ("cut", (14, 484, 646, 838))):  # the same parts, for docs/FEATURES.md
    Image.open(MEDIA / "ui" / f"1.2-{name}.png").crop(box).save(MEDIA / "ui" / f"part-{name}.png", optimize=True)
ROWS = [("Camtasia", "335"), ("OBS Studio", "194"), ("ShareX", "168"), ("Cap", "148"), ("Loom", "142"), ("Bandicam", "63.4"), ("OPR", "4.1")]
SIZES = "Windows download in MB, drawn to scale: " + ", ".join(f"{n} {v}" for n, v in ROWS) + ". From the makers' release pages and file headers, 25 December 2026."
# big number, two lines that say what it is, two lines to compare with
FACTS = [("4–7%", ("of one processor thread", "while it records 1080p"), ("OBS Studio, as installed:", "17–22%")),
         ("30 MB", ("an hour of typing code,", "nobody speaking"), ("OBS, constant quality: 71 MB", "OBS, as installed: 2,705 MB")),
         ("9.4 MB", ("on your disk,", "in four files"), ("OBS Studio:", "617 MB"))]

for theme, ground, type_ in (("light", BONE, INK), ("dark", INK, BONE)):
    # the dark ground is near GitHub's: a hairline keeps the card's edge
    card = lambda w, h: f'<rect x="1" y="1" width="{w-2}" height="{h-2}" rx="20" fill="{ground}" stroke="{type_}" stroke-opacity=".16" stroke-width="2"/>'
    dot = lambda x, y, r: f'<circle cx="{x}" cy="{y}" r="{r}" fill="{RED}"/>'
    mark = lambda x, y, s: corners(x, y, s, s, s * .29, s * .1, type_) + dot(x + s / 2, y + s / 2, s * .24)

    b = card(1280, 620) + mark(72, 68, 54) + text("OPR", 148, 118, 70, type_, BIG, .03)
    b += text("The ", 68, 290, 172, type_, BIG) + text("4 MB", 68 + width(BIG, "The ", 172), 290, 172, RED, BIG)
    b += text("screen", 68, 432, 172, type_, BIG) + text("recorder.", 68, 574, 172, type_, BIG)
    b += rounded(APP, 806, 52, 392, 514, 14) + corners(780, 28, 444, 562, 70, 14, type_)
    svg(f"hero-{theme}.svg", 1280, 620, "OPR, the 4 MB screen recorder, with its window: a camera picture on a recorded editor and the red Record button", b)

    b = card(600, 1030) + mark(36, 36, 48) + text("OPR", 102, 80, 62, type_, BIG, .03)
    big = int(528 / max(width(BIG, t, 1) for t in ("The 4 MB", "screen", "recorder.")))  # the headline takes the full width
    b += text("The ", 36, 250, big, type_, BIG) + text("4 MB", 36 + width(BIG, "The ", big), 250, big, RED, BIG)
    b += text("screen", 36, 402, big, type_, BIG) + text("recorder.", 36, 554, big, type_, BIG)
    b += rounded(STAGE, 60, 622, 480, 270, 7) + rounded(RECORD, 60, 910, 480, 67, 33.5)  # the stage and the record bar, each with its own shape
    b += corners(40, 602, 520, 400, 60, 12, type_)
    svg(f"hero-{theme}-narrow.svg", 600, 1030, "OPR, the 4 MB screen recorder, with its window: a camera picture on a recorded editor and the red Record button", b)

    h, rows = 40, ""
    for i, (href, ratio, head, line) in enumerate(FEATURES):
        w, tall = 430, round(430 * ratio)
        left = i % 2 == 0
        x, tx = (74, 578) if left else (1280 - 74 - w, 58)
        heads, lines = wrap(BIG, head, 76, 640), wrap(TXT, line, 34, 640)
        top = h + 18 + (tall - (len(heads) * 80 + 20 + len(lines) * 46)) / 2
        rows += picture(href, x, h + 18, w, tall, type_)
        rows += "".join(text(t, tx, round(top + 66 + j * 80), 76, type_, BIG) for j, t in enumerate(heads))
        rows += "".join(text(t, tx, round(top + len(heads) * 80 + 56 + j * 46), 34, type_) for j, t in enumerate(lines))
        h += tall + 36 + 44
    svg(f"features-{theme}.svg", 1280, h, SAID, card(1280, h) + rows)

    h, rows = 30, ""
    for href, ratio, head, line in FEATURES:
        for t in wrap(BIG, head, 58, 540):
            h += 62
            rows += text(t, 30, h, 58, type_, BIG)
        h += 10
        for t in wrap(TXT, line, 29, 540):
            h += 40
            rows += text(t, 30, h, 29, type_)
        w, tall = 500, round(500 * ratio)
        rows += picture(href, 50, h + 40, w, tall, type_, 16, 40, 8)
        h += tall + 90
    svg(f"features-{theme}-narrow.svg", 600, h, SAID, card(600, h) + rows)

    line = "Nothing leaves your computer."
    w = width(BIG, line, 96)
    b = card(1280, 180) + mark((1280 - w - 130) / 2, 40, 100) + text(line, (1280 - w - 130) / 2 + 130, 123, 96, type_, BIG)
    svg(f"private-{theme}.svg", 1280, 180, line, b)
    b = card(600, 290) + mark(260, 30, 80) + text("Nothing leaves", 300, 184, 72, type_, BIG, anchor="middle") + text("your computer.", 300, 258, 72, type_, BIG, anchor="middle")
    svg(f"private-{theme}-narrow.svg", 600, 290, line, b)

    # how a recording is made (docs/ARCHITECTURE.md): two columns that still read on a phone
    box = lambda x, y, w, h, fill=ground, edge=type_: f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" fill="{fill}" stroke="{edge}" stroke-width="3"/>'
    down = lambda x, y, to: f'<path d="M{x} {y}V{to-4}M{x-9} {to-14}L{x} {to-3}L{x+9} {to-14}" fill="none" stroke="{type_}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>'
    mid = lambda s, x, y, size=30, font=TXT, fill=type_: text(s, x, y, size, fill, font, anchor="middle")
    b = card(700, 800)
    for x, name in ((40, "screen"), (196, "camera"), (368, "mic"), (524, "system")):
        b += box(x, 36, 136, 62) + mid(name, x + 68, 78)
    for x in (108, 264, 436, 592):
        b += down(x, 98, 150)
    for x, head, rest in ((40, "Video thread", ("VideoPath:", "adopt newest picture,", "blend layers,", "encode")), (368, "Audio thread", ("every 10 ms: Mixer", "(media timeline),", "AAC or Opus"))):
        b += box(x, 150, 292, 250) + mid(head, x + 146, 204, 44, BIG)
        b += "".join(mid(t, x + 146, 250 + i * 40, 28) for i, t in enumerate(rest))
    b += down(186, 400, 450) + down(514, 400, 450)
    b += box(120, 450, 460, 68) + mid("bounded queue", 350, 494) + down(350, 518, 560)
    b += box(120, 560, 460, 68) + mid("writer thread", 350, 604) + down(350, 628, 670)
    b += box(230, 670, 240, 90, RED, RED) + mid("file", 350, 732, 56, BIG, BONE)
    svg(f"flow-{theme}.svg", 700, 800, "Data flow: screen and camera go to the video thread, which adopts the newest picture, blends the layers and encodes; microphone and system sound go to the audio thread, which every 10 ms mixes them on the media timeline and encodes AAC or Opus; both feed one bounded queue, and the writer thread writes it to the file", b)

    # buttons: ink or bone, the red arrow is the only colour; the empty margin keeps them apart
    for key, name, sub in (("windows", "Windows", "4.1 MB zip"), ("macos", "macOS", "3.9 MB dmg, Apple silicon"), ("linux", "Linux", "6.4 MB AppImage, x86_64")):
        label = f"Download for {name}"
        lead, more = width(BIG, label, 40) + 44, width(TXT, sub, 26)
        w = round(max(lead, more)) + 2 * 34 + 20
        x = (w - lead) / 2
        b = f'<rect x="10" y="10" width="{w-20}" height="124" rx="18" fill="{type_}"/>'
        b += f'<path d="M{x+13} 42V70M{x+1} 58L{x+13} 70L{x+25} 58M{x} 80H{x+26}" fill="none" stroke="{RED}" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>'
        b += text(label, x + 44, 76, 40, ground, BIG) + text(sub, w / 2, 115, 26, ground, TXT, anchor="middle")
        svg(f"get-{key}-{theme}.svg", w, 144, f"{label}, {sub}", b)
        if theme == "light":
            print(f'get-{key}: width="{round(w * .6)}" in README.md')

    bar = lambda x, y, w, h, ours: f'<rect x="{x}" y="{y}" width="{w:.1f}" height="{h}" fill="{RED if ours else type_}" fill-opacity="{1 if ours else .82}"/>'

    b = card(1100, 544) + text("What you download on Windows, in MB", 56, 71, 44, type_, BIG)
    for i, (who, mb) in enumerate(ROWS):
        y, ours = 106 + i * 45, who == "OPR"
        length = float(mb) * 2.1
        y += 8 if ours else 0
        b += text(who, 262, y + 26, 29, RED if ours else type_, TXT, anchor="end") + bar(290, y, length, 34, ours)
        b += text(mb, 318, y + 52, 76, RED, BIG) if ours else text(mb, 290 + length + 16, y + 29, 36, type_, BIG)
    b += text("Windows x64, from the makers' release pages and file headers, 25 December 2026.", 56, 476, 22, type_)
    b += text("1 MB is 1,000,000 bytes. Bars drawn to scale.", 56, 502, 22, type_)
    svg(f"sizes-{theme}.svg", 1100, 544, SIZES, b)

    b = card(600, 632) + text("What you download on Windows, in MB", 28, 66, 39, type_, BIG)
    for i, (who, mb) in enumerate(ROWS):
        y, ours = 104 + i * 53, who == "OPR"
        length = float(mb) * 1.0
        y += 10 if ours else 0
        b += text(who, 170, y + 29, 28, RED if ours else type_, TXT, anchor="end") + bar(184, y, length, 38, ours)
        b += text(mb, 204, y + 56, 80, RED, BIG) if ours else text(mb, 184 + length + 12, y + 32, 38, type_, BIG)
    for i, line in enumerate(("From the makers' release pages and", "file headers, 25 December 2026.", "Bars drawn to scale.")):
        b += text(line, 28, 534 + i * 28, 23, type_)
    svg(f"sizes-{theme}-narrow.svg", 600, 632, SIZES, b)

    # the film's own button: without it the moving preview reads as one more chart
    label = "Watch the film"
    w = round(width(BIG, label, 42) + 58 + 2 * 36 + 20)
    b = f'<rect x="10" y="10" width="{w-20}" height="84" rx="42" fill="{type_}"/>'
    b += f'<path d="M48 34L82 52L48 70Z" fill="{RED}" stroke="{RED}" stroke-width="4" stroke-linejoin="round"/>'
    b += text(label, 104, 67, 42, ground, BIG)
    svg(f"watch-{theme}.svg", w, 104, label, b)
    if theme == "light":
        print(f'watch: width="{round(w * .6)}" in README.md')

    alt = "Measured: " + "; ".join(f"{n} {' '.join(what)} ({', '.join(other)})" for n, what, other in FACTS) + "."
    b, n_ = card(1100, 330), card(600, 850)
    for i, (n, what, other) in enumerate(FACTS):
        x, y = 190 + i * 360, i * 280
        b += text(n, x, 148, 132, type_, BIG, anchor="middle")
        n_ += text(n, 300, y + 134, 130, type_, BIG, anchor="middle") + text(" ".join(what), 300, y + 178, 29, type_, anchor="middle")
        for j in range(2):
            b += text(what[j], x, 194 + j * 32, 25, type_, anchor="middle") + text(other[j], x, 270 + j * 32, 24, type_, anchor="middle")
            n_ += text(other[j], 300, y + 218 + j * 34, 28, type_, anchor="middle")
        b += f'<rect x="{x - 24}" y="240" width="48" height="4" fill="{type_}" fill-opacity=".4"/>'
    svg(f"facts-{theme}.svg", 1100, 330, alt, b)
    svg(f"facts-{theme}-narrow.svg", 600, 850, alt, n_)

    b = card(1280, 300) + mark(1000, 60, 180) + text("OPR", 72, 112, 76, type_, BIG, .03) + text("Documentation", 68, 244, 132, type_, BIG)
    svg(f"docs-{theme}.svg", 1280, 300, "OPR documentation", b)
    w = round(74 + width(BIG, "OPR documentation", 36) + 19)  # the same room after the words as before the mark
    b = card(w, 72) + mark(18, 17, 38) + text("OPR documentation", 74, 49, 36, type_, BIG)
    svg(f"strip-{theme}.svg", w, 72, "OPR documentation", b)

Path(MEDIA, "logo.svg").write_text(
    '<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256" role="img" aria-labelledby="t d">\n'
    '  <title id="t">OPR</title>\n'
    '  <desc id="d">A dark rounded square with four viewfinder corners around a red recording dot.</desc>\n'
    f'  <rect x="2" y="2" width="252" height="252" rx="58" fill="{INK}" stroke="{BONE}" stroke-opacity=".22" stroke-width="4"/>\n'
    f'  <g fill="none" stroke="{BONE}" stroke-width="16" stroke-linecap="round" stroke-linejoin="round">\n'
    '    <path d="M58 98V76a18 18 0 0 1 18-18h22"/>\n    <path d="M158 58h22a18 18 0 0 1 18 18v22"/>\n'
    '    <path d="M198 158v22a18 18 0 0 1-18 18h-22"/>\n    <path d="M98 198H76a18 18 0 0 1-18-18v-22"/>\n  </g>\n'
    f'  <circle cx="128" cy="128" r="36" fill="{RED}"/>\n</svg>\n', encoding="utf-8", newline="\n")
