#!/usr/bin/env python3
"""Builds native/shell/assets from the source assets in native/shell/assets-source
(the 1.0.0 web app's originals).

GPUI's Linux text system loads a variable font at its default instance only,
so every weight the app uses becomes its own static TTF here. Family names are
prefixed "Invid" so an installed copy of the same font is never picked instead.

Run with fontTools and brotli available, for example from a throwaway venv:
    python3 -m venv /tmp/fontenv && /tmp/fontenv/bin/pip install fonttools brotli
    /tmp/fontenv/bin/python scripts/generate-native-assets.py
The output is committed; run it again only when a source asset changes.
"""

import shutil
import sys
from pathlib import Path

from fontTools.merge import Merger
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "native" / "shell" / "assets-source"
FONTS = SOURCE / "fonts"
OUT = ROOT / "native" / "shell" / "assets"
SCRATCH = OUT / ".build"

INTER_WEIGHTS = {400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold"}
# Browsers set the optical size to the font size; the body text is 14px.
INTER_OPSZ = 14

# Drawn as 1.0.0's glyphs.tsx (24-unit grid, 1.8 stroke) and window.tsx
# (10-unit grid, 1px stroke) drew them.
GLYPH_STYLE = 'fill="none" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"'
GLYPHS = {
    # Chromium's audio player's menu button (the Material font here has no
    # more_vert).
    "more_vert": '<circle cx="12" cy="5" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="12" cy="19" r="1"/>',
    "headphones": '<path d="M4 14v-2a8 8 0 0 1 16 0v2"/><rect x="3" y="13" width="5" height="7" rx="1.5"/><rect x="16" y="13" width="5" height="7" rx="1.5"/>',
    "call_end": '<path d="M3.5 14.5c-.8-.8-.8-2 0-2.8a12 12 0 0 1 17 0c.8.8.8 2 0 2.8l-1.2 1.2c-.5.5-1.3.5-1.9.1l-2.2-1.5a1.5 1.5 0 0 1-.6-1.2v-1.3a9.5 9.5 0 0 0-5.2 0v1.3c0 .5-.2.9-.6 1.2l-2.2 1.5c-.6.4-1.4.4-1.9-.1z"/>',
    "music_note": '<circle cx="9" cy="17.5" r="3"/><path d="M12 17.5V4h6v4h-6"/>',
    "bookmark_remove": '<path d="M17 12v8l-5.5-2.5L6 20V6a2 2 0 0 1 2-2h4"/><path d="M15 6h6"/>',
    "create_new_folder": '<path d="M3 7a2 2 0 0 1 2-2h4.5l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M12 10.5v5M9.5 13h5"/>',
    # Bookmarks in no folder (the Material font here has no folder_off).
    "folder_off": '<path d="M10.5 6 9.5 5H5a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h12M11.5 7H19a2 2 0 0 1 2 2v8c0 .5-.2 1-.5 1.3"/><path d="M4 3.5 20.5 20"/>',
    "check_box": '<rect x="4" y="4" width="16" height="16" rx="2"/><path d="m8 12.2 2.8 2.8L16 9.5"/>',
    "check_box_outline_blank": '<rect x="4" y="4" width="16" height="16" rx="2"/>',
    "coffee": '<path d="M4 5h13v7a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z"/><path d="M17 7h1.5a2.5 2.5 0 0 1 0 5H17M4 20h14"/>',
    # The AFK channel's moon (the Material font here has no bedtime).
    "bedtime": '<path d="M20 14.6A8.5 8.5 0 1 1 9.4 4a7 7 0 0 0 10.6 10.6z"/>',
    # A phone in Settings' Devices (the Material font here has no smartphone).
    "smartphone": '<rect x="6.5" y="2.5" width="11" height="19" rx="2"/><path d="M10.5 18.5h3"/>',
    # An ear: someone whispering to this person.
    "whisper": '<path d="M6.5 9.5a5.5 5.5 0 0 1 11 0c0 3.2-2.3 4.1-3.4 5.9-.8 1.3-.6 2.6-1.5 3.9a3 3 0 0 1-5.3-1.2"/><path d="M9.6 9.6a2.4 2.4 0 0 1 4.8 0c0 1.7-1.8 1.9-2 3.6"/>',
}
WINDOW_STYLE = 'fill="none" stroke="#000" stroke-width="1"'
WINDOW = {
    "window_minimise": '<path d="M0 5.5h10"/>',
    "window_maximise": '<rect x=".5" y=".5" width="9" height="9" rx="1"/>',
    "window_close": '<path d="M.5 .5l9 9M9.5 .5l-9 9"/>',
    # The chevron drawn into select.input's background in base.css.
    "select_chevron": '<path d="M2.5 4.5 6 8l3.5-3.5" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>',
}


def rename(font: TTFont, family: str, style: str, weight: int) -> None:
    name = font["name"]
    full = f"{family} {style}".replace(" Regular", "") if style != "Regular" else family
    for record in list(name.names):
        if record.nameID in (1, 2, 3, 4, 6, 16, 17, 21, 22, 25):
            name.removeNames(nameID=record.nameID)
    legacy_style = "Bold" if weight == 700 else "Regular"
    legacy_family = family if weight in (400, 700) else f"{family} {style}"
    for name_id, value in (
        (1, legacy_family),
        (2, legacy_style),
        (3, f"{family.replace(' ', '')}-{style};generated"),
        (4, full),
        (6, f"{family.replace(' ', '')}-{style}"),
        (16, family),
        (17, style),
    ):
        name.setName(value, name_id, 3, 1, 0x409)
    font["OS/2"].usWeightClass = weight
    selection = font["OS/2"].fsSelection & ~0b1100001
    font["OS/2"].fsSelection = selection | (0b100000 if weight == 700 else 0b1000000)
    font["head"].macStyle = 1 if weight == 700 else 0
    for table in ("STAT", "fvar", "avar", "HVAR", "MVAR", "gvar", "cvar"):
        if table in font:
            del font[table]


def static(path: Path, axes: dict) -> TTFont:
    font = TTFont(path)
    font.flavor = None
    if "fvar" in font:
        font = instancer.instantiateVariableFont(font, axes)
    return font


def merged(parts: list[TTFont], tag: str) -> TTFont:
    paths = []
    for index, part in enumerate(parts):
        path = SCRATCH / f"{tag}-{index}.ttf"
        part.save(path)
        paths.append(str(path))
    return Merger().merge(paths)


def save(font: TTFont, path: Path) -> None:
    font.flavor = None
    path.parent.mkdir(parents=True, exist_ok=True)
    font.save(path)
    print(f"{path.relative_to(ROOT)}: {path.stat().st_size} bytes")


def fonts() -> None:
    out = OUT / "fonts"
    inter = [FONTS / "inter" / "inter-latin-opsz-normal.woff2", FONTS / "inter" / "inter-latin-ext-opsz-normal.woff2"]
    for weight, style in INTER_WEIGHTS.items():
        parts = [static(p, {"wght": weight, "opsz": INTER_OPSZ}) for p in inter]
        font = merged(parts, f"inter-{weight}")
        rename(font, "Invid Inter", style, weight)
        save(font, out / f"InvidInter-{style}.ttf")
    save(oblique(inter), out / "InvidInter-Italic.ttf")

    saira = [FONTS / "saira" / "saira-condensed-latin-700-normal.woff2", FONTS / "saira" / "saira-condensed-latin-ext-700-normal.woff2"]
    font = merged([static(p, {}) for p in saira], "saira")
    # DirectWrite moves width words out of the family name ("Invid Saira", width
    # Condensed), so the app would never find it by its full name on Windows.
    rename(font, "Invid Saira", "Bold", 700)
    font["OS/2"].usWidthClass = 5
    save(font, out / "InvidSairaCondensed-Bold.ttf")

    font = static(FONTS / "causten" / "Causten-Bold.woff2", {})
    rename(font, "Invid Causten", "Bold", 700)
    save(font, out / "InvidCausten-Bold.ttf")

    save(emoji(), out / "InvidEmoji.ttf")

    licences = out / "LICENSES"
    licences.mkdir(parents=True, exist_ok=True)
    for name in ("inter", "saira", "twemoji"):
        shutil.copyfile(FONTS / name / "LICENSE", licences / f"{name}.txt")
    # Material Symbols (Apache-2.0) ships without a licence file in assets-source;
    # material-symbols.txt holds the Apache-2.0 text and is kept by hand.
    # Causten has no licence file in assets-source either; see docs/native/ui.md.


def oblique(inter: list) -> TTFont:
    """Inter 400 slanted as Chromium slants a font with no italic: Skia's fake
    italic, a quarter of the height to the right (about 14 degrees). 1.0.0's
    italic text (sealed messages, deleted replies) was drawn this way."""
    from fontTools.pens.recordingPen import DecomposingRecordingPen
    from fontTools.pens.transformPen import TransformPen

    parts = [static(p, {"wght": 400, "opsz": INTER_OPSZ}) for p in inter]
    font = merged(parts, "inter-italic")
    glyphs = font.getGlyphSet()
    slanted = {}
    for name in font.getGlyphOrder():
        recording = DecomposingRecordingPen(glyphs)
        glyphs[name].draw(recording)
        pen = TTGlyphPen(None)
        recording.replay(TransformPen(pen, (1, 0, 0.25, 1, 0, 0)))
        slanted[name] = pen.glyph()
    for name, glyph in slanted.items():
        font["glyf"][name] = glyph
    if "hdmx" in font:
        del font["hdmx"]
    rename(font, "Invid Inter", "Italic", 400)
    font["name"].setName("Italic", 2, 3, 1, 0x409)
    font["name"].setName("Invid Inter", 1, 3, 1, 0x409)
    font["OS/2"].fsSelection = (font["OS/2"].fsSelection & ~0b1000000) | 0b1
    font["head"].macStyle = 0b10
    font["post"].italicAngle = -14.04
    font["hhea"].caretSlopeRise = 4
    font["hhea"].caretSlopeRun = 1
    return font


def emoji() -> TTFont:
    """Twemoji, renamed, with an empty 'm' so GPUI accepts it in a fallback list.

    GPUI's load_family skips any face that has no glyph for 'm', and a skipped
    family drops out of the fallback list. Every face before it in a font stack
    has an 'm', so this blank one is never drawn.
    """
    font = TTFont(FONTS / "twemoji" / "twemoji-colr.woff2")
    font.flavor = None
    order = font.getGlyphOrder()
    blank = "invid.m"
    pen = TTGlyphPen(None)
    font["glyf"].glyphs[blank] = pen.glyph()
    font.setGlyphOrder(order + [blank])
    font["glyf"].glyphOrder = order + [blank]
    font["hmtx"].metrics[blank] = (0, 0)
    font["maxp"].numGlyphs = len(order) + 1
    for table in font["cmap"].tables:
        if table.isUnicode():
            table.cmap[ord("m")] = blank
    rename(font, "Invid Emoji", "Regular", 400)
    return font


def svg(view: str, body: str) -> str:
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view}">{body}</svg>\n'


