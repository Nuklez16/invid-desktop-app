#!/usr/bin/env python3
"""Turns the tray icon design's 32 px PNGs into the raw RGBA files the app
builds in (src-tauri/icons/tray-*.rgba). Standard library only.

    python3 scripts/tray-icons.py <folder>
    python3 scripts/tray-icons.py app

<folder> holds the design's voice.png, speaking.png, muted.png,
muted-unread.png and deafened.png. The design has no deafened icon with the
unread dot, so it is made here as the designer made muted-unread: the dot and
the gap around it, taken from muted-unread, over the deafened icon.

"app" makes tray-app.rgba and tray-app-unread.rgba, the ones the app shows:
the taskbar's picture (32x32.png), plain and with the unread dot.
"""
import hashlib
import struct
import sys
import zlib
from pathlib import Path

ICONS = Path(__file__).resolve().parent.parent / "src-tauri" / "icons"
SIZE = 32
# The unread dot of the design's muted-unread icon: centre, and the radius
# of the dot together with the transparent gap around it.
DOT_CENTRE, DOT_REACH = 24.0, 9.5
# The dot alone, for a picture that has no design with one.
DOT_RADIUS, DOT_COLOUR = 7.0, (0xF4, 0x21, 0x43)


def read_png(path: Path) -> bytes:
    """Decodes an 8-bit, non-interlaced 32x32 PNG to RGBA bytes."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise SystemExit(f"{path} is not a PNG")
    pos, idat, palette = 8, b"", []
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", body)
            if (width, height, depth, interlace) != (SIZE, SIZE, 8, 0):
                raise SystemExit(f"{path}: expected an 8-bit {SIZE}x{SIZE} PNG")
        elif kind == b"PLTE":
            palette = [body[i:i + 3] for i in range(0, length, 3)]
        elif kind == b"IDAT":
            idat += body
        pos += 12 + length
    step = {6: 4, 2: 3, 4: 2, 0: 1, 3: 1}[colour]
    raw, stride = zlib.decompress(idat), SIZE * step
    previous, out = bytearray(stride), bytearray()
    for y in range(SIZE):
        start = y * (stride + 1)
        kind, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            left = line[i - step] if i >= step else 0
            up = previous[i]
            corner = previous[i - step] if i >= step else 0
            if kind == 1:
                line[i] = (line[i] + left) & 255
            elif kind == 2:
                line[i] = (line[i] + up) & 255
            elif kind == 3:
                line[i] = (line[i] + (left + up) // 2) & 255
            elif kind == 4:
                guess = left + up - corner
                near = min((abs(guess - left), 0, left), (abs(guess - up), 1, up), (abs(guess - corner), 2, corner))
                line[i] = (line[i] + near[2]) & 255
        for x in range(SIZE):
            pixel = line[x * step:(x + 1) * step]
            if colour == 6:
                out += pixel
            elif colour == 2:
                out += pixel + b"\xff"
            elif colour == 3:
                out += palette[pixel[0]] + b"\xff"
            elif colour == 0:
                out += bytes([pixel[0]] * 3) + b"\xff"
            else:
                out += bytes([pixel[0]] * 3) + pixel[1:2]
        previous = line
    return bytes(out)


def with_dot(base: bytes, plain: bytes, dotted: bytes) -> bytes:
    """Base, with the unread dot and the gap around it taken from dotted.

    Near the dot, a red pixel of dotted that plain lacks is the dot and is
    copied. Elsewhere there, dotted's loss of opacity against plain is the
    gap, so base keeps its own colour and loses the same share of opacity.
    Colour is never taken from the gap's edge, where the designer's mic
    fades out, so none of the mic comes across."""
    out = bytearray(base)
    for y in range(SIZE):
        for x in range(SIZE):
            if (x - DOT_CENTRE) ** 2 + (y - DOT_CENTRE) ** 2 > DOT_REACH ** 2:
                continue
            at = (y * SIZE + x) * 4
            r, g, b, a = dotted[at:at + 4]
            if plain[at:at + 4] == dotted[at:at + 4]:
                continue
            if r > 180 and g < 90 and b < 110:
                out[at:at + 4] = dotted[at:at + 4]
            elif a < plain[at + 3]:
                out[at + 3] = round(base[at + 3] * a / plain[at + 3])
    return bytes(out)


def drawn_dot(base: bytes) -> bytes:
    """Base with the unread dot drawn on it, inside a clear ring."""
    out = bytearray(base)
    for y in range(SIZE):
        for x in range(SIZE):
            away = ((x + 0.5 - DOT_CENTRE) ** 2 + (y + 0.5 - DOT_CENTRE) ** 2) ** 0.5
            dot = min(max(DOT_RADIUS + 0.5 - away, 0), 1)
            outside = min(max(away - DOT_REACH + 0.5, 0), 1)
            at = (y * SIZE + x) * 4
            if dot > 0:
                out[at:at + 4] = bytes([*DOT_COLOUR, round(255 * dot)])
            else:
                out[at + 3] = round(base[at + 3] * outside)
    return bytes(out)


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    if sys.argv[1] == "app":
        app = read_png(ICONS / "32x32.png")
        design = {"app": app, "app-unread": drawn_dot(app)}
    else:
        folder = Path(sys.argv[1])
        design = {name: read_png(folder / f"{name}.png") for name in ("voice", "speaking", "muted", "muted-unread", "deafened")}
        design["deafened-unread"] = with_dot(design["deafened"], design["muted"], design["muted-unread"])
    for name, pixels in design.items():
        target = ICONS / f"tray-{name}.rgba"
        target.write_bytes(pixels)
        print(f"{hashlib.sha256(pixels).hexdigest()}  {target.name}")


if __name__ == "__main__":
    main()
