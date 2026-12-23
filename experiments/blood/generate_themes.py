#!/usr/bin/env python3
"""Write src/theme_data.blood from the bundled themes; --check verifies the checked-in file.

The colour rules mirror crates/ghost-ui/src/theme.rs, so the player parses no theme at runtime.
"""

import json
import math
import re
import sys
from pathlib import Path

LAB = Path(__file__).resolve().parent
THEMES = LAB.parents[1] / "crates/ghost-ui/assets/themes/themes.json"
OUTPUT = LAB / "src/theme_data.blood"

DEFAULT, INITIAL, COUNT = "oc-2", "rosepine", 47
ORDER = {"oc-2": 0, "catppuccin": 6, "dracula": 12, "nord": 28, "rosepine": 36, "tokyonight": 41}
HUES = ("red", "orange", "yellow", "green", "teal", "cyan", "blue", "purple", "pink")
# Upper OKLCH angle of each family; pink wraps around zero.
BINS = ((12, "pink"), (45, "red"), (70, "orange"), (110, "yellow"), (165, "green"),
        (200, "teal"), (235, "cyan"), (280, "blue"), (330, "purple"), (360, "pink"))
# Where a theme's accents are read from; a family takes the first colour found.
PALETTE = (
    "syntax-keyword", "syntax-primitive", "syntax-constant", "syntax-type", "syntax-string",
    "syntax-property", "syntax-info", "text-text-accent", "icon-interactive-base",
    "agent-plan-solid", "agent-build-solid", "agent-explore-solid", "agent-review-solid",
    "state-fg-danger", "state-fg-warning", "state-fg-success", "state-fg-info",
)
# Themes known by a colour other than their text-text-accent.
SIGNATURE = {
    "rosepine": "syntax-primitive", "catppuccin": "syntax-keyword",
    "catppuccin-frappe": "syntax-keyword", "catppuccin-macchiato": "syntax-keyword",
    "gruvbox": "state-fg-warning", "ayu": "syntax-primitive", "cobalt2": "syntax-primitive",
    "monokai": "syntax-keyword", "synthwave84": "syntax-keyword", "palenight": "syntax-keyword",
    "solarized": "syntax-primitive",
}
# Share of the accent's chroma that a loud theme's own edge mixes from.
QUIET = {"gruvbox": 0.5}
# Vector order of the first nine colours.
ROLES = (
    "background-bg-deep", "background-bg-base", "background-bg-layer-01",
    "background-bg-layer-02", "background-bg-layer-03", "text-strong", "text-text-muted",
    "text-text-faint", "text-text-accent",
)
# rune-theme-opencode's kit (light, dark) in ROLES order: all of oc-2, and any role a theme omits.
KIT = (
    ("#fafafa", "#ffffff", "#fafafa", "#f2f2f2", "#eeeeee", "#171717", "#5c5c5c", "#808080", "#3b5cf6"),
    ("#080808", "#161616", "#242424", "#2e2e2e", "#3a3a3a", "#ededed", "#aeaeae", "#808080", "#a2bcff"),
)
# WCAG AA with room for rounding.
READABLE = 4.6


def require(condition, message):
    if not condition:
        raise SystemExit(f"generate_themes: {message}")


def decode(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def encode(c):
    return c * 12.92 if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def linear(text):
    """An opaque #rrggbb(ff) token as linear RGB, else None (named alpha tokens)."""
    found = re.fullmatch(r"#([0-9a-fA-F]{6})(?:[fF]{2})?", text or "")
    if not found:
        require(not (text or "").startswith("#"), f"unsupported or translucent colour {text}")
        return None
    return tuple(decode(int(found[1][i:i + 2], 16) / 255) for i in (0, 2, 4))


def rgb(colour):
    r, g, b = (round(encode(c) * 255) for c in colour)
    return r << 16 | g << 8 | b


def oklab(colour):
    r, g, b = colour
    l = (0.41222147 * r + 0.53633255 * g + 0.051445995 * b) ** (1 / 3)
    m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b) ** (1 / 3)
    s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b) ** (1 / 3)
    return (0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
            1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
            0.025904037 * l + 0.78277177 * m - 0.80867577 * s)