# Symbols only the native shell draws (1.0.0's player, file list and full
# screen used the browser's own), kept beside those 1.0.0 names.
NATIVE_ONLY = {"pause", "draft", "fullscreen_exit"}


def used_names() -> set[str]:
    """The symbols already in icons/NAMES (first chosen from the 1.0.0 web
    app's sources). To add one, add its name to NAMES and run this again."""
    names = OUT / "icons" / "NAMES"
    found = set(NATIVE_ONLY)
    if names.exists():
        found.update(names.read_text(encoding="utf-8").split())
    return found


def icons() -> None:
    out = OUT / "icons"
    used = used_names()
    if out.exists():
        shutil.rmtree(out)
    (out / "fill").mkdir(parents=True)
    source = FONTS / "material-symbols" / "material-symbols-outlined.woff2"
    plain = TTFont(source)
    reverse = {glyph: chr(code) for code, glyph in plain.getBestCmap().items()}
    ligatures = {}
    for lookup in plain["GSUB"].table.LookupList.Lookup:
        for table in lookup.SubTable:
            table = table.ExtSubTable if lookup.LookupType == 7 else table
            if table.LookupType != 4:
                continue
            for first, items in table.ligatures.items():
                for item in items:
                    name = reverse.get(first, "") + "".join(reverse.get(c, "\0") for c in item.Component)
                    ligatures[name] = item.LigGlyph
    wanted = sorted(n for n in used if n in ligatures and n not in GLYPHS)
    filled = instancer.instantiateVariableFont(TTFont(source), {"FILL": 1})
    plain = instancer.instantiateVariableFont(plain, {"FILL": 0})
    for font, folder in ((plain, out), (filled, out / "fill")):
        glyphs = font.getGlyphSet()
        for name in wanted:
            pen = SVGPathPen(glyphs)
            glyphs[ligatures[name]].draw(pen)
            body = f'<path transform="matrix(1 0 0 -1 0 960)" d="{pen.getCommands()}"/>'
            (folder / f"{name}.svg").write_text(svg("0 0 960 960", body), encoding="utf-8")
    for name, body in GLYPHS.items():
        drawn = svg("0 0 24 24", f"<g {GLYPH_STYLE}>{body}</g>")
        (out / f"{name}.svg").write_text(drawn, encoding="utf-8")
        (out / "fill" / f"{name}.svg").write_text(drawn, encoding="utf-8")
    for name, body in WINDOW.items():
        view = "0 0 12 12" if name == "select_chevron" else "0 0 10 10"
        (out / f"{name}.svg").write_text(svg(view, f"<g {WINDOW_STYLE}>{body}</g>"), encoding="utf-8")
    names = sorted(wanted + list(GLYPHS))
    (out / "NAMES").write_text("\n".join(names) + "\n", encoding="utf-8")
    print(f"icons: {len(wanted)} symbols, {len(GLYPHS)} glyphs, {len(WINDOW)} window and control lines")


def brand() -> None:
    (OUT / "brand").mkdir(parents=True, exist_ok=True)
    (OUT / "sounds").mkdir(parents=True, exist_ok=True)
    for name in ("logo.svg", "default-avatar.png"):
        shutil.copyfile(SOURCE / "brand" / name, OUT / "brand" / name)
    shutil.copyfile(SOURCE / "sounds" / "notification.mp3", OUT / "sounds" / "notification.mp3")


def main() -> int:
    SCRATCH.mkdir(parents=True, exist_ok=True)
    try:
        fonts()
        icons()
        brand()
    finally:
        shutil.rmtree(SCRATCH, ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
