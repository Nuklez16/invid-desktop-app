#!/usr/bin/env python3
"""Compare a native UI capture with its 1.0.0 reference.

    check-native-ui.py CAPTURE.png REFERENCE.json [--tolerance PX] [--margin PX] [--all]

REFERENCE.json lists 1.0.0's elements with their boxes and computed styles;
REFERENCE.png must sit next to it. For every element that holds text and no
smaller text element, the script finds the ink (pixels that differ from the
box's background) in the reference picture and in the capture, then reports:

  colour  the text colour differs (measured on both pictures, and the CSS
          colour from the JSON)
  box     the ink's bounding box moved or changed size by more than the
          tolerance (default 1px); widths may also differ by 3%, as GPUI
          sets text about 2% narrower than Chrome
  missing ink in one picture and not the other

Icons (ligature text) are checked for position only. Exits 1 when anything
differs, so it can gate a script; --all prints matching elements too.
"""
import json
import os
import sys

from PIL import Image

MARGIN = 3  # look this far around the box, so a moved element is still found
WIDTH = 0.03  # text may be this much narrower or wider
INK = 48  # a pixel this far from the background counts as ink
COLOUR = 40  # text colours further apart than this differ


def parse_rgb(css):
    inside = css[css.index("(") + 1 : css.index(")")]
    parts = [float(p) for p in inside.replace("/", ",").split(",")]
    return tuple(int(round(p)) for p in parts[:3])


def distance(a, b):
    return max(abs(a[0] - b[0]), abs(a[1] - b[1]), abs(a[2] - b[2]))


def measure(image, box):
    """Background, text colour and ink bounds within `box` (x0, y0, x1, y1)."""
    w, h = image.size
    x0, y0 = max(0, int(box[0])), max(0, int(box[1]))
    x1, y1 = min(w, int(box[2] + 0.999)), min(h, int(box[3] + 0.999))
    if x1 <= x0 or y1 <= y0:
        return None
    pixels = image.crop((x0, y0, x1, y1)).getdata()
    counts = {}
    for p in pixels:
        counts[p] = counts.get(p, 0) + 1
    bg = max(counts, key=counts.get)
    ink = []
    width = x1 - x0
    for i, p in enumerate(pixels):
        d = distance(p, bg)
        if d > INK:
            ink.append((d, p, x0 + i % width, y0 + i // width))
    if not ink:
        return {"bg": bg, "text": None, "bounds": None}
    ink.sort(key=lambda item: item[0], reverse=True)
    # The strongest tenth of the ink: glyph cores, not their antialiased edges.
    core = ink[: max(1, len(ink) // 10)]
    text = tuple(sorted(c[1][k] for c in core)[len(core) // 2] for k in range(3))
    xs = [c[2] for c in ink]
    ys = [c[3] for c in ink]
    return {"bg": bg, "text": text, "bounds": (min(xs), min(ys), max(xs) + 1, max(ys) + 1)}


def leaves(elements):
    """Text elements that contain no smaller text element."""
    texts = [e for e in elements if e.get("text", "").strip() and e["width"] > 0 and e["height"] > 0]
    out = []
    for e in texts:
        inner = False
        for o in texts:
            if o is e:
                continue
            if (
                o["x"] >= e["x"] - 0.5
                and o["y"] >= e["y"] - 0.5
                and o["x"] + o["width"] <= e["x"] + e["width"] + 0.5
                and o["y"] + o["height"] <= e["y"] + e["height"] + 0.5
                and (o["width"] * o["height"]) < (e["width"] * e["height"]) - 1
            ):
                inner = True
                break
        if not inner:
            out.append(e)
    return out


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    show_all = "--all" in sys.argv
    tolerance = 1.0
    margin = MARGIN
    if "--margin" in sys.argv:
        margin = float(sys.argv[sys.argv.index("--margin") + 1])
        args.remove(sys.argv[sys.argv.index("--margin") + 1])
    if "--tolerance" in sys.argv:
        tolerance = float(sys.argv[sys.argv.index("--tolerance") + 1])
        args.remove(sys.argv[sys.argv.index("--tolerance") + 1])
    if len(args) != 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    capture_path, json_path = args
    reference = json.load(open(json_path))
    ref_image = Image.open(os.path.splitext(json_path)[0] + ".png").convert("RGB")
    ours = Image.open(capture_path).convert("RGB")
    if ours.size != ref_image.size:
        print(f"size: capture {ours.size}, reference {ref_image.size}")
    problems = 0
    checked = 0
    for e in leaves(reference["elements"]):
        icon = "icon" in e["class"].split()
        box = (e["x"], e["y"], e["x"] + e["width"], e["y"] + e["height"])
        wide = (box[0] - margin, box[1] - margin, box[2] + margin, box[3] + margin)
        ref = measure(ref_image, wide)
        got = measure(ours, wide)
        if ref is None or got is None:
            continue
        checked += 1
        label = f"{e['class'][:32] or e['tag']:32} {e['text'][:28]!r:30}"
        notes = []
        if (ref["bounds"] is None) != (got["bounds"] is None):
            notes.append("missing ink in " + ("capture" if got["bounds"] is None else "reference"))
        elif ref["bounds"] is not None:
            rb, gb = ref["bounds"], got["bounds"]
            dx, dy = gb[0] - rb[0], gb[1] - rb[1]
            dw, dh = (gb[2] - gb[0]) - (rb[2] - rb[0]), (gb[3] - gb[1]) - (rb[3] - rb[1])
            slack = max(tolerance, WIDTH * (rb[2] - rb[0]))
            if max(abs(dx), abs(dy), abs(dh)) > tolerance or abs(dw) > slack:
                notes.append(f"box dx={dx:+} dy={dy:+} dw={dw:+} dh={dh:+}")
            if not icon and distance(ref["text"], got["text"]) > COLOUR:
                css = parse_rgb(e["color"])
                notes.append(
                    "colour ours=#%02x%02x%02x reference=#%02x%02x%02x css=#%02x%02x%02x"
                    % (got["text"] + ref["text"] + css)
                )
        if notes:
            problems += 1
            print(f"{label} {e['x']:6.0f},{e['y']:4.0f}  " + "; ".join(notes))
        elif show_all:
            print(f"{label} {e['x']:6.0f},{e['y']:4.0f}  ok")
    print(f"{checked} text elements checked, {problems} differ")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
