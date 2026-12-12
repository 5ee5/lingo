"""Build Lingo's logo files from the Alegreya outlines.

The mark is the "next lesson" square from the home page: a grid square drawn
in ink with a solid ink drop shadow, holding an Alegreya ExtraBold Italic "l".
"""
import json
import pathlib
import sys

here = pathlib.Path(__file__).parent
out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)

L = json.load(open(here / "glyph-l.json"))
WORD = json.load(open(here / "glyph-lingo.json"))

INK, PAPER = "#1d3a8a", "#fafbfd"
CHALK_INK, CHALK = "#efd98a", "#17221f"


def mark(ink=None, paper=None, dx=0.0, dy=0.0, scale=1.0):
    """The 64x64 mark as SVG elements, optionally moved and scaled."""
    x0, y0, x1, y1 = L["bounds"]
    s = 41 / (y1 - y0)
    tx = 28.5 - (x0 + x1) / 2 * s
    ty = 28.5 - (y1 - y0) * s / 2 + y1 * s
    # Themed files colour by class; flat files by attribute.
    fi = f'fill="{ink}"' if ink else 'class="ink"'
    fp = f'fill="{paper}" stroke="{ink}"' if ink else 'class="paper"'
    return f"""<g transform="translate({dx:g} {dy:g}) scale({scale:g})">
    <rect x="7" y="7" width="57" height="57" rx="3" {fi}/>
    <rect x="2.5" y="2.5" width="52" height="52" rx="2" {fp} stroke-width="5"/>
    <path transform="translate({tx:.3f} {ty:.3f}) scale({s:.5f} {-s:.5f})" {fi} d="{L['d']}"/>
  </g>"""


def themed_style():
    return f"""<style>
    .ink {{ fill: {INK}; }}
    .paper {{ fill: {PAPER}; stroke: {INK}; }}
    @media (prefers-color-scheme: dark) {{
      .ink {{ fill: {CHALK_INK}; }}
      .paper {{ fill: {CHALK}; stroke: {CHALK_INK}; }}
    }}
  </style>"""


def write(name, body):
    (out / name).write_text(body)


# Favicon: follows the browser's light/dark setting.
write("favicon.svg", f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  {themed_style()}
  {mark()}
</svg>
""")

# Flat light mark, used for the PNG exports.
write("mark.svg", f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  {mark(INK, PAPER)}
</svg>
""")

# App icon on a paper background, mark in the central safe zone (maskable).
write("mark-tile.svg", f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
  <rect width="100" height="100" fill="{PAPER}"/>
  {mark(INK, PAPER, dx=21.5, dy=21.5, scale=0.86)}
</svg>
""")

# Lockup: mark + outlined wordmark, for the README and sharing.
wx0, wy0, wx1, wy1 = WORD["bounds"]
ws = 46 / 739.3                      # the ascender of "l" matches the mark's letter height
wtx = 80 - wx0 * ws
wty = 6 + wy1 * ws
width = wtx + wx1 * ws + 2
height = wty - wy0 * ws + 2
lockup = lambda style: f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.1f} {height:.1f}" width="{width * 2:.0f}" height="{height * 2:.0f}">
  {style}
  <title>Lingo</title>
  {mark()}
  <path transform="translate({wtx:.3f} {wty:.3f}) scale({ws:.5f} {-ws:.5f})" class="ink" d="{WORD['d']}"/>
</svg>
"""
write("logo.svg", lockup(themed_style()))
print(f"lockup {width:.1f}x{height:.1f}")

# 16 px version for favicon.ico: frame and shadow land on whole pixels.
x0, y0, x1, y1 = L["bounds"]
s16 = 10.4 / (y1 - y0)
write("mark-16.svg", f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" shape-rendering="geometricPrecision">
  <rect x="2" y="2" width="14" height="14" fill="{INK}"/>
  <rect x="0.5" y="0.5" width="13" height="13" fill="{PAPER}" stroke="{INK}" stroke-width="1" shape-rendering="crispEdges"/>
  <path transform="translate({7 - (x0 + x1) / 2 * s16:.3f} {7 - (y1 - y0) * s16 / 2 + y1 * s16:.3f}) scale({s16:.5f} {-s16:.5f})" fill="{INK}" d="{L['d']}"/>
</svg>
""")