def from_oklab(ll, a, b):
    l = (ll + 0.39633778 * a + 0.21580376 * b) ** 3
    m = (ll - 0.105561346 * a - 0.06385417 * b) ** 3
    s = (ll - 0.08948418 * a - 1.2914855 * b) ** 3
    out = (4.0767417 * l - 3.3077116 * m + 0.23096994 * s,
           -1.268438 * l + 2.6097574 * m - 0.34131938 * s,
           -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s)
    return tuple(min(max(c, 0.0), 1.0) for c in out)


def luminance(colour):
    return 0.2126 * colour[0] + 0.7152 * colour[1] + 0.0722 * colour[2]


def contrast(a, b):
    x, y = luminance(a) + 0.05, luminance(b) + 0.05
    return max(x, y) / min(x, y)


def readable(colour, on, lighter):
    """Move OKLab lightness as little as needed to read against every colour in `on`."""
    def ok(x):
        return all(contrast(x, b) >= READABLE for b in on)

    if ok(colour):
        return colour
    l, a, b = oklab(colour)
    fail, passing = l, 1.0 if lighter else 0.0
    for _ in range(24):
        mid = (fail + passing) / 2
        if ok(from_oklab(mid, a, b)):
            passing = mid
        else:
            fail = mid
    return from_oklab(passing, a, b)


def family(colour):
    _, a, b = oklab(colour)
    if math.hypot(a, b) < 0.045:
        return None
    angle = math.degrees(math.atan2(b, a)) % 360
    return next((name for upper, name in BINS if angle < upper), "pink")


def tokens(theme, dark):
    ident = theme["id"]
    source = theme.get("dark" if dark else "light", {})
    kit = [linear(value) for value in KIT[dark]]
    if ident == DEFAULT:
        base = kit
    else:
        base = [linear(source.get(name)) or fallback for name, fallback in zip(ROLES, kit)]
    panel, hover = base[1], base[2]
    require((luminance(panel) < 0.25) == dark, f"{ident}: page does not match dark={dark}")

    def painted(raw):
        return readable(raw, (panel, hover), dark)

    signature = linear(source.get(SIGNATURE.get(ident, "")))
    require(ident not in SIGNATURE or signature, f"{ident}: signature token missing")
    # The default theme's own accent is the kit's, unadjusted.
    ink = base[8] if ident == DEFAULT else painted(signature or base[8])

    found = {}
    for name in PALETTE:
        colour = linear(source.get(name))
        if colour and family(colour):
            found.setdefault(family(colour), colour)
    own = family(ink)
    alternates = [painted(found[h]) if h in found and h != own else None for h in HUES]

    for accent in [ink, *filter(None, alternates)]:
        on = [linear(f"#{rgb(c):06x}") for c in (accent, panel, hover)]
        require(min(contrast(on[0], on[1]), contrast(on[0], on[2])) >= 4.5,
                f"{ident} dark={dark}: unreadable accent #{rgb(accent):06x}")

    wash = ink
    if ident in QUIET:
        l, a, b = oklab(ink)
        wash = from_oklab(l, a * QUIET[ident], b * QUIET[ident])
    # Translucent accent over the page, blended in sRGB as the desktop app does.
    share = 0.32 if dark else 0.28
    edge = 0
    for over, under in zip(wash, panel):
        edge = edge << 8 | round((encode(over) * share + encode(under) * (1 - share)) * 255)

    # Unlike the desktop palette, the neutral text inks must read on every surface they are drawn over.
    surfaces = base[:5]
    inks = [readable(raw, surfaces, dark) for raw in base[5:8]]
    for name, colour in zip(ROLES[5:8], inks):
        shown = linear(f"#{rgb(colour):06x}")
        require(all(contrast(shown, surface) >= 4.5 for surface in surfaces),
                f"{ident} dark={dark}: unreadable {name} #{rgb(colour):06x}")

    return [*map(rgb, surfaces), *map(rgb, inks), rgb(ink), edge,
            *(-1 if c is None else rgb(c) for c in alternates)]


def near(value, expected):
    return all(abs((value >> s & 255) - (expected >> s & 255)) <= 2 for s in (0, 8, 16))


def load():
    themes = json.loads(THEMES.read_text(encoding="utf-8"))
    themes.sort(key=lambda t: (t["id"] != DEFAULT, t["name"].lower()))
    ids = [t["id"] for t in themes]
    require(len(ids) == COUNT and len(set(ids)) == COUNT, f"expected {COUNT} distinct themes")
    require(all(ids.index(i) == n for i, n in ORDER.items()), "theme order changed")
    for theme in themes:
        require(re.fullmatch(r"[a-z0-9-]+", theme["id"]), f"unsafe id {theme['id']!r}")
        require(re.fullmatch(r"[A-Za-z0-9 '-]+", theme["name"]), f"unsafe name {theme['name']!r}")
    rows = [(t["id"], t["name"], tokens(t, False), tokens(t, True)) for t in themes]

    by_id = {row[0]: row[2:] for row in rows}
    # Documented inks (docs/themes.md), light and dark.
    for ident, light, dark in (("rosepine", 0xA35351, 0xEBBCBA), ("catppuccin", 0x8637ED, 0xCBA6F7),
                               ("ayu", 0x9C6100, 0xFFB454), ("gruvbox", 0x855400, 0xCD9B24)):
        require(near(by_id[ident][0][8], light) and near(by_id[ident][1][8], dark),
                f"{ident}: default accent differs from docs/themes.md")
    rose = by_id[INITIAL][1]
    require(rose[8] == 0xEBBCBA, "rosepine dark accent must be its rose")
    alternate = dict(zip(HUES, rose[10:]))
    require(len(rose) == 19 and alternate["red"] == -1, "rosepine must not repeat its own red family")
    require(alternate["purple"] != -1 and alternate["cyan"] != -1, "rosepine lost iris or foam")
    return rows


def render():
    rows = load()
    initial = ORDER[INITIAL]
    out = [
        "// Generated by generate_themes.py; do not edit.",
        "// Theme colours from opencode-rune, MIT licensed (LICENSE.opencode-rune).",
        "namespace player",
        "",
        f"pub const THEME_COUNT: i32 = {COUNT}",
        f"pub const INITIAL_THEME: i32 = {initial}",
    ]
    for name, column in (("theme_key", 0), ("theme_name", 1)):
        out += ["", f"pub fn {name}(index: i32) -> str {{", "    match index {"]
        out += [f'        {i} => "{row[column]}",' for i, row in enumerate(rows)]
        out += ['        _ => "",', "    }", "}"]
    out += [
        "",
        "// 0xRRGGBB: chrome, panel, hover, raised, pressable, text, subtle, faint, accent, edge, then",
        f"// the {', '.join(HUES)} accents (-1 unavailable).",
        "pub fn theme_tokens(index: i32, dark: bool) -> Vec<i32> {",
        "    match index {",
    ]

    def arm(label, row):
        light, dark = (
            ", ".join("-1" if v < 0 else f"0x{v:06X}" for v in values) for values in row[2:]
        )
        return [f"        {label} => if dark {{", f"            [{dark}]",
                "        } else {", f"            [{light}]", "        },"]

    for i, row in enumerate(rows):
        if i != initial:
            out += arm(i, row)
    # The initial theme doubles as the fallback for an unknown index.
    out += arm("_", rows[initial])
    out += ["    }", "}", ""]
    return "\n".join(out)


def main(args):
    require(args in ([], ["--check"]), "usage: generate_themes.py [--check]")
    text = render()
    if args:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.is_file() else ""
        require(current == text, "src/theme_data.blood is stale; run python3 -B generate_themes.py")
    else:
        OUTPUT.write_text(text, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main(sys.argv[1:])
